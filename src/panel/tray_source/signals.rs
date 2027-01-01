// SPDX-License-Identifier: GPL-3.0-only
//! Change hints only. Never derive display metadata or dispatch an action from
//! a signal. The caller withdraws old output and issues a fresh pinned read.
use super::*;
use futures_lite::{Stream, StreamExt, stream};
use std::{future::Future, pin::Pin};
use zbus::{MatchRule, MessageStream};

const DAEMON: &str = "org.freedesktop.DBus";
const DAEMON_PATH: &str = "/org/freedesktop/DBus";

enum Hint {
    Owner(String),
    Roster(String),
    Item(String, String),
    Lost,
}
pub struct TrayChange {
    source: Arc<()>,
    lease: std::sync::Weak<SignalLease>,
    hint: Hint,
}
pub struct TraySignals {
    retired: async_channel::Receiver<()>,
    lease: Arc<SignalLease>,
    source: Arc<()>,
    bus: Connection,
    events: Pin<Box<dyn Stream<Item = zbus::Result<Message>> + Send>>,
}

/// Exact subscription lifetime, not a service registration or UI grant.
pub(super) struct SignalLease {
    bus: Connection,
    pub(super) stop: async_channel::Receiver<()>,
}
impl SignalLease {
    fn is_live(&self) -> bool {
        !self.stop.is_closed() && !self.bus.is_closed()
    }
}
impl Drop for SignalLease {
    fn drop(&mut self) {
        self.stop.close();
    }
}

/// A passive weak observation of one current subscription. Retained pixels
/// or callbacks cannot prolong the connection or resume that subscription.
#[derive(Clone)]
pub(crate) struct TrayLiveness(std::sync::Weak<SignalLease>);
impl TrayLiveness {
    pub(crate) fn is_live(&self) -> bool {
        self.0.upgrade().is_some_and(|lease| lease.is_live())
    }
}

impl TraySource {
    /// Before the first read, subscribe once for this Panel host. Dropping the
    /// future/receiver releases the slot. No bus traffic before it is polled.
    pub fn subscribe(
        &mut self,
    ) -> Option<impl Future<Output = zbus::Result<TraySignals>> + 'static + use<>> {
        if self.signals.upgrade().is_some() || self.bus.is_closed() {
            return None;
        }
        self.invalidate();
        self.targets = None;
        let source = self.identity.clone();
        let bus = self.bus.clone();
        let (lifetime, retired) = async_channel::bounded(1);
        self.signal_lifetime = Some(lifetime);
        let lease = Arc::new(SignalLease {
            bus: bus.clone(),
            stop: retired.clone(),
        });
        self.signals = Arc::downgrade(&lease);
        Some(async move {
            futures_lite::future::or(
                async {
                    let _ = retired.recv().await;
                    Err(zbus::Error::Failure("Panel tray retired".into()))
                },
                async {
                    let owner = MatchRule::builder()
                        .msg_type(Type::Signal)
                        .sender(DAEMON)?
                        .path(DAEMON_PATH)?
                        .interface(DAEMON)?
                        .member("NameOwnerChanged")?
                        .build();
                    let roster = MatchRule::builder()
                        .msg_type(Type::Signal)
                        .sender(WATCHER)?
                        .path(WATCHER_PATH)?
                        .interface(WATCHER)?
                        .build();
                    let item = MatchRule::builder()
                        .msg_type(Type::Signal)
                        .interface(ITEM)?
                        .build();
                    let props = MatchRule::builder()
                        .msg_type(Type::Signal)
                        .interface(PROPERTIES)?
                        .member("PropertiesChanged")?
                        .arg(0, ITEM)?
                        .build();
                    let owners = MessageStream::for_match_rule(owner, &bus, Some(32)).await?;
                    let roster = MessageStream::for_match_rule(roster, &bus, Some(32)).await?;
                    let items = MessageStream::for_match_rule(item, &bus, Some(32)).await?;
                    let props = MessageStream::for_match_rule(props, &bus, Some(32)).await?;
                    let events = Box::pin(stream::or(
                        stream::or(owners, roster),
                        stream::or(items, props),
                    ));
                    Ok(TraySignals {
                        retired: retired.clone(),
                        lease,
                        source,
                        bus,
                        events,
                    })
                },
            )
            .await
        })
    }

    /// Only a resolved, still-current subscription can drive the combined
    /// Panel observation owner. A dropped/replaced receiver is not current.
    pub(crate) fn owns_subscription(&self, signals: &TraySignals) -> bool {
        Arc::ptr_eq(&self.identity, &signals.source)
            && same_lease(&self.signals, &Arc::downgrade(&signals.lease))
            && signals.lease.is_live()
    }

    /// Accepted hints supersede in-flight work. Unrelated session-bus churn
    /// neither withdraws a good tray nor interrupts a new item's first read.
    pub fn changed(&mut self, change: TrayChange) -> bool {
        if !Arc::ptr_eq(&self.identity, &change.source)
            || !same_lease(&self.signals, &change.lease)
            || (!change.terminal() && !TrayLiveness(self.signals.clone()).is_live())
        {
            return false;
        }
        let relevant = self
            .targets
            .as_ref()
            .is_some_and(|t| change.hint.affects(t))
            || self
                .pending
                .as_ref()
                .is_some_and(|p| p.targets.lock().is_ok_and(|t| change.hint.affects(&t)))
            || matches!(&change.hint, Hint::Owner(n) if n == WATCHER)
            || matches!(&change.hint, Hint::Lost)
            || (self.targets.is_none() && matches!(&change.hint, Hint::Roster(_)));
        if relevant {
            self.invalidate();
        }
        relevant
    }
}
fn same_lease<T>(current: &std::sync::Weak<T>, received: &std::sync::Weak<T>) -> bool {
    current.upgrade().is_some() && std::sync::Weak::ptr_eq(current, received)
}
impl Hint {
    fn affects(&self, targets: &Targets) -> bool {
        match self {
            Hint::Owner(name) => name == WATCHER || targets.services.contains(name),
            Hint::Roster(owner) => &targets.watcher == owner,
            Hint::Item(owner, path) => targets.items.contains(&(owner.clone(), path.clone())),
            Hint::Lost => true,
        }
    }
    fn from_signal(message: &Message) -> Option<Self> {
        let h = message.header();
        if h.message_type() != Type::Signal || h.unix_fds().unwrap_or(0) != 0 {
            return None;
        }
        let sender = h.sender()?.as_str();
        let path = h.path()?.as_str();
        let body = message.body();
        match (h.interface()?.as_str(), h.member()?.as_str()) {
            (DAEMON, "NameOwnerChanged")
                if sender == DAEMON && path == DAEMON_PATH && body.len() < 1024 =>
            {
                complete::<(String, String, String)>(message).map(|(n, _, _)| Hint::Owner(n))
            }
            (WATCHER, "StatusNotifierItemRegistered" | "StatusNotifierItemUnregistered")
                if path == WATCHER_PATH && body.len() <= 2048 =>
            {
                Some(Hint::Roster(sender.into()))
            }
            (ITEM, "NewTitle" | "NewIcon" | "NewAttentionIcon" | "NewStatus") => {
                Some(Hint::Item(sender.into(), path.into()))
            }
            (PROPERTIES, "PropertiesChanged")
                if body.signature().to_string_no_parens() == "sa{sv}as"
                    && body
                        .data()
                        .deserialize::<&str>()
                        .ok()
                        .is_some_and(|(iface, _)| iface == ITEM) =>
            {
                Some(Hint::Item(sender.into(), path.into()))
            }
            _ => None,
        }
    }
}
impl TrayChange {
    /// A terminal hint withdraws the current tray and closes the subscription.
    pub fn terminal(&self) -> bool {
        matches!(self.hint, Hint::Lost)
    }
}
impl TraySignals {
    pub(crate) fn liveness(&self) -> TrayLiveness {
        TrayLiveness(Arc::downgrade(&self.lease))
    }
    /// Wait for a hint from this session bus. On error/closed, invalidate and
    /// drop this reader (do not retry in a loop on a disconnected bus).
    pub async fn next(&mut self) -> TrayChange {
        let hint = loop {
            let message = futures_lite::future::or(
                async {
                    futures_lite::future::or(
                        async {
                            let _ = self.retired.recv().await;
                        },
                        self.bus.closed(),
                    )
                    .await;
                    None
                },
                self.events.next(),
            )
            .await;
            let Some(Ok(message)) = message else {
                break Hint::Lost;
            };
            if let Some(hint) = Hint::from_signal(&message) {
                break hint;
            }
        };
        if matches!(hint, Hint::Lost) {
            self.lease.stop.close();
        }
        TrayChange {
            source: self.source.clone(),
            lease: Arc::downgrade(&self.lease),
            hint,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_change_does_not_resurrect_a_dropped_subscription() {
        let owner = Arc::new(());
        let lease = Arc::downgrade(&owner);
        assert!(same_lease(&lease, &lease));
        drop(owner);
        assert!(!same_lease(&lease, &lease));
        let new = Arc::new(());
        assert!(!same_lease(&Arc::downgrade(&new), &lease));
    }

    #[test]
    fn only_the_observed_owner_path_reloads_the_panel() {
        let mut targets = Targets {
            watcher: ":1.1".into(),
            ..Default::default()
        };
        targets.items.insert((":1.2".into(), "/A".into()));
        targets.services.insert("org.example.App".into());
        let signal = |sender: &str, path: &str, interface: &str, member: &str| {
            Message::signal(path, interface, member)
                .unwrap()
                .sender(sender)
                .unwrap()
                .build(&())
                .unwrap()
        };
        assert!(
            Hint::from_signal(&signal(":1.2", "/A", ITEM, "NewTitle"))
                .unwrap()
                .affects(&targets)
        );
        assert!(
            !Hint::from_signal(&signal(":1.3", "/A", ITEM, "NewTitle"))
                .unwrap()
                .affects(&targets)
        );
        assert!(
            !Hint::from_signal(&signal(":1.2", "/B", ITEM, "NewIcon"))
                .unwrap()
                .affects(&targets)
        );
        assert!(Hint::from_signal(&signal(":1.2", "/A", ITEM, "Ignored")).is_none());
        assert!(Hint::Owner("org.example.App".into()).affects(&targets));
        assert!(!Hint::Owner("org.example.Unrelated".into()).affects(&targets));
        assert!(!Hint::Roster(":1.3".into()).affects(&targets));
    }

    #[test]
    fn properties_are_invalidation_only_for_status_notifier_interface() {
        let make = |iface: &str| {
            Message::signal("/A", PROPERTIES, "PropertiesChanged")
                .unwrap()
                .sender(":1.8")
                .unwrap()
                .build(&(iface, Properties::new(), Vec::<String>::new()))
                .unwrap()
        };
        assert!(matches!(
            Hint::from_signal(&make(ITEM)),
            Some(Hint::Item(_, _))
        ));
        assert!(Hint::from_signal(&make("org.example.Other")).is_none());
    }
}

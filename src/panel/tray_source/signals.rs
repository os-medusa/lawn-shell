// SPDX-License-Identifier: GPL-3.0-only
//! Change hints only. Never derive display metadata or dispatch an action from
//! a signal. The caller withdraws old output and issues a fresh pinned read.
use super::*;
use futures_lite::{
    Stream,
    future::{or, yield_now},
    stream,
};
use std::{
    future::{Future, poll_fn},
    pin::Pin,
    task::{Context, Poll},
};
use zbus::{MatchRule, MessageStream};

const DAEMON: &str = "org.freedesktop.DBus";
const DAEMON_PATH: &str = "/org/freedesktop/DBus";
const MAX_SETUP_DRAIN: usize = 128;
type Events = Pin<Box<dyn Stream<Item = zbus::Result<Message>> + Send>>;
fn retired() -> zbus::Error {
    zbus::Error::Failure("Panel tray retired".into())
}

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
}

/// Serialize only finite setup work across replacement scopes. The old
/// in-flight registration settles before a successor starts on this bus.
#[derive(Clone)]
pub(super) struct SetupGate {
    give: async_channel::Sender<()>,
    take: async_channel::Receiver<()>,
}
struct SetupPermit(async_channel::Sender<()>);
impl Drop for SetupPermit {
    fn drop(&mut self) {
        let _ = self.0.try_send(());
    }
}
impl SetupGate {
    pub(super) fn new() -> Self {
        let (give, take) = async_channel::bounded(1);
        let _ = give.try_send(());
        Self { give, take }
    }
    async fn acquire(&self, stop: &async_channel::Receiver<()>) -> Option<SetupPermit> {
        or(
            async {
                let _ = stop.recv().await;
                None
            },
            async {
                self.take
                    .recv()
                    .await
                    .ok()
                    .map(|_| SetupPermit(self.give.clone()))
            },
        )
        .await
    }
}

/// Exact subscription lifetime, not a service registration or UI grant.
/// The source can take and drop all installed receivers synchronously,
/// even if a stale TraySignals exists but its next() is no longer polled.
pub(super) struct SignalLease {
    bus: Connection,
    pub(super) stop: async_channel::Receiver<()>,
    events: Mutex<Option<Events>>,
}
impl SignalLease {
    fn is_live(&self) -> bool {
        !self.stop.is_closed() && !self.bus.is_closed()
    }
    fn events(&self) -> std::sync::MutexGuard<'_, Option<Events>> {
        self.events.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn install(&self, events: Events) -> zbus::Result<()> {
        let mut slot = self.events();
        if !self.is_live() || slot.is_some() {
            return Err(retired());
        }
        *slot = Some(events);
        Ok(())
    }
    pub(super) fn retire(&self) {
        self.stop.close();
        let events = self.events().take();
        drop(events);
    }
    fn poll_next(&self, cx: &mut Context<'_>) -> Poll<Option<zbus::Result<Message>>> {
        // One short lock per poll only. No guard crosses an await, and
        // withdrawal closes the stop receiver before taking the stream.
        let mut slot = self.events();
        if !self.is_live() {
            return Poll::Ready(None);
        }
        slot.as_mut()
            .map_or(Poll::Ready(None), |events| events.as_mut().poll_next(cx))
    }
}
impl Drop for SignalLease {
    fn drop(&mut self) {
        self.retire();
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
    /// Before the first read, subscribe once for this Panel host. No bus
    /// traffic until polled. A canceled caller withdraws immediately;
    /// its already-started registration settles on the existing zbus
    /// executor, guarded by the per-source setup gate.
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
        let gate = self.signal_setup.clone();
        let (lifetime, stop) = async_channel::bounded(1);
        self.signal_lifetime = Some(lifetime);
        let lease = Arc::new(SignalLease {
            bus: bus.clone(),
            stop: stop.clone(),
            events: Mutex::new(None),
        });
        self.signals = Arc::downgrade(&lease);
        Some(async move {
            // zbus AddMatch is not cancellation-safe: it awaits the daemon
            // before recording the installed subscription locally. Give the
            // finite registration job to this same connection's executor.
            // It holds no strong lease; dropping the caller retires the
            // observation and any completed receiver, without abandoning a
            // partially registered match or starting a new runtime.
            let (send, result) = async_channel::bounded(1);
            bus.executor()
                .spawn(
                    {
                        let bus = bus.clone();
                        let stop = stop.clone();
                        let lease = Arc::downgrade(&lease);
                        async move {
                            let outcome = or(
                                async {
                                    bus.closed().await;
                                    Err(retired())
                                },
                                async {
                                    let _permit = gate.acquire(&stop).await.ok_or_else(retired)?;
                                    let events = install_signals(&bus, &stop).await?;
                                    lease.upgrade().ok_or_else(retired)?.install(events)
                                },
                            )
                            .await;
                            let _ = send.try_send(outcome);
                        }
                    },
                    "Panel tray signal setup",
                )
                .detach();
            or(
                async {
                    let _ = stop.recv().await;
                    Err(retired())
                },
                async { result.recv().await.map_err(|_| retired())? },
            )
            .await?;
            if !lease.is_live() {
                return Err(retired());
            }
            Ok(TraySignals {
                retired: stop,
                lease,
                source,
                bus,
            })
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
// The shared zbus socket reader can block broadcasting to a full bounded
// signal stream. While the next AddMatch awaits its reply, drain the
// already-installed streams; the first data read only starts after all
// filters are installed, so setup-time hints need not be retained.
async fn drain_setup(
    streams: &mut [MessageStream],
    cursor: &mut usize,
) -> (usize, Option<zbus::Result<Message>>) {
    poll_fn(|cx| {
        let len = streams.len();
        for offset in 0..len {
            let index = (*cursor + offset) % len;
            if let Poll::Ready(message) = Pin::new(&mut streams[index]).poll_next(cx) {
                *cursor = (index + 1) % len;
                return Poll::Ready((index, message));
            }
        }
        Poll::Pending
    })
    .await
}
async fn install_match(
    bus: &Connection,
    stop: &async_channel::Receiver<()>,
    streams: &mut Vec<MessageStream>,
    rule: MatchRule<'_>,
) -> zbus::Result<()> {
    enum Step {
        Installed(zbus::Result<MessageStream>),
        Drained(usize, Option<zbus::Result<Message>>),
    }
    if stop.is_closed() || bus.is_closed() {
        return Err(retired());
    }
    let installing = MessageStream::for_match_rule(rule, bus, Some(32));
    futures_lite::pin!(installing);
    let mut cursor = 0;
    let mut drained = 0;
    loop {
        // Keep polling this exact in-flight registration even after normal
        // retirement. Only actual bus closure can cancel the enclosing job.
        let step = or(async { Step::Installed((&mut installing).await) }, async {
            let (index, message) = drain_setup(streams, &mut cursor).await;
            Step::Drained(index, message)
        })
        .await;
        match step {
            Step::Installed(result) => {
                let stream = result?;
                if stop.is_closed() || bus.is_closed() {
                    // This real installed stream and all prior streams drop
                    // through zbus's normal removal queue.
                    return Err(retired());
                }
                streams.push(stream);
                return Ok(());
            }
            Step::Drained(_, Some(Ok(_))) => {}
            Step::Drained(index, _) => {
                stop.close();
                drop(streams.swap_remove(index));
                cursor %= streams.len().max(1);
            }
        }
        drained += 1;
        if drained >= MAX_SETUP_DRAIN {
            drained = 0;
            yield_now().await;
        }
    }
}
async fn install_signals(
    bus: &Connection,
    stop: &async_channel::Receiver<()>,
) -> zbus::Result<Events> {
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
    let mut streams = Vec::with_capacity(4);
    for rule in [owner, roster, item, props] {
        install_match(bus, stop, &mut streams, rule).await?;
    }
    let [owners, roster, items, props] = <[MessageStream; 4]>::try_from(streams)
        .map_err(|_| zbus::Error::Failure("Incomplete Panel tray setup".into()))?;
    Ok(Box::pin(stream::or(
        stream::or(owners, roster),
        stream::or(items, props),
    )))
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
                poll_fn(|cx| self.lease.poll_next(cx)),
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
            self.lease.retire();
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

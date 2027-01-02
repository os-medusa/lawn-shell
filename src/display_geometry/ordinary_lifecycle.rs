// SPDX-License-Identifier: GPL-3.0-only
//! Advisory correlation of the actual rendering connection's public labels
//! and DisplayConfig1. This cannot establish a trusted role/session relation.
use super::wire::{INTERFACE, PATH, SERVICE, lifecycle as wire};
use futures_lite::{
    StreamExt,
    future::{or, yield_now},
};
use gpui::{App, AsyncApp, LawnDisplayInstanceObservation, Subscription, Task};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};
use zbus::{Connection, MatchRule, MessageStream, fdo::DBusProxy, message::Type};

pub use wire::Status;

/// One correlated, non-authoritative observation. Retaining it does not
/// retain a Wayland resource. Check freshness using the issuing reader
/// before use; never derive a role, scope, input or presentation receipt.
#[derive(Clone)]
pub struct AdvisoryObservation {
    token: Rc<()>,
    owner: String,
    value: wire::Read,
    native: LawnDisplayInstanceObservation,
}
impl AdvisoryObservation {
    pub fn status(&self) -> Status {
        self.value.status
    }
    pub fn revision(&self) -> u64 {
        self.value.revision
    }
}

struct State {
    live: Cell<bool>,
    connection: Connection,
    current: RefCell<Option<AdvisoryObservation>>,
    wake: async_channel::Sender<()>,
}
impl State {
    fn ensure_live(&self) -> bool {
        if !self.live.get() {
            return false;
        }
        if self.connection.is_closed() {
            self.retire();
            return false;
        }
        true
    }
    fn withdraw(&self) {
        if self.current.borrow_mut().take().is_some() {
            let _ = self.wake.try_send(());
        }
    }
    fn publish(&self, observation: AdvisoryObservation) {
        if self.ensure_live() {
            *self.current.borrow_mut() = Some(observation);
            let _ = self.wake.try_send(());
        }
    }
    fn retire(&self) {
        self.live.set(false);
        self.withdraw();
        let _ = self.wake.close();
    }
}

/// The one foreground host's reader. No setter; a closed reader never
/// initiates connection, role acquisition, or recovery.
pub struct AdvisoryLifecycle {
    state: Weak<State>,
    wake: async_channel::Receiver<()>,
}
impl AdvisoryLifecycle {
    /// Coalesced change/withdrawal only. Read current after waking; false
    /// terminates observation. No periodic task or automatic admission.
    pub async fn changed(&self) -> bool {
        self.wake.recv().await.is_ok()
    }

    pub fn current(&self, cx: &App) -> Option<AdvisoryObservation> {
        let state = self.state.upgrade()?;
        if !state.ensure_live() {
            return None;
        }
        let current = state.current.borrow().clone()?;
        let actual = cx.lawn_display_instance_observation()?;
        let labels = (current.value.instance.as_str(), current.value.seat.as_str());
        if current.native.labels() != Some(labels)
            || actual.labels() != Some(labels)
            || actual.connection() != current.native.connection()
        {
            return None;
        }
        state.ensure_live().then_some(current)
    }
    /// Recheck local bus-owner/revision, publication identity, withdrawal
    /// and actual renderer lifetime. This is not real-time authentication.
    pub fn is_current(&self, observed: &AdvisoryObservation, cx: &App) -> bool {
        self.current(cx).is_some_and(|current| {
            Rc::ptr_eq(&current.token, &observed.token)
                && current.owner == observed.owner
                && current.value == observed.value
        })
    }
}

pub(crate) struct Observer {
    state: Rc<State>,
    _task: Task<()>,
    _quit: Subscription,
}
impl Drop for Observer {
    fn drop(&mut self) {
        self.state.retire();
    }
}
impl Observer {
    /// Use the caller's existing session bus connection. The clone/owned
    /// handle shares its transport; no builder, new loop, or name claim.
    pub(crate) fn start(cx: &App, connection: Connection) -> Option<(Self, AdvisoryLifecycle)> {
        connection.unique_name()?;
        if connection.is_closed() {
            return None;
        }
        let (wake, changes) = async_channel::bounded(1);
        let state = Rc::new(State {
            live: Cell::new(true),
            connection,
            current: RefCell::new(None),
            wake,
        });
        let reader = AdvisoryLifecycle {
            state: Rc::downgrade(&state),
            wake: changes,
        };
        let quit = cx.on_app_quit({
            let weak = Rc::downgrade(&state);
            move |_| {
                if let Some(state) = weak.upgrade() {
                    state.retire();
                }
                async {}
            }
        });
        let task = cx.spawn({
            let state = state.clone();
            async move |cx| {
                // Race the entire retained observation task, including its
                // first subscription/read, against the same socket's real
                // terminal notification and the sole reader's retirement.
                // No separate transport, channel, or task.
                or(or(state.connection.closed(), state.wake.closed()), async {
                    let _ = drive(&state.connection, &state, cx).await;
                })
                .await;
                state.retire();
            }
        });
        Some((
            Self {
                state,
                _task: task,
                _quit: quit,
            },
            reader,
        ))
    }
}

enum Event {
    Owner,
    Hint(Option<u64>),
    Native,
    Lost,
}

async fn next_event(
    owners: &mut MessageStream,
    hints: &mut MessageStream,
    native: &LawnDisplayInstanceObservation,
    owner: Option<&str>,
) -> Event {
    // Event branches left-biased before a read completion. An observed
    // invalidation always withdraws the current record before another read.
    or(
        or(
            async {
                loop {
                    match owners.next().await {
                        Some(Ok(message)) => match wire::owner_changed(&message) {
                            Some(true) => return Event::Owner,
                            Some(false) => return Event::Lost,
                            None => continue,
                        },
                        _ => return Event::Lost,
                    }
                }
            },
            async {
                loop {
                    let Some(Ok(message)) = hints.next().await else {
                        return Event::Lost;
                    };
                    let h = message.header();
                    let Some(sender) = h.sender() else {
                        continue;
                    };
                    if owner.is_some_and(|owner| owner != sender.as_str()) {
                        continue;
                    }
                    // No owner yet: this is a wake hint only; its revision cannot
                    // establish the owner's high-water or authenticate the sender.
                    return Event::Hint(owner.and_then(|owner| wire::hint(&message, owner)));
                }
            },
        ),
        async {
            native.invalidated().await;
            Event::Native
        },
    )
    .await
}

async fn name_owner(proxy: &DBusProxy<'_>) -> Option<String> {
    let name = proxy.get_name_owner(SERVICE.try_into().ok()?).await.ok()?;
    name.as_str()
        .starts_with(':')
        .then(|| name.as_str().to_owned())
}
async fn read(connection: &Connection, proxy: &DBusProxy<'_>) -> Option<(String, wire::Read)> {
    let owner = name_owner(proxy).await?;
    let message = connection
        .call_method(Some(owner.as_str()), PATH, Some(INTERFACE), wire::GET, &())
        .await
        .ok()?;
    let value = wire::reply(&message, &owner, connection.unique_name()?.as_str())?;
    if name_owner(proxy).await? != owner {
        return None;
    }
    Some((owner, value))
}

#[derive(Default)]
struct HighWater {
    owner: Option<String>,
    revision: u64,
    last: Option<wire::Read>,
    known_identity: Option<(String, String)>,
}
impl HighWater {
    fn event(&mut self, event: Event) -> bool {
        match event {
            Event::Lost => false,
            Event::Owner => {
                *self = Self::default();
                true
            }
            Event::Hint(revision) => {
                if let Some(revision) = revision {
                    self.revision = self.revision.max(revision);
                }
                true
            }
            Event::Native => true,
        }
    }
    fn accept(&mut self, owner: &str, value: &wire::Read) -> bool {
        if self.owner.as_deref() != Some(owner) {
            *self = Self {
                owner: Some(owner.to_owned()),
                ..Self::default()
            };
        }
        if value.revision < self.revision
            || self
                .last
                .as_ref()
                .is_some_and(|last| last.revision == value.revision && last != value)
        {
            return false;
        }
        self.revision = value.revision;
        // The identity of one live service owner never silently changes.
        // Unknown withdraws the publication but does not reset this pin.
        if value.status != Status::Unknown {
            let identity = (value.instance.clone(), value.seat.clone());
            if self
                .known_identity
                .as_ref()
                .is_some_and(|old| old != &identity)
            {
                return false;
            }
            self.known_identity = Some(identity);
        }
        self.last = Some(value.clone());
        true
    }
}
enum Work {
    Invalidated(Event),
    Read(Option<(String, wire::Read)>),
}

async fn drive(connection: &Connection, state: &State, cx: &mut AsyncApp) -> zbus::Result<()> {
    let owner_rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(wire::DAEMON)?
        .path(wire::DAEMON_PATH)?
        .interface(wire::DAEMON)?
        .member("NameOwnerChanged")?
        .arg(0, SERVICE)?
        .build();
    let hint_rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(SERVICE)?
        .path(PATH)?
        .interface(INTERFACE)?
        .member(wire::INVALIDATED)?
        .build();
    // Construct the daemon proxy before any bounded signal streams are active.
    // There is no DisplayConfig owner read until both subscriptions exist.
    let proxy = DBusProxy::new(connection).await?;
    // Install both exact subscriptions before any owner or service read.
    let mut owners =
        crate::dbus_subscription::subscribe_settled(connection, owner_rule, 32).await?;
    let mut hints = crate::dbus_subscription::subscribe_draining(
        connection,
        hint_rule,
        32,
        &mut owners,
        // There is no lifecycle observation yet. An actual earlier owner
        // transition is covered by the initial fresh unique-owner read;
        // malformed daemon events remain terminal.
        |message| wire::owner_changed(message) != Some(false),
    )
    .await?;
    let mut high = HighWater::default();
    'observe: while state.ensure_live() {
        state.withdraw();
        let Some(native) = cx.update(|app| app.lawn_display_instance_observation()) else {
            break;
        };
        if native.labels().is_some() {
            // A bounded one-turn retry after a failed/unavailable read. No
            // timer/polling, and an intervening event supersedes the retry.
            for turn in 0..2 {
                let work = or(
                    async {
                        Work::Invalidated(
                            next_event(&mut owners, &mut hints, &native, high.owner.as_deref())
                                .await,
                        )
                    },
                    async { Work::Read(read(connection, &proxy).await) },
                )
                .await;
                match work {
                    Work::Invalidated(event) => {
                        if !high.event(event) {
                            break 'observe;
                        }
                        continue 'observe;
                    }
                    Work::Read(Some((owner, value))) => {
                        // A ready stream item may have arrived during the
                        // final owner-check reply; consume it before publishing.
                        let ready_event = or(
                            async {
                                Some(
                                    next_event(
                                        &mut owners,
                                        &mut hints,
                                        &native,
                                        high.owner.as_deref(),
                                    )
                                    .await,
                                )
                            },
                            async { None },
                        )
                        .await;
                        if let Some(event) = ready_event {
                            if !high.event(event) {
                                break 'observe;
                            }
                            continue 'observe;
                        }
                        if high.accept(&owner, &value)
                            && value.status != Status::Unknown
                            && native.labels()
                                == Some((value.instance.as_str(), value.seat.as_str()))
                        {
                            // Recheck the *actual* foreground renderer after
                            // await; literal labels alone never grant authority.
                            let actual = cx.update(|app| app.lawn_display_instance_observation());
                            if actual.is_some_and(|actual| {
                                actual.connection() == native.connection()
                                    && actual.labels() == native.labels()
                                    && native.is_current()
                            }) {
                                state.publish(AdvisoryObservation {
                                    token: Rc::new(()),
                                    owner,
                                    value,
                                    native: native.clone(),
                                });
                            }
                        }
                        break;
                    }
                    Work::Read(None) if turn == 0 => yield_now().await,
                    Work::Read(None) => break,
                }
            }
        }
        // With no current labels wait for the native revision (including
        // initially absent global). With a current read wait for a change,
        // not a periodic probe.
        let event = next_event(&mut owners, &mut hints, &native, high.owner.as_deref()).await;
        if !high.event(event) {
            break;
        }
    }
    Ok(())
}

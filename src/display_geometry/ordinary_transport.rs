// SPDX-License-Identifier: GPL-3.0-only
//! Read-only transport for the existing G1 / native inventory barrier / G2
//! geometry protocol. The ordinary host must already own its current,
//! independently verified owner/renderer association. This adapter
//! creates no bus, Wayland connection, scope, role, surface or service.
use super::{
    GeometryRead,
    mapping::ReadFailure,
    wire::{
        self, DecodeError, GET_USABLE_GEOMETRY, INTERFACE, Invalidation, PATH, SERVICE, lifecycle,
    },
};
use futures_lite::{StreamExt, future::or};
use std::{
    collections::VecDeque,
    future::{Future, poll_fn},
    task::{Context, Poll},
};
use zbus::{
    Connection, MatchRule, Message, MessageStream, fdo::DBusProxy, message::Type,
    names::OwnedUniqueName,
};

/// Any observed change interrupts an in-flight read or barrier. The
/// owner must feed nonterminal hints to its existing geometry gate, and
/// retire the association on a terminal change. Hints are not geometry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Change {
    Geometry(Invalidation),
    MalformedGeometry,
    /// Even if lifecycle becomes current later, this transport is retired.
    /// A fresh independent host association is required.
    Retired,
}

impl Change {
    // Called only by the existing geometry owner with its own current
    // scope and event serial, never from an owner/name lookup.
    #[cfg(any(feature = "native-output-inventory", test))]
    pub(super) fn apply_to_gate(
        self,
        gate: &mut super::mapping::GeometryGate,
        scope: super::mapping::Scope,
        event_serial: u64,
        interrupted: bool,
    ) -> bool {
        let applied = match self {
            Self::Retired => return gate.revoke(scope),
            Self::MalformedGeometry => gate.malformed_current_hint(scope),
            Self::Geometry(Invalidation::GeometryRevision(revision)) => {
                gate.geometry_invalidated(scope, revision)
            }
            Self::Geometry(Invalidation::StateChanged { .. }) if event_serial != 0 => {
                // Wire correlation counters do not supply a local event serial.
                gate.configuration_changed(scope, event_serial)
            }
            _ => gate.malformed_current_hint(scope),
        };
        applied || (interrupted && gate.interrupted(scope))
    }
}

pub enum Observation<T> {
    Complete(T),
    Invalidated(Change),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadError {
    Transport,
    Decode(DecodeError),
}
impl ReadError {
    /// The native gate is the sole retry policy owner.
    pub fn gate_failure(self) -> ReadFailure {
        match self {
            Self::Decode(DecodeError::TransientReadFailure) => ReadFailure::TransientFailed,
            _ => ReadFailure::Other,
        }
    }
}

/// Highest actual geometry revision seen on this transport, across reads,
/// hints and cancelled qualification attempts. A floor is never a mapping.
#[derive(Default)]
struct RevisionFloor(u64);
impl RevisionFloor {
    fn hint(&mut self, change: Change) {
        if let Change::Geometry(Invalidation::GeometryRevision(rev)) = change {
            self.0 = self.0.max(rev);
        }
    }
    fn admit(&mut self, rev: u64) -> bool {
        if rev == 0 || rev < self.0 {
            return false;
        }
        self.0 = rev;
        true
    }
}

/// One transport per independently verified association. Its caller owns
/// the existing NativeGeometry gate and the task that observes this
/// transport throughout the lifetime of any mapping. A dropped task or
/// transport must retire its caller's mapping. There is no polling or
/// autonomous rebind to a replacement owner.
pub struct GeometryTransport {
    connection: Connection,
    owner: OwnedUniqueName,
    owners: MessageStream,
    hints: MessageStream,
    // Actual changes consumed while settling the first owner check. They
    // still reach the same caller gate before its first accepted read.
    setup_pending: VecDeque<Change>,
    floor: RevisionFloor,
    retired: bool,
}

fn geometry_change(message: &Message, owner: &OwnedUniqueName) -> Option<Change> {
    let header = message.header();
    if header.message_type() != Type::Signal
        || header
            .sender()
            .is_none_or(|sender| sender.as_str() != owner.as_str())
        || header.path().is_none_or(|path| path.as_str() != PATH)
        || header
            .interface()
            .is_none_or(|interface| interface.as_str() != INTERFACE)
    {
        return None;
    }
    if header
        .member()
        .is_some_and(|member| member.as_str() == lifecycle::INVALIDATED)
    {
        // A recognized current-source lifecycle change (including a
        // malformed body) cannot leave an older association current.
        return Some(Change::Retired);
    }
    match wire::decode_invalidation(message, owner) {
        Ok(Some(value)) => Some(Change::Geometry(value)),
        Ok(None) => None,
        Err(_) => Some(Change::MalformedGeometry),
    }
}

async fn current_owner(connection: &Connection, expected: &OwnedUniqueName) -> bool {
    async {
        let proxy = DBusProxy::new(connection).await.ok()?;
        let owner = proxy.get_name_owner(SERVICE.try_into().ok()?).await.ok()?;
        Some(owner.as_str() == expected.as_str())
    }
    .await
    .unwrap_or(false)
}

enum WireRead {
    Received(Result<GeometryRead, ReadError>),
    OwnerLost,
}

async fn read_wire(connection: &Connection, owner: &OwnedUniqueName) -> WireRead {
    if !current_owner(connection, owner).await {
        return WireRead::OwnerLost;
    }
    // call_method correlates reply serials on the original transport.
    // Keep the actual error reply rather than trusting its error name alone.
    let reply = match connection
        .call_method(
            Some(owner.as_str()),
            PATH,
            Some(INTERFACE),
            GET_USABLE_GEOMETRY,
            &(),
        )
        .await
    {
        Ok(reply) | Err(zbus::Error::MethodError(_, _, reply)) => Ok(reply),
        Err(_) => Err(ReadError::Transport),
    };
    let value = reply.and_then(|reply| {
        let caller = connection.unique_name().ok_or(ReadError::Transport)?;
        wire::decode_correlated_reply(&reply, owner, caller).map_err(ReadError::Decode)
    });
    if !current_owner(connection, owner).await {
        return WireRead::OwnerLost;
    }
    WireRead::Received(value)
}

/// Prefer a queued invalidation over completion, including a signal that
/// arrived with the final reply. This observes only local delivery, not
/// an atomic cross-transport snapshot or undelivered remote changes.
async fn race<T>(
    change: impl Future<Output = Change>,
    work: impl Future<Output = T>,
) -> Observation<T> {
    or(async { Observation::Invalidated(change.await) }, async {
        Observation::Complete(work.await)
    })
    .await
}

impl GeometryTransport {
    #[cfg(all(
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(super) fn admit_scoped_revision(&mut self, revision: u64) -> bool {
        !self.retired && self.floor.admit(revision)
    }
    #[cfg(all(
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(super) fn floor(&self) -> u64 {
        self.floor.0
    }

    fn drain_owner_setup(&mut self, cx: &mut Context<'_>) -> zbus::Result<bool> {
        if self.connection.is_closed() {
            return Err(zbus::Error::Failure("geometry transport retired".into()));
        }
        let owners_drained =
            crate::dbus_subscription::drain_ready_setup(&mut self.owners, cx, |message| {
                lifecycle::owner_changed(message).is_none()
            })?;
        let hints_drained =
            crate::dbus_subscription::drain_ready_setup(&mut self.hints, cx, |message| {
                match geometry_change(message, &self.owner) {
                    None => true,
                    Some(Change::Retired) => false,
                    Some(change) if self.setup_pending.len() < 32 => {
                        self.floor.hint(change);
                        self.setup_pending.push_back(change);
                        true
                    }
                    Some(_) => false,
                }
            })?;
        Ok(owners_drained && hints_drained)
    }

    /// Install both subscriptions before the first service-owner read.
    /// The supplied owner and connection must belong to the caller's
    /// independently verified association. A name lookup is merely an
    /// observational consistency check; it does not verify that association.
    pub async fn attach(connection: Connection, owner: OwnedUniqueName) -> Option<Self> {
        if !owner.as_str().starts_with(':')
            || connection
                .unique_name()
                .is_none_or(|name| !name.as_str().starts_with(':'))
            || connection.is_closed()
        {
            return None;
        }
        let owner_rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(lifecycle::DAEMON)
            .ok()?
            .path(lifecycle::DAEMON_PATH)
            .ok()?
            .interface(lifecycle::DAEMON)
            .ok()?
            .member("NameOwnerChanged")
            .ok()?
            .arg(0, SERVICE)
            .ok()?
            .build();
        let hint_rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(owner.as_str())
            .ok()?
            .path(PATH)
            .ok()?
            .interface(INTERFACE)
            .ok()?
            .build();
        let mut owners = crate::dbus_subscription::subscribe_settled(&connection, owner_rule, 32)
            .await
            .ok()?;
        let hints = crate::dbus_subscription::subscribe_draining(
            &connection,
            hint_rule,
            32,
            &mut owners,
            // Unlike the initial lifecycle reader, this transport already
            // pins an independently verified owner. Any daemon owner edge
            // retires that association; never substitute a replacement.
            |message| lifecycle::owner_changed(message).is_none(),
        )
        .await
        .ok()?;
        let mut transport = Self {
            connection,
            owner,
            owners,
            hints,
            setup_pending: VecDeque::new(),
            floor: Default::default(),
            retired: false,
        };
        // Keep both bounded streams polled during the actual owner check.
        // Geometry hints are not ownership changes: retain their order for
        // the caller's existing gate. A terminal edge or overflow refuses
        // the attachment, never certifies a stale association.
        let bus = transport.connection.clone();
        let owner = transport.owner.clone();
        let verify = current_owner(&bus, &owner);
        futures_lite::pin!(verify);
        let verified = or(
            async {
                bus.closed().await;
                false
            },
            poll_fn(|cx| {
                let Ok(drained) = transport.drain_owner_setup(cx) else {
                    return Poll::Ready(false);
                };
                // Even a continuously ready stream cannot starve the
                // pending owner-check reply or this bounded setup poll.
                match verify.as_mut().poll(cx) {
                    Poll::Ready(result) => Poll::Ready(
                        result
                            && drained
                            // The reply just completed; honor locally queued
                            // terminal edges before returning the transport.
                            && transport.drain_owner_setup(cx).unwrap_or(false),
                    ),
                    Poll::Pending => {
                        if !drained {
                            cx.waker().wake_by_ref();
                        }
                        Poll::Pending
                    }
                }
            }),
        )
        .await;
        if !verified {
            return None;
        }
        (!transport.connection.is_closed()).then_some(transport)
    }

    /// Wait for the next actual change while a geometry mapping is retained.
    /// The host must also observe its existing native output/renderer and
    /// independent host-lifetime invalidations. Retired is terminal.
    pub async fn changed(&mut self) -> Change {
        if self.retired || self.connection.is_closed() {
            self.retired = true;
            return Change::Retired;
        }
        if let Some(change) = self.setup_pending.pop_front() {
            return change;
        }
        let change = self.next_change().await;
        self.floor.hint(change);
        change
    }

    async fn next_change(&mut self) -> Change {
        if self.retired || self.connection.is_closed() {
            self.retired = true;
            return Change::Retired;
        }
        let change = or(
            async {
                self.connection.closed().await;
                Change::Retired
            },
            or(
                async {
                    loop {
                        match self.owners.next().await {
                            Some(Ok(message)) => {
                                if lifecycle::owner_changed(&message).is_some() {
                                    return Change::Retired;
                                }
                            }
                            _ => return Change::Retired,
                        }
                    }
                },
                async {
                    loop {
                        match self.hints.next().await {
                            Some(Ok(message)) => {
                                if let Some(change) = geometry_change(&message, &self.owner) {
                                    return change;
                                }
                            }
                            _ => return Change::Retired,
                        }
                    }
                },
            ),
        )
        .await;
        if change == Change::Retired {
            self.retired = true;
        }
        change
    }

    async fn observe<T>(&mut self, work: impl Future<Output = T>) -> Observation<T> {
        let result = race(self.changed(), work).await;
        if matches!(result, Observation::Complete(_)) {
            // Drain a ready event before handing the observation back. The
            // caller must continue the same watcher; this does not claim
            // knowledge of an event not yet delivered.
            if let Some(change) = or(async { Some(self.changed().await) }, async { None }).await {
                return Observation::Invalidated(change);
            }
        }
        result
    }

    /// Re-check the exact scoped publisher. Never redirect a call to the
    /// current owner of a different well-known registration.
    #[cfg(all(
        feature = "native-output-inventory",
        feature = "native-frame-presentation"
    ))]
    pub(super) async fn lifecycle(&mut self) -> Observation<Option<lifecycle::Read>> {
        let connection = self.connection.clone();
        let owner = self.owner.clone();
        self.observe(async move {
            if !current_owner(&connection, &owner).await {
                return None;
            }
            let message = connection
                .call_method(
                    Some(owner.as_str()),
                    PATH,
                    Some(INTERFACE),
                    lifecycle::GET,
                    &(),
                )
                .await
                .ok()?;
            let read =
                lifecycle::reply(&message, owner.as_str(), connection.unique_name()?.as_str())?;
            current_owner(&connection, &owner).await.then_some(read)
        })
        .await
    }

    /// Use only for an existing gate's current G1 or G2 ticket. On
    /// invalidation discard this read; on failure feed the gate's bounded
    /// retry policy. A successful wire result alone gives no mapping.
    pub async fn read(&mut self) -> Observation<Result<GeometryRead, ReadError>> {
        let connection = self.connection.clone();
        let owner = self.owner.clone();
        match self.observe(read_wire(&connection, &owner)).await {
            Observation::Complete(WireRead::Received(value)) => {
                if let Ok(read) = &value
                    && read.validate()
                {
                    self.floor.admit(read.revision);
                }
                Observation::Complete(value)
            }
            Observation::Complete(WireRead::OwnerLost) => {
                self.retired = true;
                Observation::Invalidated(Change::Retired)
            }
            Observation::Invalidated(change) => Observation::Invalidated(change),
        }
    }

    /// Interrupt the actual opaque barrier returned by NativeGeometry's
    /// finish_first if a service/lifecycle change arrives. The host must
    /// still pass the real receipt to finish_roundtrip and then perform G2,
    /// not substitute cached inventory or an arbitrary display.
    #[cfg(feature = "native-output-inventory")]
    pub async fn roundtrip(
        &mut self,
        barrier: super::native::NativeBarrier,
    ) -> Observation<super::native::BarrierReceipt> {
        self.observe(barrier).await
    }
}

#[cfg(test)]
#[path = "ordinary_transport_tests.rs"]
mod tests;

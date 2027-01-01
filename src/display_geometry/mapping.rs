// SPDX-License-Identifier: GPL-3.0-only
//! Local two-read qualification of advisory usable output geometry.
//! Source: lawn-compositor d16594355dfc1d6f2e8c450b938cfadd034c39a5,
//! docs/usable-output-geometry.md. The verified host must ALREADY know that
//! the existing D-Bus owner and Wayland connection belong to the same
//! compositor/session and have installed their invalidation observations.
//! This module neither establishes that prerequisite nor creates a native
//! object, roundtrip, connection, timer, presentation, input or role grant.
use super::{GeometryRead, MAX_OUTPUTS, MAX_TEXT_BYTES, OutputRow};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicU64, Ordering},
};

/// Two additional reads after an exact transient Failed, on distinct later
/// host turns only. No retry/poll loop is created here.
pub const MAX_TRANSIENT_RETRIES: u8 = 2;
static NEXT_GATE: AtomicU64 = AtomicU64::new(1);

fn allocate_gate(counter: &AtomicU64) -> Option<u64> {
    counter
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .ok()
        .filter(|n| *n != 0)
}

/// Host-owned local incarnation identifiers, never inferred from the
/// compositor/seat strings or from a Wayland/D-Bus numeric object ID.
/// The host monotonically allocates generation across association changes;
/// session, dbus_owner and wayland_connection identify non-reused lifetimes.
/// Only a previously verified current cross-connection association may bind.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Scope {
    pub generation: u64,
    pub session: u64,
    pub dbus_owner: u64,
    pub wayland_connection: u64,
}
impl Scope {
    fn valid(self) -> bool {
        self.generation != 0
            && self.session != 0
            && self.dbus_owner != 0
            && self.wayland_connection != 0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Cycle {
    gate: u64,
    serial: u64,
    scope: Scope,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReadKind {
    First,
    Second,
}
/// Inert one-shot read correlation. Copying a token cannot consume the next
/// phase, a replacement scope or a recreated gate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadTicket {
    cycle: Cycle,
    kind: ReadKind,
}
impl ReadTicket {
    pub fn scope(self) -> Scope {
        self.cycle.scope
    }
}
/// Issued only after an available G1. The host must process an actual
/// roundtrip after this issuance (and another if initial bind events have
/// not arrived). Merely sampling an already cached inventory is not a proof.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RoundtripTicket(Cycle);
impl RoundtripTicket {
    pub fn scope(self) -> Scope {
        self.0.scope
    }
}

/// An existing live wl_output in the verified Wayland connection's exact
/// registry lifetime table. The host's resource token is non-reused, NOT a
/// protocol registry number, object ID, display ID or compositor incarnation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalOutput {
    pub resource: u64,
    pub name: Option<String>,
    /// Initial/current wl_output.done batch actually observed by the host.
    pub done: bool,
}
/// Complete live registry after the post-G1 actual barrier. Revision is
/// host-local and advances on actual mapping changes (including newly
/// reported output names/done, removal, replacement or rebinding).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Inventory {
    pub revision: u64,
    pub complete: bool,
    pub outputs: Vec<LocalOutput>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MappingPin {
    cycle: Cycle,
    inventory_revision: u64,
}
impl MappingPin {
    pub fn scope(self) -> Scope {
        self.cycle.scope
    }
    pub fn inventory_revision(self) -> u64 {
        self.inventory_revision
    }
}
/// Current advisory correlation only, never an authorization or a proof of
/// visibility. Actual native output identity/lifetime must be rechecked by
/// the host before use; no conversion to a module's admission epoch.
#[derive(Debug, Eq, PartialEq)]
pub struct Mapping {
    pin: MappingPin,
    read: GeometryRead,
    resources: Vec<u64>,
}
impl Mapping {
    pub fn pin(&self) -> MappingPin {
        self.pin
    }
    pub fn geometry(&self) -> &GeometryRead {
        &self.read
    }
    /// Source row order and exact existing local resource token.
    pub fn outputs(&self) -> impl Iterator<Item = (&OutputRow, u64)> + '_ {
        self.read.outputs.iter().zip(self.resources.iter().copied())
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum Step<T> {
    Stale,
    Withdrawn,
    Incomplete,
    Rejected,
    Next(T),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadFailure {
    /// Only the exact producer org.freedesktop.DBus.Error.Failed.
    TransientFailed,
    Other,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FailureOutcome {
    Stale,
    RetryLater,
    Wait,
}

#[derive(Default)]
struct ProducerWitness {
    high: u64,
    sample: Option<GeometryRead>,
    poisoned: Option<u64>,
}
impl ProducerWitness {
    fn hint(&mut self, revision: u64) -> bool {
        if revision <= self.high {
            return false;
        }
        self.high = revision;
        true
    }
    fn observe(&mut self, read: &GeometryRead) -> bool {
        if read.revision == 0 || read.revision < self.high || self.poisoned == Some(read.revision) {
            return false;
        }
        self.high = read.revision;
        if !read.validate() {
            self.poisoned = Some(read.revision);
            return false;
        }
        if self.sample.as_ref().is_some_and(|old| {
            old.revision == read.revision
                && (old.available != read.available
                    || old.instance != read.instance
                    || old.seat != read.seat
                    || old.topology != read.topology
                    || old.outputs != read.outputs)
        }) {
            // The producer's immutable geometry at one revision cannot
            // change availability or geometry. Applied correlation alone
            // can change (HDR), so it is not an ordered geometry counter.
            self.poisoned = Some(read.revision);
            return false;
        }
        self.poisoned = None;
        self.sample = Some(read.clone());
        true
    }
}

enum Pending {
    First(ReadTicket),
    Roundtrip(RoundtripTicket, GeometryRead),
    Second {
        ticket: ReadTicket,
        first: GeometryRead,
        inventory_revision: u64,
        resources: Vec<u64>,
    },
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Permit {
    Needed,
    WaitSource,
    WaitUpdate,
    RetryAfter(u64),
}

/// Serial local observer. Producer revision memory is separate from
/// disposable G1/roundtrip/G2 attempts and from consumer mapping identity.
pub struct GeometryGate {
    gate: Option<u64>,
    serial: u64,
    scope_high: u64,
    scope: Option<Scope>,
    producer_owner: Option<u64>,
    producer: ProducerWitness,
    inventory_revision: u64,
    inventory_witness: Option<(u64, BTreeMap<String, u64>)>,
    inventory_poisoned: Option<u64>,
    config_event: u64,
    demand: u64,
    last_turn: u64,
    retries: u8,
    permit: Permit,
    pending: Option<Pending>,
    mapping: Option<Mapping>,
}
impl Default for GeometryGate {
    fn default() -> Self {
        let gate = allocate_gate(&NEXT_GATE);
        Self {
            gate,
            serial: 0,
            scope_high: 0,
            scope: None,
            producer_owner: None,
            producer: ProducerWitness::default(),
            inventory_revision: 0,
            inventory_witness: None,
            inventory_poisoned: None,
            config_event: 0,
            demand: 0,
            last_turn: 0,
            retries: 0,
            permit: Permit::WaitUpdate,
            pending: None,
            mapping: None,
        }
    }
}
impl GeometryGate {
    fn retire(&mut self, permit: Permit) {
        self.pending = None;
        self.mapping = None;
        self.retries = 0;
        self.permit = permit;
    }
    fn reject_current_update(&mut self) {
        let permit = if self.permit == Permit::WaitSource {
            Permit::WaitSource
        } else {
            Permit::WaitUpdate
        };
        self.retire(permit);
    }
    /// Already verified cross-connection association only. Identical live
    /// binding is inert; a retired generation cannot be revived.
    pub fn bind(&mut self, scope: Scope) -> bool {
        if self.gate.is_none() || scope.generation < self.scope_high {
            return false;
        }
        if scope.generation == self.scope_high {
            if self.scope == Some(scope) && scope.valid() {
                return true;
            }
            self.scope = None;
            self.retire(Permit::WaitUpdate);
            return false;
        }
        self.scope_high = scope.generation;
        if !scope.valid() {
            self.scope = None;
            self.retire(Permit::WaitUpdate);
            return false;
        }
        if self.producer_owner != Some(scope.dbus_owner) {
            self.producer_owner = Some(scope.dbus_owner);
            self.producer = ProducerWitness::default();
        }
        self.scope = Some(scope);
        self.inventory_revision = 0;
        self.inventory_witness = None;
        self.inventory_poisoned = None;
        self.config_event = 0;
        self.demand = 0;
        self.last_turn = 0;
        self.retire(Permit::Needed);
        true
    }
    pub fn revoke(&mut self, scope: Scope) -> bool {
        if self.scope != Some(scope) {
            return false;
        }
        self.scope = None;
        self.retire(Permit::WaitUpdate);
        true
    }
    /// A recognized signal from the independently verified current source
    /// could not be decoded. Withdraw local geometry without inventing a
    /// revision or permitting a retry after a successful source withdrawal.
    /// Wrong-source or unrelated signals must never reach this method.
    pub fn malformed_current_hint(&mut self, scope: Scope) -> bool {
        if self.scope != Some(scope) {
            return false;
        }
        self.reject_current_update();
        true
    }

    /// An observed source event interrupted the actual read/barrier future
    /// even if its revision was already known. An undeliverable pending
    /// ticket can never continue a G1/barrier/G2 sequence. Do not infer a
    /// new source revision, new demand or association from cancellation.
    #[cfg(all(feature = "dbus", any(feature = "native-output-inventory", test)))]
    pub(super) fn interrupted(&mut self, scope: Scope) -> bool {
        if self.scope != Some(scope) || self.pending.is_none() {
            return false;
        }
        self.reject_current_update();
        true
    }

    /// Exact current owner invalidation hint, never geometry data.
    pub fn geometry_invalidated(&mut self, scope: Scope, revision: u64) -> bool {
        if self.scope != Some(scope) {
            return false;
        }
        if revision == 0 {
            self.reject_current_update();
            return false;
        }
        if !self.producer.hint(revision) {
            return false;
        }
        self.retire(Permit::Needed);
        true
    }
    /// A delivered relevant StateChanged from the exact known owner. The
    /// token is the host's non-reused local event serial, not either wire
    /// correlation (applied can wrap). Do not synthesize geometry from it.
    pub fn configuration_changed(&mut self, scope: Scope, event: u64) -> bool {
        if self.scope != Some(scope) {
            return false;
        }
        if event == 0 {
            self.reject_current_update();
            return false;
        }
        if event <= self.config_event {
            return false;
        }
        self.config_event = event;
        self.retire(Permit::Needed);
        true
    }
    /// Actual current registry/name/done mapping change on the existing
    /// connection. Before the post-G1 barrier captures a roster such events
    /// are expected; after that point they retire the pending G2/mapping.
    pub fn inventory_changed(&mut self, scope: Scope, revision: u64) -> bool {
        if self.scope != Some(scope) {
            return false;
        }
        if revision == 0 {
            self.reject_current_update();
            return false;
        }
        if revision <= self.inventory_revision {
            return false;
        }
        self.inventory_revision = revision;
        self.inventory_witness = None;
        self.inventory_poisoned = None;
        if matches!(
            &self.pending,
            Some(Pending::First(_) | Pending::Roundtrip(_, _))
        ) {
            return true;
        }
        let permit = if self.permit == Permit::WaitSource {
            Permit::WaitSource
        } else {
            Permit::Needed
        };
        self.retire(permit);
        true
    }
    /// Actual renewed host demand, not another timer tick. A positive
    /// withdrawal waits for source invalidation/owner change, not demand.
    pub fn renew_demand(&mut self, scope: Scope, demand: u64) -> bool {
        if self.scope != Some(scope) || demand == 0 || demand <= self.demand {
            return false;
        }
        self.demand = demand;
        if self.pending.is_some() || self.mapping.is_some() || self.permit != Permit::WaitUpdate {
            return false;
        }
        self.retire(Permit::Needed);
        true
    }
    /// Begin G1 only when there is a real need; a current mapping or an
    /// exact already outstanding attempt is not a polling opportunity.
    /// The host reports actual monotonic event-loop turn identities.
    pub fn begin_read(&mut self, scope: Scope, turn: u64) -> Option<ReadTicket> {
        if self.scope != Some(scope)
            || self.pending.is_some()
            || self.mapping.is_some()
            || turn == 0
            || turn < self.last_turn
        {
            return None;
        }
        match self.permit {
            Permit::Needed => {}
            Permit::RetryAfter(old) if turn > old => {}
            _ => return None,
        }
        let gate = self.gate?;
        let Some(serial) = self.serial.checked_add(1) else {
            self.gate = None;
            self.scope = None;
            self.retire(Permit::WaitUpdate);
            return None;
        };
        self.serial = serial;
        self.last_turn = turn;
        let ticket = ReadTicket {
            cycle: Cycle {
                gate,
                serial,
                scope,
            },
            kind: ReadKind::First,
        };
        self.pending = Some(Pending::First(ticket));
        Some(ticket)
    }
    pub fn finish_first(
        &mut self,
        ticket: ReadTicket,
        read: GeometryRead,
    ) -> Step<RoundtripTicket> {
        if !matches!(&self.pending, Some(Pending::First(current)) if *current == ticket) {
            return Step::Stale;
        }
        self.pending = None;
        self.permit = Permit::WaitUpdate;
        if !self.producer.observe(&read) {
            return Step::Rejected;
        }
        if !read.available {
            self.retire(Permit::WaitSource);
            return Step::Withdrawn;
        }
        let next = RoundtripTicket(ticket.cycle);
        self.pending = Some(Pending::Roundtrip(next, read));
        Step::Next(next)
    }
    /// Only the independently observed actual inventory after this exact
    /// post-G1 barrier may supply the G2 ticket. The caller can process a
    /// second actual roundtrip before handing us incomplete initial binds.
    pub fn finish_roundtrip(
        &mut self,
        ticket: RoundtripTicket,
        inventory: Inventory,
        turn: u64,
    ) -> Step<ReadTicket> {
        if !matches!(&self.pending, Some(Pending::Roundtrip(current, _)) if *current == ticket) {
            return Step::Stale;
        }
        let Some(Pending::Roundtrip(_, first)) = self.pending.take() else {
            unreachable!("exact pending roundtrip checked")
        };
        self.permit = Permit::WaitUpdate;
        if turn == 0
            || turn < self.last_turn
            || inventory.revision == 0
            || inventory.revision < self.inventory_revision
        {
            return Step::Rejected;
        }
        self.last_turn = turn;
        if inventory.revision > self.inventory_revision {
            self.inventory_revision = inventory.revision;
            self.inventory_witness = None;
            self.inventory_poisoned = None;
        }
        if self.inventory_poisoned == Some(inventory.revision) {
            return Step::Rejected;
        }
        if inventory.outputs.len() > MAX_OUTPUTS {
            self.inventory_poisoned = Some(inventory.revision);
            return Step::Rejected;
        }
        if !inventory.complete
            || inventory
                .outputs
                .iter()
                .any(|o| !o.done || o.name.is_none())
        {
            return Step::Incomplete;
        }
        let mut named = BTreeMap::new();
        let mut resources = BTreeSet::new();
        for output in inventory.outputs {
            let name = output.name.expect("complete current name");
            if output.resource == 0
                || name.is_empty()
                || name.len() > MAX_TEXT_BYTES
                || name.chars().any(char::is_control)
                || !resources.insert(output.resource)
                || named.insert(name, output.resource).is_some()
            {
                self.inventory_poisoned = Some(inventory.revision);
                return Step::Rejected;
            }
        }
        if self
            .inventory_witness
            .as_ref()
            .is_some_and(|(revision, old)| *revision == inventory.revision && *old != named)
        {
            self.inventory_poisoned = Some(inventory.revision);
            return Step::Rejected;
        }
        if named.len() != first.outputs.len() {
            // Current live registry can disagree with G1 during an actual
            // topology change. That is not itself malformed inventory.
            self.inventory_witness = Some((inventory.revision, named));
            return Step::Rejected;
        }
        let resources = first
            .outputs
            .iter()
            .map(|row| named.get(&row.wayland_name).copied())
            .collect::<Option<Vec<_>>>();
        self.inventory_witness = Some((inventory.revision, named));
        let Some(resources) = resources else {
            return Step::Rejected;
        };
        let next = ReadTicket {
            cycle: ticket.0,
            kind: ReadKind::Second,
        };
        self.pending = Some(Pending::Second {
            ticket: next,
            first,
            inventory_revision: inventory.revision,
            resources,
        });
        Step::Next(next)
    }
    /// A current reply contradicting the independently verified connection
    /// identity poisons that producer revision and retires the association.
    /// Retain the producer floor for a fresh scope of the same D-Bus owner.
    #[cfg(feature = "native-output-inventory")]
    pub(crate) fn identity_mismatch(&mut self, ticket: ReadTicket, revision: u64) -> bool {
        let current = match &self.pending {
            Some(Pending::First(current))
            | Some(Pending::Second {
                ticket: current, ..
            }) => *current == ticket,
            _ => false,
        };
        if !current {
            return false;
        }
        if revision != 0 && revision >= self.producer.high {
            self.producer.high = revision;
            self.producer.poisoned = Some(revision);
        }
        self.revoke(ticket.scope())
    }

    /// Actual native inventory failure consumed only for its exact pending
    /// barrier. An unavailable inventory is not a complete empty output set.
    #[cfg(feature = "native-output-inventory")]
    pub(crate) fn roundtrip_failed(
        &mut self,
        ticket: RoundtripTicket,
        replaced_by: Option<u64>,
    ) -> Step<ReadTicket> {
        if !matches!(&self.pending, Some(Pending::Roundtrip(current, _)) if *current == ticket) {
            return Step::Stale;
        }
        // A successful but already replaced native snapshot is an actual
        // invalidation even if its wake was consumed during this barrier.
        // An unavailable/error snapshot alone supplies no new demand.
        let permit = if let Some(revision) =
            replaced_by.filter(|r| *r >= self.inventory_revision && *r != 0)
        {
            if revision > self.inventory_revision {
                self.inventory_revision = revision;
                self.inventory_witness = None;
                self.inventory_poisoned = None;
            }
            Permit::Needed
        } else {
            Permit::WaitUpdate
        };
        self.retire(permit);
        Step::Rejected
    }

    /// G2 must still describe the exact G1, including applied correlation,
    /// and the current local inventory must not have changed after capture.
    pub fn finish_second(
        &mut self,
        ticket: ReadTicket,
        read: GeometryRead,
        current_inventory_revision: u64,
    ) -> Step<MappingPin> {
        if !matches!(&self.pending, Some(Pending::Second { ticket: current, .. }) if *current == ticket)
        {
            return Step::Stale;
        }
        let Some(Pending::Second {
            first,
            inventory_revision,
            resources,
            ..
        }) = self.pending.take()
        else {
            unreachable!("exact pending second read checked")
        };
        self.permit = Permit::WaitUpdate;
        if !self.producer.observe(&read) {
            return Step::Rejected;
        }
        if !read.available {
            self.retire(Permit::WaitSource);
            return Step::Withdrawn;
        }
        if current_inventory_revision != inventory_revision
            || self.inventory_revision != inventory_revision
        {
            if current_inventory_revision > self.inventory_revision {
                self.inventory_revision = current_inventory_revision;
                self.inventory_witness = None;
                self.inventory_poisoned = None;
                // A newly observed actual mapping change is a relevant
                // update. Only a fresh G1 can use it, never this G2.
                self.retire(Permit::Needed);
            }
            return Step::Rejected;
        }
        if read != first {
            return Step::Rejected;
        }
        let pin = MappingPin {
            cycle: ticket.cycle,
            inventory_revision,
        };
        self.mapping = Some(Mapping {
            pin,
            read,
            resources,
        });
        self.retries = 0;
        Step::Next(pin)
    }
    /// Exact current transport failure only. No automatic retry is issued;
    /// host may explicitly begin a limited transient retry on a later turn.
    pub fn read_failed(
        &mut self,
        ticket: ReadTicket,
        failure: ReadFailure,
        turn: u64,
    ) -> FailureOutcome {
        let matches = match &self.pending {
            Some(Pending::First(current)) => *current == ticket,
            Some(Pending::Second {
                ticket: current, ..
            }) => *current == ticket,
            _ => false,
        };
        if !matches {
            return FailureOutcome::Stale;
        }
        self.pending = None;
        self.mapping = None;
        let current_turn = turn != 0 && turn >= self.last_turn;
        if current_turn {
            self.last_turn = turn;
        }
        if failure == ReadFailure::TransientFailed
            && current_turn
            && self.retries < MAX_TRANSIENT_RETRIES
            && turn < u64::MAX
        {
            self.retries += 1;
            // A reply may arrive much later than its original read. Retry
            // only after the actual failure turn, not the read-start turn.
            self.permit = Permit::RetryAfter(turn);
            FailureOutcome::RetryLater
        } else {
            self.permit = Permit::WaitUpdate;
            FailureOutcome::Wait
        }
    }
    /// Current advisory result only with independently current local
    /// inventory identity. A role/input host must still revalidate each
    /// actual output and its own independent session/role lifecycle.
    pub fn mapping(&self, scope: Scope, current_inventory_revision: u64) -> Option<&Mapping> {
        if self.scope != Some(scope) || self.inventory_revision != current_inventory_revision {
            return None;
        }
        self.mapping
            .as_ref()
            .filter(|mapping| mapping.pin.inventory_revision == current_inventory_revision)
    }
}

#[cfg(test)]
#[path = "mapping_tests.rs"]
mod tests;

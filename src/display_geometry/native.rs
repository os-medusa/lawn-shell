// SPDX-License-Identifier: GPL-3.0-only
//! The existing Shell App's one native geometry adapter. Real Toolkit output
//! token/revision lifetimes are retained across the G1/barrier/G2 sequence.
//! The verified host must still supply the current cross-transport association,
//! wire owner/invalidation events and independent session/role authorization.
//! No Wayland connection, D-Bus owner, second loop, polling or implicit role
//! creation here. The advertised public instance/seat labels only correlate
//! observations; matching labels do not establish a trusted session.
use super::{
    GeometryRead, MAX_TEXT_BYTES, OutputRow,
    mapping::{
        FailureOutcome, GeometryGate, Inventory, LocalOutput, MappingPin, ReadFailure, ReadTicket,
        RoundtripTicket, Scope, Step,
    },
};
use gpui::{App, WaylandOutputRevision, WaylandOutputToken};
use lawn_toolkit::ui::native_output::OutputInventory;
use std::{future::Future, pin::Pin};

#[derive(PartialEq, Eq)]
struct Association {
    scope: Scope,
    instance: String,
    seat: String,
}

/// Barrier ticket and real output inventory are inseparable. Only this
/// adapter, after the current G1, can start and complete the request.
pub struct BarrierReceipt {
    ticket: RoundtripTicket,
    result: gpui::Result<OutputInventory>,
}
pub type NativeBarrier = Pin<Box<dyn Future<Output = BarrierReceipt>>>;

#[derive(Default)]
pub struct NativeGeometry {
    gate: GeometryGate,
    association: Option<Association>,
    #[cfg(feature = "native-frame-presentation")]
    supervised: Option<(Scope, gpui::LawnShellHostObservation)>,
    // Keep the real snapshot and exact G2 ticket, not just copied numeric
    // tokens. The gate owns all geometry state and mapping pins.
    retained: Option<Retained>,
}

// The sole sender lives exactly as long as the G1/barrier/G2 association.
// Dropping it wakes all windows, including when only the bus mapping changed.
struct Retained {
    second: ReadTicket,
    snapshot: OutputInventory,
    withdrawn: async_channel::Receiver<()>,
    _lifetime: async_channel::Sender<()>,
}

fn valid_label(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_TEXT_BYTES && !s.chars().any(char::is_control)
}

fn current_revision(cx: &App) -> Option<WaylandOutputRevision> {
    cx.wayland_output_revision()
        .filter(|revision| revision.is_current())
}

fn snapshot_current(snapshot: &OutputInventory, cx: &App) -> bool {
    current_revision(cx).as_ref() == Some(snapshot.revision())
        && snapshot
            .rows()
            .is_some_and(|rows| rows.iter().all(|row| row.target.is_live()))
}

impl NativeGeometry {
    /// Bind only the host's already independently verified current Scope;
    /// expected labels are the literal live correlation from the rendering
    /// connection. A caller may not derive Scope from public correlation
    /// labels or use this operation to authorize a role.
    pub fn bind_verified(&mut self, scope: Scope, instance: String, seat: String) -> bool {
        #[cfg(feature = "native-frame-presentation")]
        if self
            .supervised
            .as_ref()
            .is_some_and(|(bound, _)| *bound == scope)
        {
            // An ordinary binding cannot extend or replace a scoped mapping.
            return false;
        }
        self.bind_labels(scope, instance, seat)
    }

    /// For the supervised session owner only, after it has independently
    /// verified the bus publisher against this exact native manager. Capture
    /// the manager before G1: never upgrade an already retained mapping.
    #[cfg(feature = "native-frame-presentation")]
    pub fn bind_verified_supervised(
        &mut self,
        scope: Scope,
        instance: String,
        seat: String,
        host: &gpui::LawnShellHostObservation,
        cx: &App,
    ) -> bool {
        if self.association.is_some()
            || host.status() != Some(gpui::LawnShellHostStatus::Current)
            || crate::shell_modules::ShellModules::scoped_host_observation(cx)
                .ok()
                .as_ref()
                != Some(host)
            || !self.bind_labels(scope, instance, seat)
        {
            return false;
        }
        self.supervised = Some((scope, host.clone()));
        true
    }

    #[cfg(feature = "native-frame-presentation")]
    pub(crate) fn belongs_to(&self, scope: Scope, host: &gpui::LawnShellHostObservation) -> bool {
        self.current_scope(scope)
            && self.supervised.as_ref().is_some_and(|(original, manager)| {
                *original == scope
                    && manager == host
                    && host.status() == Some(gpui::LawnShellHostStatus::Current)
            })
    }

    fn bind_labels(&mut self, scope: Scope, instance: String, seat: String) -> bool {
        let next = Association {
            scope,
            instance,
            seat,
        };
        if let Some(current) = &self.association {
            if scope.generation < current.scope.generation {
                return false;
            }
            if scope.generation == current.scope.generation && current != &next {
                self.revoke(current.scope);
                return false;
            }
        }
        if !valid_label(&next.instance) || !valid_label(&next.seat) {
            // A contradictory newer association cannot leave an older
            // output mapping usable.
            // Retire the offered generation through the same gate so an
            // invalid association cannot later be revived under that token.
            if self.gate.bind(scope) {
                self.gate.revoke(scope);
            }
            self.association = None;
            self.retained = None;
            return false;
        }
        if !self.gate.bind(scope) {
            self.association = None;
            self.retained = None;
            return false;
        }
        if self.association.as_ref() != Some(&next) {
            self.retained = None;
            self.association = Some(next);
        }
        true
    }

    fn current_scope(&self, scope: Scope) -> bool {
        self.association.as_ref().is_some_and(|a| a.scope == scope)
    }

    fn read_matches(&self, ticket: ReadTicket, read: &GeometryRead) -> bool {
        self.association.as_ref().is_some_and(|a| {
            a.scope == ticket.scope()
                && (!read.available || (a.instance == read.instance && a.seat == read.seat))
        })
    }

    /// Transfer the exact observed transport event to this already-bound
    /// native gate. The owner supplies its monotonically allocated local
    /// event serial for StateChanged. Set interrupted if the transport
    /// canceled a G1, native barrier or G2 future. Even an already known
    /// hint must then retire that undeliverable pending ticket.
    #[cfg(feature = "dbus")]
    pub fn transport_changed(
        &mut self,
        scope: Scope,
        change: super::ordinary_transport::Change,
        event_serial: u64,
        interrupted: bool,
    ) -> bool {
        let changed = change.apply_to_gate(&mut self.gate, scope, event_serial, interrupted);
        if changed {
            self.retained = None;
            if change == super::ordinary_transport::Change::Retired {
                self.association = None;
            }
        }
        changed
    }

    pub fn revoke(&mut self, scope: Scope) -> bool {
        if !self.gate.revoke(scope) {
            return false;
        }
        self.association = None;
        self.retained = None;
        true
    }

    /// Both normal App quit and terminal host failure withdraw this association.
    pub(crate) fn retire(&mut self) {
        if let Some(current) = &self.association {
            self.revoke(current.scope);
        }
    }

    pub fn geometry_invalidated(&mut self, scope: Scope, revision: u64) -> bool {
        let changed = self.gate.geometry_invalidated(scope, revision);
        if changed || (revision == 0 && self.current_scope(scope)) {
            self.retained = None;
        }
        changed
    }

    pub fn configuration_changed(&mut self, scope: Scope, event: u64) -> bool {
        let changed = self.gate.configuration_changed(scope, event);
        if changed || (event == 0 && self.current_scope(scope)) {
            self.retained = None;
        }
        changed
    }

    pub fn malformed_current_hint(&mut self, scope: Scope) -> bool {
        let changed = self.gate.malformed_current_hint(scope);
        if changed {
            self.retained = None;
        }
        changed
    }

    /// Upon an actual host revision invalidation (including a completed
    /// inventory's invalidated() future), sample the current App stamp.
    /// A stale Scope cannot retire a newer association; no revision guessed.
    pub fn inventory_changed(&mut self, scope: Scope, cx: &App) -> bool {
        if !self.current_scope(scope) {
            return false;
        }
        let revision = current_revision(cx).map_or(0, |revision| revision.id());
        let changed = self.gate.inventory_changed(scope, revision);
        if changed || revision == 0 {
            self.retained = None;
        }
        changed
    }

    pub fn renew_demand(&mut self, scope: Scope, demand: u64) -> bool {
        self.gate.renew_demand(scope, demand)
    }

    pub fn begin_read(&mut self, scope: Scope, turn: u64) -> Option<ReadTicket> {
        self.gate.begin_read(scope, turn)
    }

    pub fn read_failed(
        &mut self,
        ticket: ReadTicket,
        failure: ReadFailure,
        turn: u64,
    ) -> FailureOutcome {
        let result = self.gate.read_failed(ticket, failure, turn);
        if result != FailureOutcome::Stale {
            self.retained = None;
        }
        result
    }

    fn reject_read<T>(&mut self, ticket: ReadTicket, turn: u64) -> Step<T> {
        if self.read_failed(ticket, ReadFailure::Other, turn) == FailureOutcome::Stale {
            Step::Stale
        } else {
            Step::Rejected
        }
    }

    fn reject_identity<T>(&mut self, ticket: ReadTicket, revision: u64) -> Step<T> {
        if !self.gate.identity_mismatch(ticket, revision) {
            return Step::Stale;
        }
        // A fresh independently verified association is required, not merely
        // another observation under the same session/owner generation.
        self.association = None;
        self.retained = None;
        Step::Rejected
    }

    /// Deliver the actual G1 wire reply from the current owner. Starting this
    /// future captures the barrier issued after that exact accepted G1.
    pub fn finish_first(
        &mut self,
        ticket: ReadTicket,
        read: GeometryRead,
        cx: &App,
    ) -> Step<NativeBarrier> {
        if !self.read_matches(ticket, &read) {
            return self.reject_identity(ticket, read.revision);
        }
        match self.gate.finish_first(ticket, read) {
            Step::Next(ticket) => {
                let barrier = OutputInventory::after_geometry_read(cx);
                Step::Next(Box::pin(async move {
                    BarrierReceipt {
                        ticket,
                        result: barrier.await,
                    }
                }))
            }
            Step::Stale => Step::Stale,
            Step::Withdrawn => Step::Withdrawn,
            Step::Incomplete => Step::Incomplete,
            Step::Rejected => Step::Rejected,
        }
    }

    /// The owner passes back the opaque real barrier receipt, not a
    /// user-constructed Inventory or a GPUI display ID.
    pub fn finish_roundtrip(
        &mut self,
        receipt: BarrierReceipt,
        turn: u64,
        cx: &App,
    ) -> Step<ReadTicket> {
        let BarrierReceipt { ticket, result } = receipt;
        let Ok(snapshot) = result else {
            return self.gate.roundtrip_failed(ticket, None);
        };
        if !snapshot_current(&snapshot, cx) {
            let newer = current_revision(cx)
                .filter(|revision| revision.id() > snapshot.revision().id())
                .map(|revision| revision.id());
            return self.gate.roundtrip_failed(ticket, newer);
        }
        let Some(rows) = snapshot.rows() else {
            return self.gate.roundtrip_failed(ticket, None);
        };
        let inventory = Inventory {
            revision: snapshot.revision().id(),
            complete: true,
            outputs: rows
                .iter()
                .map(|row| LocalOutput {
                    resource: row.target.id(),
                    name: Some(row.name.clone()),
                    done: true,
                })
                .collect(),
        };
        let result = self.gate.finish_roundtrip(ticket, inventory, turn);
        if let Step::Next(second) = result {
            let (_lifetime, withdrawn) = async_channel::bounded(1);
            self.retained = Some(Retained {
                second,
                snapshot,
                withdrawn,
                _lifetime,
            });
            Step::Next(second)
        } else {
            result
        }
    }

    pub fn finish_second(
        &mut self,
        ticket: ReadTicket,
        read: GeometryRead,
        turn: u64,
        cx: &App,
    ) -> Step<MappingPin> {
        if !self.read_matches(ticket, &read) {
            return self.reject_identity(ticket, read.revision);
        }
        let Some(retained) = self
            .retained
            .as_ref()
            .filter(|retained| retained.second == ticket)
        else {
            return self.reject_read(ticket, turn);
        };
        let snapshot = &retained.snapshot;
        // Even when the native snapshot became stale before its callback,
        // consume the exact G2 through the existing gate: this records the
        // source revision/positive withdrawal first and only then rejects a
        // stale mapping. Never pass the old retained stamp as current.
        let current = if snapshot_current(snapshot, cx) {
            snapshot.revision().id()
        } else {
            current_revision(cx)
                .filter(|revision| revision != snapshot.revision())
                .map_or(0, |revision| revision.id())
        };
        let result = self.gate.finish_second(ticket, read, current);
        if !matches!(result, Step::Next(_) | Step::Stale) {
            self.retained = None;
        }
        result
    }

    /// A host may wait for this exact native revision's invalidated() future.
    /// It must separately subscribe to its display-service/role/lifecycle
    /// invalidations and revoke all pending work on a context change.
    pub fn revision(&self, scope: Scope, cx: &App) -> Option<WaylandOutputRevision> {
        if !self.current_scope(scope) {
            return None;
        }
        current_revision(cx)
    }

    /// Resolve only the exact mapping pin and output incarnation, with the
    /// retained actual snapshot. No fallback to display index/name/primary.
    pub fn target(
        &self,
        pin: MappingPin,
        output_incarnation: u64,
        cx: &App,
    ) -> Option<NativeTarget<'_>> {
        let retained = self.retained.as_ref()?;
        let snapshot = &retained.snapshot;
        if !snapshot_current(snapshot, cx) {
            return None;
        }
        let mapping = self.gate.mapping(pin.scope(), snapshot.revision().id())?;
        if mapping.pin() != pin {
            return None;
        }
        let (row, resource) = mapping
            .outputs()
            .find(|(row, _)| row.incarnation == output_incarnation)?;
        let native = snapshot
            .rows()?
            .iter()
            .find(|target| target.target.id() == resource && target.target.is_live())?;
        Some(NativeTarget {
            row,
            resource: &native.target,
            revision: snapshot.revision(),
            withdrawn: &retained.withdrawn,
        })
    }
}

/// A borrowed advisory geometry/target pair, never role admission. The
/// actual native target token and revision are kept together, without
/// exposing a recyclable display ID or an automatic-placement fallback.
/// The eventual real host must own cancellation and retirement for any
/// queued native role request; this adapter does not open windows.
pub struct NativeTarget<'a> {
    row: &'a OutputRow,
    resource: &'a WaylandOutputToken,
    revision: &'a WaylandOutputRevision,
    withdrawn: &'a async_channel::Receiver<()>,
}

impl NativeTarget<'_> {
    /// Ends on withdrawal of this exact retained geometry mapping, even if
    /// the Wayland inventory revision itself is unchanged.
    pub(crate) fn mapping_withdrawn(&self) -> async_channel::Receiver<()> {
        self.withdrawn.clone()
    }

    /// Verbatim source logical row, including primary flag and exact geometry.
    pub fn row(&self) -> &OutputRow {
        self.row
    }

    /// Exact borrowed native target and revision retained through G2.
    pub fn native_identity(&self) -> (&WaylandOutputToken, &WaylandOutputRevision) {
        (self.resource, self.revision)
    }
}

#[cfg(all(test, feature = "native-frame-presentation"))]
mod supervised_binding_tests {
    use super::*;
    use gpui::{LawnShellHostStatus, WaylandConnectionRoute, WaylandLifetimeOwner};

    #[test]
    fn an_ordinary_scope_or_replacement_manager_cannot_use_a_scoped_mapping() {
        let scope = Scope {
            generation: 1,
            session: 1,
            dbus_owner: 1,
            wayland_connection: 1,
        };
        let mut geometry = NativeGeometry::default();
        assert!(geometry.bind_verified(scope, "one".into(), "seat0".into()));
        let transport = WaylandLifetimeOwner::default();
        let renderer =
            transport.connection_with_route(|| true, Some(WaylandConnectionRoute::InheritedSocket));
        let mut old = WaylandLifetimeOwner::default();
        let first = old.lawn_shell_host(&renderer, LawnShellHostStatus::Current, || true);
        assert!(!geometry.belongs_to(scope, &first));
        geometry.supervised = Some((scope, first.clone()));
        assert!(geometry.belongs_to(scope, &first));
        assert!(!geometry.bind_verified(scope, "one".into(), "seat0".into()));
        let next = WaylandLifetimeOwner::default();
        let other = next.lawn_shell_host(&renderer, LawnShellHostStatus::Current, || true);
        assert!(!geometry.belongs_to(scope, &other));
        drop(old.retire());
        assert!(!geometry.belongs_to(scope, &first));
        assert!(!geometry.belongs_to(scope, &other));
        assert!(geometry.revoke(scope));
        assert!(!geometry.belongs_to(scope, &first));
    }
}

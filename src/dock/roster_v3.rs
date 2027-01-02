// SPDX-License-Identifier: GPL-3.0-only
//! Pure local validator for develop 5757c9f54384757bef04885754a2164df63c7f91:
//! protocols/lawn-toplevel-task-v1.xml (v3) and
//! src/wayland/protocols/toplevel_task_roster.rs. Protocol attribution:
//! Copyright 2026 Lawn contributors, BSD-3-Clause.
//! The verified host supplies existing manager/list/extension incarnations
//! from its own admitted Wayland connection. This module creates no objects,
//! grants, activation, connection, timer or protocol transport. All row
//! raw strings are checked and dropped, never logged or persisted. The strict
//! detached validator only confirms an actual empty roster; the admitted native
//! consumer may retain bounded advisory display metadata with exact task IDs.
//! Declared app_id and installed_app_id alone never establish installed association.
use super::model::{DockModel, MAX_TASKS, RefreshTicket, Scope, Task, TaskId, app_id};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicU64, Ordering},
};

const MAX_ROW_WIRE_BYTES: usize = 4096;
const KNOWN_FLAGS: u32 = 0xff;
static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);

/// Local monotonically assigned nonreused host incarnations, NOT raw
/// Wayland object IDs. generation advances on an actual route replacement.
/// compositor_owner
/// identifies the lifetime of the server's owner-scoped roster revision.
/// A different compositor owner requires a fresh authenticated Dock scope.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Context {
    pub scope: Scope,
    pub generation: u64,
    pub compositor_owner: u64,
    pub manager: u64,
    pub list: u64,
}
impl Context {
    fn valid(self) -> bool {
        self.scope.connection != 0
            && self.scope.session != 0
            && self.scope.epoch != 0
            && self.generation != 0
            && self.compositor_owner != 0
            && self.manager != 0
            && self.list != 0
    }
}

/// One live existing extension on this list; no ID is derived from labels.
/// handle/task are nonreused local incarnation tokens from the host's actual
/// object lifetime table, and binding is its already-mapped local task ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Extension {
    pub handle: u64,
    pub task: u64,
    pub binding: TaskId,
}

/// Complete base inventory from the exact active list after its round-trip,
/// plus current live extensions. Keep both directions so a missing extension
/// cannot be silently omitted and transformed into a verified empty roster.
#[derive(Clone, Default)]
pub struct Inventory {
    /// Actual completed current base-inventory round trip, not inferred from an empty vector.
    pub complete: bool,
    pub handles: Vec<u64>,
    pub extensions: Vec<Extension>,
}
fn inventory_map(context: Context, inventory: &Inventory) -> Option<BTreeMap<u64, Extension>> {
    if !inventory.complete
        || inventory.handles.len() > MAX_TASKS
        || inventory.extensions.len() != inventory.handles.len()
    {
        return None;
    }
    let mut handles = BTreeSet::new();
    let mut tasks = BTreeSet::new();
    let mut bindings = BTreeSet::new();
    let mut map = BTreeMap::new();
    for &handle in &inventory.handles {
        if handle == 0 || !handles.insert(handle) {
            return None;
        }
    }
    for &extension in &inventory.extensions {
        if extension.task == 0
            || extension.binding.scope != context.scope
            || extension.binding.binding == 0
            || !handles.contains(&extension.handle)
            || !tasks.insert(extension.task)
            || !bindings.insert(extension.binding.binding)
            || map.insert(extension.handle, extension).is_some()
        {
            return None;
        }
    }
    (map.len() == handles.len()).then_some(map)
}

/// Local request token captured by the current manager event handler.
/// The cookie itself is not authority. We choose nonzero strictly increasing
/// cookies for each local manager incarnation to prevent late-cookie ABA;
/// that is client hygiene, not an additional XML requirement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequestPin {
    owner: u64,
    serial: u64,
    context: Context,
    cookie: u32,
}
impl RequestPin {
    pub fn context(self) -> Context {
        self.context
    }
    pub fn cookie(self) -> u32 {
        self.cookie
    }
}

/// Existing decoded event fields. Deliberately no Debug/Serialize/Display:
/// strings may contain private window metadata. Only the native projection
/// retains bounded local display fields, never raw transport data.
pub struct Row {
    pub handle: u64,
    pub task: u64,
    pub identifier: String,
    pub title: String,
    pub app_id: String,
    pub flags: u32,
    pub desk: u32,
    pub output: String,
    pub installed_app_id: String,
}
fn row_fits_wire(strings: [&str; 5]) -> bool {
    // Source wire formula: header, five uint/object words and five string
    // lengths, plus each UTF-8 NUL-terminated string padded to four bytes.
    let mut size = 48usize;
    for value in strings {
        if value.as_bytes().contains(&0) {
            return false;
        }
        let Some(padded) = value.len().checked_add(4).map(|n| n & !3) else {
            return false;
        };
        let Some(total) = size.checked_add(padded) else {
            return false;
        };
        size = total;
    }
    size <= MAX_ROW_WIRE_BYTES
}
fn revision(hi: u32, lo: u32) -> u64 {
    (u64::from(hi) << 32) | u64::from(lo)
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Start {
    Request(RequestPin),
    /// Exact current scope invalidated; no request can be formed.
    Unavailable,
    /// Stale/invalid route or cookie, or model did not admit this refresh.
    Ignored,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    Accepted,
    Malformed,
    Ignored,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Done {
    ConfirmedEmpty {
        revision: u64,
    },
    /// Structurally valid observation but not usable as canonical tasks.
    /// Counts only: no title, path, app_id, output, or action information.
    CompleteInert {
        revision: u64,
        rows: u32,
        unresolved: u32,
    },
    /// Exact complete native inventory with advisory grouping only.
    Observed {
        revision: u64,
        rows: u32,
    },
    Incomplete,
    Retired,
    Malformed,
    Ignored,
}
struct Begin {
    revision: u64,
    count: u32,
}
struct Pending {
    pin: RequestPin,
    ticket: RefreshTicket,
    expected: BTreeMap<u64, Extension>,
    begin: Option<Begin>,
    seen: BTreeSet<u64>,
    unresolved: u32,
    observed: Vec<Task>,
}

/// Single foreground local validator. Host keeps one incarnation alive per
/// route lifecycle, routes actual manager/list/cookie events to their saved
/// RequestPin, and calls start immediately on relevant ordinary notifications
/// before sending/coalescing a new one-shot request. A rejected start or
/// cookie exhaustion does not grant permission: the actual host must
/// withhold dispatch and replace/withdraw its admitted scope as needed.
/// No native action authority.
pub struct RosterV3 {
    owner: u64,
    serial: u64,
    context: Option<Context>,
    cookie_high: u32,
    revision_high: u64,
    pending: Option<Pending>,
    advisory_scope: Option<Scope>,
}
impl Default for RosterV3 {
    fn default() -> Self {
        Self {
            owner: NEXT_OWNER
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
                .unwrap_or(0),
            serial: 0,
            context: None,
            cookie_high: 0,
            revision_high: 0,
            pending: None,
            advisory_scope: None,
        }
    }
}
impl RosterV3 {
    /// Choose the visual-only association policy for an exact newly admitted
    /// scope. The coordinator retains this reducer and all high-water marks;
    /// changing scope never resets request or native inventory identity.
    pub(super) fn set_advisory_scope(&mut self, scope: Option<Scope>) {
        self.advisory_scope = scope;
    }

    fn current_pin(&self, model: &DockModel, pin: RequestPin) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| p.pin == pin && model.owns_pending(p.ticket))
    }

    /// Drop the exact retired scope's captured inventory after the model
    /// withdraws/replaces it. Context, cookie, serial and revision high-water
    /// are retained: no stale route can reopen through a local reset.
    pub(super) fn forget_scope(&mut self, scope: Scope) {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.pin.context.scope == scope)
        {
            self.pending = None;
        }
    }

    /// The verified host has observed a relevant change on the exact current
    /// route but cannot form another request. Invalidate the current model
    /// and discard the pending inventory; never let mismatching old contexts
    /// revoke a successor.
    pub(super) fn invalidate_current(&mut self, model: &mut DockModel, context: Context) -> bool {
        if self.context != Some(context) {
            return false;
        }
        self.forget_scope(context.scope);
        model
            .refresh(context.scope)
            .is_some_and(|ticket| model.fail_refresh(ticket))
    }

    /// Invalidate old local task results before attempting to form a new
    /// coherent observation. The host may coalesce repeated notifications
    /// and send only the latest accepted request. Invalid base inventory
    /// consumes the exact refresh as unavailable, not confirmed empty.
    pub fn start(
        &mut self,
        model: &mut DockModel,
        context: Context,
        cookie: u32,
        inventory: &Inventory,
    ) -> Start {
        if !context.valid() || cookie == 0 {
            return Start::Ignored;
        }
        let mut owner_changed = false;
        if let Some(old) = self.context {
            if context.generation < old.generation
                || (context.generation == old.generation && context != old)
                || context.compositor_owner < old.compositor_owner
                || context.manager < old.manager
                || context.list < old.list
                || (context.compositor_owner != old.compositor_owner
                    && (context.scope == old.scope
                        || context.manager == old.manager
                        || context.list == old.list))
            {
                return Start::Ignored;
            }
            owner_changed = context.compositor_owner != old.compositor_owner;
            let manager_changed = owner_changed || context.manager != old.manager;
            if !manager_changed && cookie <= self.cookie_high {
                return Start::Ignored;
            }
        }
        let Some(ticket) = model.refresh(context.scope) else {
            return Start::Ignored;
        };
        self.pending = None;
        self.context = Some(context);
        self.cookie_high = cookie;
        if owner_changed {
            self.revision_high = 0;
        }
        let Some(serial) = self.serial.checked_add(1).filter(|_| self.owner != 0) else {
            model.fail_refresh(ticket);
            return Start::Unavailable;
        };
        self.serial = serial;
        let Some(expected) = inventory_map(context, inventory) else {
            model.fail_refresh(ticket);
            return Start::Unavailable;
        };
        let pin = RequestPin {
            owner: self.owner,
            serial,
            context,
            cookie,
        };
        self.pending = Some(Pending {
            pin,
            ticket,
            expected,
            begin: None,
            seen: BTreeSet::new(),
            unresolved: 0,
            observed: Vec::new(),
        });
        Start::Request(pin)
    }

    /// Current matching begin only; a count must exactly cover the captured
    /// active handle inventory and the nonzero revision must increase within
    /// the compositor owner lifetime. No list-wide authority is inferred.
    pub fn begin(
        &mut self,
        model: &mut DockModel,
        pin: RequestPin,
        cookie: u32,
        hi: u32,
        lo: u32,
        count: u32,
    ) -> Step {
        if !self.current_pin(model, pin) || cookie != pin.cookie {
            return Step::Ignored;
        }
        let rev = revision(hi, lo);
        let p = self.pending.as_ref().unwrap();
        if p.begin.is_some()
            || rev == 0
            || rev <= self.revision_high
            || usize::try_from(count).ok() != Some(p.expected.len())
        {
            return self.reject_current(model);
        }
        self.pending.as_mut().unwrap().begin = Some(Begin {
            revision: rev,
            count,
        });
        Step::Accepted
    }

    /// The host additionally supplies the exact still-live extension for
    /// this event, or None on closure/rebinding. Never use raw object IDs,
    /// arbitrary labels or an app_id/title guess to construct the binding.
    pub fn row(
        &mut self,
        model: &mut DockModel,
        pin: RequestPin,
        cookie: u32,
        row: Row,
        live: Option<Extension>,
    ) -> Step {
        if !self.current_pin(model, pin) || cookie != pin.cookie {
            return Step::Ignored;
        }
        let p = self.pending.as_ref().unwrap();
        let Some(begin) = &p.begin else {
            return self.reject_current(model);
        };
        let exact_live = p
            .expected
            .get(&row.handle)
            .is_some_and(|expected| Some(*expected) == live && expected.task == row.task);
        if !exact_live
            || p.seen.contains(&row.handle)
            || p.seen.len() >= begin.count as usize
            || row.flags & !KNOWN_FLAGS != 0
            || !row_fits_wire([
                &row.identifier,
                &row.title,
                &row.app_id,
                &row.output,
                &row.installed_app_id,
            ])
        {
            return self.reject_current(model);
        }
        let p = self.pending.as_mut().unwrap();
        p.seen.insert(row.handle);
        if row.installed_app_id.is_empty() {
            p.unresolved += 1;
        }
        if self.advisory_scope == Some(pin.context.scope) {
            // The exact live binding was independently validated above.
            if let Some(extension) = live {
                p.observed.push(observe_task(extension.binding, &row));
            }
        }
        // Neither metadata strings nor flags, desk and output are action
        // identities. TaskId comes solely from the exact mapped extension.
        Step::Accepted
    }

    /// Exact terminal response. Recheck full current inventory at done,
    /// including an actual complete empty inventory, and consume the local
    /// model ticket only once. Positive successful wire revision advances
    /// even when canonical association prevents applying the observation.
    #[allow(
        clippy::too_many_arguments,
        reason = "Exact existing XML done fields and current local inventory witness"
    )]
    pub fn done(
        &mut self,
        model: &mut DockModel,
        pin: RequestPin,
        cookie: u32,
        hi: u32,
        lo: u32,
        status: u32,
        current: &Inventory,
    ) -> Done {
        if !self.current_pin(model, pin) || cookie != pin.cookie {
            return Done::Ignored;
        }
        let p = self.pending.take().unwrap();
        let rev = revision(hi, lo);
        let result = match (status, p.begin.as_ref()) {
            (1, None) if rev == 0 && p.seen.is_empty() => Done::Incomplete,
            (2, None) if rev == 0 && p.seen.is_empty() => Done::Retired,
            (0, Some(begin))
                if rev == begin.revision
                    && rev > self.revision_high
                    && p.seen.len() == begin.count as usize
                    && inventory_map(pin.context, current).as_ref() == Some(&p.expected) =>
            {
                // This pinned compositor never supplies installed association.
                // A future nonempty field alone still does not attest the
                // shared catalog relation. The native route keeps exact task
                // operations separate from advisory grouping and launch.
                self.revision_high = rev;
                if begin.count == 0 {
                    if !model.complete_refresh(p.ticket, rev, Vec::new()) {
                        return Done::Ignored;
                    }
                    return Done::ConfirmedEmpty { revision: rev };
                }
                if self.advisory_scope == Some(pin.context.scope) {
                    if p.observed.len() != begin.count as usize
                        || !model.complete_advisory_refresh(p.ticket, rev, p.observed)
                    {
                        // Consume the exact pending ticket if it still exists.
                        model.fail_refresh(p.ticket);
                        return Done::Malformed;
                    }
                    return Done::Observed {
                        revision: rev,
                        rows: begin.count,
                    };
                }
                if !model.fail_refresh(p.ticket) {
                    return Done::Ignored;
                }
                return Done::CompleteInert {
                    revision: rev,
                    rows: begin.count,
                    unresolved: p.unresolved,
                };
            }
            _ => Done::Malformed,
        };
        if model.fail_refresh(p.ticket) {
            result
        } else {
            Done::Ignored
        }
    }

    /// Retire only this exact current outstanding request on relevant live
    /// change/loss before the host issues its next current observation.
    /// For already-completed observations start is the synchronous refresh
    /// boundary; actual native owner withdrawal remains the host's job.
    pub fn retire_pending(&mut self, model: &mut DockModel, pin: RequestPin) -> bool {
        if !self.current_pin(model, pin) {
            return false;
        }
        let p = self.pending.take().unwrap();
        model.fail_refresh(p.ticket)
    }

    fn reject_current(&mut self, model: &mut DockModel) -> Step {
        let p = self.pending.take().unwrap();
        if model.fail_refresh(p.ticket) {
            Step::Malformed
        } else {
            Step::Ignored
        }
    }
}

// Source grouping convention: lawn-dock c4d265c src/lib.rs desktop_id.
// A suffix is useful for advisory UI grouping only, and accepted catalog
// keys explicitly exclude path aliases; never authorize launch or dispatch
// from this string. Preserve an unmatched exact task with an empty hint.
fn advisory_key(declared: &str) -> String {
    if declared.is_empty() || declared.contains(['/', '\\']) {
        return String::new();
    }
    let key = if declared.ends_with(".desktop") {
        declared.to_owned()
    } else {
        format!("{declared}.desktop")
    };
    if app_id(&key) {
        key
    } else {
        String::new()
    }
}

fn display_title(declared: &str) -> String {
    // Only display text is bounded; never truncate or rewrite task identity.
    let mut title = String::new();
    for c in declared.chars() {
        if c.is_control() {
            continue;
        }
        if title.len() + c.len_utf8() > 512 {
            break;
        }
        title.push(c);
    }
    title
}

fn observe_task(id: TaskId, row: &Row) -> Task {
    let has = |mask| row.flags & mask != 0;
    Task {
        id,
        app: advisory_key(&row.app_id),
        title: display_title(&row.title),
        active: has(1),
        minimized: has(2),
        hidden: has(4),
        other_workspace: has(8),
        closeable: has(128),
    }
}

#[cfg(test)]
#[path = "roster_v3_tests.rs"]
mod tests;

// SPDX-License-Identifier: GPL-3.0-only
//! Transactional local drag owner adapted from lawn-launcher
//! 543924e46a8a50b5faa59fe6758534d07fefe81b src/ui.rs drag_target,
//! update_drag, reorder_to, drag_timeout and drop_active.
//! Native pointer capture, painted hit-testing and session authorization are
//! host facts. This layer neither creates those facts nor persists structure.
use super::{
    drag::{DragTiming, DropTarget, TimedAction},
    launch::ViewPin,
    menu::Scope,
    model::{Model, Row},
};
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ticket {
    owner: u64,
    serial: u64,
}
pub struct Frame<'a> {
    pub pin: ViewPin,
    pub scope: &'a Scope,
    pub visible: &'a [String],
}
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Effect {
    #[default]
    None,
    Reflow,
    Page(i8),
    Committed {
        merged: Option<String>,
    },
    RolledBack,
}
struct Active {
    ticket: Ticket,
    pin: ViewPin,
    scope: Scope,
    id: String,
    timing: DragTiming,
    needs_new_frame: bool,
}
static NEXT_DRAG_OWNER: AtomicU64 = AtomicU64::new(1);
pub struct DragSession {
    owner: u64,
    high: u64,
    active: Option<Active>,
}
impl Default for DragSession {
    fn default() -> Self {
        let owner = NEXT_DRAG_OWNER
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .unwrap_or(0);
        Self {
            owner,
            high: 0,
            active: None,
        }
    }
}
fn rows(model: &Model, scope: &Scope) -> Vec<Row> {
    match scope {
        Scope::Root => model.visible_rows(),
        Scope::Folder(id) => model
            .row(id)
            .filter(Row::is_folder)
            .map_or_else(Vec::new, |r| r.children),
    }
}
fn has_row(model: &Model, f: &Frame<'_>, id: &str) -> bool {
    f.visible.iter().any(|r| r == id) && rows(model, f.scope).iter().any(|r| r.id == id)
}
fn valid_pin(p: ViewPin) -> bool {
    p.context.authority != 0
        && p.context.session != 0
        && p.context.output != 0
        && p.context_revision != 0
        && p.catalog != 0
        && p.frame != 0
}
fn valid_frame(f: &Frame<'_>) -> bool {
    valid_pin(f.pin)
        && f.visible.len() <= 4096
        && f.visible
            .iter()
            .all(|id| !id.is_empty() && id.len() <= 4096 && !id.chars().any(char::is_control))
        && f.visible.iter().collect::<BTreeSet<_>>().len() == f.visible.len()
}
fn same_owner(a: ViewPin, b: ViewPin) -> bool {
    a.context == b.context && a.context_revision == b.context_revision && a.catalog == b.catalog
}
fn source_current(model: &Model, a: &Active) -> bool {
    match &a.scope {
        Scope::Root => model.row(&a.id).is_some() && model.folder_of(&a.id).is_none(),
        Scope::Folder(parent) => {
            model.app(&a.id).is_some() && model.folder_of(&a.id) == Some(parent.as_str())
        }
    }
}
fn target_current(model: &Model, a: &Active, f: &Frame<'_>, target: &DropTarget) -> bool {
    match target {
        DropTarget::Reorder(id) => id != &a.id && has_row(model, f, id),
        DropTarget::Merge(id) => {
            f.scope == &Scope::Root
                && model.app(&a.id).is_some()
                && id != &a.id
                && has_row(model, f, id)
        }
        DropTarget::Edge(side) => matches!(*side, -1 | 1),
        DropTarget::Outside | DropTarget::Empty => true,
    }
}
fn reorder(model: &mut Model, a: &Active, target: &str) -> bool {
    let list = rows(model, &a.scope);
    let Some(from) = list.iter().position(|r| r.id == a.id) else {
        return false;
    };
    let Some(to) = list.iter().position(|r| r.id == target) else {
        return false;
    };
    if from == to {
        return false;
    }
    let before = if from < to {
        list.get(to + 1)
    } else {
        list.get(to)
    }
    .map(|r| r.id.as_str());
    model.reorder(&a.id, before)
}
impl DragSession {
    pub fn begin(&mut self, model: &mut Model, f: &Frame<'_>, id: &str) -> Option<Ticket> {
        if self.owner == 0
            || self.active.is_some()
            || model.filtered()
            || !valid_frame(f)
            || !has_row(model, f, id)
        {
            return None;
        }
        let ticket = Ticket {
            owner: self.owner,
            serial: self.high.checked_add(1)?,
        };
        let a = Active {
            ticket,
            pin: f.pin,
            scope: f.scope.clone(),
            id: id.into(),
            timing: DragTiming::default(),
            needs_new_frame: false,
        };
        if !source_current(model, &a) || !model.begin_reorder() {
            return None;
        }
        self.high = ticket.serial;
        self.active = Some(a);
        Some(ticket)
    }
    pub fn deadline(&self, ticket: Ticket) -> Option<Instant> {
        self.active
            .as_ref()
            .filter(|a| a.ticket == ticket && !a.needs_new_frame)?
            .timing
            .deadline()
    }
    /// Native context loss, lock, output/owner replacement or lost pointer
    /// capture must revoke immediately. Rollback preserves concurrent badges
    /// and favorites via Model::end_reorder, never writes disk.
    pub fn revoke(&mut self, model: &mut Model) -> Effect {
        if self.active.take().is_some() {
            model.end_reorder(false);
            Effect::RolledBack
        } else {
            Effect::None
        }
    }
    pub fn cancel(&mut self, model: &mut Model, ticket: Ticket) -> Effect {
        if self.active.as_ref().is_some_and(|a| a.ticket == ticket) {
            self.revoke(model)
        } else {
            Effect::None
        }
    }
    fn prepare(
        &mut self,
        model: &mut Model,
        ticket: Ticket,
        f: &Frame<'_>,
    ) -> Result<&mut Active, Effect> {
        let Some(a) = self.active.as_ref().filter(|a| a.ticket == ticket) else {
            return Err(Effect::None);
        };
        if !valid_frame(f)
            || !same_owner(a.pin, f.pin)
            || model.filtered()
            || !source_current(model, a)
            || !model.has_active_reorder()
        {
            return Err(self.revoke(model));
        }
        if f.pin.frame < a.pin.frame
            || f.scope != &a.scope
            || (a.needs_new_frame && f.pin.frame == a.pin.frame)
        {
            return Err(Effect::None);
        }
        let a = self.active.as_mut().expect("active retained");
        if f.pin.frame > a.pin.frame {
            a.pin = f.pin;
            a.needs_new_frame = false;
            // Preserve the exact hover target/deadline across its own reflow.
            // A changed painted target is revalidated by motion/tick/drop;
            // rearming the same completed hover would move the row twice.
        }
        Ok(a)
    }
    pub fn motion(
        &mut self,
        model: &mut Model,
        ticket: Ticket,
        f: &Frame<'_>,
        target: DropTarget,
        now: Instant,
    ) -> Effect {
        let a = match self.prepare(model, ticket, f) {
            Ok(a) => a,
            Err(e) => return e,
        };
        if !target_current(model, a, f, &target) {
            a.timing.clear();
            return Effect::None;
        }
        a.timing.update(target, now);
        Effect::None
    }
    /// Revalidate the currently painted target at timer fire; a changed
    /// target re-arms rather than replaying the previous hover.
    pub fn tick(
        &mut self,
        model: &mut Model,
        ticket: Ticket,
        f: &Frame<'_>,
        target: DropTarget,
        now: Instant,
        settling: bool,
    ) -> Effect {
        let a = match self.prepare(model, ticket, f) {
            Ok(a) => a,
            Err(e) => return e,
        };
        if !target_current(model, a, f, &target) {
            a.timing.clear();
            return Effect::None;
        }
        if a.timing.update(target, now) {
            return Effect::None;
        }
        match a.timing.tick(now, settling) {
            Some(TimedAction::Reorder(id)) if reorder(model, a, &id) => {
                a.needs_new_frame = true;
                Effect::Reflow
            }
            Some(TimedAction::Page(side)) => {
                a.needs_new_frame = true;
                Effect::Page(side)
            }
            _ => Effect::None,
        }
    }
    /// Host invokes only when the actual captured pointer has crossed the
    /// currently painted folder panel edge. Requires new root frame before
    /// any next target can be considered.
    pub fn detach(&mut self, model: &mut Model, ticket: Ticket, f: &Frame<'_>) -> Effect {
        let a = match self.prepare(model, ticket, f) {
            Ok(a) => a,
            Err(e) => return e,
        };
        if !matches!(a.scope, Scope::Folder(_)) || !model.remove_from_folder(&a.id) {
            return Effect::None;
        }
        a.scope = Scope::Root;
        a.timing.clear();
        a.needs_new_frame = true;
        Effect::Reflow
    }
    /// Explicit current drop gates merge. Reorder only if hover is still
    /// pending; previously completed timed reorder is not performed twice.
    /// Unknown target fails closed; outside rolls back the entire gesture.
    pub fn drop_at(
        &mut self,
        model: &mut Model,
        ticket: Ticket,
        f: &Frame<'_>,
        target: DropTarget,
        now: Instant,
        folder_base: &str,
    ) -> Effect {
        let a = match self.prepare(model, ticket, f) {
            Ok(a) => a,
            Err(e) => return e,
        };
        if !target_current(model, a, f, &target) || target == DropTarget::Outside {
            return self.revoke(model);
        }
        a.timing.update(target.clone(), now);
        let merged = match target {
            DropTarget::Merge(id) => {
                let name = model.new_folder_name(folder_base);
                let Some(merged) = model.merge_named(&a.id, &id, &name) else {
                    return self.revoke(model);
                };
                Some(merged)
            }
            DropTarget::Reorder(id) => {
                if a.timing.deadline().is_some() {
                    reorder(model, a, &id);
                }
                None
            }
            _ => None,
        };
        self.active = None;
        model.end_reorder(true);
        Effect::Committed { merged }
    }
}
#[cfg(test)]
#[path = "drag_session_tests.rs"]
mod tests;

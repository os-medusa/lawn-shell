// SPDX-License-Identifier: GPL-3.0-only
//! Local Launcher search draft and navigation transaction.
//! Source lawn-launcher 543924e46a8a50b5faa59fe6758534d07fefe81b
//! src/ui.rs::new (150ms debounce), apply_query/flush_query/select_category,
//! which explicitly note the lost-drag-query and same-category TODOs.
//! Exact host frame/input facts are required; no native admission, launch,
//! persistence, polling thread or wall clock is provided here.
use super::{
    launch::ViewPin,
    model::{ALL, Model, Row},
    navigation::{Navigation, StableSelection},
};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
pub const DEBOUNCE: Duration = Duration::from_millis(150);
const MAX_QUERY: usize = 4096;
static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Scope {
    Root,
    Drag,
    Covered,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Frame {
    pub pin: ViewPin,
    pub scope: Scope,
    pub category: String,
    pub query: String,
    pub page: usize,
    pub capacity: usize,
    pub selected: Option<String>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ticket {
    owner: u64,
    serial: u64,
}
struct SearchOrigin {
    pin: ViewPin,
    category: String,
    expected_query: String,
    page: usize,
    selected: Option<String>,
}
impl SearchOrigin {
    fn matches(&self, f: &Frame) -> bool {
        self.pin.context == f.pin.context
            && self.pin.context_revision == f.pin.context_revision
            && self.pin.catalog == f.pin.catalog
            && self.category == f.category
            && self.expected_query == f.query
    }
    fn restore(self, nav: &mut Navigation, rows: &[Row], capacity: usize) {
        if nav.page == self.page
            && let Some(id) = self.selected
        {
            nav.selected = rows
                .iter()
                .position(|r| r.id == id)
                .filter(|i| i / capacity == nav.page);
        }
    }
}
struct Draft {
    ticket: Ticket,
    text: String,
    deadline: Instant,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Waiting,
    Changed,
    Unchanged,
    Stale,
}
pub struct SearchSession {
    owner: u64,
    high: u64,
    sequence: u64,
    last: Option<Instant>,
    current: Option<Frame>,
    awaiting_projection: Option<Frame>,
    draft: Option<Draft>,
    composing: bool,
    origin: Option<SearchOrigin>,
}
impl Default for SearchSession {
    fn default() -> Self {
        Self {
            owner: NEXT_OWNER
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
                .unwrap_or(0),
            high: 0,
            sequence: 0,
            last: None,
            current: None,
            awaiting_projection: None,
            draft: None,
            composing: false,
            origin: None,
        }
    }
}
fn valid(f: &Frame) -> bool {
    f.pin.context.authority != 0
        && f.pin.context.session != 0
        && f.pin.context.output != 0
        && f.pin.context_revision != 0
        && f.pin.catalog != 0
        && f.pin.frame != 0
        && (1..=4096).contains(&f.capacity)
        && f.page <= 4096
        && !f.category.is_empty()
        && f.category.len() <= 128
        && f.query.len() <= MAX_QUERY
        && f.selected
            .as_ref()
            .is_none_or(|id| !id.is_empty() && id.len() <= MAX_QUERY)
}
fn same_route(old: &Frame, new: &Frame) -> bool {
    old.pin.context == new.pin.context
        && old.pin.context_revision == new.pin.context_revision
        && old.pin.catalog == new.pin.catalog
        && old.category == new.category
        && old.query == new.query
        && old.scope != Scope::Covered
        && new.scope != Scope::Covered
}
impl SearchSession {
    fn clock(&mut self, now: Instant) -> bool {
        if self.last.is_some_and(|last| now < last) {
            self.revoke();
            return false;
        }
        self.last = Some(now);
        true
    }
    pub fn revoke(&mut self) {
        self.current = None;
        self.awaiting_projection = None;
        self.draft = None;
        self.composing = false;
        self.origin = None;
    }
    /// A stale view's local release cannot revoke a replacement frame owned
    /// by the same durable SearchSession. Actual native lifecycle still
    /// belongs to the host, which may call unconditional revoke on its own
    /// authority loss.
    pub fn revoke_exact(&mut self, frame: &Frame) -> bool {
        if self.current.as_ref() != Some(frame) && self.awaiting_projection.as_ref() != Some(frame)
        {
            return false;
        }
        self.revoke();
        true
    }
    /// Only a newer exact frame can legitimately change scope, selection or
    /// projected search. A same-route drag reflow retains the committed
    /// text; loss of route, catalog, category/query baseline, or covering UI
    /// clears it. Contradictory same-frame observation cannot revive.
    pub fn observe(&mut self, frame: Frame, now: Instant) -> bool {
        if frame.pin.frame < self.high {
            return false;
        }
        if !self.clock(now) {
            return false;
        }
        if frame.pin.frame == self.high {
            if self.current.as_ref() == Some(&frame) {
                return true;
            }
            // The previous exact frame can still be rendered after our
            // local commit, before the owner projects the new model. It
            // remains inert, but does not destroy the proven search origin.
            if self.awaiting_projection.as_ref() == Some(&frame) {
                return false;
            }
            self.revoke();
            return false;
        }
        self.high = frame.pin.frame;
        if !valid(&frame) {
            self.revoke();
            return false;
        }
        if !self
            .current
            .as_ref()
            .is_some_and(|old| same_route(old, &frame))
        {
            self.draft = None;
            self.composing = false;
        }
        if self
            .origin
            .as_ref()
            .is_some_and(|origin| !origin.matches(&frame) || frame.scope == Scope::Covered)
        {
            self.origin = None;
        }
        self.awaiting_projection = None;
        self.current = Some(frame);
        true
    }
    fn exact(&self, frame: &Frame) -> bool {
        self.current.as_ref() == Some(frame)
    }
    /// Committed local input, not a partial IME edit. Preserve the latest
    /// exact accepted text while a drag prevents model mutation. Timers
    /// own a ticket, not a value or positional selection.
    pub fn edit(
        &mut self,
        frame: &Frame,
        text: &str,
        composing: bool,
        now: Instant,
    ) -> Option<Ticket> {
        if !self.exact(frame)
            || !self.clock(now)
            || frame.scope == Scope::Covered
            || self.owner == 0
        {
            return None;
        }
        self.composing = composing;
        if composing {
            return None;
        }
        // A new committed but invalid value supersedes an older edit; never
        // apply an obsolete prior text merely because the newest is rejected.
        self.draft = None;
        if text.len() > MAX_QUERY {
            return None;
        }
        let sequence = self.sequence.checked_add(1)?;
        let deadline = now.checked_add(DEBOUNCE)?;
        self.sequence = sequence;
        let ticket = Ticket {
            owner: self.owner,
            serial: sequence,
        };
        self.draft = Some(Draft {
            ticket,
            text: text.into(),
            deadline,
        });
        Some(ticket)
    }
    /// Use this exact draft rather than overwriting the editor with the
    /// old model snapshot while a committed edit is waiting.
    pub fn editor_value<'a>(&'a self, frame: &'a Frame) -> Option<&'a str> {
        (self.exact(frame) && !self.composing).then(|| {
            self.draft
                .as_ref()
                .map_or(frame.query.as_str(), |d| d.text.as_str())
        })
    }
    /// Current pending deadline without any polling or timer ownership.
    /// Drag does not wake a busy timer; host rechecks terminal drag once.
    pub fn deadline(&self, frame: &Frame, ticket: Ticket) -> Option<Instant> {
        (self.exact(frame) && frame.scope == Scope::Root && !self.composing)
            .then_some(self.draft.as_ref())
            .flatten()
            .filter(|d| d.ticket == ticket)
            .map(|d| d.deadline)
    }
    fn current_model(&self, f: &Frame, model: &Model, nav: &Navigation, rows: &[Row]) -> bool {
        self.exact(f)
            && f.scope == Scope::Root
            && model.category() == f.category
            && model.query() == f.query
            && nav.page == f.page
            && nav.selected.and_then(|i| rows.get(i)).map(|r| &r.id) == f.selected.as_ref()
            && nav
                .selected
                .is_none_or(|i| i < rows.len() && i / f.capacity == f.page)
            && !model.has_active_reorder()
    }
    /// Timer expiry or explicit flush updates *only* the local model and
    /// navigation. Fresh frame required after mutation; never activate a row.
    #[allow(
        clippy::too_many_arguments,
        reason = "explicit one-shot frame, clock, and current local model/navigation witnesses"
    )]
    pub fn apply(
        &mut self,
        frame: &Frame,
        ticket: Ticket,
        now: Instant,
        flush: bool,
        model: &mut Model,
        nav: &mut Navigation,
        selected: &mut StableSelection,
        rows: impl Fn(&Model) -> Vec<Row>,
    ) -> Outcome {
        if !self.exact(frame)
            || !self.clock(now)
            || self.draft.as_ref().is_none_or(|d| d.ticket != ticket)
        {
            return Outcome::Stale;
        }
        if frame.scope == Scope::Drag || model.has_active_reorder() || self.composing {
            return Outcome::Waiting;
        }
        if !self.current_model(frame, model, nav, &rows(model)) {
            self.revoke();
            return Outcome::Stale;
        }
        if !flush && now < self.draft.as_ref().unwrap().deadline {
            return Outcome::Waiting;
        }
        let draft = self.draft.take().unwrap();
        // Same ASCII whitespace semantics as Model::set_query, shared below.
        if super::model::normalize_query(&draft.text) == model.query() {
            return Outcome::Unchanged;
        }
        let origin_all = model.category() == ALL;
        let starting = model.query().is_empty();
        model.set_query(&draft.text);
        let rows = rows(model);
        let active = !model.query().is_empty();
        if active && starting {
            self.origin = Some(SearchOrigin {
                pin: frame.pin,
                category: frame.category.clone(),
                expected_query: model.query().into(),
                page: frame.page,
                selected: frame.selected.clone(),
            });
        } else if active && let Some(origin) = self.origin.as_mut() {
            origin.expected_query = model.query().into();
        }
        nav.query(active, rows.len(), origin_all);
        nav.clamp(rows.len(), frame.capacity);
        if !active && let Some(origin) = self.origin.take() {
            origin.restore(nav, &rows, frame.capacity);
        }
        selected.capture(&rows, nav.selected);
        self.awaiting_projection = self.current.take();
        Outcome::Changed
    }
    /// An explicit category selection supersedes pending search. Selecting
    /// the current category with no search preserves page and row; clearing
    /// an active search restores its saved page (the upstream TODO).
    #[allow(
        clippy::too_many_arguments,
        reason = "explicit one-shot frame, clock, and current local model/navigation witnesses"
    )]
    pub fn category(
        &mut self,
        frame: &Frame,
        category: &str,
        now: Instant,
        model: &mut Model,
        nav: &mut Navigation,
        selected: &mut StableSelection,
        rows: impl Fn(&Model) -> Vec<Row>,
    ) -> Outcome {
        if !self.exact(frame) || !self.clock(now) {
            return Outcome::Stale;
        }
        if !self.current_model(frame, model, nav, &rows(model))
            || !model.categories().iter().any(|c| c == category)
        {
            return Outcome::Stale;
        }
        self.draft = None;
        self.composing = false;
        let same = model.category() == category;
        if same && model.query().is_empty() {
            return Outcome::Unchanged;
        }
        let was_all = model.category() == ALL;
        model.select_category(category);
        let rows = rows(model);
        if same {
            nav.query(false, rows.len(), was_all);
        } else {
            nav.category(was_all, category == ALL);
        }
        nav.clamp(rows.len(), frame.capacity);
        if let Some(origin) = self.origin.take()
            && same
        {
            origin.restore(nav, &rows, frame.capacity);
        }
        selected.capture(&rows, nav.selected);
        self.awaiting_projection = self.current.take();
        Outcome::Changed
    }
}
#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;

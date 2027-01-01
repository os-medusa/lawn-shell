// SPDX-License-Identifier: GPL-3.0-only
//! Local launch request fencing, not desktop execution or authentication.
//! Source: lawn-launcher 543924e46a8a50b5faa59fe6758534d07fefe81b
//! catalog.rs::launch and ui.rs::launch/finish_launch. Accepted desktop
//! requests clear the new badge; direct handler dispatch only closes view.
//! TODO(native): authenticated session/output and presented-input receipt,
//! trusted installed desktop registry, one-use activation and desktop launch
//! adapter. No paths, command strings, shell, process or bus access here.
use super::model::{App, Layout, Model};
use crate::application_catalog::CatalogFence;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};
const MAX_APPS: usize = 4096;
const MAX_LABEL: usize = 4096;
type EntryCompare<'a> = dyn Fn(&str, &str) -> std::cmp::Ordering + 'a;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntryKind {
    Desktop,
    Bundle,
}
/// Already-filtered installed entry from a verified host registry. Revision
/// identifies the resolved entry, not its name, icon, executable or PID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedEntry {
    pub app: App,
    pub revision: u64,
    pub kind: EntryKind,
}
fn valid_entry(e: &VerifiedEntry) -> bool {
    let a = &e.app;
    e.revision != 0
        && !a.id.is_empty()
        && !a.id.starts_with("folder:")
        && !a.id.chars().any(char::is_control)
        && [&a.id, &a.name, &a.generic_name, &a.comment, &a.icon]
            .iter()
            .all(|s| s.len() <= MAX_LABEL)
        && a.categories.len() <= 64
        && a.categories.iter().all(|s| s.len() <= 128)
}

/// Local host stamps are fencing values, not real session/output authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextPin {
    pub authority: u64,
    pub session: u64,
    pub output: u64,
}
impl ContextPin {
    fn valid(self) -> bool {
        self.authority != 0 && self.session != 0 && self.output != 0
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ViewPin {
    pub context: ContextPin,
    pub context_revision: u64,
    pub catalog: u64,
    pub frame: u64,
}
#[derive(Clone, Debug, Eq, PartialEq)]
struct LaunchPin {
    sequence: u64,
    view: ViewPin,
    id: String,
    entry_revision: u64,
    kind: EntryKind,
}
/// One-shot request; native adapter must re-resolve exact installed ID plus
/// current catalog/entry revision and validate context/input serial.
#[derive(Debug)]
pub struct LaunchRequest(LaunchPin);
impl LaunchRequest {
    pub fn desktop_id(&self) -> &str {
        &self.0.id
    }
    pub fn catalog_revision(&self) -> u64 {
        self.0.view.catalog
    }
    pub fn entry_revision(&self) -> u64 {
        self.0.entry_revision
    }
    pub fn kind(&self) -> EntryKind {
        self.0.kind
    }
    pub fn view(&self) -> ViewPin {
        self.0.view
    }
    /// Source GIO request waits at most five seconds after dispatch.
    /// This is a local terminal observer, not authority to invoke GIO.
    /// A Bundle dispatch must use its own immediate HandlerDispatched receipt.
    pub fn begin_gio_wait(self, now: Instant) -> Result<GioWait, LaunchReceipt> {
        let Some(deadline) = now
            .checked_add(GIO_WAIT_LIMIT)
            .filter(|_| self.kind() == EntryKind::Desktop)
        else {
            return Err(self.complete(LaunchOutcome::Unknown));
        };
        Ok(GioWait {
            request: Some(self),
            deadline,
            last: now,
        })
    }
    /// Local return object for trusted adapter; not a wire proof.
    pub fn complete(self, outcome: LaunchOutcome) -> LaunchReceipt {
        LaunchReceipt {
            pin: self.0,
            outcome,
        }
    }
}
/// Original standalone UI wait (src/ui.rs waits 5 seconds).
pub const GIO_WAIT_LIMIT: Duration = Duration::from_secs(5);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GioObservation {
    Running,
    ExitedSuccess,
    ExitedFailure,
    Lost,
}
/// Owns the exact one-shot request while the host observes its already
/// dispatched GIO child. No process creation, retry, kill, clock read,
/// polling loop, optimistic acceptance, or replacement view authority here.
#[derive(Debug)]
pub struct GioWait {
    request: Option<LaunchRequest>,
    deadline: Instant,
    last: Instant,
}
impl GioWait {
    pub fn deadline(&self) -> Option<Instant> {
        self.request.as_ref().map(|_| self.deadline)
    }
    /// Observe exact monotonic scheduler time BEFORE interpreting child exit.
    /// A scheduler overshoot, backward clock sample or lost worker is Unknown.
    /// Every terminal observation consumes the request; late callback inert.
    pub fn observe(&mut self, now: Instant, observation: GioObservation) -> Option<LaunchReceipt> {
        self.request.as_ref()?;
        let outcome = if now >= self.deadline || now < self.last {
            LaunchOutcome::Unknown
        } else {
            self.last = now;
            match observation {
                GioObservation::Running => return None,
                GioObservation::ExitedSuccess => LaunchOutcome::DesktopAccepted,
                GioObservation::ExitedFailure => LaunchOutcome::Rejected,
                GioObservation::Lost => LaunchOutcome::Unknown,
            }
        };
        Some(self.request.take()?.complete(outcome))
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LaunchOutcome {
    DesktopAccepted,
    HandlerDispatched,
    Rejected,
    Unknown,
}
#[derive(Debug)]
pub struct LaunchReceipt {
    pin: LaunchPin,
    outcome: LaunchOutcome,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LaunchEffect {
    pub close_initiating_view: bool,
    pub layout_changed: bool,
}
struct Presented {
    pin: ViewPin,
    ids: BTreeSet<String>,
}

/// The shared foreground host serializes this model and supplies actual
/// trusted observations. Catalog failure invalidates launch authority without
/// erasing the saved dormant layout.
pub struct Launcher {
    model: Model,
    catalog: Option<(u64, BTreeMap<String, VerifiedEntry>)>,
    catalog_high: u64,
    catalog_fence: Option<CatalogFence>,
    context: Option<ContextPin>,
    context_revision: u64,
    presented: Option<Presented>,
    frame_high: u64,
    next_request: Option<u64>,
    pending: Option<LaunchPin>,
}
impl Launcher {
    pub fn new(layout: Layout) -> Self {
        Self {
            model: Model::new(layout),
            catalog: None,
            catalog_high: 0,
            catalog_fence: None,
            context: None,
            context_revision: 0,
            presented: None,
            frame_high: 0,
            next_request: Some(1),
            pending: None,
        }
    }
    pub fn model(&self) -> &Model {
        &self.model
    }
    #[cfg(feature = "gui")]
    pub(crate) fn bind_catalog_fence(&mut self, fence: CatalogFence) {
        self.catalog_fence = Some(fence);
        self.presented = None;
    }
    fn catalog_fresh(&self, revision: u64) -> bool {
        self.catalog_fence
            .as_ref()
            .is_none_or(|fence| fence.allows(revision))
    }
    pub fn has_catalog(&self) -> bool {
        self.catalog
            .as_ref()
            .is_some_and(|(revision, _)| self.catalog_fresh(*revision))
    }
    pub fn is_busy(&self) -> bool {
        self.pending.is_some()
    }
    /// Complete verified registry snapshot; transient scan barriers retain
    /// inert metadata, terminal loss clears it without touching layout.
    pub fn reconcile(&mut self, revision: u64, entries: Vec<VerifiedEntry>) -> bool {
        self.reconcile_inner(revision, entries, None)
    }
    /// Same exact revision/catalog gate, with source host-supplied collation.
    /// No separate registry or launch state.
    pub fn reconcile_by(
        &mut self,
        revision: u64,
        entries: Vec<VerifiedEntry>,
        compare: impl Fn(&str, &str) -> std::cmp::Ordering,
    ) -> bool {
        self.reconcile_inner(revision, entries, Some(&compare))
    }
    fn reconcile_inner(
        &mut self,
        revision: u64,
        entries: Vec<VerifiedEntry>,
        compare: Option<&EntryCompare<'_>>,
    ) -> bool {
        if revision <= self.catalog_high {
            return false;
        }
        self.catalog_high = revision;
        self.presented = None;
        self.catalog = None;
        self.model.clear_catalog_display();
        if entries.len() > MAX_APPS {
            return false;
        }
        let mut map = BTreeMap::new();
        let mut apps = Vec::with_capacity(entries.len());
        for entry in entries {
            if !valid_entry(&entry) || map.contains_key(&entry.app.id) {
                return false;
            }
            apps.push(entry.app.clone());
            map.insert(entry.app.id.clone(), entry);
        }
        if let Some(compare) = compare {
            self.model.reconcile_by(apps, compare);
        } else {
            self.model.reconcile(apps);
        }
        self.catalog = Some((revision, map));
        true
    }
    /// Same-owner transient observation: retain the last accepted display
    /// metadata but retire the exact catalog and all old frame proposals.
    pub(crate) fn catalog_incomplete(&mut self, revision: u64) -> bool {
        if revision <= self.catalog_high {
            return false;
        }
        self.catalog_high = revision;
        self.catalog = None;
        self.presented = None;
        true
    }
    /// Explicit owner loss, replacement or rejected complete observation.
    /// Do not reconcile an empty catalog or edit the persistent layout.
    pub fn catalog_lost(&mut self, revision: u64) -> bool {
        if !self.catalog_incomplete(revision) {
            return false;
        }
        self.model.clear_catalog_display();
        true
    }
    /// Trusted ordered context change/revocation; unknown is None.
    pub fn observe_context(&mut self, revision: u64, context: Option<ContextPin>) -> bool {
        if revision <= self.context_revision {
            return false;
        }
        self.context_revision = revision;
        self.context = context.filter(|p| p.valid());
        self.presented = None;
        true
    }
    /// Local edits revoke the old frame. Exact catalog is independent of layout.
    pub fn edit(&mut self, edit: impl FnOnce(&mut Model)) {
        self.presented = None;
        edit(&mut self.model);
    }
    pub fn withdraw(&mut self, pin: ViewPin) -> bool {
        if self.presented.as_ref().is_some_and(|p| p.pin == pin) {
            self.presented = None;
            true
        } else {
            false
        }
    }
    /// Native adapter must report actually presented leaf rows, including the
    /// current open folder's children. Folders themselves never launch.
    pub fn presented(&mut self, pin: ViewPin, ids: Vec<String>) -> bool {
        if self.context != Some(pin.context)
            || self.context_revision != pin.context_revision
            || self.catalog.as_ref().map(|x| x.0) != Some(pin.catalog)
            || !self.catalog_fresh(pin.catalog)
            || pin.frame <= self.frame_high
            || ids.len() > MAX_APPS
        {
            return false;
        }
        self.frame_high = pin.frame;
        self.presented = None;
        let (_, catalog) = self.catalog.as_ref().expect("checked catalog");
        let mut visible = BTreeSet::new();
        for id in ids {
            if !catalog.contains_key(&id) || self.model.app(&id).is_none() || !visible.insert(id) {
                return false;
            }
        }
        self.presented = Some(Presented { pin, ids: visible });
        true
    }
    pub fn request_launch(&mut self, pin: ViewPin, id: &str) -> Option<LaunchRequest> {
        if self.pending.is_some()
            || !self.catalog_fresh(pin.catalog)
            || self.context != Some(pin.context)
            || self.context_revision != pin.context_revision
            || !self
                .presented
                .as_ref()
                .is_some_and(|p| p.pin == pin && p.ids.contains(id))
            || self.model.app(id).is_none()
        {
            return None;
        }
        let (catalog_rev, catalog) = self.catalog.as_ref()?;
        if *catalog_rev != pin.catalog {
            return None;
        }
        let entry = catalog.get(id)?;
        let sequence = self.next_request?;
        let exact = LaunchPin {
            sequence,
            view: pin,
            id: id.into(),
            entry_revision: entry.revision,
            kind: entry.kind,
        };
        self.next_request = sequence.checked_add(1);
        self.pending = Some(exact.clone());
        Some(LaunchRequest(exact))
    }
    /// Exact completion, never retry unknown. A valid accepted receipt after
    /// reflow may update a badge but not close the replacement view or mutate
    /// a replacement catalog/session.
    pub fn finish_launch(&mut self, receipt: LaunchReceipt) -> Option<LaunchEffect> {
        if self.pending.as_ref() != Some(&receipt.pin) {
            return None;
        }
        self.pending = None;
        let p = receipt.pin;
        let exact = self.context == Some(p.view.context)
            && self.catalog_fresh(p.view.catalog)
            && self.context_revision == p.view.context_revision
            && self.catalog.as_ref().is_some_and(|(revision, catalog)| {
                *revision == p.view.catalog
                    && catalog
                        .get(&p.id)
                        .is_some_and(|e| e.revision == p.entry_revision && e.kind == p.kind)
            });
        if !exact {
            return Some(LaunchEffect::default());
        }
        let accepted =
            receipt.outcome == LaunchOutcome::DesktopAccepted && p.kind == EntryKind::Desktop;
        let dispatched =
            receipt.outcome == LaunchOutcome::HandlerDispatched && p.kind == EntryKind::Bundle;
        let close =
            (accepted || dispatched) && self.presented.as_ref().is_some_and(|v| v.pin == p.view);
        let changed = accepted && self.model.mark_opened(&p.id);
        if changed || close {
            self.presented = None;
        }
        Some(LaunchEffect {
            close_initiating_view: close,
            layout_changed: changed,
        })
    }
}
#[cfg(test)]
#[path = "launch_tests.rs"]
mod tests;

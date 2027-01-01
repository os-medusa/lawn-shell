// SPDX-License-Identifier: GPL-3.0-only
//! One ordered, immutable application-registry observation for shell modules.
//! Source semantics: Toolkit ApplicationRegistry/desktop_entry (72ff3ae),
//! lawn-launcher 543924e catalog.rs, lawn-dock 34de19fb catalog.rs,
//! descriptor-safe notification::installed_apps. No scan, path, Exec, PID,
//! normalization, launch, D-Bus or environment lookup in this adapter.
use crate::{
    dock::model::{Application as DockApp, DockModel, Scope as DockScope},
    launcher::{
        launch::{EntryKind, Launcher, VerifiedEntry},
        model::App,
    },
    notification::storage::{Application as NotificationApp, NotificationSettings},
};
use std::{cell::Cell, cmp::Ordering, collections::BTreeSet, rc::Rc};
pub(crate) const MAX_RECORDS: usize = 4096;
const MAX_LABEL: usize = 4096;
const MAX_DOCK: usize = 512;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stamp {
    pub owner: u64,
    pub revision: u64,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NotificationDisplay {
    Shown,
    NoDisplay,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NotificationLink {
    /// Explicit exact key proven by the descriptor-safe desktop entry source.
    /// Plain Toolkit by_id/norm/path aliases are not such proof.
    /// Exact suffixless key must also equal the same registry entry ID.
    pub key: String,
    pub display: NotificationDisplay,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Record {
    /// Exact registry entry ID. Already resolved, not a task app_id or path
    /// inferred by the shell. Ordered in one completed registry observation.
    pub app: App,
    pub kind: EntryKind,
    /// Adapter verified source launcher eligibility (source should_show_in,
    /// !terminal, Application type, non-self, resolved installed entry).
    pub launcher_visible: bool,
    /// Exact Dock identity relation supplied by verified registry/host;
    /// source desktop .desktop or Bundle mapping is not guessed here.
    pub dock_id: Option<String>,
    /// Source notification key proven by the descriptor-safe resolver only,
    /// for ordinary nonhidden desktop entries, even NoDisplay.
    pub notification: Option<NotificationLink>,
}
fn text(s: &str, cap: usize) -> bool {
    s.len() <= cap && !s.chars().any(char::is_control)
}
fn id(s: &str, cap: usize) -> bool {
    !s.is_empty() && text(s, cap) && !s.starts_with("folder:")
}
fn valid(r: &Record) -> bool {
    let a = &r.app;
    id(&a.id, MAX_LABEL)
        && [&a.name, &a.generic_name, &a.comment, &a.icon]
            .iter()
            .all(|s| s.len() <= MAX_LABEL)
        && a.categories.len() <= 64
        && a.categories.iter().all(|s| s.len() <= 128)
        && r.dock_id.as_ref().is_none_or(|key| {
            id(key, MAX_DOCK)
                && key.ends_with(".desktop")
                && !key.contains(['/', '\\'])
                && !a.name.is_empty()
                && text(&a.name, MAX_DOCK)
        })
        && r.notification
            .as_ref()
            .is_none_or(|n| r.kind == EntryKind::Desktop && n.key == a.id && id(&n.key, MAX_LABEL))
}
#[derive(Debug, Eq, PartialEq)]
pub struct Snapshot {
    stamp: Stamp,
    generation: u64,
    rows: Vec<Record>,
}
impl Snapshot {
    pub fn stamp(&self) -> Stamp {
        self.stamp
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    /// One shared icon snapshot for both Launcher and Dock; no actual theme
    /// lookup until a current verified view requests it.
    pub fn display_icons(&self) -> crate::application_icons::DisplayIcons {
        crate::application_icons::DisplayIcons::from_records(self.generation, &self.rows)
    }
    /// Source registry order, not BTreeMap order. Entry revision is the exact
    /// complete snapshot revision; any later scan invalidates all prior entry
    /// requests. Keep launch adapter's actual entry identity separate.
    pub fn launcher(&self) -> Vec<VerifiedEntry> {
        self.rows
            .iter()
            .filter(|r| r.launcher_visible)
            .map(|r| VerifiedEntry {
                app: r.app.clone(),
                revision: self.generation,
                kind: r.kind,
            })
            .collect()
    }
    /// No canonical task ID inference. Only explicit Dock relation can
    /// contribute installed launchability; unresolved running task remains
    /// a task observation, not an installed executable.
    pub fn dock(&self) -> Vec<DockApp> {
        self.rows
            .iter()
            .filter_map(|r| {
                Some(DockApp {
                    id: r.dock_id.clone()?,
                    name: r.app.name.clone(),
                })
            })
            .collect()
    }
    /// Only persisted existing settings keys; current verified registry may
    /// change shown name/icon, but never add settings, reset mode or infer
    /// identity from a notification hint. Source NoDisplay preserves name;
    /// empty icon retains stored icon. Explicit injected locale ordering.
    pub fn notifications(
        &self,
        settings: &NotificationSettings,
        compare: impl Fn(&str, &str) -> Ordering,
    ) -> Vec<NotificationApp> {
        let mut rows: Vec<_> = self
            .rows
            .iter()
            .filter_map(|r| {
                let n = r.notification.as_ref()?;
                let mut row = settings.applications.get(&n.key)?.clone();
                row.key.clone_from(&n.key);
                if n.display == NotificationDisplay::Shown {
                    row.name.clone_from(&r.app.name);
                }
                if !r.app.icon.is_empty() {
                    row.icon.clone_from(&r.app.icon);
                }
                if row.name.is_empty() {
                    row.name.clone_from(&row.key);
                }
                Some(row)
            })
            .collect();
        rows.sort_by(|a, b| compare(&a.name, &b.name).then_with(|| a.key.cmp(&b.key)));
        rows
    }
}
/// Foreground-only freshness of the attached registry's local projection.
/// The Toolkit signal revokes synchronously, before any deferred App mutation.
/// A generation is never a native launch or session capability.
#[derive(Clone, Default)]
pub(crate) struct CatalogFence(Rc<Cell<Option<(u64, bool)>>>);
impl CatalogFence {
    pub(crate) fn revoke(&self) {
        self.0.set(None);
    }
    #[cfg(feature = "gui")]
    pub(crate) fn publish(&self, generation: u64) {
        self.0.set(Some((generation, true)));
    }
    #[cfg(feature = "gui")]
    pub(crate) fn publish_unavailable(&self, generation: u64) {
        self.0.set(Some((generation, false)));
    }
    pub(crate) fn allows(&self, generation: u64) -> bool {
        self.0.get() == Some((generation, true))
    }
    /// Distinguish an already-applied unavailable projection from an
    /// invalidation awaiting publication, even for independent Dock intents.
    pub(crate) fn projected(&self, generation: u64) -> bool {
        self.0
            .get()
            .is_some_and(|(current, _)| current == generation)
    }
}

#[derive(Default)]
pub struct Catalog {
    owner: u64,
    owner_live: bool,
    high: u64,
    generation: u64,
    exhausted: bool,
    /// Last accepted complete display data. It can be kept across a scan
    /// barrier, but only a current complete, fenced generation is actionable.
    last_complete: Option<Snapshot>,
    complete: bool,
    fence: Option<CatalogFence>,
}
impl Catalog {
    /// One shell-global monotonic generation does not reset on registry owner
    /// replacement; existing Launcher and Dock consumers compare revisions.
    /// Exhaustion is terminal: host must revoke actual module contexts.
    fn bump(&mut self) -> bool {
        self.complete = false;
        if self.exhausted {
            return false;
        }
        let Some(next) = self.generation.checked_add(1) else {
            self.exhausted = true;
            self.last_complete = None;
            if let Some(fence) = &self.fence {
                fence.revoke();
            }
            return false;
        };
        self.generation = next;
        true
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn exhausted(&self) -> bool {
        self.exhausted
    }
    /// Actual registry owner replacement only; monotonically new local
    /// owner epoch must come from host lifecycle, never timer or file names.
    pub fn begin(&mut self, owner: u64) -> bool {
        if owner == 0 || owner <= self.owner || !self.bump() {
            return false;
        }
        self.owner = owner;
        self.owner_live = true;
        self.high = 0;
        self.last_complete = None;
        if let Some(fence) = self.fence.take() {
            fence.revoke();
        }
        true
    }
    /// Existing owner sequence, not a second registry identity namespace.
    #[cfg(feature = "gui")]
    pub(crate) fn next_owner(&self) -> Option<u64> {
        self.owner.checked_add(1).filter(|_| !self.exhausted)
    }
    #[cfg(feature = "gui")]
    pub(crate) fn bind_fence(&mut self, owner: u64, fence: CatalogFence) -> bool {
        if !self.owner_live || self.owner != owner || self.fence.is_some() {
            return false;
        }
        fence.revoke();
        self.fence = Some(fence);
        true
    }
    #[cfg(feature = "gui")]
    pub(crate) fn mark_projection_unavailable(&self) {
        if !self.exhausted
            && let Some(fence) = &self.fence
        {
            fence.publish_unavailable(self.generation);
        }
    }
    #[cfg(feature = "gui")]
    pub(crate) fn owns(&self, owner: u64) -> bool {
        self.owner_live && self.owner == owner && !self.exhausted
    }
    #[cfg(feature = "gui")]
    pub(crate) fn withdraw_owner(&mut self, owner: u64) -> bool {
        if !self.owner_live || self.owner != owner {
            return false;
        }
        self.owner_live = false;
        self.last_complete = None;
        if let Some(fence) = &self.fence {
            fence.revoke();
        }
        self.bump()
    }
    fn advance(&mut self, stamp: Stamp) -> bool {
        if stamp.owner == 0
            || !self.owner_live
            || stamp.owner != self.owner
            || stamp.revision == 0
            || stamp.revision <= self.high
            || !self.bump()
        {
            return false;
        }
        self.high = stamp.revision;
        true
    }
    /// Explicit loss/malformed input consumes a newer exact revision and
    /// clears all projections, including previously retained display data.
    pub fn invalidate(&mut self, stamp: Stamp) -> bool {
        if !self.advance(stamp) {
            return false;
        }
        self.last_complete = None;
        if let Some(fence) = &self.fence {
            fence.revoke();
        }
        true
    }
    /// Loading/Partial/Initial are not complete empty and cannot be acted
    /// on. Keep the last complete display data for this exact owner only.
    #[cfg(feature = "gui")]
    pub(crate) fn incomplete(&mut self, stamp: Stamp) -> bool {
        if !self.advance(stamp) {
            return false;
        }
        if let Some(fence) = &self.fence {
            fence.revoke();
        }
        true
    }
    /// A complete already verified observation only. Duplicate canonical IDs
    /// or per-module alias conflicts invalidate the entire newer snapshot.
    /// Older/stale data never clears or revives a current observation.
    pub fn replace(&mut self, stamp: Stamp, rows: Vec<Record>) -> bool {
        if !self.advance(stamp) {
            return false;
        }
        self.last_complete = None;
        if let Some(fence) = &self.fence {
            fence.revoke();
        }
        if rows.len() > MAX_RECORDS {
            return false;
        }
        let mut ids = BTreeSet::new();
        let mut dock = BTreeSet::new();
        let mut notification = BTreeSet::new();
        if !rows.iter().all(|r| {
            valid(r)
                && ids.insert(&r.app.id)
                && r.dock_id.as_ref().is_none_or(|k| dock.insert(k))
                && r.notification
                    .as_ref()
                    .is_none_or(|k| notification.insert(&k.key))
        }) {
            return false;
        }
        self.last_complete = Some(Snapshot {
            stamp,
            generation: self.generation,
            rows,
        });
        self.complete = true;
        true
    }
    /// Push exactly the current ordered projection or explicit loss into the
    /// existing Launcher gate. Never reuse an old Snapshot; no launch here.
    pub fn apply_launcher(&self, launcher: &mut Launcher) -> bool {
        if self.exhausted || self.generation == 0 {
            return false;
        }
        match self.current() {
            Some(snapshot) => launcher.reconcile(self.generation, snapshot.launcher()),
            None if self.last_complete.is_some() => launcher.catalog_incomplete(self.generation),
            None => launcher.catalog_lost(self.generation),
        }
    }
    /// Optional source-exact explicit session collation. Same catalog and
    /// generation; caller chooses this path before projecting the generation.
    pub fn apply_launcher_by(
        &self,
        launcher: &mut Launcher,
        compare: impl Fn(&str, &str) -> Ordering,
    ) -> bool {
        if self.exhausted || self.generation == 0 {
            return false;
        }
        match self.current() {
            Some(snapshot) => launcher.reconcile_by(self.generation, snapshot.launcher(), compare),
            None if self.last_complete.is_some() => launcher.catalog_incomplete(self.generation),
            None => launcher.catalog_lost(self.generation),
        }
    }
    /// Existing notification settings adapter consumes an empty registry on
    /// loss (never fallback to old names or accept new keys). Persistent
    /// settings themselves are not changed by loss.
    pub fn notification_projection(
        &self,
        settings: &NotificationSettings,
        compare: impl Fn(&str, &str) -> Ordering,
    ) -> Vec<NotificationApp> {
        self.current()
            .map_or_else(Vec::new, |s| s.notifications(settings, compare))
    }
    /// Existing Dock gate retains exact user-authorized pins inert on loss.
    /// Caller owns the authenticated Dock scope and persisted pin list.
    pub fn apply_dock(&self, dock: &mut DockModel, scope: DockScope, pins: Vec<String>) -> bool {
        if self.exhausted || self.generation == 0 {
            return false;
        }
        if let Some(snapshot) = self.current() {
            return dock.catalogue(scope, self.generation, snapshot.dock(), pins);
        }
        if let Some(snapshot) = self.last_complete.as_ref() {
            // Only metadata: stale rows must not become installed or launchable
            // in a new or existing Dock scope.
            return dock.catalogue_incomplete(scope, self.generation, snapshot.dock(), pins);
        }
        dock.catalogue_incomplete(scope, self.generation, vec![], pins)
    }
    /// Inert last accepted Launcher display rows, distinct from `current()`.
    /// Some(empty) is a real complete empty catalog; None means no complete
    /// data for this owner. There is no entry revision or launch request here.
    pub fn last_good_apps(&self) -> Option<Vec<App>> {
        Some(
            self.last_complete
                .as_ref()?
                .rows
                .iter()
                .filter(|r| r.launcher_visible)
                .map(|r| r.app.clone())
                .collect(),
        )
    }
    pub fn current(&self) -> Option<&Snapshot> {
        let snapshot = self.last_complete.as_ref()?;
        (self.complete
            && self.owner_live
            && !self.exhausted
            && self
                .fence
                .as_ref()
                .is_none_or(|f| f.allows(snapshot.generation)))
        .then_some(snapshot)
    }
}
#[cfg(test)]
#[path = "application_catalog_tests.rs"]
mod tests;

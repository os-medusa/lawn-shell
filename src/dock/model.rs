// SPDX-License-Identifier: GPL-3.0-only
//! Adapted from lawn-dock 34de19fb (src/lib.rs, compositor_tasks.rs) and the
//! pinned compositor DockModel/MinimizedWindows. No protocol authentication.
use crate::application_catalog::CatalogFence;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicU64, Ordering},
};

pub(super) const MAX_TASKS: usize = 512;
pub(super) const MAX_PINS: usize = 128;
const MAX_APPS: usize = 4096;
const MAX_TEXT: usize = 512;
static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);
/// Local process incarnation, never a compositor identity or native grant.
struct Owner(u64);
impl Default for Owner {
    fn default() -> Self {
        Self(
            NEXT_OWNER
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
                .unwrap_or(0),
        )
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum ObservationRoute {
    #[default]
    Unchosen,
    Legacy,
    OneShot,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RosterStatus {
    Unavailable,
    Pending,
    Confirmed,
}
/// A local one-shot observation ticket, never a wire request schema or
/// grant. The actual host associates it with the authenticated server
/// response and current scope.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RefreshTicket {
    owner: u64,
    scope: Scope,
    serial: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Scope {
    pub connection: u64,
    pub session: u64,
    pub epoch: u64,
}
impl Scope {
    fn valid(self) -> bool {
        self.connection != 0 && self.session != 0 && self.epoch != 0
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct TaskId {
    pub scope: Scope,
    pub binding: u64,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Task {
    pub id: TaskId,
    /// A canonical legacy association or a bounded advisory group hint in
    /// an explicitly advisory native roster. Never a native action identity.
    /// An empty advisory hint keeps the task distinct from installed apps.
    pub app: String,
    pub title: String,
    pub active: bool,
    pub minimized: bool,
    pub hidden: bool,
    pub other_workspace: bool,
    pub closeable: bool,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Application {
    pub id: String,
    pub name: String,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stamp {
    owner: u64,
    pub scope: Scope,
    pub revision: u64,
    pub projection: u64,
}
#[cfg(feature = "gui")]
impl Stamp {
    pub(super) fn same_owner(self, other: Self) -> bool {
        self.owner == other.owner
    }
    pub(super) fn same_lifetime(self, other: Self) -> bool {
        self.same_owner(other) && self.scope == other.scope
    }
    // The model advances projection on every state change and advances scope
    // on re-admission. A surface owner must not transfer to another model.
    pub(super) fn follows(self, old: Self) -> bool {
        self.same_owner(old)
            && (self == old
                || (self.projection > old.projection
                    && self.scope >= old.scope
                    && (self.scope != old.scope || self.revision >= old.revision)))
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Row {
    pub id: String,
    pub label: String,
    pub pinned: bool,
    pub installed: bool,
    /// A matching canonical association or advisory display group exists in
    /// the full roster, even if visibility/workspace policy hides its task.
    occupied: bool,
    /// Only a complete authoritative association roster or genuine empty
    /// roster can establish absence. Installation and a non-matching hint do
    /// not prove that an application is not already running.
    roster_can_confirm_absence: bool,
    pub windows: Vec<Task>,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Projection {
    pub stamp: Stamp,
    /// Exact current installed catalog generation; separate from task revision.
    pub catalogue_revision: u64,
    pub rows: Vec<Row>,
    pub minimized: Vec<Task>,
    /// Explicit unknown/pending vs a confirmed complete roster (including
    /// confirmed empty). The old available flag remains a compatibility
    /// projection of this status.
    pub roster: RosterStatus,
    pub available: bool,
}
impl Projection {
    /// Local visible row proposal only, not action authority. Never offer
    /// Launch or task actions on a pending/unavailable roster; ordinary
    /// Launch also requires established absence, not advisory grouping.
    pub fn row_operation(&self, id: &str) -> Option<Operation> {
        if self.roster != RosterStatus::Confirmed || !self.available {
            return None;
        }
        self.rows.iter().find(|row| row.id == id)?.click()
    }
    pub fn minimized_operation(&self, id: TaskId) -> Option<Operation> {
        if self.roster != RosterStatus::Confirmed || !self.available {
            return None;
        }
        self.minimized
            .iter()
            .find(|task| task.id == id && task.minimized)
            .map(|task| Operation::Restore(task.id))
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Operation {
    ToggleLauncher,
    OpenTrash,
    Launch(String),
    Activate(TaskId),
    Minimize(TaskId),
    Restore(TaskId),
    Close(TaskId),
    WindowMenu(String),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Intent {
    pub stamp: Stamp,
    pub operation: Operation,
}

fn textual(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_TEXT && !value.chars().any(char::is_control)
}
/// Dock row key space reserves leading '@' for source strip controls and
/// minimized task keys. Preserve the original unsupported pin separately.
pub(crate) fn app_id(value: &str) -> bool {
    textual(value)
        && !value.starts_with('@')
        && value.ends_with(".desktop")
        && !value.contains(['/', '\\'])
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum Association {
    Verified,
    Advisory,
}
struct TaskRoster {
    tasks: Vec<Task>,
    association: Association,
}

#[derive(Default)]
pub struct DockModel {
    owner: Owner,
    observation_route: ObservationRoute,
    refresh_serial: u64,
    pending: Option<RefreshTicket>,
    scope: Option<Scope>,
    revision: u64,
    projection: u64,
    unlocked: bool,
    tasks: Option<TaskRoster>,
    catalogue_revision: u64,
    catalogue: BTreeMap<String, String>,
    catalogue_complete: bool,
    catalog_fence: Option<CatalogFence>,
    pins: Vec<String>,
    separate_minimized: bool,
}
impl DockModel {
    fn bump(&mut self) -> bool {
        if let Some(next) = self.projection.checked_add(1) {
            self.projection = next;
            true
        } else {
            self.unlocked = false;
            self.tasks = None;
            self.pending = None;
            false
        }
    }
    /// Only the authenticated host may supply observations. A new scope
    /// invalidates every old task, projection and intent; equal or older
    /// scopes cannot reopen a revoked session. No source of authority here.
    pub fn begin(&mut self, scope: Scope) -> bool {
        self.begin_with_settings(scope, Vec::new(), self.separate_minimized)
    }
    pub(super) fn begin_with_settings(
        &mut self,
        scope: Scope,
        pins: Vec<String>,
        separate_minimized: bool,
    ) -> bool {
        let mut unique = BTreeSet::new();
        if pins.len() > MAX_PINS
            || !pins.iter().all(|pin| app_id(pin) && unique.insert(pin))
            || self.owner.0 == 0
            || !scope.valid()
            || self.scope.is_some_and(|old| scope <= old)
            || !self.bump()
        {
            return false;
        }
        self.scope = Some(scope);
        self.observation_route = ObservationRoute::Unchosen;
        self.pending = None;
        self.revision = 0;
        self.catalogue_revision = 0;
        self.catalogue.clear();
        self.catalogue_complete = false;
        self.pins = pins;
        self.separate_minimized = separate_minimized;
        self.unlocked = true;
        self.tasks = None;
        true
    }
    pub fn withdraw(&mut self, scope: Scope) -> bool {
        if self.scope != Some(scope) || !self.unlocked {
            return false;
        }
        self.unlocked = false;
        self.tasks = None;
        self.pending = None;
        self.bump();
        true
    }
    /// Legacy detached complete observation route. A scope chooses either
    /// this route or exact one-shot refresh on its first operation: they
    /// cannot be mixed. No native authority is inferred.
    pub fn observe(&mut self, scope: Scope, revision: u64, tasks: Vec<Task>) -> bool {
        if self.scope != Some(scope)
            || !self.unlocked
            || revision <= self.revision
            || self.observation_route == ObservationRoute::OneShot
        {
            return false;
        }
        self.observation_route = ObservationRoute::Legacy;
        self.apply_snapshot(scope, revision, tasks, Association::Verified)
    }
    /// Invalidate the current roster synchronously when a relevant change
    /// is observed, before requesting a new coherent snapshot. Supersede
    /// any older ticket. The host may coalesce notifications and dispatch
    /// only the latest ticket; there is no polling or automatic retry.
    pub fn refresh(&mut self, scope: Scope) -> Option<RefreshTicket> {
        if self.scope != Some(scope)
            || !self.unlocked
            || self.observation_route == ObservationRoute::Legacy
        {
            return None;
        }
        let Some(serial) = self.refresh_serial.checked_add(1) else {
            self.tasks = None;
            self.pending = None;
            self.unlocked = false;
            self.bump();
            return None;
        };
        if !self.bump() {
            return None;
        }
        self.observation_route = ObservationRoute::OneShot;
        self.refresh_serial = serial;
        self.tasks = None;
        let ticket = RefreshTicket {
            owner: self.owner.0,
            scope,
            serial,
        };
        self.pending = Some(ticket);
        Some(ticket)
    }
    pub(super) fn owns_pending(&self, ticket: RefreshTicket) -> bool {
        self.unlocked
            && self.scope == Some(ticket.scope)
            && self.observation_route == ObservationRoute::OneShot
            && self.pending == Some(ticket)
    }
    /// Exact current completed observation only. Stale ticket (even with a
    /// higher claimed revision) is inert. A non-increasing revision on the
    /// current request is terminal unavailable, never confirmed empty.
    pub fn complete_refresh(
        &mut self,
        ticket: RefreshTicket,
        revision: u64,
        tasks: Vec<Task>,
    ) -> bool {
        self.complete_refresh_with(ticket, revision, tasks, Association::Verified)
    }

    /// Consume only the real complete native roster, whose task identities
    /// are exact but installed associations are not verified. Preserve all
    /// live tasks as display/action candidates. Nonempty advisory inventory
    /// cannot prove any pinned application's absence for ordinary Launch.
    pub(super) fn complete_advisory_refresh(
        &mut self,
        ticket: RefreshTicket,
        revision: u64,
        tasks: Vec<Task>,
    ) -> bool {
        self.complete_refresh_with(ticket, revision, tasks, Association::Advisory)
    }

    fn complete_refresh_with(
        &mut self,
        ticket: RefreshTicket,
        revision: u64,
        tasks: Vec<Task>,
        association: Association,
    ) -> bool {
        if !self.owns_pending(ticket) {
            return false;
        }
        self.pending = None;
        if revision <= self.revision {
            self.tasks = None;
            self.bump();
            return false;
        }
        self.apply_snapshot(ticket.scope, revision, tasks, association)
    }
    /// Exact pending failure/incomplete/connection result. Does not retry,
    /// re-enable actions, or destroy the authenticated scope.
    pub fn fail_refresh(&mut self, ticket: RefreshTicket) -> bool {
        if !self.owns_pending(ticket) {
            return false;
        }
        self.pending = None;
        self.tasks = None;
        self.bump()
    }
    fn apply_snapshot(
        &mut self,
        scope: Scope,
        revision: u64,
        tasks: Vec<Task>,
        association: Association,
    ) -> bool {
        self.revision = revision;
        let mut ids = BTreeSet::new();
        let valid = tasks.len() <= MAX_TASKS
            && tasks.iter().all(|t| {
                t.id.scope == scope
                    && t.id.binding != 0
                    && ids.insert(t.id)
                    // Legacy canonical path remains unchanged. The explicit
                    // advisory path permits a distinct task without app hint;
                    // it never drops a task to fabricate a canonical roster.
                    && (app_id(&t.app)
                        || association == Association::Advisory && t.app.is_empty())
                    && (t.title.is_empty() || textual(&t.title))
                    && !(t.active && t.minimized)
            })
            && tasks.iter().filter(|t| t.active).count() <= 1;
        self.tasks = valid.then_some(TaskRoster { tasks, association });
        self.bump() && valid
    }
    /// In-memory application catalogue/pins; persistence remains a separate
    /// exact user-authorized service (no settings directory read/writes here).
    pub fn catalogue(
        &mut self,
        scope: Scope,
        revision: u64,
        apps: Vec<Application>,
        pins: Vec<String>,
    ) -> bool {
        self.catalogue_inner(scope, revision, apps, pins, true)
    }
    /// Inert display labels retained from the one last complete catalog.
    /// The same scope and normal generation gate still apply; no installs.
    pub(crate) fn catalogue_incomplete(
        &mut self,
        scope: Scope,
        revision: u64,
        apps: Vec<Application>,
        pins: Vec<String>,
    ) -> bool {
        self.catalogue_inner(scope, revision, apps, pins, false)
    }
    #[cfg(feature = "gui")]
    pub(crate) fn bind_catalog_fence(&mut self, fence: CatalogFence) {
        self.catalog_fence = Some(fence);
    }
    fn catalogue_inner(
        &mut self,
        scope: Scope,
        revision: u64,
        apps: Vec<Application>,
        pins: Vec<String>,
        complete: bool,
    ) -> bool {
        if self.scope != Some(scope) || !self.unlocked || revision <= self.catalogue_revision {
            return false;
        }
        self.catalogue_revision = revision;
        let mut next = BTreeMap::new();
        let mut unique = BTreeSet::new();
        let valid = apps.len() <= MAX_APPS
            && pins.len() <= MAX_PINS
            && apps
                .into_iter()
                .all(|a| app_id(&a.id) && textual(&a.name) && next.insert(a.id, a.name).is_none())
            && pins.iter().all(|p| app_id(p) && unique.insert(p.clone()));
        // Bad newer data revokes launch authority immediately; prior pins may
        // remain inert within the same scope, never a new-session catalogue.
        self.catalogue.clear();
        self.catalogue_complete = valid && complete;
        if valid {
            self.catalogue = next;
            self.pins = pins;
        }
        self.bump() && valid
    }
    pub fn separate_minimized(&mut self, separate: bool) -> bool {
        if self.separate_minimized == separate || !self.bump() {
            return false;
        }
        self.separate_minimized = separate;
        true
    }
    pub fn project(&self) -> Option<Projection> {
        if !self.unlocked {
            return None;
        }
        let stamp = Stamp {
            owner: self.owner.0,
            scope: self.scope?,
            revision: self.revision,
            projection: self.projection,
        };
        let catalog_fresh = self.catalogue_complete
            && self
                .catalog_fence
                .as_ref()
                .is_none_or(|fence| fence.allows(self.catalogue_revision));
        // A wire-complete roster is not an association-complete roster.
        // Unknown tasks (including those with non-matching visual hints or
        // those filtered from the strip) may already be this installed app.
        // Keep installation/artwork separate from ordinary-click policy.
        let roster_can_confirm_absence = self.tasks.as_ref().is_some_and(|roster| {
            roster.association == Association::Verified || roster.tasks.is_empty()
        });
        let row = |id: &String, pinned| Row {
            id: id.clone(),
            label: self
                .catalogue
                .get(id)
                .cloned()
                .unwrap_or_else(|| id.clone()),
            pinned,
            installed: catalog_fresh && self.catalogue.contains_key(id),
            occupied: false,
            roster_can_confirm_absence,
            windows: Vec::new(),
        };
        let mut rows: Vec<_> = self.pins.iter().map(|id| row(id, true)).collect();
        let mut minimized = Vec::new();
        if let Some(roster) = &self.tasks {
            // Do not mistake a filtered-out task for a closed application.
            // A declared app_id may group a task alongside a known catalog
            // row or pin, but cannot establish that installed association or
            // make a pinned row launchable. Neither a matching nor unmatched
            // advisory task proves the absence required for ordinary Launch.
            let occupied: BTreeSet<_> = roster.tasks.iter().map(|t| t.app.as_str()).collect();
            for row in &mut rows {
                row.occupied = occupied.contains(row.id.as_str());
            }
            for task in roster.tasks.iter().filter(|t| !t.hidden && !t.other_workspace) {
                let known_group = roster.association == Association::Verified
                    || (!task.app.is_empty()
                        && (self.catalogue.contains_key(&task.app) || self.pins.contains(&task.app)));
                // Unmatched advisory tasks keep their own non-desktop
                // presentation key, derived only from the exact binding.
                // This is never a launch key, guessed app ID, or native object ID.
                let key = if known_group {
                    task.app.clone()
                } else {
                    let s = task.id.scope;
                    format!(
                        "native-task:{}:{}:{}:{}",
                        s.connection, s.session, s.epoch, task.id.binding
                    )
                };
                let i = rows
                    .iter()
                    .position(|r| r.id == key)
                    .unwrap_or_else(|| {
                        let mut next = row(&key, false);
                        if !known_group {
                            next.label = if !task.title.is_empty() {
                                task.title.clone()
                            } else if !task.app.is_empty() {
                                task.app.clone()
                            } else {
                                "Window".into()
                            };
                        }
                        rows.push(next);
                        rows.len() - 1
                    });
                rows[i].occupied = true;
                rows[i].windows.push(task.clone());
                if self.separate_minimized && task.minimized {
                    minimized.push(task.clone());
                }
            }
        }
        Some(Projection {
            stamp,
            catalogue_revision: self.catalogue_revision,
            rows,
            minimized,
            roster: if self.tasks.is_some() {
                RosterStatus::Confirmed
            } else if self.pending.is_some() {
                RosterStatus::Pending
            } else {
                RosterStatus::Unavailable
            },
            available: self.tasks.is_some(),
        })
    }
    /// Resolves only a current local proposal. Does not consume a native seat
    /// serial or authorize a compositor request, launch or destructive action.
    /// A host MUST independently verify its exact current rendered surface,
    /// native press and compositor capability before dispatch; this is not a
    /// receipt and cannot be used to synthesize one.
    pub fn current_proposal(&self, intent: &Intent) -> bool {
        if self
            .catalog_fence
            .as_ref()
            .is_some_and(|fence| !fence.projected(self.catalogue_revision))
        {
            return false;
        }
        let Some(p) = self.project() else {
            return false;
        };
        if intent.stamp != p.stamp {
            return false;
        }
        let task = |id| p.rows.iter().flat_map(|r| &r.windows).find(|t| t.id == id);
        match &intent.operation {
            Operation::ToggleLauncher | Operation::OpenTrash => true,
            Operation::Launch(id) | Operation::WindowMenu(id) => {
                p.row_operation(id).as_ref() == Some(&intent.operation)
            }
            Operation::Activate(id) => task(*id).is_some_and(|t| !t.active && !t.minimized),
            Operation::Minimize(id) => task(*id).is_some_and(|t| t.active && !t.minimized),
            Operation::Restore(id) => task(*id).is_some_and(|t| t.minimized),
            Operation::Close(id) => task(*id).is_some_and(|t| t.closeable),
        }
    }
}
impl Row {
    fn click(&self) -> Option<Operation> {
        match self.windows.as_slice() {
            [] if self.installed && !self.occupied && self.roster_can_confirm_absence => {
                Some(Operation::Launch(self.id.clone()))
            }
            [] => None,
            [task] if task.minimized => Some(Operation::Restore(task.id)),
            [task] if task.active => Some(Operation::Minimize(task.id)),
            [task] => Some(Operation::Activate(task.id)),
            _ => Some(Operation::WindowMenu(self.id.clone())),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn s(epoch: u64) -> Scope {
        Scope {
            connection: 1,
            session: 1,
            epoch,
        }
    }
    fn task(id: u64, app: &str) -> Task {
        Task {
            id: TaskId {
                scope: s(1),
                binding: id,
            },
            app: app.into(),
            title: "Window".into(),
            active: false,
            minimized: false,
            hidden: false,
            other_workspace: false,
            closeable: true,
        }
    }
    fn model() -> DockModel {
        let mut m = DockModel::default();
        assert!(m.begin(s(1)));
        assert!(m.catalogue(
            s(1),
            1,
            vec![Application {
                id: "alpha.desktop".into(),
                name: "Alpha".into()
            }],
            vec!["alpha.desktop".into()]
        ));
        m
    }
    #[test]
    fn order_groups_hidden_and_minimized_slots() {
        let mut m = model();
        m.separate_minimized(true);
        let mut mini = task(2, "alpha.desktop");
        mini.minimized = true;
        let mut hidden = task(3, "hidden.desktop");
        hidden.hidden = true;
        assert!(m.observe(
            s(1),
            1,
            vec![
                task(1, "beta.desktop"),
                mini.clone(),
                hidden,
                task(4, "alpha.desktop")
            ]
        ));
        let p = m.project().unwrap();
        assert_eq!(
            p.rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["alpha.desktop", "beta.desktop"]
        );
        assert_eq!(p.rows[0].windows.len(), 2);
        assert_eq!(
            p.rows[0].click(),
            Some(Operation::WindowMenu("alpha.desktop".into()))
        );
        assert_eq!(p.minimized, [mini]);
    }
    #[test]
    fn stale_lock_disconnect_and_rebinding_are_inert() {
        let mut m = model();
        let t = task(1, "alpha.desktop");
        assert!(m.observe(s(1), 1, vec![t.clone()]));
        let i = Intent {
            stamp: m.project().unwrap().stamp,
            operation: Operation::Activate(t.id),
        };
        assert!(m.current_proposal(&i));
        assert!(m.withdraw(s(1)));
        assert!(m.project().is_none());
        assert!(!m.observe(s(1), 2, vec![t.clone()]));
        assert!(!m.begin(s(1)));
        assert!(m.begin(s(2)));
        assert!(!m.observe(s(2), 1, vec![t]));
        assert!(!m.current_proposal(&i));
    }
    #[test]
    fn malformed_newer_snapshot_revokes_old_commands_and_no_process_guess() {
        let mut m = model();
        let t = task(1, "alpha.desktop");
        assert!(m.observe(s(1), 1, vec![t.clone()]));
        let i = Intent {
            stamp: m.project().unwrap().stamp,
            operation: Operation::Close(t.id),
        };
        assert!(m.current_proposal(&i));
        assert!(!m.observe(s(1), 2, vec![t.clone(), t]));
        let p = m.project().unwrap();
        assert!(!p.available && p.rows[0].windows.is_empty());
        assert!(!m.current_proposal(&i));
        assert!(!m.current_proposal(&Intent {
            stamp: p.stamp,
            operation: Operation::Launch("alpha.desktop".into())
        }));
    }
    #[test]
    fn active_minimized_and_revision_bound_clicks() {
        let mut m = model();
        let mut t = task(1, "alpha.desktop");
        t.active = true;
        assert!(m.observe(s(1), 1, vec![t.clone()]));
        let p = m.project().unwrap();
        let i = Intent {
            stamp: p.stamp,
            operation: p.rows[0].click().unwrap(),
        };
        assert_eq!(i.operation, Operation::Minimize(t.id));
        assert!(m.current_proposal(&i));
        t.active = false;
        t.minimized = true;
        assert!(m.observe(s(1), 2, vec![t.clone()]));
        assert!(!m.current_proposal(&i));
        let p = m.project().unwrap();
        assert_eq!(p.rows[0].click(), Some(Operation::Restore(t.id)));
    }
    #[test]
    fn catalog_revision_and_scope_revoke_launch_authority() {
        let mut m = model();
        assert!(m.observe(s(1), 1, vec![]));
        let p = m.project().unwrap();
        let intent = Intent {
            stamp: p.stamp,
            operation: Operation::Launch("alpha.desktop".into()),
        };
        assert!(m.current_proposal(&intent));
        let applications = vec![Application {
            id: "alpha.desktop".into(),
            name: "Alpha".into(),
        }];
        let pins = vec!["alpha.desktop".into()];
        assert!(!m.catalogue(
            s(1),
            2,
            vec![applications[0].clone(), applications[0].clone()],
            pins.clone()
        ));
        let p = m.project().unwrap();
        assert!(!p.rows[0].installed);
        assert!(!m.current_proposal(&intent));
        assert!(!m.current_proposal(&Intent {
            stamp: p.stamp,
            operation: intent.operation.clone()
        }));
        assert!(!m.catalogue(s(1), 1, applications.clone(), pins.clone()));
        assert!(m.catalogue(s(1), 3, applications.clone(), pins.clone()));
        let next = Intent {
            stamp: m.project().unwrap().stamp,
            operation: intent.operation.clone(),
        };
        assert!(m.current_proposal(&next));
        assert!(m.withdraw(s(1)));
        assert!(m.begin(s(2)));
        assert!(m.observe(
            s(2),
            1,
            vec![Task {
                id: TaskId {
                    scope: s(2),
                    binding: 1
                },
                ..task(1, "alpha.desktop")
            }]
        ));
        assert!(!m.project().unwrap().rows[0].installed);
        assert!(!m.current_proposal(&next));
        assert!(!m.catalogue(s(1), 4, applications.clone(), pins.clone()));
        assert!(m.catalogue(s(2), 1, applications, pins));
        assert!(m.project().unwrap().rows[0].installed);
    }
    #[test]
    fn one_shot_live_pin_pending_then_confirmed_empty_never_proposes_duplicate_launch() {
        let mut m = model();
        let pinned = "alpha.desktop";
        let old = m.project().unwrap();
        assert_eq!(old.roster, RosterStatus::Unavailable);
        assert_eq!(old.row_operation(pinned), None);
        let first = m.refresh(s(1)).unwrap();
        let pending = m.project().unwrap();
        assert_eq!(
            (pending.roster, pending.available),
            (RosterStatus::Pending, false)
        );
        assert_eq!(pending.row_operation(pinned), None);
        let mut live = task(1, pinned);
        live.minimized = true;
        m.separate_minimized(true);
        assert!(m.complete_refresh(first, 1, vec![live.clone()]));
        let ready = m.project().unwrap();
        assert_eq!(ready.roster, RosterStatus::Confirmed);
        assert_eq!(
            ready.row_operation(pinned),
            Some(Operation::Restore(live.id))
        );
        assert_eq!(
            ready.minimized_operation(live.id),
            Some(Operation::Restore(live.id))
        );
        let old_restore = Intent {
            stamp: ready.stamp,
            operation: Operation::Restore(live.id),
        };
        assert!(m.current_proposal(&old_restore));
        let refresh = m.refresh(s(1)).unwrap();
        let pending = m.project().unwrap();
        assert_eq!(
            (pending.roster, pending.available),
            (RosterStatus::Pending, false)
        );
        assert!(pending.rows[0].windows.is_empty());
        assert!(pending.minimized.is_empty());
        assert_eq!(pending.row_operation(pinned), None);
        assert_eq!(pending.minimized_operation(live.id), None);
        assert!(!m.current_proposal(&old_restore));
        assert!(!m.current_proposal(&Intent {
            stamp: pending.stamp,
            operation: Operation::Launch(pinned.into())
        }));
        // Existing unrelated buttons remain independent of the roster.
        assert!(m.current_proposal(&Intent {
            stamp: pending.stamp,
            operation: Operation::ToggleLauncher
        }));
        assert!(m.current_proposal(&Intent {
            stamp: pending.stamp,
            operation: Operation::OpenTrash
        }));
        assert!(m.complete_refresh(refresh, 2, vec![]));
        let empty = m.project().unwrap();
        assert_eq!(
            (empty.roster, empty.available),
            (RosterStatus::Confirmed, true)
        );
        assert_eq!(
            empty.row_operation(pinned),
            Some(Operation::Launch(pinned.into()))
        );
        assert!(m.current_proposal(&Intent {
            stamp: empty.stamp,
            operation: Operation::Launch(pinned.into())
        }));
        assert!(!m.current_proposal(&old_restore));
    }
    #[test]
    fn superseded_stale_high_revision_and_terminal_incomplete_do_not_revive_roster() {
        let mut m = model();
        let f = m.refresh(s(1)).unwrap();
        let replacement = m.refresh(s(1)).unwrap();
        assert!(!m.complete_refresh(f, 100, vec![]));
        assert!(!m.fail_refresh(f));
        assert_eq!(m.project().unwrap().roster, RosterStatus::Pending);
        assert!(m.complete_refresh(replacement, 1, vec![task(1, "alpha.desktop")]));
        let ticket = m.refresh(s(1)).unwrap();
        assert!(!m.complete_refresh(ticket, 1, vec![])); // no strictly newer complete observation
        let unavailable = m.project().unwrap();
        assert_eq!(unavailable.roster, RosterStatus::Unavailable);
        assert_eq!(unavailable.row_operation("alpha.desktop"), None);
        assert!(!m.complete_refresh(ticket, 2, vec![])); // consumed exact terminal failure
        let next = m.refresh(s(1)).unwrap();
        assert!(m.fail_refresh(next)); // incomplete/unavailable outcome
        assert!(!m.fail_refresh(next));
        assert!(!m.complete_refresh(next, 3, vec![]));
        assert_eq!(m.project().unwrap().roster, RosterStatus::Unavailable);
        let malformed = m.refresh(s(1)).unwrap();
        let t = task(1, "alpha.desktop");
        assert!(!m.complete_refresh(malformed, 2, vec![t.clone(), t]));
        assert_eq!(m.project().unwrap().roster, RosterStatus::Unavailable);
        let final_ticket = m.refresh(s(1)).unwrap();
        assert!(m.complete_refresh(final_ticket, 3, vec![]));
        assert_eq!(m.project().unwrap().roster, RosterStatus::Confirmed);
    }
    #[test]
    fn old_owner_equal_scope_ticket_and_intent_cannot_replace_new_owner() {
        let mut old = model();
        let r = old.refresh(s(1)).unwrap();
        assert!(old.complete_refresh(r, 1, vec![]));
        let old_intent = Intent {
            stamp: old.project().unwrap().stamp,
            operation: Operation::Launch("alpha.desktop".into()),
        };
        let late = old.refresh(s(1)).unwrap();
        let mut replacement = model();
        let first = replacement.refresh(s(1)).unwrap();
        assert!(!replacement.complete_refresh(late, 99, vec![]));
        assert!(!replacement.fail_refresh(late));
        assert!(replacement.complete_refresh(first, 1, vec![]));
        let p = replacement.project().unwrap();
        assert_eq!(old_intent.stamp.scope, p.stamp.scope);
        assert_eq!(old_intent.stamp.revision, p.stamp.revision);
        assert_eq!(old_intent.stamp.projection, p.stamp.projection);
        assert!(!replacement.current_proposal(&old_intent)); // only owner incarnation differs
        assert!(replacement.current_proposal(&Intent {
            stamp: p.stamp,
            operation: old_intent.operation
        }));
        let t = replacement.refresh(s(1)).unwrap();
        assert!(replacement.withdraw(s(1)));
        assert!(!replacement.complete_refresh(t, 2, vec![]));
        assert!(replacement.begin(s(2)));
        let new = replacement.refresh(s(2)).unwrap();
        assert!(!replacement.complete_refresh(t, 3, vec![]));
        assert_eq!(replacement.project().unwrap().roster, RosterStatus::Pending);
        assert!(replacement.complete_refresh(new, 1, vec![]));
    }
    #[test]
    fn observation_routes_cannot_mix_within_one_authenticated_scope() {
        let mut legacy = model();
        assert!(legacy.observe(s(1), 1, vec![]));
        assert!(legacy.refresh(s(1)).is_none());
        assert_eq!(legacy.project().unwrap().roster, RosterStatus::Confirmed);
        let mut one_shot = model();
        let ticket = one_shot.refresh(s(1)).unwrap();
        assert!(!one_shot.observe(s(1), 99, vec![]));
        assert_eq!(one_shot.project().unwrap().roster, RosterStatus::Pending);
        assert!(one_shot.fail_refresh(ticket));
        assert!(!one_shot.observe(s(1), 99, vec![]));
        assert_eq!(
            one_shot.project().unwrap().roster,
            RosterStatus::Unavailable
        );
        let next = one_shot.refresh(s(1)).unwrap();
        assert!(one_shot.complete_refresh(next, 1, vec![]));
        assert!(!one_shot.observe(s(1), 2, vec![]));
        assert!(one_shot.begin(s(2)));
        assert!(one_shot.observe(s(2), 1, vec![])); // new authenticated scope chooses independently
    }
    #[test]
    fn confirmed_hidden_or_other_workspace_task_is_not_a_closed_pinned_application() {
        let mut m = model();
        let first = m.refresh(s(1)).unwrap();
        let mut hidden = task(1, "alpha.desktop");
        hidden.hidden = true;
        let mut elsewhere = task(2, "alpha.desktop");
        elsewhere.other_workspace = true;
        assert!(m.complete_refresh(first, 1, vec![hidden, elsewhere]));
        let p = m.project().unwrap();
        assert_eq!(p.roster, RosterStatus::Confirmed);
        assert!(p.rows[0].windows.is_empty()); // no unintended visibility/action expansion
        assert_eq!(p.row_operation("alpha.desktop"), None);
        assert!(!m.current_proposal(&Intent {
            stamp: p.stamp,
            operation: Operation::Launch("alpha.desktop".into())
        }));
        let unresolved = m.refresh(s(1)).unwrap();
        assert!(!m.complete_refresh(unresolved, 2, vec![task(3, "")]));
        assert_eq!(m.project().unwrap().roster, RosterStatus::Unavailable);
        assert_eq!(m.project().unwrap().row_operation("alpha.desktop"), None);
        let empty = m.refresh(s(1)).unwrap();
        assert!(m.complete_refresh(empty, 3, vec![]));
        assert_eq!(
            m.project().unwrap().row_operation("alpha.desktop"),
            Some(Operation::Launch("alpha.desktop".into()))
        );
    }
}

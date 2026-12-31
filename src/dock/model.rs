// SPDX-License-Identifier: GPL-3.0-only
//! Adapted from lawn-dock 34de19fb (src/lib.rs, compositor_tasks.rs) and the
//! pinned compositor DockModel/MinimizedWindows. No protocol authentication.
use std::collections::{BTreeMap, BTreeSet};

const MAX_TASKS: usize = 512;
const MAX_PINS: usize = 128;
const MAX_APPS: usize = 4096;
const MAX_TEXT: usize = 512;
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
    pub scope: Scope,
    pub revision: u64,
    pub projection: u64,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Row {
    pub id: String,
    pub label: String,
    pub pinned: bool,
    pub installed: bool,
    pub windows: Vec<Task>,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Projection {
    pub stamp: Stamp,
    /// Exact current installed catalog generation; separate from task revision.
    pub catalogue_revision: u64,
    pub rows: Vec<Row>,
    pub minimized: Vec<Task>,
    pub available: bool,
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
fn app_id(value: &str) -> bool {
    textual(value) && value.ends_with(".desktop") && !value.contains(['/', '\\'])
}
#[derive(Default)]
pub struct DockModel {
    scope: Option<Scope>,
    revision: u64,
    projection: u64,
    unlocked: bool,
    tasks: Option<Vec<Task>>,
    catalogue_revision: u64,
    catalogue: BTreeMap<String, String>,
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
            false
        }
    }
    /// Only the authenticated host may supply observations. A new scope
    /// invalidates every old task, projection and intent; equal or older
    /// scopes cannot reopen a revoked session. No source of authority here.
    pub fn begin(&mut self, scope: Scope) -> bool {
        if !scope.valid() || self.scope.is_some_and(|old| scope <= old) || !self.bump() {
            return false;
        }
        self.scope = Some(scope);
        self.revision = 0;
        self.catalogue_revision = 0;
        self.catalogue.clear();
        self.pins.clear();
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
        self.bump();
        true
    }
    /// Complete compositor observation, not incremental window-manager state.
    /// Malformed newer data revokes the current projection until resnapshot.
    pub fn observe(&mut self, scope: Scope, revision: u64, tasks: Vec<Task>) -> bool {
        if self.scope != Some(scope) || !self.unlocked || revision <= self.revision {
            return false;
        }
        self.revision = revision;
        let mut ids = BTreeSet::new();
        let valid = tasks.len() <= MAX_TASKS
            && tasks.iter().all(|t| {
                t.id.scope == scope
                    && t.id.binding != 0
                    && ids.insert(t.id)
                    && app_id(&t.app)
                    && (t.title.is_empty() || textual(&t.title))
                    && !(t.active && t.minimized)
            })
            && tasks.iter().filter(|t| t.active).count() <= 1;
        self.tasks = valid.then_some(tasks);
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
            scope: self.scope?,
            revision: self.revision,
            projection: self.projection,
        };
        let row = |id: &String, pinned| Row {
            id: id.clone(),
            label: self
                .catalogue
                .get(id)
                .cloned()
                .unwrap_or_else(|| id.clone()),
            pinned,
            installed: self.catalogue.contains_key(id),
            windows: Vec::new(),
        };
        let mut rows: Vec<_> = self.pins.iter().map(|id| row(id, true)).collect();
        let mut minimized = Vec::new();
        if let Some(tasks) = &self.tasks {
            for task in tasks.iter().filter(|t| !t.hidden && !t.other_workspace) {
                let i = rows
                    .iter()
                    .position(|r| r.id == task.app)
                    .unwrap_or_else(|| {
                        rows.push(row(&task.app, false));
                        rows.len() - 1
                    });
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
            available: self.tasks.is_some(),
        })
    }
    /// Resolves only a current local proposal. Does not consume a native seat
    /// serial or authorize a compositor request, launch or destructive action.
    /// A host MUST independently verify its exact current rendered surface,
    /// native press and compositor capability before dispatch; this is not a
    /// receipt and cannot be used to synthesize one.
    pub fn current_proposal(&self, intent: &Intent) -> bool {
        let Some(p) = self.project() else {
            return false;
        };
        if intent.stamp != p.stamp {
            return false;
        }
        let task = |id| p.rows.iter().flat_map(|r| &r.windows).find(|t| t.id == id);
        match &intent.operation {
            Operation::ToggleLauncher | Operation::OpenTrash => true,
            Operation::Launch(id) => {
                p.available
                    && p.rows
                        .iter()
                        .any(|r| r.id == *id && r.installed && r.windows.is_empty())
            }
            Operation::WindowMenu(id) => {
                p.available && p.rows.iter().any(|r| r.id == *id && r.windows.len() > 1)
            }
            Operation::Activate(id) => task(*id).is_some_and(|t| !t.active && !t.minimized),
            Operation::Minimize(id) => task(*id).is_some_and(|t| t.active && !t.minimized),
            Operation::Restore(id) => task(*id).is_some_and(|t| t.minimized),
            Operation::Close(id) => task(*id).is_some_and(|t| t.closeable),
        }
    }
}
impl Row {
    pub fn click(&self) -> Option<Operation> {
        match self.windows.as_slice() {
            [] if self.installed => Some(Operation::Launch(self.id.clone())),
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
}

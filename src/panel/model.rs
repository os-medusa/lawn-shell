// SPDX-License-Identifier: GPL-3.0-only
//! Source-informed port of lawn-panel 0df756f4 compositor_protocols.rs /
//! panel.rs and pinned compositor menubar. Input observations must originate
//! from an authenticated adapter; local revision checks are not authority.
use std::collections::{BTreeMap, BTreeSet};

pub const HEIGHT: u32 = 32;
const MAX_MENU_ITEMS: usize = 512;
const MAX_DEPTH: usize = 32;
pub(super) const MAX_TRAY: usize = 64;
const MAX_TEXT: usize = 512;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Session {
    pub connection: u64,
    pub generation: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stamp {
    pub session: Session,
    pub revision: u64,
}
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum StatusKind {
    Sound,
    Bluetooth,
    Network,
    Battery,
    Keyboard,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Status {
    pub kind: StatusKind,
    pub label: String,
}
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct TrayKey {
    pub service_epoch: u64,
    pub binding: u64,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrayItem {
    pub key: TrayKey,
    pub name: String,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MenuItem {
    pub id: i32,
    pub parent: i32,
    pub position: u32,
    pub label: String,
    pub visible: bool,
    pub enabled: bool,
    pub separator: bool,
    pub submenu: bool,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Menu {
    pub owner: u64,
    pub revision: u64,
    pub title: String,
    pub complete: bool,
    pub rows: Vec<MenuItem>,
}
pub(super) fn valid_text(v: &str) -> bool {
    !v.is_empty() && v.len()<=MAX_TEXT && !v.chars().any(|c| c.is_control() || matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
impl Menu {
    fn valid(&self) -> bool {
        if self.owner == 0
            || self.revision == 0
            || !valid_text(&self.title)
            || self.rows.len() > MAX_MENU_ITEMS
        {
            return false;
        }
        if !self.complete && !self.rows.is_empty() {
            return false;
        }
        let mut index = BTreeMap::new();
        let mut positions = BTreeSet::new();
        if !self.rows.iter().all(|row| {
            row.id > 0
                && (row.separator || valid_text(&row.label))
                && row.label.len() <= MAX_TEXT
                && !(row.separator && row.submenu)
                && index.insert(row.id, row).is_none()
                && positions.insert((row.parent, row.position))
        }) {
            return false;
        }
        self.rows.iter().all(|row| {
            let mut current = row;
            for _ in 0..MAX_DEPTH {
                if current.parent == 0 {
                    return true;
                }
                let Some(parent) = index
                    .get(&current.parent)
                    .filter(|p| p.submenu && !p.separator)
                else {
                    return false;
                };
                current = parent;
            }
            false
        })
    }
    pub fn children(&self, parent: i32) -> Vec<&MenuItem> {
        if !self.complete || (parent != 0 && !self.actionable(parent, true)) {
            return Vec::new();
        }
        let mut rows: Vec<_> = self
            .rows
            .iter()
            .filter(|r| r.parent == parent && r.visible)
            .collect();
        rows.sort_by_key(|r| r.position);
        let mut result: Vec<&MenuItem> = Vec::new();
        for row in rows {
            if row.separator && result.last().is_none_or(|p| p.separator) {
                continue;
            }
            result.push(row);
        }
        if result.last().is_some_and(|r| r.separator) {
            result.pop();
        }
        result
    }
    fn actionable(&self, id: i32, submenu: bool) -> bool {
        if !self.complete {
            return false;
        }
        let Some(mut row) = self
            .rows
            .iter()
            .find(|r| r.id == id && r.submenu == submenu)
        else {
            return false;
        };
        for _ in 0..MAX_DEPTH {
            if !row.enabled || !row.visible || row.separator {
                return false;
            }
            if row.parent == 0 {
                return true;
            }
            let Some(parent) = self.rows.iter().find(|r| r.id == row.parent && r.submenu) else {
                return false;
            };
            row = parent;
        }
        false
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Observation {
    pub menu: Option<Menu>,
    pub statuses: Vec<Status>,
    pub tray: Vec<TrayItem>,
    pub clock: Option<String>,
    pub control_center: bool,
    pub user_menu: bool,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Projection {
    pub stamp: Stamp,
    pub observation: Observation,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Operation {
    UserMenu,
    ControlCenter,
    Calendar,
    Status(StatusKind),
    Tray(TrayKey),
    Menu {
        owner: u64,
        revision: u64,
        id: i32,
        submenu: bool,
    },
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Intent {
    pub stamp: Stamp,
    pub operation: Operation,
}
#[derive(Default)]
pub struct PanelModel {
    session: Option<Session>,
    revision: u64,
    active: bool,
    snapshot: Option<Observation>,
}
impl PanelModel {
    pub fn begin(&mut self, session: Session) -> bool {
        if session.connection == 0
            || session.generation == 0
            || self.session.is_some_and(|s| session <= s)
        {
            return false;
        }
        self.session = Some(session);
        self.revision = 0;
        self.active = true;
        self.snapshot = None;
        true
    }
    pub fn withdraw(&mut self, session: Session) -> bool {
        if self.session != Some(session) || !self.active {
            return false;
        }
        self.active = false;
        self.snapshot = None;
        true
    }
    /// Whole snapshot from shared shell adapter, never a second tray watcher.
    /// Malformed newer data hides the old projection rather than leaving stale
    /// SNI menu targets or leaking the previous unlocked session.
    pub fn observe(&mut self, session: Session, revision: u64, mut next: Observation) -> bool {
        if self.session != Some(session) || !self.active || revision <= self.revision {
            return false;
        }
        self.revision = revision;
        let mut kinds = BTreeSet::new();
        let mut keys = BTreeSet::new();
        let valid = next.menu.as_ref().is_none_or(Menu::valid)
            && next.statuses.len() <= 5
            && next
                .statuses
                .iter()
                .all(|s| valid_text(&s.label) && kinds.insert(s.kind))
            && next.tray.len() <= MAX_TRAY
            && next.tray.iter().all(|t| {
                t.key.binding != 0
                    && t.key.service_epoch != 0
                    && valid_text(&t.name)
                    && keys.insert(t.key)
            })
            && next.clock.as_deref().is_none_or(valid_text);
        next.statuses.sort_by_key(|s| s.kind);
        self.snapshot = valid.then_some(next);
        valid
    }
    pub fn project(&self) -> Option<Projection> {
        if !self.active {
            return None;
        }
        Some(Projection {
            stamp: Stamp {
                session: self.session?,
                revision: self.revision,
            },
            observation: self.snapshot.clone()?,
        })
    }
    /// Only local exact proposal validation. Native authorized press, exact
    /// presented role, and service-owner/seat checks remain required.
    pub fn current_proposal(&self, intent: &Intent) -> bool {
        let Some(p) = self.project() else {
            return false;
        };
        if p.stamp != intent.stamp {
            return false;
        }
        let s = p.observation;
        match intent.operation {
            Operation::UserMenu => s.user_menu,
            Operation::ControlCenter => s.control_center,
            Operation::Calendar => s.clock.is_some(),
            Operation::Status(kind) => s.statuses.iter().any(|s| s.kind == kind),
            Operation::Tray(key) => s.tray.iter().any(|t| t.key == key),
            Operation::Menu {
                owner,
                revision,
                id,
                submenu,
            } => s.menu.is_some_and(|m| {
                m.owner == owner && m.revision == revision && m.actionable(id, submenu)
            }),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn session(n: u64) -> Session {
        Session {
            connection: 1,
            generation: n,
        }
    }
    fn item(id: i32, parent: i32, position: u32, submenu: bool) -> MenuItem {
        MenuItem {
            id,
            parent,
            position,
            label: "Label".into(),
            visible: true,
            enabled: true,
            separator: false,
            submenu,
        }
    }
    fn observation() -> Observation {
        Observation {
            menu: Some(Menu {
                owner: 1,
                revision: 7,
                title: "Editor".into(),
                complete: true,
                rows: vec![item(1, 0, 0, true), item(2, 1, 0, false)],
            }),
            statuses: vec![
                Status {
                    kind: StatusKind::Battery,
                    label: "78%".into(),
                },
                Status {
                    kind: StatusKind::Sound,
                    label: "Sound".into(),
                },
            ],
            tray: vec![TrayItem {
                key: TrayKey {
                    service_epoch: 1,
                    binding: 2,
                },
                name: "Tray".into(),
            }],
            clock: Some("12:30".into()),
            control_center: true,
            user_menu: true,
        }
    }
    #[test]
    fn status_order_and_exact_menu_identity() {
        let mut m = PanelModel::default();
        assert!(m.begin(session(1)));
        assert!(m.observe(session(1), 1, observation()));
        let p = m.project().unwrap();
        assert_eq!(p.observation.statuses[0].kind, StatusKind::Sound);
        let i = Intent {
            stamp: p.stamp,
            operation: Operation::Menu {
                owner: 1,
                revision: 7,
                id: 2,
                submenu: false,
            },
        };
        assert!(m.current_proposal(&i));
        let mut next = observation();
        next.menu.as_mut().unwrap().rows[0].enabled = false;
        assert!(m.observe(session(1), 2, next));
        assert!(!m.current_proposal(&i));
        assert!(!m.current_proposal(&Intent {
            stamp: m.project().unwrap().stamp,
            operation: i.operation
        }));
    }
    #[test]
    fn lock_and_reconnect_revoke_every_status() {
        let mut m = PanelModel::default();
        assert!(m.begin(session(1)));
        assert!(m.observe(session(1), 1, observation()));
        let p = m.project().unwrap();
        let i = Intent {
            stamp: p.stamp,
            operation: Operation::Tray(p.observation.tray[0].key),
        };
        assert!(m.current_proposal(&i));
        assert!(m.withdraw(session(1)));
        assert!(m.project().is_none());
        assert!(!m.observe(session(1), 2, observation()));
        assert!(!m.begin(session(1)));
        assert!(m.begin(session(2)));
        assert!(m.observe(session(2), 1, observation()));
        assert!(!m.current_proposal(&i));
    }
    #[test]
    fn malformed_new_snapshot_clears_old_and_rejects_cycles() {
        let mut m = PanelModel::default();
        assert!(m.begin(session(1)));
        assert!(m.observe(session(1), 1, observation()));
        let mut next = observation();
        next.menu.as_mut().unwrap().rows[0].parent = 1;
        assert!(!m.observe(session(1), 2, next));
        assert!(m.project().is_none());
        assert!(!m.observe(session(1), 1, observation()));
        assert!(m.observe(session(1), 3, observation()));
    }
    #[test]
    fn visible_menu_rows_preserve_positions_and_collapse_separators() {
        let mut m = observation().menu.unwrap();
        let mut sep = item(3, 1, 1, false);
        sep.separator = true;
        let mut hidden = item(4, 1, 2, false);
        hidden.visible = false;
        m.rows.extend([sep, hidden]);
        assert!(m.valid());
        assert_eq!(m.children(1).iter().map(|r| r.id).collect::<Vec<_>>(), [2]);
    }
}

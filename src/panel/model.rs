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
// A source incarnation never reappears in one authenticated Panel session.
// Do not evict a retired identity and accidentally revive its actions.
const MAX_RETIRED_MENU_OWNERS: usize = 4096;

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
/// Local witness only. A trusted adapter must provide non-reused opaque menu
/// owner incarnations and settle the source before publishing (issue #23).
/// Numeric owner identities are not ordered and no title is an owner proof.
#[derive(Default)]
struct MenuWitness {
    owner: Option<u64>,
    revision: u64,
    retired: BTreeSet<u64>,
    exhausted: bool,
}
impl MenuWitness {
    fn observe(&mut self, next: Option<&Menu>, previous: Option<&Menu>) -> bool {
        let Some(next) = next else {
            // A pending/unavailable source withdraws the confirmed menu
            // without forgetting its high-water revision or retired owners.
            return true;
        };
        if self.exhausted || next.owner == 0 || self.retired.contains(&next.owner) {
            return false;
        }
        if self.owner != Some(next.owner) {
            if let Some(old) = self.owner {
                if self.retired.len() >= MAX_RETIRED_MENU_OWNERS {
                    self.exhausted = true;
                    return false;
                }
                self.retired.insert(old);
            }
            self.owner = Some(next.owner);
            self.revision = 0;
        }
        if next.revision == 0 || next.revision < self.revision {
            return false;
        }
        if next.revision == self.revision {
            // An unrelated status/clock update may repeat an identical,
            // still-confirmed menu. A withdrawn or contradictory revision
            // cannot be re-authorized by a newer aggregate revision.
            return previous == Some(next) && next.valid();
        }
        // Even malformed newer data retires the previously confirmed
        // revision. The host must publish a genuinely new revision to recover.
        self.revision = next.revision;
        next.valid()
    }
}
#[derive(Default)]
pub struct PanelModel {
    session: Option<Session>,
    revision: u64,
    active: bool,
    snapshot: Option<Observation>,
    menu_witness: MenuWitness,
    // The tray-only cut withdraws the aggregate projection, not the
    // independently observed menu witness. Move, rather than copy, that
    // confirmation until the next genuine aggregate observation.
    menu_after_tray_cut: Option<Menu>,
    #[cfg(feature = "dbus")]
    tray_liveness: Option<super::tray_source::TrayLiveness>,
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
        self.clear_snapshot();
        self.menu_witness = MenuWitness::default();
        true
    }
    pub fn withdraw(&mut self, session: Session) -> bool {
        if self.session != Some(session) || !self.active {
            return false;
        }
        self.active = false;
        self.clear_snapshot();
        true
    }
    /// Whole snapshot from shared shell adapter, never a second tray watcher.
    /// A malformed menu withdraws only its projection and returns false; valid
    /// unrelated status/clock/tray rows remain available. Malformed other data
    /// still withdraws the whole projection. A newer aggregate revision cannot
    /// renew a stale menu revision or a retired source incarnation.
    pub(crate) fn current_session(&self, session: Session) -> bool {
        self.session == Some(session) && self.active
    }

    pub(crate) fn accepts(&self, session: Session, revision: u64) -> bool {
        self.current_session(session) && revision > self.revision
    }

    /// Only tray evidence was withdrawn. Do not manufacture a new revision
    /// or let a prior aggregate stamp authorize anything. An independently
    /// confirmed menu may repeat unchanged in the next genuine observation.
    pub(crate) fn invalidate_tray_snapshot(&mut self) {
        if let Some(old) = self.snapshot.take() {
            self.menu_after_tray_cut = old.menu;
        }
        #[cfg(feature = "dbus")]
        {
            self.tray_liveness = None;
        }
    }

    fn clear_snapshot(&mut self) {
        self.snapshot = None;
        self.menu_after_tray_cut = None;
        #[cfg(feature = "dbus")]
        {
            self.tray_liveness = None;
        }
    }

    pub(crate) fn stop(&mut self) {
        self.active = false;
        self.clear_snapshot();
    }

    #[cfg(feature = "dbus")]
    pub(crate) fn set_tray_liveness(&mut self, live: Option<super::tray_source::TrayLiveness>) {
        self.tray_liveness = live;
    }

    #[cfg(feature = "dbus")]
    pub(crate) fn tray_liveness(&self) -> Option<super::tray_source::TrayLiveness> {
        self.tray_liveness.clone()
    }

    pub(crate) fn tray_is_live(&self) -> bool {
        #[cfg(feature = "dbus")]
        if self
            .tray_liveness
            .as_ref()
            .is_some_and(|live| !live.is_live())
        {
            return false;
        }
        true
    }
    pub fn observe(&mut self, session: Session, revision: u64, mut next: Observation) -> bool {
        if !self.accepts(session, revision) {
            return false;
        }
        self.revision = revision;
        let cut_menu = self.menu_after_tray_cut.take();
        let menu_valid = self.menu_witness.observe(
            next.menu.as_ref(),
            self.snapshot
                .as_ref()
                .and_then(|s| s.menu.as_ref())
                .or(cut_menu.as_ref()),
        );
        if !menu_valid {
            next.menu = None;
        }
        let mut kinds = BTreeSet::new();
        let mut keys = BTreeSet::new();
        let valid = next.statuses.len() <= 5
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
        valid && menu_valid
    }
    pub fn project(&self) -> Option<Projection> {
        if !self.active || !self.tray_is_live() {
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
        let menu = next.menu.as_mut().unwrap();
        menu.revision = 8;
        menu.rows[0].enabled = false;
        assert!(m.observe(session(1), 2, next));
        assert!(!m.current_proposal(&i));
        assert!(!m.current_proposal(&leaf(&m.project().unwrap(), 1, 8)));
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
        let menu = next.menu.as_mut().unwrap();
        menu.revision = 8;
        menu.rows[0].parent = 1;
        assert!(!m.observe(session(1), 2, next));
        let p = m.project().unwrap();
        assert!(p.observation.menu.is_none());
        assert_eq!(p.observation.statuses.len(), 2);
        assert!(!m.observe(session(1), 1, observation()));
        let mut fresh = observation();
        fresh.menu.as_mut().unwrap().revision = 9;
        assert!(m.observe(session(1), 3, fresh));
    }
    fn leaf(p: &Projection, owner: u64, revision: u64) -> Intent {
        Intent {
            stamp: p.stamp,
            operation: Operation::Menu {
                owner,
                revision,
                id: 2,
                submenu: false,
            },
        }
    }
    fn with_menu(owner: u64, revision: u64) -> Observation {
        let mut next = observation();
        let menu = next.menu.as_mut().unwrap();
        menu.owner = owner;
        menu.revision = revision;
        next
    }
    #[test]
    fn menu_revision_cannot_be_laundered_through_new_status_revision() {
        let mut m = PanelModel::default();
        let s = session(1);
        assert!(m.begin(s));
        assert!(m.observe(s, 1, with_menu(9, 7)));
        let old = leaf(&m.project().unwrap(), 9, 7);
        assert!(m.observe(s, 2, with_menu(9, 8)));
        assert!(!m.current_proposal(&old));
        let current = leaf(&m.project().unwrap(), 9, 8);
        assert!(m.current_proposal(&current));

        let mut pending = observation();
        pending.menu = None;
        assert!(m.observe(s, 3, pending));
        assert!(!m.current_proposal(&current));
        for (aggregate, revision) in [(4, 7), (5, 8)] {
            let mut delayed = with_menu(9, revision);
            delayed.clock = Some("12:31".into());
            assert!(!m.observe(s, aggregate, delayed));
            let p = m.project().unwrap();
            assert!(p.observation.menu.is_none());
            assert_eq!(p.observation.clock.as_deref(), Some("12:31"));
            assert!(m.current_proposal(&Intent {
                stamp: p.stamp,
                operation: Operation::Calendar,
            }));
            assert!(!m.current_proposal(&leaf(&p, 9, revision)));
        }
        assert!(m.observe(s, 6, with_menu(9, 9)));
        assert!(m.current_proposal(&leaf(&m.project().unwrap(), 9, 9)));
    }
    #[test]
    fn same_revision_requires_exact_still_confirmed_menu() {
        let mut m = PanelModel::default();
        let s = session(1);
        assert!(m.begin(s));
        assert!(m.observe(s, 1, observation()));
        let old = leaf(&m.project().unwrap(), 1, 7);
        let mut status = observation();
        status.clock = Some("12:31".into());
        assert!(m.observe(s, 2, status));
        let p = m.project().unwrap();
        assert!(!m.current_proposal(&old));
        assert!(m.current_proposal(&leaf(&p, 1, 7)));

        let mut contradictory = observation();
        contradictory.menu.as_mut().unwrap().rows[1].label = "Different".into();
        assert!(!m.observe(s, 3, contradictory));
        assert!(m.project().unwrap().observation.menu.is_none());
        assert!(!m.observe(s, 4, observation()));
        assert!(!m.current_proposal(&leaf(&m.project().unwrap(), 1, 7)));
        assert!(m.observe(s, 5, with_menu(1, 8)));
        assert!(m.current_proposal(&leaf(&m.project().unwrap(), 1, 8)));
    }
    #[test]
    fn incomplete_menu_cannot_become_actionable_at_same_revision() {
        let mut m = PanelModel::default();
        let s = session(1);
        assert!(m.begin(s));
        assert!(m.observe(s, 1, observation()));
        let mut limited = with_menu(1, 8);
        let menu = limited.menu.as_mut().unwrap();
        menu.complete = false;
        menu.rows.clear();
        assert!(m.observe(s, 2, limited.clone()));
        let p = m.project().unwrap();
        assert!(p.observation.menu.as_ref().unwrap().children(0).is_empty());
        assert!(!m.current_proposal(&leaf(&p, 1, 8)));
        assert!(m.observe(s, 3, limited));
        assert!(!m.observe(s, 4, with_menu(1, 8)));
        assert!(m.project().unwrap().observation.menu.is_none());
        assert!(m.observe(s, 5, with_menu(1, 9)));
        assert!(m.current_proposal(&leaf(&m.project().unwrap(), 1, 9)));
    }
    #[test]
    fn opaque_owner_replacement_retires_old_even_when_new_menu_is_malformed() {
        let mut m = PanelModel::default();
        let s = session(1);
        assert!(m.begin(s));
        assert!(m.observe(s, 1, with_menu(99, 7)));
        // No numeric ordering: an authenticated new owner may have a
        // smaller opaque identifier and restart its own revision sequence.
        assert!(m.observe(s, 2, with_menu(5, 1)));
        let old = leaf(&m.project().unwrap(), 5, 1);
        let mut malformed = with_menu(3, 1);
        malformed.menu.as_mut().unwrap().rows[0].parent = 1;
        assert!(!m.observe(s, 3, malformed));
        assert!(!m.current_proposal(&old));
        for (aggregate, owner) in [(4, 99), (5, 5)] {
            assert!(!m.observe(s, aggregate, with_menu(owner, 100)));
            let p = m.project().unwrap();
            assert!(p.observation.menu.is_none());
            assert!(!m.current_proposal(&leaf(&p, owner, 100)));
        }
        // Corrected content at the consumed malformed revision is not
        // a new source observation.
        assert!(!m.observe(s, 6, with_menu(3, 1)));
        assert!(m.observe(s, 7, with_menu(3, 2)));
        assert!(m.current_proposal(&leaf(&m.project().unwrap(), 3, 2)));
    }
    #[test]
    fn exhausted_menu_retirement_does_not_revive_owners_or_block_status() {
        let mut m = PanelModel::default();
        let s = session(1);
        assert!(m.begin(s));
        let limit = MAX_RETIRED_MENU_OWNERS as u64 + 1;
        for owner in 1..=limit {
            assert!(m.observe(s, owner, with_menu(owner, 1)));
        }
        let old = leaf(&m.project().unwrap(), limit, 1);
        assert!(!m.observe(s, limit + 1, with_menu(limit + 1, 1)));
        assert!(!m.current_proposal(&old));
        assert!(!m.observe(s, limit + 2, with_menu(1, 2)));
        assert!(!m.observe(s, limit + 3, with_menu(limit, 2)));
        let p = m.project().unwrap();
        assert!(p.observation.menu.is_none());
        assert!(m.current_proposal(&Intent {
            stamp: p.stamp,
            operation: Operation::Calendar,
        }));
        // A genuinely new authenticated Panel session has its own local
        // incarnation set. Stale data and intents from the old session fail.
        assert!(m.begin(session(2)));
        assert!(!m.observe(s, limit + 4, with_menu(1, 3)));
        assert!(m.observe(session(2), 1, with_menu(1, 1)));
        assert!(!m.current_proposal(&old));
        assert!(m.current_proposal(&leaf(&m.project().unwrap(), 1, 1)));
    }
    #[test]
    fn malformed_non_menu_snapshot_does_not_restore_old_menu_on_replay() {
        let mut m = PanelModel::default();
        let s = session(1);
        assert!(m.begin(s));
        assert!(m.observe(s, 1, observation()));
        let mut malformed = with_menu(1, 8);
        malformed.statuses.push(malformed.statuses[0].clone());
        assert!(!m.observe(s, 2, malformed));
        assert!(m.project().is_none());
        assert!(!m.observe(s, 3, with_menu(1, 8)));
        assert!(m.project().unwrap().observation.menu.is_none());
        assert!(m.observe(s, 4, with_menu(1, 9)));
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

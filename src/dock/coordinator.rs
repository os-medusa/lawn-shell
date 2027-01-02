// SPDX-License-Identifier: GPL-3.0-only
//! One retained local Dock settings/roster coordinator. The actual host must
//! supply its own admitted scope, exact catalog and roster events; this
//! projection neither creates a native route nor dispatches a process/task.
use super::{
    model::{DockModel, Scope},
    roster_v3::{Context, Done, Extension, Inventory, RequestPin, RosterV3, Row, Start, Step},
    settings::DockSettings,
};
use crate::application_catalog::Catalog;

#[derive(Default)]
pub struct DockCoordinator {
    settings: Option<(Scope, DockSettings)>,
    roster: RosterV3,
}
impl DockCoordinator {
    pub fn settings(&self) -> Option<(Scope, &DockSettings)> {
        self.settings
            .as_ref()
            .map(|(scope, settings)| (*scope, settings))
    }
    /// Explicit, validated settings and pin order for the newly admitted
    /// scope. Before any current catalog/roster, pins render inertly.
    pub fn admit(
        &mut self,
        model: &mut DockModel,
        catalog: &Catalog,
        scope: Scope,
        settings: DockSettings,
    ) -> bool {
        self.admit_with_policy(model, catalog, scope, settings, false)
    }
    /// Native admitted inventory can group observed windows for presentation
    /// without claiming an installed association from declared app metadata.
    pub(crate) fn admit_observed(
        &mut self,
        model: &mut DockModel,
        catalog: &Catalog,
        scope: Scope,
        settings: DockSettings,
    ) -> bool {
        self.admit_with_policy(model, catalog, scope, settings, true)
    }
    fn admit_with_policy(
        &mut self,
        model: &mut DockModel,
        catalog: &Catalog,
        scope: Scope,
        settings: DockSettings,
        advisory: bool,
    ) -> bool {
        if catalog.exhausted()
            || !model.begin_with_settings(
                scope,
                settings.pins().to_vec(),
                settings.minimized_area(),
            )
        {
            return false;
        }
        if let Some((previous, _)) = self.settings() {
            self.roster.forget_scope(previous);
        }
        self.roster.set_advisory_scope(advisory.then_some(scope));
        self.settings = Some((scope, settings));
        if catalog.generation() > 0 && !self.refresh_catalog(model, catalog) {
            // A malformed or inconsistent current catalog is not accepted.
            // Withhold this entire scope rather than reporting admission.
            self.withdraw(model, scope);
            return false;
        }
        true
    }
    pub fn withdraw(&mut self, model: &mut DockModel, scope: Scope) -> bool {
        if !self.owns(scope) || !model.withdraw(scope) {
            return false;
        }
        self.roster.forget_scope(scope);
        self.roster.set_advisory_scope(None);
        self.settings = None;
        true
    }
    fn owns(&self, scope: Scope) -> bool {
        self.settings().is_some_and(|(current, _)| current == scope)
    }
    /// Catalog refresh never replaces the retained pin order and settings.
    pub fn refresh_catalog(&self, model: &mut DockModel, catalog: &Catalog) -> bool {
        let Some((scope, settings)) = self.settings() else {
            return false;
        };
        catalog.apply_dock(model, scope, settings.pins().to_vec())
    }
    /// For an actual verified relevant live notification, not an arbitrary
    /// replay of a decoded request/response. A known-current route which
    /// cannot form a new request must still invalidate its old projection.
    pub fn start(
        &mut self,
        model: &mut DockModel,
        context: Context,
        cookie: u32,
        inventory: &Inventory,
    ) -> Start {
        if !self.owns(context.scope) {
            return Start::Ignored;
        }
        let result = self.roster.start(model, context, cookie, inventory);
        if result == Start::Ignored && self.invalidate_current(model, context) {
            return Start::Unavailable;
        }
        result
    }
    /// When route replacement/loss prevents forming even a new Context,
    /// the host may invalidate its last exact current route separately.
    pub fn invalidate_current(&mut self, model: &mut DockModel, context: Context) -> bool {
        self.owns(context.scope) && self.roster.invalidate_current(model, context)
    }
    pub fn begin(
        &mut self,
        model: &mut DockModel,
        pin: RequestPin,
        cookie: u32,
        hi: u32,
        lo: u32,
        count: u32,
    ) -> Step {
        if !self.owns(pin.context().scope) {
            return Step::Ignored;
        }
        self.roster.begin(model, pin, cookie, hi, lo, count)
    }
    pub fn row(
        &mut self,
        model: &mut DockModel,
        pin: RequestPin,
        cookie: u32,
        row: Row,
        live: Option<Extension>,
    ) -> Step {
        if !self.owns(pin.context().scope) {
            return Step::Ignored;
        }
        self.roster.row(model, pin, cookie, row, live)
    }
    #[allow(
        clippy::too_many_arguments,
        reason = "Existing exact roster event and inventory fields"
    )]
    pub fn done(
        &mut self,
        model: &mut DockModel,
        pin: RequestPin,
        cookie: u32,
        hi: u32,
        lo: u32,
        status: u32,
        inventory: &Inventory,
    ) -> Done {
        if !self.owns(pin.context().scope) {
            return Done::Ignored;
        }
        self.roster
            .done(model, pin, cookie, hi, lo, status, inventory)
    }
    pub fn retire_pending(&mut self, model: &mut DockModel, pin: RequestPin) -> bool {
        self.owns(pin.context().scope) && self.roster.retire_pending(model, pin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        application_catalog::{Record, Stamp},
        dock::model::{Intent, Operation, RosterStatus, TaskId},
        launcher::{launch::EntryKind, model::App},
    };
    fn scope(epoch: u64) -> Scope {
        Scope {
            connection: 1,
            session: 1,
            epoch,
        }
    }
    fn context(epoch: u64) -> Context {
        Context {
            scope: scope(epoch),
            generation: epoch,
            compositor_owner: 1,
            manager: epoch,
            list: epoch,
        }
    }
    fn record(key: &str) -> Record {
        Record {
            app: App {
                id: key.into(),
                name: "Fixture application".into(),
                generic_name: String::new(),
                comment: String::new(),
                icon: String::new(),
                categories: vec![],
            },
            kind: EntryKind::Desktop,
            launcher_visible: true,
            dock_id: Some(key.into()),
            notification: None,
        }
    }
    fn empty() -> Inventory {
        Inventory {
            complete: true,
            ..Default::default()
        }
    }
    fn request(
        c: &mut DockCoordinator,
        m: &mut DockModel,
        context: Context,
        cookie: u32,
        inventory: &Inventory,
    ) -> RequestPin {
        let Start::Request(pin) = c.start(m, context, cookie, inventory) else {
            panic!("expected local request")
        };
        pin
    }
    fn pins(m: &DockModel) -> Vec<String> {
        m.project()
            .unwrap()
            .rows
            .into_iter()
            .filter(|r| r.pinned)
            .map(|r| r.id)
            .collect()
    }
    #[test]
    fn exact_settings_catalog_and_roster_share_one_projection() {
        let mut c = DockCoordinator::default();
        let mut m = DockModel::default();
        let mut catalog = Catalog::default();
        let settings = DockSettings::parse("pinned=['mail.desktop','editor.desktop']\n[dock]\nminimized_area=false\nmaterial='solid'").unwrap();
        assert!(c.admit(&mut m, &catalog, scope(1), settings.clone()));
        assert_eq!(pins(&m), settings.pins());
        let p = m.project().unwrap();
        assert_eq!(p.roster, RosterStatus::Unavailable);
        assert!(p.rows.iter().all(|row| !row.installed));
        assert!(catalog.begin(1));
        assert!(catalog.replace(
            Stamp {
                owner: 1,
                revision: 1
            },
            vec![record("mail.desktop")]
        ));
        assert!(c.refresh_catalog(&mut m, &catalog));
        let p = m.project().unwrap();
        assert!(p.rows[0].installed && !p.rows[1].installed);
        assert_eq!(p.row_operation("mail.desktop"), None);
        let pin = request(&mut c, &mut m, context(1), 1, &empty());
        assert_eq!(c.begin(&mut m, pin, 1, 0, 1, 0), Step::Accepted);
        assert_eq!(
            c.done(&mut m, pin, 1, 0, 1, 0, &empty()),
            Done::ConfirmedEmpty { revision: 1 }
        );
        let p = m.project().unwrap();
        let intent = Intent {
            stamp: p.stamp,
            operation: Operation::Launch("mail.desktop".into()),
        };
        assert_eq!(
            p.row_operation("mail.desktop"),
            Some(intent.operation.clone())
        );
        assert!(m.current_proposal(&intent));
        assert_eq!(p.row_operation("editor.desktop"), None);
        // Current source deliberately does not attest installed_app_id.
        // A complete nonempty observation must not masquerade as empty.
        let ext = Extension {
            handle: 2,
            task: 3,
            binding: TaskId {
                scope: scope(1),
                binding: 4,
            },
        };
        let inventory = Inventory {
            complete: true,
            handles: vec![ext.handle],
            extensions: vec![ext],
        };
        let pin = request(&mut c, &mut m, context(1), 2, &inventory);
        assert!(!m.current_proposal(&intent));
        assert_eq!(c.begin(&mut m, pin, 2, 0, 2, 1), Step::Accepted);
        assert_eq!(
            c.row(
                &mut m,
                pin,
                2,
                Row {
                    handle: ext.handle,
                    task: ext.task,
                    identifier: "fixture".into(),
                    title: "fixture".into(),
                    app_id: "mail.desktop".into(),
                    flags: 0,
                    desk: 0,
                    output: String::new(),
                    installed_app_id: String::new()
                },
                Some(ext)
            ),
            Step::Accepted
        );
        assert_eq!(
            c.done(&mut m, pin, 2, 0, 2, 0, &inventory),
            Done::CompleteInert {
                revision: 2,
                rows: 1,
                unresolved: 1
            }
        );
        assert_eq!(m.project().unwrap().row_operation("mail.desktop"), None);
        assert_eq!(pins(&m), settings.pins());
        assert!(catalog.invalidate(Stamp {
            owner: 1,
            revision: 2
        }));
        assert!(c.refresh_catalog(&mut m, &catalog));
        assert_eq!(pins(&m), settings.pins());
        assert!(m.project().unwrap().rows.iter().all(|r| !r.installed));
        assert_eq!(c.settings(), Some((scope(1), &settings)));
    }
    #[test]
    fn exact_current_unformable_request_revokes_but_stale_route_cannot() {
        let mut c = DockCoordinator::default();
        let mut m = DockModel::default();
        let mut catalog = Catalog::default();
        assert!(catalog.begin(1));
        assert!(catalog.replace(
            Stamp {
                owner: 1,
                revision: 1
            },
            vec![record("mail.desktop")]
        ));
        let settings = DockSettings::parse("pinned=['mail.desktop']").unwrap();
        assert!(c.admit(&mut m, &catalog, scope(1), settings));
        let current = context(1);
        let pin = request(&mut c, &mut m, current, 1, &empty());
        assert_eq!(c.begin(&mut m, pin, 1, 0, 1, 0), Step::Accepted);
        assert_eq!(
            c.done(&mut m, pin, 1, 0, 1, 0, &empty()),
            Done::ConfirmedEmpty { revision: 1 }
        );
        let prior = Intent {
            stamp: m.project().unwrap().stamp,
            operation: Operation::Launch("mail.desktop".into()),
        };
        assert!(m.current_proposal(&prior));
        let stale = Context {
            manager: 0,
            ..current
        };
        assert_eq!(c.start(&mut m, stale, 0, &empty()), Start::Ignored);
        assert!(!c.invalidate_current(&mut m, stale));
        assert!(m.current_proposal(&prior));
        // The host observed a real relevant change but cannot form a new
        // cookie. A duplicate cookie is not a replacement observation.
        assert_eq!(c.start(&mut m, current, 1, &empty()), Start::Unavailable);
        assert_eq!(m.project().unwrap().roster, RosterStatus::Unavailable);
        assert!(!m.current_proposal(&prior));
        let next = request(&mut c, &mut m, current, 2, &empty());
        assert_eq!(c.begin(&mut m, next, 2, 0, 2, 0), Step::Accepted);
        // Even during an incomplete response, a relevant current event with
        // no cookie revokes the captured request and never resurrects it.
        assert_eq!(c.start(&mut m, current, 0, &empty()), Start::Unavailable);
        assert_eq!(c.done(&mut m, next, 2, 0, 2, 0, &empty()), Done::Ignored);
        assert_eq!(m.project().unwrap().roster, RosterStatus::Unavailable);
        let fresh = request(&mut c, &mut m, current, 3, &empty());
        assert_eq!(c.begin(&mut m, fresh, 3, 0, 2, 0), Step::Accepted);
        assert_eq!(
            c.done(&mut m, fresh, 3, 0, 2, 0, &empty()),
            Done::ConfirmedEmpty { revision: 2 }
        );
        assert!(c.invalidate_current(&mut m, current));
        assert_eq!(m.project().unwrap().roster, RosterStatus::Unavailable);
    }
    #[test]
    fn scope_withdrawal_and_replacement_do_not_resurrect_request_or_pin_order() {
        let mut c = DockCoordinator::default();
        let mut m = DockModel::default();
        let catalog = Catalog::default();
        let s1 = DockSettings::parse("pinned=['old.desktop']").unwrap();
        let s2 = DockSettings::parse("pinned=['new.desktop']").unwrap();
        assert!(c.admit(&mut m, &catalog, scope(1), s1.clone()));
        let old = request(&mut c, &mut m, context(1), 1, &empty());
        assert!(!c.admit(&mut m, &catalog, scope(1), s2.clone()));
        assert_eq!(c.settings(), Some((scope(1), &s1)));
        assert!(!c.withdraw(&mut m, scope(2)));
        assert!(c.withdraw(&mut m, scope(1)));
        assert!(m.project().is_none());
        assert!(c.settings().is_none());
        assert_eq!(c.done(&mut m, old, 1, 0, 1, 0, &empty()), Done::Ignored);
        assert!(c.admit(&mut m, &catalog, scope(2), s2.clone()));
        assert_eq!(c.start(&mut m, context(1), 2, &empty()), Start::Ignored);
        assert_eq!(pins(&m), s2.pins());
        assert!(
            request(&mut c, &mut m, context(2), 1, &empty())
                .context()
                .scope
                == scope(2)
        );
        assert!(!c.retire_pending(&mut m, old));
        assert_eq!(m.project().unwrap().roster, RosterStatus::Pending);
    }
}

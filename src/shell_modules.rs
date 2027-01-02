// SPDX-License-Identifier: GPL-3.0-only
//! One foreground owner for dormant local Shell models. Installing this
//! Global starts no D-Bus service, filesystem access, Wayland role or task.
//! Verified host observations must enter each module's existing admission
//! interface. No shared reset can discard a pending launch/capture receipt.
#[cfg(feature = "dbus")]
use crate::gpui_worker::{GpuiSerialWorker, ShellClock};
use crate::{
    application_catalog::{Catalog, CatalogFence, Record, Stamp},
    catalog_runtime::CatalogRuntime,
    clipboard_history::picker::PickerState,
    control_center::interaction::ControlCenter,
    dock::{
        coordinator::DockCoordinator,
        model::{DockModel, Scope as DockScope},
        roster_v3::{self, RequestPin},
        settings::DockSettings,
    },
    launcher::{config::StartupLayout, launch::Launcher, locale::LauncherLocale},
    notification::{
        admission::Controller,
        storage::{Application as NotificationApplication, NotificationSettings},
    },
    osd::model::OsdModel,
    panel::{model::PanelModel, snapshot::PanelSnapshot},
    screenshot_ui::model::CaptureUi,
};
use gpui::{App, Global};
use std::cmp::Ordering;

/// Local observation result, not a registry authentication/presentation receipt.
/// If generation exhaustion occurs, the verified host must revoke real
/// module contexts and withhold dispatch. Host must likewise withhold dispatch
/// if a current consumer projection was rejected. Never manufacture replacement scopes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CatalogUpdate {
    pub accepted: bool,
    pub generation: u64,
    pub advanced: bool,
    pub launcher_updated: bool,
    pub dock_updated: Option<bool>,
    pub exhausted: bool,
}

pub struct ShellModules {
    catalog: Catalog,
    #[cfg(all(
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    scoped_host: crate::scoped_host::Host,
    #[cfg(feature = "native-output-inventory")]
    native_geometry: crate::display_geometry::native::NativeGeometry,
    #[cfg(feature = "native-output-inventory")]
    _native_geometry_quit: gpui::Subscription,
    registry_runtime: Option<CatalogRuntime>,
    registry_route_selected: bool,
    notification_admission: std::rc::Rc<std::cell::RefCell<Controller>>,
    #[cfg(all(
        feature = "dbus",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    notification_assets:
        std::rc::Rc<std::cell::RefCell<crate::notification::frame_assets::FrameAssets>>,
    #[cfg(all(
        feature = "dbus",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    notification_host: std::cell::RefCell<std::rc::Weak<()>>,
    // The eventual verified host binds the single actual service. Never
    // create a second NotificationState/Coordinator while this is live.
    #[cfg(feature = "dbus")]
    pub(crate) live_notifications: Option<crate::notification::host::Attached>,
    #[cfg(feature = "dbus")]
    pub(crate) notifications_stopped: bool,
    #[cfg(feature = "dbus")]
    _notification_quit: gpui::Subscription,
    #[cfg(feature = "dbus")]
    clock: ShellClock,
    #[cfg(feature = "dbus")]
    worker: GpuiSerialWorker,
    osd: OsdModel,
    control_center: ControlCenter,
    launcher: Launcher,
    clipboard: PickerState,
    screenshot: CaptureUi,
    dock: DockModel,
    dock_coordinator: DockCoordinator,
    panel: PanelSnapshot,
}
impl Global for ShellModules {}
impl ShellModules {
    /// Only the shared shell_app installation constructs this composition.
    pub(crate) fn new(cx: &App, launcher_layout: StartupLayout) -> Self {
        #[cfg(feature = "dbus")]
        let executor = cx.background_executor();
        #[cfg(not(feature = "dbus"))]
        let _ = cx;
        Self {
            catalog: Catalog::default(),
            #[cfg(all(
                feature = "native-frame-presentation",
                feature = "native-output-inventory"
            ))]
            scoped_host: crate::scoped_host::Host::install(cx),
            #[cfg(feature = "native-output-inventory")]
            native_geometry: crate::display_geometry::native::NativeGeometry::default(),
            #[cfg(feature = "native-output-inventory")]
            _native_geometry_quit: cx.on_app_quit(|app| {
                if app.has_global::<ShellModules>() {
                    let modules = app.global_mut::<ShellModules>();
                    modules.native_geometry.retire();
                    #[cfg(feature = "native-frame-presentation")]
                    modules.scoped_host.retire();
                    #[cfg(feature = "dbus")]
                    modules.retire_panel_tray();
                }
                async {}
            }),
            registry_runtime: None,
            registry_route_selected: false,
            notification_admission: Default::default(),
            #[cfg(all(
                feature = "dbus",
                feature = "native-frame-presentation",
                feature = "native-output-inventory"
            ))]
            notification_assets: Default::default(),
            #[cfg(all(
                feature = "dbus",
                feature = "native-frame-presentation",
                feature = "native-output-inventory"
            ))]
            notification_host: Default::default(),
            #[cfg(feature = "dbus")]
            live_notifications: None,
            #[cfg(feature = "dbus")]
            notifications_stopped: false,
            #[cfg(feature = "dbus")]
            _notification_quit: cx.on_app_quit(|app| {
                crate::notification::host::stop_app(app);
                async {}
            }),
            #[cfg(feature = "dbus")]
            clock: ShellClock::new(executor),
            #[cfg(feature = "dbus")]
            worker: GpuiSerialWorker::new(executor),
            osd: OsdModel::default(),
            control_center: ControlCenter::default(),
            launcher: Launcher::new(launcher_layout.into_layout()),
            clipboard: PickerState::default(),
            screenshot: CaptureUi::default(),
            dock: DockModel::default(),
            dock_coordinator: DockCoordinator::default(),
            panel: PanelSnapshot::default(),
        }
    }
    /// The existing foreground host's single native output observer. It starts
    /// unbound; an independently verified current session/connection must be
    /// provided before reading. No output, role or service starts on install.
    /// Use App::update_global (BorrowAppContext) when a method borrows App.
    #[cfg(feature = "native-output-inventory")]
    pub fn native_geometry(&self) -> &crate::display_geometry::native::NativeGeometry {
        &self.native_geometry
    }

    #[cfg(feature = "native-output-inventory")]
    pub fn native_geometry_mut(&mut self) -> &mut crate::display_geometry::native::NativeGeometry {
        &mut self.native_geometry
    }

    /// Read the current revision on this App's original renderer. Await its
    /// invalidation for native changes, then read again. Recheck here before
    /// use, including after awaits: a retained revision does not keep the
    /// Shell host alive. No role, input, presentation or readiness follows.
    #[cfg(all(
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub fn scoped_host_observation(
        cx: &App,
    ) -> Result<gpui::LawnShellHostObservation, crate::scoped_host::ObservationError> {
        cx.try_global::<Self>()
            .ok_or(crate::scoped_host::ObservationError::Unavailable)?
            .scoped_host
            .read(cx)
    }

    #[cfg(all(
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(crate) fn retire_scoped_host(&self) {
        self.scoped_host.retire();
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }
    /// Host-only observed registry replacement. No watcher or scanner is
    /// started. Owner/session authority must come from the verified host.
    pub fn begin_catalog(&mut self, owner: u64) -> CatalogUpdate {
        let before = self.catalog.generation();
        let accepted = !self.registry_route_selected && self.catalog.begin(owner);
        self.publish_catalog_projection(before, accepted, None)
    }
    /// A complete already-verified observation. Malformed newer data advances
    /// the current generation and revokes old consumer catalogs even when
    /// replace returns false; stale data never changes the current projection.
    /// Detached fallback when no explicit verified session locale is available.
    pub fn observe_catalog(&mut self, stamp: Stamp, rows: Vec<Record>) -> CatalogUpdate {
        self.observe_catalog_inner(stamp, rows, None)
    }
    /// The verified host chooses the source locale before consuming this
    /// catalog generation. Applying a second comparator after the shared
    /// Launcher projection would be stale, not a locale change.
    pub fn observe_catalog_with_locale(
        &mut self,
        stamp: Stamp,
        rows: Vec<Record>,
        locale: &LauncherLocale,
    ) -> CatalogUpdate {
        self.observe_catalog_inner(stamp, rows, Some(locale))
    }
    fn observe_catalog_inner(
        &mut self,
        stamp: Stamp,
        rows: Vec<Record>,
        locale: Option<&LauncherLocale>,
    ) -> CatalogUpdate {
        let before = self.catalog.generation();
        let accepted = !self.registry_route_selected && self.catalog.replace(stamp, rows);
        self.publish_catalog_projection(before, accepted, locale)
    }
    pub fn invalidate_catalog(&mut self, stamp: Stamp) -> CatalogUpdate {
        let before = self.catalog.generation();
        let accepted = !self.registry_route_selected && self.catalog.invalidate(stamp);
        self.publish_catalog_projection(before, accepted, None)
    }
    /// One explicit host-owned Registry route. A detached observation cannot
    /// replace it, even after a fault; only a new native owner may restart it.
    pub(crate) fn reserve_registry_owner(&mut self, fence: CatalogFence) -> Option<u64> {
        if self
            .registry_runtime
            .as_ref()
            .is_some_and(CatalogRuntime::is_live)
        {
            return None;
        }
        // A retired task is already fenced and disconnected. Its old retained
        // handle can be dropped before installing the next exact incarnation.
        drop(self.registry_runtime.take());
        let owner = self.catalog.next_owner()?;
        let before = self.catalog.generation();
        self.registry_route_selected = true;
        if !self.catalog.begin(owner) {
            return None;
        }
        if !self.catalog.bind_fence(owner, fence.clone()) {
            self.stop_registry_owner(owner, true);
            return None;
        }
        self.launcher.bind_catalog_fence(fence.clone());
        self.dock.bind_catalog_fence(fence);
        let update = self.publish_catalog_projection(before, true, None);
        if Self::projection_accepted(update) {
            self.catalog.mark_projection_unavailable();
            Some(owner)
        } else {
            self.stop_registry_owner(owner, true);
            None
        }
    }
    pub(crate) fn install_registry_runtime(&mut self, runtime: CatalogRuntime) -> bool {
        if self.registry_runtime.is_some() || !self.catalog.owns(runtime.owner()) {
            return false;
        }
        self.registry_runtime = Some(runtime);
        true
    }
    pub(crate) fn registry_owner_current(&self, owner: u64) -> bool {
        self.catalog.owns(owner)
            && self
                .registry_runtime
                .as_ref()
                .is_some_and(|runtime| runtime.owner() == owner && runtime.is_live())
    }
    fn projection_accepted(update: CatalogUpdate) -> bool {
        update.advanced
            && !update.exhausted
            && update.launcher_updated
            && update.dock_updated.is_none_or(|ok| ok)
    }
    pub(crate) fn registry_barrier(&mut self, stamp: Stamp) -> bool {
        if !self.registry_owner_current(stamp.owner) {
            return false;
        }
        let before = self.catalog.generation();
        let accepted = self.catalog.incomplete(stamp);
        let update = self.publish_catalog_projection(before, accepted, None);
        let ok = accepted && Self::projection_accepted(update);
        if ok {
            self.catalog.mark_projection_unavailable();
        }
        ok
    }
    pub(crate) fn registry_complete(
        &mut self,
        stamp: Stamp,
        rows: Option<Vec<Record>>,
        locale: &LauncherLocale,
        fence: &CatalogFence,
    ) -> bool {
        if !self.registry_owner_current(stamp.owner) {
            return false;
        }
        let before = self.catalog.generation();
        let accepted = match rows {
            Some(rows) => self.catalog.replace(stamp, rows),
            // The exact current observation was complete, but a bounded
            // source projection could not be validated; never certify empty.
            None => {
                self.catalog.invalidate(stamp);
                false
            }
        };
        // This call runs on the one foreground owner after the Toolkit
        // dispatch has returned. No callbacks are run during projection.
        if accepted {
            fence.publish(self.catalog.generation());
        } else {
            fence.revoke();
        }
        let update = self.publish_catalog_projection(before, accepted, Some(locale));
        let ok = Self::projection_accepted(update);
        if !ok {
            fence.revoke();
        } else if !accepted {
            self.catalog.mark_projection_unavailable();
        }
        ok
    }
    /// Exact owner withdrawal is not an invented Registry revision. Allows a
    /// faulting task to retire itself without dropping its own Task handle
    /// while that future is currently executing.
    pub(crate) fn stop_registry_owner(&mut self, owner: u64, cancel_task: bool) {
        if let Some(runtime) = self
            .registry_runtime
            .as_mut()
            .filter(|r| r.owner() == owner)
        {
            runtime.retire(cancel_task);
        }
        let before = self.catalog.generation();
        let accepted = self.catalog.withdraw_owner(owner);
        let update = self.publish_catalog_projection(before, accepted, None);
        if accepted && Self::projection_accepted(update) {
            self.catalog.mark_projection_unavailable();
        }
    }
    pub(crate) fn stop_application_catalog(&mut self) {
        if let Some(owner) = self.registry_runtime.as_ref().map(CatalogRuntime::owner) {
            self.stop_registry_owner(owner, true);
        }
    }
    fn publish_catalog_projection(
        &mut self,
        before: u64,
        accepted: bool,
        locale: Option<&LauncherLocale>,
    ) -> CatalogUpdate {
        let generation = self.catalog.generation();
        let advanced = generation != before;
        let exhausted = self.catalog.exhausted();
        let mut launcher_updated = false;
        let mut dock_updated = None;
        if advanced && !exhausted {
            launcher_updated = match locale {
                Some(locale) => locale.apply_catalog(&self.catalog, &mut self.launcher),
                None => self.catalog.apply_launcher(&mut self.launcher),
            };
            // Use only the already-admitted exact Dock scope and its retained
            // pin metadata, not a guessed owner or new filesystem lookup.
            if self.dock_coordinator.settings().is_some() {
                dock_updated = Some(
                    self.dock_coordinator
                        .refresh_catalog(&mut self.dock, &self.catalog),
                );
            } else if let Some(p) = self.dock.project() {
                let pins = p
                    .rows
                    .into_iter()
                    .filter(|r| r.pinned)
                    .map(|r| r.id)
                    .collect();
                dock_updated = Some(self.catalog.apply_dock(&mut self.dock, p.stamp.scope, pins));
            }
        }
        #[cfg(all(
            feature = "dbus",
            feature = "native-frame-presentation",
            feature = "native-output-inventory"
        ))]
        if advanced && let Some(runtime) = self.notification_runtime() {
            runtime.wake();
        }
        CatalogUpdate {
            accepted,
            generation,
            advanced,
            launcher_updated,
            dock_updated,
            exhausted,
        }
    }
    /// Re-project the one current catalog into a genuinely admitted new Dock
    /// scope with the exact persisted pin metadata supplied by its host.
    /// Does not begin/admit a scope, create pins externally or launch anything.
    pub fn project_catalog_to_dock(&mut self, scope: DockScope, pins: Vec<String>) -> bool {
        if self.dock_coordinator.settings().is_some() {
            return false;
        }
        self.catalog.apply_dock(&mut self.dock, scope, pins)
    }
    /// The verified host supplies its existing scope and an explicit parsed
    /// Lawn settings snapshot. No new role or host-side effect is created.
    pub fn admit_dock_scope(&mut self, scope: DockScope, settings: DockSettings) -> bool {
        self.dock_coordinator
            .admit(&mut self.dock, &self.catalog, scope, settings)
    }
    /// Local presentation entry for the actual native adapter, after its
    /// independently admitted session, role and surface lifetime. Task ids
    /// must still come from the exact live extension receipts; declared
    /// app metadata is never native authority. No grants or effects here.
    pub fn admit_observed_dock_scope(&mut self, scope: DockScope, settings: DockSettings) -> bool {
        self.dock_coordinator
            .admit_observed(&mut self.dock, &self.catalog, scope, settings)
    }
    pub fn dock_settings(&self) -> Option<(DockScope, &DockSettings)> {
        self.dock_coordinator.settings()
    }
    /// One current model/settings pair for a stock or retained strip. A
    /// withdrawn/other scope has no presentation, and pending remains pending.
    pub fn dock_render_input(
        &self,
    ) -> Option<(
        crate::dock::model::Projection,
        crate::dock::presentation::DockOptions,
    )> {
        let (scope, settings) = self.dock_settings()?;
        let projection = self.dock.project()?;
        (projection.stamp.scope == scope).then_some((projection, settings.options()))
    }
    pub fn withdraw_dock_scope(&mut self, scope: DockScope) -> bool {
        self.dock_coordinator.withdraw(&mut self.dock, scope)
    }
    pub fn dock_roster_start(
        &mut self,
        context: roster_v3::Context,
        cookie: u32,
        inventory: &roster_v3::Inventory,
    ) -> roster_v3::Start {
        self.dock_coordinator
            .start(&mut self.dock, context, cookie, inventory)
    }
    /// Actual relevant change on the exact last route when a replacement
    /// request/context cannot be formed; stale contexts remain inert.
    pub fn dock_roster_invalidate(&mut self, context: roster_v3::Context) -> bool {
        self.dock_coordinator
            .invalidate_current(&mut self.dock, context)
    }
    pub fn dock_roster_begin(
        &mut self,
        pin: RequestPin,
        cookie: u32,
        hi: u32,
        lo: u32,
        count: u32,
    ) -> roster_v3::Step {
        self.dock_coordinator
            .begin(&mut self.dock, pin, cookie, hi, lo, count)
    }
    pub fn dock_roster_row(
        &mut self,
        pin: RequestPin,
        cookie: u32,
        row: roster_v3::Row,
        live: Option<roster_v3::Extension>,
    ) -> roster_v3::Step {
        self.dock_coordinator
            .row(&mut self.dock, pin, cookie, row, live)
    }
    pub fn dock_roster_done(
        &mut self,
        pin: RequestPin,
        cookie: u32,
        hi: u32,
        lo: u32,
        status: u32,
        inventory: &roster_v3::Inventory,
    ) -> roster_v3::Done {
        self.dock_coordinator
            .done(&mut self.dock, pin, cookie, hi, lo, status, inventory)
    }
    pub fn dock_roster_retire(&mut self, pin: RequestPin) -> bool {
        self.dock_coordinator.retire_pending(&mut self.dock, pin)
    }
    /// Display projection only, bound to this single current generation.
    /// No changes to stored settings; lost/incomplete catalog yields no rows.
    pub fn notification_catalog(
        &self,
        settings: &NotificationSettings,
        compare: impl Fn(&str, &str) -> Ordering,
    ) -> (u64, Vec<NotificationApplication>) {
        (
            self.catalog.generation(),
            self.catalog.notification_projection(settings, compare),
        )
    }
    pub fn notification_admission(&self) -> std::cell::Ref<'_, Controller> {
        self.notification_admission.borrow()
    }
    // The native notification host holds this same foreground controller;
    // matching numeric epochs in a different controller are not authority.
    #[cfg(all(
        feature = "dbus",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(crate) fn notification_controller(&self) -> &std::rc::Rc<std::cell::RefCell<Controller>> {
        &self.notification_admission
    }
    #[cfg(all(
        feature = "dbus",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(crate) fn notification_assets(
        &self,
    ) -> &std::rc::Rc<std::cell::RefCell<crate::notification::frame_assets::FrameAssets>> {
        &self.notification_assets
    }
    #[cfg(all(
        feature = "dbus",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(crate) fn reserve_notification_host(&self) -> Option<std::rc::Rc<()>> {
        let mut slot = self.notification_host.borrow_mut();
        if slot.upgrade().is_some() {
            return None;
        }
        let reservation = std::rc::Rc::new(());
        *slot = std::rc::Rc::downgrade(&reservation);
        Some(reservation)
    }
    #[cfg(feature = "dbus")]
    pub fn live_notifications(&self) -> Option<crate::notification::host::NotificationView<'_>> {
        self.live_notifications.as_ref()?.current()
    }
    #[cfg(all(
        feature = "dbus",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(crate) fn notification_runtime(
        &self,
    ) -> Option<&std::rc::Rc<crate::notification::runtime::State>> {
        self.live_notifications.as_ref()?.presentation.as_ref()
    }
    /// One monotonic origin for future verified foreground jobs. UTC time
    /// remains display-only. No actual timer is armed by installation.
    #[cfg(feature = "dbus")]
    pub fn clock(&self) -> &ShellClock {
        &self.clock
    }
    /// This adapter uses the existing App executor. Cloning it does NOT
    /// globally serialize unrelated jobs: each module owner must await its
    /// own current job before another event is applied.
    #[cfg(feature = "dbus")]
    pub fn worker(&self) -> &GpuiSerialWorker {
        &self.worker
    }
    pub fn osd(&self) -> &OsdModel {
        &self.osd
    }
    pub fn control_center(&self) -> &ControlCenter {
        &self.control_center
    }
    pub fn launcher(&self) -> &Launcher {
        &self.launcher
    }
    pub fn clipboard(&self) -> &PickerState {
        &self.clipboard
    }
    pub fn screenshot(&self) -> &CaptureUi {
        &self.screenshot
    }
    pub fn dock(&self) -> &DockModel {
        &self.dock
    }
    /// Existing Panel host must supply its actual current session/role and
    /// presented-frame observations to this source-only coordinator.
    pub fn panel_snapshot(&mut self) -> &mut PanelSnapshot {
        &mut self.panel
    }
    /// The shared App's one existing Panel content adapter. Read the same
    /// aggregate snapshot and frame-bound tray visuals that the actual
    /// host observed; no second model, catalogue, service, window or
    /// native role is created. Its callbacks are local proposals only.
    pub fn render_panel(
        pin: crate::panel::tray_view::FramePin,
        dispatch: crate::panel::view::Dispatch,
        window: &mut gpui::Window,
        cx: &App,
    ) -> Option<gpui::Div> {
        cx.try_global::<Self>()?
            .panel
            .render_bound(pin, dispatch, window, cx)
    }
    #[cfg(all(feature = "dbus", feature = "native-output-inventory"))]
    pub(crate) fn install_panel_tray(&mut self, bus: zbus::Connection) -> bool {
        self.panel.install_source(bus)
    }
    #[cfg(all(feature = "dbus", feature = "native-output-inventory"))]
    pub(crate) fn retire_panel_tray(&mut self) {
        self.panel.stop();
    }
    pub fn panel(&self) -> &PanelModel {
        self.panel.model()
    }
}
#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::*;
    use crate::launcher::model::Layout;
    use crate::shell_app::{HostError, install};
    use lawn_toolkit::ui::application::Application;
    #[gpui::test]
    fn shared_app_installs_dormant_modules_once_and_does_not_reset(cx: &mut gpui::TestAppContext) {
        cx.update(|app| {
            assert!(app.try_global::<ShellModules>().is_none());
            assert!(install(app).is_ok());
            assert_eq!(Application::current(app).application_id(), "lawn-shell");
            let modules = app.global_mut::<ShellModules>();
            assert!(modules.catalog().current().is_none());
            assert!(modules.notification_admission().admission().is_none());
            #[cfg(feature = "dbus")]
            {
                assert!(modules.live_notifications().is_none());
                // The virtual scheduler and both adapters are App-owned; no
                // task, service or actual clock timer has been started.
                let mono = modules.clock().now_ms().1;
                assert_eq!(modules.clock().clone().now_ms().1, mono);
                let _same_executor = modules.worker().clone();
            }
            assert!(modules.osd().snapshot(0).is_none());
            assert!(modules.control_center().frame().unwrap().is_none());
            assert!(!modules.launcher().has_catalog());
            assert!(!modules.launcher().is_busy());
            assert!(modules.clipboard().rows().is_empty());
            assert!(modules.clipboard().current_index().is_none());
            assert!(modules.screenshot().host().is_none());
            assert!(!modules.screenshot().can_capture());
            assert!(modules.dock().project().is_none());
            assert!(modules.panel().project().is_none());
            // A harmless local, unbound filter proves duplicate install
            // doesn't reconstruct/reinitialize any module.
            assert!(modules.clipboard.set_filter("local draft", &[], 0));
            assert_eq!(install(app), Err(HostError::AlreadyInstalled));
            assert_eq!(
                app.global_mut::<ShellModules>().clipboard().filter(),
                "local draft"
            );
        });
    }
    #[gpui::test]
    fn dock_catalog_roster_uses_persisted_options_in_actual_stock_strip(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{
            dock::{
                model::{Intent, Operation},
                strip::{DockStrip, StripSample},
                view::{self, Dispatch},
            },
            launcher::{launch::EntryKind, model::App as LauncherApp},
        };
        use gpui::{Context, IntoElement, Modifiers, Render, Window, point};
        use std::{cell::RefCell, rc::Rc};
        struct Fixture {
            dispatch: Dispatch,
        }
        impl Render for Fixture {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let modules = cx.global::<ShellModules>();
                let (projection, options) = modules.dock_render_input().unwrap();
                view::strip(&projection, options, 800, self.dispatch.clone(), window, cx).unwrap()
            }
        }
        let scope = DockScope {
            connection: 1,
            session: 1,
            epoch: 1,
        };
        let context = roster_v3::Context {
            scope,
            generation: 1,
            compositor_owner: 1,
            manager: 1,
            list: 1,
        };
        let empty = roster_v3::Inventory {
            complete: true,
            ..Default::default()
        };
        let settings = DockSettings::parse(
            "pinned=['mail.desktop','editor.desktop']\n[dock]\nicon_size=44\nmaterial='solid'",
        )
        .unwrap();
        cx.update(|app| {
            assert!(install(app).is_ok());
            let modules = app.global_mut::<ShellModules>();
            assert!(modules.admit_dock_scope(scope, settings.clone()));
            assert!(modules.begin_catalog(1).accepted);
            assert_eq!(
                modules
                    .observe_catalog(
                        Stamp {
                            owner: 1,
                            revision: 1
                        },
                        vec![Record {
                            app: LauncherApp {
                                id: "mail".into(),
                                name: "Mail".into(),
                                ..Default::default()
                            },
                            kind: EntryKind::Desktop,
                            launcher_visible: true,
                            dock_id: Some("mail.desktop".into()),
                            notification: None,
                        }]
                    )
                    .dock_updated,
                Some(true)
            );
            assert!(!modules.project_catalog_to_dock(scope, vec!["changed.desktop".into()]));
            assert_eq!(modules.dock_settings(), Some((scope, &settings)));
        });
        let emitted = Rc::new(RefCell::new(Vec::<Intent>::new()));
        let sink = emitted.clone();
        let (entity, visual) = cx.add_window_view(move |_, _| Fixture {
            dispatch: Rc::new(move |i, _| sink.borrow_mut().push(i)),
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let mail = visual.debug_bounds("dock-app-0").unwrap();
        let editor = visual.debug_bounds("dock-app-1").unwrap();
        assert!(mail.right() < editor.left());
        let click = point(
            mail.left() + mail.size.width / 2.,
            mail.top() + mail.size.height / 2.,
        );
        visual.simulate_click(click, Modifiers::default());
        assert!(emitted.borrow().is_empty());
        let mut retained = DockStrip::default();
        let sample = |options, now_ms| StripSample {
            width: 800,
            height: 100,
            scale: 1.,
            now_ms,
            motion_allowed: false,
            trash_full: false,
            options,
        };
        let frame = visual.update(|_, app| {
            let modules = app.global_mut::<ShellModules>();
            let roster_v3::Start::Request(pin) = modules.dock_roster_start(context, 1, &empty)
            else {
                panic!("expected local request")
            };
            assert_eq!(
                modules.dock_roster_begin(pin, 1, 0, 1, 0),
                roster_v3::Step::Accepted
            );
            assert_eq!(
                modules.dock_roster_done(pin, 1, 0, 1, 0, &empty),
                roster_v3::Done::ConfirmedEmpty { revision: 1 }
            );
            let (projection, options) = modules.dock_render_input().unwrap();
            assert_eq!(options.icon_size, 44);
            retained
                .prepare(Some(&projection), sample(options, 1.))
                .unwrap()
        });
        assert!(
            frame
                .targets()
                .iter()
                .any(|t| t.intent.operation == Operation::Launch("mail.desktop".into()))
        );
        visual.update(|_, cx| entity.update(cx, |_, cx| cx.notify()));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_click(click, Modifiers::default());
        assert_eq!(emitted.borrow().len(), 1);
        assert_eq!(
            emitted.borrow()[0].operation,
            Operation::Launch("mail.desktop".into())
        );
        visual.update(|_, app| {
            let modules = app.global_mut::<ShellModules>();
            assert!(modules.dock().current_proposal(&emitted.borrow()[0]));
            let roster_v3::Start::Request(pin) = modules.dock_roster_start(context, 2, &empty)
            else {
                panic!("expected pending refresh")
            };
            let (projection, options) = modules.dock_render_input().unwrap();
            assert!(
                retained
                    .prepare(Some(&projection), sample(options, 2.))
                    .is_none()
            );
            assert!(!retained.is_current(&frame));
            assert!(!modules.dock().current_proposal(&emitted.borrow()[0]));
            assert!(modules.dock_roster_retire(pin));
            assert_eq!(modules.dock_settings(), Some((scope, &settings)));
        });
        visual.update(|_, cx| entity.update(cx, |_, cx| cx.notify()));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_click(click, Modifiers::default());
        assert_eq!(emitted.borrow().len(), 1);
    }
    #[gpui::test]
    fn shared_app_installs_preloaded_launcher_layout_once(cx: &mut gpui::TestAppContext) {
        use crate::{
            launcher::{
                config::{Paths, StartupLayout},
                launch::{ContextPin, ViewPin},
                model::Folder,
            },
            shell_app::install_with_launcher_layout,
        };
        use std::{fs, os::unix::fs::PermissionsExt};

        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::new(temp.path().join("config")).unwrap();
        let file = paths.shared_path();
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::set_permissions(
            file.parent().unwrap().parent().unwrap(),
            fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        fs::set_permissions(file.parent().unwrap(), fs::Permissions::from_mode(0o700)).unwrap();
        // Literal legacy schema, not a model-generated save.
        let bytes = br#"schema = 1
initialized = true
order = ["mail.desktop", "folder:7", "terminal.desktop"]
favorites = ["notes.desktop", "mail.desktop"]
known = ["notes.desktop", "old.desktop", "mail.desktop", "editor.desktop", "terminal.desktop"]
new_installed = ["notes.desktop"]

[[folders]]
id = "folder:7"
name = "Work"
children = ["editor.desktop", "notes.desktop"]
"#;
        fs::write(&file, bytes).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        let expected = Layout {
            initialized: true,
            order: vec![
                "mail.desktop".into(),
                "folder:7".into(),
                "terminal.desktop".into(),
            ],
            folders: vec![Folder {
                id: "folder:7".into(),
                name: "Work".into(),
                children: vec!["editor.desktop".into(), "notes.desktop".into()],
            }],
            favorites: vec!["notes.desktop".into(), "mail.desktop".into()],
            known: vec![
                "notes.desktop".into(),
                "old.desktop".into(),
                "mail.desktop".into(),
                "editor.desktop".into(),
                "terminal.desktop".into(),
            ],
            new_installed: vec!["notes.desktop".into()],
        };
        let startup = paths.load_startup_layout().unwrap();
        cx.update(|app| {
            assert!(app.try_global::<ShellModules>().is_none());
            assert!(install_with_launcher_layout(app, startup).is_ok());
            assert_eq!(Application::current(app).application_id(), "lawn-shell");
            let modules = app.global_mut::<ShellModules>();
            assert_eq!(modules.launcher().model().layout(), &expected);
            assert!(modules.catalog().current().is_none());
            assert!(modules.notification_admission().admission().is_none());
            assert!(!modules.launcher().has_catalog());
            assert!(!modules.launcher().is_busy());
            assert!(modules.launcher().model().visible_rows().is_empty());
            assert!(modules.dock().project().is_none());
            assert!(modules.panel().project().is_none());
            let unobserved = ViewPin {
                context: ContextPin {
                    authority: 1,
                    session: 1,
                    output: 1,
                },
                context_revision: 1,
                catalog: 1,
                frame: 1,
            };
            assert!(
                !modules
                    .launcher
                    .presented(unobserved, vec!["mail.desktop".into()])
            );
            assert!(
                modules
                    .launcher
                    .request_launch(unobserved, "mail.desktop")
                    .is_none()
            );
            assert_eq!(
                install_with_launcher_layout(app, StartupLayout::default()),
                Err(HostError::AlreadyInstalled)
            );
            assert_eq!(
                app.global::<ShellModules>().launcher().model().layout(),
                &expected
            );
        });
        assert_eq!(fs::read(&file).unwrap(), bytes);
        assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);
    }

    #[gpui::test]
    fn shared_app_missing_launcher_layout_is_default_and_no_file_created(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{launcher::config::Paths, shell_app::install_with_launcher_layout};
        use std::{fs, os::unix::fs::PermissionsExt};

        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("missing");
        let paths = Paths::new(missing.clone()).unwrap();
        let bad_paths = Paths::new(temp.path().join("malformed")).unwrap();
        let bad_file = bad_paths.shared_path();
        let malformed = b"schema = 1\ninitialized = true\n";
        fs::create_dir_all(bad_file.parent().unwrap()).unwrap();
        fs::set_permissions(
            bad_file.parent().unwrap().parent().unwrap(),
            fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        fs::set_permissions(
            bad_file.parent().unwrap(),
            fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        fs::write(&bad_file, malformed).unwrap();
        fs::set_permissions(&bad_file, fs::Permissions::from_mode(0o600)).unwrap();

        // A malformed file cannot supply a startup value. An explicitly
        // missing state can, with no directory creation.
        assert_eq!(
            bad_paths.load_startup_layout().err().unwrap().kind(),
            std::io::ErrorKind::InvalidData
        );
        let startup = paths.load_startup_layout().unwrap();
        cx.update(|app| {
            assert!(app.try_global::<ShellModules>().is_none());
            assert!(app.try_global::<Application>().is_none());
            assert!(install_with_launcher_layout(app, startup).is_ok());
            let modules = app.global::<ShellModules>();
            assert_eq!(modules.launcher().model().layout(), &Layout::default());
            assert!(!modules.launcher().has_catalog());
        });
        assert!(!missing.exists());
        assert_eq!(fs::read(&bad_file).unwrap(), malformed);
    }
    #[gpui::test]
    fn one_catalog_projects_both_consumers_and_revokes_on_invalid_newer(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{
            application_catalog::{NotificationDisplay, NotificationLink},
            dock::model::{Task, TaskId},
            launcher::{launch::EntryKind, model::App as LauncherApp},
            notification::model::ApplicationMode,
        };
        cx.update(|app| {
            assert!(install(app).is_ok());
            let modules = app.global_mut::<ShellModules>();
            let scope = DockScope {
                connection: 1,
                session: 1,
                epoch: 1,
            };
            // Fixture-only observations; no actual session/seat/role claim.
            assert!(modules.dock.begin(scope));
            assert!(modules.dock.observe(
                scope,
                1,
                vec![Task {
                    id: TaskId { scope, binding: 1 },
                    app: "explicit-mail.desktop".into(),
                    title: "Synthetic window".into(),
                    active: false,
                    minimized: false,
                    hidden: false,
                    other_workspace: false,
                    closeable: true,
                }]
            ));
            let outcome = modules.begin_catalog(1);
            assert!(outcome.accepted && outcome.advanced && outcome.launcher_updated);
            assert_eq!(outcome.dock_updated, Some(true));
            let record = Record {
                app: LauncherApp {
                    id: "mail".into(),
                    name: "Mail".into(),
                    icon: "mail-icon".into(),
                    ..Default::default()
                },
                kind: EntryKind::Desktop,
                launcher_visible: true,
                dock_id: Some("explicit-mail.desktop".into()),
                notification: Some(NotificationLink {
                    key: "mail".into(),
                    display: NotificationDisplay::Shown,
                }),
            };
            let first = Stamp {
                owner: 1,
                revision: 1,
            };
            let update = modules.observe_catalog(first, vec![record.clone()]);
            assert!(update.accepted && update.advanced && update.launcher_updated);
            assert_eq!(update.dock_updated, Some(true));
            assert!(modules.launcher().has_catalog());
            assert_eq!(modules.launcher().model().visible_rows()[0].id, "mail");
            let dock = modules.dock().project().unwrap();
            assert!(dock.rows[0].installed);
            assert_eq!(dock.rows[0].label, "Mail");
            let mut settings = NotificationSettings::default();
            for key in ["mail", "unknown"] {
                settings.applications.insert(
                    key.into(),
                    NotificationApplication {
                        key: key.into(),
                        name: "Stored".into(),
                        icon: "old".into(),
                        mode: ApplicationMode::Off,
                    },
                );
            }
            let (generation, rows) = modules.notification_catalog(&settings, str::cmp);
            assert_eq!(generation, update.generation);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].name, "Mail");
            assert_eq!(rows[0].mode, ApplicationMode::Off);
            assert_eq!(settings.applications["mail"].name, "Stored");
            let stale = modules.observe_catalog(first, vec![]);
            assert!(!stale.accepted && !stale.advanced && modules.launcher().has_catalog());
            let invalid = modules.observe_catalog(
                Stamp {
                    owner: 1,
                    revision: 2,
                },
                vec![record.clone(), record],
            );
            assert!(!invalid.accepted && invalid.advanced && invalid.launcher_updated);
            assert_eq!(invalid.dock_updated, Some(true));
            assert!(!modules.launcher().has_catalog());
            assert!(!modules.dock().project().unwrap().rows[0].installed);
            let (generation, rows) = modules.notification_catalog(&settings, str::cmp);
            assert_eq!(generation, invalid.generation);
            assert!(rows.is_empty());
            assert!(modules.dock.withdraw(scope));
            let new_scope = DockScope { epoch: 2, ..scope };
            assert!(!modules.project_catalog_to_dock(scope, vec!["explicit-mail.desktop".into()]));
            assert!(modules.dock.begin(new_scope));
            assert!(
                modules.project_catalog_to_dock(new_scope, vec!["explicit-mail.desktop".into()])
            );
            let dock = modules.dock().project().unwrap();
            let row = &dock.rows[0];
            assert!(row.pinned && !row.installed);
            assert!(!modules.screenshot().can_capture());
        });
    }

    #[gpui::test]
    fn explicit_locale_is_used_before_the_shared_catalog_generation_is_consumed(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{
            application_catalog::{NotificationDisplay, NotificationLink},
            dock::model::{Task, TaskId},
            launcher::{launch::EntryKind, model::App as LauncherApp},
            notification::model::ApplicationMode,
        };
        cx.update(|app| {
            assert!(install(app).is_ok());
            let modules = app.global_mut::<ShellModules>();
            let scope = DockScope {
                connection: 1,
                session: 1,
                epoch: 1,
            };
            assert!(modules.dock.begin(scope));
            assert!(modules.dock.observe(
                scope,
                1,
                vec![Task {
                    id: TaskId { scope, binding: 1 },
                    app: "upper.desktop".into(),
                    title: "Synthetic window".into(),
                    active: false,
                    minimized: false,
                    hidden: false,
                    other_workspace: false,
                    closeable: true,
                }]
            ));
            assert!(modules.begin_catalog(1).accepted);
            let record = |id: &str, name: &str| Record {
                app: LauncherApp {
                    id: id.into(),
                    name: name.into(),
                    ..Default::default()
                },
                kind: EntryKind::Desktop,
                launcher_visible: true,
                dock_id: Some(format!("{id}.desktop")),
                notification: Some(NotificationLink {
                    key: id.into(),
                    display: NotificationDisplay::Shown,
                }),
            };
            let stamp = Stamp {
                owner: 1,
                revision: 1,
            };
            let locale = LauncherLocale::new("C");
            assert_eq!(locale.compare("Z", "a"), Ordering::Less);
            let update = modules.observe_catalog_with_locale(
                stamp,
                vec![record("lower", "a"), record("upper", "Z")],
                &locale,
            );
            assert!(update.accepted && update.advanced && update.launcher_updated);
            assert_eq!(update.dock_updated, Some(true));
            let ids = |launcher: &Launcher| {
                launcher
                    .model()
                    .ordered_rows()
                    .into_iter()
                    .map(|row| row.id)
                    .collect::<Vec<_>>()
            };
            assert_eq!(ids(modules.launcher()), ["upper", "lower"]);

            // Contrast with the detached fallback: if the global projection
            // had consumed this revision first with it, reapplying the
            // source locale would be rejected by the Launcher revision gate.
            let mut fallback = Launcher::new(Layout::default());
            assert!(modules.catalog().apply_launcher(&mut fallback));
            assert_eq!(ids(&fallback), ["lower", "upper"]);
            assert!(!locale.apply_catalog(modules.catalog(), &mut fallback));

            let dock = modules.dock().project().unwrap();
            assert_eq!(dock.catalogue_revision, update.generation);
            assert!(dock.rows[0].installed);
            assert_eq!(dock.rows[0].label, "Z");
            let mut settings = NotificationSettings::default();
            settings.applications.insert(
                "upper".into(),
                NotificationApplication {
                    key: "upper".into(),
                    name: "Stored".into(),
                    icon: "old".into(),
                    mode: ApplicationMode::Off,
                },
            );
            let (generation, rows) = modules.notification_catalog(&settings, str::cmp);
            assert_eq!(generation, update.generation);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].name, "Z");
            assert_eq!(rows[0].mode, ApplicationMode::Off);

            let stale = modules.observe_catalog(stamp, vec![]);
            assert!(!stale.accepted && !stale.advanced && !stale.launcher_updated);
            assert_eq!(stale.generation, update.generation);
            assert_eq!(ids(modules.launcher()), ["upper", "lower"]);
        });
    }
}

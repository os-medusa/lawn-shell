// SPDX-License-Identifier: GPL-3.0-only
//! One ordinary Shell notification component. The authenticated supervisor
//! must complete the real writer handoff and use notification::host::attach
//! first. This module adds visual work to that same exact foreground consumer;
//! no service, second driver, new name, role or input is created here.
use super::{
    admission::{Controller, Output, Owner, Role, SessionStamp, SessionStatus},
    cache_image::{ImageRowPin, PinnedNotificationImages},
    coordinator::{NotificationCoordinator, SessionState},
    dbus::NotificationStop,
    frame_assets::release_unbound_owned,
    host::{self, Attachment},
    model::Notification,
    presentation::{Admission, BannerKey},
    surface_host::SurfaceHost,
    thumbnails::{ThumbnailBuilder, ThumbnailRequest},
};
use crate::{
    display_geometry::mapping::MappingPin,
    gpui_worker::{NotificationLoop, WakeOwner},
    launcher::locale::LauncherLocale,
    shell_modules::ShellModules,
};
use gpui::{
    AnyWindowHandle, App, AsyncApp, Task, WaylandConnectionObservation, WaylandSurfaceObservation,
    Window,
};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync::Arc,
};

/// Existing verified same-output native Window is a text/layout measurement
/// anchor, never a notification role, scope or input receipt.
#[derive(Clone, Eq, PartialEq)]
struct Placement {
    output: Output,
    mapping: MappingPin,
    anchor: AnyWindowHandle,
    root: WaylandSurfaceObservation,
}
impl Placement {
    fn matching_window(&self, w: &Window, cx: &App) -> bool {
        w.window_handle() == self.anchor
            && self.root.is_current()
            && cx.wayland_connection_observation().as_ref() == Some(self.root.connection())
            && w.wayland_surface_observation().as_ref() == Some(&self.root)
            && w.display(cx)
                .is_some_and(|d| u64::from(d.id()) == self.output.display)
    }
    fn mapping_current(&self, control: &Controller, owner: Owner, cx: &App) -> bool {
        control
            .admission()
            .is_some_and(|a| control.is_admitted_owner(owner, a))
            && control.selected_output() == Some(self.output)
            && self.root.is_current()
            && cx.wayland_connection_observation().as_ref() == Some(self.root.connection())
            && cx
                .try_global::<ShellModules>()
                .and_then(|modules| {
                    modules
                        .native_geometry()
                        .target(self.mapping, self.output.identity, cx)
                })
                .is_some_and(|target| self.output.matches_row(target.row()))
    }
}
fn placement(
    control: &Rc<RefCell<Controller>>,
    owner: Owner,
    mapping: MappingPin,
    anchor: AnyWindowHandle,
    cx: &mut App,
) -> Option<Placement> {
    let output = control.borrow().selected_output()?;
    anchor
        .update(cx, |_, w, app| {
            let observed = Placement {
                output,
                mapping,
                anchor,
                root: w.wayland_surface_observation()?,
            };
            (observed.matching_window(w, app)
                && observed.mapping_current(&control.borrow(), owner, app))
            .then_some(observed)
        })
        .ok()
        .flatten()
}

/// A passive immutable copy of the sole committed service view. No second
/// mutable model, image ownership or action authority. Old pixels may remain
/// while a serial worker owns the service only if runtime/session/lifetimes
/// and the exact current Controller frame still allow them.
#[derive(Clone)]
pub(crate) struct ViewSnapshot {
    pub(super) session: SessionState,
    pub(super) center_open: bool,
    pub(super) banners_suppressed: bool,
    pub(super) banners: Vec<(BannerKey, Notification)>,
    pub(super) history_generation: u64,
    pub(super) history: Vec<Notification>,
    pub(super) dnd: bool,
}
impl ViewSnapshot {
    pub(super) fn capture(service: &NotificationCoordinator) -> Option<Self> {
        let state = service.state();
        let mut banners = state
            .banners()
            .map(|note| {
                Some((
                    BannerKey {
                        id: note.id,
                        generation: state.banner_generation(note.id)?,
                    },
                    note.clone(),
                ))
            })
            .collect::<Option<Vec<_>>>()?;
        banners.reverse();
        Some(Self {
            session: service.session_state(),
            center_open: service.center_open(),
            banners_suppressed: state.banners_suppressed(),
            banners,
            history_generation: state.history_generation(),
            history: if service.center_open() {
                state.history().to_vec()
            } else {
                Vec::new()
            },
            dnd: service.settings().do_not_disturb,
        })
    }
    pub(super) fn can_present(&self) -> bool {
        self.session == SessionState::Unlocked
    }
    fn same_visual(&self, other: &Self) -> bool {
        self.session == other.session
            && self.center_open == other.center_open
            && self.banners_suppressed == other.banners_suppressed
            && self.banners == other.banners
            && (!self.center_open
                || (self.history_generation == other.history_generation
                    && self.history == other.history
                    && self.dnd == other.dnd))
    }
}
#[derive(Clone, Eq, PartialEq)]
struct BannerProjection {
    admission: Admission,
    placement: Placement,
    rows: Vec<(BannerKey, Notification)>,
}
pub(crate) struct State {
    attachment: Attachment,
    owner: Owner,
    service_owner: WakeOwner,
    control: Rc<RefCell<Controller>>,
    connection: WaylandConnectionObservation,
    surface: RefCell<Option<SurfaceHost>>,
    placement: RefCell<Option<Placement>>,
    live: Cell<bool>,
    suppression_done: Cell<Option<SessionStamp>>,
    stop: NotificationStop,
    view: RefCell<Option<Rc<ViewSnapshot>>>,
    wake: async_channel::Sender<()>,
    ended: async_channel::Sender<()>,
    sequence: Cell<u64>,
    locale: LauncherLocale,
    projected: RefCell<Option<BannerProjection>>,
    catalog: RefCell<Option<Vec<super::storage::Application>>>,
    retirement: RefCell<Option<Task<()>>>,
}
impl State {
    fn belongs(&self, cx: &App) -> bool {
        cx.try_global::<ShellModules>().is_some_and(|m| {
            Rc::ptr_eq(&self.control, m.notification_controller())
                && m.live_notifications
                    .as_ref()
                    .is_some_and(|slot| slot.matches(&self.attachment))
                && m.notification_runtime()
                    .is_some_and(|r| std::ptr::eq(r.as_ref(), self))
        })
    }
    fn session(&self, cx: &App) -> Option<SessionState> {
        if !self.belongs(cx)
            || !self.live.get()
            || !self.stop.is_current()
            || !self.connection.is_current()
            || cx.wayland_connection_observation().as_ref() != Some(&self.connection)
        {
            return None;
        }
        let (_, status) = self.control.borrow().observed_session(self.owner)?;
        Some(match status {
            SessionStatus::ActiveUnlocked => SessionState::Unlocked,
            SessionStatus::Unknown => SessionState::Unknown,
            _ => SessionState::Locked,
        })
    }
    fn pending_suppression(&self) -> Option<SessionStamp> {
        self.control
            .borrow()
            .suppression_stamp(self.owner)
            .filter(|stamp| self.suppression_done.get() != Some(*stamp))
    }
    pub(crate) fn wake(&self) {
        let _ = self.wake.try_send(());
    }
    fn stop_now(&self) {
        self.live.set(false);
        self.stop.stop();
        self.view.borrow_mut().take();
        self.control.borrow_mut().disconnect(self.owner);
        self.wake.close();
        self.ended.close();
    }
    pub(super) fn retire(&self, cx: &mut App) {
        self.stop_now();
        self.retirement.borrow_mut().take();
        // The exact Attached has already been removed; this owned host
        // still synchronously withdraws its resources, without affecting
        // a replacement's separate Controller/SurfaceHost records.
        if let Some(surface) = self.surface.borrow_mut().take() {
            surface.shutdown(cx);
        }
    }
    fn hide(&self, cx: &mut App) {
        // The last attempted projection no longer describes an owned frame
        // once its surfaces are withdrawn. A placement can change A -> B -> A
        // before the next driver turn; even an equal freshly checked proposal
        // must not borrow the previous mount. Clear before release callbacks.
        self.projected.borrow_mut().take();
        if let Some(surface) = self.surface.borrow().as_ref() {
            surface.shutdown(cx);
        }
    }
    fn capacity(&self, cx: &mut App) -> bool {
        let assets = cx.global::<ShellModules>().notification_assets().clone();
        let available = assets
            .borrow_mut()
            .has_capacity(&self.control.borrow(), Role::Banners, cx);
        available
    }
    fn take(&self, cx: &mut App) -> Option<NotificationLoop> {
        self.session(cx)?;
        host::take_loop(cx, &self.attachment)
    }
    pub(super) fn publish_after_worker(&self, service: &NotificationLoop, cx: &mut App) -> bool {
        let Some(actual) = self.session(cx) else {
            return false;
        };
        if service.owner() != self.service_owner {
            return false;
        }
        let next = service
            .coordinator()
            .and_then(ViewSnapshot::capture)
            .filter(|v| v.session == actual && self.pending_suppression().is_none())
            .map(Rc::new);
        let changed = {
            let old = self.view.borrow();
            match (old.as_deref(), next.as_deref()) {
                (Some(old), Some(next)) => !old.same_visual(next),
                (None, None) => false,
                _ => true,
            }
        };
        if changed {
            self.hide(cx);
        }
        if self.session(cx) != Some(actual) {
            return false;
        }
        *self.view.borrow_mut() = next;
        true
    }
    pub(super) fn wake_from_release(&self, cx: &App) {
        if self.session(cx).is_some() {
            self.wake();
        }
    }
    pub(crate) fn view(&self, owner: WakeOwner, cx: &App) -> Option<Rc<ViewSnapshot>> {
        if owner != self.service_owner {
            return None;
        }
        let actual = self.session(cx)?;
        if self.pending_suppression().is_some() {
            return None;
        }
        let view = self.view.borrow().clone()?;
        (view.session == actual && view.can_present()).then_some(view)
    }
    fn proposal(&self, cx: &App) -> Option<BannerProjection> {
        if self.session(cx)? != SessionState::Unlocked || self.pending_suppression().is_some() {
            return None;
        }
        let place = self.placement.borrow().clone()?;
        let control = self.control.borrow();
        let admission = control.admission()?;
        if !place.mapping_current(&control, self.owner, cx) {
            return None;
        }
        let service = cx
            .try_global::<ShellModules>()?
            .live_notifications()?
            .coordinator()?;
        if !service.can_present() || service.center_open() || service.state().banners_suppressed() {
            return None;
        }
        let view = ViewSnapshot::capture(service)?;
        Some(BannerProjection {
            admission,
            placement: place,
            rows: view.banners,
        })
    }
    /// Revalidate actual rows/anchor then run existing exact image and
    /// measurement registry, Controller preparation, and native root mount.
    fn show_banners(
        &self,
        proposal: &BannerProjection,
        sequence: u64,
        loaded: Vec<(ThumbnailRequest, PinnedNotificationImages)>,
        cx: &mut App,
    ) -> bool {
        // A withdrawal can clear the serial attempt while images are loading,
        // even if the freshly observed placement and rows become equal again.
        if self.projected.borrow().as_ref() != Some(proposal)
            || self.proposal(cx).as_ref() != Some(proposal)
            || proposal.rows.is_empty()
        {
            return false;
        }
        let place = &proposal.placement;
        place
            .anchor
            .update(cx, |_, w, app| {
                if self.projected.borrow().as_ref() != Some(proposal)
                    || !place.matching_window(w, app)
                    || self.proposal(app).as_ref() != Some(proposal)
                {
                    return false;
                }
                let Some(service) = app
                    .global::<ShellModules>()
                    .live_notifications()
                    .and_then(|s| s.coordinator())
                else {
                    return false;
                };
                let mut images = ThumbnailBuilder::new(
                    proposal.admission,
                    sequence,
                    service.state().history_generation(),
                );
                for (original, loaded) in loaded {
                    let Some((key, note)) = proposal.rows.iter().find(|(key, _)| {
                        original.pin()
                            == (ImageRowPin::Banner {
                                id: key.id,
                                generation: key.generation,
                            })
                    }) else {
                        continue;
                    };
                    let Some(current) =
                        ThumbnailRequest::banner(proposal.admission, sequence, *key, note)
                    else {
                        continue;
                    };
                    images.accept(&current, &original, loaded, app);
                }
                let assets = app.global::<ShellModules>().notification_assets().clone();
                let mut assets = assets.borrow_mut();
                let Some(pin) = assets.begin_measure(
                    &self.control.borrow(),
                    self.owner,
                    Role::Banners,
                    Arc::new(images.finish()),
                    app,
                ) else {
                    return false;
                };
                let measured =
                    assets.measure_banners(&self.control.borrow(), pin, &proposal.rows, w, app);
                let Some((width, height, content)) = measured else {
                    assets.cancel_measure(pin, app);
                    return false;
                };
                let surface = self
                    .control
                    .borrow()
                    .next_surface(self.owner, proposal.admission);
                let frame = surface.and_then(|surface| {
                    self.control.borrow_mut().prepare(
                        proposal.admission,
                        surface,
                        place.output,
                        width,
                        height,
                        content,
                    )
                });
                let Some(frame) = frame else {
                    assets.cancel_measure(pin, app);
                    return false;
                };
                if !assets.bind_prepared(&self.control.borrow(), pin, frame.clone(), app) {
                    self.control.borrow_mut().withdraw(frame.pin);
                    assets.cancel_measure(pin, app);
                    return false;
                }
                drop(assets);
                // Passive mount cannot receive input or arm a banner timeout.
                // No genuine installed native input receipt exists yet.
                if !self.surface.borrow().as_ref().is_some_and(|surface| {
                    surface.open_banners(frame.clone(), place.mapping, Rc::new(|_, _| {}), app)
                }) {
                    self.control.borrow_mut().withdraw(frame.pin);
                    let assets = app.global::<ShellModules>().notification_assets().clone();
                    release_unbound_owned(&self.control, &assets, self.owner, &frame, app);
                    return false;
                }
                true
            })
            .unwrap_or(false)
    }
}

/// Existing supervisor holds this reader after a genuine service handoff.
/// It supplies actual current mapping/context changes, not raw session flags.
#[derive(Clone)]
pub struct NotificationHost {
    state: Weak<State>,
    ended: async_channel::Receiver<()>,
}
impl NotificationHost {
    pub fn is_current(&self, cx: &App) -> bool {
        self.state
            .upgrade()
            .is_some_and(|s| s.session(cx).is_some())
    }
    pub async fn retired(&self) {
        let _ = self.ended.recv().await;
    }
    /// Call after applying a real ordered session/output observation to the
    /// notification Controller. Withdrawal precedes any worker wait.
    pub fn host_changed(&self, cx: &mut App) {
        let Some(state) = self.state.upgrade().filter(|s| s.belongs(cx)) else {
            return;
        };
        if state.session(cx).is_none() {
            host::retire(cx, &state.attachment);
            return;
        }
        let mismatch = state
            .view
            .borrow()
            .as_ref()
            .is_some_and(|v| state.session(cx) != Some(v.session));
        if mismatch || state.pending_suppression().is_some() {
            state.view.borrow_mut().take();
            state.hide(cx);
        }
        if let Some(surface) = state.surface.borrow().as_ref() {
            surface.reconcile(cx);
        }
        let valid = state
            .placement
            .borrow()
            .as_ref()
            .is_some_and(|p| p.mapping_current(&state.control.borrow(), state.owner, cx));
        if !valid {
            state.placement.borrow_mut().take();
            state.hide(cx);
        }
        state.wake();
    }
    pub fn set_placement(
        &self,
        mapping: MappingPin,
        anchor: AnyWindowHandle,
        cx: &mut App,
    ) -> bool {
        let Some(state) = self.state.upgrade().filter(|s| s.belongs(cx)) else {
            return false;
        };
        if state.session(cx).is_none() {
            host::retire(cx, &state.attachment);
            return false;
        }
        let next = placement(&state.control, state.owner, mapping, anchor, cx);
        if *state.placement.borrow() != next {
            state.hide(cx);
            *state.placement.borrow_mut() = next;
        }
        state.wake();
        let valid = state.placement.borrow().is_some();
        valid
    }
    pub fn stop(&self, cx: &mut App) {
        if let Some(state) = self.state.upgrade().filter(|s| s.belongs(cx)) {
            host::retire(cx, &state.attachment);
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.stop_now();
    }
}

/// Add passive native presentation to the exact already-attached service.
/// The verified supervisor supplies independent current Controller owner,
/// mapping and native same-output measurement root. No name/role opens here,
/// no second service consumer, no guessed input or timer admission. Call
/// while the attached service is idle; later real handoff/host changes use
/// the returned exact reader, never a new service owner.
pub fn attach_presentation(
    attachment: &Attachment,
    owner: Owner,
    mapping: MappingPin,
    anchor: AnyWindowHandle,
    locale: LauncherLocale,
    cx: &mut App,
) -> Option<NotificationHost> {
    let (control, service_owner, stop, wake) = {
        let modules = cx.try_global::<ShellModules>()?;
        let slot = modules
            .live_notifications
            .as_ref()
            .filter(|s| s.matches(attachment) && s.presentation.is_none())?;
        let (service, wake) = slot.presentation_parts()?;
        let coordinator = service.coordinator()?;
        if coordinator.can_present() || coordinator.session_state() != SessionState::Unknown {
            return None;
        }
        let stop = service.stop_handle().filter(NotificationStop::is_current)?;
        (
            modules.notification_controller().clone(),
            service.owner(),
            stop,
            wake,
        )
    };
    let admission = control.borrow().admission()?;
    if !control.borrow().is_admitted_owner(owner, admission) {
        return None;
    }
    let connection = cx
        .wayland_connection_observation()
        .filter(|c| c.is_current())?;
    let place = placement(&control, owner, mapping, anchor, cx)?;
    // Updating an existing measurement window may flush App effects;
    // recheck the exact Attached and original service before reserving.
    let view = {
        let modules = cx.try_global::<ShellModules>()?;
        let slot = modules
            .live_notifications
            .as_ref()
            .filter(|s| s.matches(attachment) && s.presentation.is_none())?;
        let (service, _) = slot.presentation_parts()?;
        let coordinator = service.coordinator()?;
        if service.owner() != service_owner
            || !stop.is_current()
            || !place.mapping_current(&control.borrow(), owner, cx)
            || coordinator.session_state() != SessionState::Unknown
            || coordinator.can_present()
        {
            return None;
        }
        Rc::new(ViewSnapshot::capture(coordinator)?)
    };
    let surface = SurfaceHost::for_notifications(owner, cx)?;
    let (ended, retired) = async_channel::bounded(1);
    let state = Rc::new(State {
        attachment: attachment.clone(),
        owner,
        service_owner,
        control,
        connection,
        surface: RefCell::new(Some(surface)),
        placement: RefCell::new(Some(place)),
        live: Cell::new(true),
        suppression_done: Cell::new(None),
        stop,
        view: RefCell::new(Some(view)),
        wake,
        ended,
        sequence: Cell::new(0),
        locale,
        projected: RefCell::new(None),
        catalog: RefCell::new(None),
        retirement: RefCell::new(None),
    });
    let retirement = cx.spawn({
        let weak = Rc::downgrade(&state);
        let connection = state.connection.clone();
        let stop = state.stop.clone();
        async move |cx: &mut AsyncApp| {
            // A read-only liveness witness on existing transport must
            // withdraw old pixels even while its single worker owns Live.
            futures_lite::future::race(connection.retired(), stop.retired()).await;
            if let Some(state) = weak.upgrade() {
                cx.update(|app| {
                    if state.belongs(app) {
                        // The current callback is returning after exact
                        // retirement; do not cancel its own foreground poll.
                        if let Some(task) = state.retirement.borrow_mut().take() {
                            task.detach();
                        }
                        host::retire(app, &state.attachment);
                    }
                });
            }
        }
    });
    *state.retirement.borrow_mut() = Some(retirement);
    let handle = NotificationHost {
        state: Rc::downgrade(&state),
        ended: retired,
    };
    cx.global_mut::<ShellModules>()
        .live_notifications
        .as_mut()
        .filter(|s| s.matches(attachment) && s.presentation.is_none())?
        .presentation = Some(state.clone());
    state.wake();
    Some(handle)
}

pub(super) enum Step {
    Worked,
    Idle,
    Stopped,
}
impl State {
    fn restore(&self, service: NotificationLoop, cx: &mut AsyncApp) -> bool {
        cx.update(|app| host::restore_loop(app, &self.attachment, service))
    }
    /// A single finite native work step run by the existing host::drive
    /// consumer. The existing real wire Wake is held by that caller until
    /// ordered lifecycle and catalog reconciliation are complete.
    pub(super) async fn before_wire(&self, wire_pending: bool, cx: &mut AsyncApp) -> Step {
        let Some((wanted, actual, suppression)) = cx.update(|app| {
            let wanted = self.session(app)?;
            let service = app
                .try_global::<ShellModules>()?
                .live_notifications()?
                .coordinator()?;
            Some((wanted, service.session_state(), self.pending_suppression()))
        }) else {
            return Step::Stopped;
        };
        if let Some(stamp) = suppression {
            cx.update(|app| self.hide(app));
            let Some(mut service) = cx.update(|app| self.take(app)) else {
                return Step::Stopped;
            };
            if service.set_session(SessionState::Locked).await.is_err() {
                return Step::Stopped;
            }
            self.suppression_done.set(Some(stamp));
            return if self.restore(service, cx) {
                Step::Worked
            } else {
                Step::Stopped
            };
        }
        if wanted != actual {
            cx.update(|app| self.hide(app));
            let Some(mut service) = cx.update(|app| self.take(app)) else {
                return Step::Stopped;
            };
            if service.set_session(wanted).await.is_err() {
                return Step::Stopped;
            }
            return if self.restore(service, cx) {
                Step::Worked
            } else {
                Step::Stopped
            };
        }
        let Some(rows) = cx.update(|app| {
            let modules = app.try_global::<ShellModules>()?;
            let service = modules.live_notifications()?.coordinator()?;
            Some(
                modules
                    .notification_catalog(service.settings(), |a, b| self.locale.compare(a, b))
                    .1,
            )
        }) else {
            return Step::Stopped;
        };
        if self.catalog.borrow().as_ref() != Some(&rows) {
            let Some(mut service) = cx.update(|app| self.take(app)) else {
                return Step::Stopped;
            };
            if service
                .set_verified_applications(rows.clone())
                .await
                .is_err()
            {
                return Step::Stopped;
            }
            if !self.restore(service, cx) {
                return Step::Stopped;
            }
            *self.catalog.borrow_mut() = Some(rows);
            return Step::Worked;
        }
        if wire_pending {
            return Step::Idle;
        }
        let proposal = cx.update(|app| self.proposal(app));
        if *self.projected.borrow() != proposal {
            cx.update(|app| self.hide(app));
            // Bounded retained-asset pressure permits a retry only after
            // actual release. Other measured/native failure is terminal
            // for this exact proposal.
            let needs_assets = proposal.as_ref().is_some_and(|p| !p.rows.is_empty());
            if needs_assets && !cx.update(|app| self.capacity(app)) {
                return Step::Idle;
            }
            *self.projected.borrow_mut() = proposal.clone();
            if let Some(proposal) = proposal.filter(|p| !p.rows.is_empty()) {
                let Some(sequence) = self.sequence.get().checked_add(1) else {
                    return Step::Stopped;
                };
                self.sequence.set(sequence);
                let Some(mut service) = cx.update(|app| self.take(app)) else {
                    return Step::Stopped;
                };
                let mut loaded = Vec::new();
                for (key, note) in &proposal.rows {
                    let Some(request) =
                        ThumbnailRequest::banner(proposal.admission, sequence, *key, note)
                    else {
                        continue;
                    };
                    match service.load_images(request.pin()).await {
                        Ok(Some(image)) => loaded.push((request, image)),
                        Ok(None) => (),
                        Err(_) => return Step::Stopped,
                    }
                    if cx.update(|app| {
                        self.session(app) != Some(SessionState::Unlocked)
                            || self.pending_suppression().is_some()
                    }) {
                        break;
                    }
                }
                if !self.restore(service, cx) {
                    return Step::Stopped;
                }
                cx.update(|app| self.show_banners(&proposal, sequence, loaded, app));
                return Step::Worked;
            }
        }
        Step::Idle
    }
}

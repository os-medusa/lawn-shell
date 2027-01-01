// SPDX-License-Identifier: GPL-3.0-only
//! Stages the real notification UI on the exact admitted LayerShell target. A
//! positive presentation is content evidence only: no inputs or timers here.
use super::{Registry, SurfaceHost};
#[path = "centre.rs"]
mod centre;
use crate::{
    display_geometry::mapping::MappingPin,
    notification::{
        admission::{Content, Controller, Frame, Output, Owner, Role},
        content_gate::{ConfigureContent, Outcome},
        frame_assets::{FrameAssets, ViewLease, measured_stack},
        model::Notification,
        native_frame_presentation::{NativeContentGate, observe_root, track_root},
        presentation::BannerKey,
        view::{Dispatch, banner_stack_with_thumbnails},
    },
    shell_modules::ShellModules,
};
pub use centre::CentrePresentation;
use centre::CentreState;
use gpui::{
    AnyWindowHandle, App, AppContext, Context, Div, IntoElement, LayerSurfaceConfigureStatus,
    LayerSurfaceIdentity, Render, Styled, Subscription, Task, WaylandOutputRevision,
    WaylandOutputToken, Window, div, px, size,
};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

type Assets = Rc<RefCell<FrameAssets>>;

/// Independent native output + controller checks; neither a numeric display
/// id nor matching dimensions authorize opening a window on a different head.
fn target(
    cx: &App,
    control: &Rc<RefCell<Controller>>,
    owner: Owner,
    frame: &Frame,
    mapping: MappingPin,
) -> Option<(WaylandOutputToken, WaylandOutputRevision)> {
    let modules = cx.try_global::<ShellModules>()?;
    if !Rc::ptr_eq(control, modules.notification_controller())
        || !control.borrow().is_prepared(owner, frame)
        || control.borrow().selected_output()? != frame.output
    {
        return None;
    }
    let target = modules
        .native_geometry()
        .target(mapping, frame.output.identity, cx)?;
    let row = target.row();
    let out = frame.output;
    // Output stores thousandths (nearest); the source retains the exact
    // numerator in 120ths. Distinct source scales never round to one value.
    let scale_milli = (row.scale120.checked_mul(1000)?.checked_add(60)?) / 120;
    if row.incarnation != out.identity
        || row.bounds.x != out.x
        || row.bounds.y != out.y
        || u32::try_from(row.bounds.width).ok()? != out.width
        || u32::try_from(row.bounds.height).ok()? != out.height
        || row.rotation != out.transform
        || scale_milli != out.scale_milli
    {
        return None;
    }
    let (resource, revision) = target.native_identity();
    Some((resource.clone(), revision.clone()))
}

impl SurfaceHost {
    /// Use the controller of this Shell's actual foreground owner. Does not
    /// create an admission, claim a bus name, or start the live service.
    pub fn for_notifications(owner: Owner, cx: &App) -> Option<Self> {
        let modules = cx.try_global::<ShellModules>()?;
        let shared = modules.notification_controller();
        let admission = shared.borrow().admission()?;
        if !shared.borrow().is_admitted_owner(owner, admission) {
            return None;
        }
        let reservation = modules.reserve_notification_host()?;
        Some(Self::create(shared.clone(), owner, cx, Some(reservation)))
    }

    /// The trusted session host must invalidate/retire on every model, role,
    /// output or session change. Assets must already own the exact measured
    /// stack. No automatic placement, full admission, input or focus fallback.
    /// False leaves a never-opened measurement owned by the caller.
    pub fn open_banners(
        &self,
        frame: Frame,
        mapping: MappingPin,
        dispatch: Dispatch,
        cx: &mut App,
    ) -> bool {
        if frame.role != Role::Banners {
            return false;
        }
        self.open_native(frame, mapping, dispatch, None, cx)
    }

    fn open_native(
        &self,
        frame: Frame,
        mapping: MappingPin,
        dispatch: Dispatch,
        mut centre: Option<CentreState>,
        cx: &mut App,
    ) -> bool {
        if (frame.role == Role::Centre) != centre.is_some() {
            return false;
        }
        let Some((token, revision)) = target(cx, &self.controller, self.owner, &frame, mapping)
        else {
            return false;
        };
        let modules = cx.global::<ShellModules>();
        let Some(runtime) = modules.live_notifications() else {
            return false;
        };
        let loop_owner = runtime.owner();
        let assets = modules.notification_assets().clone();
        let Some(service) = runtime.coordinator() else {
            return false;
        };
        if !service.can_present() {
            return false;
        }
        if let Some(state) = centre.as_mut() {
            if !state.bind(service, &frame) {
                return false;
            }
        } else if service.center_open() || service.state().banners_suppressed() {
            return false;
        }
        let requested = frame.clone();
        let expected_output = frame.output.display;
        let native_identity = (token.clone(), revision.clone());
        let control = self.controller.clone();
        let failed_control = control.clone();
        let failed_assets = assets.clone();
        let owner = self.owner;
        let slots = Rc::downgrade(&self.registry);
        self.open_with(
            frame,
            cx,
            move |cx, opts, build| cx.open_layer_window_on_output(opts, token, revision, build),
            // A multi-output layer has no observed display before its first
            // map. The native builder already required the exact output
            // token/revision; an observed different display is still fatal.
            move |w, cx| {
                w.display(cx)
                    .is_none_or(|d| u64::from(d.id()) == expected_output)
            },
            move |valid, w, cx| {
                let id = w.window_handle().window_id();
                let identity = match w.layer_surface_configure() {
                    LayerSurfaceConfigureStatus::Pending { surface } => Some(surface),
                    LayerSurfaceConfigureStatus::Configured(c) => Some(c.surface),
                    _ => None,
                };
                let bound = identity
                    .filter(|_| {
                        valid
                            && target(cx, &control, owner, &requested, mapping).as_ref()
                                == Some(&native_identity)
                    })
                    .and_then(|identity| {
                        assets
                            .borrow_mut()
                            .bind_view(&control.borrow(), owner, &requested, id)
                            .map(|lease| (identity, lease))
                    });
                if bound.is_none() {
                    control.borrow_mut().withdraw(requested.pin);
                    w.remove_window();
                }
                let seen_display = w.display(cx).is_some();
                cx.new(move |cx| NativeRoot {
                    mount: bound.map(|(identity, lease)| {
                        let release_control = control.clone();
                        let release_assets = assets.clone();
                        let pin = requested.pin;
                        let release = cx.on_release(move |_, cx| {
                            // Root teardown, not a presentation callback, ends
                            // the lease. Drop GPUI images after this update.
                            cx.defer(move |cx| {
                                release_control.borrow_mut().withdraw(pin);
                                release_assets.borrow_mut().release_view(
                                    &release_control.borrow(),
                                    lease,
                                    cx,
                                );
                            });
                        });
                        Bound {
                            control,
                            owner,
                            requested,
                            mapping,
                            native_identity,
                            seen_display,
                            identity,
                            assets,
                            lease,
                            slots,
                            loop_owner,
                            dispatch,
                            centre,
                            gate: NativeContentGate::default(),
                            registered: None,
                            receipt: None,
                            _release: release,
                        }
                    }),
                })
            },
            move |f, cx| {
                // No-op if a real bound view still owns these resources.
                failed_assets
                    .borrow_mut()
                    .release_unbound(&failed_control.borrow(), owner, f, cx);
            },
        )
    }
}

struct NativeRoot {
    mount: Option<Bound>,
}

struct Bound {
    control: Rc<RefCell<Controller>>,
    owner: Owner,
    requested: Frame,
    mapping: MappingPin,
    native_identity: (WaylandOutputToken, WaylandOutputRevision),
    seen_display: bool,
    identity: LayerSurfaceIdentity,
    assets: Assets,
    lease: ViewLease,
    slots: Weak<RefCell<Registry<AnyWindowHandle>>>,
    loop_owner: crate::gpui_worker::WakeOwner,
    dispatch: Dispatch,
    centre: Option<CentreState>,
    gate: NativeContentGate,
    registered: Option<ConfigureContent>,
    receipt: Option<Task<()>>,
    _release: Subscription,
}

impl Bound {
    // Independently sample this exact configured native root.
    fn native_state(&mut self, w: &Window, cx: &App) -> Option<(u64, Output)> {
        let f = &self.requested;
        if target(cx, &self.control, self.owner, f, self.mapping).as_ref()
            != Some(&self.native_identity)
        {
            return None;
        }
        match w.display(cx) {
            Some(display) if u64::from(display.id()) == f.output.display => {
                self.seen_display = true
            }
            // Before map there is no enter event on a multi-output setup.
            // Content can be authored but is not yet output-confirmed.
            None if !self.seen_display => {}
            _ => return None,
        }
        if !self
            .slots
            .upgrade()?
            .borrow()
            .complete(f, w.window_handle())
        {
            return None;
        }
        let LayerSurfaceConfigureStatus::Configured(configure) = w.layer_surface_configure() else {
            return None;
        };
        let applied = configure.logical_size;
        if configure.surface != self.identity
            || configure.revision == 0
            || applied != w.viewport_size()
            || applied != w.bounds().size
            || applied != size(px(f.width as f32), px(f.height as f32))
        {
            return None;
        }
        Some((configure.revision, self.control.borrow().selected_output()?))
    }

    fn coordinator<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a crate::notification::coordinator::NotificationCoordinator> {
        let runtime = cx.try_global::<ShellModules>()?.live_notifications()?;
        if runtime.owner() != self.loop_owner {
            return None;
        }
        runtime.coordinator()
    }

    /// Reconstruct banner rows from the sole current notification service
    /// and the exact measured/leased assets.
    fn projection(
        &mut self,
        w: &Window,
        cx: &App,
    ) -> Option<(ConfigureContent, Vec<(BannerKey, Notification)>)> {
        let (epoch, out) = self.native_state(w, cx)?;
        let f = &self.requested;
        let service = self.coordinator(cx)?;
        let state = service.state();
        if !service.can_present() || service.center_open() || state.banners_suppressed() {
            return None;
        }
        let mut notes = state
            .banners()
            .map(|n| {
                Some((
                    BannerKey {
                        id: n.id,
                        generation: state.banner_generation(n.id)?,
                    },
                    n.clone(),
                ))
            })
            .collect::<Option<Vec<_>>>()?;
        notes.reverse(); // NotificationState appends new banners; Stack is newest-first.
        let control = self.control.borrow();
        let reference = self.assets.borrow();
        let snapshot = reference.prepared_snapshot(&control, self.lease)?;
        let stack = reference.prepared_stack(&control, self.lease)?;
        let actual = measured_stack(control.admission()?, out, snapshot, &notes, w, cx)?;
        if &actual != stack {
            return None;
        }
        let content = Content::Banners(actual.cards.iter().map(|(k, _, _)| *k).collect());
        if f.content != content || f.width != actual.width || f.height != actual.height {
            return None;
        }
        Some((
            ConfigureContent {
                epoch,
                surface: f.surface,
                role: Role::Banners,
                output: out,
                width: actual.width,
                height: actual.height,
                content,
            },
            notes,
        ))
    }

    fn body(&self, notes: &[(BannerKey, Notification)], w: &mut Window, cx: &App) -> Option<Div> {
        let control = self.control.borrow();
        let assets = self.assets.borrow();
        let snapshot = assets.prepared_snapshot(&control, self.lease)?;
        let stack = assets.prepared_stack(&control, self.lease)?;
        banner_stack_with_thumbnails(
            stack,
            self.requested.pin,
            notes,
            Some(snapshot),
            self.guarded_dispatch(),
            w,
            cx,
        )
    }

    fn guarded_dispatch(&self) -> Dispatch {
        // Even accidental GPUI callbacks cannot dispatch before separate
        // full input admission. There is never such a grant from this mount.
        let controller = Rc::downgrade(&self.control);
        let requested = self.requested.clone();
        let owner = self.owner;
        let dispatch = self.dispatch.clone();
        Rc::new(move |intent, cx: &mut App| {
            if controller
                .upgrade()
                .is_some_and(|c| c.borrow().is_current(owner, &requested))
            {
                dispatch(intent, cx);
            }
        })
    }

    fn retire(&self, w: &mut Window) {
        self.control.borrow_mut().withdraw(self.requested.pin);
        w.set_input_region(Some(&[]));
        w.remove_window();
    }
}

impl Bound {
    fn accept_projection(
        &mut self,
        configure: ConfigureContent,
        w: &mut Window,
        cx: &mut Context<NativeRoot>,
    ) -> bool {
        if let Some(observed) = &self.registered {
            if observed != &configure {
                self.retire(w);
                return false;
            }
            return true;
        }
        let tracking = track_root(
            &mut self.gate,
            &mut self.control.borrow_mut(),
            self.owner,
            &self.requested,
            w,
            configure.clone(),
        );
        let Ok(wait) = tracking else {
            self.retire(w);
            return false;
        };
        self.registered = Some(configure);
        self.receipt = Some(cx.spawn_in(w, async move |weak, cx| {
            let result = wait.await;
            let _ = weak.update_in(cx, |root, w, cx| {
                let Some(host) = root.mount.as_mut() else {
                    return;
                };
                let now = if host.centre.is_some() {
                    host.current_centre(w, cx)
                } else {
                    host.projection(w, cx).map(|(config, _)| config)
                };
                // observe_root uses independent compositor sync_output via
                // Toolkit's for_current; initial output placement or Unknown
                // is never accepted as an output-specific positive result.
                let outcome = observe_root(
                    &mut host.gate,
                    &mut host.control.borrow_mut(),
                    w,
                    now.as_ref(),
                    result,
                );
                if outcome != Outcome::ContentOnly {
                    host.retire(w);
                }
            });
        }));
        true
    }
}

impl Render for NativeRoot {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let blank = || div().size_full().into_any_element();
        let Some(host) = self.mount.as_mut() else {
            return blank();
        };
        if host.registered.is_none()
            && matches!(w.layer_surface_configure(),
            LayerSurfaceConfigureStatus::Pending { surface } if surface == host.identity)
        {
            return blank();
        }
        if host.centre.is_some() {
            return host.render_centre(w, cx).unwrap_or_else(|| {
                host.retire(w);
                blank()
            });
        }
        let Some((configure, notes)) = host.projection(w, cx) else {
            host.retire(w);
            return blank();
        };
        let Some(body) = host.body(&notes, w, cx) else {
            host.retire(w);
            return blank();
        };
        if host.accept_projection(configure, w, cx) {
            body.into_any_element()
        } else {
            blank()
        }
    }
}

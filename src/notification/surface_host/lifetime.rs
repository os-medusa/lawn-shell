// SPDX-License-Identifier: GPL-3.0-only
//! Read-only GPUI lifetimes, not role/session/identity authorization. Existing
//! app and window owners withdraw exact stale attempts on the existing loop.
use super::{Controller, Frame, Owner, Registry, Slot, close_root};
use crate::notification::frame_assets::release_unbound_owned;
use gpui::{
    AnyWindowHandle, App, AsyncApp, Subscription, Task, WaylandConnectionObservation,
    WaylandSurfaceObservation, Window,
};
use std::{cell::RefCell, rc::Rc};

pub(super) fn connection_current(cx: &App, connection: &WaylandConnectionObservation) -> bool {
    connection.is_current() && cx.wayland_connection_observation().as_ref() == Some(connection)
}

pub(super) fn observe_root(
    w: &Window,
    cx: &App,
    connection: &WaylandConnectionObservation,
) -> Option<WaylandSurfaceObservation> {
    let root = w.wayland_surface_observation()?;
    (connection_current(cx, connection) && root.is_current() && root.connection() == connection)
        .then_some(root)
}

impl<H: Copy + Eq> Slot<H> {
    pub(super) fn native_live(&self, connection: &WaylandConnectionObservation) -> bool {
        match (&self.handle, &self.root) {
            (None, None) => connection.is_current(),
            (Some(_), Some(root)) => root.is_current() && root.connection() == connection,
            _ => false,
        }
    }
}

impl<H: Copy + Eq> Registry<H> {
    pub(super) fn bind_root(
        &mut self,
        frame: &Frame,
        handle: H,
        root: &WaylandSurfaceObservation,
    ) -> bool {
        let Some(slot) = self.slots[super::index(frame.role)]
            .as_mut()
            .filter(|slot| {
                slot.frame == *frame && slot.handle == Some(handle) && slot.root.is_none()
            })
        else {
            return false;
        };
        if !root.is_current() {
            return false;
        }
        slot.root = Some(root.clone());
        true
    }
    pub(super) fn owns_root(
        &self,
        frame: &Frame,
        handle: H,
        root: &WaylandSurfaceObservation,
    ) -> bool {
        self.get(frame)
            .is_some_and(|slot| slot.handle == Some(handle) && slot.root.as_ref() == Some(root))
    }
}

/// Revokes exactly this owned frame before attempting release. A bound root
/// retains its lease until its real GPUI entity is gone. An unbound slot can
/// be retired even if its asynchronous open completion will never be polled.
pub(super) fn retire_slot(
    control: &Rc<RefCell<Controller>>,
    owner: Owner,
    slot: Slot<AnyWindowHandle>,
    cx: &mut App,
) {
    control.borrow_mut().surface_lost(owner, slot.frame.surface);
    let assets = cx
        .try_global::<crate::shell_modules::ShellModules>()
        .filter(|modules| Rc::ptr_eq(control, modules.notification_controller()))
        .map(|modules| modules.notification_assets().clone());
    if let Some(assets) = assets {
        release_unbound_owned(control, &assets, owner, &slot.frame, cx);
    }
    if let Some(handle) = slot.handle {
        let _ = handle.update(cx, |_, w, app| close_root(w, app));
    }
}

pub(super) fn retire_owned(
    control: &Rc<RefCell<Controller>>,
    owner: Owner,
    registry: &Rc<RefCell<Registry<AnyWindowHandle>>>,
    cx: &mut App,
) {
    let slots = registry.borrow_mut().drain();
    for slot in slots {
        retire_slot(control, owner, slot, cx);
    }
}

pub(super) fn retire_connection(
    control: &Rc<RefCell<Controller>>,
    owner: Owner,
    registry: &Rc<RefCell<Registry<AnyWindowHandle>>>,
    cx: &mut App,
) {
    // A retired rendering generation cannot leave a formerly admitted frame
    // actionable. A delayed watcher for an old owner cannot disconnect a newer
    // authenticated owner or touch the other host's registry.
    control.borrow_mut().disconnect(owner);
    retire_owned(control, owner, registry, cx);
}

/// Drop cannot borrow App while an App update holds it. The single native
/// host's existing quit callback independently owns this optional exact
/// cleanup record, so cancellation of a foreground task cannot lose it.
#[derive(Default)]
pub(super) struct PendingCleanup(RefCell<Option<RetiringHost>>);

struct RetiringHost {
    control: Rc<RefCell<Controller>>,
    owner: Owner,
    registry: Rc<RefCell<Registry<AnyWindowHandle>>>,
    _reservation: Option<Rc<()>>,
}

impl PendingCleanup {
    fn finish(&self, cx: &mut App, quitting: bool) -> bool {
        let Some(retired) = self.0.borrow_mut().take() else {
            return false;
        };
        if quitting {
            retire_connection(&retired.control, retired.owner, &retired.registry, cx);
        } else {
            retire_owned(&retired.control, retired.owner, &retired.registry, cx);
        }
        true
    }

    pub(super) fn handoff(
        self: &Rc<Self>,
        app: &AsyncApp,
        control: Rc<RefCell<Controller>>,
        owner: Owner,
        registry: Rc<RefCell<Registry<AnyWindowHandle>>>,
        reservation: Option<Rc<()>>,
        quit: Option<Subscription>,
    ) {
        *self.0.borrow_mut() = Some(RetiringHost {
            control,
            owner,
            registry,
            _reservation: reservation,
        });
        let cleanup = self.clone();
        let mut quit = KeepQuitOnCancel(quit);
        app.spawn(async move |cx: &mut AsyncApp| {
            // The independently retained quit callback may already have
            // drained this record; do not touch App again on that path.
            if cleanup.0.borrow().is_some() {
                cx.update(|app| cleanup.finish(app, false));
            }
            // Normal completion removes the observer; if the task is
            // cancelled instead, KeepQuitOnCancel detaches the subscription
            // so the App itself still owns the exact pending handoff.
            quit.complete();
        })
        .detach();
    }
}

struct KeepQuitOnCancel(Option<Subscription>);
impl KeepQuitOnCancel {
    fn complete(&mut self) {
        drop(self.0.take());
    }
}
impl Drop for KeepQuitOnCancel {
    fn drop(&mut self) {
        if let Some(quit) = self.0.take() {
            quit.detach();
        }
    }
}

pub(super) fn on_quit(
    cx: &App,
    control: &Rc<RefCell<Controller>>,
    owner: Owner,
    registry: &Rc<RefCell<Registry<AnyWindowHandle>>>,
    pending: Rc<PendingCleanup>,
) -> Subscription {
    let control = Rc::downgrade(control);
    let registry = Rc::downgrade(registry);
    cx.on_app_quit(move |app| {
        // Revoke synchronously even when the executor never polls a retired
        // future (and even while the native connection is still healthy).
        if !pending.finish(app, true)
            && let (Some(control), Some(registry)) = (control.upgrade(), registry.upgrade())
        {
            retire_connection(&control, owner, &registry, app);
        }
        async {}
    })
}

pub(super) fn watch_connection(
    cx: &App,
    control: &Rc<RefCell<Controller>>,
    owner: Owner,
    registry: &Rc<RefCell<Registry<AnyWindowHandle>>>,
    connection: WaylandConnectionObservation,
) -> Task<()> {
    let control = Rc::downgrade(control);
    let registry = Rc::downgrade(registry);
    cx.to_async().spawn(async move |cx: &mut AsyncApp| {
        connection.retired().await;
        let (Some(control), Some(registry)) = (control.upgrade(), registry.upgrade()) else {
            return;
        };
        cx.update(|app| {
            if !connection_current(app, &connection) {
                retire_connection(&control, owner, &registry, app);
            }
        });
    })
}

pub(super) fn watch_root(
    cx: &App,
    control: &Rc<RefCell<Controller>>,
    owner: Owner,
    registry: &Rc<RefCell<Registry<AnyWindowHandle>>>,
    frame: Frame,
    handle: AnyWindowHandle,
    root: WaylandSurfaceObservation,
) -> Task<()> {
    let control = Rc::downgrade(control);
    let registry = Rc::downgrade(registry);
    cx.to_async().spawn(async move |cx: &mut AsyncApp| {
        root.retired().await;
        let (Some(control), Some(registry)) = (control.upgrade(), registry.upgrade()) else {
            return;
        };
        cx.update(|app| {
            if !connection_current(app, root.connection()) {
                // On connection loss withdraw the whole exact host, never
                // rely on which of its independent retirement futures woke.
                retire_connection(&control, owner, &registry, app);
                return;
            }
            if root.is_current() {
                return;
            }
            let slot = {
                let mut slots = registry.borrow_mut();
                if !slots.owns_root(&frame, handle, &root) {
                    return;
                }
                slots.take_frame(&frame)
            };
            if let Some(slot) = slot {
                retire_slot(&control, owner, slot, app);
            }
        });
    })
}

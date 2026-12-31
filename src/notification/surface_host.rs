// SPDX-License-Identifier: GPL-3.0-only
//! LayerShell construction only. Pinned GPUI has no authoritative configured
//! and presented receipt, so the native view intentionally stays blank and
//! receives no input. No production entry point or fabricated receipt.
use super::{
    admission::{Controller, Frame, Owner, Role},
    presentation::native::{SurfaceKind, options},
};
use gpui::{
    AnyWindowHandle, App, AppContext, AsyncApp, Context, DisplayId, IntoElement, Render, Styled,
    Subscription, Window, WindowKind, div, layer_shell::KeyboardInteractivity,
};
use std::{cell::RefCell, rc::Rc};
fn index(role: Role) -> usize {
    match role {
        Role::Banners => 0,
        Role::Centre => 1,
    }
}
// A future authenticated adapter may complete full admission before the
// asynchronous open_window task yields its handle. Exact current frame is
// alive just like exact pending frame; a different frame is never a match.
fn frame_live(controller: &Controller, owner: Owner, frame: &Frame) -> bool {
    controller.is_prepared(owner, frame) || controller.is_current(owner, frame)
}
struct Slot<H> {
    frame: Frame,
    handle: Option<H>,
}
struct Registry<H> {
    slots: [Option<Slot<H>>; 2],
}
impl<H> Default for Registry<H> {
    fn default() -> Self {
        Self {
            slots: [None, None],
        }
    }
}
impl<H: Copy + Eq> Registry<H> {
    fn get(&self, frame: &Frame) -> Option<&Slot<H>> {
        self.slots[index(frame.role)]
            .as_ref()
            .filter(|slot| slot.frame == *frame)
    }
    fn replace(&mut self, frame: Frame) -> Option<Slot<H>> {
        self.slots[index(frame.role)].replace(Slot {
            frame,
            handle: None,
        })
    }
    fn bind(&mut self, frame: &Frame, handle: H) -> bool {
        let Some(slot) = self.slots[index(frame.role)]
            .as_mut()
            .filter(|s| s.frame == *frame && s.handle.is_none())
        else {
            return false;
        };
        slot.handle = Some(handle);
        true
    }
    fn complete(&self, frame: &Frame, handle: H) -> bool {
        self.get(frame).is_some_and(|s| s.handle == Some(handle))
    }
    fn take_frame(&mut self, frame: &Frame) -> Option<Slot<H>> {
        self.get(frame)?;
        self.slots[index(frame.role)].take()
    }
    /// Retire only the exact failed request, not whichever successor now
    /// owns the role/physical handle. A stale task failure cannot retire a
    /// newer same-surface frame; actual loss of that window is separate.
    fn failed_completion(&mut self, frame: &Frame, returned: Option<H>) -> (bool, Vec<H>) {
        let retired = self.take_frame(frame);
        let surface_lost = retired.is_some()
            && !self
                .slots
                .iter()
                .flatten()
                .any(|s| s.frame.surface == frame.surface);
        let mut close = Vec::new();
        for handle in [returned, retired.and_then(|s| s.handle)]
            .into_iter()
            .flatten()
        {
            if !self
                .slots
                .iter()
                .flatten()
                .any(|s| s.handle == Some(handle))
                && !close.contains(&handle)
            {
                close.push(handle);
            }
        }
        (surface_lost, close)
    }
    fn take_closed(&mut self, matching: impl Fn(H) -> bool) -> Option<Slot<H>> {
        let i = self
            .slots
            .iter()
            .position(|s| s.as_ref().and_then(|s| s.handle).is_some_and(&matching))?;
        self.slots[i].take()
    }
    fn drain(&mut self) -> Vec<Slot<H>> {
        self.slots.iter_mut().filter_map(Option::take).collect()
    }
}
struct Blank;
impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full()
    }
}
pub struct SurfaceHost {
    controller: Rc<RefCell<Controller>>,
    owner: Owner,
    registry: Rc<RefCell<Registry<AnyWindowHandle>>>,
    app: AsyncApp,
    _closed: Subscription,
}
impl SurfaceHost {
    pub fn new(controller: Rc<RefCell<Controller>>, owner: Owner, cx: &App) -> Self {
        let registry = Rc::new(RefCell::new(Registry::<AnyWindowHandle>::default()));
        let slots = Rc::downgrade(&registry);
        let control = Rc::downgrade(&controller);
        let closed = cx.on_window_closed(move |_, id| {
            let Some(slots) = slots.upgrade() else {
                return;
            };
            let slot = slots.borrow_mut().take_closed(|h| h.window_id() == id);
            if let (Some(slot), Some(control)) = (slot, control.upgrade()) {
                control.borrow_mut().surface_lost(owner, slot.frame.surface);
            }
        });
        Self {
            controller,
            owner,
            registry,
            app: cx.to_async(),
            _closed: closed,
        }
    }
    fn retire(&self, slot: Slot<AnyWindowHandle>, cx: &mut App) {
        self.controller
            .borrow_mut()
            .surface_lost(self.owner, slot.frame.surface);
        if let Some(h) = slot.handle {
            let _ = h.update(cx, |_, w, _| {
                w.set_input_region(Some(&[]));
                w.remove_window();
            });
        }
    }
    /// Close revoked windows after an authenticated session/output change.
    /// The current host remains blank, but exact future full admission must
    /// not accidentally be interpreted as retirement.
    pub fn reconcile(&self, cx: &mut App) {
        let old: Vec<_> = {
            let control = self.controller.borrow();
            let mut slots = self.registry.borrow_mut();
            slots
                .slots
                .iter_mut()
                .filter_map(|s| {
                    if s.as_ref()
                        .is_some_and(|s| !frame_live(&control, self.owner, &s.frame))
                    {
                        s.take()
                    } else {
                        None
                    }
                })
                .collect()
        };
        for slot in old {
            self.retire(slot, cx);
        }
    }
    /// Opens only a fresh non-reused surface incarnation with exact prepared
    /// frame and verified selected display. Same-surface reflow is deferred.
    pub fn open(&self, frame: Frame, cx: &mut App) -> bool {
        if !self.controller.borrow().is_prepared(self.owner, &frame) {
            return false;
        }
        let display = DisplayId::new(frame.output.display);
        if cx.find_display(display).is_none() {
            self.controller
                .borrow_mut()
                .surface_lost(self.owner, frame.surface);
            return false;
        }
        let same = {
            let slots = self.registry.borrow();
            slots.slots[index(frame.role)]
                .as_ref()
                .is_some_and(|s| s.frame.surface == frame.surface)
        };
        if same {
            if self.registry.borrow().get(&frame).is_some() {
                return false;
            }
            self.reconcile(cx);
            self.controller
                .borrow_mut()
                .surface_lost(self.owner, frame.surface);
            return false;
        }
        let kind = match frame.role {
            Role::Banners => SurfaceKind::Banners,
            Role::Centre => SurfaceKind::Centre,
        };
        let Some(mut opts) = options(kind, display, frame.width, frame.height) else {
            return false;
        };
        // Pending centre must not receive keyboard focus. No ordinary fallback.
        let WindowKind::LayerShell(layer) = &mut opts.kind else {
            return false;
        };
        layer.keyboard_interactivity = KeyboardInteractivity::None;
        let old = self.registry.borrow_mut().replace(frame.clone());
        if let Some(old) = old {
            self.retire(old, cx);
        }
        let slots = Rc::downgrade(&self.registry);
        let control = Rc::downgrade(&self.controller);
        let owner = self.owner;
        let requested = frame.clone();
        let task = cx.open_window(opts, move |w, cx| {
            // GPUI performs its first draw inside open_window before task completion.
            // Set explicit empty input region before that draw, not in on_next_frame.
            w.set_input_region(Some(&[]));
            let valid = control
                .upgrade()
                .is_some_and(|c| c.borrow().is_prepared(owner, &requested))
                && w.display(cx).is_some_and(|d| d.id() == display)
                && slots
                    .upgrade()
                    .is_some_and(|s| s.borrow_mut().bind(&requested, w.window_handle()));
            if !valid {
                w.remove_window();
            }
            cx.new(|_| Blank)
        });
        let slots = Rc::downgrade(&self.registry);
        let control = Rc::downgrade(&self.controller);
        let owner = self.owner;
        cx.spawn(async move |cx: &mut AsyncApp| {
            let result = task.await;
            match result {
                Ok(handle) => {
                    let h: AnyWindowHandle = handle.into();
                    let valid = control
                        .upgrade()
                        .is_some_and(|c| frame_live(&c.borrow(), owner, &frame))
                        && slots
                            .upgrade()
                            .is_some_and(|s| s.borrow().complete(&frame, h));
                    if !valid {
                        let (retire, handles) = slots.upgrade().map_or((false, vec![h]), |s| {
                            s.borrow_mut().failed_completion(&frame, Some(h))
                        });
                        if retire && let Some(c) = control.upgrade() {
                            c.borrow_mut().surface_lost(owner, frame.surface);
                        }
                        for handle in handles {
                            let _ = handle.update(cx, |_, w, _| {
                                w.set_input_region(Some(&[]));
                                w.remove_window();
                            });
                        }
                    }
                }
                Err(_) => {
                    let (retire, handles) = slots.upgrade().map_or((false, Vec::new()), |s| {
                        s.borrow_mut().failed_completion(&frame, None)
                    });
                    if retire && let Some(c) = control.upgrade() {
                        c.borrow_mut().surface_lost(owner, frame.surface);
                    }
                    for handle in handles {
                        let _ = handle.update(cx, |_, w, _| {
                            w.set_input_region(Some(&[]));
                            w.remove_window();
                        });
                    }
                }
            }
        })
        .detach();
        true
    }
    pub fn shutdown(&self, cx: &mut App) {
        let old = self.registry.borrow_mut().drain();
        for slot in old {
            self.retire(slot, cx);
        }
    }
}
impl Drop for SurfaceHost {
    fn drop(&mut self) {
        let slots = self.registry.borrow_mut().drain();
        let mut handles = Vec::new();
        for slot in slots {
            self.controller
                .borrow_mut()
                .surface_lost(self.owner, slot.frame.surface);
            if let Some(h) = slot.handle {
                handles.push(h);
            }
        }
        if !handles.is_empty() {
            self.app
                .spawn(async move |cx: &mut AsyncApp| {
                    for h in handles {
                        let _ = h.update(cx, |_, w, _| {
                            w.set_input_region(Some(&[]));
                            w.remove_window();
                        });
                    }
                })
                .detach();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::super::{
        admission::{Content, Output, SessionStamp, SessionStatus},
        presentation::BannerKey,
    };
    use super::*;
    fn setup() -> (Controller, Owner) {
        let mut c = Controller::default();
        let o = c.attach_authenticated_owner().unwrap();
        let s = SessionStamp {
            generation: 1,
            revision: 1,
        };
        assert!(c.observe_session(o, s, SessionStatus::ActiveUnlocked));
        assert!(c.observe_output(
            o,
            s,
            1,
            Some(Output {
                identity: 3,
                display: 4,
                x: 0,
                y: 0,
                width: 1000,
                height: 800,
                scale_milli: 1000,
                transform: 0
            })
        ));
        (c, o)
    }
    fn prepare(c: &mut Controller, surface: u64, id: u32) -> Frame {
        c.prepare(
            c.admission().unwrap(),
            surface,
            c.selected_output().unwrap(),
            360,
            200,
            Content::Banners(vec![BannerKey { id, generation: 1 }]),
        )
        .unwrap()
    }
    #[test]
    fn pending_exact_owner_and_request_only() {
        let (mut c, o) = setup();
        let f = prepare(&mut c, 1, 1);
        assert!(c.is_prepared(o, &f));
        let mut forged = f.clone();
        forged.height += 1;
        assert!(!c.is_prepared(o, &forged));
        let next = prepare(&mut c, 2, 2);
        assert!(!c.is_prepared(o, &f));
        assert!(c.is_prepared(o, &next));
        assert!(c.disconnect(o));
        assert!(!c.is_prepared(o, &next));
    }
    #[test]
    fn stale_builder_and_completion_cannot_replace_new_handle() {
        let (mut c, o) = setup();
        let mut r = Registry::<u64>::default();
        let old = prepare(&mut c, 1, 1);
        assert!(r.replace(old.clone()).is_none());
        let new = prepare(&mut c, 2, 2);
        assert!(r.replace(new.clone()).is_some());
        assert!(!r.bind(&old, 100));
        assert!(!r.complete(&old, 100));
        assert!(r.take_frame(&old).is_none());
        assert!(r.bind(&new, 200));
        assert!(r.complete(&new, 200));
        assert!(!r.bind(&new, 201));
        assert!(!c.is_prepared(o, &old));
        assert!(c.is_prepared(o, &new));
    }
    #[test]
    fn actual_close_revokes_only_exact_physical_surface() {
        let (mut c, o) = setup();
        let mut r = Registry::<u64>::default();
        let old = prepare(&mut c, 1, 1);
        r.replace(old.clone());
        assert!(r.bind(&old, 100));
        let new = prepare(&mut c, 2, 2);
        r.replace(new.clone());
        assert!(r.bind(&new, 200));
        assert!(r.take_closed(|h| h == 100).is_none());
        assert!(c.is_prepared(o, &new));
        let closed = r.take_closed(|h| h == 200).unwrap();
        assert!(c.surface_lost(o, closed.frame.surface));
        assert!(!c.is_prepared(o, &new));
        assert!(r.take_closed(|h| h == 200).is_none());
    }
    #[test]
    fn exact_current_after_independent_admission_is_live_not_failed_open() {
        let (mut c, o) = setup();
        let frame = prepare(&mut c, 1, 1);
        let mut r = Registry::<u64>::default();
        r.replace(frame.clone());
        assert!(r.bind(&frame, 100));
        assert!(frame_live(&c, o, &frame));
        // Synthetic independent full configure/presentation/input receipt;
        // the production blank host cannot fabricate this.
        assert!(c.presented(frame.clone()));
        assert!(!c.is_prepared(o, &frame));
        assert!(frame_live(&c, o, &frame));
        assert!(r.complete(&frame, 100));
        assert!(c.withdraw(frame.pin));
        assert!(!frame_live(&c, o, &frame));
    }
    #[test]
    fn failed_old_task_cannot_retire_reused_surface_or_successor_handle() {
        let (mut c, o) = setup();
        let mut r = Registry::<u64>::default();
        let old = prepare(&mut c, 1, 1);
        r.replace(old.clone());
        assert!(r.bind(&old, 100));
        // Synthetic future same-native-surface reflow. Current blank opener
        // explicitly disallows reflow; registry still refuses stale closure.
        let next = prepare(&mut c, 1, 2);
        r.replace(next.clone());
        assert!(r.bind(&next, 100));
        assert_eq!(r.failed_completion(&old, Some(100)), (false, vec![]));
        assert_eq!(r.failed_completion(&old, None), (false, vec![]));
        assert_eq!(r.failed_completion(&old, Some(101)), (false, vec![101]));
        assert!(r.complete(&next, 100));
        assert!(frame_live(&c, o, &next));
        assert_eq!(r.failed_completion(&next, None), (true, vec![100]));
    }
    #[test]
    fn drain_prevents_late_builder_and_ack() {
        let (mut c, _) = setup();
        let mut r = Registry::<u64>::default();
        let f = prepare(&mut c, 1, 1);
        r.replace(f.clone());
        assert_eq!(r.drain().len(), 1);
        assert!(!r.bind(&f, 100));
        assert!(!r.complete(&f, 100));
    }
}

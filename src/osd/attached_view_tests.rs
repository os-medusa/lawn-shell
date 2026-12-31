// SPDX-License-Identifier: GPL-3.0-only
//! Synthetic GPUI component tests only; no live compositor, input injection,
//! actual role, global focus or device/service operation.
use super::*;
use crate::{
    notification::presentation::Admission,
    osd::{
        attached_input::AttachedOp,
        model::{Control, LevelStamp, Levels, OsdModel, SoundLevel},
    },
};
use gpui::{Context, Modifiers, Render, TestAppContext, point};
use std::cell::Cell;

#[test]
fn source_separate_and_grouped_metrics_and_dot_bounds() {
    let separate = layout(true, 64., 6., 12., -3., 16., 1.).unwrap();
    assert_eq!(
        separate.track,
        TrackGeometry {
            x: 37.,
            y: 31.,
            width: 216.,
            line: true
        }
    );
    assert_eq!(
        separate.low.unwrap(),
        Rect {
            x: 16.,
            y: 36.,
            w: 12.,
            h: 12.
        }
    );
    assert_eq!(
        separate.high.unwrap(),
        Rect {
            x: 262.,
            y: 33.,
            w: 18.,
            h: 18.
        }
    );
    assert_eq!(
        separate.title,
        Rect {
            x: 16.,
            y: 11.,
            w: 260.,
            h: 16.
        }
    );
    let grouped = layout(false, 64., 6., 12., -3., 16., 1.).unwrap();
    assert_eq!(
        grouped.track,
        TrackGeometry {
            x: 12.,
            y: 31.,
            width: 268.,
            line: false
        }
    );
    assert!(layout(true, 63., 6., 12., -3., 16., 1.).is_none());
    assert!(layout(false, 32., 6., 12., -3., 16., 1.).is_none());
}
fn snapshot(kind: Control, separate: bool) -> Snapshot {
    let mut model = OsdModel::default();
    model.set_admission(Some(Admission {
        session_epoch: 1,
        output_epoch: 2,
    }));
    assert!(model.observe_levels(
        1,
        LevelStamp {
            epoch: 1,
            revision: 1
        },
        Levels {
            sink: Some(SoundLevel {
                volume: 0.5,
                muted: false
            }),
            sink_name: "Synthetic sink".into(),
            microphone: Some(SoundLevel {
                volume: 0.5,
                muted: false
            }),
            ..Default::default()
        }
    ));
    model.set_placement(Placement::BarItem {
        separate,
        module_height: 90,
    });
    model.request(kind, 0, |_| Ok::<_, ()>(())).unwrap();
    model.snapshot(0).unwrap()
}
struct Fixture {
    snapshot: Snapshot,
    admitted: Rc<Cell<Option<OsdPin>>>,
    input: Input,
    emitted: Rc<RefCell<Vec<AttachedIntent>>>,
    revoke_on_move: bool,
}
impl Render for Fixture {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let admitted = self.admitted.clone();
        let current: Current = Rc::new(move || admitted.get());
        let emitted = self.emitted.clone();
        let revoke = self.revoke_on_move;
        let admitted = self.admitted.clone();
        let dispatch: Dispatch = Rc::new(move |intent, _| {
            emitted.borrow_mut().push(intent);
            if revoke && matches!(intent.op, AttachedOp::Move(value) if value > 0.7) {
                admitted.set(None);
            }
        });
        attached_content(current, &self.snapshot, self.input.clone(), dispatch, w, cx)
            .unwrap_or_else(|| div().into_any_element())
    }
}
#[gpui::test]
fn source_separate_native_geometry_pointer_intents_and_revocation(cx: &mut TestAppContext) {
    cx.update(lawn_toolkit::ui::init);
    let initial = snapshot(Control::VolumeUp, true);
    let pin = initial.pin;
    let admitted = Rc::new(Cell::new(Some(pin)));
    let emitted = Rc::new(RefCell::new(Vec::new()));
    let a = admitted.clone();
    let e = emitted.clone();
    let (host, visual) = cx.add_window_view(move |_, _| Fixture {
        snapshot: initial,
        admitted: a,
        input: Rc::new(RefCell::new(AttachedInput::default())),
        emitted: e,
        revoke_on_move: false,
    });
    visual.update(|w, cx| w.draw(cx).clear(cx));
    let panel = visual.debug_bounds("osd-attached-content").unwrap();
    let track = visual.debug_bounds("osd-attached-slider").unwrap();
    assert_eq!(panel.size.width, px(292.));
    assert_eq!(panel.size.height, px(64.));
    assert_eq!(track.size.height, px(22.));
    assert_eq!(track.top() - panel.top(), px(31.));
    // Synthetic local fixture: hover, press at quarter, move to three-quarter,
    // release. No real session/device; capture only typed local intents.
    let p = point(
        track.left() + track.size.width * 0.25,
        track.top() + px(11.),
    );
    let q = point(
        track.left() + track.size.width * 0.75,
        track.top() + px(11.),
    );
    visual.simulate_mouse_move(p, None, Modifiers::default());
    visual.simulate_mouse_down(p, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_move(q, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_up(q, MouseButton::Left, Modifiers::default());
    let observed = emitted.borrow();
    assert!(observed.iter().all(|i| i.pin == pin));
    assert!(observed.iter().any(|i| i.op == AttachedOp::Pressed(true)));
    assert!(
        observed
            .iter()
            .any(|i| matches!(i.op,AttachedOp::Move(v) if (v-0.25).abs()<0.01))
    );
    assert!(
        observed
            .iter()
            .any(|i| matches!(i.op,AttachedOp::Move(v) if (v-0.75).abs()<0.01))
    );
    assert!(observed.iter().any(|i| i.op == AttachedOp::Pressed(false)));
    drop(observed);
    emitted.borrow_mut().clear();
    // Invalidate the actual live callback before even redrawing the stale
    // fixture; an old still-present hitbox must produce no current intents.
    admitted.set(None);
    visual.simulate_click(p, Modifiers::default());
    assert!(emitted.borrow().is_empty());
    host.update(visual, |_, cx| cx.notify());
    visual.update(|w, cx| w.draw(cx).clear(cx));
    assert!(visual.debug_bounds("osd-attached-content").is_none());
}
#[gpui::test]
fn readonly_microphone_grouped_no_slider_intents(cx: &mut TestAppContext) {
    cx.update(lawn_toolkit::ui::init);
    let initial = snapshot(Control::ToggleMicrophoneMute, false);
    let pin = initial.pin;
    assert!(!initial.slider_enabled);
    let emitted = Rc::new(RefCell::new(Vec::new()));
    let e = emitted.clone();
    let (_, visual) = cx.add_window_view(move |_, _| Fixture {
        snapshot: initial,
        admitted: Rc::new(Cell::new(Some(pin))),
        input: Rc::new(RefCell::new(AttachedInput::default())),
        emitted: e,
        revoke_on_move: false,
    });
    visual.update(|w, cx| w.draw(cx).clear(cx));
    let track = visual.debug_bounds("osd-attached-slider").unwrap();
    let p = point(track.left() + track.size.width / 2., track.top() + px(11.));
    visual.simulate_click(p, Modifiers::default());
    assert!(
        emitted
            .borrow()
            .iter()
            .all(|i| matches!(i.op, AttachedOp::Hover(_)))
    );
}

#[gpui::test]
fn synchronous_move_dispatch_revokes_old_local_capture(cx: &mut TestAppContext) {
    cx.update(lawn_toolkit::ui::init);
    let initial = snapshot(Control::VolumeUp, true);
    let pin = initial.pin;
    let admitted = Rc::new(Cell::new(Some(pin)));
    let input = Rc::new(RefCell::new(AttachedInput::default()));
    let emitted = Rc::new(RefCell::new(Vec::new()));
    let a = admitted.clone();
    let e = emitted.clone();
    let i = input.clone();
    let (_, visual) = cx.add_window_view(move |_, _| Fixture {
        snapshot: initial,
        admitted: a,
        input: i,
        emitted: e,
        revoke_on_move: true,
    });
    visual.update(|w, cx| w.draw(cx).clear(cx));
    let track = visual.debug_bounds("osd-attached-slider").unwrap();
    let p = point(
        track.left() + track.size.width * 0.25,
        track.top() + px(11.),
    );
    let q = point(
        track.left() + track.size.width * 0.75,
        track.top() + px(11.),
    );
    visual.simulate_mouse_move(p, None, Modifiers::default());
    visual.simulate_mouse_down(p, MouseButton::Left, Modifiers::default());
    assert!(input.borrow().knob_visible(pin));
    visual.simulate_mouse_move(q, MouseButton::Left, Modifiers::default());
    assert_eq!(admitted.get(), None);
    assert!(!input.borrow().knob_visible(pin));
    let before = emitted.borrow().len();
    // Old release cannot publish Pressed(false) into a revoked or new frame.
    visual.simulate_mouse_up(q, MouseButton::Left, Modifiers::default());
    assert_eq!(emitted.borrow().len(), before);
}

#[gpui::test]
fn stale_attached_render_does_not_clear_current_replacement_drag(cx: &mut TestAppContext) {
    cx.update(lawn_toolkit::ui::init);
    let old = snapshot(Control::VolumeUp, true);
    // Synthetic distinct local frame identity, not a native role receipt.
    let mut fresh = old.clone();
    fresh.pin.generation += 1;
    let pin = fresh.pin;
    let admitted = Rc::new(Cell::new(Some(pin)));
    let input = Rc::new(RefCell::new(AttachedInput::default()));
    let emitted = Rc::new(RefCell::new(Vec::new()));
    let a = admitted.clone();
    let e = emitted.clone();
    let i = input.clone();
    let (_, visual) = cx.add_window_view(move |_, _| Fixture {
        snapshot: fresh,
        admitted: a,
        input: i,
        emitted: e,
        revoke_on_move: false,
    });
    visual.update(|w, cx| w.draw(cx).clear(cx));
    let track = visual.debug_bounds("osd-attached-slider").unwrap();
    let p = point(
        track.left() + track.size.width * 0.25,
        track.top() + px(11.),
    );
    visual.simulate_mouse_move(p, None, Modifiers::default());
    visual.simulate_mouse_down(p, MouseButton::Left, Modifiers::default());
    assert!(input.borrow().knob_visible(pin));
    visual.update(|w, cx| {
        let a = admitted.clone();
        let current: Current = Rc::new(move || a.get());
        let dispatch: Dispatch = Rc::new(|_, _| {});
        assert!(
            attached_content(
                current.clone(),
                &old,
                input.clone(),
                dispatch.clone(),
                w,
                cx
            )
            .is_none()
        );
        // A second stale failure path (including a malformed layout) must
        // likewise leave the independently proven current binding alone.
        let mut stale_layout = old.clone();
        stale_layout.kind = Kind::KeyboardLayout;
        stale_layout.size = (0, 0);
        assert!(attached_content(current, &stale_layout, input.clone(), dispatch, w, cx).is_none());
    });
    assert!(input.borrow().knob_visible(pin));
    visual.simulate_mouse_up(p, MouseButton::Left, Modifiers::default());
    let observed = emitted.borrow();
    assert!(observed.iter().all(|intent| intent.pin == pin));
    assert_eq!(
        observed
            .iter()
            .filter(|intent| intent.op == AttachedOp::Pressed(false))
            .count(),
        1
    );
}

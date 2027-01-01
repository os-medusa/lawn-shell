// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use gpui::{Context, Modifiers, Render, TestAppContext, point};

fn synthetic_host(modes: [bool; 6]) -> HostSnapshot {
    HostSnapshot {
        stamp: HostStamp {
            connection: 1,
            session: 2,
            output_revision: 3,
            revision: 1,
        },
        active_unlocked: true,
        capabilities: Capabilities {
            modes,
            choose_folder: false,
            microphone: false,
            stop_recording: false,
        },
        outputs: vec![Output {
            id: 1,
            label: "Fixture output".into(),
            bounds: Rect {
                x: 0,
                y: 0,
                width: 1000,
                height: 800,
            },
        }],
        microphones: vec![],
        recording: false,
    }
}
struct Fixture {
    ui: CaptureUi,
    emitted: Rc<RefCell<Vec<ViewAction>>>,
    preview: Rc<RefCell<PreviewState>>,
    whole_panel: bool,
}
impl Render for Fixture {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let emitted = self.emitted.clone();
        let dispatch: Dispatch = Rc::new(move |action, _| emitted.borrow_mut().push(action));
        if self.whole_panel {
            panel(&self.ui, false, self.preview.clone(), dispatch, 0, w, cx)
        } else {
            toolbar(&self.ui, false, dispatch, w, cx)
        }
    }
}
fn fixture(ui: CaptureUi, emitted: Rc<RefCell<Vec<ViewAction>>>, whole_panel: bool) -> Fixture {
    Fixture {
        ui,
        emitted,
        preview: Rc::new(RefCell::new(PreviewState::default())),
        whole_panel,
    }
}

#[gpui::test]
fn unknown_host_has_six_actual_disabled_mode_controls(cx: &mut TestAppContext) {
    cx.update(lawn_toolkit::ui::init);
    let emitted = Rc::new(RefCell::new(Vec::new()));
    let capture = emitted.clone();
    let (_, visual) = cx.add_window_view(move |_, _| fixture(CaptureUi::default(), capture, false));
    visual.simulate_accessibility_activation();
    visual.update(|w, cx| w.draw(cx).clear(cx));
    let tree = visual.update(|w, _| w.debug_a11y_tree_json().unwrap());
    let json: serde_json::Value = serde_json::from_str(&tree).unwrap();
    let nodes = json["nodes"].as_object().unwrap();
    for mode in MODES {
        assert!(
            nodes.values().any(|n| n["aria"]["label"] == mode.label()),
            "{}",
            mode.label()
        );
    }
    let disabled = visual.debug_bounds("capture-mode-bounds-0").unwrap();
    visual.simulate_click(
        point(
            disabled.left() + disabled.size.width / 2.,
            disabled.top() + disabled.size.height / 2.,
        ),
        Modifiers::default(),
    );
    assert!(emitted.borrow().is_empty());
}

#[gpui::test]
fn exact_view_revision_rejects_same_mode_event_after_options_change(cx: &mut TestAppContext) {
    cx.update(lawn_toolkit::ui::init);
    let emitted = Rc::new(RefCell::new(Vec::new()));
    let capture = emitted.clone();
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(synthetic_host([true, false, false, false, false, false])));
    assert!(ui.select_mode(MODES[0]));
    let (host, visual) = cx.add_window_view(move |_, _| fixture(ui, capture, false));
    visual.update(|w, cx| w.draw(cx).clear(cx));
    let disabled = visual.debug_bounds("capture-mode-bounds-2").unwrap();
    visual.simulate_click(
        point(
            disabled.left() + disabled.size.width / 2.,
            disabled.top() + disabled.size.height / 2.,
        ),
        Modifiers::default(),
    );
    assert!(emitted.borrow().is_empty());
    let enabled = visual.debug_bounds("capture-mode-bounds-0").unwrap();
    visual.simulate_click(
        point(
            enabled.left() + enabled.size.width / 2.,
            enabled.top() + enabled.size.height / 2.,
        ),
        Modifiers::default(),
    );
    let action = emitted.borrow().first().unwrap().clone();
    assert_eq!(action.op, UiOp::Mode(MODES[0]));
    host.update(visual, |h, cx| {
        assert!(action.matches(&h.ui));
        assert!(h.ui.set_timer(Timer::Five));
        assert!(!action.matches(&h.ui));
        cx.notify();
    });
}

#[gpui::test]
fn schematic_drag_emits_one_exact_finished_region_not_capture(cx: &mut TestAppContext) {
    cx.update(lawn_toolkit::ui::init);
    let emitted = Rc::new(RefCell::new(Vec::new()));
    let capture = emitted.clone();
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(synthetic_host([false, false, true, false, false, false])));
    let (host, visual) = cx.add_window_view(move |_, _| fixture(ui, capture, true));
    visual.update(|w, cx| w.draw(cx).clear(cx));
    let preview = visual.debug_bounds("capture-selection-preview").unwrap();
    let start = point(preview.left() + px(8.), preview.top() + px(8.));
    let end = point(preview.left() + px(80.), preview.top() + px(70.));
    visual.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
    visual.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        emitted.borrow().is_empty(),
        "drag preview never submits capture"
    );
    assert!(visual.debug_bounds("capture-region-bounds").is_some());
    visual.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    let actions = emitted.borrow();
    assert_eq!(actions.len(), 1);
    let action = actions.first().unwrap().clone();
    drop(actions);
    let UiOp::FinishRegion(region) = &action.op else {
        panic!("expected region")
    };
    let region = *region;
    assert!(region.valid());
    assert!(region.width > 2 && region.height > 2);
    host.update(visual, |h, _| {
        assert!(action.matches(&h.ui));
        assert!(h.ui.selected_bounds().unwrap().contains_rect(region));
        // Fixture does not call activate or submit to any native owner.
    });
}

#[gpui::test]
fn retired_preview_callbacks_cannot_consume_current_drag_or_replace_bounds(
    cx: &mut TestAppContext,
) {
    cx.update(lawn_toolkit::ui::init);
    let emitted = Rc::new(RefCell::new(Vec::new()));
    let capture = emitted.clone();
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(synthetic_host([false, false, true, false, false, false])));
    let (host, visual) = cx.add_window_view(move |_, _| fixture(ui, capture, true));
    visual.update(|w, cx| w.draw(cx).clear(cx));
    let old_context = host.update(visual, |h, cx| {
        let old = h.preview.borrow().context.unwrap();
        assert!(h.ui.set_timer(Timer::Five));
        cx.notify();
        old
    });
    visual.update(|w, cx| w.draw(cx).clear(cx));
    let preview = visual.debug_bounds("capture-selection-preview").unwrap();
    let start = point(preview.left() + px(8.), preview.top() + px(8.));
    let end = point(preview.left() + px(80.), preview.top() + px(70.));
    visual.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
    visual.update(|w, cx| w.draw(cx).clear(cx));
    host.update(visual, |h, _| {
        let mut state = h.preview.borrow_mut();
        let current = state.context.unwrap();
        assert_ne!(current, old_context);
        let bounds = state.bounds.unwrap();
        let gesture = state.gesture.unwrap();
        assert_eq!(gesture.ctx, current);

        // Invoke the exact transition used by both release handlers, plus
        // the measurement callback, with the captured retired context.
        let displaced = Bounds {
            origin: point(bounds.origin.x + px(100.), bounds.origin.y),
            size: bounds.size,
        };
        state.record_bounds(old_context, displaced);
        assert_eq!(state.bounds, Some(bounds));
        assert!(state.take_gesture(old_context).is_none());
        assert!(state.take_gesture(old_context).is_none());
        let retained = state.gesture.unwrap();
        assert_eq!(retained.ctx, current);
        assert_eq!(retained.anchor, gesture.anchor);
        assert_eq!(retained.draft, gesture.draft);
    });
    assert!(emitted.borrow().is_empty());
    visual.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    let actions = emitted.borrow();
    assert_eq!(actions.len(), 1);
    let action = actions.first().unwrap().clone();
    drop(actions);
    assert!(matches!(&action.op, UiOp::FinishRegion(r) if r.valid()));
    host.update(visual, |h, _| {
        assert!(action.matches(&h.ui));
        assert!(h.preview.borrow().gesture.is_none());
    });
}

#[gpui::test]
fn actual_partial_alt_drag_commits_last_centered_draft_only(cx: &mut TestAppContext) {
    cx.update(lawn_toolkit::ui::init);
    let emitted = Rc::new(RefCell::new(Vec::new()));
    let capture = emitted.clone();
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(synthetic_host([false, false, true, false, false, false])));
    assert!(ui.start_partial(false));
    let (host, visual) = cx.add_window_view(move |_, _| fixture(ui, capture, true));
    visual.update(|w, cx| w.draw(cx).clear(cx));
    let preview = visual.debug_bounds("capture-selection-preview").unwrap();
    let start = point(
        preview.left() + preview.size.width * 0.4,
        preview.top() + preview.size.height * 0.375,
    );
    let end = point(
        preview.left() + preview.size.width * 0.5,
        preview.top() + preview.size.height * 0.4375,
    );
    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    visual.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_move(end, Some(MouseButton::Left), alt);
    visual.update(|w, cx| w.draw(cx).clear(cx));
    let expected = Rect {
        x: 300,
        y: 250,
        width: 200,
        height: 100,
    };
    host.update(visual, |h, _| {
        assert_eq!(h.preview.borrow().gesture.unwrap().draft, Some(expected));
    });
    assert!(emitted.borrow().is_empty());

    // Releasing Alt before mouse-up must not change the already drawn draft.
    visual.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    let actions = emitted.borrow();
    assert_eq!(actions.len(), 1);
    let action = actions.first().unwrap().clone();
    drop(actions);
    assert_eq!(action.op, UiOp::FinishRegion(expected));
    host.update(visual, |h, _| {
        assert!(action.matches(&h.ui));
        assert!(h.preview.borrow().gesture.is_none());
    });
}

#[gpui::test]
fn actual_toolbar_alt_drag_still_uses_ordinary_geometry(cx: &mut TestAppContext) {
    cx.update(lawn_toolkit::ui::init);
    let emitted = Rc::new(RefCell::new(Vec::new()));
    let capture = emitted.clone();
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(synthetic_host([false, false, true, false, false, false])));
    let (host, visual) = cx.add_window_view(move |_, _| fixture(ui, capture, true));
    visual.update(|w, cx| w.draw(cx).clear(cx));
    let preview = visual.debug_bounds("capture-selection-preview").unwrap();
    let start = point(
        preview.left() + preview.size.width * 0.1,
        preview.top() + preview.size.height * 0.125,
    );
    let end = point(
        preview.left() + preview.size.width * 0.2,
        preview.top() + preview.size.height * 0.1875,
    );
    visual.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_move(
        end,
        Some(MouseButton::Left),
        Modifiers {
            alt: true,
            ..Modifiers::default()
        },
    );
    visual.update(|w, cx| w.draw(cx).clear(cx));
    let expected = Rect {
        x: 100,
        y: 100,
        width: 100,
        height: 50,
    };
    host.update(visual, |h, _| {
        assert_eq!(h.preview.borrow().gesture.unwrap().draft, Some(expected));
    });
    assert!(emitted.borrow().is_empty());
    visual.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    let actions = emitted.borrow();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].op, UiOp::FinishRegion(expected));
}

#[gpui::test]
fn actual_partial_shift_drag_locks_previous_axis_and_resets_on_release(cx: &mut TestAppContext) {
    cx.update(lawn_toolkit::ui::init);
    let emitted = Rc::new(RefCell::new(Vec::new()));
    let capture = emitted.clone();
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(synthetic_host([false, false, true, false, false, false])));
    assert!(ui.start_partial(false));
    let (host, visual) = cx.add_window_view(move |_, _| fixture(ui, capture, true));
    visual.update(|w, cx| w.draw(cx).clear(cx));
    let preview = visual.debug_bounds("capture-selection-preview").unwrap();
    let position = |x: f32, y: f32| {
        point(
            preview.left() + preview.size.width * (x / 1000.),
            preview.top() + preview.size.height * (y / 800.),
        )
    };
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let alt_shift = Modifiers {
        alt: true,
        shift: true,
        ..Modifiers::default()
    };
    visual.simulate_mouse_down(
        position(400., 300.),
        MouseButton::Left,
        Modifiers::default(),
    );
    let samples = [
        (500., 350., Modifiers::default(), (400, 300, 100, 50)),
        (520., 360., shift, (400, 300, 120, 50)),
        (560., 370., shift, (400, 300, 160, 50)),
        (530., 440., shift, (400, 300, 100, 140)),
        (540., 380., Modifiers::default(), (400, 300, 140, 80)),
        (560., 390., alt_shift, (240, 300, 320, 80)),
        (565., 460., alt_shift, (400, 140, 140, 320)),
    ];
    for (x, y, modifiers, (left, top, width, height)) in samples {
        visual.simulate_mouse_move(position(x, y), Some(MouseButton::Left), modifiers);
        visual.update(|w, cx| w.draw(cx).clear(cx));
        host.update(visual, |h, _| {
            assert_eq!(
                h.preview.borrow().gesture.unwrap().draft,
                Some(Rect {
                    x: left,
                    y: top,
                    width,
                    height,
                })
            );
        });
        assert!(emitted.borrow().is_empty());
    }
    visual.simulate_mouse_up(
        position(565., 460.),
        MouseButton::Left,
        Modifiers::default(),
    );
    let actions = emitted.borrow();
    assert_eq!(actions.len(), 1);
    let action = actions[0].clone();
    drop(actions);
    assert_eq!(
        action.op,
        UiOp::FinishRegion(Rect {
            x: 400,
            y: 140,
            width: 140,
            height: 320,
        })
    );
    host.update(visual, |h, _| {
        assert!(action.matches(&h.ui));
        assert!(h.preview.borrow().gesture.is_none());
    });
}

#[gpui::test]
fn active_partial_space_drag_translates_and_resumes_only_with_local_focus(cx: &mut TestAppContext) {
    cx.update(lawn_toolkit::ui::init);
    let emitted = Rc::new(RefCell::new(Vec::new()));
    let capture = emitted.clone();
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(synthetic_host([false, false, true, false, false, false])));
    assert!(ui.start_partial(false));
    let (host, visual) = cx.add_window_view(move |_, _| fixture(ui, capture, true));
    visual.update(|w, cx| w.draw(cx).clear(cx));
    let preview = visual.debug_bounds("capture-selection-preview").unwrap();
    let position = |x: f32, y: f32| {
        point(
            preview.left() + preview.size.width * (x / 1000.),
            preview.top() + preview.size.height * (y / 800.),
        )
    };
    let space = gpui::Keystroke::parse("space").unwrap();
    let key_down = |is_held| gpui::KeyDownEvent {
        keystroke: space.clone(),
        is_held,
        prefer_character_input: false,
    };
    visual.simulate_mouse_down(
        position(400., 300.),
        MouseButton::Left,
        Modifiers::default(),
    );
    visual.simulate_mouse_move(
        position(500., 350.),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    visual.update(|w, cx| w.draw(cx).clear(cx));

    // A held/repeated key is not a new Space press.
    visual.simulate_event(key_down(true));
    host.update(visual, |h, _| {
        assert!(
            !h.preview
                .borrow()
                .gesture
                .unwrap()
                .partial
                .unwrap()
                .space_held()
        );
    });
    visual.simulate_event(key_down(false));
    host.update(visual, |h, _| {
        assert!(
            h.preview
                .borrow()
                .gesture
                .unwrap()
                .partial
                .unwrap()
                .space_held()
        );
    });
    visual.simulate_mouse_move(
        position(530., 370.),
        Some(MouseButton::Left),
        Modifiers {
            alt: true,
            shift: true,
            ..Modifiers::default()
        },
    );
    visual.update(|w, cx| w.draw(cx).clear(cx));
    host.update(visual, |h, _| {
        assert_eq!(
            h.preview.borrow().gesture.unwrap().draft,
            Some(Rect {
                x: 430,
                y: 320,
                width: 100,
                height: 50,
            })
        );
    });
    visual.simulate_event(gpui::KeyUpEvent {
        keystroke: space.clone(),
    });
    visual.simulate_mouse_move(
        position(580., 410.),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    assert!(emitted.borrow().is_empty());
    visual.simulate_mouse_up(
        position(580., 410.),
        MouseButton::Left,
        Modifiers::default(),
    );
    let action = {
        let mut actions = emitted.borrow_mut();
        assert_eq!(actions.len(), 1);
        actions.pop().unwrap()
    };
    assert_eq!(
        action.op,
        UiOp::FinishRegion(Rect {
            x: 430,
            y: 320,
            width: 150,
            height: 90,
        })
    );
    host.update(visual, |h, _| {
        assert!(action.matches(&h.ui));
        assert!(h.preview.borrow().gesture.is_none());
    });

    // Idle Space does not synthesize a native surface pick. A later focus
    // loss after Space key-up still cancels the active Partial gesture.
    visual.simulate_event(key_down(false));
    visual.simulate_event(gpui::KeyUpEvent {
        keystroke: space.clone(),
    });
    assert!(emitted.borrow().is_empty());
    visual.simulate_mouse_down(
        position(400., 300.),
        MouseButton::Left,
        Modifiers::default(),
    );
    visual.simulate_mouse_move(
        position(500., 350.),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    visual.update(|w, cx| w.draw(cx).clear(cx));
    visual.simulate_event(key_down(false));
    host.update(visual, |h, _| {
        assert!(
            h.preview
                .borrow()
                .gesture
                .unwrap()
                .partial
                .unwrap()
                .space_held()
        );
    });
    visual.simulate_event(gpui::KeyUpEvent {
        keystroke: space.clone(),
    });
    let (context, old_focus) = host.update(visual, |h, _| {
        let state = h.preview.borrow();
        assert!(!state.gesture.unwrap().partial.unwrap().space_held());
        (state.context.unwrap(), state.focus.clone().unwrap())
    });
    visual.update(|w, cx| {
        w.blur(cx);
        w.draw(cx).clear(cx);
    });
    visual.simulate_mouse_up(
        position(500., 350.),
        MouseButton::Left,
        Modifiers::default(),
    );
    assert!(emitted.borrow().is_empty());
    host.update(visual, |h, _| assert!(h.preview.borrow().gesture.is_none()));

    // A new explicit pointer press re-focuses the same semantic context. A
    // delayed old focus-out transition must not consume this new gesture.
    visual.simulate_mouse_down(
        position(400., 300.),
        MouseButton::Left,
        Modifiers::default(),
    );
    visual.simulate_mouse_move(
        position(500., 350.),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    visual.update(|w, cx| {
        w.draw(cx).clear(cx);
        let mut state = host.read(cx).preview.borrow_mut();
        assert!(old_focus.is_focused(w));
        assert!(!state.retire_unfocused(context, &old_focus, w));
        assert!(state.gesture.is_some());
    });

    // Ordinary Partial drag without Space is also invalid after focus loss.
    visual.update(|w, cx| {
        w.blur(cx);
        w.draw(cx).clear(cx);
    });
    visual.simulate_mouse_move(
        position(520., 370.),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    visual.simulate_mouse_up(
        position(520., 370.),
        MouseButton::Left,
        Modifiers::default(),
    );
    assert!(emitted.borrow().is_empty());
    host.update(visual, |h, _| assert!(h.preview.borrow().gesture.is_none()));
}

#[test]
fn source_safe_result_status_never_displays_saved_locator_or_name() {
    let mut saved = CaptureUi::default();
    assert!(saved.observe_host(synthetic_host([true; 6])));
    assert!(saved.select_mode(MODES[0]));
    let Some(Effect::Submit(req)) = saved.activate(0) else {
        panic!()
    };
    assert!(saved.complete(
        req.stamp,
        req.id,
        Outcome::Saved("fixture-private-name.png".into())
    ));
    assert_eq!(status_text(&saved, 0), "Screenshot saved");
    let mut copied = CaptureUi::default();
    assert!(copied.observe_host(synthetic_host([true; 6])));
    assert!(copied.select_mode(MODES[0]));
    assert!(copied.set_destination(Kind::Image, Destination::Clipboard));
    let Some(Effect::Submit(req)) = copied.activate(0) else {
        panic!()
    };
    assert!(copied.complete(req.stamp, req.id, Outcome::Copied));
    assert_eq!(status_text(&copied, 0), "Copied to the clipboard");
    let mut invalid = CaptureUi::default();
    assert!(invalid.observe_host(synthetic_host([true; 6])));
    assert!(invalid.select_mode(MODES[0]));
    let Some(Effect::Submit(req)) = invalid.activate(0) else {
        panic!()
    };
    assert!(!invalid.complete(
        req.stamp,
        req.id,
        Outcome::Saved("/private/path.png".into())
    ));
    assert_eq!(
        status_text(&invalid, 0),
        "Capture failed: Invalid capture result"
    );
}


#[test]
fn source_incomplete_file_status_is_generic_not_counts_or_locators() {
    for (saved, unsaved) in [(1, 2), (2, 1)] {
        let mut host = synthetic_host([true, false, false, false, false, false]);
        for (id, x) in [(2, 1000), (3, 2000)] {
            host.outputs.push(Output {
                id,
                label: "Fixture output".into(),
                bounds: Rect {
                    x,
                    y: 0,
                    width: 1000,
                    height: 800,
                },
            });
        }
        let mut ui = CaptureUi::default();
        assert!(ui.observe_host(host));
        assert!(ui.select_mode(MODES[0]));
        let Some(Effect::Submit(request)) = ui.activate(0) else {
            panic!("synthetic three-output request expected")
        };
        assert_eq!(request.target, Target::Screens(vec![1, 2, 3]));
        assert!(ui.complete(
            request.stamp,
            request.id,
            Outcome::IncompleteFiles { saved, unsaved }
        ));
        assert_eq!(
            status_text(&ui, 0),
            "Some screenshots were saved; others could not be saved."
        );
    }
}

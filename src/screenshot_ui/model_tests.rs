// SPDX-License-Identifier: GPL-3.0-only
use super::*;

fn rect(x: i32, y: i32, w: u32, h: u32) -> Rect {
    Rect {
        x,
        y,
        width: w,
        height: h,
    }
}
fn stamp(revision: u64) -> HostStamp {
    HostStamp {
        connection: 1,
        session: 2,
        output_revision: 3,
        revision,
    }
}
fn host(revision: u64, modes: [bool; 6]) -> HostSnapshot {
    HostSnapshot {
        stamp: stamp(revision),
        active_unlocked: true,
        capabilities: Capabilities {
            modes,
            choose_folder: true,
            microphone: true,
            stop_recording: true,
        },
        outputs: vec![
            Output {
                id: 1,
                label: "Fixture left".into(),
                bounds: rect(-1000, 0, 1000, 800),
            },
            Output {
                id: 2,
                label: "Fixture right".into(),
                bounds: rect(0, 0, 1200, 900),
            },
        ],
        microphones: vec![MicrophoneChoice {
            token: 7,
            label: "Fixture microphone".into(),
        }],
        recording: false,
    }
}

#[test]
fn unknown_and_native_fullscreen_only_keep_other_modes_inert() {
    let mut ui = CaptureUi::default();
    assert!(MODES.iter().all(|m| !ui.supported(*m)));
    assert!(ui.activate(0).is_none());
    assert!(ui.observe_host(host(1, [true, false, false, false, false, false])));
    assert!(ui.supported(MODES[0]));
    assert!(!ui.select_mode(MODES[2]));
    assert!(!ui.select_mode(MODES[3]));
    assert!(ui.select_mode(MODES[0]));
    let Some(Effect::Submit(request)) = ui.activate(0) else {
        panic!("synthetic typed request expected")
    };
    assert_eq!(request.target, Target::Screens(vec![1, 2]));
    assert!(matches!(ui.phase(), Phase::Awaiting(_)));
    assert!(ui.activate(1).is_none());
}

#[test]
fn source_geometry_half_center_handles_and_clamping() {
    let bounds = rect(-1000, 0, 1000, 800);
    assert_eq!(default_selection(bounds), Some(rect(-751, 199, 500, 400)));
    let selection = rect(-700, 100, 200, 100);
    assert_eq!(
        handle_at(selection, Point { x: -700, y: 100 }),
        Handle::TopLeft
    );
    assert_eq!(handle_at(selection, Point { x: -600, y: 104 }), Handle::Top);
    assert_eq!(
        handle_at(selection, Point { x: -600, y: 150 }),
        Handle::Inside
    );
    assert_eq!(
        drag_rect(
            bounds,
            Some(selection),
            Handle::Inside,
            Point { x: -600, y: 150 },
            Point { x: 9000, y: 9000 }
        ),
        Some(rect(-200, 700, 200, 100))
    );
    assert_eq!(
        drag_rect(
            bounds,
            Some(selection),
            Handle::Left,
            Point { x: -700, y: 150 },
            Point { x: -500, y: 150 }
        ),
        None
    );
    assert!(between(bounds, Point { x: -500, y: 200 }, Point { x: -500, y: 200 }).is_none());
    assert!(!rect(i32::MAX, 0, 100, 100).valid());
}

#[test]
fn partial_alt_draft_is_centered_reversible_and_clamped() {
    let bounds = rect(0, 0, 1000, 800);
    let anchor = Point { x: 400, y: 300 };
    let end = Point { x: 500, y: 350 };
    assert_eq!(
        partial_drag_rect(bounds, anchor, end, false),
        Some(rect(400, 300, 100, 50))
    );
    assert_eq!(
        partial_drag_rect(bounds, anchor, end, true),
        Some(rect(300, 250, 200, 100))
    );
    assert_eq!(
        partial_drag_rect(bounds, anchor, Point { x: 300, y: 250 }, true),
        Some(rect(300, 250, 200, 100))
    );
    assert_eq!(
        partial_drag_rect(
            bounds,
            Point { x: 10, y: 790 },
            Point { x: 100, y: 700 },
            true
        ),
        Some(rect(0, 700, 100, 100))
    );
    assert_eq!(
        partial_drag_rect(
            rect(-1000, -800, 1000, 800),
            Point { x: -600, y: -500 },
            Point { x: -500, y: -450 },
            true
        ),
        Some(rect(-700, -550, 200, 100))
    );
    assert_eq!(
        partial_drag_rect(bounds, anchor, Point { x: 500, y: 300 }, true),
        None
    );
    assert_eq!(
        partial_drag_rect(
            bounds,
            anchor,
            Point {
                x: i32::MIN,
                y: i32::MAX,
            },
            true
        ),
        Some(bounds)
    );
}

#[test]
fn partial_shift_locks_previous_extent_and_switches_axis_until_released() {
    let bounds = rect(0, 0, 1000, 800);
    let mut drag = PartialDrag::new(bounds, Point { x: 400, y: 300 }).unwrap();
    assert_eq!(
        drag.update(Point { x: 500, y: 350 }, false, false),
        Some(rect(400, 300, 100, 50))
    );
    // The first Shift sample locks the *previous* draft; equal delta is
    // horizontal, and subsequent samples compare against this first sample.
    assert_eq!(
        drag.update(Point { x: 520, y: 360 }, false, true),
        Some(rect(400, 300, 120, 50))
    );
    assert_eq!(
        drag.update(Point { x: 560, y: 370 }, false, true),
        Some(rect(400, 300, 160, 50))
    );
    assert_eq!(
        drag.update(Point { x: 530, y: 440 }, false, true),
        Some(rect(400, 300, 100, 140))
    );
    assert_eq!(
        drag.update(Point { x: 540, y: 380 }, false, false),
        Some(rect(400, 300, 140, 80))
    );
    // A fresh Shift press uses the last unmodified draft. Alt computes the
    // centred rectangle first, then Shift overrides one perpendicular extent.
    assert_eq!(
        drag.update(Point { x: 560, y: 390 }, true, true),
        Some(rect(240, 300, 320, 80))
    );
    assert_eq!(
        drag.update(Point { x: 565, y: 460 }, true, true),
        Some(rect(400, 140, 140, 320))
    );
}

#[test]
fn partial_shift_preserves_degenerate_and_clamped_previous_drafts() {
    let bounds = rect(-1000, -800, 1000, 800);
    let mut drag = PartialDrag::new(bounds, Point { x: -990, y: -10 }).unwrap();
    // No previous movement: the zero extent must not become a valid draft
    // merely by pressing Shift or switching the dominant axis.
    assert_eq!(drag.update(Point { x: -950, y: -50 }, false, true), None);
    assert_eq!(drag.update(Point { x: -940, y: -200 }, false, true), None);
    assert_eq!(
        drag.update(Point { x: -900, y: -100 }, true, false),
        Some(rect(-1000, -100, 100, 100))
    );
    // Previous draft is already clamped at the left and bottom edges.
    // Lock that exact perpendicular extent, even for extreme input.
    assert_eq!(
        drag.update(Point { x: -800, y: -200 }, true, true),
        Some(rect(-1000, -100, 200, 100))
    );
    assert_eq!(
        drag.update(
            Point {
                x: -800,
                y: i32::MIN,
            },
            true,
            true
        ),
        Some(rect(-1000, -800, 100, 800))
    );
}

#[test]
fn partial_space_moves_draft_and_anchor_then_resumes_resize() {
    let bounds = rect(0, 0, 1000, 800);
    let mut drag = PartialDrag::new(bounds, Point { x: 400, y: 300 }).unwrap();
    assert_eq!(
        drag.update(Point { x: 500, y: 350 }, false, false),
        Some(rect(400, 300, 100, 50))
    );
    drag.set_space(true);
    assert!(drag.space_held());
    assert_eq!(
        drag.update(Point { x: 530, y: 370 }, true, true),
        Some(rect(430, 320, 100, 50))
    );
    assert_eq!(
        drag.update(Point { x: 550, y: 380 }, false, false),
        Some(rect(450, 330, 100, 50))
    );
    drag.set_space(false);
    assert!(!drag.space_held());
    assert_eq!(
        drag.update(Point { x: 580, y: 410 }, false, false),
        Some(rect(450, 330, 130, 80))
    );
}

#[test]
fn partial_space_preserves_existing_shift_lock_and_rejects_outside_target() {
    let bounds = rect(0, 0, 1000, 800);
    let mut drag = PartialDrag::new(bounds, Point { x: 400, y: 300 }).unwrap();
    assert_eq!(
        drag.update(Point { x: 500, y: 350 }, false, false),
        Some(rect(400, 300, 100, 50))
    );
    assert_eq!(
        drag.update(Point { x: 520, y: 360 }, false, true),
        Some(rect(400, 300, 120, 50))
    );
    drag.set_space(true);
    assert_eq!(
        drag.update(Point { x: 550, y: 380 }, false, false),
        Some(rect(430, 320, 120, 50))
    );
    drag.set_space(false);
    assert_eq!(
        drag.update(Point { x: 600, y: 380 }, false, true),
        Some(rect(430, 300, 170, 50))
    );

    let bounds = rect(-1000, 0, 1000, 800);
    let mut drag = PartialDrag::new(bounds, Point { x: -900, y: 100 }).unwrap();
    assert_eq!(
        drag.update(Point { x: -800, y: 150 }, true, false),
        Some(rect(-1000, 50, 200, 100))
    );
    drag.set_space(true);
    let outside = drag
        .update(Point { x: -1000, y: 150 }, false, false)
        .unwrap();
    assert_eq!(outside, rect(-1200, 50, 200, 100));
    assert!(outside.intersect(bounds).is_none());
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(host(1, [true; 6])));
    assert!(ui.start_partial(false));
    assert!(ui.finish_drag(outside, 0).is_none());
    assert!(ui.selection().is_none());
    assert!(matches!(ui.phase(), Phase::Editing));
}

#[test]
fn partial_space_unrepresentable_translation_retires_the_drag() {
    let bounds = rect(i32::MAX - 1000, 0, 1000, 800);
    let anchor = Point {
        x: i32::MAX - 500,
        y: 100,
    };
    let mut drag = PartialDrag::new(bounds, anchor).unwrap();
    assert!(
        drag.update(
            Point {
                x: i32::MAX - 400,
                y: 200,
            },
            false,
            false
        )
        .is_some()
    );
    drag.set_space(true);
    assert_eq!(
        drag.update(
            Point {
                x: i32::MIN,
                y: 200
            },
            false,
            false
        ),
        None
    );
    assert!(!drag.space_held());
    drag.set_space(false);
    assert_eq!(drag.update(anchor, false, false), None);
}

#[test]
fn partial_region_auto_confirms_and_center_clips_to_exact_output() {
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(host(1, [true; 6])));
    assert!(ui.start_partial(true));
    let Some(Effect::Submit(req)) = ui.finish_drag(rect(-100, 20, 250, 160), 5) else {
        panic!("partial synthetic request")
    };
    assert_eq!(
        req.target,
        Target::Region {
            output: 2,
            rect: rect(0, 20, 150, 160)
        }
    );
    assert_eq!(req.destination, Destination::Clipboard);
    assert!(!ui.complete(req.stamp, req.id + 1, Outcome::Copied));
    assert!(ui.complete(req.stamp, req.id, Outcome::Copied));
    assert!(!ui.complete(req.stamp, req.id, Outcome::Copied));
}

#[test]
fn countdown_freezes_request_and_dispatches_once_after_deadline() {
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(host(1, [true; 6])));
    assert!(ui.select_mode(MODES[0]));
    assert!(ui.set_timer(Timer::Five));
    assert!(ui.set_pointer(Kind::Image, true));
    assert!(ui.activate(100).is_none());
    assert_eq!(ui.remaining(100), Some(5));
    assert!(ui.tick(5099).is_none());
    assert!(!ui.set_destination(Kind::Image, Destination::Desktop));
    let Some(Effect::Submit(req)) = ui.tick(5100) else {
        panic!("countdown")
    };
    assert!(req.cursor);
    assert_eq!(req.pointer_settle_ms, 150);
    assert!(ui.tick(5101).is_none());
    assert!(matches!(ui.cancel(), Some(Effect::Cancel(_))));
    assert!(!ui.complete(req.stamp, req.id, Outcome::Saved("fixture.png".into())));
}

#[test]
fn revoke_and_fresh_host_revision_reject_old_request_result() {
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(host(1, [true; 6])));
    assert!(ui.select_mode(MODES[0]));
    let Some(Effect::Submit(req)) = ui.activate(0) else {
        panic!()
    };
    ui.revoke();
    assert!(!ui.complete(req.stamp, req.id, Outcome::Saved("fixture.png".into())));
    assert!(!ui.observe_host(host(1, [true; 6])));
    assert!(ui.observe_host(host(2, [true; 6])));
    assert!(!ui.complete(req.stamp, req.id, Outcome::Saved("fixture.png".into())));
    assert!(ui.select_mode(MODES[0]));
    let Some(Effect::Submit(next)) = ui.activate(1) else {
        panic!()
    };
    assert_ne!(req.id, next.id);
    assert!(!ui.complete(next.stamp, next.id, Outcome::Copied));
    assert!(matches!(ui.phase(), Phase::Finished(Outcome::Failed(_))));
}

#[test]
fn folder_ticket_and_audio_tokens_never_replay() {
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(host(1, [true; 6])));
    assert!(ui.select_mode(MODES[3]));
    assert!(ui.set_microphone(Some(7)));
    assert!(!ui.set_microphone(Some(999)));
    let Some(Effect::ChooseFolder(a)) = ui.choose_folder() else {
        panic!()
    };
    let Some(Effect::ChooseFolder(b)) = ui.choose_folder() else {
        panic!()
    };
    let folder = FolderChoice::from_host(9, "Fixture folder".into()).unwrap();
    assert!(!ui.folder_selected(a, folder.clone()));
    assert!(ui.folder_selected(b, folder.clone()));
    assert!(!ui.folder_selected(b, folder));
    assert!(matches!(
        ui.options().video_destination,
        Destination::Custom(_)
    ));
    let Some(Effect::Submit(request)) = ui.activate(0) else {
        panic!()
    };
    assert_eq!(request.microphone, Some(7));
    assert!(matches!(ui.cancel(), Some(Effect::Cancel(_))));
    assert!(ui.observe_host(host(2, [true; 6])));
    assert_eq!(ui.options().microphone, None);
    assert_eq!(ui.options().video_destination, Destination::Default);
    assert!(!ui.folder_selected(b, FolderChoice::from_host(9, "Fixture".into()).unwrap()));
    assert!(!ui.set_destination(Kind::Video, Destination::Clipboard));
}

#[test]
fn window_pick_is_exact_current_host_and_video_only_real_window() {
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(host(1, [true; 6])));
    assert!(ui.select_mode(MODES[4]));
    let pick = Picked {
        token: 9,
        kind: PickKind::Dock,
        output: 1,
        geometry: rect(-100, 10, 50, 80),
    };
    let ticket = ui.begin_pick().unwrap();
    assert!(!ui.set_picked(ticket, pick));
    let pick = Picked {
        kind: PickKind::Window,
        ..pick
    };
    assert!(!ui.set_picked(ticket, pick)); // invalid reply consumed the ticket
    let ticket = ui.begin_pick().unwrap();
    assert!(!ui.set_picked(
        PickRequest {
            stamp: stamp(0),
            ..ticket
        },
        pick
    ));
    assert!(ui.set_picked(ticket, pick));
    assert!(!ui.set_picked(ticket, pick));
    let Some(Effect::Submit(req)) = ui.activate(0) else {
        panic!()
    };
    assert_eq!(req.target, Target::Picked(pick));
    assert!(!req.mode.action_visible());
}

#[test]
fn local_revision_changes_even_when_mode_and_phase_stay_equal() {
    let mut ui = CaptureUi::default();
    let rev = ui.view_revision();
    assert!(ui.set_timer(Timer::Ten));
    assert_ne!(ui.view_revision(), rev);
    assert_eq!(ui.mode(), MODES[2]);
    assert!(ui.observe_host(host(1, [true; 6])));
    let rev = ui.view_revision();
    assert!(ui.set_region(rect(-700, 100, 120, 140)));
    assert_ne!(ui.view_revision(), rev);
    assert!(ui.choose_folder().is_some());
    let rev = ui.view_revision();
    ui.cancel();
    assert_ne!(ui.view_revision(), rev);
}

#[test]
fn fresh_invalid_or_locked_host_observation_revokes_old_capability() {
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(host(1, [true; 6])));
    let mut bad = host(2, [true; 6]);
    bad.outputs[1].id = bad.outputs[0].id;
    assert!(!ui.observe_host(bad));
    assert!(ui.host().is_none());
    assert!(!ui.observe_host(host(1, [true; 6])));
    let mut locked = host(3, [true; 6]);
    locked.active_unlocked = false;
    assert!(!ui.observe_host(locked));
    assert!(!ui.can_capture());
}

#[test]
fn recording_indication_never_authorizes_stop_or_parallel_video() {
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(host(1, [true; 6])));
    assert!(ui.select_mode(MODES[3]));
    let Some(Effect::Submit(req)) = ui.activate(0) else {
        panic!()
    };
    assert!(ui.complete(req.stamp, req.id, Outcome::RecordingStarted(42)));
    assert!(ui.recording_indicated());
    assert!(!ui.supported(MODES[3]));
    assert!(ui.stop_recording().is_none());
    ui.revoke();
    assert!(!ui.recording_indicated());
    assert!(ui.stop_recording().is_none());
}

#[test]
fn same_host_pick_aba_and_new_view_never_rebind_old_native_reply() {
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(host(1, [true; 6])));
    assert!(ui.select_mode(MODES[1]));
    let pick = Picked {
        token: 19,
        kind: PickKind::Window,
        output: 1,
        geometry: rect(-100, 10, 50, 80),
    };
    let old = ui.begin_pick().unwrap();
    assert!(ui.select_mode(MODES[2]));
    assert!(ui.select_mode(MODES[1]));
    let current = ui.begin_pick().unwrap();
    assert_eq!(old.stamp, current.stamp);
    assert_eq!(old.mode, current.mode);
    assert_eq!(old.output, current.output);
    assert_ne!(old.id, current.id);
    assert_ne!(old.view_revision, current.view_revision);
    assert!(!ui.set_picked(old, pick));
    assert!(ui.picked().is_none());
    assert!(!ui.can_capture());
    assert!(ui.select_output(2));
    assert!(ui.select_output(1));
    let fresh = ui.begin_pick().unwrap();
    assert!(!ui.set_picked(current, pick));
    let wrong = Picked {
        output: 2,
        geometry: rect(0, 10, 50, 80),
        ..pick
    };
    assert!(!ui.set_picked(fresh, wrong));
    assert!(!ui.set_picked(fresh, pick));
    let option_stale = ui.begin_pick().unwrap();
    assert!(ui.set_timer(Timer::Five));
    assert!(!ui.set_picked(option_stale, pick));
    let fresh = ui.begin_pick().unwrap();
    assert!(ui.set_picked(fresh, pick));
    assert!(ui.can_capture());
    assert!(!ui.set_picked(fresh, pick));
    let revoked = ui.begin_pick().unwrap();
    ui.revoke();
    assert!(!ui.set_picked(revoked, pick));
    assert!(ui.picked().is_none());
    assert!(!ui.can_capture());
}

fn civil_fixture() -> CivilTimestamp {
    CivilTimestamp {
        year: 2026,
        month: 12,
        day: 26,
        hour: 10,
        minute: 11,
        second: 12,
    }
}
#[test]
fn basename_suggestion_only_exact_awaiting_file_request_with_host_civil_time() {
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(host(1, [true; 6])));
    assert!(ui.select_mode(MODES[0]));
    assert!(ui.set_timer(Timer::Five));
    assert!(ui.activate(10).is_none());
    let (request_stamp, id) = match ui.phase() {
        Phase::Countdown { request, .. } => (request.stamp, request.id),
        _ => panic!(),
    };
    assert_eq!(
        ui.suggested_basename(request_stamp, id, civil_fixture(), 1),
        None
    );
    let Some(Effect::Submit(req)) = ui.tick(5010) else {
        panic!()
    };
    assert_eq!(req.id, id);
    assert_eq!(
        ui.suggested_basename(request_stamp, id, civil_fixture(), 1)
            .as_deref(),
        Some("Screenshot 2026-12-26 at 10.11.12.png")
    );
    assert_eq!(
        ui.suggested_basename(request_stamp, id, civil_fixture(), 2)
            .as_deref(),
        Some("Screenshot 2026-12-26 at 10.11.12 (2).png")
    );
    assert_eq!(
        ui.suggested_basename(request_stamp, id + 1, civil_fixture(), 1),
        None
    );
    assert_eq!(
        ui.suggested_basename(stamp(2), id, civil_fixture(), 1),
        None
    );
    assert_eq!(
        ui.suggested_basename(
            request_stamp,
            id,
            CivilTimestamp {
                day: 32,
                ..civil_fixture()
            },
            1
        ),
        None
    );
    assert_eq!(
        ui.suggested_basename(request_stamp, id, civil_fixture(), 0),
        None
    );
    assert!(ui.complete(
        request_stamp,
        id,
        Outcome::Saved("Screenshot 2026-12-26 at 10.11.12.png".into())
    ));
    assert_eq!(
        ui.suggested_basename(request_stamp, id, civil_fixture(), 1),
        None
    );
    assert!(ui.observe_host(host(2, [true; 6])));
    assert!(ui.select_mode(MODES[3]));
    assert!(ui.set_timer(Timer::None));
    let Some(Effect::Submit(video)) = ui.activate(6000) else {
        panic!()
    };
    assert_eq!(
        ui.suggested_basename(video.stamp, video.id, civil_fixture(), 3)
            .as_deref(),
        Some("Screen Recording 2026-12-26 at 10.11.12 (3).mp4")
    );
    assert_eq!(
        ui.suggested_basename(request_stamp, id, civil_fixture(), 1),
        None
    );
    ui.revoke();
    assert_eq!(
        ui.suggested_basename(video.stamp, video.id, civil_fixture(), 1),
        None
    );
}
#[test]
fn clipboard_and_stale_requests_cannot_suggest_a_file() {
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(host(1, [true; 6])));
    assert!(ui.select_mode(MODES[0]));
    assert!(ui.set_destination(Kind::Image, Destination::Clipboard));
    let Some(Effect::Submit(req)) = ui.activate(0) else {
        panic!()
    };
    assert_eq!(
        ui.suggested_basename(req.stamp, req.id, civil_fixture(), 1),
        None
    );
    assert!(!ui.complete(req.stamp, req.id, Outcome::Saved("fixture.png".into())));
    assert!(matches!(ui.phase(), Phase::Finished(Outcome::Failed(_))));
    assert!(ui.observe_host(host(2, [true; 6])));
    assert!(ui.select_mode(MODES[0]));
    assert!(ui.set_destination(Kind::Image, Destination::Default));
    let Some(Effect::Submit(next)) = ui.activate(1) else {
        panic!()
    };
    assert_eq!(
        ui.suggested_basename(req.stamp, req.id, civil_fixture(), 1),
        None
    );
    assert!(ui.cancel().is_some());
    assert_eq!(
        ui.suggested_basename(next.stamp, next.id, civil_fixture(), 1),
        None
    );
}
#[test]
fn invalid_saved_label_never_becomes_success_or_retained_path() {
    for label in [
        "/private/fixture.png",
        "../fixture.png",
        "file:///private.png",
        "C:\\fixture.png",
        "..",
        "bad\nlabel",
        "x\u{202e}gnp.exe",
        "",
    ] {
        let mut ui = CaptureUi::default();
        assert!(ui.observe_host(host(1, [true; 6])));
        assert!(ui.select_mode(MODES[0]));
        let Some(Effect::Submit(req)) = ui.activate(0) else {
            panic!()
        };
        assert!(!ui.complete(req.stamp, req.id, Outcome::Saved(label.into())));
        assert_eq!(
            ui.phase(),
            &Phase::Finished(Outcome::Failed("Invalid capture result".into()))
        );
        assert!(!ui.complete(req.stamp, req.id, Outcome::Saved("fixture.png".into())));
    }
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(host(1, [true; 6])));
    assert!(ui.select_mode(MODES[0]));
    let Some(Effect::Submit(req)) = ui.activate(0) else {
        panic!()
    };
    assert!(ui.complete(
        req.stamp,
        req.id,
        Outcome::Saved("Screenshot 2026-12-26 at 10.11.12 (2).png".into())
    ));
    assert!(matches!(ui.phase(), Phase::Finished(Outcome::Saved(_))));
}

fn incomplete_files() -> Outcome {
    Outcome::IncompleteFiles {
        saved: 1,
        unsaved: 1,
    }
}

fn pending_screen_file(snapshot: HostSnapshot, destination: Destination) -> (CaptureUi, Request) {
    let mut ui = CaptureUi::default();
    assert!(ui.observe_host(snapshot));
    assert!(ui.select_mode(MODES[0]));
    assert!(ui.set_destination(Kind::Image, destination));
    let Some(Effect::Submit(request)) = ui.activate(0) else {
        panic!("synthetic full-screen request expected")
    };
    (ui, request)
}

#[test]
fn exact_multiscreen_file_incomplete_is_one_current_terminal_result() {
    let (mut ui, request) = pending_screen_file(
        host(1, [true, false, false, false, false, false]),
        Destination::Default,
    );
    assert_eq!(request.target, Target::Screens(vec![1, 2]));
    let before = ui.view_revision();
    assert!(!ui.complete(request.stamp, request.id + 1, incomplete_files()));
    assert!(!ui.complete(stamp(2), request.id, incomplete_files()));
    assert_eq!(ui.phase(), &Phase::Awaiting(request.clone()));
    assert_eq!(ui.view_revision(), before);

    assert!(ui.complete(request.stamp, request.id, incomplete_files()));
    assert_eq!(ui.phase(), &Phase::Finished(incomplete_files()));
    assert!(!ui.complete(request.stamp, request.id, incomplete_files()));
    assert!(!ui.complete(
        request.stamp,
        request.id,
        Outcome::Saved("fixture.png".into())
    ));
    assert!(!ui.recording_indicated());
    // The terminal result is not a capture/retry request. A later explicit
    // user activation is a distinct request, never an automatic replay.
    let Some(Effect::Submit(next)) = ui.activate(1) else {
        panic!("explicit next synthetic request expected")
    };
    assert!(next.id > request.id);
    assert!(!ui.complete(request.stamp, request.id, incomplete_files()));
    assert_eq!(ui.phase(), &Phase::Awaiting(next));
}

#[test]
fn incomplete_counts_must_be_positive_and_partition_exact_pinned_outputs() {
    for (saved, unsaved) in [(0, 2), (2, 0), (1, 2), (usize::MAX, 1)] {
        let (mut ui, request) = pending_screen_file(host(1, [true; 6]), Destination::Default);
        assert!(!ui.complete(
            request.stamp,
            request.id,
            Outcome::IncompleteFiles { saved, unsaved }
        ));
        assert_eq!(
            ui.phase(),
            &Phase::Finished(Outcome::Failed("Invalid capture result".into()))
        );
        // Invalid current terminal result cannot be overwritten by a later
        // correction to the same request.
        assert!(!ui.complete(request.stamp, request.id, incomplete_files()));
    }
    let mut single = host(1, [true; 6]);
    single.outputs.truncate(1);
    let (mut ui, request) = pending_screen_file(single, Destination::Default);
    assert_eq!(request.target, Target::Screens(vec![1]));
    assert!(!ui.complete(request.stamp, request.id, incomplete_files()));
    assert_eq!(
        ui.phase(),
        &Phase::Finished(Outcome::Failed("Invalid capture result".into()))
    );
}

#[test]
fn incomplete_files_never_applies_to_clipboard_region_or_recording() {
    let (mut clipboard, request) = pending_screen_file(host(1, [true; 6]), Destination::Clipboard);
    assert_eq!(request.target, Target::Screens(vec![1, 2]));
    assert!(!clipboard.complete(request.stamp, request.id, incomplete_files()));
    assert_eq!(
        clipboard.phase(),
        &Phase::Finished(Outcome::Failed("Invalid capture result".into()))
    );
    for mode in [MODES[1], MODES[2], MODES[3]] {
        let mut ui = CaptureUi::default();
        assert!(ui.observe_host(host(1, [true; 6])));
        assert!(ui.select_mode(mode));
        if mode.source == Source::Window {
            let ticket = ui.begin_pick().unwrap();
            assert!(ui.set_picked(
                ticket,
                Picked {
                    token: 9,
                    kind: PickKind::Window,
                    output: 1,
                    geometry: rect(-100, 10, 50, 80),
                },
            ));
        }
        let Some(Effect::Submit(request)) = ui.activate(0) else {
            panic!("synthetic unsupported-result control request expected")
        };
        assert!(!ui.complete(request.stamp, request.id, incomplete_files()));
        assert_eq!(
            ui.phase(),
            &Phase::Finished(Outcome::Failed("Invalid capture result".into()))
        );
        assert!(!ui.recording_indicated());
    }
}

#[test]
fn old_incomplete_result_cannot_replace_fresh_host_request() {
    let (mut ui, old) = pending_screen_file(host(1, [true; 6]), Destination::Default);
    let mut replacement = host(2, [true; 6]);
    replacement.stamp.output_revision = 4;
    replacement.outputs.push(Output {
        id: 3,
        label: "Fixture third".into(),
        bounds: rect(1200, 0, 1000, 800),
    });
    assert!(ui.observe_host(replacement));
    assert!(ui.select_mode(MODES[0]));
    let Some(Effect::Submit(current)) = ui.activate(0) else {
        panic!("fresh synthetic request expected")
    };
    let before = ui.view_revision();
    assert!(!ui.complete(old.stamp, old.id, incomplete_files()));
    assert_eq!(ui.phase(), &Phase::Awaiting(current.clone()));
    assert_eq!(ui.view_revision(), before);
    assert_eq!(current.target, Target::Screens(vec![1, 2, 3]));
    let current_result = Outcome::IncompleteFiles {
        saved: 1,
        unsaved: 2,
    };
    assert!(ui.complete(current.stamp, current.id, current_result.clone()));
    assert_eq!(ui.phase(), &Phase::Finished(current_result));
}

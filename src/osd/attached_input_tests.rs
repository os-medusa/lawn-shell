// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use crate::notification::presentation::Admission;

fn pin(n: u64) -> OsdPin {
    OsdPin {
        admission: Admission {
            session_epoch: 1,
            output_epoch: 1,
        },
        generation: n,
    }
}
fn geometry(line: bool) -> TrackGeometry {
    TrackGeometry {
        x: 0.,
        y: 0.,
        width: 122.,
        line,
    }
}
#[test]
fn exact_source_line_pill_and_outside_drag_clamp() {
    assert_eq!(geometry(true).fraction(0.), Some(0.));
    assert_eq!(geometry(true).fraction(61.), Some(0.5));
    assert_eq!(geometry(false).fraction(11.), Some(0.));
    assert_eq!(geometry(false).fraction(61.), Some(0.5));
    assert_eq!(geometry(false).fraction(111.), Some(1.));
    assert_eq!(geometry(false).fraction(-50.), Some(0.));
    assert_eq!(geometry(true).fraction(500.), Some(1.));
    assert!(geometry(false).fraction(f64::NAN).is_none());
}
#[test]
fn press_move_hover_release_exact_pin_and_no_duplicate_same_fraction() {
    let mut input = AttachedInput::default();
    let p = pin(1);
    assert!(input.bind(Some(p), p, true, true, geometry(false), 0.5));
    assert_eq!(
        input.hover(Some(p), p, true).unwrap().op,
        AttachedOp::Hover(true)
    );
    assert!(input.knob_visible(p));
    assert_eq!(
        input.press(Some(p), p, 61.),
        vec![AttachedIntent {
            pin: p,
            op: AttachedOp::Pressed(true)
        }]
    );
    assert!(input.moved(Some(p), p, 61.).is_none());
    assert_eq!(
        input.moved(Some(p), p, 111.).unwrap().op,
        AttachedOp::Move(1.0)
    );
    assert!(input.moved(Some(p), p, 111.).is_none());
    assert_eq!(
        input.hover(Some(p), p, false).unwrap().op,
        AttachedOp::Hover(false)
    );
    assert!(input.knob_visible(p)); // pressed still keeps source knob shown
    assert_eq!(
        input.release(Some(p), p).unwrap().op,
        AttachedOp::Pressed(false)
    );
    assert!(!input.knob_visible(p));
    assert!(input.moved(Some(p), p, 0.).is_none());
    assert!(input.release(Some(p), p).is_none());
}
#[test]
fn stale_callback_lock_new_pin_and_readonly_mic_fail_closed() {
    let mut input = AttachedInput::default();
    let old = pin(1);
    let fresh = pin(2);
    input.bind(Some(old), old, true, true, geometry(false), 0.4);
    assert_eq!(input.press(Some(old), old, 0.).len(), 2);
    assert!(input.moved(None, old, 100.).is_none());
    assert!(input.release(None, old).is_none());
    input.invalidate();
    assert!(input.bind(Some(fresh), fresh, true, false, geometry(true), 0.5));
    assert!(input.hover(Some(fresh), old, true).is_none());
    assert!(input.press(Some(fresh), fresh, 20.).is_empty());
    assert!(input.moved(Some(fresh), fresh, 20.).is_none());
    assert_eq!(
        input.hover(Some(fresh), fresh, true).unwrap().op,
        AttachedOp::Hover(true)
    );
    assert!(input.release(Some(fresh), fresh).is_none());
    assert!(!input.bind(None, fresh, true, true, geometry(true), 0.5));
    assert!(!input.knob_visible(fresh));
}

#[test]
fn exact_stale_drag_cleanup_does_not_clear_new_binding() {
    let (old, new) = (pin(1), pin(2));
    let mut input = AttachedInput::default();
    input.bind(Some(old), old, true, true, geometry(true), 0.5);
    assert_eq!(input.press(Some(old), old, 0.).len(), 2);
    assert!(!input.abandon_stale_drag(Some(old), old));
    assert!(input.abandon_stale_drag(None, old));
    assert!(!input.abandon_stale_drag(None, old));
    input.bind(Some(new), new, true, true, geometry(true), 0.5);
    assert_eq!(input.press(Some(new), new, 0.).len(), 2);
    assert!(!input.abandon_stale_drag(Some(new), old));
    assert_eq!(
        input.release(Some(new), new).unwrap().op,
        AttachedOp::Pressed(false)
    );
}

#[test]
fn stale_bind_and_render_rejection_preserve_current_replacement_press() {
    let (old, new) = (pin(1), pin(2));
    let mut input = AttachedInput::default();
    assert!(input.bind(Some(old), old, true, true, geometry(true), 0.5));
    assert!(input.bind(Some(new), new, true, true, geometry(true), 0.5));
    assert_eq!(input.press(Some(new), new, 0.).len(), 2);
    assert!(input.knob_visible(new));
    // A delayed old render is rejected without clearing the exact current
    // binding, even if its geometry or value is also malformed.
    assert!(!input.bind(Some(new), old, true, true, geometry(true), f64::NAN));
    input.reject_binding(Some(new), old);
    assert!(input.knob_visible(new));
    assert!(input.release(Some(new), old).is_none());
    assert_eq!(
        input.release(Some(new), new).unwrap().op,
        AttachedOp::Pressed(false)
    );
    assert!(!input.knob_visible(new));
    assert!(input.release(Some(new), new).is_none());
}

#[test]
fn malformed_current_missing_current_and_retired_bindings_still_clear() {
    let (old, new) = (pin(1), pin(2));
    let mut input = AttachedInput::default();
    assert!(input.bind(Some(new), new, true, true, geometry(true), 0.5));
    assert_eq!(input.press(Some(new), new, 0.).len(), 2);
    assert!(!input.bind(Some(new), new, true, true, geometry(true), f64::NAN));
    assert!(!input.knob_visible(new));
    assert!(input.release(Some(new), new).is_none());

    assert!(input.bind(Some(new), new, true, true, geometry(true), 0.5));
    assert_eq!(input.press(Some(new), new, 0.).len(), 2);
    input.reject_binding(None, old);
    assert!(!input.knob_visible(new));
    assert!(input.release(None, new).is_none());

    assert!(input.bind(Some(old), old, true, true, geometry(true), 0.5));
    assert_eq!(input.press(Some(old), old, 0.).len(), 2);
    assert!(!input.bind(Some(new), old, true, true, geometry(true), 0.5));
    assert!(!input.knob_visible(old));
    assert!(input.release(Some(new), old).is_none());
}

use super::*;
use crate::launcher::launch::ContextPin;
use std::time::Duration;
fn pin(frame: u64) -> ViewPin {
    ViewPin {
        context: ContextPin {
            authority: 1,
            session: 1,
            output: 1,
        },
        context_revision: 1,
        catalog: 1,
        frame,
    }
}
fn frame(frame: u64, page: usize, scope: Scope) -> Frame {
    Frame {
        pin: pin(frame),
        scope,
        width: 800.,
        pages: 3,
        page,
    }
}
#[test]
fn source_three_lines_one_notch_then_wait_exact_new_page_and_settle() {
    let t = Instant::now();
    let mut w = WheelGate::default();
    let root = Scope::Root;
    assert!(w.observe(frame(1, 0, root.clone()), t));
    assert!(!w.has_pending());
    for _ in 0..2 {
        assert!(
            w.wheel(pin(1), &root, WheelDelta::Lines(0., -1.), t)
                .is_none()
        );
    }
    assert_eq!(
        w.wheel(pin(1), &root, WheelDelta::Lines(0., -1.), t),
        Some(PageIntent {
            pin: pin(1),
            scope: root.clone(),
            page: 1
        })
    );
    assert!(w.has_pending());
    assert!(
        w.wheel(pin(1), &root, WheelDelta::Pages(0., -1.), t)
            .is_none()
    );
    assert!(w.has_pending());
    assert!(w.observe(frame(2, 1, root.clone()), t));
    assert!(!w.has_pending());
    assert!(
        w.wheel(pin(1), &root, WheelDelta::Pages(0., -1.), t)
            .is_none()
    );
    assert!(
        w.wheel(
            pin(2),
            &root,
            WheelDelta::Pages(0., -1.),
            t + Duration::from_millis(100)
        )
        .is_none()
    );
    let now = t + Duration::from_millis(301);
    assert_eq!(
        w.wheel(pin(2), &root, WheelDelta::Pages(0., -1.), now),
        Some(PageIntent {
            pin: pin(2),
            scope: root,
            page: 2
        })
    );
}
#[test]
fn stale_invalid_frame_and_scope_change_clear_partial_wheel() {
    let t = Instant::now();
    let mut w = WheelGate::default();
    let root = Scope::Root;
    assert!(w.observe(frame(1, 0, root.clone()), t));
    assert!(
        w.wheel(pin(1), &root, WheelDelta::Lines(0., -2.), t)
            .is_none()
    );
    let folder = Scope::Folder("folder:1".into());
    assert!(w.observe(frame(2, 0, folder.clone()), t));
    assert!(
        w.wheel(pin(1), &root, WheelDelta::Pages(0., -1.), t)
            .is_none()
    );
    assert!(
        w.wheel(pin(2), &folder, WheelDelta::Lines(0., -1.), t)
            .is_none()
    );
    assert!(!w.observe(frame(3, 99, folder.clone()), t));
    assert!(!w.observe(frame(2, 0, folder.clone()), t));
    assert!(
        w.wheel(pin(2), &folder, WheelDelta::Pages(0., -1.), t)
            .is_none()
    );
    assert!(w.observe(frame(4, 0, folder.clone()), t));
    assert_eq!(
        w.wheel(pin(4), &folder, WheelDelta::Pages(0., -1.), t)
            .unwrap()
            .page,
        1
    );
}
#[test]
fn suspend_discards_partial_and_backward_input_cannot_advance() {
    let t = Instant::now();
    let root = Scope::Root;
    let mut w = WheelGate::default();
    assert!(w.observe(frame(1, 0, root.clone()), t));
    assert!(
        w.wheel(pin(1), &root, WheelDelta::Lines(0., -2.), t)
            .is_none()
    );
    w.suspend(t);
    assert!(
        w.wheel(
            pin(1),
            &root,
            WheelDelta::Lines(0., -1.),
            t + Duration::from_millis(1)
        )
        .is_none()
    );
    assert!(
        w.wheel(pin(1), &root, WheelDelta::Pages(0., -1.), t)
            .is_none()
    );
    assert!(w.observe(frame(1, 0, root.clone()), t + Duration::from_millis(2)));
    assert!(!w.observe(frame(1, 1, root.clone()), t + Duration::from_millis(2)));
    w.revoke();
    assert!(!w.observe(frame(1, 0, root.clone()), t + Duration::from_millis(3)));
    assert!(w.observe(frame(2, 0, root), t + Duration::from_millis(3)));
}

#[test]
fn unrelated_new_frame_same_page_discards_partial_old_wheel() {
    let t = Instant::now();
    let root = Scope::Root;
    let mut w = WheelGate::default();
    assert!(w.observe(frame(1, 0, root.clone()), t));
    assert!(
        w.wheel(pin(1), &root, WheelDelta::Lines(0., -2.), t)
            .is_none()
    );
    assert!(w.observe(frame(2, 0, root.clone()), t));
    assert!(
        w.wheel(pin(2), &root, WheelDelta::Lines(0., -1.), t)
            .is_none()
    );
    assert!(
        w.wheel(pin(1), &root, WheelDelta::Pages(0., -1.), t)
            .is_none()
    );
}

#[test]
fn same_pin_geometry_aba_after_revoke_never_matches_old_frame() {
    let t = Instant::now();
    let root = Scope::Root;
    let mut w = WheelGate::default();
    let a = frame(1, 0, root.clone());
    assert!(w.observe(a.clone(), t));
    assert!(w.matches_current(&a));
    let mut b = a.clone();
    b.width = 400.;
    assert!(!w.observe(b.clone(), t));
    assert!(!w.matches_current(&b));
    // View rejects contradictory current render and explicitly revokes.
    w.revoke();
    assert!(!w.matches_current(&a));
    assert!(!w.observe(a.clone(), t));
    let next = frame(2, 0, root);
    assert!(w.observe(next.clone(), t));
    assert!(w.matches_current(&next));
}

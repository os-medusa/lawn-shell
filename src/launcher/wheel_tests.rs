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

#[test]
fn pointer_uses_source_flick_and_shares_wheel_pending_and_settle() {
    let t = Instant::now();
    let mut gate = WheelGate::default();
    let root = Scope::Root;
    let a = frame(1, 0, root.clone());
    assert!(gate.observe(a.clone(), t));
    let mut swipe = gate.begin_pointer(&a, 600., t).unwrap();
    assert_eq!(
        swipe.update(595., t + Duration::from_millis(1)),
        Some(false)
    );
    assert_eq!(
        swipe.update(580., t + Duration::from_millis(10)),
        Some(true)
    );
    assert_eq!(
        swipe.update(180., t + Duration::from_millis(20)),
        Some(true)
    );
    let release = t + Duration::from_millis(30);
    match gate.end_pointer(swipe, 160., release) {
        PointerEnd::Settled(Some(intent)) => assert_eq!(
            intent,
            PageIntent {
                pin: pin(1),
                scope: root.clone(),
                page: 1
            }
        ),
        _ => panic!("expected source flick page"),
    }
    assert!(gate.has_pending());
    assert!(gate.begin_pointer(&a, 200., release).is_none());
    assert!(
        gate.wheel(pin(1), &root, WheelDelta::Pages(0., -1.), release)
            .is_none()
    );
    let b = frame(2, 1, root.clone());
    assert!(gate.observe(b.clone(), release));
    assert!(!gate.has_pending());
    assert!(
        gate.wheel(pin(2), &root, WheelDelta::Pages(0., -1.), release)
            .is_none()
    );

    let later = t + Duration::from_millis(400);
    let mut reverse = gate.begin_pointer(&b, 180., later).unwrap();
    assert_eq!(
        reverse.update(200., later + Duration::from_millis(10)),
        Some(true)
    );
    assert_eq!(
        reverse.update(600., later + Duration::from_millis(20)),
        Some(true)
    );
    assert!(matches!(
        gate.end_pointer(reverse, 620., later + Duration::from_millis(30)),
        PointerEnd::Settled(Some(PageIntent { page: 0, .. }))
    ));
    assert!(gate.has_pending());
}

#[test]
fn pointer_current_edge_same_page_and_click_are_distinct() {
    let t = Instant::now();
    let mut gate = WheelGate::default();
    let a = frame(1, 0, Scope::Root);
    assert!(gate.observe(a.clone(), t));
    let click = gate.begin_pointer(&a, 200., t).unwrap();
    assert!(matches!(
        gate.end_pointer(click, 205., t),
        PointerEnd::Click
    ));
    let mut edge = gate.begin_pointer(&a, 200., t).unwrap();
    assert_eq!(edge.update(210., t), Some(true));
    assert_eq!(edge.update(700., t), Some(true));
    assert!(matches!(
        gate.end_pointer(edge, 710., t + Duration::from_millis(1)),
        PointerEnd::Settled(None)
    ));
    assert!(!gate.has_pending());
    let mut single = a;
    single.pin = pin(2);
    single.pages = 1;
    let later = t + Duration::from_millis(500);
    assert!(gate.observe(single.clone(), later));
    let mut swipe = gate.begin_pointer(&single, 600., later).unwrap();
    assert_eq!(swipe.update(580., later), Some(true));
    assert_eq!(swipe.update(180., later), Some(true));
    assert!(matches!(
        gate.end_pointer(swipe, 160., later),
        PointerEnd::Settled(None)
    ));
    assert!(!gate.has_pending());
}

#[test]
fn pointer_epoch_is_retired_on_replacement_wheel_suspend_or_bad_sample() {
    let t = Instant::now();
    let mut gate = WheelGate::default();
    let a = frame(1, 0, Scope::Root);
    assert!(gate.observe(a.clone(), t));
    let old = gate.begin_pointer(&a, 600., t).unwrap();
    let replacement = gate.begin_pointer(&a, 600., t).unwrap();
    assert!(matches!(
        gate.end_pointer(old, 600., t),
        PointerEnd::Ignored
    ));
    assert!(matches!(
        gate.end_pointer(replacement, 600., t),
        PointerEnd::Click
    ));

    let old = gate.begin_pointer(&a, 600., t).unwrap();
    assert!(
        gate.wheel(a.pin, &a.scope, WheelDelta::Lines(0., -1.), t)
            .is_none()
    );
    assert!(matches!(
        gate.end_pointer(old, 600., t),
        PointerEnd::Ignored
    ));

    let old = gate.begin_pointer(&a, 600., t).unwrap();
    gate.suspend(t);
    assert!(matches!(
        gate.end_pointer(old, 600., t),
        PointerEnd::Ignored
    ));

    let mut old = gate.begin_pointer(&a, 600., t).unwrap();
    assert_eq!(old.update(900., t), None);
    assert!(matches!(
        gate.end_pointer(old, 600., t),
        PointerEnd::Ignored
    ));
    let old = gate.begin_pointer(&a, 600., t).unwrap();
    let b = frame(2, 0, Scope::Root);
    assert!(gate.observe(b.clone(), t));
    assert!(matches!(
        gate.end_pointer(old, 600., t),
        PointerEnd::Ignored
    ));
    let old = gate.begin_pointer(&b, 600., t).unwrap();
    let mut recreated = WheelGate::default();
    assert!(recreated.observe(b, t));
    assert!(matches!(
        recreated.end_pointer(old, 600., t),
        PointerEnd::Ignored
    ));
}

#[test]
fn folder_pointer_has_exact_parent_scope_and_shared_page_pending() {
    let t = Instant::now();
    let mut gate = WheelGate::default();
    let root = frame(1, 0, Scope::Root);
    assert!(gate.observe(root.clone(), t));
    let old_root = gate.begin_pointer(&root, 600., t).unwrap();

    let a = frame(2, 0, Scope::Folder("folder:a".into()));
    assert!(gate.observe(a.clone(), t));
    assert!(matches!(
        gate.end_pointer(old_root, 600., t),
        PointerEnd::Ignored
    ));
    let old_a = gate.begin_pointer(&a, 600., t).unwrap();
    let mut forged = a.clone();
    forged.scope = Scope::Folder("folder:b".into());
    assert!(gate.begin_pointer(&forged, 600., t).is_none());
    let b = frame(3, 0, forged.scope);
    assert!(gate.observe(b.clone(), t));
    assert!(matches!(
        gate.end_pointer(old_a, 600., t),
        PointerEnd::Ignored
    ));

    let mut swipe = gate.begin_pointer(&b, 600., t).unwrap();
    assert_eq!(swipe.update(580., t), Some(true));
    assert_eq!(
        swipe.update(180., t + Duration::from_millis(10)),
        Some(true)
    );
    let release = t + Duration::from_millis(20);
    match gate.end_pointer(swipe, 160., release) {
        PointerEnd::Settled(Some(intent)) => assert_eq!(
            intent,
            PageIntent {
                pin: b.pin,
                scope: b.scope.clone(),
                page: 1,
            }
        ),
        _ => panic!("expected exact folder page"),
    }
    assert!(gate.has_pending());
    assert!(gate.begin_pointer(&b, 600., release).is_none());
    assert!(
        gate.wheel(b.pin, &b.scope, WheelDelta::Pages(0., -1.), release)
            .is_none()
    );

    let mut single = frame(4, 0, Scope::Folder("folder:single".into()));
    single.pages = 1;
    assert!(gate.observe(single.clone(), release));
    assert!(gate.begin_pointer(&single, 600., release).is_none());
    let mut root_single = frame(5, 0, Scope::Root);
    root_single.pages = 1;
    assert!(gate.observe(root_single.clone(), release));
    assert!(gate.begin_pointer(&root_single, 600., release).is_some());
}

// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use crate::osd::model::{Control, LevelStamp, Levels, OsdModel, SoundLevel};
fn admission(epoch: u64) -> Admission {
    Admission {
        session_epoch: 1,
        output_epoch: epoch,
    }
}
fn rect(x: i32, y: i32, w: u32, h: u32) -> Rect {
    Rect::new(x, y, w, h).unwrap()
}
fn output(covered: bool) -> OutputGeometry {
    OutputGeometry::new(
        admission(1),
        rect(-1920, -20, 1920, 1080),
        rect(-1920, 12, 1920, 1048),
        covered,
        1.5,
    )
    .unwrap()
}
fn bar() -> BarGeometry {
    BarGeometry::new(
        admission(1),
        rect(-1920, -20, 1920, 32),
        Anchors {
            sound: Some(rect(1700, 2, 28, 28)),
            control_center: Some(rect(1780, 2, 32, 28)),
            keyboard_layout: Some(rect(4, 2, 24, 28)),
        },
    )
    .unwrap()
}
fn level(placement: Placement, control: Control) -> Snapshot {
    let mut model = OsdModel::default();
    model.set_admission(Some(admission(1)));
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
            brightness: Some(50),
            ..Default::default()
        }
    ));
    model.set_placement(placement);
    model.request(control, 0, |_| Ok::<_, ()>(())).unwrap();
    model.snapshot(0).unwrap()
}
fn attached() -> Placement {
    Placement::BarItem {
        separate: true,
        module_height: 70,
    }
}
#[test]
fn floating_uses_verified_work_area_top_centre_and_logical_scale() {
    let note = level(Placement::Floating, Control::VolumeUp);
    let result = position(Some(note.pin), &note, Some(&output(false)), Some(&bar())).unwrap();
    assert_eq!(result.rect(), rect(-1100, 18, 280, 54));
    assert_eq!(result.anchor(), None);
    assert_eq!(result.scale(), 1.5);
    // Different output scale does not multiply logical source geometry.
    let other = OutputGeometry::new(
        admission(1),
        rect(-1920, -20, 1920, 1080),
        rect(-1920, 12, 1920, 1048),
        false,
        2.0,
    )
    .unwrap();
    assert_eq!(
        position(Some(note.pin), &note, Some(&other), None)
            .unwrap()
            .rect(),
        result.rect()
    );
}
#[test]
fn attached_anchor_priority_clamping_and_source_covered_fallback() {
    let volume = level(attached(), Control::VolumeUp);
    let o = output(false);
    let b = bar();
    let result = position(Some(volume.pin), &volume, Some(&o), Some(&b)).unwrap();
    assert_eq!(result.anchor(), Some(AnchorItem::Sound));
    assert_eq!(result.rect(), rect(-352, 16, 292, 64));
    let display = level(attached(), Control::BrightnessUp);
    let r = position(Some(display.pin), &display, Some(&o), Some(&b)).unwrap();
    assert_eq!(r.anchor(), Some(AnchorItem::ControlCenter));
    assert_eq!(r.rect(), rect(-298, 16, 292, 64)); // right margin clamps
    let b2 = BarGeometry::new(
        admission(1),
        b.rect(),
        Anchors {
            sound: None,
            control_center: b.anchors.control_center,
            keyboard_layout: None,
        },
    )
    .unwrap();
    assert_eq!(
        position(Some(volume.pin), &volume, Some(&o), Some(&b2))
            .unwrap()
            .anchor(),
        Some(AnchorItem::ControlCenter)
    );
    let covered = output(true);
    for possible in [Some(&b), None] {
        let r = position(Some(volume.pin), &volume, Some(&covered), possible).unwrap();
        assert_eq!(r.anchor(), None);
        assert_eq!(r.rect(), rect(-1106, 18, 292, 64));
    }
    let no_bar = position(Some(volume.pin), &volume, Some(&o), None).unwrap();
    assert_eq!(no_bar.rect(), rect(-1106, 18, 292, 64));
}
#[test]
fn keyboard_layout_uses_only_exact_keyboard_anchor_and_clamps_left() {
    let mut m = OsdModel::default();
    m.set_admission(Some(admission(1)));
    m.set_placement(attached());
    assert!(m.follow_layout(
        1,
        LevelStamp {
            epoch: 1,
            revision: 1
        },
        "en"
    ));
    assert!(m.keyboard_layout_changed(
        1,
        LevelStamp {
            epoch: 1,
            revision: 2
        },
        "ru",
        0
    ));
    let note = m.snapshot(0).unwrap();
    let o = output(false);
    let b = bar();
    let r = position(Some(note.pin), &note, Some(&o), Some(&b)).unwrap();
    assert_eq!(r.anchor(), Some(AnchorItem::KeyboardLayout));
    assert_eq!(r.rect(), rect(-1914, 16, 292, 64));
    let missing = BarGeometry::new(
        admission(1),
        b.rect(),
        Anchors {
            keyboard_layout: None,
            ..b.anchors
        },
    )
    .unwrap();
    assert_eq!(
        position(Some(note.pin), &note, Some(&o), Some(&missing))
            .unwrap()
            .anchor(),
        None
    );
}
#[test]
fn stale_missing_origin_invalid_bounds_and_narrow_output_fail_closed() {
    let note = level(attached(), Control::VolumeUp);
    assert!(position(None, &note, Some(&output(false)), None).is_none());
    assert!(position(Some(note.pin), &note, None, None).is_none());
    let stale = OutputGeometry::new(
        admission(2),
        rect(0, 0, 800, 600),
        rect(0, 30, 800, 570),
        false,
        1.,
    )
    .unwrap();
    assert!(position(Some(note.pin), &note, Some(&stale), None).is_none());
    let oldbar = BarGeometry::new(admission(2), rect(0, 0, 800, 30), Anchors::default()).unwrap();
    assert!(position(Some(note.pin), &note, Some(&output(false)), Some(&oldbar)).is_none());
    assert!(Rect::new(i32::MAX, 0, 30, 30).is_none());
    assert!(Rect::new(0, 0, 0, 1).is_none());
    assert!(
        OutputGeometry::new(
            admission(1),
            rect(0, 0, 800, 600),
            rect(0, 30, 800, 600),
            false,
            1.
        )
        .is_none()
    );
    assert!(
        OutputGeometry::new(
            admission(1),
            rect(0, 0, 800, 600),
            rect(0, 30, 800, 570),
            false,
            f64::NAN
        )
        .is_none()
    );
    assert!(
        BarGeometry::new(
            admission(1),
            rect(0, 0, 500, 30),
            Anchors {
                sound: Some(rect(490, 0, 20, 20)),
                ..Default::default()
            }
        )
        .is_none()
    );
    let narrow = OutputGeometry::new(
        admission(1),
        rect(0, 0, 280, 700),
        rect(0, 30, 280, 670),
        false,
        1.,
    )
    .unwrap();
    assert!(position(Some(note.pin), &note, Some(&narrow), None).is_none());
    let wrong_bar =
        BarGeometry::new(admission(1), rect(0, 0, 800, 30), Anchors::default()).unwrap();
    assert!(
        position(
            Some(note.pin),
            &note,
            Some(&output(false)),
            Some(&wrong_bar)
        )
        .is_none()
    );
}

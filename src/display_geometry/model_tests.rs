// SPDX-License-Identifier: GPL-3.0-only
use super::*;

fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn row(name: &str, id: &str, incarnation: u64) -> OutputRow {
    OutputRow {
        incarnation,
        logical_id: id.into(),
        wayland_name: name.into(),
        destinations: vec![format!("physical-{id}")],
        bounds: rect(-1280, -200, 1280, 900),
        work: rect(-1280, -168, 1280, 868),
        scale120: 180,
        rotation: 1,
        primary: true,
    }
}

fn available(outputs: Vec<OutputRow>) -> GeometryRead {
    GeometryRead {
        instance: "fixture-compositor".into(),
        seat: "seat0".into(),
        revision: 5,
        topology: 7,
        applied: 9,
        available: true,
        outputs,
    }
}

fn withdrawn() -> GeometryRead {
    GeometryRead {
        instance: String::new(),
        seat: String::new(),
        revision: 6,
        topology: 0,
        applied: 0,
        available: false,
        outputs: vec![],
    }
}

#[test]
fn available_empty_is_distinct_from_withdrawal_and_correlation_is_exact() {
    let empty = available(vec![]);
    let missing = withdrawn();
    assert!(empty.validate() && missing.validate());
    assert_ne!(empty, missing);
    let mut later = empty.clone();
    later.applied += 1; // HDR-only metadata may advance the applied revision.
    assert!(later.validate());
    assert_ne!(empty, later);
    // The producer's applied correlation is not a separate positive
    // geometry counter; preserve it without inventing a minimum.
    later.applied = 0;
    assert!(later.validate());
    for invalid in [
        GeometryRead {
            revision: 0,
            ..missing.clone()
        },
        GeometryRead {
            instance: "retained".into(),
            ..missing.clone()
        },
        GeometryRead {
            seat: "retained".into(),
            ..missing.clone()
        },
        GeometryRead {
            topology: 1,
            ..missing.clone()
        },
        GeometryRead {
            applied: 1,
            ..missing.clone()
        },
        GeometryRead {
            outputs: vec![row("DP-1", "one", 1)],
            ..missing
        },
        GeometryRead {
            instance: String::new(),
            ..empty.clone()
        },
        GeometryRead {
            seat: String::new(),
            ..empty.clone()
        },
        GeometryRead {
            topology: 0,
            ..empty
        },
    ] {
        assert!(!invalid.validate());
    }
}

#[test]
fn negative_origins_fractional_scale_and_mirror_destination_order_are_preserved() {
    let mut mirrored = row("DP-1", "one", 19);
    mirrored.destinations.push("physical-mirror".into());
    mirrored.scale120 = 121;
    let mut second = row("HDMI-A-1", "two", 25);
    second.bounds = rect(0, 0, 1920, 1080);
    second.work = rect(0, 30, 1920, 1050);
    second.scale120 = 480;
    second.rotation = 3;
    second.primary = false;
    let read = available(vec![mirrored, second]);
    assert!(read.validate());
    assert_eq!(read.outputs[0].bounds.x, -1280);
    assert_eq!(read.outputs[0].scale120, 121);
    let mut reordered = read.clone();
    reordered.outputs[0].destinations.reverse();
    assert!(reordered.validate());
    assert_ne!(read, reordered); // No normalization of physical destination order.

    // These edge-touching logical bounds are disjoint. True overlap,
    // including coincident logical rows, is invalid even with unique names.
    let mut overlap = read.clone();
    overlap.outputs[1].bounds = rect(-1, 0, 1920, 1080);
    overlap.outputs[1].work = rect(-1, 30, 1920, 1050);
    assert!(!overlap.validate());
    let mut coincident = read;
    coincident.outputs[1].bounds = coincident.outputs[0].bounds;
    coincident.outputs[1].work = coincident.outputs[0].work;
    assert!(!coincident.validate());
}

#[test]
fn invalid_extent_work_area_scale_rotation_and_overflow_fail_closed() {
    let valid = row("DP-1", "one", 1);
    for invalid in [
        OutputRow {
            bounds: rect(0, 0, 0, 1),
            ..valid.clone()
        },
        OutputRow {
            bounds: rect(0, 0, -1, 1),
            ..valid.clone()
        },
        OutputRow {
            bounds: rect(i32::MAX, 0, 1, 1),
            ..valid.clone()
        },
        OutputRow {
            bounds: rect(0, i32::MAX, 1, 1),
            ..valid.clone()
        },
        OutputRow {
            bounds: rect(0, 0, MAX_DIMENSION + 1, 1),
            ..valid.clone()
        },
        OutputRow {
            bounds: rect(-MAX_COORD - 1, 0, 1, 1),
            ..valid.clone()
        },
        OutputRow {
            work: rect(-1281, -168, 1280, 868),
            ..valid.clone()
        },
        OutputRow {
            work: rect(-1280, -168, -1, 868),
            ..valid.clone()
        },
        OutputRow {
            work: rect(-1280, -168, 0, 868),
            ..valid.clone()
        },
        OutputRow {
            work: rect(-1280, -168, 1280, 0),
            ..valid.clone()
        },
        OutputRow {
            work: rect(-1280, -168, 1280, 869),
            ..valid.clone()
        },
        OutputRow {
            scale120: 119,
            ..valid.clone()
        },
        OutputRow {
            scale120: 481,
            ..valid.clone()
        },
        OutputRow {
            rotation: 4,
            ..valid
        },
    ] {
        assert!(!available(vec![invalid]).validate());
    }
}

#[test]
fn duplicate_ambiguous_unsorted_and_malformed_identities_are_rejected() {
    let a = row("DP-1", "one", 1);
    let mut b = row("HDMI-A-1", "two", 2);
    b.primary = false;
    b.bounds = rect(0, -200, 1280, 900);
    b.work = rect(0, -168, 1280, 868);
    assert!(available(vec![a.clone(), b.clone()]).validate());
    assert!(!available(vec![b.clone(), a.clone()]).validate());
    for duplicate in [
        OutputRow {
            incarnation: a.incarnation,
            ..b.clone()
        },
        OutputRow {
            logical_id: a.logical_id.clone(),
            ..b.clone()
        },
        OutputRow {
            wayland_name: a.wayland_name.clone(),
            ..b.clone()
        },
        OutputRow {
            destinations: a.destinations.clone(),
            ..b.clone()
        },
    ] {
        assert!(!available(vec![a.clone(), duplicate]).validate());
    }
    for invalid in [
        OutputRow {
            incarnation: 0,
            ..a.clone()
        },
        OutputRow {
            wayland_name: "DP-1\n".into(),
            ..a.clone()
        },
        OutputRow {
            logical_id: "".into(),
            ..a.clone()
        },
        OutputRow {
            destinations: vec![],
            ..a.clone()
        },
        OutputRow {
            destinations: vec!["same".into(), "same".into()],
            ..a.clone()
        },
        OutputRow {
            destinations: vec!["x".repeat(MAX_TEXT_BYTES + 1)],
            ..a.clone()
        },
        OutputRow {
            destinations: (0..=MAX_DESTINATIONS).map(|i| i.to_string()).collect(),
            ..a.clone()
        },
    ] {
        assert!(!available(vec![invalid]).validate());
    }
    let mut no_primary = a.clone();
    no_primary.primary = false;
    assert!(!available(vec![no_primary.clone()]).validate());
    assert!(!available(vec![no_primary, b.clone()]).validate());
    let mut primary_b = b;
    primary_b.primary = true;
    assert!(!available(vec![a.clone(), primary_b]).validate());
    assert!(!available(vec![a; MAX_OUTPUTS + 1]).validate());
}

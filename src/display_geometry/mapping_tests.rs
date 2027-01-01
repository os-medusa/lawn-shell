// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use crate::display_geometry::Rect;

fn scope(generation: u64, owner: u64) -> Scope {
    Scope {
        generation,
        session: 7,
        dbus_owner: owner,
        wayland_connection: 9,
    }
}
fn row(name: &str, id: &str, incarnation: u64, x: i32, primary: bool) -> OutputRow {
    OutputRow {
        incarnation,
        logical_id: id.into(),
        wayland_name: name.into(),
        destinations: vec![format!("physical-{id}")],
        bounds: Rect {
            x,
            y: 0,
            width: 100,
            height: 100,
        },
        work: Rect {
            x,
            y: 10,
            width: 100,
            height: 90,
        },
        scale120: 121,
        rotation: 0,
        primary,
    }
}
fn read(revision: u64, applied: u64) -> GeometryRead {
    GeometryRead {
        instance: "fixture-compositor".into(),
        seat: "seat0".into(),
        revision,
        topology: 3,
        applied,
        available: true,
        outputs: vec![
            row("DP-1", "one", 100, -100, true),
            row("HDMI-A-1", "two", 200, 0, false),
        ],
    }
}
fn withdrawn(revision: u64) -> GeometryRead {
    GeometryRead {
        instance: String::new(),
        seat: String::new(),
        revision,
        topology: 0,
        applied: 0,
        available: false,
        outputs: vec![],
    }
}
fn output(resource: u64, name: &str) -> LocalOutput {
    LocalOutput {
        resource,
        name: Some(name.into()),
        done: true,
    }
}
fn inventory(revision: u64) -> Inventory {
    Inventory {
        revision,
        complete: true,
        // Registry observation order differs from authoritative row order.
        outputs: vec![output(92, "HDMI-A-1"), output(91, "DP-1")],
    }
}
fn first(g: &mut GeometryGate, s: Scope, turn: u64, read: GeometryRead) -> RoundtripTicket {
    let ticket = g.begin_read(s, turn).unwrap();
    assert_eq!(ticket.scope(), s);
    let Step::Next(next) = g.finish_first(ticket, read) else {
        panic!("expected exact G1")
    };
    assert_eq!(next.scope(), s);
    next
}
fn second(
    g: &mut GeometryGate,
    roundtrip: RoundtripTicket,
    inventory: Inventory,
    turn: u64,
) -> ReadTicket {
    let Step::Next(next) = g.finish_roundtrip(roundtrip, inventory, turn) else {
        panic!("expected exact post-G1 roundtrip")
    };
    next
}

#[test]
fn two_reads_and_actual_inventory_correlate_rows_without_identity_guessing() {
    let mut g = GeometryGate::default();
    let s = scope(1, 41);
    assert!(g.bind(s));
    let value = read(8, 11);
    let roundtrip = first(&mut g, s, 1, value.clone());
    // Events delivered during the actual post-G1 roundtrip are expected.
    assert!(g.inventory_changed(s, 1));
    assert!(g.inventory_changed(s, 2));
    let g2 = second(&mut g, roundtrip, inventory(2), 2);
    assert!(g.mapping(s, 2).is_none()); // G1 + inventory is not enough.
    let Step::Next(pin) = g.finish_second(g2, value.clone(), 2) else {
        panic!("exact G2")
    };
    let mapped = g.mapping(s, 2).unwrap();
    assert_eq!(mapped.pin(), pin);
    assert_eq!(pin.scope(), s);
    assert_eq!(pin.inventory_revision(), 2);
    assert_eq!(mapped.geometry(), &value);
    let rows: Vec<_> = mapped
        .outputs()
        .map(|(row, local)| (row.incarnation, local))
        .collect();
    assert_eq!(rows, [(100, 91), (200, 92)]);
    // Same binding, demand and inventory cannot churn or start polling.
    assert!(g.bind(s));
    assert!(!g.renew_demand(s, 1));
    assert!(!g.renew_demand(s, 1));
    assert!(!g.inventory_changed(s, 2));
    assert!(!g.inventory_changed(s, 1));
    assert!(!g.geometry_invalidated(s, 8));
    assert!(g.begin_read(s, 3).is_none());
    assert_eq!(g.mapping(s, 2).unwrap().pin(), pin);
    assert!(g.mapping(s, 1).is_none());

    assert!(g.inventory_changed(s, 3));
    assert!(g.mapping(s, 2).is_none());
    let r2 = first(&mut g, s, 4, value.clone());
    let mut replaced = inventory(3);
    replaced.outputs[1].resource = 191; // same name, different actual object
    let t2 = second(&mut g, r2, replaced, 5);
    let Step::Next(fresh) = g.finish_second(t2, value, 3) else {
        panic!("fresh current mapping")
    };
    assert_ne!(fresh, pin); // identical source geometry, new local mapping
    assert_eq!(
        g.mapping(s, 3).unwrap().outputs().next().unwrap().1,
        191
    );
    assert_eq!(g.finish_second(g2, read(8, 11), 2), Step::Stale);
    assert_eq!(
        g.read_failed(g2, ReadFailure::Other, 6),
        FailureOutcome::Stale
    );
    assert_eq!(g.mapping(s, 3).unwrap().pin(), fresh);
}

#[test]
fn incomplete_initial_reports_can_qualify_same_producer_revision_on_new_barrier() {
    let mut g = GeometryGate::default();
    let s = scope(1, 41);
    assert!(g.bind(s));
    let read = read(8, 11);
    let old = first(&mut g, s, 1, read.clone());
    let mut incomplete = inventory(1);
    incomplete.outputs[0].name = None;
    incomplete.outputs[0].done = false;
    assert_eq!(
        g.finish_roundtrip(old, incomplete, 2),
        Step::Incomplete
    );
    assert!(g.begin_read(s, 2).is_none()); // no automatic retry
    // Actual current registry/name/done completion, same geometry R.
    assert!(g.inventory_changed(s, 2));
    let new = first(&mut g, s, 3, read.clone());
    assert_eq!(
        g.finish_roundtrip(old, inventory(2), 3),
        Step::Stale
    );
    let g2 = second(&mut g, new, inventory(2), 4);
    assert!(matches!(g.finish_second(g2, read, 2), Step::Next(_)));
    assert!(g.mapping(s, 2).is_some());
}

#[test]
fn hdr_applied_change_at_same_geometry_requires_new_exact_two_reads() {
    let mut g = GeometryGate::default();
    let s = scope(1, 41);
    assert!(g.bind(s));
    let r = first(&mut g, s, 1, read(8, 11));
    let t = second(&mut g, r, inventory(1), 2);
    // HDR-only applied correlation may change without geometry revision.
    // Exact G1 != G2, so no mapping is established.
    assert_eq!(g.finish_second(t, read(8, 12), 1), Step::Rejected);
    assert!(g.mapping(s, 1).is_none());
    assert!(g.begin_read(s, 3).is_none());
    assert!(g.configuration_changed(s, 10)); // authenticated source hint
    let r = first(&mut g, s, 3, read(8, 12));
    assert!(!g.configuration_changed(s, 9)); // stale delivered event
    let t = second(&mut g, r, inventory(1), 4);
    assert!(!g.configuration_changed(s, 10)); // duplicate event
    let Step::Next(pin) = g.finish_second(t, read(8, 12), 1) else {
        panic!("stable new applied correlation at same R")
    };
    assert_eq!(g.mapping(s, 1).unwrap().pin(), pin);
    assert!(!g.configuration_changed(s, 9));
    assert_eq!(g.mapping(s, 1).unwrap().pin(), pin);
    assert!(g.configuration_changed(s, 11));
    assert!(g.mapping(s, 1).is_none());

    // Applied is opaque: source may wrap; don't impose monotonic ordering.
    let r = first(&mut g, s, 5, read(8, 0));
    let t = second(&mut g, r, inventory(1), 6);
    assert!(matches!(g.finish_second(t, read(8, 0), 1), Step::Next(_)));
}

#[test]
fn empty_available_requires_actual_complete_empty_and_withdrawal_waits_source() {
    let mut g = GeometryGate::default();
    let s = scope(1, 41);
    assert!(g.bind(s));
    let t = g.begin_read(s, 1).unwrap();
    assert_eq!(g.finish_first(t, withdrawn(8)), Step::Withdrawn);
    assert!(!g.renew_demand(s, 1)); // successful false is not busy
    assert!(g.inventory_changed(s, 1));
    assert!(!g.geometry_invalidated(s, 0));
    assert!(!g.renew_demand(s, 2));
    assert!(g.begin_read(s, 2).is_none());
    assert!(!g.geometry_invalidated(s, 8));

    assert!(g.geometry_invalidated(s, 9));
    let mut empty = read(9, 11);
    empty.outputs.clear();
    let roundtrip = first(&mut g, s, 3, empty.clone());
    assert_eq!(
        g.finish_roundtrip(
            roundtrip,
            Inventory {
                revision: 1,
                complete: false,
                outputs: vec![],
            },
            4
        ),
        Step::Incomplete
    );
    assert!(g.inventory_changed(s, 2));
    let roundtrip = first(&mut g, s, 5, empty.clone());
    let g2 = second(
        &mut g,
        roundtrip,
        Inventory {
            revision: 2,
            complete: true,
            outputs: vec![],
        },
        6,
    );
    assert!(matches!(g.finish_second(g2, empty, 2), Step::Next(_)));
    assert_eq!(g.mapping(s, 2).unwrap().outputs().count(), 0);
}

#[test]
fn producer_highwater_and_same_revision_contradiction_never_revive() {
    let mut g = GeometryGate::default();
    let s = scope(1, 41);
    assert!(g.bind(s));
    assert!(g.geometry_invalidated(s, 8));
    let stale = g.begin_read(s, 1).unwrap();
    assert_eq!(g.finish_first(stale, read(7, 11)), Step::Rejected);
    assert!(!g.geometry_invalidated(s, 7));
    assert!(g.renew_demand(s, 1));
    let r = first(&mut g, s, 2, read(8, 11));
    let t = second(&mut g, r, inventory(1), 3);
    assert!(matches!(g.finish_second(t, read(8, 11), 1), Step::Next(_)));

    assert!(g.configuration_changed(s, 1));
    let mut contradictory = read(8, 11);
    contradictory.outputs[0].work.y += 1;
    contradictory.outputs[0].work.height -= 1;
    let t = g.begin_read(s, 4).unwrap();
    assert_eq!(g.finish_first(t, contradictory), Step::Rejected);
    assert!(g.mapping(s, 1).is_none());
    assert!(g.renew_demand(s, 2));
    let t = g.begin_read(s, 5).unwrap();
    assert_eq!(g.finish_first(t, read(8, 11)), Step::Rejected);
    assert!(g.geometry_invalidated(s, 9));
    let t = g.begin_read(s, 6).unwrap();
    assert_eq!(g.finish_first(t, withdrawn(9)), Step::Withdrawn);
    assert!(g.configuration_changed(s, 2));
    let t = g.begin_read(s, 7).unwrap();
    assert_eq!(g.finish_first(t, read(9, 11)), Step::Rejected);
    assert!(g.geometry_invalidated(s, 10));
    assert!(g.begin_read(s, 8).is_some());
}

#[test]
fn ambiguous_inventory_and_post_barrier_change_cannot_publish() {
    let mut g = GeometryGate::default();
    let s = scope(1, 41);
    assert!(g.bind(s));
    for (revision, invalid) in [
        (1, {
            let mut i = inventory(1);
            i.outputs[0].name = Some("DP-1".into());
            i
        }),
        (2, {
            let mut i = inventory(2);
            i.outputs[0].resource = i.outputs[1].resource;
            i
        }),
        (3, {
            let mut i = inventory(3);
            i.outputs.pop().unwrap();
            i
        }),
    ] {
        assert!(g.inventory_changed(s, revision));
        let r = first(&mut g, s, revision, read(8, 11));
        assert_eq!(g.finish_roundtrip(r, invalid, revision), Step::Rejected);
        assert!(g.mapping(s, revision).is_none());
    }
    assert!(g.inventory_changed(s, 4));
    let r = first(&mut g, s, 4, read(8, 11));
    let old = second(&mut g, r, inventory(4), 5);
    assert!(g.inventory_changed(s, 5)); // replacement/remove after barrier
    assert_eq!(g.finish_second(old, read(8, 11), 4), Step::Stale);
    let r = first(&mut g, s, 6, read(8, 11));
    let t = second(&mut g, r, inventory(5), 7);
    // Independently captured current revision changed; even without a
    // separate event callback the exact current read cannot publish.
    assert_eq!(g.finish_second(t, read(8, 11), 6), Step::Rejected);
    assert!(g.mapping(s, 6).is_none());
    assert!(g.begin_read(s, 8).is_some());
}

#[test]
fn prior_scope_and_recreated_gate_tickets_cannot_consume_current_attempt() {
    let mut g = GeometryGate::default();
    let s = scope(1, 41);
    assert!(g.bind(s));
    let old = g.begin_read(s, 1).unwrap();
    assert!(g.bind(scope(2, 42))); // verified replacement owner
    let replacement = scope(2, 42);
    let current = g.begin_read(replacement, 2).unwrap();
    assert_eq!(g.finish_first(old, read(99, 11)), Step::Stale);
    assert_eq!(
        g.read_failed(old, ReadFailure::TransientFailed, 2),
        FailureOutcome::Stale
    );
    assert!(!g.geometry_invalidated(s, 99));
    assert!(!g.revoke(s));
    let Step::Next(r) = g.finish_first(current, read(1, 11)) else {
        panic!("current owner can start its own revision sequence")
    };
    let t = second(&mut g, r, inventory(1), 3);
    assert!(matches!(g.finish_second(t, read(1, 11), 1), Step::Next(_)));

    let mut prior = GeometryGate::default();
    assert!(prior.bind(replacement));
    let prior_first = prior.begin_read(replacement, 1).unwrap();
    drop(prior);
    let mut recreated = GeometryGate::default();
    assert!(recreated.bind(replacement));
    let first = recreated.begin_read(replacement, 1).unwrap();
    assert_eq!(prior_first.cycle.serial, first.cycle.serial);
    assert_ne!(prior_first, first);
    assert_eq!(recreated.finish_first(prior_first, read(1, 11)), Step::Stale);
    assert_eq!(recreated.finish_first(current, read(1, 11)), Step::Stale);
    assert_eq!(recreated.finish_second(t, read(1, 11), 1), Step::Stale);
    assert!(matches!(recreated.finish_first(first, read(1, 11)), Step::Next(_)));
}

#[test]
fn bounded_transient_failure_retries_only_after_actual_later_turn() {
    let mut g = GeometryGate::default();
    let s = scope(1, 41);
    assert!(g.bind(s));
    let mut ticket = g.begin_read(s, 1).unwrap();
    // The first reply arrives much later than its read-start turn.
    assert_eq!(
        g.read_failed(ticket, ReadFailure::TransientFailed, 10),
        FailureOutcome::RetryLater
    );
    assert!(g.begin_read(s, 10).is_none());
    for turn in 11..=10 + u64::from(MAX_TRANSIENT_RETRIES) {
        let old = ticket;
        ticket = g.begin_read(s, turn).unwrap();
        assert_eq!(
            g.read_failed(old, ReadFailure::TransientFailed, turn),
            FailureOutcome::Stale
        );
        let outcome = g.read_failed(ticket, ReadFailure::TransientFailed, turn);
        assert_eq!(
            outcome,
            if turn == 10 + u64::from(MAX_TRANSIENT_RETRIES) {
                FailureOutcome::Wait
            } else {
                FailureOutcome::RetryLater
            }
        );
        assert!(g.begin_read(s, turn).is_none());
    }
    assert!(g.begin_read(s, 100).is_none());
    assert!(g.renew_demand(s, 1));
    let ticket = g.begin_read(s, 101).unwrap();
    assert_eq!(
        g.read_failed(ticket, ReadFailure::Other, 102),
        FailureOutcome::Wait
    );
    assert!(g.begin_read(s, 103).is_none());
    assert!(!g.renew_demand(s, 1));
    assert!(g.configuration_changed(s, 1));
    assert!(g.begin_read(s, 104).is_some());
}

#[test]
fn local_serial_exhaustion_never_reuses_or_activates() {
    let counter = AtomicU64::new(u64::MAX - 1);
    assert_eq!(allocate_gate(&counter), Some(u64::MAX - 1));
    assert!(allocate_gate(&counter).is_none());
    assert!(allocate_gate(&counter).is_none());
    let mut g = GeometryGate::default();
    let s = scope(1, 41);
    assert!(g.bind(s));
    g.serial = u64::MAX;
    assert!(g.begin_read(s, 1).is_none());
    assert!(g.mapping(s, 1).is_none());
    assert!(!g.bind(scope(2, 42)));
}

#[test]
fn same_owner_scope_change_keeps_producer_floor_and_malformed_current_raises_it() {
    let mut g = GeometryGate::default();
    let s = scope(1, 41);
    assert!(g.bind(s));
    assert!(g.geometry_invalidated(s, 8));
    let old = g.begin_read(s, 1).unwrap();
    let replacement = Scope {
        generation: 2,
        wayland_connection: 10,
        ..s
    };
    assert!(g.bind(replacement));
    let current = g.begin_read(replacement, 1).unwrap();
    assert_eq!(g.finish_first(old, read(99, 11)), Step::Stale);
    assert_eq!(g.finish_first(current, read(7, 11)), Step::Rejected);
    assert!(g.renew_demand(replacement, 1));
    let mut malformed = read(9, 11);
    malformed.outputs[0].bounds.width = 0;
    let current = g.begin_read(replacement, 2).unwrap();
    assert_eq!(g.finish_first(current, malformed), Step::Rejected);
    assert!(g.renew_demand(replacement, 2));
    let current = g.begin_read(replacement, 3).unwrap();
    assert_eq!(g.finish_first(current, read(9, 11)), Step::Rejected);
    assert!(g.geometry_invalidated(replacement, 10));
    let r = first(&mut g, replacement, 4, read(10, 11));
    let current = second(&mut g, r, inventory(1), 5);
    assert_eq!(
        g.finish_second(current, withdrawn(11), 1),
        Step::Withdrawn
    );
    assert!(g.mapping(replacement, 1).is_none());
    assert!(g.begin_read(replacement, 6).is_none());
}

#[test]
fn contradictory_same_local_inventory_revision_and_second_read_error_are_fenced() {
    let mut g = GeometryGate::default();
    let s = scope(1, 41);
    assert!(g.bind(s));
    let r = first(&mut g, s, 1, read(8, 11));
    let t = second(&mut g, r, inventory(1), 2);
    assert!(matches!(g.finish_second(t, read(8, 11), 1), Step::Next(_)));
    assert!(g.configuration_changed(s, 1));
    let r = first(&mut g, s, 3, read(8, 11));
    let mut contradictory = inventory(1);
    contradictory.outputs[1].resource = 191;
    assert_eq!(g.finish_roundtrip(r, contradictory, 4), Step::Rejected);
    assert!(g.mapping(s, 1).is_none());
    assert!(g.renew_demand(s, 1));
    let r = first(&mut g, s, 5, read(8, 11));
    assert_eq!(g.finish_roundtrip(r, inventory(1), 5), Step::Rejected);
    assert!(g.inventory_changed(s, 2));
    let r = first(&mut g, s, 5, read(8, 11));
    let t = second(&mut g, r, inventory(2), 6);
    assert_eq!(
        g.read_failed(t, ReadFailure::TransientFailed, 20),
        FailureOutcome::RetryLater
    );
    assert!(g.begin_read(s, 20).is_none());
    assert!(g.begin_read(s, 21).is_some());
}

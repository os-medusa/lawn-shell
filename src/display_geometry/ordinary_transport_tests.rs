// SPDX-License-Identifier: GPL-3.0-only
//! Synthetic wire/order tests; neither a live bus nor a Wayland renderer.
use super::*;
use crate::display_geometry::{
    mapping::{GeometryGate, Inventory, LocalOutput, Scope, Step},
    wire::{STATE_CHANGED, USABLE_GEOMETRY_INVALIDATED},
};
use futures_lite::future::{block_on, pending, ready};
use zbus::names::UniqueName;

const OWNER: &str = ":1.42";
const CALLER: &str = ":1.17";

fn owner() -> OwnedUniqueName {
    UniqueName::try_from(OWNER).unwrap().into()
}
fn call() -> Message {
    Message::method_call(PATH, GET_USABLE_GEOMETRY)
        .unwrap()
        .interface(INTERFACE)
        .unwrap()
        .destination(OWNER)
        .unwrap()
        .sender(CALLER)
        .unwrap()
        .build(&())
        .unwrap()
}
fn read_message(from: &str) -> Message {
    Message::method_return(&call().header())
        .unwrap()
        .sender(from.to_owned())
        .unwrap()
        .build(&(
            "fixture-instance",
            "seat0",
            7u64,
            4u64,
            5u64,
            true,
            vec![(
                20u64,
                (
                    "logical-1",
                    "DP-1",
                    vec!["physical-1"],
                    -100i32,
                    0i32,
                    100i32,
                    100i32,
                    -100i32,
                    10i32,
                    100i32,
                    90i32,
                    150u32,
                    0u32,
                    true,
                ),
            )],
        ))
        .unwrap()
}
fn signal<B: serde::Serialize + zbus::zvariant::DynamicType>(
    from: &str,
    member: &str,
    body: &B,
) -> Message {
    Message::signal(PATH, INTERFACE, member.to_owned())
        .unwrap()
        .sender(from.to_owned())
        .unwrap()
        .build(body)
        .unwrap()
}

#[test]
fn exact_correlated_reply_enters_existing_two_read_model() {
    let owner = owner();
    let caller = UniqueName::try_from(CALLER).unwrap();
    let first = wire::decode_correlated_reply(&read_message(OWNER), &owner, &caller).unwrap();
    let second = wire::decode_correlated_reply(&read_message(OWNER), &owner, &caller).unwrap();
    let scope = Scope {
        generation: 1,
        session: 1,
        dbus_owner: 1,
        wayland_connection: 1,
    };
    let mut gate = GeometryGate::default();
    assert!(gate.bind(scope));
    let ticket = gate.begin_read(scope, 1).unwrap();
    let Step::Next(barrier_ticket) = gate.finish_first(ticket, first) else {
        panic!("fixture G1 must produce barrier ticket");
    };
    let inventory = Inventory {
        revision: 1,
        complete: true,
        outputs: vec![LocalOutput {
            resource: 3,
            name: Some("DP-1".into()),
            done: true,
        }],
    };
    let Step::Next(ticket) = gate.finish_roundtrip(barrier_ticket, inventory, 2) else {
        panic!("fixture barrier must produce G2 ticket");
    };
    let Step::Next(pin) = gate.finish_second(ticket, second, 1) else {
        panic!("stable fixture G2 must map");
    };
    assert_eq!(gate.mapping(scope, 1).unwrap().pin(), pin);
    assert!(gate.geometry_invalidated(scope, 8));
    assert!(gate.mapping(scope, 1).is_none());
}

#[test]
fn wrong_reply_owner_or_caller_is_not_a_read() {
    let caller = UniqueName::try_from(CALLER).unwrap();
    assert_eq!(
        wire::decode_correlated_reply(&read_message(":1.43"), &owner(), &caller),
        Err(DecodeError::UnexpectedHeader),
    );
    let wrong = UniqueName::try_from(":1.18").unwrap();
    assert_eq!(
        wire::decode_correlated_reply(&read_message(OWNER), &owner(), &wrong),
        Err(DecodeError::UnexpectedHeader),
    );
}

#[test]
fn only_exact_source_failed_gets_gate_transient_classification() {
    let message = Message::error(&call().header(), "org.freedesktop.DBus.Error.Failed")
        .unwrap()
        .sender(OWNER)
        .unwrap()
        .build(&("temporary failure",))
        .unwrap();
    let caller = UniqueName::try_from(CALLER).unwrap();
    let error = wire::decode_correlated_reply(&message, &owner(), &caller).unwrap_err();
    assert_eq!(
        ReadError::Decode(error).gate_failure(),
        ReadFailure::TransientFailed
    );
    assert_eq!(
        ReadError::Decode(DecodeError::MalformedBody).gate_failure(),
        ReadFailure::Other
    );
    assert_eq!(ReadError::Transport.gate_failure(), ReadFailure::Other);
}

#[test]
fn exact_source_signals_are_hints_not_reads() {
    let owner = owner();
    for (msg, expected) in [
        (
            signal(OWNER, USABLE_GEOMETRY_INVALIDATED, &(8u64,)),
            Some(Change::Geometry(Invalidation::GeometryRevision(8))),
        ),
        (
            signal(OWNER, STATE_CHANGED, &(5u64, 6u64)),
            Some(Change::Geometry(Invalidation::StateChanged {
                topology: 5,
                applied: 6,
            })),
        ),
        (
            signal(OWNER, USABLE_GEOMETRY_INVALIDATED, &(0u64,)),
            Some(Change::MalformedGeometry),
        ),
        (
            signal(OWNER, USABLE_GEOMETRY_INVALIDATED, &(5u32,)),
            Some(Change::MalformedGeometry),
        ),
        (
            signal(OWNER, lifecycle::INVALIDATED, &(8u64,)),
            Some(Change::Retired),
        ),
        (
            signal(OWNER, lifecycle::INVALIDATED, &(8u32,)),
            Some(Change::Retired),
        ),
        (signal(":1.43", USABLE_GEOMETRY_INVALIDATED, &(9u64,)), None),
        (signal(":1.43", lifecycle::INVALIDATED, &(9u64,)), None),
        (signal(OWNER, "Unrelated", &(9u64,)), None),
    ] {
        assert_eq!(geometry_change(&msg, &owner), expected);
    }
}

#[test]
fn invalidation_wins_over_simultaneous_completion() {
    let result = block_on(race(ready(Change::Retired), ready(7)));
    assert!(matches!(result, Observation::Invalidated(Change::Retired)));
    let result = block_on(race(ready(Change::MalformedGeometry), pending::<u64>()));
    assert!(matches!(
        result,
        Observation::Invalidated(Change::MalformedGeometry)
    ));
    let result = block_on(race(pending::<Change>(), ready(7)));
    assert!(matches!(result, Observation::Complete(7)));
}

#[test]
fn canceled_barrier_with_old_hint_cannot_leave_pending_ticket_live() {
    let scope = Scope {
        generation: 1,
        session: 1,
        dbus_owner: 1,
        wayland_connection: 1,
    };
    let mut gate = GeometryGate::default();
    assert!(gate.bind(scope));
    let first = wire::decode_correlated_reply(
        &read_message(OWNER),
        &owner(),
        &UniqueName::try_from(CALLER).unwrap(),
    )
    .unwrap();
    let ticket = gate.begin_read(scope, 1).unwrap();
    let Step::Next(barrier) = gate.finish_first(ticket, first) else {
        panic!("fixture must issue barrier");
    };
    // Old geometry revision: no new data from the source, but the
    // transport interrupted the wait. That barrier must remain retired.
    assert!(
        Change::Geometry(Invalidation::GeometryRevision(7))
            .apply_to_gate(&mut gate, scope, 0, true)
    );
    let inventory = Inventory {
        revision: 1,
        complete: true,
        outputs: vec![LocalOutput {
            resource: 3,
            name: Some("DP-1".into()),
            done: true,
        }],
    };
    assert_eq!(gate.finish_roundtrip(barrier, inventory, 2), Step::Stale);
    assert!(gate.begin_read(scope, 2).is_none());
    assert!(
        Change::Geometry(Invalidation::GeometryRevision(8))
            .apply_to_gate(&mut gate, scope, 0, false)
    );
    assert!(gate.begin_read(scope, 2).is_some());
    assert!(Change::Retired.apply_to_gate(&mut gate, scope, 0, true));
    assert!(gate.begin_read(scope, 3).is_none());
    assert!(!gate.bind(scope));
}

#[test]
fn newer_hints_and_interrupted_candidates_remain_a_floor_not_a_geometry_receipt() {
    use super::{Change, RevisionFloor};
    use crate::display_geometry::wire::Invalidation;
    let mut floor = RevisionFloor::default();
    assert!(floor.admit(8));
    floor.hint(Change::Geometry(Invalidation::GeometryRevision(11)));
    floor.hint(Change::Geometry(Invalidation::GeometryRevision(9)));
    assert!(!floor.admit(10));
    assert_eq!(floor.0, 11);
    floor.hint(Change::Geometry(Invalidation::StateChanged {
        topology: 90,
        applied: 80,
    }));
    assert_eq!(floor.0, 11);
    assert!(floor.admit(12)); // publication accepted, following barrier interrupted
    assert!(!floor.admit(11));
    assert!(floor.admit(12));
}

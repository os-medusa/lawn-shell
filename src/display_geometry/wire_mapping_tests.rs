// SPDX-License-Identifier: GPL-3.0-only

//! Composed, process-local protocol fixtures. The synthetic association in
//! each test stands in for a separately authenticated host binding; these
//! helpers are NOT production dispatch, authentication, a D-Bus/Wayland
//! connection, actual roundtrip, scheduler or role/input authority.
use super::{
    mapping::{
        FailureOutcome, GeometryGate, Inventory, LocalOutput, MappingPin, ReadFailure, ReadTicket,
        RoundtripTicket, Scope, Step,
    },
    wire::{
        DecodeError, GET_USABLE_GEOMETRY, INTERFACE, Invalidation, PATH, STATE_CHANGED,
        USABLE_GEOMETRY_INVALIDATED, decode_invalidation, decode_reply,
    },
};
use zbus::{Message, names::UniqueName};

const CLIENT: &str = ":1.61";
const FAILED: &str = "org.freedesktop.DBus.Error.Failed";

struct FixtureBinding {
    scope: Scope,
    owner: UniqueName<'static>,
}

fn binding(generation: u64, owner_id: u64, owner: &'static str) -> FixtureBinding {
    FixtureBinding {
        scope: Scope {
            generation,
            session: 1,
            dbus_owner: owner_id,
            wayland_connection: 2,
        },
        owner: UniqueName::try_from(owner).unwrap(),
    }
}

fn call(binding: &FixtureBinding) -> Message {
    Message::method_call(PATH, GET_USABLE_GEOMETRY)
        .unwrap()
        .destination(binding.owner.as_str().to_owned())
        .unwrap()
        .interface(INTERFACE)
        .unwrap()
        .sender(CLIENT)
        .unwrap()
        .build(&())
        .unwrap()
}

// Encode the documented nested wire fields in order, not a hand-built
// GeometryRead. Only the actual wire decoder may produce the model value.
type Row = (
    String,
    String,
    Vec<String>,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    i32,
    u32,
    u32,
    bool,
);
type Body = (String, String, u64, u64, u64, bool, Vec<(u64, Row)>);

fn fixture(revision: u64, applied: u64) -> Body {
    (
        "fixture-instance".into(),
        "seat0".into(),
        revision,
        3,
        applied,
        true,
        vec![(
            20,
            (
                "logical-1".into(),
                "DP-1".into(),
                vec!["physical-1".into()],
                -100,
                0,
                100,
                100,
                -100,
                10,
                100,
                90,
                150,
                0,
                true,
            ),
        )],
    )
}

fn reply(call: &Message, binding: &FixtureBinding, revision: u64, applied: u64) -> Message {
    Message::method_return(&call.header())
        .unwrap()
        .sender(binding.owner.as_str().to_owned())
        .unwrap()
        .build(&fixture(revision, applied))
        .unwrap()
}

fn error(call: &Message, owner: &str, name: &str) -> Message {
    Message::error(&call.header(), name.to_owned())
        .unwrap()
        .sender(owner.to_owned())
        .unwrap()
        .build(&("fixture error",))
        .unwrap()
}

fn malformed_reply(call: &Message, binding: &FixtureBinding) -> Message {
    Message::method_return(&call.header())
        .unwrap()
        .sender(binding.owner.as_str().to_owned())
        .unwrap()
        .build(&(5i32,))
        .unwrap()
}

fn signal<B: serde::Serialize + zbus::zvariant::DynamicType>(
    owner: &str,
    path: &str,
    interface: &str,
    member: &str,
    body: &B,
) -> Message {
    Message::signal(path.to_owned(), interface.to_owned(), member.to_owned())
        .unwrap()
        .sender(owner.to_owned())
        .unwrap()
        .build(body)
        .unwrap()
}

fn inventory(resource: u64, revision: u64) -> Inventory {
    Inventory {
        revision,
        complete: true,
        outputs: vec![LocalOutput {
            resource,
            name: Some("DP-1".into()),
            done: true,
        }],
    }
}

#[derive(Debug, Eq, PartialEq)]
enum Delivered<T> {
    Ignored,
    Step(Step<T>),
    Failure(FailureOutcome),
}

fn fail(
    gate: &mut GeometryGate,
    ticket: ReadTicket,
    error: DecodeError,
    turn: u64,
) -> Option<FailureOutcome> {
    // UnexpectedHeader alone does not qualify a correlated current failure:
    // it may be a wrong source/serial OR a malformed current header. Discard
    // such messages and retain the independent exact call deadline/transport
    // error path. A genuine failure delivered on that path may complete the
    // ticket, but cannot be fabricated from rejected metadata.
    let failure = match error {
        DecodeError::UnexpectedHeader => return None,
        DecodeError::TransientReadFailure => ReadFailure::TransientFailed,
        _ => ReadFailure::Other,
    };
    Some(gate.read_failed(ticket, failure, turn))
}

// The fixture owns the original Message-to-ticket pairing for each phase.
// Header decoding checks that original Message against the response, NOT
// that the caller actually sent it for this mapping attempt.
fn first_reply(
    gate: &mut GeometryGate,
    binding: &FixtureBinding,
    ticket: ReadTicket,
    original: &Message,
    response: &Message,
    turn: u64,
) -> Delivered<RoundtripTicket> {
    if ticket.scope() != binding.scope {
        return Delivered::Ignored;
    }
    match decode_reply(original, response, &binding.owner) {
        Ok(read) => Delivered::Step(gate.finish_first(ticket, read)),
        Err(error) => {
            fail(gate, ticket, error, turn).map_or(Delivered::Ignored, Delivered::Failure)
        }
    }
}

fn second_reply(
    gate: &mut GeometryGate,
    binding: &FixtureBinding,
    ticket: ReadTicket,
    original: &Message,
    response: &Message,
    turn: u64,
    current_inventory: u64,
) -> Delivered<MappingPin> {
    if ticket.scope() != binding.scope {
        return Delivered::Ignored;
    }
    match decode_reply(original, response, &binding.owner) {
        Ok(read) => Delivered::Step(gate.finish_second(ticket, read, current_inventory)),
        Err(error) => {
            fail(gate, ticket, error, turn).map_or(Delivered::Ignored, Delivered::Failure)
        }
    }
}

fn observe_signal(
    gate: &mut GeometryGate,
    binding: &FixtureBinding,
    message: &Message,
    event: u64,
) -> bool {
    match decode_invalidation(message, &binding.owner) {
        Ok(None) => false,
        Ok(Some(Invalidation::GeometryRevision(revision))) => {
            gate.geometry_invalidated(binding.scope, revision)
        }
        Ok(Some(Invalidation::StateChanged { .. })) => {
            // Source StateChanged payload is correlation only. The independent
            // host event ordering, not its payload, determines invalidation.
            gate.configuration_changed(binding.scope, event)
        }
        // Only a recognized exact-source malformed signal reaches Err.
        Err(_) => gate.malformed_current_hint(binding.scope),
    }
}

fn publish(
    gate: &mut GeometryGate,
    binding: &FixtureBinding,
    turn: u64,
    geometry_revision: u64,
    resource: u64,
    inventory_revision: u64,
) -> MappingPin {
    let ticket = gate.begin_read(binding.scope, turn).unwrap();
    let g1 = call(binding);
    let Delivered::Step(Step::Next(roundtrip)) = first_reply(
        gate,
        binding,
        ticket,
        &g1,
        &reply(&g1, binding, geometry_revision, 11),
        turn,
    ) else {
        panic!("expected qualified first read");
    };
    assert!(gate.mapping(binding.scope, inventory_revision).is_none());
    let Step::Next(g2_ticket) =
        gate.finish_roundtrip(roundtrip, inventory(resource, inventory_revision), turn + 1)
    else {
        panic!("expected synthetic post-G1 complete inventory");
    };
    let g2 = call(binding);
    let Delivered::Step(Step::Next(pin)) = second_reply(
        gate,
        binding,
        g2_ticket,
        &g2,
        &reply(&g2, binding, geometry_revision, 11),
        turn + 1,
        inventory_revision,
    ) else {
        panic!("expected exact second read");
    };
    assert_eq!(
        gate.mapping(binding.scope, inventory_revision)
            .unwrap()
            .outputs()
            .next()
            .unwrap()
            .1,
        resource,
    );
    pin
}

#[test]
fn exact_source_malformed_hint_withdraws_live_mapping_but_wrong_sources_are_inert() {
    let mut gate = GeometryGate::default();
    let b = binding(1, 41, ":1.70");
    assert!(gate.bind(b.scope));
    let initial = publish(&mut gate, &b, 1, 8, 90, 1);

    for unrelated in [
        signal(
            ":1.99",
            PATH,
            INTERFACE,
            USABLE_GEOMETRY_INVALIDATED,
            &(5i32,),
        ),
        signal(
            ":1.70",
            "/wrong/path",
            INTERFACE,
            USABLE_GEOMETRY_INVALIDATED,
            &(5i32,),
        ),
        signal(
            ":1.70",
            PATH,
            "org.example.Other",
            USABLE_GEOMETRY_INVALIDATED,
            &(5i32,),
        ),
    ] {
        assert!(!observe_signal(&mut gate, &b, &unrelated, 1));
        assert_eq!(gate.mapping(b.scope, 1).unwrap().pin(), initial);
    }

    // StateChanged uses the independent event ordering only. Large unrelated
    // correlation values do not become a fabricated geometry revision floor.
    let state = signal(":1.70", PATH, INTERFACE, STATE_CHANGED, &(99u64, 99u64));
    assert!(observe_signal(&mut gate, &b, &state, 1));
    assert!(gate.mapping(b.scope, 1).is_none());
    let current = publish(&mut gate, &b, 3, 8, 90, 1);
    assert_ne!(current, initial);

    let malformed = signal(
        ":1.70",
        PATH,
        INTERFACE,
        USABLE_GEOMETRY_INVALIDATED,
        &(5i32,),
    );
    assert!(observe_signal(&mut gate, &b, &malformed, 2));
    assert!(gate.mapping(b.scope, 1).is_none());
    assert!(gate.begin_read(b.scope, 5).is_none());
    assert!(gate.renew_demand(b.scope, 1));
    let fresh = publish(&mut gate, &b, 5, 8, 90, 1);
    assert_ne!(fresh, current);

    let replacement = binding(2, 42, ":1.80");
    assert!(gate.bind(replacement.scope));
    let successor = publish(&mut gate, &replacement, 1, 1, 91, 1);
    // Old owner signal is recognized only under the old association; the
    // gate must decline that exact old scope even with a matching sender.
    assert!(!observe_signal(&mut gate, &b, &malformed, 3));
    assert_eq!(gate.mapping(replacement.scope, 1).unwrap().pin(), successor);
}

#[test]
fn exact_failed_uses_later_turn_retry_and_wrong_header_does_not_consume_call() {
    let mut gate = GeometryGate::default();
    let b = binding(1, 41, ":1.70");
    assert!(gate.bind(b.scope));
    let ticket = gate.begin_read(b.scope, 1).unwrap();
    let original = call(&b);
    let different = call(&b);
    for unrelated in [
        error(&original, ":1.99", FAILED),
        error(&different, ":1.70", FAILED),
    ] {
        assert_eq!(
            first_reply(&mut gate, &b, ticket, &original, &unrelated, 10),
            Delivered::Ignored,
        );
    }
    assert!(gate.begin_read(b.scope, 10).is_none()); // same pending call
    assert_eq!(
        first_reply(
            &mut gate,
            &b,
            ticket,
            &original,
            &error(&original, ":1.70", FAILED),
            10,
        ),
        Delivered::Failure(FailureOutcome::RetryLater),
    );
    assert!(gate.begin_read(b.scope, 10).is_none());

    let retry = gate.begin_read(b.scope, 11).unwrap();
    let retry_call = call(&b);
    // Late wire success / failure on retired ticket cannot consume the retry.
    assert_eq!(
        first_reply(
            &mut gate,
            &b,
            ticket,
            &original,
            &reply(&original, &b, 8, 11),
            11,
        ),
        Delivered::Step(Step::Stale),
    );
    assert_eq!(
        first_reply(
            &mut gate,
            &b,
            ticket,
            &original,
            &error(&original, ":1.70", FAILED),
            11,
        ),
        Delivered::Failure(FailureOutcome::Stale),
    );
    assert_eq!(
        first_reply(
            &mut gate,
            &b,
            retry,
            &retry_call,
            &error(&retry_call, ":1.70", FAILED),
            12,
        ),
        Delivered::Failure(FailureOutcome::RetryLater),
    );
    assert!(gate.begin_read(b.scope, 12).is_none());
    let last = gate.begin_read(b.scope, 13).unwrap();
    let last_call = call(&b);
    assert_eq!(
        first_reply(
            &mut gate,
            &b,
            last,
            &last_call,
            &error(&last_call, ":1.70", FAILED),
            14,
        ),
        Delivered::Failure(FailureOutcome::Wait),
    );
    assert!(gate.begin_read(b.scope, 15).is_none());
}

#[test]
fn other_current_reply_failures_wait_and_stale_owner_callbacks_are_inert() {
    let mut gate = GeometryGate::default();
    let b = binding(1, 41, ":1.70");
    assert!(gate.bind(b.scope));
    let ticket = gate.begin_read(b.scope, 1).unwrap();
    let original = call(&b);
    assert_eq!(
        first_reply(
            &mut gate,
            &b,
            ticket,
            &original,
            &error(
                &original,
                ":1.70",
                "org.freedesktop.DBus.Error.AccessDenied"
            ),
            2,
        ),
        Delivered::Failure(FailureOutcome::Wait),
    );
    assert!(gate.begin_read(b.scope, 3).is_none());
    assert!(gate.renew_demand(b.scope, 1));
    let ticket = gate.begin_read(b.scope, 3).unwrap();
    let original = call(&b);
    assert_eq!(
        first_reply(
            &mut gate,
            &b,
            ticket,
            &original,
            &malformed_reply(&original, &b),
            4,
        ),
        Delivered::Failure(FailureOutcome::Wait),
    );
    assert!(gate.begin_read(b.scope, 5).is_none());
    assert!(gate.renew_demand(b.scope, 2));
    let old_first = gate.begin_read(b.scope, 5).unwrap();
    let old_g1 = call(&b);
    let Delivered::Step(Step::Next(roundtrip)) = first_reply(
        &mut gate,
        &b,
        old_first,
        &old_g1,
        &reply(&old_g1, &b, 8, 11),
        5,
    ) else {
        panic!("expected initial read");
    };
    let Step::Next(old_second) = gate.finish_roundtrip(roundtrip, inventory(90, 1), 6) else {
        panic!("expected second read");
    };
    let old_g2 = call(&b);

    let current = binding(2, 42, ":1.80");
    assert!(gate.bind(current.scope));
    let pin = publish(&mut gate, &current, 1, 1, 91, 1);
    assert_eq!(
        second_reply(
            &mut gate,
            &b,
            old_second,
            &old_g2,
            &reply(&old_g2, &b, 8, 11),
            7,
            1,
        ),
        Delivered::Step(Step::Stale),
    );
    assert_eq!(
        second_reply(
            &mut gate,
            &b,
            old_second,
            &old_g2,
            &error(&old_g2, ":1.70", FAILED),
            7,
            1,
        ),
        Delivered::Failure(FailureOutcome::Stale),
    );
    assert_eq!(gate.mapping(current.scope, 1).unwrap().pin(), pin);
}

#[test]
fn malformed_current_hint_cannot_turn_successful_withdrawal_into_retry() {
    let mut gate = GeometryGate::default();
    let b = binding(1, 41, ":1.70");
    assert!(gate.bind(b.scope));
    let ticket = gate.begin_read(b.scope, 1).unwrap();
    let original = call(&b);
    let unavailable: Body = ("".into(), "".into(), 8, 0, 0, false, vec![]);
    let response = Message::method_return(&original.header())
        .unwrap()
        .sender(":1.70")
        .unwrap()
        .build(&unavailable)
        .unwrap();
    assert_eq!(
        first_reply(&mut gate, &b, ticket, &original, &response, 2),
        Delivered::Step(Step::Withdrawn),
    );
    let malformed = signal(":1.70", PATH, INTERFACE, STATE_CHANGED, &(5i32,));
    assert!(observe_signal(&mut gate, &b, &malformed, 1));
    assert!(!gate.renew_demand(b.scope, 1));
    assert!(gate.begin_read(b.scope, 10).is_none());
    let invalidated = signal(
        ":1.70",
        PATH,
        INTERFACE,
        USABLE_GEOMETRY_INVALIDATED,
        &(9u64,),
    );
    assert!(observe_signal(&mut gate, &b, &invalidated, 2));
    assert!(gate.begin_read(b.scope, 10).is_some());
}

#[test]
fn second_read_transient_failure_requires_fresh_first_and_barrier() {
    let mut gate = GeometryGate::default();
    let b = binding(1, 41, ":1.70");
    assert!(gate.bind(b.scope));
    let first = gate.begin_read(b.scope, 1).unwrap();
    let g1 = call(&b);
    let Delivered::Step(Step::Next(roundtrip)) =
        first_reply(&mut gate, &b, first, &g1, &reply(&g1, &b, 8, 11), 1)
    else {
        panic!("expected first read");
    };
    let Step::Next(second) = gate.finish_roundtrip(roundtrip, inventory(90, 1), 2) else {
        panic!("expected second read");
    };
    let g2 = call(&b);
    assert_eq!(
        second_reply(
            &mut gate,
            &b,
            second,
            &g2,
            &error(&g2, ":1.70", FAILED),
            10,
            1,
        ),
        Delivered::Failure(FailureOutcome::RetryLater),
    );
    assert!(gate.begin_read(b.scope, 10).is_none());
    assert!(gate.mapping(b.scope, 1).is_none());
    let pin = publish(&mut gate, &b, 11, 8, 90, 1);
    assert_eq!(
        second_reply(&mut gate, &b, second, &g2, &reply(&g2, &b, 8, 11), 13, 1,),
        Delivered::Step(Step::Stale),
    );
    assert_eq!(gate.mapping(b.scope, 1).unwrap().pin(), pin);
}

#[test]
fn malformed_destination_with_current_sender_and_serial_waits_exact_transport_deadline() {
    let mut gate = GeometryGate::default();
    let b = binding(1, 41, ":1.70");
    assert!(gate.bind(b.scope));
    let ticket = gate.begin_read(b.scope, 1).unwrap();
    let original = call(&b);
    // The message has the expected sender, reply serial and error name but
    // the wrong recipient. Safe builder metadata override constructs the
    // rejected header without raw byte edits or a live bus.
    let wrong_destination = Message::error(&original.header(), FAILED)
        .unwrap()
        .sender(":1.70")
        .unwrap()
        .destination(":1.99")
        .unwrap()
        .build(&("fixture error",))
        .unwrap();
    assert_eq!(
        wrong_destination.header().reply_serial(),
        Some(original.header().primary().serial_num()),
    );
    assert_eq!(
        wrong_destination.header().sender().unwrap().as_str(),
        ":1.70"
    );
    assert_eq!(
        first_reply(&mut gate, &b, ticket, &original, &wrong_destination, 2),
        Delivered::Ignored,
    );
    assert!(gate.begin_read(b.scope, 3).is_none()); // retains exact pending ticket

    // Model the independently correlated actual transport deadline notice,
    // not a failure inferred from the rejected message. The exact original
    // attempt then ends without the transient Failed retry permission.
    assert_eq!(
        gate.read_failed(ticket, ReadFailure::Other, 10),
        FailureOutcome::Wait,
    );
    assert!(gate.begin_read(b.scope, 11).is_none());
    assert_eq!(
        first_reply(
            &mut gate,
            &b,
            ticket,
            &original,
            &error(&original, ":1.70", FAILED),
            11,
        ),
        Delivered::Failure(FailureOutcome::Stale),
    );
}

// SPDX-License-Identifier: GPL-3.0-only
use super::*;

const OWNER: &str = ":1.70";
const CLIENT: &str = ":1.71";

fn owner() -> UniqueName<'static> {
    UniqueName::try_from(OWNER).unwrap()
}

fn call(destination: &str, member: &str) -> Message {
    Message::method_call(PATH, member.to_owned())
        .unwrap()
        .destination(destination.to_owned())
        .unwrap()
        .interface(INTERFACE)
        .unwrap()
        .sender(CLIENT)
        .unwrap()
        .build(&())
        .unwrap()
}

fn reply<B: serde::Serialize + zbus::zvariant::DynamicType>(
    call: &Message,
    sender: &str,
    body: &B,
) -> Message {
    Message::method_return(&call.header())
        .unwrap()
        .sender(sender.to_owned())
        .unwrap()
        .build(body)
        .unwrap()
}

fn fixture() -> UsableGeometry {
    (
        "compositor-fixture".into(),
        "seat0".into(),
        9,
        12,
        31,
        true,
        vec![
            (
                300,
                (
                    "logical-1".into(),
                    "DP-1".into(),
                    vec!["physical-A".into()],
                    -1536,
                    0,
                    1536,
                    864,
                    -1536,
                    24,
                    1536,
                    840,
                    150,
                    0,
                    true,
                ),
            ),
            (
                301,
                (
                    "logical-2".into(),
                    "HDMI-A-1".into(),
                    vec!["physical-C".into(), "physical-B".into()],
                    0,
                    -360,
                    1080,
                    1920,
                    0,
                    -336,
                    1080,
                    1896,
                    240,
                    1,
                    false,
                ),
            ),
        ],
    )
}

#[test]
fn actual_nested_wire_preserves_all_rows_and_source_order() {
    let call = call(OWNER, GET_USABLE_GEOMETRY);
    let msg = reply(&call, OWNER, &fixture());
    assert_eq!(
        msg.body().signature().to_string_no_parens(),
        GEOMETRY_SIGNATURE
    );
    assert_eq!(
        msg.header().reply_serial(),
        Some(call.header().primary().serial_num())
    );
    let read = decode_reply(&call, &msg, &owner()).unwrap();
    assert_eq!(
        read,
        GeometryRead {
            instance: "compositor-fixture".into(),
            seat: "seat0".into(),
            revision: 9,
            topology: 12,
            applied: 31,
            available: true,
            outputs: vec![
                OutputRow {
                    incarnation: 300,
                    logical_id: "logical-1".into(),
                    wayland_name: "DP-1".into(),
                    destinations: vec!["physical-A".into()],
                    bounds: Rect {
                        x: -1536,
                        y: 0,
                        width: 1536,
                        height: 864,
                    },
                    work: Rect {
                        x: -1536,
                        y: 24,
                        width: 1536,
                        height: 840,
                    },
                    scale120: 150,
                    rotation: 0,
                    primary: true,
                },
                OutputRow {
                    incarnation: 301,
                    logical_id: "logical-2".into(),
                    wayland_name: "HDMI-A-1".into(),
                    destinations: vec!["physical-C".into(), "physical-B".into()],
                    bounds: Rect {
                        x: 0,
                        y: -360,
                        width: 1080,
                        height: 1920,
                    },
                    work: Rect {
                        x: 0,
                        y: -336,
                        width: 1080,
                        height: 1896,
                    },
                    scale120: 240,
                    rotation: 1,
                    primary: false,
                },
            ],
        },
    );
    // HDR-only applied revision can advance while geometry revision is equal.
    let mut newer = fixture();
    newer.4 += 1;
    let decoded = decode_reply(&call, &reply(&call, OWNER, &newer), &owner()).unwrap();
    assert_eq!(decoded.revision, read.revision);
    assert_eq!(decoded.applied, 32);
    assert_eq!(decoded.outputs, read.outputs);
}

#[test]
fn available_empty_and_withdrawn_are_distinct_and_strict() {
    let call = call(OWNER, GET_USABLE_GEOMETRY);
    let unavailable: UsableGeometry = ("".into(), "".into(), 10, 0, 0, false, vec![]);
    let withdrawn = decode_reply(&call, &reply(&call, OWNER, &unavailable), &owner()).unwrap();
    let mut empty = fixture();
    empty.6.clear();
    let available = decode_reply(&call, &reply(&call, OWNER, &empty), &owner()).unwrap();
    assert!(!withdrawn.available);
    assert!(withdrawn.outputs.is_empty());
    assert!(available.available);
    assert!(available.outputs.is_empty());
    assert_ne!(withdrawn, available);

    let mut stale = fixture();
    stale.5 = false;
    assert_eq!(
        decode_reply(&call, &reply(&call, OWNER, &stale), &owner()),
        Err(DecodeError::InvalidObservation),
    );
    let mut invalid = fixture();
    invalid.6[0].1.11 = 119;
    assert_eq!(
        decode_reply(&call, &reply(&call, OWNER, &invalid), &owner()),
        Err(DecodeError::InvalidObservation),
    );
}

#[test]
fn wrong_call_owner_serial_and_reply_headers_never_decode() {
    let actual = call(OWNER, GET_USABLE_GEOMETRY);
    let other_call = call(OWNER, GET_USABLE_GEOMETRY);
    assert_ne!(
        actual.header().primary().serial_num(),
        other_call.header().primary().serial_num(),
    );
    for msg in [
        reply(&actual, ":1.99", &fixture()),
        reply(&other_call, OWNER, &fixture()),
        Message::method_return(&actual.header())
            .unwrap()
            .build(&fixture())
            .unwrap(),
    ] {
        assert_eq!(
            decode_reply(&actual, &msg, &owner()),
            Err(DecodeError::UnexpectedHeader),
        );
    }
    for wrong_call in [
        call(SERVICE, GET_USABLE_GEOMETRY),
        call(OWNER, "GetState"),
        Message::method_call("/wrong/path", GET_USABLE_GEOMETRY)
            .unwrap()
            .destination(OWNER)
            .unwrap()
            .interface(INTERFACE)
            .unwrap()
            .sender(CLIENT)
            .unwrap()
            .build(&())
            .unwrap(),
        Message::method_call(PATH, GET_USABLE_GEOMETRY)
            .unwrap()
            .destination(OWNER)
            .unwrap()
            .interface(INTERFACE)
            .unwrap()
            .sender(CLIENT)
            .unwrap()
            .build(&(123u64,))
            .unwrap(),
    ] {
        let valid_reply = reply(&wrong_call, OWNER, &fixture());
        assert_eq!(
            decode_reply(&wrong_call, &valid_reply, &owner()),
            Err(DecodeError::UnexpectedHeader),
        );
    }
}

#[test]
fn malformed_type_and_bounded_body_before_tuple_decode() {
    let call = call(OWNER, GET_USABLE_GEOMETRY);
    let malformed = reply(&call, OWNER, &(9u64,));
    assert_eq!(
        decode_reply(&call, &malformed, &owner()),
        Err(DecodeError::MalformedBody),
    );
    let mut huge = fixture();
    huge.0 = "x".repeat(MAX_REPLY_BYTES + 1);
    let oversized = reply(&call, OWNER, &huge);
    assert!(oversized.body().len() > MAX_REPLY_BYTES);
    assert_eq!(
        decode_reply(&call, &oversized, &owner()),
        Err(DecodeError::BodyLimit),
    );
}

fn remote_error(call: &Message, sender: &str, name: &str) -> Message {
    Message::error(&call.header(), name.to_owned())
        .unwrap()
        .sender(sender.to_owned())
        .unwrap()
        .build(&("fixture",))
        .unwrap()
}

#[test]
fn only_exact_correlated_owner_failed_error_is_transient() {
    let actual = call(OWNER, GET_USABLE_GEOMETRY);
    let other = call(OWNER, GET_USABLE_GEOMETRY);
    let failed = "org.freedesktop.DBus.Error.Failed";
    assert_eq!(
        decode_reply(&actual, &remote_error(&actual, OWNER, failed), &owner()),
        Err(DecodeError::TransientReadFailure),
    );
    assert_eq!(
        decode_reply(
            &actual,
            &remote_error(&actual, OWNER, "org.freedesktop.DBus.Error.AccessDenied"),
            &owner(),
        ),
        Err(DecodeError::RemoteError),
    );
    for error in [
        remote_error(&actual, ":1.99", failed),
        remote_error(&other, OWNER, failed),
    ] {
        assert_eq!(
            decode_reply(&actual, &error, &owner()),
            Err(DecodeError::UnexpectedHeader),
        );
    }
    let malformed = Message::error(&actual.header(), failed)
        .unwrap()
        .sender(OWNER)
        .unwrap()
        .build(&(5u32,))
        .unwrap();
    assert_eq!(
        decode_reply(&actual, &malformed, &owner()),
        Err(DecodeError::MalformedBody),
    );
}

fn signal<B: serde::Serialize + zbus::zvariant::DynamicType>(
    sender: &str,
    path: &str,
    interface: &str,
    member: &str,
    body: &B,
) -> Message {
    Message::signal(path.to_owned(), interface.to_owned(), member.to_owned())
        .unwrap()
        .sender(sender.to_owned())
        .unwrap()
        .build(body)
        .unwrap()
}

#[test]
fn only_exact_current_owner_source_signals_are_invalidation_hints() {
    let geometry = signal(
        OWNER,
        PATH,
        INTERFACE,
        USABLE_GEOMETRY_INVALIDATED,
        &(11u64,),
    );
    assert_eq!(geometry.body().signature().to_string_no_parens(), "t");
    assert_eq!(
        decode_invalidation(&geometry, &owner()),
        Ok(Some(Invalidation::GeometryRevision(11))),
    );
    let state = signal(OWNER, PATH, INTERFACE, STATE_CHANGED, &(12u64, 32u64));
    assert_eq!(state.body().signature().to_string_no_parens(), "tt");
    assert_eq!(
        decode_invalidation(&state, &owner()),
        Ok(Some(Invalidation::StateChanged {
            topology: 12,
            applied: 32
        })),
    );
    // A malformed signal from a different owner/path/interface is ignored.
    for unrelated in [
        signal(
            ":1.99",
            PATH,
            INTERFACE,
            USABLE_GEOMETRY_INVALIDATED,
            &(1i32,),
        ),
        signal(
            OWNER,
            "/wrong/path",
            INTERFACE,
            USABLE_GEOMETRY_INVALIDATED,
            &(11u64,),
        ),
        signal(
            OWNER,
            PATH,
            "org.example.Other",
            USABLE_GEOMETRY_INVALIDATED,
            &(11u64,),
        ),
        signal(OWNER, PATH, INTERFACE, "OtherSignal", &(11u64,)),
    ] {
        assert_eq!(decode_invalidation(&unrelated, &owner()), Ok(None));
    }
    let wrong = signal(
        OWNER,
        PATH,
        INTERFACE,
        USABLE_GEOMETRY_INVALIDATED,
        &(1i32,),
    );
    assert_eq!(
        decode_invalidation(&wrong, &owner()),
        Err(DecodeError::MalformedBody),
    );
    let zero = signal(
        OWNER,
        PATH,
        INTERFACE,
        USABLE_GEOMETRY_INVALIDATED,
        &(0u64,),
    );
    assert_eq!(
        decode_invalidation(&zero, &owner()),
        Err(DecodeError::InvalidObservation),
    );
    let too_short = signal(OWNER, PATH, INTERFACE, STATE_CHANGED, &(12u64,));
    assert_eq!(
        decode_invalidation(&too_short, &owner()),
        Err(DecodeError::MalformedBody),
    );
}

/// The builder cannot safely construct a Message with a deliberately
/// mismatched body length/signature. Exercise the exact same checked decode
/// using safe zvariant Data built from real message encoder bytes instead;
/// no unsafe constructor, forged D-Bus header or connection.
#[test]
fn typed_prefix_cannot_hide_trailing_body_bytes() {
    let call = call(OWNER, GET_USABLE_GEOMETRY);
    let encoded = reply(&call, OWNER, &fixture()).body();
    assert!(decode_complete::<UsableGeometry>(encoded.data(), encoded.signature()).is_ok());
    let mut extra = encoded.data().bytes().to_vec();
    extra.push(0xa5);
    let trailing = Data::new(extra, encoded.data().context());
    assert!(matches!(
        decode_complete::<UsableGeometry>(&trailing, encoded.signature()),
        Err(DecodeError::MalformedBody),
    ));

    let error = remote_error(&call, OWNER, "org.freedesktop.DBus.Error.Failed").body();
    assert!(decode_complete::<(&str,)>(error.data(), error.signature()).is_ok());
    let mut extra = error.data().bytes().to_vec();
    extra.push(0xa5);
    let trailing = Data::new(extra, error.data().context());
    assert!(matches!(
        decode_complete::<(&str,)>(&trailing, error.signature()),
        Err(DecodeError::MalformedBody),
    ));
}

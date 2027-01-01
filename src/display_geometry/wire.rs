// SPDX-License-Identifier: GPL-3.0-only

//! Read-only DisplayConfig1 advisory geometry wire shape from Lawn Compositor
//! d16594355dfc1d6f2e8c450b938cfadd034c39a5, docs/usable-output-geometry.md,
//! src/ipc/display_dbus_types.rs and display_config_service.rs.
//! This is a detached decoder, not a connection, owner watcher, retry loop,
//! current observation, Wayland mapping or visibility/input authority.
use super::{GeometryRead, OutputRow, Rect};
use zbus::{
    Message,
    message::Type,
    names::UniqueName,
    zvariant::{DynamicDeserialize, Signature, serialized::Data},
};

pub const SERVICE: &str = "ru.medusium.lawn.DisplayConfig";
pub const PATH: &str = "/ru/medusium/lawn/DisplayConfig";
pub const INTERFACE: &str = "ru.medusium.lawn.DisplayConfig1";
pub const GET_USABLE_GEOMETRY: &str = "GetUsableGeometry";
pub const USABLE_GEOMETRY_INVALIDATED: &str = "UsableGeometryInvalidated";
pub const STATE_CHANGED: &str = "StateChanged";
/// Seven top-level arguments, with nested logical rows in exact source order.
pub const GEOMETRY_SIGNATURE: &str = "sstttba(t(ssasiiiiiiiiuub))";
/// Bound already-received body bytes before deserializing the tuple arrays.
/// This is not a transport allocation bound or a producer protocol maximum.
pub const MAX_REPLY_BYTES: usize = 4 * 1024 * 1024;

type LogicalDisplay = (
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
type UsableOutput = (u64, LogicalDisplay);
type UsableGeometry = (String, String, u64, u64, u64, bool, Vec<UsableOutput>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecodeError {
    UnexpectedHeader,
    BodyLimit,
    MalformedBody,
    InvalidObservation,
    /// Exact current service's Failed error; future host may do a bounded
    /// later-turn retry per source. No retry or observation is produced here.
    TransientReadFailure,
    RemoteError,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Invalidation {
    GeometryRevision(u64),
    StateChanged { topology: u64, applied: u64 },
}

fn to_read(value: UsableGeometry) -> GeometryRead {
    let (instance, seat, revision, topology, applied, available, rows) = value;
    let outputs = rows
        .into_iter()
        .map(
            |(
                incarnation,
                (
                    logical_id,
                    wayland_name,
                    destinations,
                    x,
                    y,
                    width,
                    height,
                    work_x,
                    work_y,
                    work_width,
                    work_height,
                    scale120,
                    rotation,
                    primary,
                ),
            )| OutputRow {
                incarnation,
                logical_id,
                wayland_name,
                destinations,
                bounds: Rect {
                    x,
                    y,
                    width,
                    height,
                },
                work: Rect {
                    x: work_x,
                    y: work_y,
                    width: work_width,
                    height: work_height,
                },
                scale120,
                rotation,
                primary,
            },
        )
        .collect();
    GeometryRead {
        instance,
        seat,
        revision,
        topology,
        applied,
        available,
        outputs,
    }
}

// zbus Body::deserialize returns only the value and discards the
// zvariant consumed-byte count. Require the complete body to be accounted
// for; a valid prefix with extra bytes is not a valid observation or error.
fn decode_complete<'a, B: DynamicDeserialize<'a>>(
    data: &'a Data<'_, '_>,
    signature: &Signature,
) -> Result<B, DecodeError> {
    let (value, consumed) = data
        .deserialize_for_dynamic_signature(signature)
        .map_err(|_| DecodeError::MalformedBody)?;
    if consumed != data.len() {
        return Err(DecodeError::MalformedBody);
    }
    Ok(value)
}

pub(super) mod lifecycle {
    use super::*;

    #[cfg(feature = "native-output-inventory")]
    pub const GET: &str = "GetOrdinaryUiLifecycle";
    pub const INVALIDATED: &str = "OrdinaryUiLifecycleInvalidated";
    pub const DAEMON: &str = "org.freedesktop.DBus";
    pub const DAEMON_PATH: &str = "/org/freedesktop/DBus";

    #[cfg(feature = "native-output-inventory")]
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Status {
        Unknown,
        CoveredOrInactive,
        OrdinaryCurrentAdvisory,
    }

    #[cfg(feature = "native-output-inventory")]
    #[derive(Clone, Debug, Eq, PartialEq)]
    pub(in crate::display_geometry) struct Read {
        pub instance: String,
        pub seat: String,
        pub revision: u64,
        pub status: Status,
    }

    #[cfg(feature = "native-output-inventory")]
    fn label(value: &str) -> bool {
        !value.is_empty()
            && value.len() <= crate::display_geometry::MAX_TEXT_BYTES
            && !value.chars().any(char::is_control)
    }

    // Only for the actual reply returned by Connection::call_method, which
    // already correlates the reply serial with the call sent to the unique
    // owner. Validate the remaining source/body facts, not authentication.
    #[cfg(feature = "native-output-inventory")]
    pub(in crate::display_geometry) fn reply(
        message: &Message,
        owner: &str,
        caller: &str,
    ) -> Option<Read> {
        let header = message.header();
        let body = message.body();
        if header.message_type() != Type::MethodReturn
            || header.sender()?.as_str() != owner
            || header.destination()?.as_str() != caller
            || header.unix_fds().unwrap_or(0) != 0
            || body.signature().to_string_no_parens() != "sstu"
            || body.len() > 2048
        {
            return None;
        }
        let (instance, seat, revision, status) =
            decode_complete::<(String, String, u64, u32)>(body.data(), body.signature()).ok()?;
        let status = match status {
            0 if instance.is_empty() && seat.is_empty() => Status::Unknown,
            1 if revision != 0 && label(&instance) && label(&seat) => Status::CoveredOrInactive,
            2 if revision != 0 && label(&instance) && label(&seat) => {
                Status::OrdinaryCurrentAdvisory
            }
            _ => return None,
        };
        Some(Read {
            instance,
            seat,
            revision,
            status,
        })
    }

    #[cfg(feature = "native-output-inventory")]
    pub(in crate::display_geometry) fn hint(message: &Message, owner: &str) -> Option<u64> {
        let header = message.header();
        let body = message.body();
        if header.message_type() != Type::Signal
            || header.sender()?.as_str() != owner
            || header.path()?.as_str() != PATH
            || header.interface()?.as_str() != INTERFACE
            || header.member()?.as_str() != INVALIDATED
            || header.unix_fds().unwrap_or(0) != 0
            || body.signature().to_string_no_parens() != "t"
            || body.len() != 8
        {
            return None;
        }
        let (revision,) = decode_complete::<(u64,)>(body.data(), body.signature()).ok()?;
        (revision != 0).then_some(revision)
    }

    /// Recognize only the actual bus daemon's owner-change event. A malformed
    /// daemon signal is a withdrawal fault, not permission to retain a read.
    pub(in crate::display_geometry) fn owner_changed(message: &Message) -> Option<bool> {
        let h = message.header();
        if h.sender()?.as_str() != DAEMON {
            return None;
        }
        let body = message.body();
        Some(
            h.message_type() == Type::Signal
                && h.path().is_some_and(|s| s.as_str() == DAEMON_PATH)
                && h.interface().is_some_and(|s| s.as_str() == DAEMON)
                && h.member().is_some_and(|s| s.as_str() == "NameOwnerChanged")
                && h.unix_fds().unwrap_or(0) == 0
                && body.signature().to_string_no_parens() == "sss"
                && body.len() <= 2048
                && decode_complete::<(String, String, String)>(body.data(), body.signature())
                    .is_ok_and(|(name, old, new)| {
                        let endpoint = |value: &str| {
                            value.is_empty()
                                || (value.starts_with(':') && UniqueName::try_from(value).is_ok())
                        };
                        name == SERVICE && old != new && endpoint(&old) && endpoint(&new)
                    }),
        )
    }
}

/// Decode only a response to the actual original no-argument method call
/// addressed to the independently verified unique owner. The caller must
/// supply the actual sent call and received reply from the same trusted
/// connection and current owner/session; matching headers in constructed
/// messages are not authentication. The returned data remains inert until
/// the host's ordered G1/Wayland inventory/G2 and current lifecycle gates.
pub fn decode_reply(
    call: &Message,
    reply: &Message,
    verified_owner: &UniqueName<'_>,
) -> Result<GeometryRead, DecodeError> {
    let owner = verified_owner.as_str();
    let sent = call.header();
    let received = reply.header();
    if !owner.starts_with(':')
        || sent.message_type() != Type::MethodCall
        || sent.destination().is_none_or(|d| d.as_str() != owner)
        || sent.path().is_none_or(|p| p.as_str() != PATH)
        || sent.interface().is_none_or(|i| i.as_str() != INTERFACE)
        || sent
            .member()
            .is_none_or(|m| m.as_str() != GET_USABLE_GEOMETRY)
        || !call.body().signature().to_string_no_parens().is_empty()
        || !call.body().is_empty()
        || sent.unix_fds().unwrap_or(0) != 0
        || !matches!(received.message_type(), Type::MethodReturn | Type::Error)
        || received.sender().is_none_or(|s| s.as_str() != owner)
        || received.reply_serial() != Some(sent.primary().serial_num())
        || sent.sender().is_some_and(|s| {
            received
                .destination()
                .is_none_or(|d| d.as_str() != s.as_str())
        })
        || received.unix_fds().unwrap_or(0) != 0
    {
        return Err(DecodeError::UnexpectedHeader);
    }
    decode_reply_body(reply)
}

/// Decode the reply serial-correlated by the existing zbus Connection's
/// call_method. Because that API does not expose the sent Message, validate
/// the remaining exact owner, actual caller and body here. This is a
/// transport adapter, not a source of authenticated session associations.
pub(super) fn decode_correlated_reply(
    reply: &Message,
    owner: &UniqueName<'_>,
    caller: &UniqueName<'_>,
) -> Result<GeometryRead, DecodeError> {
    let received = reply.header();
    if !owner.as_str().starts_with(':')
        || !caller.as_str().starts_with(':')
        || !matches!(received.message_type(), Type::MethodReturn | Type::Error)
        || received
            .sender()
            .is_none_or(|s| s.as_str() != owner.as_str())
        || received
            .destination()
            .is_none_or(|d| d.as_str() != caller.as_str())
        || received.reply_serial().is_none()
        || received.unix_fds().unwrap_or(0) != 0
    {
        return Err(DecodeError::UnexpectedHeader);
    }
    decode_reply_body(reply)
}

fn decode_reply_body(reply: &Message) -> Result<GeometryRead, DecodeError> {
    let received = reply.header();
    let body = reply.body();
    if body.len() > MAX_REPLY_BYTES {
        return Err(DecodeError::BodyLimit);
    }
    if received.message_type() == Type::Error {
        if received
            .error_name()
            .is_some_and(|n| n.as_str() == "org.freedesktop.DBus.Error.Failed")
        {
            // The source returns one error message string. A malformed error
            // body is not the typed transient source failure.
            if body.signature().to_string_no_parens() != "s"
                || decode_complete::<(&str,)>(body.data(), body.signature()).is_err()
            {
                return Err(DecodeError::MalformedBody);
            }
            return Err(DecodeError::TransientReadFailure);
        }
        return Err(DecodeError::RemoteError);
    }
    if body.signature().to_string_no_parens() != GEOMETRY_SIGNATURE {
        return Err(DecodeError::MalformedBody);
    }
    let read = to_read(decode_complete::<UsableGeometry>(
        body.data(),
        body.signature(),
    )?);
    if !read.validate() {
        return Err(DecodeError::InvalidObservation);
    }
    Ok(read)
}

/// The verified owner comes from the independent host owner watcher, never
/// from this message. Unrelated or wrong-owner signals are ignored; malformed
/// recognized current-owner hints are explicit errors so the future host
/// can withdraw, not retain stale geometry. Valid hints are not geometry
/// facts or receipts. Owner/session changes and arrival ordering are host
/// obligations; this decoder has no subscribers or Wayland connection.
pub fn decode_invalidation(
    message: &Message,
    verified_owner: &UniqueName<'_>,
) -> Result<Option<Invalidation>, DecodeError> {
    let h = message.header();
    if !verified_owner.as_str().starts_with(':')
        || h.message_type() != Type::Signal
        || h.sender()
            .is_none_or(|s| s.as_str() != verified_owner.as_str())
        || h.path().is_none_or(|p| p.as_str() != PATH)
        || h.interface().is_none_or(|i| i.as_str() != INTERFACE)
    {
        return Ok(None);
    }
    let member = h.member().map(|m| m.as_str());
    let body = message.body();
    match member {
        Some(USABLE_GEOMETRY_INVALIDATED) => {
            if h.unix_fds().unwrap_or(0) != 0
                || body.len() != 8
                || body.signature().to_string_no_parens() != "t"
            {
                return Err(DecodeError::MalformedBody);
            }
            let (revision,) = body
                .deserialize::<(u64,)>()
                .map_err(|_| DecodeError::MalformedBody)?;
            if revision == 0 {
                return Err(DecodeError::InvalidObservation);
            }
            Ok(Some(Invalidation::GeometryRevision(revision)))
        }
        Some(STATE_CHANGED) => {
            if h.unix_fds().unwrap_or(0) != 0
                || body.len() != 16
                || body.signature().to_string_no_parens() != "tt"
            {
                return Err(DecodeError::MalformedBody);
            }
            let (topology, applied) = body
                .deserialize::<(u64, u64)>()
                .map_err(|_| DecodeError::MalformedBody)?;
            Ok(Some(Invalidation::StateChanged { topology, applied }))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
#[path = "wire_tests.rs"]
mod tests;

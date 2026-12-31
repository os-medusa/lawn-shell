// SPDX-License-Identifier: GPL-3.0-only
// Source-derived portions: Copyright 2026 Reion Wong <reionwong@gmail.com>
// See LICENSES/Cutefish-BSD-3-Clause.txt for the original BSD license.
//! Bounded freedesktop inline image hint decoding for future notification
//! integration. Source precedence: notification_server.rs and
//! notification_images.rs (Lawn Compositor 3b2dad0c). No filesystem access,
//! conversion to a bitmap, presentation, or capability advertisement here.
use super::{
    dbus::Hints,
    storage::{ImageData, ImageHint},
};
use zbus::zvariant::{OwnedValue, Signature, Type, Value};

/// Bound post-deserialization retained pixel bytes. The D-Bus transport has
/// already decoded the input before this helper is called. A 64-command queue
/// that retains only the validated hint therefore holds at most 64 MiB of
/// inline image bytes (not a bound on decoded D-Bus frames themselves).
pub const MAX_INLINE_IMAGE_BYTES: usize = 1024 * 1024;
const INLINE_KEYS: [&str; 3] = ["image-data", "image_data", "icon_data"];

pub(super) fn has_inline_image_hint(hints: &Hints) -> bool {
    INLINE_KEYS.iter().any(|key| hints.contains_key(*key))
}

/// Consume all inline-image aliases, returning only the first present key in
/// source priority order if it is valid. Invalid, malformed and oversized
/// data are consistently ignored; a malformed higher-priority hint never
/// activates a lower-priority one. Unrelated hints, including image paths,
/// are untouched and are not interpreted as filesystem paths here.
pub fn take_inline_image(hints: &mut Hints) -> Option<ImageHint> {
    let mut selected = None;
    for key in INLINE_KEYS {
        let candidate = hints.remove(key);
        if selected.is_none() {
            selected = candidate;
        }
    }
    parse_owned(selected?)
}
fn parse_owned(value: OwnedValue) -> Option<ImageHint> {
    // Inspect by borrowing: OwnedValue/Structure conversion must not clone
    // or extract an unbounded array. Exact signature also rejects a nested
    // variant or a structurally similar tuple with different scalar types.
    let Value::Structure(structure) = &*value else {
        return None;
    };
    if structure.signature() != <ImageData as Type>::SIGNATURE {
        return None;
    }
    let [
        Value::I32(_),
        Value::I32(_),
        Value::I32(_),
        Value::Bool(_),
        Value::I32(_),
        Value::I32(_),
        Value::Array(bytes),
    ] = structure.fields()
    else {
        return None;
    };
    if bytes.element_signature() != &Signature::U8 || bytes.len() > MAX_INLINE_IMAGE_BYTES {
        return None;
    }
    // Exact Storage::ImageHint validation owns the bounded byte vector.
    // Consuming OwnedValue uses zvariant's owned tuple conversion, never
    // try_clone() or a borrowed-to-owned conversion of adversarial values.
    let data = ImageData::try_from(value).ok()?;
    ImageHint::from_data(data)
}

#[cfg(test)]
#[path = "image_wire_tests.rs"]
mod tests;

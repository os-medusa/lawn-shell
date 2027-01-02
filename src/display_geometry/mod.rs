// SPDX-License-Identifier: GPL-3.0-only
//! Advisory output geometry shared by Lawn Shell modules. This neutral model
//! owns neither display configuration nor native output, session, role,
//! input or presentation authority. See the compositor's read-only
//! docs/usable-output-geometry.md at d16594355dfc1d6f2e8c450b938cfadd034c39a5.
mod model;

pub use model::{GeometryRead, MAX_DESTINATIONS, MAX_OUTPUTS, MAX_TEXT_BYTES, OutputRow, Rect};

#[cfg(feature = "dbus")]
pub mod wire;

pub mod mapping;

#[cfg(feature = "native-output-inventory")]
pub mod native;

#[cfg(all(feature = "dbus", feature = "native-output-inventory"))]
pub mod ordinary_lifecycle;

#[cfg(all(test, feature = "dbus"))]
mod wire_mapping_tests;

#[cfg(feature = "dbus")]
pub mod ordinary_transport;

#[cfg(all(feature = "dbus", feature = "native-output-inventory", feature = "native-frame-presentation"))]
pub(crate) mod supervised;

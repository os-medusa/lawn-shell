// SPDX-License-Identifier: GPL-3.0-only

//! Notifications are an internal module of the Lawn Shell process.

mod identity;

pub mod model;

#[cfg(feature = "dbus")]
pub mod dbus;

pub mod storage;

pub mod presentation;

pub mod installed_apps;

#[cfg(feature = "dbus")]
pub mod coordinator;

pub mod storage_lease;

#[cfg(feature = "dbus")]
pub mod service;

#[cfg(all(feature = "gui", feature = "dbus"))]
pub mod host;

pub mod admission;

#[cfg(feature = "gui")]
pub mod view;

pub mod markup;

pub mod friendly_time;

#[cfg(feature = "gui")]
pub mod surface_host;

#[cfg(feature = "native-locale")]
pub mod friendly_time_native;

#[cfg(feature = "dbus")]
pub mod image_wire;

pub mod cache_image;

#[cfg(feature = "gui")]
pub mod thumbnails;

#[cfg(feature = "gui")]
pub mod frame_assets;

pub mod group_clear;

// Detached proof reducer for the future trusted #16 adapter. The optional
// native feedback seam below does not supply the missing host authority.
#[allow(
    dead_code,
    reason = "Future authenticated content-presentation adapter is intentionally unwired"
)]
mod content_gate;

#[cfg(feature = "native-frame-presentation")]
#[allow(
    dead_code,
    reason = "Content feedback can be enabled without a native output/notification host"
)]
mod native_frame_presentation;

// Compiled only for the explicit disposable diagnostic, never default startup.
#[cfg(feature = "isolated-content-smoke")]
#[path = "../../tests/hosted-content-probe/hosted_content_probe.rs"]
mod hosted_content_probe;
#[cfg(feature = "isolated-content-smoke")]
pub(crate) mod isolated_smoke_target;
#[cfg(feature = "isolated-content-smoke")]
#[doc(hidden)]
pub use hosted_content_probe::run as run_isolated_content_smoke;

#[cfg(all(
    feature = "dbus",
    feature = "native-frame-presentation",
    feature = "native-output-inventory"
))]
pub mod runtime;

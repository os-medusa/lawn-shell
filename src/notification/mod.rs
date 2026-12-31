// SPDX-License-Identifier: GPL-3.0-only

//! Notifications are an internal module of the Lawn Shell process.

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

// Detached proof reducer for the future trusted #16 adapter. No native host
// can mint these observations on the current pinned GPUI/Toolkit runtime.
#[allow(
    dead_code,
    reason = "Future authenticated content-presentation adapter is intentionally unwired"
)]
mod content_gate;

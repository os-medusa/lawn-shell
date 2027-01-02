// SPDX-License-Identifier: GPL-3.0-only
//! Internal Panel state, status/menu projection, and shared-Toolkit view.
//! No second D-Bus watcher, private Wayland connection or service registration.
pub mod bar;
pub mod model;
#[cfg(feature = "gui")]
pub mod panel_strip;
pub mod popup;
#[cfg(feature = "gui")]
pub mod view;

pub mod calendar;
#[cfg(feature = "gui")]
pub mod calendar_view;
pub mod clock;
#[cfg(feature = "gui")]
pub mod live_clock;

pub mod tray;

#[cfg(feature = "gui")]
pub mod tray_view;

#[cfg(feature = "isolated-content-smoke")]
#[path = "../../tests/hosted-clock-probe/hosted_clock_probe.rs"]
mod hosted_clock_probe;
#[cfg(feature = "isolated-content-smoke")]
#[doc(hidden)]
pub use hosted_clock_probe::run as run_isolated_clock_smoke;

#[cfg(feature = "dbus")]
pub mod tray_source;

#[cfg(feature = "gui")]
pub mod snapshot;

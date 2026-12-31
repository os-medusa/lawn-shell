// SPDX-License-Identifier: GPL-3.0-only
//! Internal Panel state, status/menu projection, and shared-Toolkit view.
//! No second D-Bus watcher, private Wayland connection or service registration.
pub mod model;
pub mod popup;
#[cfg(feature = "gui")]
pub mod view;

pub mod calendar;
#[cfg(feature = "gui")]
pub mod calendar_view;
pub mod clock;

pub mod tray;

#[cfg(feature = "gui")]
pub mod tray_view;

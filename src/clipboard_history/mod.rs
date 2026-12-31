// SPDX-License-Identifier: GPL-3.0-only
//! Internal clipboard history data and picker state. The compositor remains
//! the authority for the current selection, session and delivery. No live
//! clipboard, D-Bus, Wayland connection or synthetic input is owned here.
pub mod content;
pub mod picker;
pub mod store;

#[cfg(feature = "gui")]
pub mod view;

pub mod image_preview;

pub mod preview_queue;

#[cfg(feature = "native-locale")]
pub mod picker_time_native;

#[cfg(feature = "gui")]
pub mod preview_surface;

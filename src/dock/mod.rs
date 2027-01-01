// SPDX-License-Identifier: GPL-3.0-only
//! Internal Dock. A complete authoritative adapter snapshot is required; this
//! module neither discovers windows via processes nor invokes WM operations.
pub mod coordinator;
pub mod model;
pub mod presentation;
#[cfg(feature = "gui")]
pub mod view;

pub mod roster_v3;
pub mod settings;

#[cfg(feature = "gui")]
pub mod strip;
#[cfg(feature = "gui")]
mod strip_layout;
#[cfg(feature = "gui")]
mod strip_paint;

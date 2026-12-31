// SPDX-License-Identifier: GPL-3.0-only
//! Screenshot UI model and stock Toolkit presentation only.
//! Real capture, authorization, secure surface exclusion, selected-window
//! picking, saving, clipboard, recording and results remain compositor-owned.
pub mod model;
mod naming;
pub use naming::CivilTimestamp;

#[cfg(feature = "gui")]
pub mod view;

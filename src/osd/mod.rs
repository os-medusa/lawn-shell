// SPDX-License-Identifier: GPL-3.0-only
//! Internal OSD module of the single Lawn Shell process.
pub mod model;

#[cfg(feature = "dbus")]
pub mod dbus;
#[cfg(feature = "gui")]
pub mod view;

pub mod attached_input;
#[cfg(feature = "gui")]
pub mod attached_view;

pub mod position;

#[cfg(feature = "dbus")]
pub mod controller;

#[cfg(feature = "dbus")]
mod level_batch;

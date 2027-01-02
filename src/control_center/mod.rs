// SPDX-License-Identifier: GPL-3.0-only
//! Internal Control Center projections adapted from Lawn Compositor 3b2dad0c.
//! The shared Lawn Shell host owns observation, execution and presentation.
//! No connection, renderer, privileged helper or independent event loop here.
pub mod layout;
pub mod projection;
pub mod state;

#[cfg(test)]
#[path = "projection_tests.rs"]
mod tests;

pub mod adapters;
pub mod interaction;
pub mod slider;

#[cfg(test)]
#[path = "interaction_tests.rs"]
mod interaction_tests;

#[cfg(feature = "gui")]
pub mod view;

#[cfg(feature = "gui")]
pub mod artwork;
#[cfg(feature = "gui")]
pub mod power_view;
#[cfg(feature = "gui")]
mod privacy_view;

#[cfg(feature = "native-backlight")]
pub mod brightness_native;
#[cfg(feature = "dbus")]
pub mod brightness_wire;
#[cfg(feature = "dbus")]
pub mod keyboard_wire;
#[cfg(feature = "dbus")]
pub mod mpris_wire;
pub mod observations;
#[cfg(feature = "dbus")]
pub mod osd_level_wire;
#[cfg(feature = "dbus")]
pub mod wire_client;

#[cfg(feature = "dbus")]
mod write_lease;

#[cfg(feature = "dbus")]
pub mod bluetooth_wire;

#[cfg(feature = "dbus")]
pub mod network_wire;

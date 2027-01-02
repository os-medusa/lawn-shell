// SPDX-License-Identifier: GPL-3.0-only

pub mod notification;

#[cfg(feature = "dbus")]
pub(crate) mod dbus_subscription;

#[cfg(all(feature = "gui", feature = "dbus"))]
pub mod gpui_worker;

#[cfg(feature = "gui")]
pub mod shell_app;
#[cfg(feature = "gui")]
pub mod shell_startup;

#[cfg(all(
    feature = "native-frame-presentation",
    feature = "native-output-inventory"
))]
pub mod scoped_host;
#[cfg(all(
    feature = "native-frame-presentation",
    feature = "native-output-inventory"
))]
pub mod scoped_roots;
#[cfg(all(
    feature = "native-frame-presentation",
    feature = "native-output-inventory"
))]
pub(crate) mod scoped_views;

#[cfg(all(
    feature = "native-frame-presentation",
    feature = "native-output-inventory"
))]
pub mod supervised_startup;

pub mod control_center;

pub mod launcher;

pub mod clipboard_history;

pub mod screenshot_ui;

pub mod osd;

pub mod dock;

pub mod panel;

pub mod application_catalog;

#[cfg(feature = "gui")]
pub mod catalog_runtime;
#[cfg(feature = "gui")]
pub mod shell_modules;

pub mod application_icons;
pub mod display_geometry;

#[cfg(feature = "gui")]
pub mod preview;

#[cfg(all(test, feature = "dbus-tests"))]
mod test_bus;

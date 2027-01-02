// SPDX-License-Identifier: GPL-3.0-only
//! Fixed Lawn-owned notification identity. No storage or bus is opened here.
use std::path::PathBuf;
#[cfg(any(feature = "dbus", test))]
use std::{
    io,
    path::{Component, Path},
};

#[cfg(any(feature = "dbus", test))]
pub const SERVICE: &str = "org.freedesktop.Notifications";
#[cfg(any(feature = "dbus", test))]
pub const PATH: &str = "/org/freedesktop/Notifications";
#[cfg(any(feature = "dbus", test))]
pub const SETTINGS_SERVICE: &str = "ru.medusium.lawn.Notification1";
#[cfg(any(feature = "dbus", test))]
pub const SETTINGS_PATH: &str = "/ru/medusium/lawn/Notification";

/// Constructing paths performs no reads or writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoragePaths {
    pub settings: PathBuf,
    pub history: PathBuf,
    pub images: PathBuf,
}

#[cfg(any(feature = "dbus", test))]
impl StoragePaths {
    /// Keep Toolkit's explicit passwd home and fixed config/cache conventions.
    /// Match the independent Lawn `medusium/ru.medusium.lawn.*` preferences;
    /// never probe another desktop's paths or fall back to a different home.
    pub(super) fn from_lawn_home(home: &Path) -> io::Result<Self> {
        if !home.is_absolute()
            || home == Path::new("/")
            || !home
                .components()
                .all(|c| matches!(c, Component::RootDir | Component::Normal(_)))
            || home.components().count() > 60
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Lawn notification home",
            ));
        }
        let config = home.join(".config/medusium");
        let cache = home.join(".cache/medusium");
        Ok(Self {
            settings: config.join("ru.medusium.lawn.Notification.conf"),
            history: config.join("ru.medusium.lawn.Notification.history.json"),
            images: cache.join("ru.medusium.lawn.Notification.images"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identities_keep_freedesktop_and_use_only_lawn_settings() {
        assert_eq!(SERVICE, "org.freedesktop.Notifications");
        assert_eq!(PATH, "/org/freedesktop/Notifications");
        assert_eq!(SETTINGS_SERVICE, "ru.medusium.lawn.Notification1");
        assert_eq!(SETTINGS_PATH, "/ru/medusium/lawn/Notification");
    }

    #[test]
    fn paths_are_exact_lawn_only_and_do_not_probe_the_home() {
        let paths = StoragePaths::from_lawn_home(Path::new("/fixture-never-opened/user")).unwrap();
        assert_eq!(
            paths.settings,
            Path::new(
                "/fixture-never-opened/user/.config/medusium/ru.medusium.lawn.Notification.conf"
            )
        );
        assert_eq!(
            paths.history,
            Path::new(
                "/fixture-never-opened/user/.config/medusium/ru.medusium.lawn.Notification.history.json"
            )
        );
        assert_eq!(
            paths.images,
            Path::new(
                "/fixture-never-opened/user/.cache/medusium/ru.medusium.lawn.Notification.images"
            )
        );
    }

    #[test]
    fn invalid_home_never_falls_back_to_another_store() {
        for home in ["", "/", "relative", "/fixture/../other"] {
            assert!(StoragePaths::from_lawn_home(Path::new(home)).is_err());
        }
    }
}

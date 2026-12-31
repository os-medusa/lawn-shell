// SPDX-License-Identifier: GPL-3.0-only
// Historical source notice (Lawn Compositor SOURCE-NOTICES.txt):
// Copyright 2026 Reion Wong <reionwong@gmail.com>
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file. Original terms remain in LICENSES/Cutefish-BSD-3-Clause.txt.
//! Legacy-compatible notification persistence.
//!
//! Adapted from lawn-compositor at 3b2dad0c87e13a240acd3f4da1e8bd651538a321:
//! src/core/preferences.rs, src/shell/notification/{notification.rs,
//! notification_models.rs, notification_settings.rs, notification_images.rs}.
//! Callers must acquire both notification D-Bus names before opening production
//! storage. All I/O is explicit and must be serialized by the owning runtime.
#[cfg(feature = "dbus")]
use super::cache_image::{VerifiedCacheImage, load_cache_image};
use super::model::{ApplicationMode, HISTORY_LIMIT, Notification};
use lawn_toolkit::{
    base::{
        geometry::{Rect, Size},
        json::Value,
        paths,
        settings::Settings,
        url,
        uuid::Uuid,
    },
    ui::bitmap::{Bitmap, Format, Scaling, scaled_size},
};
use rustix::{fd::OwnedFd, fs as rfs, io::Errno, process};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

const MAX_HISTORY_BYTES: u64 = 64 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 68 * 1024 * 1024;
const THUMBNAIL_PIXELS: i32 = 132;
const GROUP: &str = "Notifications/Applications";
const DND: &str = "Notifications/DoNotDisturb";

/// Constructing paths performs no reads or writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoragePaths {
    pub settings: PathBuf,
    pub history: PathBuf,
    pub images: PathBuf,
}

impl StoragePaths {
    /// Preserve Toolkit's passwd-home compatibility paths rather than silently
    /// choosing a second store using a different XDG environment.
    pub fn legacy() -> Self {
        let config = paths::config_home().join("cutefish");
        Self {
            settings: config.join("shell.conf"),
            history: config.join("notification-history.json"),
            images: paths::cache_home().join("cutefish/notification-images"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Application {
    pub key: String,
    pub name: String,
    pub icon: String,
    pub mode: ApplicationMode,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NotificationSettings {
    pub do_not_disturb: bool,
    /// Stored entries; the caller must filter these through the current
    /// installed desktop registry before presenting the settings UI or service.
    pub applications: BTreeMap<String, Application>,
}

impl NotificationSettings {
    pub fn application_mode(&self, key: &str) -> ApplicationMode {
        self.applications
            .get(key)
            .map(|a| a.mode)
            .unwrap_or_default()
    }
}

fn application_group(key: &str) -> String {
    format!("{GROUP}/{}", url::percent_encoded(key.as_bytes(), ""))
}

fn load_settings(path: &Path) -> io::Result<NotificationSettings> {
    // Settings::new intentionally swallows I/O errors upstream. Distinguish a
    // missing file from an unreadable one before allowing any write.
    if regular_file(path)? {
        fs::read(path)?;
    }
    let settings = Settings::new(path);
    let mut applications = BTreeMap::new();
    for group in settings.child_groups(GROUP) {
        let prefix = format!("{GROUP}/{group}/");
        let key = String::from_utf8_lossy(&url::percent_decoded(group)).into_owned();
        let mode = match settings.int_value(&format!("{prefix}Mode"), 0) {
            1 => ApplicationMode::CenterOnly,
            2 => ApplicationMode::Off,
            _ => ApplicationMode::Banners,
        };
        applications
            .entry(key.clone())
            .or_insert_with(|| Application {
                key,
                name: settings.string_value(&format!("{prefix}Name"), ""),
                icon: settings.string_value(&format!("{prefix}Icon"), ""),
                mode,
            });
    }
    Ok(NotificationSettings {
        do_not_disturb: settings.bool_value(DND, false),
        applications,
    })
}

/// An opened instance owns the settings snapshot, and can only be constructed
/// after successfully loading the history. No write is performed by opening.
pub struct Storage {
    paths: StoragePaths,
    settings: NotificationSettings,
    // Legacy paths are not proof of ownership, so only this instance may
    // delete paths it generated and recorded itself.
    generated_images: BTreeMap<PathBuf, GeneratedImage>,
    committed_images: BTreeSet<PathBuf>,
    // None records observed absence, not permission to overwrite a file
    // that appears after startup. Only a durable commit advances this witness.
    history_revision: Option<HistoryRevision>,
}

/// Record both the directory and file inode of a completed image write.
/// A filename alone is not proof of current ownership.
#[derive(Clone, Copy)]
struct GeneratedImage {
    directory: (u64, u64),
    file: (u64, u64),
}
fn stat_identity(stat: &rfs::Stat) -> (u64, u64) {
    (stat.st_dev, stat.st_ino)
}
/// Metadata witness of the history actually loaded or durably written.
/// This detects ordinary external changes between operations; it is not an
/// atomic compare-and-swap against a non-cooperating writer racing the final
/// check and rename/unlink. Exclusive service ownership and lease remain required.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HistoryRevision {
    identity: (u64, u64),
    size: i128,
    modified: (i128, i128),
    changed: (i128, i128),
}

impl HistoryRevision {
    fn from_stat(stat: &rfs::Stat) -> Self {
        Self {
            identity: stat_identity(stat),
            size: i128::from(stat.st_size),
            modified: (i128::from(stat.st_mtime), i128::from(stat.st_mtime_nsec)),
            changed: (i128::from(stat.st_ctime), i128::from(stat.st_ctime_nsec)),
        }
    }
}

fn history_changed_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "notification history changed outside this storage owner",
    )
}

fn valid_owned_regular_file(stat: &rfs::Stat) -> bool {
    rfs::FileType::from_raw_mode(stat.st_mode) == rfs::FileType::RegularFile
        && stat.st_uid == process::geteuid().as_raw()
        && stat.st_nlink == 1
        && stat.st_mode & 0o7777 == 0o600
}

impl Storage {
    /// The caller must hold both service names for production paths throughout
    /// the lifetime of this owner; test paths must be explicit private fixtures.
    pub fn open(paths: StoragePaths) -> io::Result<(Self, Vec<Notification>)> {
        let (history, history_revision) = load_history(&paths.history)?;
        let settings = load_settings(&paths.settings)?;
        let committed_images = image_references(&history);
        Ok((
            Self {
                paths,
                settings,
                generated_images: BTreeMap::new(),
                committed_images,
                history_revision,
            },
            history,
        ))
    }

    pub fn settings(&self) -> &NotificationSettings {
        &self.settings
    }

    /// The serial notification owner supplies an exact current row. This
    /// private adapter only attempts the two existing row references through
    /// the configured cache loader; it neither exposes a general path lookup
    /// nor writes, deletes, scans, logs or retries an optional image.
    #[cfg(feature = "dbus")]
    pub(super) fn load_notification_images(
        &self,
        row: &Notification,
    ) -> (Option<VerifiedCacheImage>, Option<VerifiedCacheImage>) {
        let load = |reference: &str| {
            if reference.is_empty() {
                None
            } else {
                load_cache_image(&self.paths.images, Path::new(reference))
                    .ok()
                    .flatten()
            }
        };
        let icon = load(&row.app_icon);
        let image = if row.image == row.app_icon {
            icon.clone()
        } else {
            load(&row.image)
        };
        (icon, image)
    }

    fn update_settings(&self, f: impl FnOnce(&mut Settings) -> io::Result<()>) -> io::Result<()> {
        // Reload on each update, retaining other parseable shell.conf keys.
        if regular_file(&self.paths.settings)? {
            fs::read(&self.paths.settings)?;
        }
        let mut settings = Settings::new(&self.paths.settings);
        f(&mut settings)?;
        settings.sync()
    }

    pub fn set_do_not_disturb(&mut self, enabled: bool) -> io::Result<bool> {
        if self.settings.do_not_disturb == enabled {
            return Ok(false);
        }
        self.update_settings(|s| {
            s.set_bool(DND, enabled);
            Ok(())
        })?;
        self.settings.do_not_disturb = enabled;
        Ok(true)
    }

    pub fn set_application_mode(&mut self, key: &str, mode: ApplicationMode) -> io::Result<bool> {
        let Some(old) = self.settings.applications.get(key) else {
            return Ok(false);
        };
        if key.is_empty() || old.mode == mode {
            return Ok(false);
        }
        let encoded = url::percent_encoded(key.as_bytes(), "");
        let group = format!("{GROUP}/{encoded}");
        self.update_settings(|s| {
            // The loaded application map is a snapshot, not authority to
            // recreate a group removed from shell.conf since startup. Check
            // the exact canonical group in the fresh Toolkit parse before
            // making any change. Toolkit::sync reloads again internally;
            // this is not an atomic guard against a racing external writer.
            if !s.child_groups(GROUP).iter().any(|child| child == &encoded) {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "notification application settings group no longer exists",
                ));
            }
            s.set_int(&format!("{group}/Mode"), mode as i32);
            Ok(())
        })?;
        self.settings.applications.get_mut(key).unwrap().mode = mode;
        Ok(true)
    }

    /// Caller must resolve the exact key against an installed, non-hidden
    /// desktop entry before passing true; a sender hint alone is insufficient.
    pub fn note_application(
        &mut self,
        key: &str,
        name: &str,
        icon: &str,
        visible_installed: bool,
    ) -> io::Result<bool> {
        if key.is_empty() || !visible_installed {
            return Ok(false);
        }
        if self
            .settings
            .applications
            .get(key)
            .is_some_and(|old| old.name == name && old.icon == icon)
        {
            return Ok(false);
        }
        let group = application_group(key);
        self.update_settings(|s| {
            s.set_value(&format!("{group}/Name"), name);
            s.set_value(&format!("{group}/Icon"), icon);
            Ok(())
        })?;
        let entry = self
            .settings
            .applications
            .entry(key.into())
            .or_insert_with(|| Application {
                key: key.into(),
                ..Application::default()
            });
        entry.name = name.into();
        entry.icon = icon.into();
        Ok(true)
    }

    /// Serialize only the durable fields. Live D-Bus ids, actions and timeout
    /// cannot be reconstituted from a previous process/session.
    pub fn save_history(&mut self, rows: &[Notification]) -> io::Result<()> {
        let data =
            Value::Array(rows.iter().take(HISTORY_LIMIT).map(to_json).collect()).serialize(true);
        if data.len() as u64 > MAX_HISTORY_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "notification history too large",
            ));
        }
        let revision = write_private(&self.paths.history, data.as_bytes(), self.history_revision)?;
        self.history_revision = Some(revision);
        self.committed_images = image_references(&rows[..rows.len().min(HISTORY_LIMIT)]);
        Ok(())
    }

    pub fn save_image(&mut self, hint: &ImageHint) -> io::Result<PathBuf> {
        let b = hint.to_bitmap();
        if b.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "notification bitmap invalid",
            ));
        }
        let thumbnail = if b.width() > THUMBNAIL_PIXELS && b.height() > THUMBNAIL_PIXELS {
            let s = scaled_size(
                b.size(),
                Size::new(THUMBNAIL_PIXELS, THUMBNAIL_PIXELS),
                Scaling::Cover,
            );
            b.scaled(s.width, s.height, true)
        } else {
            b
        };
        let side = thumbnail.width().min(thumbnail.height());
        let thumbnail = thumbnail.copy(Rect::new(
            (thumbnail.width() - side) / 2,
            (thumbnail.height() - side) / 2,
            side,
            side,
        ));
        let bytes = thumbnail.encode_png().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "notification image encoding failed",
            )
        })?;
        let directory = open_image_directory(&self.paths.images, true)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "notification image cache missing")
        })?;
        let directory_identity = stat_identity(&rfs::fstat(&directory)?);
        let name = format!("{}.png", Uuid::generate());
        let path = self.paths.images.join(&name);
        // Unique new filename, descriptor-relative and non-following. Unlike
        // replacing an existing path, this cannot overwrite a legacy image.
        // The name is never published until its complete content is synced.
        let mode = rfs::Mode::from_raw_mode(0o600);
        let fd = rfs::openat(
            &directory,
            name.as_str(),
            rfs::OFlags::WRONLY
                | rfs::OFlags::CREATE
                | rfs::OFlags::EXCL
                | rfs::OFlags::NOFOLLOW
                | rfs::OFlags::CLOEXEC,
            mode,
        )?;
        rfs::fchmod(&fd, mode)?;
        let before = rfs::fstat(&fd)?;
        if !valid_owned_regular_file(&before) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unsafe new notification image file",
            ));
        }
        let mut file = fs::File::from(fd);
        file.write_all(&bytes)?;
        file.sync_all()?;
        let after = rfs::fstat(&file)?;
        let named = rfs::statat(&directory, name.as_str(), rfs::AtFlags::SYMLINK_NOFOLLOW)?;
        if !valid_owned_regular_file(&after)
            || !valid_owned_regular_file(&named)
            || stat_identity(&before) != stat_identity(&after)
            || stat_identity(&after) != stat_identity(&named)
            || after.st_size < 0
            || after.st_size as usize != bytes.len()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "notification image changed during write",
            ));
        }
        rfs::fsync(&directory)?;
        // Confirm the configured path still points to the very same directory
        // before exposing a path reference. On uncertainty, leave an orphan;
        // no record is added and nothing is advertised or automatically replayed.
        let current = open_image_directory(&self.paths.images, false)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "notification image cache changed")
        })?;
        if stat_identity(&rfs::fstat(&current)?) != directory_identity {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "notification image cache changed during write",
            ));
        }
        self.generated_images.insert(
            path.clone(),
            GeneratedImage {
                directory: directory_identity,
                file: stat_identity(&after),
            },
        );
        Ok(path)
    }

    /// Clean only files generated by this instance, after a successful
    /// nonempty model transition and any required history commit. Never scan
    /// the cache or consider a loaded/legacy path proof of ownership.
    pub fn cleanup_generated_images(&mut self, keep: &[PathBuf]) -> io::Result<()> {
        if self.generated_images.is_empty() {
            return Ok(());
        }
        let candidates: Vec<_> = self.generated_images.keys().cloned().collect();
        self.remove_unreferenced_images(&candidates, keep)
    }

    /// Explicit deletion only after the corresponding history save succeeds,
    /// with *all* current history and live banner/center images/icons in `keep`.
    /// Do not call on startup, malformed history, or uncertain ownership.
    /// No path component is followed as a symlink. A replaced file or
    /// directory inode is no longer ours, so leave it strictly untouched.
    pub fn remove_unreferenced_images(
        &mut self,
        candidates: &[PathBuf],
        keep: &[PathBuf],
    ) -> io::Result<()> {
        // Even a non-history model transition may retire an image. An
        // external restore may now reference it, so never rely on a stale
        // committed-reference set to authorize removal.
        self.ensure_history_revision()?;
        let Some(directory) = open_image_directory(&self.paths.images, false)? else {
            return Ok(());
        };
        let directory_identity = stat_identity(&rfs::fstat(&directory)?);
        let keep: BTreeSet<_> = keep.iter().map(|p| clean(p)).collect();
        let mut deleted = false;
        for candidate in candidates {
            let Some(owned) = self.generated_images.get(candidate).copied() else {
                continue;
            };
            if keep.contains(&clean(candidate))
                || self.committed_images.contains(&clean(candidate))
                || candidate.parent() != Some(&self.paths.images)
            {
                continue;
            }
            if owned.directory != directory_identity {
                self.generated_images.remove(candidate);
                continue;
            }
            let Some(name) = candidate.file_name().and_then(|x| x.to_str()) else {
                continue;
            };
            if name.len() != 40
                || !name.ends_with(".png")
                || name.get(..36).is_none_or(|x| Uuid::parse(x).is_none())
            {
                continue;
            }
            match rfs::statat(&directory, name, rfs::AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat)
                    if valid_owned_regular_file(&stat) && stat_identity(&stat) == owned.file =>
                {
                    // Directory-relative unlink cannot follow a substituted
                    // parent symlink. A malicious same-UID process racing the
                    // final stat/unlink is outside the cooperating ownership contract.
                    self.ensure_history_revision()?;
                    match rfs::unlinkat(&directory, name, rfs::AtFlags::empty()) {
                        Ok(()) => deleted = true,
                        Err(Errno::NOENT) => (),
                        Err(error) => return Err(error.into()),
                    }
                    self.generated_images.remove(candidate);
                }
                Ok(_) | Err(Errno::NOENT) => {
                    self.generated_images.remove(candidate);
                }
                Err(error) => return Err(error.into()),
            }
        }
        if deleted {
            rfs::fsync(&directory)?;
        }
        Ok(())
    }

    fn ensure_history_revision(&self) -> io::Result<()> {
        let current = open_history(&self.paths.history)?.map(|(_, revision)| revision);
        if current != self.history_revision {
            return Err(history_changed_error());
        }
        Ok(())
    }
}

fn image_references(rows: &[Notification]) -> BTreeSet<PathBuf> {
    rows.iter()
        .flat_map(|n| [&n.image, &n.app_icon])
        .filter(|p| !p.is_empty())
        .map(|p| clean(Path::new(p)))
        .collect()
}

// Compare lexical aliases only, without following or reading arbitrary
// image-path hints supplied by notification clients.
fn clean(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if result.file_name().is_some_and(|n| n != "..") {
                    result.pop();
                } else if !result.has_root() {
                    result.push("..");
                }
            }
            _ => result.push(c.as_os_str()),
        }
    }
    result
}

fn load_history(path: &Path) -> io::Result<(Vec<Notification>, Option<HistoryRevision>)> {
    let Some((mut file, revision)) = open_history(path)? else {
        return Ok((Vec::new(), None));
    };
    let mut text = String::new();
    // Recheck the input bound while reading: the file may grow after fstat.
    (&mut file)
        .take(MAX_HISTORY_BYTES + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > MAX_HISTORY_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "notification history too large",
        ));
    }
    let after = rfs::fstat(&file)?;
    validate_history_stat(&after)?;
    if HistoryRevision::from_stat(&after) != revision || text.len() as i128 != revision.size {
        return Err(history_changed_error());
    }
    let Some(Value::Array(rows)) = Value::parse(&text) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "malformed notification history",
        ));
    };
    // Unlike the old loader, do not allow an invalid row to cause the existing
    // history to be silently rewritten as a truncated, partly empty document.
    if rows.iter().any(|r| !matches!(r, Value::Object(_))) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "malformed notification history row",
        ));
    }
    Ok((
        rows.iter().take(HISTORY_LIMIT).map(from_json).collect(),
        Some(revision),
    ))
}

/// Open the exact history file without following a symlink on any path
/// component. In contrast to a path-based metadata check followed by open,
/// the directory descriptors and final file identity cannot be redirected
/// by a substituted symlink between the checks. No directories are created.
fn open_history(path: &Path) -> io::Result<Option<(fs::File, HistoryRevision)>> {
    if !path.is_absolute()
        || path.components().count() > 64
        || !path
            .components()
            .all(|c| matches!(c, Component::RootDir | Component::Normal(_)))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid notification history path",
        ));
    }
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing history filename"))?;
    let parent = path
        .parent()
        .filter(|p| *p != Path::new("/"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing history parent"))?;
    let dir_flags =
        rfs::OFlags::PATH | rfs::OFlags::DIRECTORY | rfs::OFlags::NOFOLLOW | rfs::OFlags::CLOEXEC;
    let mut directory = rfs::open("/", dir_flags, rfs::Mode::empty())?;
    for component in parent.components() {
        if let Component::Normal(part) = component {
            directory = match rfs::openat(&directory, part, dir_flags, rfs::Mode::empty()) {
                Ok(fd) => fd,
                Err(Errno::NOENT) => return Ok(None),
                Err(error) => return Err(error.into()),
            };
        }
    }
    let before = match rfs::statat(&directory, name, rfs::AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(Errno::NOENT) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    // Reject a static nonregular or oversized file before opening/reading it.
    validate_history_stat(&before)?;
    let fd = rfs::openat(
        &directory,
        name,
        rfs::OFlags::RDONLY | rfs::OFlags::NOFOLLOW | rfs::OFlags::NONBLOCK | rfs::OFlags::CLOEXEC,
        rfs::Mode::empty(),
    )?;
    let opened = rfs::fstat(&fd)?;
    // NONBLOCK prevents a FIFO substituted after stat from hanging the open;
    // the fd check prevents reading anything except the verified regular file.
    validate_history_stat(&opened)?;
    let revision = HistoryRevision::from_stat(&opened);
    if HistoryRevision::from_stat(&before) != revision {
        return Err(history_changed_error());
    }
    Ok(Some((fs::File::from(fd), revision)))
}

fn validate_history_stat(stat: &rfs::Stat) -> io::Result<()> {
    if rfs::FileType::from_raw_mode(stat.st_mode) != rfs::FileType::RegularFile {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "notification storage path is not a regular file",
        ));
    }
    if stat.st_size < 0 || stat.st_size as u64 > MAX_HISTORY_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "notification history too large",
        ));
    }
    Ok(())
}

fn from_json(v: &Value) -> Notification {
    let s = |k: &str| v[k].as_str("").to_owned();
    let n = |k: &str| matches!(v[k], Value::Number(_)).then(|| v[k].to_int(0));
    Notification {
        service: s("service"),
        summary: s("summary"),
        body: s("body"),
        app_name: s("appName"),
        app_icon: s("appIcon"),
        desktop_entry: s("desktopEntry"),
        image: s("image"),
        created: n("created"),
        updated: n("updated"),
        ..Notification::default()
    }
}

fn to_json(n: &Notification) -> Value {
    let mut v = Value::object(vec![]);
    for (k, s) in [
        ("service", &n.service),
        ("summary", &n.summary),
        ("body", &n.body),
        ("appName", &n.app_name),
        ("appIcon", &n.app_icon),
    ] {
        v.insert(k.into(), Value::String(s.clone()));
    }
    if let Some(ms) = n.created {
        v.insert("created".into(), Value::Number(ms as f64));
    }
    if let Some(ms) = n.updated {
        v.insert("updated".into(), Value::Number(ms as f64));
    }
    v.insert(
        "desktopEntry".into(),
        Value::String(n.desktop_entry.clone()),
    );
    v.insert("image".into(), Value::String(n.image.clone()));
    v
}

fn regular_file(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_file() => Ok(true),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "notification storage path is not a regular file",
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// History-only atomic write. Keep the same parent descriptor across
/// unique temporary creation, rename and directory sync. The caller cannot
/// treat the history as committed until this barrier succeeds; cache cleanup
/// must never race a rename that is not durable after process/power loss.
fn write_private(
    path: &Path,
    data: &[u8],
    expected: Option<HistoryRevision>,
) -> io::Result<HistoryRevision> {
    if !path.is_absolute()
        || path.components().count() > 64
        || !path
            .components()
            .all(|c| matches!(c, Component::RootDir | Component::Normal(_)))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid notification history write path",
        ));
    }
    let parent = path
        .parent()
        .filter(|p| *p != Path::new("/"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing history parent"))?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing history filename"))?;
    let directory = open_storage_directory(parent, expected.is_none())?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "notification history parent missing",
        )
    })?;
    let directory_stat = rfs::fstat(&directory)?;
    if directory_stat.st_uid != process::geteuid().as_raw() || directory_stat.st_mode & 0o022 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "notification history parent is not controlled",
        ));
    }
    let identity = stat_identity(&directory_stat);
    let verify_parent = || -> io::Result<()> {
        let current = open_storage_directory(parent, false)?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "notification history parent changed",
            )
        })?;
        let stat = rfs::fstat(&current)?;
        if stat_identity(&stat) != identity
            || stat.st_uid != process::geteuid().as_raw()
            || stat.st_mode & 0o022 != 0
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "notification history parent changed",
            ));
        }
        Ok(())
    };
    let current_target = || -> io::Result<Option<HistoryRevision>> {
        match rfs::statat(&directory, name, rfs::AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => {
                validate_history_stat(&stat)?;
                Ok(Some(HistoryRevision::from_stat(&stat)))
            }
            Err(Errno::NOENT) => Ok(None),
            Err(error) => Err(error.into()),
        }
    };
    if current_target()? != expected {
        return Err(history_changed_error());
    }
    let temporary = format!(".notification-history-{}.tmp", Uuid::generate());
    let mode = rfs::Mode::from_raw_mode(0o600);
    let fd = rfs::openat(
        &directory,
        temporary.as_str(),
        rfs::OFlags::WRONLY
            | rfs::OFlags::CREATE
            | rfs::OFlags::EXCL
            | rfs::OFlags::NOFOLLOW
            | rfs::OFlags::CLOEXEC,
        mode,
    )?;
    let before = rfs::fstat(&fd)?;
    let temp_identity = stat_identity(&before);
    let write = || -> io::Result<HistoryRevision> {
        rfs::fchmod(&fd, mode)?;
        let mut file = fs::File::from(fd);
        file.write_all(data)?;
        file.sync_all()?;
        let written = rfs::fstat(&file)?;
        let named = rfs::statat(
            &directory,
            temporary.as_str(),
            rfs::AtFlags::SYMLINK_NOFOLLOW,
        )?;
        if !valid_owned_regular_file(&written)
            || !valid_owned_regular_file(&named)
            || stat_identity(&written) != temp_identity
            || HistoryRevision::from_stat(&written) != HistoryRevision::from_stat(&named)
            || written.st_size < 0
            || written.st_size as usize != data.len()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "notification history temporary changed",
            ));
        }
        verify_parent()?;
        if current_target()? != expected {
            return Err(history_changed_error());
        }
        rfs::renameat(&directory, temporary.as_str(), &directory, name)?;
        rfs::fsync(&directory)?;
        verify_parent()?;
        let committed = rfs::statat(&directory, name, rfs::AtFlags::SYMLINK_NOFOLLOW)?;
        let committed_fd = rfs::fstat(&file)?;
        let revision = HistoryRevision::from_stat(&committed);
        let written_revision = HistoryRevision::from_stat(&written);
        if !valid_owned_regular_file(&committed)
            || !valid_owned_regular_file(&committed_fd)
            || revision.identity != temp_identity
            || revision.size != written_revision.size
            || revision.modified != written_revision.modified
            || revision != HistoryRevision::from_stat(&committed_fd)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "notification history commit changed",
            ));
        }
        Ok(revision)
    };
    let result = write();
    // A failed pre-rename write can leave a temporary file. Remove only
    // that exact owned inode if it still occupies the temporary name.
    // After rename the name is absent; never touch the history target.
    if result.is_err()
        && rfs::statat(
            &directory,
            temporary.as_str(),
            rfs::AtFlags::SYMLINK_NOFOLLOW,
        )
        .is_ok_and(|stat| valid_owned_regular_file(&stat) && stat_identity(&stat) == temp_identity)
    {
        let _ = rfs::unlinkat(&directory, temporary.as_str(), rfs::AtFlags::empty());
    }
    result
}

/// Open or create the configured cache by walking exact directory descriptors.
/// Never follow intermediate or final symlinks, chmod an existing directory,
/// or accept a non-private cache. Missing parents are created with owner-only
/// permissions. This is scoped to the image cache, not settings/history.
fn open_image_directory(path: &Path, create: bool) -> io::Result<Option<OwnedFd>> {
    let Some(directory) = open_storage_directory(path, create)? else {
        return Ok(None);
    };
    let stat = rfs::fstat(&directory)?;
    if stat.st_uid != process::geteuid().as_raw() || stat.st_mode & 0o7777 != 0o700 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "notification image cache is not a private 0700 directory",
        ));
    }
    Ok(Some(directory))
}

/// Shared bounded no-follow directory traversal for history and image writes.
/// Newly created components are owner-only and their parent entries synced.
fn open_storage_directory(path: &Path, create: bool) -> io::Result<Option<OwnedFd>> {
    if !path.is_absolute()
        || path == Path::new("/")
        || path.components().count() > 64
        || !path
            .components()
            .all(|c| matches!(c, Component::RootDir | Component::Normal(_)))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid notification storage directory path",
        ));
    }
    let flags =
        rfs::OFlags::RDONLY | rfs::OFlags::DIRECTORY | rfs::OFlags::NOFOLLOW | rfs::OFlags::CLOEXEC;
    let mut directory = rfs::open("/", flags, rfs::Mode::empty())?;
    for component in path.components() {
        if let Component::Normal(name) = component {
            directory = match rfs::openat(&directory, name, flags, rfs::Mode::empty()) {
                Ok(fd) => fd,
                Err(Errno::NOENT) if create => {
                    match rfs::mkdirat(&directory, name, rfs::Mode::from_raw_mode(0o700)) {
                        Ok(()) => {
                            rfs::fsync(&directory)?;
                        }
                        Err(Errno::EXIST) => (),
                        Err(error) => return Err(error.into()),
                    }
                    rfs::openat(&directory, name, flags, rfs::Mode::empty())?
                }
                Err(Errno::NOENT) => return Ok(None),
                Err(error) => return Err(error.into()),
            };
        }
    }
    Ok(Some(directory))
}

/// freedesktop image-data tuple, wire parsing is owned by the D-Bus adapter.
pub type ImageData = (i32, i32, i32, bool, i32, i32, Vec<u8>);

#[derive(Clone)]
pub struct ImageHint {
    width: i32,
    height: i32,
    row_stride: i32,
    has_alpha: bool,
    pixels: Vec<u8>,
}

impl ImageHint {
    pub fn from_data(
        (width, height, row_stride, has_alpha, bits, channels, pixels): ImageData,
    ) -> Option<Self> {
        if width <= 0
            || height <= 0
            || width > 4096
            || height > 4096
            || bits != 8
            || channels != if has_alpha { 4 } else { 3 }
            || row_stride < width * channels
            || pixels.len() > MAX_IMAGE_BYTES
            || (pixels.len() as i64)
                < i64::from(row_stride) * i64::from(height - 1)
                    + i64::from(width) * i64::from(channels)
        {
            return None;
        }
        Some(Self {
            width,
            height,
            row_stride,
            has_alpha,
            pixels,
        })
    }

    pub fn to_bitmap(&self) -> Bitmap<'static> {
        let mut b = Bitmap::new(self.width, self.height, Format::Argb32Premultiplied);
        if b.is_null() {
            return b;
        }
        let n = if self.has_alpha { 4 } else { 3 };
        for y in 0..self.height {
            for x in 0..self.width {
                let offset = y as usize * self.row_stride as usize + x as usize * n;
                let d = &self.pixels[offset..offset + n];
                let a = if self.has_alpha { u32::from(d[3]) } else { 255 };
                let premul = |v: u8| (u32::from(v) * a + 127) / 255;
                b.set_pixel(
                    x,
                    y,
                    (a << 24) | (premul(d[0]) << 16) | (premul(d[1]) << 8) | premul(d[2]),
                );
            }
        }
        b
    }
}

#[cfg(test)]
#[path = "storage_tests.rs"]
mod tests;

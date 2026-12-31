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
use super::model::{ApplicationMode, HISTORY_LIMIT, Notification};
use lawn_toolkit::{
    base::{
        file::TemporaryFile,
        geometry::{Rect, Size},
        json::Value,
        paths,
        settings::Settings,
        url,
        uuid::Uuid,
    },
    ui::bitmap::{Bitmap, Format, Scaling, scaled_size},
};
use rustix::{fs as rfs, io::Errno};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read, Write},
    os::unix::fs::PermissionsExt,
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
    generated_images: BTreeSet<PathBuf>,
    committed_images: BTreeSet<PathBuf>,
}

impl Storage {
    /// The caller must hold both service names for production paths throughout
    /// the lifetime of this owner; test paths must be explicit private fixtures.
    pub fn open(paths: StoragePaths) -> io::Result<(Self, Vec<Notification>)> {
        let history = load_history(&paths.history)?;
        let settings = load_settings(&paths.settings)?;
        let committed_images = image_references(&history);
        Ok((
            Self {
                paths,
                settings,
                generated_images: BTreeSet::new(),
                committed_images,
            },
            history,
        ))
    }

    pub fn settings(&self) -> &NotificationSettings {
        &self.settings
    }

    fn update_settings(&self, f: impl FnOnce(&mut Settings)) -> io::Result<()> {
        // Reload on each update, retaining other parseable shell.conf keys.
        if regular_file(&self.paths.settings)? {
            fs::read(&self.paths.settings)?;
        }
        let mut settings = Settings::new(&self.paths.settings);
        f(&mut settings);
        settings.sync()
    }

    pub fn set_do_not_disturb(&mut self, enabled: bool) -> io::Result<bool> {
        if self.settings.do_not_disturb == enabled {
            return Ok(false);
        }
        self.update_settings(|s| s.set_bool(DND, enabled))?;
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
        let group = application_group(key);
        self.update_settings(|s| s.set_int(&format!("{group}/Mode"), mode as i32))?;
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
        write_private(&self.paths.history, data.as_bytes())?;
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
        private_image_dir(&self.paths.images, true)?;
        let path = self.paths.images.join(format!("{}.png", Uuid::generate()));
        write_private(&path, &bytes)?;
        self.generated_images.insert(path.clone());
        Ok(path)
    }

    /// Explicit deletion only after the corresponding history save succeeds,
    /// with *all* current history and live banner images/icons in `keep`.
    /// Do not call on startup, malformed history, or uncertain ownership.
    pub fn remove_unreferenced_images(
        &mut self,
        candidates: &[PathBuf],
        keep: &[PathBuf],
    ) -> io::Result<()> {
        if !private_image_dir(&self.paths.images, false)? {
            return Ok(());
        }
        let keep: BTreeSet<_> = keep.iter().map(|p| clean(p)).collect();
        for candidate in candidates {
            if !self.generated_images.contains(candidate)
                || keep.contains(&clean(candidate))
                || self.committed_images.contains(&clean(candidate))
                || candidate.parent() != Some(&self.paths.images)
            {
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
            match fs::symlink_metadata(candidate) {
                Ok(m) if m.file_type().is_file() => {
                    fs::remove_file(candidate)?;
                    self.generated_images.remove(candidate);
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    self.generated_images.remove(candidate);
                }
                Err(e) => return Err(e),
            }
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

fn load_history(path: &Path) -> io::Result<Vec<Notification>> {
    let Some(file) = open_history(path)? else {
        return Ok(Vec::new());
    };
    let mut text = String::new();
    // Recheck the input bound while reading: the file may grow after fstat.
    file.take(MAX_HISTORY_BYTES + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_HISTORY_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "notification history too large",
        ));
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
    Ok(rows.iter().take(HISTORY_LIMIT).map(from_json).collect())
}

/// Open the exact history file without following a symlink on any path
/// component. In contrast to a path-based metadata check followed by open,
/// the directory descriptors and final file identity cannot be redirected
/// by a substituted symlink between the checks. No directories are created.
fn open_history(path: &Path) -> io::Result<Option<fs::File>> {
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
    if before.st_dev != opened.st_dev || before.st_ino != opened.st_ino {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "notification history changed during open",
        ));
    }
    Ok(Some(fs::File::from(fd)))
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

fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    regular_file(path)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing storage parent"))?;
    fs::create_dir_all(parent)?;
    let mut tmp = TemporaryFile::new_in(parent)?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    tmp.write_all(data)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

fn private_image_dir(path: &Path, create: bool) -> io::Result<bool> {
    if create && !path.exists() {
        fs::create_dir_all(path)?;
    }
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_dir() => {
            if create {
                fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
            }
            Ok(true)
        }
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "notification image cache is not a directory",
        )),
        Err(e) if !create && e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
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

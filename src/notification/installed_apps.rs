// SPDX-License-Identifier: GPL-3.0-only
// Historical source notice (Lawn Compositor SOURCE-NOTICES.txt):
// Copyright 2026 Reion Wong <reionwong@gmail.com>
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file. Original terms: LICENSES/Cutefish-BSD-3-Clause.txt.
//! Read-only desktop-entry projection of existing notification settings.
//!
//! Compatibility behavior: lawn-compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321
//! src/shell/notification/notification_settings.rs, and Lawn Toolkit
//! 85f7dcd1fc710a57471da3f6140fc446ff237be4 application_registry.rs.
//! This is not an application registry, sender authentication, or an app
//! launcher. The caller supplies roots (Toolkit desktop_paths() in production)
//! and explicit language. No new settings key is ever inferred from Notify.
use super::storage::{Application, NotificationSettings};
use lawn_toolkit::base::{desktop_entry::DesktopEntry, locale::Locale};
use rustix::{
    fd::OwnedFd,
    fs::{self, AtFlags, Dir, FileType, Mode, OFlags},
    io::Errno,
};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs::File,
    io::{self, Read},
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
};

const MAX_ROOTS: usize = 32;
const MAX_KEYS: usize = 4096;
const MAX_DEPTH: usize = 32;
const MAX_ENTRIES: usize = 100_000;
const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const FILE_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

/// Resolve only exact existing keys, first valid entry per root/path order.
/// Missing, malformed and non-Application files do not claim an ID. A valid
/// Hidden entry does claim it and masks all lower-precedence files. Symlinks
/// are never followed, including symlink roots, so symlink-exported Flatpak
/// or other entries require a future separately reviewed policy.
pub fn resolve_existing(
    settings: &NotificationSettings,
    roots: &[PathBuf],
    language: &str,
) -> io::Result<Vec<Application>> {
    if roots.len() > MAX_ROOTS || settings.applications.len() > MAX_KEYS || language.len() > 128 {
        return Err(limit_error());
    }
    // Toolkit currently uses display_language() (host settings) when given
    // empty language. Explicit neutral C keeps this projection self-contained.
    let language = if language.is_empty() { "C" } else { language };
    if roots.iter().any(|root| !valid_root(root)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid desktop entry root",
        ));
    }
    let mut resolved = BTreeMap::<String, DesktopEntry>::new();
    let mut budget = Budget::default();
    if !settings.applications.is_empty() {
        for root in roots {
            let Some(fd) = open_root(root)? else {
                continue;
            };
            let mut scan = Scan {
                settings,
                already_resolved: &resolved,
                language,
                root,
                budget: &mut budget,
                candidates: BTreeMap::new(),
            };
            scan.walk(&fd, Path::new(""), 0)?;
            // Each root selects its lexicographically first valid path for an
            // exact ID, matching Toolkit's sorted files traversal.
            let candidates = scan.candidates;
            for (id, (_, entry)) in candidates {
                resolved.entry(id).or_insert(entry);
            }
        }
    }
    let mut rows = Vec::new();
    for (id, e) in resolved {
        if e.hidden {
            continue;
        }
        let Some(stored) = settings.applications.get(&id) else {
            continue;
        };
        let mut row = stored.clone();
        row.key = id;
        if !e.no_display {
            row.name = e.name;
        }
        if !e.icon.is_empty() {
            row.icon = e.icon;
        }
        if row.name.is_empty() {
            row.name.clone_from(&row.key);
        }
        rows.push(row);
    }
    let locale = Locale::new(language);
    rows.sort_by(|a, b| {
        locale
            .compare(&a.name, &b.name)
            .then_with(|| a.key.cmp(&b.key))
    });
    Ok(rows)
}

fn valid_root(root: &Path) -> bool {
    root.is_absolute()
        && root.components().count() > 1
        && root.components().count() <= MAX_DEPTH + 1
        && root
            .components()
            .all(|c| matches!(c, Component::RootDir | Component::Normal(_)))
}

fn absent(e: Errno) -> bool {
    matches!(e, Errno::NOENT | Errno::NOTDIR | Errno::LOOP)
}

fn limit_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "desktop entry scan bound exceeded",
    )
}

// Start at / and open every caller-provided root component with O_NOFOLLOW.
// A path check followed by a normal path open would reintroduce a symlink race.
fn open_root(root: &Path) -> io::Result<Option<OwnedFd>> {
    let mut fd = fs::open("/", DIR_FLAGS, Mode::empty())?;
    for c in root.components() {
        if let Component::Normal(name) = c {
            let Some(child) = open_child(&fd, name, DIR_FLAGS)? else {
                return Ok(None);
            };
            fd = child;
        }
    }
    Ok(Some(fd))
}

fn open_child(fd: &OwnedFd, name: &OsStr, flags: OFlags) -> io::Result<Option<OwnedFd>> {
    match fs::openat(fd, name, flags, Mode::empty()) {
        Ok(child) => Ok(Some(child)),
        Err(e) if absent(e) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[derive(Default)]
struct Budget {
    entries: usize,
    bytes: u64,
}

struct Scan<'a> {
    settings: &'a NotificationSettings,
    already_resolved: &'a BTreeMap<String, DesktopEntry>,
    language: &'a str,
    root: &'a Path,
    budget: &'a mut Budget,
    candidates: BTreeMap<String, (PathBuf, DesktopEntry)>,
}

impl Scan<'_> {
    fn walk(&mut self, fd: &OwnedFd, relative: &Path, depth: usize) -> io::Result<()> {
        if depth > MAX_DEPTH {
            return Err(limit_error());
        }
        for result in Dir::read_from(fd)? {
            let item = result?;
            let name = OsStr::from_bytes(item.file_name().to_bytes());
            if matches!(name.to_str(), Some("." | "..")) {
                continue;
            }
            if self.budget.entries == MAX_ENTRIES {
                return Err(limit_error());
            }
            self.budget.entries += 1;
            let kind = if item.file_type() == FileType::Unknown {
                match fs::statat(fd, name, AtFlags::SYMLINK_NOFOLLOW) {
                    Ok(stat) => FileType::from_raw_mode(stat.st_mode),
                    Err(e) if absent(e) => continue,
                    Err(e) => return Err(e.into()),
                }
            } else {
                item.file_type()
            };
            let path = relative.join(name);
            match kind {
                FileType::Directory => {
                    if let Some(child) = open_child(fd, name, DIR_FLAGS)? {
                        self.walk(&child, &path, depth + 1)?;
                    }
                }
                FileType::RegularFile if path.extension() == Some(OsStr::new("desktop")) => {
                    self.candidate(fd, name, path)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn candidate(&mut self, fd: &OwnedFd, name: &OsStr, path: PathBuf) -> io::Result<()> {
        let Some(id) = path
            .to_str()
            .and_then(|p| p.strip_suffix(".desktop"))
            .map(|p| p.replace('/', "-"))
        else {
            return Ok(());
        };
        if id.is_empty()
            || !self.settings.applications.contains_key(&id)
            || self.already_resolved.contains_key(&id)
            || self.candidates.get(&id).is_some_and(|(p, _)| p <= &path)
        {
            return Ok(());
        }
        let Some(file_fd) = open_child(fd, name, FILE_FLAGS)? else {
            return Ok(());
        };
        // NONBLOCK + fstat prevents a concurrently replaced FIFO/device from
        // turning a desktop entry read into an unbounded block.
        let stat = fs::fstat(&file_fd)?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
            return Ok(());
        }
        let remaining = MAX_TOTAL_BYTES.saturating_sub(self.budget.bytes);
        let allowed = MAX_FILE_BYTES.min(remaining);
        if stat.st_size < 0 || stat.st_size as u64 > allowed {
            return Err(limit_error());
        }
        let mut bytes = Vec::new();
        File::from(file_fd)
            .take(allowed + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > allowed {
            return Err(limit_error());
        }
        self.budget.bytes += bytes.len() as u64;
        let Ok(contents) = std::str::from_utf8(&bytes) else {
            return Ok(());
        };
        let full_path = self.root.join(&path);
        if let Some(entry) = DesktopEntry::parse_in_language(
            &id,
            &full_path.to_string_lossy(),
            contents,
            self.language,
        ) {
            self.candidates.insert(id, (path, entry));
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "installed_apps_tests.rs"]
mod tests;

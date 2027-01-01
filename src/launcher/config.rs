// Copyright (c) 2026 Medusa OS contributors
// SPDX-License-Identifier: MIT
// Source: os-medusa/lawn-launcher 543924e46a8a50b5faa59fe6758534d07fefe81b, src/config.rs.
// Retain LICENSES/Medusa-MIT.txt; no production I/O before legacy writer handoff.
//! User-owned launcher state. The two providers share one layout and have
//! separate preferences; there is no selected-provider registry here.
//!
//! Directory locking and a byte/identity CAS serialize cooperative writers.
//! Reads, including preview reads, never create directories or files. This
//! cannot serialize a hostile same-UID process ignoring the advisory lock.
use super::model::{Folder, Layout};
use std::{
    collections::BTreeSet,
    env,
    ffi::{CStr, CString, OsStr},
    fs::{File, Permissions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, PermissionsExt},
        },
    },
    path::{Component, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use toml::{Table, Value};

// Exact existing selection/src/lib.rs constants for persisted filenames only.
pub const CLASSIC_ID: &str = "ru.medusium.lawn.Launcher.Classic";
pub const FULLSCREEN_ID: &str = "ru.medusium.lawn.Launcher.FullScreen";
pub const SHARED_ID: &str = "ru.medusium.lawn.Launcher";
const SHARED_FILE: &str = "ru.medusium.lawn.Launcher.toml";
const MAX_BYTES: u64 = 1024 * 1024;
const MAX_ITEMS: usize = 8192;
const MAX_LABEL_BYTES: usize = 4096;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Preferences {
    pub theme: ThemePreference,
}

#[derive(Clone, Debug)]
pub struct Paths {
    base: PathBuf,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub layout: Layout,
    base: PathBuf,
    directory: Option<Identity>,
    observed: Option<Observed>,
}

/// Detached, validated layout for one dormant Launcher installation. This
/// carries neither the codec's CAS snapshot nor a writer/handoff grant.
/// The default is an empty layout and performs no filesystem access.
#[derive(Default)]
pub struct StartupLayout(Layout);

impl StartupLayout {
    /// Consume this detached startup value as ordinary dormant model data.
    /// No CAS snapshot, writer permission or host/session authority is
    /// recovered by this transfer.
    pub fn into_layout(self) -> Layout {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity {
    dev: u64,
    ino: u64,
}
impl Identity {
    fn of(file: &File) -> io::Result<Self> {
        let m = file.metadata()?;
        Ok(Self {
            dev: m.dev(),
            ino: m.ino(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    id: Identity,
    mode: u32,
    uid: u32,
    gid: u32,
    links: u64,
    size: u64,
    mtime: i64,
    mtime_ns: i64,
    ctime: i64,
    ctime_ns: i64,
}
impl Stamp {
    fn read(file: &File) -> io::Result<Self> {
        let m = file.metadata()?;
        // O_PATH descriptors let us establish an ordinary file before any read.
        if !m.is_file()
            || m.nlink() != 1
            || m.uid() != uid()
            || m.mode() & 0o7133 != 0
            || m.size() > MAX_BYTES
        {
            return Err(invalid(
                "config file must be a bounded, regular, singly-linked user-owned file without write access for others",
            ));
        }
        Ok(Self {
            id: Identity {
                dev: m.dev(),
                ino: m.ino(),
            },
            mode: m.mode(),
            uid: m.uid(),
            gid: m.gid(),
            links: m.nlink(),
            size: m.size(),
            mtime: m.mtime(),
            mtime_ns: m.mtime_nsec(),
            ctime: m.ctime(),
            ctime_ns: m.ctime_nsec(),
        })
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Observed {
    stamp: Stamp,
    bytes: Vec<u8>,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn stale(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, message)
}
fn uncertain(message: &str, error: io::Error) -> io::Error {
    io::Error::other(format!("{message}; reload layout before retrying: {error}"))
}
fn uid() -> u32 {
    // SAFETY: geteuid has no pointer arguments.
    unsafe { libc::geteuid() }
}
fn c_name(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes()).map_err(|_| invalid("NUL in configuration path"))
}
fn open_at(dir: &File, name: &CStr, flags: libc::c_int, mode: libc::mode_t) -> io::Result<File> {
    // SAFETY: the directory descriptor and NUL-terminated component are live;
    // a successful openat creates a new owned descriptor.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags, mode) };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: fd is the new owned descriptor returned by openat.
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}
fn open_dir_at(dir: &File, name: &CStr) -> io::Result<File> {
    open_at(
        dir,
        name,
        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        0,
    )
}
fn check_private_dir(dir: &File) -> io::Result<()> {
    let m = dir.metadata()?;
    if !m.is_dir() || m.uid() != uid() || m.mode() & 0o022 != 0 {
        Err(invalid(
            "configuration directory must be user-owned and not writable by other users",
        ))
    } else {
        Ok(())
    }
}
fn make_dir_at(parent: &File, name: &CStr) -> io::Result<()> {
    check_private_dir(parent)?;
    // SAFETY: live directory fd and C string; mkdirat only addresses this component.
    if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::AlreadyExists {
            return Err(err);
        }
    } else {
        parent.sync_all()?;
    }
    Ok(())
}
fn open_named_dir(parent: &File, name: &OsStr, create: bool) -> io::Result<Option<File>> {
    let name = c_name(name)?;
    match open_dir_at(parent, &name) {
        Ok(file) => Ok(Some(file)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            if !create {
                return Ok(None);
            }
            make_dir_at(parent, &name)?;
            open_dir_at(parent, &name).map(Some)
        }
        Err(err) => Err(err),
    }
}
struct DirectoryLock<'a>(&'a File);
impl Drop for DirectoryLock<'_> {
    fn drop(&mut self) {
        // flock is tied to an open-file description which can survive close
        // briefly in a forked child. Release explicitly before closing ours.
        // SAFETY: the borrowed directory FD is live for this guard.
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}
fn lock(dir: &File, exclusive: bool) -> io::Result<DirectoryLock<'_>> {
    // LOCK_NB prevents an unresponsive peer from hanging the UI. The advisory
    // lock lives on this directory FD; no attacker-controlled lockfile.
    let operation = (if exclusive {
        libc::LOCK_EX
    } else {
        libc::LOCK_SH
    }) | libc::LOCK_NB;
    // SAFETY: live descriptor, valid flock operation flags.
    if unsafe { libc::flock(dir.as_raw_fd(), operation) } == 0 {
        Ok(DirectoryLock(dir))
    } else {
        Err(io::Error::last_os_error())
    }
}
fn named_file(dir: &File, name: &CStr) -> io::Result<Option<File>> {
    match open_at(
        dir,
        name,
        libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        0,
    ) {
        Ok(file) => {
            Stamp::read(&file)?;
            Ok(Some(file))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}
fn observe(dir: &File, name: &CStr) -> io::Result<Option<Observed>> {
    let Some(path_fd) = named_file(dir, name)? else {
        return Ok(None);
    };
    let before = Stamp::read(&path_fd)?;
    // Reopen the pinned regular inode, not a potentially replaced path.
    let mut file = File::open(format!("/proc/self/fd/{}", path_fd.as_raw_fd()))?;
    if Stamp::read(&file)? != before {
        return Err(stale("configuration file changed before reading"));
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    let after = Stamp::read(&file)?;
    if bytes.len() as u64 != before.size
        || after != before
        || named_file(dir, name)?
            .map(|f| Stamp::read(&f))
            .transpose()?
            != Some(before)
    {
        return Err(stale("configuration file changed while reading"));
    }
    Ok(Some(Observed {
        stamp: before,
        bytes,
    }))
}
fn check_named(dir: &File, name: &CStr, expected: Option<Stamp>) -> io::Result<()> {
    if named_file(dir, name)?
        .map(|f| Stamp::read(&f))
        .transpose()?
        != expected
    {
        return Err(stale("configuration file name changed"));
    }
    Ok(())
}

impl Paths {
    /// Implements XDG Base Directory fallback; a relative XDG_CONFIG_HOME is ignored.
    pub fn from_env() -> io::Result<Self> {
        let absolute = |key: &str| {
            env::var_os(key)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let base = absolute("XDG_CONFIG_HOME")
            .or_else(|| absolute("HOME").map(|home| home.join(".config")))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "no absolute XDG_CONFIG_HOME or HOME",
                )
            })?;
        Self::new(base)
    }

    pub fn new(config_home: PathBuf) -> io::Result<Self> {
        if !config_home.is_absolute()
            || config_home
                .components()
                .any(|part| matches!(part, Component::ParentDir | Component::Prefix(_)))
        {
            return Err(invalid(
                "configuration home must be absolute without parent traversal",
            ));
        }
        // Normalize only lexical separators/current-directory segments. Do not
        // resolve symlinks: every actual directory component uses O_NOFOLLOW.
        Ok(Self {
            base: config_home.components().collect(),
        })
    }

    pub fn provider_path(&self, id: &str) -> io::Result<PathBuf> {
        Ok(self.base.join("medusium").join(provider_file(id)?))
    }

    pub fn shared_path(&self) -> PathBuf {
        self.base.join("medusium").join(SHARED_FILE)
    }

    fn open_directory(&self, create: bool) -> io::Result<Option<File>> {
        let mut parent = File::open("/")?;
        for part in self.base.components() {
            match part {
                Component::RootDir | Component::CurDir => continue,
                Component::Normal(component) => {
                    let Some(next) = open_named_dir(&parent, component, create)? else {
                        return Ok(None);
                    };
                    parent = next;
                }
                _ => return Err(invalid("invalid configuration path component")),
            }
        }
        check_private_dir(&parent)?;
        let Some(directory) = open_named_dir(&parent, OsStr::new("medusium"), create)? else {
            return Ok(None);
        };
        check_private_dir(&directory)?;
        Ok(Some(directory))
    }

    fn check_binding(&self, dir: &File) -> io::Result<()> {
        let named = self
            .open_directory(false)?
            .ok_or_else(|| stale("configuration directory disappeared"))?;
        if Identity::of(&named)? != Identity::of(dir)? {
            return Err(stale("configuration directory changed"));
        }
        Ok(())
    }

    pub fn load_layout(&self) -> io::Result<Snapshot> {
        let Some(dir) = self.open_directory(false)? else {
            return Ok(Snapshot {
                layout: Layout::default(),
                base: self.base.clone(),
                directory: None,
                observed: None,
            });
        };
        let _lock = lock(&dir, false)?;
        let name = c_name(OsStr::new(SHARED_FILE))?;
        let observed = observe(&dir, &name)?;
        let layout = observed
            .as_ref()
            .map(|value| decode_layout(&value.bytes))
            .transpose()?
            .unwrap_or_default();
        self.check_binding(&dir)?;
        check_named(&dir, &name, observed.as_ref().map(|o| o.stamp))?;
        Ok(Snapshot {
            layout,
            base: self.base.clone(),
            directory: Some(Identity::of(&dir)?),
            observed,
        })
    }

    /// Read from an explicitly supplied configuration home using exactly the
    /// existing layout codec and validation. Missing data is a default
    /// layout; malformed or otherwise unavailable data remains an error.
    /// No preferences, ambient environment lookup, migration or write.
    pub fn load_startup_layout(&self) -> io::Result<StartupLayout> {
        self.load_layout()
            .map(|snapshot| StartupLayout(snapshot.layout))
    }

    pub fn load_preferences(&self, id: &str) -> io::Result<Preferences> {
        let name = c_name(OsStr::new(provider_file(id)?))?;
        let Some(dir) = self.open_directory(false)? else {
            return Ok(Preferences::default());
        };
        let _lock = lock(&dir, false)?;
        let observed = observe(&dir, &name)?;
        let value = observed
            .as_ref()
            .map(|value| decode_preferences(&value.bytes))
            .transpose()?
            .unwrap_or_default();
        self.check_binding(&dir)?;
        check_named(&dir, &name, observed.as_ref().map(|o| o.stamp))?;
        Ok(value)
    }

    /// CAS under a directory flock, with an atomic same-directory replacement.
    /// A stale/contended snapshot reports WouldBlock; a malformed existing state
    /// is rejected, not reset. Any observed post-rename failure requires reload.
    pub fn save_layout(&self, expected: &Snapshot, new: &Layout) -> io::Result<Snapshot> {
        if expected.base != self.base {
            return Err(invalid("snapshot belongs to another configuration home"));
        }
        let bytes = encode_layout(new)?;
        // Snapshot.layout is exposed for display/mutation by consumers; only
        // the pinned original bytes determine the expected old state.
        let old_layout = expected
            .observed
            .as_ref()
            .map(|o| decode_layout(&o.bytes))
            .transpose()?
            .unwrap_or_default();
        let no_op = &old_layout == new;
        let Some(dir) = self.open_directory(!no_op)? else {
            if expected.directory.is_some() || expected.observed.is_some() {
                return Err(stale("configuration directory disappeared"));
            }
            return Ok(Snapshot {
                layout: new.clone(),
                base: self.base.clone(),
                directory: None,
                observed: None,
            });
        };
        let _lock = lock(&dir, true)?;
        self.check_binding(&dir)?;
        let directory = Identity::of(&dir)?;
        if expected.directory.is_some_and(|id| id != directory) {
            return Err(stale("configuration directory changed since load"));
        }
        let name = c_name(OsStr::new(SHARED_FILE))?;
        let old = observe(&dir, &name)?;
        if old != expected.observed {
            return Err(stale("shared launcher layout changed since load"));
        }
        if no_op {
            self.check_binding(&dir)?;
            check_named(&dir, &name, old.as_ref().map(|o| o.stamp))?;
            return Ok(Snapshot {
                layout: new.clone(),
                base: self.base.clone(),
                directory: Some(directory),
                observed: old,
            });
        }

        let mut temp = Temp::create(&dir)?;
        temp.file.set_permissions(Permissions::from_mode(0o600))?;
        temp.file.write_all(&bytes)?;
        temp.file.sync_all()?;
        let prepared = Stamp::read(&temp.file)?;
        if prepared.mode & 0o777 != 0o600
            || prepared.size != bytes.len() as u64
            || observe(&dir, &temp.name)?
                != Some(Observed {
                    stamp: prepared,
                    bytes: bytes.clone(),
                })
        {
            return Err(stale("temporary layout changed before commit"));
        }

        // Repeat the complete old observation just before publication. The
        // advisory lock prevents another participating provider from updating
        // between these checks and the rename.
        if observe(&dir, &name)? != old {
            return Err(stale("shared launcher layout changed before commit"));
        }
        self.check_binding(&dir)?;
        check_named(&dir, &name, old.as_ref().map(|o| o.stamp))?;
        check_named(&dir, &temp.name, Some(prepared))?;
        let replaced = if old.is_none() {
            // SAFETY: live parent descriptor and C strings, fixed one-component
            // names. RENAME_NOREPLACE closes the absent-destination race.
            unsafe {
                libc::renameat2(
                    dir.as_raw_fd(),
                    temp.name.as_ptr(),
                    dir.as_raw_fd(),
                    name.as_ptr(),
                    libc::RENAME_NOREPLACE,
                )
            }
        } else {
            // SAFETY: same descriptor-relative fixed directory and live C strings.
            unsafe {
                libc::renameat(
                    dir.as_raw_fd(),
                    temp.name.as_ptr(),
                    dir.as_raw_fd(),
                    name.as_ptr(),
                )
            }
        };
        if replaced != 0 {
            let err = io::Error::last_os_error();
            // Only report a normal rejected transaction when the old state is
            // provably still on the destination and our temp remains named.
            let still_old = observe(&dir, &name).is_ok_and(|o| o == old);
            let still_temp = named_file(&dir, &temp.name)
                .ok()
                .flatten()
                .and_then(|f| Stamp::read(&f).ok())
                .is_some_and(|s| s.id == prepared.id);
            if still_old && still_temp && self.check_binding(&dir).is_ok() {
                return Err(err);
            }
            return Err(uncertain("layout rename outcome is unknown", err));
        }
        temp.published = true;
        dir.sync_all()
            .map_err(|e| uncertain("layout replacement performed, durability unknown", e))?;
        let observed = observe(&dir, &name)
            .map_err(|e| uncertain("layout replacement performed, visible state unknown", e))?;
        let actual = observed.as_ref().ok_or_else(|| {
            uncertain(
                "layout replacement performed, visible state unknown",
                stale("destination missing"),
            )
        })?;
        // rename can alter ctime. Verify named inode and exact bytes, not the
        // pre-rename ctime value, then re-open the configured directory name.
        if actual.stamp.id != prepared.id
            || actual.bytes != bytes
            || actual.stamp.mode & 0o777 != 0o600
        {
            return Err(uncertain(
                "layout replacement performed, visible state unknown",
                stale("destination changed"),
            ));
        }
        self.check_binding(&dir)
            .map_err(|e| uncertain("layout replacement performed, visible state unknown", e))?;
        check_named(&dir, &name, Some(actual.stamp))
            .map_err(|e| uncertain("layout replacement performed, visible state unknown", e))?;
        Ok(Snapshot {
            layout: new.clone(),
            base: self.base.clone(),
            directory: Some(directory),
            observed,
        })
    }
}

struct Temp<'a> {
    dir: &'a File,
    name: CString,
    file: File,
    published: bool,
}
impl<'a> Temp<'a> {
    fn create(dir: &'a File) -> io::Result<Self> {
        for _ in 0..32 {
            let name = CString::new(format!(
                ".lawn-launcher-{}-{}.tmp",
                std::process::id(),
                NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
            ))
            .unwrap();
            match open_at(
                dir,
                &name,
                libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            ) {
                Ok(file) => {
                    return Ok(Self {
                        dir,
                        name,
                        file,
                        published: false,
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "cannot create unique launcher state temporary file",
        ))
    }
}
impl Drop for Temp<'_> {
    fn drop(&mut self) {
        if self.published {
            return;
        }
        // Never unlink a foreign replacement at our temporary name.
        let pinned = Identity::of(&self.file).ok();
        let named = named_file(self.dir, &self.name)
            .ok()
            .flatten()
            .and_then(|f| Identity::of(&f).ok());
        if pinned.is_some() && pinned == named {
            // SAFETY: live parent directory and own still-named temporary file.
            let _ = unsafe { libc::unlinkat(self.dir.as_raw_fd(), self.name.as_ptr(), 0) };
        }
    }
}

fn provider_file(id: &str) -> io::Result<&'static str> {
    match id {
        CLASSIC_ID => Ok("ru.medusium.lawn.Launcher.Classic.toml"),
        FULLSCREEN_ID => Ok("ru.medusium.lawn.Launcher.FullScreen.toml"),
        _ => Err(invalid("unknown launcher provider ID")),
    }
}

fn parse_table(bytes: &[u8]) -> io::Result<Table> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid("configuration file too large"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| invalid("configuration is not UTF-8"))?;
    toml::from_str::<Table>(text).map_err(|_| invalid("malformed launcher TOML"))
}
fn schema(table: &mut Table) -> io::Result<()> {
    if table.remove("schema") == Some(Value::Integer(1)) {
        Ok(())
    } else {
        Err(invalid(
            "unsupported or missing launcher config schema (expected 1)",
        ))
    }
}
fn finish(table: Table) -> io::Result<()> {
    if table.is_empty() {
        Ok(())
    } else {
        Err(invalid("unrecognized launcher config fields"))
    }
}
fn decode_preferences(bytes: &[u8]) -> io::Result<Preferences> {
    let mut table = parse_table(bytes)?;
    schema(&mut table)?;
    let theme = match table.remove("theme") {
        None => ThemePreference::System,
        Some(Value::String(s)) => match s.as_str() {
            "system" => ThemePreference::System,
            "light" => ThemePreference::Light,
            "dark" => ThemePreference::Dark,
            _ => return Err(invalid("theme must be system, light or dark")),
        },
        _ => return Err(invalid("theme must be a TOML string")),
    };
    finish(table)?;
    Ok(Preferences { theme })
}
fn label_ok(s: &str) -> bool {
    s.len() <= MAX_LABEL_BYTES && !s.chars().any(char::is_control)
}
fn text_ok(s: &str) -> bool {
    !s.is_empty() && label_ok(s)
}
fn string(table: &mut Table, field: &str) -> io::Result<String> {
    match table.remove(field) {
        Some(Value::String(s)) if text_ok(&s) => Ok(s),
        _ => Err(invalid("invalid launcher string")),
    }
}
fn strings(table: &mut Table, field: &str) -> io::Result<Vec<String>> {
    let Some(Value::Array(values)) = table.remove(field) else {
        return Err(invalid("missing or invalid launcher list"));
    };
    if values.len() > MAX_ITEMS {
        return Err(invalid("launcher list exceeds limit"));
    }
    values
        .into_iter()
        .map(|value| match value {
            Value::String(s) if text_ok(&s) => Ok(s),
            _ => Err(invalid("invalid launcher list item")),
        })
        .collect()
}
fn decode_layout(bytes: &[u8]) -> io::Result<Layout> {
    let mut table = parse_table(bytes)?;
    schema(&mut table)?;
    let initialized = table
        .remove("initialized")
        .and_then(|v| v.as_bool())
        .ok_or_else(|| invalid("missing or invalid initialized flag"))?;
    let order = strings(&mut table, "order")?;
    let favorites = strings(&mut table, "favorites")?;
    let known = strings(&mut table, "known")?;
    let new_installed = strings(&mut table, "new_installed")?;
    let Some(Value::Array(values)) = table.remove("folders") else {
        return Err(invalid("missing or invalid folders"));
    };
    if values.len() > MAX_ITEMS {
        return Err(invalid("too many folders"));
    }
    let folders = values
        .into_iter()
        .map(|value| {
            let Value::Table(mut fields) = value else {
                return Err(invalid("invalid folder table"));
            };
            let id = string(&mut fields, "id")?;
            let name = match fields.remove("name") {
                Some(Value::String(value)) if label_ok(&value) => value,
                _ => return Err(invalid("invalid folder name")),
            };
            let children = strings(&mut fields, "children")?;
            finish(fields)?;
            Ok(Folder { id, name, children })
        })
        .collect::<io::Result<Vec<_>>>()?;
    finish(table)?;
    let layout = Layout {
        initialized,
        order,
        folders,
        favorites,
        known,
        new_installed,
    };
    validate_layout(&layout)?;
    Ok(layout)
}
fn folder_id(id: &str) -> bool {
    id.strip_prefix("folder:").is_some_and(|part| {
        part.parse::<u64>()
            .is_ok_and(|n| n > 0 && part == n.to_string())
    })
}
fn unique_list(items: &[String]) -> bool {
    items.len() <= MAX_ITEMS
        && items.iter().all(|s| text_ok(s))
        && items.iter().collect::<BTreeSet<_>>().len() == items.len()
}
fn validate_layout(layout: &Layout) -> io::Result<()> {
    if !unique_list(&layout.order)
        || !unique_list(&layout.favorites)
        || !unique_list(&layout.known)
        || !unique_list(&layout.new_installed)
        || layout.folders.len() > MAX_ITEMS
    {
        return Err(invalid("invalid or duplicated layout identifiers"));
    }
    // Bound in-memory input as well as the on-disk parser. Do not serialize a
    // pathological aggregate of individually valid lists.
    let mut aggregate_items = 0usize;
    let mut aggregate_bytes = 0usize;
    for item in layout
        .order
        .iter()
        .chain(&layout.favorites)
        .chain(&layout.known)
        .chain(&layout.new_installed)
        .chain(
            layout
                .folders
                .iter()
                .flat_map(|f| [&f.id, &f.name].into_iter().chain(&f.children)),
        )
    {
        aggregate_items = aggregate_items.saturating_add(1);
        aggregate_bytes = aggregate_bytes.saturating_add(item.len());
        if aggregate_items > MAX_ITEMS * 6 || aggregate_bytes > MAX_BYTES as usize {
            return Err(invalid("launcher layout aggregate exceeds limit"));
        }
    }
    let roots: BTreeSet<&str> = layout.order.iter().map(String::as_str).collect();
    let mut folder_ids = BTreeSet::new();
    let mut children = BTreeSet::new();
    for folder in &layout.folders {
        if !text_ok(&folder.id)
            || !folder_id(&folder.id)
            || !label_ok(&folder.name)
            || !folder_ids.insert(folder.id.as_str())
            || !roots.contains(folder.id.as_str())
            || !unique_list(&folder.children)
        {
            return Err(invalid("invalid or duplicated folder"));
        }
        for id in &folder.children {
            if id.starts_with("folder:")
                || roots.contains(id.as_str())
                || !children.insert(id.as_str())
            {
                return Err(invalid("nested folder or duplicate app placement"));
            }
        }
    }
    if roots
        .iter()
        .any(|id| id.starts_with("folder:") && !folder_ids.contains(id))
    {
        return Err(invalid("unknown folder in root order"));
    }
    if [&layout.favorites, &layout.known, &layout.new_installed]
        .iter()
        .any(|items| items.iter().any(|id| id.starts_with("folder:")))
    {
        return Err(invalid("folder in app-only list"));
    }
    Ok(())
}
fn array(items: &[String]) -> Value {
    Value::Array(items.iter().cloned().map(Value::String).collect())
}
fn encode_layout(layout: &Layout) -> io::Result<Vec<u8>> {
    validate_layout(layout)?;
    let mut t = Table::new();
    t.insert("schema".into(), Value::Integer(1));
    t.insert("initialized".into(), Value::Boolean(layout.initialized));
    t.insert("order".into(), array(&layout.order));
    t.insert("favorites".into(), array(&layout.favorites));
    t.insert("known".into(), array(&layout.known));
    t.insert("new_installed".into(), array(&layout.new_installed));
    t.insert(
        "folders".into(),
        Value::Array(
            layout
                .folders
                .iter()
                .map(|folder| {
                    let mut f = Table::new();
                    f.insert("id".into(), Value::String(folder.id.clone()));
                    f.insert("name".into(), Value::String(folder.name.clone()));
                    f.insert("children".into(), array(&folder.children));
                    Value::Table(f)
                })
                .collect(),
        ),
    );
    let encoded = toml::to_string(&t)
        .map_err(|_| invalid("cannot serialize launcher layout"))?
        .into_bytes();
    if encoded.len() as u64 > MAX_BYTES {
        return Err(invalid("launcher layout exceeds byte limit"));
    }
    Ok(encoded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::{
        fs,
        os::unix::fs::symlink,
        sync::{Arc, Barrier},
        thread,
    };

    struct Fixture {
        root: PathBuf,
        paths: Paths,
    }
    impl Fixture {
        fn new() -> Self {
            let root = env::temp_dir().join(format!(
                "lawn-config-test-{}-{}",
                std::process::id(),
                NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            fs::set_permissions(&root, Permissions::from_mode(0o700)).unwrap();
            let paths = Paths::new(root.join("xdg")).unwrap();
            Self { root, paths }
        }

        fn directory(&self) -> PathBuf {
            self.paths.shared_path().parent().unwrap().to_owned()
        }

        fn put(&self, path: &Path, bytes: &[u8]) {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
            fs::set_permissions(path, Permissions::from_mode(0o600)).unwrap();
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn layout() -> Layout {
        Layout {
            initialized: true,
            order: vec![
                "z.desktop".into(),
                "folder:1".into(),
                "missing.desktop".into(),
            ],
            folders: vec![Folder {
                id: "folder:1".into(),
                name: "музыка \"ёлка\" \\".into(),
                children: vec!["a.desktop".into(), "gone.desktop".into()],
            }],
            favorites: vec!["gone.desktop".into(), "z.desktop".into()],
            known: vec![
                "a.desktop".into(),
                "z.desktop".into(),
                "gone.desktop".into(),
            ],
            new_installed: vec!["gone.desktop".into()],
        }
    }

    #[test]
    fn paths_distinct_and_defaults_read_only() {
        let f = Fixture::new();
        assert_eq!(
            f.paths.shared_path(),
            f.root.join("xdg/medusium/ru.medusium.lawn.Launcher.toml")
        );
        assert_eq!(
            f.paths.provider_path(CLASSIC_ID).unwrap(),
            f.root
                .join("xdg/medusium/ru.medusium.lawn.Launcher.Classic.toml")
        );
        assert_eq!(
            f.paths.provider_path(FULLSCREEN_ID).unwrap(),
            f.root
                .join("xdg/medusium/ru.medusium.lawn.Launcher.FullScreen.toml")
        );
        assert!(f.paths.provider_path("../other").is_err());
        assert!(Paths::new(PathBuf::from("relative")).is_err());
        assert!(Paths::new(f.root.join("../bad")).is_err());
        let prior = f.paths.load_layout().unwrap();
        assert_eq!(prior.layout, Layout::default());
        assert_eq!(
            f.paths.load_preferences(CLASSIC_ID).unwrap(),
            Preferences::default()
        );
        assert_eq!(
            f.paths.load_preferences(FULLSCREEN_ID).unwrap(),
            Preferences::default()
        );
        assert!(!f.root.join("xdg").exists());
        let unchanged = f.paths.save_layout(&prior, &prior.layout).unwrap();
        assert_eq!(unchanged.layout, Layout::default());
        assert!(!f.root.join("xdg").exists());
    }

    #[test]
    fn actual_round_trip_opaque_order_folders_badges_and_private_mode() {
        let f = Fixture::new();
        let mut state = layout();
        let prior = f.paths.load_layout().unwrap();
        let committed = f.paths.save_layout(&prior, &state).unwrap();
        assert_eq!(committed.layout, state);
        assert_eq!(f.paths.load_layout().unwrap().layout, state);
        let file = f.paths.shared_path();
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(f.directory()).unwrap().mode() & 0o777, 0o700);
        assert_eq!(fs::read_dir(f.directory()).unwrap().count(), 1);

        state.folders[0].name.clear(); // exact source permits empty folder labels
        let updated = f.paths.save_layout(&committed, &state).unwrap();
        assert_eq!(updated.layout, state);
        assert_eq!(f.paths.load_layout().unwrap().layout, state);
        assert_eq!(fs::read_dir(f.directory()).unwrap().count(), 1);
        assert!(!f.paths.provider_path(CLASSIC_ID).unwrap().exists());
        assert!(!f.paths.provider_path(FULLSCREEN_ID).unwrap().exists());
    }

    #[test]
    fn preloaded_startup_layout_preserves_canonical_dormant_state() {
        use crate::launcher::launch::{ContextPin, Launcher, ViewPin};

        let f = Fixture::new();
        // The existing compatibility fixture lacks a dormant root in known.
        // Make this one canonical before checking exact restoration.
        let mut expected = layout();
        expected.known.push("missing.desktop".into());
        let bytes = encode_layout(&expected).unwrap();
        f.put(&f.paths.shared_path(), &bytes);
        let preloaded = f.paths.load_startup_layout().unwrap();
        let mut launcher = Launcher::new(preloaded.into_layout());
        assert_eq!(launcher.model().layout(), &expected);
        assert!(!launcher.has_catalog());
        assert!(!launcher.is_busy());
        assert!(launcher.model().visible_rows().is_empty());
        // A plausible but unobserved local view pin provides no launch
        // permission; do not initialize a real/fake host context here.
        let pin = ViewPin {
            context: ContextPin {
                authority: 1,
                session: 1,
                output: 1,
            },
            context_revision: 1,
            catalog: 1,
            frame: 1,
        };
        assert!(!launcher.presented(pin, vec!["z.desktop".into()]));
        assert!(launcher.request_launch(pin, "z.desktop").is_none());
        assert_eq!(fs::read(f.paths.shared_path()).unwrap(), bytes);
        assert_eq!(fs::read_dir(f.directory()).unwrap().count(), 1);
    }

    #[test]
    fn startup_layout_missing_is_default_but_malformed_is_not_reset() {
        let f = Fixture::new();
        assert_eq!(
            f.paths.load_startup_layout().unwrap().into_layout(),
            Layout::default()
        );
        assert!(!f.root.join("xdg").exists());
        let bad = b"schema = 1\ninitialized = true\norder = ['duplicate', 'duplicate']\n";
        f.put(&f.paths.shared_path(), bad);
        assert_eq!(
            f.paths.load_startup_layout().err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(fs::read(f.paths.shared_path()).unwrap(), bad);
        assert_eq!(fs::read_dir(f.directory()).unwrap().count(), 1);
    }

    #[test]
    fn startup_layout_preserves_existing_legacy_model_normalization() {
        let f = Fixture::new();
        // Old validated files may omit a dormant root from their known list.
        let raw = layout();
        let bytes = encode_layout(&raw).unwrap();
        f.put(&f.paths.shared_path(), &bytes);
        assert_eq!(f.paths.load_layout().unwrap().layout, raw);
        let startup = f.paths.load_startup_layout().unwrap();
        let launcher = crate::launcher::launch::Launcher::new(startup.into_layout());
        let mut normalized = raw;
        normalized.known.push("missing.desktop".into());
        assert_eq!(launcher.model().layout(), &normalized);
        assert!(!launcher.has_catalog());
        assert_eq!(fs::read(f.paths.shared_path()).unwrap(), bytes);
    }

    #[test]
    fn provider_theme_is_independent_and_invalid_preference_rejected() {
        let f = Fixture::new();
        let classic = f.paths.provider_path(CLASSIC_ID).unwrap();
        let fullscreen = f.paths.provider_path(FULLSCREEN_ID).unwrap();
        f.put(&classic, b"schema = 1\ntheme = 'light'\n");
        f.put(&fullscreen, b"schema = 1\ntheme = 'dark'\n");
        assert_eq!(
            f.paths.load_preferences(CLASSIC_ID).unwrap().theme,
            ThemePreference::Light
        );
        assert_eq!(
            f.paths.load_preferences(FULLSCREEN_ID).unwrap().theme,
            ThemePreference::Dark
        );
        assert!(!f.paths.shared_path().exists());
        for invalid in [
            b"schema = 1\ntheme = 'unknown'".as_slice(),
            b"theme='system'",
            b"schema=2\ntheme='system'",
            b"schema=1\nextra=true",
            b"schema=1\ntheme=123",
        ] {
            f.put(&classic, invalid);
            assert!(f.paths.load_preferences(CLASSIC_ID).is_err());
            assert_eq!(fs::read(&classic).unwrap(), invalid);
            assert_eq!(
                f.paths.load_preferences(FULLSCREEN_ID).unwrap().theme,
                ThemePreference::Dark
            );
        }
        f.put(&classic, b"schema=1\n");
        assert_eq!(
            f.paths.load_preferences(CLASSIC_ID).unwrap(),
            Preferences::default()
        );
    }

    #[test]
    fn exact_noop_keeps_inode_mtime_and_bytes() {
        let f = Fixture::new();
        let state = layout();
        let prior = f.paths.load_layout().unwrap();
        let mut committed = f.paths.save_layout(&prior, &state).unwrap();
        let p = f.paths.shared_path();
        let old_bytes = fs::read(&p).unwrap();
        let old_md = fs::metadata(&p).unwrap();
        committed.layout.order.clear(); // exposed copy cannot spoof original CAS
        let actual = f.paths.save_layout(&committed, &state).unwrap();
        assert_eq!(actual.layout, state);
        let new_md = fs::metadata(&p).unwrap();
        assert_eq!(
            (old_md.ino(), old_md.mtime(), old_md.mtime_nsec()),
            (new_md.ino(), new_md.mtime(), new_md.mtime_nsec())
        );
        assert_eq!(old_bytes, fs::read(&p).unwrap());
    }

    #[test]
    fn stale_snapshot_never_overwrites_another_provider() {
        let f = Fixture::new();
        let classic = f.paths.load_layout().unwrap();
        let fullscreen = f.paths.load_layout().unwrap();
        let first = f.paths.save_layout(&classic, &layout()).unwrap();
        let mut other = layout();
        other.order.reverse();
        let rejected = f.paths.save_layout(&fullscreen, &other).unwrap_err();
        assert_eq!(rejected.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(f.paths.load_layout().unwrap().layout, first.layout);
        assert_eq!(fs::read_dir(f.directory()).unwrap().count(), 1);
    }

    #[test]
    fn actual_two_concurrent_writers_only_one_wins() {
        let f = Fixture::new();
        let initial = f.paths.load_layout().unwrap();
        f.paths.save_layout(&initial, &layout()).unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let mut handles = Vec::new();
        for id in ["one.desktop", "two.desktop"] {
            let paths = f.paths.clone();
            let old = paths.load_layout().unwrap();
            let barrier = barrier.clone();
            handles.push(thread::spawn(move || {
                let mut next = old.layout.clone();
                next.favorites.push(id.into());
                barrier.wait();
                paths.save_layout(&old, &next).map(|p| p.layout)
            }));
        }
        let results: Vec<_> = handles.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert!(
            results
                .iter()
                .filter_map(|r| r.as_ref().err())
                .all(|e| e.kind() == io::ErrorKind::WouldBlock)
        );
        let winner = results.into_iter().find_map(Result::ok).unwrap();
        assert_eq!(f.paths.load_layout().unwrap().layout, winner);
        assert_eq!(fs::read_dir(f.directory()).unwrap().count(), 1);
    }

    #[test]
    fn malformed_existing_state_and_unknown_fields_do_not_reset() {
        let f = Fixture::new();
        let before = f.paths.load_layout().unwrap();
        let p = f.paths.shared_path();
        let invalids = [b"malformed [{".as_slice(), b"schema=2", b"schema=1\ninitialized=true", b"schema=1\ninitialized=true\norder=[]\nfavorites=[]\nknown=[]\nnew_installed=[]\nfolders=[]\nother=1"];
        for bad in invalids {
            f.put(&p, bad);
            assert!(f.paths.load_layout().is_err());
            assert!(f.paths.save_layout(&before, &layout()).is_err());
            assert_eq!(fs::read(&p).unwrap(), bad);
            assert_eq!(fs::read_dir(f.directory()).unwrap().count(), 1);
        }
    }

    #[test]
    fn rejects_structural_duplicates_dangling_root_and_nested_folder() {
        let mut bad = layout();
        bad.order.push("a.desktop".into());
        assert!(encode_layout(&bad).is_err());
        let mut bad = layout();
        bad.order.push("folder:2".into());
        assert!(encode_layout(&bad).is_err());
        let mut bad = layout();
        bad.folders[0].children.push("folder:1".into());
        assert!(encode_layout(&bad).is_err());
        let mut bad = layout();
        bad.favorites.push("gone.desktop".into());
        assert!(encode_layout(&bad).is_err());
        let mut bad = layout();
        bad.order.retain(|x| x != "folder:1");
        assert!(encode_layout(&bad).is_err());
        let mut bad = layout();
        bad.folders[0].id = "folder:zero".into();
        bad.order[1] = "folder:zero".into();
        assert!(encode_layout(&bad).is_err());
    }

    #[test]
    fn symlink_hardlink_and_unsafe_directory_are_never_followed() {
        let f = Fixture::new();
        let before = f.paths.load_layout().unwrap();
        let p = f.paths.shared_path();
        let target = f.root.join("sentinel");
        let bytes = encode_layout(&layout()).unwrap();
        f.put(&target, &bytes);
        fs::create_dir_all(f.directory()).unwrap();
        symlink(&target, &p).unwrap();
        assert!(f.paths.load_layout().is_err());
        assert!(f.paths.save_layout(&before, &layout()).is_err());
        assert_eq!(fs::read(&target).unwrap(), bytes);
        fs::remove_file(&p).unwrap();
        fs::hard_link(&target, &p).unwrap();
        assert!(f.paths.load_layout().is_err());
        assert!(f.paths.save_layout(&before, &layout()).is_err());
        assert_eq!(fs::read(&target).unwrap(), bytes);
        fs::remove_file(&p).unwrap();
        fs::remove_dir(f.directory()).unwrap();
        symlink(&f.root, f.directory()).unwrap();
        assert!(f.paths.load_layout().is_err());
        assert!(f.paths.save_layout(&before, &layout()).is_err());
        assert_eq!(fs::read(&target).unwrap(), bytes);
        fs::remove_file(f.directory()).unwrap();
        fs::create_dir(f.directory()).unwrap();
        fs::set_permissions(f.directory(), Permissions::from_mode(0o777)).unwrap();
        assert!(f.paths.load_layout().is_err());
    }

    #[test]
    fn oversized_special_and_world_writable_files_rejected_before_body_read() {
        let f = Fixture::new();
        let p = f.paths.shared_path();
        f.put(&p, b"x");
        File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();
        assert!(f.paths.load_layout().is_err());
        fs::remove_file(&p).unwrap();
        let fifo = c_name(p.as_os_str()).unwrap();
        // SAFETY: a synthetic FIFO in this test's isolated temporary directory.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(f.paths.load_layout().is_err());
        fs::remove_file(&p).unwrap();
        f.put(&p, &encode_layout(&layout()).unwrap());
        fs::set_permissions(&p, Permissions::from_mode(0o666)).unwrap();
        assert!(f.paths.load_layout().is_err());
    }

    #[test]
    fn directory_rotation_and_same_bytes_replacement_are_stale() {
        let f = Fixture::new();
        let initial = f.paths.load_layout().unwrap();
        let state = layout();
        let old = f.paths.save_layout(&initial, &state).unwrap();
        let p = f.paths.shared_path();
        let bytes = fs::read(&p).unwrap();
        let previous = f.root.join("previous");
        fs::rename(f.directory(), &previous).unwrap();
        f.put(&p, &bytes);
        let mut new = state.clone();
        new.favorites.pop();
        assert_eq!(
            f.paths.save_layout(&old, &new).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(fs::read(&p).unwrap(), bytes);
        let loaded = f.paths.load_layout().unwrap();
        let another = f.directory().join("lookalike");
        f.put(&another, &bytes);
        fs::rename(&another, &p).unwrap();
        assert_eq!(
            f.paths.save_layout(&loaded, &new).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(fs::read(&p).unwrap(), bytes);
    }

    #[test]
    fn independent_lock_contention_does_not_write_or_block_ui() {
        let f = Fixture::new();
        let initial = f.paths.load_layout().unwrap();
        let saved = f.paths.save_layout(&initial, &layout()).unwrap();
        let held = f.paths.open_directory(false).unwrap().unwrap();
        let guard = lock(&held, true).unwrap();
        // dup shares the same open-file description, just like an inherited
        // FD during a concurrent fork/exec. Keep it live across guard drop.
        let inherited = held.try_clone().unwrap();
        let mut changed = saved.layout.clone();
        changed.favorites.clear();
        assert_eq!(
            f.paths.save_layout(&saved, &changed).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(
            f.paths.load_layout().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(guard);
        drop(held);
        assert_eq!(f.paths.load_layout().unwrap().layout, saved.layout);
        drop(inherited);
    }
}

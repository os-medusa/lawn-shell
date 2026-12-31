// SPDX-License-Identifier: GPL-3.0-only
//! Cooperative exclusive writer lease across Lawn Shell D-Bus epochs.
//!
//! Acquire after both D-Bus names are owned, before Storage::open. Keep the
//! lease until every worker from that epoch has stopped writing, even if the
//! bus daemon has already disconnected and allowed a replacement owner.
//! The on-disk lock is never unlinked. This coordinates participating Shell
//! instances, not an unmodified legacy compositor or a same-UID process that
//! deliberately renames/unlinks the lock or its parent.
use super::storage::StoragePaths;
use rustix::{
    fd::OwnedFd,
    fs::{self, AtFlags, FileType, FlockOperation, Mode, OFlags, Stat},
    io::Errno,
    process,
};
use std::{
    ffi::OsStr,
    io,
    path::{Component, Path},
};

const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const LOCK_FLAGS: OFlags = OFlags::RDWR
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

/// A non-cloneable lease. Dropping its open file description releases flock,
/// while retaining the stable filesystem name for the next owner.
#[derive(Debug)]
pub struct StorageLease {
    _fd: OwnedFd,
}

impl StorageLease {
    pub fn acquire(paths: &StoragePaths) -> io::Result<Self> {
        let history = &paths.history;
        if !history.is_absolute()
            || !history
                .components()
                .all(|c| matches!(c, Component::RootDir | Component::Normal(_)))
            || history.components().count() > 64
        {
            return Err(invalid("invalid notification history lease path"));
        }
        let mut name = history
            .file_name()
            .ok_or_else(|| invalid("missing history filename"))?
            .to_os_string();
        name.push(".lock");
        let parent = history
            .parent()
            .filter(|p| *p != Path::new("/"))
            .ok_or_else(|| invalid("missing history parent"))?;
        let directory = open_parent(parent)?;
        let parent_stat = fs::fstat(&directory)?;
        if parent_stat.st_uid != process::geteuid().as_raw() || parent_stat.st_mode & 0o022 != 0 {
            return Err(invalid(
                "notification lease directory is not privately controlled",
            ));
        }
        let mode = Mode::from_raw_mode(0o600);
        let fd = match fs::openat(
            &directory,
            &name,
            LOCK_FLAGS | OFlags::CREATE | OFlags::EXCL,
            mode,
        ) {
            Ok(fd) => {
                // The effective umask may have removed owner bits on creation.
                // Only chmod a newly created fd, never an existing target.
                fs::fchmod(&fd, mode)?;
                fd
            }
            Err(Errno::EXIST) => fs::openat(&directory, &name, LOCK_FLAGS, Mode::empty())?,
            Err(e) => return Err(e.into()),
        };
        let before = fs::fstat(&fd)?;
        verify_lock(&before)?;
        fs::flock(&fd, FlockOperation::NonBlockingLockExclusive)?;
        let after = fs::statat(&directory, &name, AtFlags::SYMLINK_NOFOLLOW)?;
        verify_lock(&after)?;
        if before.st_dev != after.st_dev || before.st_ino != after.st_ino {
            return Err(invalid(
                "notification lease path changed during acquisition",
            ));
        }
        Ok(Self { _fd: fd })
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn verify_lock(stat: &Stat) -> io::Result<()> {
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
        || stat.st_uid != process::geteuid().as_raw()
        || stat.st_nlink != 1
        || stat.st_mode & 0o7777 != 0o600
    {
        return Err(invalid("unsafe notification lease file"));
    }
    Ok(())
}

fn open_parent(path: &Path) -> io::Result<OwnedFd> {
    let mut fd = fs::open("/", DIR_FLAGS, Mode::empty())?;
    for component in path.components() {
        if let Component::Normal(name) = component {
            fd = open_or_create_dir(&fd, name)?;
        }
    }
    Ok(fd)
}

fn open_or_create_dir(parent: &OwnedFd, name: &OsStr) -> io::Result<OwnedFd> {
    match fs::openat(parent, name, DIR_FLAGS, Mode::empty()) {
        Ok(fd) => Ok(fd),
        Err(Errno::NOENT) => {
            match fs::mkdirat(parent, name, Mode::from_raw_mode(0o700)) {
                Ok(()) | Err(Errno::EXIST) => {}
                Err(e) => return Err(e.into()),
            }
            // Another process may have created a symlink in the meantime;
            // the second open still rejects it.
            Ok(fs::openat(parent, name, DIR_FLAGS, Mode::empty())?)
        }
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
#[path = "storage_lease_tests.rs"]
mod tests;

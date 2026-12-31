// SPDX-License-Identifier: GPL-3.0-only
// Historical source notice (Lawn Compositor SOURCE-NOTICES.txt):
// Copyright 2026 Reion Wong <reionwong@gmail.com>
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file. Original terms: LICENSES/Cutefish-BSD-3-Clause.txt.
//! Serial internal clipboard history store, adapted from pinned compositor
//! 3b2dad0c87e13a240acd3f4da1e8bd651538a321 clipboard_store.rs.
//! The owning shared worker must serialize operations, acquire exclusive
//! legacy history authority and prove current session/selection admission
//! before opening production paths. No ambient clipboard, filesystem URI
//! dereference, D-Bus, Wayland, automatic retries or startup sweeping here.
//! Metadata witnesses detect ordinary external changes, not an atomic CAS
//! against a non-cooperating same-UID writer racing a final rename/unlink.
use super::content::{
    self, ClipboardEntry, ClipboardPayload, DEFAULT_LIMIT, INDEX_NAME, MAX_BODY_BYTES,
    MAX_INDEX_BYTES, decode_body, decode_index, describe, encode_body, encode_index, key_for,
    validate_capture,
};
use lawn_toolkit::base::{paths, uuid::Uuid};
use rustix::{fd::OwnedFd, fs as rfs, io::Errno, process};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

const DIR_FLAGS: rfs::OFlags = rfs::OFlags::RDONLY
    .union(rfs::OFlags::DIRECTORY)
    .union(rfs::OFlags::NOFOLLOW)
    .union(rfs::OFlags::CLOEXEC);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Revision {
    identity: (u64, u64),
    size: i128,
    modified: (i128, i128),
    changed: (i128, i128),
}
impl Revision {
    fn from_stat(s: &rfs::Stat) -> Self {
        Self {
            identity: identity(s),
            size: i128::from(s.st_size),
            modified: (i128::from(s.st_mtime), i128::from(s.st_mtime_nsec)),
            changed: (i128::from(s.st_ctime), i128::from(s.st_ctime_nsec)),
        }
    }
}
fn identity(s: &rfs::Stat) -> (u64, u64) {
    (s.st_dev, s.st_ino)
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn changed() -> io::Error {
    invalid("clipboard history changed outside this storage owner")
}

/// Synchronous disk operations are intended for the single existing serial
/// shell file worker, never for drawing/event handlers. Index metadata is
/// loaded first; body bytes are read only on an exact selected-row request
/// or to validate an explicit indexed deletion/capacity eviction.
pub struct ClipboardStore {
    directory: PathBuf,
    directory_identity: Option<(u64, u64)>,
    limit: usize,
    generation: u64,
    entries: Vec<ClipboardEntry>,
    index_revision: Option<Revision>,
    body_revisions: BTreeMap<String, Revision>,
    faulted: bool,
}

impl ClipboardStore {
    /// Legacy Toolkit passwd-home location, path construction only.
    pub fn legacy_directory() -> PathBuf {
        paths::data_home().join("cutefish/clipboard-history")
    }
    pub fn open(directory: PathBuf, limit: usize) -> io::Result<Self> {
        if limit == 0 || limit > DEFAULT_LIMIT {
            return Err(invalid("invalid clipboard history limit"));
        }
        let mut store = Self {
            directory,
            directory_identity: None,
            limit,
            generation: 0,
            entries: Vec::new(),
            index_revision: None,
            body_revisions: BTreeMap::new(),
            faulted: false,
        };
        let Some(dir) = open_directory(&store.directory, false)? else {
            return Ok(store);
        };
        store.directory_identity = Some(identity(&rfs::fstat(&dir)?));
        if let Some((bytes, revision)) = read_file(&dir, INDEX_NAME, MAX_INDEX_BYTES)? {
            store.entries = decode_index(&bytes, limit)?;
            store.index_revision = Some(revision);
            for entry in &store.entries {
                let revision = file_revision(&dir, &entry.key, MAX_BODY_BYTES)?
                    .ok_or_else(|| invalid("clipboard index body missing"))?;
                store.body_revisions.insert(entry.key.clone(), revision);
            }
        }
        store.verify_directory(&dir)?;
        store.verify_index(&dir)?;
        Ok(store)
    }
    pub fn entries(&self) -> &[ClipboardEntry] {
        &self.entries
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn is_faulted(&self) -> bool {
        self.faulted
    }

    fn available(&self) -> io::Result<()> {
        if self.faulted {
            Err(invalid(
                "clipboard history storage unavailable; reopen required",
            ))
        } else {
            Ok(())
        }
    }
    fn next_generation(&self) -> io::Result<u64> {
        self.generation
            .checked_add(1)
            .ok_or_else(|| invalid("clipboard history generation exhausted"))
    }
    fn index_of(&self, key: &str) -> Option<usize> {
        self.entries.iter().position(|e| e.key == key)
    }
    fn mutation<R>(&mut self, f: impl FnOnce(&mut Self) -> io::Result<R>) -> io::Result<R> {
        self.available()?;
        let result = f(self);
        if result.is_err() {
            // A failed durable commit or deletion may have left an uncertain
            // orphan/committed index. Do not replay against stale metadata.
            self.faulted = true;
        }
        result
    }
    fn writable_directory(&mut self) -> io::Result<OwnedFd> {
        let dir = open_directory(&self.directory, self.directory_identity.is_none())?
            .ok_or_else(changed)?;
        let found = identity(&rfs::fstat(&dir)?);
        match self.directory_identity {
            Some(expected) if found != expected => return Err(changed()),
            None => self.directory_identity = Some(found),
            _ => {}
        }
        self.verify_directory(&dir)?;
        self.verify_index(&dir)?;
        Ok(dir)
    }
    fn verify_directory(&self, dir: &OwnedFd) -> io::Result<()> {
        let current = open_directory(&self.directory, false)?.ok_or_else(changed)?;
        let found = identity(&rfs::fstat(&current)?);
        if self.directory_identity != Some(found) || identity(&rfs::fstat(dir)?) != found {
            return Err(changed());
        }
        Ok(())
    }
    fn verify_index(&self, dir: &OwnedFd) -> io::Result<()> {
        if file_revision(dir, INDEX_NAME, MAX_INDEX_BYTES)? != self.index_revision {
            return Err(changed());
        }
        Ok(())
    }
    fn checked_body(&self, dir: &OwnedFd, key: &str) -> io::Result<(ClipboardPayload, Revision)> {
        let expected = self.body_revisions.get(key).ok_or_else(changed)?;
        let (bytes, revision) = read_file(dir, key, MAX_BODY_BYTES)?.ok_or_else(changed)?;
        if &revision != expected {
            return Err(changed());
        }
        let payload = decode_body(&bytes)?;
        // Old short keys are not content hashes. Exact 64-char source keys
        // do identify their payload on the original native-endian architecture.
        if content::hash_key(key) && key_for(&payload) != key {
            return Err(invalid("clipboard body digest mismatch"));
        }
        Ok((payload, revision))
    }

    /// Accepted new capture only. A valid duplicate moves to top, retaining
    /// its original copied timestamp like the source (already-top is a no-op).
    /// The caller supplies recorded wall milliseconds; no clock read here.
    pub fn add(&mut self, payload: &ClipboardPayload, copied: Option<i64>) -> io::Result<bool> {
        self.available()?;
        validate_capture(payload)?;
        let Some(mut entry) = describe(payload)? else {
            return Ok(false);
        };
        if self.index_of(&entry.key).is_some() {
            // Even an already-top duplicate must not claim acceptance of a
            // stale/replaced body or index. No new payload is persisted.
            self.mutation(|s| {
                let dir = s.writable_directory()?;
                let (stored, _) = s.checked_body(&dir, &entry.key)?;
                if stored != *payload {
                    return Err(invalid("clipboard duplicate body mismatch"));
                }
                s.verify_index(&dir)?;
                s.verify_directory(&dir)
            })?;
            self.move_to_top(&entry.key)?;
            return Ok(true);
        }
        entry.copied = copied;
        let body = encode_body(payload)?;
        self.mutation(|s| {
            let generation = s.next_generation()?;
            let dir = s.writable_directory()?;
            let key = entry.key.clone();
            let mut next = s.entries.clone();
            next.insert(0, entry);
            let retired: Vec<_> = next
                .split_off(next.len().min(s.limit))
                .into_iter()
                .map(|e| e.key)
                .collect();
            let retired = s.verify_retired(&dir, &retired)?;
            let index = encode_index(&next)?;
            // A previously unindexed body may be a preserved orphan from a
            // failed transaction. Reuse only an exact validated matching body;
            // never overwrite an unexpected file at a hash-shaped name.
            let revision =
                if let Some((existing, revision)) = read_file(&dir, &key, MAX_BODY_BYTES)? {
                    if decode_body(&existing)? != *payload {
                        return Err(invalid("clipboard body name collision"));
                    }
                    revision
                } else {
                    atomic_write(&dir, &key, &body, MAX_BODY_BYTES, None)?
                };
            s.verify_directory(&dir)?;
            s.verify_index(&dir)?;
            let committed =
                atomic_write(&dir, INDEX_NAME, &index, MAX_INDEX_BYTES, s.index_revision)?;
            s.verify_directory(&dir)?;
            s.entries = next;
            s.index_revision = Some(committed);
            s.generation = generation;
            s.body_revisions.insert(key, revision);
            s.retire_after_commit(&dir, retired)?;
            Ok(true)
        })
    }

    pub fn move_to_top(&mut self, key: &str) -> io::Result<bool> {
        self.available()?;
        let Some(index) = self.index_of(key) else {
            return Ok(false);
        };
        self.mutation(|s| {
            let dir = s.writable_directory()?;
            s.checked_body(&dir, key)?;
            s.verify_index(&dir)?;
            s.verify_directory(&dir)?;
            if index == 0 {
                return Ok(false);
            }
            let generation = s.next_generation()?;
            let mut next = s.entries.clone();
            let item = next.remove(index);
            next.insert(0, item);
            let bytes = encode_index(&next)?;
            let revision =
                atomic_write(&dir, INDEX_NAME, &bytes, MAX_INDEX_BYTES, s.index_revision)?;
            s.verify_directory(&dir)?;
            s.entries = next;
            s.index_revision = Some(revision);
            s.generation = generation;
            Ok(true)
        })
    }

    pub fn remove(&mut self, key: &str) -> io::Result<bool> {
        self.available()?;
        let Some(index) = self.index_of(key) else {
            return Ok(false);
        };
        self.mutation(|s| {
            let generation = s.next_generation()?;
            let dir = s.writable_directory()?;
            let retired = s.verify_retired(&dir, &[key.to_owned()])?;
            let mut next = s.entries.clone();
            next.remove(index);
            let bytes = encode_index(&next)?;
            let revision =
                atomic_write(&dir, INDEX_NAME, &bytes, MAX_INDEX_BYTES, s.index_revision)?;
            s.verify_directory(&dir)?;
            s.entries = next;
            s.index_revision = Some(revision);
            s.generation = generation;
            s.retire_after_commit(&dir, retired)?;
            Ok(true)
        })
    }

    /// Clear only the exact indexed entries, never sweep unrelated/orphan
    /// files. Source clear removes index.json (unlike last-row removal,
    /// which writes an empty array). Commit the absence before body cleanup.
    pub fn clear(&mut self) -> io::Result<bool> {
        self.available()?;
        if self.entries.is_empty() && self.index_revision.is_none() {
            return Ok(false);
        }
        self.mutation(|s| {
            let generation = s.next_generation()?;
            let dir = s.writable_directory()?;
            let keys: Vec<_> = s.entries.iter().map(|e| e.key.clone()).collect();
            let retired = s.verify_retired(&dir, &keys)?;
            s.verify_directory(&dir)?;
            s.verify_index(&dir)?;
            if s.index_revision.is_some() {
                rfs::unlinkat(&dir, INDEX_NAME, rfs::AtFlags::empty())?;
                rfs::fsync(&dir)?;
            }
            if file_revision(&dir, INDEX_NAME, MAX_INDEX_BYTES)?.is_some() {
                return Err(changed());
            }
            s.verify_directory(&dir)?;
            s.entries.clear();
            s.index_revision = None;
            s.generation = generation;
            s.retire_after_commit(&dir, retired)?;
            Ok(true)
        })
    }

    fn verify_retired(
        &self,
        dir: &OwnedFd,
        keys: &[String],
    ) -> io::Result<Vec<(String, Revision)>> {
        // Validate body format as well as metadata for legacy short keys.
        // At most one bounded body is materialized at a time; unknown or
        // malformed files are never deleted as purported clipboard bodies.
        keys.iter()
            .map(|key| {
                let (_, revision) = self.checked_body(dir, key)?;
                Ok((key.clone(), revision))
            })
            .collect()
    }
    fn retire_after_commit(
        &mut self,
        dir: &OwnedFd,
        retired: Vec<(String, Revision)>,
    ) -> io::Result<()> {
        for (key, _) in &retired {
            self.body_revisions.remove(key);
        }
        for (key, expected) in retired {
            self.verify_directory(dir)?;
            self.verify_index(dir)?;
            if file_revision(dir, &key, MAX_BODY_BYTES)? != Some(expected) {
                return Err(changed());
            }
            rfs::unlinkat(dir, key.as_str(), rfs::AtFlags::empty())?;
            rfs::fsync(dir)?;
        }
        Ok(())
    }

    /// Exact selected key and generation only. Never returns an arbitrary
    /// path or transfers ownership; delivery is a separate trusted contract.
    pub fn payload(&self, key: &str, generation: u64) -> io::Result<Option<ClipboardPayload>> {
        self.available()?;
        if generation != self.generation || self.index_of(key).is_none() {
            return Ok(None);
        }
        let dir = open_directory(&self.directory, false)?.ok_or_else(changed)?;
        self.verify_directory(&dir)?;
        self.verify_index(&dir)?;
        let (payload, _) = self.checked_body(&dir, key)?;
        self.verify_index(&dir)?;
        self.verify_directory(&dir)?;
        Ok(Some(payload))
    }
}

fn open_directory(path: &Path, create: bool) -> io::Result<Option<OwnedFd>> {
    if !path.is_absolute()
        || path == Path::new("/")
        || path.components().count() > 64
        || !path
            .components()
            .all(|c| matches!(c, Component::RootDir | Component::Normal(_)))
    {
        return Err(invalid("invalid clipboard history directory"));
    }
    let mut dir = rfs::open("/", DIR_FLAGS, rfs::Mode::empty())?;
    for component in path.components() {
        if let Component::Normal(name) = component {
            dir = match rfs::openat(&dir, name, DIR_FLAGS, rfs::Mode::empty()) {
                Ok(fd) => fd,
                Err(Errno::NOENT) if create => {
                    match rfs::mkdirat(&dir, name, rfs::Mode::from_raw_mode(0o700)) {
                        Ok(()) => rfs::fsync(&dir)?,
                        Err(Errno::EXIST) => (),
                        Err(e) => return Err(e.into()),
                    }
                    rfs::openat(&dir, name, DIR_FLAGS, rfs::Mode::empty())?
                }
                Err(Errno::NOENT) => return Ok(None),
                Err(e) => return Err(e.into()),
            };
        }
    }
    let stat = rfs::fstat(&dir)?;
    if stat.st_uid != process::geteuid().as_raw() || stat.st_mode & 0o7777 != 0o700 {
        return Err(invalid(
            "clipboard history is not a user-private 0700 directory",
        ));
    }
    Ok(Some(dir))
}

fn validate_file(stat: &rfs::Stat, limit: usize) -> io::Result<()> {
    // Legacy user-owned files with read bits outside 0600 remain admissible
    // inside the owner-only directory, but never group/world-writable files.
    if rfs::FileType::from_raw_mode(stat.st_mode) != rfs::FileType::RegularFile
        || stat.st_uid != process::geteuid().as_raw()
        || stat.st_nlink != 1
        || stat.st_mode & 0o022 != 0
    {
        return Err(invalid("unsafe clipboard history file"));
    }
    if stat.st_size < 0 || stat.st_size as u128 > limit as u128 {
        return Err(invalid("clipboard history file too large"));
    }
    Ok(())
}

fn file_revision(dir: &OwnedFd, name: &str, limit: usize) -> io::Result<Option<Revision>> {
    match rfs::statat(dir, name, rfs::AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => {
            validate_file(&stat, limit)?;
            Ok(Some(Revision::from_stat(&stat)))
        }
        Err(Errno::NOENT) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn read_file(dir: &OwnedFd, name: &str, limit: usize) -> io::Result<Option<(Vec<u8>, Revision)>> {
    let Some(before) = file_revision(dir, name, limit)? else {
        return Ok(None);
    };
    let fd = rfs::openat(
        dir,
        name,
        rfs::OFlags::RDONLY | rfs::OFlags::NOFOLLOW | rfs::OFlags::NONBLOCK | rfs::OFlags::CLOEXEC,
        rfs::Mode::empty(),
    )?;
    let opened = rfs::fstat(&fd)?;
    validate_file(&opened, limit)?;
    if Revision::from_stat(&opened) != before {
        return Err(changed());
    }
    let mut file = File::from(fd);
    let mut bytes = Vec::with_capacity(opened.st_size as usize);
    (&mut file).take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(invalid("clipboard history file too large"));
    }
    let after = rfs::fstat(&file)?;
    validate_file(&after, limit)?;
    if Revision::from_stat(&after) != before
        || bytes.len() as i128 != before.size
        || file_revision(dir, name, limit)? != Some(before)
    {
        return Err(changed());
    }
    Ok(Some((bytes, before)))
}

/// Unique private temporary, file sync, exact expected revision, atomic rename
/// and directory sync. For an observed absent target, use no-replace rename
/// rather than overwriting a concurrent creation. Existing target exchanges
/// retain the cooperative ownership requirement.
fn atomic_write(
    dir: &OwnedFd,
    name: &str,
    bytes: &[u8],
    limit: usize,
    expected: Option<Revision>,
) -> io::Result<Revision> {
    if bytes.len() > limit || file_revision(dir, name, limit)? != expected {
        return Err(changed());
    }
    let temporary = format!(".clipboard-{}.tmp", Uuid::generate());
    let mode = rfs::Mode::from_raw_mode(0o600);
    let fd = rfs::openat(
        dir,
        temporary.as_str(),
        rfs::OFlags::WRONLY
            | rfs::OFlags::CREATE
            | rfs::OFlags::EXCL
            | rfs::OFlags::NOFOLLOW
            | rfs::OFlags::CLOEXEC,
        mode,
    )?;
    let identity_before = identity(&rfs::fstat(&fd)?);
    let result = (|| {
        rfs::fchmod(&fd, mode)?;
        let mut file = File::from(fd);
        file.write_all(bytes)?;
        file.sync_all()?;
        let written = rfs::fstat(&file)?;
        validate_file(&written, limit)?;
        let written = Revision::from_stat(&written);
        if written.identity != identity_before
            || written.size != bytes.len() as i128
            || file_revision(dir, &temporary, limit)? != Some(written)
            || file_revision(dir, name, limit)? != expected
        {
            return Err(changed());
        }
        if expected.is_none() {
            rfs::renameat_with(
                dir,
                temporary.as_str(),
                dir,
                name,
                rfs::RenameFlags::NOREPLACE,
            )?;
        } else {
            rfs::renameat(dir, temporary.as_str(), dir, name)?;
        }
        rfs::fsync(dir)?;
        let committed_fd = rfs::fstat(&file)?;
        validate_file(&committed_fd, limit)?;
        let committed = Revision::from_stat(&committed_fd);
        if committed.identity != written.identity
            || committed.size != written.size
            || committed.modified != written.modified
            || file_revision(dir, name, limit)? != Some(committed)
        {
            return Err(changed());
        }
        Ok(committed)
    })();
    if result.is_err()
        && file_revision(dir, &temporary, limit)
            .ok()
            .flatten()
            .is_some_and(|r| r.identity == identity_before)
    {
        let _ = rfs::unlinkat(dir, temporary.as_str(), rfs::AtFlags::empty());
    }
    result
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;

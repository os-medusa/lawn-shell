// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use lawn_toolkit::base::file::TemporaryDirectory;
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::PathBuf,
    sync::mpsc,
    thread,
};

fn fixture() -> (TemporaryDirectory, StoragePaths) {
    let tmp = TemporaryDirectory::new().unwrap();
    let paths = StoragePaths {
        settings: tmp.path().join("config/shell.conf"),
        history: tmp.path().join("config/notification-history.json"),
        images: tmp.path().join("images"),
    };
    (tmp, paths)
}

fn path(paths: &StoragePaths) -> PathBuf {
    paths
        .history
        .with_file_name("notification-history.json.lock")
}

#[test]
fn exclusive_nonblocking_lease_and_stable_inode_after_release() {
    let (_tmp, paths) = fixture();
    let first = StorageLease::acquire(&paths).unwrap();
    let lock = path(&paths);
    let before = fs::metadata(&lock).unwrap();
    assert_eq!(before.mode() & 0o7777, 0o600);
    assert_eq!(
        fs::metadata(lock.parent().unwrap()).unwrap().mode() & 0o777,
        0o700
    );
    assert_eq!(
        StorageLease::acquire(&paths).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert!(!paths.history.exists());
    assert!(!paths.settings.exists());
    drop(first);
    assert!(lock.exists());
    let _second = StorageLease::acquire(&paths).unwrap();
    let after = fs::metadata(&lock).unwrap();
    assert_eq!((before.dev(), before.ino()), (after.dev(), after.ino()));
    assert_eq!(fs::read(&lock).unwrap(), b"");
}

#[test]
fn worker_owns_lock_until_last_write_epoch_is_finished() {
    let (_tmp, paths) = fixture();
    let lease = StorageLease::acquire(&paths).unwrap();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let worker = thread::spawn(move || {
        let _lease = lease;
        entered_tx.send(()).unwrap();
        release_rx.recv().unwrap();
        // Here all storage work from the old bus epoch has completed.
    });
    entered_rx.recv().unwrap();
    assert_eq!(
        StorageLease::acquire(&paths).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    release_tx.send(()).unwrap();
    worker.join().unwrap();
    let _next_epoch = StorageLease::acquire(&paths).unwrap();
}

#[test]
fn symlink_and_hardlink_lock_are_rejected_without_touching_target() {
    let (tmp, paths) = fixture();
    let lock = path(&paths);
    fs::create_dir(lock.parent().unwrap()).unwrap();
    let target = tmp.path().join("external");
    fs::write(&target, b"untouched").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&target, &lock).unwrap();
    assert!(StorageLease::acquire(&paths).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"untouched");
    assert!(
        fs::symlink_metadata(&lock)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    fs::remove_file(&lock).unwrap();
    fs::hard_link(&target, &lock).unwrap();
    assert!(StorageLease::acquire(&paths).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"untouched");
}

#[test]
fn symlink_parent_and_insecure_existing_lock_fail_closed() {
    let (tmp, paths) = fixture();
    let external = tmp.path().join("external-dir");
    fs::create_dir(&external).unwrap();
    symlink(&external, paths.history.parent().unwrap()).unwrap();
    assert!(StorageLease::acquire(&paths).is_err());
    assert!(fs::read_dir(&external).unwrap().next().is_none());

    fs::remove_file(paths.history.parent().unwrap()).unwrap();
    fs::create_dir(paths.history.parent().unwrap()).unwrap();
    let lock = path(&paths);
    fs::write(&lock, b"keep").unwrap();
    fs::set_permissions(&lock, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(StorageLease::acquire(&paths).is_err());
    assert_eq!(fs::metadata(&lock).unwrap().mode() & 0o777, 0o644);
    assert_eq!(fs::read(&lock).unwrap(), b"keep");
}

#[test]
fn relative_or_parent_traversal_paths_rejected() {
    let mut paths = StoragePaths {
        settings: "shell.conf".into(),
        history: "relative/history.json".into(),
        images: "images".into(),
    };
    assert!(StorageLease::acquire(&paths).is_err());
    paths.history = PathBuf::from("/tmp/../must-not-create/history.json");
    assert!(StorageLease::acquire(&paths).is_err());
}

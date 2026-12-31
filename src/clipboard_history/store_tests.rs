// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use crate::clipboard_history::content::PASSWORD_HINT;
use lawn_toolkit::base::file::TemporaryDirectory;
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
};

fn fixture() -> (TemporaryDirectory, PathBuf) {
    let tmp = TemporaryDirectory::new().unwrap();
    let dir = tmp.path().join("clipboard-history");
    (tmp, dir)
}
fn private_dir(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
}
fn text(value: &str) -> ClipboardPayload {
    vec![(b"text/plain".to_vec(), value.as_bytes().to_vec())]
}

#[test]
fn source_legacy_short_key_index_and_binary_body_open_without_rewrite_or_sweep() {
    let (_tmp, dir) = fixture();
    private_dir(&dir);
    let index = br#"[{"key":"abc","kind":2,"copied":1760000000123,"text":"/a\n/b","files":["/a","/b"],"imageType":""}]"#;
    let body = b"text/plain\n5\nhelloimage/png\n3\n\0\x01\xff";
    fs::write(dir.join(INDEX_NAME), index).unwrap();
    fs::write(dir.join("abc"), body).unwrap();
    let orphan = "e".repeat(64);
    fs::write(dir.join(&orphan), b"unindexed legacy orphan").unwrap();
    fs::write(dir.join("index"), b"unrelated file").unwrap();
    let mut store = ClipboardStore::open(dir.clone(), 2).unwrap();
    assert_eq!(store.entries()[0].key, "abc");
    assert_eq!(store.entries()[0].files, ["/a", "/b"]);
    assert_eq!(store.entries()[0].copied, Some(1760000000123));
    assert_eq!(
        store.payload("abc", store.generation()).unwrap(),
        Some(decode_body(body).unwrap())
    );
    assert_eq!(fs::read(dir.join(INDEX_NAME)).unwrap(), index);
    assert!(dir.join(&orphan).exists());
    assert!(dir.join("index").exists());
    assert!(store.remove("abc").unwrap());
    assert!(!dir.join("abc").exists());
    assert!(dir.join(&orphan).exists());
    assert!(dir.join("index").exists());
    assert!(ClipboardStore::open(dir, 2).unwrap().entries().is_empty());
}

#[test]
fn source_capacity_duplicate_reorder_timestamp_restart_and_explicit_clear() {
    let (_tmp, dir) = fixture();
    let mut store = ClipboardStore::open(dir.clone(), 2).unwrap();
    assert!(store.entries().is_empty());
    assert!(!dir.exists());
    assert!(store.add(&text("one"), Some(42)).unwrap());
    let one = key_for(&text("one"));
    assert_eq!(fs::read(dir.join(&one)).unwrap(), b"text/plain\n3\none");
    assert_eq!(
        fs::metadata(dir.join(&one)).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(dir.join(INDEX_NAME))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let stale = store.generation();
    assert!(store.add(&text("two"), Some(84)).unwrap());
    assert!(store.payload(&one, stale).unwrap().is_none());
    assert!(store.add(&text("one"), Some(99)).unwrap());
    assert_eq!(store.entries()[0].key, one);
    assert_eq!(store.entries()[0].copied, Some(42));
    let unchanged = store.generation();
    assert!(store.add(&text("one"), Some(100)).unwrap());
    assert_eq!(store.generation(), unchanged);
    let two = key_for(&text("two"));
    assert!(store.add(&text("three"), Some(100)).unwrap());
    assert_eq!(store.entries().len(), 2);
    assert!(!dir.join(&two).exists());
    let before = fs::read(dir.join(INDEX_NAME)).unwrap();
    drop(store);
    let mut reopened = ClipboardStore::open(dir.clone(), 2).unwrap();
    assert_eq!(reopened.entries()[1].key, one);
    assert_eq!(
        reopened.payload(&one, reopened.generation()).unwrap(),
        Some(text("one"))
    );
    assert_eq!(fs::read(dir.join(INDEX_NAME)).unwrap(), before);
    fs::write(dir.join("unrelated"), b"not our body").unwrap();
    assert!(reopened.clear().unwrap());
    assert!(reopened.entries().is_empty());
    assert!(!dir.join(INDEX_NAME).exists());
    assert!(!dir.join(&one).exists());
    assert!(dir.join("unrelated").exists());
    assert!(ClipboardStore::open(dir, 2).unwrap().entries().is_empty());
}

#[test]
fn rejected_password_or_unselected_capture_does_not_create_store() {
    let (_tmp, dir) = fixture();
    let mut store = ClipboardStore::open(dir.clone(), DEFAULT_LIMIT).unwrap();
    let secret = vec![
        (b"text/plain".to_vec(), b"secret".to_vec()),
        (PASSWORD_HINT.to_vec(), b"1".to_vec()),
    ];
    assert!(store.add(&secret, Some(1)).is_err());
    assert!(
        store
            .add(&vec![(b"text/html".to_vec(), b"html".to_vec())], Some(2))
            .is_err()
    );
    assert!(!store.add(&text("   "), Some(3)).unwrap());
    assert!(!dir.exists());
    assert_eq!(store.generation(), 0);
}

#[test]
fn external_index_restore_blocks_stale_mutation_and_preserves_bodies() {
    let (_tmp, dir) = fixture();
    let mut store = ClipboardStore::open(dir.clone(), DEFAULT_LIMIT).unwrap();
    assert!(store.add(&text("keep"), Some(1)).unwrap());
    let key = key_for(&text("keep"));
    let external = dir.join("external-index");
    fs::write(&external, b"[]").unwrap();
    fs::rename(&external, dir.join(INDEX_NAME)).unwrap();
    assert!(store.clear().is_err());
    assert_eq!(fs::read(dir.join(INDEX_NAME)).unwrap(), b"[]");
    assert!(dir.join(&key).exists());
    assert!(store.is_faulted());
    assert!(store.add(&text("no retry"), Some(2)).is_err());
    assert!(!dir.join(key_for(&text("no retry"))).exists());
}

#[test]
fn replaced_body_denies_payload_and_explicit_delete_without_changing_index() {
    let (_tmp, dir) = fixture();
    let mut store = ClipboardStore::open(dir.clone(), DEFAULT_LIMIT).unwrap();
    assert!(store.add(&text("old"), Some(1)).unwrap());
    let key = key_for(&text("old"));
    let path = dir.join(&key);
    let original = fs::metadata(&path).unwrap();
    let moved = dir.join("old-body");
    fs::rename(&path, &moved).unwrap();
    fs::write(&path, b"new unproven content").unwrap();
    assert_ne!(fs::metadata(&path).unwrap().ino(), original.ino());
    let index = fs::read(dir.join(INDEX_NAME)).unwrap();
    assert!(store.payload(&key, store.generation()).is_err());
    assert!(store.remove(&key).is_err());
    assert_eq!(fs::read(dir.join(INDEX_NAME)).unwrap(), index);
    assert_eq!(fs::read(path).unwrap(), b"new unproven content");
    assert!(moved.exists());
}

#[test]
fn malformed_or_missing_body_and_symlink_cache_fail_closed_without_startup_deletion() {
    let (tmp, dir) = fixture();
    private_dir(&dir);
    let index = br#"[{"key":"abc","kind":0,"text":"legacy","files":[],"imageType":""}]"#;
    fs::write(dir.join(INDEX_NAME), index).unwrap();
    assert!(ClipboardStore::open(dir.clone(), DEFAULT_LIMIT).is_err());
    let target = tmp.path().join("outside");
    fs::write(&target, b"text/plain\n4\ntext").unwrap();
    symlink(&target, dir.join("abc")).unwrap();
    assert!(ClipboardStore::open(dir.clone(), DEFAULT_LIMIT).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"text/plain\n4\ntext");
    fs::remove_file(dir.join("abc")).unwrap();
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        dir.join("abc").as_path(),
        rustix::fs::Mode::from_raw_mode(0o600),
    )
    .unwrap();
    assert!(ClipboardStore::open(dir.clone(), DEFAULT_LIMIT).is_err());
    assert_eq!(fs::read(dir.join(INDEX_NAME)).unwrap(), index);
    let alias = tmp.path().join("linked-history");
    symlink(&dir, &alias).unwrap();
    assert!(ClipboardStore::open(alias, DEFAULT_LIMIT).is_err());
}

#[test]
fn orphan_collision_never_overwrites_unproven_body() {
    let (_tmp, dir) = fixture();
    private_dir(&dir);
    let payload = text("capture");
    let key = key_for(&payload);
    fs::write(dir.join(&key), b"unrelated orphan").unwrap();
    let mut store = ClipboardStore::open(dir.clone(), DEFAULT_LIMIT).unwrap();
    assert!(store.add(&payload, Some(1)).is_err());
    assert_eq!(fs::read(dir.join(key)).unwrap(), b"unrelated orphan");
    assert!(!dir.join(INDEX_NAME).exists());
}

#[test]
fn duplicate_capture_and_reorder_do_not_accept_replaced_body_or_index() {
    let (_tmp, dir) = fixture();
    let mut store = ClipboardStore::open(dir.clone(), DEFAULT_LIMIT).unwrap();
    let payload = text("same");
    store.add(&payload, Some(1)).unwrap();
    let key = key_for(&payload);
    fs::write(dir.join(&key), b"text/plain\n4\nelse").unwrap();
    assert!(store.add(&payload, Some(2)).is_err());
    assert!(store.is_faulted());
    assert_eq!(fs::read(dir.join(&key)).unwrap(), b"text/plain\n4\nelse");

    let (_tmp2, dir2) = fixture();
    let mut store = ClipboardStore::open(dir2.clone(), DEFAULT_LIMIT).unwrap();
    store.add(&payload, Some(1)).unwrap();
    fs::write(dir2.join(INDEX_NAME), b"[]").unwrap();
    assert!(store.move_to_top(&key).is_err());
    assert!(store.is_faulted());
    assert_eq!(fs::read(dir2.join(INDEX_NAME)).unwrap(), b"[]");
}

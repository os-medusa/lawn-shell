// SPDX-License-Identifier: GPL-3.0-only
// Compatibility fixtures based on lawn-compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321.
use super::*;
use lawn_toolkit::base::file::TemporaryDirectory;
use std::os::unix::fs::{PermissionsExt, symlink};

fn fixture() -> (TemporaryDirectory, StoragePaths) {
    let directory = TemporaryDirectory::new().unwrap();
    let paths = StoragePaths {
        settings: directory.path().join("shell.conf"),
        history: directory.path().join("notification-history.json"),
        images: directory.path().join("notification-images"),
    };
    (directory, paths)
}

#[test]
fn legacy_history_roundtrips_without_restoring_old_authority() {
    let (_directory, paths) = fixture();
    let input = r#"[{"service":":1.42","summary":"Hi","body":"Body","appName":"App","appIcon":"dialog-information","created":1760000000123,"desktopEntry":"org.example.App","image":"","id":42,"actions":["default","Open"]},{"service":"S","summary":"","body":"","appName":"","appIcon":"","created":1760000001000,"updated":1760000002000,"desktopEntry":"","image":"/tmp/x.png"}]"#;
    fs::write(&paths.history, input).unwrap();
    let (mut storage, rows) = Storage::open(paths.clone()).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].service, ":1.42"); // historical metadata only
    assert_eq!(rows[0].created, Some(1760000000123));
    assert_eq!(rows[0].updated, None);
    assert_eq!(rows[0].id, 0);
    assert!(rows[0].actions.is_empty());
    assert_eq!(rows[0].timeout, -1);
    assert_eq!(rows[1].updated, Some(1760000002000));
    assert_eq!(rows[1].image, "/tmp/x.png");
    storage.save_history(&rows).unwrap();
    let written = Value::parse(&fs::read_to_string(&paths.history).unwrap()).unwrap();
    assert_eq!(written.size(), 2);
    assert_eq!(written[0].size(), 8);
    assert!(!written[0].contains("id"));
    assert!(!written[0].contains("actions"));
    assert!(!written[0].contains("updated"));
    assert_eq!(
        fs::metadata(&paths.history).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(Storage::open(paths).unwrap().1, rows);
}

#[test]
fn bounded_history_and_no_prune_on_open() {
    let (_directory, paths) = fixture();
    let rows: Vec<_> = (0..201)
        .map(|i| Notification {
            summary: i.to_string(),
            ..Notification::default()
        })
        .collect();
    fs::create_dir(&paths.images).unwrap();
    let orphan = paths.images.join(format!("{}.png", Uuid::generate()));
    fs::write(&orphan, b"unowned fixture").unwrap();
    let (mut storage, empty) = Storage::open(paths.clone()).unwrap();
    assert!(empty.is_empty());
    assert!(!paths.history.exists());
    assert!(!paths.settings.exists());
    storage.save_history(&rows).unwrap();
    assert_eq!(Storage::open(paths).unwrap().1.len(), 200);
    assert!(orphan.exists());
}

#[test]
fn malformed_history_is_preserved_and_prevents_open() {
    let (_directory, paths) = fixture();
    for bytes in [
        b"not json".as_slice(),
        b"{}",
        b"[42]",
        b"[{\"summary\": \"unclosed}]",
    ] {
        fs::write(&paths.history, bytes).unwrap();
        assert!(Storage::open(paths.clone()).is_err());
        assert_eq!(fs::read(&paths.history).unwrap(), bytes);
    }
}

#[test]
fn existing_settings_roundtrip_and_preserve_unrelated_keys() {
    let (_directory, paths) = fixture();
    {
        let mut settings = Settings::new(paths.settings.clone());
        settings.set_bool("Notifications/DoNotDisturb", true);
        let group = application_group("org.example/%🦀");
        settings.set_value(&format!("{group}/Name"), "App");
        settings.set_value(&format!("{group}/Icon"), "dialog-information");
        settings.set_int(&format!("{group}/Mode"), 1);
        settings.set_value("Preserve/Unrelated", "do not change");
        settings.sync().unwrap();
    }
    let (mut storage, _) = Storage::open(paths.clone()).unwrap();
    assert!(storage.settings().do_not_disturb);
    assert_eq!(
        storage.settings().application_mode("org.example/%🦀"),
        ApplicationMode::CenterOnly
    );
    assert_eq!(
        storage.settings().application_mode("unknown"),
        ApplicationMode::Banners
    );
    assert!(
        !storage
            .set_application_mode("unknown", ApplicationMode::Off)
            .unwrap()
    );
    assert!(
        !storage
            .note_application("hidden", "Hidden", "x", false)
            .unwrap()
    );
    assert!(
        storage
            .note_application("known", "Known", "x", true)
            .unwrap()
    );
    assert!(
        storage
            .set_application_mode("known", ApplicationMode::Off)
            .unwrap()
    );
    assert!(storage.set_do_not_disturb(false).unwrap());
    let (loaded, _) = Storage::open(paths.clone()).unwrap();
    assert!(!loaded.settings().do_not_disturb);
    assert_eq!(
        loaded.settings().application_mode("org.example/%🦀"),
        ApplicationMode::CenterOnly
    );
    assert_eq!(
        loaded.settings().application_mode("known"),
        ApplicationMode::Off
    );
    let settings = Settings::new(paths.settings);
    assert_eq!(
        settings.string_value("Preserve/Unrelated", ""),
        "do not change"
    );
}

#[test]
fn path_symlink_cannot_replace_or_read_external_history() {
    let (directory, paths) = fixture();
    let external = directory.path().join("external");
    fs::write(&external, "[]").unwrap();
    symlink(&external, &paths.history).unwrap();
    assert!(Storage::open(paths.clone()).is_err());
    fs::remove_file(&paths.history).unwrap();
    let (mut storage, _) = Storage::open(paths.clone()).unwrap();
    symlink(&external, &paths.history).unwrap();
    assert!(storage.save_history(&[Notification::default()]).is_err());
    assert_eq!(fs::read_to_string(&external).unwrap(), "[]");
}

#[test]
fn thumbnail_validation_and_geometry_matches_source() {
    let (_directory, paths) = fixture();
    assert!(ImageHint::from_data((1, 1, 3, true, 8, 4, vec![1, 2, 3])).is_none());
    assert!(ImageHint::from_data((4097, 1, 12291, false, 8, 3, vec![])).is_none());
    let pixels = vec![128; 300 * 200 * 4];
    let hint = ImageHint::from_data((300, 200, 1200, true, 8, 4, pixels)).unwrap();
    assert_eq!(hint.to_bitmap().pixel(0, 0), 0x80404040);
    let (mut storage, _) = Storage::open(paths.clone()).unwrap();
    let saved = storage.save_image(&hint).unwrap();
    let metadata = fs::metadata(&paths.images).unwrap();
    assert_eq!(metadata.permissions().mode() & 0o777, 0o700);
    assert_eq!(
        fs::metadata(&saved).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let decoded = Bitmap::decode(&fs::read(saved).unwrap());
    assert_eq!((decoded.width(), decoded.height()), (132, 132));
}

#[test]
fn image_cleanup_never_deletes_external_symlinks_or_live_refs() {
    let (directory, paths) = fixture();
    let (mut storage, _) = Storage::open(paths.clone()).unwrap();
    let hint = ImageHint::from_data((1, 1, 3, false, 8, 3, vec![30, 40, 50])).unwrap();
    let live = storage.save_image(&hint).unwrap();
    let obsolete = storage.save_image(&hint).unwrap();
    let external = directory.path().join(format!("{}.png", Uuid::generate()));
    fs::write(&external, "not a cache file").unwrap();
    let link = paths.images.join(format!("{}.png", Uuid::generate()));
    symlink(&external, &link).unwrap();
    let nonuuid = paths.images.join("unowned.png");
    fs::write(&nonuuid, "not ours").unwrap();
    // A legacy live path may have a lexical alias; keep it too.
    let aliased = paths
        .images
        .join("..")
        .join("notification-images")
        .join(live.file_name().unwrap());
    let legacy_uuid = paths.images.join(format!("{}.png", Uuid::generate()));
    fs::write(&legacy_uuid, "unproven cache ownership").unwrap();
    let candidates = vec![
        legacy_uuid.clone(),
        live.clone(),
        obsolete.clone(),
        external.clone(),
        link.clone(),
        nonuuid.clone(),
    ];
    storage
        .remove_unreferenced_images(&candidates, &[aliased])
        .unwrap();
    assert!(live.exists());
    assert!(!obsolete.exists());
    assert!(external.exists());
    assert!(link.symlink_metadata().is_ok());
    assert!(nonuuid.exists());
    assert!(legacy_uuid.exists());
}

#[test]
fn settings_write_failure_preserves_snapshot_and_external_target() {
    let (directory, paths) = fixture();
    let (mut storage, _) = Storage::open(paths.clone()).unwrap();
    let external = directory.path().join("external-settings");
    fs::write(&external, "untouched").unwrap();
    symlink(&external, &paths.settings).unwrap();
    assert!(storage.set_do_not_disturb(true).is_err());
    assert!(!storage.settings().do_not_disturb);
    assert_eq!(fs::read_to_string(&external).unwrap(), "untouched");
}

#[test]
fn image_cache_symlink_cannot_write_or_cleanup_external_directory() {
    let (directory, paths) = fixture();
    let external = directory.path().join("other-cache");
    fs::create_dir(&external).unwrap();
    let outside = external.join(format!("{}.png", Uuid::generate()));
    fs::write(&outside, "untouched").unwrap();
    symlink(&external, &paths.images).unwrap();
    let (mut storage, _) = Storage::open(paths.clone()).unwrap();
    let hint = ImageHint::from_data((1, 1, 3, false, 8, 3, vec![5, 10, 20])).unwrap();
    assert!(storage.save_image(&hint).is_err());
    assert!(
        storage
            .remove_unreferenced_images(&[paths.images.join(outside.file_name().unwrap())], &[])
            .is_err()
    );
    assert_eq!(fs::read_to_string(&outside).unwrap(), "untouched");
}

#[test]
fn committed_history_protects_generated_images_until_saved_without_reference() {
    let (_directory, paths) = fixture();
    let (mut storage, _) = Storage::open(paths).unwrap();
    let hint = ImageHint::from_data((1, 1, 3, false, 8, 3, vec![5, 10, 20])).unwrap();
    let saved = storage.save_image(&hint).unwrap();
    let row = Notification {
        image: saved.to_string_lossy().into_owned(),
        ..Notification::default()
    };
    storage.save_history(&[row]).unwrap();
    storage
        .remove_unreferenced_images(std::slice::from_ref(&saved), &[])
        .unwrap();
    assert!(saved.exists());
    storage.save_history(&[]).unwrap();
    storage
        .remove_unreferenced_images(std::slice::from_ref(&saved), &[])
        .unwrap();
    assert!(!saved.exists());
}

#[test]
fn history_parent_symlink_is_rejected_without_reading_target() {
    let (directory, mut paths) = fixture();
    let external = directory.path().join("external");
    fs::create_dir(&external).unwrap();
    let target = external.join("notification-history.json");
    fs::write(&target, r#"[{"summary":"outside the selected path"}]"#).unwrap();
    let linked = directory.path().join("linked");
    symlink(&external, &linked).unwrap();
    paths.history = linked.join("notification-history.json");
    assert!(Storage::open(paths).is_err());
    assert_eq!(
        fs::read_to_string(target).unwrap(),
        r#"[{"summary":"outside the selected path"}]"#
    );
}

#[test]
fn history_oversize_rejected_before_decoding_and_preserved() {
    let (_directory, paths) = fixture();
    let mut file = fs::File::create(&paths.history).unwrap();
    file.write_all(&[0xff]).unwrap();
    file.set_len(MAX_HISTORY_BYTES + 1).unwrap();
    drop(file);
    let err = Storage::open(paths.clone())
        .err()
        .expect("oversized history must not load");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert_eq!(err.to_string(), "notification history too large");
    assert_eq!(
        fs::metadata(&paths.history).unwrap().len(),
        MAX_HISTORY_BYTES + 1
    );
    let mut first = [0];
    fs::File::open(&paths.history)
        .unwrap()
        .read_exact(&mut first)
        .unwrap();
    assert_eq!(first, [0xff]);
    assert!(!paths.settings.exists());
}

#[test]
fn history_nonregular_missing_parent_and_path_traversal() {
    let (directory, mut paths) = fixture();
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        &paths.history,
        rustix::fs::Mode::from_raw_mode(0o600),
    )
    .unwrap();
    assert!(Storage::open(paths.clone()).is_err()); // no blocked reader
    fs::remove_file(&paths.history).unwrap();
    fs::create_dir(&paths.history).unwrap();
    assert!(Storage::open(paths.clone()).is_err()); // directory is not history
    paths.history = directory.path().join("missing/subdir/history.json");
    let (_, rows) = Storage::open(paths.clone()).unwrap();
    assert!(rows.is_empty());
    assert!(!paths.history.parent().unwrap().exists());
    paths.history = directory.path().join("missing/../history.json");
    assert!(Storage::open(paths).is_err());
}

#[test]
fn generated_cleanup_skips_same_name_replaced_regular_file() {
    let (directory, paths) = fixture();
    let (mut storage, _) = Storage::open(paths.clone()).unwrap();
    let hint = ImageHint::from_data((1, 1, 3, false, 8, 3, vec![1, 2, 3])).unwrap();
    let saved = storage.save_image(&hint).unwrap();
    let moved = directory.path().join("original");
    fs::rename(&saved, &moved).unwrap();
    fs::write(&saved, b"replacement not generated").unwrap();
    storage.cleanup_generated_images(&[]).unwrap();
    assert!(moved.exists());
    assert_eq!(fs::read(saved).unwrap(), b"replacement not generated");
}

#[test]
fn intermediate_symlink_cache_creation_refused_without_external_mutation() {
    let (directory, mut paths) = fixture();
    let parent = directory.path().join("cache-parent");
    paths.images = parent.join("images");
    let external = directory.path().join("external");
    fs::create_dir(&external).unwrap();
    symlink(&external, &parent).unwrap();
    let (mut storage, _) = Storage::open(paths).unwrap();
    let hint = ImageHint::from_data((1, 1, 3, false, 8, 3, vec![1, 2, 3])).unwrap();
    assert!(storage.save_image(&hint).is_err());
    assert_eq!(fs::read_dir(external).unwrap().count(), 0);
}

#[test]
fn existing_unprivate_cache_directory_is_not_chmodded_or_written() {
    let (_directory, paths) = fixture();
    fs::create_dir(&paths.images).unwrap();
    fs::set_permissions(&paths.images, fs::Permissions::from_mode(0o755)).unwrap();
    let (mut storage, _) = Storage::open(paths.clone()).unwrap();
    let hint = ImageHint::from_data((1, 1, 3, false, 8, 3, vec![1, 2, 3])).unwrap();
    assert!(storage.save_image(&hint).is_err());
    assert_eq!(
        fs::metadata(&paths.images).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert_eq!(fs::read_dir(paths.images).unwrap().count(), 0);
}

#[test]
fn history_write_refuses_intermediate_symlink_introduced_after_open() {
    let (directory, mut paths) = fixture();
    let parent = directory.path().join("history-parent");
    paths.history = parent.join("notification-history.json");
    let (mut storage, _) = Storage::open(paths.clone()).unwrap();
    let external = directory.path().join("external-history-dir");
    fs::create_dir(&external).unwrap();
    let outside = external.join("notification-history.json");
    fs::write(&outside, b"[]").unwrap();
    symlink(&external, &parent).unwrap();
    assert!(
        storage
            .save_history(&[Notification {
                summary: "Not written".into(),
                ..Notification::default()
            }])
            .is_err()
    );
    assert_eq!(fs::read(outside).unwrap(), b"[]");
    assert_eq!(fs::read_dir(external).unwrap().count(), 1);
}

#[test]
fn history_atomic_replacement_preserves_controlled_0755_parent_and_no_temporary_files() {
    use std::os::unix::fs::MetadataExt;
    let (directory, mut paths) = fixture();
    let parent = directory.path().join("history-parent");
    fs::create_dir(&parent).unwrap();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
    paths.history = parent.join("notification-history.json");
    let (mut storage, _) = Storage::open(paths.clone()).unwrap();
    storage
        .save_history(&[Notification {
            summary: "First".into(),
            ..Notification::default()
        }])
        .unwrap();
    let first = fs::metadata(&paths.history).unwrap();
    storage
        .save_history(&[Notification {
            summary: "Second".into(),
            ..Notification::default()
        }])
        .unwrap();
    let second = fs::metadata(&paths.history).unwrap();
    assert_ne!(first.ino(), second.ino());
    assert_eq!(second.permissions().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(&parent).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert_eq!(fs::read_dir(&parent).unwrap().count(), 1);
    assert_eq!(Storage::open(paths).unwrap().1[0].summary, "Second");
}

#[test]
fn history_external_replacement_after_load_not_overwritten() {
    let (directory, paths) = fixture();
    fs::write(&paths.history, r#"[{"summary":"Before"}]"#).unwrap();
    let (mut storage, rows) = Storage::open(paths.clone()).unwrap();
    assert_eq!(rows[0].summary, "Before");
    let replacement = directory.path().join("replacement-history.json");
    let replacement_bytes = br#"[{"summary":"Newer external restore"}]"#;
    fs::write(&replacement, replacement_bytes).unwrap();
    fs::rename(&replacement, &paths.history).unwrap();
    let result = storage.save_history(&[Notification {
        summary: "Stale local".into(),
        ..Notification::default()
    }]);
    assert!(result.is_err());
    assert_eq!(fs::read(&paths.history).unwrap(), replacement_bytes);
}

#[test]
fn history_absent_then_external_create_not_overwritten() {
    let (_directory, paths) = fixture();
    let (mut storage, rows) = Storage::open(paths.clone()).unwrap();
    assert!(rows.is_empty());
    let external = br#"[{"summary":"Created externally"}]"#;
    fs::write(&paths.history, external).unwrap();
    assert!(storage.save_history(&[Notification::default()]).is_err());
    assert_eq!(fs::read(&paths.history).unwrap(), external);
}

#[test]
fn history_deleted_after_load_not_recreated() {
    let (_directory, paths) = fixture();
    fs::write(&paths.history, br#"[{"summary":"Deleted externally"}]"#).unwrap();
    let (mut storage, rows) = Storage::open(paths.clone()).unwrap();
    fs::remove_file(&paths.history).unwrap();
    assert!(storage.save_history(&rows).is_err());
    assert!(!paths.history.exists());
}

#[test]
fn history_in_place_external_edit_after_commit_keeps_external_bytes_and_cache() {
    use std::{
        os::unix::fs::MetadataExt,
        time::{Duration, SystemTime},
    };
    let (_directory, paths) = fixture();
    let (mut storage, _) = Storage::open(paths.clone()).unwrap();
    let hint = ImageHint::from_data((1, 1, 3, false, 8, 3, vec![5, 10, 20])).unwrap();
    let saved_image = storage.save_image(&hint).unwrap();
    let row = Notification {
        summary: "First".into(),
        image: saved_image.to_string_lossy().into_owned(),
        ..Notification::default()
    };
    storage.save_history(&[row]).unwrap();
    let original = fs::metadata(&paths.history).unwrap();
    let mut external = fs::read(&paths.history).unwrap();
    let index = external.windows(5).position(|w| w == b"First").unwrap();
    external[index..index + 5].copy_from_slice(b"Other");
    fs::write(&paths.history, &external).unwrap();
    fs::File::open(&paths.history)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(946_684_800))
        .unwrap();
    let edited = fs::metadata(&paths.history).unwrap();
    assert_eq!(
        (original.dev(), original.ino(), original.len()),
        (edited.dev(), edited.ino(), edited.len())
    );
    assert_ne!(original.modified().unwrap(), edited.modified().unwrap());
    assert!(storage.save_history(&[]).is_err());
    assert_eq!(fs::read(&paths.history).unwrap(), external);
    assert!(saved_image.exists());
    // A stale history must also block cleanup, even if invoked directly.
    assert!(storage.cleanup_generated_images(&[]).is_err());
    assert!(saved_image.exists());
}

#[test]
fn history_external_new_reference_blocks_nonhistory_cleanup() {
    let (_directory, paths) = fixture();
    let (mut storage, _) = Storage::open(paths.clone()).unwrap();
    let hint = ImageHint::from_data((1, 1, 3, false, 8, 3, vec![5, 10, 20])).unwrap();
    let saved = storage.save_image(&hint).unwrap();
    // Simulate an external restore while a live-only image is owned by Shell.
    let row = Notification {
        summary: "Restored externally".into(),
        image: saved.to_string_lossy().into_owned(),
        ..Notification::default()
    };
    let external = Value::Array(vec![to_json(&row)]).serialize(true);
    fs::write(&paths.history, external.as_bytes()).unwrap();
    // A non-history transition (e.g. closing a live banner) must not delete
    // a file that the external history now references.
    assert!(storage.cleanup_generated_images(&[]).is_err());
    assert!(saved.exists());
    assert_eq!(fs::read_to_string(&paths.history).unwrap(), external);
}

#[test]
fn settings_external_removed_app_not_recreated_by_stale_mode_edit() {
    let (_directory, paths) = fixture();
    let group = application_group("org.example.App");
    let mut settings = Settings::new(paths.settings.clone());
    settings.set_value(&format!("{group}/Name"), "Old app");
    settings.set_int(&format!("{group}/Mode"), 1);
    settings.set_value("Preserve/Unrelated", "unchanged");
    settings.sync().unwrap();
    let (mut storage, _) = Storage::open(paths.clone()).unwrap();
    assert_eq!(
        storage.settings().application_mode("org.example.App"),
        ApplicationMode::CenterOnly
    );
    let mut external = Settings::new(paths.settings.clone());
    external.remove(&group);
    external.sync().unwrap();
    let bytes = fs::read(&paths.settings).unwrap();
    assert!(
        storage
            .set_application_mode("org.example.App", ApplicationMode::Off)
            .is_err()
    );
    assert_eq!(fs::read(&paths.settings).unwrap(), bytes);
    assert!(
        !Storage::open(paths)
            .unwrap()
            .0
            .settings()
            .applications
            .contains_key("org.example.App")
    );
}

#[test]
fn settings_existing_current_group_edit_preserves_external_unrelated_values() {
    let (_directory, paths) = fixture();
    let key = "org.example/%🦀";
    let group = application_group(key);
    let mut settings = Settings::new(paths.settings.clone());
    settings.set_value(&format!("{group}/Name"), "Before");
    settings.set_value(&format!("{group}/Icon"), "before-icon");
    settings.set_int(&format!("{group}/Mode"), 1);
    settings.set_value("Preserve/Unrelated", "seed");
    settings.sync().unwrap();
    let (mut storage, _) = Storage::open(paths.clone()).unwrap();
    let mut external = Settings::new(paths.settings.clone());
    external.set_value(&format!("{group}/Name"), "Updated externally");
    external.set_value("Preserve/Unrelated", "changed externally");
    external.set_value("Preserve/New", "new after open");
    external.sync().unwrap();
    assert!(
        storage
            .set_application_mode(key, ApplicationMode::Off)
            .unwrap()
    );
    let (reopened, _) = Storage::open(paths.clone()).unwrap();
    let app = &reopened.settings().applications[key];
    assert_eq!(app.mode, ApplicationMode::Off);
    assert_eq!(app.name, "Updated externally");
    assert_eq!(app.icon, "before-icon");
    assert_eq!(reopened.settings().applications.len(), 1);
    let readback = Settings::new(paths.settings);
    assert_eq!(
        readback.string_value("Preserve/Unrelated", ""),
        "changed externally"
    );
    assert_eq!(readback.string_value("Preserve/New", ""), "new after open");
}

#[test]
fn settings_removed_file_not_recreated_by_stale_mode_edit() {
    let (_directory, paths) = fixture();
    let group = application_group("known");
    let mut settings = Settings::new(paths.settings.clone());
    settings.set_int(&format!("{group}/Mode"), 1);
    settings.sync().unwrap();
    let (mut storage, _) = Storage::open(paths.clone()).unwrap();
    fs::remove_file(&paths.settings).unwrap();
    assert!(
        storage
            .set_application_mode("known", ApplicationMode::Off)
            .is_err()
    );
    assert!(!paths.settings.exists());
}

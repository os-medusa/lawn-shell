// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use crate::notification::model::ApplicationMode;
use lawn_toolkit::base::file::TemporaryDirectory;
use std::{fs, os::unix::fs::symlink};

fn settings(keys: &[&str]) -> NotificationSettings {
    let mut s = NotificationSettings::default();
    for key in keys {
        s.applications.insert(
            (*key).into(),
            Application {
                key: (*key).into(),
                name: format!("stored:{key}"),
                icon: "stored-icon".into(),
                mode: ApplicationMode::CenterOnly,
            },
        );
    }
    s
}

fn entry(name: &str, icon: &str, flags: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName={name}\nIcon={icon}\nExec=not-to-be-executed\n{flags}\n"
    )
}

fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

#[test]
fn precedence_hidden_malformed_missing_and_unpersisted() {
    let tmp = TemporaryDirectory::new().unwrap();
    let high = tmp.path().join("high");
    let low = tmp.path().join("low");
    let keys = settings(&["Exact", "Masked", "Malformed", "Missing", "CASE"]);
    write(&high, "Exact.desktop", &entry("High", "high-icon", ""));
    write(&low, "Exact.desktop", &entry("Low", "low-icon", ""));
    write(
        &high,
        "Masked.desktop",
        "[Desktop Entry]\nType=Application\nHidden=true\n",
    );
    write(&low, "Masked.desktop", &entry("Low", "low-icon", ""));
    write(&high, "Malformed.desktop", "not a desktop entry");
    write(
        &low,
        "Malformed.desktop",
        &entry("Fallback", "fallback-icon", ""),
    );
    write(&low, "case.desktop", &entry("Case mismatch", "", ""));
    write(&low, "Unpersisted.desktop", &entry("Not listed", "", ""));
    let rows = resolve_existing(&keys, &[high, low], "C").unwrap();
    assert_eq!(
        rows.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(),
        ["Malformed", "Exact"]
    );
    assert_eq!(rows[1].name, "High");
    assert_eq!(rows[1].icon, "high-icon");
    assert_eq!(rows[1].mode, ApplicationMode::CenterOnly);
}

#[test]
fn labels_icons_nodisplay_and_localization() {
    let tmp = TemporaryDirectory::new().unwrap();
    let root = tmp.path().to_path_buf();
    let mut keys = settings(&["Localized", "NoDisplay", "EmptyStored"]);
    keys.applications
        .get_mut("EmptyStored")
        .unwrap()
        .name
        .clear();
    write(
        &root,
        "Localized.desktop",
        &entry("Base", "", "Name[ru]=Русский"),
    );
    write(
        &root,
        "NoDisplay.desktop",
        &entry("Do not replace", "desktop-icon", "NoDisplay=true"),
    );
    write(
        &root,
        "EmptyStored.desktop",
        &entry("Do not replace", "", "NoDisplay=true"),
    );
    let rows = resolve_existing(&keys, std::slice::from_ref(&root), "ru_RU").unwrap();
    let by_id = |id: &str| rows.iter().find(|r| r.key == id).unwrap();
    assert_eq!(by_id("Localized").name, "Русский");
    assert_eq!(by_id("Localized").icon, "stored-icon");
    assert_eq!(by_id("NoDisplay").name, "stored:NoDisplay");
    assert_eq!(by_id("NoDisplay").icon, "desktop-icon");
    assert_eq!(by_id("EmptyStored").name, "EmptyStored");
    // Empty input uses explicit neutral C, never Toolkit's host settings fallback.
    let rows = resolve_existing(&keys, &[root], "").unwrap();
    assert_eq!(
        rows.iter().find(|r| r.key == "Localized").unwrap().name,
        "Base"
    );
}

#[test]
fn nested_ids_and_same_root_collision_follow_toolkit_path_order() {
    let tmp = TemporaryDirectory::new().unwrap();
    let root = tmp.path().to_path_buf();
    let keys = settings(&["org-example-App", "org-other-App", "org/example/App"]);
    write(&root, "org/example/App.desktop", &entry("Nested", "", ""));
    write(&root, "org-example-App.desktop", &entry("Flat", "", ""));
    write(&root, "org/other/App.desktop", &entry("Other", "", ""));
    let rows = resolve_existing(&keys, std::slice::from_ref(&root), "C").unwrap();
    assert_eq!(rows.len(), 2);
    let expected = if root.join("org/example/App.desktop") < root.join("org-example-App.desktop") {
        "Nested"
    } else {
        "Flat"
    };
    assert_eq!(
        rows.iter()
            .find(|r| r.key == "org-example-App")
            .unwrap()
            .name,
        expected
    );
    assert_eq!(
        rows.iter().find(|r| r.key == "org-other-App").unwrap().name,
        "Other"
    );
}

#[test]
fn symlink_files_dirs_and_root_are_never_traversed() {
    let tmp = TemporaryDirectory::new().unwrap();
    let root = tmp.path().join("root");
    let outside = tmp.path().join("outside");
    let linked_root = tmp.path().join("linked");
    fs::create_dir(&root).unwrap();
    write(&outside, "File.desktop", &entry("Outside", "", ""));
    write(&outside, "Child.desktop", &entry("Outside", "", ""));
    symlink(outside.join("File.desktop"), root.join("File.desktop")).unwrap();
    symlink(&outside, root.join("dir")).unwrap();
    symlink(&outside, &linked_root).unwrap();
    let keys = settings(&["File", "dir-Child", "Child"]);
    assert!(
        resolve_existing(&keys, &[root, linked_root], "C")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn removal_and_no_read_of_unmatched_file() {
    let tmp = TemporaryDirectory::new().unwrap();
    let root = tmp.path().to_path_buf();
    let keys = settings(&["Known", "Other"]);
    write(&root, "Known.desktop", &entry("Known", "", ""));
    let unmatched = fs::File::create(root.join("Unexpected.desktop")).unwrap();
    unmatched.set_len(MAX_FILE_BYTES + 1).unwrap();
    let rows = resolve_existing(&keys, std::slice::from_ref(&root), "C").unwrap();
    assert_eq!(rows.len(), 1);
    fs::remove_file(root.join("Known.desktop")).unwrap();
    assert!(resolve_existing(&keys, &[root], "C").unwrap().is_empty());
}

#[test]
fn bounds_fail_closed_matching_file_and_invalid_root() {
    let tmp = TemporaryDirectory::new().unwrap();
    let root = tmp.path().to_path_buf();
    let keys = settings(&["Known"]);
    let huge = fs::File::create(root.join("Known.desktop")).unwrap();
    huge.set_len(MAX_FILE_BYTES + 1).unwrap();
    assert!(resolve_existing(&keys, &[root], "C").is_err());
    assert!(resolve_existing(&keys, &[PathBuf::from("relative")], "C").is_err());
    assert!(resolve_existing(&keys, &vec![PathBuf::from("/never"); MAX_ROOTS + 1], "C").is_err());
}

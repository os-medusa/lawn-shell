// SPDX-License-Identifier: GPL-3.0-only
use super::*;

fn row(key: &str, kind: Kind, text: &str, files: &[&str]) -> ClipboardEntry {
    ClipboardEntry {
        key: key.into(),
        kind,
        text: text.into(),
        files: files.iter().map(|s| (*s).into()).collect(),
        ..ClipboardEntry::default()
    }
}

#[test]
fn source_simple_unicode_fold_and_file_basename_search() {
    let items = [
        row("a", Kind::Text, "Σ Κ Straße", &[]),
        row(
            "b",
            Kind::Files,
            "/secret/path/Kelvin.txt",
            &["/secret/path/Kelvin.txt"],
        ),
        row("c", Kind::Image, "", &[]),
    ];
    let mut picker = PickerState::default();
    picker.refresh(&items, 1);
    assert_eq!(picker.rows().len(), 3);
    picker.set_filter("ς", &items, 1);
    assert_eq!(picker.rows(), &[0]);
    picker.set_filter("kelvin", &items, 1);
    assert_eq!(picker.rows(), &[1]);
    picker.set_filter("secret/path", &items, 1);
    assert!(picker.rows().is_empty());
    picker.set_filter("STRASSE", &items, 1);
    assert!(picker.rows().is_empty()); // simple, not full, folding
    picker.set_filter("", &items, 1);
    assert_eq!(picker.rows(), &[0, 1, 2]);
}

#[test]
fn source_titles_details_and_locale_seams() {
    let locale = Locale::new("C");
    let text = row("a", Kind::Text, "  alpha\n beta  ", &[]);
    assert_eq!(
        title(
            &text,
            &locale,
            |m| m.neutral_pattern().into(),
            |_, _| panic!()
        ),
        "alpha beta"
    );
    let files = row(
        "b",
        Kind::Files,
        "/missing/a\n/missing/b",
        &["/missing/a", "/missing/b"],
    );
    assert_eq!(
        title(
            &files,
            &locale,
            |m| m.neutral_pattern().into(),
            |_, _| panic!()
        ),
        "2 Files"
    );
    assert_eq!(detail(&files), Some("/missing/a\n/missing/b"));
    let one = row("c", Kind::Files, "/missing/name", &["/missing/name"]);
    assert_eq!(
        title(
            &one,
            &locale,
            |m| m.neutral_pattern().into(),
            |_, _| panic!()
        ),
        "name"
    );
    let image = ClipboardEntry {
        copied: Some(-1001),
        ..row("d", Kind::Image, "", &[])
    };
    let label = title(
        &image,
        &locale,
        |m| m.neutral_pattern().into(),
        |seconds, _| {
            assert_eq!(seconds, -1); // source uses /1000, not floor
            "08:00".into()
        },
    );
    assert_eq!(label, "Image, 08:00");
    assert!(detail(&image).is_none());
}

#[test]
fn stale_row_pins_no_longer_apply_after_filter_or_store_change() {
    let mut items = vec![
        row("a", Kind::Text, "first", &[]),
        row("b", Kind::Text, "second", &[]),
    ];
    let mut picker = PickerState::default();
    picker.refresh(&items, 3);
    let pin = picker.pin_current(&items, 3).unwrap();
    assert!(picker.accepts_row_pin(&pin, &items, 3));
    picker.set_filter("second", &items, 3);
    assert!(!picker.accepts_row_pin(&pin, &items, 3));
    let fresh = picker.pin_current(&items, 3).unwrap();
    assert_eq!(fresh.key(), "b");
    items.reverse();
    picker.refresh(&items, 4);
    assert!(!picker.accepts_row_pin(&fresh, &items, 4));
    assert!(picker.pin_current(&items, 4).is_some());
}

#[test]
fn picker_keyboard_clear_confirmation_and_semantic_delivery_only() {
    let items = (0..10)
        .map(|n| row(&n.to_string(), Kind::Text, &format!("item {n}"), &[]))
        .collect::<Vec<_>>();
    let mut picker = PickerState::default();
    picker.refresh(&items, 1);
    assert_eq!(
        picker.handle_key(PickerKey::PageDown, &items, 1),
        PickerAction::None
    );
    assert_eq!(picker.current_index(), Some(6));
    assert!(
        matches!(picker.handle_key(PickerKey::Enter { shift: true }, &items, 1), PickerAction::Copy(pin) if pin.key()=="6")
    );
    assert!(
        matches!(picker.handle_key(PickerKey::Enter { shift: false }, &items, 1), PickerAction::Paste(pin) if pin.key()=="6")
    );
    assert!(
        matches!(picker.handle_key(PickerKey::Delete { shift: false }, &items, 1), PickerAction::Remove(pin) if pin.key()=="6")
    );
    assert_eq!(
        picker.handle_key(PickerKey::Delete { shift: true }, &items, 1),
        PickerAction::None
    );
    assert!(picker.confirming_clear());
    assert_eq!(
        picker.handle_key(PickerKey::Escape, &items, 1),
        PickerAction::None
    );
    assert!(!picker.confirming_clear());
    picker.handle_key(PickerKey::Delete { shift: true }, &items, 1);
    let PickerAction::Clear(pin) = picker.handle_key(PickerKey::Enter { shift: false }, &items, 1)
    else {
        panic!()
    };
    assert!(picker.take_clear_pin(&pin, 1));
    assert!(!picker.take_clear_pin(&pin, 1));
    picker.refresh(&items, 2);
    assert!(!picker.take_clear_pin(&pin, 2));
    picker.set_filter("item 1", &items, 2);
    assert_eq!(
        picker.handle_key(PickerKey::Escape, &items, 2),
        PickerAction::None
    );
    assert_eq!(picker.filter(), "");
    assert_eq!(
        picker.handle_key(PickerKey::Escape, &items, 2),
        PickerAction::Close
    );
}

#[test]
fn stale_clear_overlay_cancelled_when_new_copy_arrives() {
    let mut items = vec![row("a", Kind::Text, "old", &[])];
    let mut picker = PickerState::default();
    picker.refresh(&items, 1);
    picker.handle_key(PickerKey::Delete { shift: true }, &items, 1);
    assert!(picker.confirming_clear());
    items.insert(0, row("b", Kind::Text, "new", &[]));
    picker.refresh(&items, 2);
    assert!(!picker.confirming_clear());
    assert!(!matches!(
        picker.handle_key(PickerKey::Enter { shift: false }, &items, 2),
        PickerAction::Clear(_)
    ));
}

#[test]
fn malformed_raw_snapshot_and_mouse_selection_revoke_local_clear_pin() {
    let mut picker = PickerState::default();
    let valid = ClipboardEntry {
        key: "abc".into(),
        kind: Kind::Text,
        text: "fixture".into(),
        ..Default::default()
    };
    picker.refresh(std::slice::from_ref(&valid), 1);
    picker.handle_key(
        PickerKey::Delete { shift: true },
        std::slice::from_ref(&valid),
        1,
    );
    let PickerAction::Clear(clear) = picker.handle_key(
        PickerKey::Enter { shift: false },
        std::slice::from_ref(&valid),
        1,
    ) else {
        panic!()
    };
    picker.select(0);
    assert!(!picker.take_clear_pin(&clear, 1));
    let malformed = ClipboardEntry {
        key: "abc".into(),
        text: "x".repeat(32769),
        ..Default::default()
    };
    picker.refresh(std::slice::from_ref(&malformed), 2);
    assert!(picker.rows().is_empty());
    assert!(
        picker
            .pin_current(std::slice::from_ref(&malformed), 2)
            .is_none()
    );
    assert!(detail(&malformed).is_none());
    picker.refresh(&[valid.clone(), valid], 3);
    assert!(picker.rows().is_empty());
}

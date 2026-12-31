use super::*;
use crate::{
    application_catalog::{Catalog, Stamp},
    launcher::{launch::EntryKind, model::App},
};
fn record(id: &str, icon: &str, dock: Option<&str>) -> Record {
    Record {
        app: App {
            id: id.into(),
            name: "Fixture".into(),
            generic_name: String::new(),
            comment: String::new(),
            icon: icon.into(),
            categories: vec![],
        },
        kind: EntryKind::Desktop,
        launcher_visible: true,
        dock_id: dock.map(str::to_owned),
        notification: None,
    }
}
#[test]
fn exact_current_shared_reference_and_no_alias_guess() {
    let mut c = Catalog::default();
    assert!(c.begin(1));
    assert!(c.replace(
        Stamp {
            owner: 1,
            revision: 1
        },
        vec![
            record("source", "org.example.App", Some("explicit.desktop")),
            record("other", "other-icon", None)
        ]
    ));
    let icons = c.current().unwrap().display_icons();
    let g = c.generation();
    let a = icons.launcher(g, "source", "org.example.App").unwrap();
    let d = icons.dock(g, "explicit.desktop").unwrap();
    assert!(std::ptr::eq(a, d));
    assert_eq!(a.entry_id(), "source");
    assert_eq!(a.generation(), g);
    assert!(icons.launcher(g, "source", "other-icon").is_none());
    assert!(icons.dock(g, "source.desktop").is_none());
    assert!(icons.dock(g + 1, "explicit.desktop").is_none());
    assert!(c.invalidate(Stamp {
        owner: 1,
        revision: 2
    }));
    assert!(c.current().is_none());
    assert!(
        icons
            .launcher(c.generation(), "source", "org.example.App")
            .is_none()
    );
}
#[test]
fn filename_uri_and_bundle_path_are_never_theme_references() {
    for bad in [
        "",
        "/fixture/a.svg",
        "../a",
        "foo/bar",
        "file:///a",
        "https:icon",
        "a.svg",
        "a.PNG",
        "a.xpm",
        "a..b",
        "a.",
        "_hidden",
        "a b",
        "é",
    ] {
        assert!(!theme_name(bad), "{bad:?}");
    }
    for good in [
        "org.example.App",
        "application-x-executable",
        "foo_bar",
        "a",
    ] {
        assert!(theme_name(good));
    }
    let mut b = record("bundle", "/fixture/bundle.svg", Some("bundle.desktop"));
    b.kind = EntryKind::Bundle;
    let icons = DisplayIcons::from_records(1, &[b]);
    assert!(icons.launcher(1, "bundle", "/fixture/bundle.svg").is_none());
    assert!(icons.dock(1, "bundle.desktop").is_none());
}
#[test]
fn lookup_admission_bounded_by_exact_theme_size_scale_and_generation() {
    let icons = DisplayIcons::from_records(1, &[record("a", "app-icon", None)]);
    let icon = icons.launcher(1, "a", "app-icon").unwrap();
    let mut seen = LookupAdmission::default();
    assert!(!seen.admit(icon, 2, "Cutefish", 48, 1.));
    assert!(!seen.admit(icon, 1, "/path", 48, 1.));
    assert!(!seen.admit(icon, 1, "Cutefish", 0, 1.));
    assert!(!seen.admit(icon, 1, "Cutefish", 48, f64::NAN));
    assert!(seen.admit(icon, 1, "Cutefish", 48, 1.1));
    assert!(seen.admit(icon, 1, "Cutefish", 48, 1.9));
    assert_eq!(seen.seen.len(), 1);
    for i in 0..MAX_LOOKUPS - 1 {
        assert!(seen.admit(icon, 1, &format!("theme-{i}"), 48, 1.));
    }
    assert_eq!(seen.seen.len(), MAX_LOOKUPS);
    assert!(!seen.admit(icon, 1, "overflow", 48, 1.));
    assert!(seen.admit(icon, 1, "Cutefish", 48, 2.));
}

#[test]
fn shared_name_admission_checks_tray_name_before_same_lookup_budget() {
    let mut seen = LookupAdmission::default();
    for bad in [
        "/tmp/status.svg",
        "../secret",
        "status.PNG",
        "http:icon",
        "bad name",
    ] {
        assert!(!seen.admit_name(bad, "Cutefish", 16, 1.));
    }
    assert!(seen.seen.is_empty());
    let icons = DisplayIcons::from_records(1, &[record("a", "status-icon", None)]);
    let icon = icons.launcher(1, "a", "status-icon").unwrap();
    assert!(seen.admit(icon, 1, "Cutefish", 16, 1.));
    assert!(seen.admit_name("status-icon", "Cutefish", 16, 1.));
    assert_eq!(seen.seen.len(), 1);
}

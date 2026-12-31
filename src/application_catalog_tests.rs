use super::*;
use crate::notification::model::ApplicationMode;
fn record(id: &str) -> Record {
    Record {
        app: App {
            id: id.into(),
            name: format!("Name {id}"),
            generic_name: String::new(),
            comment: String::new(),
            icon: format!("icon-{id}"),
            categories: vec![],
        },
        kind: EntryKind::Desktop,
        launcher_visible: true,
        dock_id: None,
        notification: None,
    }
}
fn stamp(owner: u64, revision: u64) -> Stamp {
    Stamp { owner, revision }
}
#[test]
fn one_exact_ordered_snapshot_two_projections_no_suffix_guess() {
    let mut c = Catalog::default();
    assert!(c.begin(1));
    let mut z = record("zeta");
    z.dock_id = Some("explicit-z.desktop".into());
    let mut bundle = record("bundle-source");
    bundle.kind = EntryKind::Bundle;
    bundle.dock_id = Some("explicit-bundle.desktop".into());
    let alpha = record("alpha");
    assert!(c.replace(stamp(1, 1), vec![z, bundle, alpha]));
    let s = c.current().unwrap();
    assert_eq!(
        s.launcher()
            .iter()
            .map(|e| e.app.id.as_str())
            .collect::<Vec<_>>(),
        ["zeta", "bundle-source", "alpha"]
    );
    assert!(s.launcher().iter().all(|e| e.revision == s.generation()));
    assert_eq!(
        s.dock().iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
        ["explicit-z.desktop", "explicit-bundle.desktop"]
    );
    assert!(!s.dock().iter().any(|a| a.id == "alpha.desktop"));
}
#[test]
fn invalid_alias_duplicates_and_stale_catalog_cannot_revive() {
    let mut c = Catalog::default();
    assert!(c.begin(1));
    let mut a = record("a");
    a.dock_id = Some("same.desktop".into());
    let mut b = record("b");
    b.dock_id = Some("same.desktop".into());
    assert!(c.replace(stamp(1, 1), vec![a.clone()]));
    assert!(!c.replace(stamp(1, 2), vec![a.clone(), b]));
    assert!(c.current().is_none());
    assert!(!c.replace(stamp(1, 1), vec![a.clone()]));
    assert!(!c.replace(stamp(1, 2), vec![a.clone()]));
    assert!(c.current().is_none());
    assert!(c.replace(stamp(1, 3), vec![a.clone()]));
    assert!(!c.replace(stamp(1, 2), vec![]));
    assert_eq!(c.current().unwrap().stamp(), stamp(1, 3));
    assert!(c.invalidate(stamp(1, 4)));
    assert!(c.current().is_none());
    assert!(!c.replace(stamp(1, 4), vec![a.clone()]));
    assert!(c.begin(2));
    assert!(!c.replace(stamp(1, 99), vec![a.clone()]));
    assert!(c.replace(stamp(2, 1), vec![a.clone()]));
    assert!(!c.begin(2));
    assert!(!c.replace(stamp(2, 2), vec![a.clone(), a]));
    assert!(c.current().is_none());
}
#[test]
fn notification_exact_existing_key_mode_and_nodisplay_preserved() {
    let mut c = Catalog::default();
    assert!(c.begin(1));
    let mut show = record("saved-a");
    show.notification = Some(NotificationLink {
        key: "saved-a".into(),
        display: NotificationDisplay::Shown,
    });
    let mut muted = record("saved-b");
    muted.app.icon.clear();
    muted.launcher_visible = false;
    muted.notification = Some(NotificationLink {
        key: "saved-b".into(),
        display: NotificationDisplay::NoDisplay,
    });
    let mut unconfigured = record("missing");
    unconfigured.notification = Some(NotificationLink {
        key: "missing".into(),
        display: NotificationDisplay::Shown,
    });
    assert!(c.replace(stamp(1, 1), vec![show, muted, unconfigured]));
    let mut settings = NotificationSettings::default();
    let app = |key: &str| NotificationApp {
        key: key.into(),
        name: "Old label".into(),
        icon: "old-icon".into(),
        mode: ApplicationMode::Off,
    };
    for key in ["saved-a", "saved-b", "registry-c"] {
        settings.applications.insert(key.into(), app(key));
    }
    let rows = c.current().unwrap().notifications(&settings, str::cmp);
    assert_eq!(rows.len(), 2);
    let a = rows.iter().find(|r| r.key == "saved-a").unwrap();
    let b = rows.iter().find(|r| r.key == "saved-b").unwrap();
    assert_eq!(
        (a.name.as_str(), a.icon.as_str(), a.mode),
        ("Name saved-a", "icon-saved-a", ApplicationMode::Off)
    );
    assert_eq!(
        (b.name.as_str(), b.icon.as_str(), b.mode),
        ("Old label", "old-icon", ApplicationMode::Off)
    );
    assert_eq!(settings.applications["saved-a"].name, "Old label");
}
#[test]
fn bundle_notification_and_duplicate_notification_identity_reject() {
    let mut c = Catalog::default();
    assert!(c.begin(1));
    let link = NotificationLink {
        key: "same".into(),
        display: NotificationDisplay::Shown,
    };
    let mut b = record("bundle");
    b.kind = EntryKind::Bundle;
    b.notification = Some(link.clone());
    assert!(!c.replace(stamp(1, 1), vec![b]));
    let mut a = record("a");
    a.notification = Some(link.clone());
    let mut b = record("b");
    b.notification = Some(link);
    assert!(!c.replace(stamp(1, 2), vec![a, b]));
    assert!(c.current().is_none());
}

#[test]
fn actual_launcher_and_dock_gates_lose_catalog_and_reaccept_new_owner() {
    use crate::{
        dock::model::{Intent as DockIntent, Operation as DockOp, Scope},
        launcher::{
            launch::{ContextPin, Launcher, ViewPin},
            model::Layout,
        },
    };
    let mut catalog = Catalog::default();
    let mut launcher = Launcher::new(Layout::default());
    let mut dock = DockModel::default();
    let scope = Scope {
        connection: 1,
        session: 1,
        epoch: 1,
    };
    assert!(dock.begin(scope));
    assert!(dock.observe(scope, 1, vec![]));
    assert!(launcher.observe_context(
        1,
        Some(ContextPin {
            authority: 1,
            session: 1,
            output: 1
        })
    ));
    let mut a = record("alpha");
    a.dock_id = Some("explicit.desktop".into());
    assert!(catalog.begin(1));
    assert!(catalog.replace(stamp(1, 1), vec![a.clone()]));
    assert!(catalog.apply_launcher(&mut launcher));
    assert!(catalog.apply_dock(&mut dock, scope, vec!["explicit.desktop".into()]));
    let first = catalog.generation();
    let projection = dock.project().unwrap();
    assert!(projection.rows[0].installed);
    let old_dock = DockIntent {
        stamp: projection.stamp,
        operation: DockOp::Launch("explicit.desktop".into()),
    };
    assert!(dock.current_proposal(&old_dock));
    let old_launcher = ViewPin {
        context: ContextPin {
            authority: 1,
            session: 1,
            output: 1,
        },
        context_revision: 1,
        catalog: first,
        frame: 1,
    };
    assert!(launcher.presented(old_launcher, vec!["alpha".into()]));
    assert!(catalog.invalidate(stamp(1, 2)));
    assert!(catalog.apply_launcher(&mut launcher));
    assert!(catalog.apply_dock(&mut dock, scope, vec!["explicit.desktop".into()]));
    assert!(!dock.project().unwrap().rows[0].installed);
    assert!(!dock.current_proposal(&old_dock));
    assert!(launcher.request_launch(old_launcher, "alpha").is_none());
    assert!(catalog.begin(2));
    assert!(catalog.replace(stamp(2, 1), vec![a]));
    assert!(catalog.generation() > first);
    assert!(catalog.apply_launcher(&mut launcher));
    assert!(catalog.apply_dock(&mut dock, scope, vec!["explicit.desktop".into()]));
    assert!(dock.project().unwrap().rows[0].installed);
    assert!(!dock.current_proposal(&old_dock));
    assert!(launcher.request_launch(old_launcher, "alpha").is_none());
    let next = ViewPin {
        catalog: catalog.generation(),
        frame: 2,
        ..old_launcher
    };
    assert!(launcher.presented(next, vec!["alpha".into()]));
    let request = launcher.request_launch(next, "alpha").unwrap();
    assert_eq!(request.catalog_revision(), catalog.generation());
    assert_eq!(request.entry_revision(), catalog.generation());
    // Typed inert request only; no actual launch or receipt.
}

#[test]
fn unresolved_bundle_dock_mapping_never_inferred_invalid_alias_rejected() {
    let mut c = Catalog::default();
    assert!(c.begin(1));
    let mut b = record("bundle-origin");
    b.kind = EntryKind::Bundle;
    assert!(c.replace(stamp(1, 1), vec![b.clone()]));
    assert!(c.current().unwrap().dock().is_empty());
    b.dock_id = Some("/bundle/path".into());
    assert!(!c.replace(stamp(1, 2), vec![b]));
    assert!(c.current().is_none());
    assert!(
        c.notification_projection(&NotificationSettings::default(), str::cmp)
            .is_empty()
    );
}

#[test]
fn contradictory_notification_key_even_if_existing_is_not_a_registry_relation() {
    let mut c = Catalog::default();
    assert!(c.begin(1));
    let mut r = record("source-id");
    r.notification = Some(NotificationLink {
        key: "other-installed-id".into(),
        display: NotificationDisplay::Shown,
    });
    assert!(!c.replace(stamp(1, 1), vec![r]));
    assert!(c.current().is_none());
}

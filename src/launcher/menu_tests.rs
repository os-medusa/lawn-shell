use super::*;
use crate::launcher::{
    launch::ContextPin,
    model::{App, Layout},
};
fn app(id: &str) -> App {
    App {
        id: id.into(),
        name: id.into(),
        generic_name: String::new(),
        comment: String::new(),
        icon: String::new(),
        categories: vec!["Utility".into()],
    }
}
fn fixture() -> Model {
    let mut m = Model::new(Layout::default());
    m.reconcile(vec![app("a"), app("b"), app("c")]);
    m
}
fn pin(frame: u64) -> ViewPin {
    ViewPin {
        context: ContextPin {
            authority: 1,
            session: 2,
            output: 3,
        },
        context_revision: 4,
        catalog: 5,
        frame,
    }
}
fn frame<'a>(scope: &'a Scope, visible: &'a [String]) -> Frame<'a> {
    Frame {
        pin: pin(6),
        scope,
        visible,
        has_categories: true,
        categories_control_visible: true,
    }
}
fn entry(id: &str, kind: EntryKind) -> VerifiedEntry {
    VerifiedEntry {
        app: app(id),
        revision: 1,
        kind,
    }
}
fn target(scope: Scope, id: &str) -> Target {
    Target::Item {
        scope,
        id: id.into(),
    }
}
#[test]
fn exact_source_choices_filter_and_bundle() {
    let mut m = fixture();
    let root = Scope::Root;
    let ids = vec!["a".into()];
    let f = frame(&root, &ids);
    let desktop = entry("a", EntryKind::Desktop);
    let menu = project(&f, &m, Some(&desktop), target(root.clone(), "a")).unwrap();
    assert_eq!(
        menu.items()
            .iter()
            .map(|i| i.label.as_str())
            .collect::<Vec<_>>(),
        ["Open", "New Folder", "Send to Desktop", "Add to Favorites"]
    );
    m.set_query("a");
    let bundle = entry("a", EntryKind::Bundle);
    let menu = project(&f, &m, Some(&bundle), target(root.clone(), "a")).unwrap();
    assert_eq!(
        menu.items()
            .iter()
            .map(|i| i.label.as_str())
            .collect::<Vec<_>>(),
        ["Open", "Add to Favorites"]
    );
}
#[test]
fn scope_leaf_and_current_destinations_only() {
    let mut m = fixture();
    let parent = m.create_folder("a", "Parent").unwrap();
    let other = m.create_folder("b", "Other").unwrap();
    let scope = Scope::Folder(parent.clone());
    let ids = vec!["a".into(), "b".into()];
    let f = frame(&scope, &ids);
    assert!(project(&f, &m, None, target(scope.clone(), "b")).is_none());
    assert!(project(&f, &m, None, target(Scope::Root, "a")).is_none());
    let menu = project(&f, &m, None, target(scope.clone(), "a")).unwrap();
    assert!(menu.items().iter().any(|i| i.action
        == Action::RemoveFromFolder {
            folder: parent.clone(),
            id: "a".into()
        }));
    assert!(menu.items().iter().any(|i| i.action
        == Action::MoveTo {
            id: "a".into(),
            folder: other.clone()
        }));
    assert!(!menu.items().iter().any(|i| i.action
        == Action::MoveTo {
            id: "a".into(),
            folder: parent.clone()
        }));
    assert!(m.ungroup(&other));
    assert!(
        menu.select(
            &f,
            &m,
            None,
            &Action::MoveTo {
                id: "a".into(),
                folder: other
            }
        )
        .is_none()
    );
}
#[test]
fn exact_favorite_and_desktop_revision_stale_menu_consumed() {
    let mut m = fixture();
    let root = Scope::Root;
    let ids = vec!["a".into()];
    let mut f = frame(&root, &ids);
    let e = entry("a", EntryKind::Desktop);
    let action = Action::Favorite {
        id: "a".into(),
        value: true,
    };
    let menu = project(&f, &m, Some(&e), target(root.clone(), "a")).unwrap();
    assert_eq!(menu.select(&f, &m, Some(&e), &action), Some(action.clone()));
    let menu = project(&f, &m, Some(&e), target(root.clone(), "a")).unwrap();
    assert!(m.set_favorite("a", true));
    assert!(menu.select(&f, &m, Some(&e), &action).is_none());
    let menu = project(&f, &m, Some(&e), target(root.clone(), "a")).unwrap();
    let changed = VerifiedEntry {
        revision: 2,
        ..e.clone()
    };
    assert!(
        menu.select(
            &f,
            &m,
            Some(&changed),
            &Action::Desktop {
                id: "a".into(),
                entry_revision: 1
            }
        )
        .is_none()
    );
    let menu = project(&f, &m, Some(&e), target(root.clone(), "a")).unwrap();
    f.pin = pin(7);
    assert!(
        menu.select(
            &f,
            &m,
            Some(&e),
            &Action::Favorite {
                id: "a".into(),
                value: false
            }
        )
        .is_none()
    );
}
#[test]
fn unavailable_control_duplicate_frame_and_wrong_entry_reject() {
    let m = fixture();
    let root = Scope::Root;
    let dup = vec!["a".into(), "a".into()];
    assert!(project(&frame(&root, &dup), &m, None, target(root.clone(), "a")).is_none());
    let ids = vec!["a".into()];
    let mut f = frame(&root, &ids);
    let wrong = entry("b", EntryKind::Desktop);
    let menu = project(&f, &m, Some(&wrong), target(root.clone(), "a")).unwrap();
    assert!(
        !menu
            .items()
            .iter()
            .any(|i| matches!(i.action, Action::Desktop { .. }))
    );
    assert!(project(&f, &m, None, Target::Categories).is_some());
    f.categories_control_visible = false;
    assert!(project(&f, &m, None, Target::Categories).is_none());
    f.has_categories = false;
    let menu = project(&f, &m, None, target(root.clone(), "a")).unwrap();
    assert!(
        !menu
            .items()
            .iter()
            .any(|i| matches!(i.action, Action::Favorite { .. }))
    );
}

#[test]
fn reopened_same_projection_has_distinct_one_shot_menu_ticket() {
    let m = fixture();
    let scope = Scope::Root;
    let ids = vec!["a".into()];
    let frame = frame(&scope, &ids);
    let mut owner = MenuOwner::default();
    let old = owner
        .open(&frame, &m, None, target(scope.clone(), "a"))
        .unwrap();
    let next = owner
        .open(&frame, &m, None, target(scope.clone(), "a"))
        .unwrap();
    let choice = Action::Favorite {
        id: "a".into(),
        value: true,
    };
    assert_ne!(old.ticket(), next.ticket());
    assert!(!owner.close(old.ticket(), old.pin()));
    assert!(
        owner
            .select(old.ticket(), &frame, &m, None, &choice)
            .is_none()
    );
    assert_eq!(
        owner.select(next.ticket(), &frame, &m, None, &choice),
        Some(choice.clone())
    );
    assert!(
        owner
            .select(next.ticket(), &frame, &m, None, &choice)
            .is_none()
    );
    assert!(!owner.close(next.ticket(), next.pin()));
}
#[test]
fn stale_current_menu_consumed_without_rebinding_and_revocation_inert() {
    let m = fixture();
    let scope = Scope::Root;
    let ids = vec!["a".into()];
    let mut f = frame(&scope, &ids);
    let mut owner = MenuOwner::default();
    let old = owner
        .open(&f, &m, None, target(scope.clone(), "a"))
        .unwrap();
    f.pin = pin(7);
    let action = Action::Favorite {
        id: "a".into(),
        value: true,
    };
    assert!(owner.select(old.ticket(), &f, &m, None, &action).is_none());
    let next = owner
        .open(&f, &m, None, target(scope.clone(), "a"))
        .unwrap();
    owner.invalidate();
    assert!(owner.select(next.ticket(), &f, &m, None, &action).is_none());
}

#[test]
fn recreated_owner_same_frame_cannot_reuse_old_ticket() {
    let m = fixture();
    let scope = Scope::Root;
    let ids = vec!["a".into()];
    let f = frame(&scope, &ids);
    let mut owner = MenuOwner::default();
    let old = owner
        .open(&f, &m, None, target(scope.clone(), "a"))
        .unwrap();
    drop(owner);
    let mut replacement = MenuOwner::default();
    let next = replacement
        .open(&f, &m, None, target(scope.clone(), "a"))
        .unwrap();
    let action = Action::Favorite {
        id: "a".into(),
        value: true,
    };
    assert_ne!(old.ticket(), next.ticket());
    assert!(!replacement.close(old.ticket(), old.pin()));
    assert!(
        replacement
            .select(old.ticket(), &f, &m, None, &action)
            .is_none()
    );
    assert_eq!(
        replacement.select(next.ticket(), &f, &m, None, &action),
        Some(action)
    );
}

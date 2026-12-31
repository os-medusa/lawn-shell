use super::*;
use crate::launcher::{
    drag::HOVER_DELAY,
    launch::ContextPin,
    model::{App, Layout},
};
fn fixture() -> Model {
    let mut m = Model::new(Layout::default());
    m.reconcile(
        ["a", "b", "c", "d"]
            .into_iter()
            .map(|id| App {
                id: id.into(),
                name: id.into(),
                generic_name: String::new(),
                comment: String::new(),
                icon: String::new(),
                categories: vec![],
            })
            .collect(),
    );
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
fn ids(m: &Model) -> Vec<String> {
    m.ordered_rows().into_iter().map(|r| r.id).collect()
}
#[test]
fn pending_hover_moves_forward_once_and_outside_rolls_back() {
    let mut m = fixture();
    let root = Scope::Root;
    let visible = ids(&m);
    let f = Frame {
        pin: pin(1),
        scope: &root,
        visible: &visible,
    };
    let mut d = DragSession::default();
    let t = d.begin(&mut m, &f, "a").unwrap();
    let now = Instant::now();
    let target = DropTarget::Reorder("c".into());
    assert_eq!(d.motion(&mut m, t, &f, target.clone(), now), Effect::None);
    assert_eq!(
        d.tick(&mut m, t, &f, target.clone(), now + HOVER_DELAY, false),
        Effect::Reflow
    );
    assert_eq!(ids(&m), ["b", "c", "a", "d"]);
    assert_eq!(
        d.tick(&mut m, t, &f, target.clone(), now + HOVER_DELAY, false),
        Effect::None
    );
    assert_eq!(ids(&m), ["b", "c", "a", "d"]);
    let current = ids(&m);
    let f2 = Frame {
        pin: pin(2),
        scope: &root,
        visible: &current,
    };
    assert_eq!(
        d.drop_at(&mut m, t, &f2, DropTarget::Outside, now, "New Folder"),
        Effect::RolledBack
    );
    assert_eq!(ids(&m), ["a", "b", "c", "d"]);
}
#[test]
fn explicit_merge_and_stale_ticket_or_context_no_effect() {
    let mut m = fixture();
    let root = Scope::Root;
    let visible = ids(&m);
    let f = Frame {
        pin: pin(1),
        scope: &root,
        visible: &visible,
    };
    let mut d = DragSession::default();
    let old = d.begin(&mut m, &f, "a").unwrap();
    assert_eq!(d.cancel(&mut m, old), Effect::RolledBack);
    let t = d.begin(&mut m, &f, "a").unwrap();
    let now = Instant::now();
    assert_eq!(
        d.drop_at(
            &mut m,
            old,
            &f,
            DropTarget::Merge("b".into()),
            now,
            "New Folder"
        ),
        Effect::None
    );
    assert_eq!(
        d.tick(
            &mut m,
            t,
            &f,
            DropTarget::Merge("b".into()),
            now + HOVER_DELAY,
            false
        ),
        Effect::None
    );
    assert_eq!(ids(&m), ["a", "b", "c", "d"]);
    let changed = Frame {
        pin: ViewPin {
            catalog: 6,
            ..pin(2)
        },
        scope: &root,
        visible: &visible,
    };
    assert_eq!(
        d.drop_at(
            &mut m,
            t,
            &changed,
            DropTarget::Merge("b".into()),
            now,
            "New Folder"
        ),
        Effect::RolledBack
    );
    let t = d.begin(&mut m, &f, "a").unwrap();
    let result = d.drop_at(
        &mut m,
        t,
        &f,
        DropTarget::Merge("b".into()),
        now,
        "New Folder",
    );
    let Effect::Committed {
        merged: Some(folder),
    } = result
    else {
        panic!("{result:?}");
    };
    assert_eq!(
        m.row(&folder)
            .unwrap()
            .children
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        ["b", "a"]
    );
    assert!(!m.has_active_reorder());
}
#[test]
fn modal_detach_requires_new_root_frame_and_cancel_preserves_preferences() {
    let mut m = fixture();
    let parent = m.create_folder("a", "Parent").unwrap();
    assert!(m.move_to_folder("b", &parent));
    let scope = Scope::Folder(parent.clone());
    let children = vec!["a".into(), "b".into()];
    let f = Frame {
        pin: pin(1),
        scope: &scope,
        visible: &children,
    };
    let mut d = DragSession::default();
    let t = d.begin(&mut m, &f, "a").unwrap();
    assert_eq!(d.detach(&mut m, t, &f), Effect::Reflow);
    assert_eq!(m.folder_of("a"), None);
    assert!(m.set_favorite("a", true));
    let root = Scope::Root;
    let current = ids(&m);
    let stale = Frame {
        pin: pin(1),
        scope: &root,
        visible: &current,
    };
    assert_eq!(
        d.drop_at(
            &mut m,
            t,
            &stale,
            DropTarget::Merge("c".into()),
            Instant::now(),
            "New Folder"
        ),
        Effect::None
    );
    assert_eq!(d.cancel(&mut m, t), Effect::RolledBack);
    assert_eq!(m.folder_of("a"), Some(parent.as_str()));
    assert!(m.is_favorite("a"));
}

#[test]
fn same_completed_target_on_new_painted_frame_never_reorders_twice() {
    let mut m = fixture();
    let root = Scope::Root;
    let visible = ids(&m);
    let f = Frame {
        pin: pin(1),
        scope: &root,
        visible: &visible,
    };
    let mut d = DragSession::default();
    let ticket = d.begin(&mut m, &f, "a").unwrap();
    let now = Instant::now();
    let target = DropTarget::Reorder("c".into());
    d.motion(&mut m, ticket, &f, target.clone(), now);
    assert_eq!(
        d.tick(&mut m, ticket, &f, target.clone(), now + HOVER_DELAY, false),
        Effect::Reflow
    );
    assert_eq!(ids(&m), ["b", "c", "a", "d"]);
    let next_visible = ids(&m);
    let next = Frame {
        pin: pin(2),
        scope: &root,
        visible: &next_visible,
    };
    assert_eq!(
        d.drop_at(
            &mut m,
            ticket,
            &next,
            target,
            now + HOVER_DELAY,
            "New Folder"
        ),
        Effect::Committed { merged: None }
    );
    assert_eq!(ids(&m), ["b", "c", "a", "d"]);
}

#[test]
fn invalid_duplicate_projection_never_begins_or_commits() {
    let mut m = fixture();
    let root = Scope::Root;
    let duplicated = vec!["a".into(), "a".into()];
    let bad = Frame {
        pin: pin(1),
        scope: &root,
        visible: &duplicated,
    };
    let mut d = DragSession::default();
    assert!(d.begin(&mut m, &bad, "a").is_none());
    assert!(!m.has_active_reorder());
    let visible = ids(&m);
    let f = Frame {
        pin: pin(1),
        scope: &root,
        visible: &visible,
    };
    let ticket = d.begin(&mut m, &f, "a").unwrap();
    assert_eq!(
        d.drop_at(
            &mut m,
            ticket,
            &bad,
            DropTarget::Merge("b".into()),
            Instant::now(),
            "New Folder"
        ),
        Effect::RolledBack
    );
    assert_eq!(ids(&m), ["a", "b", "c", "d"]);
}

#[test]
fn recreated_drag_owner_same_frame_never_accepts_old_release() {
    let mut m = fixture();
    let root = Scope::Root;
    let visible = ids(&m);
    let f = Frame {
        pin: pin(1),
        scope: &root,
        visible: &visible,
    };
    let mut d = DragSession::default();
    let old = d.begin(&mut m, &f, "a").unwrap();
    assert_eq!(d.revoke(&mut m), Effect::RolledBack);
    drop(d);
    let mut replacement = DragSession::default();
    let next = replacement.begin(&mut m, &f, "a").unwrap();
    assert_ne!(old, next);
    assert_eq!(replacement.cancel(&mut m, old), Effect::None);
    assert_eq!(
        replacement.drop_at(
            &mut m,
            old,
            &f,
            DropTarget::Merge("b".into()),
            Instant::now(),
            "New Folder"
        ),
        Effect::None
    );
    assert!(m.has_active_reorder());
    assert_eq!(replacement.cancel(&mut m, next), Effect::RolledBack);
}

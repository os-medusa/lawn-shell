use super::*;
use crate::launcher::{
    launch::ContextPin,
    model::{App, Layout},
};
fn fixture() -> (Model, String) {
    let mut model = Model::new(Layout::default());
    model.reconcile(
        ["a", "b", "c"]
            .into_iter()
            .map(|id| App {
                id: id.into(),
                name: id.into(),
                ..Default::default()
            })
            .collect(),
    );
    let folder = model.create_folder("a", "Original").unwrap();
    assert!(model.move_to_folder("b", &folder));
    (model, folder)
}
fn pin(n: u64) -> ViewPin {
    ViewPin {
        context: ContextPin {
            authority: 1,
            session: 1,
            output: 1,
        },
        context_revision: 1,
        catalog: 2,
        frame: n,
    }
}
fn frame<'a>(scope: &'a Scope, visible: &'a [String], n: u64) -> Frame<'a> {
    Frame {
        pin: pin(n),
        scope,
        visible,
        title_visible: true,
    }
}
#[test]
fn explicit_exact_folder_apply_once_and_source_empty_allowed() {
    let (mut model, id) = fixture();
    let scope = Scope::Folder(id.clone());
    let visible = vec!["a".into(), "b".into()];
    let f = frame(&scope, &visible, 1);
    let mut owner = RenameOwner::default();
    let draft = owner.open(&model, &f, &id).unwrap();
    assert_eq!(draft.original(), "Original");
    assert_eq!(
        owner.apply(&mut model, &f, draft.ticket(), "Новая папка"),
        Outcome::Changed
    );
    assert_eq!(model.row(&id).unwrap().name, "Новая папка");
    assert_eq!(
        owner.apply(&mut model, &f, draft.ticket(), "Other"),
        Outcome::Stale
    );
    let new = frame(&scope, &visible, 2);
    let draft = owner.open(&model, &new, &id).unwrap();
    assert_eq!(
        owner.apply(&mut model, &new, draft.ticket(), ""),
        Outcome::Changed
    );
    assert_eq!(model.row(&id).unwrap().name, "");
}
#[test]
fn exact_stale_frame_structure_and_foreign_title_reject_without_effect() {
    let (mut model, id) = fixture();
    let scope = Scope::Folder(id.clone());
    let visible = vec!["a".into(), "b".into()];
    let f = frame(&scope, &visible, 1);
    let mut owner = RenameOwner::default();
    let draft = owner.open(&model, &f, &id).unwrap();
    let newer = frame(&scope, &visible, 2);
    assert_eq!(
        owner.apply(&mut model, &newer, draft.ticket(), "Stale"),
        Outcome::Stale
    );
    assert_eq!(model.row(&id).unwrap().name, "Original");
    let draft = owner.open(&model, &newer, &id).unwrap();
    assert!(model.move_to_folder("c", &id));
    assert_eq!(
        owner.apply(&mut model, &newer, draft.ticket(), "Stale structure"),
        Outcome::Stale
    );
    assert_eq!(model.row(&id).unwrap().name, "Original");
    let mut absent = frame(&scope, &visible, 3);
    absent.title_visible = false;
    assert!(owner.open(&model, &absent, &id).is_none());
    let root = Scope::Root;
    assert!(
        owner
            .open(&model, &frame(&root, &visible, 3), &id)
            .is_none()
    );
}
#[test]
fn scalar_limit_controls_and_same_name_never_mutate() {
    let (mut model, id) = fixture();
    let scope = Scope::Folder(id.clone());
    let visible = vec!["a".into()];
    let f = frame(&scope, &visible, 1);
    let mut owner = RenameOwner::default();
    for bad in ["я".repeat(65), "x\n".into()] {
        let d = owner.open(&model, &f, &id).unwrap();
        assert_eq!(
            owner.apply(&mut model, &f, d.ticket(), &bad),
            Outcome::Rejected
        );
        assert_eq!(model.row(&id).unwrap().name, "Original");
    }
    let d = owner.open(&model, &f, &id).unwrap();
    assert_eq!(
        owner.apply(&mut model, &f, d.ticket(), "Original"),
        Outcome::Unchanged
    );
    let d = owner.open(&model, &f, &id).unwrap();
    let name = "я".repeat(64);
    assert_eq!(
        owner.apply(&mut model, &f, d.ticket(), &name),
        Outcome::Changed
    );
}
#[test]
fn same_frame_reopened_and_recreated_owner_old_cancel_apply_inert() {
    let (mut model, id) = fixture();
    let scope = Scope::Folder(id.clone());
    let visible = vec!["a".into()];
    let f = frame(&scope, &visible, 1);
    let mut owner = RenameOwner::default();
    let old = owner.open(&model, &f, &id).unwrap();
    let next = owner.open(&model, &f, &id).unwrap();
    assert!(!owner.cancel(old.ticket(), old.pin()));
    assert_eq!(
        owner.apply(&mut model, &f, old.ticket(), "old"),
        Outcome::Stale
    );
    assert!(owner.cancel(next.ticket(), next.pin()));
    drop(owner);
    let mut replacement = RenameOwner::default();
    let new = replacement.open(&model, &f, &id).unwrap();
    assert_ne!(old.ticket(), new.ticket());
    assert!(!replacement.cancel(old.ticket(), old.pin()));
    assert_eq!(
        replacement.apply(&mut model, &f, new.ticket(), "Current"),
        Outcome::Changed
    );
}

#[test]
fn contradictory_same_pin_visible_page_cannot_rebind_draft() {
    let (mut model, id) = fixture();
    let scope = Scope::Folder(id.clone());
    let a = vec!["a".into()];
    let b = vec!["b".into()];
    let f = frame(&scope, &a, 1);
    let mut owner = RenameOwner::default();
    let draft = owner.open(&model, &f, &id).unwrap();
    assert_eq!(
        owner.apply(
            &mut model,
            &frame(&scope, &b, 1),
            draft.ticket(),
            "Other page"
        ),
        Outcome::Stale
    );
    assert_eq!(model.row(&id).unwrap().name, "Original");
}

#[test]
fn oversized_dormant_structural_witness_is_not_cloned_or_changed() {
    let mut children = vec!["a".into()];
    children.extend((0..4096).map(|i| format!("dormant-{i}")));
    let mut model = Model::new(Layout {
        initialized: true,
        order: vec!["folder:1".into()],
        folders: vec![Folder {
            id: "folder:1".into(),
            name: "Original".into(),
            children,
        }],
        ..Default::default()
    });
    model.reconcile(vec![App {
        id: "a".into(),
        name: "A".into(),
        ..Default::default()
    }]);
    let scope = Scope::Folder("folder:1".into());
    let visible = vec!["a".into()];
    let mut owner = RenameOwner::default();
    let count = model.layout().folders[0].children.len();
    assert!(count > 4096);
    assert!(
        owner
            .open(&model, &frame(&scope, &visible, 1), "folder:1")
            .is_none()
    );
    assert_eq!(model.layout().folders[0].children.len(), count);
    assert_eq!(model.layout().folders[0].name, "Original");
}

#[test]
fn structural_drag_transaction_blocks_open_and_existing_rename_apply() {
    let (mut model, id) = fixture();
    let scope = Scope::Folder(id.clone());
    let visible = vec!["a".into()];
    let f = frame(&scope, &visible, 1);
    let mut owner = RenameOwner::default();
    let draft = owner.open(&model, &f, &id).unwrap();
    assert!(model.begin_reorder());
    assert!(owner.open(&model, &f, &id).is_none());
    assert_eq!(
        owner.apply(&mut model, &f, draft.ticket(), "Conflict"),
        Outcome::Stale
    );
    assert_eq!(model.row(&id).unwrap().name, "Original");
    assert!(model.end_reorder(false));
}

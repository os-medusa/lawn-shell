use super::*;
use crate::launcher::{
    launch::ContextPin,
    model::{App, Layout},
};
fn fixture() -> (Model, Navigation, StableSelection) {
    let mut model = Model::new(Layout::default());
    model.reconcile(
        (0..12)
            .map(|i| App {
                id: format!("id{i:02}"),
                name: if i == 7 {
                    "Needle".into()
                } else {
                    format!("Application {i:02}")
                },
                categories: vec!["Office".into()],
                ..Default::default()
            })
            .collect(),
    );
    let mut nav = Navigation::default();
    nav.set_page(2, 12, 3);
    let mut selected = StableSelection::default();
    nav.selected = Some(6);
    selected.capture(&model.visible_rows(), nav.selected);
    (model, nav, selected)
}
fn frame(serial: u64, scope: Scope, model: &Model, nav: &Navigation) -> Frame {
    Frame {
        pin: ViewPin {
            context: ContextPin {
                authority: 1,
                session: 1,
                output: 1,
            },
            context_revision: 1,
            catalog: 1,
            frame: serial,
        },
        scope,
        category: model.category().into(),
        query: model.query().into(),
        page: nav.page,
        capacity: 3,
        selected: nav
            .selected
            .and_then(|i| model.visible_rows().get(i).map(|r| r.id.clone())),
    }
}
fn later(now: Instant, ms: u64) -> Instant {
    now + Duration::from_millis(ms)
}
#[test]
fn debounce_latest_normalized_and_flush_selection_not_launch() {
    let (mut model, mut nav, mut selected) = fixture();
    let mut s = SearchSession::default();
    let now = Instant::now();
    let f = frame(1, Scope::Root, &model, &nav);
    assert!(s.observe(f.clone(), now));
    let a = s.edit(&f, "Need", false, now).unwrap();
    let b = s.edit(&f, "  Needle\t", false, later(now, 20)).unwrap();
    assert_eq!(s.editor_value(&f), Some("  Needle\t"));
    assert_eq!(s.deadline(&f, b), Some(later(now, 170)));
    assert_eq!(
        s.apply(
            &f,
            a,
            later(now, 150),
            false,
            &mut model,
            &mut nav,
            &mut selected,
            Model::visible_rows
        ),
        Outcome::Stale
    );
    assert_eq!(
        s.apply(
            &f,
            b,
            later(now, 150),
            false,
            &mut model,
            &mut nav,
            &mut selected,
            Model::visible_rows
        ),
        Outcome::Waiting
    );
    assert_eq!(nav.page, 2);
    assert_eq!(
        s.apply(
            &f,
            b,
            later(now, 151),
            true,
            &mut model,
            &mut nav,
            &mut selected,
            Model::visible_rows
        ),
        Outcome::Changed
    );
    assert_eq!(model.query(), "Needle");
    assert_eq!((nav.page, nav.selected), (0, Some(0)));
    assert_eq!(selected.resolve(&model.visible_rows(), 0, 3), Some(0));
    assert_eq!(
        s.apply(
            &f,
            b,
            later(now, 152),
            true,
            &mut model,
            &mut nav,
            &mut selected,
            Model::visible_rows
        ),
        Outcome::Stale
    );
}
#[test]
fn committed_draft_survives_drag_reflow_rollback_and_model_snapshot() {
    let (mut model, mut nav, mut selected) = fixture();
    let mut s = SearchSession::default();
    let now = Instant::now();
    let f = frame(1, Scope::Root, &model, &nav);
    assert!(s.observe(f.clone(), now));
    let ticket = s.edit(&f, "Needle", false, now).unwrap();
    assert!(model.begin_reorder());
    let drag = frame(2, Scope::Drag, &model, &nav);
    assert!(s.observe(drag.clone(), later(now, 50)));
    assert_eq!(s.editor_value(&drag), Some("Needle"));
    assert_eq!(s.deadline(&drag, ticket), None);
    assert_eq!(
        s.apply(
            &drag,
            ticket,
            later(now, 200),
            false,
            &mut model,
            &mut nav,
            &mut selected,
            Model::visible_rows
        ),
        Outcome::Waiting
    );
    assert_eq!(model.query(), "");
    assert!(model.end_reorder(false));
    let next = frame(3, Scope::Root, &model, &nav);
    assert!(s.observe(next.clone(), later(now, 201)));
    assert_eq!(s.editor_value(&next), Some("Needle"));
    assert_eq!(
        s.apply(
            &drag,
            ticket,
            later(now, 201),
            true,
            &mut model,
            &mut nav,
            &mut selected,
            Model::visible_rows
        ),
        Outcome::Stale
    );
    assert_eq!(
        s.apply(
            &next,
            ticket,
            later(now, 202),
            false,
            &mut model,
            &mut nav,
            &mut selected,
            Model::visible_rows
        ),
        Outcome::Changed
    );
    assert_eq!(model.query(), "Needle");
}
#[test]
fn category_change_discards_pending_and_same_category_page_preserved() {
    let (mut model, mut nav, mut selected) = fixture();
    let mut s = SearchSession::default();
    let now = Instant::now();
    let f = frame(1, Scope::Root, &model, &nav);
    assert!(s.observe(f.clone(), now));
    let ticket = s.edit(&f, "Needle", false, now).unwrap();
    assert_eq!(
        s.category(
            &f,
            ALL,
            later(now, 1),
            &mut model,
            &mut nav,
            &mut selected,
            Model::visible_rows
        ),
        Outcome::Unchanged
    );
    assert_eq!((nav.page, nav.selected), (2, Some(6)));
    assert_eq!(s.editor_value(&f), Some(""));
    assert_eq!(
        s.apply(
            &f,
            ticket,
            later(now, 2),
            true,
            &mut model,
            &mut nav,
            &mut selected,
            Model::visible_rows
        ),
        Outcome::Stale
    );
    let ticket = s.edit(&f, "Needle", false, later(now, 3)).unwrap();
    assert_eq!(
        s.apply(
            &f,
            ticket,
            later(now, 4),
            true,
            &mut model,
            &mut nav,
            &mut selected,
            Model::visible_rows
        ),
        Outcome::Changed
    );
    let search = frame(2, Scope::Root, &model, &nav);
    assert!(s.observe(search.clone(), later(now, 5)));
    let stale = s.edit(&search, "no", false, later(now, 6)).unwrap();
    assert_eq!(
        s.category(
            &search,
            ALL,
            later(now, 7),
            &mut model,
            &mut nav,
            &mut selected,
            Model::visible_rows
        ),
        Outcome::Changed
    );
    assert_eq!((nav.page, nav.selected), (2, Some(6)));
    assert_eq!(model.query(), "");
    let root = frame(3, Scope::Root, &model, &nav);
    assert!(s.observe(root.clone(), later(now, 8)));
    assert_eq!(
        s.apply(
            &root,
            stale,
            later(now, 9),
            true,
            &mut model,
            &mut nav,
            &mut selected,
            Model::visible_rows
        ),
        Outcome::Stale
    );
    assert_eq!(
        s.category(
            &root,
            "Office",
            later(now, 10),
            &mut model,
            &mut nav,
            &mut selected,
            Model::visible_rows
        ),
        Outcome::Changed
    );
    assert_eq!(nav.page, 0);
    let office = frame(4, Scope::Root, &model, &nav);
    assert!(s.observe(office.clone(), later(now, 11)));
    assert_eq!(
        s.category(
            &office,
            ALL,
            later(now, 12),
            &mut model,
            &mut nav,
            &mut selected,
            Model::visible_rows
        ),
        Outcome::Changed
    );
    assert_eq!(nav.page, 2);
}
#[test]
fn stale_route_modal_ime_same_frame_aba_and_owner_recreation() {
    let (mut model, mut nav, mut selection) = fixture();
    let mut s = SearchSession::default();
    let now = Instant::now();
    let f = frame(1, Scope::Root, &model, &nav);
    assert!(s.observe(f.clone(), now));
    let a = s.edit(&f, "Needle", false, now).unwrap();
    assert_eq!(s.edit(&f, "preedit", true, later(now, 1)), None);
    assert_eq!(s.editor_value(&f), None);
    assert_eq!(s.deadline(&f, a), None);
    assert_eq!(
        s.apply(
            &f,
            a,
            later(now, 1),
            true,
            &mut model,
            &mut nav,
            &mut selection,
            Model::visible_rows
        ),
        Outcome::Waiting
    );
    let mut contradictory = f.clone();
    contradictory.capacity = 4;
    assert!(!s.observe(contradictory, later(now, 2)));
    assert!(!s.observe(f.clone(), later(now, 3)));
    let mut f2 = frame(2, Scope::Root, &model, &nav);
    f2.pin.catalog = 2;
    assert!(s.observe(f2.clone(), later(now, 4)));
    assert_eq!(s.editor_value(&f2), Some(""));
    assert_eq!(
        s.apply(
            &f2,
            a,
            later(now, 5),
            true,
            &mut model,
            &mut nav,
            &mut selection,
            Model::visible_rows
        ),
        Outcome::Stale
    );
    let b = s.edit(&f2, "Needle", false, later(now, 6)).unwrap();
    let mut covered = f2.clone();
    covered.pin.frame = 3;
    covered.scope = Scope::Covered;
    assert!(s.observe(covered.clone(), later(now, 7)));
    assert_eq!(s.editor_value(&covered), Some(""));
    let mut f4 = f2.clone();
    f4.pin.frame = 4;
    assert!(s.observe(f4.clone(), later(now, 8)));
    assert_eq!(
        s.apply(
            &f4,
            b,
            later(now, 9),
            true,
            &mut model,
            &mut nav,
            &mut selection,
            Model::visible_rows
        ),
        Outcome::Stale
    );
    let mut recreated = SearchSession::default();
    assert!(recreated.observe(f4.clone(), later(now, 10)));
    let fresh = recreated
        .edit(&f4, "Needle", false, later(now, 11))
        .unwrap();
    assert_ne!(fresh, b);
    assert_eq!(
        recreated.apply(
            &f4,
            b,
            later(now, 12),
            true,
            &mut model,
            &mut nav,
            &mut selection,
            Model::visible_rows
        ),
        Outcome::Stale
    );
}
#[test]
fn normalized_same_query_never_resets_page_or_selection_and_bad_witness_inert() {
    let (mut model, mut nav, mut selection) = fixture();
    let mut s = SearchSession::default();
    let now = Instant::now();
    let f = frame(1, Scope::Root, &model, &nav);
    assert!(s.observe(f.clone(), now));
    let t = s.edit(&f, "\t\n ", false, now).unwrap();
    assert_eq!(
        s.apply(
            &f,
            t,
            now,
            true,
            &mut model,
            &mut nav,
            &mut selection,
            Model::visible_rows
        ),
        Outcome::Unchanged
    );
    assert_eq!((nav.page, nav.selected), (2, Some(6)));
    let t = s.edit(&f, "Needle", false, now).unwrap();
    nav.selected = Some(7);
    assert_eq!(
        s.apply(
            &f,
            t,
            now,
            true,
            &mut model,
            &mut nav,
            &mut selection,
            Model::visible_rows
        ),
        Outcome::Stale
    );
    assert_eq!(model.query(), "");
}

#[test]
fn invalid_new_committed_text_supersedes_old_ticket_and_never_mutates() {
    let (mut model, mut nav, mut selection) = fixture();
    let mut session = SearchSession::default();
    let now = Instant::now();
    let f = frame(1, Scope::Root, &model, &nav);
    assert!(session.observe(f.clone(), now));
    let old = session.edit(&f, "Needle", false, now).unwrap();
    assert!(
        session
            .edit(&f, &"x".repeat(MAX_QUERY + 1), false, later(now, 1))
            .is_none()
    );
    assert!(session.deadline(&f, old).is_none());
    assert_eq!(
        session.apply(
            &f,
            old,
            later(now, 151),
            true,
            &mut model,
            &mut nav,
            &mut selection,
            Model::visible_rows
        ),
        Outcome::Stale
    );
    assert_eq!(model.query(), "");
}

#[test]
fn search_clear_restores_exact_origin_selection_only_if_current_catalog_matches() {
    let (mut model, mut nav, mut selection) = fixture();
    let mut s = SearchSession::default();
    let now = Instant::now();
    let f = frame(1, Scope::Root, &model, &nav);
    assert!(s.observe(f.clone(), now));
    let original = f.selected.clone();
    let t = s.edit(&f, "Needle", false, now).unwrap();
    assert_eq!(
        s.apply(
            &f,
            t,
            now,
            true,
            &mut model,
            &mut nav,
            &mut selection,
            Model::visible_rows
        ),
        Outcome::Changed
    );
    assert!(!s.observe(f.clone(), now)); // old exact paint echo, inert but origin preserved
    let q = frame(2, Scope::Root, &model, &nav);
    assert!(s.observe(q.clone(), now));
    let t = s.edit(&q, "", false, now).unwrap();
    assert_eq!(
        s.apply(
            &q,
            t,
            now,
            true,
            &mut model,
            &mut nav,
            &mut selection,
            Model::visible_rows
        ),
        Outcome::Changed
    );
    let restored = frame(3, Scope::Root, &model, &nav);
    assert_eq!(restored.selected, original);
    assert!(s.observe(restored.clone(), now));
    let t = s.edit(&restored, "Needle", false, now).unwrap();
    assert_eq!(
        s.apply(
            &restored,
            t,
            now,
            true,
            &mut model,
            &mut nav,
            &mut selection,
            Model::visible_rows
        ),
        Outcome::Changed
    );
    let mut new_catalog = frame(4, Scope::Root, &model, &nav);
    new_catalog.pin.catalog = 2;
    assert!(s.observe(new_catalog.clone(), now));
    let t = s.edit(&new_catalog, "", false, now).unwrap();
    assert_eq!(
        s.apply(
            &new_catalog,
            t,
            now,
            true,
            &mut model,
            &mut nav,
            &mut selection,
            Model::visible_rows
        ),
        Outcome::Changed
    );
    assert_eq!(nav.page, 2);
    assert_eq!(nav.selected, None); // no positional fallback under changed catalog
}

#[test]
fn stale_view_release_never_revokes_newer_owner_projection_or_pending_ticket() {
    let (mut model, mut nav, mut selection) = fixture();
    let mut gate = SearchSession::default();
    let now = Instant::now();
    let old = frame(1, Scope::Root, &model, &nav);
    assert!(gate.observe(old.clone(), now));
    let current = frame(2, Scope::Root, &model, &nav);
    assert!(gate.observe(current.clone(), now));
    let ticket = gate.edit(&current, "Needle", false, now).unwrap();
    assert!(!gate.revoke_exact(&old));
    assert_eq!(gate.editor_value(&current), Some("Needle"));
    assert_eq!(
        gate.apply(
            &current,
            ticket,
            now,
            true,
            &mut model,
            &mut nav,
            &mut selection,
            Model::visible_rows
        ),
        Outcome::Changed
    );
    assert!(!gate.revoke_exact(&old));
    assert!(gate.revoke_exact(&current)); // exact pending projection owner
    assert!(!gate.revoke_exact(&current)); // one shot
    let replacement = frame(3, Scope::Root, &model, &nav);
    assert!(gate.observe(replacement.clone(), now));
    assert!(!gate.revoke_exact(&current));
    assert_eq!(gate.editor_value(&replacement), Some("Needle"));
}

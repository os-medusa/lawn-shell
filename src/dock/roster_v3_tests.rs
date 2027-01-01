// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use crate::dock::model::{Application, Intent, Operation, RosterStatus};

fn scope(epoch: u64) -> Scope {
    Scope {
        connection: 1,
        session: 2,
        epoch,
    }
}
fn context(epoch: u64) -> Context {
    Context {
        scope: scope(epoch),
        generation: epoch,
        compositor_owner: 10,
        manager: 40,
        list: 50,
    }
}
fn fixture() -> DockModel {
    let mut model = DockModel::default();
    assert!(model.begin(scope(1)));
    assert!(model.catalogue(
        scope(1),
        1,
        vec![Application {
            id: "alpha.desktop".into(),
            name: "Alpha".into(),
        }],
        vec!["alpha.desktop".into()],
    ));
    model
}
fn empty() -> Inventory {
    Inventory {
        complete: true,
        ..Default::default()
    }
}
fn extension(s: Scope, id: u64) -> Extension {
    Extension {
        handle: 100 + id,
        task: 200 + id,
        binding: TaskId {
            scope: s,
            binding: id,
        },
    }
}
fn inventory(ext: &[Extension]) -> Inventory {
    Inventory {
        complete: true,
        handles: ext.iter().map(|e| e.handle).collect(),
        extensions: ext.to_vec(),
    }
}
fn row(e: Extension, installed: &str) -> Row {
    Row {
        handle: e.handle,
        task: e.task,
        identifier: "fixture".into(),
        title: "Fixture private title".into(),
        app_id: "alpha.desktop".into(), // not a canonical proof
        flags: 1 | 128,
        desk: 2,
        output: "fixture-output".into(),
        installed_app_id: installed.into(),
    }
}
fn start(
    collector: &mut RosterV3,
    model: &mut DockModel,
    route: Context,
    cookie: u32,
    live: &Inventory,
) -> RequestPin {
    let Start::Request(pin) = collector.start(model, route, cookie, live) else {
        panic!("expected local request");
    };
    pin
}
fn assert_no_launch(model: &DockModel, expected: RosterStatus) {
    let projection = model.project().unwrap();
    assert_eq!(projection.roster, expected);
    assert!(!projection.available);
    assert!(projection.rows.iter().all(|r| r.windows.is_empty()));
    assert!(projection.minimized.is_empty());
    assert_eq!(projection.row_operation("alpha.desktop"), None);
    assert!(!model.current_proposal(&Intent {
        stamp: projection.stamp,
        operation: Operation::Launch("alpha.desktop".into()),
    }));
}

#[test]
fn only_completed_base_inventory_and_nonzero_complete_empty_can_confirm_launch() {
    let mut model = fixture();
    let mut validator = RosterV3::default();
    let route = context(1);
    // An unavailable round trip must not be represented by default empty.
    assert_eq!(
        validator.start(&mut model, route, 1, &Inventory::default()),
        Start::Unavailable
    );
    assert_no_launch(&model, RosterStatus::Unavailable);
    let live = empty();
    let pin = start(&mut validator, &mut model, route, 2, &live);
    assert_eq!(pin.context(), route);
    assert_eq!(pin.cookie(), 2);
    assert_no_launch(&model, RosterStatus::Pending);
    assert_eq!(validator.begin(&mut model, pin, 2, 0, 1, 0), Step::Accepted);
    assert_eq!(
        validator.done(&mut model, pin, 2, 0, 1, 0, &live),
        Done::ConfirmedEmpty { revision: 1 }
    );
    let p = model.project().unwrap();
    assert_eq!(p.roster, RosterStatus::Confirmed);
    assert_eq!(
        p.row_operation("alpha.desktop"),
        Some(Operation::Launch("alpha.desktop".into()))
    );
    assert!(model.current_proposal(&Intent {
        stamp: p.stamp,
        operation: Operation::Launch("alpha.desktop".into()),
    }));
    assert_eq!(
        validator.done(&mut model, pin, 2, 0, 1, 0, &live),
        Done::Ignored
    );
}

#[test]
fn nonempty_complete_is_inert_even_with_declared_or_future_installed_id() {
    let mut model = fixture();
    let mut validator = RosterV3::default();
    let route = context(1);
    let e = extension(route.scope, 1);
    let live = inventory(&[e]);
    // Exact initial empty observation permits only the existing local intent.
    let zero = empty();
    let initial = start(&mut validator, &mut model, route, 1, &zero);
    assert_eq!(
        validator.begin(&mut model, initial, 1, 0, 1, 0),
        Step::Accepted
    );
    assert_eq!(
        validator.done(&mut model, initial, 1, 0, 1, 0, &zero),
        Done::ConfirmedEmpty { revision: 1 }
    );
    let old = Intent {
        stamp: model.project().unwrap().stamp,
        operation: Operation::Launch("alpha.desktop".into()),
    };
    assert!(model.current_proposal(&old));
    let pin = start(&mut validator, &mut model, route, 2, &live);
    assert_no_launch(&model, RosterStatus::Pending);
    assert!(!model.current_proposal(&old));
    assert_eq!(validator.begin(&mut model, pin, 2, 0, 2, 1), Step::Accepted);
    assert_eq!(
        validator.row(&mut model, pin, 2, row(e, ""), Some(e)),
        Step::Accepted
    );
    assert_eq!(
        validator.done(&mut model, pin, 2, 0, 2, 0, &live),
        Done::CompleteInert {
            revision: 2,
            rows: 1,
            unresolved: 1,
        }
    );
    assert_no_launch(&model, RosterStatus::Unavailable);
    // Even a future nonempty field is not an independently attested shared
    // catalog relation in this pinned source. Do not upgrade it to authority.
    let next = start(&mut validator, &mut model, route, 3, &live);
    assert_eq!(
        validator.begin(&mut model, next, 3, 0, 3, 1),
        Step::Accepted
    );
    assert_eq!(
        validator.row(&mut model, next, 3, row(e, "alpha.desktop"), Some(e)),
        Step::Accepted
    );
    assert_eq!(
        validator.done(&mut model, next, 3, 0, 3, 0, &live),
        Done::CompleteInert {
            revision: 3,
            rows: 1,
            unresolved: 0,
        }
    );
    assert_no_launch(&model, RosterStatus::Unavailable);
    let final_pin = start(&mut validator, &mut model, route, 4, &zero);
    assert_eq!(
        validator.begin(&mut model, final_pin, 4, 0, 4, 0),
        Step::Accepted
    );
    assert_eq!(
        validator.done(&mut model, final_pin, 4, 0, 4, 0, &zero),
        Done::ConfirmedEmpty { revision: 4 }
    );
    assert!(!model.current_proposal(&old));
}

#[test]
fn stale_request_and_wrong_cookie_never_consume_current_successor_or_revision() {
    let mut model = fixture();
    let mut validator = RosterV3::default();
    let route = context(1);
    let live = empty();
    let old = start(&mut validator, &mut model, route, 1, &live);
    let current = start(&mut validator, &mut model, route, 2, &live);
    assert_eq!(validator.start(&mut model, route, 2, &live), Start::Ignored);
    assert_eq!(
        validator.begin(&mut model, old, 1, 0, 100, 0),
        Step::Ignored
    );
    assert_eq!(
        validator.done(&mut model, old, 1, 0, 100, 0, &live),
        Done::Ignored
    );
    assert!(!validator.retire_pending(&mut model, old));
    assert_eq!(
        validator.begin(&mut model, current, 1, 0, 100, 0),
        Step::Ignored
    );
    assert_no_launch(&model, RosterStatus::Pending);
    assert_eq!(
        validator.begin(&mut model, current, 2, 0, 1, 0),
        Step::Accepted
    );
    assert_eq!(
        validator.done(&mut model, current, 2, 0, 1, 0, &live),
        Done::ConfirmedEmpty { revision: 1 }
    );
}

#[test]
fn successful_inert_revision_is_monotonic_and_high_low_are_exact() {
    let mut model = fixture();
    let mut validator = RosterV3::default();
    let route = context(1);
    let e = extension(route.scope, 1);
    let live = inventory(&[e]);
    let a = start(&mut validator, &mut model, route, 1, &live);
    assert_eq!(validator.begin(&mut model, a, 1, 1, 0, 1), Step::Accepted);
    assert_eq!(
        validator.row(&mut model, a, 1, row(e, ""), Some(e)),
        Step::Accepted
    );
    assert_eq!(
        validator.done(&mut model, a, 1, 1, 0, 0, &live),
        Done::CompleteInert {
            revision: 1u64 << 32,
            rows: 1,
            unresolved: 1,
        }
    );
    let zero = empty();
    let b = start(&mut validator, &mut model, route, 2, &zero);
    assert_eq!(
        validator.begin(&mut model, b, 2, 0, u32::MAX, 0),
        Step::Malformed
    );
    assert_no_launch(&model, RosterStatus::Unavailable);
    let c = start(&mut validator, &mut model, route, 3, &zero);
    assert_eq!(validator.begin(&mut model, c, 3, 1, 0, 0), Step::Malformed);
    let d = start(&mut validator, &mut model, route, 4, &zero);
    assert_eq!(validator.begin(&mut model, d, 4, 1, 1, 0), Step::Accepted);
    assert_eq!(
        validator.done(&mut model, d, 4, 1, 1, 0, &zero),
        Done::ConfirmedEmpty {
            revision: (1u64 << 32) | 1,
        }
    );
}

#[test]
fn failure_done_is_zero_and_no_begin_only_and_malformed_is_terminal() {
    let mut model = fixture();
    let mut validator = RosterV3::default();
    let route = context(1);
    let live = empty();
    let a = start(&mut validator, &mut model, route, 1, &live);
    assert_eq!(
        validator.done(&mut model, a, 1, 0, 0, 1, &live),
        Done::Incomplete
    );
    assert_no_launch(&model, RosterStatus::Unavailable);
    let b = start(&mut validator, &mut model, route, 2, &live);
    assert_eq!(
        validator.done(&mut model, b, 2, 0, 0, 2, &live),
        Done::Retired
    );
    assert_no_launch(&model, RosterStatus::Unavailable);
    let c = start(&mut validator, &mut model, route, 3, &live);
    assert_eq!(
        validator.done(&mut model, c, 3, 0, 1, 1, &live),
        Done::Malformed
    );
    let d = start(&mut validator, &mut model, route, 4, &live);
    assert_eq!(validator.begin(&mut model, d, 4, 0, 1, 0), Step::Accepted);
    assert_eq!(
        validator.done(&mut model, d, 4, 0, 0, 2, &live),
        Done::Malformed
    );
    let e = start(&mut validator, &mut model, route, 5, &live);
    assert_eq!(
        validator.done(&mut model, e, 5, 0, 0, 9, &live),
        Done::Malformed
    );
    let f = start(&mut validator, &mut model, route, 6, &live);
    assert_eq!(
        validator.done(&mut model, f, 6, 0, 1, 0, &live),
        Done::Malformed
    );
    let g = start(&mut validator, &mut model, route, 7, &live);
    assert_eq!(validator.begin(&mut model, g, 7, 0, 1, 0), Step::Accepted);
    assert_eq!(
        validator.done(&mut model, g, 7, 0, 2, 0, &live),
        Done::Malformed
    );
    let h = start(&mut validator, &mut model, route, 8, &live);
    assert_eq!(validator.begin(&mut model, h, 8, 0, 1, 0), Step::Accepted);
    assert_eq!(validator.begin(&mut model, h, 8, 0, 1, 0), Step::Malformed);
    assert_eq!(
        validator.done(&mut model, h, 8, 0, 1, 0, &live),
        Done::Ignored
    );
    assert_no_launch(&model, RosterStatus::Unavailable);
}

#[test]
fn exact_row_wire_bound_nul_flags_and_sequence() {
    // 48 fixed + four empty strings x4 + one string padded to 4032.
    let edge = "x".repeat(4031);
    assert!(row_fits_wire([&edge, "", "", "", ""]));
    let above = "x".repeat(4032);
    assert!(!row_fits_wire([&above, "", "", "", ""]));
    assert!(row_fits_wire(["é", "", "", "", ""]));
    assert!(!row_fits_wire(["", "a\0b", "", "", ""]));

    let mut model = fixture();
    let mut validator = RosterV3::default();
    let route = context(1);
    let e = extension(route.scope, 1);
    let live = inventory(&[e]);
    let a = start(&mut validator, &mut model, route, 1, &live);
    assert_eq!(
        validator.row(&mut model, a, 1, row(e, ""), Some(e)),
        Step::Malformed
    );
    let b = start(&mut validator, &mut model, route, 2, &live);
    assert_eq!(validator.begin(&mut model, b, 2, 0, 1, 2), Step::Malformed);
    let c = start(&mut validator, &mut model, route, 3, &live);
    assert_eq!(validator.begin(&mut model, c, 3, 0, 1, 1), Step::Accepted);
    let mut unknown = row(e, "");
    unknown.flags |= 0x100;
    assert_eq!(
        validator.row(&mut model, c, 3, unknown, Some(e)),
        Step::Malformed
    );
    let d = start(&mut validator, &mut model, route, 4, &live);
    assert_eq!(validator.begin(&mut model, d, 4, 0, 1, 1), Step::Accepted);
    assert_eq!(
        validator.row(&mut model, d, 4, row(e, ""), Some(e)),
        Step::Accepted
    );
    assert_eq!(
        validator.row(&mut model, d, 4, row(e, ""), Some(e)),
        Step::Malformed
    );
    let f = start(&mut validator, &mut model, route, 5, &live);
    assert_eq!(validator.begin(&mut model, f, 5, 0, 1, 1), Step::Accepted);
    let oversized = Row {
        title: above,
        identifier: String::new(),
        app_id: String::new(),
        output: String::new(),
        ..row(e, "")
    };
    assert_eq!(
        validator.row(&mut model, f, 5, oversized, Some(e)),
        Step::Malformed
    );
    let g = start(&mut validator, &mut model, route, 6, &live);
    assert_eq!(validator.begin(&mut model, g, 6, 0, 1, 1), Step::Accepted);
    let boundary = Row {
        title: edge,
        identifier: String::new(),
        app_id: String::new(),
        output: String::new(),
        ..row(e, "")
    };
    assert_eq!(
        validator.row(&mut model, g, 6, boundary, Some(e)),
        Step::Accepted
    );
    assert_eq!(
        validator.done(&mut model, g, 6, 0, 1, 0, &live),
        Done::CompleteInert {
            revision: 1,
            rows: 1,
            unresolved: 1,
        }
    );
}

#[test]
fn inventory_rejects_missing_duplicate_wrong_scope_and_lost_extension_at_terminal() {
    let mut model = fixture();
    let mut validator = RosterV3::default();
    let route = context(1);
    let a = extension(route.scope, 1);
    let b = extension(route.scope, 2);
    let wrong = extension(scope(2), 3);
    let bad = [
        Inventory {
            complete: true,
            handles: vec![a.handle],
            extensions: vec![],
        },
        inventory(&[a, a]),
        inventory(&[a, Extension { task: a.task, ..b }]),
        inventory(&[
            a,
            Extension {
                binding: a.binding,
                ..b
            },
        ]),
        inventory(&[wrong]),
        Inventory {
            complete: true,
            handles: vec![a.handle],
            extensions: vec![b],
        },
    ];
    for (i, broken) in bad.iter().enumerate() {
        assert_eq!(
            validator.start(&mut model, route, i as u32 + 1, broken),
            Start::Unavailable
        );
        assert_no_launch(&model, RosterStatus::Unavailable);
    }
    let live = inventory(&[a]);
    let r = start(&mut validator, &mut model, route, 7, &live);
    assert_eq!(validator.begin(&mut model, r, 7, 0, 1, 1), Step::Accepted);
    assert_eq!(
        validator.row(&mut model, r, 7, row(a, ""), None),
        Step::Malformed
    );
    let s = start(&mut validator, &mut model, route, 8, &live);
    assert_eq!(validator.begin(&mut model, s, 8, 0, 1, 1), Step::Accepted);
    assert_eq!(
        validator.row(&mut model, s, 8, row(a, ""), Some(b)),
        Step::Malformed
    );
    let t = start(&mut validator, &mut model, route, 9, &live);
    assert_eq!(validator.begin(&mut model, t, 9, 0, 1, 1), Step::Accepted);
    assert_eq!(
        validator.row(&mut model, t, 9, row(a, ""), Some(a)),
        Step::Accepted
    );
    assert_eq!(
        validator.done(&mut model, t, 9, 0, 1, 0, &empty()),
        Done::Malformed
    );
    assert_no_launch(&model, RosterStatus::Unavailable);
    let u = start(&mut validator, &mut model, route, 10, &live);
    assert_eq!(validator.begin(&mut model, u, 10, 0, 1, 1), Step::Accepted);
    assert_eq!(
        validator.done(&mut model, u, 10, 0, 1, 0, &live),
        Done::Malformed
    ); // missing row
}

#[test]
fn route_owner_and_local_request_incarnation_aba_is_inert() {
    let mut model = fixture();
    let mut validator = RosterV3::default();
    let old = context(1);
    let live = empty();
    let first = start(&mut validator, &mut model, old, 1, &live);
    assert_eq!(
        validator.begin(&mut model, first, 1, 0, 7, 0),
        Step::Accepted
    );
    assert_eq!(
        validator.done(&mut model, first, 1, 0, 7, 0, &live),
        Done::ConfirmedEmpty { revision: 7 }
    );
    // List replacement retaining the manager still cannot reuse a cookie.
    let list_changed = Context {
        generation: 2,
        list: 51,
        ..old
    };
    assert_eq!(
        validator.start(&mut model, list_changed, 1, &live),
        Start::Ignored
    );
    let second = start(&mut validator, &mut model, list_changed, 2, &live);
    assert_eq!(
        validator.begin(&mut model, second, 2, 0, 7, 0),
        Step::Malformed
    );
    let owner_changed_same_scope = Context {
        generation: 3,
        compositor_owner: 11,
        manager: 41,
        list: 52,
        ..list_changed
    };
    assert_eq!(
        validator.start(&mut model, owner_changed_same_scope, 1, &live),
        Start::Ignored
    );
    let late = start(&mut validator, &mut model, list_changed, 3, &live);
    assert!(model.begin(scope(2)));
    let fresh = Context {
        scope: scope(2),
        ..owner_changed_same_scope
    };
    let new = start(&mut validator, &mut model, fresh, 1, &live);
    assert_eq!(
        validator.done(&mut model, late, 3, 0, 99, 0, &live),
        Done::Ignored
    );
    assert!(!validator.retire_pending(&mut model, late));
    assert_eq!(validator.start(&mut model, old, 4, &live), Start::Ignored);
    assert_eq!(validator.begin(&mut model, new, 1, 0, 1, 0), Step::Accepted);
    assert_eq!(
        validator.done(&mut model, new, 1, 0, 1, 0, &live),
        Done::ConfirmedEmpty { revision: 1 }
    );
    assert!(model.begin(scope(3)));
    let reused_owner = Context {
        scope: scope(3),
        generation: 4,
        compositor_owner: 10,
        manager: 42,
        list: 53,
    };
    assert_eq!(
        validator.start(&mut model, reused_owner, 1, &live),
        Start::Ignored
    );
    assert_no_launch(&model, RosterStatus::Unavailable);

    // Recreated local reducer and Dock model may use the same numeric
    // context/cookie but never the old captured request or model ticket.
    let mut replacement_model = fixture();
    let mut previous = RosterV3::default();
    let previous_pin = start(&mut previous, &mut replacement_model, old, 1, &live);
    let mut next_model = fixture();
    let mut replacement = RosterV3::default();
    let replacement_pin = start(&mut replacement, &mut next_model, old, 1, &live);
    assert_ne!(previous_pin, replacement_pin);
    assert_eq!(
        replacement.begin(&mut next_model, previous_pin, 1, 0, 1, 0),
        Step::Ignored
    );
    assert_eq!(
        previous.begin(&mut next_model, previous_pin, 1, 0, 1, 0),
        Step::Ignored
    );
    assert!(!previous.retire_pending(&mut next_model, previous_pin));
    assert_no_launch(&next_model, RosterStatus::Pending);
    assert!(replacement.retire_pending(&mut next_model, replacement_pin));
    assert_no_launch(&next_model, RosterStatus::Unavailable);
}

#[test]
fn retirement_drops_exact_pending_inventory_but_preserves_route_high_water() {
    let mut model = fixture();
    let mut validator = RosterV3::default();
    let route = context(1);
    let zero = empty();
    let first = start(&mut validator, &mut model, route, 1, &zero);
    assert_eq!(
        validator.begin(&mut model, first, 1, 0, 1, 0),
        Step::Accepted
    );
    assert_eq!(
        validator.done(&mut model, first, 1, 0, 1, 0, &zero),
        Done::ConfirmedEmpty { revision: 1 }
    );
    let live = inventory(&[extension(route.scope, 1)]);
    let pending = start(&mut validator, &mut model, route, 2, &live);
    assert_eq!(
        validator.begin(&mut model, pending, 2, 0, 2, 1),
        Step::Accepted
    );
    validator.forget_scope(scope(2));
    assert!(validator.pending.is_some());
    assert!(model.withdraw(scope(1)));
    validator.forget_scope(route.scope);
    assert!(validator.pending.is_none());
    assert_eq!(validator.context, Some(route));
    assert_eq!(validator.cookie_high, 2);
    assert_eq!(validator.revision_high, 1);
    assert_eq!(
        validator.done(&mut model, pending, 2, 0, 2, 0, &live),
        Done::Ignored
    );
    assert!(model.begin(scope(2)));
    let next = context(2);
    // Same manager/compositor owner retains the monotonically increasing
    // cookie and successful revision across the scope replacement.
    assert_eq!(validator.start(&mut model, next, 2, &zero), Start::Ignored);
    let current = start(&mut validator, &mut model, next, 3, &zero);
    assert_eq!(
        validator.begin(&mut model, current, 3, 0, 1, 0),
        Step::Malformed
    );
    assert_no_launch(&model, RosterStatus::Unavailable);
}

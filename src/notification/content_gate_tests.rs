// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use crate::notification::{
    admission::{SessionStamp, SessionStatus},
    presentation::BannerKey,
};
type Gate = ContentGate<u64, u64>;
type Ticket = ContentTicket<u64, u64>;

fn active() -> (Controller, Owner, SessionStamp) {
    let mut c = Controller::default();
    let owner = c.attach_authenticated_owner().unwrap();
    let stamp = SessionStamp {
        generation: 1,
        revision: 1,
    };
    assert!(c.observe_session(owner, stamp, SessionStatus::ActiveUnlocked));
    assert!(c.observe_output(
        owner,
        stamp,
        1,
        Some(Output {
            identity: 9,
            display: 7,
            x: 0,
            y: 0,
            width: 1200,
            height: 900,
            scale_milli: 1000,
            transform: 0,
        })
    ));
    (c, owner, stamp)
}
fn frame(c: &mut Controller, surface: u64, role: Role) -> Frame {
    let (width, height, content) = match role {
        Role::Banners => (
            360,
            200,
            Content::Banners(vec![BannerKey {
                id: 1,
                generation: 2,
            }]),
        ),
        Role::Centre => (
            404,
            500,
            Content::Centre {
                history_generation: 3,
                rows: vec![0, 2],
            },
        ),
    };
    c.prepare(
        c.admission().unwrap(),
        surface,
        c.selected_output().unwrap(),
        width,
        height,
        content,
    )
    .unwrap()
}
fn config(f: &Frame, epoch: u64) -> ConfigureContent {
    // Synthetic host-observed fixture only, never a production receipt.
    ConfigureContent {
        epoch,
        surface: f.surface,
        role: f.role,
        output: f.output,
        width: f.width,
        height: f.height,
        content: f.content.clone(),
    }
}
fn begin(g: &mut Gate, c: &mut Controller, o: Owner, f: &Frame, w: u64, n: u64) -> Ticket {
    g.begin(c, o, f, w, n, config(f, 1)).unwrap()
}
fn presented() -> NativeOutcome {
    NativeOutcome::Presented { display: Some(7) }
}

#[test]
fn matching_output_on_current_exact_native_configure_is_content_only() {
    let (mut c, o, _) = active();
    let f = frame(&mut c, 1, Role::Banners);
    let mut g = Gate::default();
    let t = begin(&mut g, &mut c, o, &f, 11, 101);
    assert_eq!(
        g.begin(&mut c, o, &f, 11, 101, config(&f, 1)),
        Err(BeginError::Duplicate)
    );
    assert!(!g.content_current(&c, &t, &11, &101, &config(&f, 1)));
    assert_eq!(
        g.receive(&mut c, &t, &11, &101, &config(&f, 1), presented()),
        Outcome::ContentOnly
    );
    assert!(c.is_prepared(o, &f)); // no full Controller::presented
    assert!(!c.is_current(o, &f));
    assert!(!c.banner_visible(
        f.pin,
        BannerKey {
            id: 1,
            generation: 2
        }
    )); // no actionable membership
    assert!(g.content_current(&c, &t, &11, &101, &config(&f, 1)));
    assert!(!g.content_current(&c, &t, &11, &102, &config(&f, 1)));
    assert_eq!(
        g.receive(
            &mut c,
            &t,
            &11,
            &101,
            &config(&f, 1),
            NativeOutcome::Discarded
        ),
        Outcome::Ignored
    );
    // Simulated independent configure/presentation/input host admission in
    // test only. A positive content receipt alone did not perform this.
    assert!(c.presented(f.clone()));
    assert!(g.reconcile(&mut c).is_empty()); // pending -> externally admitted isn't closure
    assert!(g.content_current(&c, &t, &11, &101, &config(&f, 1)));
    assert!(g.retire(&mut c, &t));
    assert!(!c.is_current(o, &f));
}

#[test]
fn unknown_wrong_output_and_all_negative_results_withdraw_only_exact_pending() {
    for terminal in [
        NativeOutcome::Presented { display: None },
        NativeOutcome::Presented { display: Some(8) },
        NativeOutcome::Discarded,
        NativeOutcome::Cancelled,
        NativeOutcome::Unavailable,
    ] {
        let (mut c, o, _) = active();
        let f = frame(&mut c, 1, Role::Banners);
        let other = frame(&mut c, 2, Role::Centre);
        let mut g = Gate::default();
        let t = begin(&mut g, &mut c, o, &f, 11, 101);
        let other_t = begin(&mut g, &mut c, o, &other, 12, 102);
        assert_eq!(
            g.receive(&mut c, &t, &11, &101, &config(&f, 1), terminal),
            Outcome::RetireExact
        );
        assert!(!c.is_prepared(o, &f));
        assert!(c.is_prepared(o, &other));
        assert_eq!(
            g.receive(&mut c, &t, &11, &101, &config(&f, 1), presented()),
            Outcome::Ignored
        );
        assert_eq!(
            g.receive(&mut c, &other_t, &12, &102, &config(&other, 1), presented()),
            Outcome::ContentOnly
        );
    }
}

#[test]
fn contradictory_native_or_configure_facts_cannot_rebind_same_frame() {
    let (mut c, o, _) = active();
    let mut g = Gate::default();
    let f = frame(&mut c, 1, Role::Centre);
    let t = begin(&mut g, &mut c, o, &f, 11, 101);
    assert_eq!(
        g.receive(&mut c, &t, &11, &102, &config(&f, 1), presented()),
        Outcome::RetireExact
    );
    let next = frame(&mut c, 1, Role::Centre);
    let current = begin(&mut g, &mut c, o, &next, 11, 101);
    assert_eq!(
        g.begin(&mut c, o, &next, 11, 101, config(&next, 2)),
        Err(BeginError::RetireExact)
    );
    assert!(!c.is_prepared(o, &next));
    assert_eq!(
        g.receive(&mut c, &current, &11, &101, &config(&next, 1), presented()),
        Outcome::Ignored
    );
    let next = frame(&mut c, 1, Role::Centre);
    let mut wrong = config(&next, 1);
    wrong.width += 1;
    assert_eq!(
        g.begin(&mut c, o, &next, 11, 101, wrong),
        Err(BeginError::RetireExact)
    );
    assert!(!c.is_prepared(o, &next));
}

#[test]
fn late_result_and_close_do_not_retire_new_frame_on_same_native_identity() {
    let (mut c, o, _) = active();
    let mut g = Gate::default();
    let old = frame(&mut c, 1, Role::Centre);
    let t = begin(&mut g, &mut c, o, &old, 11, 101);
    let next = frame(&mut c, 1, Role::Centre);
    assert_eq!(
        g.begin(&mut c, o, &next, 11, 101, config(&next, 2)),
        Err(BeginError::NeedsReconcile)
    );
    assert_eq!(g.reconcile(&mut c), vec![t.clone()]);
    let current = g
        .begin(&mut c, o, &next, 11, 101, config(&next, 2))
        .unwrap();
    assert_eq!(
        g.receive(
            &mut c,
            &t,
            &11,
            &101,
            &config(&old, 1),
            NativeOutcome::Cancelled
        ),
        Outcome::Ignored
    );
    assert!(!g.retire(&mut c, &t));
    assert!(c.is_prepared(o, &next));
    assert_eq!(
        g.receive(&mut c, &current, &11, &101, &config(&next, 2), presented()),
        Outcome::ContentOnly
    );
    assert!(!c.is_current(o, &next));
    // Recreating another local gate with equal synthetic identities cannot
    // receive old tickets. Actual native identity must also be non-reused.
    let mut fresh = Gate::default();
    let replacement = begin(&mut fresh, &mut c, o, &next, 11, 101);
    assert_ne!(replacement, current);
    assert_eq!(
        fresh.receive(&mut c, &current, &11, &101, &config(&next, 2), presented()),
        Outcome::Ignored
    );
}

#[test]
fn lock_and_output_loss_retire_exact_observed_content_even_without_feedback() {
    let (mut c, o, _) = active();
    let mut g = Gate::default();
    let f = frame(&mut c, 1, Role::Banners);
    let t = begin(&mut g, &mut c, o, &f, 11, 101);
    assert_eq!(
        g.receive(&mut c, &t, &11, &101, &config(&f, 1), presented()),
        Outcome::ContentOnly
    );
    assert!(c.observe_session(
        o,
        SessionStamp {
            generation: 1,
            revision: 2
        },
        SessionStatus::Locked
    ));
    assert!(!g.content_current(&c, &t, &11, &101, &config(&f, 1)));
    assert_eq!(g.reconcile(&mut c), vec![t.clone()]);
    assert!(!g.retire(&mut c, &t));
    assert_eq!(
        g.receive(&mut c, &t, &11, &101, &config(&f, 1), presented()),
        Outcome::Ignored
    );
    let unlock = SessionStamp {
        generation: 1,
        revision: 3,
    };
    assert!(c.observe_session(o, unlock, SessionStatus::ActiveUnlocked));
    assert!(c.observe_output(o, unlock, 1, Some(f.output)));
    let next = frame(&mut c, 2, Role::Banners);
    let pending = begin(&mut g, &mut c, o, &next, 12, 102);
    assert!(c.observe_output(o, unlock, 2, None));
    assert_eq!(g.reconcile(&mut c), vec![pending]);
}

#[test]
fn premature_external_admission_is_withdrawn_on_terminal_or_reconcile() {
    for terminal in [
        NativeOutcome::Cancelled,
        NativeOutcome::Presented { display: Some(7) },
        NativeOutcome::Presented { display: Some(8) },
    ] {
        let (mut c, o, _) = active();
        let f = frame(&mut c, 1, Role::Banners);
        let other = frame(&mut c, 2, Role::Centre);
        let mut g = Gate::default();
        let t = begin(&mut g, &mut c, o, &f, 11, 101);
        // Deliberately invalid native host ordering: full admission before
        // this gate observed the root content. Even matching Presented
        // later must not retroactively validate the premature action gate.
        assert!(c.presented(f.clone()));
        assert!(c.is_current(o, &f));
        assert_eq!(
            g.receive(&mut c, &t, &11, &101, &config(&f, 1), terminal),
            Outcome::RetireExact
        );
        assert!(!c.is_current(o, &f));
        assert!(c.is_prepared(o, &other));
    }
    let (mut c, o, _) = active();
    let f = frame(&mut c, 1, Role::Centre);
    let mut g = Gate::default();
    let t = begin(&mut g, &mut c, o, &f, 11, 101);
    assert!(c.presented(f.clone()));
    assert_eq!(g.reconcile(&mut c), vec![t.clone()]);
    assert!(!c.is_current(o, &f));
    let successor = frame(&mut c, 1, Role::Centre);
    assert_eq!(
        g.receive(
            &mut c,
            &t,
            &11,
            &101,
            &config(&f, 1),
            NativeOutcome::Discarded
        ),
        Outcome::Ignored
    );
    assert!(c.is_prepared(o, &successor));
}

#[test]
fn current_ticket_read_and_reject_are_exact_and_never_retire_observed_content() {
    let (mut c, o, _) = active();
    let mut g = Gate::default();
    let f = frame(&mut c, 1, Role::Centre);
    let old = begin(&mut g, &mut c, o, &f, 11, 101);
    assert_eq!(
        g.pending_ticket(&c, Role::Centre, &11, &101, &config(&f, 1)),
        Some(&old)
    );
    assert!(
        g.pending_ticket(&c, Role::Centre, &11, &102, &config(&f, 1))
            .is_none()
    );
    let next = frame(&mut c, 1, Role::Centre);
    assert_eq!(g.reconcile(&mut c), vec![old.clone()]);
    let current = begin(&mut g, &mut c, o, &next, 11, 101);
    assert_eq!(g.reject_pending(&mut c, &old), Outcome::Ignored);
    assert_eq!(
        g.pending_ticket(&c, Role::Centre, &11, &101, &config(&next, 1)),
        Some(&current)
    );
    assert_eq!(
        g.receive(&mut c, &current, &11, &101, &config(&next, 1), presented()),
        Outcome::ContentOnly
    );
    assert!(
        g.pending_ticket(&c, Role::Centre, &11, &101, &config(&next, 1))
            .is_none()
    );
    assert_eq!(g.reject_pending(&mut c, &current), Outcome::Ignored);
    assert!(g.content_current(&c, &current, &11, &101, &config(&next, 1)));
    assert!(!c.is_current(o, &next));
}

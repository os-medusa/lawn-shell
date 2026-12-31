// SPDX-License-Identifier: GPL-3.0-only
use super::*;
fn entry(id: &str, revision: u64, kind: EntryKind) -> VerifiedEntry {
    VerifiedEntry {
        app: App {
            id: id.into(),
            name: id.into(),
            ..Default::default()
        },
        revision,
        kind,
    }
}
fn context() -> ContextPin {
    ContextPin {
        authority: 1,
        session: 2,
        output: 3,
    }
}
fn setup() -> (Launcher, ViewPin) {
    let mut l = Launcher::new(Layout::default());
    assert!(l.reconcile(1, vec![entry("a", 1, EntryKind::Desktop)]));
    assert!(l.reconcile(
        2,
        vec![
            entry("a", 1, EntryKind::Desktop),
            entry("b", 1, EntryKind::Desktop),
            entry("bundle", 2, EntryKind::Bundle)
        ]
    ));
    assert!(l.observe_context(1, Some(context())));
    let p = ViewPin {
        context: context(),
        context_revision: 1,
        catalog: 2,
        frame: 1,
    };
    assert!(l.presented(p, vec!["b".into(), "bundle".into()]));
    (l, p)
}
#[test]
fn existing_visible_exact_entry_one_shot_only() {
    let (mut l, p) = setup();
    assert!(l.request_launch(p, "a").is_none());
    assert!(l.request_launch(p, "folder:1").is_none());
    let r = l.request_launch(p, "b").unwrap();
    assert_eq!(
        (
            r.desktop_id(),
            r.catalog_revision(),
            r.entry_revision(),
            r.kind()
        ),
        ("b", 2, 1, EntryKind::Desktop)
    );
    assert!(l.request_launch(p, "bundle").is_none());
    assert!(l.model().layout().new_installed.contains(&"b".to_string()));
    assert_eq!(
        l.finish_launch(r.complete(LaunchOutcome::DesktopAccepted)),
        Some(LaunchEffect {
            close_initiating_view: true,
            layout_changed: true
        })
    );
    assert!(!l.model().layout().new_installed.contains(&"b".to_string()));
    assert!(l.request_launch(p, "b").is_none());
}
#[test]
fn replacement_view_never_closes_but_exact_receipt_can_clear_badge() {
    let (mut l, p) = setup();
    let r = l.request_launch(p, "b").unwrap();
    let newer = ViewPin { frame: 2, ..p };
    assert!(l.presented(newer, vec!["a".into()]));
    assert_eq!(
        l.finish_launch(r.complete(LaunchOutcome::DesktopAccepted)),
        Some(LaunchEffect {
            close_initiating_view: false,
            layout_changed: true
        })
    );
    assert!(l.request_launch(p, "b").is_none());
}
#[test]
fn unknown_and_handler_outcomes_are_not_opened_receipts() {
    let (mut l, p) = setup();
    let r = l.request_launch(p, "b").unwrap();
    assert_eq!(
        l.finish_launch(r.complete(LaunchOutcome::Unknown)),
        Some(LaunchEffect::default())
    );
    assert!(l.model().layout().new_installed.contains(&"b".to_string()));
    let r = l.request_launch(p, "bundle").unwrap();
    assert_eq!(
        l.finish_launch(r.complete(LaunchOutcome::HandlerDispatched)),
        Some(LaunchEffect {
            close_initiating_view: true,
            layout_changed: false
        })
    );
    assert!(
        l.model()
            .layout()
            .new_installed
            .contains(&"bundle".to_string())
    );
}
#[test]
fn failed_or_changed_catalog_revokes_launch_and_keeps_dormant_layout() {
    let (mut l, p) = setup();
    let r = l.request_launch(p, "b").unwrap();
    assert!(l.catalog_lost(3));
    assert!(!l.has_catalog());
    assert!(l.model().layout().known.contains(&"b".to_string()));
    assert!(!l.reconcile(2, vec![]));
    assert!(l.reconcile(4, vec![entry("b", 9, EntryKind::Desktop)]));
    assert_eq!(
        l.finish_launch(r.complete(LaunchOutcome::DesktopAccepted)),
        Some(LaunchEffect::default())
    );
    assert!(l.model().layout().new_installed.contains(&"b".to_string()));
    assert!(l.request_launch(p, "b").is_none());
}
#[test]
fn stale_context_and_malformed_presentations_fail_closed() {
    let (mut l, p) = setup();
    assert!(l.observe_context(2, None));
    assert!(!l.observe_context(1, Some(context())));
    assert!(l.request_launch(p, "b").is_none());
    assert!(l.observe_context(
        3,
        Some(ContextPin {
            session: 4,
            ..context()
        })
    ));
    assert!(!l.presented(p, vec!["b".into()]));
    let p = ViewPin {
        context: ContextPin {
            session: 4,
            ..context()
        },
        frame: 3,
        context_revision: 3,
        ..p
    };
    assert!(!l.presented(p, vec!["b".into(), "b".into()]));
    assert!(!l.presented(p, vec!["b".into()]));
    assert!(l.presented(ViewPin { frame: 4, ..p }, vec!["b".into()]));
    l.edit(|m| m.set_query("a"));
    assert!(l.request_launch(ViewPin { frame: 4, ..p }, "b").is_none());
}

#[test]
fn identical_context_after_lock_never_accepts_old_view_or_receipt() {
    let (mut l, p) = setup();
    let request = l.request_launch(p, "b").unwrap();
    assert!(l.observe_context(2, None));
    assert!(l.observe_context(3, Some(context())));
    assert!(!l.presented(ViewPin { frame: 50, ..p }, vec!["b".into()]));
    let fresh = ViewPin {
        frame: 2,
        context_revision: 3,
        ..p
    };
    assert!(l.presented(fresh, vec!["b".into()]));
    assert_eq!(
        l.finish_launch(request.complete(LaunchOutcome::DesktopAccepted)),
        Some(LaunchEffect::default())
    );
    assert!(l.model().layout().new_installed.contains(&"b".to_string()));
}

#[test]
fn source_five_second_gio_deadline_checks_clock_before_exit() {
    let now = Instant::now();
    let (mut l, p) = setup();
    let mut wait = l
        .request_launch(p, "b")
        .unwrap()
        .begin_gio_wait(now)
        .unwrap();
    assert_eq!(wait.deadline(), Some(now + GIO_WAIT_LIMIT));
    assert!(
        wait.observe(now + Duration::from_secs(1), GioObservation::Running)
            .is_none()
    );
    let receipt = wait
        .observe(
            now + GIO_WAIT_LIMIT - Duration::from_millis(1),
            GioObservation::ExitedSuccess,
        )
        .unwrap();
    assert_eq!(
        l.finish_launch(receipt),
        Some(LaunchEffect {
            close_initiating_view: true,
            layout_changed: true
        })
    );
    assert!(wait.deadline().is_none());
    assert!(
        wait.observe(now + GIO_WAIT_LIMIT, GioObservation::ExitedSuccess)
            .is_none()
    );
    let (mut l, p) = setup();
    let mut wait = l
        .request_launch(p, "b")
        .unwrap()
        .begin_gio_wait(now)
        .unwrap();
    let receipt = wait
        .observe(now + GIO_WAIT_LIMIT, GioObservation::ExitedSuccess)
        .unwrap();
    assert_eq!(l.finish_launch(receipt), Some(LaunchEffect::default()));
    assert!(l.model().layout().new_installed.contains(&"b".to_string()));
    assert!(
        wait.observe(
            now + GIO_WAIT_LIMIT + Duration::from_secs(1),
            GioObservation::ExitedSuccess
        )
        .is_none()
    );
}
#[test]
fn lost_and_backward_observation_never_become_success() {
    let now = Instant::now();
    for backwards in [false, true] {
        let (mut l, p) = setup();
        let mut wait = l
            .request_launch(p, "b")
            .unwrap()
            .begin_gio_wait(now)
            .unwrap();
        assert!(
            wait.observe(now + Duration::from_millis(2), GioObservation::Running)
                .is_none()
        );
        let receipt = if backwards {
            wait.observe(
                now + Duration::from_millis(1),
                GioObservation::ExitedSuccess,
            )
        } else {
            wait.observe(now + Duration::from_millis(3), GioObservation::Lost)
        }
        .unwrap();
        assert_eq!(l.finish_launch(receipt), Some(LaunchEffect::default()));
        assert!(l.model().layout().new_installed.contains(&"b".to_string()));
        assert!(
            wait.observe(now + Duration::from_secs(1), GioObservation::ExitedSuccess)
                .is_none()
        );
    }
}
#[test]
fn late_timeout_after_owner_replacement_never_closes_or_retries() {
    let now = Instant::now();
    let (mut l, p) = setup();
    let mut wait = l
        .request_launch(p, "b")
        .unwrap()
        .begin_gio_wait(now)
        .unwrap();
    assert!(l.observe_context(
        2,
        Some(ContextPin {
            session: 99,
            ..context()
        })
    ));
    let next = ViewPin {
        context: ContextPin {
            session: 99,
            ..context()
        },
        context_revision: 2,
        frame: 2,
        ..p
    };
    assert!(l.presented(next, vec!["b".into()]));
    assert!(l.request_launch(next, "b").is_none());
    let receipt = wait
        .observe(
            now + GIO_WAIT_LIMIT + Duration::from_millis(100),
            GioObservation::ExitedSuccess,
        )
        .unwrap();
    assert_eq!(l.finish_launch(receipt), Some(LaunchEffect::default()));
    assert!(
        wait.observe(
            now + GIO_WAIT_LIMIT + Duration::from_secs(1),
            GioObservation::ExitedSuccess
        )
        .is_none()
    );
    assert!(l.model().layout().new_installed.contains(&"b".to_string()));
    // New explicitly requested typed launch only; no automatic retry.
    let request = l.request_launch(next, "b").unwrap();
    assert_eq!(request.view(), next);
}
#[test]
fn bundle_never_reports_gio_success() {
    let (mut l, p) = setup();
    let receipt = l
        .request_launch(p, "bundle")
        .unwrap()
        .begin_gio_wait(Instant::now())
        .unwrap_err();
    assert_eq!(l.finish_launch(receipt), Some(LaunchEffect::default()));
    assert!(
        l.model()
            .layout()
            .new_installed
            .contains(&"bundle".to_string())
    );
}

// SPDX-License-Identifier: GPL-3.0-only
// Causal contract tests based on Lawn Compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321:
// notification.rs, notification_models.rs, notification_server.rs, notification_popups.rs.
use super::*;

fn n(sender: &str, app: &str, title: &str) -> Notification {
    Notification {
        service: sender.into(),
        app_name: app.into(),
        summary: title.into(),
        ..Notification::default()
    }
}

fn submit(
    s: &mut NotificationState,
    n: Notification,
    replaces: u32,
    policy: Policy,
    ms: u64,
) -> (u32, Vec<Event>) {
    s.notify(n, replaces, policy, ms as i64, ms).unwrap()
}

fn ids(s: &NotificationState) -> Vec<u32> {
    s.banners().map(|n| n.id).collect()
}
fn closed(events: &[Event], id: u32, reason: CloseReason) -> bool {
    events.contains(&Event::Closed { id, reason })
}
fn center() -> Policy {
    Policy {
        application_mode: ApplicationMode::CenterOnly,
        ..Policy::default()
    }
}

#[test]
fn default_fields_grouping_and_action_pairs() {
    let mut note = Notification::default();
    assert_eq!(
        (note.id, note.timeout, note.urgency, note.value),
        (0, -1, 1, -1)
    );
    note.app_name = "ÄPP".into();
    assert_eq!(note.application_key(), "äpp");
    note.desktop_entry = "org.Example.App".into();
    assert_eq!(note.group_key(), "org.Example.App");
    note.app_name.clear();
    note.desktop_entry.clear();
    note.app_icon = "fallback".into();
    assert_eq!(note.group_key(), "fallback");
    note.actions = ["default", "Activate", "read", "Read now", "ignored"]
        .map(str::to_owned)
        .to_vec();
    assert!(note.has_action("default"));
    assert!(note.has_action("read"));
    assert!(!note.has_action("Read now"));
    assert!(!note.has_action("ignored"));
    assert_eq!(
        note.action_list(),
        [Action {
            key: "read".into(),
            label: "Read now".into()
        }]
    );
}

#[test]
fn sender_scoped_repetition_and_replacement_have_exact_window() {
    let mut s = NotificationState::default();
    let (a, _) = submit(&mut s, n(":1.1", "App", "Some"), 0, Policy::default(), 0);
    let (again, ev) = submit(&mut s, n(":1.1", "App", "Some"), 0, Policy::default(), 999);
    assert_eq!(again, a);
    assert!(ev.is_empty());
    let (b, _) = submit(&mut s, n(":1.1", "App", "Some"), 0, Policy::default(), 1000);
    assert_ne!(b, a);
    let (c, _) = submit(&mut s, n(":1.2", "App", "Some"), b, Policy::default(), 1001);
    assert_ne!(c, b);
    assert_eq!(s.revoke(":1.2", a), None);
    let generation = s.banner_generation(b).unwrap();
    let (replacement, ev) = submit(
        &mut s,
        n(":1.1", "App", "Changed"),
        b,
        Policy::default(),
        1002,
    );
    assert_eq!(b, replacement);
    assert!(
        matches!(&ev[..], [Event::Replaced(v)] if v.summary=="Changed" && v.created==Some(1000) && v.updated==Some(1002))
    );
    assert_ne!(s.banner_generation(b), Some(generation));
    assert!(s.dismiss_banner(b, generation).is_empty());
    assert_eq!(ids(&s), [a, b, c]);
    let events = s.revoke(":1.1", b).unwrap();
    assert!(closed(&events, b, CloseReason::Revoked));
    assert_eq!(s.revoke(":1.1", b), None);
    assert_eq!(ids(&s), [a, c]);
}

#[test]
fn repeat_window_uses_monotonic_not_wall_clock_and_foreign_equal_payload_never_aliases() {
    let mut s = NotificationState::default();
    let (a, _) = s
        .notify(n(":1.1", "App", "A"), 0, Policy::default(), 9000, 100)
        .unwrap();
    let (b, _) = s
        .notify(n(":1.1", "App", "A"), 0, Policy::default(), -9000, 1099)
        .unwrap();
    assert_eq!(a, b);
    let (c, _) = s
        .notify(n(":1.2", "App", "A"), 0, Policy::default(), -9000, 1100)
        .unwrap();
    assert_ne!(a, c);
}

#[test]
fn cap_expires_oldest_only_and_history_is_inert() {
    let mut s = NotificationState::default();
    for i in 0..5 {
        let mut note = n(":1.1", "App", &i.to_string());
        note.actions = vec!["read".into(), "Read".into()];
        submit(&mut s, note, 0, Policy::default(), i);
    }
    let (_, events) = submit(&mut s, n(":1.1", "App", "5"), 0, Policy::default(), 5);
    assert_eq!(ids(&s), [2, 3, 4, 5, 6]);
    assert!(closed(&events, 1, CloseReason::Expired));
    assert_eq!(s.history().len(), 1);
    assert!(s.history()[0].actions.is_empty());
    assert_eq!(s.revoke(":1.1", 1), None);
}

#[test]
fn dnd_center_off_critical_and_lock_have_distinct_policies() {
    let mut s = NotificationState::default();
    let dnd = Policy {
        do_not_disturb: true,
        ..Policy::default()
    };
    let (a, _) = submit(&mut s, n(":1.1", "A", "A"), 0, dnd, 0);
    assert!(ids(&s).is_empty());
    assert_eq!(s.history()[0].id, a);
    let mut critical = n(":1.1", "B", "Critical");
    critical.urgency = 2;
    let (b, _) = submit(&mut s, critical.clone(), 0, dnd, 1);
    assert_eq!(ids(&s), [b]);
    let off = Policy {
        application_mode: ApplicationMode::Off,
        ..Policy::default()
    };
    let (c, _) = submit(&mut s, critical.clone(), 0, off, 2);
    assert_ne!(c, b);
    assert_eq!(s.revoke(":1.1", c), None);
    let ev = s.set_suppressed(true);
    assert!(closed(&ev, b, CloseReason::Expired));
    assert!(ids(&s).is_empty());
    let (d, _) = submit(&mut s, critical, 0, Policy::default(), 3);
    assert!(ids(&s).is_empty());
    assert_eq!(s.history()[0].id, d);
    s.set_suppressed(false);
    assert!(ids(&s).is_empty());
}

#[test]
fn expiration_only_visible_unhovered_starts_and_restarts_full_interval() {
    let mut s = NotificationState::default();
    let mut note = n(":1.1", "App", "A");
    note.timeout = 1;
    let (id, _) = submit(&mut s, note, 0, Policy::default(), 0);
    let g = s.banner_generation(id).unwrap();
    assert!(s.tick(9000).is_empty());
    s.set_banner_visible(id, g, true, 9000);
    assert!(s.tick(11999).is_empty());
    s.set_banner_hovered(id, g, true, 11999);
    assert!(s.tick(20000).is_empty());
    s.set_banner_hovered(id, g, false, 20000);
    assert!(s.tick(22999).is_empty());
    assert!(closed(&s.tick(23000), id, CloseReason::Expired));
}

#[test]
fn replacement_changes_timer_only_for_summary_body_value_and_timer_flags() {
    let mut s = NotificationState::default();
    let (id, _) = submit(&mut s, n(":1.1", "App", "A"), 0, Policy::default(), 0);
    let g = s.banner_generation(id).unwrap();
    s.set_banner_visible(id, g, true, 0);
    let mut note = n(":1.1", "App", "A");
    note.app_icon = "new".into();
    submit(&mut s, note.clone(), id, Policy::default(), 1000);
    let g2 = s.banner_generation(id).unwrap();
    assert_ne!(g, g2);
    // Stale hover cannot suppress current timer.
    s.set_banner_hovered(id, g, true, 1100);
    assert!(s.tick(6999).is_empty());
    assert!(closed(&s.tick(7000), id, CloseReason::Expired));
    let (id, _) = submit(&mut s, note.clone(), 0, Policy::default(), 8000);
    let g = s.banner_generation(id).unwrap();
    s.set_banner_visible(id, g, true, 8000);
    note.value = 10;
    submit(&mut s, note.clone(), id, Policy::default(), 10000);
    assert!(s.tick(15000).is_empty());
    assert!(s.tick(16999).is_empty());
    assert!(closed(&s.tick(17000), id, CloseReason::Expired));
}

#[test]
fn persistent_timeout_and_urgency_override_timer() {
    let mut s = NotificationState::default();
    let mut a = n(":1.1", "App", "A");
    a.timeout = 0;
    let mut b = n(":1.1", "App", "B");
    b.timeout = 100;
    b.urgency = 2;
    let (a, _) = submit(&mut s, a, 0, Policy::default(), 0);
    let (b, _) = submit(&mut s, b, 0, Policy::default(), 1);
    for id in [a, b] {
        let g = s.banner_generation(id).unwrap();
        s.set_banner_visible(id, g, true, 10);
    }
    assert!(s.tick(u64::MAX).is_empty());
}

#[test]
fn action_click_is_exact_current_pair_key_then_close_and_not_repeated() {
    let mut s = NotificationState::default();
    let mut a = n(":1.1", "App", "A");
    a.actions = vec!["open".into(), "Open".into()];
    let (id, _) = submit(&mut s, a, 0, Policy::default(), 0);
    let g = s.banner_generation(id).unwrap();
    assert!(s.invoke_banner_action(id, g, "Open").is_empty());
    assert_eq!(
        s.invoke_banner_action(id, g, "open"),
        [
            Event::ActionInvoked {
                id,
                key: "open".into()
            },
            Event::Closed {
                id,
                reason: CloseReason::DismissedByUser
            }
        ]
    );
    assert!(s.invoke_banner_action(id, g, "open").is_empty());
    assert!(s.history().is_empty());
}

#[test]
fn history_groups_move_to_front_replace_exact_id_and_bound() {
    let mut s = NotificationState::default();
    let (a, _) = submit(&mut s, n(":1.1", "A", "a"), 0, center(), 0);
    submit(&mut s, n(":1.1", "B", "b"), 0, center(), 1);
    submit(&mut s, n(":1.1", "A", "c"), 0, center(), 2);
    let summaries = |s: &NotificationState| {
        s.history()
            .iter()
            .map(|n| n.summary.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(summaries(&s), ["c", "a", "b"]);
    let history_token = s.history_generation();
    submit(&mut s, n(":1.1", "A", "updated"), a, center(), 3);
    assert_eq!(summaries(&s), ["updated", "c", "b"]);
    assert!(s.remove_history(history_token, &[0]).is_empty());
    let generation = s.history_generation();
    assert!(!s.remove_history(generation, &[1, 1, usize::MAX]).is_empty());
    assert_eq!(summaries(&s), ["updated", "b"]);
    for i in 0..201 {
        submit(&mut s, n(":1.1", "C", &i.to_string()), 0, center(), 100 + i);
    }
    assert_eq!(s.history().len(), HISTORY_LIMIT);
    assert_eq!(s.history()[0].summary, "200");
    let history_token = s.history_generation();
    s.clear_history(history_token);
    assert!(s.history().is_empty());
}

#[test]
fn stored_history_is_grouped_capped_and_never_has_live_authority() {
    let mut s = NotificationState::default();
    let mut a = n(":1.1", "A", "a");
    a.id = 99;
    a.actions = vec!["open".into(), "Open".into()];
    let b = n(":1.1", "B", "b");
    let c = n(":1.1", "A", "c");
    s.replace_history(vec![a, b, c]);
    assert_eq!(
        s.history()
            .iter()
            .map(|n| n.summary.as_str())
            .collect::<Vec<_>>(),
        ["a", "c", "b"]
    );
    assert!(
        s.history()
            .iter()
            .all(|n| n.id == 0 && n.actions.is_empty())
    );
    assert_eq!(s.revoke(":1.1", 99), None);
}

#[test]
fn center_live_bound_closes_evicted_and_removed_once_but_revoke_preserves_inert_history() {
    let mut s = NotificationState::default();
    let (first, _) = submit(&mut s, n(":1.1", "A", "0"), 0, center(), 0);
    for i in 1..HISTORY_LIMIT {
        submit(
            &mut s,
            n(":1.1", "A", &i.to_string()),
            0,
            center(),
            i as u64,
        );
    }
    let (last, events) = submit(&mut s, n(":1.2", "A", "last"), 0, center(), 999);
    assert!(closed(&events, first, CloseReason::Expired));
    assert_eq!(s.revoke(":1.1", first), None);
    let token = s.history_generation();
    let second = s.history()[1].id;
    let events = s.remove_history(token, &[0, 0, 1]);
    assert!(closed(&events, last, CloseReason::DismissedByUser));
    assert!(closed(&events, second, CloseReason::DismissedByUser));
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, Event::Closed { .. }))
            .count(),
        2
    );
    assert_eq!(s.revoke(":1.2", last), None);
    let id = s.history()[0].id;
    let events = s.revoke(":1.1", id).unwrap();
    assert!(closed(&events, id, CloseReason::Revoked));
    assert_eq!(s.history()[0].id, id);
    let generation = s.history_generation();
    let events = s.remove_history(generation, &[0]);
    assert_eq!(events, [Event::HistoryChanged]);
}

#[test]
fn off_replaces_same_owner_without_mutating_current_banner_or_its_generation() {
    let mut s = NotificationState::default();
    let (id, _) = submit(&mut s, n(":1.1", "App", "old"), 0, Policy::default(), 0);
    let generation = s.banner_generation(id);
    let off = Policy {
        application_mode: ApplicationMode::Off,
        ..Policy::default()
    };
    let (new, events) = submit(&mut s, n(":1.1", "App", "new"), id, off, 1);
    assert_eq!(new, id);
    assert!(events.is_empty());
    assert_eq!(s.open(id).unwrap().summary, "old");
    assert_eq!(s.banner_generation(id), generation);
}

#[test]
fn id_exhaustion_fail_closed_no_zero_wrap_missing_sender_no_mutation() {
    let mut s = NotificationState {
        next_id: Some(u32::MAX),
        ..NotificationState::default()
    };
    assert_eq!(
        s.notify(n("", "App", "A"), 0, Policy::default(), 0, 0),
        Err(NotifyError::MissingSender)
    );
    let (last, _) = submit(&mut s, n(":1.1", "App", "A"), 0, Policy::default(), 0);
    assert_eq!(last, u32::MAX);
    assert_eq!(
        s.notify(n(":1.1", "App", "B"), 0, Policy::default(), 1, 1),
        Err(NotifyError::IdExhausted)
    );
    let (replacement, _) = submit(&mut s, n(":1.1", "App", "C"), last, Policy::default(), 2);
    assert_eq!(replacement, last);
    assert_eq!(
        s.revoke(":1.1", last).unwrap(),
        [Event::Closed {
            id: last,
            reason: CloseReason::Revoked
        }]
    );
    assert_eq!(
        s.notify(n(":1.1", "App", "D"), 0, Policy::default(), 3, 3),
        Err(NotifyError::IdExhausted)
    );
}

#[test]
fn center_promoted_to_banner_cannot_be_closed_by_stale_history_click() {
    let mut s = NotificationState::default();
    let (id, _) = submit(&mut s, n(":1.1", "App", "history"), 0, center(), 0);
    let old = s.history_generation();
    let (same, events) = submit(&mut s, n(":1.1", "App", "banner"), id, Policy::default(), 1);
    assert_eq!(same, id);
    assert!(events.contains(&Event::HistoryChanged));
    assert!(s.remove_history(old, &[0]).is_empty());
    assert!(s.history().is_empty());
    assert_eq!(ids(&s), [id]);
}

#[test]
fn next_expiry_delay_tracks_only_current_visible_unhovered_timers() {
    let mut s = NotificationState::default();
    let mut fast = n(":1.1", "App", "fast");
    fast.timeout = 1;
    let (fast, _) = submit(&mut s, fast, 0, Policy::default(), 0);
    let (slow, _) = submit(&mut s, n(":1.2", "App", "slow"), 0, Policy::default(), 0);
    let mut persistent = n(":1.3", "App", "persistent");
    persistent.timeout = 0;
    let (persistent, _) = submit(&mut s, persistent, 0, Policy::default(), 0);
    assert_eq!(s.next_expiry_delay_ms(100), None);
    for id in [fast, slow, persistent] {
        s.set_banner_visible(id, s.banner_generation(id).unwrap(), true, 100);
    }
    assert_eq!(s.next_expiry_delay_ms(100), Some(3000));
    assert_eq!(s.next_expiry_delay_ms(99), Some(3001));
    assert_eq!(s.next_expiry_delay_ms(3099), Some(1));
    let generation = s.banner_generation(fast).unwrap();
    s.set_banner_hovered(fast, generation, true, 3099);
    assert_eq!(s.next_expiry_delay_ms(3099), Some(4001));
    s.set_banner_hovered(fast, generation, false, 3200);
    assert_eq!(s.next_expiry_delay_ms(3200), Some(3000));
    assert_eq!(s.next_expiry_delay_ms(6200), Some(0));
    assert!(closed(&s.tick(6200), fast, CloseReason::Expired));
    assert_eq!(s.next_expiry_delay_ms(6200), Some(900));
    assert!(closed(&s.tick(7100), slow, CloseReason::Expired));
    assert_eq!(s.next_expiry_delay_ms(7100), None);
    assert!(s.open(persistent).is_some());
}

fn must_not_prepare() -> Result<Option<String>, &'static str> {
    panic!("image preparation must not run for a non-admitted request")
}

#[test]
fn prepared_notify_skips_rejected_suppressed_and_coalesced_requests() {
    let mut s = NotificationState::default();
    let normal = Policy::default();
    let off = Policy {
        application_mode: ApplicationMode::Off,
        ..normal
    };
    assert_eq!(
        s.notify_prepared(n("", "App", "missing"), 0, normal, 0, 0, must_not_prepare),
        Err(PreparedNotifyError::Admission(NotifyError::MissingSender))
    );
    let (id, _) = submit(&mut s, n(":1.1", "App", "old"), 0, normal, 0);
    let generation = s.banner_generation(id);
    assert_eq!(
        s.notify_prepared(n(":1.1", "App", "old"), 0, normal, 1, 1, must_not_prepare),
        Ok((id, Vec::new()))
    );
    assert_eq!(
        s.notify_prepared(
            n(":1.1", "App", "Off replacement"),
            id,
            off,
            2,
            2,
            must_not_prepare
        ),
        Ok((id, Vec::new()))
    );
    assert_eq!(s.banner_generation(id), generation);
    assert_eq!(s.open(id).unwrap().summary, "old");
    let (off_id, events) = s
        .notify_prepared(n(":1.1", "App", "Off new"), 0, off, 3, 3, must_not_prepare)
        .unwrap();
    assert_ne!(off_id, id);
    assert!(events.is_empty());
    assert!(s.open(off_id).is_none());
    s.next_id = None;
    assert_eq!(
        s.notify_prepared(n(":1.1", "App", "new"), 0, normal, 4, 4, must_not_prepare),
        Err(PreparedNotifyError::Admission(NotifyError::IdExhausted))
    );
    s.next_generation = None;
    assert_eq!(
        s.notify_prepared(
            n(":1.1", "App", "replace"),
            id,
            normal,
            5,
            5,
            must_not_prepare
        ),
        Err(PreparedNotifyError::Admission(
            NotifyError::GenerationExhausted
        ))
    );
    assert_eq!(s.banner_generation(id), generation);
}

#[test]
fn prepared_notify_foreign_replacement_admits_once_with_fresh_exact_owner() {
    let mut s = NotificationState::default();
    let normal = Policy::default();
    let (owner, _) = submit(&mut s, n(":1.1", "App", "same"), 0, normal, 0);
    let mut calls = 0;
    let (new, events) = s
        .notify_prepared(n(":1.2", "App", "same"), owner, normal, 1, 1, || {
            calls += 1;
            Ok::<_, &str>(Some("fixture.png".into()))
        })
        .unwrap();
    assert_eq!(calls, 1);
    assert_ne!(new, owner);
    assert_eq!(s.open(owner).unwrap().service, ":1.1");
    assert!(s.open(owner).unwrap().image.is_empty());
    let accepted = s.open(new).unwrap();
    assert_eq!(accepted.service, ":1.2");
    assert_eq!(accepted.image, "fixture.png");
    assert_eq!(events, [Event::Added(accepted.clone())]);
    assert_eq!(s.revoke(":1.2", owner), None);
}

#[test]
fn prepared_notify_error_preserves_active_timer_history_last_and_counters() {
    let mut s = NotificationState::default();
    let normal = Policy::default();
    let mut first = n(":1.1", "App", "old");
    first.image = "old.png".into();
    let (id, _) = submit(&mut s, first.clone(), 0, normal, 0);
    let generation = s.banner_generation(id).unwrap();
    s.set_banner_visible(id, generation, true, 0);
    let before = s.open(id).unwrap().clone();
    let history_generation = s.history_generation();
    let next_id = s.next_id;
    let next_generation = s.next_generation;
    let last = s.last;
    let deadline = s.next_expiry_delay_ms(100);
    let mut calls = 0;
    for (replacement, policy) in [(id, normal), (0, center())] {
        assert_eq!(
            s.notify_prepared(
                n(":1.1", "App", "changed"),
                replacement,
                policy,
                100,
                100,
                || {
                    calls += 1;
                    Err::<Option<String>, _>("image preparation failed")
                }
            ),
            Err(PreparedNotifyError::Preparation("image preparation failed"))
        );
        assert_eq!(s.open(id), Some(&before));
        assert_eq!(s.banner_generation(id), Some(generation));
        assert_eq!(s.next_expiry_delay_ms(100), deadline);
        assert_eq!(s.history_generation(), history_generation);
        assert!(s.history().is_empty());
        assert_eq!(s.next_id, next_id);
        assert_eq!(s.next_generation, next_generation);
        assert_eq!(s.last, last);
    }
    assert_eq!(calls, 2);
    // Failed preparation must not consume repeat state, ID or generation.
    assert_eq!(
        s.notify_prepared(first, 0, normal, 101, 101, must_not_prepare),
        Ok((id, Vec::new()))
    );
    let (new, _) = s
        .notify_prepared(n(":1.1", "App", "new"), 0, normal, 102, 102, || {
            Ok::<_, &str>(Some("new.png".into()))
        })
        .unwrap();
    assert_eq!(Some(new), next_id);
    assert_eq!(s.banner_generation(new), next_generation);
}

#[test]
fn prepared_notify_only_sets_accepted_image_and_preserves_other_fields() {
    let mut s = NotificationState::default();
    let normal = Policy::default();
    let mut note = n(":1.1", "App", "Title");
    note.body = "Body".into();
    note.app_icon = "stock-icon".into();
    note.desktop_entry = "org.fixture.App".into();
    note.image = "original.png".into();
    note.actions = vec!["open".into(), "Open".into()];
    note.timeout = 4321;
    note.urgency = 2;
    note.value = 60;
    let (id, events) = s
        .notify_prepared(note.clone(), 0, normal, 10, 10, || {
            Ok::<_, &str>(Some("accepted.png".into()))
        })
        .unwrap();
    let mut expected = note.clone();
    expected.id = id;
    expected.created = Some(10);
    expected.image = "accepted.png".into();
    assert_eq!(s.open(id), Some(&expected));
    assert_eq!(events, [Event::Added(expected.clone())]);
    note.summary = "Replace".into();
    let (same, events) = s
        .notify_prepared(note.clone(), id, normal, 11, 11, || {
            Ok::<_, &str>(Some("replacement.png".into()))
        })
        .unwrap();
    assert_eq!(same, id);
    expected.summary = "Replace".into();
    expected.updated = Some(11);
    expected.image = "replacement.png".into();
    assert_eq!(s.open(id), Some(&expected));
    assert_eq!(events, [Event::Replaced(expected)]);
    // None preserves the provided image, not the previous replacement.
    let (_, events) = s
        .notify_prepared(note.clone(), id, normal, 12, 12, || Ok::<_, &str>(None))
        .unwrap();
    assert!(matches!(&events[..],[Event::Replaced(v)] if v.image=="original.png"));
    assert_eq!(s.open(id).unwrap().image, "original.png");
}

#[test]
fn prepared_notify_center_history_and_exhaustion_error_retry_have_exact_image() {
    let mut s = NotificationState {
        next_id: Some(u32::MAX),
        ..NotificationState::default()
    };
    let mut note = n(":1.1", "App", "Center");
    note.actions = vec!["default".into(), "Open".into()];
    assert_eq!(
        s.notify_prepared(
            note.clone(),
            0,
            center(),
            0,
            0,
            || Err::<Option<String>, _>("fail")
        ),
        Err(PreparedNotifyError::Preparation("fail"))
    );
    assert_eq!(s.next_id, Some(u32::MAX));
    assert_eq!(s.next_generation, Some(1));
    assert!(s.history().is_empty());
    let (id, events) = s
        .notify_prepared(note.clone(), 0, center(), 1, 1, || {
            Ok::<_, &str>(Some("center.png".into()))
        })
        .unwrap();
    assert_eq!(id, u32::MAX);
    assert_eq!(s.next_id, None);
    assert_eq!(s.open(id).unwrap().image, "center.png");
    assert_eq!(s.history()[0].image, "center.png");
    assert!(s.history()[0].actions.is_empty());
    assert!(matches!(&events[..],[Event::Added(v),Event::HistoryChanged] if v.image=="center.png"));
    note.summary = "Replacement".into();
    let (_, events) = s
        .notify_prepared(note, id, center(), 2, 2, || {
            Ok::<_, &str>(Some("center-new.png".into()))
        })
        .unwrap();
    assert_eq!(s.open(id).unwrap().image, "center-new.png");
    assert_eq!(s.history().len(), 1);
    assert_eq!(s.history()[0].image, "center-new.png");
    assert!(
        matches!(&events[..],[Event::Replaced(v),Event::HistoryChanged] if v.image=="center-new.png")
    );
}

#[test]
fn cache_reference_projection_includes_live_banner_center_and_inert_history_icons() {
    use std::collections::BTreeSet;
    let mut s = NotificationState::default();
    let mut archived = n(":1.1", "A", "old");
    archived.image = "archive-image.png".into();
    archived.app_icon = "archive-icon".into();
    let (archived, _) = submit(&mut s, archived, 0, Policy::default(), 0);
    let generation = s.banner_generation(archived).unwrap();
    s.set_banner_visible(archived, generation, true, 0);
    assert!(closed(&s.tick(7000), archived, CloseReason::Expired));
    let mut banner = n(":1.1", "A", "new");
    banner.image = "banner-image.png".into();
    banner.app_icon = "banner-icon".into();
    submit(&mut s, banner, 0, Policy::default(), 7001);
    let mut live_center = n(":1.2", "B", "center");
    live_center.image = "center-image.png".into();
    live_center.app_icon = "center-icon".into();
    submit(&mut s, live_center, 0, center(), 7002);
    let refs: BTreeSet<_> = s.image_references().collect();
    assert_eq!(
        refs,
        [
            "archive-image.png",
            "archive-icon",
            "banner-image.png",
            "banner-icon",
            "center-image.png",
            "center-icon",
        ]
        .into_iter()
        .collect()
    );
}

#[test]
fn repeat_critical_escalation_under_dnd_is_new_visible_notification() {
    let mut s = NotificationState::default();
    let dnd = Policy {
        do_not_disturb: true,
        ..Policy::default()
    };
    let normal = n(":1.1", "App", "Same text");
    let (normal_id, _) = submit(&mut s, normal.clone(), 0, dnd, 0);
    assert!(s.banners().next().is_none());
    assert_eq!(s.history()[0].id, normal_id);
    let mut critical = normal;
    critical.urgency = 2;
    let (critical_id, events) = submit(&mut s, critical.clone(), 0, dnd, 10);
    assert_ne!(critical_id, normal_id);
    assert!(
        matches!(&events[..], [Event::Added(note)] if note.id == critical_id && note.urgency == 2)
    );
    assert_eq!(
        s.banners().map(|note| note.id).collect::<Vec<_>>(),
        [critical_id]
    );
    assert_eq!(s.history()[0].id, normal_id);
    assert_eq!(s.open(normal_id).unwrap().urgency, 1);
    assert_eq!(s.open(critical_id).unwrap().urgency, 2);
    assert_eq!(s.revoke(":1.2", critical_id), None);
    // An exact critical repeat is still collapsed in the source repeat window.
    let (again, events) = submit(&mut s, critical, 0, dnd, 11);
    assert_eq!(again, critical_id);
    assert!(events.is_empty());
    assert_eq!(s.banners().count(), 1);
}

#[test]
fn repeat_progress_change_is_not_discarded_but_exact_repeat_is() {
    let mut s = NotificationState::default();
    let mut note = n(":1.1", "App", "Same text");
    note.value = 10;
    note.timeout = 3000;
    let policy = Policy::default();
    let (first, _) = submit(&mut s, note.clone(), 0, policy, 0);
    note.value = 20;
    let (progress, events) = submit(&mut s, note.clone(), 0, policy, 10);
    assert_ne!(progress, first);
    assert!(matches!(&events[..], [Event::Added(n)] if n.id == progress && n.value == 20));
    assert_eq!(s.open(first).unwrap().value, 10);
    let (repeat, events) = submit(&mut s, note.clone(), 0, policy, 11);
    assert_eq!(repeat, progress);
    assert!(events.is_empty());
    assert_eq!(ids(&s), [first, progress]);
}

#[test]
fn repeat_timeout_only_change_is_not_discarded_and_new_banner_is_persistent() {
    let mut s = NotificationState::default();
    let mut note = n(":1.1", "App", "Same text");
    note.timeout = 3000;
    let policy = Policy::default();
    let (first, _) = submit(&mut s, note.clone(), 0, policy, 0);
    let old_generation = s.banner_generation(first).unwrap();
    s.set_banner_visible(first, old_generation, true, 0);
    note.timeout = 0;
    let (persistent, events) = submit(&mut s, note.clone(), 0, policy, 10);
    assert_ne!(persistent, first);
    assert!(matches!(&events[..], [Event::Added(n)] if n.id == persistent && n.timeout == 0));
    assert_eq!(s.open(first).unwrap().timeout, 3000);
    assert!(s.open(persistent).unwrap().banner_timeout_ms().is_none());
    let generation = s.banner_generation(persistent).unwrap();
    s.set_banner_visible(persistent, generation, true, 10);
    let (repeat, events) = submit(&mut s, note, 0, policy, 11);
    assert_eq!(repeat, persistent);
    assert!(events.is_empty());
    assert_eq!(ids(&s), [first, persistent]);
    assert!(s.tick(2999).is_empty());
    assert!(closed(&s.tick(3000), first, CloseReason::Expired));
    assert!(s.tick(u64::MAX).is_empty());
    assert_eq!(ids(&s), [persistent]);
}

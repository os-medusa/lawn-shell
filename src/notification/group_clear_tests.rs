// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use crate::notification::{
    admission::{Content, Frame, Output, Owner, SessionStamp, SessionStatus},
    model::NotificationState,
};

fn note(app: &str) -> Notification {
    Notification {
        app_name: app.into(),
        summary: app.into(),
        ..Notification::default()
    }
}
fn fixture_history() -> Vec<Notification> {
    let mut distinct = note("Mail");
    distinct.desktop_entry = "org.fixture.Other".into();
    vec![
        note("Mail"),
        note("Browser"),
        note("mail"),
        note("MAIL"),
        distinct,
    ]
}
fn active() -> (Controller, Owner, SessionStamp) {
    let mut controller = Controller::default();
    let owner = controller.attach_authenticated_owner().unwrap();
    let stamp = SessionStamp {
        generation: 1,
        revision: 1,
    };
    assert!(controller.observe_session(owner, stamp, SessionStatus::ActiveUnlocked));
    assert!(controller.observe_output(
        owner,
        stamp,
        1,
        Some(Output {
            identity: 1,
            display: 2,
            x: 0,
            y: 0,
            width: 1000,
            height: 800,
            scale_milli: 1000,
            transform: 0,
        })
    ));
    (controller, owner, stamp)
}
fn prepare(controller: &mut Controller, generation: u64, rows: Vec<usize>) -> Frame {
    controller
        .prepare(
            controller.admission().unwrap(),
            1,
            controller.selected_output().unwrap(),
            360,
            400,
            Content::Centre {
                history_generation: generation,
                rows,
            },
        )
        .unwrap()
}
fn trigger(frame: &Frame, generation: u64, lead: usize) -> CollapsedGroupTrigger {
    CollapsedGroupTrigger {
        frame: frame.pin,
        generation,
        lead,
    }
}
fn configured(
    generation: u64,
    rows: Vec<usize>,
) -> (Controller, Owner, SessionStamp, CollapsedGroupTrigger) {
    let (mut controller, owner, stamp) = active();
    let frame = prepare(&mut controller, generation, rows);
    let trigger = trigger(&frame, generation, 0);
    // Synthetic receipt only. No production host/Wayland confirmation is
    // created by the review mechanism or exercised by these tests.
    assert!(controller.presented(frame));
    (controller, owner, stamp, trigger)
}

#[test]
fn visible_collapsed_lead_derives_exact_noncontiguous_group_and_consumes_review() {
    let (controller, _, _, trigger) = configured(7, vec![0, 1, 4]);
    let history = fixture_history();
    let expanded = BTreeSet::new();
    let review = GroupClearReview::arm(&controller, trigger, 7, &history, &expanded, true).unwrap();
    assert_eq!(review.count(), 3);
    assert_eq!(
        review.confirm(&controller, trigger, 7, &history, &expanded, true),
        Some((7, vec![0, 2, 3]))
    );
}

#[test]
fn arm_rejects_pending_wrong_generation_invisible_singleton_expanded_or_closed_center() {
    let (mut controller, _, _) = active();
    let history = fixture_history();
    let expanded = BTreeSet::new();
    let frame = prepare(&mut controller, 7, vec![0, 1, 4]);
    let intent = trigger(&frame, 7, 0);
    assert!(GroupClearReview::arm(&controller, intent, 7, &history, &expanded, true).is_none());
    assert!(controller.presented(frame.clone()));
    assert!(GroupClearReview::arm(&controller, intent, 8, &history, &expanded, true).is_none());
    let wrong_generation = trigger(&frame, 8, 0);
    assert!(
        GroupClearReview::arm(&controller, wrong_generation, 8, &history, &expanded, true)
            .is_none()
    );
    let invisible = trigger(&frame, 7, 2);
    assert!(GroupClearReview::arm(&controller, invisible, 7, &history, &expanded, true).is_none());
    let singleton = trigger(&frame, 7, 1);
    assert!(GroupClearReview::arm(&controller, singleton, 7, &history, &expanded, true).is_none());
    assert!(
        GroupClearReview::arm(
            &controller,
            intent,
            7,
            &history,
            &BTreeSet::from(["mail".into()]),
            true
        )
        .is_none()
    );
    assert!(GroupClearReview::arm(&controller, intent, 7, &history, &expanded, false).is_none());
    let wrong_frame = CollapsedGroupTrigger {
        frame: FramePin {
            frame_epoch: frame.pin.frame_epoch + 1,
            ..frame.pin
        },
        ..intent
    };
    assert!(
        GroupClearReview::arm(&controller, wrong_frame, 7, &history, &expanded, true).is_none()
    );
}

#[test]
fn arm_rejects_hidden_member_reported_visible_oversized_history_and_saturated_generation() {
    let (controller, _, _, trigger) = configured(7, vec![0, 1, 2, 4]);
    let history = fixture_history();
    let expanded = BTreeSet::new();
    assert!(GroupClearReview::arm(&controller, trigger, 7, &history, &expanded, true).is_none());
    let (controller, _, _, trigger) = configured(7, vec![0]);
    let over_limit: Vec<_> = (0..=HISTORY_LIMIT).map(|_| note("Mail")).collect();
    assert!(GroupClearReview::arm(&controller, trigger, 7, &over_limit, &expanded, true).is_none());
    let (controller, _, _, trigger) = configured(u64::MAX, vec![0, 1, 4]);
    assert!(
        GroupClearReview::arm(&controller, trigger, u64::MAX, &history, &expanded, true).is_none()
    );
}

#[test]
fn confirm_consumes_wrong_trigger_changed_group_and_expanded_projection() {
    let (controller, _, _, trigger) = configured(7, vec![0, 1, 4]);
    let history = fixture_history();
    let expanded = BTreeSet::new();
    let arm = || GroupClearReview::arm(&controller, trigger, 7, &history, &expanded, true).unwrap();
    let wrong = CollapsedGroupTrigger { lead: 1, ..trigger };
    assert!(
        arm()
            .confirm(&controller, wrong, 7, &history, &expanded, true)
            .is_none()
    );
    let wrong = CollapsedGroupTrigger {
        generation: 8,
        ..trigger
    };
    assert!(
        arm()
            .confirm(&controller, wrong, 7, &history, &expanded, true)
            .is_none()
    );
    let wrong = CollapsedGroupTrigger {
        frame: FramePin {
            frame_epoch: trigger.frame.frame_epoch + 1,
            ..trigger.frame
        },
        ..trigger
    };
    assert!(
        arm()
            .confirm(&controller, wrong, 7, &history, &expanded, true)
            .is_none()
    );
    assert!(
        arm()
            .confirm(&controller, trigger, 8, &history, &expanded, true)
            .is_none()
    );
    let mut changed = history.clone();
    changed[2] = note("Other");
    assert!(
        arm()
            .confirm(&controller, trigger, 7, &changed, &expanded, true)
            .is_none()
    );
    let mut changed = history.clone();
    for i in [0, 2, 3] {
        changed[i] = note("Another group");
    }
    assert!(
        arm()
            .confirm(&controller, trigger, 7, &changed, &expanded, true)
            .is_none()
    );
    assert!(
        arm()
            .confirm(
                &controller,
                trigger,
                7,
                &history,
                &BTreeSet::from(["mail".into()]),
                true
            )
            .is_none()
    );
    assert!(
        arm()
            .confirm(&controller, trigger, 7, &history, &expanded, false)
            .is_none()
    );
}

#[test]
fn reflow_pending_invisible_surface_loss_and_lock_never_rebind_review() {
    let history = fixture_history();
    let expanded = BTreeSet::new();
    let (mut controller, owner, _, old) = configured(7, vec![0, 1, 4]);
    let review = GroupClearReview::arm(&controller, old, 7, &history, &expanded, true).unwrap();
    let pending = prepare(&mut controller, 7, vec![0, 1, 4]);
    assert!(
        review
            .confirm(&controller, old, 7, &history, &expanded, true)
            .is_none()
    );
    assert!(controller.presented(pending.clone()));
    let current = trigger(&pending, 7, 0);
    let review = GroupClearReview::arm(&controller, current, 7, &history, &expanded, true).unwrap();
    let invisible = prepare(&mut controller, 7, vec![1, 4]);
    assert!(controller.presented(invisible));
    assert!(
        review
            .confirm(&controller, current, 7, &history, &expanded, true)
            .is_none()
    );
    let current = prepare(&mut controller, 7, vec![0, 1, 4]);
    assert!(controller.presented(current.clone()));
    let intent = trigger(&current, 7, 0);
    let review = GroupClearReview::arm(&controller, intent, 7, &history, &expanded, true).unwrap();
    assert!(controller.surface_lost(owner, current.surface));
    assert!(
        review
            .confirm(&controller, intent, 7, &history, &expanded, true)
            .is_none()
    );

    let (mut controller, owner, stamp, trigger) = configured(7, vec![0, 1, 4]);
    let review = GroupClearReview::arm(&controller, trigger, 7, &history, &expanded, true).unwrap();
    let locked = SessionStamp {
        generation: stamp.generation,
        revision: stamp.revision + 1,
    };
    assert!(controller.observe_session(owner, locked, SessionStatus::Locking));
    assert!(
        review
            .confirm(&controller, trigger, 7, &history, &expanded, true)
            .is_none()
    );
    assert!(GroupClearReview::arm(&controller, trigger, 7, &history, &expanded, true).is_none());
}

#[test]
fn second_review_is_stale_after_first_generation_checked_model_removal() {
    let mut state = NotificationState::default();
    let _ = state.replace_history(fixture_history());
    let generation = state.history_generation();
    let expanded = BTreeSet::new();
    let visible = centre_entries(state.history(), &expanded)
        .into_iter()
        .filter_map(|entry| match entry {
            CentreEntry::Row { index, .. } => Some(index),
            _ => None,
        })
        .collect();
    let (controller, _, _, trigger) = configured(generation, visible);
    let arm = || {
        GroupClearReview::arm(
            &controller,
            trigger,
            generation,
            state.history(),
            &expanded,
            true,
        )
        .unwrap()
    };
    let first = arm();
    let second = arm();
    let (generation, rows) = first
        .confirm(
            &controller,
            trigger,
            generation,
            state.history(),
            &expanded,
            true,
        )
        .unwrap();
    assert_eq!(rows, vec![0, 1, 2]); // loaded history groups were normalized
    assert!(!state.remove_history(generation, &rows).is_empty());
    assert_eq!(state.history().len(), 2);
    assert!(
        second
            .confirm(
                &controller,
                trigger,
                state.history_generation(),
                state.history(),
                &expanded,
                true
            )
            .is_none()
    );
    assert!(state.remove_history(generation, &rows).is_empty());
    assert_eq!(state.history().len(), 2);
}

#[cfg(feature = "dbus")]
#[test]
fn synthetic_confirmed_group_deletion_uses_existing_coordinator_generation_barrier() {
    use crate::notification::{
        coordinator::{NotificationCoordinator, SessionState},
        model::Event,
        storage::{Storage, StoragePaths},
    };
    use lawn_toolkit::base::file::TemporaryDirectory;
    let directory = TemporaryDirectory::new().unwrap();
    let paths = StoragePaths {
        settings: directory.path().join("shell.conf"),
        history: directory.path().join("history.json"),
        images: directory.path().join("images"),
    };
    let (mut storage, _) = Storage::open(paths.clone()).unwrap();
    storage.save_history(&fixture_history()).unwrap();
    drop(storage);
    let mut coordinator = NotificationCoordinator::open(paths.clone()).unwrap();
    assert!(
        coordinator
            .set_session(SessionState::Unlocked)
            .failure
            .is_none()
    );
    assert!(coordinator.set_center_open(true).failure.is_none());
    let generation = coordinator.state().history_generation();
    let expanded = BTreeSet::new();
    let visible = centre_entries(coordinator.state().history(), &expanded)
        .into_iter()
        .filter_map(|entry| match entry {
            CentreEntry::Row { index, .. } => Some(index),
            _ => None,
        })
        .collect();
    let (controller, _, _, trigger) = configured(generation, visible);
    let arm = || {
        GroupClearReview::arm(
            &controller,
            trigger,
            generation,
            coordinator.state().history(),
            &expanded,
            coordinator.center_open(),
        )
        .unwrap()
    };
    let review = arm();
    let duplicate = arm();
    let (pinned, rows) = review
        .confirm(
            &controller,
            trigger,
            generation,
            coordinator.state().history(),
            &expanded,
            coordinator.center_open(),
        )
        .unwrap();
    let batch = coordinator.remove_history(pinned, &rows);
    assert!(batch.failure.is_none());
    assert_eq!(batch.events, [Event::HistoryChanged]);
    assert_eq!(
        coordinator
            .state()
            .history()
            .iter()
            .map(Notification::group_key)
            .collect::<Vec<_>>(),
        ["browser", "org.fixture.Other"]
    );
    let new = coordinator.state().history_generation();
    assert_ne!(new, pinned);
    assert!(
        duplicate
            .confirm(
                &controller,
                trigger,
                new,
                coordinator.state().history(),
                &expanded,
                coordinator.center_open()
            )
            .is_none()
    );
    assert!(coordinator.remove_history(pinned, &rows).events.is_empty());
    let stored = Storage::open(paths).unwrap().1;
    assert_eq!(
        stored
            .iter()
            .map(Notification::group_key)
            .collect::<Vec<_>>(),
        ["browser", "org.fixture.Other"]
    );
}

#[cfg(feature = "dbus")]
#[test]
fn current_coordinator_center_gate_denies_closed_or_faulted_even_with_old_configured_frame() {
    use crate::notification::{
        coordinator::{NotificationCoordinator, SessionState},
        dbus::Command,
        storage::{Storage, StoragePaths},
    };
    use lawn_toolkit::base::file::TemporaryDirectory;
    use std::{fs, os::unix::fs::symlink};
    let directory = TemporaryDirectory::new().unwrap();
    let paths = StoragePaths {
        settings: directory.path().join("shell.conf"),
        history: directory.path().join("history.json"),
        images: directory.path().join("images"),
    };
    let (mut storage, _) = Storage::open(paths.clone()).unwrap();
    storage.save_history(&fixture_history()).unwrap();
    drop(storage);
    let mut coordinator = NotificationCoordinator::open(paths.clone()).unwrap();
    assert!(
        coordinator
            .set_session(SessionState::Unlocked)
            .failure
            .is_none()
    );
    assert!(coordinator.set_center_open(true).failure.is_none());
    let generation = coordinator.state().history_generation();
    let expanded = BTreeSet::new();
    let visible = centre_entries(coordinator.state().history(), &expanded)
        .into_iter()
        .filter_map(|entry| match entry {
            CentreEntry::Row { index, .. } => Some(index),
            _ => None,
        })
        .collect::<Vec<_>>();
    let (controller, _, _, old_trigger) = configured(generation, visible.clone());
    let review = GroupClearReview::arm(
        &controller,
        old_trigger,
        generation,
        coordinator.state().history(),
        &expanded,
        coordinator.can_present() && coordinator.center_open(),
    )
    .unwrap();
    assert!(coordinator.set_center_open(false).failure.is_none());
    assert!(controller.centre_current(old_trigger.frame, generation)); // stale local receipt still exists in this fixture
    assert!(
        review
            .confirm(
                &controller,
                old_trigger,
                generation,
                coordinator.state().history(),
                &expanded,
                coordinator.can_present() && coordinator.center_open()
            )
            .is_none()
    );
    assert!(
        GroupClearReview::arm(
            &controller,
            old_trigger,
            generation,
            coordinator.state().history(),
            &expanded,
            coordinator.can_present() && coordinator.center_open()
        )
        .is_none()
    );
    // A fresh synthetic local frame after explicit reopening may arm a new
    // review; this is not a rebind of the consumed old token.
    assert!(coordinator.set_center_open(true).failure.is_none());
    let (mut controller, _, _, old) = configured(generation, visible.clone());
    assert!(controller.withdraw(old.frame));
    let fresh = prepare(&mut controller, generation, visible);
    assert!(controller.presented(fresh.clone()));
    let trigger = trigger(&fresh, generation, 0);
    let review = GroupClearReview::arm(
        &controller,
        trigger,
        generation,
        coordinator.state().history(),
        &expanded,
        coordinator.can_present() && coordinator.center_open(),
    )
    .unwrap();
    let external = directory.path().join("external-settings");
    fs::write(&external, b"fixture").unwrap();
    symlink(&external, &paths.settings).unwrap();
    let (reply, receive) = async_channel::bounded(1);
    let failed = coordinator.dispatch(
        Command::SetDoNotDisturb {
            enabled: true,
            reply,
        },
        0,
        0,
    );
    assert!(failed.failure.is_some());
    assert!(receive.try_recv().unwrap().is_err());
    assert!(coordinator.is_faulted());
    assert!(controller.centre_current(trigger.frame, generation));
    assert!(
        review
            .confirm(
                &controller,
                trigger,
                generation,
                coordinator.state().history(),
                &expanded,
                coordinator.can_present() && coordinator.center_open()
            )
            .is_none()
    );
    assert!(
        GroupClearReview::arm(
            &controller,
            trigger,
            generation,
            coordinator.state().history(),
            &expanded,
            coordinator.can_present() && coordinator.center_open()
        )
        .is_none()
    );
    assert_eq!(coordinator.state().history_generation(), generation);
    assert!(Storage::open(paths).is_err()); // symlink settings is rejected, not overwritten
    assert_eq!(fs::read(external).unwrap(), b"fixture");
}

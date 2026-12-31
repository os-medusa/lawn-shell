// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use crate::notification::{cache_image::load_cache_image, model::CloseReason, storage::ImageHint};
use lawn_toolkit::base::{file::TemporaryDirectory, settings::Settings};
use std::{fs, os::unix::fs::symlink};

fn fixture() -> (TemporaryDirectory, StoragePaths) {
    let directory = TemporaryDirectory::new().unwrap();
    let paths = StoragePaths {
        settings: directory.path().join("shell.conf"),
        history: directory.path().join("notification-history.json"),
        images: directory.path().join("notification-images"),
    };
    (directory, paths)
}

fn request<T>(
    c: &mut NotificationCoordinator,
    make: impl FnOnce(Reply<T>) -> Command,
    ms: u64,
) -> (zbus::fdo::Result<T>, Batch) {
    let (reply, receive) = async_channel::bounded(1);
    let batch = c.dispatch(make(reply), ms as i64, ms);
    (receive.try_recv().expect("foreground command reply"), batch)
}

fn notify(
    c: &mut NotificationCoordinator,
    sender: &str,
    title: &str,
    ms: u64,
) -> (zbus::fdo::Result<u32>, Batch) {
    request(
        c,
        |reply| Command::Notify {
            notification: Box::new(Notification {
                service: sender.into(),
                app_name: "App".into(),
                desktop_entry: "org.example.App".into(),
                summary: title.into(),
                ..Notification::default()
            }),
            inline_image: None,
            replaces_id: 0,
            reply,
        },
        ms,
    )
}

#[test]
fn startup_restores_inert_history_and_unknown_session_suppresses_new_notes() {
    let (_directory, paths) = fixture();
    fs::write(
        &paths.history,
        r#"[{"service":":1.1","summary":"Saved","id":99,"actions":["default","Open"]}]"#,
    )
    .unwrap();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    assert_eq!(c.session_state(), SessionState::Unknown);
    assert!(!c.can_present());
    assert!(c.state().banners_suppressed());
    assert_eq!(c.state().history()[0].id, 0);
    assert!(c.state().history()[0].actions.is_empty());
    let (id, batch) = notify(&mut c, ":1.1", "New", 0);
    let id = id.unwrap();
    assert!(batch.failure.is_none());
    assert_eq!(c.state().banners().count(), 0);
    assert_eq!(c.state().history().len(), 2);
    let g = c.state().history_generation();
    assert!(c.clear_history(g).events.is_empty());
    assert_eq!(c.state().history().len(), 2);
    assert!(c.set_session(SessionState::Unlocked).failure.is_none());
    assert!(c.can_present());
    assert_eq!(c.state().banners().count(), 0);
    assert_eq!(c.state().history()[0].id, id);
    let (readback, _) = Storage::open(paths).unwrap();
    assert!(!readback.settings().do_not_disturb);
}

#[test]
fn dnd_wire_toggle_is_durable_and_reports_changed_once() {
    let (_directory, paths) = fixture();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    assert!(c.set_session(SessionState::Unlocked).failure.is_none());
    let (reply, batch) = request(
        &mut c,
        |reply| Command::SetDoNotDisturb {
            enabled: true,
            reply,
        },
        0,
    );
    reply.unwrap();
    assert!(matches!(
        &batch.settings_signals[..],
        [SettingsSignal::DoNotDisturb]
    ));
    let (read, _) = request(&mut c, |reply| Command::GetDoNotDisturb { reply }, 1);
    assert!(read.unwrap());
    let (again, batch) = request(
        &mut c,
        |reply| Command::SetDoNotDisturb {
            enabled: true,
            reply,
        },
        2,
    );
    again.unwrap();
    assert!(batch.settings_signals.is_empty());
    notify(&mut c, ":1.1", "Muted", 3).0.unwrap();
    assert_eq!(c.state().banners().count(), 0);
    assert_eq!(c.state().history().len(), 1);
    assert!(Storage::open(paths).unwrap().0.settings().do_not_disturb);
}

#[test]
fn exact_authenticated_sender_and_no_application_hint_registration() {
    let (_directory, paths) = fixture();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    assert!(c.set_session(SessionState::Unlocked).failure.is_none());
    let id = notify(&mut c, ":1.1", "Note", 0).0.unwrap();
    let (bad, batch) = request(
        &mut c,
        |reply| Command::Close {
            sender: ":1.2".into(),
            id,
            reply,
        },
        1,
    );
    assert!(matches!(bad, Err(Error::InvalidArgs(_))));
    assert!(batch.events.is_empty());
    assert_eq!(c.state().banners().count(), 1);
    let (apps, _) = request(&mut c, |reply| Command::Applications { reply }, 2);
    assert!(apps.unwrap().is_empty());
    let (set, _) = request(
        &mut c,
        |reply| Command::SetApplicationMode {
            key: "org.example.App".into(),
            mode: 2,
            reply,
        },
        3,
    );
    assert!(matches!(set, Err(Error::InvalidArgs(_))));
    assert!(c.settings().applications.is_empty());
    assert!(!paths.settings.exists());
    let (ok, batch) = request(
        &mut c,
        |reply| Command::Close {
            sender: ":1.1".into(),
            id,
            reply,
        },
        4,
    );
    ok.unwrap();
    assert!(
        matches!(&batch.events[..],[Event::Closed{id:closed,reason:CloseReason::Revoked}] if *closed==id)
    );
}

#[test]
fn existing_app_policy_remains_applied_but_only_verified_registry_is_listed_or_editable() {
    let (_directory, paths) = fixture();
    let mut settings = Settings::new(paths.settings.clone());
    settings.set_value("Notifications/Applications/org.example.App/Name", "App");
    settings.set_int("Notifications/Applications/org.example.App/Mode", 1);
    settings.sync().unwrap();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    assert!(c.set_session(SessionState::Unlocked).failure.is_none());
    notify(&mut c, ":1.1", "Existing center policy", 0)
        .0
        .unwrap();
    assert_eq!(c.state().history().len(), 1);
    let (apps, _) = request(&mut c, |reply| Command::Applications { reply }, 1);
    assert!(apps.unwrap().is_empty());
    let batch = c.set_verified_installed_applications(vec![Application {
        key: "org.example.App".into(),
        name: "Installed metadata".into(),
        icon: "fresh-icon".into(),
        mode: ApplicationMode::Off, // stale resolver snapshot, ignored
    }]);
    assert!(matches!(
        &batch.settings_signals[..],
        [SettingsSignal::Applications]
    ));
    let (apps, _) = request(&mut c, |reply| Command::Applications { reply }, 2);
    let apps = apps.unwrap();
    assert_eq!((apps.len(), apps[0].mode), (1, 1));
    assert_eq!(apps[0].name, "Installed metadata");
    assert_eq!(apps[0].icon, "fresh-icon");
    let (bad, batch) = request(
        &mut c,
        |reply| Command::SetApplicationMode {
            key: "org.example.App".into(),
            mode: 99,
            reply,
        },
        3,
    );
    assert!(bad.is_err());
    assert!(batch.settings_signals.is_empty());
    let (ok, batch) = request(
        &mut c,
        |reply| Command::SetApplicationMode {
            key: "org.example.App".into(),
            mode: 2,
            reply,
        },
        4,
    );
    ok.unwrap();
    assert!(matches!(
        &batch.settings_signals[..],
        [SettingsSignal::Applications]
    ));
    assert_eq!(
        Storage::open(paths)
            .unwrap()
            .0
            .settings()
            .application_mode("org.example.App"),
        ApplicationMode::Off
    );
}

#[test]
fn lock_drains_banners_to_history_once_and_stale_ui_is_inert() {
    let (_directory, paths) = fixture();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    assert!(c.set_session(SessionState::Unlocked).failure.is_none());
    let id = notify(&mut c, ":1.1", "Live", 0).0.unwrap();
    let token = c.state().banner_generation(id).unwrap();
    let batch = c.set_session(SessionState::Locked);
    assert!(batch.events.contains(&Event::Closed {
        id,
        reason: CloseReason::Expired
    }));
    assert!(batch.events.contains(&Event::HistoryChanged));
    assert!(batch.failure.is_none());
    assert_eq!(c.state().history().len(), 1);
    assert!(c.dismiss_banner(id, token).events.is_empty());
    assert!(c.set_session(SessionState::Unknown).events.is_empty());
    assert!(c.set_session(SessionState::Unlocked).events.is_empty());
    assert_eq!(c.state().banners().count(), 0);
    let (_saved, rows) = Storage::open(paths).unwrap();
    assert_eq!(rows[0].summary, "Live");
    assert_eq!(rows[0].id, 0);
}

#[test]
fn persistence_failure_is_truthful_terminal_no_future_mutation_or_replay() {
    let (directory, paths) = fixture();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    let external = directory.path().join("external");
    fs::write(&external, b"[]").unwrap();
    symlink(&external, &paths.history).unwrap();
    let (reply, batch) = notify(&mut c, ":1.1", "Fails to persist", 0);
    assert!(matches!(reply, Err(Error::Failed(_))));
    assert!(batch.failure.is_some());
    assert!(batch.events.is_empty());
    assert!(batch.settings_signals.is_empty());
    assert!(c.is_faulted());
    assert!(!c.can_present());
    // Model has already changed; no rollback claim, no acknowledgement and
    // no automatic second write or later dispatch of a retained batch.
    assert_eq!(c.state().history().len(), 1);
    assert_eq!(fs::read(&external).unwrap(), b"[]");
    fs::remove_file(&paths.history).unwrap();
    let (reply, next) = notify(&mut c, ":1.1", "Do not mutate", 1);
    assert!(reply.is_err());
    assert!(next.events.is_empty());
    assert!(next.failure.is_none());
    assert_eq!(c.state().history().len(), 1);
    assert!(!paths.history.exists());
    assert!(c.tick(90000).events.is_empty());
    assert!(c.set_session(SessionState::Unlocked).events.is_empty());
    assert!(!c.can_present());
}

#[test]
fn settings_save_failure_does_not_report_success_or_signal() {
    let (directory, paths) = fixture();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    let external = directory.path().join("external.conf");
    fs::write(&external, b"[]").unwrap();
    symlink(&external, &paths.settings).unwrap();
    let (reply, batch) = request(
        &mut c,
        |reply| Command::SetDoNotDisturb {
            enabled: true,
            reply,
        },
        0,
    );
    assert!(reply.is_err());
    assert!(batch.failure.is_some());
    assert!(batch.events.is_empty());
    assert!(batch.settings_signals.is_empty());
    assert!(c.is_faulted());
    assert!(batch.settings_signals.is_empty());
    assert!(!c.settings().do_not_disturb);
    assert_eq!(fs::read(&external).unwrap(), b"[]");
}

#[test]
fn canceled_reply_is_not_applied() {
    let (_directory, paths) = fixture();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    let (reply, rx) = async_channel::bounded(1);
    drop(rx);
    let batch = c.dispatch(
        Command::SetDoNotDisturb {
            enabled: true,
            reply,
        },
        0,
        0,
    );
    assert!(batch.settings_signals.is_empty());
    assert!(!c.settings().do_not_disturb);
    assert!(!paths.settings.exists());
}

#[test]
fn banner_action_and_expiry_use_current_generation_and_write_history_once() {
    let (_directory, paths) = fixture();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    assert!(c.set_session(SessionState::Unlocked).failure.is_none());
    let (id, batch) = request(
        &mut c,
        |reply| Command::Notify {
            notification: Box::new(Notification {
                service: ":1.1".into(),
                summary: "Action".into(),
                actions: vec!["open".into(), "Open".into()],
                ..Notification::default()
            }),
            inline_image: None,
            replaces_id: 0,
            reply,
        },
        0,
    );
    let id = id.unwrap();
    assert!(batch.failure.is_none());
    let token = c.state().banner_generation(id).unwrap();
    assert!(c.invoke_banner_action(id, token, "Open").events.is_empty());
    let batch = c.invoke_banner_action(id, token, "open");
    assert_eq!(
        batch.events,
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
    assert!(!paths.history.exists());
    let id = notify(&mut c, ":1.1", "Later", 1).0.unwrap();
    let token = c.state().banner_generation(id).unwrap();
    c.set_banner_visible(id, token, true, 2);
    assert!(c.tick(7001).events.is_empty());
    let batch = c.tick(7002);
    assert!(batch.events.contains(&Event::HistoryChanged));
    assert!(batch.events.contains(&Event::Closed {
        id,
        reason: CloseReason::Expired
    }));
    assert!(batch.failure.is_none());
    let bytes = fs::read(&paths.history).unwrap();
    assert!(c.tick(9000).events.is_empty());
    assert_eq!(fs::read(paths.history).unwrap(), bytes);
}

#[test]
fn center_open_suppression_is_independent_and_never_reopens_after_lock() {
    let (_directory, paths) = fixture();
    let mut c = NotificationCoordinator::open(paths).unwrap();
    assert!(c.set_center_open(true).events.is_empty());
    assert!(!c.center_open());
    assert!(c.set_session(SessionState::Unlocked).failure.is_none());
    let id = notify(&mut c, ":1.1", "Live", 0).0.unwrap();
    let batch = c.set_center_open(true);
    assert!(c.center_open());
    assert!(c.can_present());
    assert!(c.state().banners_suppressed());
    assert!(batch.events.contains(&Event::Closed {
        id,
        reason: CloseReason::Expired
    }));
    notify(&mut c, ":1.1", "While center open", 1).0.unwrap();
    assert!(c.state().banners().next().is_none());
    assert!(c.set_session(SessionState::Unlocked).events.is_empty());
    assert!(c.center_open());
    assert!(c.set_session(SessionState::Locked).events.is_empty());
    assert!(!c.center_open());
    assert!(c.set_center_open(true).events.is_empty());
    assert!(c.set_session(SessionState::Unlocked).events.is_empty());
    assert!(!c.center_open());
    assert!(!c.state().banners_suppressed());
    notify(&mut c, ":1.1", "New banner", 2).0.unwrap();
    assert_eq!(c.state().banners().count(), 1);
}

#[test]
fn verified_registry_preserves_resolver_order_current_metadata_and_live_modes() {
    let (_directory, paths) = fixture();
    let mut settings = Settings::new(paths.settings.clone());
    for (key, name, mode) in [("org.example.A", "Old A", 0), ("org.example.B", "Old B", 1)] {
        let base = format!("Notifications/Applications/{key}");
        settings.set_value(&format!("{base}/Name"), name);
        settings.set_value(&format!("{base}/Icon"), "old-icon");
        settings.set_int(&format!("{base}/Mode"), mode);
    }
    settings.sync().unwrap();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    let a = Application {
        key: "org.example.A".into(),
        name: "Zulu A".into(),
        icon: "new-a".into(),
        mode: ApplicationMode::Off,
    };
    let b = Application {
        key: "org.example.B".into(),
        name: "Alpha B".into(),
        icon: "new-b".into(),
        mode: ApplicationMode::Off,
    };
    let unknown = Application {
        key: "org.example.Unknown".into(),
        name: "Not stored".into(),
        ..Application::default()
    };
    let duplicate = Application {
        name: "Ignore second duplicate".into(),
        ..b.clone()
    };
    let batch = c.set_verified_installed_applications(vec![
        b.clone(),
        unknown.clone(),
        duplicate,
        a.clone(),
    ]);
    assert!(matches!(
        &batch.settings_signals[..],
        [SettingsSignal::Applications]
    ));
    let (apps, _) = request(&mut c, |reply| Command::Applications { reply }, 0);
    assert_eq!(
        apps.unwrap()
            .iter()
            .map(|a| (a.key.as_str(), a.name.as_str(), a.icon.as_str(), a.mode))
            .collect::<Vec<_>>(),
        [
            ("org.example.B", "Alpha B", "new-b", 1),
            ("org.example.A", "Zulu A", "new-a", 0)
        ]
    );
    let (ok, batch) = request(
        &mut c,
        |reply| Command::SetApplicationMode {
            key: a.key.clone(),
            mode: 2,
            reply,
        },
        1,
    );
    ok.unwrap();
    assert!(matches!(
        &batch.settings_signals[..],
        [SettingsSignal::Applications]
    ));
    let (apps, _) = request(&mut c, |reply| Command::Applications { reply }, 2);
    assert_eq!(apps.unwrap()[1].mode, 2);
    // Metadata rescan with stale modes should not emit a duplicate signal.
    assert!(
        c.set_verified_installed_applications(vec![b.clone(), a.clone()])
            .settings_signals
            .is_empty()
    );
    let batch = c.set_verified_installed_applications(vec![b.clone()]);
    assert!(matches!(
        &batch.settings_signals[..],
        [SettingsSignal::Applications]
    ));
    let (bad, _) = request(
        &mut c,
        |reply| Command::SetApplicationMode {
            key: a.key.clone(),
            mode: 0,
            reply,
        },
        3,
    );
    assert!(matches!(bad, Err(Error::InvalidArgs(_))));
    let (bad, _) = request(
        &mut c,
        |reply| Command::SetApplicationMode {
            key: unknown.key.clone(),
            mode: 0,
            reply,
        },
        4,
    );
    assert!(matches!(bad, Err(Error::InvalidArgs(_))));
    // Resolver failure must be represented by an empty registry; no stale
    // verified row or write authority survives the failed rescan.
    assert!(matches!(
        &c.set_verified_installed_applications(Vec::new())
            .settings_signals[..],
        [SettingsSignal::Applications]
    ));
    let (apps, _) = request(&mut c, |reply| Command::Applications { reply }, 5);
    assert!(apps.unwrap().is_empty());
    let (bad, _) = request(
        &mut c,
        |reply| Command::SetApplicationMode {
            key: b.key.clone(),
            mode: 0,
            reply,
        },
        6,
    );
    assert!(matches!(bad, Err(Error::InvalidArgs(_))));
    let saved = Storage::open(paths).unwrap().0;
    assert_eq!(saved.settings().applications.len(), 2);
    assert_eq!(saved.settings().applications[&a.key].name, "Old A");
    assert_eq!(
        saved.settings().application_mode(&a.key),
        ApplicationMode::Off
    );
}

fn inline_hint() -> Box<ImageHint> {
    Box::new(ImageHint::from_data((2, 2, 6, false, 8, 3, [11u8, 22, 33].repeat(4))).unwrap())
}
fn submit_image(
    c: &mut NotificationCoordinator,
    sender: &str,
    title: &str,
    replaces_id: u32,
    ms: u64,
) -> (zbus::fdo::Result<u32>, Batch) {
    request(
        c,
        |reply| Command::Notify {
            notification: Box::new(Notification {
                service: sender.into(),
                app_name: "App".into(),
                desktop_entry: "org.example.App".into(),
                summary: title.into(),
                ..Notification::default()
            }),
            inline_image: Some(inline_hint()),
            replaces_id,
            reply,
        },
        ms,
    )
}
fn cache_count(paths: &StoragePaths) -> usize {
    fs::read_dir(&paths.images).map_or(0, |dir| dir.count())
}

#[test]
fn accepted_inline_png_roundtrip_expires_into_history_and_cleans_on_explicit_removal() {
    let (_directory, paths) = fixture();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    assert!(c.set_session(SessionState::Unlocked).failure.is_none());
    let (id, batch) = submit_image(&mut c, ":1.1", "Pixels", 0, 0);
    let id = id.unwrap();
    assert!(batch.failure.is_none());
    let note = c.state().open(id).unwrap();
    let generated = std::path::PathBuf::from(&note.image);
    assert!(note.app_icon.is_empty());
    assert_eq!(cache_count(&paths), 1);
    let verified = load_cache_image(&paths.images, &generated)
        .unwrap()
        .unwrap();
    assert_eq!(
        (verified.bitmap().width(), verified.bitmap().height()),
        (2, 2)
    );
    assert_eq!(verified.bitmap().pixel(0, 0), 0xff0b1621);
    assert!(matches!(&batch.events[..],[Event::Added(v)] if v.image==note.image));
    let legacy = paths.images.join("legacy-owned.png");
    fs::write(&legacy, b"unowned fixture").unwrap();
    let token = c.state().banner_generation(id).unwrap();
    c.set_banner_visible(id, token, true, 0);
    let expiry = c.tick(7000);
    assert!(expiry.failure.is_none());
    assert!(expiry.events.contains(&Event::HistoryChanged));
    assert!(generated.exists());
    assert_eq!(c.state().history()[0].image, generated.to_str().unwrap());
    assert_eq!(
        Storage::open(paths.clone()).unwrap().1[0].image,
        generated.to_str().unwrap()
    );
    let generation = c.state().history_generation();
    let removed = c.clear_history(generation);
    assert!(removed.failure.is_none());
    assert!(!generated.exists());
    assert_eq!(fs::read(legacy).unwrap(), b"unowned fixture");
}

#[test]
fn off_dedup_and_cancel_do_not_prepare_inline_images_or_touch_cache() {
    let (_directory, paths) = fixture();
    let mut settings = Settings::new(paths.settings.clone());
    settings.set_value("Notifications/Applications/org.example.App/Name", "App");
    settings.set_int("Notifications/Applications/org.example.App/Mode", 2);
    settings.sync().unwrap();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    assert!(c.set_session(SessionState::Unlocked).failure.is_none());
    let (id, batch) = submit_image(&mut c, ":1.1", "Off", 0, 0);
    assert!(batch.events.is_empty());
    assert!(c.state().open(id.unwrap()).is_none());
    assert!(!paths.images.exists());
    let batch = c.set_verified_installed_applications(vec![Application {
        key: "org.example.App".into(),
        name: "App".into(),
        icon: String::new(),
        mode: ApplicationMode::Off,
    }]);
    assert!(batch.failure.is_none());
    request(
        &mut c,
        |reply| Command::SetApplicationMode {
            key: "org.example.App".into(),
            mode: 0,
            reply,
        },
        1,
    )
    .0
    .unwrap();
    let id = notify(&mut c, ":1.1", "Repeat", 2).0.unwrap();
    let (same, batch) = submit_image(&mut c, ":1.1", "Repeat", 0, 3);
    assert_eq!(same.unwrap(), id);
    assert!(batch.events.is_empty());
    assert!(!paths.images.exists());
    let (reply, receiver) = async_channel::bounded(1);
    drop(receiver);
    let canceled = c.dispatch(
        Command::Notify {
            notification: Box::new(Notification {
                service: ":1.1".into(),
                summary: "Cancelled".into(),
                ..Notification::default()
            }),
            inline_image: Some(inline_hint()),
            replaces_id: 0,
            reply,
        },
        4,
        4,
    );
    assert!(canceled.events.is_empty());
    assert!(!paths.images.exists());
}

#[test]
fn replacement_and_revoke_remove_only_unreferenced_owned_cache_files() {
    let (_directory, paths) = fixture();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    assert!(c.set_session(SessionState::Unlocked).failure.is_none());
    let id = submit_image(&mut c, ":1.1", "First", 0, 0).0.unwrap();
    let old = std::path::PathBuf::from(&c.state().open(id).unwrap().image);
    let (same, batch) = submit_image(&mut c, ":1.1", "Replace", id, 1);
    assert_eq!(same.unwrap(), id);
    assert!(batch.failure.is_none());
    let replacement = std::path::PathBuf::from(&c.state().open(id).unwrap().image);
    assert_ne!(old, replacement);
    assert!(!old.exists());
    assert!(replacement.exists());
    let other = request(
        &mut c,
        |reply| Command::Notify {
            notification: Box::new(Notification {
                service: ":1.2".into(),
                summary: "Still referenced as icon".into(),
                app_icon: replacement.to_str().unwrap().into(),
                ..Notification::default()
            }),
            inline_image: None,
            replaces_id: 0,
            reply,
        },
        2,
    )
    .0
    .unwrap();
    let (foreign, batch) = request(
        &mut c,
        |reply| Command::Close {
            sender: ":1.2".into(),
            id,
            reply,
        },
        3,
    );
    assert!(foreign.is_err());
    assert!(batch.events.is_empty());
    assert!(replacement.exists());
    let (closed, batch) = request(
        &mut c,
        |reply| Command::Close {
            sender: ":1.1".into(),
            id,
            reply,
        },
        4,
    );
    closed.unwrap();
    assert!(batch.failure.is_none());
    assert!(replacement.exists()); // current icon ref
    let generation = c.state().banner_generation(other).unwrap();
    c.set_banner_visible(other, generation, true, 4);
    assert!(c.tick(7004).failure.is_none());
    assert!(replacement.exists()); // committed history icon ref
    let history = c.state().history_generation();
    assert!(c.clear_history(history).failure.is_none());
    assert!(!replacement.exists());
}

#[test]
fn preparation_failure_is_terminal_without_mutating_previous_model_or_writing_external_path() {
    let (directory, mut paths) = fixture();
    let parent = directory.path().join("cache-parent");
    paths.images = parent.join("notification-images");
    let external = directory.path().join("external-dir");
    fs::create_dir(&external).unwrap();
    symlink(&external, &parent).unwrap();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    assert!(c.set_session(SessionState::Unlocked).failure.is_none());
    let id = notify(&mut c, ":1.1", "Old", 0).0.unwrap();
    let old = c.state().open(id).unwrap().clone();
    let generation = c.state().banner_generation(id);
    let history_generation = c.state().history_generation();
    let (reply, batch) = submit_image(&mut c, ":1.1", "Failed replace", id, 1);
    assert!(matches!(reply,Err(Error::Failed(ref text)) if text.contains("not admitted")));
    assert!(batch.failure.is_some());
    assert!(batch.events.is_empty());
    assert!(batch.settings_signals.is_empty());
    assert!(c.is_faulted());
    assert_eq!(c.state().open(id), Some(&old));
    assert_eq!(c.state().banner_generation(id), generation);
    assert_eq!(c.state().history_generation(), history_generation);
    assert!(c.state().open(id + 1).is_none());
    assert_eq!(fs::read_dir(&external).unwrap().count(), 0);
}

#[test]
fn non_utf8_generated_path_is_not_published_and_orphan_is_not_pruned_on_fault() {
    use std::os::unix::ffi::OsStringExt;
    let (directory, mut paths) = fixture();
    paths.images = directory
        .path()
        .join(std::ffi::OsString::from_vec(b"cache-\xff".to_vec()));
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    let (reply, batch) = submit_image(&mut c, ":1.1", "Invalid path projection", 0, 0);
    assert!(reply.is_err());
    assert!(batch.failure.is_some());
    assert!(batch.events.is_empty());
    assert!(c.is_faulted());
    assert!(c.state().history().is_empty());
    assert!(c.state().open(1).is_none());
    assert_eq!(cache_count(&paths), 1); // uncertain orphan is deliberately retained
    assert!(c.tick(10000).events.is_empty());
    assert_eq!(cache_count(&paths), 1);
}

#[test]
fn history_failure_keeps_prepared_png_orphan_and_never_emits_success() {
    let (directory, paths) = fixture();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    let external = directory.path().join("external-history");
    fs::write(&external, b"[]").unwrap();
    symlink(&external, &paths.history).unwrap();
    let (reply, batch) = submit_image(&mut c, ":1.1", "History failure", 0, 0);
    assert!(reply.is_err());
    assert!(batch.failure.is_some());
    assert!(batch.events.is_empty());
    assert!(batch.settings_signals.is_empty());
    assert!(c.is_faulted());
    assert_eq!(c.state().history().len(), 1); // model changed, no success claimed
    assert_eq!(cache_count(&paths), 1); // do not cleanup on failed history commit
    assert_eq!(fs::read(external).unwrap(), b"[]");
    let image = std::path::PathBuf::from(&c.state().history()[0].image);
    assert!(image.exists());
    assert!(
        c.clear_history(c.state().history_generation())
            .events
            .is_empty()
    );
    assert!(image.exists());
}

#[test]
fn cleanup_failure_stops_service_without_publishing_close_or_touching_external_file() {
    let (directory, paths) = fixture();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    assert!(c.set_session(SessionState::Unlocked).failure.is_none());
    let id = submit_image(&mut c, ":1.1", "Live", 0, 0).0.unwrap();
    let image = std::path::PathBuf::from(&c.state().open(id).unwrap().image);
    let moved = directory.path().join("old-cache");
    fs::rename(&paths.images, &moved).unwrap();
    let outside = directory.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let external = outside.join(image.file_name().unwrap());
    fs::write(&external, b"unowned").unwrap();
    symlink(&outside, &paths.images).unwrap();
    let (reply, batch) = request(
        &mut c,
        |reply| Command::Close {
            sender: ":1.1".into(),
            id,
            reply,
        },
        1,
    );
    assert!(reply.is_err());
    assert!(batch.failure.is_some());
    assert!(batch.events.is_empty());
    assert!(batch.settings_signals.is_empty());
    assert!(c.is_faulted());
    assert!(c.state().open(id).is_none());
    assert_eq!(fs::read(external).unwrap(), b"unowned");
    assert!(moved.join(image.file_name().unwrap()).exists());
}

#[test]
fn pinned_banner_image_returns_only_current_verified_pixels_and_exact_reference() {
    let (_directory, paths) = fixture();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    assert!(c.set_session(SessionState::Unlocked).failure.is_none());
    let id = submit_image(&mut c, ":1.1", "Current", 0, 0).0.unwrap();
    let generation = c.state().banner_generation(id).unwrap();
    let image_ref = c.state().open(id).unwrap().image.clone();
    let original = fs::read(&image_ref).unwrap();
    let loaded = c.load_banner_images(id, generation).unwrap();
    assert_eq!(loaded.pin, ImageRowPin::Banner { id, generation });
    assert!(loaded.icon_reference.is_empty());
    assert!(loaded.icon.is_none());
    assert_eq!(loaded.image_reference, image_ref);
    let verified = loaded.image.unwrap();
    assert_eq!(
        (verified.bitmap().width(), verified.bitmap().height()),
        (2, 2)
    );
    assert_eq!(verified.bitmap().pixel(0, 0), 0xff0b1621);
    assert!(!verified.normalized_png().is_empty());
    assert_eq!(fs::read(&image_ref).unwrap(), original);
    assert!(c.load_banner_images(id, generation + 1).is_none());
    assert!(c.load_banner_images(id + 1, generation).is_none());
    assert!(
        c.load_history_images(c.state().history_generation(), 0)
            .is_none()
    );
    let (same, batch) = submit_image(&mut c, ":1.1", "Changed", id, 1);
    assert_eq!(same.unwrap(), id);
    assert!(batch.failure.is_none());
    let new = c.state().banner_generation(id).unwrap();
    assert_ne!(new, generation);
    assert!(c.load_banner_images(id, generation).is_none());
    let now = c.load_banner_images(id, new).unwrap();
    assert_ne!(now.image_reference, image_ref);
    assert_eq!(now.image_reference, c.state().open(id).unwrap().image);
    assert!(now.image.is_some());
    assert!(!std::path::Path::new(&image_ref).exists());
}

#[test]
fn pinned_history_image_requires_open_center_current_generation_and_index() {
    let (_directory, paths) = fixture();
    let mut c = NotificationCoordinator::open(paths).unwrap();
    // Unknown accepts history only, but never permits presentation.
    let id = submit_image(&mut c, ":1.1", "Saved", 0, 0).0.unwrap();
    let initial = c.state().history_generation();
    assert!(c.load_history_images(initial, 0).is_none());
    assert!(c.set_session(SessionState::Unlocked).failure.is_none());
    assert!(c.load_history_images(initial, 0).is_none());
    assert!(c.set_center_open(true).failure.is_none());
    let saved = c.load_history_images(initial, 0).unwrap();
    assert_eq!(
        saved.pin,
        ImageRowPin::History {
            generation: initial,
            index: 0
        }
    );
    assert_eq!(saved.image_reference, c.state().history()[0].image);
    assert!(saved.image.is_some());
    assert!(c.load_banner_images(id, 1).is_none());
    assert!(c.load_history_images(initial, 1).is_none());
    submit_image(&mut c, ":1.1", "New", 0, 1).0.unwrap();
    let updated = c.state().history_generation();
    assert_ne!(updated, initial);
    assert!(c.load_history_images(initial, 0).is_none());
    assert!(c.load_history_images(updated, usize::MAX).is_none());
    assert_eq!(
        c.load_history_images(updated, 1).unwrap().image_reference,
        saved.image_reference
    );
    assert!(c.set_center_open(false).failure.is_none());
    assert!(c.load_history_images(updated, 1).is_none());
    assert!(c.set_center_open(true).failure.is_none());
    assert!(c.set_session(SessionState::Locked).failure.is_none());
    assert!(c.load_history_images(updated, 1).is_none());
    assert!(c.set_session(SessionState::Unknown).failure.is_none());
    assert!(c.load_history_images(updated, 1).is_none());
    assert!(c.set_session(SessionState::Unlocked).failure.is_none());
    assert!(c.load_history_images(updated, 1).is_none()); // no automatic center reopening
}

#[test]
fn center_open_drains_banner_and_only_exact_history_pin_can_load_its_image() {
    let (_directory, paths) = fixture();
    let mut c = NotificationCoordinator::open(paths).unwrap();
    assert!(c.set_session(SessionState::Unlocked).failure.is_none());
    let id = submit_image(&mut c, ":1.1", "Banner", 0, 0).0.unwrap();
    let generation = c.state().banner_generation(id).unwrap();
    let before = c.load_banner_images(id, generation).unwrap();
    assert!(before.image.is_some());
    let batch = c.set_center_open(true);
    assert!(batch.failure.is_none());
    assert!(c.load_banner_images(id, generation).is_none());
    let history = c.state().history_generation();
    let after = c.load_history_images(history, 0).unwrap();
    assert_eq!(after.image_reference, before.image_reference);
    assert_eq!(
        after.image.unwrap().normalized_png(),
        before.image.unwrap().normalized_png()
    );
    assert!(c.clear_history(history).failure.is_none());
    assert!(c.load_history_images(history, 0).is_none());
}

#[test]
fn legacy_current_refs_omit_malformed_missing_and_external_paths_independently_without_mutation() {
    let (directory, paths) = fixture();
    let (mut legacy, _) = Storage::open(paths.clone()).unwrap();
    let good = legacy.save_image(inline_hint().as_ref()).unwrap();
    let malformed = legacy.save_image(inline_hint().as_ref()).unwrap();
    fs::write(&malformed, b"not a PNG fixture").unwrap();
    let missing = paths.images.join(format!(
        "{}.png",
        lawn_toolkit::base::uuid::Uuid::generate()
    ));
    let outside_paths = StoragePaths {
        settings: directory.path().join("outside.conf"),
        history: directory.path().join("outside-history.json"),
        images: directory.path().join("outside-cache"),
    };
    let (mut outside_storage, _) = Storage::open(outside_paths.clone()).unwrap();
    let outside = outside_storage.save_image(inline_hint().as_ref()).unwrap();
    assert!(
        load_cache_image(&outside_paths.images, &outside)
            .unwrap()
            .is_some()
    );
    let outside_bytes = fs::read(&outside).unwrap();
    // Static FIFO outside the configured cache cannot be an image source.
    let fifo = directory.path().join(format!(
        "{}.png",
        lawn_toolkit::base::uuid::Uuid::generate()
    ));
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        &fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
    )
    .unwrap();
    let rows = [
        Notification {
            app_name: "A".into(),
            summary: "Mixed".into(),
            app_icon: good.to_str().unwrap().into(),
            image: malformed.to_str().unwrap().into(),
            ..Notification::default()
        },
        Notification {
            app_name: "B".into(),
            summary: "Outside".into(),
            app_icon: outside.to_str().unwrap().into(),
            image: missing.to_str().unwrap().into(),
            ..Notification::default()
        },
        Notification {
            app_name: "C".into(),
            summary: "FIFO".into(),
            app_icon: fifo.to_str().unwrap().into(),
            image: good.to_str().unwrap().into(),
            ..Notification::default()
        },
        Notification {
            app_name: "D".into(),
            summary: "Same exact refs".into(),
            app_icon: good.to_str().unwrap().into(),
            image: good.to_str().unwrap().into(),
            ..Notification::default()
        },
    ];
    legacy.save_history(&rows).unwrap();
    drop(legacy);
    let history_bytes = fs::read(&paths.history).unwrap();
    let good_bytes = fs::read(&good).unwrap();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    assert!(c.set_session(SessionState::Unlocked).failure.is_none());
    assert!(c.set_center_open(true).failure.is_none());
    let generation = c.state().history_generation();
    let before = c.state().history().to_vec();
    let mixed = c.load_history_images(generation, 0).unwrap();
    assert_eq!(mixed.icon_reference, good.to_str().unwrap());
    assert_eq!(mixed.image_reference, malformed.to_str().unwrap());
    assert_eq!(mixed.icon.unwrap().bitmap().pixel(0, 0), 0xff0b1621);
    assert!(mixed.image.is_none());
    let external = c.load_history_images(generation, 1).unwrap();
    assert_eq!(external.icon_reference, outside.to_str().unwrap());
    assert!(external.icon.is_none());
    assert!(external.image.is_none());
    let pipe = c.load_history_images(generation, 2).unwrap();
    assert!(pipe.icon.is_none());
    assert!(pipe.image.is_some());
    let identical = c.load_history_images(generation, 3).unwrap();
    assert_eq!(identical.icon_reference, identical.image_reference);
    assert_eq!(
        identical.icon.unwrap().normalized_png(),
        identical.image.unwrap().normalized_png()
    );
    assert!(!c.is_faulted());
    assert_eq!(c.state().history_generation(), generation);
    assert_eq!(c.state().history(), before);
    assert_eq!(fs::read(&paths.history).unwrap(), history_bytes);
    assert_eq!(fs::read(&good).unwrap(), good_bytes);
    assert_eq!(fs::read(&malformed).unwrap(), b"not a PNG fixture");
    assert_eq!(fs::read(outside).unwrap(), outside_bytes);
    assert!(!missing.exists());
    assert_eq!(cache_count(&paths), 2);
}

#[test]
fn terminal_fault_denies_current_image_pin_without_attempting_optional_load() {
    let (directory, paths) = fixture();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    assert!(c.set_session(SessionState::Unlocked).failure.is_none());
    let id = submit_image(&mut c, ":1.1", "Live", 0, 0).0.unwrap();
    let generation = c.state().banner_generation(id).unwrap();
    assert!(
        c.load_banner_images(id, generation)
            .unwrap()
            .image
            .is_some()
    );
    let external = directory.path().join("settings-external");
    fs::write(&external, b"untouched").unwrap();
    symlink(&external, &paths.settings).unwrap();
    let (reply, batch) = request(
        &mut c,
        |reply| Command::SetDoNotDisturb {
            enabled: true,
            reply,
        },
        1,
    );
    assert!(reply.is_err());
    assert!(batch.failure.is_some());
    assert!(c.is_faulted());
    // Model row still exists after settings persistence fault; presentation
    // must nevertheless not read or return those current pixels.
    assert_eq!(c.state().banner_generation(id), Some(generation));
    assert!(c.load_banner_images(id, generation).is_none());
    assert_eq!(fs::read(external).unwrap(), b"untouched");
}

#[test]
fn overlong_legacy_image_reference_denies_entire_pin_without_touching_other_image() {
    use crate::notification::cache_image::MAX_IMAGE_REFERENCE_BYTES;
    let (_directory, paths) = fixture();
    let (mut legacy, _) = Storage::open(paths.clone()).unwrap();
    let generated = legacy.save_image(inline_hint().as_ref()).unwrap();
    let exact = "é".repeat(MAX_IMAGE_REFERENCE_BYTES / 2);
    let overlong = exact.clone() + "x";
    assert_eq!(exact.len(), MAX_IMAGE_REFERENCE_BYTES);
    let rows = [
        Notification {
            app_name: "A".into(),
            summary: "Too long".into(),
            app_icon: overlong,
            image: generated.to_str().unwrap().into(),
            ..Notification::default()
        },
        Notification {
            app_name: "B".into(),
            summary: "Exact bytes".into(),
            app_icon: exact.clone(),
            image: generated.to_str().unwrap().into(),
            ..Notification::default()
        },
    ];
    legacy.save_history(&rows).unwrap();
    drop(legacy);
    let bytes = fs::read(&generated).unwrap();
    let history = fs::read(&paths.history).unwrap();
    let mut c = NotificationCoordinator::open(paths.clone()).unwrap();
    assert!(c.set_session(SessionState::Unlocked).failure.is_none());
    assert!(c.set_center_open(true).failure.is_none());
    let generation = c.state().history_generation();
    let before = c.state().history().to_vec();
    assert!(c.load_history_images(generation, 0).is_none());
    assert!(!c.is_faulted());
    assert_eq!(c.state().history_generation(), generation);
    assert_eq!(c.state().history(), before);
    let admitted = c.load_history_images(generation, 1).unwrap();
    assert_eq!(admitted.icon_reference, exact);
    assert!(admitted.icon.is_none());
    assert!(admitted.image.is_some());
    assert_eq!(fs::read(&generated).unwrap(), bytes);
    assert_eq!(fs::read(&paths.history).unwrap(), history);
}

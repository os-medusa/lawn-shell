// SPDX-License-Identifier: GPL-3.0-only
use super::*;

#[test]
fn service_registration_and_caller_path_preserve_their_addresses() {
    assert_eq!(
        registration("org.example.Tray"),
        Some(("org.example.Tray", ITEM_PATH))
    );
    assert_eq!(
        registration(":1.72/Another/Menu"),
        Some((":1.72", "/Another/Menu"))
    );
    assert_eq!(registration("/missing_owner"), None);
    assert_eq!(registration("org.example.Tray/invalid-path"), None);
    assert_eq!(registration(&"x".repeat(1025)), None);
}

#[test]
fn projects_attention_and_hides_passive_through_panel_semantics() {
    let string = |s: &str| OwnedValue::try_from(Value::from(s)).unwrap();
    let mut p = Properties::new();
    p.insert("Id".into(), string("Mail"));
    p.insert("Status".into(), string("NeedsAttention"));
    p.insert("IconName".into(), string("mail"));
    p.insert("AttentionIconName".into(), string("mail-unread"));
    let k = TrayKey {
        service_epoch: 1,
        binding: 1,
    };
    let row = project(k, p.clone()).unwrap().unwrap();
    assert_eq!(row.row.name, "Mail");
    assert_eq!(row.icon_name.as_deref(), Some("mail-unread"));
    p.insert("Status".into(), string("Passive"));
    assert!(project(k, p).unwrap().is_none());
}

#[cfg(feature = "dbus-tests")]
mod bus {
    use super::*;
    use crate::test_bus::PrivateDaemon;
    use futures_lite::future::block_on;
    use std::sync::{Arc, Mutex};

    struct Watcher(Arc<Mutex<Vec<String>>>);
    #[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
    impl Watcher {
        #[zbus(property)]
        fn registered_status_notifier_items(&self) -> Vec<String> {
            self.0.lock().unwrap().clone()
        }
    }
    struct Item(&'static str);
    #[zbus::interface(name = "org.kde.StatusNotifierItem")]
    impl Item {
        #[zbus(property)]
        fn title(&self) -> &str {
            self.0
        }
        #[zbus(property)]
        fn status(&self) -> &str {
            "Active"
        }
        #[zbus(property)]
        fn icon_name(&self) -> &str {
            "mail-unread"
        }
    }

    struct Slow;
    #[zbus::interface(name = "org.kde.StatusNotifierItem")]
    impl Slow {
        #[zbus(property)]
        async fn title(&self) -> &str {
            async_io::Timer::after(Duration::from_secs(1)).await;
            "Slow"
        }
        #[zbus(property)]
        fn status(&self) -> &str {
            "Active"
        }
    }
    #[test]
    #[ignore = "requires fixture-owned dbus-daemon and AF_UNIX; never uses a host bus"]
    fn samples_existing_watcher_without_owning_it_across_restart() {
        let daemon = PrivateDaemon::spawn();
        block_on(async {
            let client = daemon.connect().await;
            let mut tray = TraySource::new(client.clone());
            let proxy = DBusProxy::new(&client).await.unwrap();
            let mut signals = tray.subscribe().unwrap().await.unwrap();
            assert!(tray.subscribe().is_none());
            let read = tray.begin().unwrap().read().await;
            assert!(tray.finish(read).unwrap().is_none());
            assert!(owner(&proxy, WATCHER).await.is_none());
            let registrations = Arc::new(Mutex::new(Vec::new()));
            let watcher = daemon
                .builder()
                .serve_at(WATCHER_PATH, Watcher(registrations.clone()))
                .unwrap()
                .name(WATCHER)
                .unwrap()
                .build()
                .await
                .unwrap();
            let app = daemon
                .builder()
                .serve_at(ITEM_PATH, Item("First"))
                .unwrap()
                .name("org.example.Mail")
                .unwrap()
                .build()
                .await
                .unwrap();
            let second = daemon
                .builder()
                .serve_at("/Another", Item("Second"))
                .unwrap()
                .build()
                .await
                .unwrap();
            let direct = format!("{}/Another", second.unique_name().unwrap());
            let slow = daemon
                .builder()
                .serve_at(ITEM_PATH, Slow)
                .unwrap()
                .build()
                .await
                .unwrap();
            *registrations.lock().unwrap() = vec![
                slow.unique_name().unwrap().to_string(),
                "org.example.Mail".into(),
                direct.clone(),
            ];
            let first = tray.begin().unwrap().read().await;
            let latest = tray.begin().unwrap().read().await;
            assert!(matches!(tray.finish(first), Err(Superseded)));
            let rows = tray.finish(latest).unwrap().unwrap();
            assert_eq!(
                rows.iter().map(|r| r.row.name.as_str()).collect::<Vec<_>>(),
                ["First", "Second"]
            );
            assert_ne!(rows[0].row.key, rows[1].row.key);
            // This fixture must deliver a real roster/owner/item wake. Which
            // one arrives first is deliberately not a presentation claim.
            app.emit_signal(None::<&str>, ITEM_PATH, ITEM, "NewTitle", &())
                .await
                .unwrap();
            let _ = futures_lite::future::or(
                async {
                    loop {
                        let change = signals.next().await;
                        assert!(!change.terminal());
                        if tray.changed(change) {
                            break;
                        }
                    }
                },
                async {
                    async_io::Timer::after(Duration::from_secs(2)).await;
                    panic!("missing watcher/item hint");
                },
            )
            .await;
            // Pending output also stops being usable when the host retires it.
            let old = tray.begin().unwrap().read().await;
            tray.invalidate();
            assert!(matches!(tray.finish(old), Err(Superseded)));
            assert_eq!(
                owner(&proxy, WATCHER).await.as_deref(),
                Some(watcher.unique_name().unwrap().as_str())
            );
            assert!(watcher.release_name(WATCHER).await.unwrap());
            let absent = tray.begin().unwrap().read().await;
            assert!(tray.finish(absent).unwrap().is_none());
            assert!(owner(&proxy, WATCHER).await.is_none());
            let next = daemon
                .builder()
                .serve_at(WATCHER_PATH, Watcher(Arc::new(Mutex::new(vec![direct]))))
                .unwrap()
                .name(WATCHER)
                .unwrap()
                .build()
                .await
                .unwrap();
            let resumed = tray.begin().unwrap().read().await;
            let r = tray.finish(resumed).unwrap().unwrap();
            assert_eq!(r.len(), 1);
            assert_eq!(r[0].row.name, "Second");
            assert_ne!(r[0].row.key, rows[1].row.key);
            assert_eq!(
                owner(&proxy, WATCHER).await.as_deref(),
                Some(next.unique_name().unwrap().as_str())
            );
            assert!(!app.is_closed());
            assert!(!second.is_closed());
        });
    }
}

#[cfg(feature = "dbus-tests")]
#[test]
fn superseding_or_retiring_the_actual_read_closes_its_wait() {
    use futures_lite::future::{block_on, poll_once};
    use std::pin::pin;
    block_on(async {
        let (_peer, bus) = local_fixture::pair().await;
        let mut source = TraySource::new(bus);
        let first = source.begin().unwrap();
        let next = source.begin().unwrap();
        assert!(first.cancelled.is_closed());
        assert!(!next.cancelled.is_closed());
        let old = pin!(first.read());
        let completed = poll_once(old)
            .await
            .expect("closed ticket did not resolve immediately");
        assert!(completed.sample.is_none());
        assert!(matches!(source.finish(completed), Err(Superseded)));

        source.retire_scope();
        assert!(next.cancelled.is_closed());
        let pending = pin!(next.read());
        let completed = poll_once(pending)
            .await
            .expect("retired scope did not wake pending read");
        assert!(completed.sample.is_none());
        assert!(matches!(source.finish(completed), Err(Superseded)));

        let signals = source.subscribe().unwrap().await.unwrap();
        let reading = source.begin().unwrap();
        assert!(
            reading
                .subscription
                .as_ref()
                .is_some_and(|s| !s.is_closed())
        );
        drop(signals);
        assert!(reading.subscription.as_ref().unwrap().is_closed());
        let read = pin!(reading.read());
        let result = poll_once(read)
            .await
            .expect("dropped subscriber did not stop the read");
        assert!(result.sample.is_none());
    });
}

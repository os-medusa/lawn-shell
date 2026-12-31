// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use futures_lite::future::block_on;

fn request(summary: &str) -> WireRequest {
    WireRequest {
        app_name: "fixture".into(),
        replaces_id: 0,
        app_icon: String::new(),
        summary: summary.into(),
        body: "body".into(),
        actions: vec!["default".into(), "Open".into()],
        hints: Hints::new(),
        expire_timeout: -1,
    }
}

#[test]
fn trusted_header_not_desktop_hint_controls_service() {
    let mut r = request("summary");
    r.hints.insert(
        "desktop-entry".into(),
        OwnedValue::from(zbus::zvariant::Str::from("org.example.Trusted")),
    );
    r.hints.insert(
        "sender".into(),
        OwnedValue::from(zbus::zvariant::Str::from(":1.99")),
    );
    let (n, replaces) = r.parse(":1.4".into()).unwrap();
    assert_eq!(n.service, ":1.4");
    assert_eq!(n.desktop_entry, "org.example.Trusted");
    assert_eq!(replaces, 0);
    let mut malformed = request("summary");
    malformed.hints.insert(
        "urgency".into(),
        OwnedValue::from(zbus::zvariant::Str::from("not-an-int")),
    );
    malformed.app_icon = "../private-file".into();
    let (n, _) = malformed.parse(":1.4".into()).unwrap();
    assert_eq!(n.urgency, 1);
    assert!(n.app_icon.is_empty());
    assert!(request("summary").parse(String::new()).is_err());
}

#[test]
fn malformed_actions_do_not_become_invokable_from_labels() {
    let mut r = request("summary");
    r.actions.extend(["x".into(), "X".into(), "orphan".into()]);
    let (n, _) = r.parse(":1.4".into()).unwrap();
    assert_eq!(n.actions, ["default", "Open", "x", "X"]);
}

#[test]
fn oversized_input_fails_prior_to_enqueue() {
    let mut r = request(&"x".repeat(MAX_TEXT_BYTES + 1));
    assert!(r.parse(":1.4".into()).is_err());
    r = request("ok");
    r.actions = vec!["x".into(); MAX_ACTION_STRINGS + 2];
    assert!(r.parse(":1.4".into()).is_err());
}

#[test]
fn queue_not_ready_full_and_shutdown_are_distinct_from_success() {
    let (wire, inbox) = bridge(Capabilities::default());
    assert!(matches!(
        wire.enqueue(Command::Close {
            sender: ":1.4".into(),
            id: 1,
            reply: async_channel::bounded(1).0
        }),
        Err(zbus::fdo::Error::Failed(_))
    ));
    inbox.activate();
    let (reply, receive) = async_channel::bounded(1);
    wire.enqueue(Command::Close {
        sender: ":1.4".into(),
        id: 1,
        reply,
    })
    .unwrap();
    for _ in 1..QUEUE_CAPACITY {
        wire.enqueue(Command::Close {
            sender: ":1.4".into(),
            id: 1,
            reply: async_channel::bounded(1).0,
        })
        .unwrap();
    }
    assert!(matches!(
        wire.enqueue(Command::Close {
            sender: ":1.4".into(),
            id: 1,
            reply: async_channel::bounded(1).0
        }),
        Err(zbus::fdo::Error::LimitsExceeded(_))
    ));
    drop(inbox);
    assert!(block_on(receive.recv()).is_err());
    assert!(
        wire.enqueue(Command::Close {
            sender: ":1.4".into(),
            id: 1,
            reply: async_channel::bounded(1).0
        })
        .is_err()
    );
}

#[test]
fn conservative_default_capabilities() {
    assert!(Capabilities::default().names().is_empty());
    assert_eq!(
        Capabilities {
            body: true,
            actions: true,
            ..Default::default()
        }
        .names(),
        ["body", "actions"]
    );
}

#[cfg(feature = "dbus-tests")]
#[test]
fn isolated_channel_wire_methods_and_sender() {
    use zbus::{Guid, connection::socket::Channel};
    block_on(async {
        let (wire, inbox) = bridge(Capabilities {
            body: true,
            ..Default::default()
        });
        let (a, b) = Channel::pair();
        let guid = Guid::generate();
        let server = Builder::authenticated_socket(a, guid.clone())
            .unwrap()
            .p2p()
            .unique_name(":1.60")
            .unwrap()
            .serve_at(PATH, wire.clone())
            .unwrap()
            .serve_at(SETTINGS_PATH, WireSettings(wire))
            .unwrap()
            .build()
            .await
            .unwrap();
        let client = Builder::authenticated_socket(b, guid)
            .unwrap()
            .p2p()
            .unique_name(":1.61")
            .unwrap()
            .build()
            .await
            .unwrap();
        let proxy = zbus::Proxy::new(&client, ":1.60", PATH, SERVICE)
            .await
            .unwrap();
        assert!(
            proxy
                .call::<_, _, Vec<String>>("GetCapabilities", &())
                .await
                .is_err()
        );
        inbox.activate();
        let caps: Vec<String> = proxy.call("GetCapabilities", &()).await.unwrap();
        assert_eq!(caps, ["body"]);
        let info: (String, String, String, String) =
            proxy.call("GetServerInformation", &()).await.unwrap();
        assert_eq!((info.0.as_str(), info.3.as_str()), ("Lawn Shell", "1.2"));
        let request_body = (
            "fixture",
            0u32,
            "",
            "example",
            "",
            Vec::<String>::new(),
            Hints::new(),
            -1i32,
        );
        let wire_call = proxy.call::<_, _, u32>("Notify", &request_body);
        let consumer = async {
            let Command::Notify {
                notification,
                replaces_id,
                reply,
            } = inbox.receiver.recv().await.unwrap()
            else {
                panic!("expected Notify")
            };
            assert_eq!(notification.service, ":1.61");
            assert_eq!(replaces_id, 0);
            assert_eq!(notification.summary, "example");
            reply.try_send(Ok(42)).unwrap();
        };
        let (id, _) = futures_lite::future::zip(wire_call, consumer).await;
        assert_eq!(id.unwrap(), 42);
        let wire_call = proxy.call::<_, _, ()>("CloseNotification", &(42u32,));
        let consumer = async {
            let Command::Close { sender, id, reply } = inbox.receiver.recv().await.unwrap() else {
                panic!("expected Close")
            };
            assert_eq!((sender.as_str(), id), (":1.61", 42));
            reply.try_send(Ok(())).unwrap();
        };
        let (result, _) = futures_lite::future::zip(wire_call, consumer).await;
        result.unwrap();
        let settings = zbus::Proxy::new(&client, ":1.60", SETTINGS_PATH, SETTINGS_SERVICE)
            .await
            .unwrap();
        let wire_call = settings.call::<_, _, ()>("setDoNotDisturb", &(true,));
        let consumer = async {
            let Command::SetDoNotDisturb { enabled, reply } = inbox.receiver.recv().await.unwrap()
            else {
                panic!("expected Settings")
            };
            assert!(enabled);
            reply.try_send(Ok(())).unwrap();
        };
        let (result, _) = futures_lite::future::zip(wire_call, consumer).await;
        result.unwrap();
        let wire_call = settings.call::<_, _, Vec<Hints>>("applications", &());
        let consumer = async {
            let Command::Applications { reply } = inbox.receiver.recv().await.unwrap() else {
                panic!("expected Applications")
            };
            reply
                .try_send(Ok(vec![ApplicationInfo {
                    key: "org.test.App".into(),
                    name: "Test".into(),
                    icon: "test-icon".into(),
                    mode: 2,
                }]))
                .unwrap();
        };
        let (result, _) = futures_lite::future::zip(wire_call, consumer).await;
        let apps = result.unwrap();
        assert_eq!(apps.len(), 1);
        assert_eq!(<&str>::try_from(&apps[0]["key"]).unwrap(), "org.test.App");
        assert_eq!(i32::try_from(&apps[0]["mode"]).unwrap(), 2);
        let props = zbus::Proxy::new(
            &client,
            ":1.60",
            SETTINGS_PATH,
            "org.freedesktop.DBus.Properties",
        )
        .await
        .unwrap();
        let wire_call = props.call::<_, _, OwnedValue>("Get", &(SETTINGS_SERVICE, "doNotDisturb"));
        let consumer = async {
            let Command::GetDoNotDisturb { reply } = inbox.receiver.recv().await.unwrap() else {
                panic!("expected GetDoNotDisturb")
            };
            reply.try_send(Ok(true)).unwrap();
        };
        let (result, _) = futures_lite::future::zip(wire_call, consumer).await;
        assert!(bool::try_from(result.unwrap()).unwrap());
        use futures_lite::StreamExt;
        // Method replies may still be in the generic message fan-out when
        // the consumer wakes. Subscribe to signals before emitting them.
        let signal_rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .build();
        let mut messages = zbus::MessageStream::for_match_rule(signal_rule, &client, Some(8))
            .await
            .unwrap();
        let bus = NotificationBus {
            connection: server,
            inbox,
        };
        bus.emit_event(&Event::Closed {
            id: 42,
            reason: super::super::model::CloseReason::Revoked,
        })
        .await
        .unwrap();
        let signal = messages.next().await.unwrap().unwrap();
        assert_eq!(
            signal.header().member().unwrap().as_str(),
            "NotificationClosed"
        );
        assert_eq!(signal.body().deserialize::<(u32, u32)>().unwrap(), (42, 3));
        bus.emit_event(&Event::ActionInvoked {
            id: 43,
            key: "default".into(),
        })
        .await
        .unwrap();
        let signal = messages.next().await.unwrap().unwrap();
        assert_eq!(signal.header().member().unwrap().as_str(), "ActionInvoked");
        assert_eq!(
            signal.body().deserialize::<(u32, String)>().unwrap(),
            (43, "default".into())
        );
        bus.emit_settings_changed(SettingsSignal::DoNotDisturb)
            .await
            .unwrap();
        let signal = messages.next().await.unwrap().unwrap();
        assert_eq!(
            signal.header().member().unwrap().as_str(),
            "doNotDisturbChanged"
        );
        signal.body().deserialize::<()>().unwrap();
    });
}

/// Only ever run against a fixture-owned bus address passed explicitly; never
/// inherits DBUS_SESSION_BUS_ADDRESS. Local sandbox may prohibit AF_UNIX.
#[test]
#[ignore = "requires explicitly supplied own private dbus-daemon address"]
fn isolated_bus_conflict_rolls_both_names_back() {
    let address = std::env::var("LAWN_TEST_PRIVATE_BUS_ADDRESS")
        .expect("explicit private bus fixture required");
    block_on(async {
        let owner = Builder::address(address.as_str())
            .unwrap()
            .build()
            .await
            .unwrap();
        owner
            .request_name_with_flags(SETTINGS_SERVICE, RequestNameFlags::AllowReplacement.into())
            .await
            .unwrap();
        let result = NotificationBus::connect_with_builder(
            Builder::address(address.as_str()).unwrap(),
            Capabilities::default(),
        )
        .await;
        assert!(matches!(result, Err(zbus::Error::NameTaken)));
        let observer = zbus::fdo::DBusProxy::new(&owner).await.unwrap();
        let settings_owner = observer
            .get_name_owner(SETTINGS_SERVICE.try_into().unwrap())
            .await
            .unwrap();
        assert_eq!(
            settings_owner.as_str(),
            owner.unique_name().unwrap().as_str()
        );
        // Acquiring the first name after rollback proves it was released and
        // the failed shell is neither primary owner nor queued.
        owner
            .request_name_with_flags(SERVICE, RequestNameFlags::DoNotQueue.into())
            .await
            .unwrap();
        owner.release_name(SERVICE).await.unwrap();
        owner.release_name(SETTINGS_SERVICE).await.unwrap();
        let shell = NotificationBus::connect_with_builder(
            Builder::address(address.as_str()).unwrap(),
            Capabilities::default(),
        )
        .await
        .unwrap();
        assert!(shell.is_connected());
        shell.activate().unwrap();
        shell.shutdown().await.unwrap();
        owner
            .request_name_with_flags(SERVICE, RequestNameFlags::DoNotQueue.into())
            .await
            .unwrap();
        owner
            .request_name_with_flags(SETTINGS_SERVICE, RequestNameFlags::DoNotQueue.into())
            .await
            .unwrap();
    });
}

#[cfg(feature = "dbus-tests")]
async fn isolated_bridge() -> (NotificationBus, WireServer, Connection) {
    use zbus::{Guid, connection::socket::Channel};
    let (wire, inbox) = bridge(Capabilities::default());
    let (a, b) = Channel::pair();
    let guid = Guid::generate();
    let server = Builder::authenticated_socket(a, guid.clone())
        .unwrap()
        .p2p()
        .unique_name(":1.60")
        .unwrap()
        .serve_at(PATH, wire.clone())
        .unwrap()
        .build()
        .await
        .unwrap();
    let peer = Builder::authenticated_socket(b, guid)
        .unwrap()
        .p2p()
        .unique_name(":1.61")
        .unwrap()
        .build()
        .await
        .unwrap();
    (
        NotificationBus {
            connection: server,
            inbox,
        },
        wire,
        peer,
    )
}

#[cfg(feature = "dbus-tests")]
#[test]
fn async_recv_wakes_and_cancelled_waiter_does_not_consume() {
    block_on(async {
        let (bus, wire, _peer) = isolated_bridge().await;
        assert!(bus.recv_command().await.is_none());
        bus.activate().unwrap();
        let mut pending = std::pin::pin!(bus.recv_command());
        assert!(
            futures_lite::future::poll_once(pending.as_mut())
                .await
                .is_none()
        );
        let (reply, _receive) = async_channel::bounded(1);
        wire.enqueue(Command::Close {
            sender: ":1.61".into(),
            id: 100,
            reply,
        })
        .unwrap();
        assert!(matches!(
            pending.await,
            Some(Command::Close { id: 100, .. })
        ));
        // A timeout wins after registering a pending receive and a message arrives,
        // but before the receiver is polled again. The message remains in FIFO.
        {
            let mut waiting = std::pin::pin!(bus.recv_command());
            assert!(
                futures_lite::future::poll_once(waiting.as_mut())
                    .await
                    .is_none()
            );
            let (reply, _receive) = async_channel::bounded(1);
            wire.enqueue(Command::Close {
                sender: ":1.61".into(),
                id: 101,
                reply,
            })
            .unwrap();
        }
        assert!(matches!(
            bus.recv_command().await,
            Some(Command::Close { id: 101, .. })
        ));
        assert!(bus.try_command().is_none());
    });
}

#[cfg(feature = "dbus-tests")]
#[test]
fn async_recv_rejects_deactivation_and_connection_close() {
    block_on(async {
        let (bus, wire, _peer) = isolated_bridge().await;
        bus.activate().unwrap();
        let mut pending = std::pin::pin!(bus.recv_command());
        assert!(
            futures_lite::future::poll_once(pending.as_mut())
                .await
                .is_none()
        );
        let (reply, receive) = async_channel::bounded(1);
        wire.enqueue(Command::Close {
            sender: ":1.61".into(),
            id: 100,
            reply,
        })
        .unwrap();
        bus.inbox.deactivate();
        assert!(pending.await.is_none());
        assert!(receive.recv().await.is_err());
        assert!(bus.recv_command().await.is_none());
        assert!(bus.try_command().is_none());

        let (bus, wire, _peer) = isolated_bridge().await;
        bus.activate().unwrap();
        let mut pending = std::pin::pin!(bus.recv_command());
        assert!(
            futures_lite::future::poll_once(pending.as_mut())
                .await
                .is_none()
        );
        bus.connection.clone().close().await.unwrap();
        assert!(pending.await.is_none());
        assert!(!bus.is_connected());
        assert!(bus.recv_command().await.is_none());
        assert!(
            wire.enqueue(Command::Close {
                sender: ":1.61".into(),
                id: 101,
                reply: async_channel::bounded(1).0
            })
            .is_err()
        );
    });
}

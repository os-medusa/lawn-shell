// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use futures_lite::future::block_on;

#[test]
fn interface_identity_matches_the_current_service_contract() {
    use zbus::object_server::Interface;
    assert_eq!(WireServer::name().as_str(), SERVICE);
    assert_eq!(WireSettings::name().as_str(), SETTINGS_SERVICE);
}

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
    let (n, replaces, inline_image) = r.parse(":1.4".into()).unwrap();
    assert!(inline_image.is_none());
    assert_eq!(n.service, ":1.4");
    assert_eq!(n.desktop_entry, "org.example.Trusted");
    assert_eq!(replaces, 0);
    let mut malformed = request("summary");
    malformed.hints.insert(
        "urgency".into(),
        OwnedValue::from(zbus::zvariant::Str::from("not-an-int")),
    );
    malformed.app_icon = "../private-file".into();
    let (n, _, inline_image) = malformed.parse(":1.4".into()).unwrap();
    assert!(inline_image.is_none());
    assert_eq!(n.urgency, 1);
    assert!(n.app_icon.is_empty());
    assert!(request("summary").parse(String::new()).is_err());
}

#[test]
fn malformed_actions_do_not_become_invokable_from_labels() {
    let mut r = request("summary");
    r.actions.extend(["x".into(), "X".into(), "orphan".into()]);
    let (n, _, inline_image) = r.parse(":1.4".into()).unwrap();
    assert!(inline_image.is_none());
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
                inline_image,
                replaces_id,
                reply,
            } = inbox.receiver.recv().await.unwrap()
            else {
                panic!("expected Notify")
            };
            assert_eq!(notification.service, ":1.61");
            assert!(inline_image.is_none());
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
        let bus = NotificationBus::from_connection(server, inbox);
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
    (NotificationBus::from_connection(server, inbox), wire, peer)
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
        bus.test_connection().close().await.unwrap();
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

fn owned_inline_rgb() -> OwnedValue {
    OwnedValue::try_from(zbus::zvariant::Value::from((
        1i32,
        1i32,
        3i32,
        false,
        8i32,
        3i32,
        vec![11u8, 22, 33],
    )))
    .unwrap()
}

#[test]
fn parse_inline_data_is_bounded_and_never_assigns_paths() {
    let mut r = request("inline fixture");
    r.app_icon = "file:///fixture/not-read".into();
    r.hints = Hints::from([
        ("image-data".into(), owned_inline_rgb()),
        ("image_data".into(), OwnedValue::from(false)),
        (
            "image-path".into(),
            OwnedValue::from(Str::from("/fixture/not-read")),
        ),
    ]);
    let (n, replaces, image) = r.parse(":1.4".into()).unwrap();
    assert_eq!(replaces, 0);
    assert_eq!(n.summary, "inline fixture");
    assert!(n.image.is_empty());
    assert!(n.app_icon.is_empty());
    assert_eq!(image.unwrap().to_bitmap().pixel(0, 0), 0xff0b1621);
    let mut r = request("invalid fixture");
    r.hints = Hints::from([
        ("image-data".into(), OwnedValue::from(false)),
        ("icon_data".into(), owned_inline_rgb()),
        (
            "image_path".into(),
            OwnedValue::from(Str::from("/fixture/not-read")),
        ),
    ]);
    let (n, _, image) = r.parse(":1.4".into()).unwrap();
    assert!(n.image.is_empty());
    assert!(image.is_none());
    // Removing recognized aliases must not bypass the original hint limit.
    let mut excessive = request("too many hints");
    for i in 0..MAX_HINTS {
        excessive
            .hints
            .insert(format!("fixture-{i}"), OwnedValue::from(false));
    }
    excessive
        .hints
        .insert("image-data".into(), owned_inline_rgb());
    assert!(matches!(
        excessive.parse(":1.4".into()),
        Err(zbus::fdo::Error::LimitsExceeded(_))
    ));
}

#[cfg(feature = "dbus-tests")]
#[test]
fn isolated_channel_moves_only_valid_inline_image_to_command() {
    block_on(async {
        let (bus, _wire, client) = isolated_bridge().await;
        let proxy = zbus::Proxy::new(&client, ":1.60", PATH, SERVICE)
            .await
            .unwrap();
        let make_body = |valid: bool| {
            let (official, alias) = if valid {
                (owned_inline_rgb(), OwnedValue::from(false))
            } else {
                (OwnedValue::from(false), owned_inline_rgb())
            };
            (
                "fixture",
                0u32,
                "file:///fixture/not-read",
                "summary",
                "body",
                Vec::<String>::new(),
                Hints::from([
                    ("image-data".into(), official),
                    ("image_data".into(), alias),
                    (
                        "image-path".into(),
                        OwnedValue::from(Str::from("/fixture/not-read")),
                    ),
                ]),
                -1i32,
            )
        };
        let preactive = make_body(true);
        assert!(proxy.call::<_, _, u32>("Notify", &preactive).await.is_err());
        assert!(bus.try_command().is_none());
        bus.activate().unwrap();
        for (id, valid) in [(41u32, true), (42u32, false)] {
            let body = make_body(valid);
            let call = proxy.call::<_, _, u32>("Notify", &body);
            let consume = async {
                let Some(Command::Notify {
                    notification,
                    inline_image,
                    replaces_id,
                    reply,
                }) = bus.recv_command().await
                else {
                    panic!("expected Notify")
                };
                assert_eq!(notification.service, ":1.61");
                assert_eq!(notification.summary, "summary");
                assert_eq!(replaces_id, 0);
                assert!(notification.image.is_empty());
                assert!(notification.app_icon.is_empty());
                if valid {
                    let image = inline_image.unwrap().to_bitmap();
                    assert_eq!((image.width(), image.height()), (1, 1));
                    assert_eq!(image.pixel(0, 0), 0xff0b1621);
                } else {
                    assert!(inline_image.is_none());
                }
                reply.try_send(Ok(id)).unwrap();
            };
            let (returned, _) = futures_lite::future::zip(call, consume).await;
            assert_eq!(returned.unwrap(), id);
        }
        assert!(bus.try_command().is_none());
    });
}

fn progress_wire_values() -> Vec<(OwnedValue, i32)> {
    vec![
        (OwnedValue::from(42.75f64), 42),
        (OwnedValue::from(-3.75f64), -3),
        (OwnedValue::from(0.0f64), 0),
        (OwnedValue::from(f64::from(i32::MAX) + 0.75), i32::MAX),
        (OwnedValue::from(f64::from(i32::MIN) - 0.75), i32::MIN),
        (OwnedValue::from(f64::from(i32::MAX) + 1.0), -1),
        (OwnedValue::from(f64::from(i32::MIN) - 1.0), -1),
        (OwnedValue::from(f64::NAN), -1),
        (OwnedValue::from(f64::INFINITY), -1),
        (OwnedValue::from(f64::NEG_INFINITY), -1),
        (OwnedValue::from(17u8), 17),
        (OwnedValue::from(-2i16), -2),
        (OwnedValue::from(99u16), 99),
        (OwnedValue::from(-17i32), -17),
        (OwnedValue::from(101u32), 101),
        (OwnedValue::from(u32::MAX), -1),
        (OwnedValue::from(42i64), 42),
        (OwnedValue::from(i64::MIN), -1),
        (OwnedValue::from(42u64), 42),
        (OwnedValue::from(u64::MAX), -1),
        (OwnedValue::from(true), 1),
        (OwnedValue::from(false), 0),
        (OwnedValue::from(Str::from("42")), 42),
        (OwnedValue::from(Str::from("not-a-number")), -1),
        (OwnedValue::from(Str::from("2147483648")), -1),
    ]
}
fn urgency_wire_values() -> Vec<(OwnedValue, i32)> {
    vec![
        (OwnedValue::from(0u8), 0),
        (OwnedValue::from(2u8), 2),
        // A double is tolerated for progress only; it must not become a
        // malformed critical urgency and bypass DND.
        (OwnedValue::from(2.0f64), 1),
        (OwnedValue::from(2.75f64), 1),
        (OwnedValue::from(0.0f64), 1),
        (OwnedValue::from(3.0f64), 1),
        (OwnedValue::from(-1.0f64), 1),
        (OwnedValue::from(f64::NAN), 1),
        (OwnedValue::from(f64::INFINITY), 1),
        (OwnedValue::from(true), 1),
        (OwnedValue::from(false), 0),
        (OwnedValue::from(Str::from("2")), 2),
        (OwnedValue::from(u64::MAX), 1),
    ]
}

#[test]
fn numeric_hint_conversion_preserves_valid_truncation_and_normalizes_urgency() {
    for (value, expected) in progress_wire_values() {
        let mut r = request("progress");
        r.hints.insert("value".into(), value);
        let (note, _, _) = r.parse(":1.4".into()).unwrap();
        assert_eq!(note.value, expected);
        assert_eq!(note.urgency, 1);
    }
    for (value, expected) in urgency_wire_values() {
        let mut r = request("urgency");
        r.hints.insert("urgency".into(), value);
        let (note, _, _) = r.parse(":1.4".into()).unwrap();
        assert_eq!(note.urgency, expected);
        assert_eq!(note.value, -1);
    }
}

#[cfg(feature = "dbus-tests")]
#[test]
fn isolated_channel_numeric_hints_preserve_wire_types_and_fallbacks() {
    block_on(async {
        let (bus, _wire, client) = isolated_bridge().await;
        bus.activate().unwrap();
        let proxy = zbus::Proxy::new(&client, ":1.60", PATH, SERVICE)
            .await
            .unwrap();
        // Send actual a{sv} dictionary values (including IEEE doubles) over
        // the isolated wire, not just hand-written Rust conversions.
        let cases = progress_wire_values()
            .into_iter()
            .map(|(v, n)| ("value", v, n, 1))
            .chain(
                urgency_wire_values()
                    .into_iter()
                    .map(|(v, n)| ("urgency", v, -1, n)),
            );
        for (index, (key, value, progress, urgency)) in cases.enumerate() {
            let id = u32::try_from(index + 1).unwrap();
            let body = (
                "fixture",
                0u32,
                "",
                "numeric hint",
                "",
                Vec::<String>::new(),
                Hints::from([(key.into(), value)]),
                -1i32,
            );
            let call = proxy.call::<_, _, u32>("Notify", &body);
            let consume = async {
                let Some(Command::Notify {
                    notification,
                    inline_image,
                    replaces_id,
                    reply,
                }) = bus.recv_command().await
                else {
                    panic!("expected Notify")
                };
                assert_eq!(notification.value, progress, "numeric hint case {index}");
                assert_eq!(notification.urgency, urgency, "numeric hint case {index}");
                assert!(inline_image.is_none());
                assert_eq!(replaces_id, 0);
                reply.try_send(Ok(id)).unwrap();
            };
            let (result, _) = futures_lite::future::zip(call, consume).await;
            assert_eq!(result.unwrap(), id);
        }
    });
}

fn theme_icon_hint_cases() -> Vec<(&'static str, Hints, &'static str)> {
    let hints = |official: &str, legacy: &str| {
        Hints::from([
            ("image-path".into(), OwnedValue::from(Str::from(official))),
            ("image_path".into(), OwnedValue::from(Str::from(legacy))),
        ])
    };
    vec![
        (
            "",
            hints("dialog-information", "dialog-warning"),
            "dialog-information",
        ),
        ("", hints("", "dialog-warning"), "dialog-warning"),
        (
            "",
            Hints::from([(
                "image_path".into(),
                OwnedValue::from(Str::from("dialog-warning")),
            )]),
            "dialog-warning",
        ),
        (
            "dialog-error",
            hints("dialog-information", ""),
            "dialog-error",
        ),
        ("file:///private/icon", hints("dialog-information", ""), ""),
        ("", hints("/private/icon", "dialog-warning"), ""),
        ("", hints("../private-icon", "dialog-warning"), ""),
        ("", hints("file:///private/icon", "dialog-warning"), ""),
        (
            "",
            hints("https://example.invalid/icon", "dialog-warning"),
            "",
        ),
        ("", hints("private.svg", "dialog-warning"), ""),
        ("", hints("..", "dialog-warning"), ""),
        (
            "",
            Hints::from([
                ("image-path".into(), OwnedValue::from(false)),
                (
                    "image_path".into(),
                    OwnedValue::from(Str::from("dialog-warning")),
                ),
            ]),
            "",
        ),
    ]
}

#[test]
fn plain_theme_icon_hint_is_source_compatible_without_path_authority() {
    for (explicit, hints, expected) in theme_icon_hint_cases() {
        let mut r = request("summary");
        r.app_icon = explicit.into();
        r.hints = hints;
        let (n, _, inline) = r.parse(":1.4".into()).unwrap();
        assert_eq!(n.app_icon, expected);
        assert!(n.image.is_empty());
        assert!(inline.is_none());
    }

    // The shared validator rejects overlong names before copying them.
    let mut r = request("summary");
    r.hints.insert(
        "image-path".into(),
        OwnedValue::from(Str::from(
            "a".repeat(super::super::model::MAX_ICON_NAME_BYTES + 1),
        )),
    );
    r.hints.insert(
        "image_path".into(),
        OwnedValue::from(Str::from("dialog-warning")),
    );
    let (n, _, _) = r.parse(":1.4".into()).unwrap();
    assert!(n.app_icon.is_empty());

    // Any inline alias present (including malformed or oversized) takes
    // precedence. A malformed first alias also cannot select a later tuple.
    let oversized = OwnedValue::try_from(zbus::zvariant::Value::from((
        1i32,
        1i32,
        3i32,
        false,
        8i32,
        3i32,
        vec![0u8; super::super::image_wire::MAX_INLINE_IMAGE_BYTES + 1],
    )))
    .unwrap();
    for (key, value, expect_image) in [
        ("image-data", owned_inline_rgb(), true),
        ("image_data", owned_inline_rgb(), true),
        ("icon_data", owned_inline_rgb(), true),
        ("image-data", OwnedValue::from(false), false),
        ("image-data", oversized, false),
    ] {
        let mut r = request("summary");
        r.hints.insert(key.into(), value);
        r.hints.insert(
            "image-path".into(),
            OwnedValue::from(Str::from("dialog-information")),
        );
        if key == "image-data" {
            r.hints.insert("icon_data".into(), owned_inline_rgb());
        }
        let (n, _, inline) = r.parse(":1.4".into()).unwrap();
        assert!(n.app_icon.is_empty());
        assert!(n.image.is_empty());
        assert_eq!(inline.is_some(), expect_image);
    }
}

#[test]
fn fallback_theme_name_counts_toward_original_text_budget() {
    let name = "dialog-information";
    let mut r = request("");
    let remaining = MAX_TEXT_BYTES
        - r.app_name.len()
        - r.body.len()
        - r.actions.iter().map(String::len).sum::<usize>();
    r.hints
        .insert("image-path".into(), OwnedValue::from(Str::from(name)));
    r.summary = "x".repeat(remaining - name.len());
    let (n, _, _) = r.parse(":1.4".into()).unwrap();
    assert_eq!(n.app_icon, name);

    let mut r = request(&"x".repeat(remaining - name.len() + 1));
    r.hints
        .insert("image-path".into(), OwnedValue::from(Str::from(name)));
    assert!(matches!(
        r.parse(":1.4".into()),
        Err(Error::LimitsExceeded(_))
    ));
}

#[cfg(feature = "dbus-tests")]
#[test]
fn isolated_channel_notify_retains_only_plain_theme_icon_hint() {
    block_on(async {
        let (bus, _wire, client) = isolated_bridge().await;
        bus.activate().unwrap();
        let proxy = zbus::Proxy::new(&client, ":1.60", PATH, SERVICE)
            .await
            .unwrap();
        for (index, (explicit, hints, expected)) in theme_icon_hint_cases().into_iter().enumerate()
        {
            let id = u32::try_from(index + 1).unwrap();
            let body = (
                "fixture",
                0u32,
                explicit,
                "icon hint",
                "",
                Vec::<String>::new(),
                hints,
                -1i32,
            );
            let call = proxy.call::<_, _, u32>("Notify", &body);
            let consume = async {
                let Some(Command::Notify {
                    notification,
                    inline_image,
                    replaces_id,
                    reply,
                }) = bus.recv_command().await
                else {
                    panic!("expected Notify")
                };
                assert_eq!(notification.service, ":1.61");
                assert_eq!(notification.app_icon, expected);
                assert!(notification.image.is_empty());
                assert!(inline_image.is_none());
                assert_eq!(replaces_id, 0);
                reply.try_send(Ok(id)).unwrap();
            };
            let (result, _) = futures_lite::future::zip(call, consume).await;
            assert_eq!(result.unwrap(), id);
        }
        assert!(bus.try_command().is_none());
    });
}

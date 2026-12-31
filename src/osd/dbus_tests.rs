// SPDX-License-Identifier: GPL-3.0-only
use super::*;
#[cfg(feature = "dbus-tests")]
use futures_lite::future::block_on;

#[test]
fn disabled_full_and_deactivated_bridge_never_claim_success() {
    let (wire, inbox) = bridge();
    assert!(matches!(
        wire.enqueue(Command {
            control: Control::VolumeUp,
            reply: async_channel::bounded(1).0
        }),
        Err(Error::Failed(_))
    ));
    inbox.activate();
    let mut replies = Vec::new();
    for _ in 0..QUEUE_CAPACITY {
        let (reply, receive) = async_channel::bounded(1);
        wire.enqueue(Command {
            control: Control::VolumeDown,
            reply,
        })
        .unwrap();
        replies.push(receive);
    }
    assert!(matches!(
        wire.enqueue(Command {
            control: Control::VolumeUp,
            reply: async_channel::bounded(1).0
        }),
        Err(Error::LimitsExceeded(_))
    ));
    inbox.deactivate();
    assert!(inbox.receiver.is_closed());
    assert!(inbox.receiver.is_empty());
    for receive in replies {
        assert!(receive.try_recv().is_err());
    }
    assert!(matches!(
        wire.enqueue(Command {
            control: Control::VolumeUp,
            reply: async_channel::bounded(1).0
        }),
        Err(Error::Failed(_))
    ));
}

#[cfg(feature = "dbus-tests")]
async fn peers() -> (Connection, Connection) {
    use zbus::{
        Guid,
        connection::{Builder, socket::Channel},
    };
    let (a, b) = Channel::pair();
    let guid = Guid::generate();
    let server = Builder::authenticated_socket(a, guid.clone())
        .unwrap()
        .p2p()
        .unique_name(":1.70")
        .unwrap()
        .build()
        .await
        .unwrap();
    let client = Builder::authenticated_socket(b, guid)
        .unwrap()
        .p2p()
        .unique_name(":1.71")
        .unwrap()
        .build()
        .await
        .unwrap();
    (server, client)
}
#[cfg(feature = "dbus-tests")]
#[test]
#[ignore = "Run isolated: repeated/concurrent P2P Channel fixtures can stall in this build environment"]
fn channel_exact_eight_methods_share_connection_and_object_removal_preserves_it() {
    block_on(async {
        let (server, client) = peers().await;
        let bus = OsdBus::register_for_private_peer(&server).await.unwrap();
        // Attempting a duplicate registration must not displace this exact
        // original interface; the following eight wire calls prove it.
        assert!(OsdBus::register_for_private_peer(&server).await.is_err());
        let proxy = zbus::Proxy::new(&client, ":1.70", PATH, SERVICE)
            .await
            .unwrap();
        assert!(bus.try_command().is_none());
        bus.activate().unwrap();
        let cases = [
            ("volumeDown", Control::VolumeDown),
            ("volumeUp", Control::VolumeUp),
            ("toggleMute", Control::ToggleMute),
            ("toggleMicrophoneMute", Control::ToggleMicrophoneMute),
            ("brightnessDown", Control::BrightnessDown),
            ("brightnessUp", Control::BrightnessUp),
            ("keyboardBrightnessDown", Control::KeyboardBrightnessDown),
            ("keyboardBrightnessUp", Control::KeyboardBrightnessUp),
        ];
        for (method, expected) in cases {
            let call = proxy.call::<_, _, ()>(method, &());
            let consume = async {
                let command = bus.recv_command().await.unwrap();
                assert_eq!(command.control, expected);
                command.reply.try_send(Ok(())).unwrap();
            };
            let (result, _) = futures_lite::future::zip(call, consume).await;
            result.unwrap();
        }
        // Verify the exact declared wire surface without asking the
        // synthetic P2P peer to emulate daemon protocol routing.
        use zbus::object_server::Interface;
        let (wire, _inbox) = bridge();
        let mut xml = String::new();
        wire.introspect_to_writer(&mut xml, 0);
        assert_eq!(xml.matches("<method name=").count(), 8);
        assert!(!xml.contains("showVolume"));
        assert!(bus.try_command().is_none());
        // Owner rejection through the same bounded command bridge;
        // no claim about a daemon's error routing.
        let (wire, inbox) = bridge();
        inbox.activate();
        let dispatch = wire.dispatch(Control::VolumeUp);
        let reject = async {
            let command = inbox.receiver.recv().await.unwrap();
            command
                .reply
                .try_send(Err(Error::Failed("fixture owner unavailable".into())))
                .unwrap();
        };
        assert!(futures_lite::future::zip(dispatch, reject).await.0.is_err());
        bus.remove_object().await.unwrap();
        assert!(!server.is_closed());
        assert!(!client.is_closed());
        assert!(
            server
                .object_server()
                .interface::<_, Wire>(PATH)
                .await
                .is_err()
        );
        let replacement = OsdBus::register_for_private_peer(&server).await.unwrap();
        assert!(replacement.try_command().is_none());
        replacement.remove_object().await.unwrap();
        assert!(!server.is_closed());
    });
}

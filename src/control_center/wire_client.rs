// SPDX-License-Identifier: GPL-3.0-only
//! Existing Cutefish Appearance/Privacy calls only. Exact source:
//! lawn-compositor 3b2dad0c session_services.rs (setDarkMode via send,
//! setCameraEnabled/setMicrophoneEnabled via call_async::<_, ()>), pinned
//! Lawn Toolkit base/dbus.rs:328–395 (NoReplyExpected send, ordinary call,
//! 25s default call deadline). No connection constructor, owner/name claim,
//! privilege helper, guessed service method or automatic retry.
use super::{
    adapters::{APPEARANCE_SERVICE, BoolCall, Bus, PRIVACY_SERVICE},
    interaction::{ControlCenter, ReviewedBool},
    observations::{Domain, ObservationBook, OwnerPin},
};
use std::future::Future;
use zbus::{Connection, names::OwnedUniqueName};
#[cfg(test)]
use zbus::{Message, message::Flags};

/// Source default timeout for ordinary Toolkit privacy method calls. The
/// shared host supplies a deadline future using its existing event loop.
pub const PRIVACY_DEADLINE_MS: u64 = 25_000;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submission {
    /// Appearance source sends NoReplyExpected. Delivery is not a success
    /// acknowledgment or confirmed dark mode observation.
    SentNoReply,
    /// Privacy method returned unit; actual enabled state still comes from
    /// a current authenticated signal or authoritative readback.
    MethodReturned,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitError {
    Stale,
    BindingMismatch,
    Closed,
    UnconfirmedTransport,
    DeadlineElapsed,
}
impl std::fmt::Display for SubmitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Stale => "Control Center review or observation is stale",
            Self::BindingMismatch => "Control Center owner binding mismatch",
            Self::Closed => "Shared D-Bus connection is closed",
            Self::UnconfirmedTransport => "D-Bus submission is unconfirmed",
            Self::DeadlineElapsed => "D-Bus submission deadline elapsed; outcome unconfirmed",
        })
    }
}
impl std::error::Error for SubmitError {}
/// A binding from the foreground shared host's existing authenticated owner
/// watcher and exact connection. Construction checks local model/domain/name
/// shape, not D-Bus identity authentication itself. The host must establish
/// that verified unique name is the actual owner of this well-known service
/// on this *same* session/system connection; a local pin alone is not proof.
pub struct OwnerBinding<'a> {
    pub(super) connection: &'a Connection,
    pub(super) owner: OwnerPin,
    pub(super) destination: OwnedUniqueName,
    pub(super) bus: Bus,
    pub(super) service: &'static str,
}
impl<'a> OwnerBinding<'a> {
    pub fn from_verified_owner(
        connection: &'a Connection,
        book: &ObservationBook,
        owner: OwnerPin,
        bus: Bus,
        service: &str,
        destination: &str,
    ) -> Result<Self, SubmitError> {
        if !book.owner_is_current(owner) {
            return Err(SubmitError::Stale);
        }
        let (expected_bus, expected_service) = match owner.domain() {
            Domain::Appearance => (Bus::Session, APPEARANCE_SERVICE),
            Domain::Privacy => (Bus::System, PRIVACY_SERVICE),
            Domain::Brightness => (Bus::Session, super::brightness_wire::SERVICE),
            _ => return Err(SubmitError::BindingMismatch),
        };
        if bus != expected_bus || service != expected_service {
            return Err(SubmitError::BindingMismatch);
        }
        if connection.is_closed() {
            return Err(SubmitError::Closed);
        }
        if destination.len() > 255 || !destination.starts_with(':') {
            return Err(SubmitError::BindingMismatch);
        }
        let destination = OwnedUniqueName::try_from(destination.to_owned())
            .map_err(|_| SubmitError::BindingMismatch)?;
        Ok(Self {
            connection,
            owner,
            destination,
            bus,
            service: expected_service,
        })
    }
    /// Consume one local review exactly once. The host calls at final
    /// current native frame/owner/session admission, not via a delayed raw
    /// action queue. References must point to the live reducer/controller,
    /// not earlier snapshots. In-flight IO can be ambiguous on disconnect,
    /// deadline or cancellation; never retry or claim confirmed readback.
    pub async fn submit(
        &self,
        controller: &ControlCenter,
        book: &ObservationBook,
        review: ReviewedBool,
        deadline: impl Future<Output = ()>,
    ) -> Result<Submission, SubmitError> {
        let Some(call) = review.consume(controller, book, self.owner) else {
            return Err(SubmitError::Stale);
        };
        if call.bus != self.bus || call.service != self.service {
            return Err(SubmitError::BindingMismatch);
        }
        if self.connection.is_closed() {
            return Err(SubmitError::Closed);
        }
        // Poll the deadline first so an already expired review performs
        // no IO. If it expires in flight, the result is unconfirmed.
        futures_lite::future::or(
            async {
                deadline.await;
                Err(SubmitError::DeadlineElapsed)
            },
            self.send(call),
        )
        .await
    }
    async fn send(&self, call: BoolCall) -> Result<Submission, SubmitError> {
        // The destination is the exact authenticated owner's unique bus name,
        // never a mutable well-known name that could now target replacement.
        match call.bus {
            Bus::Session => {
                // Use zbus's real no-reply path, just as the original
                // Toolkit Proxy::send. It attaches the local connection
                // sender and serializes allocation with other shared calls.
                let proxy: zbus::Proxy<'_> = zbus::proxy::Builder::new(self.connection)
                    .destination(self.destination.as_str())
                    .map_err(|_| SubmitError::BindingMismatch)?
                    .path(call.path)
                    .map_err(|_| SubmitError::BindingMismatch)?
                    .interface(call.interface)
                    .map_err(|_| SubmitError::BindingMismatch)?
                    .cache_properties(zbus::proxy::CacheProperties::No)
                    .build()
                    .await
                    .map_err(|_| SubmitError::UnconfirmedTransport)?;
                proxy
                    .call_noreply(call.method, &(call.enabled,))
                    .await
                    .map_err(|_| SubmitError::UnconfirmedTransport)?;
                Ok(Submission::SentNoReply)
            }
            Bus::System => {
                let reply = self
                    .connection
                    .call_method(
                        Some(self.destination.as_str()),
                        call.path,
                        Some(call.interface),
                        call.method,
                        &(call.enabled,),
                    )
                    .await
                    .map_err(|_| SubmitError::UnconfirmedTransport)?;
                reply
                    .body()
                    .deserialize::<()>()
                    .map_err(|_| SubmitError::UnconfirmedTransport)?;
                Ok(Submission::MethodReturned)
            }
        }
    }
}
#[cfg(test)]
fn wire_message(call: BoolCall, destination: &OwnedUniqueName) -> Result<Message, SubmitError> {
    let builder = Message::method_call(call.path, call.method)
        .and_then(|b| b.interface(call.interface))
        .and_then(|b| b.destination(destination.as_str()))
        .map_err(|_| SubmitError::BindingMismatch)?;
    let builder = if call.bus == Bus::Session {
        builder
            .with_flags(Flags::NoReplyExpected)
            .map_err(|_| SubmitError::BindingMismatch)?
    } else {
        builder
    };
    builder
        .build(&(call.enabled,))
        .map_err(|_| SubmitError::UnconfirmedTransport)
}

#[cfg(test)]
mod tests {
    use super::super::{
        adapters::{PrivacyDevice, ServiceRequest},
        interaction::FramePin,
        observations::{SessionPin, Update},
        projection::{ModulesStyle, Tile},
    };
    use super::*;
    fn trusted_book() -> (ObservationBook, SessionPin, OwnerPin, OwnerPin) {
        let mut book = ObservationBook::default();
        let session = book.begin_session().unwrap();
        let appearance = book
            .bind_owner(session, Domain::Appearance)
            .unwrap()
            .unwrap();
        let privacy = book.bind_owner(session, Domain::Privacy).unwrap().unwrap();
        book.signal(appearance, Update::Appearance(false)).unwrap();
        book.signal(
            privacy,
            Update::PrivacyChanged {
                device: PrivacyDevice::Camera,
                enabled: true,
            },
        )
        .unwrap();
        book.signal(
            privacy,
            Update::PrivacyChanged {
                device: PrivacyDevice::Microphone,
                enabled: true,
            },
        )
        .unwrap();
        (book, session, appearance, privacy)
    }
    fn shown(book: &ObservationBook) -> ControlCenter {
        let mut c = ControlCenter::default();
        c.sync_observations(book, 0).unwrap();
        c.open_main(ModulesStyle::Grouped).unwrap();
        c
    }
    fn frame(c: &ControlCenter) -> FramePin {
        c.frame().unwrap().unwrap().pin
    }
    fn review(c: &mut ControlCenter, b: &ObservationBook, o: OwnerPin, t: Tile) -> ReviewedBool {
        c.review_bool(b, o, frame(c), t, 0).unwrap().unwrap()
    }
    #[test]
    fn exact_source_message_headers_body_and_appearance_no_reply_flag() {
        let unique = OwnedUniqueName::try_from(":1.70").unwrap();
        for (req, method, path, interface, noreply, enabled) in [
            (
                ServiceRequest::SetDarkMode(true),
                "setDarkMode",
                "/org/cutefish/Services/Appearance",
                "org.cutefish.Services.Appearance",
                true,
                true,
            ),
            (
                ServiceRequest::SetPrivacy {
                    device: PrivacyDevice::Camera,
                    enabled: false,
                },
                "setCameraEnabled",
                "/org/cutefish/Privacy",
                "org.cutefish.Privacy",
                false,
                false,
            ),
            (
                ServiceRequest::SetPrivacy {
                    device: PrivacyDevice::Microphone,
                    enabled: true,
                },
                "setMicrophoneEnabled",
                "/org/cutefish/Privacy",
                "org.cutefish.Privacy",
                false,
                true,
            ),
        ] {
            let message = wire_message(req.bool_call().unwrap(), &unique).unwrap();
            let header = message.header();
            assert_eq!(header.destination().unwrap().as_str(), ":1.70");
            assert_eq!(header.path().unwrap().as_str(), path);
            assert_eq!(header.interface().unwrap().as_str(), interface);
            assert_eq!(header.member().unwrap().as_str(), method);
            assert_eq!(
                header.primary().flags().contains(Flags::NoReplyExpected),
                noreply
            );
            assert!(
                !header
                    .primary()
                    .flags()
                    .contains(Flags::AllowInteractiveAuth)
            );
            assert_eq!(message.body().signature().to_string_no_parens(), "b");
            assert_eq!(message.body().deserialize::<(bool,)>().unwrap(), (enabled,));
        }
        assert!(OwnedUniqueName::try_from("org.cutefish.Services").is_err());
    }
    #[test]
    fn wire_review_current_owner_frame_revision_and_session_fences() {
        let (mut b, s, appearance, privacy) = trusted_book();
        let mut c = shown(&b);
        let old = frame(&c);
        assert!(
            c.review_bool(&b, privacy, old, Tile::DarkMode, 0)
                .unwrap()
                .is_none()
        );
        assert!(
            c.review_bool(&b, appearance, old, Tile::DoNotDisturb, 0)
                .unwrap()
                .is_none()
        );
        let token = c
            .review_bool(&b, appearance, old, Tile::DarkMode, 0)
            .unwrap()
            .unwrap();
        assert!(
            c.review_bool(&b, appearance, old, Tile::DarkMode, 0)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            token.consume(&c, &b, appearance),
            ServiceRequest::SetDarkMode(true).bool_call()
        );
        let stale = review(&mut c, &b, appearance, Tile::DarkMode);
        // Even unchanged authenticated signal retires the read revision.
        b.signal(appearance, Update::Appearance(false)).unwrap();
        assert!(stale.consume(&c, &b, appearance).is_none());
        c.sync_observations(&b, 1).unwrap();
        let pending = review(&mut c, &b, privacy, Tile::Camera);
        assert!(b.revoke_session(s));
        let next = b.begin_session().unwrap();
        let p = b.bind_owner(next, Domain::Privacy).unwrap().unwrap();
        b.signal(
            p,
            Update::PrivacyChanged {
                device: PrivacyDevice::Camera,
                enabled: true,
            },
        )
        .unwrap();
        assert!(pending.consume(&c, &b, privacy).is_none());
        assert!(
            c.review_bool(&b, p, frame(&c), Tile::Camera, 0)
                .unwrap()
                .is_none()
        );
        c.sync_observations(&b, 2).unwrap();
        assert!(c.frame().unwrap().is_none());
    }
    #[test]
    fn unchanged_new_owner_or_signal_cannot_rebind_earlier_painted_frame() {
        let (mut b, session, a, _) = trusted_book();
        let mut c = shown(&b);
        let old = frame(&c);
        b.signal(a, Update::Appearance(false)).unwrap();
        assert!(
            c.review_bool(&b, a, old, Tile::DarkMode, 0)
                .unwrap()
                .is_none()
        );
        c.sync_observations(&b, 1).unwrap();
        let old = frame(&c);
        let next = b.bind_owner(session, Domain::Appearance).unwrap().unwrap();
        b.signal(next, Update::Appearance(false)).unwrap();
        assert!(
            c.review_bool(&b, next, old, Tile::DarkMode, 1)
                .unwrap()
                .is_none()
        );
        c.sync_observations(&b, 2).unwrap();
        let token = review(&mut c, &b, next, Tile::DarkMode);
        assert!(b.begin_read(next).unwrap().is_some());
        assert!(token.consume(&c, &b, next).is_none());
    }
    #[test]
    fn pending_read_cannot_mint_review_from_previous_value_or_rebind_identical_reply() {
        let (mut b, _, a, _) = trusted_book();
        let mut c = shown(&b);
        let ticket = b.begin_read(a).unwrap().unwrap();
        c.sync_observations(&b, 1).unwrap();
        let during = frame(&c);
        assert!(
            c.review_bool(&b, a, during, Tile::DarkMode, 1)
                .unwrap()
                .is_none()
        );
        assert!(b.finish_read(ticket, Update::Appearance(false)).unwrap());
        // The settled reply is identical, but the earlier pending frame
        // had no current observed revision and cannot be retroactively bound.
        assert!(
            c.review_bool(&b, a, during, Tile::DarkMode, 2)
                .unwrap()
                .is_none()
        );
        c.sync_observations(&b, 2).unwrap();
        let fresh = review(&mut c, &b, a, Tile::DarkMode);
        assert_eq!(
            fresh.consume(&c, &b, a),
            ServiceRequest::SetDarkMode(true).bool_call()
        );
    }
    #[test]
    fn recreated_controller_and_unscoped_observation_cannot_reuse_wire_review() {
        let (b, _, a, _) = trusted_book();
        let mut original = shown(&b);
        let old = frame(&original);
        let token = review(&mut original, &b, a, Tile::DarkMode);
        let mut replacement = shown(&b);
        // Identical content and same local revision count in new controller
        // instance cannot reuse an earlier painted control.
        assert!(
            replacement
                .dispatch(
                    old,
                    super::super::interaction::Intent::Tile(Tile::DarkMode),
                    0
                )
                .unwrap()
                .is_none()
        );
        assert!(token.consume(&replacement, &b, a).is_none());
        replacement
            .observe(b.snapshot().unwrap().clone(), 0)
            .unwrap();
        replacement.open_main(ModulesStyle::Grouped).unwrap();
        assert!(
            replacement
                .review_bool(&b, a, frame(&replacement), Tile::DarkMode, 0)
                .unwrap()
                .is_none()
        );
    }

    #[cfg(feature = "dbus-tests")]
    mod channel {
        use super::*;
        use zbus::{
            Guid,
            connection::{Builder, socket::Channel},
            message::Header,
        };
        #[derive(Debug, PartialEq, Eq)]
        struct Call {
            member: String,
            destination: String,
            no_reply: bool,
            enabled: bool,
        }
        fn capture(header: Header<'_>, enabled: bool) -> Call {
            Call {
                member: header.member().unwrap().as_str().into(),
                destination: header.destination().unwrap().as_str().into(),
                no_reply: header.primary().flags().contains(Flags::NoReplyExpected),
                enabled,
            }
        }
        struct Appearance(async_channel::Sender<Call>);
        #[zbus::interface(name = "org.cutefish.Services.Appearance")]
        impl Appearance {
            #[zbus(name = "setDarkMode")]
            fn set_dark_mode(&self, #[zbus(header)] header: Header<'_>, enabled: bool) {
                self.0.try_send(capture(header, enabled)).unwrap();
            }
        }
        struct Privacy(async_channel::Sender<Call>);
        #[zbus::interface(name = "org.cutefish.Privacy")]
        impl Privacy {
            #[zbus(name = "setCameraEnabled")]
            fn set_camera_enabled(&self, #[zbus(header)] header: Header<'_>, enabled: bool) {
                self.0.try_send(capture(header, enabled)).unwrap();
            }
            #[zbus(name = "setMicrophoneEnabled")]
            fn set_microphone_enabled(
                &self,
                #[zbus(header)] header: Header<'_>,
                enabled: bool,
            ) -> zbus::fdo::Result<()> {
                self.0.try_send(capture(header, enabled)).unwrap();
                Err(zbus::fdo::Error::Failed(
                    "synthetic service rejection".into(),
                ))
            }
        }
        #[test]
        #[ignore = "Run isolated: repeated/concurrent P2P Channel fixtures can stall in this environment"]
        fn source_bool_calls_use_exact_private_channel_and_never_confirm_readback() {
            futures_lite::future::block_on(async {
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
                eprintln!("private peers ready");
                let (tx, rx) = async_channel::bounded(4);
                server
                    .object_server()
                    .at("/org/cutefish/Services/Appearance", Appearance(tx.clone()))
                    .await
                    .unwrap();
                server
                    .object_server()
                    .at("/org/cutefish/Privacy", Privacy(tx))
                    .await
                    .unwrap();
                eprintln!("private objects registered");
                let (book, _, a, p) = trusted_book();
                let mut c = shown(&book);
                // The same private test connection emulates both source
                // endpoints; production host supplies actual distinct shared
                // session/system connections. No daemon owner is claimed.
                let appearance = OwnerBinding::from_verified_owner(
                    &client,
                    &book,
                    a,
                    Bus::Session,
                    APPEARANCE_SERVICE,
                    ":1.70",
                )
                .unwrap();
                assert!(
                    OwnerBinding::from_verified_owner(
                        &client,
                        &book,
                        a,
                        Bus::System,
                        APPEARANCE_SERVICE,
                        ":1.70"
                    )
                    .is_err()
                );
                assert!(
                    OwnerBinding::from_verified_owner(
                        &client,
                        &book,
                        a,
                        Bus::Session,
                        APPEARANCE_SERVICE,
                        APPEARANCE_SERVICE
                    )
                    .is_err()
                );
                let expired = review(&mut c, &book, a, Tile::DarkMode);
                assert_eq!(
                    appearance
                        .submit(&c, &book, expired, std::future::ready(()))
                        .await,
                    Err(SubmitError::DeadlineElapsed)
                );
                assert!(rx.try_recv().is_err());
                eprintln!("pre-expired call did not send");
                let token = review(&mut c, &book, a, Tile::DarkMode);
                assert_eq!(
                    appearance
                        .submit(&c, &book, token, std::future::pending())
                        .await,
                    Ok(Submission::SentNoReply)
                );
                eprintln!("appearance no-reply submitted");
                assert_eq!(
                    rx.recv().await.unwrap(),
                    Call {
                        member: "setDarkMode".into(),
                        destination: ":1.70".into(),
                        no_reply: true,
                        enabled: true
                    }
                );
                eprintln!("appearance received exact wire");
                assert_eq!(book.snapshot().unwrap().dark_mode, Some(false));
                let privacy = OwnerBinding::from_verified_owner(
                    &client,
                    &book,
                    p,
                    Bus::System,
                    PRIVACY_SERVICE,
                    ":1.70",
                )
                .unwrap();
                let token = review(&mut c, &book, p, Tile::Camera);
                assert_eq!(
                    privacy
                        .submit(&c, &book, token, std::future::pending())
                        .await,
                    Ok(Submission::MethodReturned)
                );
                eprintln!("privacy method returned");
                assert_eq!(
                    rx.recv().await.unwrap(),
                    Call {
                        member: "setCameraEnabled".into(),
                        destination: ":1.70".into(),
                        no_reply: false,
                        enabled: false
                    }
                );
                assert_eq!(book.snapshot().unwrap().camera_enabled, Some(true));
                let token = review(&mut c, &book, p, Tile::Microphone);
                assert_eq!(
                    privacy
                        .submit(&c, &book, token, std::future::pending())
                        .await,
                    Err(SubmitError::UnconfirmedTransport)
                );
                assert_eq!(
                    rx.recv().await.unwrap(),
                    Call {
                        member: "setMicrophoneEnabled".into(),
                        destination: ":1.70".into(),
                        no_reply: false,
                        enabled: false
                    }
                );
                assert_eq!(book.snapshot().unwrap().microphone_enabled, Some(true));
                assert!(rx.try_recv().is_err());
            });
        }
    }
}

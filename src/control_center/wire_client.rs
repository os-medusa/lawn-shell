// SPDX-License-Identifier: GPL-3.0-only
//! Existing Cutefish Appearance/Privacy calls only. Exact source:
//! lawn-compositor 3b2dad0c session_services.rs (setDarkMode via send,
//! setCameraEnabled/setMicrophoneEnabled via call_async::<_, ()>), pinned
//! Lawn Toolkit base/dbus.rs:328–395 (NoReplyExpected send, ordinary call,
//! 25s default call deadline). No connection constructor, owner/name claim,
//! privilege helper, guessed service method or automatic retry.
use super::{
    adapters::{APPEARANCE_SERVICE, BoolCall, Bus, PRIVACY_SERVICE, PrivacyDevice},
    interaction::{ControlCenter, ReviewedBool},
    observations::{Domain, ObservationBook, OwnerPin, WriteTarget},
    write_lease::WriteLease,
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
    RevokedBeforeSend,
    UnconfirmedRevoked,
}
impl std::fmt::Display for SubmitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Stale => "Control Center review or observation is stale",
            Self::BindingMismatch => "Control Center owner binding mismatch",
            Self::Closed => "Shared D-Bus connection is closed",
            Self::UnconfirmedTransport => "D-Bus submission is unconfirmed",
            Self::DeadlineElapsed => "D-Bus submission deadline elapsed; outcome unconfirmed",
            Self::RevokedBeforeSend => "Control Center write revoked before send",
            Self::UnconfirmedRevoked => "Control Center write revoked; submission unconfirmed",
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
/// Nonclone prepared submission tied to the original connection/owner binding.
/// It retains no live reducer borrow while waiting for the actual method.
pub struct PreparedBool<'binding, 'connection> {
    binding: &'binding OwnerBinding<'connection>,
    lease: WriteLease,
    call: BoolCall,
}
impl PreparedBool<'_, '_> {
    pub async fn submit(
        self,
        deadline: impl Future<Output = ()>,
    ) -> Result<Submission, SubmitError> {
        self.lease
            .run(deadline, self.binding.send(self.call, &self.lease))
            .await
    }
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
            Domain::Brightness if !book.native_brightness_owner(owner) => {
                (Bus::Session, super::brightness_wire::SERVICE)
            }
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
    /// Prepare once at the current live frame and exact service owner; the
    /// independent reducer and presentation may then revoke during transport.
    pub fn prepare_submit<'binding>(
        &'binding self,
        controller: &mut ControlCenter,
        book: &mut ObservationBook,
        review: ReviewedBool,
    ) -> Result<PreparedBool<'binding, 'a>, SubmitError> {
        let Some(call) = review.consume(controller, book, self.owner) else {
            return Err(SubmitError::Stale);
        };
        if call.bus != self.bus || call.service != self.service {
            return Err(SubmitError::BindingMismatch);
        }
        if self.connection.is_closed() {
            return Err(SubmitError::Closed);
        }
        let target = match (self.owner.domain(), call.method) {
            (Domain::Appearance, "setDarkMode") => WriteTarget::Appearance,
            (Domain::Privacy, "setCameraEnabled") => WriteTarget::Privacy(PrivacyDevice::Camera),
            (Domain::Privacy, "setMicrophoneEnabled") => {
                WriteTarget::Privacy(PrivacyDevice::Microphone)
            }
            _ => return Err(SubmitError::BindingMismatch),
        };
        let lease =
            WriteLease::acquire(controller, book, self.owner, target).ok_or(SubmitError::Stale)?;
        Ok(PreparedBool {
            binding: self,
            lease,
            call,
        })
    }
    async fn send(&self, call: BoolCall, lease: &WriteLease) -> Result<Submission, SubmitError> {
        if self.connection.is_closed() {
            return Err(SubmitError::Closed);
        }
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
                lease.before_send()?;
                proxy
                    .call_noreply(call.method, &(call.enabled,))
                    .await
                    .map_err(|_| SubmitError::UnconfirmedTransport)?;
                Ok(Submission::SentNoReply)
            }
            Bus::System => {
                lease.before_send()?;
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
                let (tx, rx) = async_channel::bounded(4);
                // Register exact fixture interfaces before starting the
                // private peer worker. Avoid post-build registration races in this synthetic setup.
                let server = Builder::authenticated_socket(a, guid.clone())
                    .unwrap()
                    .p2p()
                    .unique_name(":1.70")
                    .unwrap()
                    .serve_at("/org/cutefish/Services/Appearance", Appearance(tx.clone()))
                    .unwrap()
                    .serve_at("/org/cutefish/Privacy", Privacy(tx))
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
                assert!(!server.is_closed());
                eprintln!("private peers and objects ready");
                let (mut book, _, a, p) = trusted_book();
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
                        .prepare_submit(&mut c, &mut book, expired)
                        .unwrap()
                        .submit(std::future::ready(()))
                        .await,
                    Err(SubmitError::DeadlineElapsed)
                );
                assert!(rx.try_recv().is_err());
                eprintln!("pre-expired call did not send");
                let token = review(&mut c, &book, a, Tile::DarkMode);
                assert_eq!(
                    appearance
                        .prepare_submit(&mut c, &mut book, token)
                        .unwrap()
                        .submit(std::future::pending())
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
                        .prepare_submit(&mut c, &mut book, token)
                        .unwrap()
                        .submit(std::future::pending())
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
                // A genuine request was transmitted, so the previous settled
                // domain stamp cannot authorize another pending write.
                let blocked = review(&mut c, &book, p, Tile::Microphone);
                assert!(matches!(
                    privacy.prepare_submit(&mut c, &mut book, blocked),
                    Err(SubmitError::Stale)
                ));
                assert!(rx.try_recv().is_err());
                book.signal(
                    p,
                    Update::PrivacyChanged {
                        device: PrivacyDevice::Microphone,
                        enabled: true,
                    },
                )
                .unwrap();
                c.sync_observations(&book, 1).unwrap();
                let unrelated = review(&mut c, &book, p, Tile::Microphone);
                assert!(matches!(
                    privacy.prepare_submit(&mut c, &mut book, unrelated),
                    Err(SubmitError::Stale)
                ));
                book.signal(
                    p,
                    Update::PrivacyChanged {
                        device: PrivacyDevice::Camera,
                        enabled: false,
                    },
                )
                .unwrap();
                c.sync_observations(&book, 1).unwrap();
                let token = review(&mut c, &book, p, Tile::Microphone);
                assert_eq!(
                    privacy
                        .prepare_submit(&mut c, &mut book, token)
                        .unwrap()
                        .submit(std::future::pending())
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

        struct BlockingPrivacy {
            entered: async_channel::Sender<Call>,
            release: async_channel::Receiver<()>,
        }
        #[zbus::interface(name = "org.cutefish.Privacy")]
        impl BlockingPrivacy {
            #[zbus(name = "setCameraEnabled")]
            async fn set_camera_enabled(&self, #[zbus(header)] h: Header<'_>, enabled: bool) {
                self.entered.send(capture(h, enabled)).await.unwrap();
                let _ = self.release.recv().await;
            }
        }
        #[test]
        #[ignore = "Run isolated: private P2P Channel fixtures may intermittently stall"]
        fn reviewed_write_revokes_before_send_and_after_remote_entry_without_retry() {
            futures_lite::future::block_on(async {
                let (a, b) = Channel::pair();
                let guid = Guid::generate();
                let (tx, entered) = async_channel::bounded(2);
                let (release, rx) = async_channel::bounded(1);
                let server = Builder::authenticated_socket(a, guid.clone())
                    .unwrap()
                    .p2p()
                    .unique_name(":1.70")
                    .unwrap()
                    .serve_at(
                        "/org/cutefish/Privacy",
                        BlockingPrivacy {
                            entered: tx,
                            release: rx,
                        },
                    )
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
                assert!(!server.is_closed());
                let (mut book, session, _, owner) = trusted_book();
                let mut c = shown(&book);
                let binding = OwnerBinding::from_verified_owner(
                    &client,
                    &book,
                    owner,
                    Bus::System,
                    PRIVACY_SERVICE,
                    ":1.70",
                )
                .unwrap();

                // Closing and recreating a same-visible page never restores a
                // prepared write from its predecessor.
                let token = review(&mut c, &book, owner, Tile::Camera);
                let prepared = binding.prepare_submit(&mut c, &mut book, token).unwrap();
                c.dispatch(
                    frame(&c),
                    super::super::super::interaction::Intent::Close,
                    1,
                )
                .unwrap();
                c.open_main(ModulesStyle::Grouped).unwrap();
                let overlap = review(&mut c, &book, owner, Tile::Camera);
                assert!(matches!(
                    binding.prepare_submit(&mut c, &mut book, overlap),
                    Err(SubmitError::Stale)
                ));
                assert_eq!(
                    prepared.submit(std::future::pending()).await,
                    Err(SubmitError::RevokedBeforeSend)
                );
                assert!(entered.try_recv().is_err());

                // Same domain observation, even identical, revokes prior
                // grant before it reaches the unique remote owner.
                let token = review(&mut c, &book, owner, Tile::Camera);
                let prepared = binding.prepare_submit(&mut c, &mut book, token).unwrap();
                let camera = Update::PrivacyChanged {
                    device: PrivacyDevice::Camera,
                    enabled: true,
                };
                book.signal(owner, camera.clone()).unwrap();
                c.sync_observations(&book, 2).unwrap();
                assert_eq!(
                    prepared.submit(std::future::pending()).await,
                    Err(SubmitError::RevokedBeforeSend)
                );
                assert!(entered.try_recv().is_err());

                let token = review(&mut c, &book, owner, Tile::Camera);
                let prepared = binding.prepare_submit(&mut c, &mut book, token).unwrap();
                let replaced = book.bind_owner(session, Domain::Privacy).unwrap().unwrap();
                assert_ne!(owner, replaced);
                book.signal(replaced, camera).unwrap();
                book.signal(
                    replaced,
                    Update::PrivacyChanged {
                        device: PrivacyDevice::Microphone,
                        enabled: true,
                    },
                )
                .unwrap();
                c.sync_observations(&book, 3).unwrap();
                assert_eq!(
                    prepared.submit(std::future::pending()).await,
                    Err(SubmitError::RevokedBeforeSend)
                );
                assert!(entered.try_recv().is_err());

                let binding = OwnerBinding::from_verified_owner(
                    &client,
                    &book,
                    replaced,
                    Bus::System,
                    PRIVACY_SERVICE,
                    ":1.70",
                )
                .unwrap();
                let token = review(&mut c, &book, replaced, Tile::Camera);
                let prepared = binding.prepare_submit(&mut c, &mut book, token).unwrap();
                // Real private peer method entry proves potential execution.
                // Lock the trusted book without holding a live borrow; no
                // waiting for the remote method and no claim of cancellation.
                let (result, ()) =
                    futures_lite::future::zip(prepared.submit(std::future::pending()), async {
                        assert_eq!(
                            entered.recv().await.unwrap(),
                            Call {
                                member: "setCameraEnabled".into(),
                                destination: ":1.70".into(),
                                no_reply: false,
                                enabled: false
                            }
                        );
                        assert!(book.revoke_session(session));
                        c.invalidate().unwrap();
                    })
                    .await;
                assert_eq!(result, Err(SubmitError::UnconfirmedRevoked));
                assert!(book.snapshot().is_none());
                release.send(()).await.unwrap();
                let next = book.begin_session().unwrap();
                assert_ne!(next, session);
                assert_eq!(book.snapshot().unwrap().camera_enabled, None);
                assert!(entered.try_recv().is_err());
                // A fresh session and actual observed owner/value, not stale
                // receipt replay. The new explicit review is independent.
                let fresh = book.bind_owner(next, Domain::Privacy).unwrap().unwrap();
                book.signal(
                    fresh,
                    Update::PrivacyChanged {
                        device: PrivacyDevice::Camera,
                        enabled: true,
                    },
                )
                .unwrap();
                c.sync_observations(&book, 4).unwrap();
                c.open_main(ModulesStyle::Grouped).unwrap();
                let binding = OwnerBinding::from_verified_owner(
                    &client,
                    &book,
                    fresh,
                    Bus::System,
                    PRIVACY_SERVICE,
                    ":1.70",
                )
                .unwrap();
                let token = review(&mut c, &book, fresh, Tile::Camera);
                let prepared = binding.prepare_submit(&mut c, &mut book, token).unwrap();
                let (result, ()) =
                    futures_lite::future::zip(prepared.submit(std::future::pending()), async {
                        let call = entered.recv().await.unwrap();
                        assert_eq!(call.member, "setCameraEnabled");
                        assert!(!call.enabled);
                        release.send(()).await.unwrap();
                    })
                    .await;
                assert_eq!(result, Ok(Submission::MethodReturned));
                assert_eq!(book.snapshot().unwrap().camera_enabled, Some(true));
                assert!(entered.try_recv().is_err());
            });
        }
    }
}

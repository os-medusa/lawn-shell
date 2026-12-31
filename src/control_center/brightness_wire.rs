// SPDX-License-Identifier: GPL-3.0-only
//! Shared screen brightness wire from pinned compositor 3b2dad0c
//! src/shell/menubar/brightness.rs. Existing source GetAll fields and
//! brightnessChanged invalidate/requery, setValue(i32) NoReplyExpected.
//! Caller supplies same authenticated shared session Connection/owner watcher
//! as Appearance. No own connection, timer, device read or level inference.
use super::{
    adapters::Bus,
    interaction::{ControlCenter, ReviewedBrightness},
    observations::{
        BookError, Domain, ObservationBook, ReadLease, ReadTicket, Update, WriteTarget,
    },
    state::BrightnessState,
    wire_client::{OwnerBinding, Submission, SubmitError},
    write_lease::WriteLease,
};
use std::{collections::HashMap, future::Future};
use zbus::{Message, message::Type, zvariant::OwnedValue};

pub const SERVICE: &str = "org.cutefish.Services";
pub const PATH: &str = "/org/cutefish/Services/Brightness";
pub const INTERFACE: &str = "org.cutefish.Services.Brightness";
pub const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
pub const CHANGED: &str = "brightnessChanged";
pub const READ_DEADLINE_MS: u64 = 25_000;
const MAX_REPLY_BYTES: usize = 16 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadFailure {
    Malformed,
    Transport,
    Deadline,
    Revoked,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadStatus {
    Decoded(BrightnessState),
    Unknown(ReadFailure),
}
/// Nonclone transport preparation; a copied local read ticket cannot start
/// another GetAll through this adapter.
pub struct ScreenRead(ReadLease);
pub struct ScreenReadResult {
    ticket: ReadTicket,
    status: ReadStatus,
}
impl ScreenReadResult {
    /// Decoded reply is not current until finish accepts its exact ticket.
    /// Render from book.snapshot(), not directly from this receipt.
    pub fn status(&self) -> ReadStatus {
        self.status
    }
    /// Only the current exact read can update the book; owner loss or a
    /// newer signal/read retires it, including identical result data.
    pub fn finish(self, book: &mut ObservationBook) -> Result<bool, BookError> {
        let update = match self.status {
            ReadStatus::Decoded(v) => Update::Brightness(v),
            ReadStatus::Unknown(_) => Update::Unavailable(Domain::Brightness),
        };
        book.finish_read(self.ticket, update)
    }
}
fn parse(mut values: HashMap<String, OwnedValue>) -> ReadStatus {
    if values.len() > 64 {
        return ReadStatus::Unknown(ReadFailure::Malformed);
    }
    let value = values
        .remove("brightness")
        .and_then(|v| i32::try_from(v).ok());
    let enabled = values
        .remove("brightnessEnabled")
        .and_then(|v| bool::try_from(v).ok());
    match (value, enabled) {
        (Some(percent), Some(enabled)) if (0..=100).contains(&percent) => {
            ReadStatus::Decoded(BrightnessState { enabled, percent })
        }
        _ => ReadStatus::Unknown(ReadFailure::Malformed),
    }
}
fn decode_reply(message: &Message) -> ReadStatus {
    let body = message.body();
    // Bound before zvariant constructs the property HashMap. Transport
    // has already received its bytes, and HashMap decoding may collapse
    // duplicate dictionary keys; this is not a raw-wire duplicate proof.
    if body.len() > MAX_REPLY_BYTES {
        return ReadStatus::Unknown(ReadFailure::Malformed);
    }
    match body.deserialize::<HashMap<String, OwnedValue>>() {
        Ok(properties) => parse(properties),
        Err(_) => ReadStatus::Unknown(ReadFailure::Malformed),
    }
}
impl<'a> OwnerBinding<'a> {
    fn screen_binding(&self) -> bool {
        self.owner.domain() == Domain::Brightness
            && self.bus == Bus::Session
            && self.service == SERVICE
    }
    /// Source ignores the signal body and performs a fresh properties query.
    /// Match actual authenticated unique sender, member/interface/path and
    /// current owner, never a well-known alias or guessed signal payload.
    pub fn screen_changed(
        &self,
        book: &mut ObservationBook,
        message: &Message,
    ) -> Result<Option<ReadTicket>, BookError> {
        let h = message.header();
        if !self.screen_binding()
            || !book.owner_is_current(self.owner)
            || h.message_type() != Type::Signal
            || h.sender()
                .is_none_or(|s| s.as_str() != self.destination.as_str())
            || h.path().is_none_or(|p| p.as_str() != PATH)
            || h.interface().is_none_or(|i| i.as_str() != INTERFACE)
            || h.member().is_none_or(|m| m.as_str() != CHANGED)
        {
            return Ok(None);
        }
        if !book.signal(self.owner, Update::Unavailable(Domain::Brightness))? {
            return Ok(None);
        }
        book.begin_read(self.owner)
    }
    pub fn prepare_screen_read(
        &self,
        book: &mut ObservationBook,
        ticket: ReadTicket,
    ) -> Result<ScreenRead, SubmitError> {
        if !self.screen_binding() || ticket.owner() != self.owner {
            return Err(SubmitError::BindingMismatch);
        }
        let lease = book
            .start_transport_read(ticket)
            .ok_or(SubmitError::Stale)?;
        Ok(ScreenRead(lease))
    }
    /// Consume the exact preparation, recheck before IO, and return an
    /// inert observation receipt; host finishes it only against LIVE book.
    pub async fn read_screen(
        &self,
        read: ScreenRead,
        deadline: impl Future<Output = ()>,
    ) -> Result<ScreenReadResult, SubmitError> {
        let lease = read.0;
        let ticket = lease.ticket();
        if !self.screen_binding() || ticket.owner() != self.owner {
            return Err(SubmitError::BindingMismatch);
        }
        let status = if !lease.is_current() {
            ReadStatus::Unknown(ReadFailure::Revoked)
        } else if self.connection.is_closed() {
            ReadStatus::Unknown(ReadFailure::Transport)
        } else {
            futures_lite::future::or(
                async {
                    lease.revoked().await;
                    ReadStatus::Unknown(ReadFailure::Revoked)
                },
                futures_lite::future::or(
                    async {
                        deadline.await;
                        ReadStatus::Unknown(ReadFailure::Deadline)
                    },
                    async {
                        match self
                            .connection
                            .call_method(
                                Some(self.destination.as_str()),
                                PATH,
                                Some(PROPERTIES),
                                "GetAll",
                                &(INTERFACE,),
                            )
                            .await
                        {
                            Ok(reply) => decode_reply(&reply),
                            Err(_) => ReadStatus::Unknown(ReadFailure::Transport),
                        }
                    },
                ),
            )
            .await
        };
        let status = if lease.is_current() {
            status
        } else {
            ReadStatus::Unknown(ReadFailure::Revoked)
        };
        Ok(ScreenReadResult { ticket, status })
    }
    /// Source CC Display slider review only; the shared OSD serial owner may
    /// reuse the same read binding later with its own explicit LevelAuthority
    /// admission, never an unvalidated raw integer write queue.
    pub fn prepare_screen_submit<'binding>(
        &'binding self,
        controller: &mut ControlCenter,
        book: &mut ObservationBook,
        review: ReviewedBrightness,
    ) -> Result<PreparedScreen<'binding, 'a>, SubmitError> {
        if !self.screen_binding() {
            return Err(SubmitError::BindingMismatch);
        }
        let Some(value) = review.consume(controller, book, self.owner) else {
            return Err(SubmitError::Stale);
        };
        if !(1..=100).contains(&value) {
            return Err(SubmitError::BindingMismatch);
        }
        if self.connection.is_closed() {
            return Err(SubmitError::Closed);
        }
        let lease = WriteLease::acquire(controller, book, self.owner, WriteTarget::Brightness)
            .ok_or(SubmitError::Stale)?;
        Ok(PreparedScreen {
            binding: self,
            lease,
            value,
        })
    }
}
/// Nonclone submission tied to original connection and unique service owner.
pub struct PreparedScreen<'binding, 'connection> {
    binding: &'binding OwnerBinding<'connection>,
    lease: WriteLease,
    value: i32,
}
impl PreparedScreen<'_, '_> {
    pub async fn submit(
        self,
        deadline: impl Future<Output = ()>,
    ) -> Result<Submission, SubmitError> {
        self.lease
            .run(deadline, async {
                if self.binding.connection.is_closed() {
                    return Err(SubmitError::Closed);
                }
                let proxy: zbus::Proxy<'_> = zbus::proxy::Builder::new(self.binding.connection)
                    .destination(self.binding.destination.as_str())
                    .map_err(|_| SubmitError::BindingMismatch)?
                    .path(PATH)
                    .map_err(|_| SubmitError::BindingMismatch)?
                    .interface(INTERFACE)
                    .map_err(|_| SubmitError::BindingMismatch)?
                    .cache_properties(zbus::proxy::CacheProperties::No)
                    .build()
                    .await
                    .map_err(|_| SubmitError::UnconfirmedTransport)?;
                self.lease.before_send()?;
                proxy
                    .call_noreply("setValue", &(self.value,))
                    .await
                    .map_err(|_| SubmitError::UnconfirmedTransport)?;
                Ok(Submission::SentNoReply)
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        interaction::FramePin,
        observations::{OwnerPin, SessionPin},
        projection::ModulesStyle,
    };
    use super::*;
    use zbus::{message::Flags, names::OwnedUniqueName};
    fn values(percent: i32, enabled: bool) -> HashMap<String, OwnedValue> {
        HashMap::from([
            ("brightness".into(), OwnedValue::from(percent)),
            ("brightnessEnabled".into(), OwnedValue::from(enabled)),
        ])
    }
    fn observed() -> (ObservationBook, SessionPin, OwnerPin) {
        let mut b = ObservationBook::default();
        let session = b.begin_session().unwrap();
        let owner = b.bind_owner(session, Domain::Brightness).unwrap().unwrap();
        (b, session, owner)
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
    #[test]
    fn source_getall_types_are_strict_and_unknown_does_not_become_zero() {
        assert_eq!(
            parse(values(0, true)),
            ReadStatus::Decoded(BrightnessState {
                enabled: true,
                percent: 0
            })
        );
        assert_eq!(
            parse(values(71, false)),
            ReadStatus::Decoded(BrightnessState {
                enabled: false,
                percent: 71
            })
        );
        for percent in [-1, 101, i32::MAX] {
            assert_eq!(
                parse(values(percent, true)),
                ReadStatus::Unknown(ReadFailure::Malformed)
            );
        }
        assert_eq!(
            parse(HashMap::new()),
            ReadStatus::Unknown(ReadFailure::Malformed)
        );
        let mut bad = values(71, true);
        bad.insert("brightness".into(), OwnedValue::from(71u32));
        assert_eq!(parse(bad), ReadStatus::Unknown(ReadFailure::Malformed));
        let mut oversized = values(71, true);
        for i in 0..64 {
            oversized.insert(format!("unknown{i}"), OwnedValue::from(false));
        }
        assert_eq!(
            parse(oversized),
            ReadStatus::Unknown(ReadFailure::Malformed)
        );
        let mut large = values(71, true);
        large.insert(
            "unknown".into(),
            OwnedValue::try_from(zbus::zvariant::Value::from("x".repeat(MAX_REPLY_BYTES))).unwrap(),
        );
        let message = Message::signal(PATH, INTERFACE, CHANGED)
            .unwrap()
            .build(&large)
            .unwrap();
        assert!(message.body().len() > MAX_REPLY_BYTES);
        assert_eq!(
            decode_reply(&message),
            ReadStatus::Unknown(ReadFailure::Malformed)
        );
        let wrong = Message::signal(PATH, INTERFACE, CHANGED)
            .unwrap()
            .build(&(71i32,))
            .unwrap();
        assert_eq!(
            decode_reply(&wrong),
            ReadStatus::Unknown(ReadFailure::Malformed)
        );
        let value = 71i32;
        let unique = OwnedUniqueName::try_from(":1.70").unwrap();
        let msg = Message::method_call(PATH, "setValue")
            .unwrap()
            .destination(unique.as_str())
            .unwrap()
            .interface(INTERFACE)
            .unwrap()
            .with_flags(Flags::NoReplyExpected)
            .unwrap()
            .build(&(value,))
            .unwrap();
        assert_eq!(msg.header().destination().unwrap().as_str(), ":1.70");
        assert_eq!(msg.header().path().unwrap().as_str(), PATH);
        assert_eq!(msg.header().interface().unwrap().as_str(), INTERFACE);
        assert_eq!(msg.header().member().unwrap().as_str(), "setValue");
        assert!(
            msg.header()
                .primary()
                .flags()
                .contains(Flags::NoReplyExpected)
        );
        assert!(
            !msg.header()
                .primary()
                .flags()
                .contains(Flags::AllowInteractiveAuth)
        );
        assert_eq!(msg.body().signature().to_string_no_parens(), "i");
        assert_eq!(msg.body().deserialize::<(i32,)>().unwrap(), (71,));
    }
    #[test]
    fn current_cc_slider_only_enabled_current_owner_and_settled_read() {
        let (mut b, s, owner) = observed();
        b.signal(
            owner,
            Update::Brightness(BrightnessState {
                enabled: true,
                percent: 71,
            }),
        )
        .unwrap();
        let mut c = shown(&b);
        let pin = frame(&c);
        assert!(c.review_brightness(&b, owner, pin, 0, 0).unwrap().is_none()); // CC 1..100, OSD distinct
        assert!(
            c.review_brightness(&b, owner, pin, 101, 0)
                .unwrap()
                .is_none()
        );
        let token = c.review_brightness(&b, owner, pin, 90, 0).unwrap().unwrap();
        assert_eq!(token.consume(&c, &b, owner), Some(90));
        let stale = c
            .review_brightness(&b, owner, frame(&c), 80, 0)
            .unwrap()
            .unwrap();
        let ticket = b.begin_read(owner).unwrap().unwrap();
        assert!(stale.consume(&c, &b, owner).is_none());
        c.sync_observations(&b, 1).unwrap();
        assert!(
            c.review_brightness(&b, owner, frame(&c), 80, 1)
                .unwrap()
                .is_none()
        );
        assert!(
            b.finish_read(
                ticket,
                Update::Brightness(BrightnessState {
                    enabled: true,
                    percent: 71
                })
            )
            .unwrap()
        );
        let earlier = frame(&c);
        assert!(
            c.review_brightness(&b, owner, earlier, 80, 2)
                .unwrap()
                .is_none()
        );
        c.sync_observations(&b, 2).unwrap();
        let new_owner = b.bind_owner(s, Domain::Brightness).unwrap().unwrap();
        b.signal(
            new_owner,
            Update::Brightness(BrightnessState {
                enabled: true,
                percent: 71,
            }),
        )
        .unwrap();
        assert!(
            c.review_brightness(&b, new_owner, frame(&c), 80, 3)
                .unwrap()
                .is_none()
        );
        c.sync_observations(&b, 3).unwrap();
        assert!(
            c.review_brightness(&b, new_owner, frame(&c), 80, 3)
                .unwrap()
                .is_some()
        );
    }
    #[test]
    fn one_transport_read_receipt_and_new_signal_revokes_exact_result() {
        let (mut b, _, owner) = observed();
        let ticket = b.begin_read(owner).unwrap().unwrap();
        let lease = b.start_transport_read(ticket).unwrap();
        assert!(b.start_transport_read(ticket).is_none());
        assert!(lease.is_current());
        let stale = ScreenReadResult {
            ticket,
            status: ReadStatus::Decoded(BrightnessState {
                enabled: true,
                percent: 71,
            }),
        };
        b.signal(owner, Update::Unavailable(Domain::Brightness))
            .unwrap();
        assert!(!lease.is_current());
        assert!(!stale.finish(&mut b).unwrap());
        assert_eq!(b.snapshot().unwrap().brightness, None);
        let fresh = b.begin_read(owner).unwrap().unwrap();
        let _lease = b.start_transport_read(fresh).unwrap();
        let decoded = ScreenReadResult {
            ticket: fresh,
            status: ReadStatus::Decoded(BrightnessState {
                enabled: true,
                percent: 71,
            }),
        };
        assert!(decoded.finish(&mut b).unwrap());
        assert_eq!(
            b.snapshot().unwrap().brightness,
            Some(BrightnessState {
                enabled: true,
                percent: 71
            })
        );
        let cancelled = b.begin_read(owner).unwrap().unwrap();
        let _lease = b.start_transport_read(cancelled).unwrap();
        assert!(b.cancel_read(cancelled).unwrap());
        assert_eq!(b.snapshot().unwrap().brightness, None);
        assert!(!b.cancel_read(cancelled).unwrap());
    }
    #[cfg(feature = "dbus-tests")]
    mod channel {
        use super::*;
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use zbus::{
            Guid,
            connection::{Builder, socket::Channel},
            message::Header,
        };
        struct Screen {
            reads: Arc<AtomicUsize>,
            sets: async_channel::Sender<(i32, bool, String)>,
        }
        #[zbus::interface(name = "org.cutefish.Services.Brightness")]
        impl Screen {
            #[zbus(property, name = "brightness")]
            fn brightness(&self) -> i32 {
                self.reads.fetch_add(1, Ordering::Relaxed);
                71
            }
            #[zbus(property, name = "brightnessEnabled")]
            fn brightness_enabled(&self) -> bool {
                self.reads.fetch_add(1, Ordering::Relaxed);
                true
            }
            #[zbus(name = "setValue")]
            fn set_value(&self, #[zbus(header)] h: Header<'_>, value: i32) {
                self.sets
                    .try_send((
                        value,
                        h.primary().flags().contains(Flags::NoReplyExpected),
                        h.destination().unwrap().as_str().into(),
                    ))
                    .unwrap();
            }
        }
        #[test]
        #[ignore = "Run isolated: private P2P Channel fixtures may intermittently stall"]
        fn source_screen_getall_signal_and_setvalue_exact_private_channel() {
            futures_lite::future::block_on(async {
                let (a, b) = Channel::pair();
                let guid = Guid::generate();
                let reads = Arc::new(AtomicUsize::new(0));
                let (tx, rx) = async_channel::bounded(2);
                let server = Builder::authenticated_socket(a, guid.clone())
                    .unwrap()
                    .p2p()
                    .unique_name(":1.70")
                    .unwrap()
                    .serve_at(
                        PATH,
                        Screen {
                            reads: reads.clone(),
                            sets: tx,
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
                let (mut book, _, owner) = observed();
                let binding = OwnerBinding::from_verified_owner(
                    &client,
                    &book,
                    owner,
                    Bus::Session,
                    SERVICE,
                    ":1.70",
                )
                .unwrap();
                let ticket = book.begin_read(owner).unwrap().unwrap();
                let prepared = binding.prepare_screen_read(&mut book, ticket).unwrap();
                assert!(binding.prepare_screen_read(&mut book, ticket).is_err());
                let decoded = binding
                    .read_screen(prepared, std::future::pending())
                    .await
                    .unwrap();
                assert_eq!(
                    decoded.status(),
                    ReadStatus::Decoded(BrightnessState {
                        enabled: true,
                        percent: 71
                    })
                );
                assert_eq!(book.snapshot().unwrap().brightness, None);
                assert!(decoded.finish(&mut book).unwrap());
                let mut controller = shown(&book);
                let reviewed = controller
                    .review_brightness(&book, owner, frame(&controller), 90, 0)
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    binding
                        .prepare_screen_submit(&mut controller, &mut book, reviewed)
                        .unwrap()
                        .submit(std::future::pending())
                        .await,
                    Ok(Submission::SentNoReply)
                );
                assert_eq!(rx.recv().await.unwrap(), (90, true, ":1.70".into()));
                assert_eq!(book.snapshot().unwrap().brightness.unwrap().percent, 71);
                // Synthetic message headers delivered by the existing host
                // watcher; wrong sender is never treated as source invalidation.
                let fake = Message::signal(PATH, INTERFACE, CHANGED)
                    .unwrap()
                    .sender(":1.99")
                    .unwrap()
                    .build(&())
                    .unwrap();
                assert!(binding.screen_changed(&mut book, &fake).unwrap().is_none());
                let signal = Message::signal(PATH, INTERFACE, CHANGED)
                    .unwrap()
                    .sender(":1.70")
                    .unwrap()
                    .build(&(99i32,))
                    .unwrap();
                let fresh = binding.screen_changed(&mut book, &signal).unwrap().unwrap();
                assert_eq!(book.snapshot().unwrap().brightness, None); // never trust signal payload
                let count = reads.load(Ordering::Relaxed);
                let prep = binding.prepare_screen_read(&mut book, fresh).unwrap();
                let expired = binding
                    .read_screen(prep, std::future::ready(()))
                    .await
                    .unwrap();
                assert_eq!(expired.status(), ReadStatus::Unknown(ReadFailure::Deadline));
                assert!(expired.finish(&mut book).unwrap());
                assert_eq!(reads.load(Ordering::Relaxed), count);
                assert!(rx.try_recv().is_err());
            });
        }

        struct BlockingScreen {
            entered: async_channel::Sender<()>,
            release: async_channel::Receiver<()>,
        }
        #[zbus::interface(name = "org.cutefish.Services.Brightness")]
        impl BlockingScreen {
            #[zbus(property, name = "brightness")]
            async fn brightness(&self) -> i32 {
                self.entered.try_send(()).unwrap();
                let _ = self.release.recv().await;
                71
            }
            #[zbus(property, name = "brightnessEnabled")]
            fn brightness_enabled(&self) -> bool {
                true
            }
        }

        #[test]
        #[ignore = "Run isolated: private P2P Channel fixtures may intermittently stall"]
        fn owner_loss_before_io_and_session_revocation_while_getall_pending() {
            futures_lite::future::block_on(async {
                let (a, b) = Channel::pair();
                let guid = Guid::generate();
                let (entered_tx, entered) = async_channel::bounded(1);
                let (release, release_rx) = async_channel::bounded(1);
                let server = Builder::authenticated_socket(a, guid.clone())
                    .unwrap()
                    .p2p()
                    .unique_name(":1.70")
                    .unwrap()
                    .serve_at(
                        PATH,
                        BlockingScreen {
                            entered: entered_tx,
                            release: release_rx,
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
                let (mut book, session, owner) = observed();
                let binding = OwnerBinding::from_verified_owner(
                    &client,
                    &book,
                    owner,
                    Bus::Session,
                    SERVICE,
                    ":1.70",
                )
                .unwrap();
                let ticket = book.begin_read(owner).unwrap().unwrap();
                let prep = binding.prepare_screen_read(&mut book, ticket).unwrap();
                assert!(book.lose_owner(owner));
                let result = binding
                    .read_screen(prep, std::future::pending())
                    .await
                    .unwrap();
                assert_eq!(result.status(), ReadStatus::Unknown(ReadFailure::Revoked));
                assert!(!result.finish(&mut book).unwrap());
                assert!(entered.try_recv().is_err());
                let owner = book
                    .bind_owner(session, Domain::Brightness)
                    .unwrap()
                    .unwrap();
                let binding = OwnerBinding::from_verified_owner(
                    &client,
                    &book,
                    owner,
                    Bus::Session,
                    SERVICE,
                    ":1.70",
                )
                .unwrap();
                let ticket = book.begin_read(owner).unwrap().unwrap();
                let prep = binding.prepare_screen_read(&mut book, ticket).unwrap();
                // The synthetic remote GetAll property is already executing;
                // local lock must revoke the lease before that method replies.
                let (result, ()) = futures_lite::future::zip(
                    binding.read_screen(prep, std::future::pending()),
                    async {
                        entered.recv().await.unwrap();
                        assert!(book.revoke_session(session));
                    },
                )
                .await;
                let result = result.unwrap();
                assert_eq!(result.status(), ReadStatus::Unknown(ReadFailure::Revoked));
                assert!(book.snapshot().is_none());
                // Let the already-transmitted remote method finish normally.
                // No claim that local future cancellation stopped execution.
                release.send(()).await.unwrap();
                let fresh_session = book.begin_session().unwrap();
                assert_ne!(fresh_session, session);
                assert!(!result.finish(&mut book).unwrap());
                assert_eq!(book.snapshot().unwrap().brightness, None);
            });
        }
    }
}

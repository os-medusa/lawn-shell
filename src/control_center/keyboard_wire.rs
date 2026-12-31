// SPDX-License-Identifier: GPL-3.0-only
//! Shared keyboard backlight wire, pinned compositor 3b2dad0c
//! src/shell/menubar/brightness.rs KeyboardBrightness: system UPower
//! KbdBacklight GetMaxBrightness/GetBrightness, BrightnessChangedWithSource.
//! Source SetBrightness(i32) uses NoReplyExpected; the shared OSD serial
//! reviewed batch adapter owns the exact write, not a raw arbitrary setter.
//! No own connections, name claims, system device IO or firmware presentation.
use super::{
    adapters::Bus,
    observations::{BookError, Domain, ObservationBook, OwnerPin, ReadLease, ReadTicket, Update},
    state::KeyboardBrightnessState,
    wire_client::SubmitError,
};
use std::future::Future;
use zbus::{Connection, Message, message::Type, names::OwnedUniqueName};

pub const SERVICE: &str = "org.freedesktop.UPower";
pub const PATH: &str = "/org/freedesktop/UPower/KbdBacklight";
pub const INTERFACE: &str = "org.freedesktop.UPower.KbdBacklight";
pub const CHANGED: &str = "BrightnessChangedWithSource";
pub const READ_DEADLINE_MS: u64 = 25_000;
const MAX_REPLY_BYTES: usize = 16;
const MAX_SIGNAL_BYTES: usize = 1024;
const MAX_SOURCE_BYTES: usize = 128;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadFailure {
    Unavailable,
    Malformed,
    Transport,
    Deadline,
    Revoked,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadStatus {
    Decoded(KeyboardBrightnessState),
    Unknown(ReadFailure),
}
pub struct KeyboardRead(ReadLease);
pub struct KeyboardReadResult {
    ticket: ReadTicket,
    status: ReadStatus,
}
impl KeyboardReadResult {
    pub fn status(&self) -> ReadStatus {
        self.status
    }
    pub fn finish(self, book: &mut ObservationBook) -> Result<bool, BookError> {
        book.finish_read(
            self.ticket,
            match self.status {
                ReadStatus::Decoded(level) => Update::KeyboardBrightness(level),
                ReadStatus::Unknown(_) => Update::Unavailable(Domain::KeyboardBrightness),
            },
        )
    }
}
/// Only a confirmed accepted same-owner level signal can carry the literal
/// source "internal" (firmware). The shared host still feeds this to the
/// exact accepted aggregate OSD LevelStamp; no synthetic display/event here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignalOutcome {
    Ignored,
    Requery(ReadTicket),
    Confirmed {
        level: KeyboardBrightnessState,
        firmware: bool,
    },
}
pub struct KeyboardBinding<'a> {
    pub(super) connection: &'a Connection,
    pub(super) owner: OwnerPin,
    pub(super) destination: OwnedUniqueName,
}
fn decode_value(message: &Message) -> Result<i32, ReadFailure> {
    let body = message.body();
    if body.len() > MAX_REPLY_BYTES {
        return Err(ReadFailure::Malformed);
    }
    body.deserialize::<i32>()
        .map_err(|_| ReadFailure::Malformed)
}
fn decode_signal(message: &Message) -> Option<(i32, bool)> {
    let body = message.body();
    if body.len() > MAX_SIGNAL_BYTES {
        return None;
    }
    let (value, source) = body.deserialize::<(i32, String)>().ok()?;
    if source.len() > MAX_SOURCE_BYTES || source.contains('\0') {
        return None;
    }
    Some((value, source == "internal"))
}
impl<'a> KeyboardBinding<'a> {
    /// Trusted host verifies actual unique UPower owner on this same shared
    /// system Connection. Typed local owner is not authentication by itself.
    pub fn from_verified_owner(
        connection: &'a Connection,
        book: &ObservationBook,
        owner: OwnerPin,
        bus: Bus,
        service: &str,
        destination: &str,
    ) -> Result<Self, SubmitError> {
        if owner.domain() != Domain::KeyboardBrightness
            || bus != Bus::System
            || service != SERVICE
            || !destination.starts_with(':')
            || destination.len() > 255
        {
            return Err(SubmitError::BindingMismatch);
        }
        if !book.owner_is_current(owner) {
            return Err(SubmitError::Stale);
        }
        if connection.is_closed() {
            return Err(SubmitError::Closed);
        }
        let destination = OwnedUniqueName::try_from(destination.to_owned())
            .map_err(|_| SubmitError::BindingMismatch)?;
        Ok(Self {
            connection,
            owner,
            destination,
        })
    }
    pub fn prepare_read(
        &self,
        book: &mut ObservationBook,
        ticket: ReadTicket,
    ) -> Result<KeyboardRead, SubmitError> {
        if ticket.owner() != self.owner {
            return Err(SubmitError::BindingMismatch);
        }
        let lease = book
            .start_transport_read(ticket)
            .ok_or(SubmitError::Stale)?;
        Ok(KeyboardRead(lease))
    }
    pub async fn read_keyboard(
        &self,
        read: KeyboardRead,
        deadline: impl Future<Output = ()>,
    ) -> Result<KeyboardReadResult, SubmitError> {
        let lease = read.0;
        let ticket = lease.ticket();
        if ticket.owner() != self.owner {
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
                        match self.read_levels(&lease).await {
                            Ok(level) => ReadStatus::Decoded(level),
                            Err(e) => ReadStatus::Unknown(e),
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
        Ok(KeyboardReadResult { ticket, status })
    }
    async fn read_levels(&self, lease: &ReadLease) -> Result<KeyboardBrightnessState, ReadFailure> {
        async fn call(binding: &KeyboardBinding<'_>, method: &str) -> Result<i32, ReadFailure> {
            let reply = binding
                .connection
                .call_method(
                    Some(binding.destination.as_str()),
                    PATH,
                    Some(INTERFACE),
                    method,
                    &(),
                )
                .await
                .map_err(|_| ReadFailure::Transport)?;
            decode_value(&reply)
        }
        let maximum = call(self, "GetMaxBrightness").await?;
        // Source max>0 determines capability; no value query for an absent
        // backlight. Negative/malformed max is unknown, never clamped.
        if maximum == 0 {
            return Err(ReadFailure::Unavailable);
        }
        if maximum < 0 {
            return Err(ReadFailure::Malformed);
        }
        if !lease.is_current() {
            return Err(ReadFailure::Revoked);
        }
        let value = call(self, "GetBrightness").await?;
        let level = KeyboardBrightnessState { value, maximum };
        level.valid().then_some(level).ok_or(ReadFailure::Malformed)
    }
    pub fn changed(
        &self,
        book: &mut ObservationBook,
        message: &Message,
    ) -> Result<SignalOutcome, BookError> {
        let h = message.header();
        if !book.owner_is_current(self.owner)
            || h.message_type() != Type::Signal
            || h.sender()
                .is_none_or(|s| s.as_str() != self.destination.as_str())
            || h.path().is_none_or(|p| p.as_str() != PATH)
            || h.interface().is_none_or(|i| i.as_str() != INTERFACE)
            || h.member().is_none_or(|m| m.as_str() != CHANGED)
        {
            return Ok(SignalOutcome::Ignored);
        }
        let observed = if book.owner_revision(self.owner).is_some() {
            book.snapshot().and_then(|s| s.keyboard)
        } else {
            None
        };
        if let (Some(old), Some((value, firmware))) = (observed, decode_signal(message)) {
            let level = KeyboardBrightnessState {
                value,
                maximum: old.maximum,
            };
            if level.valid() && book.signal(self.owner, Update::KeyboardBrightness(level))? {
                return Ok(SignalOutcome::Confirmed { level, firmware });
            }
        }
        // If max is not settled/current, the value-only signal must not
        // reuse an old range. Retire earlier read and refresh both methods.
        if !book.signal(self.owner, Update::Unavailable(Domain::KeyboardBrightness))? {
            return Ok(SignalOutcome::Ignored);
        }
        Ok(book
            .begin_read(self.owner)?
            .map_or(SignalOutcome::Ignored, SignalOutcome::Requery))
    }
}

#[cfg(test)]
mod tests {
    use super::super::observations::SessionPin;
    use super::*;
    fn observed() -> (ObservationBook, SessionPin, OwnerPin) {
        let mut b = ObservationBook::default();
        let s = b.begin_session().unwrap();
        let o = b
            .bind_owner(s, Domain::KeyboardBrightness)
            .unwrap()
            .unwrap();
        (b, s, o)
    }
    fn signal(sender: &str, value: i32, source: &str) -> Message {
        Message::signal(PATH, INTERFACE, CHANGED)
            .unwrap()
            .sender(sender)
            .unwrap()
            .build(&(value, source))
            .unwrap()
    }
    #[test]
    fn exact_source_value_and_firmware_signal_typed_bounds() {
        let msg = Message::signal(PATH, INTERFACE, CHANGED)
            .unwrap()
            .build(&3u32)
            .unwrap();
        assert!(decode_value(&msg).is_err());
        // Top-level single-i32 encoding is accepted only by the i32 reply decoder.
        let msg = Message::signal(PATH, INTERFACE, CHANGED)
            .unwrap()
            .build(&3i32)
            .unwrap();
        assert_eq!(decode_value(&msg), Ok(3));
        assert_eq!(
            decode_signal(&signal(":1.70", 2, "internal")),
            Some((2, true))
        );
        assert_eq!(
            decode_signal(&signal(":1.70", 2, "external")),
            Some((2, false))
        );
        assert_eq!(
            decode_signal(&signal(":1.70", 2, "Internal")),
            Some((2, false))
        );
        assert!(decode_signal(&signal(":1.70", 2, &"x".repeat(MAX_SOURCE_BYTES + 1))).is_none());
        let wrong = Message::signal(PATH, INTERFACE, CHANGED)
            .unwrap()
            .build(&(2u32, "internal"))
            .unwrap();
        assert!(decode_signal(&wrong).is_none());
        assert!(
            !KeyboardBrightnessState {
                value: 0,
                maximum: 0
            }
            .valid()
        );
        assert!(
            !KeyboardBrightnessState {
                value: 4,
                maximum: 3
            }
            .valid()
        );
    }
    #[test]
    fn keyboard_slice_only_exact_current_owner_and_read_receipt() {
        let (mut b, s, o) = observed();
        let screen = b.bind_owner(s, Domain::Brightness).unwrap().unwrap();
        b.signal(
            screen,
            Update::Brightness(super::super::state::BrightnessState {
                enabled: true,
                percent: 70,
            }),
        )
        .unwrap();
        let t = b.begin_read(o).unwrap().unwrap();
        let _lease = b.start_transport_read(t).unwrap();
        let stale = KeyboardReadResult {
            ticket: t,
            status: ReadStatus::Decoded(KeyboardBrightnessState {
                value: 1,
                maximum: 3,
            }),
        };
        let replacement = b
            .bind_owner(s, Domain::KeyboardBrightness)
            .unwrap()
            .unwrap();
        assert!(!stale.finish(&mut b).unwrap());
        assert_eq!(b.snapshot().unwrap().keyboard, None);
        assert_eq!(b.snapshot().unwrap().brightness.unwrap().percent, 70);
        let fresh = b.begin_read(replacement).unwrap().unwrap();
        let _lease = b.start_transport_read(fresh).unwrap();
        let result = KeyboardReadResult {
            ticket: fresh,
            status: ReadStatus::Decoded(KeyboardBrightnessState {
                value: 2,
                maximum: 3,
            }),
        };
        assert!(result.finish(&mut b).unwrap());
        assert_eq!(
            b.snapshot().unwrap().keyboard,
            Some(KeyboardBrightnessState {
                value: 2,
                maximum: 3
            })
        );
        assert!(b.lose_owner(replacement));
        assert_eq!(b.snapshot().unwrap().keyboard, None);
        assert_eq!(b.snapshot().unwrap().brightness.unwrap().percent, 70);
    }
    #[cfg(feature = "dbus-tests")]
    mod channel {
        use super::*;
        use std::sync::{
            Arc,
            atomic::{AtomicI32, AtomicUsize, Ordering},
        };
        use zbus::{
            Guid,
            connection::{Builder, socket::Channel},
        };
        struct Backlight {
            maximum: Arc<AtomicI32>,
            value_calls: Arc<AtomicUsize>,
        }
        #[zbus::interface(name = "org.freedesktop.UPower.KbdBacklight")]
        impl Backlight {
            fn get_max_brightness(&self) -> i32 {
                self.maximum.load(Ordering::Relaxed)
            }
            fn get_brightness(&self) -> i32 {
                self.value_calls.fetch_add(1, Ordering::Relaxed);
                1
            }
        }
        #[test]
        #[ignore = "Run isolated: private P2P Channel fixtures may intermittently stall"]
        fn source_keyboard_getmax_get_signal_internal_external_exact_private_channel() {
            futures_lite::future::block_on(async {
                let (a, b) = Channel::pair();
                let guid = Guid::generate();
                let maximum = Arc::new(AtomicI32::new(3));
                let value_calls = Arc::new(AtomicUsize::new(0));
                let server = Builder::authenticated_socket(a, guid.clone())
                    .unwrap()
                    .p2p()
                    .unique_name(":1.70")
                    .unwrap()
                    .serve_at(
                        PATH,
                        Backlight {
                            maximum: maximum.clone(),
                            value_calls: value_calls.clone(),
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
                assert!(
                    KeyboardBinding::from_verified_owner(
                        &client,
                        &book,
                        owner,
                        Bus::Session,
                        SERVICE,
                        ":1.70"
                    )
                    .is_err()
                );
                let binding = KeyboardBinding::from_verified_owner(
                    &client,
                    &book,
                    owner,
                    Bus::System,
                    SERVICE,
                    ":1.70",
                )
                .unwrap();
                let ticket = book.begin_read(owner).unwrap().unwrap();
                let prepared = binding.prepare_read(&mut book, ticket).unwrap();
                assert!(binding.prepare_read(&mut book, ticket).is_err());
                let decoded = binding
                    .read_keyboard(prepared, std::future::pending())
                    .await
                    .unwrap();
                assert_eq!(
                    decoded.status(),
                    ReadStatus::Decoded(KeyboardBrightnessState {
                        value: 1,
                        maximum: 3
                    })
                );
                assert_eq!(book.snapshot().unwrap().keyboard, None);
                assert!(decoded.finish(&mut book).unwrap());
                assert_eq!(value_calls.load(Ordering::Relaxed), 1);
                assert_eq!(
                    binding
                        .changed(&mut book, &signal(":1.99", 2, "internal"))
                        .unwrap(),
                    SignalOutcome::Ignored
                );
                assert_eq!(
                    binding
                        .changed(&mut book, &signal(":1.70", 2, "internal"))
                        .unwrap(),
                    SignalOutcome::Confirmed {
                        level: KeyboardBrightnessState {
                            value: 2,
                            maximum: 3
                        },
                        firmware: true
                    }
                );
                assert_eq!(
                    binding
                        .changed(&mut book, &signal(":1.70", 3, "external"))
                        .unwrap(),
                    SignalOutcome::Confirmed {
                        level: KeyboardBrightnessState {
                            value: 3,
                            maximum: 3
                        },
                        firmware: false
                    }
                );
                let pending = book.begin_read(owner).unwrap().unwrap();
                let SignalOutcome::Requery(fresh) = binding
                    .changed(&mut book, &signal(":1.70", 1, "internal"))
                    .unwrap()
                else {
                    panic!("unsettled maximum cannot authorize firmware");
                };
                assert_eq!(book.snapshot().unwrap().keyboard, None);
                assert!(
                    !book
                        .finish_read(
                            pending,
                            Update::KeyboardBrightness(KeyboardBrightnessState {
                                value: 3,
                                maximum: 3
                            })
                        )
                        .unwrap()
                );
                let prepared = binding.prepare_read(&mut book, fresh).unwrap();
                let expired = binding
                    .read_keyboard(prepared, std::future::ready(()))
                    .await
                    .unwrap();
                assert_eq!(expired.status(), ReadStatus::Unknown(ReadFailure::Deadline));
                assert!(expired.finish(&mut book).unwrap());
                assert_eq!(value_calls.load(Ordering::Relaxed), 1);
                maximum.store(0, Ordering::Relaxed);
                let ticket = book.begin_read(owner).unwrap().unwrap();
                let prepared = binding.prepare_read(&mut book, ticket).unwrap();
                let unavailable = binding
                    .read_keyboard(prepared, std::future::pending())
                    .await
                    .unwrap();
                assert_eq!(
                    unavailable.status(),
                    ReadStatus::Unknown(ReadFailure::Unavailable)
                );
                assert!(unavailable.finish(&mut book).unwrap());
                assert_eq!(value_calls.load(Ordering::Relaxed), 1); // zero max prevents GetBrightness
            });
        }
    }
}

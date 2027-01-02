// SPDX-License-Identifier: GPL-3.0-only
//! Kernel-backlight route through the shared Framework client. The verified
//! session host must select this route before its first brightness owner,
//! supply its existing system connection, and complete legacy-writer handoff.
//! This adapter owns no bus, watcher, timer, device access or native input.
//! The observation/CC/OSD admission owners remain unchanged.
use super::{
    brightness_wire::{ReadFailure, ReadStatus},
    interaction::{ControlCenter, ReviewedBrightness},
    observations::{
        BookError, NativeBrightnessStamp, ObservationBook, OwnerPin, OwnerRevision, ReadLease,
        ReadTicket, SessionPin, WriteTarget,
    },
    state::BrightnessState,
    wire_client::{Submission, SubmitError},
    write_lease::WriteLease,
};
use lawn_clients::brightness::{
    BacklightClient, BacklightObservation, BrightnessError, LegacyPresence, MAX_PERCENT,
    MIN_PERCENT, legacy_presence,
};
use std::{cell::Cell, future::Future};
use zbus::Connection;

/// One native source on the caller's exact existing system connection.
/// A replaced device/session retires the owner, never rebinds it silently.
/// Last observed target identity is retained independently of a fresh value.
pub struct NativeScreenBinding<'a> {
    client: BacklightClient<'a>,
    session_bus: &'a Connection,
    system_bus: &'a Connection,
    owner: OwnerPin,
    last: Option<(OwnerRevision, BacklightObservation)>,
}

/// One current confirmed level and its exact native book revision for
/// the existing aggregate OSD observation, not permission to change it.
pub struct NativeBrightnessLevel {
    percent: i32,
    stamp: NativeBrightnessStamp,
}
impl NativeBrightnessLevel {
    pub fn percent(&self) -> i32 {
        self.percent
    }
    pub fn stamp(&self) -> NativeBrightnessStamp {
        self.stamp
    }
}

pub struct NativeScreenRead(ReadLease);
pub struct NativeScreenReadResult {
    ticket: ReadTicket,
    status: ReadStatus,
    observed: Option<BacklightObservation>,
    terminal_source: bool,
}

#[derive(Clone, Copy)]
struct NativeReadFailure {
    status: ReadFailure,
    terminal_source: bool,
}
impl NativeReadFailure {
    fn local(status: ReadFailure) -> Self {
        Self {
            status,
            terminal_source: false,
        }
    }
    fn terminal() -> Self {
        Self {
            status: ReadFailure::Transport,
            terminal_source: true,
        }
    }
}

impl<'a> NativeScreenBinding<'a> {
    /// The host supplies an independently verified current unlocked session
    /// and actual system connection, after selecting this single source.
    /// Local owner creation is NOT evidence of available backlight hardware;
    /// only the Framework's actual read can establish a current value.
    pub fn bind_for_verified_session(
        session_bus: &'a Connection,
        connection: &'a Connection,
        book: &mut ObservationBook,
        session: SessionPin,
    ) -> Result<Option<Self>, BookError> {
        if session_bus.is_closed() || connection.is_closed() {
            return Ok(None);
        }
        Ok(book
            .bind_native_brightness_owner(session)?
            .map(|owner| Self {
                client: BacklightClient::new(connection),
                session_bus,
                system_bus: connection,
                owner,
                last: None,
            }))
    }

    pub fn owner(&self) -> OwnerPin {
        self.owner
    }

    pub fn prepare_read(
        &self,
        book: &mut ObservationBook,
        ticket: ReadTicket,
    ) -> Result<NativeScreenRead, SubmitError> {
        if ticket.owner() != self.owner || !book.native_brightness_owner(self.owner) {
            return Err(SubmitError::Stale);
        }
        book.start_transport_read(ticket)
            .map(NativeScreenRead)
            .ok_or(SubmitError::Stale)
    }

    /// Query on the same local source, with exactly the existing one-use read
    /// lease and caller deadline. Unknown is not zero or enabled.
    pub async fn read_screen(
        &self,
        read: NativeScreenRead,
        deadline: impl Future<Output = ()>,
    ) -> Result<NativeScreenReadResult, SubmitError> {
        let lease = read.0;
        let ticket = lease.ticket();
        if ticket.owner() != self.owner {
            return Err(SubmitError::BindingMismatch);
        }
        let observed = if !lease.is_current() {
            Err(NativeReadFailure::local(ReadFailure::Revoked))
        } else {
            futures_lite::future::or(
                async {
                    lease.revoked().await;
                    Err(NativeReadFailure::local(ReadFailure::Revoked))
                },
                futures_lite::future::or(
                    async {
                        deadline.await;
                        Err(NativeReadFailure::local(ReadFailure::Deadline))
                    },
                    async {
                        if legacy_presence(self.session_bus).await != LegacyPresence::Inactive {
                            return Err(NativeReadFailure::terminal());
                        }
                        let observed = self.client.observe().await.map_err(|error| {
                            if matches!(
                                error,
                                BrightnessError::InactiveSession | BrightnessError::LegacyConflict
                            ) {
                                NativeReadFailure::terminal()
                            } else {
                                NativeReadFailure::local(ReadFailure::Transport)
                            }
                        })?;
                        if legacy_presence(self.session_bus).await != LegacyPresence::Inactive {
                            return Err(NativeReadFailure::terminal());
                        }
                        Ok(observed)
                    },
                ),
            )
            .await
        };
        let observed = if lease.is_current() {
            observed
        } else {
            Err(NativeReadFailure::local(ReadFailure::Revoked))
        };
        let (status, observed, terminal_source) = match observed {
            Ok(observation) => (
                ReadStatus::Decoded(BrightnessState {
                    enabled: true,
                    percent: i32::from(observation.percent()),
                }),
                Some(observation),
                false,
            ),
            Err(failure) => (
                ReadStatus::Unknown(failure.status),
                None,
                failure.terminal_source,
            ),
        };
        Ok(NativeScreenReadResult {
            ticket,
            status,
            observed,
            terminal_source,
        })
    }

    /// Both reviewed writers use the same exact observed target/value on
    /// the same book generation. Even an identical replacement value
    /// cannot revive an outstanding old observation.
    pub(super) fn current_wire<'binding>(
        &'binding self,
        book: &ObservationBook,
    ) -> Option<NativeWire<'binding>> {
        let (stamp, actual) = self.last.as_ref()?;
        (!self.session_bus.is_closed()
            && !self.system_bus.is_closed()
            && book.native_brightness_owner(self.owner)
            && book.revision_current(*stamp)
            && book.snapshot()?.brightness
                == Some(BrightnessState {
                    enabled: true,
                    percent: i32::from(actual.percent()),
                }))
        .then_some(NativeWire {
            client: &self.client,
            expected: actual,
            session_bus: self.session_bus,
        })
    }

    pub fn level_observation(&self, book: &ObservationBook) -> Option<NativeBrightnessLevel> {
        self.current_wire(book)?;
        let (stamp, observation) = self.last.as_ref()?;
        Some(NativeBrightnessLevel {
            percent: i32::from(observation.percent()),
            stamp: NativeBrightnessStamp::from_revision(*stamp),
        })
    }

    pub fn prepare_screen_submit<'binding>(
        &'binding self,
        controller: &mut ControlCenter,
        book: &mut ObservationBook,
        review: ReviewedBrightness,
    ) -> Result<PreparedNativeScreen<'binding>, SubmitError> {
        let wire = self.current_wire(book).ok_or(SubmitError::Stale)?;
        let value = review
            .consume(controller, book, self.owner)
            .ok_or(SubmitError::Stale)?;
        if !(i32::from(MIN_PERCENT)..=i32::from(MAX_PERCENT)).contains(&value) {
            return Err(SubmitError::BindingMismatch);
        }
        let lease = WriteLease::acquire(controller, book, self.owner, WriteTarget::Brightness)
            .ok_or(SubmitError::Stale)?;
        Ok(PreparedNativeScreen {
            wire,
            lease,
            value: value as u8,
        })
    }
}

impl NativeScreenReadResult {
    pub fn status(&self) -> ReadStatus {
        self.status
    }

    /// Consume only the exact live read. The previous target witness remains
    /// after an unavailable read; a different actual target requires a
    /// replacement owner, not an old scope with a newly observed value.
    pub fn finish(
        self,
        binding: &mut NativeScreenBinding<'_>,
        book: &mut ObservationBook,
    ) -> Result<bool, BookError> {
        if self.ticket.owner() != binding.owner
            || !book.native_brightness_owner(binding.owner)
            || !book.ticket_current(self.ticket)
        {
            return Ok(false);
        }
        if self.terminal_source || binding.session_bus.is_closed() || binding.system_bus.is_closed()
        {
            book.lose_owner(binding.owner);
            binding.last.take();
            return Ok(false);
        }
        if let Some(actual) = &self.observed
            && binding
                .last
                .as_ref()
                .is_some_and(|(_, old)| !old.same_target(actual))
        {
            // Retire all exact reads/reviews/writes before any new provider
            // identity can be admitted by the real session host.
            book.lose_owner(binding.owner);
            binding.last.take();
            return Ok(false);
        }
        if !book.finish_native_brightness_read(self.ticket, self.observed.as_ref())? {
            return Ok(false);
        }
        if let Some(actual) = self.observed
            && let Some(stamp) = book.owner_revision(binding.owner)
        {
            binding.last = Some((stamp, actual));
        }
        Ok(true)
    }
}

/// Same shared Framework transport seam for the existing CC lease and OSD
/// serial dispatch. The host also watches the actual session-bus owner and
/// revokes this local route if a legacy writer is activated/replaced; a
/// conflict read at submission time alone is not an enduring ownership grant.
pub(super) struct NativeWire<'a> {
    client: &'a BacklightClient<'a>,
    expected: &'a BacklightObservation,
    session_bus: &'a Connection,
}
impl NativeWire<'_> {
    pub(super) async fn submit(
        &self,
        value: u8,
        before_send: impl FnOnce() -> bool,
    ) -> Result<(), BrightnessError> {
        self.client
            .submit_percent(self.expected, self.session_bus, value, before_send)
            .await
    }
}

pub struct PreparedNativeScreen<'binding> {
    wire: NativeWire<'binding>,
    lease: WriteLease,
    value: u8,
}

impl PreparedNativeScreen<'_> {
    /// A successful transport reply is not confirmed brightness. The host
    /// must perform a fresh exact current read before another native write.
    pub async fn submit(
        self,
        deadline: impl Future<Output = ()>,
    ) -> Result<Submission, SubmitError> {
        self.lease
            .run(deadline, async {
                let gate_error = Cell::new(None);
                let sent = Cell::new(false);
                let result = self
                    .wire
                    .submit(self.value, || match self.lease.before_send() {
                        Ok(()) => {
                            sent.set(true);
                            true
                        }
                        Err(error) => {
                            gate_error.set(Some(error));
                            false
                        }
                    })
                    .await;
                if let Some(error) = gate_error.get() {
                    return Err(error);
                }
                match result {
                    Ok(()) => {
                        self.lease.acknowledge_native()?;
                        Ok(Submission::MethodReturned)
                    }
                    Err(_) if sent.get() => Err(SubmitError::UnconfirmedTransport),
                    Err(_) => Err(SubmitError::Stale),
                }
            })
            .await
    }
}

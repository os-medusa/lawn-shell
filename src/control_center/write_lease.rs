// SPDX-License-Identifier: GPL-3.0-only
//! Local one-shot cancellation fence for the existing reviewed CC writes.
//! Both the current presentation controller and observed service domain
//! independently retain a cancellation sender. No new authority, retries,
//! remote rollback, or claim that cancellation recalls an on-wire method.
use super::{
    interaction::ControlCenter,
    observations::{ObservationBook, OwnerPin, WriteAttempt, WriteTarget},
    wire_client::{Submission, SubmitError},
};
use std::{future::Future, sync::Arc};

pub(super) struct WriteLease {
    presentation: async_channel::Receiver<()>,
    observation: async_channel::Receiver<()>,
    possibly_sent: Arc<WriteAttempt>,
}

impl WriteLease {
    // Only the reviewed action consume path may construct this grant.
    pub(super) fn acquire(
        controller: &mut ControlCenter,
        book: &mut ObservationBook,
        owner: OwnerPin,
        target: WriteTarget,
    ) -> Option<Self> {
        let presentation = controller.start_write()?;
        let (observation, possibly_sent) = book.start_write(owner, target)?;
        Some(Self {
            presentation,
            observation,
            possibly_sent,
        })
    }
    fn current(&self) -> bool {
        !self.presentation.is_closed() && !self.observation.is_closed()
    }
    fn revoked_error(&self) -> SubmitError {
        if self.possibly_sent.possible() {
            SubmitError::UnconfirmedRevoked
        } else {
            SubmitError::RevokedBeforeSend
        }
    }
    /// Immediately before the actual mutating call; after this point even
    /// a cancellation before completed write is treated as ambiguous.
    pub(super) fn before_send(&self) -> Result<(), SubmitError> {
        if !self.current() {
            return Err(self.revoked_error());
        }
        if !self.possibly_sent.mark_possible() {
            return Err(SubmitError::UnconfirmedTransport);
        }
        if !self.current() {
            return Err(self.revoked_error());
        }
        Ok(())
    }
    /// Only a real native method acknowledgment can release the native
    /// possibly-sent fence after the subsequent actual observed readback.
    #[cfg(feature = "native-backlight")]
    pub(super) fn acknowledge_native(&self) -> Result<(), SubmitError> {
        if !self.current() {
            return Err(self.revoked_error());
        }
        if !self.possibly_sent.mark_accepted() {
            return Err(SubmitError::UnconfirmedTransport);
        }
        if !self.current() {
            return Err(self.revoked_error());
        }
        Ok(())
    }

    pub(super) async fn run(
        &self,
        deadline: impl Future<Output = ()>,
        io: impl Future<Output = Result<Submission, SubmitError>>,
    ) -> Result<Submission, SubmitError> {
        if !self.current() {
            return Err(self.revoked_error());
        }
        let result = futures_lite::future::or(
            async {
                let _ = futures_lite::future::or(self.presentation.recv(), self.observation.recv())
                    .await;
                Err(self.revoked_error())
            },
            futures_lite::future::or(
                async {
                    deadline.await;
                    Err(SubmitError::DeadlineElapsed)
                },
                io,
            ),
        )
        .await;
        // Cancellation may have arrived while IO was yielding or completing.
        // Never report even an accepted submission once the old grant is gone.
        if self.current() {
            result
        } else {
            Err(self.revoked_error())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::observations::{Domain, Update};
    use super::*;

    #[test]
    fn local_serial_gate_blocks_live_revoked_and_same_observation_after_possible_send() {
        let mut book = ObservationBook::default();
        let session = book.begin_session().unwrap();
        let owner = book
            .bind_owner(session, Domain::Appearance)
            .unwrap()
            .unwrap();
        book.signal(owner, Update::Appearance(false)).unwrap();
        let mut c = ControlCenter::default();
        let lease = WriteLease::acquire(&mut c, &mut book, owner, WriteTarget::Appearance).unwrap();
        assert!(WriteLease::acquire(&mut c, &mut book, owner, WriteTarget::Appearance).is_none());
        c.invalidate().unwrap();
        assert!(!lease.current());
        assert!(WriteLease::acquire(&mut c, &mut book, owner, WriteTarget::Appearance).is_none());
        assert_eq!(lease.before_send(), Err(SubmitError::RevokedBeforeSend));
        drop(lease);
        let lease = WriteLease::acquire(&mut c, &mut book, owner, WriteTarget::Appearance).unwrap();
        assert_eq!(lease.before_send(), Ok(()));
        assert_eq!(lease.before_send(), Err(SubmitError::UnconfirmedTransport));
        // Cancellation/loss after possible on-wire call must be reported as
        // ambiguous even if the owner itself remains unchanged.
        c.invalidate().unwrap();
        assert_eq!(lease.revoked_error(), SubmitError::UnconfirmedRevoked);
        drop(lease);
        assert!(WriteLease::acquire(&mut c, &mut book, owner, WriteTarget::Appearance).is_none());
        // No value inference: only a new authentic observed revision.
        book.signal(owner, Update::Appearance(false)).unwrap();
        let fresh = WriteLease::acquire(&mut c, &mut book, owner, WriteTarget::Appearance).unwrap();
        assert!(fresh.current());
        let replacement = book
            .bind_owner(session, Domain::Appearance)
            .unwrap()
            .unwrap();
        assert!(!fresh.current());
        assert!(
            WriteLease::acquire(&mut c, &mut book, replacement, WriteTarget::Appearance).is_none()
        );
        drop(fresh);
        book.signal(replacement, Update::Appearance(false)).unwrap();
        let current =
            WriteLease::acquire(&mut c, &mut book, replacement, WriteTarget::Appearance).unwrap();
        drop(book);
        assert!(!current.current());
    }
    #[test]
    fn rejected_current_intent_preserves_live_write_but_accepted_navigation_retires_it() {
        use super::super::{
            interaction::{Intent, Page},
            projection::{Detail, ModulesStyle, Tile},
            tests::observed,
        };
        let mut book = ObservationBook::default();
        let session = book.begin_session().unwrap();
        let owner = book
            .bind_owner(session, Domain::Appearance)
            .unwrap()
            .unwrap();
        book.signal(owner, Update::Appearance(false)).unwrap();
        let network = book.bind_owner(session, Domain::Network).unwrap().unwrap();
        book.signal(network, Update::Network(observed().network.unwrap()))
            .unwrap();
        let mut c = ControlCenter::default();
        c.sync_observations(&book, 0).unwrap();
        c.open_main(ModulesStyle::Grouped).unwrap();
        let previous = c.frame().unwrap().unwrap().pin;
        let reviewed = c
            .review_bool(&book, owner, previous, Tile::DarkMode, 1)
            .unwrap()
            .unwrap();
        assert!(reviewed.consume(&c, &book, owner).is_some());
        let lease = WriteLease::acquire(&mut c, &mut book, owner, WriteTarget::Appearance).unwrap();
        let frame = c.frame().unwrap().unwrap();
        assert_eq!(frame.page, Page::Main);
        assert!(lease.current());
        // Wrong page: Toggle requires a visible detail switch. The rejected
        // intent leaves both the exact frame and its existing write intact.
        assert!(
            c.dispatch(frame.pin, Intent::Toggle(true), 2)
                .unwrap()
                .is_none()
        );
        assert_eq!(c.frame().unwrap(), Some(frame.clone()));
        assert!(lease.current());
        // A stale pin is also inert, without changing the current lease.
        assert!(c.dispatch(previous, Intent::Close, 3).unwrap().is_none());
        assert!(lease.current());
        // Synthetic local marker only; no transport or actual device call.
        assert_eq!(lease.before_send(), Ok(()));
        // Accepted navigation does not call close(), but must still retire
        // the old presentation lease before publishing its new frame.
        assert!(
            c.dispatch(frame.pin, Intent::OpenDetail(Detail::Network), 4)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            c.frame().unwrap().unwrap().page,
            Page::Detail(Detail::Network)
        );
        assert!(!lease.current());
        assert_eq!(lease.revoked_error(), SubmitError::UnconfirmedRevoked);
    }

    #[test]
    fn privacy_other_field_or_unknown_read_cannot_refresh_possible_camera_write() {
        use super::super::{adapters::PrivacyDevice, observations::MarkerObservation};
        let mut book = ObservationBook::default();
        let session = book.begin_session().unwrap();
        let owner = book.bind_owner(session, Domain::Privacy).unwrap().unwrap();
        book.signal(
            owner,
            Update::PrivacyChanged {
                device: PrivacyDevice::Camera,
                enabled: true,
            },
        )
        .unwrap();
        let mut c = ControlCenter::default();
        let camera = WriteTarget::Privacy(PrivacyDevice::Camera);
        let mic = WriteTarget::Privacy(PrivacyDevice::Microphone);
        let lease = WriteLease::acquire(&mut c, &mut book, owner, camera).unwrap();
        assert_eq!(lease.before_send(), Ok(()));
        drop(lease); // possible transmission, no inference or replay
        book.signal(
            owner,
            Update::PrivacyChanged {
                device: PrivacyDevice::Microphone,
                enabled: true,
            },
        )
        .unwrap();
        assert!(WriteLease::acquire(&mut c, &mut book, owner, mic).is_none());
        let read = book.begin_read(owner).unwrap().unwrap();
        book.finish_read(
            read,
            Update::PrivacyMarkers {
                camera: MarkerObservation::Unknown,
                microphone: MarkerObservation::VerifiedAbsent,
            },
        )
        .unwrap();
        assert!(WriteLease::acquire(&mut c, &mut book, owner, mic).is_none());
        let read = book.begin_read(owner).unwrap().unwrap();
        book.finish_read(
            read,
            Update::PrivacyMarkers {
                camera: MarkerObservation::Present,
                microphone: MarkerObservation::VerifiedAbsent,
            },
        )
        .unwrap();
        assert!(WriteLease::acquire(&mut c, &mut book, owner, mic).is_some());
    }
}

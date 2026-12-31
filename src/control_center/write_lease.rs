// SPDX-License-Identifier: GPL-3.0-only
//! Local one-shot cancellation fence for the existing reviewed CC writes.
//! Both the current presentation controller and observed service domain
//! independently retain a cancellation sender. No new authority, retries,
//! remote rollback, or claim that cancellation recalls an on-wire method.
use super::{
    interaction::ControlCenter,
    observations::{ObservationBook, OwnerPin, WriteTarget},
    wire_client::{Submission, SubmitError},
};
use std::{
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub(super) struct WriteLease {
    presentation: async_channel::Receiver<()>,
    observation: async_channel::Receiver<()>,
    possibly_sent: Arc<AtomicBool>,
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
        if self.possibly_sent.load(Ordering::Acquire) {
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
        self.possibly_sent
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| SubmitError::UnconfirmedTransport)?;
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

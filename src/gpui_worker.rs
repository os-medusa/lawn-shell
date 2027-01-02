// SPDX-License-Identifier: GPL-3.0-only

//! Shared GPUI worker and clock adapters. Neither creates a runtime, session
//! connection, display server or additional UI thread.
use crate::notification::service::SerialWorker;
use gpui::BackgroundExecutor;
use std::{
    future::Future,
    num::NonZeroU64,
    sync::atomic::{AtomicU64, Ordering},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// The single foreground notification service awaits each job before admitting
/// another. GPUI supplies the worker; the service's live resources and storage
/// lease move into the job and cannot be concurrently used on the UI thread.
#[derive(Clone)]
pub struct GpuiSerialWorker(BackgroundExecutor);
impl GpuiSerialWorker {
    pub fn new(executor: &BackgroundExecutor) -> Self {
        Self(executor.clone())
    }
}
impl SerialWorker for GpuiSerialWorker {
    fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> impl Future<Output = T> {
        self.0.spawn(async move { job() })
    }
}

/// Uses the same scheduler clock as GPUI timers (virtual in tests). Wall time
/// is used only for persisted display timestamps, never to decide expiry.
#[derive(Clone)]
pub struct ShellClock {
    executor: BackgroundExecutor,
    start: Instant,
}
impl ShellClock {
    pub fn new(executor: &BackgroundExecutor) -> Self {
        Self {
            executor: executor.clone(),
            start: executor.now(),
        }
    }
    pub fn now_ms(&self) -> (i64, u64) {
        let wall = signed_epoch_ms(self.executor.utc_now());
        let monotonic = self
            .executor
            .now()
            .saturating_duration_since(self.start)
            .as_millis()
            .min(u64::MAX as u128) as u64;
        (wall, monotonic)
    }
}
fn signed_epoch_ms(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(delta) => delta.as_millis().min(i64::MAX as u128) as i64,
        Err(delta) => -(delta.duration().as_millis().min(i64::MAX as u128) as i64),
    }
}

use crate::notification::{
    cache_image::{ImageRowPin, PinnedNotificationImages},
    coordinator::{Batch, NotificationCoordinator},
    dbus::{Capabilities, Command},
    service::{NotificationService, ServiceError},
};
use std::time::Duration;

/// A foreground consumer for the notification module, not an independent
/// application loop. The shell's single GPUI host races `wait` with trusted UI
/// and session observations, then processes the selected wake to completion.
/// Never race `apply` or `load_images` with another event: their serial
/// worker owns the service and the storage fence until completion.
pub struct NotificationLoop {
    owner: WakeOwner,
    service: NotificationService,
    worker: GpuiSerialWorker,
    clock: ShellClock,
    executor: BackgroundExecutor,
}

static NEXT_WAKE_OWNER: AtomicU64 = AtomicU64::new(1);

/// Opaque, process-local notification-loop witness. It is not a native
/// session, role or transport authorization; just a non-reused local epoch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WakeOwner(NonZeroU64);
impl WakeOwner {
    fn allocate(counter: &AtomicU64) -> Option<Self> {
        counter
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .ok()
            .and_then(NonZeroU64::new)
            .map(Self)
    }
    fn wrap(self, kind: WakeKind) -> Wake {
        Wake { owner: self, kind }
    }
    fn take(self, wake: Wake) -> Option<WakeKind> {
        // Drop an old Command (and its old reply sender) without reaching
        // the new service, storage, scheduler clock, or current reply path.
        (wake.owner == self).then_some(wake.kind)
    }
}

/// A one-use wake from the exact issuing loop. The foreground host races it
/// with its other observations, then gives it back to that same loop. An
/// old wake cannot be replayed into a replacement loop or manufactured here.
pub struct Wake {
    owner: WakeOwner,
    kind: WakeKind,
}
enum WakeKind {
    Command(Command),
    Expiry,
    Disconnected,
}
impl NotificationLoop {
    /// Does not supply or infer session presentation authority. The caller
    /// must be the single application owner after successful session/Wayland
    /// preflight. The shared App adapters retain the same monotonic origin;
    /// their caller must await each module-owned operation. No automatic
    /// retry is performed on startup or disconnect.
    pub async fn open(
        worker: &GpuiSerialWorker,
        clock: &ShellClock,
        capabilities: Capabilities,
    ) -> Result<Self, ServiceError> {
        // Exhaustion fails before claiming names or touching storage. A
        // failed open burns its local identity; it is never reused.
        let owner =
            WakeOwner::allocate(&NEXT_WAKE_OWNER).ok_or(ServiceError::WakeOwnerExhausted)?;
        let service = NotificationService::open(worker, capabilities).await?;
        Ok(Self::from_service(owner, worker, clock, service))
    }
    // No service is created here: ownership of the exact existing service
    // moves to the foreground loop. Exhaustion returns it unchanged.
    pub(crate) fn handed(
        worker: &GpuiSerialWorker,
        clock: &ShellClock,
        service: NotificationService,
    ) -> Result<Self, NotificationService> {
        match WakeOwner::allocate(&NEXT_WAKE_OWNER) {
            Some(owner) => Ok(Self::from_service(owner, worker, clock, service)),
            None => Err(service),
        }
    }

    fn from_service(
        owner: WakeOwner,
        worker: &GpuiSerialWorker,
        clock: &ShellClock,
        service: NotificationService,
    ) -> Self {
        Self {
            owner,
            service,
            worker: worker.clone(),
            clock: clock.clone(),
            executor: clock.executor.clone(),
        }
    }
    #[cfg(all(
        feature = "dbus",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(crate) fn owner(&self) -> WakeOwner {
        self.owner
    }
    pub fn coordinator(&self) -> Option<&NotificationCoordinator> {
        self.service.coordinator()
    }
    #[cfg(all(
        feature = "dbus",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(crate) fn stop_handle(&self) -> Option<crate::notification::dbus::NotificationStop> {
        self.service.stop_handle()
    }

    /// Cancellation of a pending receive leaves the bounded queue intact.
    /// The only timer is for the earliest currently armed banner. If no such
    /// banner exists, the bus's own closed future wakes on disconnection.
    pub async fn wait(&self) -> Wake {
        if !self.service.is_connected() {
            return self.owner.wrap(WakeKind::Disconnected);
        }
        let (_, now) = self.clock.now_ms();
        let delay = self
            .coordinator()
            .and_then(|c| c.state().next_expiry_delay_ms(now));
        let receive = async {
            self.service
                .recv_command()
                .await
                .map_or(WakeKind::Disconnected, WakeKind::Command)
        };
        let kind = match delay {
            None => receive.await,
            Some(0) => WakeKind::Expiry,
            Some(ms) => {
                futures_lite::future::race(receive, async {
                    self.executor.timer(Duration::from_millis(ms)).await;
                    WakeKind::Expiry
                })
                .await
            }
        };
        self.owner.wrap(kind)
    }
    #[cfg(all(
        feature = "dbus",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(crate) async fn set_session(
        &mut self,
        session: crate::notification::coordinator::SessionState,
    ) -> Result<Batch, ServiceError> {
        self.service
            .mutate(&self.worker, move |c| c.set_session(session))
            .await
    }
    #[cfg(all(
        feature = "dbus",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(crate) async fn set_verified_applications(
        &mut self,
        rows: Vec<crate::notification::storage::Application>,
    ) -> Result<Batch, ServiceError> {
        self.service
            .mutate(&self.worker, move |c| {
                c.set_verified_installed_applications(rows)
            })
            .await
    }
    /// Some(batch) is a current applied wake; None is a stale wake dropped
    /// inertly, not a successful current command, failure, or shutdown.
    /// In particular an obsolete disconnect cannot stop the replacement.
    pub async fn apply(&mut self, wake: Wake) -> Result<Option<Batch>, ServiceError> {
        let Some(kind) = self.owner.take(wake) else {
            return Ok(None);
        };
        let (wall, mono) = self.clock.now_ms();
        match kind {
            WakeKind::Command(command) => self
                .service
                .dispatch(&self.worker, command, wall, mono)
                .await
                .map(Some),
            WakeKind::Expiry => self
                .service
                .mutate(&self.worker, move |c| c.tick(mono))
                .await
                .map(Some),
            WakeKind::Disconnected => {
                let _ = self.service.shutdown().await;
                Err(ServiceError::Disconnected)
            }
        }
    }
    /// One exact row image request on the same GPUI serial storage worker.
    /// The host rechecks the captured presentation epoch and refs on return.
    pub async fn load_images(
        &mut self,
        pin: ImageRowPin,
    ) -> Result<Option<PinnedNotificationImages>, ServiceError> {
        self.service.load_images(&self.worker, pin).await
    }
    pub async fn shutdown(&mut self) -> Result<(), ServiceError> {
        self.service.shutdown().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn display_timestamp_keeps_signed_legacy_epoch_ms() {
        assert_eq!(
            signed_epoch_ms(UNIX_EPOCH + Duration::from_millis(1234)),
            1234
        );
        assert_eq!(
            signed_epoch_ms(UNIX_EPOCH - Duration::from_millis(1234)),
            -1234
        );
    }
    #[test]
    fn recreated_loop_ignores_all_old_wake_kinds_and_drops_old_reply_only() {
        let counter = AtomicU64::new(1);
        let old = WakeOwner::allocate(&counter).unwrap();
        let replacement = WakeOwner::allocate(&counter).unwrap();
        assert_ne!(old, replacement);
        assert!(replacement.take(old.wrap(WakeKind::Disconnected)).is_none());
        assert!(replacement.take(old.wrap(WakeKind::Expiry)).is_none());

        let (old_reply, old_receive) = async_channel::bounded(1);
        let (current_reply, current_receive) = async_channel::bounded(1);
        let delayed = old.wrap(WakeKind::Command(Command::SetDoNotDisturb {
            enabled: true,
            reply: old_reply,
        }));
        let current = replacement.wrap(WakeKind::Command(Command::SetDoNotDisturb {
            enabled: false,
            reply: current_reply,
        }));
        assert!(replacement.take(delayed).is_none());
        assert!(matches!(
            old_receive.try_recv(),
            Err(async_channel::TryRecvError::Closed)
        ));
        // Keeping an unrelated current reply alive proves no success or
        // cancellation was sent to the replacement command.
        assert!(matches!(
            current_receive.try_recv(),
            Err(async_channel::TryRecvError::Empty)
        ));
        let Some(WakeKind::Command(Command::SetDoNotDisturb {
            enabled: false,
            reply,
        })) = replacement.take(current)
        else {
            panic!("exact current command was lost")
        };
        assert!(reply.try_send(Ok(())).is_ok());
        assert!(matches!(current_receive.try_recv(), Ok(Ok(()))));
        assert!(matches!(
            replacement.take(replacement.wrap(WakeKind::Expiry)),
            Some(WakeKind::Expiry)
        ));
        assert!(matches!(
            replacement.take(replacement.wrap(WakeKind::Disconnected)),
            Some(WakeKind::Disconnected)
        ));
    }

    #[test]
    fn wake_owner_exhaustion_never_reuses_prior_identity() {
        let counter = AtomicU64::new(u64::MAX - 1);
        let last = WakeOwner::allocate(&counter).unwrap();
        assert!(WakeOwner::allocate(&counter).is_none());
        assert!(WakeOwner::allocate(&counter).is_none());
        assert_eq!(counter.load(Ordering::Relaxed), u64::MAX);
        assert!(matches!(
            last.take(last.wrap(WakeKind::Disconnected)),
            Some(WakeKind::Disconnected)
        ));
    }

    #[cfg(all(feature = "ui-tests", feature = "dbus-tests"))]
    #[gpui::test]
    fn stale_disconnect_from_stopped_loop_cannot_shutdown_private_replacement(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::notification::{
            dbus::{PATH, SERVICE},
            storage::StoragePaths,
        };
        use futures_lite::future::block_on;
        use lawn_toolkit::base::file::TemporaryDirectory;
        let executor = cx.background_executor.clone();
        let worker = GpuiSerialWorker::new(&executor);
        let clock = ShellClock::new(&executor);

        // Old stopped-loop state is synthetic, but wait() and the opaque
        // returned wake are the actual local loop API.
        let old = NotificationLoop::from_service(
            WakeOwner::allocate(&NEXT_WAKE_OWNER).unwrap(),
            &worker,
            &clock,
            NotificationService::test_stopped(),
        );
        let delayed_disconnect = block_on(old.wait());
        drop(old);
        let directory = TemporaryDirectory::new().unwrap();
        let paths = StoragePaths {
            settings: directory.path().join("shell.conf"),
            history: directory.path().join("notification-history.json"),
            images: directory.path().join("images"),
        };
        // One private in-memory D-Bus Channel with fixture-owned storage:
        // there is no user's daemon/name/desktop connection. Startup uses
        // the existing serial service path on a deterministic inline worker.
        let (service, peer) = block_on(NotificationService::test_open_channel(paths)).unwrap();
        let mut current = NotificationLoop::from_service(
            WakeOwner::allocate(&NEXT_WAKE_OWNER).unwrap(),
            &worker,
            &clock,
            service,
        );
        assert!(current.coordinator().is_some());
        assert!(
            block_on(current.apply(delayed_disconnect))
                .unwrap()
                .is_none()
        );
        assert!(current.coordinator().is_some());
        // Real private Channel method remains usable; no actual capture,
        // notification emission, current write or user session.
        block_on(async {
            let proxy = zbus::Proxy::new(&peer, ":1.60", PATH, SERVICE)
                .await
                .unwrap();
            assert!(
                proxy
                    .call::<_, _, Vec<String>>("GetCapabilities", &())
                    .await
                    .is_ok()
            );
        });
        block_on(current.shutdown()).unwrap();
        assert!(current.coordinator().is_none());
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    async fn worker_and_clock_use_existing_scheduler(cx: &mut gpui::TestAppContext) {
        let executor = cx.background_executor.clone();
        let worker = GpuiSerialWorker::new(&executor);
        let clock = ShellClock::new(&executor);
        assert_eq!(worker.run(|| 7).await, 7);
        assert_eq!(clock.now_ms().1, 0);
        executor.advance_clock(Duration::from_millis(42));
        assert_eq!(clock.now_ms().1, 42);
        let same_origin = clock.clone();
        assert_eq!(same_origin.now_ms().1, 42);
        executor.advance_clock(Duration::from_millis(7));
        assert_eq!(clock.now_ms().1, 49);
        assert_eq!(same_origin.now_ms().1, 49);
    }
}

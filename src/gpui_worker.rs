// SPDX-License-Identifier: GPL-3.0-only

//! Shared GPUI worker and clock adapters. Neither creates a runtime, session
//! connection, display server or additional UI thread.
use crate::notification::service::SerialWorker;
use gpui::BackgroundExecutor;
use std::{
    future::Future,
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
    service: NotificationService,
    worker: GpuiSerialWorker,
    clock: ShellClock,
    executor: BackgroundExecutor,
}

pub enum Wake {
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
        let service = NotificationService::open(worker, capabilities).await?;
        Ok(Self {
            service,
            worker: worker.clone(),
            clock: clock.clone(),
            executor: clock.executor.clone(),
        })
    }
    pub fn coordinator(&self) -> Option<&NotificationCoordinator> {
        self.service.coordinator()
    }
    /// Cancellation of a pending receive leaves the bounded queue intact.
    /// The only timer is for the earliest currently armed banner. If no such
    /// banner exists, the bus's own closed future wakes on disconnection.
    pub async fn wait(&self) -> Wake {
        if !self.service.is_connected() {
            return Wake::Disconnected;
        }
        let (_, now) = self.clock.now_ms();
        let delay = self
            .coordinator()
            .and_then(|c| c.state().next_expiry_delay_ms(now));
        let receive = async {
            self.service
                .recv_command()
                .await
                .map_or(Wake::Disconnected, Wake::Command)
        };
        match delay {
            None => receive.await,
            Some(0) => Wake::Expiry,
            Some(ms) => {
                futures_lite::future::race(receive, async {
                    self.executor.timer(Duration::from_millis(ms)).await;
                    Wake::Expiry
                })
                .await
            }
        }
    }
    pub async fn apply(&mut self, wake: Wake) -> Result<Batch, ServiceError> {
        let (wall, mono) = self.clock.now_ms();
        match wake {
            Wake::Command(command) => {
                self.service
                    .dispatch(&self.worker, command, wall, mono)
                    .await
            }
            Wake::Expiry => {
                self.service
                    .mutate(&self.worker, move |c| c.tick(mono))
                    .await
            }
            Wake::Disconnected => {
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

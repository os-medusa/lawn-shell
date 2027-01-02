// SPDX-License-Identifier: GPL-3.0-only
//! Single notification service lifecycle, driven by the shell's shared
//! foreground event loop. The serial worker is supplied by that runtime;
//! this module creates neither an executor nor a second process/loop.
#[cfg(all(
    feature = "dbus",
    feature = "native-frame-presentation",
    feature = "native-output-inventory"
))]
use super::dbus::NotificationStop;
use super::{
    cache_image::{ImageRowPin, PinnedNotificationImages},
    coordinator::{Batch, NotificationCoordinator, SessionState},
    dbus::{Capabilities, Command, NotificationBus},
    storage::StoragePaths,
    storage_lease::StorageLease,
};
use std::{fmt, future::Future, io};

/// Dispatch one blocking storage/model job on the host's existing worker
/// executor. The job and its result own all live service resources while
/// running. A dropped future may cancel an unstarted job or discard its
/// eventual result; it must not release a running job's resources early.
pub trait SerialWorker {
    fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> impl Future<Output = T>;
}

#[derive(Debug)]
pub enum ServiceError {
    Stopped,
    Disconnected,
    StartupInvariant,
    WakeOwnerExhausted,
    Persistence(io::Error),
    StorageLease(io::Error),
    Bus(zbus::Error),
}
impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped => f.write_str("Notification service stopped; no automatic restart"),
            Self::Disconnected => f.write_str("Notification bus disconnected; no automatic retry"),
            Self::StartupInvariant => {
                f.write_str("Notification service startup was not presentation-suppressed")
            }
            Self::WakeOwnerExhausted => {
                f.write_str("Notification loop identity exhausted; no automatic restart")
            }
            Self::Persistence(error) => write!(
                f,
                "Notification persistence failed; service stopped: {error}"
            ),
            Self::StorageLease(error) => write!(
                f,
                "Notification storage ownership unavailable; service stopped: {error}"
            ),
            Self::Bus(error) => write!(f, "Notification bus failed; service stopped: {error}"),
        }
    }
}
impl std::error::Error for ServiceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Persistence(error) | Self::StorageLease(error) => Some(error),
            Self::Bus(error) => Some(error),
            _ => None,
        }
    }
}
struct Live {
    bus: NotificationBus,
    coordinator: NotificationCoordinator,
    // Held through model/storage work, then bus shutdown; last to drop.
    lease: StorageLease,
}

fn open_coordinator(
    bus: &NotificationBus,
    paths: impl FnOnce() -> StoragePaths,
) -> Result<(NotificationCoordinator, StorageLease), ServiceError> {
    if !bus.is_connected() {
        return Err(ServiceError::Disconnected);
    }
    let paths = paths();
    let lease = StorageLease::acquire(&paths).map_err(ServiceError::StorageLease)?;
    if !bus.is_connected() {
        return Err(ServiceError::Disconnected);
    }
    let coordinator = NotificationCoordinator::open(paths).map_err(ServiceError::Persistence)?;
    Ok((coordinator, lease))
}

/// No restart/reconnection policy or independent scheduler. In the stopped
/// state the coordinator is intentionally inaccessible: old IDs, history
/// authority, and queued operations cannot be replayed into a new bus epoch.
pub struct NotificationService {
    live: Option<Live>,
}
impl NotificationService {
    /// Select only the Lawn storage identity (no I/O), claim BOTH service
    /// names, then open the storage on the host's worker. Activate admission
    /// with an Unknown, suppressed model. The caller still owns native authorization.
    pub async fn open(
        worker: &impl SerialWorker,
        capabilities: Capabilities,
    ) -> Result<Self, ServiceError> {
        let paths = StoragePaths::from_lawn_home(lawn_toolkit::base::paths::home())
            .map_err(ServiceError::Persistence)?;
        let bus = NotificationBus::connect(capabilities)
            .await
            .map_err(ServiceError::Bus)?;
        Self::open_reserved(worker, bus, move || paths).await
    }
    async fn open_reserved(
        worker: &impl SerialWorker,
        bus: NotificationBus,
        paths: impl FnOnce() -> StoragePaths + Send + 'static,
    ) -> Result<Self, ServiceError> {
        let guard = bus.admission_guard();
        // The connection and acquired storage lease remain owned by the worker
        // even if this future is cancelled. Storage is opened only after
        // actual name reservation and the cooperative writer fence.
        let (bus, opened) = worker
            .run(move || {
                let opened = open_coordinator(&bus, paths);
                (bus, opened)
            })
            .await;
        let (coordinator, lease) = match opened {
            Ok(c) => c,
            Err(error) => {
                let _ = bus.shutdown().await;
                return Err(error);
            }
        };
        if coordinator.session_state() != SessionState::Unknown
            || coordinator.can_present()
            || !coordinator.state().banners_suppressed()
        {
            let _ = bus.shutdown().await;
            return Err(ServiceError::StartupInvariant);
        }
        if let Err(error) = bus.activate() {
            let _ = bus.shutdown().await;
            return Err(ServiceError::Bus(error));
        }
        guard.disarm();
        Ok(Self {
            live: Some(Live {
                bus,
                coordinator,
                lease,
            }),
        })
    }
    // Private local Channel only: construct an already stopped old loop
    // and one actual synthetic live replacement without connecting to a
    // user's bus or exporting a production constructor.
    #[cfg(all(test, feature = "ui-tests", feature = "dbus-tests"))]
    pub(crate) fn test_stopped() -> Self {
        Self { live: None }
    }
    #[cfg(all(test, feature = "ui-tests", feature = "dbus-tests"))]
    pub(crate) async fn test_open_channel(
        paths: StoragePaths,
    ) -> Result<(Self, zbus::Connection), ServiceError> {
        let (service, client, _) = Self::test_open_channel_executor(paths, true).await?;
        Ok((service, client))
    }
    #[cfg(all(test, feature = "ui-tests", feature = "dbus-tests"))]
    pub(super) async fn test_open_channel_executor(
        paths: StoragePaths,
        threaded: bool,
    ) -> Result<(Self, zbus::Connection, zbus::Executor<'static>), ServiceError> {
        struct Inline;
        impl SerialWorker for Inline {
            fn run<T: Send + 'static>(
                &self,
                job: impl FnOnce() -> T + Send + 'static,
            ) -> impl Future<Output = T> {
                std::future::ready(job())
            }
        }
        let (bus, peer, _probe) =
            NotificationBus::test_fixture_executor(Capabilities::default(), threaded).await;
        let server = bus.test_connection().executor().clone();
        let service = Self::open_reserved(&Inline, bus, move || paths).await?;
        Ok((service, peer, server))
    }
    // Independent revocation handle for the GPUI owner. It holds no connection,
    // coordinator, storage lease or command consumer.
    #[cfg(feature = "gui")]
    pub(super) fn handoff_guard(&self) -> Option<super::dbus::AdmissionGuard> {
        let coordinator = self.coordinator()?;
        if coordinator.is_faulted()
            || coordinator.session_state() != SessionState::Unknown
            || !coordinator.state().banners_suppressed()
        {
            return None;
        }
        Some(self.live.as_ref()?.bus.admission_guard())
    }

    /// Foreground immutable access only. The host must never present this
    /// state without independent trusted current unlock/epoch evidence.
    pub fn coordinator(&self) -> Option<&NotificationCoordinator> {
        self.live
            .as_ref()
            .filter(|live| live.bus.is_connected())
            .map(|live| &live.coordinator)
    }
    #[cfg(all(
        feature = "dbus",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(crate) fn stop_handle(&self) -> Option<NotificationStop> {
        Some(self.live.as_ref()?.bus.stop_handle())
    }
    /// Only race the receive with timers; once a command is delivered, run
    /// its dispatch to completion before dequeuing another. None is terminal.
    pub async fn recv_command(&self) -> Option<Command> {
        self.live.as_ref()?.bus.recv_command().await
    }
    /// Optional nonblocking drain for a bounded foreground event-loop batch.
    pub fn try_command(&self) -> Option<Command> {
        self.live.as_ref()?.bus.try_command()
    }
    pub fn is_connected(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|live| live.bus.is_connected())
    }
    pub async fn dispatch(
        &mut self,
        worker: &impl SerialWorker,
        command: Command,
        wall_ms: i64,
        monotonic_ms: u64,
    ) -> Result<Batch, ServiceError> {
        self.mutate(worker, move |c| c.dispatch(command, wall_ms, monotonic_ms))
            .await
    }
    /// Trusted shell runtime only: use authoritative current session lock
    /// state and epoch-pinned UI intents. Never pass untrusted input here.
    ///
    /// Take the sole live service before the first await. Cancellation stops
    /// admission and drops queued replies through the guard immediately. The
    /// worker holds the connection and cooperative storage lease through
    /// persistence, even if the daemon loses the active D-Bus names.
    /// No action/events are returned on any failure; no retry or replay.
    pub(crate) async fn mutate(
        &mut self,
        worker: &impl SerialWorker,
        change: impl FnOnce(&mut NotificationCoordinator) -> Batch + Send + 'static,
    ) -> Result<Batch, ServiceError> {
        let Some(live) = self.live.take() else {
            return Err(ServiceError::Stopped);
        };
        let guard = live.bus.admission_guard();
        let (live, batch) = worker
            .run(move || {
                let mut live = live;
                let batch = if live.bus.is_connected() {
                    Ok(change(&mut live.coordinator))
                } else {
                    Err(ServiceError::Disconnected)
                };
                (live, batch)
            })
            .await;
        let Live {
            bus,
            coordinator,
            lease,
        } = live;
        let mut batch = match batch {
            Ok(batch) => batch,
            Err(error) => {
                let _ = bus.shutdown().await;
                return Err(error);
            }
        };
        if let Some(error) = batch.failure.take() {
            // Coordinator has already returned a failure reply (if the caller
            // remains present). Do not emit the batch's events or settings.
            // The connection may close before that reply reaches the client;
            // no success is claimed and no automatic retry is permitted.
            let _ = bus.shutdown().await;
            return Err(ServiceError::Persistence(error));
        }
        if coordinator.is_faulted() || !bus.is_connected() {
            let _ = bus.shutdown().await;
            return Err(ServiceError::Disconnected);
        }
        // Signals can fail after earlier signals in the batch were delivered;
        // they are never replayed and no successful UI result escapes.
        for event in &batch.events {
            if let Err(error) = bus.emit_event(event).await {
                let _ = bus.shutdown().await;
                return Err(ServiceError::Bus(error));
            }
        }
        for signal in &batch.settings_signals {
            if let Err(error) = bus.emit_settings_changed(*signal).await {
                let _ = bus.shutdown().await;
                return Err(ServiceError::Bus(error));
            }
        }
        if !bus.is_connected() {
            let _ = bus.shutdown().await;
            return Err(ServiceError::Disconnected);
        }
        guard.disarm();
        self.live = Some(Live {
            bus,
            coordinator,
            lease,
        });
        Ok(batch)
    }
    /// Read one exact current image pin on the same serial owner as storage
    /// writes. No state transition, signal, persistence or replay occurs.
    /// A valid service returns None for a stale/denied pin; that is not a
    /// connection failure or a request to retry. As with mutate, cancellation
    /// closes admission immediately while the actual worker retains Live and
    /// its writer fence until it finishes. The foreground must independently
    /// revalidate the original session/frame and exact references on return.
    pub async fn load_images(
        &mut self,
        worker: &impl SerialWorker,
        pin: ImageRowPin,
    ) -> Result<Option<PinnedNotificationImages>, ServiceError> {
        let Some(live) = self.live.take() else {
            return Err(ServiceError::Stopped);
        };
        let guard = live.bus.admission_guard();
        let (live, result) = worker
            .run(move || {
                let valid = || live.bus.is_connected() && !live.coordinator.is_faulted();
                let result = if valid() {
                    let images = match pin {
                        ImageRowPin::Banner { id, generation } => {
                            live.coordinator.load_banner_images(id, generation)
                        }
                        ImageRowPin::History { generation, index } => {
                            live.coordinator.load_history_images(generation, index)
                        }
                    };
                    if valid() {
                        Ok(images)
                    } else {
                        Err(ServiceError::Disconnected)
                    }
                } else {
                    Err(ServiceError::Disconnected)
                };
                (live, result)
            })
            .await;
        let Live {
            bus,
            coordinator,
            lease,
        } = live;
        // Connection may have closed after the worker's final check but
        // before the foreground resumed. Never publish those pixels or restore
        // resources from a disconnected/faulted epoch.
        let images = match result {
            Ok(images) if bus.is_connected() && !coordinator.is_faulted() => images,
            Ok(_) | Err(_) => {
                let _ = bus.shutdown().await;
                return Err(ServiceError::Disconnected);
            }
        };
        guard.disarm();
        self.live = Some(Live {
            bus,
            coordinator,
            lease,
        });
        Ok(images)
    }

    /// Terminal shutdown. No queued work is dispatched, no historical rows
    /// are acted on, no automatic reconnect or persistence rewrite.
    pub async fn shutdown(&mut self) -> Result<(), ServiceError> {
        if let Some(live) = self.live.take() {
            live.bus.shutdown().await.map_err(ServiceError::Bus)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;

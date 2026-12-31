// SPDX-License-Identifier: GPL-3.0-only
#![cfg(feature = "dbus-tests")]
use super::*;
use crate::notification::{
    dbus::{Hints, PATH, SERVICE},
    model::{CloseReason, Event},
    storage::Storage,
};
use async_channel::{Receiver, Sender};
use futures_lite::{
    StreamExt,
    future::{block_on, poll_once, yield_now, zip},
};
use lawn_toolkit::base::file::TemporaryDirectory;
use std::{
    fs,
    time::{Duration, Instant},
};
use zbus::{Connection, MessageStream, Proxy};

struct Inline;
impl SerialWorker for Inline {
    fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> impl Future<Output = T> {
        std::future::ready(job())
    }
}
fn paths() -> (TemporaryDirectory, StoragePaths) {
    let directory = TemporaryDirectory::new().unwrap();
    let paths = StoragePaths {
        settings: directory.path().join("shell.conf"),
        history: directory.path().join("notification-history.json"),
        images: directory.path().join("images"),
    };
    (directory, paths)
}
async fn wire_proxy(client: &Connection) -> Proxy<'_> {
    Proxy::new(client, ":1.60", PATH, SERVICE).await.unwrap()
}
async fn notify(
    service: &mut NotificationService,
    proxy: &Proxy<'_>,
    title: &str,
    now: u64,
) -> (u32, Batch) {
    let body = (
        "Fixture",
        0u32,
        "",
        title,
        "body",
        Vec::<String>::new(),
        Hints::new(),
        -1i32,
    );
    let call = proxy.call::<_, _, u32>("Notify", &body);
    let dispatch = async {
        let command = service.recv_command().await.unwrap();
        service
            .dispatch(&Inline, command, now as i64, now)
            .await
            .unwrap()
    };
    let (id, batch) = zip(call, dispatch).await;
    (id.unwrap(), batch)
}
async fn next_closed(messages: &mut MessageStream) -> (u32, u32) {
    while let Some(message) = messages.next().await {
        let message = message.unwrap();
        if message
            .header()
            .member()
            .is_some_and(|member| member.as_str() == "NotificationClosed")
        {
            return message.body().deserialize().unwrap();
        }
    }
    panic!("wire stream closed before NotificationClosed");
}
#[test]
fn channel_notify_close_history_and_unknown_presentation() {
    block_on(async {
        let (_directory, paths) = paths();
        let (bus, client, _queue) = NotificationBus::test_fixture(Capabilities {
            body: true,
            ..Default::default()
        })
        .await;
        let proxy = wire_proxy(&client).await;
        assert!(
            proxy
                .call::<_, _, Vec<String>>("GetCapabilities", &())
                .await
                .is_err()
        );
        let p = paths.clone();
        let mut service = NotificationService::open_reserved(&Inline, bus, move || p)
            .await
            .unwrap();
        assert_eq!(
            service.coordinator().unwrap().session_state(),
            SessionState::Unknown
        );
        assert!(!service.coordinator().unwrap().can_present());
        assert!(service.coordinator().unwrap().state().banners_suppressed());
        assert_eq!(
            proxy
                .call::<_, _, Vec<String>>("GetCapabilities", &())
                .await
                .unwrap(),
            ["body"]
        );
        let (hidden, batch) = notify(&mut service, &proxy, "hidden while Unknown", 1).await;
        assert!(
            batch
                .events
                .iter()
                .any(|event| matches!(event, Event::HistoryChanged))
        );
        assert_eq!(service.coordinator().unwrap().state().banners().count(), 0);
        assert_eq!(
            service.coordinator().unwrap().state().history()[0].id,
            hidden
        );
        let (_, stored) = Storage::open(paths.clone()).unwrap();
        assert_eq!(stored[0].summary, "hidden while Unknown");
        assert_eq!(stored[0].id, 0); // reloaded history has no live authority
        let unlocked = service
            .mutate(&Inline, |c| c.set_session(SessionState::Unlocked))
            .await
            .unwrap();
        assert!(unlocked.events.is_empty());
        assert!(unlocked.failure.is_none());
        let (id, _) = notify(&mut service, &proxy, "visible", 2).await;
        assert_eq!(service.coordinator().unwrap().state().banners().count(), 1);
        let mut messages = MessageStream::from(&client);
        let close_body = (id,);
        let call = proxy.call::<_, _, ()>("CloseNotification", &close_body);
        let dispatch = async {
            let command = service.recv_command().await.unwrap();
            service.dispatch(&Inline, command, 3, 3).await.unwrap()
        };
        let (result, batch) = zip(call, dispatch).await;
        result.unwrap();
        assert!(batch.events.contains(&Event::Closed {
            id,
            reason: CloseReason::Revoked
        }));
        assert_eq!(next_closed(&mut messages).await, (id, 3));
        assert!(service.coordinator().unwrap().state().open(id).is_none());
        assert_eq!(service.coordinator().unwrap().state().banners().count(), 0);
        let (_, stored) = Storage::open(paths).unwrap();
        // Source policy: revoked visible banners are not added to history.
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].summary, "hidden while Unknown");
        service.shutdown().await.unwrap();
        assert!(service.coordinator().is_none());
        assert!(service.recv_command().await.is_none());
    });
}
#[test]
fn channel_persistence_error_stops_no_publish_or_signal() {
    block_on(async {
        let (_directory, paths) = paths();
        let (bus, client, _queue) = NotificationBus::test_fixture(Capabilities::default()).await;
        let p = paths.clone();
        let mut service = NotificationService::open_reserved(&Inline, bus, move || p)
            .await
            .unwrap();
        // Install a directory where history must be atomically committed: a
        // deterministic fixture-owned I/O fault, no real user file or permission.
        fs::create_dir(&paths.history).unwrap();
        let proxy = wire_proxy(&client).await;
        let mut messages = MessageStream::from(&client);
        let body = (
            "Fixture",
            0u32,
            "",
            "will fail",
            "",
            Vec::<String>::new(),
            Hints::new(),
            -1i32,
        );
        let call = proxy.call::<_, _, u32>("Notify", &body);
        let dispatch = async {
            let command = service.recv_command().await.unwrap();
            service.dispatch(&Inline, command, 1, 1).await
        };
        let (result, dispatch) = zip(call, dispatch).await;
        assert!(result.is_err());
        assert!(matches!(dispatch, Err(ServiceError::Persistence(_))));
        assert!(service.coordinator().is_none());
        assert!(service.recv_command().await.is_none());
        while let Some(message) = messages.next().await {
            if let Ok(message) = message {
                assert_ne!(message.header().message_type(), zbus::message::Type::Signal);
            }
        }
        assert!(paths.history.is_dir());
        assert!(matches!(
            service.mutate(&Inline, |c| c.tick(2)).await,
            Err(ServiceError::Stopped)
        ));
    });
}
#[test]
fn channel_startup_storage_fault_never_activates() {
    block_on(async {
        let (_directory, paths) = paths();
        fs::write(&paths.history, "{broken").unwrap();
        let (bus, client, _queue) = NotificationBus::test_fixture(Capabilities::default()).await;
        let proxy = wire_proxy(&client).await;
        assert!(
            proxy
                .call::<_, _, Vec<String>>("GetCapabilities", &())
                .await
                .is_err()
        );
        let p = paths.clone();
        assert!(matches!(
            NotificationService::open_reserved(&Inline, bus, move || p).await,
            Err(ServiceError::Persistence(_))
        ));
        assert!(
            proxy
                .call::<_, _, Vec<String>>("GetCapabilities", &())
                .await
                .is_err()
        );
        assert_eq!(fs::read_to_string(paths.history).unwrap(), "{broken");
    });
}

// Fixture executor holds a completed serial job before returning its value;
// dropping the consumer future cannot drop the job-owned D-Bus connection.
struct GatedWorker {
    entered: Sender<()>,
    release: Receiver<()>,
}
impl SerialWorker for GatedWorker {
    fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> impl Future<Output = T> {
        let (send, receive) = async_channel::bounded(1);
        let entered = self.entered.clone();
        let release = self.release.clone();
        std::thread::spawn(move || {
            let value = job();
            entered.send_blocking(()).unwrap();
            release.recv_blocking().unwrap();
            let _ = send.try_send(value);
        });
        async move { receive.recv().await.unwrap() }
    }
}
#[test]
fn cancellation_stops_admission_but_worker_keeps_bus_until_finished() {
    block_on(async {
        let (_directory, paths) = paths();
        let (bus, client, queue) = NotificationBus::test_fixture(Capabilities::default()).await;
        let mut service = NotificationService::open_reserved(&Inline, bus, move || paths)
            .await
            .unwrap();
        let (entered_tx, entered) = async_channel::bounded(1);
        let (release, release_rx) = async_channel::bounded(1);
        let worker = GatedWorker {
            entered: entered_tx,
            release: release_rx,
        };
        let proxy = wire_proxy(&client).await;
        let close_body = (999u32,);
        let mut call = std::pin::pin!(proxy.call::<_, _, ()>("CloseNotification", &close_body));
        {
            let mut pending = std::pin::pin!(service.mutate(&worker, |c| c.tick(0)));
            assert!(poll_once(pending.as_mut()).await.is_none());
            entered.recv().await.unwrap();
            assert!(poll_once(call.as_mut()).await.is_none());
            let deadline = Instant::now() + Duration::from_secs(5);
            while queue.is_empty() {
                assert!(Instant::now() < deadline, "wire request did not enqueue");
                assert!(poll_once(call.as_mut()).await.is_none());
                yield_now().await;
            }
            assert!(!queue.is_closed());
        } // dropping pending mutation closes admission without dropping worker-owned bus
        assert!(queue.is_closed());
        assert!(queue.is_empty());
        assert!(call.await.is_err());
        // Still-connected peer can receive an explicit failed response rather
        // than a closed transport: worker owns connection until release.
        assert!(!client.is_closed());
        assert!(
            proxy
                .call::<_, _, Vec<String>>("GetCapabilities", &())
                .await
                .is_err()
        );
        assert!(service.coordinator().is_none());
        release.send(()).await.unwrap();
        client.closed().await;
        assert!(service.recv_command().await.is_none());
    });
}

#[test]
fn lease_prevents_new_writer_until_cancelled_worker_releases_after_disconnect() {
    block_on(async {
        let (_directory, paths) = paths();
        let (bus, client, _queue) = NotificationBus::test_fixture(Capabilities::default()).await;
        let open_paths = paths.clone();
        let mut service = NotificationService::open_reserved(&Inline, bus, move || open_paths)
            .await
            .unwrap();
        assert!(
            matches!(StorageLease::acquire(&paths), Err(e) if e.kind()==io::ErrorKind::WouldBlock)
        );
        let (entered_tx, entered) = async_channel::bounded(1);
        let (release, release_rx) = async_channel::bounded(1);
        let worker = GatedWorker {
            entered: entered_tx,
            release: release_rx,
        };
        {
            let mut pending = std::pin::pin!(service.mutate(&worker, |c| c.tick(0)));
            assert!(poll_once(pending.as_mut()).await.is_none());
            entered.recv().await.unwrap();
            // Model a daemon epoch loss with the in-process peer, not the
            // user's session. The stopped service must remain fenced by flock.
            client.clone().close().await.unwrap();
        }
        assert!(service.coordinator().is_none());
        assert!(
            matches!(StorageLease::acquire(&paths), Err(e) if e.kind()==io::ErrorKind::WouldBlock)
        );
        let (replacement, _peer, _queue) =
            NotificationBus::test_fixture(Capabilities::default()).await;
        let open_paths = paths.clone();
        assert!(
            matches!(NotificationService::open_reserved(&Inline,replacement,move||open_paths).await,Err(ServiceError::StorageLease(e)) if e.kind()==io::ErrorKind::WouldBlock)
        );
        release.send(()).await.unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match StorageLease::acquire(&paths) {
                Ok(lease) => {
                    drop(lease);
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "worker did not release lease");
                    yield_now().await;
                }
                Err(e) => panic!("unexpected lease error {e}"),
            }
        }
        let (replacement, _peer, _queue) =
            NotificationBus::test_fixture(Capabilities::default()).await;
        let mut replacement =
            NotificationService::open_reserved(&Inline, replacement, move || paths)
                .await
                .unwrap();
        assert_eq!(
            replacement.coordinator().unwrap().session_state(),
            SessionState::Unknown
        );
        replacement.shutdown().await.unwrap();
    });
}

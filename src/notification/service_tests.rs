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

// Source-derived migration fixtures: the legacy compositor starts reading
// history and pruning its cache during construction, independently of name
// registration. Test both storage preservation and exact ownership ordering
// with synthetic paths only. A Channel fixture proves the storage portion;
// the ignored private-daemon fixture proves real D-Bus name arbitration.
#[derive(Debug, PartialEq, Eq)]
struct FileSnapshot {
    bytes: Vec<u8>,
    device: u64,
    inode: u64,
    mode: u32,
    modified_seconds: i64,
    modified_nanoseconds: i64,
}
impl FileSnapshot {
    fn read(path: &std::path::Path) -> Self {
        use std::os::unix::fs::MetadataExt;
        let bytes = fs::read(path).unwrap();
        let metadata = fs::metadata(path).unwrap();
        Self {
            bytes,
            device: metadata.dev(),
            inode: metadata.ino(),
            mode: metadata.mode(),
            modified_seconds: metadata.mtime(),
            modified_nanoseconds: metadata.mtime_nsec(),
        }
    }
}
struct LegacyFixture {
    _directory: TemporaryDirectory,
    paths: StoragePaths,
    cache_sentinel: std::path::PathBuf,
    settings_before: FileSnapshot,
    history_before: FileSnapshot,
    cache_before: FileSnapshot,
}
impl LegacyFixture {
    fn new() -> Self {
        use lawn_toolkit::base::settings::Settings;
        let (directory, paths) = paths();
        let mut settings = Settings::new(paths.settings.clone());
        settings.set_bool("Notifications/DoNotDisturb", true);
        settings.set_value("Preserve/Unrelated", "keep fixture value");
        settings.sync().unwrap();
        fs::write(&paths.history, r#"[{"service":":1.999","summary":"Legacy notification","body":"Saved before migration","appName":"Old app","appIcon":"dialog-information","created":1760000000123,"desktopEntry":"org.example.Old","image":"","id":99,"actions":["default","Open"]}]"#).unwrap();
        fs::create_dir(&paths.images).unwrap();
        // A legacy-style orphan name is intentionally not a valid bitmap.
        // Migration must never inspect or prune it merely by path shape.
        let cache_sentinel = paths
            .images
            .join("00000000-0000-4000-8000-000000000001.png");
        fs::write(&cache_sentinel, b"synthetic legacy orphan cache item").unwrap();
        Self {
            _directory: directory,
            settings_before: FileSnapshot::read(&paths.settings),
            history_before: FileSnapshot::read(&paths.history),
            cache_before: FileSnapshot::read(&cache_sentinel),
            paths,
            cache_sentinel,
        }
    }
    fn lease_path(&self) -> std::path::PathBuf {
        self.paths
            .history
            .with_file_name("notification-history.json.lock")
    }
    fn entries(&self) -> (Vec<std::ffi::OsString>, Vec<std::ffi::OsString>) {
        fn read_entries(path: &std::path::Path) -> Vec<std::ffi::OsString> {
            let mut entries: Vec<_> = fs::read_dir(path)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            entries.sort();
            entries
        }
        (
            read_entries(self._directory.path()),
            read_entries(&self.paths.images),
        )
    }
    fn assert_settings_cache_unchanged(&self) {
        assert_eq!(
            FileSnapshot::read(&self.paths.settings),
            self.settings_before
        );
        assert_eq!(FileSnapshot::read(&self.cache_sentinel), self.cache_before);
        assert_eq!(fs::read_dir(&self.paths.images).unwrap().count(), 1);
    }
    fn assert_pristine(&self) {
        self.assert_settings_cache_unchanged();
        assert_eq!(FileSnapshot::read(&self.paths.history), self.history_before);
    }
}

async fn migration_wire_dnd(
    service: &mut NotificationService,
    client: &Connection,
    destination: &str,
) {
    use crate::notification::dbus::{SETTINGS_PATH, SETTINGS_SERVICE};
    use zbus::zvariant::OwnedValue;
    let properties = Proxy::new(
        client,
        destination,
        SETTINGS_PATH,
        "org.freedesktop.DBus.Properties",
    )
    .await
    .unwrap();
    let body = (SETTINGS_SERVICE, "doNotDisturb");
    let call = properties.call::<_, _, OwnedValue>("Get", &body);
    let dispatch = async {
        let command = service.recv_command().await.unwrap();
        service.dispatch(&Inline, command, 1, 1).await.unwrap()
    };
    let (value, batch) = zip(call, dispatch).await;
    assert!(bool::try_from(value.unwrap()).unwrap());
    assert!(batch.events.is_empty());
    assert!(batch.settings_signals.is_empty());
    assert!(batch.failure.is_none());
}
fn assert_inert_legacy(service: &NotificationService, expected: &[&str]) {
    let coordinator = service.coordinator().unwrap();
    assert_eq!(coordinator.session_state(), SessionState::Unknown);
    assert!(!coordinator.can_present());
    assert!(coordinator.state().banners_suppressed());
    assert_eq!(coordinator.state().banners().count(), 0);
    assert!(coordinator.settings().do_not_disturb);
    let history = coordinator.state().history();
    assert_eq!(
        history
            .iter()
            .map(|row| row.summary.as_str())
            .collect::<Vec<_>>(),
        expected
    );
    assert!(
        history
            .iter()
            .all(|row| row.id == 0 && row.actions.is_empty())
    );
    assert!(coordinator.state().open(99).is_none());
}
async fn append_and_shutdown_migration(
    fixture: &LegacyFixture,
    service: &mut NotificationService,
    client: &Connection,
    notification_destination: &str,
    settings_destination: &str,
) -> (u32, FileSnapshot, FileSnapshot) {
    assert_inert_legacy(service, &["Legacy notification"]);
    fixture.assert_pristine(); // startup did not rewrite or prune legacy storage
    let lease_before = FileSnapshot::read(&fixture.lease_path());
    migration_wire_dnd(service, client, settings_destination).await;
    let proxy = Proxy::new(client, notification_destination, PATH, SERVICE)
        .await
        .unwrap();
    let (id, batch) = notify(service, &proxy, "New notification", 2).await;
    assert!(id > 0);
    assert!(batch.events.contains(&Event::HistoryChanged));
    let coordinator = service.coordinator().unwrap();
    assert_eq!(coordinator.state().banners().count(), 0);
    let history = coordinator.state().history();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].summary, "New notification");
    assert_eq!(history[0].id, id);
    assert_eq!(history[1].summary, "Legacy notification");
    assert_eq!(history[1].id, 0);
    fixture.assert_settings_cache_unchanged();
    service.shutdown().await.unwrap();
    assert!(service.coordinator().is_none());
    assert_eq!(FileSnapshot::read(&fixture.lease_path()), lease_before);
    let history_after = FileSnapshot::read(&fixture.paths.history);
    assert_ne!(history_after.bytes, fixture.history_before.bytes);
    (id, history_after, lease_before)
}
async fn check_reopened_migration(
    fixture: &LegacyFixture,
    service: &mut NotificationService,
    client: &Connection,
    settings_destination: &str,
    old_live_id: u32,
    history_after: &FileSnapshot,
    lease_before: &FileSnapshot,
) {
    assert_inert_legacy(service, &["New notification", "Legacy notification"]);
    assert!(
        service
            .coordinator()
            .unwrap()
            .state()
            .open(old_live_id)
            .is_none()
    );
    migration_wire_dnd(service, client, settings_destination).await;
    fixture.assert_settings_cache_unchanged();
    assert_eq!(&FileSnapshot::read(&fixture.paths.history), history_after);
    assert_eq!(&FileSnapshot::read(&fixture.lease_path()), lease_before);
    service.shutdown().await.unwrap();
    assert_eq!(&FileSnapshot::read(&fixture.paths.history), history_after);
    assert_eq!(&FileSnapshot::read(&fixture.lease_path()), lease_before);
}

#[test]
fn channel_legacy_dnd_history_and_cache_survive_shutdown_reopen() {
    block_on(async {
        let fixture = LegacyFixture::new();
        let (bus, client, _queue) = NotificationBus::test_fixture(Capabilities::default()).await;
        let paths = fixture.paths.clone();
        let mut service = NotificationService::open_reserved(&Inline, bus, move || paths)
            .await
            .unwrap();
        let (id, history, lease) =
            append_and_shutdown_migration(&fixture, &mut service, &client, ":1.60", ":1.60").await;
        let (bus, client, _queue) = NotificationBus::test_fixture(Capabilities::default()).await;
        let paths = fixture.paths.clone();
        let mut service = NotificationService::open_reserved(&Inline, bus, move || paths)
            .await
            .unwrap();
        check_reopened_migration(
            &fixture,
            &mut service,
            &client,
            ":1.60",
            id,
            &history,
            &lease,
        )
        .await;
    });
}

/// Private daemon fixture. The address is exclusively constructed here from a
/// freshly created mode-0700 directory, never from caller environment. No
/// service activation directories or inherited session settings are used.
struct PrivateDaemon {
    child: std::process::Child,
    _directory: tempfile::TempDir,
    address: String,
}
impl PrivateDaemon {
    fn spawn() -> Self {
        use std::{
            io::{BufRead, BufReader},
            os::unix::fs::{FileTypeExt, PermissionsExt},
            process::{Command, Stdio},
            sync::mpsc,
        };
        let directory = tempfile::Builder::new()
            .prefix("lawn-notifications-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        assert_eq!(
            fs::metadata(directory.path()).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let socket = directory.path().join("bus.sock");
        let config = directory.path().join("bus.conf");
        let address = format!("unix:path={}", socket.display());
        // This bus is local to a private directory, has EXTERNAL auth and no
        // activation directories. The permissive policy is fixture-only.
        fs::write(
            &config,
            format!(
                r#"<busconfig>
  <type>session</type>
  <listen>{address}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow user="*"/>
    <allow own="*"/>
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
  </policy>
</busconfig>"#
            ),
        )
        .unwrap();
        let child = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", config.display()))
            .args(["--nofork", "--print-address=1"])
            .env_clear()
            // Even implementation-specific transient directories stay in
            // this fixture; never inherit the desktop's home/runtime paths.
            .env("HOME", directory.path())
            .env("XDG_RUNTIME_DIR", directory.path())
            .env("XDG_CONFIG_HOME", directory.path())
            .env("XDG_DATA_HOME", directory.path())
            .env("XDG_CACHE_HOME", directory.path())
            .env("TMPDIR", directory.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("fixture requires dbus-daemon and AF_UNIX support");
        // Install kill/wait guard before startup handshake can fail.
        let mut fixture = Self {
            child,
            _directory: directory,
            address,
        };
        let stdout = fixture.child.stdout.take().unwrap();
        let (send, receive) = mpsc::sync_channel(1);
        let reader = std::thread::spawn(move || {
            let mut line = String::new();
            let result = BufReader::new(stdout).read_line(&mut line).map(|_| line);
            let _ = send.send(result);
        });
        let printed = receive
            .recv_timeout(Duration::from_secs(5))
            .expect("private daemon readiness timeout")
            .expect("private daemon readiness read");
        reader.join().unwrap();
        let printed = printed.trim();
        assert!(
            printed == fixture.address
                || printed
                    .strip_prefix(&fixture.address)
                    .is_some_and(|suffix| suffix.starts_with(",guid=")),
            "unexpected fixture daemon address: {printed}"
        );
        assert!(
            fs::symlink_metadata(socket)
                .unwrap()
                .file_type()
                .is_socket()
        );
        fixture
    }
    fn builder(&self) -> zbus::connection::Builder<'_> {
        zbus::connection::Builder::address(self.address.as_str()).unwrap()
    }
    async fn connect(&self) -> Connection {
        self.builder().build().await.unwrap()
    }
}
impl Drop for PrivateDaemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
async fn open_private_migration(
    daemon: &PrivateDaemon,
    paths: impl FnOnce() -> StoragePaths + Send + 'static,
) -> Result<NotificationService, ServiceError> {
    // Same ordering as production open: no path resolution/storage work if
    // either name is occupied. Only this test seam permits an explicit bus.
    let bus = NotificationBus::test_connect_with_builder(daemon.builder(), Capabilities::default())
        .await
        .map_err(ServiceError::Bus)?;
    NotificationService::open_reserved(&Inline, bus, paths).await
}
async fn wait_name_unowned(observer: &zbus::fdo::DBusProxy<'_>, name: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while observer
        .name_has_owner(name.try_into().unwrap())
        .await
        .unwrap()
    {
        assert!(
            Instant::now() < deadline,
            "fixture name {name} not released"
        );
        yield_now().await;
    }
}

/// Opt-in acceptance for actual name arbitration. This MUST spawn its own
/// daemon and requires AF_UNIX. Never run against a real desktop session bus.
#[test]
#[ignore = "requires fixture-owned dbus-daemon and AF_UNIX support; no host bus"]
fn isolated_private_daemon_migration_acceptance() {
    use crate::notification::dbus::SETTINGS_SERVICE;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use zbus::fdo::{RequestNameFlags, RequestNameReply};
    let daemon = PrivateDaemon::spawn();
    block_on(async {
        let fixture = LegacyFixture::new();
        let incumbent = daemon.connect().await;
        let observer = zbus::fdo::DBusProxy::new(&incumbent).await.unwrap();
        let incumbent_unique = incumbent.unique_name().unwrap().as_str().to_owned();
        // Test either existing name. First no lock exists; then retain a
        // genuine existing lock inode to prove it is not even rewritten.
        for (held, other) in [(SERVICE, SETTINGS_SERVICE), (SETTINGS_SERVICE, SERVICE)] {
            let existing_lease = (held == SETTINGS_SERVICE).then(|| {
                drop(StorageLease::acquire(&fixture.paths).unwrap());
                FileSnapshot::read(&fixture.lease_path())
            });
            let before_entries = fixture.entries();
            assert_eq!(
                incumbent
                    .request_name_with_flags(
                        held,
                        RequestNameFlags::AllowReplacement | RequestNameFlags::DoNotQueue
                    )
                    .await
                    .unwrap(),
                RequestNameReply::PrimaryOwner
            );
            let calls = Arc::new(AtomicUsize::new(0));
            let record = calls.clone();
            let paths = fixture.paths.clone();
            let refused = open_private_migration(&daemon, move || {
                record.fetch_add(1, Ordering::SeqCst);
                paths
            })
            .await;
            assert!(matches!(
                refused,
                Err(ServiceError::Bus(zbus::Error::NameTaken))
            ));
            assert_eq!(
                calls.load(Ordering::SeqCst),
                0,
                "storage path selected before exclusive ownership"
            );
            assert_eq!(
                observer
                    .get_name_owner(held.try_into().unwrap())
                    .await
                    .unwrap()
                    .as_str(),
                incumbent_unique
            );
            let owners = observer
                .list_queued_owners(held.try_into().unwrap())
                .await
                .unwrap();
            assert!(
                owners
                    .iter()
                    .all(|owner| owner.as_str() == incumbent_unique)
            );
            // If second name was busy, the first must have been rolled back.
            wait_name_unowned(&observer, other).await;
            fixture.assert_pristine();
            assert_eq!(fixture.entries(), before_entries);
            match existing_lease {
                Some(snapshot) => assert_eq!(FileSnapshot::read(&fixture.lease_path()), snapshot),
                None => assert!(!fixture.lease_path().exists()),
            }
            incumbent.release_name(held).await.unwrap();
            wait_name_unowned(&observer, held).await;
        }
        let lease_before = FileSnapshot::read(&fixture.lease_path());
        let client = daemon.connect().await;
        let paths = fixture.paths.clone();
        let mut service = open_private_migration(&daemon, move || paths)
            .await
            .unwrap();
        let owner = observer
            .get_name_owner(SERVICE.try_into().unwrap())
            .await
            .unwrap();
        assert_eq!(
            owner,
            observer
                .get_name_owner(SETTINGS_SERVICE.try_into().unwrap())
                .await
                .unwrap()
        );
        assert_ne!(owner.as_str(), incumbent_unique);
        let (id, history, lease) = append_and_shutdown_migration(
            &fixture,
            &mut service,
            &client,
            SERVICE,
            SETTINGS_SERVICE,
        )
        .await;
        assert_eq!(lease, lease_before);
        wait_name_unowned(&observer, SERVICE).await;
        wait_name_unowned(&observer, SETTINGS_SERVICE).await;
        let paths = fixture.paths.clone();
        let mut service = open_private_migration(&daemon, move || paths)
            .await
            .unwrap();
        let reopened_owner = observer
            .get_name_owner(SERVICE.try_into().unwrap())
            .await
            .unwrap();
        assert_eq!(
            reopened_owner,
            observer
                .get_name_owner(SETTINGS_SERVICE.try_into().unwrap())
                .await
                .unwrap()
        );
        assert_ne!(reopened_owner, owner);
        check_reopened_migration(
            &fixture,
            &mut service,
            &client,
            SETTINGS_SERVICE,
            id,
            &history,
            &lease,
        )
        .await;
        wait_name_unowned(&observer, SERVICE).await;
        wait_name_unowned(&observer, SETTINGS_SERVICE).await;
    });
}

#[test]
fn channel_inline_notify_commits_verified_cache_and_history_before_reply() {
    use crate::notification::cache_image::load_cache_image;
    use zbus::zvariant::{OwnedValue, Value};
    block_on(async {
        let (_directory, paths) = paths();
        let (bus, client, _queue) = NotificationBus::test_fixture(Capabilities {
            body: true,
            ..Default::default()
        })
        .await;
        let proxy = wire_proxy(&client).await;
        let p = paths.clone();
        let mut service = NotificationService::open_reserved(&Inline, bus, move || p)
            .await
            .unwrap();
        let pixels = OwnedValue::try_from(Value::from((
            1i32,
            1i32,
            3i32,
            false,
            8i32,
            3i32,
            vec![11u8, 22, 33],
        )))
        .unwrap();
        let body = (
            "Fixture",
            0u32,
            "",
            "Inline",
            "body",
            Vec::<String>::new(),
            Hints::from([("image-data".into(), pixels)]),
            -1i32,
        );
        let call = proxy.call::<_, _, u32>("Notify", &body);
        let dispatch = async {
            let command = service.recv_command().await.unwrap();
            service.dispatch(&Inline, command, 1, 1).await.unwrap()
        };
        let (id, batch) = zip(call, dispatch).await;
        let id = id.unwrap();
        assert!(batch.events.contains(&Event::HistoryChanged));
        let note = service.coordinator().unwrap().state().open(id).unwrap();
        assert_eq!(note.service, ":1.61");
        assert!(note.app_icon.is_empty());
        let image = std::path::PathBuf::from(&note.image);
        let verified = load_cache_image(&paths.images, &image).unwrap().unwrap();
        assert_eq!(verified.bitmap().pixel(0, 0), 0xff0b1621);
        assert_eq!(Storage::open(paths.clone()).unwrap().1[0].image, note.image);
        assert!(
            service
                .mutate(&Inline, |c| c.set_session(SessionState::Unlocked))
                .await
                .unwrap()
                .failure
                .is_none()
        );
        let generation = service.coordinator().unwrap().state().history_generation();
        let cleared = service
            .mutate(&Inline, move |c| c.clear_history(generation))
            .await
            .unwrap();
        assert!(cleared.events.contains(&Event::HistoryChanged));
        assert!(!image.exists());
        service.shutdown().await.unwrap();
    });
}

async fn notify_inline_for_worker_read(
    service: &mut NotificationService,
    proxy: &Proxy<'_>,
    title: &str,
    ms: u64,
) -> u32 {
    use zbus::zvariant::{OwnedValue, Value};
    let pixels = OwnedValue::try_from(Value::from((
        1i32,
        1i32,
        3i32,
        false,
        8i32,
        3i32,
        vec![11u8, 22, 33],
    )))
    .unwrap();
    let body = (
        "Fixture",
        0u32,
        "",
        title,
        "body",
        Vec::<String>::new(),
        Hints::from([("image-data".into(), pixels)]),
        -1i32,
    );
    let call = proxy.call::<_, _, u32>("Notify", &body);
    let dispatch = async {
        let command = service.recv_command().await.unwrap();
        service
            .dispatch(&Inline, command, ms as i64, ms)
            .await
            .unwrap()
    };
    let (id, batch) = zip(call, dispatch).await;
    assert!(batch.failure.is_none());
    id.unwrap()
}

#[test]
fn channel_serial_image_read_checks_current_pin_and_center_session_without_writes_or_signals() {
    block_on(async {
        let (_directory, paths) = paths();
        let (bus, client, queue) = NotificationBus::test_fixture(Capabilities::default()).await;
        let proxy = wire_proxy(&client).await;
        let p = paths.clone();
        let mut service = NotificationService::open_reserved(&Inline, bus, move || p)
            .await
            .unwrap();
        let history_id = notify_inline_for_worker_read(&mut service, &proxy, "Saved", 1).await;
        let current = service.coordinator().unwrap();
        let history_generation = current.state().history_generation();
        let history_ref = current.state().open(history_id).unwrap().image.clone();
        let history = FileSnapshot::read(&paths.history);
        let cache = FileSnapshot::read(std::path::Path::new(&history_ref));
        let pin = ImageRowPin::History {
            generation: history_generation,
            index: 0,
        };
        assert!(service.load_images(&Inline, pin).await.unwrap().is_none()); // Unknown
        assert!(
            service
                .mutate(&Inline, |c| c.set_session(SessionState::Unlocked))
                .await
                .unwrap()
                .events
                .is_empty()
        );
        assert!(service.load_images(&Inline, pin).await.unwrap().is_none()); // closed center
        assert!(
            service
                .mutate(&Inline, |c| c.set_center_open(true))
                .await
                .unwrap()
                .events
                .is_empty()
        );
        let mut messages = MessageStream::from(&client);
        let loaded = service.load_images(&Inline, pin).await.unwrap().unwrap();
        assert_eq!(loaded.pin, pin);
        assert_eq!(loaded.image_reference, history_ref);
        assert_eq!(loaded.image.unwrap().bitmap().pixel(0, 0), 0xff0b1621);
        assert!(loaded.icon.is_none());
        let stale = ImageRowPin::History {
            generation: history_generation + 1,
            index: 0,
        };
        assert!(service.load_images(&Inline, stale).await.unwrap().is_none());
        let invalid = ImageRowPin::History {
            generation: history_generation,
            index: 1,
        };
        assert!(
            service
                .load_images(&Inline, invalid)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            service.coordinator().unwrap().state().history_generation(),
            history_generation
        );
        assert_eq!(FileSnapshot::read(&paths.history), history);
        assert_eq!(
            FileSnapshot::read(std::path::Path::new(&history_ref)),
            cache
        );
        assert!(queue.is_empty());
        while let Some(Some(message)) = poll_once(messages.next()).await {
            assert_ne!(
                message.unwrap().header().message_type(),
                zbus::message::Type::Signal
            );
        }
        assert!(
            service
                .mutate(&Inline, |c| c.set_center_open(false))
                .await
                .unwrap()
                .events
                .is_empty()
        );
        assert!(service.load_images(&Inline, pin).await.unwrap().is_none());
        let id = notify_inline_for_worker_read(&mut service, &proxy, "Banner", 2).await;
        let generation = service
            .coordinator()
            .unwrap()
            .state()
            .banner_generation(id)
            .unwrap();
        let banner = ImageRowPin::Banner { id, generation };
        let loaded = service.load_images(&Inline, banner).await.unwrap().unwrap();
        assert!(loaded.image.is_some());
        assert_eq!(loaded.pin, banner);
        assert!(
            service
                .load_images(
                    &Inline,
                    ImageRowPin::Banner {
                        id,
                        generation: generation + 1
                    }
                )
                .await
                .unwrap()
                .is_none()
        );
        let locked = service
            .mutate(&Inline, |c| c.set_session(SessionState::Locked))
            .await
            .unwrap();
        assert!(locked.events.contains(&Event::Closed {
            id,
            reason: CloseReason::Expired
        }));
        assert!(
            service
                .load_images(&Inline, banner)
                .await
                .unwrap()
                .is_none()
        );
        let new_history = service.coordinator().unwrap().state().history_generation();
        assert!(
            service
                .load_images(
                    &Inline,
                    ImageRowPin::History {
                        generation: new_history,
                        index: 0
                    }
                )
                .await
                .unwrap()
                .is_none()
        );
        assert!(service.is_connected()); // optional None isn't terminal
        service.shutdown().await.unwrap();
    });
}

#[test]
fn disconnect_after_worker_image_read_cannot_publish_result_or_restore_service() {
    block_on(async {
        let (_directory, paths) = paths();
        let (bus, client, _queue) = NotificationBus::test_fixture(Capabilities::default()).await;
        let proxy = wire_proxy(&client).await;
        let p = paths.clone();
        let mut service = NotificationService::open_reserved(&Inline, bus, move || p)
            .await
            .unwrap();
        let server = service.live.as_ref().unwrap().bus.test_connection();
        assert!(
            service
                .mutate(&Inline, |c| c.set_session(SessionState::Unlocked))
                .await
                .unwrap()
                .events
                .is_empty()
        );
        let id =
            notify_inline_for_worker_read(&mut service, &proxy, "Read then disconnect", 1).await;
        let generation = service
            .coordinator()
            .unwrap()
            .state()
            .banner_generation(id)
            .unwrap();
        let pin = ImageRowPin::Banner { id, generation };
        let image = service
            .coordinator()
            .unwrap()
            .state()
            .open(id)
            .unwrap()
            .image
            .clone();
        let bytes = FileSnapshot::read(std::path::Path::new(&image));
        let (entered_tx, entered) = async_channel::bounded(1);
        let (release, release_rx) = async_channel::bounded(1);
        let worker = GatedWorker {
            entered: entered_tx,
            release: release_rx,
        };
        {
            let mut pending = std::pin::pin!(service.load_images(&worker, pin));
            assert!(poll_once(pending.as_mut()).await.is_none());
            entered.recv().await.unwrap(); // worker produced actual result, foreground not resumed
            assert!(
                matches!(StorageLease::acquire(&paths),Err(e) if e.kind()==io::ErrorKind::WouldBlock)
            );
            server.close().await.unwrap();
            release.send(()).await.unwrap();
            assert!(matches!(pending.await, Err(ServiceError::Disconnected)));
        }
        assert!(service.coordinator().is_none());
        assert!(service.recv_command().await.is_none());
        assert!(matches!(
            service.load_images(&Inline, pin).await,
            Err(ServiceError::Stopped)
        ));
        assert!(StorageLease::acquire(&paths).is_ok());
        assert_eq!(FileSnapshot::read(std::path::Path::new(&image)), bytes);
        assert!(!paths.history.exists());
    });
}

#[test]
fn cancelled_image_read_closes_admission_drops_queued_reply_and_keeps_writer_fence() {
    block_on(async {
        let (_directory, paths) = paths();
        let (bus, client, queue) = NotificationBus::test_fixture(Capabilities::default()).await;
        let proxy = wire_proxy(&client).await;
        let p = paths.clone();
        let mut service = NotificationService::open_reserved(&Inline, bus, move || p)
            .await
            .unwrap();
        assert!(
            service
                .mutate(&Inline, |c| c.set_session(SessionState::Unlocked))
                .await
                .unwrap()
                .events
                .is_empty()
        );
        let id = notify_inline_for_worker_read(&mut service, &proxy, "Cancel read", 1).await;
        let generation = service
            .coordinator()
            .unwrap()
            .state()
            .banner_generation(id)
            .unwrap();
        let image = service
            .coordinator()
            .unwrap()
            .state()
            .open(id)
            .unwrap()
            .image
            .clone();
        let bytes = FileSnapshot::read(std::path::Path::new(&image));
        let pin = ImageRowPin::Banner { id, generation };
        let (entered_tx, entered) = async_channel::bounded(1);
        let (release, release_rx) = async_channel::bounded(1);
        let worker = GatedWorker {
            entered: entered_tx,
            release: release_rx,
        };
        let close_body = (id,);
        let mut call = std::pin::pin!(proxy.call::<_, _, ()>("CloseNotification", &close_body));
        {
            let mut pending = std::pin::pin!(service.load_images(&worker, pin));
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
        }
        assert!(queue.is_closed());
        assert!(queue.is_empty());
        assert!(call.await.is_err());
        assert!(service.coordinator().is_none());
        assert!(
            matches!(StorageLease::acquire(&paths),Err(e) if e.kind()==io::ErrorKind::WouldBlock)
        );
        assert!(matches!(
            service.load_images(&Inline, pin).await,
            Err(ServiceError::Stopped)
        ));
        assert_eq!(FileSnapshot::read(std::path::Path::new(&image)), bytes);
        release.send(()).await.unwrap();
        client.closed().await;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match StorageLease::acquire(&paths) {
                Ok(lease) => {
                    drop(lease);
                    break;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    assert!(
                        Instant::now() < deadline,
                        "read worker did not release writer fence"
                    );
                    yield_now().await;
                }
                Err(error) => panic!("unexpected lease error {error}"),
            }
        }
        assert_eq!(FileSnapshot::read(std::path::Path::new(&image)), bytes);
        assert!(!paths.history.exists());
        assert!(service.recv_command().await.is_none());
    });
}

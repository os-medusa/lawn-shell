// SPDX-License-Identifier: GPL-3.0-only
// Source-derived portions: Copyright 2026 Reion Wong <reionwong@gmail.com>
// See LICENSES/Cutefish-BSD-3-Clause.txt for the original BSD license.
//! Internal notification wire adapter, source-derived from Lawn Compositor
//! notification_server.rs and notifications.rs (3b2dad0c). The foreground
//! shell owns all mutable application state; no UI objects cross D-Bus threads.
use super::{
    image_wire::{has_inline_image_hint, take_inline_image},
    model::{Event, Notification, simple_theme_name},
    storage::ImageHint,
};
use async_channel::{Receiver, Sender, TrySendError};
#[cfg(all(
    feature = "gui",
    feature = "native-frame-presentation",
    feature = "native-output-inventory"
))]
use std::sync::Weak;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use zbus::{
    Connection,
    connection::Builder,
    fdo::{Error, RequestNameFlags, RequestNameReply, Result},
    message::Header,
    zvariant::{OwnedValue, Str},
};

pub const SERVICE: &str = "org.freedesktop.Notifications";
pub const PATH: &str = "/org/freedesktop/Notifications";
pub const SETTINGS_SERVICE: &str = "org.cutefish.Notification";
pub const SETTINGS_PATH: &str = "/Notification";
/// Limit pending foreground operations, including settings traffic.
pub const QUEUE_CAPACITY: usize = 64;
pub const MAX_TEXT_BYTES: usize = 64 * 1024;
pub const MAX_ACTION_STRINGS: usize = 128;
pub const MAX_HINTS: usize = 128;
pub type Hints = HashMap<String, OwnedValue>;
pub type Reply<T> = Sender<Result<T>>;

/// Only the actually provided optional features are advertised, not the
/// upstream server's whole capability list.
#[derive(Clone, Copy, Debug, Default)]
pub struct Capabilities {
    pub body: bool,
    pub actions: bool,
    pub persistence: bool,
    pub body_markup: bool,
    pub body_hyperlinks: bool,
    pub icon_static: bool,
}
impl Capabilities {
    fn names(self) -> Vec<String> {
        [
            (self.body, "body"),
            (self.actions, "actions"),
            (self.persistence, "persistence"),
            (self.body_markup, "body-markup"),
            (self.body_hyperlinks, "body-hyperlinks"),
            (self.icon_static, "icon-static"),
        ]
        .into_iter()
        .filter(|(enabled, _)| *enabled)
        .map(|(_, name)| name.into())
        .collect()
    }
}

#[derive(Debug)]
pub struct ApplicationInfo {
    pub key: String,
    pub name: String,
    pub icon: String,
    pub mode: i32,
}
impl ApplicationInfo {
    fn into_wire(self) -> Hints {
        HashMap::from([
            ("key".into(), OwnedValue::from(Str::from(self.key))),
            ("name".into(), OwnedValue::from(Str::from(self.name))),
            ("icon".into(), OwnedValue::from(Str::from(self.icon))),
            ("mode".into(), OwnedValue::from(self.mode)),
        ])
    }
}

/// Single queue, consumed only by the UI/event loop. Replies are exactly once
/// and must be delivered after applying the foreground mutation (if any).
/// Dropping any pending command closes its one-shot reply.
pub enum Command {
    Notify {
        notification: Box<Notification>,
        /// Decoded once, at most 1 MiB of retained pixels; no path access.
        inline_image: Option<Box<ImageHint>>,
        replaces_id: u32,
        reply: Reply<u32>,
    },
    Close {
        sender: String,
        id: u32,
        reply: Reply<()>,
    },
    GetDoNotDisturb {
        reply: Reply<bool>,
    },
    SetDoNotDisturb {
        enabled: bool,
        reply: Reply<()>,
    },
    Applications {
        reply: Reply<Vec<ApplicationInfo>>,
    },
    SetApplicationMode {
        key: String,
        mode: i32,
        reply: Reply<()>,
    },
}

struct WireRequest {
    app_name: String,
    replaces_id: u32,
    app_icon: String,
    summary: String,
    body: String,
    actions: Vec<String>,
    hints: Hints,
    expire_timeout: i32,
}
fn unavailable() -> Error {
    Error::Failed("Notification service unavailable".into())
}
fn too_large() -> Error {
    Error::LimitsExceeded("Notification exceeds message limits".into())
}
fn trusted_sender(header: &Header<'_>) -> Result<String> {
    header
        .sender()
        .map(ToString::to_string)
        .ok_or(Error::AccessDenied("Missing D-Bus sender".into()))
}
fn string_hint(hints: &Hints, key: &str) -> String {
    hints
        .get(key)
        .and_then(|v| <&str>::try_from(v).ok())
        .unwrap_or_default()
        .into()
}
// Source notification_server.rs uses a non-path image hint as the app icon
// only when no inline image alias was supplied and appIcon is empty. Retain
// plain theme names only; a malformed present primary hint never selects an
// alternate nonempty name, and no path is read or decoded.
fn theme_icon_hint(hints: &Hints) -> Option<&str> {
    let name = match hints.get("image-path") {
        Some(value) => <&str>::try_from(value).ok()?,
        None => "",
    };
    let name = if name.is_empty() {
        <&str>::try_from(hints.get("image_path")?).ok()?
    } else {
        name
    };
    simple_theme_name(name).then_some(name)
}
fn int_hint(hints: &Hints, key: &str, fallback: i32) -> i32 {
    let Some(v) = hints.get(key) else {
        return fallback;
    };
    macro_rules! checked { ($($t:ty),+) => {$(if let Ok(n) = <$t>::try_from(v) { return i32::from(n); })+} }
    checked!(u8, i16, u16, i32, bool);
    if let Ok(n) = u32::try_from(v) {
        return i32::try_from(n).unwrap_or(fallback);
    }
    if let Ok(n) = i64::try_from(v) {
        return i32::try_from(n).unwrap_or(fallback);
    }
    if let Ok(n) = u64::try_from(v) {
        return i32::try_from(n).unwrap_or(fallback);
    }
    if let Ok(s) = <&str>::try_from(v) {
        return s.parse().unwrap_or(fallback);
    }
    fallback
}
// The pinned compositor accepts doubles for its non-standard progress hint.
// Keep this tolerance specific to progress: urgency must not acquire a new
// malformed-double path to the critical/DND-bypass level.
fn progress_hint(hints: &Hints) -> i32 {
    if let Some(value) = hints
        .get("value")
        .and_then(|value| f64::try_from(value).ok())
    {
        let integral = value.trunc();
        if integral.is_finite() && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&integral) {
            return integral as i32;
        }
        return -1;
    }
    int_hint(hints, "value", -1)
}
impl WireRequest {
    fn parse(mut self, sender: String) -> Result<(Notification, u32, Option<Box<ImageHint>>)> {
        // The service sender is obtained from D-Bus's authenticated message
        // header only. No application-supplied hint can override it.
        if !sender.starts_with(':') {
            return Err(Error::AccessDenied("Missing unique sender".into()));
        }
        // Count all input hints/actions before removing any inline aliases.
        if self.hints.len() > MAX_HINTS || self.actions.len() > MAX_ACTION_STRINGS {
            return Err(too_large());
        }
        let desktop_entry = string_hint(&self.hints, "desktop-entry");
        // Never treat client app-icon or image-path hints as local file paths.
        // Inline tuples are bounded data only, not read or saved by this bridge.
        let app_icon = if self.app_icon.is_empty() && !has_inline_image_hint(&self.hints) {
            theme_icon_hint(&self.hints).unwrap_or_default().to_owned()
        } else if self.app_icon.contains(['/', '\\']) || self.app_icon.starts_with("file:") {
            String::new()
        } else {
            self.app_icon
        };
        if [
            &self.app_name,
            &app_icon,
            &self.summary,
            &self.body,
            &desktop_entry,
        ]
        .into_iter()
        .map(String::len)
        .chain(self.actions.iter().map(String::len))
        .try_fold(0usize, usize::checked_add)
        .is_none_or(|n| n > MAX_TEXT_BYTES)
        {
            return Err(too_large());
        }
        self.actions.truncate(self.actions.len() / 2 * 2);
        // Consumes all aliases and drops malformed/oversized tuples. No raw
        // values or alternate image hints are retained by the bounded queue.
        let inline_image = take_inline_image(&mut self.hints).map(Box::new);
        Ok((
            Notification {
                service: sender,
                app_name: self.app_name,
                app_icon,
                summary: self.summary,
                body: self.body,
                desktop_entry,
                actions: self.actions,
                timeout: self.expire_timeout,
                urgency: match int_hint(&self.hints, "urgency", 1) {
                    n @ 0..=2 => n,
                    _ => 1,
                },
                value: progress_hint(&self.hints),
                ..Default::default()
            },
            self.replaces_id,
            inline_image,
        ))
    }
}

#[derive(Clone)]
struct WireServer {
    sender: Sender<Command>,
    ready: Arc<AtomicBool>,
    capabilities: Capabilities,
}
impl WireServer {
    fn require_ready(&self) -> Result<()> {
        if self.ready.load(Ordering::Acquire) && !self.sender.is_closed() {
            Ok(())
        } else {
            Err(unavailable())
        }
    }
    fn enqueue(&self, command: Command) -> Result<()> {
        self.require_ready()?;
        self.sender.try_send(command).map_err(|e| match e {
            TrySendError::Full(_) => Error::LimitsExceeded("Notification queue is full".into()),
            TrySendError::Closed(_) => unavailable(),
        })
    }
    async fn call<T>(&self, make: impl FnOnce(Reply<T>) -> Command) -> Result<T> {
        let (reply, receive) = async_channel::bounded(1);
        self.enqueue(make(reply))?;
        receive.recv().await.map_err(|_| unavailable())?
    }
}
#[zbus::interface(name = "org.freedesktop.Notifications")]
impl WireServer {
    #[zbus(name = "Notify", out_args("id"))]
    #[allow(clippy::too_many_arguments)]
    async fn notify(
        &self,
        #[zbus(header)] header: Header<'_>,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: Hints,
        expire_timeout: i32,
    ) -> Result<u32> {
        // Avoid image extraction before readiness; enqueue checks again in
        // case the service stops while parsing the already-decoded message.
        self.require_ready()?;
        let (notification, replaces_id, inline_image) = WireRequest {
            app_name,
            replaces_id,
            app_icon,
            summary,
            body,
            actions,
            hints,
            expire_timeout,
        }
        .parse(trusted_sender(&header)?)?;
        self.call(|reply| Command::Notify {
            notification: Box::new(notification),
            inline_image,
            replaces_id,
            reply,
        })
        .await
    }
    #[zbus(name = "CloseNotification")]
    async fn close_notification(&self, #[zbus(header)] header: Header<'_>, id: u32) -> Result<()> {
        let sender = trusted_sender(&header)?;
        self.call(|reply| Command::Close { sender, id, reply })
            .await
    }
    #[zbus(name = "GetCapabilities", out_args("capabilities"))]
    fn get_capabilities(&self) -> Result<Vec<String>> {
        self.require_ready()?;
        Ok(self.capabilities.names())
    }
    #[zbus(
        name = "GetServerInformation",
        out_args("name", "vendor", "version", "spec_version")
    )]
    fn get_server_information(&self) -> Result<(&str, &str, &str, &str)> {
        self.require_ready()?;
        Ok(("Lawn Shell", "Lawn", env!("CARGO_PKG_VERSION"), "1.2"))
    }
    #[zbus(signal, name = "ActionInvoked")]
    async fn action_invoked(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        id: u32,
        action_key: &str,
    ) -> zbus::Result<()>;
    #[zbus(signal, name = "NotificationClosed")]
    async fn notification_closed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        id: u32,
        reason: u32,
    ) -> zbus::Result<()>;
}
struct WireSettings(WireServer);
#[zbus::interface(name = "org.cutefish.Notification")]
impl WireSettings {
    #[zbus(name = "setDoNotDisturb")]
    async fn set_do_not_disturb(&self, enabled: bool) -> Result<()> {
        self.0
            .call(|reply| Command::SetDoNotDisturb { enabled, reply })
            .await
    }
    #[zbus(name = "applications")]
    async fn applications(&self) -> Result<Vec<Hints>> {
        let apps: Vec<ApplicationInfo> =
            self.0.call(|reply| Command::Applications { reply }).await?;
        Ok(apps.into_iter().map(ApplicationInfo::into_wire).collect())
    }
    #[zbus(name = "setApplicationMode")]
    async fn set_application_mode(&self, key: String, mode: i32) -> Result<()> {
        if key.len() > MAX_TEXT_BYTES {
            return Err(too_large());
        }
        self.0
            .call(|reply| Command::SetApplicationMode { key, mode, reply })
            .await
    }
    #[zbus(property(emits_changed_signal = "false"), name = "doNotDisturb")]
    async fn do_not_disturb(&self) -> Result<bool> {
        self.0
            .call(|reply| Command::GetDoNotDisturb { reply })
            .await
    }
    #[zbus(signal, name = "doNotDisturbChanged")]
    async fn disturb_changed_signal(
        emitter: &zbus::object_server::SignalEmitter<'_>,
    ) -> zbus::Result<()>;
    #[zbus(signal, name = "applicationsChanged")]
    async fn applications_changed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
    ) -> zbus::Result<()>;
}
struct Inbox {
    #[cfg(all(
        feature = "gui",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    sender: Sender<Command>,
    receiver: Receiver<Command>,
    ready: Arc<AtomicBool>,
}
impl Inbox {
    fn activate(&self) {
        self.ready.store(true, Ordering::Release);
    }
    fn deactivate(&self) {
        stop_admission(&self.receiver, &self.ready);
    }
}
fn stop_admission(receiver: &Receiver<Command>, ready: &AtomicBool) {
    ready.store(false, Ordering::Release);
    receiver.close();
    while receiver.try_recv().is_ok() {}
}

/// The serial runner transfers the live bus into the storage job. On
/// cancellation this guard stops admission immediately without dropping the
/// worker's connection before its storage work finishes. Daemon-side name
/// loss is independent; the service also retains a storage lease.
pub(super) struct AdmissionGuard {
    receiver: Receiver<Command>,
    ready: Arc<AtomicBool>,
    armed: bool,
}
impl AdmissionGuard {
    pub(super) fn disarm(mut self) {
        self.armed = false;
    }
}
impl Drop for AdmissionGuard {
    fn drop(&mut self) {
        if self.armed {
            stop_admission(&self.receiver, &self.ready);
        }
    }
}
impl Drop for Inbox {
    fn drop(&mut self) {
        self.deactivate();
    }
}
fn bridge(capabilities: Capabilities) -> (WireServer, Inbox) {
    let (sender, receiver) = async_channel::bounded(QUEUE_CAPACITY);
    let ready = Arc::new(AtomicBool::new(false));
    (
        WireServer {
            #[cfg(all(
                feature = "gui",
                feature = "native-frame-presentation",
                feature = "native-output-inventory"
            ))]
            sender: sender.clone(),
            #[cfg(not(all(
                feature = "gui",
                feature = "native-frame-presentation",
                feature = "native-output-inventory"
            )))]
            sender,
            ready: ready.clone(),
            capabilities,
        },
        Inbox {
            #[cfg(all(
                feature = "gui",
                feature = "native-frame-presentation",
                feature = "native-output-inventory"
            ))]
            sender,
            receiver,
            ready,
        },
    )
}

/// Synchronous stop and actual transport liveness of the one service.
/// This weak observation cannot retain a service name or a writer lease.
#[cfg(all(
    feature = "gui",
    feature = "native-frame-presentation",
    feature = "native-output-inventory"
))]
#[derive(Clone)]
pub(crate) struct NotificationStop {
    connection: Weak<Connection>,
    receiver: Receiver<Command>,
    ready: Arc<AtomicBool>,
    retired: Receiver<()>,
}
#[cfg(all(
    feature = "gui",
    feature = "native-frame-presentation",
    feature = "native-output-inventory"
))]
impl NotificationStop {
    pub(crate) fn stop(&self) {
        stop_admission(&self.receiver, &self.ready);
    }
    fn connected(&self) -> bool {
        !self.receiver.is_closed() && self.connection.upgrade().is_some_and(|c| !c.is_closed())
    }
    pub(crate) fn is_current(&self) -> bool {
        self.connected() && self.ready.load(Ordering::Acquire)
    }
    pub(crate) async fn retired(&self) {
        if self.is_current() {
            let _ = self.retired.recv().await;
        }
    }
}

/// Owns one fresh session-bus connection and *both* legacy names. Call before
/// loading shared history/settings; activation is deliberately separate. On
/// ownership conflict the whole connection closes without requesting replacement.
pub struct NotificationBus {
    connection: Arc<Connection>,
    inbox: Inbox,
    #[cfg(all(
        feature = "gui",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    retired: Receiver<()>,
    #[cfg(all(
        feature = "gui",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    _retirement: zbus::Task<()>,
}
impl NotificationBus {
    fn from_connection(connection: Connection, inbox: Inbox) -> Self {
        #[cfg(all(
            feature = "gui",
            feature = "native-frame-presentation",
            feature = "native-output-inventory"
        ))]
        let (retired, retirement) = {
            let (ended, retired) = async_channel::bounded(1);
            let observed = connection.clone();
            let closed = inbox.sender.clone();
            // Existing transport executor, no second service or polling.
            let retirement = connection.executor().spawn(
                async move {
                    futures_lite::future::race(observed.closed(), closed.closed()).await;
                    ended.close();
                },
                "notification lifetime",
            );
            (retired, retirement)
        };
        Self {
            connection: Arc::new(connection),
            inbox,
            #[cfg(all(
                feature = "gui",
                feature = "native-frame-presentation",
                feature = "native-output-inventory"
            ))]
            retired,
            #[cfg(all(
                feature = "gui",
                feature = "native-frame-presentation",
                feature = "native-output-inventory"
            ))]
            _retirement: retirement,
        }
    }
    pub async fn connect(capabilities: Capabilities) -> zbus::Result<Self> {
        Self::connect_with_builder(Builder::session()?, capabilities).await
    }
    async fn connect_with_builder(
        builder: Builder<'_>,
        capabilities: Capabilities,
    ) -> zbus::Result<Self> {
        let (wire, inbox) = bridge(capabilities);
        let connection = builder
            .serve_at(PATH, wire.clone())?
            .serve_at(SETTINGS_PATH, WireSettings(wire))?
            .build()
            .await?;
        for name in [SERVICE, SETTINGS_SERVICE] {
            // zbus's default flags permit replacement: always use this explicit
            // singleton flag. Do not register with Builder::name().
            match connection
                .request_name_with_flags(name, RequestNameFlags::DoNotQueue.into())
                .await
            {
                Ok(RequestNameReply::PrimaryOwner) => (),
                Ok(_) => {
                    let _ = connection.close().await;
                    return Err(zbus::Error::NameTaken);
                }
                Err(error) => {
                    let _ = connection.close().await;
                    return Err(error);
                }
            }
        }
        Ok(Self::from_connection(connection, inbox))
    }
    /// Test-only seam for a fixture-owned private daemon. Production startup
    /// always constructs the session builder itself.
    #[cfg(all(test, feature = "dbus-tests"))]
    pub(super) async fn test_connect_with_builder(
        builder: Builder<'_>,
        capabilities: Capabilities,
    ) -> zbus::Result<Self> {
        Self::connect_with_builder(builder, capabilities).await
    }
    pub fn activate(&self) -> zbus::Result<()> {
        if self.connection.is_closed() || self.inbox.receiver.is_closed() {
            return Err(zbus::Error::Failure("Notification bus disconnected".into()));
        }
        self.inbox.activate();
        Ok(())
    }
    pub(super) fn admission_guard(&self) -> AdmissionGuard {
        AdmissionGuard {
            receiver: self.inbox.receiver.clone(),
            ready: self.inbox.ready.clone(),
            armed: true,
        }
    }
    /// Fixture-only connection clone to force the exact worker-owned peer to
    /// disconnect after a job completes but before its foreground resume.
    #[cfg(all(test, feature = "dbus-tests"))]
    pub(super) fn test_connection(&self) -> Connection {
        self.connection.as_ref().clone()
    }
    #[cfg(all(test, feature = "dbus-tests"))]
    pub(super) async fn test_fixture(
        capabilities: Capabilities,
    ) -> (Self, Connection, Receiver<Command>) {
        Self::test_fixture_executor(capabilities, true).await
    }

    #[cfg(all(test, feature = "dbus-tests"))]
    pub(super) async fn test_fixture_executor(
        capabilities: Capabilities,
        threaded: bool,
    ) -> (Self, Connection, Receiver<Command>) {
        use zbus::{Guid, connection::socket::Channel};
        let (wire, inbox) = bridge(capabilities);
        let probe = inbox.receiver.clone();
        let (a, b) = Channel::pair();
        let guid = Guid::generate();
        let connection = Builder::authenticated_socket(a, guid.clone())
            .unwrap()
            .internal_executor(threaded)
            .p2p()
            .unique_name(":1.60")
            .unwrap()
            .serve_at(PATH, wire.clone())
            .unwrap()
            .serve_at(SETTINGS_PATH, WireSettings(wire))
            .unwrap()
            .build()
            .await
            .unwrap();
        let peer = Builder::authenticated_socket(b, guid)
            .unwrap()
            .internal_executor(threaded)
            .p2p()
            .unique_name(":1.61")
            .unwrap()
            .build()
            .await
            .unwrap();
        (Self::from_connection(connection, inbox), peer, probe)
    }
    pub fn is_connected(&self) -> bool {
        !self.connection.is_closed() && !self.inbox.receiver.is_closed()
    }
    fn can_receive_commands(&self) -> bool {
        if !self.is_connected() {
            self.inbox.deactivate();
            return false;
        }
        self.inbox.ready.load(Ordering::Acquire)
    }
    /// Call at most QUEUE_CAPACITY times per UI tick; bounded queue preserves
    /// event-loop fairness. A closed connection invalidates pending commands.
    pub fn try_command(&self) -> Option<Command> {
        if !self.can_receive_commands() {
            return None;
        }
        let command = self.inbox.receiver.try_recv().ok()?;
        self.can_receive_commands().then_some(command)
    }
    #[cfg(all(
        feature = "gui",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(super) fn stop_handle(&self) -> NotificationStop {
        NotificationStop {
            connection: Arc::downgrade(&self.connection),
            receiver: self.inbox.receiver.clone(),
            ready: self.inbox.ready.clone(),
            retired: self.retired.clone(),
        }
    }

    /// Wait for work without polling. The single foreground consumer may
    /// race this future with its timer; cancellation before readiness does
    /// not dequeue a command. Once a command is received, no further await
    /// can strand it. Disconnection/deactivation wakes the wait and rejects
    /// queued work; periodic UI heartbeats remain useful for other state.
    pub async fn recv_command(&self) -> Option<Command> {
        if !self.can_receive_commands() {
            return None;
        }
        let command =
            futures_lite::future::race(async { self.inbox.receiver.recv().await.ok() }, async {
                self.connection.closed().await;
                None
            })
            .await;
        // Even if the receive and disconnect become ready together, a stale
        // command must not escape into the foreground application state.
        if !self.can_receive_commands() {
            return None;
        }
        command
    }
    /// Emit after applying the state transition, in the same ordered UI event
    /// batch. Never signal historical rows or a guessed/replayed action.
    pub async fn emit_event(&self, event: &Event) -> zbus::Result<()> {
        if !self.inbox.ready.load(Ordering::Acquire) {
            return Err(zbus::Error::Failure("Notification bus not active".into()));
        }
        if !self.is_connected() {
            self.inbox.deactivate();
            return Err(zbus::Error::Failure("Notification bus disconnected".into()));
        }
        let result = match event {
            Event::Closed { id, reason } => {
                self.connection
                    .emit_signal(
                        None::<&str>,
                        PATH,
                        SERVICE,
                        "NotificationClosed",
                        &(*id, *reason as u32),
                    )
                    .await
            }
            Event::ActionInvoked { id, key } => {
                self.connection
                    .emit_signal(None::<&str>, PATH, SERVICE, "ActionInvoked", &(*id, key))
                    .await
            }
            _ => Ok(()),
        };
        if result.is_err() {
            self.inbox.deactivate();
        }
        result
    }
    pub async fn emit_settings_changed(&self, event: SettingsSignal) -> zbus::Result<()> {
        if !self.inbox.ready.load(Ordering::Acquire) {
            return Err(zbus::Error::Failure("Notification bus not active".into()));
        }
        let member = match event {
            SettingsSignal::DoNotDisturb => "doNotDisturbChanged",
            SettingsSignal::Applications => "applicationsChanged",
        };
        if !self.is_connected() {
            self.inbox.deactivate();
            return Err(zbus::Error::Failure("Notification bus disconnected".into()));
        }
        let result = self
            .connection
            .emit_signal(None::<&str>, SETTINGS_PATH, SETTINGS_SERVICE, member, &())
            .await;
        if result.is_err() {
            self.inbox.deactivate();
        }
        result
    }
    pub async fn shutdown(self) -> zbus::Result<()> {
        self.inbox.deactivate();
        self.connection.as_ref().clone().close().await
    }
}
#[derive(Clone, Copy, Debug)]
pub enum SettingsSignal {
    DoNotDisturb,
    Applications,
}

#[cfg(test)]
#[path = "dbus_tests.rs"]
mod tests;

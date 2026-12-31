// SPDX-License-Identifier: GPL-3.0-only
// Historical source notice (Lawn Compositor SOURCE-NOTICES.txt):
// Copyright 2026 Reion Wong <reionwong@gmail.com>
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file. Original terms: LICENSES/Cutefish-BSD-3-Clause.txt.
//! Existing Cutefish OSD wire interface from pinned compositor osd.rs.
//! The shell's shared runtime supplies its connection and level authority.
//! Nothing here reads devices, creates a session connection, or invokes input.
use super::model::Control;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use zbus::{
    Connection,
    fdo::{Error, RequestNameFlags, RequestNameReply},
};

pub const SERVICE: &str = "org.cutefish.Osd";
pub const PATH: &str = "/Osd";
const QUEUE_CAPACITY: usize = 64;

pub struct Command {
    pub control: Control,
    pub reply: async_channel::Sender<Result<(), Error>>,
}
struct Wire {
    active: Arc<AtomicBool>,
    sender: async_channel::Sender<Command>,
}
struct Inbox {
    active: Arc<AtomicBool>,
    receiver: async_channel::Receiver<Command>,
}
fn bridge() -> (Wire, Inbox) {
    let active = Arc::new(AtomicBool::new(false));
    let (sender, receiver) = async_channel::bounded(QUEUE_CAPACITY);
    (
        Wire {
            active: active.clone(),
            sender,
        },
        Inbox { active, receiver },
    )
}
impl Wire {
    fn enqueue(&self, command: Command) -> Result<(), Error> {
        if !self.active.load(Ordering::Acquire) {
            return Err(Error::Failed("OSD level authority unavailable".into()));
        }
        self.sender.try_send(command).map_err(|e| match e {
            async_channel::TrySendError::Full(_) => {
                Error::LimitsExceeded("OSD command queue full".into())
            }
            async_channel::TrySendError::Closed(_) => Error::Failed("OSD unavailable".into()),
        })
    }
    async fn dispatch(&self, control: Control) -> Result<(), Error> {
        let (reply, receive) = async_channel::bounded(1);
        self.enqueue(Command { control, reply })?;
        receive
            .recv()
            .await
            .map_err(|_| Error::Failed("OSD command not confirmed".into()))?
    }
}
#[zbus::interface(name = "org.cutefish.Osd")]
impl Wire {
    #[zbus(name = "volumeDown")]
    async fn volume_down(&self) -> Result<(), Error> {
        self.dispatch(Control::VolumeDown).await
    }
    #[zbus(name = "volumeUp")]
    async fn volume_up(&self) -> Result<(), Error> {
        self.dispatch(Control::VolumeUp).await
    }
    #[zbus(name = "toggleMute")]
    async fn toggle_mute(&self) -> Result<(), Error> {
        self.dispatch(Control::ToggleMute).await
    }
    #[zbus(name = "toggleMicrophoneMute")]
    async fn toggle_microphone_mute(&self) -> Result<(), Error> {
        self.dispatch(Control::ToggleMicrophoneMute).await
    }
    #[zbus(name = "brightnessDown")]
    async fn brightness_down(&self) -> Result<(), Error> {
        self.dispatch(Control::BrightnessDown).await
    }
    #[zbus(name = "brightnessUp")]
    async fn brightness_up(&self) -> Result<(), Error> {
        self.dispatch(Control::BrightnessUp).await
    }
    #[zbus(name = "keyboardBrightnessDown")]
    async fn keyboard_brightness_down(&self) -> Result<(), Error> {
        self.dispatch(Control::KeyboardBrightnessDown).await
    }
    #[zbus(name = "keyboardBrightnessUp")]
    async fn keyboard_brightness_up(&self) -> Result<(), Error> {
        self.dispatch(Control::KeyboardBrightnessUp).await
    }
}
impl Inbox {
    fn activate(&self) {
        if !self.receiver.is_closed() {
            self.active.store(true, Ordering::Release);
        }
    }
    fn deactivate(&self) {
        self.active.store(false, Ordering::Release);
        self.receiver.close();
        while self.receiver.try_recv().is_ok() {}
    }
}
impl Drop for Inbox {
    fn drop(&mut self) {
        self.deactivate();
    }
}
/// Lease on only this interface/name, not on the shared D-Bus connection.
/// The runtime must run registration and shutdown to completion. Cancellation
/// during ownership negotiation is ambiguous; recover the shared connection
/// rather than assuming the registration or release succeeded.
pub struct OsdBus {
    connection: Connection,
    inbox: Inbox,
}
impl OsdBus {
    async fn register_object(connection: &Connection) -> zbus::Result<Self> {
        let (wire, inbox) = bridge();
        if !connection.object_server().at(PATH, wire).await? {
            return Err(zbus::Error::NameTaken);
        }
        Ok(Self {
            connection: connection.clone(),
            inbox,
        })
    }
    /// Synthetic in-process Channel fixture only; deliberately publishes
    /// just the object, not a daemon well-known name. Cross-module tests
    /// can exercise the actual serial consumer, never production activation.
    #[cfg(all(test, feature = "dbus-tests"))]
    pub(crate) async fn register_for_private_peer(connection: &Connection) -> zbus::Result<Self> {
        Self::register_object(connection).await
    }
    pub async fn register(connection: &Connection) -> zbus::Result<Self> {
        let bus = Self::register_object(connection).await?;
        let result = connection
            .request_name_with_flags(SERVICE, RequestNameFlags::DoNotQueue.into())
            .await;
        match result {
            Ok(RequestNameReply::PrimaryOwner) => Ok(bus),
            other => {
                bus.remove_object().await?;
                Err(other.err().unwrap_or(zbus::Error::NameTaken))
            }
        }
    }
    /// Activate only after the trusted level owner and serial session gate
    /// are available. A successful command reply means submission accepted,
    /// not confirmation of a hardware state change.
    pub fn activate(&self) -> Result<(), Error> {
        if self.connection.is_closed() || self.inbox.receiver.is_closed() {
            return Err(Error::Failed("OSD connection closed".into()));
        }
        self.inbox.activate();
        Ok(())
    }
    pub fn deactivate(&self) {
        self.inbox.deactivate();
    }
    pub(super) fn is_active(&self) -> bool {
        !self.connection.is_closed()
            && !self.inbox.receiver.is_closed()
            && self.inbox.active.load(Ordering::Acquire)
    }
    pub fn try_command(&self) -> Option<Command> {
        if self.connection.is_closed() || !self.inbox.active.load(Ordering::Acquire) {
            return None;
        }
        let command = self.inbox.receiver.try_recv().ok()?;
        (!self.connection.is_closed() && self.inbox.active.load(Ordering::Acquire))
            .then_some(command)
    }
    pub async fn recv_command(&self) -> Option<Command> {
        if self.connection.is_closed() || !self.inbox.active.load(Ordering::Acquire) {
            return None;
        }
        let receive = async { self.inbox.receiver.recv().await.ok() };
        let closed = async {
            self.connection.closed().await;
            None
        };
        let result = futures_lite::future::race(receive, closed).await;
        if self.connection.is_closed() || !self.inbox.active.load(Ordering::Acquire) {
            None
        } else {
            result
        }
    }
    async fn remove_object(&self) -> zbus::Result<()> {
        self.inbox.deactivate();
        self.connection
            .object_server()
            .remove::<Wire, _>(PATH)
            .await?;
        Ok(())
    }
    /// The serial host rechecks current authority after dequeue, before owner
    /// submission and reply; a held command is not revoked by draining alone.
    pub async fn shutdown(self) -> zbus::Result<()> {
        self.remove_object().await?;
        if !self.connection.release_name(SERVICE).await? {
            return Err(zbus::Error::NameTaken);
        }
        Ok(())
    }
}
#[cfg(test)]
#[path = "dbus_tests.rs"]
mod tests;

#[cfg(test)]
pub(super) mod test_bridge {
    use super::*;
    pub struct TestBridge {
        wire: Wire,
        inbox: Inbox,
    }
    pub fn new() -> TestBridge {
        let (wire, inbox) = bridge();
        TestBridge { wire, inbox }
    }
    impl TestBridge {
        pub fn activate(&self) -> Result<(), Error> {
            if self.inbox.receiver.is_closed() {
                return Err(Error::Failed("OSD connection closed".into()));
            }
            self.inbox.activate();
            Ok(())
        }
        pub fn deactivate(&self) {
            self.inbox.deactivate();
        }
        pub fn live(&self) -> bool {
            !self.inbox.receiver.is_closed() && self.inbox.active.load(Ordering::Acquire)
        }
        pub fn enqueue(
            &self,
            control: Control,
        ) -> Result<async_channel::Receiver<Result<(), Error>>, Error> {
            let (reply, receive) = async_channel::bounded(1);
            self.wire.enqueue(Command { control, reply })?;
            Ok(receive)
        }
        pub fn try_command(&self) -> Option<Command> {
            if !self.live() {
                return None;
            }
            let command = self.inbox.receiver.try_recv().ok()?;
            self.live().then_some(command)
        }
    }
}

// SPDX-License-Identifier: GPL-3.0-only
//! Foreground handoff of an existing service. This module cannot establish
//! the legacy writer handoff or authenticate a session; it neither opens a
//! connection nor creates a service. Installation alone never admits UI.
use super::{dbus::AdmissionGuard, service::NotificationService};
use crate::{gpui_worker::NotificationLoop, shell_modules::ShellModules};
use gpui::{App, AsyncApp, Task};
use std::rc::Rc;

/// Only identifies this local attachment for retirement. Not a session or
/// native presentation token.
#[derive(Clone)]
pub struct Attachment(Rc<()>);

/// Read-only access for the component presenters. In particular, a caller
/// cannot dequeue work from the one foreground consumer.
pub struct NotificationView<'a>(&'a NotificationLoop);
impl<'a> NotificationView<'a> {
    /// Read the current in-memory preference, not a user-setting write or
    /// evidence that banners may be presented.
    pub fn do_not_disturb(&self) -> Option<bool> {
        self.0.coordinator().map(|c| c.settings().do_not_disturb)
    }
    #[cfg(any(
        test,
        all(
            feature = "native-frame-presentation",
            feature = "native-output-inventory"
        )
    ))]
    pub(crate) fn coordinator(&self) -> Option<&'a super::coordinator::NotificationCoordinator> {
        self.0.coordinator()
    }
    #[cfg(all(
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(crate) fn owner(&self) -> crate::gpui_worker::WakeOwner {
        self.0.owner()
    }
}

pub(crate) struct Attached {
    owner: Attachment,
    // Close the wire inbox even if a cancelled serial worker still owns
    // the actual service + history lease. Its outstanding job is not replayed.
    _guard: AdmissionGuard,
    idle: Option<Rc<NotificationLoop>>,
    _driver: Task<()>,
    wake: async_channel::Sender<()>,
    #[cfg(all(
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(crate) presentation: Option<Rc<super::runtime::State>>,
}
impl Attached {
    pub(crate) fn current(&self) -> Option<NotificationView<'_>> {
        self.idle
            .as_deref()
            .filter(|runtime| runtime.coordinator().is_some())
            .map(NotificationView)
    }
    pub(super) fn matches(&self, owner: &Attachment) -> bool {
        Rc::ptr_eq(&self.owner.0, &owner.0)
    }
    #[cfg(all(
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(super) fn presentation_parts(
        &self,
    ) -> Option<(&NotificationLoop, async_channel::Sender<()>)> {
        Some((self.idle.as_deref()?, self.wake.clone()))
    }
    fn retire_presentation(&mut self, _cx: &mut App) {
        #[cfg(all(
            feature = "native-frame-presentation",
            feature = "native-output-inventory"
        ))]
        if let Some(state) = self.presentation.take() {
            state.retire(_cx);
        }
        self.wake.close();
    }
}

/// The supervisor is responsible for independently verifying the session
/// and old writer before creating the incoming service. Return the untouched
/// service on rejection. A second attachment never replaces a running owner.
pub fn attach(
    cx: &mut App,
    service: NotificationService,
) -> Result<Attachment, NotificationService> {
    let Some(modules) = cx.try_global::<ShellModules>() else {
        return Err(service);
    };
    if modules.notifications_stopped || modules.live_notifications.is_some() {
        return Err(service);
    }
    let Some(guard) = service.handoff_guard() else {
        return Err(service);
    };
    let runtime = match NotificationLoop::handed(modules.worker(), modules.clock(), service) {
        Ok(runtime) => runtime,
        Err(service) => {
            guard.disarm();
            return Err(service);
        }
    };
    let owner = Attachment(Rc::new(()));
    let (wake, changes) = async_channel::bounded(1);
    let driver = cx.spawn({
        let owner = owner.clone();
        async move |cx| drive(cx, &owner, changes).await
    });
    cx.global_mut::<ShellModules>().live_notifications = Some(Attached {
        owner: owner.clone(),
        _guard: guard,
        idle: Some(Rc::new(runtime)),
        _driver: driver,
        wake,
        #[cfg(all(
            feature = "native-frame-presentation",
            feature = "native-output-inventory"
        ))]
        presentation: None,
    });
    Ok(owner)
}

/// Host failure or actual App quit is terminal, even if no service was
/// attached yet. A late completion cannot revive the same dying App.
pub(crate) fn stop_app(cx: &mut App) {
    if cx.has_global::<ShellModules>() {
        let modules = cx.global_mut::<ShellModules>();
        modules.notifications_stopped = true;
        let slot = modules.live_notifications.take();
        if let Some(mut slot) = slot {
            slot.retire_presentation(cx);
        }
    }
}

/// Exact-owner stop. Cancels the wait or worker future, closes admission,
/// and removes the model before returning. No reconnection or replay.
pub fn retire(cx: &mut App, owner: &Attachment) -> bool {
    take_owner(cx, owner).is_some()
}

fn take_owner(cx: &mut App, owner: &Attachment) -> Option<Attached> {
    cx.try_global::<ShellModules>()?
        .live_notifications
        .as_ref()
        .filter(|current| current.matches(owner))?;
    let mut slot = cx.global_mut::<ShellModules>().live_notifications.take()?;
    slot.retire_presentation(cx);
    Some(slot)
}

/// Sole service worker transfer for both ordinary wire commands and the
/// optional current native presentation. No second consumer or clone.
pub(super) fn take_loop(cx: &mut App, owner: &Attachment) -> Option<NotificationLoop> {
    cx.try_global::<ShellModules>()?;
    let runtime = cx
        .global_mut::<ShellModules>()
        .live_notifications
        .as_mut()
        .filter(|slot| slot.matches(owner))?
        .idle
        .take()?;
    Rc::try_unwrap(runtime).ok()
}
pub(super) fn restore_loop(cx: &mut App, owner: &Attachment, runtime: NotificationLoop) -> bool {
    let Some(_slot) = cx
        .try_global::<ShellModules>()
        .and_then(|m| m.live_notifications.as_ref())
        .filter(|s| s.matches(owner) && s.idle.is_none())
    else {
        return false;
    };
    #[cfg(all(
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    if let Some(presentation) = _slot.presentation.clone() {
        if !presentation.publish_after_worker(&runtime, cx) {
            return false;
        }
    }
    let Some(slot) = cx
        .global_mut::<ShellModules>()
        .live_notifications
        .as_mut()
        .filter(|s| s.matches(owner) && s.idle.is_none())
    else {
        return false;
    };
    slot.idle = Some(Rc::new(runtime));
    true
}

async fn drive(cx: &mut AsyncApp, owner: &Attachment, changes: async_channel::Receiver<()>) {
    let mut delivered = None;
    loop {
        #[cfg(all(
            feature = "native-frame-presentation",
            feature = "native-output-inventory"
        ))]
        {
            let presentation = cx.update(|app| {
                app.try_global::<ShellModules>()?
                    .live_notifications
                    .as_ref()
                    .filter(|s| s.matches(owner))?
                    .presentation
                    .clone()
            });
            if let Some(presentation) = presentation {
                match presentation.before_wire(delivered.is_some(), cx).await {
                    super::runtime::Step::Worked => continue,
                    super::runtime::Step::Idle => {}
                    super::runtime::Step::Stopped => break,
                }
            }
        }
        if let Some(wake) = delivered.take() {
            let Some(mut runtime) = cx.update(|app| take_loop(app, owner)) else {
                break;
            };
            if runtime.apply(wake).await.is_err() {
                break;
            }
            if !cx.update(|app| restore_loop(app, owner, runtime)) {
                break;
            }
            futures_lite::future::yield_now().await;
            continue;
        }
        // Idle read access stays in the existing owner. The borrowed wait
        // holds only this loop; a host observation never dequeues a command.
        let Some(runtime) = cx.update(|app| {
            app.try_global::<ShellModules>()?
                .live_notifications
                .as_ref()
                .filter(|slot| slot.matches(owner))?
                .idle
                .clone()
        }) else {
            break;
        };
        enum Event {
            Host,
            Wire(crate::gpui_worker::Wake),
            End,
        }
        let event = futures_lite::future::or(
            async {
                if changes.recv().await.is_ok() {
                    Event::Host
                } else {
                    Event::End
                }
            },
            async { Event::Wire(runtime.wait().await) },
        )
        .await;
        drop(runtime);
        match event {
            Event::Host => continue,
            Event::Wire(wake) => delivered = Some(wake),
            Event::End => break,
        }
    }
    cx.update(|app| {
        if let Some(slot) = take_owner(app, owner) {
            // The driver itself is returning: release its handle without
            // cancelling its currently executing foreground poll.
            slot._driver.detach();
        }
    });
}

#[cfg(all(test, feature = "ui-tests", feature = "dbus-tests"))]
mod tests {
    use super::*;
    use crate::notification::{
        dbus::{SETTINGS_PATH, SETTINGS_SERVICE},
        storage::StoragePaths,
    };
    use futures_lite::future::{block_on, poll_once};
    use std::future::Future;
    struct Wire {
        peer: zbus::Connection,
        server: zbus::Executor<'static>,
    }
    impl Wire {
        // The real Channel transports and GPUI test scheduler must all be
        // driven on this same thread. No wall clock, sleep or external bus.
        fn step(&self, cx: &mut gpui::TestAppContext) {
            let _ = block_on(poll_once(self.peer.executor().tick()));
            let _ = block_on(poll_once(self.server.tick()));
            cx.run_until_parked();
        }
        fn finish<F: Future>(&self, cx: &mut gpui::TestAppContext, f: F) -> F::Output {
            let mut f = std::pin::pin!(f);
            for _ in 0..2048 {
                if let Some(v) = block_on(poll_once(f.as_mut())) {
                    return v;
                }
                self.step(cx);
            }
            panic!("in-memory notification call did not settle")
        }
    }

    fn fixture() -> (tempfile::TempDir, NotificationService, Wire) {
        let root = tempfile::tempdir().unwrap();
        let paths = StoragePaths {
            settings: root.path().join("settings.conf"),
            history: root.path().join("history.json"),
            images: root.path().join("images"),
        };
        let (service, peer, server) = block_on(NotificationService::test_open_channel_executor(
            paths, false,
        ))
        .unwrap();
        (root, service, Wire { peer, server })
    }

    #[gpui::test]
    fn handed_service_processes_its_existing_inbox_without_admitting_ui(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_files, service, client) = fixture();
        let owner = cx.update(|app| {
            crate::shell_app::install(app).unwrap();
            attach(app, service).ok().unwrap()
        });

        // The in-memory private peer asks the real property; answering
        // requires the foreground driver to run the existing serial worker.
        // It never delivers a notification, starts a daemon, or opens user data.
        let value = client.finish(cx, async {
            let p = zbus::Proxy::new(
                &client.peer,
                ":1.60",
                SETTINGS_PATH,
                "org.freedesktop.DBus.Properties",
            )
            .await
            .unwrap();
            p.call::<_, _, zbus::zvariant::OwnedValue>("Get", &(SETTINGS_SERVICE, "doNotDisturb"))
                .await
                .unwrap()
        });
        assert!(!bool::try_from(value).unwrap());
        cx.run_until_parked();
        cx.update(|app| {
            let modules = app.global::<ShellModules>();
            let view = modules.live_notifications().unwrap();
            assert_eq!(view.do_not_disturb(), Some(false));
            assert!(!view.coordinator().unwrap().can_present());
            assert!(modules.notification_admission().admission().is_none());
            assert!(retire(app, &owner));
            assert!(app.global::<ShellModules>().live_notifications().is_none());
        });
    }

    #[gpui::test]
    fn quitting_the_shared_app_retires_a_service_waiting_for_work(cx: &mut gpui::TestAppContext) {
        use crate::notification::dbus::{PATH, SERVICE};
        let (_files, service, client) = fixture();
        let read_caps = || {
            client
                .peer
                .call_method(Some(":1.60"), PATH, Some(SERVICE), "GetCapabilities", &())
        };
        let (_late_files, late, _late_client) = fixture();
        let owner = cx.update(|app| {
            crate::shell_app::install(app).unwrap();
            attach(app, service).ok().unwrap()
        });
        cx.run_until_parked();
        assert!(client.finish(cx, read_caps()).is_ok());
        cx.quit();
        assert!(client.finish(cx, read_caps()).is_err());
        cx.update(|app| {
            assert!(attach(app, late).err().unwrap().is_connected());
            assert!(app.global::<ShellModules>().live_notifications.is_none());
            assert!(!retire(app, &owner));
        });
    }

    #[gpui::test]
    fn original_private_peer_loss_retires_waiter_without_stopping_replacement(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_files, service, client) = fixture();
        let old = cx.update(|app| {
            crate::shell_app::install(app).unwrap();
            attach(app, service).ok().unwrap()
        });
        cx.run_until_parked();
        block_on(client.peer.clone().close()).unwrap();
        for _ in 0..2048 {
            client.step(cx);
            if cx.update(|app| app.global::<ShellModules>().live_notifications.is_none()) {
                break;
            }
        }
        assert!(cx.update(|app| app.global::<ShellModules>().live_notifications.is_none()));
        let (_next_files, next, _next_client) = fixture();
        cx.update(|app| {
            let fresh = attach(app, next).ok().unwrap();
            assert!(!retire(app, &old));
            assert!(retire(app, &fresh));
        });
    }

    #[gpui::test]
    fn terminal_startup_failure_retires_service_before_quit(cx: &mut gpui::TestAppContext) {
        let (_files, service, _client) = fixture();
        let (_late_files, late, _late_client) = fixture();
        cx.update(|app| {
            crate::shell_app::install(app).unwrap();
            let owner = attach(app, service).ok().unwrap();
            let result = std::cell::RefCell::new(None);
            assert!(crate::shell_app::fail_host(app, &result, ()));
            assert!(attach(app, late).err().unwrap().is_connected());
            assert!(app.global::<ShellModules>().live_notifications.is_none());
            assert!(!retire(app, &owner));
        });
    }

    #[gpui::test]
    fn handed_duplicate_stopped_and_retired_owners_cannot_replace_current(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_first, first, _p1) = fixture();
        let (_second, second, _p2) = fixture();
        cx.update(|app| {
            let first = attach(app, first).err().expect("no Shell installed");
            crate::shell_app::install(app).unwrap();
            assert!(attach(app, NotificationService::test_stopped()).is_err());
            let old = attach(app, first).ok().unwrap();
            let second = attach(app, second).err().expect("duplicate owner");
            assert!(second.is_connected(), "rejected service was changed");
            assert!(retire(app, &old));
            let current = attach(app, second).ok().unwrap();
            assert!(!retire(app, &old));
            assert!(app.global::<ShellModules>().live_notifications().is_some());
            assert!(retire(app, &current));
            assert!(!retire(app, &current));
        });
    }
}

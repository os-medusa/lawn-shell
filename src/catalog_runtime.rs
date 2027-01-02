// SPDX-License-Identifier: GPL-3.0-only
//! Exactly one Toolkit service-dispatcher/installed registry in the foreground
//! Shell host. GPUI drives its readiness fd; no nested run(), scanner, polling
//! timer, environment fallback or process/launch authority is introduced.
use crate::{
    application_catalog::{CatalogFence, MAX_RECORDS, Record, Stamp},
    dock::model::app_id as dock_app_id,
    launcher::{launch::EntryKind, locale::LauncherLocale, model::App as LauncherApp},
    shell_modules::ShellModules,
};
use async_io::Async;
use gpui::{App, AsyncApp, Task};
use lawn_toolkit::base::{
    application_registry::{ApplicationRegistry, RegistryObservation},
    desktop_entry::DesktopEntry,
    event_loop::EventLoop,
    signal::Subscription,
};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeSet, VecDeque},
    ffi::OsStr,
    io,
    os::fd::OwnedFd,
    path::{Component, Path, PathBuf},
    rc::Rc,
};

const MAX_ROOTS: usize = 32;
const MAX_OBSERVATIONS: usize = 64;
const MAX_LABEL: usize = 4096;
const MAX_DOCK: usize = 512;

/// Explicit, already selected source inputs from the normal production host.
/// Do not use XDG/HOME fallback here. `language` is the projection and
/// collation language; supervised desktop-entry names use LC_MESSAGES.
#[derive(Clone, Debug)]
pub struct CatalogInputs {
    pub desktop_roots: Vec<PathBuf>,
    pub bundle_roots: Vec<PathBuf>,
    pub desktops: Vec<String>,
    pub language: String,
    pub self_entries: Vec<String>,
}
fn text(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}
fn root(path: &Path) -> bool {
    path.is_absolute()
        && path != Path::new("/")
        && path.as_os_str().as_encoded_bytes().len() <= MAX_LABEL
        && !path.as_os_str().as_encoded_bytes().contains(&0)
        && path
            .components()
            .all(|part| matches!(part, Component::RootDir | Component::Normal(_)))
}
fn roots(paths: &[PathBuf]) -> bool {
    paths.len() <= MAX_ROOTS
        && paths.iter().all(|path| root(path))
        && paths.iter().collect::<BTreeSet<_>>().len() == paths.len()
}
impl CatalogInputs {
    /// Same validation at process preflight and at actual registry attachment.
    pub(crate) fn validate(&self) -> io::Result<()> {
        let valid = roots(&self.desktop_roots)
            && roots(&self.bundle_roots)
            && text(&self.language, 128)
            && !self.desktops.is_empty()
            && self.desktops.len() <= 16
            && self.desktops.iter().all(|s| text(s, 128))
            && !self.self_entries.is_empty()
            && self.self_entries.len() <= 16
            && self.self_entries.iter().all(|id| text(id, MAX_LABEL));
        if valid {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid explicit application registry inputs",
            ))
        }
    }
}

/// Exact lexical ordinary desktop source relation, not a task/app-id heuristic.
/// This repeats only the published Toolkit's suffixless ID comparison against
/// the row already decoded by that same scanner; no filesystem open or lookup.
fn ordinary_dock_id(entry: &DesktopEntry, inputs: &CatalogInputs) -> Option<String> {
    let path = Path::new(&entry.path);
    if !root(path) || path.extension() != Some(OsStr::new("desktop")) {
        return None;
    }
    inputs.desktop_roots.iter().find_map(|directory| {
        let relative = path.strip_prefix(directory).ok()?;
        let stem = relative.with_extension("");
        let suffixless = stem.to_str()?.replace('/', "-");
        if suffixless != entry.id {
            return None;
        }
        relative.to_str().map(|s| s.replace('/', "-"))
    })
}
fn bundle_identity(entry: &DesktopEntry, inputs: &CatalogInputs) -> bool {
    let path = Path::new(&entry.path);
    entry.path == entry.id
        && root(path)
        && path.extension() == Some(OsStr::new("app"))
        && path
            .parent()
            .is_some_and(|dir| inputs.bundle_roots.iter().any(|r| r == dir))
}
fn project(entries: &[Rc<DesktopEntry>], inputs: &CatalogInputs) -> Option<Vec<Record>> {
    if entries.len() > MAX_RECORDS {
        return None;
    }
    let mut records = Vec::with_capacity(entries.len());
    for entry in entries {
        // Limit copies before transferring untrusted display metadata. The
        // existing Catalog additionally checks conflicting/invalid identities.
        if entry.entry_type != "Application"
            || !text(&entry.id, MAX_LABEL)
            || [
                &entry.name,
                &entry.generic_name,
                &entry.comment,
                &entry.icon,
            ]
            .iter()
            .any(|s| s.len() > MAX_LABEL)
            || entry.categories.len() > 64
            || entry.categories.iter().any(|s| s.len() > 128)
        {
            return None;
        }
        let ordinary_id = if entry.bundle {
            if !bundle_identity(entry, inputs) {
                return None;
            }
            None
        } else {
            // Ordinary ID is actually proven by the exact observation and
            // selected source root, never by normalized lookup, suffix guess,
            // label, PID or a foreign running task.
            Some(ordinary_dock_id(entry, inputs)?)
        };
        let visible = !entry.terminal
            && !inputs.self_entries.contains(&entry.id)
            && entry.should_show_in(&inputs.desktops);
        let dock_id = ordinary_id.filter(|id| {
            // The registry row remains available to Launcher even when
            // the Dock's reserved visual-key space cannot represent it.
            visible && dock_app_id(id) && text(&entry.name, MAX_DOCK)
        });
        records.push(Record {
            app: LauncherApp {
                id: entry.id.clone(),
                name: entry.name.clone(),
                generic_name: entry.generic_name.clone(),
                comment: entry.comment.clone(),
                icon: entry.icon.clone(),
                categories: entry.categories.clone(),
            },
            kind: if entry.bundle {
                EntryKind::Bundle
            } else {
                EntryKind::Desktop
            },
            launcher_visible: visible,
            dock_id,
            // Complete installed observation is not descriptor-safe notification
            // attribution. No such link without that separate source evidence.
            notification: None,
        });
    }
    Some(records)
}

#[derive(Clone, Copy)]
struct Mark {
    revision: u64,
    complete: bool,
}
struct Inbox {
    marks: RefCell<VecDeque<Mark>>,
    high: Cell<u64>,
    stopped: Cell<bool>,
    overflow: Cell<bool>,
    fence: CatalogFence,
    wake: async_channel::Sender<()>,
}
impl Inbox {
    fn push(&self, observation: RegistryObservation) {
        let revision = observation.revision();
        if self.stopped.get() || self.overflow.get() || revision <= self.high.get() {
            return;
        }
        self.high.set(revision);
        // Even Complete invalidates the previous action generation. Apply the
        // new projection only after a fresh exact read in the owning task.
        self.fence.revoke();
        let mut queue = self.marks.borrow_mut();
        if queue.len() == MAX_OBSERVATIONS {
            // Never coalesce away an invalidation. Terminate this owner rather
            // than claim a current complete observation after losing ordering.
            self.overflow.set(true);
            queue.clear();
        } else {
            queue.push_back(Mark {
                revision,
                complete: observation.entries().is_some(),
            });
        }
        drop(queue);
        // Only the wake is coalesced; every ordered barrier remains queued.
        let _ = self.wake.try_send(());
    }
    fn stop(&self) {
        self.stopped.set(true);
        self.fence.revoke();
        self.marks.borrow_mut().clear();
        self.wake.close();
    }
}

pub(crate) struct CatalogRuntime {
    owner: u64,
    inbox: Rc<Inbox>,
    subscription: Option<Subscription>,
    task: Option<Task<()>>,
    registry: Option<Rc<ApplicationRegistry>>,
    event_loop: Option<Rc<EventLoop>>,
    // Retained until runtime drop, including after a worker fault. Dropping a
    // running task's own handle from inside it is deliberately avoided.
    _quit: gpui::Subscription,
}
impl CatalogRuntime {
    pub(crate) fn owner(&self) -> u64 {
        self.owner
    }
    pub(crate) fn is_live(&self) -> bool {
        !self.inbox.stopped.get() && !self.inbox.overflow.get() && self.registry.is_some()
    }
    pub(crate) fn retire(&mut self, cancel_task: bool) {
        self.inbox.stop();
        drop(self.subscription.take());
        if cancel_task {
            drop(self.task.take());
        }
        drop(self.registry.take());
        drop(self.event_loop.take());
    }
}
impl Drop for CatalogRuntime {
    fn drop(&mut self) {
        self.retire(true);
    }
}

enum Wake {
    Service(io::Result<()>),
    Observation(Result<(), async_channel::RecvError>),
}
struct DriveSource {
    owner: u64,
    event_loop: Rc<EventLoop>,
    registry: Rc<ApplicationRegistry>,
    ready: Async<OwnedFd>,
    inbox: Rc<Inbox>,
    wake: async_channel::Receiver<()>,
    inputs: CatalogInputs,
}
async fn drive(source: DriveSource, cx: &mut AsyncApp) {
    let DriveSource {
        owner,
        event_loop,
        registry,
        ready,
        inbox,
        wake,
        inputs,
    } = source;
    let locale = LauncherLocale::new(&inputs.language);
    loop {
        if inbox.stopped.get() {
            return;
        }
        if inbox.overflow.get() {
            break;
        }
        let marks = inbox.marks.borrow_mut().drain(..).collect::<Vec<_>>();
        if !marks.is_empty() {
            // Toolkit owns the current complete rows; no second long-lived copy
            // of observation entries, and no legacy registry.entries() reads.
            let current = registry.observation();
            let revision = current.revision();
            let mut projection = marks
                .iter()
                .any(|m| m.complete && m.revision == revision)
                .then(|| current.entries().and_then(|rows| project(rows, &inputs)));
            // No Toolkit dispatch, filesystem lookup, App/entity reentry or
            // await inside the publication. Apply all barriers in order; an
            // overtaken Complete is never admitted as current.
            let accepted = cx.update(|app| {
                if !app.has_global::<ShellModules>() {
                    return false;
                }
                let modules = app.global_mut::<ShellModules>();
                if !modules.registry_owner_current(owner) {
                    return false;
                }
                for mark in marks {
                    let stamp = Stamp {
                        owner,
                        revision: mark.revision,
                    };
                    let ok = if mark.complete
                        && mark.revision == revision
                        && inbox.high.get() == revision
                        && current.entries().is_some()
                    {
                        modules.registry_complete(
                            stamp,
                            projection.take().flatten(),
                            &locale,
                            &inbox.fence,
                        )
                    } else {
                        modules.registry_barrier(stamp)
                    };
                    if !ok {
                        return false;
                    }
                }
                true
            });
            if !accepted {
                break;
            }
            continue;
        }
        let event =
            futures_lite::future::race(async { Wake::Service(ready.readable().await) }, async {
                Wake::Observation(wake.recv().await)
            })
            .await;
        match event {
            Wake::Service(Ok(())) => {
                // The epoll descriptor signals readiness; never read it. The
                // existing dispatcher alone handles the worker/timer/watch fds.
                if event_loop.dispatch_received().is_err() {
                    break;
                }
            }
            Wake::Observation(Ok(())) => {}
            Wake::Service(Err(_)) | Wake::Observation(Err(_)) => break,
        }
    }
    // On failure withdraw this exact owner without fabricating a scan revision
    // or affecting a newer replacement. No path, command or user data logged.
    inbox.stop();
    cx.update(|app| {
        if app.has_global::<ShellModules>() {
            app.global_mut::<ShellModules>()
                .stop_registry_owner(owner, false);
        }
    });
}

pub(crate) fn start(cx: &mut App, inputs: CatalogInputs) -> io::Result<()> {
    start_with_language(cx, inputs, None)
}

#[cfg(all(
    feature = "dbus",
    feature = "native-frame-presentation",
    feature = "native-output-inventory"
))]
pub(crate) fn start_supervised(cx: &mut App, inputs: CatalogInputs) -> io::Result<()> {
    let language = cx
        .try_global::<lawn_toolkit::ui::application_language::ApplicationLanguage>()
        .and_then(|locale| locale.process_message_language())
        .ok_or_else(|| io::Error::other("supervised process locale unavailable"))?;
    start_with_language(cx, inputs, Some(language))
}

fn start_with_language(
    cx: &mut App,
    inputs: CatalogInputs,
    language: Option<String>,
) -> io::Result<()> {
    inputs.validate()?;
    if !cx.has_global::<ShellModules>() {
        return Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "Shell modules not installed",
        ));
    }
    let fence = CatalogFence::default();
    let owner = cx
        .global_mut::<ShellModules>()
        .reserve_registry_owner(fence.clone())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                "application registry owner unavailable",
            )
        })?;
    let service = (|| {
        let ev = EventLoop::new()?;
        let ready = Async::new_nonblocking(ev.fd().try_clone_to_owned()?)?;
        Ok::<_, io::Error>((ev, ready))
    })();
    let (event_loop, ready) = match service {
        Ok(service) => service,
        Err(error) => {
            cx.global_mut::<ShellModules>()
                .stop_registry_owner(owner, true);
            return Err(error);
        }
    };
    let dirs = inputs.desktop_roots.clone();
    let bundles = inputs.bundle_roots.clone();
    let registry = match language {
        Some(language) => ApplicationRegistry::for_language(&event_loop, dirs, bundles, language),
        None => ApplicationRegistry::create(&event_loop, dirs, bundles),
    };
    let (wake_tx, wake_rx) = async_channel::bounded(1);
    let inbox = Rc::new(Inbox {
        marks: RefCell::default(),
        high: Cell::new(0),
        stopped: Cell::new(false),
        overflow: Cell::new(false),
        fence,
        wake: wake_tx,
    });
    let weak_registry = Rc::downgrade(&registry);
    let weak_inbox = Rc::downgrade(&inbox);
    let subscription = registry.observation_changed.connect(move |_| {
        if let Some((registry, inbox)) = weak_registry.upgrade().zip(weak_inbox.upgrade()) {
            inbox.push(registry.observation());
        }
    });
    // Subscribe first, then read the actual current observation.
    inbox.push(registry.observation());
    let task = cx.spawn({
        let event_loop = event_loop.clone();
        let registry = registry.clone();
        let inbox = inbox.clone();
        async move |cx: &mut AsyncApp| {
            drive(
                DriveSource {
                    owner,
                    event_loop,
                    registry,
                    ready,
                    inbox,
                    wake: wake_rx,
                    inputs,
                },
                cx,
            )
            .await;
        }
    });
    let quit = cx.on_app_quit(move |app| {
        if app.has_global::<ShellModules>() {
            app.global_mut::<ShellModules>()
                .stop_registry_owner(owner, true);
        }
        async {}
    });
    let runtime = CatalogRuntime {
        owner,
        inbox,
        subscription: Some(subscription),
        task: Some(task),
        registry: Some(registry),
        event_loop: Some(event_loop),
        _quit: quit,
    };
    if !cx
        .global_mut::<ShellModules>()
        .install_registry_runtime(runtime)
    {
        cx.global_mut::<ShellModules>()
            .stop_registry_owner(owner, true);
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "application registry owner rejected",
        ));
    }
    Ok(())
}

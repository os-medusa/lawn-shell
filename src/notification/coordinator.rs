// SPDX-License-Identifier: GPL-3.0-only

//! Foreground-only notification orchestration. The shell's runtime owns this
//! object, a single notification bus connection and all LayerShell surfaces.
//! This module neither starts a thread nor connects to D-Bus or Wayland.
//! Production callers must acquire both notification bus names BEFORE opening
//! the shared legacy storage and must stop admission/presentation on fault.
use super::{
    cache_image::{ImageRowPin, MAX_IMAGE_REFERENCE_BYTES, PinnedNotificationImages},
    dbus::{ApplicationInfo, Command, Reply, SettingsSignal},
    model::{
        ApplicationMode, Event, Notification, NotificationState, NotifyError, Policy,
        PreparedNotifyError,
    },
    storage::{Application, NotificationSettings, Storage, StoragePaths},
};
use std::{collections::BTreeSet, io, path::PathBuf};
use zbus::fdo::Error;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionState {
    #[default]
    Unknown,
    Locked,
    Unlocked,
}

/// Deliver each output at most once; a failed batch is terminal for this
/// coordinator. Mutated in-memory state cannot be rolled back if persistence
/// fails after a transition, and no exact on-disk state is claimed after an I/O
/// error (an atomic rename may precede later failure). Failed batches have no
/// publishable events/signals: the runtime must stop admission/presentation.
/// No automatic replay.
#[must_use]
#[derive(Default)]
pub struct Batch {
    pub events: Vec<Event>,
    pub settings_signals: Vec<SettingsSignal>,
    pub failure: Option<io::Error>,
}

#[derive(Debug, PartialEq, Eq)]
struct VerifiedApplication {
    key: String,
    name: String,
    icon: String,
}

/// The current application registry is intentionally empty until a trusted
/// local resolver supplies exact visible installed metadata. A notification's
/// desktop-entry hint is never sufficient to add a settings entry or verify
/// registry membership. Legacy policy values still apply to matching keys.
pub struct NotificationCoordinator {
    state: NotificationState,
    storage: Storage,
    session: SessionState,
    center_open: bool,
    verified_installed_apps: Vec<VerifiedApplication>,
    faulted: bool,
}

impl NotificationCoordinator {
    /// Caller must already own both service names for production paths.
    pub fn open(paths: StoragePaths) -> io::Result<Self> {
        let (storage, history) = Storage::open(paths)?;
        let mut state = NotificationState::default();
        // The initial session state is NOT evidence of unlock. Historical load
        // is an inert projection, not a write or a notification signal.
        let _ = state.set_suppressed(true);
        let _ = state.replace_history(history);
        Ok(Self {
            state,
            storage,
            session: SessionState::Unknown,
            center_open: false,
            verified_installed_apps: Vec::new(),
            faulted: false,
        })
    }
    pub fn state(&self) -> &NotificationState {
        &self.state
    }
    /// Raw persisted settings (not the public filtered app roster).
    pub fn settings(&self) -> &NotificationSettings {
        self.storage.settings()
    }
    pub fn session_state(&self) -> SessionState {
        self.session
    }
    pub fn is_faulted(&self) -> bool {
        self.faulted
    }
    pub fn can_present(&self) -> bool {
        !self.faulted && self.session == SessionState::Unlocked
    }

    fn load_images(
        &self,
        pin: ImageRowPin,
        row: &Notification,
    ) -> Option<PinnedNotificationImages> {
        // Legacy history references are raw metadata, potentially much larger
        // than an input path. Deny the whole pin before either lookup or clone
        // if an exact comparison string cannot fit; do not truncate it.
        if row.app_icon.len() > MAX_IMAGE_REFERENCE_BYTES
            || row.image.len() > MAX_IMAGE_REFERENCE_BYTES
        {
            return None;
        }
        let (icon, image) = self.storage.load_notification_images(row);
        Some(PinnedNotificationImages {
            pin,
            icon_reference: row.app_icon.clone(),
            image_reference: row.image.clone(),
            icon,
            image,
        })
    }

    /// Read-only synchronous image projection for the serial background owner.
    /// Stale or non-presentable rows never reach the cache reader. The caller
    /// must separately revalidate the original presentation/session/frame
    /// epoch AND exact pinned refs on any delayed foreground result.
    pub fn load_banner_images(&self, id: u32, generation: u64) -> Option<PinnedNotificationImages> {
        if !self.can_present()
            || self.center_open()
            || self.state.banners_suppressed()
            || self.state.banner_generation(id) != Some(generation)
        {
            return None;
        }
        let row = self.state.banners().find(|row| row.id == id)?;
        self.load_images(ImageRowPin::Banner { id, generation }, row)
    }

    /// Historic/live center rows are only presentable while the center is
    /// explicitly open. The history generation and exact row index, not a
    /// historical D-Bus ID, determine which references may be inspected.
    pub fn load_history_images(
        &self,
        generation: u64,
        index: usize,
    ) -> Option<PinnedNotificationImages> {
        if !self.can_present()
            || !self.center_open()
            || generation == u64::MAX
            || self.state.history_generation() != generation
        {
            return None;
        }
        let row = self.state.history().get(index)?;
        self.load_images(ImageRowPin::History { generation, index }, row)
    }
    fn apply_events(&mut self, events: Vec<Event>) -> Batch {
        // Dedup/Off/cancel/no-op never scan or clean the cache. On actual
        // transitions commit history first, then consider only current-owner
        // generated files against the complete model and committed references.
        let failure = if events.is_empty() {
            None
        } else {
            (|| {
                if events.contains(&Event::HistoryChanged) {
                    self.storage.save_history(self.state.history())?;
                }
                let keep: Vec<PathBuf> = self.state.image_references().map(PathBuf::from).collect();
                self.storage.cleanup_generated_images(&keep)
            })()
            .err()
        };
        if failure.is_some() {
            self.faulted = true;
            Batch {
                failure,
                ..Batch::default()
            }
        } else {
            Batch {
                events,
                ..Batch::default()
            }
        }
    }
    fn apply_settings(&mut self, result: io::Result<bool>, signal: SettingsSignal) -> Batch {
        match result {
            Ok(true) => Batch {
                settings_signals: vec![signal],
                ..Batch::default()
            },
            Ok(false) => Batch::default(),
            Err(error) => {
                self.faulted = true;
                Batch {
                    failure: Some(error),
                    ..Batch::default()
                }
            }
        }
    }
    fn unavailable() -> Error {
        Error::Failed("Notification service unavailable".into())
    }
    fn write_failed() -> Error {
        Error::Failed("Notification persistence failed; current operation may have changed state in memory. Service stopped; no automatic retry.".into())
    }
    fn finish<T>(reply: Reply<T>, result: zbus::fdo::Result<T>, batch: &Batch) {
        // One-shot bounded queue; a cancelled receiver cannot stall the UI.
        let _ = reply.try_send(if batch.failure.is_some() {
            Err(Self::write_failed())
        } else {
            result
        });
    }
    fn policy(&self, notification: &Notification) -> Policy {
        // Application-key settings are presentation policy, not authentication:
        // legacy mode matching uses the source's display hint and grants no
        // identity rights, registration authority, or cross-sender access.
        let settings = self.storage.settings();
        Policy {
            do_not_disturb: settings.do_not_disturb,
            application_mode: settings.application_mode(&notification.application_key()),
        }
    }
    fn public_applications(&self) -> Vec<ApplicationInfo> {
        self.verified_installed_apps
            .iter()
            .filter_map(|app| {
                // The resolver's mode is its read-time snapshot, not authority
                // for current persisted state. Merge exact current mode every read.
                let stored = self.storage.settings().applications.get(&app.key)?;
                Some(ApplicationInfo {
                    key: app.key.clone(),
                    name: app.name.clone(),
                    icon: app.icon.clone(),
                    mode: stored.mode as i32,
                })
            })
            .collect()
    }
    /// Trusted local installed resolver only, preserving its canonical locale
    /// ordering. No D-Bus command can supply this list; replacing it neither
    /// registers apps nor rewrites legacy settings. On rescan error the caller
    /// passes an empty list, immediately removing stale presentation/edit rights.
    pub fn set_verified_installed_applications(&mut self, applications: Vec<Application>) -> Batch {
        if self.faulted {
            return Batch::default();
        }
        let mut seen = BTreeSet::new();
        let apps: Vec<_> = applications
            .into_iter()
            .filter_map(|app| {
                if app.key.is_empty()
                    || !self.storage.settings().applications.contains_key(&app.key)
                    || !seen.insert(app.key.clone())
                {
                    return None;
                }
                Some(VerifiedApplication {
                    name: if app.name.is_empty() {
                        app.key.clone()
                    } else {
                        app.name
                    },
                    key: app.key,
                    icon: app.icon,
                })
            })
            .collect();
        if self.verified_installed_apps == apps {
            return Batch::default();
        }
        self.verified_installed_apps = apps;
        Batch {
            settings_signals: vec![SettingsSignal::Applications],
            ..Batch::default()
        }
    }
    /// Process the typed command in the shell's foreground. Every accepted
    /// command replies exactly once after the persistence barrier, unless the
    /// one-shot receiver is already cancelled. No signal is sent by this layer.
    pub fn dispatch(&mut self, command: Command, wall_ms: i64, monotonic_ms: u64) -> Batch {
        match command {
            Command::Notify {
                notification,
                inline_image,
                replaces_id,
                reply,
            } => {
                if reply.is_closed() {
                    return Batch::default();
                }
                if self.faulted {
                    let _ = reply.try_send(Err(Self::unavailable()));
                    return Batch::default();
                }
                let policy = self.policy(&notification);
                let storage = &mut self.storage;
                match self.state.notify_prepared(
                    *notification,
                    replaces_id,
                    policy,
                    wall_ms,
                    monotonic_ms,
                    || {
                        inline_image
                            .as_deref()
                            .map(|hint| {
                                let path = storage.save_image(hint)?;
                                path.into_os_string().into_string().map_err(|_| {
                                    io::Error::new(
                                        io::ErrorKind::InvalidData,
                                        "notification image path is not UTF-8",
                                    )
                                })
                            })
                            .transpose()
                    },
                ) {
                    Ok((id, events)) => {
                        let batch = self.apply_events(events);
                        Self::finish(reply, Ok(id), &batch);
                        batch
                    }
                    Err(PreparedNotifyError::Admission(error)) => {
                        let wire_error = match error {
                            NotifyError::MissingSender => Error::AccessDenied(error.to_string()),
                            NotifyError::IdExhausted | NotifyError::GenerationExhausted => {
                                Error::LimitsExceeded(error.to_string())
                            }
                        };
                        let _ = reply.try_send(Err(wire_error));
                        Batch::default()
                    }
                    Err(PreparedNotifyError::Preparation(error)) => {
                        // Model admission did not mutate anything. The image
                        // writer may have left an uncertain orphan; do not
                        // cleanup/replay or advertise a successful notification.
                        self.faulted = true;
                        let _ = reply.try_send(Err(Error::Failed(
                            "Notification image preparation failed; notification was not admitted. Service stopped; no automatic retry.".into()
                        )));
                        Batch {
                            failure: Some(error),
                            ..Batch::default()
                        }
                    }
                }
            }
            Command::Close { sender, id, reply } => {
                if reply.is_closed() {
                    return Batch::default();
                }
                if self.faulted {
                    let _ = reply.try_send(Err(Self::unavailable()));
                    return Batch::default();
                }
                let Some(events) = self.state.revoke(&sender, id) else {
                    // No existence oracle for another sender's ID.
                    let _ = reply.try_send(Err(Error::InvalidArgs(format!(
                        "No open notification {id}"
                    ))));
                    return Batch::default();
                };
                let batch = self.apply_events(events);
                Self::finish(reply, Ok(()), &batch);
                batch
            }
            Command::GetDoNotDisturb { reply } => {
                let _ = reply.try_send(if self.faulted {
                    Err(Self::unavailable())
                } else {
                    Ok(self.settings().do_not_disturb)
                });
                Batch::default()
            }
            Command::SetDoNotDisturb { enabled, reply } => {
                if reply.is_closed() {
                    return Batch::default();
                }
                if self.faulted {
                    let _ = reply.try_send(Err(Self::unavailable()));
                    return Batch::default();
                }
                let result = self.storage.set_do_not_disturb(enabled);
                let batch = self.apply_settings(result, SettingsSignal::DoNotDisturb);
                Self::finish(reply, Ok(()), &batch);
                batch
            }
            Command::Applications { reply } => {
                let _ = reply.try_send(if self.faulted {
                    Err(Self::unavailable())
                } else {
                    Ok(self.public_applications())
                });
                Batch::default()
            }
            Command::SetApplicationMode { key, mode, reply } => {
                if reply.is_closed() {
                    return Batch::default();
                }
                if self.faulted {
                    let _ = reply.try_send(Err(Self::unavailable()));
                    return Batch::default();
                }
                let mode = match mode {
                    0 => ApplicationMode::Banners,
                    1 => ApplicationMode::CenterOnly,
                    2 => ApplicationMode::Off,
                    _ => {
                        let _ = reply
                            .try_send(Err(Error::InvalidArgs("Invalid application mode".into())));
                        return Batch::default();
                    }
                };
                if !self
                    .verified_installed_apps
                    .iter()
                    .any(|app| app.key == key)
                    || !self.storage.settings().applications.contains_key(&key)
                {
                    let _ = reply.try_send(Err(Error::InvalidArgs(
                        "Application is not in the verified installed notification registry".into(),
                    )));
                    return Batch::default();
                }
                let result = self.storage.set_application_mode(&key, mode);
                let batch = self.apply_settings(result, SettingsSignal::Applications);
                Self::finish(reply, Ok(()), &batch);
                batch
            }
        }
    }

    /// Only trusted current session state may unlock. Unknown is conservative
    /// and equivalent to locked for presentation; never infer unlock from a
    /// Wayland output, arbitrary client message or startup.
    pub fn set_session(&mut self, state: SessionState) -> Batch {
        if self.faulted {
            return Batch::default();
        }
        self.session = state;
        if state != SessionState::Unlocked {
            self.center_open = false;
        }
        let events = self
            .state
            .set_suppressed(state != SessionState::Unlocked || self.center_open);
        self.apply_events(events)
    }
    pub fn center_open(&self) -> bool {
        self.can_present() && self.center_open
    }
    /// Notification center opening suppresses banners independently from lock
    /// state. A lock/unknown transition closes the center; unlock never reopens it.
    pub fn set_center_open(&mut self, open: bool) -> Batch {
        if !self.can_present() || self.center_open == open {
            return Batch::default();
        }
        self.center_open = open;
        let events = self.state.set_suppressed(open);
        self.apply_events(events)
    }
    pub fn tick(&mut self, monotonic_ms: u64) -> Batch {
        if !self.can_present() {
            return Batch::default();
        }
        let events = self.state.tick(monotonic_ms);
        self.apply_events(events)
    }
    pub fn dismiss_banner(&mut self, id: u32, generation: u64) -> Batch {
        if !self.can_present() {
            return Batch::default();
        }
        let events = self.state.dismiss_banner(id, generation);
        self.apply_events(events)
    }
    pub fn click_banner(&mut self, id: u32, generation: u64) -> Batch {
        if !self.can_present() {
            return Batch::default();
        }
        let events = self.state.click_banner(id, generation);
        self.apply_events(events)
    }
    pub fn invoke_banner_action(&mut self, id: u32, generation: u64, key: &str) -> Batch {
        if !self.can_present() {
            return Batch::default();
        }
        let events = self.state.invoke_banner_action(id, generation, key);
        self.apply_events(events)
    }
    pub fn set_banner_visible(
        &mut self,
        id: u32,
        generation: u64,
        visible: bool,
        monotonic_ms: u64,
    ) {
        if self.can_present() {
            self.state
                .set_banner_visible(id, generation, visible, monotonic_ms);
        }
    }
    pub fn set_banner_hovered(
        &mut self,
        id: u32,
        generation: u64,
        hovered: bool,
        monotonic_ms: u64,
    ) {
        if self.can_present() {
            self.state
                .set_banner_hovered(id, generation, hovered, monotonic_ms);
        }
    }
    pub fn remove_history(&mut self, generation: u64, rows: &[usize]) -> Batch {
        if !self.can_present() {
            return Batch::default();
        }
        let events = self.state.remove_history(generation, rows);
        self.apply_events(events)
    }
    pub fn clear_history(&mut self, generation: u64) -> Batch {
        if !self.can_present() {
            return Batch::default();
        }
        let events = self.state.clear_history(generation);
        self.apply_events(events)
    }
}

#[cfg(test)]
#[path = "coordinator_tests.rs"]
mod tests;

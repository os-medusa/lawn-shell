// SPDX-License-Identifier: GPL-3.0-only
// Historical source notice (from Lawn Compositor SOURCE-NOTICES.txt):
// Copyright 2026 Reion Wong <reionwong@gmail.com>
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
//
// Adapted from Lawn Compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321:
// src/shell/notification/{notification,notification_models,notification_server,
// notification_popups,notification_settings}.rs. Original BSD terms remain
// in LICENSES/Cutefish-BSD-3-Clause.txt; the combined Lawn Shell work is GPL-3.0-only.
// The model owns no bus, filesystem, UI objects or real-clock reads.

use std::collections::BTreeMap;
use std::fmt;

pub const HISTORY_LIMIT: usize = 200;
pub const MAX_BANNERS: usize = 5;
pub const DEFAULT_TIMEOUT_MS: u64 = 7000;
pub const MINIMUM_TIMEOUT_MS: u64 = 3000;
const REPEAT_WINDOW_MS: u64 = 1000;

// A symbolic icon name is not a path. Both wire fallback and view lookup
// use the same conservative policy; validation grants no file authority.
#[cfg(any(feature = "dbus", feature = "gui"))]
pub(super) const MAX_ICON_NAME_BYTES: usize = 128;
#[cfg(any(feature = "dbus", feature = "gui"))]
pub(super) fn simple_theme_name(name: &str) -> bool {
    let b = name.as_bytes();
    if b.is_empty()
        || b.len() > MAX_ICON_NAME_BYTES
        || !b[0].is_ascii_alphanumeric()
        || !b
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(*c, b'.' | b'_' | b'-'))
        || name.contains("..")
        || name.ends_with('.')
    {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    ![
        ".png", ".svg", ".svgz", ".jpeg", ".jpg", ".bmp", ".ico", ".icns", ".webp", ".gif",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub id: u32,
    pub service: String,
    pub summary: String,
    pub body: String,
    pub app_name: String,
    pub app_icon: String,
    pub desktop_entry: String,
    pub image: String,
    pub actions: Vec<String>,
    pub timeout: i32,
    pub urgency: i32,
    pub value: i32,
    pub created: Option<i64>,
    pub updated: Option<i64>,
}

impl Default for Notification {
    fn default() -> Self {
        Self {
            id: 0,
            service: String::new(),
            summary: String::new(),
            body: String::new(),
            app_name: String::new(),
            app_icon: String::new(),
            desktop_entry: String::new(),
            image: String::new(),
            actions: Vec::new(),
            timeout: -1,
            urgency: 1,
            value: -1,
            created: None,
            updated: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub key: String,
    pub label: String,
}

impl Notification {
    pub fn application_key(&self) -> String {
        if !self.desktop_entry.is_empty() {
            self.desktop_entry.clone()
        } else {
            self.app_name.to_lowercase()
        }
    }
    pub fn group_key(&self) -> String {
        let key = self.application_key();
        if key.is_empty() {
            self.app_icon.clone()
        } else {
            key
        }
    }
    pub fn action_list(&self) -> Vec<Action> {
        self.actions
            .as_chunks::<2>()
            .0
            .iter()
            .filter(|p| p[0] != "default")
            .map(|p| Action {
                key: p[0].clone(),
                label: p[1].clone(),
            })
            .collect()
    }
    pub fn has_action(&self, key: &str) -> bool {
        self.actions
            .as_chunks::<2>()
            .0
            .iter()
            .any(|action| action[0] == key)
    }
    pub fn banner_timeout_ms(&self) -> Option<u64> {
        if self.urgency >= 2 || self.timeout == 0 {
            None
        } else if self.timeout > 0 {
            Some((self.timeout as u64).max(MINIMUM_TIMEOUT_MS))
        } else {
            Some(DEFAULT_TIMEOUT_MS)
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(i32)]
pub enum ApplicationMode {
    #[default]
    Banners = 0,
    CenterOnly = 1,
    Off = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum CloseReason {
    Expired = 1,
    DismissedByUser = 2,
    Revoked = 3,
    Undefined = 4,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    pub do_not_disturb: bool,
    pub application_mode: ApplicationMode,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Added(Notification),
    Replaced(Notification),
    Closed { id: u32, reason: CloseReason },
    ActionInvoked { id: u32, key: String },
    HistoryChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotifyError {
    IdExhausted,
    MissingSender,
    GenerationExhausted,
}
impl fmt::Display for NotifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::IdExhausted => "Notification ID space exhausted",
            Self::MissingSender => "Authenticated notification sender missing",
            Self::GenerationExhausted => "Notification generation space exhausted",
        })
    }
}
impl std::error::Error for NotifyError {}

/// Admission failure is distinct from a caller's image preparation failure.
/// Neither consumes an admitted ID/generation or mutates notification state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreparedNotifyError<E> {
    Admission(NotifyError),
    Preparation(E),
}
impl<E> From<NotifyError> for PreparedNotifyError<E> {
    fn from(error: NotifyError) -> Self {
        Self::Admission(error)
    }
}
impl<E: fmt::Display> fmt::Display for PreparedNotifyError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Admission(error) => error.fmt(f),
            Self::Preparation(error) => write!(f, "Notification image preparation failed: {error}"),
        }
    }
}
impl<E: std::error::Error + 'static> std::error::Error for PreparedNotifyError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Admission(error) => Some(error),
            Self::Preparation(error) => Some(error),
        }
    }
}

struct Banner {
    note: Notification,
    generation: u64,
    visible: bool,
    hovered: bool,
    // Elapsed-time comparisons rather than saturating absolute deadlines.
    running: Option<(u64, u64)>,
}

impl Banner {
    fn new(note: Notification, generation: u64) -> Self {
        Self {
            note,
            generation,
            visible: false,
            hovered: false,
            running: None,
        }
    }
    fn reconcile_timer(&mut self, now_ms: u64, restart: bool) {
        let timeout = self.note.banner_timeout_ms();
        if let Some(interval) = timeout.filter(|_| self.visible && !self.hovered) {
            if restart || self.running.is_none() {
                self.running = Some((now_ms, interval));
            }
        } else {
            self.running = None;
        }
    }
    fn replace(&mut self, note: Notification, generation: u64, now_ms: u64) {
        let restart = self.note.summary != note.summary
            || self.note.body != note.body
            || self.note.value != note.value;
        self.note = note;
        self.generation = generation;
        self.reconcile_timer(now_ms, restart);
    }
    fn is_expired(&self, now_ms: u64) -> bool {
        self.running.is_some_and(|(start, duration)| {
            now_ms
                .checked_sub(start)
                .is_some_and(|elapsed| elapsed >= duration)
        })
    }
}

pub struct NotificationState {
    next_id: Option<u32>,
    next_generation: Option<u64>,
    banners: Vec<Banner>,
    // Only active center-only notifications are here; every entry has a row
    // in history. Banner authority lives in the actual banner, not history.
    center: BTreeMap<u32, Notification>,
    history: Vec<Notification>,
    history_generation: u64,
    last: Option<(u32, u64)>,
    suppressed: bool,
}

impl Default for NotificationState {
    fn default() -> Self {
        Self {
            next_id: Some(1),
            next_generation: Some(1),
            banners: Vec::new(),
            center: BTreeMap::new(),
            history: Vec::new(),
            history_generation: 0,
            last: None,
            suppressed: false,
        }
    }
}

impl NotificationState {
    pub fn banners(&self) -> impl Iterator<Item = &Notification> {
        self.banners.iter().map(|banner| &banner.note)
    }
    pub fn history(&self) -> &[Notification] {
        &self.history
    }
    /// Complete current reference set for the sole image-cache owner. Include
    /// all live center notifications, banners, and inert history, not merely
    /// the currently displayed rows. Paths are presentation metadata only.
    pub fn image_references(&self) -> impl Iterator<Item = &str> {
        self.banners()
            .chain(self.center.values())
            .chain(self.history.iter())
            .flat_map(|n| [n.image.as_str(), n.app_icon.as_str()])
            .filter(|path| !path.is_empty())
    }
    pub fn history_generation(&self) -> u64 {
        self.history_generation
    }
    pub fn banners_suppressed(&self) -> bool {
        self.suppressed
    }
    /// Relative delay to the next timer that is actually armed. The shared
    /// runtime can wait on this deadline rather than waking periodically when
    /// all banners are hidden, hovered or persistent.
    pub fn next_expiry_delay_ms(&self, monotonic_ms: u64) -> Option<u64> {
        self.banners
            .iter()
            .filter_map(|banner| banner.running)
            .map(|(start, interval)| {
                if let Some(elapsed) = monotonic_ms.checked_sub(start) {
                    interval.saturating_sub(elapsed)
                } else {
                    // Defensive only: the runtime uses a monotonic clock.
                    start.saturating_sub(monotonic_ms).saturating_add(interval)
                }
            })
            .min()
    }
    pub fn banner_generation(&self, id: u32) -> Option<u64> {
        self.banners
            .iter()
            .find(|b| b.note.id == id)
            .map(|b| b.generation)
    }
    pub fn open(&self, id: u32) -> Option<&Notification> {
        self.banners()
            .find(|n| n.id == id)
            .or_else(|| self.center.get(&id))
    }
    fn history_changed(&mut self, events: &mut Vec<Event>) {
        self.history_generation = self.history_generation.saturating_add(1);
        if !events.contains(&Event::HistoryChanged) {
            events.push(Event::HistoryChanged);
        }
    }
    fn exact_history_row(&self, n: &Notification) -> Option<usize> {
        (n.id != 0)
            .then(|| {
                self.history
                    .iter()
                    .position(|old| old.id == n.id && old.service == n.service)
            })
            .flatten()
    }
    fn add_history(&mut self, mut n: Notification, events: &mut Vec<Event>) {
        // Archived presentation has no live actions. The owner and complete
        // action pairs remain in the separate active center model until closed.
        n.actions.clear();
        if let Some(i) = self.exact_history_row(&n) {
            self.history.remove(i);
        }
        let key = n.group_key();
        if let Some(from) = self.history.iter().position(|old| old.group_key() == key) {
            let len = self.history[from..]
                .iter()
                .take_while(|old| old.group_key() == key)
                .count();
            self.history[..from + len].rotate_left(from);
        }
        self.history.insert(0, n);
        while self.history.len() > HISTORY_LIMIT {
            if let Some(old) = self.history.pop()
                && self
                    .center
                    .get(&old.id)
                    .is_some_and(|active| active.service == old.service)
            {
                self.center.remove(&old.id);
                events.push(Event::Closed {
                    id: old.id,
                    reason: CloseReason::Expired,
                });
            }
        }
        self.history_changed(events);
    }

    /// Startup-only import. Never restore session ownership from disk.
    /// Existing live rows (if any) remain first, like the source async load.
    pub fn replace_history(&mut self, stored: Vec<Notification>) -> Vec<Event> {
        let mut events = Vec::new();
        let remaining = HISTORY_LIMIT.saturating_sub(self.history.len());
        self.history
            .extend(stored.into_iter().take(remaining).map(|mut n| {
                n.id = 0;
                n.actions.clear();
                n
            }));
        let mut group_order = Vec::new();
        for n in &self.history {
            let key = n.group_key();
            if !group_order.contains(&key) {
                group_order.push(key);
            }
        }
        self.history.sort_by_key(|n| {
            group_order
                .iter()
                .position(|k| *k == n.group_key())
                .unwrap_or(usize::MAX)
        });
        self.history_changed(&mut events);
        events
    }

    pub fn remove_history(&mut self, generation: u64, rows: &[usize]) -> Vec<Event> {
        if generation != self.history_generation || generation == u64::MAX {
            return Vec::new();
        }
        let mut rows: Vec<_> = rows
            .iter()
            .copied()
            .filter(|i| *i < self.history.len())
            .collect();
        rows.sort_unstable_by(|a, b| b.cmp(a));
        rows.dedup();
        let mut events = Vec::new();
        if rows.is_empty() {
            return events;
        }
        for i in rows {
            let old = self.history.remove(i);
            if self
                .center
                .get(&old.id)
                .is_some_and(|active| active.service == old.service)
            {
                self.center.remove(&old.id);
                events.push(Event::Closed {
                    id: old.id,
                    reason: CloseReason::DismissedByUser,
                });
            }
        }
        self.history_changed(&mut events);
        events
    }
    pub fn clear_history(&mut self, generation: u64) -> Vec<Event> {
        let rows: Vec<_> = (0..self.history.len()).collect();
        self.remove_history(generation, &rows)
    }

    /// The adapter must populate service from the authenticated wire sender only.
    /// Wall-clock is metadata, while caller-provided monotonic time handles
    /// repeat detection and expiry. Unknown/foreign replacement IDs allocate
    /// a fresh ID. IDs are never reused during this process lifetime.
    pub fn notify(
        &mut self,
        n: Notification,
        replaces_id: u32,
        policy: Policy,
        wall_ms: i64,
        monotonic_ms: u64,
    ) -> Result<(u32, Vec<Event>), NotifyError> {
        match self.notify_prepared(n, replaces_id, policy, wall_ms, monotonic_ms, || {
            Ok::<_, std::convert::Infallible>(None)
        }) {
            Ok(result) => Ok(result),
            Err(PreparedNotifyError::Admission(error)) => Err(error),
            Err(PreparedNotifyError::Preparation(never)) => match never {},
        }
    }

    /// Uses the same admission path as `notify`. Run the caller's one-shot
    /// preparation only for an admitted notification, after the repeat, Off,
    /// owner, ID and generation checks but before any notification mutation.
    /// A preparation error leaves the model (including counters, timers,
    /// history and repeat state) unchanged. External preparation side effects
    /// remain the caller's responsibility. Some(image) sets ONLY image; None
    /// keeps the original input field, including in the legacy notify wrapper.
    pub fn notify_prepared<E>(
        &mut self,
        mut n: Notification,
        replaces_id: u32,
        policy: Policy,
        wall_ms: i64,
        monotonic_ms: u64,
        prepare_image: impl FnOnce() -> Result<Option<String>, E>,
    ) -> Result<(u32, Vec<Event>), PreparedNotifyError<E>> {
        if n.service.is_empty() {
            return Err(NotifyError::MissingSender.into());
        }
        let replaced = self
            .open(replaces_id)
            .filter(|old| old.service == n.service)
            .cloned();
        if replaces_id == 0
            && policy.application_mode != ApplicationMode::Off
            && let Some((id, time)) = self.last
            && monotonic_ms
                .checked_sub(time)
                .is_some_and(|elapsed| elapsed < REPEAT_WINDOW_MS)
            && self.open(id).is_some_and(|old| {
                old.service == n.service
                    && old.app_name == n.app_name
                    && old.summary == n.summary
                    && old.body == n.body
                    && old.actions == n.actions
                    // The pinned source suppresses identical text/actions in
                    // its repeat window. Deliberate correction: urgency,
                    // progress and expiry changes convey new semantics even
                    // with unchanged text (e.g. a DND-hidden note escalates).
                    // Keep unchanged repeats, including inline image policy.
                    && old.urgency == n.urgency
                    && old.value == n.value
                    && old.timeout == n.timeout
            })
        {
            return Ok((id, Vec::new()));
        }
        let id = match &replaced {
            Some(old) => old.id,
            None => self.next_id.ok_or(NotifyError::IdExhausted)?,
        };
        // Off is suppressed before presentation. As in source, an off request
        // for a current same-owner replacement ID leaves that old row intact.
        if policy.application_mode == ApplicationMode::Off {
            if replaced.is_none() {
                self.next_id = id.checked_add(1);
            }
            self.last = None;
            return Ok((id, Vec::new()));
        }
        let generation = self
            .next_generation
            .ok_or(NotifyError::GenerationExhausted)?;
        if let Some(image) = prepare_image().map_err(PreparedNotifyError::Preparation)? {
            n.image = image;
        }
        self.next_generation = generation.checked_add(1);
        if replaced.is_none() {
            self.next_id = id.checked_add(1);
        }
        n.id = id;
        n.created = Some(wall_ms);
        n.updated = None;
        if let Some(old) = &replaced {
            // Source preserves original creation time only for in-place
            // banner replacement; a replaced center row is a new history row.
            if self.banner_generation(id).is_some() {
                n.created = old.created;
            }
            n.updated = Some(wall_ms);
        }
        self.last = Some((id, monotonic_ms));
        let mut events = vec![if replaced.is_some() {
            Event::Replaced(n.clone())
        } else {
            Event::Added(n.clone())
        }];
        if let Some(banner) = self.banners.iter_mut().find(|banner| banner.note.id == id) {
            // Source replaces present banners in-place; DND applies to new
            // arrivals. Suppression drains all banners synchronously.
            banner.replace(n, generation, monotonic_ms);
            return Ok((id, events));
        }
        let center_only = self.suppressed
            || (n.urgency < 2
                && (policy.do_not_disturb
                    || policy.application_mode == ApplicationMode::CenterOnly));
        if center_only {
            self.center.insert(id, n.clone());
            self.add_history(n, &mut events);
        } else {
            // A previously center-only notification is now shown as a banner.
            // Its stale history row must not be able to close the live banner.
            if self.center.remove(&id).is_some()
                && let Some(i) = self.exact_history_row(&n)
            {
                self.history.remove(i);
                self.history_changed(&mut events);
            }
            while self.banners.len() >= MAX_BANNERS {
                let old = self.banners[0].note.id;
                self.close(old, CloseReason::Expired, &mut events);
            }
            self.banners.push(Banner::new(n, generation));
        }
        Ok((id, events))
    }

    fn close(&mut self, id: u32, reason: CloseReason, events: &mut Vec<Event>) {
        if let Some(i) = self.banners.iter().position(|b| b.note.id == id) {
            let b = self.banners.remove(i);
            if reason == CloseReason::Expired {
                self.add_history(b.note, events);
            }
        } else if self.center.remove(&id).is_none() {
            return;
        }
        events.push(Event::Closed { id, reason });
    }

    pub fn revoke(&mut self, sender: &str, id: u32) -> Option<Vec<Event>> {
        if sender.is_empty() || !self.open(id).is_some_and(|n| n.service == sender) {
            return None;
        }
        let mut events = Vec::new();
        self.close(id, CloseReason::Revoked, &mut events);
        Some(events)
    }
    fn banner_mut(&mut self, id: u32, generation: u64) -> Option<&mut Banner> {
        self.banners
            .iter_mut()
            .find(|b| b.note.id == id && b.generation == generation)
    }
    pub fn dismiss_banner(&mut self, id: u32, generation: u64) -> Vec<Event> {
        if self.banner_generation(id) != Some(generation) {
            return Vec::new();
        }
        let mut events = Vec::new();
        self.close(id, CloseReason::DismissedByUser, &mut events);
        events
    }
    pub fn invoke_banner_action(&mut self, id: u32, generation: u64, key: &str) -> Vec<Event> {
        if !self
            .banner_mut(id, generation)
            .is_some_and(|b| b.note.has_action(key))
        {
            return Vec::new();
        }
        let mut events = vec![Event::ActionInvoked {
            id,
            key: key.into(),
        }];
        self.close(id, CloseReason::DismissedByUser, &mut events);
        events
    }
    pub fn click_banner(&mut self, id: u32, generation: u64) -> Vec<Event> {
        if self
            .banner_mut(id, generation)
            .is_some_and(|b| b.note.has_action("default"))
        {
            self.invoke_banner_action(id, generation, "default")
        } else {
            self.dismiss_banner(id, generation)
        }
    }

    pub fn set_banner_visible(
        &mut self,
        id: u32,
        generation: u64,
        visible: bool,
        monotonic_ms: u64,
    ) {
        if let Some(b) = self.banner_mut(id, generation) {
            b.visible = visible;
            b.reconcile_timer(monotonic_ms, false);
        }
    }
    pub fn set_banner_hovered(
        &mut self,
        id: u32,
        generation: u64,
        hovered: bool,
        monotonic_ms: u64,
    ) {
        if let Some(b) = self.banner_mut(id, generation) {
            b.hovered = hovered;
            b.reconcile_timer(monotonic_ms, false);
        }
    }
    pub fn tick(&mut self, monotonic_ms: u64) -> Vec<Event> {
        let ids: Vec<_> = self
            .banners
            .iter()
            .filter(|b| b.is_expired(monotonic_ms))
            .map(|b| b.note.id)
            .collect();
        let mut events = Vec::new();
        for id in ids {
            self.close(id, CloseReason::Expired, &mut events);
        }
        events
    }
    pub fn set_suppressed(&mut self, suppressed: bool) -> Vec<Event> {
        if self.suppressed == suppressed {
            return Vec::new();
        }
        self.suppressed = suppressed;
        let mut events = Vec::new();
        if suppressed {
            // Like source lock/center suppression, drain currently visible or
            // waiting banners exactly once, but keep an inert history row.
            while let Some(banner) = self.banners.first() {
                self.close(banner.note.id, CloseReason::Expired, &mut events);
            }
        }
        events
    }
}
#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;

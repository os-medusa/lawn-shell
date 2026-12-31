// SPDX-License-Identifier: GPL-3.0-only
// Historical source notice (Lawn Compositor SOURCE-NOTICES.txt):
// Copyright 2026 Reion Wong <reionwong@gmail.com>
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file. Original terms: LICENSES/Cutefish-BSD-3-Clause.txt.
//! Pure picker projection from pinned compositor clipboard_history.rs and
//! clipboard_picker_view.rs. This module emits local semantic intents only;
//! Copy/Paste are not clipboard writes or synthetic input. The owning host
//! must validate actual session and selection delivery contracts separately.
use super::content::{ClipboardEntry, DEFAULT_LIMIT, INDEXED_TEXT_LENGTH, Kind};
use icu_casemap::CaseMapper;
use lawn_toolkit::base::{i18n, locale::Locale, strings};
use std::collections::BTreeSet;

/// Raw external projection input must be bounded before fold/clone.
pub fn valid_snapshot(entries: &[ClipboardEntry]) -> bool {
    if entries.len() > DEFAULT_LIMIT {
        return false;
    }
    let mut total = 0usize;
    let mut seen = BTreeSet::new();
    for entry in entries {
        if super::content::validate_entry(entry).is_err() || !seen.insert(entry.key.as_str()) {
            return false;
        }
        for x in [&entry.key, &entry.text, &entry.image_type]
            .into_iter()
            .chain(entry.files.iter())
        {
            let Some(next) = total.checked_add(x.len().saturating_add(3)) else {
                return false;
            };
            total = next;
            if total > super::content::MAX_INDEX_BYTES {
                return false;
            }
        }
    }
    true
}

pub const TITLE_LENGTH: usize = 300;
pub const PAGE_ROWS: i32 = 6;
const MAX_FILTER_BYTES: usize = 32 * 1024;

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or("")
}

// ICU4X compiled Unicode simple case folding is the same operation as the
// source ICU4C u_foldCase per scalar (not full string fold or lowercase).
// Exact newly introduced Unicode mappings can differ by ICU data version.
fn fold(s: &str) -> String {
    let mapper = CaseMapper::new();
    s.chars().map(|c| mapper.simple_fold(c)).collect()
}

fn matches(entry: &ClipboardEntry, folded_filter: &str) -> bool {
    folded_filter.is_empty()
        || match entry.kind {
            Kind::Text => fold(super::content::left_utf16(&entry.text, INDEXED_TEXT_LENGTH))
                .contains(folded_filter),
            Kind::Files => entry
                .files
                .iter()
                .any(|p| fold(file_name(p)).contains(folded_filter)),
            Kind::Image => false,
        }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleMessage {
    ImageTime,
    Files { n: u64 },
}

impl TitleMessage {
    pub fn neutral_pattern(self) -> &'static str {
        match self {
            Self::ImageTime => "Image, {time}",
            Self::Files { n: 1 } => "{n} File",
            Self::Files { .. } => "{n} Files",
        }
    }
}

/// Explicit translation and time-formatting seams keep locale/date selection
/// in the owning runtime. Source copies wall milliseconds into metadata and
/// formats image time using epoch seconds truncated toward zero.
pub fn title(
    entry: &ClipboardEntry,
    locale: &Locale,
    translate: impl FnOnce(TitleMessage) -> String,
    short_time: impl FnOnce(i64, &Locale) -> String,
) -> String {
    if super::content::validate_entry(entry).is_err() {
        return String::new();
    }
    match entry.kind {
        Kind::Text => {
            let units: Vec<_> = entry.text.encode_utf16().take(TITLE_LENGTH).collect();
            strings::simplified(&strings::utf16_to_utf8(&units))
        }
        Kind::Image => {
            let time = entry
                .copied
                .map(|ms| short_time(ms / 1000, locale))
                .unwrap_or_default();
            i18n::format(&translate(TitleMessage::ImageTime), &[("time", &time)])
        }
        Kind::Files if entry.files.len() == 1 => file_name(&entry.files[0]).into(),
        Kind::Files => {
            let n = entry.files.len() as u64;
            let number = locale.format_integer(i64::try_from(n).unwrap_or(i64::MAX));
            i18n::format(&translate(TitleMessage::Files { n }), &[("n", &number)])
        }
    }
}

/// Preview text is the indexed text, not the full clipboard body. Images
/// use a separately authorized future preview reader. File icons are not
/// resolved by dereferencing client-supplied local file paths.
pub fn detail(entry: &ClipboardEntry) -> Option<&str> {
    (entry.kind != Kind::Image && super::content::validate_entry(entry).is_ok())
        .then_some(entry.text.as_str())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmptyReason {
    ClipboardIsEmpty,
    NoResults,
}

impl EmptyReason {
    pub fn msgid(self) -> &'static str {
        match self {
            Self::ClipboardIsEmpty => "Clipboard Is Empty",
            Self::NoResults => "No Results",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowPin {
    projection: u64,
    store_generation: u64,
    index: usize,
    key: String,
}

impl RowPin {
    pub fn key(&self) -> &str {
        &self.key
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClearPin {
    projection: u64,
    store_generation: u64,
    confirmation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerKey {
    Escape,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Enter { shift: bool },
    Delete { shift: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerAction {
    None,
    Close,
    Copy(RowPin),
    Paste(RowPin),
    Remove(RowPin),
    Clear(ClearPin),
}

#[derive(Default)]
pub struct PickerState {
    filter: String,
    rows: Vec<usize>,
    current: usize,
    store_generation: u64,
    projection: u64,
    confirmation: u64,
    confirming: bool,
    pending_clear: Option<ClearPin>,
    history_empty: bool,
}

impl PickerState {
    pub fn filter(&self) -> &str {
        &self.filter
    }
    pub fn rows(&self) -> &[usize] {
        &self.rows
    }
    pub fn current_index(&self) -> Option<usize> {
        (!self.rows.is_empty()).then_some(self.current)
    }
    pub fn confirming_clear(&self) -> bool {
        self.confirming
    }
    pub fn empty_reason(&self) -> Option<EmptyReason> {
        self.rows.is_empty().then_some(if self.history_empty {
            EmptyReason::ClipboardIsEmpty
        } else {
            EmptyReason::NoResults
        })
    }

    pub fn refresh(&mut self, entries: &[ClipboardEntry], store_generation: u64) {
        // Any rebind invalidates delayed row and destructive confirmation
        // intents; in particular a new capture must not be cleared by an
        // overlay confirmed against the older history.
        self.confirming = false;
        self.pending_clear = None;
        self.projection = self.projection.saturating_add(1);
        self.store_generation = store_generation;
        self.history_empty = entries.is_empty();
        if !valid_snapshot(entries) {
            self.rows.clear();
            self.current = 0;
            self.history_empty = true;
            return;
        }
        let folded = fold(&self.filter);
        self.rows = entries
            .iter()
            .take(DEFAULT_LIMIT)
            .enumerate()
            .filter_map(|(index, entry)| matches(entry, &folded).then_some(index))
            .collect();
        self.current = self.current.min(self.rows.len().saturating_sub(1));
    }

    pub fn reset(&mut self, entries: &[ClipboardEntry], store_generation: u64) {
        self.filter.clear();
        self.current = 0;
        self.refresh(entries, store_generation);
    }

    pub fn set_filter(
        &mut self,
        filter: &str,
        entries: &[ClipboardEntry],
        store_generation: u64,
    ) -> bool {
        if self.confirming || filter.len() > MAX_FILTER_BYTES || self.filter == filter {
            return false;
        }
        self.filter = filter.into();
        self.current = 0;
        self.refresh(entries, store_generation);
        true
    }

    pub fn select(&mut self, index: i32) {
        self.pending_clear = None;
        if !self.rows.is_empty() && !self.confirming {
            self.current = index.clamp(0, self.rows.len() as i32 - 1) as usize;
        }
    }

    pub fn pin_row(
        &self,
        index: usize,
        entries: &[ClipboardEntry],
        store_generation: u64,
    ) -> Option<RowPin> {
        if self.confirming
            || self.projection == u64::MAX
            || self.store_generation != store_generation
        {
            return None;
        }
        let item = entries.get(*self.rows.get(index)?)?;
        super::content::validate_entry(item).ok()?;
        Some(RowPin {
            projection: self.projection,
            store_generation,
            index,
            key: item.key.clone(),
        })
    }

    pub fn pin_current(&self, entries: &[ClipboardEntry], store_generation: u64) -> Option<RowPin> {
        self.pin_row(self.current_index()?, entries, store_generation)
    }

    pub fn accepts_row_pin(
        &self,
        pin: &RowPin,
        entries: &[ClipboardEntry],
        store_generation: u64,
    ) -> bool {
        self.pin_row(pin.index, entries, store_generation).as_ref() == Some(pin)
    }

    /// One-shot local confirmation only; the host must still prove trusted
    /// current session authority and call the exact store generation.
    pub fn take_clear_pin(&mut self, pin: &ClearPin, store_generation: u64) -> bool {
        let current = self.pending_clear.take();
        current.as_ref() == Some(pin)
            && self.projection != u64::MAX
            && self.store_generation == store_generation
            && pin.store_generation == store_generation
            && pin.projection == self.projection
    }

    pub fn handle_key(
        &mut self,
        key: PickerKey,
        entries: &[ClipboardEntry],
        store_generation: u64,
    ) -> PickerAction {
        if store_generation != self.store_generation || self.projection == u64::MAX {
            return PickerAction::None;
        }
        // Every subsequent interaction invalidates a pending clear response.
        self.pending_clear = None;
        if self.confirming {
            return match key {
                PickerKey::Escape => {
                    self.confirming = false;
                    PickerAction::None
                }
                PickerKey::Enter { .. } => {
                    self.confirming = false;
                    if self.confirmation == u64::MAX {
                        return PickerAction::None;
                    }
                    let pin = ClearPin {
                        projection: self.projection,
                        store_generation,
                        confirmation: self.confirmation,
                    };
                    self.pending_clear = Some(pin);
                    PickerAction::Clear(pin)
                }
                _ => PickerAction::None,
            };
        }
        let current = self.current as i32;
        let count = self.rows.len() as i32;
        match key {
            PickerKey::Escape if self.filter.is_empty() => return PickerAction::Close,
            PickerKey::Escape => {
                self.set_filter("", entries, store_generation);
            }
            PickerKey::Up => self.select(current - 1),
            PickerKey::Down => self.select(current + 1),
            PickerKey::PageUp => self.select(current - PAGE_ROWS),
            PickerKey::PageDown => self.select(current + PAGE_ROWS),
            PickerKey::Home => self.select(0),
            PickerKey::End => self.select(count - 1),
            PickerKey::Enter { shift } => {
                if let Some(pin) = self.pin_current(entries, store_generation) {
                    return if shift {
                        PickerAction::Copy(pin)
                    } else {
                        PickerAction::Paste(pin)
                    };
                }
            }
            PickerKey::Delete { shift: true } => {
                if !self.history_empty {
                    self.confirmation = self.confirmation.saturating_add(1);
                    self.confirming = self.confirmation != u64::MAX;
                }
            }
            PickerKey::Delete { shift: false } => {
                if let Some(pin) = self.pin_current(entries, store_generation) {
                    return PickerAction::Remove(pin);
                }
            }
        }
        PickerAction::None
    }
}

#[cfg(test)]
#[path = "picker_tests.rs"]
mod tests;

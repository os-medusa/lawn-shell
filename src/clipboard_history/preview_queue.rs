// SPDX-License-Identifier: GPL-3.0-only
//! Local correlation/cache for the pinned clipboard picker's lazy image rows.
//! Source image cache: lawn-compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321
//! src/shell/clipboard/clipboard_picker_images.rs. Separate module state;
//! no worker, file, runtime, screenshot, clipboard or path I/O here.
//! Caller must prove current active unlocked session, configured visible
//! frame, actual visible row mapping and exact store incarnation. This is a
//! bounded presentation queue, never a source of authorization itself.
use super::{
    content::{ClipboardEntry, Kind, validate_entry},
    image_preview::{PreviewBox, PreviewPixels, PreviewRequest},
};
use lawn_toolkit::ui::bitmap::Bitmap;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

/// 440px source picker has roughly ten visible 36px rows. A strict bound
/// permits a small overscan without eagerly decoding the full history.
pub const MAX_VISIBLE_ROWS: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Context {
    frame: u64,
    revision: u64,
    generation: u64,
    pane: PreviewBox,
    selected: Option<String>,
    visible: BTreeSet<String>,
}
impl Context {
    fn contains(&self, key: &str) -> bool {
        self.selected.as_deref() == Some(key) || self.visible.contains(key)
    }
    fn correlates(&self, r: &PreviewRequest) -> bool {
        self.frame == r.frame()
            && self.revision == r.view_revision()
            && self.generation == r.generation()
            && self.contains(r.key())
    }
}
struct Pending {
    request: PreviewRequest,
    selected: bool,
    valid: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Completion {
    Ready,
    Unavailable,
    Retired,
    Unrelated,
    Faulted,
}

/// At most one existing-worker job outstanding, including an invalidated
/// request waiting for its exact completion/cancellation acknowledgement.
/// Retaining the slot prevents stale work from multiplying across rebinds.
#[derive(Default)]
pub struct PreviewQueue {
    context: Option<Context>,
    projection_retired: bool,
    high: Option<(u64, u64)>,
    blocked_frame: u64,
    serial: u64,
    pending: Option<Pending>,
    selected: Option<PreviewPixels>,
    thumbnails: BTreeMap<String, Bitmap<'static>>,
    unavailable: BTreeSet<String>,
}
fn png_key(entry: &ClipboardEntry) -> Option<&str> {
    (entry.kind == Kind::Image && entry.image_type == "image/png").then_some(entry.key.as_str())
}
impl PreviewQueue {
    /// The selected model entry and current *actually visible* rows must be
    /// supplied by the owner after frame/input admission. No history-wide
    /// request construction and no bulk loading. Same frame/revision may
    /// report new scroll visibility, but not a new selected row or pane/gen.
    pub fn bind(
        &mut self,
        frame: u64,
        revision: u64,
        generation: u64,
        selected: Option<&ClipboardEntry>,
        visible: &[&ClipboardEntry],
        pane: PreviewBox,
    ) -> bool {
        if frame <= self.blocked_frame
            || self.high.is_some_and(|high| {
                (frame, revision) < high || (self.projection_retired && (frame, revision) == high)
            })
        {
            return false;
        }
        if frame == 0
            || frame == u64::MAX
            || revision == 0
            || revision == u64::MAX
            || generation == u64::MAX
            || visible.len() > MAX_VISIBLE_ROWS
        {
            self.block(frame);
            return false;
        }
        let mut seen = BTreeSet::new();
        let mut keys = BTreeSet::new();
        for e in visible {
            if validate_entry(e).is_err() || !seen.insert(e.key.as_str()) {
                self.block(frame);
                return false;
            }
            if let Some(key) = png_key(e) {
                keys.insert(key.to_owned());
            }
        }
        let selected = match selected {
            Some(e)
                if validate_entry(e).is_err()
                    || visible.iter().any(|v| v.key == e.key && *v != e) =>
            {
                self.block(frame);
                return false;
            }
            Some(e) => png_key(e).map(str::to_owned),
            None => None,
        };
        let next = Context {
            frame,
            revision,
            generation,
            pane,
            selected,
            visible: keys,
        };
        if let Some(old) = self.context.as_ref() {
            if old.frame == frame
                && (generation < old.generation
                    || (old.revision == revision
                        && (old.generation != generation
                            || old.pane != pane
                            || old.selected != next.selected)))
            {
                self.block(frame);
                return false;
            }
            if old == &next {
                return true;
            }
        }
        // Any changed visibility/context retires the outstanding response,
        // even if scroll/selection returns to its original identity before
        // worker completion. The physical slot remains occupied.
        if let Some(pending) = self.pending.as_mut() {
            pending.valid = false;
        }
        let same_storage = self
            .context
            .as_ref()
            .is_some_and(|old| old.frame == frame && old.generation == generation);
        let same_selected = self.context.as_ref().is_some_and(|old| {
            old.frame == frame
                && old.revision == revision
                && old.generation == generation
                && old.pane == pane
                && old.selected == next.selected
        });
        if !same_selected {
            self.selected = None;
        }
        if same_storage {
            // Already admitted immutable pixels can be reused only for the
            // same key, frame and store generation, and only while visible.
            self.thumbnails.retain(|key, _| next.visible.contains(key));
            self.unavailable.retain(|key| next.contains(key));
            // The verified selected detail already owns its thumbnail.
            // Scrolling its row away prunes the list cache, not the exact
            // current selected pixels. Restore only when that row is
            // actually visible again; never schedule another decode.
            if same_selected
                && let Some(pixels) = self.selected.as_ref()
                && next.visible.contains(pixels.request().key())
            {
                self.thumbnails
                    .entry(pixels.request().key().to_owned())
                    .or_insert_with(|| pixels.thumbnail().clone());
            }
        } else {
            self.thumbnails.clear();
            self.unavailable.clear();
        }
        self.high = Some((frame, revision));
        self.context = Some(next);
        self.projection_retired = false;
        true
    }
    fn block(&mut self, frame: u64) {
        self.blocked_frame = self.blocked_frame.max(frame);
        self.revoke();
    }
    /// A local UI revision changed before the next current configured draw.
    /// Retire old presentation immediately, keep only bounded previous-frame
    /// thumbnail data for later same frame+store reuse, and wait for a new
    /// revision bind. This does not authorize a subsequent frame by itself.
    pub fn retire_projection(&mut self) {
        self.projection_retired = true;
        if let Some(pending) = self.pending.as_mut() {
            pending.valid = false;
        }
        self.selected = None;
    }
    pub fn matches_scope(&self, frame: u64, revision: u64, generation: u64) -> bool {
        !self.projection_retired
            && self.context.as_ref().is_some_and(|c| {
                c.frame == frame && c.revision == revision && c.generation == generation
            })
    }
    /// No images after lock/hide/host loss. A fresh frame must be separately
    /// admitted by the caller. An outstanding old job cannot free the slot
    /// merely because its frame retired; await exact worker acknowledgement.
    pub fn revoke(&mut self) {
        self.projection_retired = true;
        if let Some(c) = self.context.take() {
            self.blocked_frame = self.blocked_frame.max(c.frame);
        }
        if let Some(pending) = self.pending.as_mut() {
            pending.valid = false;
        }
        self.selected = None;
        self.thumbnails.clear();
        self.unavailable.clear();
    }
    fn enqueue(&mut self, key: String, selected: bool, pane: PreviewBox) -> Option<PreviewRequest> {
        let c = self.context.as_ref()?;
        if self.projection_retired || self.pending.is_some() || self.unavailable.contains(&key) {
            return None;
        }
        let Some(serial) = self.serial.checked_add(1).filter(|n| *n != u64::MAX) else {
            self.revoke();
            return None;
        };
        let r = PreviewRequest::new(c.frame, serial, c.revision, c.generation, &key, pane)?;
        self.serial = serial;
        self.pending = Some(Pending {
            request: r.clone(),
            selected,
            valid: true,
        });
        Some(r)
    }
    /// Caller explicitly requests current selected detail. No automatic I/O.
    pub fn request_selected(&mut self) -> Option<PreviewRequest> {
        let c = self.context.as_ref()?;
        if self.selected.is_some() {
            return None;
        }
        let key = c.selected.clone()?;
        let pane = c.pane;
        self.enqueue(key, true, pane)
    }
    /// Caller explicitly requests one currently visible row. Selected detail
    /// has priority; thumbnail-only requests use the source 48px extent.
    pub fn request_visible(&mut self, key: &str) -> Option<PreviewRequest> {
        let c = self.context.as_ref()?;
        if !c.visible.contains(key)
            || self.thumbnails.contains_key(key)
            || c.selected.as_deref() == Some(key)
            || (self.selected.is_none()
                && c.selected
                    .as_ref()
                    .is_some_and(|k| !self.unavailable.contains(k)))
        {
            return None;
        }
        self.enqueue(
            key.into(),
            false,
            PreviewBox::new(48, 48).expect("source thumbnail bounds"),
        )
    }
    /// Consume exact single worker completion only. `Ok(None)` is an inert
    /// unavailable preview, not a retry instruction. Current worker errors
    /// revoke the presentation and require a genuinely fresh owner/frame;
    /// the host must distinguish storage/decoder errors before reopen.
    pub fn complete(
        &mut self,
        ticket: &PreviewRequest,
        result: io::Result<Option<PreviewPixels>>,
    ) -> Completion {
        if !self.pending.as_ref().is_some_and(|p| &p.request == ticket) {
            return Completion::Unrelated;
        }
        let pending = self.pending.take().expect("matching pending request");
        if !pending.valid || !self.context.as_ref().is_some_and(|c| c.correlates(ticket)) {
            return Completion::Retired;
        }
        let pixels = match result {
            Ok(Some(pixels)) if pixels.request() == ticket => pixels,
            Ok(None) => {
                self.unavailable.insert(ticket.key().into());
                return Completion::Unavailable;
            }
            Ok(Some(_)) | Err(_) => {
                self.revoke();
                return Completion::Faulted;
            }
        };
        let c = self.context.as_ref().expect("correlated current context");
        if pending.selected && c.selected.as_deref() != Some(ticket.key()) {
            return Completion::Retired;
        }
        if c.visible.contains(ticket.key()) {
            // Only current visible keys can enter; set cap is invariant.
            self.thumbnails
                .insert(ticket.key().into(), pixels.thumbnail().clone());
        }
        if pending.selected {
            self.selected = Some(pixels);
        }
        Completion::Ready
    }
    /// Exact worker cancellation acknowledgement after host retirement.
    /// No preview is published; unrelated acknowledgement cannot unlock.
    pub fn cancelled(&mut self, ticket: &PreviewRequest) -> Completion {
        if !self.pending.as_ref().is_some_and(|p| &p.request == ticket) {
            return Completion::Unrelated;
        }
        let pending = self.pending.take().expect("matching pending request");
        if !pending.valid {
            return Completion::Retired;
        }
        // A cancelled active job is unavailable for this scope rather than
        // immediately restarting it on the next render.
        self.unavailable.insert(ticket.key().into());
        Completion::Unavailable
    }
    pub fn selected(&self) -> Option<&PreviewPixels> {
        if self.projection_retired {
            return None;
        }
        self.selected.as_ref()
    }
    pub fn thumbnail(&self, key: &str) -> Option<&Bitmap<'static>> {
        if self.projection_retired {
            return None;
        }
        self.context
            .as_ref()?
            .visible
            .contains(key)
            .then(|| self.thumbnails.get(key))
            .flatten()
    }
    pub fn in_flight(&self) -> bool {
        self.pending.is_some()
    }
}

#[cfg(test)]
#[path = "preview_queue_tests.rs"]
mod tests;

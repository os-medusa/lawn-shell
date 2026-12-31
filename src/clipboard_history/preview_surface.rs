// SPDX-License-Identifier: GPL-3.0-only
//! Toolkit-only image presentation for the clipboard picker. Source composition:
//! lawn-compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321
//! src/shell/clipboard/{clipboard_picker_images,clipboard_picker_view,picker_content}.rs.
//! All pixels come from the exact bounded worker preview result. No arbitrary
//! path load, clipboard access, new renderer or independent window here.
use super::{
    content::ClipboardEntry,
    image_preview::{PreviewBox, PreviewPixels, PreviewRequest},
    preview_queue::{Completion, PreviewQueue},
};
use gpui::{AnyElement, ElementId, div, prelude::*, px};
use lawn_toolkit::ui::{
    bitmap::{Bitmap, Format},
    image_view::{FillMode, ImageView, Status},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

struct Asset {
    view: ImageView,
    width: i32,
    height: i32,
}
impl Asset {
    fn new(bitmap: &Bitmap<'static>, max_side: i32) -> Option<Self> {
        let (width, height) = (bitmap.width(), bitmap.height());
        if bitmap.is_null()
            || bitmap.format() != Format::Argb32Premultiplied
            || width <= 0
            || height <= 0
            || width > max_side
            || height > max_side
        {
            return None;
        }
        let view = ImageView::default();
        view.set_fill_mode(FillMode::Stretch);
        // Toolkit converts premultiplied Bitmap to its own native Image.
        // Empty source path always; the renderer receives only in-memory data.
        view.set_image(&bitmap.to_image(), 1.);
        (view.status() == Status::Ready).then_some(Self {
            view,
            width,
            height,
        })
    }
    fn clear(&self) {
        // Old painted element clones share this retained ImageView. Clear its
        // contents before dropping the last owner, not merely our map entry.
        self.view.set_pixels(0, 0, &[], 0, true, 1.);
    }
    fn element(
        &self,
        id: impl Into<ElementId>,
        width: f64,
        height: f64,
        top: bool,
    ) -> Option<AnyElement> {
        if !width.is_finite()
            || !height.is_finite()
            || width <= 0.
            || height <= 0.
            || width > 4096.
            || height > 4096.
            || self.view.status() != Status::Ready
        {
            return None;
        }
        let ratio = (width / f64::from(self.width)).min(height / f64::from(self.height));
        let w = (f64::from(self.width) * ratio) as f32;
        let h = (f64::from(self.height) * ratio) as f32;
        Some(
            div()
                .w(px(width as f32))
                .h(px(height as f32))
                .overflow_hidden()
                .flex()
                .justify_center()
                .when(top, |d| d.items_start())
                .when(!top, |d| d.items_center())
                .child(div().w(px(w)).h(px(h)).child(self.view.element(id)))
                .into_any_element(),
        )
    }
}
struct SelectedAsset {
    request: PreviewRequest,
    asset: Asset,
}

/// Retained native view resources only for the exact bounded PreviewQueue.
/// The shared host owns scheduling one request on its existing serial worker.
#[derive(Default)]
pub struct PreviewSurface {
    queue: PreviewQueue,
    selected: Option<SelectedAsset>,
    thumbs: BTreeMap<String, Asset>,
    native_unavailable: BTreeSet<String>,
    selected_attempted: Option<PreviewRequest>,
    dirty: bool,
}
impl PreviewSurface {
    fn clear_native(&mut self) {
        if self.selected.is_some() || !self.thumbs.is_empty() {
            self.dirty = true;
        }
        self.selected_attempted = None;
        self.native_unavailable.clear();
        if let Some(old) = self.selected.take() {
            old.asset.clear();
        }
        for a in self.thumbs.values() {
            a.clear();
        }
        self.thumbs.clear();
    }
    pub fn retire_projection(&mut self) {
        self.queue.retire_projection();
        self.clear_native();
    }
    pub fn revoke(&mut self) {
        self.queue.revoke();
        self.clear_native();
    }
    pub fn bind(
        &mut self,
        frame: u64,
        revision: u64,
        generation: u64,
        selected: Option<&ClipboardEntry>,
        visible: &[&ClipboardEntry],
        pane: PreviewBox,
    ) -> bool {
        let admitted = self
            .queue
            .bind(frame, revision, generation, selected, visible, pane);
        if admitted {
            self.sync(visible.iter().map(|e| e.key.as_str()));
        } else {
            self.sync(std::iter::empty());
        }
        admitted
    }
    fn sync<'a>(&mut self, keys: impl Iterator<Item = &'a str>) {
        let mut changed = false;
        self.thumbs.retain(|key, asset| {
            let keep = self.queue.thumbnail(key).is_some();
            if !keep {
                asset.clear();
                changed = true;
            }
            keep
        });
        self.native_unavailable
            .retain(|key| self.queue.thumbnail(key).is_some());
        for key in keys {
            if self.thumbs.contains_key(key) || self.native_unavailable.contains(key) {
                continue;
            }
            if let Some(bitmap) = self.queue.thumbnail(key) {
                if let Some(asset) = Asset::new(bitmap, 48) {
                    self.thumbs.insert(key.into(), asset);
                    changed = true;
                } else {
                    self.native_unavailable.insert(key.into());
                }
            }
        }
        let next = self.queue.selected();
        if self.selected_attempted.as_ref() != next.map(PreviewPixels::request) {
            if let Some(old) = self.selected.take() {
                old.asset.clear();
                changed = true;
            }
            self.selected_attempted = next.map(|p| p.request().clone());
            self.selected = next.and_then(|p| {
                Asset::new(p.preview(), 2048).map(|asset| SelectedAsset {
                    request: p.request().clone(),
                    asset,
                })
            });
            changed |= self.selected.is_some();
        }
        self.dirty |= changed;
    }
    /// Only a changed native asset asks for another draw; repeated same-scope
    /// viewport request does not itself create a redraw loop.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }
    pub fn request_selected(&mut self) -> Option<PreviewRequest> {
        self.queue.request_selected()
    }
    pub fn request_visible(&mut self, key: &str) -> Option<PreviewRequest> {
        self.queue.request_visible(key)
    }
    pub fn complete(
        &mut self,
        ticket: &PreviewRequest,
        result: io::Result<Option<PreviewPixels>>,
    ) -> Completion {
        let outcome = self.queue.complete(ticket, result);
        if matches!(
            outcome,
            Completion::Ready | Completion::Faulted | Completion::Unavailable
        ) {
            self.sync(std::iter::once(ticket.key()));
        }
        outcome
    }
    pub fn cancelled(&mut self, ticket: &PreviewRequest) -> Completion {
        self.queue.cancelled(ticket)
    }
    pub fn thumbnail(
        &self,
        frame: u64,
        revision: u64,
        generation: u64,
        key: &str,
        row: usize,
    ) -> Option<AnyElement> {
        if !self.queue.matches_scope(frame, revision, generation)
            || self.queue.thumbnail(key).is_none()
        {
            return None;
        }
        self.thumbs
            .get(key)?
            .element(("clipboard-thumb", row), 24., 24., false)
    }
    pub fn selected(
        &self,
        frame: u64,
        revision: u64,
        generation: u64,
        key: &str,
        width: f64,
        height: f64,
    ) -> Option<AnyElement> {
        if !self.queue.matches_scope(frame, revision, generation) {
            return None;
        }
        let current = self.queue.selected()?;
        let selected = self.selected.as_ref()?;
        if current.request() != &selected.request || selected.request.key() != key {
            return None;
        }
        selected
            .asset
            .element("clipboard-image-preview", width, height, true)
    }
}
impl Drop for PreviewSurface {
    fn drop(&mut self) {
        self.clear_native();
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::*;
    use crate::clipboard_history::{
        content::{ClipboardPayload, DEFAULT_LIMIT},
        image_preview::load_preview,
        store::ClipboardStore,
    };
    use gpui::TestAppContext;
    use lawn_toolkit::base::file::TemporaryDirectory;
    #[gpui::test]
    fn verified_native_image_is_retired_even_from_previously_painted_clone(
        cx: &mut TestAppContext,
    ) {
        cx.update(lawn_toolkit::ui::init);
        let tmp = TemporaryDirectory::new().unwrap();
        let mut store = ClipboardStore::open(tmp.path().join("history"), DEFAULT_LIMIT).unwrap();
        let mut png = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png, 2, 3);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header()
                .unwrap()
                .write_image_data(&[64; 18])
                .unwrap();
        }
        let payload: ClipboardPayload = vec![(b"image/png".to_vec(), png)];
        store.add(&payload, Some(1)).unwrap();
        let row = &store.entries()[0];
        let generation = store.generation();
        let mut surface = PreviewSurface::default();
        assert!(surface.bind(
            1,
            1,
            generation,
            Some(row),
            &[row],
            PreviewBox::new(100, 100).unwrap()
        ));
        let request = surface.request_selected().unwrap();
        assert_eq!(
            surface.complete(&request, load_preview(&store, request.clone())),
            Completion::Ready
        );
        assert!(surface.thumbnail(1, 1, generation, &row.key, 0).is_some());
        assert!(
            surface
                .selected(1, 1, generation, &row.key, 100., 100.)
                .is_some()
        );
        assert!(
            surface
                .selected(1, 2, generation, &row.key, 100., 100.)
                .is_none()
        );
        let old = surface.selected.as_ref().unwrap().asset.view.clone();
        assert_eq!(old.status(), Status::Ready);
        surface.retire_projection();
        assert_eq!(old.status(), Status::Null);
        assert!(surface.thumbnail(1, 1, generation, &row.key, 0).is_none());
        assert!(
            surface
                .selected(1, 1, generation, &row.key, 100., 100.)
                .is_none()
        );
        assert!(surface.bind(
            1,
            2,
            generation,
            Some(row),
            &[row],
            PreviewBox::new(100, 100).unwrap()
        ));
        assert!(surface.thumbnail(1, 2, generation, &row.key, 0).is_some());
        assert!(
            surface
                .selected(1, 2, generation, &row.key, 100., 100.)
                .is_none()
        );
        surface.revoke();
        assert!(surface.thumbnail(1, 2, generation, &row.key, 0).is_none());
    }
}

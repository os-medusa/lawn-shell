// SPDX-License-Identifier: GPL-3.0-only
//! Source tray art from lawn-panel 0df756f4 panel.rs::tray_image and bar.rs.
//! Existing shared stock Toolkit only. No watcher, service/path read or
//! native receipt created here. Actual appearance-dependent monochrome
//! tint awaits the confirmed host appearance; preserve source colors.
use super::{
    model::{Intent, Operation, PanelModel, Projection, Stamp, TrayItem, TrayKey},
    tray::{Pixmap, Presented},
    view::Dispatch,
};
use crate::application_icons;
use gpui::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, Styled, Window, div, px,
};
use lawn_toolkit::ui::{
    controls,
    image_view::{FillMode, ImageView, Status as ImageStatus},
};
use std::{cell::Cell, rc::Rc};

const MAX_DRAWN: usize = 32;
const MAX_SIDE: u32 = 512;
const MAX_PIXMAP_BYTES: usize = 16 * 1024 * 1024;
const ICON_SIZE: u32 = 16;
pub(super) const TRAY_WIDTH: f32 = 40.;

/// The trusted shared host supplies a genuine current configured-frame
/// serial. This local value cannot prove Wayland presentation or focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FramePin {
    pub stamp: Stamp,
    pub serial: u64,
}
/// Revocable local frame witness, shared by all of the current strip's
/// proposal callbacks. Retaining it cannot keep a frame or tray source
/// alive, and it is not a native input or presentation receipt.
#[derive(Clone)]
pub(super) struct FrameGuard {
    pin: FramePin,
    current: Rc<Cell<Option<FramePin>>>,
    #[cfg(feature = "dbus")]
    liveness: Option<super::tray_source::TrayLiveness>,
}
impl FrameGuard {
    pub(super) fn is_current(&self) -> bool {
        if self.current.get() != Some(self.pin) {
            return false;
        }
        #[cfg(feature = "dbus")]
        if self.liveness.as_ref().is_some_and(|live| !live.is_live()) {
            return false;
        }
        true
    }
}
/// Borrowed from an exact active frame's asset during synchronous render.
/// No public/raw theme-name entrypoint or fabricated catalog entry.
pub(crate) struct TrayThemeRef<'a>(&'a str);
impl TrayThemeRef<'_> {
    pub(crate) fn name(&self) -> &str {
        self.0
    }
}
struct Asset {
    row: TrayItem,
    name: Option<String>,
    image: Option<ImageView>,
}
impl Asset {
    fn new(item: &Presented) -> Self {
        let image = item.pixmap.as_ref().and_then(|p| {
            let words: Vec<u32> = p
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .map(|[r, g, b, a]| u32::from_be_bytes([*a, *r, *g, *b]))
                .collect();
            let view = ImageView::default();
            view.set_fill_mode(FillMode::PreserveAspectFit);
            // Toolkit accepts straight ARGB words (false = not premultiplied).
            // In-memory only; actual image path remains empty.
            view.set_pixels(p.width, p.height, &words, p.width as usize * 4, false, 1.);
            (view.status() == ImageStatus::Ready).then_some(view)
        });
        Self {
            row: item.row.clone(),
            name: item.icon_name.clone(),
            image,
        }
    }
    fn clear(&self) {
        if let Some(image) = &self.image {
            // Old retained ImageView clones now see Null; no claim about GPU
            // cache retirement or native frame withdrawal.
            image.set_pixels(0, 0, &[], 0, false, 1.);
        }
    }
    fn element(&self, window: &mut Window, cx: &App) -> Option<AnyElement> {
        if let Some(name) = self.name.as_deref()
            && let Some(icon) =
                application_icons::tray_element(TrayThemeRef(name), ICON_SIZE, window, cx)
        {
            return Some(icon);
        }
        if let Some(image) = &self.image
            && image.status() == ImageStatus::Ready
        {
            return Some(
                div()
                    .size(px(ICON_SIZE as f32))
                    .child(image.element(format!(
                        "panel-tray-pixels-{}-{}",
                        self.row.key.service_epoch, self.row.key.binding
                    )))
                    .into_any_element(),
            );
        }
        application_icons::tray_element(
            TrayThemeRef("application-x-desktop"),
            ICON_SIZE,
            window,
            cx,
        )
    }
}
fn pixmap_bytes(p: &Pixmap) -> Option<usize> {
    if !(1..=MAX_SIDE).contains(&p.width) || !(1..=MAX_SIDE).contains(&p.height) {
        return None;
    }
    let bytes = (p.width as usize)
        .checked_mul(p.height as usize)?
        .checked_mul(4)?;
    (bytes == p.rgba.len()).then_some(bytes)
}
/// Exactly one retained local frame, cleared on invalid/newer observation or
/// explicit host revocation. The host must independently revoke the native
/// frame on lock, owner/output loss and actual configure retirement.
#[derive(Default)]
pub struct TrayVisuals {
    high: u64,
    guard: Rc<Cell<Option<FramePin>>>,
    #[cfg(feature = "dbus")]
    liveness: Option<super::tray_source::TrayLiveness>,
    rows: Vec<TrayItem>,
    assets: Vec<Asset>,
}
impl TrayVisuals {
    fn clear(&mut self) {
        self.guard.set(None);
        #[cfg(feature = "dbus")]
        {
            self.liveness = None;
        }

        for a in &self.assets {
            a.clear();
        }
        self.assets.clear();
        self.rows.clear();
    }
    pub fn revoke(&mut self) {
        self.clear();
    }
    pub fn retire(&mut self, pin: FramePin) -> bool {
        if self.guard.get() != Some(pin) {
            return false;
        }
        self.clear();
        true
    }
    /// Validate entire exact metadata snapshot before native allocations.
    /// A newer malformed frame clears all old assets/intent callbacks; an
    /// older frame cannot retire a replacement or resurrect itself.
    pub fn bind(&mut self, model: &PanelModel, pin: FramePin, data: Vec<Presented>) -> bool {
        self.bind_snapshot(model, pin, &data)
    }
    pub(crate) fn bind_snapshot(
        &mut self,
        model: &PanelModel,
        pin: FramePin,
        data: &[Presented],
    ) -> bool {
        if pin.serial <= self.high {
            return false;
        }
        self.high = pin.serial;
        self.clear();
        let Some(projection) = model.project() else {
            return false;
        };
        if projection.stamp != pin.stamp
            || data.len() != projection.observation.tray.len()
            || !data
                .iter()
                .zip(&projection.observation.tray)
                .all(|(a, b)| &a.row == b)
        {
            return false;
        }
        let mut total = 0usize;
        for item in data {
            if let Some(pixmap) = &item.pixmap {
                let Some(bytes) = pixmap_bytes(pixmap) else {
                    return false;
                };
                let Some(sum) = total.checked_add(bytes).filter(|n| *n <= MAX_PIXMAP_BYTES) else {
                    return false;
                };
                total = sum;
            }
            // Only the shared strict theme validator can resolve a name;
            // this public value is inert and must be bounded even if forged.
            if item.icon_name.as_ref().is_some_and(|s| s.len() > 512) {
                return false;
            }
        }
        self.rows = projection.observation.tray;
        self.assets = data.iter().take(MAX_DRAWN).map(Asset::new).collect();
        #[cfg(feature = "dbus")]
        {
            self.liveness = model.tray_liveness();
        }
        self.guard.set(Some(pin));
        true
    }
    pub(super) fn frame_guard(&self, p: &Projection, pin: FramePin) -> Option<FrameGuard> {
        if p.stamp != pin.stamp || p.observation.tray != self.rows {
            return None;
        }
        let guard = FrameGuard {
            pin,
            current: self.guard.clone(),
            #[cfg(feature = "dbus")]
            liveness: self.liveness.clone(),
        };
        guard.is_current().then_some(guard)
    }

    pub fn controls(
        &self,
        p: &Projection,
        pin: FramePin,
        dispatch: Dispatch,
        window: &mut Window,
        cx: &App,
    ) -> Vec<AnyElement> {
        let Some(frame) = self.frame_guard(p, pin) else {
            return Vec::new();
        };
        // Source panel shows first 32 visible items in reverse trailing order.
        self.assets
            .iter()
            .rev()
            .filter_map(|asset| {
                let icon = asset.element(window, cx)?;
                let key: TrayKey = asset.row.key;
                let id = format!("panel-tray-{}-{}", key.service_epoch, key.binding);
                let emit = dispatch.clone();
                let guard = frame.clone();
                let button = controls::Button::new(id.clone())
                    .accessibility_label(asset.row.name.clone())
                    .w(px(TRAY_WIDTH))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon)
                    .on_click(move |_, _, cx| {
                        // The same existing local proposal only, not a new native or
                        // D-Bus action. Stale retained callbacks cannot emit.
                        if guard.is_current() {
                            emit(
                                Intent {
                                    stamp: pin.stamp,
                                    operation: Operation::Tray(key),
                                },
                                cx,
                            );
                        }
                    });
                Some(
                    div()
                        .w(px(TRAY_WIDTH))
                        .h_full()
                        .flex_none()
                        .flex()
                        .items_center()
                        .debug_selector(move || id.clone())
                        .child(button)
                        .into_any_element(),
                )
            })
            .collect()
    }
}
impl Drop for TrayVisuals {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[path = "tray_view_tests.rs"]
mod tests;

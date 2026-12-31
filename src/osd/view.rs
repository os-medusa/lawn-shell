// SPDX-License-Identifier: GPL-3.0-only
// Source-derived portions and bundled OSD SVG artwork: pinned lawn-compositor
// 3b2dad0c87e13a240acd3f4da1e8bd651538a321 src/shell/osd/{osd,level_track}.rs
// and data/shell/; historical copyright 2026 Reion Wong <reionwong@gmail.com>.
// Original BSD terms retained in LICENSES/Cutefish-BSD-3-Clause.txt.
//! Floating OSD content, stock Toolkit theme, labels and glyphs; normal GPUI
//! layout primitives implement the source's static 22px pill geometry.
//! This does not create, activate, configure, focus or retain a window.
//! TODO(osd-host): actual configured OSD role/output receipt is separately
//! required before mounting this content; a model pin is NOT surface authority.
//! The source's compositor material/glass, animated knob, attached layout and
//! input remain dependent on that shared runtime. No native fallback window.
use super::model::{
    HEIGHT, Icon as LevelIcon, Kind, OsdPin, PADDING, Placement, RADIUS, Snapshot, TRACK_HEIGHT,
    WIDTH,
};
use gpui::{App, Div, Window, div, prelude::*, px};
use lawn_toolkit::ui::{color_id::ColorId, icon::Icon, label::Label, theme::Theme};
use std::sync::Once;

const ICON_SIZE: f64 = 14.;
const TRACK_WIDTH: u32 = WIDTH - 2 * PADDING;

pub(super) fn glyph_name(icon: LevelIcon) -> &'static str {
    match icon {
        LevelIcon::VolumeMuted => "lawn-osd-volume-muted",
        LevelIcon::VolumeLow => "lawn-osd-volume-low",
        LevelIcon::VolumeMedium => "lawn-osd-volume-medium",
        LevelIcon::VolumeHigh => "lawn-osd-volume-high",
        LevelIcon::MicrophoneMuted => "lawn-osd-microphone-muted",
        LevelIcon::Microphone => "lawn-osd-microphone",
        LevelIcon::Brightness => "lawn-osd-brightness",
        LevelIcon::KeyboardBrightness => "lawn-osd-keyboard-brightness",
    }
}
// Fixed embedded original SVGs only, registered under names local to this
// component through the existing Toolkit glyph cache, never from device paths.
pub(super) fn init_glyphs() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        for (icon, bytes) in [
            (
                LevelIcon::VolumeMuted,
                include_bytes!("assets/audio-volume-muted-symbolic.svg").as_slice(),
            ),
            (
                LevelIcon::VolumeLow,
                include_bytes!("assets/audio-volume-low-symbolic.svg").as_slice(),
            ),
            (
                LevelIcon::VolumeMedium,
                include_bytes!("assets/audio-volume-medium-symbolic.svg").as_slice(),
            ),
            (
                LevelIcon::VolumeHigh,
                include_bytes!("assets/audio-volume-high-symbolic.svg").as_slice(),
            ),
            (
                LevelIcon::MicrophoneMuted,
                include_bytes!("assets/microphone-muted.svg").as_slice(),
            ),
            (
                LevelIcon::Microphone,
                include_bytes!("assets/microphone.svg").as_slice(),
            ),
            (
                LevelIcon::Brightness,
                include_bytes!("assets/brightness.svg").as_slice(),
            ),
            (
                LevelIcon::KeyboardBrightness,
                include_bytes!("assets/keyboard-brightness.svg").as_slice(),
            ),
        ] {
            Icon::register_glyph(glyph_name(icon), bytes.to_vec());
        }
    });
}

/// Source LevelTrack pill fill end: height + (width - height) * fraction.
/// At zero the knob still occupies one whole pill height.
fn fill_width(fraction: f64) -> Option<f64> {
    if !fraction.is_finite() || !(0.0..=1.0).contains(&fraction) {
        return None;
    }
    Some(f64::from(TRACK_HEIGHT) + f64::from(TRACK_WIDTH - TRACK_HEIGHT) * fraction)
}

fn color(c: lawn_toolkit::ui::geometry::Color) -> gpui::Rgba {
    c.into()
}

/// Internal noninteractive content only. The trusted host must already have
/// an exact configured OSD role for the current admission, then supply the
/// latest model pin, never echo a stale captured callback. This function is
/// deliberately not called by the production runtime until that exists.
pub fn floating_content(
    current: Option<OsdPin>,
    snapshot: &Snapshot,
    w: &Window,
    cx: &App,
) -> Option<Div> {
    if current != Some(snapshot.pin)
        || snapshot.placement != Placement::Floating
        || snapshot.size != (WIDTH, HEIGHT)
        || snapshot.accepts_input
        || snapshot.slider_enabled
    {
        return None;
    }
    let theme = Theme::current(cx);
    let root = div()
        .debug_selector(|| "osd-floating-content".into())
        .w(px(WIDTH as f32))
        .h(px(HEIGHT as f32))
        .px(px(PADDING as f32))
        .rounded(px(RADIUS as f32))
        .bg(color(theme.second_background))
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden();
    if snapshot.kind == Kind::KeyboardLayout {
        let label = snapshot
            .layout_label
            .as_deref()
            .filter(|s| !s.is_empty() && s.len() <= 128)?;
        return Some(root.child(Label::new(label).element(w, cx)));
    }
    let fill = fill_width(snapshot.fraction?)?;
    let icon = snapshot.icon?;
    init_glyphs();
    let mut glyph = Icon::new(glyph_name(icon), ICON_SIZE);
    glyph.set_color(Some(ColorId::HighlightedText.into()));
    // A standard layout tree, not a second renderer: source geometry is
    // reproduced with theme semantic colors instead of compositor glass.
    let track = div()
        .debug_selector(|| "osd-floating-track".into())
        .relative()
        .w(px(TRACK_WIDTH as f32))
        .h(px(TRACK_HEIGHT as f32))
        .rounded_full()
        .bg(color(theme.alternate_background))
        .overflow_hidden()
        .child(
            div()
                .absolute()
                .left(px(0.))
                .top(px(0.))
                .w(px(fill as f32))
                .h_full()
                .rounded_full()
                .bg(color(theme.highlight)),
        )
        .child(
            div()
                .absolute()
                .left(px((fill - f64::from(TRACK_HEIGHT)) as f32))
                .top(px(0.))
                .size(px(TRACK_HEIGHT as f32))
                .rounded_full()
                .bg(color(theme.highlight))
                .border_1()
                .border_color(color(theme.highlighted_text)),
        )
        .child(
            div()
                .absolute()
                .left(px((f64::from(TRACK_HEIGHT) - ICON_SIZE) as f32 / 2.))
                .top(px((f64::from(TRACK_HEIGHT) - ICON_SIZE) as f32 / 2.))
                .child(glyph.element(cx)),
        );
    Some(root.child(track))
}

#[cfg(all(test, feature = "ui-tests"))]
#[path = "view_tests.rs"]
mod tests;

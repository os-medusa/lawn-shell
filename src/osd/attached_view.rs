// SPDX-License-Identifier: GPL-3.0-only
// Source-derived portions: pinned lawn-compositor
// 3b2dad0c87e13a240acd3f4da1e8bd651538a321 src/shell/{osd,controlcenter}
// and original Cutefish TileSlider::layoutModule/layoutTitled (level_slider.cpp).
// Historical copyright 2026 Reion Wong <reionwong@gmail.com>; original BSD
// terms retained in LICENSES/Cutefish-BSD-3-Clause.txt.
//! Unwired attached OSD content: source title, level track, endpoint icons,
//! 2px step dots, hover/drag knob. Uses Toolkit labels, exact shared glyphs,
//! theme semantic colors and normal GPUI layout. No independent window or
//! renderer, device mutation, focus request, compositor/material imitation.
//! TODO #18/#16: actual current attached surface receipt, bar anchor/layout,
//! pointer cancellation on lock/loss and appropriate material/animation.
//! Model pin alone is not native authority; trusted host supplies live pin
//! and revalidates the native receipt on every typed intent before dispatch.
//! GPUI wheel value120 mapping is not established; do not invent units.
use super::{
    attached_input::{AttachedInput, AttachedIntent, TrackGeometry},
    model::{
        Icon as LevelIcon, Kind, MODULE_WIDTH, OsdPin, Placement, SEPARATE_MODULE_HEIGHT, Snapshot,
        TRACK_HEIGHT,
    },
    view::{glyph_name, init_glyphs},
};
use gpui::{
    AnyElement, App, Bounds, DispatchPhase, Div, Font, FontWeight, HitboxBehavior, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Window, canvas, div, prelude::*, px,
};
use lawn_toolkit::ui::{color_id::ColorId, icon::Icon, label::Label, theme::Theme};
use std::{cell::RefCell, rc::Rc};

pub type Current = Rc<dyn Fn() -> Option<OsdPin>>;
pub type Dispatch = Rc<dyn Fn(AttachedIntent, &mut App)>;
pub type Input = Rc<RefCell<AttachedInput>>;

const MODULE_PADDING: f64 = 16.;
const MODULE_TRAILING: f64 = 12.;
const LINE_CENTRE: f64 = 42.;
const SMALL_ICON: f64 = 12.;
const LARGE_ICON: f64 = 18.;
const INNER_ICON: f64 = 14.;
const LINE: f64 = 4.;
const DOT: f64 = 2.;
const DOT_GAP: f64 = 4.;
const LINE_KNOB_WIDTH: f64 = 18.;
const LINE_KNOB_HEIGHT: f64 = 12.;
const HEIGHT: f64 = TRACK_HEIGHT as f64;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}
impl Rect {
    fn element(self) -> Div {
        div()
            .absolute()
            .left(px(self.x as f32))
            .top(px(self.y as f32))
            .w(px(self.w as f32))
            .h(px(self.h as f32))
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    title: Rect,
    track: TrackGeometry,
    low: Option<Rect>,
    high: Option<Rect>,
    height: f64,
}
fn snap(v: f64, scale: f64) -> f64 {
    (v * scale).round() / scale
}
fn layout(
    separate: bool,
    height: f64,
    small: f64,
    large: f64,
    title_top: f64,
    title_height: f64,
    scale: f64,
) -> Option<Layout> {
    if [height, small, large, title_top, title_height, scale]
        .iter()
        .any(|x| !x.is_finite())
        || scale <= 0.
        || small < 0.
        || large < 0.
        || title_height <= 0.
        || !(32.0..=512.).contains(&height)
    {
        return None;
    }
    let width = f64::from(MODULE_WIDTH);
    let (title, track, low, high) = if separate {
        if height != f64::from(SEPARATE_MODULE_HEIGHT) {
            return None;
        }
        let centre = snap(LINE_CENTRE, scale);
        let right = width - MODULE_TRAILING;
        let left = MODULE_PADDING + SMALL_ICON + small * 1.5;
        let end = right - LARGE_ICON - small * 1.5;
        (
            Rect {
                x: MODULE_PADDING,
                y: MODULE_PADDING - 2. + title_top,
                w: width - 2. * MODULE_PADDING,
                h: title_height,
            },
            TrackGeometry {
                x: left,
                y: centre - HEIGHT / 2.,
                width: end - left,
                line: true,
            },
            Some(Rect {
                x: MODULE_PADDING,
                y: centre - SMALL_ICON / 2.,
                w: SMALL_ICON,
                h: SMALL_ICON,
            }),
            Some(Rect {
                x: right - LARGE_ICON,
                y: centre - LARGE_ICON / 2.,
                w: LARGE_ICON,
                h: LARGE_ICON,
            }),
        )
    } else {
        let inner = width - 2. * large;
        (
            Rect {
                x: large + 3.,
                y: large + title_top,
                w: inner - 3.,
                h: title_height,
            },
            TrackGeometry {
                x: large,
                y: large + title_top + title_height + small,
                width: inner,
                line: false,
            },
            None,
            None,
        )
    };
    let dots_y = if separate {
        track.y + HEIGHT / 2. + LINE / 2. + DOT_GAP
    } else {
        track.y + HEIGHT + DOT_GAP
    };
    // The source host supplies grouped module height. Reject inconsistent
    // geometry rather than clipping the source step row or inventing space.
    if title.x < 0.
        || title.y < 0.
        || title.w <= 0.
        || title.y + title.h > track.y
        || track.width <= HEIGHT
        || track.x < 0.
        || track.x + track.width > width
        || track.y < 0.
        || dots_y + DOT > height
    {
        return None;
    }
    Some(Layout {
        title,
        track,
        low,
        high,
        height,
    })
}

fn color(c: lawn_toolkit::ui::geometry::Color) -> gpui::Rgba {
    c.into()
}
fn icon(icon: LevelIcon, size: f64, highlighted: bool, cx: &App) -> AnyElement {
    init_glyphs();
    let mut glyph = Icon::new(glyph_name(icon), size);
    if highlighted {
        glyph.set_color(Some(ColorId::HighlightedText.into()));
    }
    glyph.element(cx)
}
fn endpoints(kind: Kind, icon: LevelIcon) -> (LevelIcon, LevelIcon) {
    match kind {
        Kind::Volume => (
            if icon == LevelIcon::VolumeMuted {
                LevelIcon::VolumeMuted
            } else {
                LevelIcon::VolumeLow
            },
            LevelIcon::VolumeHigh,
        ),
        Kind::Microphone => (icon, LevelIcon::Microphone),
        Kind::Brightness => (LevelIcon::Brightness, LevelIcon::Brightness),
        Kind::KeyboardBrightness => (LevelIcon::KeyboardBrightness, LevelIcon::KeyboardBrightness),
        Kind::KeyboardLayout => (icon, icon),
    }
}
fn dots(g: TrackGeometry, positions: &[f64], scale: f64, theme: &Theme) -> Vec<Div> {
    if positions.len() > 64 {
        return vec![];
    }
    let inset = if g.line { LINE / 2. } else { HEIGHT / 2. };
    let y = snap(
        if g.line {
            g.y + HEIGHT / 2. + LINE / 2. + DOT_GAP
        } else {
            g.y + HEIGHT + DOT_GAP
        },
        scale,
    );
    positions
        .iter()
        .filter_map(|&p| {
            if !p.is_finite() || !(0.0..=1.).contains(&p) {
                return None;
            }
            let x = g.x + inset + (g.width - 2. * inset) * p;
            Some(
                Rect {
                    x: snap(x - DOT / 2., scale),
                    y,
                    w: DOT,
                    h: DOT,
                }
                .element()
                .rounded_full()
                .bg(color(theme.disabled_text)),
            )
        })
        .collect()
}
fn track_content(
    g: TrackGeometry,
    fraction: f64,
    glyph: LevelIcon,
    knob: bool,
    theme: &Theme,
    cx: &App,
) -> Div {
    let root = Rect {
        x: g.x,
        y: g.y,
        w: g.width,
        h: HEIGHT,
    }
    .element()
    .debug_selector(|| "osd-attached-slider".into());
    if g.line {
        let fill = g.width * fraction;
        let line_y = (HEIGHT - LINE) / 2.;
        let mut el = root.child(
            Rect {
                x: 0.,
                y: line_y,
                w: g.width,
                h: LINE,
            }
            .element()
            .rounded_full()
            .bg(color(theme.alternate_background)),
        );
        if fill > 0. {
            el = el.child(
                Rect {
                    x: 0.,
                    y: line_y,
                    w: fill.max(LINE),
                    h: LINE,
                }
                .element()
                .rounded_full()
                .bg(color(theme.highlight)),
            );
        }
        if knob {
            el = el.child(
                Rect {
                    x: (fill - LINE_KNOB_WIDTH / 2.).clamp(0., g.width - LINE_KNOB_WIDTH),
                    y: (HEIGHT - LINE_KNOB_HEIGHT) / 2.,
                    w: LINE_KNOB_WIDTH,
                    h: LINE_KNOB_HEIGHT,
                }
                .element()
                .rounded_full()
                .bg(color(theme.second_background))
                .border_1()
                .border_color(color(theme.disabled_text)),
            );
        }
        el
    } else {
        let fill = HEIGHT + (g.width - HEIGHT) * fraction;
        let mut el = root
            .rounded_full()
            .bg(color(theme.alternate_background))
            .child(
                Rect {
                    x: 0.,
                    y: 0.,
                    w: fill,
                    h: HEIGHT,
                }
                .element()
                .rounded_full()
                .bg(color(theme.highlight)),
            );
        if knob {
            el = el.child(
                Rect {
                    x: fill - HEIGHT,
                    y: 0.,
                    w: HEIGHT,
                    h: HEIGHT,
                }
                .element()
                .rounded_full()
                .bg(color(theme.highlight))
                .border_1()
                .border_color(color(theme.highlighted_text)),
            );
        }
        el.child(
            Rect {
                x: (HEIGHT - INNER_ICON) / 2.,
                y: (HEIGHT - INNER_ICON) / 2.,
                w: INNER_ICON,
                h: INNER_ICON,
            }
            .element()
            .child(icon(glyph, INNER_ICON, true, cx)),
        )
    }
}

fn local_x(b: Bounds<Pixels>, x: Pixels) -> f64 {
    f32::from(x - b.origin.x).into()
}
/// Event-only hitbox layered on the stock content. It never paints or
/// creates a focus handle. Local GPUI pointer capture is released at the
/// exact held pin's release; the trusted host cancels it on native loss.
/// This requires an OSD-exclusive local pointer owner in the configured
/// OSD surface, never another module's capture or a global input grab.
fn track_hitbox(
    pin: OsdPin,
    input: Input,
    current: Current,
    dispatch: Dispatch,
) -> impl IntoElement {
    canvas(
        move |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hit, window, _| {
            let now = current.clone();
            let state = input.clone();
            let emit = dispatch.clone();
            let hit_id = hit.id;
            window.on_mouse_event(move |e: &MouseDownEvent, phase, w, cx| {
                if phase != DispatchPhase::Bubble
                    || e.button != MouseButton::Left
                    || !hit.is_hovered(w)
                {
                    return;
                }
                let intents = state
                    .borrow_mut()
                    .press(now(), pin, local_x(bounds, e.position.x));
                if intents.is_empty() {
                    return;
                }
                w.capture_pointer(hit_id);
                for intent in intents {
                    if now() != Some(pin) {
                        break;
                    }
                    emit(intent, cx);
                }
                if state.borrow_mut().abandon_stale_drag(now(), pin) {
                    w.release_pointer();
                }
                cx.stop_propagation();
            });
            let now = current.clone();
            let state = input.clone();
            let emit = dispatch.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                if phase != DispatchPhase::Capture || e.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                if state.borrow_mut().abandon_stale_drag(now(), pin) {
                    w.release_pointer();
                    return;
                }
                let intent = state
                    .borrow_mut()
                    .moved(now(), pin, local_x(bounds, e.position.x));
                if let Some(intent) = intent {
                    emit(intent, cx);
                    if state.borrow_mut().abandon_stale_drag(now(), pin) {
                        w.release_pointer();
                    }
                    cx.stop_propagation();
                }
            });
            let now = current.clone();
            let state = input.clone();
            let emit = dispatch.clone();
            window.on_mouse_event(move |e: &MouseUpEvent, phase, w, cx| {
                if phase != DispatchPhase::Capture || e.button != MouseButton::Left {
                    return;
                }
                if state.borrow_mut().abandon_stale_drag(now(), pin) {
                    w.release_pointer();
                    return;
                }
                let intent = state.borrow_mut().release(now(), pin);
                if let Some(intent) = intent {
                    w.release_pointer();
                    emit(intent, cx);
                    cx.stop_propagation();
                }
            });
        },
    )
    .size_full()
}

/// Internal attached view only. Host must prove the configured attached
/// role and current frame before mounting; the supplied current closure
/// must read live trusted authority, not echo the captured snapshot.
pub fn attached_content(
    current: Current,
    snapshot: &Snapshot,
    input: Input,
    dispatch: Dispatch,
    w: &Window,
    cx: &App,
) -> Option<AnyElement> {
    let result = build_attached_content(
        current.clone(),
        snapshot,
        input.clone(),
        dispatch,
        w,
        cx,
    );
    if result.is_none() {
        input.borrow_mut().reject_binding(current(), snapshot.pin);
    }
    result
}
fn build_attached_content(
    current: Current,
    snapshot: &Snapshot,
    input: Input,
    dispatch: Dispatch,
    w: &Window,
    cx: &App,
) -> Option<AnyElement> {
    let pin = snapshot.pin;
    let Placement::BarItem {
        separate,
        module_height,
    } = snapshot.placement
    else {
        return None;
    };
    let expected_height = if separate {
        SEPARATE_MODULE_HEIGHT
    } else {
        module_height
    };
    if current() != Some(pin)
        || snapshot.size != (MODULE_WIDTH, expected_height)
        || !(32..=512).contains(&expected_height)
    {
        return None;
    }
    let theme = Theme::current(cx);
    let root = div()
        .relative()
        .w(px(MODULE_WIDTH as f32))
        .h(px(expected_height as f32))
        .rounded(px(theme.huge_radius as f32))
        .bg(color(theme.second_background))
        .overflow_hidden()
        .debug_selector(|| "osd-attached-content".into());
    if snapshot.kind == Kind::KeyboardLayout {
        let live = current();
        if live != Some(pin) {
            return None;
        }
        input.borrow_mut().reject_binding(live, pin);
        if snapshot.accepts_input || snapshot.slider_enabled {
            return None;
        }
        let text = snapshot
            .layout_label
            .as_deref()
            .filter(|s| !s.is_empty() && s.len() <= 128)?;
        return Some(
            root.flex()
                .items_center()
                .justify_center()
                .child(Label::new(text).element(w, cx))
                .into_any_element(),
        );
    }
    let fraction = snapshot
        .fraction
        .filter(|f| f.is_finite() && (0.0..=1.).contains(f))?;
    let glyph = snapshot.icon?;
    if !snapshot.accepts_input
        || snapshot.slider_enabled != (snapshot.kind != Kind::Microphone)
        || snapshot.title.is_empty()
        || snapshot.title.len() > 256
    {
        return None;
    }
    let weight = if separate { 700 } else { 400 };
    let mut label = Label::new(snapshot.title.as_str());
    label.set_weight(weight);
    let mut font = Font::default();
    if !theme.font_family.is_empty() {
        font.family = theme.font_family.clone().into();
    }
    font.weight = FontWeight(weight as f32);
    let text = w.text_system();
    let cap: f64 = text
        .cap_height(text.resolve_font(&font), px(label.pixel_size(theme) as f32))
        .into();
    // Toolkit exposes the native font ascent; use the same native face for
    // source cap alignment. Actual source label baseline metrics aren't
    // available before native layout; no pixel-identical font claim.
    let scale = f64::from(w.scale_factor());
    let title_top = snap(cap - label.ascent(w, cx), scale);
    let l = layout(
        separate,
        f64::from(expected_height),
        theme.small_spacing,
        theme.large_spacing,
        title_top,
        label.size_hint(w, cx).height,
        scale,
    )?;
    if !input.borrow_mut().bind(
        current(),
        pin,
        true,
        snapshot.slider_enabled,
        l.track,
        fraction,
    ) {
        return None;
    }
    let knob = input.borrow().knob_visible(pin);
    let mut track = track_content(l.track, fraction, glyph, knob, theme, cx);
    if snapshot.slider_enabled {
        track = track.child(track_hitbox(
            pin,
            input.clone(),
            current.clone(),
            dispatch.clone(),
        ));
    }
    let mut root = root
        .child(l.title.element().child(label.element(w, cx)))
        .child(track)
        .children(dots(l.track, &snapshot.step_positions, scale, theme));
    if let (Some(low), Some(high)) = (l.low, l.high) {
        let (a, b) = endpoints(snapshot.kind, glyph);
        root = root
            .child(low.element().child(icon(a, SMALL_ICON, false, cx)))
            .child(high.element().child(icon(b, LARGE_ICON, false, cx)));
    }
    Some(
        root.id("osd-attached-hover")
            .on_hover(move |v, _, cx| {
                let intent = input.borrow_mut().hover(current(), pin, *v);
                if let Some(intent) = intent {
                    dispatch(intent, cx);
                }
            })
            .into_any_element(),
    )
}
#[cfg(all(test, feature = "ui-tests"))]
#[path = "attached_view_tests.rs"]
mod tests;

// SPDX-License-Identifier: GPL-3.0-only
// Source-derived portions: Copyright 2026 Reion Wong <reionwong@gmail.com>
// Original BSD terms: LICENSES/Cutefish-BSD-3-Clause.txt.
//! Source grouped/separate panel arithmetic from control_center_layout.rs,
//! panel_style.rs and status_panel.rs. These rectangles are local measurement
//! projections, not Wayland geometry/placement authority. The single Toolkit
//! host owns the actual surface, scale, output, animation and rendering.
use super::projection::{ModulesStyle, Tile, ViewState};
pub const WIDTH: f64 = 330.;
pub const GAP: f64 = 10.;
pub const INNER_WIDTH: f64 = WIDTH - 2. * GAP;
pub const COLUMN: f64 = (INNER_WIDTH - GAP) / 2.;
pub const CARD_HEIGHT: f64 = 56.;
pub const ROW_STEP: f64 = CARD_HEIGHT + GAP;
pub const MODULE_CELL: f64 = 64.;
pub const MODULE_GAP: f64 = 12.;
pub const SEPARATE_WIDTH: f64 = 4. * MODULE_CELL + 3. * MODULE_GAP;
pub const MAX_METRIC: f64 = 8192.;
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
impl Rect {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
    fn valid(self) -> bool {
        finite(self.x) && finite(self.y) && metric(self.width) && metric(self.height)
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Measurements {
    pub privacy_width: f64,
    pub privacy_height: f64,
    pub brightness_height: f64,
    pub sound_height: f64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Module {
    Privacy,
    Card(Tile),
    Media,
    Brightness,
    Sound,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub module: Module,
    pub bounds: Rect,
    pub clipped: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct CenterLayout {
    pub size: Size,
    pub placements: Vec<Placement>,
}
fn finite(n: f64) -> bool {
    n.is_finite() && n.abs() <= MAX_METRIC
}
fn metric(n: f64) -> bool {
    n.is_finite() && (0.0..=MAX_METRIC).contains(&n)
}
fn valid_scale(n: f64) -> bool {
    n.is_finite() && (0.125..=16.).contains(&n)
}
fn whole_window_height(height: f64, scale: f64, separate: bool) -> f64 {
    let mut size = height.ceil();
    if separate {
        for _ in 0..120 {
            if (size * scale - (size * scale).round()).abs() <= 0.001 {
                break;
            }
            size += 1.;
        }
    }
    size
}
pub fn center_layout(
    state: &ViewState,
    style: ModulesStyle,
    m: Measurements,
    connection_extent: f64,
    scale: f64,
) -> Option<CenterLayout> {
    if ![
        m.privacy_width,
        m.privacy_height,
        m.brightness_height,
        m.sound_height,
    ]
    .into_iter()
    .all(metric)
        || !connection_extent.is_finite()
        || !(0.0..=ROW_STEP).contains(&connection_extent)
        || !valid_scale(scale)
    {
        return None;
    }
    let separate = style == ModulesStyle::Separate;
    let mut placements = Vec::with_capacity(10);
    let mut add = |module, x, y, w, h, clipped| {
        placements.push(Placement {
            module,
            bounds: Rect::new(x, y, w, h),
            clipped,
        })
    };
    let circles = [
        Tile::DarkMode,
        Tile::DoNotDisturb,
        Tile::Camera,
        Tile::Microphone,
    ];
    let sliders = [
        (
            Module::Brightness,
            state.brightness.is_some(),
            m.brightness_height,
        ),
        (Module::Sound, state.sound.is_some(), m.sound_height),
    ];
    let (width, height) = if separate {
        let half = 2. * MODULE_CELL + MODULE_GAP;
        let mut y = 0.;
        if state.users_visible {
            let width = m.privacy_width.min(SEPARATE_WIDTH);
            add(
                Module::Privacy,
                (SEPARATE_WIDTH - width) / 2.,
                y,
                width,
                m.privacy_height,
                false,
            );
            y += m.privacy_height + MODULE_GAP;
        }
        let mut pill_y = y;
        for tile in [Tile::Wireless, Tile::Bluetooth] {
            if state.card(tile).is_some() {
                add(Module::Card(tile), 0., pill_y, half, MODULE_CELL, false);
                pill_y += MODULE_CELL + MODULE_GAP;
            }
        }
        add(Module::Media, half + MODULE_GAP, y, half, half, false);
        y += half + MODULE_GAP;
        for (module, visible, h) in sliders {
            if visible {
                add(module, 0., y, SEPARATE_WIDTH, h, false);
                y += h + MODULE_GAP;
            }
        }
        for (i, tile) in circles.into_iter().enumerate() {
            add(
                Module::Card(tile),
                i as f64 * (MODULE_CELL + MODULE_GAP),
                y,
                MODULE_CELL,
                MODULE_CELL,
                false,
            );
        }
        (SEPARATE_WIDTH, y + MODULE_CELL)
    } else {
        let connections: Vec<_> = [Tile::Wireless, Tile::Ethernet, Tile::Bluetooth]
            .into_iter()
            .filter(|t| state.card(*t).is_some())
            .collect();
        // The original Ethernet visibility rule guarantees at most two.
        if connections.len() > 2 {
            return None;
        }
        let mut y = GAP;
        if state.users_visible {
            add(
                Module::Privacy,
                GAP,
                y,
                INNER_WIDTH,
                m.privacy_height,
                false,
            );
            y += m.privacy_height + GAP;
        }
        let area = CARD_HEIGHT + connection_extent;
        let clip = connection_extent < ROW_STEP;
        if connections.len() == 2 {
            let row = (area - GAP) / 2.;
            add(Module::Card(connections[0]), GAP, y, COLUMN, row, clip);
            add(
                Module::Card(connections[1]),
                GAP,
                y + row + GAP,
                COLUMN,
                row,
                clip,
            );
            add(Module::Media, COLUMN + 2. * GAP, y, COLUMN, area, false);
        } else {
            if let Some(tile) = connections.first() {
                add(
                    Module::Card(*tile),
                    GAP,
                    y,
                    INNER_WIDTH,
                    (connection_extent - GAP).max(0.),
                    clip,
                );
            }
            add(
                Module::Media,
                GAP,
                y + connection_extent,
                INNER_WIDTH,
                CARD_HEIGHT,
                false,
            );
        }
        y += area + GAP;
        for (i, tile) in circles.into_iter().enumerate() {
            add(
                Module::Card(tile),
                GAP + (i % 2) as f64 * (COLUMN + GAP),
                y + (i / 2) as f64 * ROW_STEP,
                COLUMN,
                CARD_HEIGHT,
                false,
            );
        }
        y += 2. * ROW_STEP;
        for (module, visible, h) in sliders {
            if visible {
                add(module, GAP, y, INNER_WIDTH, h, false);
                y += h + GAP;
            }
        }
        (WIDTH, y)
    };
    let height = whole_window_height(height, scale, separate);
    if !metric(height) || placements.iter().any(|p| !p.bounds.valid()) {
        return None;
    }
    Some(CenterLayout {
        size: Size { width, height },
        placements,
    })
}
fn lerp(from: f64, to: f64, t: f64) -> f64 {
    from + (to - from) * t
}
fn ramp(from: f64, to: f64, t: f64) -> f64 {
    ((t - from) / (to - from)).clamp(0., 1.)
}
fn snap(value: f64, scale: f64) -> f64 {
    (value * scale).round() / scale
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetailsStyle {
    Slide,
    FromModule,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PagePresentation {
    pub window_height: f64,
    pub main_opacity: f64,
    pub detail_opacity: f64,
    pub main_offset: f64,
    pub detail_offset: f64,
    pub sheet: Option<Rect>,
    pub sheet_radius: f64,
    pub morph_rect: Rect,
    pub holds_room: bool,
    pub detail_height: f64,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageMetrics {
    pub width: f64,
    pub main_height: f64,
    pub detail_bottom: Option<f64>,
    pub source: Option<Rect>,
    pub source_radius: f64,
    pub page_radius: f64,
    pub progress: f64,
    pub scale: f64,
}
pub fn page_presentation(style: DetailsStyle, m: PageMetrics) -> Option<PagePresentation> {
    if ![m.width, m.main_height, m.source_radius, m.page_radius]
        .into_iter()
        .all(metric)
        || m.detail_bottom.is_some_and(|v| !metric(v))
        || m.source.is_some_and(|r| !r.valid())
        || !m.progress.is_finite()
        || !valid_scale(m.scale)
    {
        return None;
    }
    let t = m.progress.clamp(0., 1.);
    let detail_height = m.detail_bottom.map_or(0., |h| h.round().max(1.));
    let growing = style == DetailsStyle::FromModule;
    let holds_room = growing && m.detail_bottom.is_some() && t > 0. && t < 1.;
    let window_height = if m.detail_bottom.is_none() || t <= 0. {
        m.main_height
    } else if t >= 1. {
        detail_height
    } else if holds_room {
        m.main_height.max(detail_height)
    } else {
        lerp(m.main_height, detail_height, t).round()
    };
    let source = m
        .source
        .unwrap_or(Rect::new(0., 0., m.width, detail_height));
    let sheet_rect = Rect::new(
        lerp(source.x, 0., t),
        lerp(source.y, 0., t),
        lerp(source.width, m.width, t),
        lerp(source.height, detail_height, t),
    );
    let sheet_radius =
        lerp(m.source_radius, m.page_radius, t).min(sheet_rect.width.min(sheet_rect.height) / 2.);
    let snapped = |v| snap(v, m.scale);
    Some(PagePresentation {
        window_height,
        holds_room,
        detail_height: m.detail_bottom.map_or(0., |v| v.ceil().max(1.)),
        main_opacity: if m.detail_bottom.is_none() {
            1.
        } else if growing {
            1. - ramp(0., 0.35, t)
        } else {
            1. - t
        },
        detail_opacity: if growing { ramp(0.25, 0.85, t) } else { t },
        main_offset: if growing { 0. } else { snapped(-90. * t) },
        detail_offset: if growing { 0. } else { snapped(90. * (1. - t)) },
        sheet: if growing && m.detail_bottom.is_some() {
            Some(Rect::new(
                snapped(sheet_rect.x),
                snapped(sheet_rect.y),
                snapped(sheet_rect.width),
                snapped(sheet_rect.height),
            ))
        } else {
            None
        },
        sheet_radius,
        morph_rect: Rect::new(0., 0., m.width, lerp(m.main_height, detail_height, t)),
    })
}

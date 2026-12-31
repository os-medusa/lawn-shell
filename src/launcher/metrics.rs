// Copyright 2026 Reion Wong <reionwong@gmail.com> (original Cutefish source)
// Copyright 2026 Medusa OS contributors (Lawn launcher adaptations)
// SPDX-License-Identifier: BSD-3-Clause
//! Pure logical geometry, adapted from the two original launcher implementations:
//! windowed: b9331feaf41b332672d4f0d4302056552a5a8323;
//! fullscreen: 1140e1204f21f9ba75d1221a5c87db1da2d8cf66.
//! Classic also follows Lawn's existing Rust port (86927660c7290623300d660774ddb15ef24648cd).
//! No shell authority, output discovery, positioning request, or focus changes here.

/// Rectangle with exclusive right and bottom edges, in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(self) -> i32 {
        self.x.saturating_add(self.w)
    }

    pub fn bottom(self) -> i32 {
        self.y.saturating_add(self.h)
    }

    pub fn is_empty(self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub fn contains(self, other: Self) -> bool {
        !self.is_empty()
            && !other.is_empty()
            && self.x <= other.x
            && self.y <= other.y
            && self.right() >= other.right()
            && self.bottom() >= other.bottom()
    }

    pub fn intersects(self, other: Self) -> bool {
        !self.is_empty()
            && !other.is_empty()
            && self.x < other.right()
            && self.right() > other.x
            && self.y < other.bottom()
            && self.bottom() > other.y
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Margins {
    pub top: i32,
    pub left: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Default for Margins {
    fn default() -> Self {
        // The upstream fullscreen launcher reserves this top gap even without a dock.
        Self {
            top: 8,
            left: 0,
            right: 0,
            bottom: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockSide {
    Left,
    Right,
    Bottom,
}

/// Desired Classic panel rectangle in desktop coordinates, using an already
/// known workarea and resting Dock rectangle. An ordinary toplevel cannot
/// guarantee the compositor grants this position or output.
pub fn classic_placement(workarea: Rect, dock: Rect, side: DockSide) -> Rect {
    let mut room = workarea;
    // The reserved zone may already exclude the dock. Trim only intersection
    // and only to the inner dock edge, not by subtracting its width/height.
    if room.intersects(dock) {
        match side {
            DockSide::Bottom => room.h = dock.y.saturating_sub(room.y),
            DockSide::Left => {
                let right = room.right();
                room.x = dock.right();
                room.w = right.saturating_sub(room.x);
            }
            DockSide::Right => room.w = dock.x.saturating_sub(room.x),
        }
    }
    if room.is_empty() {
        room = workarea;
    }
    let gap = 12.min(room.w.max(0) / 10).min(room.h.max(0) / 10);
    room = Rect::new(
        room.x.saturating_add(gap),
        room.y.saturating_add(gap),
        room.w.saturating_sub(2 * gap),
        room.h.saturating_sub(2 * gap),
    );
    let w = room.w.clamp(1, 800);
    let h = room.h.clamp(1, 500);
    let x = match side {
        DockSide::Left => room.x,
        DockSide::Right => room.right().saturating_sub(w),
        DockSide::Bottom => room.x.saturating_add(room.w.saturating_sub(w) / 2),
    };
    let y = match side {
        DockSide::Bottom => room.bottom().saturating_sub(h),
        _ => room.y.saturating_add(room.h.saturating_sub(h) / 2),
    };
    Rect::new(x, y, w, h)
}

/// Fullscreen uses the full output (not workarea) and only the dock's logical
/// size as an extra margin at its primary edge, exactly as the original.
pub fn fullscreen_margins(dock: Rect, side: DockSide) -> Margins {
    let mut margins = Margins::default();
    if !dock.is_empty() {
        match side {
            DockSide::Left => margins.left = dock.w,
            DockSide::Right => margins.right = dock.w,
            DockSide::Bottom => margins.bottom = dock.h,
        }
    }
    margins
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metrics {
    pub width: i32,
    pub height: i32,
    pub outer_margin_h: i32,
    pub outer_margin_v: i32,
    pub section_spacing: i32,
    pub search_pixel_size: i32,
    pub search_field_width: i32,
    pub search_field_height: i32,
    pub search_icon_size: i32,
    pub search_icon_gap: i32,
    pub indicator_dot_size: i32,
    pub not_found_pixel_size: i32,
    pub content: Rect,
    pub sidebar: Rect,
    pub grid_header: Rect,
    pub search_row: Rect,
    pub grid_area: Rect,
    pub indicator_row: Rect,
    pub columns: i32,
    pub rows: i32,
    /// Cells per page, never zero (not the number of pages).
    pub page_count: i32,
    pub cell_width: i32,
    pub cell_height: i32,
    pub label_pixel_size: i32,
    pub label_line_height: i32,
    pub icon_size: i32,
    pub cell_spacing: i32,
    pub cell_padding_v: i32,
    pub selection_width: i32,
    pub selection_padding: i32,
}

impl Default for Metrics {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            outer_margin_h: 0,
            outer_margin_v: 0,
            section_spacing: 0,
            search_pixel_size: 0,
            search_field_width: 0,
            search_field_height: 0,
            search_icon_size: 0,
            search_icon_gap: 6,
            indicator_dot_size: 0,
            not_found_pixel_size: 0,
            content: Rect::default(),
            sidebar: Rect::default(),
            grid_header: Rect::default(),
            search_row: Rect::default(),
            grid_area: Rect::default(),
            indicator_row: Rect::default(),
            columns: 1,
            rows: 1,
            page_count: 1,
            cell_width: 64,
            cell_height: 64,
            label_pixel_size: 11,
            label_line_height: 14,
            icon_size: 32,
            cell_spacing: 6,
            cell_padding_v: 0,
            selection_width: 0,
            selection_padding: 0,
        }
    }
}

// The original uses JavaScript-style rounding, including negative halves.
fn js_round(value: f64) -> i32 {
    (value + 0.5).floor() as i32
}

fn clamp_round(low: i32, high: i32, value: f64) -> i32 {
    js_round(value).clamp(low, high)
}

impl Metrics {
    pub const PANEL_RADIUS: i32 = 18;
    pub const FULLSCREEN_CONTENT_WIDTH_RATIO: f64 = 0.86;

    pub fn classic(width: i32, height: i32) -> Self {
        let mut m = Self {
            width: width.max(0),
            height: height.max(0),
            section_spacing: 8,
            search_pixel_size: 13,
            search_icon_size: 16,
            indicator_dot_size: 7,
            not_found_pixel_size: 16,
            ..Self::default()
        };
        m.outer_margin_h = 18.min(m.width / 16);
        m.outer_margin_v = 14.min(m.height / 18);
        let left = m.outer_margin_h;
        let top = m.outer_margin_v;
        m.content = Rect::new(left, top, m.width - 2 * left, m.height - 2 * top);
        let (cw, ch) = (m.content.w, m.content.h);
        let header = 32.min(ch / 7);
        m.search_field_width = cw;
        m.search_field_height = 38.min(ch / 5);
        m.search_row = Rect::new(
            left,
            m.content.bottom() - m.search_field_height,
            cw,
            m.search_field_height,
        );
        let sidebar = if cw >= 624 && ch >= 200 {
            (cw / 4).clamp(155, 190)
        } else {
            0
        };
        let inset = if sidebar != 0 { sidebar + 16 } else { 0 };
        m.sidebar = Rect::new(left, top, sidebar, (m.search_row.y - top - 12).max(0));
        m.grid_header = Rect::new(left + inset, top, cw - inset, header);
        m.indicator_row = Rect::new(
            m.grid_header.x,
            m.search_row.y - 24.min(ch / 9),
            m.grid_header.w,
            20.min(ch / 12),
        );
        m.grid_area = Rect::new(
            m.grid_header.x,
            m.grid_header.bottom(),
            m.grid_header.w,
            (m.indicator_row.y - m.grid_header.bottom()).max(0),
        );
        m.columns = (m.grid_area.w / 88).clamp(1, 6);
        m.rows = (m.grid_area.h / 84).clamp(1, 4);
        m.page_count = m.columns * m.rows;
        m.cell_width = (m.grid_area.w / m.columns).max(1);
        m.cell_height = (m.grid_area.h / m.rows).max(1);
        m.label_pixel_size = 12;
        m.label_line_height = 16;
        m.icon_size = 46.min(m.cell_width - 8).min(m.cell_height - 28).max(1);
        m.cell_spacing = 5;
        m.cell_padding_v =
            ((m.cell_height - m.icon_size - m.cell_spacing - 2 * m.label_line_height) / 2).max(0);
        m.selection_width = (m.cell_width - 4).max(1);
        m.selection_padding = 4;
        m
    }

    /// Fullscreen does not reuse Classic's sidebar/bottom search. Like upstream,
    /// a pathologically small output can have a grid larger than its content
    /// because of the fixed minimum 64-pixel cell size.
    pub fn fullscreen(width: i32, height: i32, margins: Margins) -> Self {
        let mut m = Self {
            width: width.max(0),
            height: height.max(0),
            ..Self::default()
        };
        let (w, h) = (f64::from(m.width), f64::from(m.height));
        m.outer_margin_h = clamp_round(16, 96, w * 0.035);
        m.outer_margin_v = clamp_round(16, 64, h * 0.035);
        m.section_spacing = clamp_round(10, 48, h * 0.025);
        m.search_pixel_size = clamp_round(12, 22, h * 0.017);
        m.search_field_width = js_round(240.0_f64.max((w * 0.22).min(h * 0.42)));
        m.search_field_height = js_round(f64::from(m.search_pixel_size) * 2.3);
        m.search_icon_size = js_round(f64::from(m.search_field_height) * 0.44);
        m.indicator_dot_size = clamp_round(9, 14, h * 0.0115);
        m.not_found_pixel_size = clamp_round(20, 48, h * 0.035);

        // Dock dimensions and gaps are nonnegative. Saturation protects
        // degenerate external inputs without changing the normal source formulas.
        let left = m.outer_margin_h.saturating_add(margins.left.max(0));
        let top = m.outer_margin_v.saturating_add(margins.top.max(0));
        let right = m.outer_margin_h.saturating_add(margins.right.max(0));
        let bottom = m.outer_margin_v.saturating_add(margins.bottom.max(0));
        m.content = Rect::new(
            left,
            top,
            m.width.saturating_sub(left).saturating_sub(right).max(0),
            m.height.saturating_sub(top).saturating_sub(bottom).max(0),
        );
        m.search_row = Rect::new(m.content.x, m.content.y, m.content.w, m.search_field_height);
        m.indicator_row = Rect::new(
            m.content.x,
            m.content.bottom().saturating_sub(m.indicator_dot_size),
            m.content.w,
            m.indicator_dot_size,
        );
        let grid_top = m.search_row.bottom().saturating_add(m.section_spacing);
        let grid_bottom = m.indicator_row.y.saturating_sub(m.section_spacing);
        m.grid_area = Rect::new(
            m.content.x,
            grid_top,
            m.content.w,
            grid_bottom.saturating_sub(grid_top).max(0),
        );
        let (gw, gh) = (m.grid_area.w, m.grid_area.h);
        m.columns = if gw < 720 {
            4
        } else if gw < 1100 {
            5
        } else if gw < 1500 {
            6
        } else if gw < 2000 {
            7
        } else if gw < 2800 {
            8
        } else {
            9
        };
        m.rows = if gh < 420 {
            2
        } else if gh < 620 {
            3
        } else if gh < 880 {
            4
        } else if gh < 1440 {
            5
        } else {
            6
        };
        m.page_count = m.columns * m.rows;
        m.cell_width = ((f64::from(gw) * Self::FULLSCREEN_CONTENT_WIDTH_RATIO
            / f64::from(m.columns))
        .floor() as i32)
            .max(64);
        m.cell_height = (gh / m.rows).max(64);
        m.label_pixel_size = clamp_round(11, 18, f64::from(m.cell_width) * 0.073);
        m.label_line_height = js_round(f64::from(m.label_pixel_size) * 1.3);
        m.icon_size = 192
            .min(js_round(f64::from(m.cell_width) * 0.48))
            .min((f64::from(m.cell_height - m.label_line_height) / 1.5).floor() as i32)
            .max(32);
        m.cell_spacing = js_round(f64::from(m.icon_size) * 0.1).max(6);
        m.cell_padding_v =
            (f64::from(m.cell_height - m.icon_size - m.cell_spacing - m.label_line_height) / 2.0)
                .floor() as i32;
        m.selection_width = js_round(f64::from(m.icon_size) * 1.44);
        m.selection_padding = js_round(f64::from(m.selection_width - m.icon_size) / 2.0);
        m
    }

    pub fn page_grid(&self) -> Rect {
        let w = self.cell_width.saturating_mul(self.columns);
        let h = self.cell_height.saturating_mul(self.rows);
        Rect::new(
            self.grid_area.x.saturating_add(js_round(
                f64::from(self.grid_area.w.saturating_sub(w)) / 2.0,
            )),
            self.grid_area.y.saturating_add(js_round(
                f64::from(self.grid_area.h.saturating_sub(h)) / 2.0,
            )),
            w,
            h,
        )
    }

    pub fn cell_rect(&self, index: usize) -> Rect {
        let g = self.page_grid();
        let columns = self.columns.max(1) as usize;
        let col = i32::try_from(index % columns).unwrap_or(i32::MAX);
        let row = i32::try_from(index / columns).unwrap_or(i32::MAX);
        Rect::new(
            g.x.saturating_add(col.saturating_mul(self.cell_width)),
            g.y.saturating_add(row.saturating_mul(self.cell_height)),
            self.cell_width,
            self.cell_height,
        )
    }

    pub fn pages_for(&self, total: usize) -> usize {
        pages_for(total, self.page_count.max(1) as usize)
    }
}

/// The root view has zero pages when empty, not a fictitious blank page.
pub fn pages_for(total: usize, cap: usize) -> usize {
    std::num::NonZeroUsize::new(cap).map_or(0, |cap| total.div_ceil(cap.get()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// Selection indexes the whole visible list, not the current page. None on
/// return leaves the selection unchanged (the original -1 sentinel).
pub fn move_selection(
    selected: Option<usize>,
    page: usize,
    total: usize,
    columns: usize,
    page_capacity: usize,
    dir: Direction,
) -> Option<usize> {
    if total == 0 || columns == 0 || page_capacity == 0 || columns > page_capacity {
        return None;
    }
    let page_start = page.checked_mul(page_capacity)?;
    let i = match selected {
        Some(i) if i < total && i / page_capacity == page => i,
        _ => return Some(page_start.min(total - 1)),
    };
    let col = (i - page_start) % columns;
    let row = (i - page_start) / columns;
    let next = if matches!(dir, Direction::Left | Direction::Right) {
        let forward = dir == Direction::Right;
        let at_edge = if forward {
            col == columns - 1 || i == total - 1
        } else {
            col == 0
        };
        if !at_edge {
            if forward {
                i.checked_add(1)?
            } else {
                i.checked_sub(1)?
            }
        } else {
            let target_page = if forward {
                page.checked_add(1)?
            } else {
                page.checked_sub(1)?
            };
            let start = target_page.checked_mul(page_capacity)?;
            if start >= total {
                return None;
            }
            let end = start.saturating_add(page_capacity).min(total);
            let last_row = (end - 1 - start) / columns;
            start
                .saturating_add(row.min(last_row).saturating_mul(columns))
                .saturating_add(if forward { 0 } else { columns - 1 })
                .min(total - 1)
        }
    } else {
        let candidate = if dir == Direction::Up {
            i.checked_sub(columns)?
        } else {
            i.checked_add(columns)?
        };
        if candidate < page_start || candidate - page_start >= page_capacity {
            return None;
        }
        if candidate >= total && (total - 1 - page_start) / columns > row {
            total - 1
        } else {
            candidate
        }
    };
    (next < total).then_some(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Exact fixture values from the original fullscreen metrics test.
    #[test]
    fn fullscreen_1080p_matches_original_qt_launcher_geometry() {
        let m = Metrics::fullscreen(
            1920,
            1080,
            Margins {
                bottom: 86,
                ..Margins::default()
            },
        );
        assert_eq!(
            (m.outer_margin_h, m.outer_margin_v, m.section_spacing),
            (67, 38, 27)
        );
        assert_eq!(
            (
                m.search_pixel_size,
                m.search_field_width,
                m.search_field_height,
                m.search_icon_size
            ),
            (18, 422, 41, 18)
        );
        assert_eq!((m.indicator_dot_size, m.not_found_pixel_size), (12, 38));
        assert_eq!(m.content, Rect::new(67, 46, 1786, 910));
        assert_eq!(m.search_row, Rect::new(67, 46, 1786, 41));
        assert_eq!(m.grid_area, Rect::new(67, 114, 1786, 803));
        assert_eq!(m.indicator_row, Rect::new(67, 944, 1786, 12));
        assert_eq!((m.columns, m.rows, m.page_count), (7, 4, 28));
        assert_eq!(
            (
                m.cell_width,
                m.cell_height,
                m.label_pixel_size,
                m.label_line_height
            ),
            (219, 200, 16, 21)
        );
        assert_eq!(
            (
                m.icon_size,
                m.cell_spacing,
                m.cell_padding_v,
                m.selection_width,
                m.selection_padding
            ),
            (105, 11, 31, 151, 23)
        );
        assert_eq!(m.page_grid(), Rect::new(194, 116, 1533, 800));
        assert_eq!(m.sidebar, Rect::default());
        assert_eq!(m.grid_header, Rect::default());
    }

    #[test]
    fn fullscreen_1440x960_without_dock() {
        let m = Metrics::fullscreen(1440, 960, Margins::default());
        assert_eq!(m.content, Rect::new(50, 42, 1340, 884));
        assert_eq!((m.columns, m.rows), (6, 4));
        assert_eq!(m.pages_for(30), 2);
    }

    #[test]
    fn classic_cards_fit_and_have_distinct_compact_layout() {
        for (w, h, columns, rows) in [(800, 500, 6, 4), (600, 400, 6, 3), (390, 360, 4, 2)] {
            let m = Metrics::classic(w, h);
            let client = Rect::new(0, 0, w, h);
            assert!(client.contains(m.content));
            assert!(client.contains(m.search_row));
            assert!(m.content.contains(m.grid_area));
            assert!(m.search_row.y >= m.grid_area.bottom());
            assert!(m.icon_size >= 24);
            assert!(m.grid_area.contains(m.cell_rect(0)));
            assert!(
                m.grid_area
                    .contains(m.cell_rect((m.page_count - 1) as usize))
            );
            assert_eq!(
                (m.columns, m.rows, m.page_count),
                (columns, rows, columns * rows)
            );
        }
        let large = Metrics::classic(800, 500);
        assert_eq!(large.content, Rect::new(18, 14, 764, 472));
        assert_eq!(large.sidebar, Rect::new(18, 14, 190, 422));
        assert_eq!(large.grid_header, Rect::new(224, 14, 558, 32));
        assert_eq!(large.grid_area, Rect::new(224, 46, 558, 378));
        assert_eq!(large.search_row, Rect::new(18, 448, 764, 38));
        assert_eq!(large.indicator_row, Rect::new(224, 424, 558, 20));
        assert_eq!(
            (
                large.cell_width,
                large.cell_height,
                large.icon_size,
                large.cell_padding_v
            ),
            (93, 94, 46, 5)
        );
        assert_eq!(large.page_grid(), Rect::new(224, 47, 558, 376));
        let narrow = Metrics::classic(390, 360);
        assert_eq!(narrow.sidebar.w, 0);
        assert_eq!(narrow.grid_header.x, narrow.content.x);
        assert_eq!(Metrics::PANEL_RADIUS, 18);
    }

    #[test]
    fn sidebar_threshold_is_exact() {
        assert_eq!(Metrics::classic(659, 500).sidebar.w, 0);
        assert_eq!(Metrics::classic(660, 500).sidebar.w, 156);
    }

    #[test]
    fn classic_placement_uses_resting_dock_without_double_reservation() {
        let work = Rect::new(0, 30, 1920, 1050);
        let dock = Rect::new(500, 994, 920, 86);
        let bottom = classic_placement(work, dock, DockSide::Bottom);
        assert_eq!(bottom, Rect::new(560, 482, 800, 500));
        let already_reserved = Rect::new(0, 30, 1920, 964);
        assert_eq!(
            classic_placement(already_reserved, dock, DockSide::Bottom),
            bottom
        );
        let left = classic_placement(work, Rect::new(0, 500, 80, 300), DockSide::Left);
        assert_eq!(left, Rect::new(92, 305, 800, 500));
        let right = classic_placement(work, Rect::new(1840, 500, 80, 300), DockSide::Right);
        assert_eq!(right, Rect::new(1028, 305, 800, 500));
        let offset = Rect::new(-500, 20, 400, 320);
        assert_eq!(
            classic_placement(offset, Rect::default(), DockSide::Bottom),
            Rect::new(-488, 32, 376, 296)
        );
        // A dock covering the whole workarea must not collapse the card.
        assert_eq!(
            classic_placement(work, work, DockSide::Bottom),
            classic_placement(work, Rect::default(), DockSide::Bottom)
        );
    }

    #[test]
    fn fullscreen_dock_margins_are_only_on_its_edge() {
        let dock = Rect::new(500, 994, 920, 86);
        assert_eq!(
            fullscreen_margins(dock, DockSide::Bottom),
            Margins {
                bottom: 86,
                ..Margins::default()
            }
        );
        let side = Rect::new(-300, 300, 70, 540);
        assert_eq!(
            fullscreen_margins(side, DockSide::Left),
            Margins {
                left: 70,
                ..Margins::default()
            }
        );
        assert_eq!(
            fullscreen_margins(side, DockSide::Right),
            Margins {
                right: 70,
                ..Margins::default()
            }
        );
        assert_eq!(
            fullscreen_margins(Rect::default(), DockSide::Bottom),
            Margins::default()
        );
    }

    #[test]
    fn original_arrow_goldens_and_partial_last_row() {
        use Direction::*;
        for (i, p, d, expected) in [
            (None, 0, Right, Some(0)),
            (None, 1, Down, Some(24)),
            (Some(0), 0, Right, Some(1)),
            (Some(0), 0, Left, None),
            (Some(0), 0, Down, Some(6)),
            (Some(0), 0, Up, None),
            (Some(17), 0, Right, Some(24)),
            (Some(24), 1, Left, Some(5)),
            (Some(19), 0, Down, None),
        ] {
            assert_eq!(move_selection(i, p, 30, 6, 24, d), expected);
        }
        assert_eq!(move_selection(Some(27), 1, 32, 6, 24, Down), Some(31));
        assert_eq!(move_selection(Some(31), 1, 32, 6, 24, Down), None);
        assert_eq!(move_selection(Some(17), 1, 30, 6, 24, Right), Some(24));
        assert_eq!(move_selection(Some(999), 0, 30, 6, 24, Right), Some(0));
        assert_eq!(move_selection(None, 0, 0, 6, 24, Down), None);
        assert_eq!(move_selection(None, 0, 30, 0, 24, Down), None);
        assert_eq!(move_selection(None, 0, 30, 6, 0, Down), None);
    }

    #[test]
    fn page_counts_do_not_create_empty_root_pages_or_overflow() {
        assert_eq!(pages_for(0, 24), 0);
        assert_eq!(pages_for(1, 24), 1);
        assert_eq!(pages_for(24, 24), 1);
        assert_eq!(pages_for(25, 24), 2);
        assert_eq!(pages_for(30, 0), 0);
        assert_eq!(pages_for(usize::MAX, 1), usize::MAX);
    }
}

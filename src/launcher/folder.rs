// Copyright 2026 Sacha Grandcolas
// Copyright 2026 Medusa OS contributors
// SPDX-License-Identifier: BSD-3-Clause
//! Folder geometry and animation from both pinned LaunchpadFolderView sources.
//! The title baseline is supplied by the current renderer's font metrics;
//! all other geometry follows the original logical-coordinate formula.
use super::metrics::Metrics;
use std::time::{Duration, Instant};

pub const OPEN_DURATION: Duration = Duration::from_millis(280);
pub const CLOSE_DURATION: Duration = Duration::from_millis(220);
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BoxF {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}
impl BoxF {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(self) -> f64 {
        self.x + self.w
    }
    pub fn bottom(self) -> f64 {
        self.y + self.h
    }
    pub fn contains(self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn center(self) -> (f64, f64) {
        (self.x + self.w / 2., self.y + self.h / 2.)
    }
    pub fn scaled_in(self, from: Self, into: Self) -> Self {
        if from.w <= 0. || from.h <= 0. {
            return Self::default();
        }
        let scale = into.w / from.w;
        Self::new(
            into.x + (self.x - from.x) * scale,
            into.y + (self.y - from.y) * scale,
            self.w * scale,
            self.h * scale,
        )
    }
}
fn round(x: f64) -> f64 {
    (x + 0.5).floor()
}
pub fn capacity(m: &Metrics, count: usize) -> (usize, usize) {
    let columns = m.columns.clamp(1, 4) as usize;
    let rows = count
        .div_ceil(columns)
        .clamp(1, (m.rows - 1).max(1) as usize);
    (columns, columns * rows)
}
pub fn name_font(m: &Metrics) -> i32 {
    m.label_pixel_size * 2
}
pub fn name_height(m: &Metrics) -> f64 {
    round(name_font(m) as f64 * 1.6)
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FolderGeometry {
    pub panel: BoxF,
    pub title: BoxF,
    pub indicator: BoxF,
    pub grid: BoxF,
    pub columns: usize,
    pub capacity: usize,
    pub pages: usize,
}
impl FolderGeometry {
    pub fn new(m: &Metrics, count: usize, baseline: f64) -> Self {
        let (columns, capacity) = capacity(m, count);
        let pages = count.div_ceil(capacity).max(1);
        let pad = m.cell_spacing as f64;
        let cw = m.cell_width as f64;
        let ch = m.cell_height as f64;
        let gridw = columns as f64 * cw;
        let gridh = (capacity / columns) as f64 * ch;
        let width = gridw + 2. * pad;
        let height = gridh + 2. * pad;
        let title_height = baseline + 4. * pad;
        let dot = m.indicator_dot_size as f64;
        let indicator_height = if pages > 1 { 3. * pad + dot + 6. } else { 0. };
        let panel = BoxF::new(
            m.content.x as f64 + round((m.content.w as f64 - width) / 2.),
            m.content.y as f64
                + round((m.content.h as f64 - title_height - height - indicator_height) / 2.)
                + title_height,
            width,
            height,
        );
        let name_width = width.min(m.search_field_width as f64);
        let title = BoxF::new(
            panel.x + round((width - name_width) / 2.),
            panel.y - title_height,
            name_width,
            name_height(m),
        );
        let dot_spacing = round(dot * 1.4);
        let dot_width = pages as f64 * dot + (pages - 1) as f64 * dot_spacing + 12.;
        let indicator = BoxF::new(
            panel.x + round((width - dot_width) / 2.),
            panel.bottom() + 3. * pad - 6.,
            dot_width,
            dot + 12.,
        );
        let grid = BoxF::new(panel.x + pad, panel.y + pad, gridw, gridh);
        Self {
            panel,
            title,
            indicator,
            grid,
            columns,
            capacity,
            pages,
        }
    }
    pub fn cell(self, m: &Metrics, slot: usize, page_offset: f64) -> BoxF {
        BoxF::new(
            self.grid.x + (slot % self.columns) as f64 * m.cell_width as f64 + page_offset,
            self.grid.y + (slot / self.columns) as f64 * m.cell_height as f64,
            m.cell_width as f64,
            m.cell_height as f64,
        )
    }
}
#[derive(Clone, Copy, Debug)]
struct Flight {
    from: f64,
    to: f64,
    started: Instant,
    duration: Duration,
    elapsed: Duration,
}
#[derive(Debug, Default)]
pub struct FolderMotion {
    progress: f64,
    from: Option<BoxF>,
    flight: Option<Flight>,
}
impl FolderMotion {
    pub fn progress(&self) -> f64 {
        self.progress
    }
    pub fn animating(&self) -> bool {
        self.flight.is_some()
    }
    pub fn open(&mut self, from: Option<BoxF>, now: Instant) {
        self.from = from.filter(|r| r.w > 0. && r.h > 0.);
        self.progress = 0.;
        self.flight = Some(Flight {
            from: 0.,
            to: 1.,
            started: now,
            duration: OPEN_DURATION,
            elapsed: Duration::ZERO,
        });
    }
    pub fn dismiss(&mut self, now: Instant) {
        self.sample(now);
        self.flight = Some(Flight {
            from: self.progress,
            to: 0.,
            started: now,
            duration: CLOSE_DURATION,
            elapsed: Duration::ZERO,
        });
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    pub fn sample(&mut self, now: Instant) -> f64 {
        if let Some(f) = self.flight.as_mut() {
            f.elapsed = f.elapsed.max(now.saturating_duration_since(f.started));
            if f.elapsed >= f.duration {
                self.progress = f.to;
                self.flight = None;
            } else {
                let t = f.elapsed.as_secs_f64() / f.duration.as_secs_f64();
                self.progress = f.from + (f.to - f.from) * (1. - (1. - t).powi(3));
            }
        }
        self.progress
    }
    /// Source transform scales around the panel center and translates toward
    /// the opening icon center. Title and indicator stay at their normal layout.
    pub fn panel(&self, panel: BoxF) -> BoxF {
        if panel.w <= 0. || panel.h <= 0. {
            return panel;
        }
        let p = self.progress;
        let (x, y) = panel.center();
        let (start, tx, ty) = self.from.map_or((0.9, 0., 0.), |r| {
            let (rx, ry) = r.center();
            (r.w / panel.w, (rx - x) * (1. - p), (ry - y) * (1. - p))
        });
        let s = start + (1. - start) * p;
        BoxF::new(
            x + tx - panel.w * s / 2.,
            y + ty - panel.h * s / 2.,
            panel.w * s,
            panel.h * s,
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_open_close_curve_and_origin() {
        let t = Instant::now();
        let mut f = FolderMotion::default();
        let icon = BoxF::new(100., 40., 46., 46.);
        let panel = BoxF::new(200., 200., 400., 200.);
        f.open(Some(icon), t);
        assert_eq!(f.panel(panel).center(), icon.center());
        assert_eq!(f.panel(panel).w, 46.);
        assert_eq!(f.sample(t + OPEN_DURATION / 2), 0.875);
        f.dismiss(t + OPEN_DURATION / 2);
        assert_eq!(
            f.sample(t + OPEN_DURATION / 2 + CLOSE_DURATION / 2),
            0.109375
        );
        assert_eq!(f.sample(t + OPEN_DURATION / 2 + CLOSE_DURATION), 0.);
        assert!(!f.animating());
    }
    #[test]
    fn source_dynamic_rows_content_and_panel_padding() {
        let m = Metrics::classic(800, 500);
        let f = FolderGeometry::new(&m, 2, 30.);
        assert_eq!(f.columns, 4);
        assert_eq!(f.capacity, 4);
        assert_eq!(f.pages, 1);
        assert_eq!(f.panel.w, (4 * m.cell_width + 2 * m.cell_spacing) as f64);
        assert_eq!(f.panel.h, (m.cell_height + 2 * m.cell_spacing) as f64);
        assert!(f.title.bottom() <= f.panel.y);
        let f = FolderGeometry::new(&m, 25, 30.);
        assert_eq!(f.capacity, 12);
        assert_eq!(f.pages, 3);
        assert_eq!(f.grid.h, (3 * m.cell_height) as f64);
    }
}

// Copyright 2026 Reion Wong <reionwong@gmail.com> (original Cutefish source)
// Copyright 2026 Medusa OS contributors (Lawn launcher adaptations)
// SPDX-License-Identifier: BSD-3-Clause
//! Original LaunchpadPageIndicator geometry, 200ms opacity outCubic and
//! 160ms per-dot linear alpha. Host provides actual painted rect and monotonic
//! time. This model cannot grant native compositor input authority.
use super::folder::BoxF;
use std::time::{Duration, Instant};
pub const PADDING: f64 = 6.;
pub const OPACITY_DURATION: Duration = Duration::from_millis(200);
pub const ALPHA_DURATION: Duration = Duration::from_millis(160);
pub fn round(x: f64) -> f64 {
    (x + 0.5).floor()
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IndicatorGeometry {
    pub bounds: BoxF,
    pub dot: f64,
    pub spacing: f64,
    pub count: usize,
}
impl IndicatorGeometry {
    pub fn centered(row: BoxF, dot: f64, count: usize) -> Self {
        let spacing = round(dot * 1.4);
        let w = count as f64 * dot + count.saturating_sub(1) as f64 * spacing + 2. * PADDING;
        let h = dot + 2. * PADDING;
        Self {
            bounds: BoxF::new(
                row.x + round((row.w - w) / 2.),
                row.y + round((row.h - h) / 2.),
                w,
                h,
            ),
            dot,
            spacing,
            count,
        }
    }
    pub fn at(bounds: BoxF, dot: f64, count: usize) -> Self {
        Self {
            bounds,
            dot,
            spacing: round(dot * 1.4),
            count,
        }
    }
    pub fn dot_rect(&self, i: usize) -> BoxF {
        BoxF::new(
            self.bounds.x + PADDING + i as f64 * (self.dot + self.spacing),
            self.bounds.y + PADDING,
            self.dot,
            self.dot,
        )
    }
    pub fn pick(&self, x: f64) -> Option<usize> {
        if self.count <= 1 || !x.is_finite() || self.dot <= 0. {
            return None;
        }
        // Equivalent to source half-spacing intervals, O(1) for large pages.
        let pitch = self.dot + self.spacing;
        let pos = x - self.bounds.x - PADDING + self.spacing / 2.;
        if pos < 0. {
            return None;
        }
        let i = (pos / pitch).floor() as usize;
        (i < self.count).then_some(i)
    }
    pub fn visible(&self, left: f64, right: f64) -> std::ops::Range<usize> {
        let pitch = self.dot + self.spacing;
        if !pitch.is_finite() || pitch <= 0. || right <= left {
            return 0..0;
        }
        let origin = self.bounds.x + PADDING;
        let first = ((left - origin - self.dot) / pitch).floor().max(0.) as usize;
        let end = ((right - origin) / pitch).ceil().max(0.) as usize;
        first.min(self.count)..end.min(self.count).max(first.min(self.count))
    }
}
#[derive(Clone, Copy, Debug)]
struct Tween {
    from: f64,
    to: f64,
    start: Instant,
    duration: Duration,
    elapsed: Duration,
    cubic: bool,
}
impl Tween {
    fn new(from: f64, to: f64, start: Instant, duration: Duration, cubic: bool) -> Self {
        Self {
            from,
            to,
            start,
            duration,
            elapsed: Duration::ZERO,
            cubic,
        }
    }
    fn sample(&mut self, now: Instant) -> (f64, bool) {
        self.elapsed = self.elapsed.max(now.saturating_duration_since(self.start));
        if self.elapsed >= self.duration {
            return (self.to, true);
        }
        let t = self.elapsed.as_secs_f64() / self.duration.as_secs_f64();
        let t = if self.cubic { 1. - (1. - t).powi(3) } else { t };
        (self.from + (self.to - self.from) * t, false)
    }
}
#[derive(Debug, Default)]
pub struct Indicator {
    initialized: bool,
    count: usize,
    current: Option<usize>,
    opacity: f64,
    alpha: Vec<f64>,
    from: Vec<f64>,
    fading: Option<Tween>,
    color: Option<Tween>,
}
impl Indicator {
    pub fn opacity(&self) -> f64 {
        self.opacity
    }
    pub fn alpha(&self, i: usize) -> f64 {
        self.alpha.get(i).copied().unwrap_or(0.)
    }
    pub fn animating(&self) -> bool {
        self.fading.is_some() || self.color.is_some()
    }
    pub fn reset(&mut self) {
        *self = Self::default()
    }
    pub fn set(&mut self, count: usize, current: Option<usize>, now: Instant, animate: bool) {
        self.sample(now);
        let current = current.filter(|i| *i < count);
        let animate = animate && self.initialized;
        self.initialized = true;
        let target = if count > 1 { 1. } else { 0. };
        if count != self.count {
            self.count = count;
            self.current = current;
            self.alpha = vec![0.5; count];
            if let Some(i) = current {
                self.alpha[i] = 1.;
            }
            self.color = None;
            self.from.clear();
        }
        if self.fading.map_or(self.opacity, |t| t.to) != target {
            if animate {
                self.fading = Some(Tween::new(
                    self.opacity,
                    target,
                    now,
                    OPACITY_DURATION,
                    true,
                ));
            } else {
                self.opacity = target;
                self.fading = None;
            }
        }
        if current != self.current {
            self.current = current;
            if animate {
                self.from.clone_from(&self.alpha);
                self.color = Some(Tween::new(0., 1., now, ALPHA_DURATION, false));
            } else {
                self.color = None;
                self.alpha.fill(0.5);
                if let Some(i) = current {
                    self.alpha[i] = 1.;
                }
            }
        }
    }
    pub fn sample(&mut self, now: Instant) {
        if let Some(t) = &mut self.fading {
            let (x, end) = t.sample(now);
            self.opacity = x;
            if end {
                self.fading = None
            }
        }
        if let Some(t) = &mut self.color {
            let (x, end) = t.sample(now);
            for (i, (from, a)) in self.from.iter().zip(&mut self.alpha).enumerate() {
                let target = if self.current == Some(i) { 1. } else { 0.5 };
                *a = from + (target - from) * x;
            }
            if end {
                self.color = None;
                self.from.clear();
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_padding_spacing_and_half_gap() {
        let g = IndicatorGeometry::centered(BoxF::new(10., 20., 200., 40.), 7., 3);
        assert_eq!(g.spacing, 10.);
        assert_eq!(g.bounds.w, 53.);
        let d = g.dot_rect(1);
        assert_eq!(g.pick(d.x - 5.), Some(1));
        assert_eq!(g.pick(d.right() + 5.), Some(2));
        assert_eq!(g.pick(g.bounds.x), None);
        assert_eq!(g.pick(g.bounds.right()), None);
        assert!(g.visible(d.x, d.right()).contains(&1));
    }
    #[test]
    fn source_alpha_retargets_without_jumps_count_changes_reset() {
        let t = Instant::now();
        let mut s = Indicator::default();
        s.set(3, Some(0), t, true);
        assert_eq!(s.opacity(), 1.);
        assert_eq!(s.alpha(0), 1.);
        assert_eq!(s.alpha(1), 0.5);
        assert!(!s.animating());
        s.set(3, Some(1), t, true);
        s.sample(t + ALPHA_DURATION / 2);
        assert_eq!(s.alpha(0), 0.75);
        assert_eq!(s.alpha(1), 0.75);
        s.set(3, Some(2), t + ALPHA_DURATION / 2, true);
        assert_eq!(s.alpha(1), 0.75);
        s.sample(t + ALPHA_DURATION / 2 + ALPHA_DURATION);
        assert_eq!(s.alpha(2), 1.);
        assert_eq!(s.alpha(0), 0.5);
        s.set(1, Some(0), t + ALPHA_DURATION * 2, true);
        assert_eq!(s.alpha(0), 1.);
        s.sample(t + ALPHA_DURATION * 2 + OPACITY_DURATION / 2);
        assert_eq!(s.opacity(), 0.125);
        s.sample(t + ALPHA_DURATION * 2 + OPACITY_DURATION);
        assert_eq!(s.opacity(), 0.);
        assert!(!s.animating());
    }
}

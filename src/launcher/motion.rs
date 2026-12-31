// Copyright 2026 Reion Wong <reionwong@gmail.com> (original Cutefish source)
// Copyright 2026 Medusa OS contributors (Lawn launcher adaptations)
// SPDX-License-Identifier: BSD-3-Clause
//! Shared launcher page motion, adapted from the original windowed b9331fe
//! and fullscreen 1140e launchpad_view.cpp/launchpad_tween.h, and the existing
//! Lawn Rust port (86927660, launchpad_drag.rs/launchpad_tween.rs).
//! Coordinates are logical pixels and time comes from the caller's monotonic
//! native event/frame clock. This module does not claim a native touch grab,
//! compositor authority, or a gesture source the host has not provided.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub const SLIDE_DURATION: Duration = Duration::from_millis(300);
/// The source's shorter settle hold follows an actual reorder, not a page
/// slide or flick release (both hold for the full 300 ms slide duration).
pub const REORDER_SETTLE_DURATION: Duration = Duration::from_millis(270);
pub const WHEEL_RESET_DURATION: Duration = Duration::from_millis(250);
pub const FLICK_SAMPLE_WINDOW: Duration = Duration::from_millis(100);
const MAX_FLICK_SAMPLES: usize = 256;
pub const FLICK_THRESHOLD: f64 = 10.0;
pub const FLICK_VELOCITY: f64 = 400.0;

/// The host maps only real, admitted background pointer/touch events here.
/// A second source cannot steal an active gesture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwipeSource {
    Pointer,
    Touch(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwipeEnd {
    Ignored,
    /// Press/release without crossing the threshold. The caller decides whether
    /// an actual background click dismisses its provider (fullscreen yes,
    /// Classic no).
    Click,
    /// Swipe released and settling to the indicated page.
    Settled {
        page: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageOffset {
    pub page: usize,
    /// Placement offset in surface coordinates, rounded to 1/64 logical px.
    pub x: f64,
}

#[derive(Clone, Copy, Debug)]
struct Slide {
    from: f64,
    to: f64,
    started: Instant,
    // Retain monotonic elapsed time even if frame callbacks arrive out of order.
    elapsed: Duration,
}

fn in_out_quad(t: f64) -> f64 {
    if t < 0.5 {
        2.0 * t * t
    } else {
        -2.0 * t * t + 4.0 * t - 1.0
    }
}

impl Slide {
    fn sample(&mut self, now: Instant) -> (f64, bool) {
        self.elapsed = self
            .elapsed
            .max(now.saturating_duration_since(self.started));
        if self.elapsed >= SLIDE_DURATION {
            return (self.to, true);
        }
        let t = self.elapsed.as_secs_f64() / SLIDE_DURATION.as_secs_f64();
        (self.from + (self.to - self.from) * in_out_quad(t), false)
    }
}

#[derive(Debug)]
struct Swipe {
    source: SwipeSource,
    press_x: f64,
    press_content_x: f64,
    flicking: bool,
    last_input: Instant,
    samples: VecDeque<(Instant, f64)>,
}

impl Swipe {
    fn new(source: SwipeSource, x: f64, content_x: f64, now: Instant) -> Self {
        Self {
            source,
            press_x: x,
            press_content_x: content_x,
            flicking: false,
            last_input: now,
            samples: VecDeque::new(),
        }
    }

    fn add_sample(&mut self, now: Instant, x: f64) {
        self.samples.push_back((now, x));
        // Both original implementations keep at least two motion samples,
        // even when the earlier of that pair is older than 100 ms.
        while self.samples.len() > 2
            && self
                .samples
                .front()
                .is_some_and(|&(t, _)| now.saturating_duration_since(t) > FLICK_SAMPLE_WINDOW)
        {
            self.samples.pop_front();
        }
        // A malformed/high-rate source cannot allocate unbounded samples
        // within the 100ms window. The source velocity uses the oldest
        // retained sample; keep that and the newest rather than replacing it.
        while self.samples.len() > MAX_FLICK_SAMPLES {
            self.samples.remove(1);
        }
    }

    fn velocity(&self, now: Instant, release_x: f64) -> f64 {
        if self.samples.len() < 2 {
            return 0.0;
        }
        let &(old, x) = self.samples.front().expect("nonempty sample pair");
        let elapsed = now.saturating_duration_since(old).as_secs_f64();
        if elapsed > 0.0 {
            (release_x - x) / elapsed
        } else {
            0.0
        }
    }
}

/// One root or folder's deterministic page state. The target page (indicator)
/// changes immediately on a turn; the sampled content offset then follows the
/// original in/out-quadratic slide. Geometry is supplied by the host; Classic
/// and FullScreen both use their surface width as the root page stride.
#[derive(Debug)]
pub struct PageMotion {
    width: f64,
    pages: usize,
    page: Option<usize>,
    content_x: f64,
    slide: Option<Slide>,
    swipe: Option<Swipe>,
    settle_until: Option<Instant>,
    wheel_accum: f64,
    wheel_until: Option<Instant>,
}

fn usable_width(width: f64, pages: usize) -> f64 {
    // A temporarily unavailable or malformed surface has no visible pages.
    if width.is_finite() && width >= 1.0 && (64.0 * width * pages as f64).is_finite() {
        width
    } else {
        0.0
    }
}

impl PageMotion {
    pub fn new(width: f64, pages: usize) -> Self {
        Self {
            width: usable_width(width, pages),
            pages,
            page: (pages > 0).then_some(0),
            content_x: 0.0,
            slide: None,
            swipe: None,
            settle_until: None,
            wheel_accum: 0.0,
            wheel_until: None,
        }
    }

    pub fn page(&self) -> Option<usize> {
        self.page
    }
    pub fn content_x(&self) -> f64 {
        self.content_x
    }
    pub fn total_pages(&self) -> usize {
        self.pages
    }
    pub fn width(&self) -> f64 {
        self.width
    }
    pub fn animating(&self) -> bool {
        self.slide.is_some()
    }
    pub fn pressed(&self) -> bool {
        self.swipe.is_some()
    }
    pub fn swiping(&self) -> bool {
        self.swipe.as_ref().is_some_and(|s| s.flicking)
    }
    pub fn settling(&self, now: Instant) -> bool {
        self.swiping() || self.settle_until.is_some_and(|until| now < until)
    }

    fn page_x(&self, page: usize) -> f64 {
        page as f64 * self.width
    }

    fn nearest_page(&self, content: f64, width: f64) -> Option<usize> {
        if self.pages == 0 {
            return None;
        }
        let page = if width > 0.0 {
            (content / width).round() as usize
        } else {
            0
        };
        Some(page.min(self.pages - 1))
    }

    fn clear_wheel(&mut self) {
        self.wheel_accum = 0.0;
        self.wheel_until = None;
    }

    fn expire_wheel(&mut self, now: Instant) {
        if self.wheel_until.is_some_and(|until| now >= until) {
            self.clear_wheel();
        }
    }

    /// Sample the current frame, not the requested page. The terminal frame is
    /// exactly the target offset, with no floating-point residual.
    pub fn sample(&mut self, now: Instant) -> f64 {
        self.expire_wheel(now);
        if self.settle_until.is_some_and(|until| now >= until) {
            self.settle_until = None;
        }
        if let Some(slide) = self.slide.as_mut() {
            let (value, finished) = slide.sample(now);
            self.content_x = value;
            if finished {
                self.slide = None;
            }
        }
        self.content_x
    }

    /// Preserve an existing target when the catalog gains/loses pages, unless
    /// that target no longer exists. A changed surface stride invalidates the
    /// old coordinate space, so settle immediately to the clamped target.
    /// Empty root catalogs have no selected page.
    pub fn set_layout(&mut self, width: f64, pages: usize, now: Instant) {
        self.sample(now);
        let width = usable_width(width, pages);
        let target = (pages > 0).then(|| self.page.unwrap_or(0).min(pages - 1));
        let reset = self.width != width || target != self.page || (pages == 0 && self.pages != 0);
        self.width = width;
        self.pages = pages;
        if reset {
            self.page = target;
            self.content_x = target.map_or(0.0, |page| self.page_x(page));
            self.slide = None;
            self.swipe = None;
            self.settle_until = None;
            self.clear_wheel();
        }
    }

    fn start_slide(&mut self, page: usize, now: Instant) {
        self.page = Some(page);
        let to = self.page_x(page);
        self.settle_until = now.checked_add(SLIDE_DURATION);
        self.slide = Some(Slide {
            from: self.content_x,
            to,
            started: now,
            elapsed: Duration::ZERO,
        });
    }

    /// Equivalent to goToPage: stop a swipe, reject an out-of-range/same page,
    /// update the indicator target immediately, animate from the visible offset.
    pub fn go_to_page(&mut self, page: usize, now: Instant) -> bool {
        self.cancel_swipe(now);
        if page >= self.pages || Some(page) == self.page {
            return false;
        }
        if self.width == 0.0 {
            self.page = Some(page);
            self.content_x = 0.0;
            self.slide = None;
            self.settle_until = None;
        } else {
            self.start_slide(page, now);
        }
        true
    }

    /// Equivalent to jumpToPage: synchronous clamped change, no slide.
    /// An existing settle hold is not extended.
    pub fn jump_to_page(&mut self, page: usize, now: Instant) {
        self.cancel_swipe(now);
        self.slide = None;
        self.page = (self.pages > 0).then(|| page.min(self.pages - 1));
        self.content_x = self.page.map_or(0.0, |target| self.page_x(target));
    }

    /// Stop an admitted swipe. A threshold-free press does not interrupt a
    /// currently running page slide. A moving swipe snaps to its nearest page
    /// as the original stopSwipe/settleSwipe does.
    pub fn cancel_swipe(&mut self, now: Instant) {
        self.sample(now);
        if self.swipe.take().is_some_and(|s| s.flicking) {
            self.page = self.nearest_page(self.content_x, self.width);
            self.content_x = self.page.map_or(0.0, |page| self.page_x(page));
            self.slide = None;
        }
    }

    /// On hide or provider teardown, finish synchronously. The next show must
    /// not replay a hidden slide, held gesture or wheel residue.
    pub fn finish(&mut self, now: Instant) {
        self.cancel_swipe(now);
        if let Some(slide) = self.slide.take() {
            self.content_x = slide.to;
        }
        self.settle_until = None;
        self.clear_wheel();
    }

    pub fn mark_reorder(&mut self, now: Instant) {
        self.sample(now);
        self.settle_until = now.checked_add(REORDER_SETTLE_DURATION);
    }

    /// Start one admitted background gesture. The original does not stop a
    /// page slide until the movement threshold actually crosses.
    pub fn begin_swipe(&mut self, source: SwipeSource, x: f64, now: Instant) -> bool {
        if self.swipe.is_some() || !x.is_finite() {
            return false;
        }
        self.sample(now);
        self.swipe = Some(Swipe::new(source, x, self.content_x, now));
        true
    }

    /// True only once movement has crossed the threshold and the pointer/touch
    /// owns the active swipe. The first crossing deliberately has no offset
    /// jump, following the visible transform at that instant.
    pub fn update_swipe(&mut self, source: SwipeSource, x: f64, now: Instant) -> bool {
        if !x.is_finite()
            || self.width <= 0.0
            || self.pages == 0
            || self
                .swipe
                .as_ref()
                .is_none_or(|s| s.source != source || now < s.last_input)
        {
            return false;
        }
        self.sample(now);
        let maximum = self.page_x(self.pages - 1);
        let swipe = self.swipe.as_mut().expect("admitted swipe");
        let dx = x - swipe.press_x;
        if !dx.is_finite() {
            return false;
        }
        swipe.last_input = now;
        if !swipe.flicking {
            if dx.abs() < FLICK_THRESHOLD {
                return false;
            }
            let anchor = self.content_x + dx;
            if !anchor.is_finite() {
                return false;
            }
            swipe.flicking = true;
            self.slide = None;
            swipe.press_content_x = anchor;
        }
        let mut offset = swipe.press_content_x - dx;
        if !offset.is_finite() {
            return false;
        }
        if offset < 0.0 {
            offset /= 2.0;
        } else if offset > maximum {
            offset = maximum + (offset - maximum) / 2.0;
        }
        self.content_x = offset;
        swipe.add_sample(now, x);
        true
    }

    /// Release computes the original adjusted press-anchor page and recent
    /// sampled velocity. The target is at most one page from that anchor,
    /// and never outside the catalog. A fast leftward flick advances pages.
    pub fn end_swipe(&mut self, source: SwipeSource, x: f64, now: Instant) -> SwipeEnd {
        if self
            .swipe
            .as_ref()
            .is_none_or(|s| s.source != source || now < s.last_input)
        {
            return SwipeEnd::Ignored;
        }
        if !x.is_finite() {
            self.cancel_swipe(now);
            return SwipeEnd::Ignored;
        }
        self.sample(now);
        let swipe = self.swipe.take().expect("admitted swipe");
        if !swipe.flicking {
            return SwipeEnd::Click;
        }
        let Some(mut page) = self.nearest_page(self.content_x, self.width) else {
            return SwipeEnd::Ignored;
        };
        let from = self
            .nearest_page(swipe.press_content_x, self.width.max(1.0))
            .expect("existing pages");
        let velocity = swipe.velocity(now, x);
        if velocity.abs() > FLICK_VELOCITY {
            page = if velocity < 0.0 {
                from.saturating_add(1).min(self.pages - 1)
            } else {
                from.saturating_sub(1)
            };
        }
        page = page.clamp(
            from.saturating_sub(1),
            from.saturating_add(1).min(self.pages - 1),
        );
        self.start_slide(page, now);
        SwipeEnd::Settled { page }
    }

    /// value120 units, not arbitrary pixels. Vertical takes priority over
    /// horizontal as in both originals. A direction reversal clears the
    /// accumulator; every nonzero event resets the 250 ms idle timer. At most
    /// one page is turned, discarding any threshold remainder. True means the
    /// target page changed, not merely that the event was accumulated.
    pub fn wheel(&mut self, value120x: f64, value120y: f64, now: Instant) -> bool {
        let delta = if value120y != 0.0 {
            -value120y
        } else {
            -value120x
        };
        if !delta.is_finite() || delta == 0.0 {
            return false;
        }
        self.sample(now);
        self.wheel_until = now.checked_add(WHEEL_RESET_DURATION);
        if self.settling(now) {
            self.wheel_accum = 0.0;
            return false;
        }
        if (self.wheel_accum > 0.0) != (delta > 0.0) {
            self.wheel_accum = 0.0;
        }
        self.wheel_accum += delta;
        if self.wheel_accum.abs() < 120.0 {
            return false;
        }
        self.wheel_accum = 0.0;
        let page = self.page.unwrap_or(0);
        let target = if delta > 0.0 {
            page.checked_sub(1)
        } else {
            page.checked_add(1)
        };
        target.is_some_and(|target| self.go_to_page(target, now))
    }

    /// Only pages intersecting the visible surface, in increasing page order.
    /// Matches placePages' rounded offset and strict abs(offset) < width.
    /// For ordinary surfaces the neighboring-page calculation is constant
    /// time regardless of catalog size.
    pub fn visible_pages(&mut self, now: Instant) -> Vec<PageOffset> {
        self.sample(now);
        if self.pages == 0 || self.width <= 0.0 {
            return Vec::new();
        }
        // Quantization can move an offset across the strict visibility edge.
        // Include the immediate candidates either side and test the exact
        // source predicate, rather than blindly choosing the target page.
        // A logical surface less than one pixel wide has no valid page
        // stride; usable_width treats that transient geometry as unavailable.
        let tolerance = self.width + 1.0 / 128.0;
        let lo = ((self.content_x - tolerance) / self.width).floor() as usize;
        let hi = ((self.content_x + tolerance) / self.width).ceil() as usize;
        let hi = hi.min(self.pages - 1);
        if lo > hi {
            return Vec::new();
        }
        (lo..=hi)
            .filter_map(|page| {
                let x = ((self.page_x(page) - self.content_x) * 64.0).round() / 64.0;
                (x.abs() < self.width).then_some(PageOffset { page, x })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(t: Instant, n: u64) -> Instant {
        t + Duration::from_millis(n)
    }
    fn pointer() -> SwipeSource {
        SwipeSource::Pointer
    }

    #[test]
    fn exact_original_threshold_and_velocity_fixture() {
        let t = Instant::now();
        let mut m = PageMotion::new(800.0, 3);
        assert!(m.begin_swipe(pointer(), 500.0, t));
        assert!(!m.update_swipe(pointer(), 492.0, t));
        assert_eq!(m.content_x(), 0.0);
        assert!(m.update_swipe(pointer(), 480.0, t));
        assert_eq!(m.content_x(), 0.0); // no first-crossing discontinuity
        assert!(m.update_swipe(pointer(), 420.0, ms(t, 30)));
        assert_eq!(m.content_x(), 60.0);
        assert_eq!(
            m.end_swipe(pointer(), 390.0, ms(t, 50)),
            SwipeEnd::Settled { page: 1 }
        );
        assert_eq!(m.page(), Some(1));
        assert_eq!(m.content_x(), 60.0);
        assert!(m.animating());
        assert_eq!(m.sample(ms(t, 350)), 800.0);
        assert!(!m.animating());
    }

    #[test]
    fn half_rubber_band_on_both_edges_and_single_page_release_limit() {
        let t = Instant::now();
        let mut m = PageMotion::new(800.0, 3);
        m.begin_swipe(pointer(), 10.0, t);
        assert!(m.update_swipe(pointer(), 20.0, t)); // threshold is inclusive
        m.update_swipe(pointer(), 40.0, ms(t, 20));
        assert_eq!(m.content_x(), -10.0);
        assert_eq!(
            m.end_swipe(pointer(), 40.0, ms(t, 100)),
            SwipeEnd::Settled { page: 0 }
        );
        m.finish(ms(t, 100));
        m.jump_to_page(2, ms(t, 150));
        m.begin_swipe(pointer(), 500.0, ms(t, 150));
        m.update_swipe(pointer(), 490.0, ms(t, 150));
        m.update_swipe(pointer(), 390.0, ms(t, 300));
        assert_eq!(m.content_x(), 1650.0);
        assert_eq!(
            m.end_swipe(pointer(), 300.0, ms(t, 400)),
            SwipeEnd::Settled { page: 2 }
        );
        m.finish(ms(t, 400));
        m.jump_to_page(0, ms(t, 500));
        m.begin_swipe(pointer(), 500.0, ms(t, 500));
        m.update_swipe(pointer(), 490.0, ms(t, 500));
        m.update_swipe(pointer(), -3000.0, ms(t, 2500));
        // Drag across more than two pages, release can only move one
        // from the original threshold-adjusted anchor.
        assert_eq!(
            m.end_swipe(pointer(), -3000.0, ms(t, 5000)),
            SwipeEnd::Settled { page: 1 }
        );
    }

    #[test]
    fn velocity_threshold_is_strict_and_keeps_recent_samples() {
        let t = Instant::now();
        let mut m = PageMotion::new(800.0, 3);
        m.begin_swipe(pointer(), 500.0, t);
        m.update_swipe(pointer(), 490.0, t);
        m.update_swipe(pointer(), 470.0, ms(t, 25));
        // Exactly 400 px/s: nearest page remains zero.
        assert_eq!(
            m.end_swipe(pointer(), 450.0, ms(t, 100)),
            SwipeEnd::Settled { page: 0 }
        );
        m.finish(ms(t, 100));
        // The stale first sample would imply a much slower flick. Three
        // samples cause it to be discarded; the two newest are retained.
        m.begin_swipe(pointer(), 500.0, ms(t, 200));
        m.update_swipe(pointer(), 490.0, ms(t, 200));
        m.update_swipe(pointer(), 480.0, ms(t, 400));
        m.update_swipe(pointer(), 460.0, ms(t, 420));
        assert_eq!(
            m.end_swipe(pointer(), 450.0, ms(t, 450)),
            SwipeEnd::Settled { page: 1 }
        );
    }

    #[test]
    fn slow_release_uses_nearest_and_click_only_before_threshold() {
        let t = Instant::now();
        let mut m = PageMotion::new(800.0, 3);
        m.begin_swipe(pointer(), 500.0, t);
        m.update_swipe(pointer(), 492.0, t);
        assert_eq!(m.end_swipe(pointer(), 492.0, ms(t, 100)), SwipeEnd::Click);
        assert_eq!(m.page(), Some(0));
        m.begin_swipe(pointer(), 500.0, ms(t, 200));
        m.update_swipe(pointer(), 490.0, ms(t, 200));
        m.update_swipe(pointer(), 90.0, ms(t, 1200));
        assert_eq!(m.content_x(), 400.0);
        assert_eq!(
            m.end_swipe(pointer(), 90.0, ms(t, 2200)),
            SwipeEnd::Settled { page: 1 }
        );
    }

    #[test]
    fn slide_opening_offsets_and_visible_pages_follow_exact_curve() {
        let t = Instant::now();
        let mut m = PageMotion::new(800.0, 3);
        assert!(m.go_to_page(1, t));
        assert_eq!(m.page(), Some(1));
        assert_eq!(m.visible_pages(t), vec![PageOffset { page: 0, x: 0.0 }]);
        assert_eq!(m.sample(ms(t, 75)), 100.0);
        assert_eq!(
            m.visible_pages(ms(t, 75)),
            vec![
                PageOffset { page: 0, x: -100.0 },
                PageOffset { page: 1, x: 700.0 }
            ]
        );
        assert_eq!(m.sample(ms(t, 150)), 400.0);
        assert_eq!(m.sample(ms(t, 100)), 400.0); // out-of-order frame does not rewind
        assert_eq!(m.sample(ms(t, 225)), 700.0);
        assert_eq!(m.sample(ms(t, 300)), 800.0);
        assert_eq!(
            m.visible_pages(ms(t, 300)),
            vec![PageOffset { page: 1, x: 0.0 }]
        );
        assert!(!m.animating());
    }

    #[test]
    fn offsets_are_rounded_to_sixty_fourth_and_strictly_visible() {
        let t = Instant::now();
        let mut m = PageMotion::new(100.0, 4);
        m.begin_swipe(pointer(), 50.0, t);
        m.update_swipe(pointer(), 40.0, t);
        m.update_swipe(pointer(), 20.123, ms(t, 1));
        assert_eq!(
            m.visible_pages(ms(t, 1)),
            vec![
                PageOffset {
                    page: 0,
                    x: -19.875
                },
                PageOffset { page: 1, x: 80.125 },
            ]
        );
        m.jump_to_page(2, ms(t, 2));
        assert_eq!(
            m.visible_pages(ms(t, 2)),
            vec![PageOffset { page: 2, x: 0.0 }]
        );
    }

    #[test]
    fn swipe_interrupts_slide_only_on_crossing_and_other_touch_cannot_steal() {
        let t = Instant::now();
        let mut m = PageMotion::new(800.0, 3);
        m.go_to_page(1, t);
        let touch = SwipeSource::Touch(42);
        assert!(m.begin_swipe(touch, 500.0, ms(t, 75)));
        assert!(!m.begin_swipe(SwipeSource::Touch(43), 300.0, ms(t, 75)));
        assert!(!m.update_swipe(pointer(), 300.0, ms(t, 90)));
        assert_eq!(
            m.end_swipe(SwipeSource::Touch(43), 300.0, ms(t, 90)),
            SwipeEnd::Ignored
        );
        assert!(!m.update_swipe(touch, 495.0, ms(t, 100)));
        assert!(m.animating());
        assert!(m.update_swipe(touch, 490.0, ms(t, 150)));
        assert!(!m.animating());
        assert_eq!(m.content_x(), 400.0);
        m.cancel_swipe(ms(t, 150));
        assert_eq!(m.page(), Some(1));
        assert_eq!(m.content_x(), 800.0);
        assert!(!m.pressed());
        assert_eq!(m.end_swipe(touch, 490.0, ms(t, 160)), SwipeEnd::Ignored);
    }

    #[test]
    fn wheel_accumulation_direction_priority_and_exact_idle_reset() {
        let t = Instant::now();
        let mut m = PageMotion::new(800.0, 5);
        m.jump_to_page(2, t);
        assert!(!m.wheel(0.0, 100.0, t));
        assert!(!m.wheel(0.0, -30.0, ms(t, 10))); // reversal clears
        assert!(m.wheel(200.0, -90.0, ms(t, 20))); // vertical wins, -120 -> previous
        assert_eq!(m.page(), Some(1));
        assert!(!m.wheel(0.0, 600.0, ms(t, 319))); // before 300 ms turn finishes
        assert!(m.wheel(0.0, 600.0, ms(t, 320)));
        assert_eq!(m.page(), Some(2)); // one turn, no carry-over
        m.finish(ms(t, 321));
        assert!(!m.wheel(100.0, 0.0, ms(t, 400)));
        assert!(!m.wheel(20.0, 0.0, ms(t, 650))); // exactly 250ms reset
        assert!(m.wheel(100.0, 0.0, ms(t, 651)));
        assert_eq!(m.page(), Some(3));
    }

    #[test]
    fn reorder_has_270ms_hold_and_active_swipe_rejects_wheel() {
        let t = Instant::now();
        let mut m = PageMotion::new(800.0, 3);
        m.mark_reorder(t);
        assert!(m.settling(ms(t, 269)));
        assert!(!m.wheel(0.0, 120.0, ms(t, 269)));
        assert!(!m.settling(ms(t, 270)));
        assert!(m.wheel(0.0, 120.0, ms(t, 270)));
        assert!(m.settling(ms(t, 569)));
        assert!(!m.settling(ms(t, 570)));
        m.finish(ms(t, 570));
        m.begin_swipe(pointer(), 500.0, ms(t, 571));
        m.update_swipe(pointer(), 490.0, ms(t, 572));
        assert!(!m.wheel(0.0, -300.0, ms(t, 1000)));
        assert!(m.swiping());
        assert_eq!(m.page(), Some(1));
    }

    #[test]
    fn unavailable_or_invalid_geometry_and_coordinates_do_not_create_phantom_gestures() {
        let t = Instant::now();
        let mut m = PageMotion::new(0.0000001, usize::MAX);
        assert!(m.visible_pages(t).is_empty());
        m.set_layout(f64::NAN, 3, t);
        assert!(m.visible_pages(t).is_empty());
        m.set_layout(800.0, 3, t);
        assert!(!m.begin_swipe(pointer(), f64::INFINITY, t));
        assert!(m.begin_swipe(pointer(), 500.0, t));
        assert!(!m.update_swipe(pointer(), f64::NAN, t));
        assert!(m.update_swipe(pointer(), 480.0, t));
        assert_eq!(m.end_swipe(pointer(), f64::INFINITY, t), SwipeEnd::Ignored);
        assert!(!m.pressed());
        assert_eq!(m.page(), Some(0));
        assert_eq!(m.content_x(), 0.0);
    }

    #[test]
    fn resize_clamp_empty_and_hidden_finish_do_not_replay_stale_motion() {
        let t = Instant::now();
        let mut m = PageMotion::new(800.0, 4);
        m.go_to_page(3, t);
        assert!(m.animating());
        m.set_layout(800.0, 5, ms(t, 50)); // valid target, same stride
        assert!(m.animating());
        m.set_layout(800.0, 2, ms(t, 100)); // lost target
        assert_eq!(m.page(), Some(1));
        assert_eq!(m.content_x(), 800.0);
        assert!(!m.animating());
        assert!(m.go_to_page(0, ms(t, 101)));
        m.finish(ms(t, 102));
        assert_eq!(m.content_x(), 0.0);
        assert!(!m.animating());
        m.jump_to_page(1, ms(t, 103));
        m.set_layout(600.0, 2, ms(t, 104));
        assert_eq!(m.content_x(), 600.0);
        m.set_layout(600.0, 0, ms(t, 105));
        assert_eq!(m.page(), None);
        assert!(m.visible_pages(ms(t, 105)).is_empty());
        assert!(!m.go_to_page(0, ms(t, 105)));
        assert!(m.begin_swipe(pointer(), 20.0, ms(t, 106)));
        assert_eq!(m.end_swipe(pointer(), 20.0, ms(t, 107)), SwipeEnd::Click);
        m.set_layout(600.0, 1, ms(t, 108));
        assert_eq!(m.page(), Some(0));
        assert_eq!(m.content_x(), 0.0);
    }
    #[test]
    fn repeated_timestamp_samples_bounded_and_stale_updates_do_not_move() {
        let t = Instant::now();
        let mut m = PageMotion::new(800., 3);
        assert!(m.begin_swipe(pointer(), 500., t));
        assert!(m.update_swipe(pointer(), 490., t));
        for i in 0..100_000 {
            m.update_swipe(pointer(), 490. - (i % 100) as f64, t);
        }
        assert!(m.swipe.as_ref().unwrap().samples.len() <= MAX_FLICK_SAMPLES);
        assert!(m.update_swipe(pointer(), 400., ms(t, 10)));
        let content = m.content_x;
        assert!(!m.update_swipe(pointer(), 100., t));
        assert_eq!(m.content_x, content);
        assert_eq!(m.end_swipe(pointer(), 100., t), SwipeEnd::Ignored);
        assert!(m.swipe.is_some());
        m.cancel_swipe(ms(t, 10));
        assert!(m.swipe.is_none());
    }
}

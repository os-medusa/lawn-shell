// Copyright 2026 Reion Wong <reionwong@gmail.com> (original Cutefish source)
// Copyright 2026 Medusa OS contributors (Lawn launcher adaptations)
// SPDX-License-Identifier: BSD-3-Clause
//! Original 3x3 folder preview geometry and merge animation numeric curves.
use super::folder::BoxF;
use super::indicator::round;
use std::time::{Duration, Instant};
pub const PREVIEW_COLUMNS: usize = 3;
pub const PREVIEW_LIMIT: usize = PREVIEW_COLUMNS * PREVIEW_COLUMNS;
pub fn preview_slot(size: f64, i: usize) -> Option<BoxF> {
    if i >= PREVIEW_LIMIT || !size.is_finite() || size <= 0. {
        return None;
    }
    let pad = round(size * 0.12);
    let gap = round(size * 0.04).max(1.);
    let icon = ((size - 2. * pad - 2. * gap) / 3.).floor();
    (icon > 0.).then(|| {
        BoxF::new(
            pad + (i % 3) as f64 * (icon + gap),
            pad + (i / 3) as f64 * (icon + gap),
            icon,
            icon,
        )
    })
}
pub const CREATED_DURATION: Duration = Duration::from_millis(360);
pub const ADDED_DURATION: Duration = Duration::from_millis(300);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeAnimation {
    Created,
    Added(usize),
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewFrame {
    pub scale: f64,
    pub added: Option<(usize, f64)>,
    pub finished: bool,
}
#[derive(Clone, Debug)]
pub struct FolderPulse {
    kind: MergeAnimation,
    started: Instant,
    elapsed: Duration,
}
impl FolderPulse {
    pub fn new(kind: MergeAnimation, started: Instant) -> Self {
        Self {
            kind,
            started,
            elapsed: Duration::ZERO,
        }
    }
    pub fn sample(&mut self, now: Instant) -> PreviewFrame {
        self.elapsed = self
            .elapsed
            .max(now.saturating_duration_since(self.started));
        let duration = match self.kind {
            MergeAnimation::Created => CREATED_DURATION,
            MergeAnimation::Added(_) => ADDED_DURATION,
        };
        let t = (self.elapsed.as_secs_f64() / duration.as_secs_f64()).min(1.);
        let finished = t >= 1.;
        let (scale, added) = match self.kind {
            MergeAnimation::Created => {
                let u = t - 1.;
                (
                    0.6 + 0.4 * (u * u * ((1.70158 + 1.) * u + 1.70158) + 1.),
                    None,
                )
            }
            MergeAnimation::Added(i) => (
                if finished {
                    1.
                } else {
                    1. + 0.12 * (std::f64::consts::PI * t).sin()
                },
                Some((i, t)),
            ),
        };
        PreviewFrame {
            scale: if finished { 1. } else { scale },
            added,
            finished,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_nine_preview_positions() {
        let first = preview_slot(46., 0).unwrap();
        let last = preview_slot(46., 8).unwrap();
        assert_eq!(first, BoxF::new(6., 6., 10., 10.));
        assert_eq!(last, BoxF::new(30., 30., 10., 10.));
        assert!(preview_slot(46., 9).is_none());
    }
    #[test]
    fn source_outback_created_and_sine_added() {
        let now = Instant::now();
        let mut created = FolderPulse::new(MergeAnimation::Created, now);
        assert!((created.sample(now).scale - 0.6).abs() < 1e-9);
        assert!(created.sample(now + CREATED_DURATION / 2).scale > 1.);
        assert!(created.sample(now + CREATED_DURATION).finished);
        let mut added = FolderPulse::new(MergeAnimation::Added(8), now);
        assert_eq!(added.sample(now).added, Some((8, 0.)));
        let middle = added.sample(now + ADDED_DURATION / 2);
        assert_eq!(middle.added, Some((8, 0.5)));
        assert!((middle.scale - 1.12).abs() < 1e-9);
        assert_eq!(added.sample(now + ADDED_DURATION).scale, 1.);
    }
}
// The original LaunchpadSpring solves a critically damped oscillator in
// closed form; target changes preserve velocity. We use displacement from
// the current layout slot, letting page transforms remain independent.
const SPRING_FREQUENCY: f64 = std::f64::consts::TAU / 0.25;
#[derive(Clone, Copy, Debug, Default)]
struct Axis {
    offset: f64,
    velocity: f64,
}
impl Axis {
    fn retarget(&mut self, offset: f64) {
        self.offset = offset;
    }
    fn tick(&mut self, dt: f64) {
        let coeff = self.velocity + SPRING_FREQUENCY * self.offset;
        let decay = (-SPRING_FREQUENCY * dt).exp();
        self.offset = (self.offset + coeff * dt) * decay;
        self.velocity = (self.velocity - SPRING_FREQUENCY * coeff * dt) * decay;
        if self.offset.abs() < 0.1 && self.velocity.abs() < 5. {
            *self = Self::default();
        }
    }
    fn running(&self) -> bool {
        self.offset != 0. || self.velocity != 0.
    }
}
#[derive(Clone, Debug)]
pub struct SlotSpring {
    x: Axis,
    y: Axis,
    last: Instant,
}
impl SlotSpring {
    pub fn new(dx: f64, dy: f64, now: Instant) -> Self {
        Self {
            x: Axis {
                offset: dx,
                velocity: 0.,
            },
            y: Axis {
                offset: dy,
                velocity: 0.,
            },
            last: now,
        }
    }
    pub fn retarget(&mut self, dx: f64, dy: f64, now: Instant) {
        self.x.retarget(dx);
        self.y.retarget(dy);
        self.last = self.last.max(now);
    }
    pub fn sample(&mut self, now: Instant) -> (f64, f64) {
        let dt = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = self.last.max(now);
        self.x.tick(dt);
        self.y.tick(dt);
        (self.x.offset, self.y.offset)
    }
    pub fn running(&self) -> bool {
        self.x.running() || self.y.running()
    }
}
#[cfg(test)]
mod spring_tests {
    use super::*;
    #[test]
    fn exact_critically_damped_decay_and_retarget_preserve_velocity() {
        let t = Instant::now();
        let mut s = SlotSpring::new(100., -40., t);
        assert_eq!(s.sample(t), (100., -40.));
        let dt = 0.016;
        let now = t + Duration::from_millis(16);
        let expected = 100. * (1. + SPRING_FREQUENCY * dt) * (-SPRING_FREQUENCY * dt).exp();
        let (x, y) = s.sample(now);
        assert!((x - expected).abs() < 1e-10);
        assert!((y + 0.4 * expected).abs() < 1e-10);
        let velocity = s.x.velocity;
        s.retarget(80., 20., now);
        assert_eq!(s.x.velocity, velocity);
        s.sample(now + Duration::from_secs(1));
        assert!(!s.running());
        assert_eq!(s.sample(now + Duration::from_secs(2)), (0., 0.));
    }
}
/// Original inkOn's 3:1 white-contrast condition evaluated in linear sRGB.
pub fn white_ink(r: u8, g: u8, b: u8) -> bool {
    fn linear(x: u8) -> f64 {
        let v = x as f64 / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }
    let l = 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
    1.05 / (l + 0.05) >= 3.
}
#[allow(
    clippy::too_many_arguments,
    reason = "Source marker uses eight independent measured geometry dimensions"
)]
pub fn mark_rect(
    selection_width: f64,
    label_width: f64,
    label_y: f64,
    first_width: f64,
    first_top: f64,
    first_height: f64,
    icon_size: f64,
    spacing: f64,
) -> BoxF {
    let size = round(icon_size * 0.06).max(5.);
    BoxF::new(
        (selection_width - label_width) / 2. + (label_width - first_width) / 2.
            - size
            - round(spacing / 3.).max(2.)
            - 2.,
        label_y + first_top + first_height / 2. - size / 2.,
        size,
        size,
    )
}
#[cfg(test)]
mod decoration_tests {
    use super::*;
    #[test]
    fn source_contrast_and_first_line_mark() {
        assert!(white_ink(0, 0, 0));
        assert!(!white_ink(255, 255, 255));
        let r = mark_rect(66., 60., 55., 30., 2., 16., 46., 6.);
        assert_eq!(r, BoxF::new(9., 62.5, 5., 5.));
    }
}

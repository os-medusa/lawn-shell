// SPDX-License-Identifier: GPL-3.0-only
// Source geometry: pinned lawn-compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321
// src/shell/osd/osd.rs::item,size,geometry and Cutefish Osd::hungGeometry.
// Historical copyright 2026 Reion Wong <reionwong@gmail.com>.
// Original BSD terms retained in LICENSES/Cutefish-BSD-3-Clause.txt.
//! Pure logical geometry planning. Host must supply already verified
//! output work area, bar origin/relative anchors, exact current model pin
//! and session/output admission. No platform discovery, native role,
//! surface placement, bar mutation, window creation or guessed output.
//! TODO #18/#16: bind actual configured OSD role and native geometry receipt;
//! this plan alone does not authorize presenting a surface or highlighting
//! a bar item. Unsupported/invalid geometry is inert rather than source's
//! no-output (0,0) fallback or an off-screen clamp.
use super::model::{
    HEIGHT, Kind, MODULE_WIDTH, OsdPin, Placement, SEPARATE_MODULE_HEIGHT, Snapshot, TOP_MARGIN,
    WIDTH,
};
use crate::notification::presentation::Admission;

const MAX_DIM: u32 = 65_536;
const MAX_COORD: i64 = 1_000_000;
const ANCHOR_MARGIN: i64 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}
impl Rect {
    pub fn new(x: i32, y: i32, width: u32, height: u32) -> Option<Self> {
        let r = Self {
            x,
            y,
            width,
            height,
        };
        (width > 0
            && height > 0
            && width <= MAX_DIM
            && height <= MAX_DIM
            && [r.x.into(), r.y.into(), r.right(), r.bottom()]
                .into_iter()
                .all(|v: i64| (-MAX_COORD..=MAX_COORD).contains(&v)))
        .then_some(r)
    }
    pub fn x(self) -> i32 {
        self.x
    }
    pub fn y(self) -> i32 {
        self.y
    }
    pub fn width(self) -> u32 {
        self.width
    }
    pub fn height(self) -> u32 {
        self.height
    }
    fn right(self) -> i64 {
        i64::from(self.x) + i64::from(self.width)
    }
    fn bottom(self) -> i64 {
        i64::from(self.y) + i64::from(self.height)
    }
    fn contains(self, r: Self) -> bool {
        r.x >= self.x && r.y >= self.y && r.right() <= self.right() && r.bottom() <= self.bottom()
    }
}
fn valid_admission(a: Admission) -> bool {
    a.session_epoch != 0 && a.output_epoch != 0
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutputGeometry {
    admission: Admission,
    screen: Rect,
    work: Rect,
    covered: bool,
    scale: f64,
}
impl OutputGeometry {
    /// Geometry and scale from the same actual trusted output revision.
    /// Scale is carried for content metrics, never applied to logical position.
    pub fn new(
        admission: Admission,
        screen: Rect,
        work: Rect,
        covered: bool,
        scale: f64,
    ) -> Option<Self> {
        (valid_admission(admission)
            && screen.contains(work)
            && scale.is_finite()
            && scale > 0.
            && scale <= 16.)
            .then_some(Self {
                admission,
                screen,
                work,
                covered,
                scale,
            })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorItem {
    Sound,
    ControlCenter,
    KeyboardLayout,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Anchors {
    pub sound: Option<Rect>,
    pub control_center: Option<Rect>,
    pub keyboard_layout: Option<Rect>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BarGeometry {
    admission: Admission,
    rect: Rect,
    anchors: Anchors,
}
impl BarGeometry {
    /// Bar rect in logical screen coordinates, anchors relative to its
    /// actual top-left. Reject a relative anchor lacking a valid origin or
    /// escaping the bar; no guessing that bar origin happens to be zero.
    pub fn new(admission: Admission, rect: Rect, anchors: Anchors) -> Option<Self> {
        let bounds = Rect::new(0, 0, rect.width, rect.height)?;
        (valid_admission(admission)
            && [
                anchors.sound,
                anchors.control_center,
                anchors.keyboard_layout,
            ]
            .into_iter()
            .flatten()
            .all(|a| bounds.contains(a)))
        .then_some(Self {
            admission,
            rect,
            anchors,
        })
    }
    pub fn rect(self) -> Rect {
        self.rect
    }
    fn anchor(self, kind: Kind) -> Option<(AnchorItem, Rect)> {
        if kind == Kind::KeyboardLayout {
            return self
                .anchors
                .keyboard_layout
                .map(|r| (AnchorItem::KeyboardLayout, r));
        }
        if kind == Kind::Volume
            && let Some(r) = self.anchors.sound
        {
            return Some((AnchorItem::Sound, r));
        }
        self.anchors
            .control_center
            .map(|r| (AnchorItem::ControlCenter, r))
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Position {
    pin: OsdPin,
    rect: Rect,
    anchor: Option<AnchorItem>,
    scale: f64,
}
impl Position {
    pub fn pin(self) -> OsdPin {
        self.pin
    }
    pub fn rect(self) -> Rect {
        self.rect
    }
    /// A geometry/lighting hint only; actual host must confirm this anchor is
    /// still current before any bar highlight, native presentation or input.
    pub fn anchor(self) -> Option<AnchorItem> {
        self.anchor
    }
    pub fn scale(self) -> f64 {
        self.scale
    }
}
fn center(area: Rect, width: u32) -> i64 {
    (f64::from(area.x) + (f64::from(area.width) - f64::from(width)) / 2.).round() as i64
}
fn make_rect(x: i64, y: i64, w: u32, h: u32) -> Option<Rect> {
    Rect::new(i32::try_from(x).ok()?, i32::try_from(y).ok()?, w, h)
}
/// Adapt actual source positioning using only the verified current model pin
/// and host geometry. Source centered fallback is valid if the output is
/// verified and no bar anchor is available; missing output is never guessed.
pub fn position(
    current: Option<OsdPin>,
    snapshot: &Snapshot,
    output: Option<&OutputGeometry>,
    bar: Option<&BarGeometry>,
) -> Option<Position> {
    let output = *output?;
    let pin = snapshot.pin;
    if current != Some(pin) || pin.generation == 0 || output.admission != pin.admission {
        return None;
    }
    let (w, h) = match snapshot.placement {
        Placement::Floating => (WIDTH, HEIGHT),
        Placement::BarItem { separate: true, .. } => (MODULE_WIDTH, SEPARATE_MODULE_HEIGHT),
        Placement::BarItem {
            separate: false,
            module_height,
        } => (MODULE_WIDTH, module_height),
    };
    if snapshot.size != (w, h) || h == 0 || h > 512 {
        return None;
    }
    let m = i64::from(TOP_MARGIN);
    let mut anchor = None;
    let (x, y, fit) = if snapshot.placement == Placement::Floating {
        (
            center(output.work, w),
            i64::from(output.work.y) + m,
            output.work,
        )
    } else {
        let bar = match bar {
            Some(b) if b.admission != pin.admission || !output.screen.contains(b.rect) => {
                return None;
            }
            Some(b) => Some(*b),
            None => None,
        };
        if output.covered {
            let height = bar
                .map(|b| i64::from(b.rect.height))
                .unwrap_or(i64::from(output.work.y) - i64::from(output.screen.y));
            (
                center(output.screen, w),
                i64::from(output.screen.y) + height + m,
                output.screen,
            )
        } else if let Some((item, relative)) = bar.and_then(|b| b.anchor(snapshot.kind)) {
            let b = bar?;
            let centre =
                f64::from(b.rect.x) + f64::from(relative.x) + f64::from(relative.width) / 2.;
            let proposed = (centre - f64::from(w) / 2.).round() as i64;
            let min = i64::from(output.work.x) + ANCHOR_MARGIN;
            let max = output.work.right() - i64::from(w) - ANCHOR_MARGIN;
            if max < min {
                return None;
            }
            anchor = Some(item);
            (
                proposed.clamp(min, max),
                i64::from(b.rect.y) + relative.bottom() + m,
                output.screen,
            )
        } else {
            (
                center(output.work, w),
                i64::from(output.work.y) + m,
                output.work,
            )
        }
    };
    let rect = make_rect(x, y, w, h)?;
    if !fit.contains(rect) {
        return None;
    }
    Some(Position {
        pin,
        rect,
        anchor,
        scale: output.scale,
    })
}
#[cfg(test)]
#[path = "position_tests.rs"]
mod tests;

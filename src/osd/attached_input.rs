// SPDX-License-Identifier: GPL-3.0-only
// Source-derived geometry and drag semantics from pinned lawn-compositor
// 3b2dad0c87e13a240acd3f4da1e8bd651538a321 src/shell/{osd,controlcenter}.
// Historical copyright 2026 Reion Wong <reionwong@gmail.com>; original BSD
// terms retained in LICENSES/Cutefish-BSD-3-Clause.txt.
//! Local attached OSD input projection. No focus, native authority, platform
//! input synthesis or level mutation. The host must validate current native
//! configured OSD role and exact pin at dispatch, then use OsdModel and the
//! trusted level owner. Invalidate and release local pointer capture on hide,
//! lock, output/geometry or surface loss; never transfer a drag to a new pin.
use super::model::{OsdPin, TRACK_HEIGHT};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AttachedOp {
    Hover(bool),
    Pressed(bool),
    Move(f64),
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AttachedIntent {
    pub pin: OsdPin,
    pub op: AttachedOp,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackGeometry {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub line: bool,
}
impl TrackGeometry {
    fn valid(self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.width
                > if self.line {
                    0.
                } else {
                    f64::from(TRACK_HEIGHT)
                }
    }
    /// Source LevelSlider::drag_to. Clamping outside is allowed only after
    /// starting an exact current local drag inside the actual track hitbox.
    pub fn fraction(self, local_x: f64) -> Option<f64> {
        if !self.valid() || !local_x.is_finite() {
            return None;
        }
        let f = if self.line {
            local_x / self.width
        } else {
            (local_x - f64::from(TRACK_HEIGHT) / 2.) / (self.width - f64::from(TRACK_HEIGHT))
        };
        Some(f.clamp(0., 1.))
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Binding {
    pin: OsdPin,
    hover_enabled: bool,
    slider: bool,
    geometry: TrackGeometry,
}
#[derive(Default)]
pub struct AttachedInput {
    binding: Option<Binding>,
    hovered: bool,
    pressed: bool,
    last_fraction: Option<f64>,
}
impl AttachedInput {
    pub fn invalidate(&mut self) {
        *self = Self::default();
    }
    /// Failed local rendering/binding may retire the attempted or no-longer
    /// current binding, never a different binding still proven current by
    /// the trusted caller. Absence of current authority remains fail closed.
    pub(super) fn reject_binding(&mut self, current: Option<OsdPin>, attempted: OsdPin) {
        if self
            .binding
            .is_some_and(|binding| current == Some(binding.pin) && binding.pin != attempted)
        {
            return;
        }
        self.invalidate();
    }
    /// Rebind the current rendered exact pin. Host must revoke prior local
    /// input before changing geometry; binding never echoes a captured pin
    /// as new authority and never transfers held state to a different frame.
    pub fn bind(
        &mut self,
        current: Option<OsdPin>,
        pin: OsdPin,
        hover_enabled: bool,
        slider: bool,
        geometry: TrackGeometry,
        fraction: f64,
    ) -> bool {
        if current != Some(pin)
            || !geometry.valid()
            || !fraction.is_finite()
            || !(0.0..=1.0).contains(&fraction)
            || (slider && !hover_enabled)
        {
            self.reject_binding(current, pin);
            return false;
        }
        let binding = Binding {
            pin,
            hover_enabled,
            slider,
            geometry,
        };
        if self.binding != Some(binding) {
            self.invalidate();
            self.binding = Some(binding);
        }
        if !self.pressed {
            self.last_fraction = Some(fraction);
        }
        true
    }
    fn current(&self, current: Option<OsdPin>, pin: OsdPin) -> Option<Binding> {
        self.binding
            .filter(|b| current == Some(pin) && b.pin == pin)
    }
    /// Local capture cleanup only; no stale intent may escape. A new binding
    /// is never invalidated by a delayed event from an older pin.
    pub fn abandon_stale_drag(&mut self, current: Option<OsdPin>, pin: OsdPin) -> bool {
        if current == Some(pin) || !self.pressed || !self.binding.is_some_and(|b| b.pin == pin) {
            return false;
        }
        self.invalidate();
        true
    }
    pub fn knob_visible(&self, pin: OsdPin) -> bool {
        self.binding.is_some_and(|b| b.pin == pin) && (self.hovered || self.pressed)
    }
    pub fn hover(
        &mut self,
        current: Option<OsdPin>,
        pin: OsdPin,
        value: bool,
    ) -> Option<AttachedIntent> {
        if !self.current(current, pin)?.hover_enabled || self.hovered == value {
            return None;
        }
        self.hovered = value;
        Some(AttachedIntent {
            pin,
            op: AttachedOp::Hover(value),
        })
    }
    pub fn press(
        &mut self,
        current: Option<OsdPin>,
        pin: OsdPin,
        local_x: f64,
    ) -> Vec<AttachedIntent> {
        let Some(b) = self.current(current, pin).filter(|b| b.slider) else {
            return vec![];
        };
        if self.pressed || !local_x.is_finite() || !(0.0..=b.geometry.width).contains(&local_x) {
            return vec![];
        }
        self.pressed = true;
        let mut intents = vec![AttachedIntent {
            pin,
            op: AttachedOp::Pressed(true),
        }];
        intents.extend(self.moved(current, pin, local_x));
        intents
    }
    pub fn moved(
        &mut self,
        current: Option<OsdPin>,
        pin: OsdPin,
        local_x: f64,
    ) -> Option<AttachedIntent> {
        let b = self
            .current(current, pin)
            .filter(|b| b.slider && self.pressed)?;
        let fraction = b.geometry.fraction(local_x)?;
        if self.last_fraction == Some(fraction) {
            return None;
        }
        self.last_fraction = Some(fraction);
        Some(AttachedIntent {
            pin,
            op: AttachedOp::Move(fraction),
        })
    }
    pub fn release(&mut self, current: Option<OsdPin>, pin: OsdPin) -> Option<AttachedIntent> {
        self.current(current, pin)
            .filter(|b| b.slider && self.pressed)?;
        self.pressed = false;
        Some(AttachedIntent {
            pin,
            op: AttachedOp::Pressed(false),
        })
    }
}
#[cfg(test)]
#[path = "attached_input_tests.rs"]
mod tests;

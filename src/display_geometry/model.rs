// SPDX-License-Identifier: GPL-3.0-only
//! Source-informed data shape: lawn-compositor d16594355
//! src/ipc/display_dbus_types.rs::{LogicalDisplay, UsableOutput, UsableGeometry}
//! display/display_manager.rs applied-layout validity, wm/work_area.rs and
//! wm/layer_shell.rs resting area preservation, and docs/usable-output-geometry.md.
//! Exact logical row order and scale
//! numerator are preserved. This module does not identify a Wayland
//! resource, a Toolkit monitor, a session, an owner or a native frame.
use std::collections::BTreeSet;

/// Conservative local resource bounds, not compositor protocol maxima.
/// They are applied before constructing any consumer projection.
pub const MAX_OUTPUTS: usize = 64;
pub const MAX_DESTINATIONS: usize = 64;
pub const MAX_TEXT_BYTES: usize = 512;
const MAX_DIMENSION: i32 = 65_536;
const MAX_COORD: i32 = 1_000_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    fn far_corner(self) -> Option<(i32, i32)> {
        Some((
            self.x.checked_add(self.width)?,
            self.y.checked_add(self.height)?,
        ))
    }

    fn valid(self) -> bool {
        if !(1..=MAX_DIMENSION).contains(&self.width)
            || !(1..=MAX_DIMENSION).contains(&self.height)
        {
            return false;
        }
        let Some((right, bottom)) = self.far_corner() else {
            return false;
        };
        [self.x, self.y, right, bottom]
            .into_iter()
            .all(|n| (-MAX_COORD..=MAX_COORD).contains(&n))
    }

    fn contains(self, other: Self) -> bool {
        let (Some((right, bottom)), Some((other_right, other_bottom))) =
            (self.far_corner(), other.far_corner())
        else {
            return false;
        };
        self.x <= other.x && self.y <= other.y && other_right <= right && other_bottom <= bottom
    }

    /// Match the producer's Toolkit Rect::intersects convention: contact
    /// at an edge is not positive-area overlap.
    fn overlaps(self, other: Self) -> bool {
        let (Some((right, bottom)), Some((other_right, other_bottom))) =
            (self.far_corner(), other.far_corner())
        else {
            return true;
        };
        self.x < other_right && other.x < right && self.y < other_bottom && other.y < bottom
    }
}

/// The compositor output incarnation is an opaque owner-scoped number,
/// not a local Wayland object ID or a Toolkit display index.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputRow {
    pub incarnation: u64,
    pub logical_id: String,
    pub wayland_name: String,
    /// Ordered physical destinations; mirrored destinations remain one
    /// logical row. Do not reorder, deduplicate or choose a destination.
    pub destinations: Vec<String>,
    pub bounds: Rect,
    /// Settled positive resting work area, never a transient popup/overview
    /// area. The source legacy fallback and layer reserve preserve at least
    /// one pixel of each positive logical dimension.
    pub work: Rect,
    /// Exact numerator of the compositor's scale in 120ths.
    pub scale120: u32,
    /// Source DisplayRotation::raw order: 0, 1, 2, 3.
    pub rotation: u32,
    pub primary: bool,
}

/// Raw advisory observation from the existing DisplayConfig service.
/// Availability is separate from its rows: an available empty set is not a
/// withdrawn snapshot. Instance/seat strings are correlation data only,
/// never proof that a D-Bus and Wayland connection belong to one session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GeometryRead {
    pub instance: String,
    pub seat: String,
    pub revision: u64,
    pub topology: u64,
    pub applied: u64,
    pub available: bool,
    /// Already ordered by the explicit Wayland output name, as published.
    pub outputs: Vec<OutputRow>,
}

fn valid_text(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_TEXT_BYTES && !s.chars().any(char::is_control)
}

impl GeometryRead {
    /// Local structural validation only, not a receipt or current-owner
    /// proof. Every source identity and both correlations remain exact.
    /// No topology redesign, output guessing, path lookup or normalization.
    pub fn validate(&self) -> bool {
        if self.revision == 0 {
            return false;
        }
        if !self.available {
            return self.instance.is_empty()
                && self.seat.is_empty()
                && self.topology == 0
                && self.applied == 0
                && self.outputs.is_empty();
        }
        if !valid_text(&self.instance)
            || !valid_text(&self.seat)
            || self.topology == 0
            || self.outputs.len() > MAX_OUTPUTS
        {
            return false;
        }
        let mut previous_name = None;
        let mut logical_ids = BTreeSet::new();
        let mut incarnations = BTreeSet::new();
        let mut destinations = BTreeSet::new();
        let mut primary = false;
        for (index, row) in self.outputs.iter().enumerate() {
            let name = row.wayland_name.as_str();
            if !valid_text(name)
                || previous_name.is_some_and(|previous| previous >= name)
                || !valid_text(&row.logical_id)
                || !logical_ids.insert(row.logical_id.as_str())
                || row.incarnation == 0
                || !incarnations.insert(row.incarnation)
                || row.destinations.is_empty()
                || row.destinations.len() > MAX_DESTINATIONS
                || !row.bounds.valid()
                || !row.work.valid()
                || !row.bounds.contains(row.work)
                || self.outputs[..index]
                    .iter()
                    .any(|other| other.bounds.overlaps(row.bounds))
                || !(120..=480).contains(&row.scale120)
                || row.rotation > 3
                || (primary && row.primary)
            {
                return false;
            }
            for destination in &row.destinations {
                if !valid_text(destination) || !destinations.insert(destination.as_str()) {
                    return false;
                }
            }
            previous_name = Some(name);
            primary |= row.primary;
        }
        self.outputs.is_empty() || primary
    }
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;

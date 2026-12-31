// SPDX-License-Identifier: GPL-3.0-only

//! Local one-shot review for clearing a collapsed notification group.
//! This is a model-only preparation/confirmation seam for the future trusted
//! center host. It never authorizes a native receipt, opens a confirmation UI,
//! changes the existing visible-row Remove admission, or deletes anything by
//! itself. The current collapsed-card close control remains lead-only.
use super::{
    admission::Controller,
    model::{HISTORY_LIMIT, Notification},
    presentation::{CentreEntry, FramePin, centre_entries},
};
use std::collections::BTreeSet;

/// The initiating visible collapsed lead, with its actual configured frame
/// and history generation. Hidden indices are never supplied by the trigger.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CollapsedGroupTrigger {
    pub frame: FramePin,
    pub generation: u64,
    pub lead: usize,
}

/// A private canonical group target captured by a valid initiating frame.
/// Deliberately not Clone or Copy. Confirm consumes the review on both
/// success and failure; there is no rebind, retry or receipt fabrication.
pub struct GroupClearReview {
    trigger: CollapsedGroupTrigger,
    key: String,
    rows: Vec<usize>,
}

fn canonical(
    controller: &Controller,
    trigger: CollapsedGroupTrigger,
    current_generation: u64,
    history: &[Notification],
    expanded: &BTreeSet<String>,
    current_center_admitted: bool,
) -> Option<(String, Vec<usize>)> {
    // The boolean is an extra trusted-current-model gate (can_present AND
    // center_open); it is not frame authority. A stale configured receipt
    // alone cannot permit action after the center is closed or faulted.
    if !current_center_admitted
        || current_generation == u64::MAX
        || trigger.generation != current_generation
        || history.len() > HISTORY_LIMIT
        || !controller.centre_current(trigger.frame, current_generation)
        || !controller.centre_row_visible(trigger.frame, current_generation, trigger.lead)
    {
        return None;
    }
    let (key, hidden) =
        centre_entries(history, expanded)
            .into_iter()
            .find_map(|entry| match entry {
                CentreEntry::Row {
                    index,
                    key,
                    hidden,
                    expanded: false,
                } if index == trigger.lead && hidden > 0 => Some((key, hidden)),
                _ => None,
            })?;
    let rows: Vec<_> = history
        .iter()
        .enumerate()
        .filter_map(|(index, note)| (note.group_key() == key).then_some(index))
        .collect();
    // Only the actual collapsed lead may start group review. Recheck the
    // exact canonical membership and that no supposedly hidden member is
    // visible in the current configured Centre receipt.
    if rows.first() != Some(&trigger.lead)
        || rows.len() != hidden + 1
        || rows.len() > HISTORY_LIMIT
        || rows
            .iter()
            .skip(1)
            .any(|&index| controller.centre_row_visible(trigger.frame, current_generation, index))
    {
        return None;
    }
    Some((key, rows))
}

impl GroupClearReview {
    /// Arm from a currently admitted visible collapsed lead. The trusted
    /// foreground supplies the actual current history generation/snapshot,
    /// local expanded projection, and current coordinator center gate; never
    /// echo captured callback data as current state. No deletion occurs.
    pub fn arm(
        controller: &Controller,
        trigger: CollapsedGroupTrigger,
        current_generation: u64,
        history: &[Notification],
        expanded: &BTreeSet<String>,
        current_center_admitted: bool,
    ) -> Option<Self> {
        let (key, rows) = canonical(
            controller,
            trigger,
            current_generation,
            history,
            expanded,
            current_center_admitted,
        )?;
        Some(Self { trigger, key, rows })
    }

    /// Count only, for the future local confirmation affordance.
    pub fn count(&self) -> usize {
        self.rows.len()
    }

    /// Consume the review only for the exact same initiating trigger, current
    /// configured frame and generation, still-collapsed group and membership.
    /// On success the trusted host may pass the returned pinned generation and
    /// canonical indices once to the existing generation-checked model
    /// removal. This does NOT replace the visible-row Remove admission.
    pub fn confirm(
        self,
        controller: &Controller,
        trigger: CollapsedGroupTrigger,
        current_generation: u64,
        history: &[Notification],
        expanded: &BTreeSet<String>,
        current_center_admitted: bool,
    ) -> Option<(u64, Vec<usize>)> {
        if self.trigger != trigger {
            return None;
        }
        let (key, rows) = canonical(
            controller,
            trigger,
            current_generation,
            history,
            expanded,
            current_center_admitted,
        )?;
        if key != self.key || rows != self.rows {
            return None;
        }
        Some((self.trigger.generation, self.rows))
    }
}

#[cfg(test)]
#[path = "group_clear_tests.rs"]
mod tests;

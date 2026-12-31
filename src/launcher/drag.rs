// Copyright 2026 Reion Wong <reionwong@gmail.com> (original Cutefish source)
// Copyright 2026 Medusa OS contributors (Lawn launcher adaptations)
// SPDX-License-Identifier: BSD-3-Clause
//! Source hover reorder (450 ms), merge-on-drop, edge paging (600 ms).
//! The host owns actual input and supplies last-painted target identity.
use std::time::{Duration, Instant};
pub const HOVER_DELAY: Duration = Duration::from_millis(450);
pub const EDGE_DELAY: Duration = Duration::from_millis(600);
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DropTarget {
    #[default]
    Outside,
    Empty,
    Reorder(String),
    Merge(String),
    Edge(i8),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimedAction {
    Reorder(String),
    Page(i8),
}
#[derive(Debug, Default)]
pub struct DragTiming {
    target: DropTarget,
    deadline: Option<Instant>,
}
impl DragTiming {
    pub fn target(&self) -> &DropTarget {
        &self.target
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }
    pub fn update(&mut self, target: DropTarget, now: Instant) -> bool {
        if self.target == target {
            return false;
        }
        self.deadline = match &target {
            DropTarget::Reorder(_) => now.checked_add(HOVER_DELAY),
            DropTarget::Edge(_) => now.checked_add(EDGE_DELAY),
            _ => None,
        };
        self.target = target;
        true
    }
    pub fn tick(&mut self, now: Instant, settling: bool) -> Option<TimedAction> {
        if self.deadline.is_none_or(|t| now < t) {
            return None;
        }
        match &self.target {
            DropTarget::Reorder(id) => {
                if settling {
                    self.deadline = now.checked_add(HOVER_DELAY);
                    None
                } else {
                    self.deadline = None;
                    Some(TimedAction::Reorder(id.clone()))
                }
            }
            DropTarget::Edge(side) => {
                self.deadline = now.checked_add(EDGE_DELAY);
                Some(TimedAction::Page(*side))
            }
            _ => {
                self.deadline = None;
                None
            }
        }
    }
    pub fn clear(&mut self) {
        *self = Self::default()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_hover_450_and_merge_never_automatic() {
        let t = Instant::now();
        let mut d = DragTiming::default();
        d.update(DropTarget::Reorder("a".into()), t);
        assert!(!d.update(
            DropTarget::Reorder("a".into()),
            t + Duration::from_millis(300)
        ));
        assert_eq!(
            d.tick(t + HOVER_DELAY - Duration::from_millis(1), false),
            None
        );
        assert_eq!(
            d.tick(t + HOVER_DELAY, false),
            Some(TimedAction::Reorder("a".into()))
        );
        assert_eq!(d.deadline(), None);
        d.update(DropTarget::Merge("b".into()), t);
        assert_eq!(d.tick(t + EDGE_DELAY, false), None);
    }
    #[test]
    fn edge_repeat_and_hover_settle_restart() {
        let t = Instant::now();
        let mut d = DragTiming::default();
        d.update(DropTarget::Edge(1), t);
        assert_eq!(
            d.tick(t + EDGE_DELAY - Duration::from_millis(1), false),
            None
        );
        assert_eq!(d.tick(t + EDGE_DELAY, false), Some(TimedAction::Page(1)));
        assert_eq!(d.deadline(), Some(t + EDGE_DELAY * 2));
        d.update(DropTarget::Reorder("z".into()), t + EDGE_DELAY);
        assert_eq!(d.tick(t + EDGE_DELAY + HOVER_DELAY, true), None);
        assert_eq!(
            d.tick(t + EDGE_DELAY + HOVER_DELAY * 2, false),
            Some(TimedAction::Reorder("z".into()))
        );
        d.clear();
        assert_eq!(d.deadline(), None);
    }
}

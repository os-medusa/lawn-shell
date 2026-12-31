// SPDX-License-Identifier: GPL-3.0-only
//! Opaque accepted-local OSD batch tickets, not hardware authorization.
//! The sole serial controller mints only from real model request/move
//! plans after exact current authority validation. Host owns actual typed
//! service adapters and shared executor; no wire, device or process here.
use super::{
    controller::{LevelAuthority, SubmitError},
    model::LevelChange,
};
use std::{
    collections::VecDeque,
    sync::atomic::{AtomicU64, Ordering},
};

pub const MAX_BATCHES: usize = 64;
static NEXT_BATCH_OWNER: AtomicU64 = AtomicU64::new(1);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ticket {
    owner: u64,
    sequence: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Pending {
    ticket: Ticket,
    authority: LevelAuthority,
}

/// Nonclone model-proven local queue token. A trusted owner may inspect
/// typed effects to choose its existing adapter, but the actual wire
/// submission requires consuming this exact token through the live serial
/// controller. A token from a failed enqueue or another controller is inert.
#[derive(Debug)]
pub struct ReviewedLevelBatch {
    pending: Pending,
    changes: Vec<LevelChange>,
}
impl ReviewedLevelBatch {
    pub fn authority(&self) -> LevelAuthority {
        self.pending.authority
    }
    pub fn changes(&self) -> &[LevelChange] {
        &self.changes
    }
}
/// Exact one-use current FIFO dispatch lease; only the matching existing
/// verified device/service adapter may submit this typed batch. Consume it
/// into a separate result receipt, never return it for another send.
#[derive(Debug)]
pub struct LevelBatchDispatch {
    pending: Pending,
    changes: Vec<LevelChange>,
}
impl LevelBatchDispatch {
    pub fn authority(&self) -> LevelAuthority {
        self.pending.authority
    }
    pub fn changes(&self) -> &[LevelChange] {
        &self.changes
    }
    /// Result is accepted owner/wire submission only, not hardware readback.
    pub fn complete(self, result: Result<(), SubmitError>) -> LevelBatchReceipt {
        LevelBatchReceipt {
            pending: self.pending,
            result,
        }
    }
}
#[derive(Debug)]
pub struct LevelBatchReceipt {
    pending: Pending,
    result: Result<(), SubmitError>,
}
impl LevelBatchReceipt {
    pub fn authority(&self) -> LevelAuthority {
        self.pending.authority
    }
    pub fn result(&self) -> Result<(), SubmitError> {
        self.result
    }
}
pub(super) enum Take {
    Ready(LevelBatchDispatch),
    Stale,
    OrderViolation,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Finish {
    Accepted,
    Failed,
    Stale,
}
pub(super) struct BatchOwner {
    instance: u64,
    high: u64,
    queue: VecDeque<Pending>,
    in_flight: Option<Pending>,
}
impl Default for BatchOwner {
    fn default() -> Self {
        let instance = NEXT_BATCH_OWNER
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .unwrap_or(0);
        Self {
            instance,
            high: 0,
            queue: VecDeque::new(),
            in_flight: None,
        }
    }
}
fn valid(changes: &[LevelChange]) -> bool {
    use LevelChange::*;
    let volume = |v: f64| v.is_finite() && v >= 0.;
    match changes {
        [Volume(v)] | [Muted(false), Volume(v)] | [Volume(v), Muted(_)] => volume(*v),
        [Muted(_)] | [MicrophoneMuted(_)] => true,
        [Brightness(v)] => (0..=100).contains(v),
        [KeyboardBrightness(v)] => *v >= 0,
        _ => false,
    }
}
impl BatchOwner {
    pub(super) fn usable(&self) -> bool {
        self.instance != 0
    }
    pub(super) fn has_work(&self) -> bool {
        !self.queue.is_empty() || self.in_flight.is_some()
    }
    pub(super) fn clear(&mut self) {
        self.queue.clear();
        self.in_flight = None;
    }
    /// Reserve a never reused ticket, but do not publish into accepted FIFO
    /// until the caller's exact owner queue explicitly accepts it.
    pub(super) fn stage(
        &mut self,
        authority: LevelAuthority,
        changes: &[LevelChange],
    ) -> Option<(Pending, ReviewedLevelBatch)> {
        if !self.usable()
            || self.queue.len() + usize::from(self.in_flight.is_some()) >= MAX_BATCHES
            || !valid(changes)
        {
            return None;
        }
        let sequence = self.high.checked_add(1)?;
        self.high = sequence;
        let pending = Pending {
            ticket: Ticket {
                owner: self.instance,
                sequence,
            },
            authority,
        };
        Some((
            pending,
            ReviewedLevelBatch {
                pending,
                changes: changes.to_vec(),
            },
        ))
    }
    pub(super) fn accept(&mut self, pending: Pending) {
        self.queue.push_back(pending);
    }
    pub(super) fn queued(&self, token: &ReviewedLevelBatch) -> bool {
        self.queue.contains(&token.pending)
    }
    pub(super) fn take(&mut self, token: ReviewedLevelBatch) -> Take {
        if !self.queued(&token) {
            return Take::Stale;
        }
        if self.in_flight.is_some() || self.queue.front() != Some(&token.pending) {
            return Take::OrderViolation;
        }
        let pending = self.queue.pop_front().expect("exact front");
        self.in_flight = Some(pending);
        Take::Ready(LevelBatchDispatch {
            pending,
            changes: token.changes,
        })
    }
    pub(super) fn dispatch_current(&self, dispatch: &LevelBatchDispatch) -> bool {
        self.in_flight == Some(dispatch.pending)
    }
    pub(super) fn receipt_current(&self, receipt: &LevelBatchReceipt) -> bool {
        self.in_flight == Some(receipt.pending)
    }
    pub(super) fn finish(&mut self, receipt: LevelBatchReceipt) -> Finish {
        if !self.receipt_current(&receipt) {
            return Finish::Stale;
        }
        self.in_flight = None;
        if receipt.result.is_ok() {
            Finish::Accepted
        } else {
            Finish::Failed
        }
    }
}
#[cfg(test)]
#[path = "level_batch_tests.rs"]
mod tests;

// SPDX-License-Identifier: GPL-3.0-only
//! Revision-fenced adaptation of lawn-panel calendar_model.rs PopupGate.
//! A host must pass genuine create/close callbacks; no native surface or
//! acknowledgement is manufactured here.
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);

/// Process-local callback witness, not a native role or surface grant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Incarnation {
    owner: u64,
    serial: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action<H> {
    Open(Incarnation),
    Close(Incarnation, H),
    Wait,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase<H> {
    Closed,
    Opening(Incarnation, bool),
    Open(Incarnation, H),
    Closing(Incarnation, H),
    Dead,
}
pub struct PopupGate<H> {
    owner: u64,
    serial: u64,
    phase: Phase<H>,
}
impl<H> Default for PopupGate<H> {
    fn default() -> Self {
        Self::with_owner_counter(&NEXT_OWNER)
    }
}
impl<H> PopupGate<H> {
    fn with_owner_counter(counter: &AtomicU64) -> Self {
        let owner = counter
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .unwrap_or(0);
        Self {
            owner,
            serial: 0,
            phase: if owner == 0 {
                Phase::Dead
            } else {
                Phase::Closed
            },
        }
    }
}
impl<H: Copy + Eq> PopupGate<H> {
    pub fn toggle(&mut self) -> Action<H> {
        match self.phase {
            Phase::Closed => {
                let Some(next) = self.serial.checked_add(1) else {
                    self.phase = Phase::Dead;
                    return Action::Wait;
                };
                self.serial = next;
                let pin = Incarnation {
                    owner: self.owner,
                    serial: next,
                };
                self.phase = Phase::Opening(pin, true);
                Action::Open(pin)
            }
            Phase::Opening(pin, wanted) => {
                self.phase = Phase::Opening(pin, !wanted);
                Action::Wait
            }
            Phase::Open(pin, h) => {
                self.phase = Phase::Closing(pin, h);
                Action::Close(pin, h)
            }
            _ => Action::Wait,
        }
    }
    pub fn dismiss(&mut self) -> Action<H> {
        match self.phase {
            Phase::Opening(pin, _) => {
                self.phase = Phase::Opening(pin, false);
                Action::Wait
            }
            Phase::Open(pin, h) => {
                self.phase = Phase::Closing(pin, h);
                Action::Close(pin, h)
            }
            _ => Action::Wait,
        }
    }
    /// The caller retires the exact late child on false return, not a
    /// successor that happens to reuse a handle.
    pub fn opened(&mut self, pin: Incarnation, handle: H) -> bool {
        match self.phase {
            Phase::Opening(current, true) if pin == current => {
                self.phase = Phase::Open(pin, handle);
                true
            }
            Phase::Opening(current, false) if pin == current => {
                self.phase = Phase::Closing(pin, handle);
                false
            }
            _ => false,
        }
    }
    pub fn failed(&mut self, pin: Incarnation) -> bool {
        match self.phase {
            Phase::Opening(current, wanted) if pin == current => {
                self.phase = Phase::Closed;
                wanted
            }
            _ => false,
        }
    }
    pub fn closed(&mut self, pin: Incarnation, handle: H) -> bool {
        if matches!(self.phase,Phase::Open(current,h)|Phase::Closing(current,h) if current==pin && h==handle)
        {
            self.phase = Phase::Closed;
            true
        } else {
            false
        }
    }
    pub fn retire(&mut self) -> Action<H> {
        let action = match self.phase {
            Phase::Open(pin, h) => Action::Close(pin, h),
            _ => Action::Wait,
        };
        self.phase = Phase::Dead;
        action
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canceled_open_waits_for_real_close_and_fences_reused_handle() {
        let mut gate = PopupGate::<u64>::default();
        let Action::Open(a) = gate.toggle() else {
            panic!()
        };
        assert_eq!(gate.dismiss(), Action::Wait);
        assert!(!gate.opened(a, 1));
        assert_eq!(gate.toggle(), Action::Wait);
        assert!(gate.closed(a, 1));
        let Action::Open(b) = gate.toggle() else {
            panic!()
        };
        assert_ne!(a, b);
        assert!(!gate.opened(a, 1));
        assert!(gate.opened(b, 1));
        assert!(!gate.closed(a, 1));
        assert_eq!(gate.retire(), Action::Close(b, 1));
        assert_eq!(gate.toggle(), Action::Wait);
    }
    #[test]
    fn recreated_gate_rejects_old_callbacks_even_with_reused_handle() {
        let mut gate = PopupGate::<u64>::default();
        let Action::Open(old) = gate.toggle() else {
            panic!()
        };
        assert!(gate.opened(old, 1));
        assert_eq!(gate.retire(), Action::Close(old, 1));

        let mut replacement = PopupGate::<u64>::default();
        let Action::Open(current) = replacement.toggle() else {
            panic!()
        };
        assert_ne!(old, current);
        assert!(!replacement.failed(old));
        assert!(!replacement.opened(old, 1));
        assert!(!replacement.closed(old, 1));
        assert!(replacement.opened(current, 1));
        assert!(!replacement.closed(old, 1));
        assert_eq!(replacement.toggle(), Action::Close(current, 1));
        assert!(!replacement.closed(old, 1));
        assert!(replacement.closed(current, 1));

        let Action::Open(next) = replacement.toggle() else {
            panic!()
        };
        assert_ne!(current, next);
        assert!(replacement.failed(next));
    }
    #[test]
    fn owner_and_local_serial_exhaustion_are_terminal() {
        // Independent counter: this test cannot exhaust other tests' owners.
        let counter = AtomicU64::new(u64::MAX - 1);
        let mut last = PopupGate::<u64>::with_owner_counter(&counter);
        let Action::Open(pin) = last.toggle() else {
            panic!()
        };
        assert!(last.failed(pin));
        last.serial = u64::MAX;
        assert_eq!(last.toggle(), Action::Wait);
        assert_eq!(last.toggle(), Action::Wait);
        assert!(!last.opened(pin, 1));

        let mut exhausted = PopupGate::<u64>::with_owner_counter(&counter);
        assert_eq!(exhausted.toggle(), Action::Wait);
        assert_eq!(exhausted.dismiss(), Action::Wait);
        assert!(!exhausted.opened(pin, 1));
        assert!(!exhausted.failed(pin));
        assert!(!exhausted.closed(pin, 1));
        assert_eq!(exhausted.retire(), Action::Wait);
        assert_eq!(counter.load(Ordering::Relaxed), u64::MAX);
    }
    #[test]
    fn late_open_after_retire_is_not_accepted() {
        let mut gate = PopupGate::<u64>::default();
        let Action::Open(a) = gate.toggle() else {
            panic!()
        };
        assert_eq!(gate.retire(), Action::Wait);
        assert!(!gate.opened(a, 99));
        assert!(!gate.failed(a));
    }
}

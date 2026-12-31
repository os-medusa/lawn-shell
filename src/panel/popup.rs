// SPDX-License-Identifier: GPL-3.0-only
//! Revision-fenced adaptation of lawn-panel calendar_model.rs PopupGate.
//! A host must pass genuine create/close callbacks; no native surface or
//! acknowledgement is manufactured here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Incarnation(u64);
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
    serial: u64,
    phase: Phase<H>,
}
impl<H> Default for PopupGate<H> {
    fn default() -> Self {
        Self {
            serial: 0,
            phase: Phase::Closed,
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
                let pin = Incarnation(next);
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
    /// The caller closes any late child on false return.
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

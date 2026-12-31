// SPDX-License-Identifier: GPL-3.0-only
//! Detached first content-presentation gate for issue #16. This is NOT a
//! native adapter and does not install input, authorize a role or show pixels.
//! Only the future authenticated native host can produce independently
//! observed configure/layout and actual presented outcomes. In particular
//! do not call Controller::presented from this module: that requires both
//! current content presentation and separate native input-install evidence.
use super::admission::{Content, Controller, Frame, Output, Owner, Role};
use std::sync::atomic::{AtomicU64, Ordering};

/// Actual observed configure/content facts from the role's own root render,
/// not a copy of its requested WindowOptions. Native configure epoch must
/// change on configure/geometry replacement; a different actual projection
/// requires a new controller FramePin.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ConfigureContent {
    pub epoch: u64,
    pub surface: u64,
    pub role: Role,
    pub output: Output,
    pub width: u32,
    pub height: u32,
    pub content: Content,
}
impl ConfigureContent {
    fn matches(&self, frame: &Frame) -> bool {
        self.epoch != 0
            && self.surface == frame.surface
            && self.role == frame.role
            && self.output == frame.output
            && self.width == frame.width
            && self.height == frame.height
            && self.content == frame.content
    }
}
/// This identity stays local and opaque. The real Native type must be the
/// GPUI PresentationSurface (not a numeric display ID or requested output).
/// W is the actual physical GPUI WindowId; tests use synthetic identities.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ContentTicket<W, N> {
    gate: u64,
    owner: Owner,
    frame: Frame,
    window: W,
    native: N,
    configure: ConfigureContent,
}
impl<W, N> ContentTicket<W, N> {
    pub(super) fn frame(&self) -> &Frame {
        &self.frame
    }
    pub(super) fn window(&self) -> &W {
        &self.window
    }
    pub(super) fn native(&self) -> &N {
        &self.native
    }
}

/// Only the already authenticated future Toolkit adapter may supply a real
/// outcome. Presented's display comes from mapped sync_output, never from
/// the requested window placement. Other terminal outcomes are not readiness.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum NativeOutcome {
    Presented { display: Option<u64> },
    Discarded,
    Cancelled,
    Unavailable,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum BeginError {
    Stale,
    Duplicate,
    NeedsReconcile,
    RetireExact,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Outcome {
    Ignored,
    /// Exact content was observed on the required output only. No input,
    /// focus, secure-session readiness, timers or asset release implied.
    ContentOnly,
    /// Withdraw this exact ticket/frame. Never blank a replacement that
    /// shares a local role or handle; caller must verify exact registry slot.
    RetireExact,
}
struct Slot<W, N> {
    ticket: ContentTicket<W, N>,
    observed: bool,
}
static NEXT_GATE: AtomicU64 = AtomicU64::new(1);
pub(super) struct ContentGate<W, N> {
    instance: u64,
    high: [u64; 2],
    slots: [Option<Slot<W, N>>; 2],
}
impl<W, N> Default for ContentGate<W, N> {
    fn default() -> Self {
        Self {
            instance: NEXT_GATE
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
                .unwrap_or(0),
            high: [0; 2],
            slots: [None, None],
        }
    }
}
fn index(role: Role) -> usize {
    match role {
        Role::Banners => 0,
        Role::Centre => 1,
    }
}
impl<W: Clone + Eq, N: Clone + Eq> ContentGate<W, N> {
    /// Register a single content request only after independent native
    /// configure & actual root layout facts exist. No current source calls
    /// this in production. Call reconcile first on any lifecycle transition,
    /// retaining exact old tickets for native cleanup; never silently rebind.
    pub(super) fn begin(
        &mut self,
        controller: &mut Controller,
        owner: Owner,
        frame: &Frame,
        window: W,
        native: N,
        configure: ConfigureContent,
    ) -> Result<ContentTicket<W, N>, BeginError> {
        if !controller.is_prepared(owner, frame) {
            return Err(BeginError::Stale);
        }
        let i = index(frame.role);
        if let Some(old) = self.slots[i].as_ref() {
            if old.ticket.frame != *frame || old.ticket.owner != owner {
                return Err(BeginError::NeedsReconcile);
            }
            if old.ticket.window == window
                && old.ticket.native == native
                && old.ticket.configure == configure
            {
                return Err(BeginError::Duplicate);
            }
            // A contradictory configure/native incarnation under the same
            // prepared token is never a new authorization.
            self.slots[i] = None;
            controller.withdraw(frame.pin);
            return Err(BeginError::RetireExact);
        }
        if self.instance == 0 || frame.pin.frame_epoch <= self.high[i] {
            controller.withdraw(frame.pin);
            return Err(BeginError::RetireExact);
        }
        self.high[i] = frame.pin.frame_epoch;
        if !configure.matches(frame) || frame.output.identity == 0 {
            controller.withdraw(frame.pin);
            return Err(BeginError::RetireExact);
        }
        let ticket = ContentTicket {
            gate: self.instance,
            owner,
            frame: frame.clone(),
            window,
            native,
            configure,
        };
        self.slots[i] = Some(Slot {
            ticket: ticket.clone(),
            observed: false,
        });
        Ok(ticket)
    }
    /// Read the exact active pending ticket from independently observed live
    /// facts. Native Toolkit for_current must receive this ticket, never the
    /// captured callback's ticket merely echoed back as current.
    pub(super) fn pending_ticket(
        &self,
        controller: &Controller,
        role: Role,
        window: &W,
        native: &N,
        configure: &ConfigureContent,
    ) -> Option<&ContentTicket<W, N>> {
        let slot = self.slots[index(role)].as_ref()?;
        (!slot.observed
            && controller.is_prepared(slot.ticket.owner, &slot.ticket.frame)
            && slot.ticket.window == *window
            && slot.ticket.native == *native
            && slot.ticket.configure == *configure
            && configure.matches(&slot.ticket.frame))
        .then_some(&slot.ticket)
    }
    /// Missing actual current native/configure identity or an inapplicable
    /// feedback result may only retire this exact still-pending attempt.
    /// A duplicate callback cannot revoke already-observed exact content.
    pub(super) fn reject_pending(
        &mut self,
        controller: &mut Controller,
        ticket: &ContentTicket<W, N>,
    ) -> Outcome {
        let i = index(ticket.frame.role);
        if self.slots[i]
            .as_ref()
            .is_none_or(|s| s.observed || s.ticket != *ticket)
        {
            return Outcome::Ignored;
        }
        self.slots[i] = None;
        if controller.is_prepared(ticket.owner, &ticket.frame)
            || controller.is_current(ticket.owner, &ticket.frame)
        {
            controller.withdraw(ticket.frame.pin);
        }
        Outcome::RetireExact
    }
    /// Consume one exact terminal native result at the current window update.
    /// Actual native WindowId/PresentationSurface/configure/visible root data
    /// must be freshly captured by the caller, not echoed from the ticket.
    /// Same-frame redraws are not new requests; future native adapter obtains
    /// mapped output from Toolkit for_current, not Window::display placement.
    pub(super) fn receive(
        &mut self,
        controller: &mut Controller,
        ticket: &ContentTicket<W, N>,
        window: &W,
        native: &N,
        configure: &ConfigureContent,
        outcome: NativeOutcome,
    ) -> Outcome {
        let i = index(ticket.frame.role);
        let Some(slot) = self.slots[i]
            .as_ref()
            .filter(|s| s.ticket == *ticket && !s.observed)
        else {
            return Outcome::Ignored;
        };
        let valid = controller.is_prepared(ticket.owner, &ticket.frame)
            && slot.ticket.window == *window
            && slot.ticket.native == *native
            && slot.ticket.configure == *configure
            && configure.matches(&ticket.frame)
            && outcome
                == (NativeOutcome::Presented {
                    display: Some(ticket.frame.output.display),
                });
        if !valid {
            return self.reject_pending(controller, ticket);
        }
        self.slots[i]
            .as_mut()
            .expect("matching pending slot")
            .observed = true;
        Outcome::ContentOnly
    }
    /// Read-only exact current content proof. Still not a native input,
    /// secure readiness or renderer resource-release grant. In a future
    /// adapter this proof must be combined/consumed with those separate
    /// trusted facts before Controller::presented.
    pub(super) fn content_current(
        &self,
        controller: &Controller,
        ticket: &ContentTicket<W, N>,
        window: &W,
        native: &N,
        configure: &ConfigureContent,
    ) -> bool {
        self.slots[index(ticket.frame.role)]
            .as_ref()
            .is_some_and(|slot| {
                slot.observed
                    && slot.ticket == *ticket
                    && slot.ticket.window == *window
                    && slot.ticket.native == *native
                    && slot.ticket.configure == *configure
                    && configure.matches(&ticket.frame)
                    && (controller.is_prepared(ticket.owner, &ticket.frame)
                        || controller.is_current(ticket.owner, &ticket.frame))
            })
    }
    /// Lock, output change or replacement can retire pending or content-only
    /// slots without waiting for a feedback future. Return exact old native/
    /// window tickets for guarded cleanup; never infer teardown or GPU release.
    pub(super) fn reconcile(&mut self, controller: &mut Controller) -> Vec<ContentTicket<W, N>> {
        self.slots
            .iter_mut()
            .filter_map(|slot| {
                let retire = slot.as_ref().is_some_and(|s| {
                    !(controller.is_prepared(s.ticket.owner, &s.ticket.frame)
                        || (s.observed && controller.is_current(s.ticket.owner, &s.ticket.frame)))
                });
                if !retire {
                    return None;
                }
                let old = slot.take().expect("existing slot");
                if !old.observed && controller.is_current(old.ticket.owner, &old.ticket.frame) {
                    // The exact old frame became fully admitted out of order.
                    // Withdraw it, not any newer or unrelated surface.
                    controller.withdraw(old.ticket.frame.pin);
                }
                Some(old.ticket)
            })
            .collect()
    }
    /// Actual exact window close / explicit retirement. A delayed close
    /// for an old ticket cannot withdraw a successor's FramePin.
    pub(super) fn retire(
        &mut self,
        controller: &mut Controller,
        ticket: &ContentTicket<W, N>,
    ) -> bool {
        let i = index(ticket.frame.role);
        if self.slots[i].as_ref().is_none_or(|s| s.ticket != *ticket) {
            return false;
        }
        self.slots[i] = None;
        if controller.is_prepared(ticket.owner, &ticket.frame)
            || controller.is_current(ticket.owner, &ticket.frame)
        {
            controller.withdraw(ticket.frame.pin);
        }
        true
    }
}

#[cfg(test)]
#[path = "content_gate_tests.rs"]
mod tests;

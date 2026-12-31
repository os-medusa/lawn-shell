// SPDX-License-Identifier: GPL-3.0-only
//! Serial Shell OSD command consumer. Uses the existing supplied registered
//! bus object/connection, actual local model, shared host clock and exact
//! trusted device owner. No executor, process, real device client or timer
//! is constructed here. TODO #18: pinned compositor OsdLevels is a trait;
//! original SessionOsdLevels uses shared audio Backend and existing
//! Brightness/KeyboardBrightness owners. Bind actual owner adapters before
//! activation; never use a placeholder setter or infer ownership from a
//! D-Bus request. Source void reply acknowledges accepted submission only;
//! later confirmed observation is the only device-state evidence.
pub use super::level_batch::{
    LevelBatchDispatch, LevelBatchReceipt, MAX_BATCHES, ReviewedLevelBatch,
};
pub(crate) use super::level_batch::{LevelLane, OsdTransportLease};
use super::{
    dbus::{Command, OsdBus},
    level_batch::{BatchOwner, Finish, Take},
    model::{
        BarControls, Control, LevelChange, LevelStamp, Levels, OsdModel, OsdPin, Placement,
        RequestOutcome,
    },
};
use crate::notification::presentation::Admission;
use zbus::fdo::Error;

/// Exact accepted local authority. The host must obtain the genuine current
/// session/output and level owner+revision independently; do not echo a
/// saved model stamp as authoritative. Not a public D-Bus wire field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LevelAuthority {
    pub admission: Admission,
    pub stamp: LevelStamp,
}

/// Submission to the existing trusted owner. Rejected means no accepted
/// mutation; Unknown includes partial/ambiguous acceptance. Never retry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitError {
    Rejected,
    Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reject {
    Inactive,
    AuthorityLost,
    Cancelled,
    OwnerRejected,
    Unconfirmed,
    Unavailable,
    QueueFull,
}
impl Reject {
    fn error(self) -> Error {
        Error::Failed(
            match self {
                Self::Inactive => "OSD inactive",
                Self::AuthorityLost => "OSD authority changed",
                Self::Cancelled => "OSD request cancelled",
                Self::OwnerRejected => "OSD owner rejected submission",
                Self::Unconfirmed => "OSD submission not confirmed",
                Self::Unavailable => "OSD level unavailable",
                Self::QueueFull => "OSD owner submission queue unavailable",
            }
            .into(),
        )
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    Idle,
    /// Accepted by current owner; submitted:false means source no-op
    /// presentation, not a made-up hardware write or device confirmation.
    Accepted(RequestOutcome),
    Rejected(Reject),
    Stopped(Reject),
}
trait Gate {
    fn live(&self) -> bool;
    fn activate(&self) -> Result<(), Error>;
    fn deactivate(&self);
}
impl Gate for OsdBus {
    fn live(&self) -> bool {
        self.is_active()
    }
    fn activate(&self) -> Result<(), Error> {
        OsdBus::activate(self)
    }
    fn deactivate(&self) {
        OsdBus::deactivate(self)
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Inactive,
    Active {
        admission: Admission,
        owner: u64,
    },
    Stopped,
}
enum Action {
    Control(Control),
    Slider { pin: OsdPin, fraction: f64 },
}
#[derive(Default)]
struct Core {
    model: OsdModel,
    phase: Phase,
    batches: BatchOwner,
}
impl Core {
    fn authority(&self) -> Option<LevelAuthority> {
        let (admission, stamp) = self.model.level_authority()?;
        Some(LevelAuthority { admission, stamp })
    }
    fn active_authority(&self, gate: &impl Gate) -> Option<LevelAuthority> {
        let p = self.authority()?;
        (gate.live()
            && !self.batches.abandoned()
            && self.phase
                == Phase::Active {
                    admission: p.admission,
                    owner: p.stamp.epoch,
                })
        .then_some(p)
    }
    fn stop(&mut self, gate: &impl Gate) {
        gate.deactivate(); // terminal: close and drain exact lease
        self.phase = Phase::Stopped;
        self.batches.clear();
        self.model.set_admission(None);
    }
    fn set_admission(&mut self, gate: &impl Gate, admission: Option<Admission>) -> bool {
        match self.phase {
            Phase::Stopped => return false,
            Phase::Active { admission: old, .. } if admission != Some(old) || !gate.live() => {
                // Old queued wire calls must not cross even output-only
                // replacement. Host must shut down the old lease and
                // configure a fresh controller on its shared connection.
                self.stop(gate);
                return false;
            }
            _ => {}
        }
        self.model.set_admission(admission);
        true
    }
    fn observe_levels(
        &mut self,
        gate: &impl Gate,
        session_epoch: u64,
        stamp: LevelStamp,
        levels: Levels,
    ) -> bool {
        if self.phase == Phase::Stopped {
            return false;
        }
        if matches!(self.phase, Phase::Active { .. }) && !gate.live() {
            self.stop(gate);
            return false;
        }
        if !self.model.observe_levels(session_epoch, stamp, levels) {
            return false;
        }
        // Any accepted new aggregate revision invalidates previously
        // accepted unsent/in-flight local batches. Do not rebase their
        // derived incremental targets on the new observation or replay.
        if let Phase::Active { owner, .. } = self.phase
            && (owner != stamp.epoch || self.batches.has_work())
        {
            self.stop(gate);
            return false;
        }
        true
    }
    fn forget_levels(&mut self, gate: &impl Gate, epoch: u64) -> bool {
        if self.phase == Phase::Stopped || !self.model.forget_levels(epoch) {
            return false;
        }
        if matches!(self.phase, Phase::Active { .. }) {
            self.stop(gate);
        }
        true
    }
    fn activate(&mut self, gate: &impl Gate, current: Option<LevelAuthority>) -> Result<(), Error> {
        let Some(p) = self
            .authority()
            .filter(|p| Some(*p) == current && self.phase == Phase::Inactive)
        else {
            return Err(Reject::Inactive.error());
        };
        if !self.batches.usable() {
            self.stop(gate);
            return Err(Reject::QueueFull.error());
        }
        if gate.live() {
            // Never inherit an already active queue lacking this controller's
            // verified initial lifecycle; close it rather than adopt.
            self.stop(gate);
            return Err(Reject::AuthorityLost.error());
        }
        if let Err(e) = gate.activate() {
            self.stop(gate);
            return Err(e);
        }
        self.phase = Phase::Active {
            admission: p.admission,
            owner: p.stamp.epoch,
        };
        Ok(())
    }
    fn stopped(&mut self, gate: &impl Gate, why: Reject) -> Turn {
        self.stop(gate);
        Turn::Stopped(why)
    }
    /// Synchronous path shared by D-Bus controls and actual admitted local
    /// slider intents. Owner callback accepts only the opaque reviewed
    /// batch into its bounded queue; no asynchronous transport occurs here.
    fn apply_action(
        &mut self,
        gate: &impl Gate,
        action: Action,
        clock: impl FnOnce() -> u64,
        mut current: impl FnMut() -> Option<LevelAuthority>,
        submit: impl FnOnce(ReviewedLevelBatch) -> Result<(), SubmitError>,
        caller_alive: impl Fn() -> bool,
    ) -> Turn {
        let Some(pin) = self.active_authority(gate) else {
            return self.stopped(gate, Reject::Inactive);
        };
        if current() != Some(pin) {
            return self.stopped(gate, Reject::AuthorityLost);
        }
        if !caller_alive() {
            return Turn::Rejected(Reject::Cancelled);
        }
        let now = clock();
        let batches = &mut self.batches;
        let queue = |changes: &[LevelChange]| {
            if !gate.live() || current() != Some(pin) {
                return Err(Reject::AuthorityLost);
            }
            if !caller_alive() {
                return Err(Reject::Cancelled);
            }
            let Some((pending, batch)) = batches.stage(pin, changes) else {
                return Err(Reject::QueueFull);
            };
            match submit(batch) {
                Err(SubmitError::Rejected) => Err(Reject::OwnerRejected),
                Err(SubmitError::Unknown) => Err(Reject::Unconfirmed),
                Ok(()) => {
                    if !gate.live() || current() != Some(pin) || !caller_alive() {
                        return Err(Reject::Unconfirmed);
                    }
                    // Commit only after exact owner queue acceptance; token
                    // captured by a rejected callback remains inert.
                    batches.accept(pending);
                    Ok(())
                }
            }
        };
        let result = match action {
            Action::Control(control) => self.model.request(control, now, queue),
            Action::Slider { pin, fraction } => self.model.move_slider(pin, fraction, now, queue),
        };
        if result == Err(Reject::Unconfirmed) {
            return self.stopped(gate, Reject::Unconfirmed);
        }
        if self.active_authority(gate) != Some(pin) || current() != Some(pin) {
            let why = if matches!(
                result,
                Ok(RequestOutcome::Presented {
                    submitted: true,
                    ..
                } | RequestOutcome::Suppressed {
                    submitted: true,
                    ..
                })
            ) {
                Reject::Unconfirmed
            } else {
                Reject::AuthorityLost
            };
            return self.stopped(gate, why);
        }
        match result {
            Err(Reject::AuthorityLost) => self.stopped(gate, Reject::AuthorityLost),
            Err(why) => Turn::Rejected(why),
            Ok(RequestOutcome::Unavailable) => Turn::Rejected(Reject::Unavailable),
            Ok(outcome) => Turn::Accepted(outcome),
        }
    }
    fn consume(
        &mut self,
        gate: &impl Gate,
        cmd: Command,
        clock: impl FnOnce() -> u64,
        current: impl FnMut() -> Option<LevelAuthority>,
        submit: impl FnOnce(ReviewedLevelBatch) -> Result<(), SubmitError>,
    ) -> Turn {
        let turn = self.apply_action(
            gate,
            Action::Control(cmd.control),
            clock,
            current,
            submit,
            || !cmd.reply.is_closed(),
        );
        match turn {
            Turn::Accepted(_) => {
                if cmd.reply.try_send(Ok(())).is_err() {
                    // Accepted local queue cannot be replayed to fabricate a
                    // receipt; discard all dependent submissions.
                    self.stopped(gate, Reject::Unconfirmed)
                } else {
                    turn
                }
            }
            Turn::Stopped(why) | Turn::Rejected(why) => {
                let _ = cmd.reply.try_send(Err(why.error()));
                turn
            }
            Turn::Idle => turn,
        }
    }
    fn take_batch(
        &mut self,
        gate: &impl Gate,
        token: ReviewedLevelBatch,
        current: Option<LevelAuthority>,
    ) -> Option<LevelBatchDispatch> {
        if !self.batches.queued(&token) {
            return None;
        }
        if self.active_authority(gate) != current || current != Some(token.authority()) {
            self.stop(gate);
            return None;
        }
        match self.batches.take(token) {
            Take::Ready(dispatch) => Some(dispatch),
            Take::Stale => None,
            Take::OrderViolation => {
                self.stop(gate);
                None
            }
        }
    }
    fn dispatch_current(
        &self,
        gate: &impl Gate,
        dispatch: &LevelBatchDispatch,
        current: Option<LevelAuthority>,
    ) -> bool {
        current == Some(dispatch.authority())
            && self.active_authority(gate) == current
            && self.batches.dispatch_current(dispatch)
    }
    fn finish_batch(
        &mut self,
        gate: &impl Gate,
        receipt: LevelBatchReceipt,
        current: Option<LevelAuthority>,
    ) -> bool {
        if !self.batches.receipt_current(&receipt) {
            return false;
        }
        if self.active_authority(gate) != current || current != Some(receipt.authority()) {
            self.stop(gate);
            return false;
        }
        match self.batches.finish(receipt) {
            Finish::Accepted => true,
            Finish::Stale => false,
            Finish::Failed => {
                self.stop(gate);
                false
            }
        }
    }
    fn cancel_batch(&mut self, gate: &impl Gate, token: ReviewedLevelBatch) -> bool {
        if !self.batches.queued(&token) {
            return false;
        }
        // Later rapid steps may depend on this accepted but unsent target.
        // Never skip it or continue an ambiguous chain.
        self.stop(gate);
        true
    }
}

/// Sole foreground consumer of one OSD registration. Registered connection
/// is provided by the existing shared Shell runtime; no connection is opened.
/// Do not separately activate/consume this bus after moving it here.
/// Cancellation while waiting is safe before command receipt; after receipt
/// synchronous processing has no await. Race wait_one with shared session,
/// owner and output events in the same caller-owned event loop; revoke before
/// replacing authority. No calls or bus ownership are active by default.
pub struct OsdController {
    bus: OsdBus,
    core: Core,
}
impl OsdController {
    pub fn new(bus: OsdBus) -> Self {
        let mut core = Core::default();
        if bus.is_active() {
            core.stop(&bus);
        }
        Self { bus, core }
    }
    pub fn model(&self) -> &OsdModel {
        &self.core.model
    }
    pub fn is_stopped(&self) -> bool {
        self.core.phase == Phase::Stopped || self.core.batches.abandoned()
    }
    /// False means that this exact lease has stopped (or was already
    /// terminal), not a successful update. On replacement the caller must
    /// finish shutdown then register a fresh lease on the shared connection.
    pub fn set_admission(&mut self, admission: Option<Admission>) -> bool {
        self.core.set_admission(&self.bus, admission)
    }
    pub fn observe_levels(
        &mut self,
        session_epoch: u64,
        stamp: LevelStamp,
        levels: Levels,
    ) -> bool {
        self.core
            .observe_levels(&self.bus, session_epoch, stamp, levels)
    }
    pub fn forget_levels(&mut self, epoch: u64) -> bool {
        self.core.forget_levels(&self.bus, epoch)
    }
    pub fn set_placement(&mut self, placement: Placement) -> bool {
        self.core.phase != Phase::Stopped && self.core.model.set_placement(placement)
    }
    pub fn set_bar_controls(&mut self, controls: BarControls) {
        if self.core.phase != Phase::Stopped {
            self.core.model.set_bar_controls(controls);
        }
    }
    pub fn tick(&mut self, now: u64) -> bool {
        if (self.core.phase != Phase::Stopped && self.core.batches.abandoned())
            || (matches!(self.core.phase, Phase::Active { .. }) && !self.bus.is_active())
        {
            self.core.stop(&self.bus);
            true
        } else {
            self.core.model.tick(now)
        }
    }
    pub fn activate(&mut self, current: Option<LevelAuthority>) -> Result<(), Error> {
        self.core.activate(&self.bus, current)
    }
    pub fn deactivate(&mut self) {
        self.core.stop(&self.bus)
    }
    fn ready(&mut self) -> Result<(), Turn> {
        if self.core.batches.abandoned() {
            self.core.stop(&self.bus);
            return Err(Turn::Stopped(Reject::Unconfirmed));
        }
        match self.core.phase {
            Phase::Inactive => Err(Turn::Idle),
            Phase::Stopped => Err(Turn::Stopped(Reject::Inactive)),
            Phase::Active { .. } if !self.bus.is_active() => {
                self.core.stop(&self.bus);
                Err(Turn::Stopped(Reject::AuthorityLost))
            }
            Phase::Active { .. } => Ok(()),
        }
    }
    /// At most one nonblocking command per call; caller controls event-loop
    /// fairness and clock. No internal worker, polling loop or spawned task.
    pub fn try_one(
        &mut self,
        clock: impl FnOnce() -> u64,
        current: impl FnMut() -> Option<LevelAuthority>,
        submit: impl FnOnce(ReviewedLevelBatch) -> Result<(), SubmitError>,
    ) -> Turn {
        if let Err(t) = self.ready() {
            return t;
        }
        let Some(cmd) = self.bus.try_command() else {
            return self.ready().err().unwrap_or(Turn::Idle);
        };
        self.core.consume(&self.bus, cmd, clock, current, submit)
    }
    /// Wait for one command on the caller's executor. No await occurs after
    /// dequeue; host races this waiting future with its trusted lifecycle
    /// events and timers, rather than blocking session lock updates.
    pub async fn wait_one(
        &mut self,
        clock: impl FnOnce() -> u64,
        current: impl FnMut() -> Option<LevelAuthority>,
        submit: impl FnOnce(ReviewedLevelBatch) -> Result<(), SubmitError>,
    ) -> Turn {
        if let Err(t) = self.ready() {
            return t;
        }
        let Some(cmd) = self.bus.recv_command().await else {
            self.core.stop(&self.bus);
            return Turn::Stopped(Reject::AuthorityLost);
        };
        self.core.consume(&self.bus, cmd, clock, current, submit)
    }
    /// Actual admitted local slider intent only. The host must validate
    /// current configured OSD receipt and exact pointer/input authority
    /// before calling. Same serial batch gate as D-Bus; no mutable model escape.
    pub fn move_slider(
        &mut self,
        pin: OsdPin,
        fraction: f64,
        clock: impl FnOnce() -> u64,
        current: impl FnMut() -> Option<LevelAuthority>,
        submit: impl FnOnce(ReviewedLevelBatch) -> Result<(), SubmitError>,
    ) -> Turn {
        if let Err(t) = self.ready() {
            return t;
        }
        self.core.apply_action(
            &self.bus,
            Action::Slider { pin, fraction },
            clock,
            current,
            submit,
            || true,
        )
    }
    /// Exact FIFO/current model-approved local ticket, one in-flight
    /// dispatch. Host must prove the current real LevelAuthority separately
    /// and bind the exact per-device owner before actual send.
    pub fn take_reviewed_batch(
        &mut self,
        token: ReviewedLevelBatch,
        current: Option<LevelAuthority>,
    ) -> Option<LevelBatchDispatch> {
        self.core.take_batch(&self.bus, token, current)
    }
    /// Final read-only dispatch check immediately before actual typed wire
    /// submission. The dispatch lease itself cannot prove controller/session
    /// currentness after being taken. Host also verifies exact per-service
    /// owner and independently current aggregate authority, races lifecycle
    /// cancellation during async IO, and never retries.
    pub fn dispatch_current(
        &self,
        dispatch: &LevelBatchDispatch,
        current: Option<LevelAuthority>,
    ) -> bool {
        self.core.dispatch_current(&self.bus, dispatch, current)
    }
    /// Exact current local controller lane, not service authority.
    pub(crate) fn transport_lane(&self, current: Option<LevelAuthority>) -> Option<LevelLane> {
        let authority = self.core.active_authority(&self.bus)?;
        (Some(authority) == current)
            .then(|| self.core.batches.lane(authority))
            .flatten()
    }
    /// One cancellation endpoint for the actual current taken dispatch.
    pub(crate) fn prepare_transport(
        &mut self,
        dispatch: &LevelBatchDispatch,
        current: Option<LevelAuthority>,
    ) -> Option<OsdTransportLease> {
        if !self.dispatch_current(dispatch, current) {
            return None;
        }
        self.core.batches.start_transport(dispatch)
    }
    /// An abandoned prepared adapter contributes exactly one terminal local
    /// failure receipt. Stop before returning it for host reporting; this
    /// receipt is already retired, never pass it through another send.
    /// The caller drains this during its existing event-loop completion/tick.
    pub fn reap_abandoned_transport(&mut self) -> Option<LevelBatchReceipt> {
        let receipt = self.core.batches.take_abandoned()?;
        self.core.stop(&self.bus);
        Some(receipt)
    }
    /// Consume one exact terminal owner/wire receipt, not device readback.
    /// Any failure after local acceptance retires dependent batches and lease.
    pub fn finish_reviewed_batch(
        &mut self,
        receipt: LevelBatchReceipt,
        current: Option<LevelAuthority>,
    ) -> bool {
        self.core.finish_batch(&self.bus, receipt, current)
    }
    /// Accepted but unsent token cancellation is terminal because later
    /// rapid steps may depend on it. If an in-flight dispatch is lost due
    /// to future cancellation, deactivate the controller instead; no retry.
    pub fn cancel_reviewed_batch(&mut self, token: ReviewedLevelBatch) -> bool {
        self.core.cancel_batch(&self.bus, token)
    }
    /// Terminal lease shutdown; run to completion on the supplied connection.
    /// No connection close; the other Shell modules retain their shared bus.
    pub async fn shutdown(mut self) -> zbus::Result<()> {
        self.core.stop(&self.bus);
        self.bus.shutdown().await
    }
}
#[cfg(test)]
#[path = "controller_tests.rs"]
mod tests;

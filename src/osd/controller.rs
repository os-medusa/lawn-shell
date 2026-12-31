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
use super::{
    dbus::{Command, OsdBus},
    model::{BarControls, LevelChange, LevelStamp, Levels, OsdModel, Placement, RequestOutcome},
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
#[derive(Default)]
struct Core {
    model: OsdModel,
    phase: Phase,
}
impl Core {
    fn authority(&self) -> Option<LevelAuthority> {
        let (admission, stamp) = self.model.level_authority()?;
        Some(LevelAuthority { admission, stamp })
    }
    fn active_authority(&self, gate: &impl Gate) -> Option<LevelAuthority> {
        let p = self.authority()?;
        (gate.live()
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
        if let Phase::Active { owner, .. } = self.phase
            && owner != stamp.epoch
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
    fn reject(&mut self, gate: &impl Gate, cmd: &Command, why: Reject, terminal: bool) -> Turn {
        if terminal {
            self.stop(gate);
        }
        let _ = cmd.reply.try_send(Err(why.error()));
        if terminal {
            Turn::Stopped(why)
        } else {
            Turn::Rejected(why)
        }
    }
    /// Called synchronously immediately after dequeue; no await between
    /// authority check, owner submission and one-shot reply. The owner
    /// callback itself must atomically compare the expected trusted pin and
    /// submit the typed batch, never an anonymous command to a later owner.
    fn consume(
        &mut self,
        gate: &impl Gate,
        cmd: Command,
        clock: impl FnOnce() -> u64,
        mut current: impl FnMut() -> Option<LevelAuthority>,
        submit: impl FnOnce(LevelAuthority, &[LevelChange]) -> Result<(), SubmitError>,
    ) -> Turn {
        let Some(pin) = self.active_authority(gate) else {
            return self.reject(gate, &cmd, Reject::Inactive, true);
        };
        if current() != Some(pin) {
            return self.reject(gate, &cmd, Reject::AuthorityLost, true);
        }
        if cmd.reply.is_closed() {
            return Turn::Rejected(Reject::Cancelled);
        }
        let now = clock();
        let result = self.model.request(cmd.control, now, |changes| {
            if !gate.live() || current() != Some(pin) {
                return Err(Reject::AuthorityLost);
            }
            if cmd.reply.is_closed() {
                return Err(Reject::Cancelled);
            }
            match submit(pin, changes) {
                Err(SubmitError::Rejected) => Err(Reject::OwnerRejected),
                Err(SubmitError::Unknown) => Err(Reject::Unconfirmed),
                Ok(()) => {
                    if !gate.live() || current() != Some(pin) || cmd.reply.is_closed() {
                        // Owner accepted, but receipt/authority became
                        // ambiguous: no optimistic publication or replay.
                        Err(Reject::Unconfirmed)
                    } else {
                        Ok(())
                    }
                }
            }
        });
        if result == Err(Reject::Unconfirmed) {
            return self.reject(gate, &cmd, Reject::Unconfirmed, true);
        }
        if self.active_authority(gate) != Some(pin) || current() != Some(pin) {
            // Includes no-op and accepted effect paths; no stale reply or
            // local frame may escape after current authority changes.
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
            return self.reject(gate, &cmd, why, true);
        }
        match result {
            Err(why) => self.reject(gate, &cmd, why, why == Reject::AuthorityLost),
            Ok(RequestOutcome::Unavailable) => self.reject(gate, &cmd, Reject::Unavailable, false),
            Ok(outcome) => {
                if cmd.reply.try_send(Ok(())).is_err() {
                    // Accepted transition cannot be replayed to manufacture
                    // a receipt; hide pending state and retire the lease.
                    self.stop(gate);
                    Turn::Stopped(Reject::Unconfirmed)
                } else {
                    Turn::Accepted(outcome)
                }
            }
        }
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
        self.core.phase == Phase::Stopped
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
        if matches!(self.core.phase, Phase::Active { .. }) && !self.bus.is_active() {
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
        submit: impl FnOnce(LevelAuthority, &[LevelChange]) -> Result<(), SubmitError>,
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
        submit: impl FnOnce(LevelAuthority, &[LevelChange]) -> Result<(), SubmitError>,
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

// SPDX-License-Identifier: GPL-3.0-only
//! One local Panel observation owner. Source data only: the compositor/host
//! still owns session admission, configured frame and native dispatch.
#[cfg(feature = "dbus")]
use super::tray_source::{TrayChange, TrayRead, TrayResult, TraySignals, TraySource};
use super::{
    model::{Menu, Observation, PanelModel, Session, Status},
    tray::Presented,
    tray_view::{FramePin, TrayVisuals},
    view::{self, Dispatch},
};
use gpui::{App, Div, Window};
use std::rc::Rc;

/// Non-tray observations supplied by the existing host. A clock, status or
/// menu is unavailable unless the supplying host actually observed it.
#[derive(Default)]
pub struct PanelFacts {
    pub menu: Option<Menu>,
    pub statuses: Vec<Status>,
    pub clock: Option<String>,
    pub control_center: bool,
    pub user_menu: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Update {
    /// A strictly newer local observation was processed. Does not prove
    /// native presentation or authorize any input.
    Observed,
    /// The current revision was malformed; PanelModel may withhold only
    /// its menu or all of its projection. No old visuals remain bound.
    Rejected,
    /// Obsolete host generation or revision; existing contents unchanged.
    Stale,
}

#[derive(Default)]
pub struct PanelSnapshot {
    model: PanelModel,
    visuals: TrayVisuals,
    tray: Vec<Presented>,
    #[cfg(feature = "dbus")]
    source: Option<TraySource>,
    stopped: bool,
}
impl PanelSnapshot {
    pub fn model(&self) -> &PanelModel {
        &self.model
    }
    pub fn visuals(&self) -> &TrayVisuals {
        &self.visuals
    }
    #[cfg(all(feature = "dbus", feature = "native-output-inventory"))]
    pub(crate) fn install_source(&mut self, connection: zbus::Connection) -> bool {
        if self.stopped || self.source.is_some() {
            return false;
        }
        self.source = Some(TraySource::new(connection));
        true
    }

    /// The real host supplies the admitted identity. No service read, role
    /// selection, native surface or receipt is produced by begin.
    pub fn begin(&mut self, session: Session) -> bool {
        if self.stopped || !self.model.begin(session) {
            return false;
        }
        self.clear();
        true
    }
    pub fn withdraw(&mut self, session: Session) -> bool {
        if !self.model.withdraw(session) {
            return false;
        }
        self.clear();
        true
    }
    fn clear(&mut self) {
        self.visuals.revoke();
        self.tray.clear();
        #[cfg(feature = "dbus")]
        if let Some(source) = self.source.as_mut() {
            source.retire_scope();
        }
    }
    /// Actual startup lifetime ended. Pending replies and signal waits
    /// terminate with the one source; later local scopes cannot restart it.
    pub fn stop(&mut self) {
        self.stopped = true;
        self.model.stop();
        self.clear();
        #[cfg(feature = "dbus")]
        self.source.take();
    }

    #[cfg(feature = "dbus")]
    pub fn subscribe(
        &mut self,
        session: Session,
    ) -> Option<impl Future<Output = zbus::Result<TraySignals>> + 'static + use<>> {
        if !self.model.current_session(session) {
            return None;
        }
        let subscription = self.source.as_mut()?.subscribe()?;
        self.invalidate_tray();
        Some(subscription)
    }
    #[cfg(feature = "dbus")]
    pub fn read_tray(&mut self, session: Session, signals: &TraySignals) -> Option<TrayRead> {
        if !self.model.current_session(session) {
            return None;
        }
        let source = self.source.as_mut()?;
        if !source.owns_subscription(signals) {
            return None;
        }
        source.begin()
    }
    /// An accepted source hint clears the previous frame before another read.
    /// Do not renew a stale native input region or synthesize an empty tray.
    #[cfg(feature = "dbus")]
    pub fn changed(&mut self, session: Session, change: TrayChange) -> bool {
        let terminal = change.terminal();
        if !self.model.current_session(session)
            || !self
                .source
                .as_mut()
                .is_some_and(|source| source.changed(change))
        {
            return false;
        }
        self.invalidate_tray();
        if terminal && let Some(source) = self.source.as_mut() {
            source.retire_scope();
        }
        true
    }
    fn invalidate_tray(&mut self) {
        self.model.invalidate_tray_snapshot();
        self.visuals.revoke();
        self.tray.clear();
    }

    /// Update non-tray facts while retaining an already observed tray sample.
    pub fn observe(&mut self, session: Session, revision: u64, facts: PanelFacts) -> Update {
        self.publish(session, revision, facts, None)
    }

    /// Accept only the existing source's exact current result. A stale
    /// aggregate revision cannot consume the current source ticket.
    #[cfg(feature = "dbus")]
    pub fn finish_tray(
        &mut self,
        session: Session,
        revision: u64,
        facts: PanelFacts,
        signals: &TraySignals,
        result: TrayResult,
    ) -> Update {
        if !self.model.accepts(session, revision) {
            return Update::Stale;
        }
        let Some(source) = self.source.as_mut() else {
            return Update::Stale;
        };
        if !source.owns_subscription(signals) {
            return Update::Stale;
        }
        let Ok(sample) = source.finish(result) else {
            return Update::Stale;
        };
        let rows = sample.unwrap_or_default();
        let liveness = (!rows.is_empty()).then(|| signals.liveness());
        let applied = self.publish(session, revision, facts, Some(rows));
        if self.model.project().is_some() {
            self.model.set_tray_liveness(liveness);
        }
        applied
    }
    fn publish(
        &mut self,
        session: Session,
        revision: u64,
        facts: PanelFacts,
        replacement: Option<Vec<Presented>>,
    ) -> Update {
        if !self.model.accepts(session, revision) {
            return Update::Stale;
        }
        if !self.model.tray_is_live() {
            self.invalidate_tray();
        }
        self.visuals.revoke();
        if let Some(tray) = replacement {
            self.tray = tray;
            #[cfg(feature = "dbus")]
            self.model.set_tray_liveness(None);
        }
        let accepted = self.model.observe(
            session,
            revision,
            Observation {
                menu: facts.menu,
                statuses: facts.statuses,
                tray: self.tray.iter().map(|row| row.row.clone()).collect(),
                clock: facts.clock,
                control_center: facts.control_center,
                user_menu: facts.user_menu,
            },
        );
        if accepted {
            Update::Observed
        } else {
            if self.model.project().is_none() {
                self.tray.clear();
            }
            Update::Rejected
        }
    }

    /// Bind only a caller-supplied actual frame. Neither allocates a native
    /// serial nor grants a role or action. A stale model stamp is inert.
    pub fn bind_tray_frame(&mut self, pin: FramePin) -> bool {
        if !self.model.tray_is_live() {
            self.invalidate_tray();
            return false;
        }
        if !self.model.project().is_some_and(|p| p.stamp == pin.stamp) {
            return false;
        }
        self.visuals.bind_snapshot(&self.model, pin, &self.tray)
    }
    /// Render the existing shared strip from this one current observation
    /// and its actual caller-bound frame. Do not fall back to detached text
    /// tray controls when the frame was retired, mismatched or unavailable.
    /// A bound frame with an empty tray is valid; it creates no tray actions.
    ///
    /// All local strip proposals (not just tray buttons) retain the same
    /// revocable frame witness. The host still independently validates
    /// its native role, current configured/presented frame and real input
    /// before dispatching an effect.
    pub(crate) fn render_bound(
        &self,
        pin: FramePin,
        dispatch: Dispatch,
        window: &mut Window,
        cx: &App,
    ) -> Option<Div> {
        let projection = self.model.project()?;
        let frame = self.visuals.frame_guard(&projection, pin)?;
        let check = frame.clone();
        let dispatch: Dispatch = Rc::new(move |intent, cx| {
            if intent.stamp == pin.stamp && frame.is_current() {
                dispatch(intent, cx);
            }
        });
        let strip = view::strip_with_tray(&projection, pin, &self.visuals, dispatch, window, cx);
        // A weak source can retire during synchronous construction. The
        // same witness also makes callbacks inert after returning.
        check.is_current().then_some(strip)
    }
    pub fn retire_tray_frame(&mut self, pin: FramePin) -> bool {
        self.visuals.retire(pin)
    }
}

#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod tests;

// SPDX-License-Identifier: GPL-3.0-only
//! Local lifecycle fencing for a future authenticated presentation host.
//! No method here authenticates a bus owner, Wayland connection or session.
//! Only a verified host adapter may provide these ordered observations.
use super::presentation::{Admission, BannerKey, FramePin};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Owner(u64);
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct SessionStamp {
    pub generation: u64,
    pub revision: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionStatus {
    Unknown,
    ActiveUnlocked,
    Locking,
    Locked,
    Unlocking,
    Inactive,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Output {
    pub identity: u64,
    pub display: u64,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_milli: u32,
    pub transform: u32,
}
impl Output {
    #[cfg(all(
        feature = "dbus",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(crate) fn matches_row(self, row: &crate::display_geometry::OutputRow) -> bool {
        let Some(scale_milli) = row
            .scale120
            .checked_mul(1000)
            .and_then(|n| n.checked_add(60))
            .map(|n| n / 120)
        else {
            return false;
        };
        row.incarnation == self.identity
            && row.bounds.x == self.x
            && row.bounds.y == self.y
            && u32::try_from(row.bounds.width).ok() == Some(self.width)
            && u32::try_from(row.bounds.height).ok() == Some(self.height)
            && row.rotation == self.transform
            && scale_milli == self.scale_milli
    }
    fn valid(self) -> bool {
        self.width > 0 && self.height > 0 && self.scale_milli > 0 && self.transform <= 7
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    Banners,
    Centre,
}
impl Role {
    fn index(self) -> usize {
        match self {
            Self::Banners => 0,
            Self::Centre => 1,
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Content {
    Banners(Vec<BannerKey>),
    Centre {
        history_generation: u64,
        rows: Vec<usize>,
    },
}
impl Content {
    fn role(&self) -> Role {
        match self {
            Self::Banners(_) => Role::Banners,
            Self::Centre { .. } => Role::Centre,
        }
    }
    fn valid(&self) -> bool {
        match self {
            Self::Banners(keys) => {
                !keys.is_empty()
                    && keys.len() <= super::model::MAX_BANNERS
                    && keys.iter().enumerate().all(|(i, k)| {
                        k.id > 0 && k.generation > 0 && !keys[..i].iter().any(|p| p.id == k.id)
                    })
            }
            Self::Centre { rows, .. } => {
                rows.len() <= super::model::HISTORY_LIMIT
                    && rows
                        .iter()
                        .enumerate()
                        .all(|(i, n)| *n < super::model::HISTORY_LIMIT && !rows[..i].contains(n))
            }
        }
    }
}
/// Local configured+presented frame receipt. `surface` is a host-local
/// non-reused surface incarnation, not a protocol name or PID.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Frame {
    pub pin: FramePin,
    pub surface: u64,
    pub role: Role,
    pub output: Output,
    pub width: u32,
    pub height: u32,
    pub content: Content,
}
#[derive(Default)]
pub struct Controller {
    serial: u64,
    owner: Option<Owner>,
    session: Option<(SessionStamp, SessionStatus, u64)>,
    #[cfg(all(
        feature = "dbus",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    latest_suppression: Option<SessionStamp>,
    output_revision: Option<u64>,
    output: Option<(Output, u64)>,
    pending: [Option<Frame>; 2],
    configured: [Option<Frame>; 2],
    live_surfaces: [Option<u64>; 2],
    highest_surface: u64,
}
impl Controller {
    fn clear_frames(&mut self) {
        self.pending = [None, None];
        self.configured = [None, None];
        self.live_surfaces = [None, None];
    }
    fn clear_session(&mut self) {
        self.session = None;
        self.output_revision = None;
        self.output = None;
        self.clear_frames();
    }
    fn next(&mut self) -> Option<u64> {
        match self.serial.checked_add(1) {
            Some(n) => {
                self.serial = n;
                Some(n)
            }
            None => {
                self.owner = None;
                self.clear_session();
                None
            }
        }
    }
    /// Called only by an already-authenticated new host connection.
    pub fn attach_authenticated_owner(&mut self) -> Option<Owner> {
        self.owner = None;
        self.clear_session();
        let owner = Owner(self.next()?);
        self.highest_surface = 0;
        #[cfg(all(
            feature = "dbus",
            feature = "native-frame-presentation",
            feature = "native-output-inventory"
        ))]
        {
            self.latest_suppression = None;
        }
        self.owner = Some(owner);
        Some(owner)
    }
    pub fn disconnect(&mut self, owner: Owner) -> bool {
        if self.owner != Some(owner) {
            return false;
        }
        self.owner = None;
        self.clear_session();
        true
    }
    pub fn observe_session(
        &mut self,
        owner: Owner,
        stamp: SessionStamp,
        status: SessionStatus,
    ) -> bool {
        if self.owner != Some(owner) || self.session.is_some_and(|(old, _, _)| stamp <= old) {
            return false;
        }
        // Do not lose an ordered suppressing transition if the foreground
        // service is temporarily owned by its serial worker. A change of
        // session generation also never inherits the old visible content.
        #[cfg(all(
            feature = "dbus",
            feature = "native-frame-presentation",
            feature = "native-output-inventory"
        ))]
        let suppress = status != SessionStatus::ActiveUnlocked
            || self
                .session
                .is_some_and(|(old, _, _)| old.generation != stamp.generation);
        self.clear_session();
        let Some(epoch) = self.next() else {
            return false;
        };
        self.session = Some((stamp, status, epoch));
        #[cfg(all(
            feature = "dbus",
            feature = "native-frame-presentation",
            feature = "native-output-inventory"
        ))]
        if suppress {
            self.latest_suppression = Some(stamp);
        }
        true
    }
    /// Output revisions are ordered within the exact current session stamp.
    /// Loss is a new revision with `None`; invalid fresh geometry revokes too.
    pub fn observe_output(
        &mut self,
        owner: Owner,
        session: SessionStamp,
        revision: u64,
        output: Option<Output>,
    ) -> bool {
        if self.owner != Some(owner)
            || !self.session.is_some_and(|(s, _, _)| s == session)
            || self.output_revision.is_some_and(|old| revision <= old)
        {
            return false;
        }
        self.output_revision = Some(revision);
        self.output = None;
        self.clear_frames();
        let Some(epoch) = self.next() else {
            return false;
        };
        self.output = output.filter(|o| o.valid()).map(|o| (o, epoch));
        true
    }
    pub fn admission(&self) -> Option<Admission> {
        let (_, status, session_epoch) = self.session?;
        let (_, output_epoch) = self.output?;
        if self.owner.is_none() || status != SessionStatus::ActiveUnlocked {
            return None;
        }
        Some(Admission {
            session_epoch,
            output_epoch,
        })
    }
    #[cfg(all(
        feature = "dbus",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(crate) fn observed_session(&self, owner: Owner) -> Option<(SessionStamp, SessionStatus)> {
        if self.owner != Some(owner) {
            return None;
        }
        self.session.map(|(stamp, status, _)| (stamp, status))
    }
    #[cfg(all(
        feature = "dbus",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(crate) fn suppression_stamp(&self, owner: Owner) -> Option<SessionStamp> {
        (self.owner == Some(owner))
            .then_some(self.latest_suppression)
            .flatten()
    }
    #[cfg(all(
        feature = "dbus",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(crate) fn next_surface(&self, owner: Owner, admission: Admission) -> Option<u64> {
        if !self.is_admitted_owner(owner, admission) {
            return None;
        }
        self.highest_surface.checked_add(1)
    }
    /// True only for the exact currently pending frame of the verified owner.
    pub fn is_prepared(&self, owner: Owner, frame: &Frame) -> bool {
        self.owner == Some(owner)
            && self.admission() == Some(frame.pin.admission)
            && self.pending[frame.role.index()].as_ref() == Some(frame)
    }
    pub fn is_admitted_owner(&self, owner: Owner, admission: Admission) -> bool {
        self.owner == Some(owner) && self.admission() == Some(admission)
    }
    pub fn is_current(&self, owner: Owner, frame: &Frame) -> bool {
        self.owner == Some(owner)
            && self.admission() == Some(frame.pin.admission)
            && self.configured[frame.role.index()].as_ref() == Some(frame)
    }
    pub fn selected_output(&self) -> Option<Output> {
        self.admission()?;
        self.output.map(|(o, _)| o)
    }
    /// Preparing a new frame revokes the former frame at that role immediately.
    /// A rejected request never creates an admission or admits stale callbacks.
    pub fn prepare(
        &mut self,
        admission: Admission,
        surface: u64,
        output: Output,
        width: u32,
        height: u32,
        content: Content,
    ) -> Option<Frame> {
        if self.admission() != Some(admission)
            || self.selected_output() != Some(output)
            || surface == 0
            || width == 0
            || height == 0
            || width > output.width
            || height > output.height
            || !content.valid()
        {
            return None;
        }
        let role = content.role();
        let i = role.index();
        // The authenticated host allocates increasing, non-reused local
        // surface incarnations. A frame-only withdrawal does not destroy
        // that surface. A dead/replaced incarnation can never prepare again.
        if self.live_surfaces[i] != Some(surface) {
            if surface <= self.highest_surface {
                return None;
            }
            self.highest_surface = surface;
            self.live_surfaces[i] = Some(surface);
        }
        self.configured[i] = None;
        self.pending[i] = None;
        let frame = Frame {
            pin: FramePin {
                admission,
                frame_epoch: self.next()?,
            },
            surface,
            role,
            output,
            width,
            height,
            content,
        };
        self.pending[i] = Some(frame.clone());
        Some(frame)
    }
    /// Called only after exact native configure, frame presentation and input
    /// region installation. Host must report observed role/surface/geometry/rows,
    /// not merely echo the requested values. No late ack mutates a newer frame.
    pub fn presented(&mut self, receipt: Frame) -> bool {
        let Some(i) = self
            .pending
            .iter()
            .position(|p| p.as_ref().is_some_and(|p| p.pin == receipt.pin))
        else {
            return false;
        };
        let Some(expected) = self.pending[i].take() else {
            return false;
        };
        self.configured[i] = None;
        if expected != receipt || self.admission() != Some(receipt.pin.admission) {
            return false;
        }
        self.configured[i] = Some(receipt);
        true
    }
    /// Native closure/failure of this exact frame; stale close callbacks cannot
    /// withdraw a newer presentation.
    pub fn withdraw(&mut self, pin: FramePin) -> bool {
        for i in 0..2 {
            if self.pending[i].as_ref().is_some_and(|f| f.pin == pin)
                || self.configured[i].as_ref().is_some_and(|f| f.pin == pin)
            {
                self.pending[i] = None;
                self.configured[i] = None;
                return true;
            }
        }
        false
    }
    /// A physical surface death invalidates even a newer frame on that exact
    /// incarnation. The authenticated host never reuses its surface IDs.
    pub fn surface_lost(&mut self, owner: Owner, surface: u64) -> bool {
        if self.owner != Some(owner) || surface == 0 {
            return false;
        }
        for i in 0..2 {
            if self.live_surfaces[i] == Some(surface) {
                self.live_surfaces[i] = None;
                self.pending[i] = None;
                self.configured[i] = None;
                return true;
            }
        }
        false
    }
    fn current(&self, role: Role, pin: FramePin) -> Option<&Frame> {
        if self.admission() != Some(pin.admission) {
            return None;
        }
        self.configured[role.index()]
            .as_ref()
            .filter(|f| f.pin == pin && f.role == role)
    }
    pub fn banner_visible(&self, pin: FramePin, key: BannerKey) -> bool {
        self.current(Role::Banners, pin)
            .is_some_and(|f| matches!(&f.content,Content::Banners(keys) if keys.contains(&key)))
    }
    pub fn centre_current(&self, pin: FramePin, generation: u64) -> bool {
        self.current(Role::Centre,pin).is_some_and(|f|matches!(&f.content,Content::Centre{history_generation,..} if *history_generation==generation))
    }
    pub fn centre_row_visible(&self, pin: FramePin, generation: u64, row: usize) -> bool {
        self.current(Role::Centre,pin).is_some_and(|f|matches!(&f.content,Content::Centre{history_generation,rows} if *history_generation==generation&&rows.contains(&row)))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn stamp(generation: u64, revision: u64) -> SessionStamp {
        SessionStamp {
            generation,
            revision,
        }
    }
    fn output(id: u64) -> Output {
        Output {
            identity: id,
            display: id + 10,
            x: 0,
            y: 0,
            width: 1000,
            height: 800,
            scale_milli: 1000,
            transform: 0,
        }
    }
    fn key(id: u32) -> BannerKey {
        BannerKey { id, generation: 1 }
    }
    fn active() -> (Controller, Owner, SessionStamp) {
        let mut c = Controller::default();
        let owner = c.attach_authenticated_owner().unwrap();
        let s = stamp(10, 1);
        assert!(c.observe_session(owner, s, SessionStatus::ActiveUnlocked));
        assert!(c.observe_output(owner, s, 1, Some(output(1))));
        assert!(c.admission().is_some());
        (c, owner, s)
    }
    fn banners(c: &mut Controller, surface: u64, keys: Vec<BannerKey>) -> Frame {
        let a = c.admission().unwrap();
        let o = c.selected_output().unwrap();
        c.prepare(a, surface, o, 360, 200, Content::Banners(keys))
            .unwrap()
    }
    #[test]
    fn default_unknown_and_old_owner_never_admit() {
        let mut c = Controller::default();
        assert!(c.admission().is_none());
        let a = c.attach_authenticated_owner().unwrap();
        let b = c.attach_authenticated_owner().unwrap();
        assert_ne!(a, b);
        assert!(!c.observe_session(a, stamp(100, 100), SessionStatus::ActiveUnlocked));
        assert!(!c.disconnect(a));
        assert!(c.observe_session(b, stamp(1, 1), SessionStatus::ActiveUnlocked));
        assert!(c.admission().is_none());
        assert!(!c.observe_output(a, stamp(1, 1), 1, Some(output(1))));
        assert!(c.observe_output(b, stamp(1, 1), 1, Some(output(1))));
        assert!(c.admission().is_some());
        assert!(c.disconnect(b));
        assert!(c.admission().is_none());
    }
    #[test]
    fn lock_revokes_frames_and_stale_unlock_cannot_restore() {
        let (mut c, owner, s) = active();
        let f = banners(&mut c, 1, vec![key(1)]);
        assert!(c.presented(f.clone()));
        assert!(c.banner_visible(f.pin, key(1)));
        let locked = stamp(10, 2);
        assert!(c.observe_session(owner, locked, SessionStatus::Locking));
        assert!(c.admission().is_none());
        assert!(!c.banner_visible(f.pin, key(1)));
        assert!(!c.presented(f));
        assert!(!c.observe_session(owner, s, SessionStatus::ActiveUnlocked));
        assert!(!c.observe_session(owner, locked, SessionStatus::ActiveUnlocked));
        assert!(!c.observe_output(owner, s, 100, Some(output(1))));
        assert!(c.observe_output(owner, locked, 1, Some(output(1))));
        assert!(c.admission().is_none());
        let unlocked = stamp(10, 3);
        assert!(c.observe_session(owner, unlocked, SessionStatus::ActiveUnlocked));
        assert!(c.admission().is_none());
        assert!(c.observe_output(owner, unlocked, 1, Some(output(1))));
        assert!(c.admission().is_some());
    }
    #[test]
    fn output_loss_and_malformed_fresh_snapshot_revoke_and_reject_replay() {
        let (mut c, owner, s) = active();
        let old = c.admission().unwrap();
        let frame = banners(&mut c, 1, vec![key(1)]);
        assert!(c.presented(frame.clone()));
        assert!(c.observe_output(owner, s, 2, None));
        assert!(c.admission().is_none());
        assert!(!c.banner_visible(frame.pin, key(1)));
        assert!(!c.observe_output(owner, s, 1, Some(output(1))));
        assert!(!c.observe_output(owner, s, 2, Some(output(1))));
        let mut invalid = output(2);
        invalid.width = 0;
        assert!(c.observe_output(owner, s, 3, Some(invalid)));
        assert!(c.admission().is_none());
        assert!(c.observe_output(owner, s, 4, Some(output(2))));
        assert_ne!(c.admission(), Some(old));
        assert!(!c.presented(frame));
    }
    #[test]
    fn pending_is_inert_until_exact_receipt_and_wrong_role_or_surface_revokes() {
        let (mut c, _, _) = active();
        let f = banners(&mut c, 1, vec![key(1)]);
        assert!(!c.banner_visible(f.pin, key(1)));
        let mut wrong = f.clone();
        wrong.role = Role::Centre;
        assert!(!c.presented(wrong));
        assert!(!c.presented(f.clone()));
        let f = banners(&mut c, 2, vec![key(1)]);
        let mut wrong = f.clone();
        wrong.surface = 99;
        assert!(!c.presented(wrong));
        assert!(!c.presented(f));
        let f = banners(&mut c, 3, vec![key(1)]);
        assert!(c.presented(f.clone()));
        assert!(c.banner_visible(f.pin, key(1)));
        assert!(!c.banner_visible(
            f.pin,
            BannerKey {
                id: 1,
                generation: 2
            }
        ));
    }
    #[test]
    fn stale_ack_close_and_hidden_card_after_reflow_are_inert() {
        let (mut c, _, _) = active();
        let old = banners(&mut c, 1, vec![key(1)]);
        assert!(c.presented(old.clone()));
        let new = banners(&mut c, 1, vec![key(2)]);
        assert!(!c.banner_visible(old.pin, key(1)));
        assert!(!c.presented(old.clone()));
        assert!(!c.withdraw(old.pin));
        assert!(c.presented(new.clone()));
        assert!(c.banner_visible(new.pin, key(2)));
        assert!(!c.banner_visible(new.pin, key(1)));
    }
    #[test]
    fn centre_frame_is_separate_and_history_generation_is_exact() {
        let (mut c, _, _) = active();
        let f = banners(&mut c, 1, vec![key(1)]);
        assert!(c.presented(f.clone()));
        let a = c.admission().unwrap();
        let o = c.selected_output().unwrap();
        assert!(
            c.prepare(
                a,
                1,
                o,
                404,
                600,
                Content::Centre {
                    history_generation: 9,
                    rows: vec![0, 2]
                }
            )
            .is_none()
        );
        let center = c
            .prepare(
                a,
                2,
                o,
                404,
                600,
                Content::Centre {
                    history_generation: 9,
                    rows: vec![0, 2],
                },
            )
            .unwrap();
        assert!(!c.centre_current(center.pin, 9));
        assert!(c.presented(center.clone()));
        assert!(c.centre_current(center.pin, 9));
        assert!(!c.centre_current(center.pin, 8));
        assert!(c.centre_row_visible(center.pin, 9, 2));
        assert!(!c.centre_row_visible(center.pin, 9, 1));
        assert!(!c.banner_visible(center.pin, key(1)));
        assert!(c.banner_visible(f.pin, key(1)));
        assert!(c.withdraw(center.pin));
        assert!(c.banner_visible(f.pin, key(1)));
    }
    #[test]
    fn generations_reset_only_on_new_owner_and_counter_cannot_wrap() {
        let (mut c, owner, _) = active();
        assert!(c.observe_session(owner, stamp(11, 0), SessionStatus::Inactive));
        assert!(!c.observe_session(owner, stamp(10, u64::MAX), SessionStatus::ActiveUnlocked));
        assert!(c.admission().is_none());
        c.serial = u64::MAX;
        assert!(c.attach_authenticated_owner().is_none());
        assert!(c.admission().is_none());
        assert!(c.attach_authenticated_owner().is_none());
    }
    #[test]
    fn physical_surface_loss_invalidates_current_reflow_not_recreated_surface() {
        let (mut c, owner, _) = active();
        let f = banners(&mut c, 1, vec![key(1)]);
        assert!(c.presented(f.clone()));
        let pending = banners(&mut c, 1, vec![key(2)]);
        assert!(!c.withdraw(f.pin));
        assert!(c.surface_lost(owner, 1));
        assert!(!c.presented(pending));
        let a = c.admission().unwrap();
        let o = c.selected_output().unwrap();
        assert!(
            c.prepare(a, 1, o, 360, 200, Content::Banners(vec![key(2)]))
                .is_none()
        );
        let next = banners(&mut c, 2, vec![key(3)]);
        assert!(!c.surface_lost(owner, 1));
        assert!(c.presented(next.clone()));
        assert!(c.banner_visible(next.pin, key(3)));
        assert!(c.withdraw(next.pin));
        let same = banners(&mut c, 2, vec![key(4)]);
        assert!(c.presented(same.clone()));
        assert!(c.banner_visible(same.pin, key(4)));
    }
}

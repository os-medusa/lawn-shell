// SPDX-License-Identifier: GPL-3.0-only
//! Local reducer for the shared shell's confirmed service observations.
//! Source: lawn-compositor 3b2dad0c src/shell/controlcenter/session_services.rs.
//! Its asynchronous privacy marker read and later enabled-change signals
//! must not overwrite one another out of order after extraction. This module
//! accepts only an ordered, current owner/read ticket. The trusted shared
//! host still binds real unique service owners, observes session lock, and
//! performs authorized reads. No file, bus, device or timer access here.
use super::{adapters::PrivacyDevice, state::*};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Domain {
    Network,
    Bluetooth,
    Appearance,
    NotificationSettings,
    Privacy,
    DeviceUsers,
    Media,
    Brightness,
    Audio,
    Power,
    KeyboardBrightness,
}
impl Domain {
    pub const ALL: [Self; 11] = [
        Self::Network,
        Self::Bluetooth,
        Self::Appearance,
        Self::NotificationSettings,
        Self::Privacy,
        Self::DeviceUsers,
        Self::Media,
        Self::Brightness,
        Self::Audio,
        Self::Power,
        Self::KeyboardBrightness,
    ];
    fn index(self) -> usize {
        self as usize
    }
}
/// A host-confirmed unlocked session generation, not authentication itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionPin {
    instance: u64,
    generation: u64,
}
/// Exact local observer incarnation of one actual service/client owner.
/// The host must mint a replacement on owner change/reconnect, including an
/// identical visible well-known name, and never transfer its old callbacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnerPin {
    session: SessionPin,
    domain: Domain,
    generation: u64,
}
impl OwnerPin {
    pub fn domain(self) -> Domain {
        self.domain
    }
}
#[cfg(feature = "dbus")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OwnerRevision {
    owner: OwnerPin,
    revision: u64,
}
#[cfg(feature = "dbus")]
impl OwnerRevision {
    pub(crate) fn owner(self) -> OwnerPin {
        self.owner
    }
}
/// Exact settled native backlight observation for the existing OSD aggregate.
/// It is not a role or write grant, and cannot be constructed from a level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeBrightnessStamp {
    owner: OwnerPin,
    revision: u64,
}
impl NativeBrightnessStamp {
    pub(crate) fn same_owner(self, other: Self) -> bool {
        self.owner == other.owner
    }

    #[cfg(feature = "native-backlight")]
    pub(super) fn from_revision(stamp: OwnerRevision) -> Self {
        Self {
            owner: stamp.owner,
            revision: stamp.revision,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadTicket {
    owner: OwnerPin,
    revision: u64,
}
#[cfg(feature = "dbus")]
impl ReadTicket {
    pub(super) fn owner(self) -> OwnerPin {
        self.owner
    }
}
/// Pinned source uses /var/lib/cutefish-privacy/{camera,microphone}-off.
/// A known present marker means disabled; only *verified* absence means
/// enabled. Permission/IO/owner errors are Unknown, not mistaken for absent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkerObservation {
    Present,
    VerifiedAbsent,
    Unknown,
}
impl MarkerObservation {
    fn enabled(self) -> Option<bool> {
        match self {
            Self::Present => Some(false),
            Self::VerifiedAbsent => Some(true),
            Self::Unknown => None,
        }
    }
}
/// Owned typed data supplied by exactly one existing service adapter. The
/// validated CC snapshot remains the shared projection format, not a second
/// service/client model. Only privacy marker reads and individual authenticated
/// privacy signals have different source semantics.
#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    Network(NetworkState),
    NetworkOverview(NetworkOverview),
    NetworkOverviewUnavailable,
    Bluetooth(BluetoothState),
    Appearance(bool),
    NotificationSettings(bool),
    PrivacyMarkers {
        camera: MarkerObservation,
        microphone: MarkerObservation,
    },
    PrivacyChanged {
        device: PrivacyDevice,
        enabled: bool,
    },
    DeviceUsers(Vec<DeviceUser>),
    Media(MediaState),
    Brightness(BrightnessState),
    Audio(AudioState),
    Power(PowerState),
    KeyboardBrightness(KeyboardBrightnessState),
    Unavailable(Domain),
}
impl Update {
    pub fn domain(&self) -> Domain {
        match self {
            Self::Network(_) | Self::NetworkOverview(_) | Self::NetworkOverviewUnavailable => {
                Domain::Network
            }
            Self::Bluetooth(_) => Domain::Bluetooth,
            Self::Appearance(_) => Domain::Appearance,
            Self::NotificationSettings(_) => Domain::NotificationSettings,
            Self::PrivacyMarkers { .. } | Self::PrivacyChanged { .. } => Domain::Privacy,
            Self::DeviceUsers(_) => Domain::DeviceUsers,
            Self::Media(_) => Domain::Media,
            Self::Brightness(_) => Domain::Brightness,
            Self::Audio(_) => Domain::Audio,
            Self::Power(_) => Domain::Power,
            Self::KeyboardBrightness(_) => Domain::KeyboardBrightness,
            Self::Unavailable(d) => *d,
        }
    }
    fn apply(self, state: &mut ServiceState) {
        match self {
            Self::Network(v) => {
                state.network_overview = None;
                state.network_passive = false;
                state.network = Some(v);
            }
            Self::NetworkOverview(v) => {
                state.network = None;
                state.network_passive = true;
                state.network_overview = Some(v);
            }
            Self::NetworkOverviewUnavailable => passive_unknown(state),
            Self::Bluetooth(v) => state.bluetooth = Some(v),
            Self::Appearance(v) => state.dark_mode = Some(v),
            Self::NotificationSettings(v) => state.do_not_disturb = Some(v),
            Self::PrivacyMarkers { camera, microphone } => {
                state.camera_enabled = camera.enabled();
                state.microphone_enabled = microphone.enabled();
            }
            Self::PrivacyChanged { device, enabled } => match device {
                PrivacyDevice::Camera => state.camera_enabled = Some(enabled),
                PrivacyDevice::Microphone => state.microphone_enabled = Some(enabled),
            },
            Self::DeviceUsers(v) => state.device_users = Some(v),
            Self::Media(v) => state.media = Some(v),
            Self::Brightness(v) => state.brightness = Some(v),
            Self::Audio(v) => state.audio = Some(v),
            Self::Power(v) => state.power = Some(v),
            Self::KeyboardBrightness(v) => state.keyboard = Some(v),
            Self::Unavailable(d) => clear(d, state),
        }
    }
}
fn passive_unknown(state: &mut ServiceState) {
    state.network = None;
    state.network_overview = None;
    state.network_passive = true;
}
fn clear(domain: Domain, state: &mut ServiceState) {
    match domain {
        Domain::Network => {
            // Retire values, not the read-only route provenance.
            state.network_passive = state.network_is_passive();
            state.network = None;
            state.network_overview = None;
        }
        Domain::Bluetooth => state.bluetooth = None,
        Domain::Appearance => state.dark_mode = None,
        Domain::NotificationSettings => state.do_not_disturb = None,
        Domain::Privacy => {
            state.camera_enabled = None;
            state.microphone_enabled = None;
        }
        Domain::DeviceUsers => state.device_users = None,
        Domain::Media => state.media = None,
        Domain::Brightness => state.brightness = None,
        Domain::Audio => state.audio = None,
        Domain::Power => state.power = None,
        Domain::KeyboardBrightness => state.keyboard = None,
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BookError {
    Exhausted,
    DomainMismatch,
    PrivacyOriginMismatch,
    #[cfg(feature = "native-backlight")]
    BrightnessOriginMismatch,
    Invalid(ObservationError),
}
impl std::fmt::Display for BookError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exhausted => f.write_str("Control Center observation generation exhausted"),
            Self::DomainMismatch => f.write_str("Observation domain does not match its owner"),
            Self::PrivacyOriginMismatch => {
                f.write_str("Privacy snapshot/read and signal origins differ")
            }
            #[cfg(feature = "native-backlight")]
            Self::BrightnessOriginMismatch => {
                f.write_str("Native brightness requires an exact Framework observation")
            }
            Self::Invalid(error) => write!(f, "{error}"),
        }
    }
}
impl std::error::Error for BookError {}
/// One non-clone transport read lease. It does not borrow the live book:
/// the owner/session/signal reducer can revoke it while IO is awaited.
/// Closing the bounded notification channel wakes the waiting future;
/// it never pretends to undo an already transmitted remote method.
#[cfg(feature = "dbus")]
pub(super) struct ReadLease {
    ticket: ReadTicket,
    revoked: async_channel::Receiver<()>,
}
#[cfg(feature = "dbus")]
impl ReadLease {
    pub(super) fn ticket(&self) -> ReadTicket {
        self.ticket
    }
    pub(super) fn is_current(&self) -> bool {
        !self.revoked.is_closed()
    }
    pub(super) async fn revoked(&self) {
        let _ = self.revoked.recv().await;
    }
}
/// Only the actual CC wire adapters use these affected-value identities.
#[cfg(feature = "dbus")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WriteTarget {
    Appearance,
    Privacy(PrivacyDevice),
    Brightness,
    KeyboardBrightness,
    Media,
}
#[cfg(feature = "dbus")]
impl WriteTarget {
    fn domain(self) -> Domain {
        match self {
            Self::Appearance => Domain::Appearance,
            Self::Privacy(_) => Domain::Privacy,
            Self::Brightness => Domain::Brightness,
            Self::KeyboardBrightness => Domain::KeyboardBrightness,
            Self::Media => Domain::Media,
        }
    }
    fn observed_by(self, update: &Update) -> bool {
        match (self, update) {
            (Self::Appearance, Update::Appearance(_))
            | (Self::Brightness, Update::Brightness(_))
            | (Self::KeyboardBrightness, Update::KeyboardBrightness(_))
            | (Self::Media, Update::Media(_)) => true,
            (Self::Privacy(expected), Update::PrivacyChanged { device, .. }) => expected == *device,
            (Self::Privacy(PrivacyDevice::Camera), Update::PrivacyMarkers { camera, .. }) => {
                camera.enabled().is_some()
            }
            (
                Self::Privacy(PrivacyDevice::Microphone),
                Update::PrivacyMarkers { microphone, .. },
            ) => microphone.enabled().is_some(),
            _ => false,
        }
    }
}
#[cfg(feature = "dbus")]
use crate::osd::controller::LevelLane;
/// Per-attempt local transport boundary; accepted means the legacy no-reply
/// send or native acknowledged method returned success, not physical value.
#[cfg(feature = "dbus")]
#[derive(Default)]
pub(super) struct WriteAttempt(std::sync::atomic::AtomicU8);
#[cfg(feature = "dbus")]
impl WriteAttempt {
    pub(super) fn mark_possible(&self) -> bool {
        self.0
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
    pub(super) fn possible(&self) -> bool {
        self.0.load(Ordering::Acquire) != 0
    }
    pub(super) fn mark_accepted(&self) -> bool {
        self.0
            .compare_exchange(1, 2, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
    fn accepted(&self) -> bool {
        self.0.load(Ordering::Acquire) == 2
    }
}
#[cfg(feature = "dbus")]
type ObservedWrite = (async_channel::Receiver<()>, std::sync::Arc<WriteAttempt>);
#[cfg(feature = "dbus")]
struct WriteSlot {
    target: WriteTarget,
    stamp: OwnerRevision,
    lane: Option<LevelLane>,
    inherited: bool,
    refreshed: bool,
    cancel: async_channel::Sender<()>,
    attempt: std::sync::Arc<WriteAttempt>,
}
#[cfg(feature = "dbus")]
impl WriteSlot {
    fn unobserved(&self) -> bool {
        !self.refreshed && (self.inherited || self.attempt.possible())
    }
}
#[derive(Default)]
struct Slot {
    generation: u64,
    owner: Option<OwnerPin>,
    revision: u64,
    pending: Option<ReadTicket>,
    #[cfg(feature = "dbus")]
    read_cancel: Option<async_channel::Sender<()>>,
    #[cfg(feature = "dbus")]
    write: Option<WriteSlot>,
}
impl Slot {
    fn retire_io(&mut self) {
        self.pending = None;
        #[cfg(feature = "dbus")]
        if let Some(cancel) = self.read_cancel.take() {
            cancel.close();
        }
        #[cfg(feature = "dbus")]
        if let Some(write) = &self.write {
            write.cancel.close();
        }
    }
}

// A recreated local book must not accept tokens from an earlier book in
// the same process. No service data or authentication is stored globally.
static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);
pub struct ObservationBook {
    instance: Option<u64>,
    session_generation: u64,
    session: Option<SessionPin>,
    slots: [Slot; Domain::ALL.len()],
    state: ServiceState,
    stopped: bool,
    // Select once before the first screen brightness owner of this session.
    // Losing that owner does not turn a native route into legacy fallback.
    #[cfg(feature = "native-backlight")]
    native_brightness: bool,
}
impl Default for ObservationBook {
    fn default() -> Self {
        let instance = NEXT_INSTANCE
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .ok();
        Self {
            instance,
            session_generation: 0,
            session: None,
            slots: std::array::from_fn(|_| Slot::default()),
            state: ServiceState::default(),
            stopped: instance.is_none(),
            #[cfg(feature = "native-backlight")]
            native_brightness: false,
        }
    }
}
impl ObservationBook {
    /// Host calls only at a verified new unlocked session epoch. Old owner
    /// generations/read tickets cannot cross the session boundary.
    pub fn begin_session(&mut self) -> Result<SessionPin, BookError> {
        self.reset();
        if self.stopped {
            return Err(BookError::Exhausted);
        }
        let Some(generation) = self.session_generation.checked_add(1) else {
            self.stopped = true;
            return Err(BookError::Exhausted);
        };
        self.session_generation = generation;
        let pin = SessionPin {
            instance: self.instance.ok_or(BookError::Exhausted)?,
            generation,
        };
        self.session = Some(pin);
        Ok(pin)
    }
    fn reset(&mut self) {
        self.session = None;
        #[cfg(feature = "native-backlight")]
        {
            self.native_brightness = false;
        }
        for slot in &mut self.slots {
            slot.retire_io();
        }
        self.slots = std::array::from_fn(|_| Slot::default());
        let network_passive = self.state.network_is_passive();
        self.state = ServiceState {
            network_passive,
            ..Default::default()
        };
    }
    /// Lock/session loss revokes every private display/action observation in
    /// one local transition. A delayed old-session callback cannot revoke
    /// a newer session; the root host uses the actual current session token.
    pub fn revoke_session(&mut self, session: SessionPin) -> bool {
        if self.session != Some(session) {
            return false;
        }
        self.reset();
        true
    }
    pub fn snapshot(&self) -> Option<&ServiceState> {
        self.session.map(|_| &self.state)
    }
    /// Exact current lifecycle identities. Consumers must compare these
    /// even when the current snapshot is byte-for-byte equal to old data.
    pub fn session_pin(&self) -> Option<SessionPin> {
        self.session
    }
    pub fn owner_pin(&self, domain: Domain) -> Option<OwnerPin> {
        self.session?;
        self.slots[domain.index()].owner
    }
    fn current(&self, owner: OwnerPin) -> bool {
        self.session == Some(owner.session) && self.slots[owner.domain.index()].owner == Some(owner)
    }
    #[cfg(feature = "dbus")]
    pub(crate) fn owner_is_current(&self, owner: OwnerPin) -> bool {
        self.current(owner)
    }
    #[cfg(feature = "dbus")]
    pub(crate) fn owner_revision(&self, owner: OwnerPin) -> Option<OwnerRevision> {
        let slot = &self.slots[owner.domain.index()];
        // A new pending read carries a new revision but the old observed
        // value. It cannot authorize a fresh action until the exact read or
        // newer signal settles and the UI synchronizes its new frame.
        (self.current(owner) && slot.pending.is_none()).then_some(OwnerRevision {
            owner,
            revision: slot.revision,
        })
    }
    #[cfg(feature = "dbus")]
    pub(crate) fn revision_current(&self, stamp: OwnerRevision) -> bool {
        self.owner_revision(stamp.owner) == Some(stamp)
    }
    /// Trusted host selects the passive NetworkManager route before owner
    /// lookup (including an absent daemon). This restrictive transition
    /// requires the current session and exact prior owner, or proven absence;
    /// it retires prior values/read/action ownership without making an IO
    /// request or minting a replacement owner. A stale owner/session cannot
    /// retire a replacement. Use again with no owner is idempotent.
    pub fn select_network_overview_route(
        &mut self,
        session: SessionPin,
        expected_owner: Option<OwnerPin>,
    ) -> bool {
        if self.session != Some(session) || self.owner_pin(Domain::Network) != expected_owner {
            return false;
        }
        if let Some(owner) = expected_owner
            && !self.lose_owner(owner)
        {
            return false;
        }
        passive_unknown(&mut self.state);
        true
    }
    /// Called only after the shared host has verified the corresponding
    /// actual service/client owner. Clears stale observations before the
    /// replacement owner can report anything.
    pub fn bind_owner(
        &mut self,
        session: SessionPin,
        domain: Domain,
    ) -> Result<Option<OwnerPin>, BookError> {
        #[cfg(feature = "native-backlight")]
        if domain == Domain::Brightness && self.native_brightness {
            return Ok(None);
        }
        self.bind_owner_inner(session, domain)
    }
    /// Shared host chooses a single kernel-backlight route before it
    /// creates any legacy brightness owner for this actual session. This
    /// local choice grants no system-bus, device or native input authority.
    /// It never replaces a live owner or falls back on owner loss.
    #[cfg(feature = "native-backlight")]
    pub(super) fn bind_native_brightness_owner(
        &mut self,
        session: SessionPin,
    ) -> Result<Option<OwnerPin>, BookError> {
        let slot = &self.slots[Domain::Brightness.index()];
        if self.session != Some(session)
            || slot.owner.is_some()
            || (!self.native_brightness && slot.generation != 0)
        {
            return Ok(None);
        }
        self.native_brightness = true;
        self.bind_owner_inner(session, Domain::Brightness)
    }
    #[cfg(feature = "native-backlight")]
    pub(super) fn native_brightness_owner(&self, owner: OwnerPin) -> bool {
        owner.domain == Domain::Brightness && self.current(owner) && self.native_brightness
    }
    #[cfg(all(feature = "dbus", not(feature = "native-backlight")))]
    pub(super) fn native_brightness_owner(&self, _: OwnerPin) -> bool {
        false
    }
    fn bind_owner_inner(
        &mut self,
        session: SessionPin,
        domain: Domain,
    ) -> Result<Option<OwnerPin>, BookError> {
        if self.session != Some(session) {
            return Ok(None);
        }
        let slot = &mut self.slots[domain.index()];
        slot.owner = None;
        slot.retire_io();
        clear(domain, &mut self.state);
        let Some(generation) = slot.generation.checked_add(1) else {
            return Err(BookError::Exhausted);
        };
        slot.generation = generation;
        slot.revision = 0;
        let owner = OwnerPin {
            session,
            domain,
            generation,
        };
        slot.owner = Some(owner);
        Ok(Some(owner))
    }
    pub fn lose_owner(&mut self, owner: OwnerPin) -> bool {
        if !self.current(owner) {
            return false;
        }
        let slot = &mut self.slots[owner.domain.index()];
        slot.owner = None;
        slot.retire_io();
        clear(owner.domain, &mut self.state);
        true
    }
    fn advance(&mut self, owner: OwnerPin) -> Result<u64, BookError> {
        let slot = &mut self.slots[owner.domain.index()];
        slot.retire_io();
        let Some(revision) = slot.revision.checked_add(1) else {
            self.lose_owner(owner);
            return Err(BookError::Exhausted);
        };
        slot.revision = revision;
        Ok(revision)
    }
    /// At most one outstanding read ticket per current domain; a new read,
    /// confirmed signal, or owner loss retires the earlier ticket.
    pub fn begin_read(&mut self, owner: OwnerPin) -> Result<Option<ReadTicket>, BookError> {
        if !self.current(owner) {
            return Ok(None);
        }
        let ticket = ReadTicket {
            owner,
            revision: self.advance(owner)?,
        };
        self.slots[owner.domain.index()].pending = Some(ticket);
        Ok(Some(ticket))
    }
    /// One transport start for each current local read ticket. The shared
    /// reducer retains only a cancellation sender, not the read future.
    /// The transport receives a nonclone lease; it need not borrow the live
    /// book and cannot be started for a copied ticket a second time.
    #[cfg(feature = "dbus")]
    pub(super) fn start_transport_read(&mut self, ticket: ReadTicket) -> Option<ReadLease> {
        if !self.current(ticket.owner) {
            return None;
        }
        let slot = &mut self.slots[ticket.owner.domain.index()];
        if slot.pending != Some(ticket) || slot.read_cancel.is_some() {
            return None;
        }
        let (cancel, revoked) = async_channel::bounded(1);
        slot.read_cancel = Some(cancel);
        Some(ReadLease { ticket, revoked })
    }
    /// A passive NetworkManager adapter deliberately retires any older full
    /// list before its first request. Exact ticket/one-shot transport start
    /// is required; a stale preparation cannot change route provenance.
    #[cfg(feature = "dbus")]
    pub(super) fn start_passive_network_read(&mut self, ticket: ReadTicket) -> Option<ReadLease> {
        if ticket.owner.domain != Domain::Network {
            return None;
        }
        let lease = self.start_transport_read(ticket)?;
        passive_unknown(&mut self.state);
        Some(lease)
    }
    /// Shared current observation excludes CC while either writer still
    /// owns a local grant or possibly sent an affected unobserved value.
    #[cfg(feature = "dbus")]
    pub(super) fn cc_write_ready(&self, owner: OwnerPin) -> bool {
        self.owner_revision(owner).is_some()
            && self.slots[owner.domain.index()]
                .write
                .as_ref()
                .is_none_or(|old| old.cancel.receiver_count() == 0 && !old.unobserved())
    }
    /// Only an existing reviewed CC action may mint this local endpoint.
    #[cfg(feature = "dbus")]
    pub(super) fn start_write(
        &mut self,
        owner: OwnerPin,
        target: WriteTarget,
    ) -> Option<ObservedWrite> {
        if owner.domain != target.domain() || !self.cc_write_ready(owner) {
            return None;
        }
        self.install_write(owner, target, None, false)
    }
    /// OSD's established FIFO may continue a successfully submitted local
    /// step from the same exact controller lane and service observation.
    /// Never allow a new lane, uncertain step, or CC caller to inherit it.
    #[cfg(feature = "dbus")]
    pub(super) fn osd_write_ready(&self, owner: OwnerPin, lane: LevelLane) -> bool {
        if !matches!(
            owner.domain,
            Domain::Brightness | Domain::KeyboardBrightness
        ) {
            return false;
        }
        let Some(stamp) = self.owner_revision(owner) else {
            return false;
        };
        self.slots[owner.domain.index()]
            .write
            .as_ref()
            .is_none_or(|old| {
                old.cancel.receiver_count() == 0
                    && (!old.unobserved()
                        || (!self.native_brightness_owner(owner)
                            && old.lane == Some(lane)
                            && old.stamp == stamp
                            && old.attempt.accepted()))
            })
    }
    #[cfg(feature = "dbus")]
    pub(super) fn start_osd_write(
        &mut self,
        owner: OwnerPin,
        lane: LevelLane,
    ) -> Option<ObservedWrite> {
        if !self.osd_write_ready(owner, lane) {
            return None;
        }
        let target = match owner.domain {
            Domain::Brightness => WriteTarget::Brightness,
            Domain::KeyboardBrightness => WriteTarget::KeyboardBrightness,
            _ => return None,
        };
        // Preserve outstanding cumulative effect across rapid same-lane
        // steps, including a subsequent cancelled-before-send attempt.
        let inherited = self.slots[owner.domain.index()]
            .write
            .as_ref()
            .is_some_and(WriteSlot::unobserved);
        self.install_write(owner, target, Some(lane), inherited)
    }
    #[cfg(feature = "dbus")]
    fn install_write(
        &mut self,
        owner: OwnerPin,
        target: WriteTarget,
        lane: Option<LevelLane>,
        inherited: bool,
    ) -> Option<ObservedWrite> {
        let stamp = self.owner_revision(owner)?;
        let slot = &mut self.slots[owner.domain.index()];
        let (cancel, recv) = async_channel::bounded(1);
        let attempt = std::sync::Arc::new(WriteAttempt::default());
        slot.write = Some(WriteSlot {
            target,
            stamp,
            lane,
            inherited,
            refreshed: false,
            cancel,
            attempt: attempt.clone(),
        });
        Some((recv, attempt))
    }
    /// Retire a cancelled/timed-out exact pending read as unknown. An
    /// older ticket cannot erase the replacement owner's or newer signal's
    /// observation. The host calls this when its IO future is cancelled
    /// before it can return an explicit result receipt.
    pub fn cancel_read(&mut self, ticket: ReadTicket) -> Result<bool, BookError> {
        self.finish_read(ticket, Update::Unavailable(ticket.owner.domain))
    }
    pub(super) fn ticket_current(&self, ticket: ReadTicket) -> bool {
        self.current(ticket.owner)
            && self.slots[ticket.owner.domain.index()].pending == Some(ticket)
    }
    pub fn finish_read(&mut self, ticket: ReadTicket, update: Update) -> Result<bool, BookError> {
        #[cfg(feature = "native-backlight")]
        if self.native_brightness_owner(ticket.owner) && matches!(&update, Update::Brightness(_)) {
            return Err(BookError::BrightnessOriginMismatch);
        }
        self.finish_read_inner(ticket, update)
    }
    // The native adapter has already verified this exact binding/target and
    // retains the opaque Framework observation. A guessed scalar is not a
    // native readback and cannot release the affected write.
    #[cfg(feature = "native-backlight")]
    pub(super) fn finish_native_brightness_read(
        &mut self,
        ticket: ReadTicket,
        observed: Option<&lawn_clients::brightness::BacklightObservation>,
    ) -> Result<bool, BookError> {
        if !self.native_brightness_owner(ticket.owner) {
            return Ok(false);
        }
        let update = observed.map_or(Update::Unavailable(Domain::Brightness), |actual| {
            Update::Brightness(BrightnessState {
                enabled: true,
                percent: i32::from(actual.percent()),
            })
        });
        self.finish_read_inner(ticket, update)
    }

    fn finish_read_inner(&mut self, ticket: ReadTicket, update: Update) -> Result<bool, BookError> {
        if !self.ticket_current(ticket) {
            return Ok(false);
        }
        // Consume before validation, even if an exact reply is malformed.
        self.slots[ticket.owner.domain.index()].retire_io();
        self.apply(ticket.owner.domain, update, true)?;
        Ok(true)
    }
    /// Apply an authenticated signal in the host's actual arrival order.
    /// The local revision advances even for an unchanged payload, retiring
    /// any earlier asynchronous read. The host must not reorder same-owner
    /// signals while decoding/posting them; no source clock is guessed.
    pub fn signal(&mut self, owner: OwnerPin, update: Update) -> Result<bool, BookError> {
        if !self.current(owner) {
            return Ok(false);
        }
        #[cfg(feature = "native-backlight")]
        if self.native_brightness_owner(owner) && matches!(&update, Update::Brightness(_)) {
            return Err(BookError::BrightnessOriginMismatch);
        }
        self.advance(owner)?;
        self.apply(owner.domain, update, false)?;
        Ok(true)
    }
    fn apply(&mut self, domain: Domain, update: Update, read: bool) -> Result<(), BookError> {
        if update.domain() != domain {
            clear(domain, &mut self.state);
            return Err(BookError::DomainMismatch);
        }
        if (read && matches!(update, Update::PrivacyChanged { .. }))
            || (!read && matches!(update, Update::PrivacyMarkers { .. }))
        {
            clear(domain, &mut self.state);
            return Err(BookError::PrivacyOriginMismatch);
        }
        // Current state is bounded. Move the new value into a candidate
        // rather than cloning unvalidated input; reject only this domain.
        #[cfg(feature = "dbus")]
        let refresh_write = self.slots[domain.index()].write.as_ref().is_some_and(|w| {
            w.unobserved()
                    && w.target.observed_by(&update)
                    // A fresh value after an unacknowledged native send
                    // cannot prove that the in-flight method won't apply later.
                    && (!self.owner_pin(domain).is_some_and(|owner| self.native_brightness_owner(owner))
                        || w.attempt.accepted())
        });
        let mut candidate = self.state.clone();
        update.apply(&mut candidate);
        if let Err(e) = candidate.validate() {
            clear(domain, &mut self.state);
            return Err(BookError::Invalid(e));
        }
        self.state = candidate;
        #[cfg(feature = "dbus")]
        if refresh_write && let Some(write) = &mut self.slots[domain.index()].write {
            write.refreshed = true;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::interaction::{ControlCenter, Intent};
    use super::super::projection::{ModulesStyle, Tile};
    use super::*;
    // Synthetic only; no owner identity or actual bus is fabricated.
    fn book() -> (ObservationBook, SessionPin) {
        let mut b = ObservationBook::default();
        let session = b.begin_session().unwrap();
        (b, session)
    }
    fn owner(b: &mut ObservationBook, s: SessionPin, d: Domain) -> OwnerPin {
        b.bind_owner(s, d).unwrap().unwrap()
    }
    #[test]
    fn legacy_marker_read_cannot_overwrite_newer_privacy_signal() {
        let (mut b, s) = book();
        let privacy = owner(&mut b, s, Domain::Privacy);
        assert_eq!(b.snapshot().unwrap().camera_enabled, None);
        assert_eq!(b.snapshot().unwrap().microphone_enabled, None);
        let stale = b.begin_read(privacy).unwrap().unwrap();
        assert!(
            b.signal(
                privacy,
                Update::PrivacyChanged {
                    device: PrivacyDevice::Camera,
                    enabled: false
                }
            )
            .unwrap()
        );
        assert!(
            !b.finish_read(
                stale,
                Update::PrivacyMarkers {
                    camera: MarkerObservation::VerifiedAbsent,
                    microphone: MarkerObservation::VerifiedAbsent
                }
            )
            .unwrap()
        );
        let state = b.snapshot().unwrap();
        assert_eq!(
            (state.camera_enabled, state.microphone_enabled),
            (Some(false), None)
        );
        let fresh = b.begin_read(privacy).unwrap().unwrap();
        assert!(
            b.finish_read(
                fresh,
                Update::PrivacyMarkers {
                    camera: MarkerObservation::Present,
                    microphone: MarkerObservation::Unknown
                }
            )
            .unwrap()
        );
        assert_eq!(b.snapshot().unwrap().microphone_enabled, None);
        assert!(
            b.signal(
                privacy,
                Update::PrivacyChanged {
                    device: PrivacyDevice::Microphone,
                    enabled: true
                }
            )
            .unwrap()
        );
        assert_eq!(b.snapshot().unwrap().camera_enabled, Some(false));
        assert_eq!(b.snapshot().unwrap().microphone_enabled, Some(true));
        assert!(b.lose_owner(privacy));
        assert_eq!(b.snapshot().unwrap().camera_enabled, None);
        assert_eq!(b.snapshot().unwrap().microphone_enabled, None);
    }
    #[test]
    fn owner_replacement_clears_only_its_slice_and_invalidates_old_callbacks() {
        let (mut b, s) = book();
        let a = owner(&mut b, s, Domain::Appearance);
        let dnd = owner(&mut b, s, Domain::NotificationSettings);
        assert!(b.signal(a, Update::Appearance(true)).unwrap());
        assert!(b.signal(dnd, Update::NotificationSettings(false)).unwrap());
        let stale = b.begin_read(a).unwrap().unwrap();
        let replacement = owner(&mut b, s, Domain::Appearance);
        assert_ne!(a, replacement);
        assert_eq!(b.snapshot().unwrap().dark_mode, None);
        assert_eq!(b.snapshot().unwrap().do_not_disturb, Some(false));
        assert!(!b.finish_read(stale, Update::Appearance(true)).unwrap());
        assert!(!b.signal(a, Update::Appearance(true)).unwrap());
        assert!(!b.lose_owner(a));
        let fresh = b.begin_read(replacement).unwrap().unwrap();
        assert!(b.finish_read(fresh, Update::Appearance(false)).unwrap());
        assert_eq!(b.snapshot().unwrap().dark_mode, Some(false));
    }
    #[cfg(feature = "dbus")]
    #[test]
    fn transport_read_lease_is_one_shot_and_revoked_on_every_exact_retirement() {
        let (mut b, s) = book();
        let a = owner(&mut b, s, Domain::Appearance);
        let first = b.begin_read(a).unwrap().unwrap();
        let one = b.start_transport_read(first).unwrap();
        assert!(b.start_transport_read(first).is_none());
        let second = b.begin_read(a).unwrap().unwrap();
        let two = b.start_transport_read(second).unwrap();
        assert!(!one.is_current());
        assert!(two.is_current());
        assert!(!b.cancel_read(first).unwrap());
        assert!(two.is_current());
        b.signal(a, Update::Appearance(true)).unwrap();
        assert!(!two.is_current());
        assert_eq!(b.snapshot().unwrap().dark_mode, Some(true));
        let third = b.begin_read(a).unwrap().unwrap();
        let three = b.start_transport_read(third).unwrap();
        assert!(b.cancel_read(third).unwrap());
        assert!(!three.is_current());
        let fourth = b.begin_read(a).unwrap().unwrap();
        let four = b.start_transport_read(fourth).unwrap();
        let replacement = owner(&mut b, s, Domain::Appearance);
        assert!(!four.is_current());
        assert!(!b.lose_owner(a));
        let fifth = b.begin_read(replacement).unwrap().unwrap();
        let five = b.start_transport_read(fifth).unwrap();
        assert!(b.finish_read(fifth, Update::Appearance(false)).unwrap());
        assert!(!five.is_current());
        let sixth = b.begin_read(replacement).unwrap().unwrap();
        let six = b.start_transport_read(sixth).unwrap();
        assert!(b.revoke_session(s));
        assert!(!six.is_current());
        assert!(!b.finish_read(sixth, Update::Appearance(true)).unwrap());
        futures_lite::future::block_on(six.revoked());
    }
    #[test]
    fn superseded_read_and_malformed_exact_result_are_never_replayed() {
        let (mut b, s) = book();
        let a = owner(&mut b, s, Domain::Appearance);
        let n = owner(&mut b, s, Domain::Network);
        b.signal(a, Update::Appearance(true)).unwrap();
        let stale = b.begin_read(n).unwrap().unwrap();
        let current = b.begin_read(n).unwrap().unwrap();
        assert!(
            !b.finish_read(stale, Update::Network(NetworkState::default()))
                .unwrap()
        );
        assert_eq!(
            b.finish_read(current, Update::Appearance(false)),
            Err(BookError::DomainMismatch)
        );
        assert!(
            !b.finish_read(current, Update::Network(NetworkState::default()))
                .unwrap()
        );
        assert_eq!(b.snapshot().unwrap().dark_mode, Some(true));
        let mut malformed = NetworkState::default();
        malformed.network.wireless_name = "x".repeat(MAX_TEXT_BYTES + 1);
        assert_eq!(
            b.signal(n, Update::Network(malformed)),
            Err(BookError::Invalid(ObservationError::TextLimit))
        );
        assert_eq!(b.snapshot().unwrap().network, None);
        assert_eq!(b.snapshot().unwrap().dark_mode, Some(true));
    }
    #[test]
    fn read_and_signal_privacy_origins_are_distinct() {
        let (mut b, s) = book();
        let p = owner(&mut b, s, Domain::Privacy);
        let ticket = b.begin_read(p).unwrap().unwrap();
        assert_eq!(
            b.finish_read(
                ticket,
                Update::PrivacyChanged {
                    device: PrivacyDevice::Camera,
                    enabled: true
                }
            ),
            Err(BookError::PrivacyOriginMismatch)
        );
        assert!(
            !b.finish_read(ticket, Update::Unavailable(Domain::Privacy))
                .unwrap()
        );
        assert_eq!(
            b.signal(
                p,
                Update::PrivacyMarkers {
                    camera: MarkerObservation::VerifiedAbsent,
                    microphone: MarkerObservation::VerifiedAbsent
                }
            ),
            Err(BookError::PrivacyOriginMismatch)
        );
        assert_eq!(b.snapshot().unwrap().camera_enabled, None);
        assert_eq!(b.snapshot().unwrap().microphone_enabled, None);
    }
    #[test]
    fn lock_revokes_pinned_visible_frame_and_replacement_session_does_not_reopen_it() {
        let (mut b, first) = book();
        let a = owner(&mut b, first, Domain::Appearance);
        b.signal(a, Update::Appearance(false)).unwrap();
        let pending = b.begin_read(a).unwrap().unwrap();
        let mut c = ControlCenter::default();
        c.sync_observations(&b, 0).unwrap();
        c.open_main(ModulesStyle::Grouped).unwrap();
        let pin = c.frame().unwrap().unwrap().pin;
        assert!(b.revoke_session(first));
        assert!(b.snapshot().is_none());
        c.sync_observations(&b, 1).unwrap();
        assert!(c.frame().unwrap().is_none());
        assert!(
            c.dispatch(pin, Intent::Tile(Tile::DarkMode), 1)
                .unwrap()
                .is_none()
        );
        assert!(!b.finish_read(pending, Update::Appearance(true)).unwrap());
        let current = b.begin_session().unwrap();
        let next = owner(&mut b, current, Domain::Appearance);
        assert_ne!(first, current);
        assert_ne!(a, next);
        assert!(!b.revoke_session(first));
        assert!(b.bind_owner(first, Domain::Appearance).unwrap().is_none());
        assert!(!b.signal(a, Update::Appearance(true)).unwrap());
        b.signal(next, Update::Appearance(false)).unwrap();
        c.sync_observations(&b, 2).unwrap();
        assert!(c.frame().unwrap().is_none());
        c.open_main(ModulesStyle::Grouped).unwrap();
        assert!(
            c.dispatch(pin, Intent::Tile(Tile::DarkMode), 2)
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn skipped_locked_snapshot_and_raw_override_never_preserve_old_page() {
        let (mut b, first) = book();
        let a = owner(&mut b, first, Domain::Appearance);
        b.signal(a, Update::Appearance(false)).unwrap();
        let mut c = ControlCenter::default();
        c.sync_observations(&b, 0).unwrap();
        c.open_main(ModulesStyle::Grouped).unwrap();
        let old = c.frame().unwrap().unwrap().pin;
        assert!(b.revoke_session(first));
        let second = b.begin_session().unwrap();
        let new = owner(&mut b, second, Domain::Appearance);
        b.signal(new, Update::Appearance(false)).unwrap();
        // No intermediate None snapshot reached the controller.
        c.sync_observations(&b, 1).unwrap();
        assert!(c.frame().unwrap().is_none());
        c.open_main(ModulesStyle::Grouped).unwrap();
        assert!(
            c.dispatch(old, Intent::Tile(Tile::DarkMode), 1)
                .unwrap()
                .is_none()
        );
        c.observe(b.snapshot().unwrap().clone(), 2).unwrap();
        assert!(c.frame().unwrap().is_none());
    }
    #[test]
    fn same_visible_owner_replacement_retires_pending_bluetooth_and_scan() {
        use super::super::{
            adapters::{FrameworkRequest, ServiceRequest},
            projection::Detail,
        };
        let (mut b, s) = book();
        let bt = owner(&mut b, s, Domain::Bluetooth);
        let bt_state = BluetoothState {
            available: true,
            enabled: true,
            ..Default::default()
        };
        b.signal(bt, Update::Bluetooth(bt_state.clone())).unwrap();
        let network = owner(&mut b, s, Domain::Network);
        let network_state = NetworkState {
            devices: NetworkDevices {
                wifi: true,
                ..Default::default()
            },
            network: Network {
                wireless_hw_enabled: true,
                wireless_enabled: true,
                ..Default::default()
            },
            ..Default::default()
        };
        b.signal(network, Update::Network(network_state.clone()))
            .unwrap();
        let mut c = ControlCenter::default();
        c.sync_observations(&b, 0).unwrap();
        c.open_main(ModulesStyle::Grouped).unwrap();
        let pin = c.frame().unwrap().unwrap().pin;
        c.dispatch(pin, Intent::Tile(Tile::Bluetooth), 0)
            .unwrap()
            .unwrap();
        assert_eq!(c.frame().unwrap().unwrap().pending_bluetooth, Some(false));
        let new_bt = owner(&mut b, s, Domain::Bluetooth);
        b.signal(new_bt, Update::Bluetooth(bt_state)).unwrap();
        c.sync_observations(&b, 1).unwrap();
        assert_eq!(c.frame().unwrap().unwrap().pending_bluetooth, None);
        let pin = c.frame().unwrap().unwrap().pin;
        assert_eq!(
            c.dispatch(pin, Intent::OpenDetail(Detail::Network), 2)
                .unwrap()
                .unwrap()
                .requests,
            [ServiceRequest::Framework(FrameworkRequest::RequestScan)]
        );
        let new_net = owner(&mut b, s, Domain::Network);
        b.signal(new_net, Update::Network(network_state)).unwrap();
        // Old deadline was 15_002. Fresh confirmed owner gets a fresh scan
        // and deadline 15_100, never the old schedule's request.
        assert_eq!(
            c.sync_observations(&b, 100).unwrap().requests,
            [ServiceRequest::Framework(FrameworkRequest::RequestScan)]
        );
        assert!(c.tick(15_002).unwrap().requests.is_empty());
        assert_eq!(
            c.tick(15_100).unwrap().requests,
            [ServiceRequest::Framework(FrameworkRequest::RequestScan)]
        );
    }
    #[test]
    fn fresh_book_with_identical_owner_rejects_earlier_incarnation() {
        let (mut old, s) = book();
        let old_owner = owner(&mut old, s, Domain::Appearance);
        let read = old.begin_read(old_owner).unwrap().unwrap();
        let (mut fresh, new_s) = book();
        let current = owner(&mut fresh, new_s, Domain::Appearance);
        assert_ne!(s, new_s);
        assert_ne!(old_owner, current);
        assert!(!fresh.finish_read(read, Update::Appearance(true)).unwrap());
        assert!(!fresh.signal(old_owner, Update::Appearance(true)).unwrap());
        assert!(fresh.signal(current, Update::Appearance(false)).unwrap());
    }
    #[test]
    fn generation_and_read_revision_exhaustion_fail_closed() {
        let (mut b, s) = book();
        let a = owner(&mut b, s, Domain::Appearance);
        b.signal(a, Update::Appearance(true)).unwrap();
        b.slots[Domain::Appearance.index()].revision = u64::MAX;
        assert_eq!(b.begin_read(a), Err(BookError::Exhausted));
        assert_eq!(b.snapshot().unwrap().dark_mode, None);
        assert!(!b.signal(a, Update::Appearance(true)).unwrap());
        b.slots[Domain::Appearance.index()].generation = u64::MAX;
        assert_eq!(
            b.bind_owner(s, Domain::Appearance),
            Err(BookError::Exhausted)
        );
        b.session_generation = u64::MAX;
        assert_eq!(b.begin_session(), Err(BookError::Exhausted));
        assert!(b.snapshot().is_none());
        assert_eq!(b.begin_session(), Err(BookError::Exhausted));
    }
}

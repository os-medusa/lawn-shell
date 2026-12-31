// SPDX-License-Identifier: GPL-3.0-only
//! Pure UI intent controller. The shared shell host must bind each observation
//! to its current authoritative service owner and session, serialize the calls,
//! and discard all outstanding requests on owner/session loss. No execution,
//! timer, additional bus connection, or inferred service success here.
use super::{
    adapters::{
        FrameworkRequest as F, PrivacyDevice, ServiceRequest as R, SettingsRequest,
        plan_network_activation,
    },
    projection::{Detail, MediaAction, ModulesStyle, PanelState, RowAction, Tile, ViewState},
    state::{ObservationError, ServiceState},
};

#[cfg(feature = "dbus")]
use super::{
    adapters::BoolCall,
    observations::{Domain, ObservationBook, OwnerPin, OwnerRevision},
};
use std::sync::atomic::{AtomicU64, Ordering};
static NEXT_CONTROLLER: AtomicU64 = AtomicU64::new(1);

const SCAN_MS: u64 = 15_000;
const BLUETOOTH_PENDING_MS: u64 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Main,
    Detail(Detail),
    Standalone(Detail),
}
impl Page {
    fn detail(self) -> Option<Detail> {
        match self {
            Self::Main => None,
            Self::Detail(d) | Self::Standalone(d) => Some(d),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FramePin {
    instance: u64,
    revision: u64,
    page: Page,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub pin: FramePin,
    pub page: Page,
    pub view: ViewState,
    pub detail: Option<PanelState>,
    /// A requested transition, never an observed checked state.
    pub pending_bluetooth: Option<bool>,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Intent {
    Tile(Tile),
    OpenDetail(Detail),
    Toggle(bool),
    Row(RowAction),
    Media(MediaAction),
    Brightness(i32),
    Volume(f64),
    Settings,
    Escape,
    Close,
}
#[derive(Default)]
pub struct Dispatch {
    pub requests: Vec<R>,
}
impl Dispatch {
    fn one(request: R) -> Self {
        Self {
            requests: vec![request],
        }
    }
    fn framework(request: F) -> Self {
        Self::one(R::Framework(request))
    }
}

/// Local one-shot result of a current visible bool tile. No transport or
/// authorization is contained here; the wire adapter consumes it only after
/// checking the exact current controller and shared observation owner stamp.
#[cfg(feature = "dbus")]
pub struct ReviewedBool {
    call: BoolCall,
    after: FramePin,
    owner: OwnerRevision,
}
#[cfg(feature = "dbus")]
impl ReviewedBool {
    pub(crate) fn consume(
        self,
        controller: &ControlCenter,
        book: &ObservationBook,
        binding: OwnerPin,
    ) -> Option<BoolCall> {
        controller
            .wire_current(book, binding, self.owner, self.after)
            .then_some(self.call)
    }
}
#[cfg(feature = "dbus")]
pub struct ReviewedBrightness {
    value: i32,
    after: FramePin,
    owner: OwnerRevision,
}
#[cfg(feature = "dbus")]
impl ReviewedBrightness {
    pub(super) fn consume(
        self,
        controller: &ControlCenter,
        book: &ObservationBook,
        binding: OwnerPin,
    ) -> Option<i32> {
        controller
            .wire_current(book, binding, self.owner, self.after)
            .then_some(self.value)
    }
}
#[cfg(feature = "dbus")]
pub struct ReviewedMedia {
    action: MediaAction,
    after: FramePin,
    owner: OwnerRevision,
}
#[cfg(feature = "dbus")]
impl ReviewedMedia {
    pub(super) fn consume(
        self,
        controller: &ControlCenter,
        book: &ObservationBook,
        binding: OwnerPin,
    ) -> Option<MediaAction> {
        controller
            .wire_current(book, binding, self.owner, self.after)
            .then_some(self.action)
    }
}
pub struct ControlCenter {
    instance: Option<u64>,
    observed: ServiceState,
    // An unavailable/recreated observer must not silently restore network
    // actions after this controller has used the passive route.
    network_passive_seen: bool,
    book_session: Option<super::observations::SessionPin>,
    network_owner: Option<super::observations::OwnerPin>,
    bluetooth_owner: Option<super::observations::OwnerPin>,
    #[cfg(feature = "dbus")]
    appearance_revision: Option<OwnerRevision>,
    #[cfg(feature = "dbus")]
    privacy_revision: Option<OwnerRevision>,
    #[cfg(feature = "dbus")]
    brightness_revision: Option<OwnerRevision>,
    #[cfg(feature = "dbus")]
    media_revision: Option<OwnerRevision>,
    #[cfg(feature = "dbus")]
    write_cancel: Option<async_channel::Sender<()>>,
    revision: u64,
    page: Option<Page>,
    style: ModulesStyle,
    scan_due: Option<u64>,
    bluetooth_pending: Option<(bool, u64)>,
    stopped: bool,
}
impl Default for ControlCenter {
    fn default() -> Self {
        let instance = NEXT_CONTROLLER
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .ok();
        Self {
            instance,
            observed: ServiceState::default(),
            network_passive_seen: false,
            book_session: None,
            network_owner: None,
            bluetooth_owner: None,
            #[cfg(feature = "dbus")]
            appearance_revision: None,
            #[cfg(feature = "dbus")]
            privacy_revision: None,
            #[cfg(feature = "dbus")]
            brightness_revision: None,
            #[cfg(feature = "dbus")]
            media_revision: None,
            #[cfg(feature = "dbus")]
            write_cancel: None,
            revision: 0,
            page: None,
            style: ModulesStyle::Grouped,
            scan_due: None,
            bluetooth_pending: None,
            stopped: instance.is_none(),
        }
    }
}
impl ControlCenter {
    #[cfg(feature = "dbus")]
    fn retire_write(&mut self) {
        if let Some(old) = &self.write_cancel {
            old.close();
        }
    }
    #[cfg(feature = "dbus")]
    pub(super) fn start_write(&mut self) -> Option<async_channel::Receiver<()>> {
        // Even a revoked old local grant must be consumed/dropped before
        // a new one can enter the serial foreground submission path.
        if self
            .write_cancel
            .as_ref()
            .is_some_and(|old| old.receiver_count() != 0)
        {
            return None;
        }
        let (send, recv) = async_channel::bounded(1);
        self.write_cancel = Some(send);
        Some(recv)
    }
    fn bump(&mut self) -> Result<(), ObservationError> {
        #[cfg(feature = "dbus")]
        self.retire_write();
        self.reserve_revision()
    }
    fn reserve_revision(&mut self) -> Result<(), ObservationError> {
        if self.stopped {
            return Err(ObservationError::RevisionExhausted);
        }
        let Some(next) = self.revision.checked_add(1) else {
            self.stopped = true;
            self.clear();
            return Err(ObservationError::RevisionExhausted);
        };
        self.revision = next;
        Ok(())
    }
    fn clear(&mut self) {
        self.observed = ServiceState::default();
        self.book_session = None;
        self.network_owner = None;
        self.bluetooth_owner = None;
        #[cfg(feature = "dbus")]
        {
            self.appearance_revision = None;
            self.privacy_revision = None;
            self.brightness_revision = None;
            self.media_revision = None;
        }
        self.close();
    }
    fn close(&mut self) {
        #[cfg(feature = "dbus")]
        self.retire_write();
        self.page = None;
        self.scan_due = None;
        self.bluetooth_pending = None;
    }
    /// On service owner loss or session lock, discard old observations and
    /// invalidate every retained frame even if the next snapshot is identical.
    pub fn invalidate(&mut self) -> Result<(), ObservationError> {
        self.clear();
        self.bump()
    }
    /// Current shared observer state only. Compare exact lifecycle identity,
    /// not just optional or equal visible data: the host may have revoked and
    /// reconnected between two sync calls without a sampled empty snapshot.
    pub fn sync_observations(
        &mut self,
        book: &super::observations::ObservationBook,
        now: u64,
    ) -> Result<Dispatch, ObservationError> {
        use super::observations::Domain;
        let Some(session) = book.session_pin() else {
            self.invalidate()?;
            return Ok(Dispatch::default());
        };
        let Some(state) = book.snapshot() else {
            self.invalidate()?;
            return Ok(Dispatch::default());
        };
        let network = book.owner_pin(Domain::Network);
        let bluetooth = book.owner_pin(Domain::Bluetooth);
        if self.book_session != Some(session) {
            self.invalidate()?;
            self.book_session = Some(session);
        } else {
            if self.network_owner != network {
                // Old scheduled scan belongs to the retired owner. If a
                // fresh confirmed enabled owner now exists and this page is
                // still shown, observe_state starts a NEW scan interval.
                self.scan_due = None;
                self.observed.network = None;
                self.observed.network_overview = None;
            }
            if self.bluetooth_owner != bluetooth {
                self.bluetooth_pending = None;
                self.observed.bluetooth = None;
            }
        }
        self.network_owner = network;
        self.bluetooth_owner = bluetooth;
        #[cfg(feature = "dbus")]
        {
            self.appearance_revision = book
                .owner_pin(Domain::Appearance)
                .and_then(|owner| book.owner_revision(owner));
            self.privacy_revision = book
                .owner_pin(Domain::Privacy)
                .and_then(|owner| book.owner_revision(owner));
            self.brightness_revision = book
                .owner_pin(Domain::Brightness)
                .and_then(|owner| book.owner_revision(owner));
            self.media_revision = book
                .owner_pin(Domain::Media)
                .and_then(|owner| book.owner_revision(owner));
        }
        self.observe_state(state.clone(), now)
    }
    /// Raw local snapshots remain usable by detached model fixtures, but
    /// replacing a bound observer with an unscoped snapshot retires its
    /// previous page, pending controls and lifecycle.
    pub fn observe(
        &mut self,
        mut state: ServiceState,
        now: u64,
    ) -> Result<Dispatch, ObservationError> {
        if self.book_session.is_some() {
            self.invalidate()?;
        }
        if self.network_passive_seen && state.network.is_some() {
            // An unscoped local snapshot is not the independently trusted
            // full owner observation required to restore network controls.
            if let Err(error) = state.validate() {
                self.invalidate()?;
                return Err(error);
            }
            state.network = None;
            state.network_passive = true;
        }
        self.observe_state(state, now)
    }
    fn observe_state(
        &mut self,
        state: ServiceState,
        now: u64,
    ) -> Result<Dispatch, ObservationError> {
        if let Err(e) = state.validate() {
            self.invalidate()?;
            return Err(e);
        }
        self.bump()?;
        let was_scanning = self.scan_eligible();
        if state.network_is_passive() {
            self.network_passive_seen = true;
        } else if state.network.is_some() {
            // Only a validated full source state may restore this route.
            self.network_passive_seen = false;
        }
        self.observed = state;
        if let Some((target, deadline)) = self.bluetooth_pending
            && (now >= deadline
                || self
                    .observed
                    .bluetooth
                    .as_ref()
                    .is_none_or(|b| !b.available || b.read_only || b.enabled == target))
        {
            self.bluetooth_pending = None;
        }
        if self.scan_eligible() {
            if !was_scanning {
                return Ok(self.scan(now));
            }
        } else {
            self.scan_due = None;
        }
        Ok(Dispatch::default())
    }
    pub fn open_main(&mut self, style: ModulesStyle) -> Result<(), ObservationError> {
        self.bump()?;
        self.close();
        self.style = style;
        self.page = Some(Page::Main);
        Ok(())
    }
    pub fn open_standalone(
        &mut self,
        detail: Detail,
        now: u64,
    ) -> Result<Dispatch, ObservationError> {
        self.bump()?;
        self.close();
        self.page = Some(Page::Standalone(detail));
        Ok(self.scan_if_eligible(now))
    }
    fn scan_eligible(&self) -> bool {
        self.page.and_then(Page::detail) == Some(Detail::Network)
            && self
                .observed
                .network
                .as_ref()
                .is_some_and(|n| n.network.wireless_hw_enabled && n.network.wireless_enabled)
    }
    fn scan(&mut self, now: u64) -> Dispatch {
        // A suspended timer never catches up with a burst of requests.
        self.scan_due = now.checked_add(SCAN_MS);
        Dispatch::framework(F::RequestScan)
    }
    fn scan_if_eligible(&mut self, now: u64) -> Dispatch {
        if self.scan_eligible() {
            self.scan(now)
        } else {
            self.scan_due = None;
            Dispatch::default()
        }
    }
    pub fn tick(&mut self, now: u64) -> Result<Dispatch, ObservationError> {
        if self
            .bluetooth_pending
            .is_some_and(|(_, deadline)| now >= deadline)
        {
            self.bump()?;
            self.bluetooth_pending = None;
        }
        if self.scan_due.is_some_and(|deadline| now >= deadline) && self.scan_eligible() {
            return Ok(self.scan(now));
        }
        Ok(Dispatch::default())
    }
    pub fn style(&self) -> ModulesStyle {
        self.style
    }
    pub fn frame(&self) -> Result<Option<Frame>, ObservationError> {
        let Some(page) = self.page else {
            return Ok(None);
        };
        // Route provenance may outlive a recreated observation book. It
        // affects this unavailable projection only, not observed values or
        // exact snapshot equality used by other typed wire review gates.
        let projection_state = if self.network_passive_seen
            && self.observed.network.is_none()
            && !self.observed.network_is_passive()
        {
            std::borrow::Cow::Owned(ServiceState {
                network_passive: true,
                ..self.observed.clone()
            })
        } else {
            std::borrow::Cow::Borrowed(&self.observed)
        };
        Ok(Some(Frame {
            pin: FramePin {
                instance: self.instance.ok_or(ObservationError::RevisionExhausted)?,
                revision: self.revision,
                page,
            },
            page,
            view: ViewState::from_state(&projection_state, self.style)?,
            detail: page
                .detail()
                .map(|d| PanelState::from_state(d, &projection_state))
                .transpose()?,
            pending_bluetooth: self.bluetooth_pending.map(|(target, _)| target),
        }))
    }
    fn bluetooth(&mut self, value: bool, now: u64) -> Option<Dispatch> {
        let b = self.observed.bluetooth.as_ref()?;
        if !b.available || b.read_only || b.enabled == value || self.bluetooth_pending.is_some() {
            return None;
        }
        self.bluetooth_pending = Some((value, now.checked_add(BLUETOOTH_PENDING_MS)?));
        Some(Dispatch::framework(F::SetBluetoothEnabled(value)))
    }
    fn wireless(&self, value: bool) -> Option<Dispatch> {
        let n = &self.observed.network.as_ref()?.network;
        (n.wireless_hw_enabled && n.wireless_enabled != value)
            .then(|| Dispatch::framework(F::EnableWireless(value)))
    }
    /// Only exact current visible frame actions; stale callbacks and disabled
    /// or absent targets must not reach any existing service client.
    pub fn dispatch(
        &mut self,
        pin: FramePin,
        intent: Intent,
        now: u64,
    ) -> Result<Option<Dispatch>, ObservationError> {
        if self.page != Some(pin.page)
            || self.revision != pin.revision
            || self.instance != Some(pin.instance)
            || self.stopped
        {
            return Ok(None);
        }
        let Some(frame) = self.frame()? else {
            return Ok(None);
        };
        // Reserve the new revision before mutating/publishing a request;
        // exhausting a revision cannot leave a stale frame actionable.
        // A rejected local intent does not retire a live write: no resulting
        // frame or request is published during this synchronous decision.
        self.reserve_revision()?;
        let result = match intent {
            Intent::Close => {
                self.close();
                Some(Dispatch::default())
            }
            Intent::Escape => {
                if matches!(pin.page, Page::Detail(_)) {
                    self.page = Some(Page::Main);
                    self.scan_due = None;
                } else {
                    self.close();
                }
                Some(Dispatch::default())
            }
            Intent::OpenDetail(d) if pin.page == Page::Main => {
                let visible = match d {
                    Detail::Network => frame.view.card(Tile::Wireless).is_some(),
                    Detail::Ethernet => frame.view.card(Tile::Ethernet).is_some(),
                    Detail::Bluetooth => frame.view.card(Tile::Bluetooth).is_some(),
                    Detail::Volume => frame.view.sound.is_some(),
                    Detail::Battery => false,
                };
                if visible {
                    self.page = Some(Page::Detail(d));
                    Some(self.scan_if_eligible(now))
                } else {
                    None
                }
            }
            Intent::Tile(tile) if pin.page == Page::Main => {
                match frame
                    .view
                    .card(tile)
                    .filter(|c| c.enabled)
                    .and_then(|c| c.checked)
                {
                    Some(value) => match tile {
                        Tile::Wireless => self.wireless(!value),
                        Tile::Bluetooth => self.bluetooth(!value, now),
                        Tile::DarkMode => Some(Dispatch::one(R::SetDarkMode(!value))),
                        Tile::DoNotDisturb => Some(Dispatch::one(R::SetDoNotDisturb(!value))),
                        Tile::Camera => Some(Dispatch::one(R::SetPrivacy {
                            device: PrivacyDevice::Camera,
                            enabled: !value,
                        })),
                        Tile::Microphone => Some(Dispatch::one(R::SetPrivacy {
                            device: PrivacyDevice::Microphone,
                            enabled: !value,
                        })),
                        Tile::Ethernet => {
                            self.page = Some(Page::Detail(Detail::Ethernet));
                            Some(Dispatch::default())
                        }
                    },
                    None => None,
                }
            }
            Intent::Toggle(value) => {
                if frame
                    .detail
                    .as_ref()
                    .and_then(|d| d.switch)
                    .is_some_and(|(enabled, checked)| enabled && checked != value)
                {
                    match pin.page.detail() {
                        Some(Detail::Network) => self.wireless(value),
                        Some(Detail::Bluetooth) => self.bluetooth(value, now),
                        _ => None,
                    }
                } else {
                    None
                }
            }
            Intent::Row(action) => {
                if frame.detail.as_ref().is_some_and(|d| {
                    d.body_visible && d.rows.iter().any(|row| row.enabled && row.action == action)
                }) {
                    self.row(action)
                } else {
                    None
                }
            }
            Intent::Media(action) if pin.page == Page::Main && frame.view.media.allows(action) => {
                Some(Dispatch::framework(F::Media(action)))
            }
            Intent::Brightness(value)
                if pin.page == Page::Main
                    && frame.view.brightness.is_some()
                    && (1..=100).contains(&value) =>
            {
                Some(Dispatch::framework(F::SetBrightness(value)))
            }
            Intent::Volume(value)
                if (pin.page == Page::Main || pin.page.detail() == Some(Detail::Volume))
                    && frame.view.sound.is_some()
                    && value.is_finite()
                    && (0.0..=1.0).contains(&value) =>
            {
                let value = (value * 100.0).round() / 100.0;
                Some(Dispatch {
                    requests: vec![
                        R::Framework(F::SetVolume(value)),
                        R::Framework(F::SetMuted(value == 0.0)),
                    ],
                })
            }
            Intent::Settings if frame.detail.as_ref().is_some_and(|d| d.settings_available) => {
                pin.page.detail().map(|d| {
                    self.close();
                    Dispatch::one(R::Settings(SettingsRequest::page(d)))
                })
            }
            _ => None,
        };
        // Rejected actions cannot mutate any state and need not invalidate
        // other still-visible callbacks. Accepted actions get a new frame.
        if result.is_none() {
            self.revision = pin.revision;
        }
        #[cfg(feature = "dbus")]
        if result.is_some() {
            self.retire_write();
        }
        Ok(result)
    }
    #[cfg(feature = "dbus")]
    fn wire_current(
        &self,
        book: &ObservationBook,
        binding: OwnerPin,
        stamp: OwnerRevision,
        after: FramePin,
    ) -> bool {
        binding == stamp.owner()
            && book.revision_current(stamp)
            && self.book_session == book.session_pin()
            && self.wire_revision(binding.domain()) == Some(stamp)
            && book.snapshot() == Some(&self.observed)
            && self.instance == Some(after.instance)
            && self.revision == after.revision
            && self.page == Some(after.page)
            && !self.stopped
    }
    #[cfg(feature = "dbus")]
    fn wire_revision(&self, domain: Domain) -> Option<OwnerRevision> {
        match domain {
            Domain::Appearance => self.appearance_revision,
            Domain::Privacy => self.privacy_revision,
            Domain::Brightness => self.brightness_revision,
            Domain::Media => self.media_revision,
            _ => None,
        }
    }
    /// Appearance and privacy source methods are the only bool D-Bus calls
    /// supported by the separate typed wire seam. Exact observed owner,
    /// current native UI pin (host responsibility), and one explicit local
    /// tile activation are required. Raw ServiceRequest is never a wire token.
    #[cfg(feature = "dbus")]
    pub fn review_bool(
        &mut self,
        book: &ObservationBook,
        owner: OwnerPin,
        pin: FramePin,
        tile: Tile,
        now: u64,
    ) -> Result<Option<ReviewedBool>, ObservationError> {
        let domain = match tile {
            Tile::DarkMode => Domain::Appearance,
            Tile::Camera | Tile::Microphone => Domain::Privacy,
            _ => return Ok(None),
        };
        if owner.domain() != domain
            || self.book_session != book.session_pin()
            || book.snapshot() != Some(&self.observed)
        {
            return Ok(None);
        }
        let Some(stamp) = book.owner_revision(owner) else {
            return Ok(None);
        };
        // A byte-for-byte identical new service owner or newer signal/read
        // revision cannot make an earlier painted frame an action against
        // the replacement owner. Require the exact synchronized revision.
        if self.wire_revision(domain) != Some(stamp) {
            return Ok(None);
        }
        let Some(dispatch) = self.dispatch(pin, Intent::Tile(tile), now)? else {
            return Ok(None);
        };
        let [request] = dispatch.requests.as_slice() else {
            return Ok(None);
        };
        let Some(call) = request.bool_call() else {
            return Ok(None);
        };
        let after = FramePin {
            instance: self.instance.ok_or(ObservationError::RevisionExhausted)?,
            revision: self.revision,
            page: self.page.ok_or(ObservationError::InvalidIdentity)?,
        };
        Ok(Some(ReviewedBool {
            call,
            after,
            owner: stamp,
        }))
    }
    /// Source CC Display slider is 1..=100; OSD has a distinct zero-capable
    /// level owner. This token is only the explicitly current visible CC
    /// slider intent, not a generic raw brightness authority.
    #[cfg(feature = "dbus")]
    pub fn review_brightness(
        &mut self,
        book: &ObservationBook,
        owner: OwnerPin,
        pin: FramePin,
        value: i32,
        now: u64,
    ) -> Result<Option<ReviewedBrightness>, ObservationError> {
        if owner.domain() != Domain::Brightness
            || self.book_session != book.session_pin()
            || book.snapshot() != Some(&self.observed)
        {
            return Ok(None);
        }
        let Some(stamp) = book.owner_revision(owner) else {
            return Ok(None);
        };
        if self.wire_revision(Domain::Brightness) != Some(stamp) {
            return Ok(None);
        }
        let Some(dispatch) = self.dispatch(pin, Intent::Brightness(value), now)? else {
            return Ok(None);
        };
        let [R::Framework(F::SetBrightness(value))] = dispatch.requests.as_slice() else {
            return Ok(None);
        };
        let after = FramePin {
            instance: self.instance.ok_or(ObservationError::RevisionExhausted)?,
            revision: self.revision,
            page: self.page.ok_or(ObservationError::InvalidIdentity)?,
        };
        Ok(Some(ReviewedBrightness {
            value: *value,
            after,
            owner: stamp,
        }))
    }
    /// Only the source's four visible transport buttons for the exact
    /// current player. No arbitrary MPRIS method or player-name selection.
    #[cfg(feature = "dbus")]
    pub fn review_media(
        &mut self,
        book: &ObservationBook,
        owner: OwnerPin,
        pin: FramePin,
        action: MediaAction,
        now: u64,
    ) -> Result<Option<ReviewedMedia>, ObservationError> {
        if owner.domain() != Domain::Media
            || self.book_session != book.session_pin()
            || book.snapshot() != Some(&self.observed)
        {
            return Ok(None);
        }
        let Some(stamp) = book.owner_revision(owner) else {
            return Ok(None);
        };
        if self.wire_revision(Domain::Media) != Some(stamp) {
            return Ok(None);
        }
        let Some(dispatch) = self.dispatch(pin, Intent::Media(action), now)? else {
            return Ok(None);
        };
        let [R::Framework(F::Media(action))] = dispatch.requests.as_slice() else {
            return Ok(None);
        };
        let after = FramePin {
            instance: self.instance.ok_or(ObservationError::RevisionExhausted)?,
            revision: self.revision,
            page: self.page.ok_or(ObservationError::InvalidIdentity)?,
        };
        Ok(Some(ReviewedMedia {
            action: *action,
            after,
            owner: stamp,
        }))
    }
    fn row(&mut self, action: RowAction) -> Option<Dispatch> {
        match action {
            RowAction::StopHotspot => Some(Dispatch::framework(F::StopHotspot)),
            RowAction::Network(key) => {
                let network = self
                    .observed
                    .network
                    .as_ref()?
                    .networks
                    .iter()
                    .find(|n| n.key == key)?;
                let plan = plan_network_activation(network)?;
                if plan.close_panel {
                    self.close();
                }
                Some(Dispatch::framework(plan.request))
            }
            RowAction::Bluetooth(path) => {
                let state = self.observed.bluetooth.as_ref()?;
                if state.read_only {
                    return None;
                }
                let d = state.devices.iter().find(|d| d.path == path)?;
                Some(Dispatch::framework(F::SetBluetoothDeviceConnected {
                    path,
                    connected: !d.connected,
                }))
            }
            RowAction::AudioOutput(id) => Some(Dispatch::framework(F::SetDefaultOutput(id))),
            RowAction::PowerProfile(profile) => {
                Some(Dispatch::framework(F::SetPowerProfile(profile)))
            }
        }
    }
}

#[cfg(test)]
mod revision_tests {
    use super::*;

    #[test]
    fn exhausted_revision_still_withdraws_page_and_live_write() {
        let mut c = ControlCenter::default();
        c.open_main(ModulesStyle::Grouped).unwrap();
        c.revision = u64::MAX;
        #[cfg(feature = "dbus")]
        let lease = c.start_write().unwrap();
        let pin = c.frame().unwrap().unwrap().pin;
        // Even an otherwise rejected intent cannot roll back exhaustion.
        assert!(matches!(
            c.dispatch(pin, Intent::Toggle(true), 0),
            Err(ObservationError::RevisionExhausted)
        ));
        assert!(c.frame().unwrap().is_none());
        assert!(c.stopped);
        #[cfg(feature = "dbus")]
        assert!(lease.is_closed());
    }
}

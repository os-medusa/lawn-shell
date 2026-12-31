// SPDX-License-Identifier: GPL-3.0-only
// Source-derived portions: Copyright 2026 Reion Wong <reionwong@gmail.com>
// Original BSD terms: LICENSES/Cutefish-BSD-3-Clause.txt.
//! Bounded coherent service observations (control_center_services.rs and
//! session_services.rs, compositor 3b2dad0c). Unknown is not an observed off,
//! disconnected or safe state. The host supplies ordered authoritative reads;
//! this module never infers a successful service reply.
use std::{collections::BTreeSet, fmt};

pub const MAX_ROWS: usize = 128;
pub const MAX_TEXT_BYTES: usize = 1024;
pub const MAX_PATH_BYTES: usize = 1024;
pub const MAX_SNAPSHOT_BYTES: usize = 128 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ethernet {
    #[default]
    NoCarrier,
    Disconnected,
    Disconnecting,
    Connecting,
    Connected,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetworkDevices {
    pub wifi: bool,
    pub ethernet: Ethernet,
    pub ipv4: String,
    pub ipv6: String,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WirelessState {
    Activating,
    Activated,
    Deactivating,
    #[default]
    Deactivated,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Security {
    #[default]
    None,
    Unknown,
    Password,
    Enterprise,
    Other,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WirelessNetwork {
    pub key: String,
    pub name: String,
    pub icon: String,
    pub state: WirelessState,
    pub security: Security,
    pub connection_path: String,
    pub device_path: String,
    pub specific_path: String,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Network {
    pub wireless_hw_enabled: bool,
    pub wireless_enabled: bool,
    pub hotspot_active: bool,
    pub wireless_name: String,
    pub wireless_icon: String,
    pub wired: bool,
}
/// The manager-only read projection deliberately cannot represent rows,
/// device presence, a carrier, addresses, AP names, a hotspot or actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManagerState {
    Unknown,
    Disabled,
    Disconnected,
    Disconnecting,
    Connecting,
    Local,
    Site,
    Global,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManagerConnectivity {
    Unknown,
    None,
    Portal,
    Limited,
    Full,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrimaryKind {
    Unreported,
    Wifi,
    Ethernet,
    Other,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetworkOverview {
    pub state: ManagerState,
    pub last_connectivity: ManagerConnectivity,
    /// RF-kill switch, not evidence of a present Wi-Fi adapter.
    pub wireless_hardware_enabled: bool,
    pub wireless_enabled: bool,
    /// Daemon's broad primary connection type; never a name/ID/address.
    pub primary_kind: PrimaryKind,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetworkState {
    pub devices: NetworkDevices,
    pub network: Network,
    pub hotspot_name: String,
    pub networks: Vec<WirelessNetwork>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BluetoothDevice {
    pub path: String,
    pub name: String,
    pub icon: String,
    pub connected: bool,
    pub busy: bool,
    pub battery_percentage: i32,
}
impl Default for BluetoothDevice {
    fn default() -> Self {
        Self {
            path: String::new(),
            name: String::new(),
            icon: String::new(),
            connected: false,
            busy: false,
            battery_percentage: -1,
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BluetoothState {
    pub available: bool,
    pub enabled: bool,
    /// A passive BlueZ observation carries no pairing/power/connect owner.
    /// Keep the actual values visible without authorizing any controls.
    pub read_only: bool,
    pub devices: Vec<BluetoothDevice>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioOutput {
    pub id: u32,
    pub name: String,
    pub is_default: bool,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioState {
    pub has_sink: bool,
    pub volume: f64,
    pub muted: bool,
    pub outputs: Vec<AudioOutput>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaState {
    pub has_player: bool,
    pub playing: bool,
    pub title: String,
    pub identity: String,
    pub artist: String,
    /// Untrusted media metadata only. Never open a path or URL from here.
    pub art_url: String,
    pub can_control: bool,
    pub can_go_previous: bool,
    pub can_go_next: bool,
    pub can_play: bool,
    pub can_pause: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceUser {
    pub name: String,
    pub icon: String,
    pub camera: bool,
    pub microphone: bool,
    pub system_audio: bool,
}
/// Source UPower keyboard backlight observation for the shared OSD owner.
/// Never a CC screen-brightness percentage or guessed firmware value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyboardBrightnessState {
    pub value: i32,
    pub maximum: i32,
}
impl KeyboardBrightnessState {
    pub fn valid(self) -> bool {
        self.maximum > 0 && (0..=self.maximum).contains(&self.value)
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BrightnessState {
    pub enabled: bool,
    pub percent: i32,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PowerState {
    pub charge_percent: i32,
    pub on_battery: bool,
    pub battery_status: String,
    pub power_profiles: Vec<String>,
    pub power_profile: String,
}
/// Each optional field is an independent *observed* owner snapshot. A missing
/// owner/reply is None, rather than manufacturing the source's startup defaults.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ServiceState {
    pub network: Option<NetworkState>,
    pub network_overview: Option<NetworkOverview>,
    /// Route provenance only, not an observation. Once the shared owner
    /// uses the passive manager path, missing values remain read-only
    /// until a validated independently trusted full network state arrives.
    pub network_passive: bool,
    pub bluetooth: Option<BluetoothState>,
    pub dark_mode: Option<bool>,
    pub do_not_disturb: Option<bool>,
    pub camera_enabled: Option<bool>,
    pub microphone_enabled: Option<bool>,
    pub device_users: Option<Vec<DeviceUser>>,
    pub media: Option<MediaState>,
    pub brightness: Option<BrightnessState>,
    pub keyboard: Option<KeyboardBrightnessState>,
    pub audio: Option<AudioState>,
    pub power: Option<PowerState>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObservationError {
    TooManyRows,
    TextLimit,
    InvalidIdentity,
    DuplicateIdentity,
    InvalidLevel,
    RevisionExhausted,
}
impl fmt::Display for ObservationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooManyRows => "Control Center row limit exceeded",
            Self::TextLimit => "Control Center observation exceeds text limit",
            Self::InvalidIdentity => "Invalid Control Center service identity",
            Self::DuplicateIdentity => "Ambiguous Control Center service identity",
            Self::InvalidLevel => "Invalid Control Center service level",
            Self::RevisionExhausted => "Control Center revision exhausted",
        })
    }
}
impl std::error::Error for ObservationError {}

pub fn object_path(path: &str) -> bool {
    path.len() <= MAX_PATH_BYTES
        && (path == "/"
            || path.strip_prefix('/').is_some_and(|parts| {
                parts.split('/').all(|part| {
                    !part.is_empty() && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                })
            }))
}
fn real_path(path: &str) -> bool {
    path != "/" && object_path(path)
}
struct Budget(usize);
impl Budget {
    fn text(&mut self, text: &str, limit: usize) -> Result<(), ObservationError> {
        if text.len() > limit || text.contains('\0') {
            return Err(ObservationError::TextLimit);
        }
        self.0 = self
            .0
            .checked_add(text.len())
            .filter(|n| *n <= MAX_SNAPSHOT_BYTES)
            .ok_or(ObservationError::TextLimit)?;
        Ok(())
    }
    fn rows(&self, len: usize) -> Result<(), ObservationError> {
        if len > MAX_ROWS {
            Err(ObservationError::TooManyRows)
        } else {
            Ok(())
        }
    }
    fn path(&mut self, path: &str, optional: bool) -> Result<(), ObservationError> {
        self.text(path, MAX_PATH_BYTES)?;
        if (optional && path.is_empty()) || real_path(path) {
            Ok(())
        } else {
            Err(ObservationError::InvalidIdentity)
        }
    }
}
impl ServiceState {
    pub fn network_is_passive(&self) -> bool {
        self.network_passive || self.network_overview.is_some()
    }
    /// Bound before exposing any row to presentation or action selection. Never
    /// truncate an identity; duplicate targets are rejected as ambiguous.
    pub fn validate(&self) -> Result<(), ObservationError> {
        let mut b = Budget(0);
        if self.network.is_some() && self.network_is_passive() {
            // One domain, one trusted owner projection. Never combine
            // partial manager facts with earlier actionable network rows.
            return Err(ObservationError::DuplicateIdentity);
        }
        if let Some(s) = &self.network {
            for text in [
                &s.devices.ipv4,
                &s.devices.ipv6,
                &s.network.wireless_name,
                &s.network.wireless_icon,
                &s.hotspot_name,
            ] {
                b.text(text, MAX_TEXT_BYTES)?;
            }
            b.rows(s.networks.len())?;
            let mut keys = BTreeSet::new();
            for n in &s.networks {
                for text in [&n.key, &n.name, &n.icon] {
                    b.text(text, MAX_TEXT_BYTES)?;
                }
                if n.key.is_empty() {
                    return Err(ObservationError::InvalidIdentity);
                }
                if !keys.insert(n.key.as_str()) {
                    return Err(ObservationError::DuplicateIdentity);
                }
                b.path(&n.connection_path, true)?;
                b.path(&n.device_path, true)?;
                // Known saved connections may specify the standard no-AP
                // root object. Join/scan of a new AP later requires its real
                // object path; a missing device cannot authorize an action.
                b.text(&n.specific_path, MAX_PATH_BYTES)?;
                if !n.specific_path.is_empty() && !object_path(&n.specific_path) {
                    return Err(ObservationError::InvalidIdentity);
                }
            }
        }
        if let Some(s) = &self.bluetooth {
            b.rows(s.devices.len())?;
            let mut paths = BTreeSet::new();
            for d in &s.devices {
                b.path(&d.path, false)?;
                if !paths.insert(d.path.as_str()) {
                    return Err(ObservationError::DuplicateIdentity);
                }
                b.text(&d.name, MAX_TEXT_BYTES)?;
                b.text(&d.icon, MAX_TEXT_BYTES)?;
                if !(-1..=100).contains(&d.battery_percentage) {
                    return Err(ObservationError::InvalidLevel);
                }
            }
        }
        if let Some(users) = &self.device_users {
            b.rows(users.len())?;
            for u in users {
                b.text(&u.name, MAX_TEXT_BYTES)?;
                b.text(&u.icon, MAX_TEXT_BYTES)?;
            }
        }
        if let Some(m) = &self.media {
            for text in [&m.title, &m.identity, &m.artist, &m.art_url] {
                b.text(text, MAX_TEXT_BYTES)?;
            }
        }
        if let Some(s) = self.brightness
            && !(0..=100).contains(&s.percent)
        {
            return Err(ObservationError::InvalidLevel);
        }
        if self.keyboard.is_some_and(|level| !level.valid()) {
            return Err(ObservationError::InvalidLevel);
        }
        if let Some(s) = &self.audio {
            // PipeWire observations may be amplified above 100%, but never
            // produce out-of-range slider writes. Retain finite nonnegative
            // readings bounded generously for display and clamp projection.
            if !s.volume.is_finite() || !(0.0..=10.0).contains(&s.volume) {
                return Err(ObservationError::InvalidLevel);
            }
            b.rows(s.outputs.len())?;
            let mut ids = BTreeSet::new();
            let mut defaults = 0;
            for o in &s.outputs {
                b.text(&o.name, MAX_TEXT_BYTES)?;
                if !ids.insert(o.id) {
                    return Err(ObservationError::DuplicateIdentity);
                }
                defaults += usize::from(o.is_default);
            }
            if defaults > 1 {
                return Err(ObservationError::DuplicateIdentity);
            }
        }
        if let Some(s) = &self.power {
            if !(0..=100).contains(&s.charge_percent) {
                return Err(ObservationError::InvalidLevel);
            }
            b.text(&s.battery_status, MAX_TEXT_BYTES)?;
            b.text(&s.power_profile, MAX_TEXT_BYTES)?;
            b.rows(s.power_profiles.len())?;
            let mut ids = BTreeSet::new();
            for id in &s.power_profiles {
                b.text(id, MAX_TEXT_BYTES)?;
                if id.is_empty() {
                    return Err(ObservationError::InvalidIdentity);
                }
                if !ids.insert(id.as_str()) {
                    return Err(ObservationError::DuplicateIdentity);
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetworkDevice {
    pub is_wifi: bool,
    pub is_ethernet: bool,
    pub carrier: bool,
    pub state: u32,
    pub ipv4: Vec<String>,
    pub ipv6: Vec<String>,
}
/// Source NetworkManager device aggregation, including order/priority of the
/// first highest-priority carrier-backed Ethernet device. Unknown readiness is
/// represented by None instead of a fabricated disconnected observation.
pub fn network_devices(
    ready: bool,
    devices: &[NetworkDevice],
) -> Result<Option<NetworkDevices>, ObservationError> {
    if !ready {
        return Ok(None);
    }
    let mut budget = Budget(0);
    budget.rows(devices.len())?;
    let mut out = NetworkDevices::default();
    for d in devices {
        budget.rows(d.ipv4.len())?;
        budget.rows(d.ipv6.len())?;
        for address in d.ipv4.iter().chain(&d.ipv6) {
            budget.text(address, MAX_TEXT_BYTES)?;
        }
        if d.is_wifi {
            out.wifi = true;
        }
        if !d.is_ethernet || !d.carrier {
            continue;
        }
        let status = match d.state {
            100 => Ethernet::Connected,
            40..=99 => Ethernet::Connecting,
            110 => Ethernet::Disconnecting,
            _ => Ethernet::Disconnected,
        };
        if status > out.ethernet {
            out.ethernet = status;
            out.ipv4 = d.ipv4.first().cloned().unwrap_or_default();
            out.ipv6 = d.ipv6.first().cloned().unwrap_or_default();
        }
    }
    Ok(Some(out))
}

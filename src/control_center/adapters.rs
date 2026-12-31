// SPDX-License-Identifier: GPL-3.0-only
// Source-derived portions: Copyright 2026 Reion Wong <reionwong@gmail.com>
// Original BSD terms: LICENSES/Cutefish-BSD-3-Clause.txt.
//! Typed *requests*, not an executing client. `session_services.rs` at
//! 3b2dad0c and original Cutefish session_services.cpp supply the exact
//! existing service methods. The shared host must route these through its
//! existing owner/client and authenticated session; no new bus connection,
//! privileged helper, settings writer, secret agent or process launch here.
use super::{
    projection::{Detail, MediaAction, PowerProfile},
    state::{Security, WirelessNetwork, WirelessState, object_path},
};

pub const APPEARANCE_SERVICE: &str = "org.cutefish.Services";
pub const APPEARANCE_PATH: &str = "/org/cutefish/Services/Appearance";
pub const APPEARANCE_INTERFACE: &str = "org.cutefish.Services.Appearance";
pub const PRIVACY_SERVICE: &str = "org.cutefish.Privacy";
pub const PRIVACY_PATH: &str = "/org/cutefish/Privacy";
pub const PRIVACY_INTERFACE: &str = "org.cutefish.Privacy";
pub const CAMERA_CHANGED: &str = "cameraEnabledChanged";
pub const MICROPHONE_CHANGED: &str = "microphoneEnabledChanged";
pub const DND_SETTING: &str = "Notifications/DoNotDisturb";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bus {
    Session,
    System,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoolCall {
    pub bus: Bus,
    pub service: &'static str,
    pub path: &'static str,
    pub interface: &'static str,
    pub method: &'static str,
    pub enabled: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivacyDevice {
    Camera,
    Microphone,
}
impl PrivacyDevice {
    pub fn change_signal(self) -> &'static str {
        match self {
            Self::Camera => CAMERA_CHANGED,
            Self::Microphone => MICROPHONE_CHANGED,
        }
    }
    pub fn legacy_marker(self) -> &'static str {
        match self {
            Self::Camera => "/var/lib/cutefish-privacy/camera-off",
            Self::Microphone => "/var/lib/cutefish-privacy/microphone-off",
        }
    }
}
/// Original source SessionClients (framework-owned, not a second network/audio
/// stack). The pinned Rust compositor only has the trait, not a stand-alone
/// shell-side implementation. TODO: host binds to verified existing clients
/// (NM Handler, BlueZ Manager, PipeWire AudioModel/default node, MPRIS current
/// player, brightness/UPower/powerprofiles); do not invent wire method names.
#[derive(Clone, Debug, PartialEq)]
pub enum FrameworkRequest {
    EnableWireless(bool),
    RequestScan,
    StopHotspot,
    SetBluetoothEnabled(bool),
    SetBluetoothDeviceConnected { path: String, connected: bool },
    Media(MediaAction),
    SetBrightness(i32),
    SetVolume(f64),
    SetMuted(bool),
    SetDefaultOutput(u32),
    SetPowerProfile(PowerProfile),
    Network(NetworkCommand),
    ResolveEnterprise(EnterpriseJoin),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetworkCommand {
    Deactivate {
        connection: String,
        device: String,
    },
    Activate {
        connection: String,
        device: String,
        specific: String,
    },
    AddAndActivate {
        device: String,
        specific: String,
    },
    ScanInterface(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsRequest {
    target: SettingsTarget,
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum SettingsTarget {
    Page(Detail),
    JoinWifi(String),
}
impl SettingsRequest {
    pub fn page(detail: Detail) -> Self {
        Self {
            target: SettingsTarget::Page(detail),
        }
    }
    fn join_wifi(path: String) -> Option<Self> {
        real_path(&path).then_some(Self {
            target: SettingsTarget::JoinWifi(path),
        })
    }
    /// Source Shell::openSettings arguments; not a command line or shell text.
    /// TODO: existing settings launcher owner executes only explicit UI intent.
    pub fn arguments(&self) -> Vec<String> {
        match &self.target {
            SettingsTarget::Page(d) => vec!["-m".into(), d.labels().2.into()],
            SettingsTarget::JoinWifi(path) => vec!["--join-wifi".into(), path.clone()],
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum ServiceRequest {
    SetDarkMode(bool),
    SetPrivacy {
        device: PrivacyDevice,
        enabled: bool,
    },
    /// Internal authoritative notification module; never edit shell.conf
    /// or call a second D-Bus notification-settings owner from Control Center.
    SetDoNotDisturb(bool),
    Framework(FrameworkRequest),
    Settings(SettingsRequest),
}
impl ServiceRequest {
    /// Exact source D-Bus bool calls only. DND, network/audio/player/power and
    /// Settings use the existing typed internal/client boundaries instead.
    pub fn bool_call(&self) -> Option<BoolCall> {
        match *self {
            Self::SetDarkMode(enabled) => Some(BoolCall {
                bus: Bus::Session,
                service: APPEARANCE_SERVICE,
                path: APPEARANCE_PATH,
                interface: APPEARANCE_INTERFACE,
                method: "setDarkMode",
                enabled,
            }),
            Self::SetPrivacy { device, enabled } => Some(BoolCall {
                bus: Bus::System,
                service: PRIVACY_SERVICE,
                path: PRIVACY_PATH,
                interface: PRIVACY_INTERFACE,
                method: match device {
                    PrivacyDevice::Camera => "setCameraEnabled",
                    PrivacyDevice::Microphone => "setMicrophoneEnabled",
                },
                enabled,
            }),
            _ => None,
        }
    }
}
fn real_path(path: &str) -> bool {
    path != "/" && object_path(path)
}
#[derive(Clone, Debug, PartialEq)]
pub struct NetworkPlan {
    pub request: FrameworkRequest,
    pub close_panel: bool,
}
/// Source activation order: activated -> disconnect, saved -> activate,
/// enterprise unsaved -> credential/settings resolver, other unsaved -> add
/// and activate with source password-UI close. Never collect credentials or
/// infer a device/connection when the observed object path is absent.
pub fn plan_network_activation(network: &WirelessNetwork) -> Option<NetworkPlan> {
    if !real_path(&network.device_path) {
        return None;
    }
    if network.state == WirelessState::Activated {
        if !real_path(&network.connection_path) {
            return None;
        }
        return Some(NetworkPlan {
            request: FrameworkRequest::Network(NetworkCommand::Deactivate {
                connection: network.connection_path.clone(),
                device: network.device_path.clone(),
            }),
            close_panel: false,
        });
    }
    if network.state != WirelessState::Deactivated {
        return None;
    }
    if !network.connection_path.is_empty() {
        if !real_path(&network.connection_path)
            || (!network.specific_path.is_empty() && !object_path(&network.specific_path))
        {
            return None;
        }
        return Some(NetworkPlan {
            request: FrameworkRequest::Network(NetworkCommand::Activate {
                connection: network.connection_path.clone(),
                device: network.device_path.clone(),
                specific: network.specific_path.clone(),
            }),
            close_panel: false,
        });
    }
    if !real_path(&network.specific_path) {
        return None;
    }
    if network.security == Security::Enterprise {
        return Some(NetworkPlan {
            request: FrameworkRequest::ResolveEnterprise(EnterpriseJoin {
                access_point: network.specific_path.clone(),
                device: network.device_path.clone(),
            }),
            close_panel: true,
        });
    }
    Some(NetworkPlan {
        request: FrameworkRequest::Network(NetworkCommand::AddAndActivate {
            device: network.device_path.clone(),
            specific: network.specific_path.clone(),
        }),
        close_panel: network.security == Security::Password,
    })
}
/// Existing client must resolve the exact AP/device with the source's
/// scanned_access_point / remembers_access_point / access_point_identity APIs.
/// Never join by guessed SSID or a bare string from another snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnterpriseJoin {
    access_point: String,
    device: String,
}
impl EnterpriseJoin {
    pub fn access_point(&self) -> &str {
        &self.access_point
    }
    pub fn device(&self) -> &str {
        &self.device
    }
    /// A trusted existing client's reply; match originating AP/device before
    /// issuing Settings or interface scan intents. No network I/O here.
    pub fn resolve(&self, observation: EnterpriseLookup) -> Option<EnterpriseStep> {
        match observation {
            EnterpriseLookup::Scanned {
                access_point,
                device,
                scanned_path,
            } if access_point == self.access_point && device == self.device => Some(
                EnterpriseStep::Settings(SettingsRequest::join_wifi(scanned_path)?),
            ),
            EnterpriseLookup::Remembered {
                access_point,
                device,
                interface,
            } if access_point == self.access_point
                && device == self.device
                && valid_interface(&interface) =>
            {
                Some(EnterpriseStep::Scan {
                    request: NetworkCommand::ScanInterface(interface),
                    pending: self.clone(),
                })
            }
            _ => None,
        }
    }
    /// TODO host must retain the exact VariantMap captured by the original
    /// access_point_identity and only supply Scanned after listed_access_point
    /// matches it on the same owner/device/epoch. This is not an SSID match.
    /// The shared host must cancel its one-shot pending join on owner loss,
    /// stale action, or disappearance; this pure function cannot infer them.
    pub fn finish_verified_scan(
        &self,
        access_point: &str,
        device: &str,
        scanned_path: String,
    ) -> Option<SettingsRequest> {
        if access_point != self.access_point || device != self.device {
            return None;
        }
        SettingsRequest::join_wifi(scanned_path)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnterpriseLookup {
    Scanned {
        access_point: String,
        device: String,
        scanned_path: String,
    },
    Remembered {
        access_point: String,
        device: String,
        interface: String,
    },
    Missing,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnterpriseStep {
    Settings(SettingsRequest),
    Scan {
        request: NetworkCommand,
        pending: EnterpriseJoin,
    },
}
fn valid_interface(interface: &str) -> bool {
    !interface.is_empty()
        && interface.len() <= 15
        && interface
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
        && interface != "."
        && interface != ".."
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Restart,
    Shutdown,
    Logout,
}
impl PowerAction {
    pub fn title(self) -> &'static str {
        match self {
            Self::Restart => "Restart now?",
            Self::Shutdown => "Shut down now?",
            Self::Logout => "Log out now?",
        }
    }
    pub fn confirm_text(self) -> &'static str {
        match self {
            Self::Restart => "Restart",
            Self::Shutdown => "Shut Down",
            Self::Logout => "Log Out",
        }
    }
}
pub const POWER_REVIEW_TEXT: &str =
    "Every application is asked to quit first, so you can save your work.";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PowerReviewPin {
    generation: u64,
    action: PowerAction,
}
impl PowerReviewPin {
    pub fn generation(self) -> u64 {
        self.generation
    }
    pub fn action(self) -> PowerAction {
        self.action
    }
}
#[derive(Debug, PartialEq, Eq)]
pub struct ConfirmedPowerReview {
    action: PowerAction,
}
impl ConfirmedPowerReview {
    pub fn action(self) -> PowerAction {
        self.action
    }
}
/// Source power dialog's one-shot review only. No power/logind method, no
/// process signaling, no execution authority. Host still must authorize any
/// real request under the existing PowerActions/session contract.
#[derive(Default)]
pub struct PowerReview {
    generation: u64,
    pending: Option<PowerAction>,
}
impl PowerReview {
    pub fn open(&mut self, action: PowerAction) -> Option<PowerReviewPin> {
        self.pending = None;
        self.generation = self.generation.checked_add(1)?;
        self.pending = Some(action);
        Some(PowerReviewPin {
            generation: self.generation,
            action,
        })
    }
    /// Current review metadata only; a displayed pin is not permission to
    /// execute a system action.
    pub fn pending(&self) -> Option<PowerReviewPin> {
        Some(PowerReviewPin {
            generation: self.generation,
            action: self.pending?,
        })
    }
    pub fn close(&mut self) {
        self.pending = None;
    }
    pub fn finish(&mut self, pin: PowerReviewPin, accept: bool) -> Option<ConfirmedPowerReview> {
        if self.pending != Some(pin.action) || self.generation != pin.generation {
            return None;
        }
        let action = self.pending.take()?;
        accept.then_some(ConfirmedPowerReview { action })
    }
}

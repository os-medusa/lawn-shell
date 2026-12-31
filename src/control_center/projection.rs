// SPDX-License-Identifier: GPL-3.0-only
// Source-derived portions: Copyright 2026 Reion Wong <reionwong@gmail.com>
// Original BSD terms: LICENSES/Cutefish-BSD-3-Clause.txt.
//! Pure card, detail, media and privacy projections from control_center_view,
//! status_panels and tiles at compositor 3b2dad0c. Static English strings are
//! source translation keys for the eventual Toolkit host. No UI/renderer,
//! image loading or service writes are performed here.
use super::state::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModulesStyle {
    Grouped,
    Separate,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    Wireless,
    Ethernet,
    Bluetooth,
    DarkMode,
    DoNotDisturb,
    Camera,
    Microphone,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub tile: Tile,
    pub visible: bool,
    pub checked: Option<bool>,
    pub enabled: bool,
    pub status: String,
    /// Existing network slot rendered as a generic passive overview.
    pub manager_overview: bool,
}
fn on_off(value: Option<bool>) -> String {
    match value {
        Some(true) => "On",
        Some(false) => "Off",
        None => "Unavailable",
    }
    .into()
}
fn card(tile: Tile, visible: bool, checked: Option<bool>, enabled: bool, status: String) -> Card {
    Card {
        tile,
        visible,
        checked,
        enabled: visible && enabled,
        status,
        manager_overview: false,
    }
}
fn manager_state_label(state: ManagerState) -> &'static str {
    match state {
        ManagerState::Unknown => "Unavailable",
        ManagerState::Disabled => "Networking disabled",
        ManagerState::Disconnected => "Disconnected",
        ManagerState::Disconnecting => "Disconnecting",
        ManagerState::Connecting => "Connecting",
        ManagerState::Local => "Local connectivity",
        ManagerState::Site => "Site connectivity",
        ManagerState::Global => "Global (reported)",
    }
}
fn connectivity_label(state: ManagerConnectivity) -> &'static str {
    match state {
        ManagerConnectivity::Unknown => "Unavailable",
        ManagerConnectivity::None => "None",
        ManagerConnectivity::Portal => "Captive portal reported",
        ManagerConnectivity::Limited => "Limited",
        ManagerConnectivity::Full => "Full reported",
    }
}
fn primary_kind_label(kind: PrimaryKind) -> &'static str {
    match kind {
        PrimaryKind::Unreported => "Unavailable",
        PrimaryKind::Wifi => "Wi-Fi",
        PrimaryKind::Ethernet => "Ethernet",
        PrimaryKind::Other => "Other",
    }
}
pub fn ethernet_status(state: Ethernet) -> &'static str {
    match state {
        Ethernet::Connected => "Connected",
        Ethernet::Connecting => "Connecting",
        Ethernet::Disconnecting => "Disconnecting",
        _ => "Disconnected",
    }
}
fn safe_icon(name: &str, fallback: &str) -> String {
    if !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && name != "."
        && name != ".."
    {
        name.into()
    } else {
        fallback.into()
    }
}
pub fn volume_icon_name(has_sink: bool, volume: f64) -> &'static str {
    let level = if has_sink { volume * 100. } else { -1. };
    if level <= 0. {
        "audio-volume-muted-symbolic"
    } else if level <= 25. {
        "audio-volume-low-symbolic"
    } else if level <= 75. {
        "audio-volume-medium-symbolic"
    } else {
        "audio-volume-high-symbolic"
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsageBadge {
    Camera,
    Microphone,
    SystemAudio,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageRow {
    pub icon: String,
    pub text: String,
    pub badge: UsageBadge,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceUsersTile {
    pub known: bool,
    pub names: String,
    pub badge: Option<UsageBadge>,
    pub rows: Vec<UsageRow>,
}
fn usage_badge(user: &DeviceUser) -> Option<UsageBadge> {
    if user.camera {
        Some(UsageBadge::Camera)
    } else if user.microphone {
        Some(UsageBadge::Microphone)
    } else if user.system_audio {
        Some(UsageBadge::SystemAudio)
    } else {
        None
    }
}
fn usage_text(user: &DeviceUser) -> Option<String> {
    let phrase = match (user.camera, user.microphone, user.system_audio) {
        (true, true, true) => "is using the camera and microphone and recording system audio",
        (true, true, false) => "is using the camera and microphone",
        (true, false, true) => "is using the camera and recording system audio",
        (false, true, true) => "is using the microphone and recording system audio",
        (true, false, false) => "is using the camera",
        (false, true, false) => "is using the microphone",
        (false, false, true) => "is recording system audio",
        (false, false, false) => return None,
    };
    Some(format!("{} {phrase}", user.name))
}
impl DeviceUsersTile {
    fn from_users(users: Option<&[DeviceUser]>) -> Self {
        let Some(users) = users else {
            return Self::default();
        };
        let active: Vec<_> = users.iter().filter(|u| usage_badge(u).is_some()).collect();
        let badge = if active.iter().any(|u| u.camera) {
            Some(UsageBadge::Camera)
        } else if active.iter().any(|u| u.microphone) {
            Some(UsageBadge::Microphone)
        } else if !active.is_empty() {
            Some(UsageBadge::SystemAudio)
        } else {
            None
        };
        Self {
            known: true,
            names: active
                .iter()
                .map(|u| u.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            badge,
            rows: active
                .into_iter()
                .filter_map(|u| {
                    Some(UsageRow {
                        icon: safe_icon(&u.icon, "application-x-executable"),
                        text: usage_text(u)?,
                        badge: usage_badge(u)?,
                    })
                })
                .collect(),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaAction {
    Previous,
    Play,
    Pause,
    Next,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaTile {
    pub known: bool,
    pub title: String,
    pub artist: String,
    /// Opaque presentation metadata. No URL/path is loaded by this module.
    pub art_reference: Option<String>,
    pub playing: bool,
    pub previous: bool,
    pub play_pause: bool,
    pub next: bool,
}
impl MediaTile {
    fn from_state(state: Option<&MediaState>) -> Self {
        let Some(s) = state else {
            return Self {
                known: false,
                title: "Unavailable".into(),
                artist: String::new(),
                art_reference: None,
                playing: false,
                previous: false,
                play_pause: false,
                next: false,
            };
        };
        let control = s.has_player && s.can_control;
        Self {
            known: true,
            title: if !s.has_player {
                "Not Playing".into()
            } else if !s.title.is_empty() {
                s.title.clone()
            } else {
                s.identity.clone()
            },
            artist: if s.has_player {
                s.artist.clone()
            } else {
                String::new()
            },
            art_reference: (s.has_player && !s.art_url.is_empty()).then(|| s.art_url.clone()),
            playing: s.has_player && s.playing,
            previous: control && s.can_go_previous,
            next: control && s.can_go_next,
            play_pause: control && if s.playing { s.can_pause } else { s.can_play },
        }
    }
    pub fn allows(&self, action: MediaAction) -> bool {
        match action {
            MediaAction::Previous => self.previous,
            MediaAction::Next => self.next,
            MediaAction::Play => self.play_pause && !self.playing,
            MediaAction::Pause => self.play_pause && self.playing,
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct ViewState {
    pub cards: Vec<Card>,
    pub users: DeviceUsersTile,
    pub users_visible: bool,
    pub media: MediaTile,
    pub brightness: Option<i32>,
    pub sound: Option<f64>,
    pub volume_icon: &'static str,
}
impl ViewState {
    pub fn from_state(s: &ServiceState, style: ModulesStyle) -> Result<Self, ObservationError> {
        s.validate()?;
        let separate = style == ModulesStyle::Separate;
        let wifi = s.network.as_ref().is_some_and(|n| n.devices.wifi);
        let bluetooth = s.bluetooth.as_ref().is_some_and(|b| b.available);
        let wireless = s
            .network
            .as_ref()
            .map(|n| n.network.wireless_hw_enabled && n.network.wireless_enabled);
        let wireless_visible = s.network.as_ref().is_some_and(|n| {
            if separate {
                n.network.wireless_hw_enabled
            } else {
                wifi
            }
        });
        let wireless_status = match (wireless, s.network.as_ref()) {
            (Some(true), Some(n)) if !n.network.wireless_name.is_empty() => {
                n.network.wireless_name.clone()
            }
            (value, _) => on_off(value),
        };
        let ethernet = s.network.as_ref().map(|n| n.devices.ethernet);
        let ethernet_visible =
            !separate && ethernet.is_some_and(|e| e != Ethernet::NoCarrier) && !(wifi && bluetooth);
        let bt = s
            .bluetooth
            .as_ref()
            .filter(|b| b.available)
            .map(|b| b.enabled);
        let network_card = if s.network_is_passive() {
            // Existing slot, no check-state, no Wi-Fi adapter inference.
            // Missing passive values stay explicitly unavailable/read-only.
            let mut c = card(
                Tile::Wireless,
                true,
                None,
                false,
                s.network_overview
                    .map_or("Unavailable", |o| manager_state_label(o.state))
                    .into(),
            );
            c.manager_overview = true;
            c
        } else {
            card(
                Tile::Wireless,
                wireless_visible,
                wireless,
                s.network
                    .as_ref()
                    .is_some_and(|n| n.network.wireless_hw_enabled),
                wireless_status,
            )
        };
        let cards = vec![
            network_card,
            card(
                Tile::Ethernet,
                ethernet_visible,
                ethernet.map(|e| e == Ethernet::Connected),
                ethernet_visible,
                ethernet
                    .map(ethernet_status)
                    .unwrap_or("Unavailable")
                    .into(),
            ),
            card(
                Tile::Bluetooth,
                bluetooth,
                bt,
                bt.is_some() && s.bluetooth.as_ref().is_some_and(|b| !b.read_only),
                on_off(bt),
            ),
            card(
                Tile::DarkMode,
                true,
                s.dark_mode,
                s.dark_mode.is_some(),
                on_off(s.dark_mode),
            ),
            card(
                Tile::DoNotDisturb,
                true,
                s.do_not_disturb,
                s.do_not_disturb.is_some(),
                on_off(s.do_not_disturb),
            ),
            card(
                Tile::Camera,
                true,
                s.camera_enabled,
                s.camera_enabled.is_some(),
                on_off(s.camera_enabled),
            ),
            card(
                Tile::Microphone,
                true,
                s.microphone_enabled,
                s.microphone_enabled.is_some(),
                on_off(s.microphone_enabled),
            ),
        ];
        let users = DeviceUsersTile::from_users(s.device_users.as_deref());
        let sound = s
            .audio
            .as_ref()
            .filter(|a| a.has_sink)
            .map(|a| a.volume.clamp(0., 1.));
        let volume_icon = s.audio.as_ref().map_or("audio-volume-muted-symbolic", |a| {
            volume_icon_name(a.has_sink, a.volume)
        });
        Ok(Self {
            cards,
            users_visible: !users.rows.is_empty(),
            users,
            media: MediaTile::from_state(s.media.as_ref()),
            brightness: s.brightness.filter(|b| b.enabled).map(|b| b.percent),
            sound,
            volume_icon,
        })
    }
    pub fn card(&self, tile: Tile) -> Option<&Card> {
        self.cards.iter().find(|c| c.tile == tile && c.visible)
    }
    pub fn connection_target(&self, style: ModulesStyle) -> f64 {
        if style == ModulesStyle::Separate
            || !self.cards.iter().any(|c| {
                c.visible && matches!(c.tile, Tile::Wireless | Tile::Ethernet | Tile::Bluetooth)
            })
        {
            0.
        } else {
            66.
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detail {
    Network,
    Ethernet,
    Bluetooth,
    Volume,
    Battery,
}
impl Detail {
    pub fn labels(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Network => ("Wi-Fi", "Wi-Fi Settings", "wlan"),
            Self::Ethernet => ("Ethernet", "Ethernet Settings", "ethernet"),
            Self::Bluetooth => ("Bluetooth", "Bluetooth Settings", "bluetooth"),
            Self::Volume => ("Sound", "Sound Settings", "sound"),
            Self::Battery => ("Battery", "Battery Settings", "battery"),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerProfile {
    PowerSaver,
    Balanced,
    Performance,
}
impl PowerProfile {
    pub const ALL: [Self; 3] = [Self::PowerSaver, Self::Balanced, Self::Performance];
    pub fn id(self) -> &'static str {
        match self {
            Self::PowerSaver => "power-saver",
            Self::Balanced => "balanced",
            Self::Performance => "performance",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::PowerSaver => "Power save",
            Self::Balanced => "Balanced",
            Self::Performance => "Performance",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowAction {
    StopHotspot,
    Network(String),
    Bluetooth(String),
    AudioOutput(u32),
    PowerProfile(PowerProfile),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanelRow {
    pub text: String,
    pub glyph: String,
    pub detail: String,
    pub active: bool,
    pub bold: bool,
    pub busy: bool,
    pub locked: bool,
    pub enabled: bool,
    pub trailing: String,
    pub action: RowAction,
}
impl PanelRow {
    fn new(action: RowAction, text: String, glyph: String) -> Self {
        Self {
            text,
            glyph,
            detail: String::new(),
            active: false,
            bold: false,
            busy: false,
            locked: false,
            enabled: true,
            trailing: String::new(),
            action,
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct PanelState {
    pub detail: Detail,
    pub known: bool,
    pub title: &'static str,
    pub settings_text: &'static str,
    pub settings_page: &'static str,
    pub settings_available: bool,
    pub title_detail: String,
    pub switch: Option<(bool, bool)>,
    pub body_visible: bool,
    pub labels: Vec<String>,
    pub rows: Vec<PanelRow>,
    pub heading: Option<String>,
    pub volume: Option<f64>,
    pub volume_icon: &'static str,
}
impl PanelState {
    pub fn from_state(detail: Detail, s: &ServiceState) -> Result<Self, ObservationError> {
        s.validate()?;
        let (title, settings_text, settings_page) = detail.labels();
        let mut view = Self {
            detail,
            known: false,
            title,
            settings_text,
            settings_page,
            settings_available: true,
            title_detail: String::new(),
            switch: None,
            body_visible: false,
            labels: vec![],
            rows: vec![],
            heading: None,
            volume: None,
            volume_icon: volume_icon_name(false, 0.),
        };
        match detail {
            Detail::Ethernet => {
                if s.network_is_passive() {
                    view.settings_available = false;
                    view.labels.push("Adapter details unavailable".into());
                } else if let Some(n) = &s.network {
                    view.known = true;
                    view.title_detail = ethernet_status(n.devices.ethernet).into();
                    view.labels = [n.devices.ipv4.clone(), n.devices.ipv6.clone()]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect();
                    view.body_visible = !view.labels.is_empty();
                }
            }
            Detail::Network => {
                if s.network_is_passive() {
                    view.title = "Network";
                    view.settings_available = false;
                    if let Some(overview) = s.network_overview {
                        view.known = true;
                        view.title_detail = manager_state_label(overview.state).into();
                        view.labels = vec![
                            format!(
                                "Last connectivity check: {}",
                                connectivity_label(overview.last_connectivity)
                            ),
                            format!(
                                "Primary connection: {}",
                                primary_kind_label(overview.primary_kind)
                            ),
                            format!(
                                "Wireless: {}",
                                if overview.wireless_enabled {
                                    "Enabled"
                                } else {
                                    "Disabled"
                                }
                            ),
                            format!(
                                "Wireless RF-kill: {}",
                                if overview.wireless_hardware_enabled {
                                    "Unblocked"
                                } else {
                                    "Blocked"
                                }
                            ),
                            "Read-only manager overview".into(),
                        ];
                    } else {
                        view.title_detail = "Unavailable".into();
                        view.labels = vec!["Read-only manager overview".into()];
                    }
                    // No rows, controls, adapter presence, AP, or hotspot
                    // state is inferred. Labels are rendered independently.
                } else if let Some(n) = &s.network {
                    view.known = true;
                    view.switch = Some((n.network.wireless_hw_enabled, n.network.wireless_enabled));
                    if n.network.hotspot_active {
                        let mut row = PanelRow::new(
                            RowAction::StopHotspot,
                            n.hotspot_name.clone(),
                            "network-wireless-hotspot".into(),
                        );
                        row.active = true;
                        row.bold = true;
                        row.detail = "Hotspot".into();
                        row.enabled = n.network.wireless_enabled;
                        view.rows.push(row);
                    }
                    for w in &n.networks {
                        let mut row = PanelRow::new(
                            RowAction::Network(w.key.clone()),
                            w.name.clone(),
                            safe_icon(&w.icon, "network-wireless"),
                        );
                        row.active = w.state == WirelessState::Activated;
                        row.bold = row.active;
                        row.busy = w.state == WirelessState::Activating;
                        row.locked = !matches!(w.security, Security::None | Security::Unknown);
                        row.enabled = n.network.wireless_hw_enabled
                            && n.network.wireless_enabled
                            && (row.active || w.state == WirelessState::Deactivated);
                        view.rows.push(row);
                    }
                    view.body_visible = n.network.wireless_enabled && !view.rows.is_empty();
                }
            }
            Detail::Bluetooth => {
                if let Some(b) = &s.bluetooth {
                    view.known = true;
                    view.switch = Some((b.available && !b.read_only, b.enabled));
                    if b.read_only {
                        view.labels.push("Controls unavailable".into());
                    }
                    for d in &b.devices {
                        let mut row = PanelRow::new(
                            RowAction::Bluetooth(d.path.clone()),
                            d.name.clone(),
                            safe_icon(&d.icon, "bluetooth"),
                        );
                        row.active = d.connected;
                        row.bold = d.connected;
                        row.busy = d.busy;
                        row.enabled = b.available && b.enabled && !d.busy && !b.read_only;
                        if d.battery_percentage >= 0 {
                            row.trailing = format!("{}%", d.battery_percentage);
                        }
                        view.rows.push(row);
                    }
                    view.body_visible = b.available && b.enabled && !view.rows.is_empty();
                }
            }
            Detail::Volume => {
                if let Some(a) = &s.audio {
                    view.known = true;
                    view.body_visible = true;
                    if a.has_sink {
                        view.volume = Some(a.volume.clamp(0., 1.));
                    } else {
                        view.labels.push("No output device".into());
                    }
                    view.volume_icon = volume_icon_name(a.has_sink, a.volume);
                    if !a.outputs.is_empty() {
                        view.heading = Some("Output".into());
                    }
                    for o in &a.outputs {
                        let mut row = PanelRow::new(
                            RowAction::AudioOutput(o.id),
                            o.name.clone(),
                            "audio-volume-high".into(),
                        );
                        row.active = o.is_default;
                        row.enabled = !o.is_default;
                        view.rows.push(row);
                    }
                }
            }
            Detail::Battery => {
                if let Some(p) = &s.power {
                    view.known = true;
                    view.body_visible = true;
                    view.title_detail = format!("{}%", p.charge_percent);
                    view.labels.push(
                        if p.on_battery {
                            "Power Source: Battery"
                        } else {
                            "Power Source: Power Adapter"
                        }
                        .into(),
                    );
                    if !p.battery_status.is_empty() {
                        view.labels.push(p.battery_status.clone());
                    }
                    if !p.power_profiles.is_empty() {
                        view.heading = Some("Power Mode".into());
                    }
                    for profile in PowerProfile::ALL {
                        if p.power_profiles.iter().any(|id| id == profile.id()) {
                            let mut row = PanelRow::new(
                                RowAction::PowerProfile(profile),
                                profile.label().into(),
                                format!("power-profile-{}", profile.id()),
                            );
                            row.active = p.power_profile == profile.id();
                            view.rows.push(row);
                        }
                    }
                }
            }
        }
        if !view.known {
            view.title_detail = "Unavailable".into();
        }
        Ok(view)
    }
}

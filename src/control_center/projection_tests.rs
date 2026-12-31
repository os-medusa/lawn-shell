// SPDX-License-Identifier: GPL-3.0-only
//! Causal fixtures from pinned controlcenter view/layout/status/tiles and
//! NetworkManager aggregation. No host snapshots or system actions.
use super::{layout::*, projection::*, state::*};
fn wired() -> NetworkDevices {
    NetworkDevices {
        wifi: true,
        ethernet: Ethernet::Connected,
        ipv4: "192.0.2.1".into(),
        ipv6: "2001:db8::1".into(),
    }
}
fn wireless(key: &str, state: WirelessState, security: Security) -> WirelessNetwork {
    WirelessNetwork {
        key: key.into(),
        name: format!("Network {key}"),
        icon: "network-wireless-signal-good".into(),
        state,
        security,
        connection_path: if state == WirelessState::Activated {
            "/org/example/Connection/1".into()
        } else {
            String::new()
        },
        device_path: "/org/example/Device/1".into(),
        specific_path: format!("/org/example/AccessPoint/{key}"),
    }
}
pub(super) fn observed() -> ServiceState {
    ServiceState {
        network: Some(NetworkState {
            devices: wired(),
            network: Network {
                wireless_hw_enabled: true,
                wireless_enabled: true,
                hotspot_active: true,
                wireless_name: "Example".into(),
                wireless_icon: "network-wireless".into(),
                wired: true,
            },
            hotspot_name: "Hotspot".into(),
            networks: vec![
                wireless("1", WirelessState::Activated, Security::Password),
                wireless("2", WirelessState::Activating, Security::Enterprise),
                wireless("3", WirelessState::Deactivated, Security::None),
            ],
        }),
        bluetooth: Some(BluetoothState {
            available: true,
            enabled: true,
            read_only: false,
            devices: vec![BluetoothDevice {
                path: "/org/bluez/hci0/dev_AA".into(),
                name: "Headphones".into(),
                icon: String::new(),
                connected: true,
                busy: false,
                battery_percentage: 80,
            }],
        }),
        dark_mode: Some(false),
        do_not_disturb: Some(true),
        camera_enabled: Some(false),
        microphone_enabled: Some(true),
        brightness: Some(BrightnessState {
            enabled: true,
            percent: 60,
        }),
        audio: Some(AudioState {
            has_sink: true,
            volume: 0.5,
            muted: false,
            outputs: vec![
                AudioOutput {
                    id: 1,
                    name: "Speakers".into(),
                    is_default: true,
                },
                AudioOutput {
                    id: 2,
                    name: "Headphones".into(),
                    is_default: false,
                },
            ],
        }),
        media: Some(MediaState {
            has_player: false,
            ..Default::default()
        }),
        power: Some(PowerState {
            charge_percent: 67,
            on_battery: true,
            battery_status: "2 hours remaining".into(),
            power_profiles: vec![
                "performance".into(),
                "balanced".into(),
                "unknown".into(),
                "power-saver".into(),
            ],
            power_profile: "balanced".into(),
        }),
        ..Default::default()
    }
}
#[test]
fn unknown_does_not_fabricate_off_safe_or_not_playing() {
    let state = ServiceState::default();
    state.validate().unwrap();
    let view = ViewState::from_state(&state, ModulesStyle::Grouped).unwrap();
    for tile in [
        Tile::DarkMode,
        Tile::DoNotDisturb,
        Tile::Camera,
        Tile::Microphone,
    ] {
        let card = view.card(tile).unwrap();
        assert_eq!(card.checked, None);
        assert!(!card.enabled);
        assert_eq!(card.status, "Unavailable");
    }
    assert!(view.card(Tile::Wireless).is_none());
    assert!(view.card(Tile::Bluetooth).is_none());
    assert!(!view.users.known);
    assert!(!view.users_visible);
    assert!(!view.media.known);
    assert_eq!(view.media.title, "Unavailable");
    assert_eq!(view.brightness, None);
    assert_eq!(view.sound, None);
    for detail in [
        Detail::Network,
        Detail::Ethernet,
        Detail::Bluetooth,
        Detail::Volume,
        Detail::Battery,
    ] {
        let panel = PanelState::from_state(detail, &state).unwrap();
        assert!(!panel.known);
        assert!(panel.rows.is_empty());
        assert!(!panel.body_visible);
        assert_eq!(panel.switch, None);
    }
    assert_eq!(
        ViewState::from_state(&observed(), ModulesStyle::Grouped)
            .unwrap()
            .media
            .title,
        "Not Playing"
    );
}
#[test]
fn source_network_priority_and_first_equal_carrier() {
    let d = |state, carrier, addr: &str| NetworkDevice {
        is_ethernet: true,
        carrier,
        state,
        ipv4: vec![addr.into(), "ignored".into()],
        ipv6: vec![],
        ..Default::default()
    };
    let devices = [
        d(100, false, "not-carrier"),
        d(110, true, "disconnecting"),
        d(40, true, "connecting"),
        d(100, true, "first"),
        d(100, true, "second"),
        NetworkDevice {
            is_wifi: true,
            ..Default::default()
        },
    ];
    assert!(network_devices(false, &devices).unwrap().is_none());
    let result = network_devices(true, &devices).unwrap().unwrap();
    assert!(result.wifi);
    assert_eq!(result.ethernet, Ethernet::Connected);
    assert_eq!(result.ipv4, "first");
}
#[test]
fn invalid_observation_cannot_admit_ambiguous_or_unbounded_targets() {
    let mut s = observed();
    s.validate().unwrap();
    s.network.as_mut().unwrap().networks.push(wireless(
        "1",
        WirelessState::Deactivated,
        Security::None,
    ));
    assert_eq!(s.validate(), Err(ObservationError::DuplicateIdentity));
    let mut s = observed();
    s.bluetooth.as_mut().unwrap().devices[0].path = "/org/bluez/../x".into();
    assert_eq!(s.validate(), Err(ObservationError::InvalidIdentity));
    let mut s = observed();
    s.audio.as_mut().unwrap().volume = f64::NAN;
    assert_eq!(s.validate(), Err(ObservationError::InvalidLevel));
    let mut s = observed();
    s.brightness.as_mut().unwrap().percent = 101;
    assert_eq!(s.validate(), Err(ObservationError::InvalidLevel));
    let mut s = observed();
    s.network.as_mut().unwrap().networks = (0..=MAX_ROWS)
        .map(|i| wireless(&i.to_string(), WirelessState::Deactivated, Security::None))
        .collect();
    assert_eq!(s.validate(), Err(ObservationError::TooManyRows));
    let mut s = observed();
    s.media.as_mut().unwrap().title = "x".repeat(MAX_TEXT_BYTES + 1);
    assert_eq!(s.validate(), Err(ObservationError::TextLimit));
    let mut s = observed();
    s.device_users = Some(
        (0..MAX_ROWS)
            .map(|_| DeviceUser {
                name: "x".repeat(MAX_TEXT_BYTES),
                icon: "y".repeat(MAX_TEXT_BYTES),
                camera: true,
                ..Default::default()
            })
            .collect(),
    );
    assert_eq!(s.validate(), Err(ObservationError::TextLimit));
    assert!(object_path("/org/bluez/hci0/dev_AA"));
    assert!(!object_path("/org//bad"));
    assert!(!object_path("file:///tmp"));
}
#[test]
fn source_tile_visibility_and_exact_grouped_separate_layout() {
    let s = observed();
    let grouped = ViewState::from_state(&s, ModulesStyle::Grouped).unwrap();
    assert_eq!(grouped.card(Tile::Wireless).unwrap().status, "Example");
    assert!(grouped.card(Tile::Ethernet).is_none()); // source hides with Wi-Fi+Bluetooth
    assert_eq!(
        grouped.card(Tile::DoNotDisturb).unwrap().checked,
        Some(true)
    );
    assert_eq!(grouped.connection_target(ModulesStyle::Grouped), ROW_STEP);
    let m = Measurements {
        brightness_height: 20.,
        sound_height: 20.,
        ..Default::default()
    };
    let g = center_layout(&grouped, ModulesStyle::Grouped, m, ROW_STEP, 1.).unwrap();
    let place = |module| {
        g.placements
            .iter()
            .find(|p| p.module == module)
            .unwrap()
            .bounds
    };
    assert_eq!(
        g.size,
        Size {
            width: 330.,
            height: 334.
        }
    );
    assert_eq!(
        place(Module::Card(Tile::Wireless)),
        Rect::new(10., 10., 150., 56.)
    );
    assert_eq!(
        place(Module::Card(Tile::Bluetooth)),
        Rect::new(10., 76., 150., 56.)
    );
    assert_eq!(place(Module::Media), Rect::new(170., 10., 150., 122.));
    assert_eq!(
        place(Module::Card(Tile::DarkMode)),
        Rect::new(10., 142., 150., 56.)
    );
    assert_eq!(place(Module::Brightness), Rect::new(10., 274., 310., 20.));
    assert_eq!(place(Module::Sound), Rect::new(10., 304., 310., 20.));
    let separate = ViewState::from_state(&s, ModulesStyle::Separate).unwrap();
    let layout = center_layout(&separate, ModulesStyle::Separate, m, 0., 1.).unwrap();
    let place = |module| {
        layout
            .placements
            .iter()
            .find(|p| p.module == module)
            .unwrap()
            .bounds
    };
    assert_eq!(
        layout.size,
        Size {
            width: 292.,
            height: 280.
        }
    );
    assert_eq!(
        place(Module::Card(Tile::Wireless)),
        Rect::new(0., 0., 140., 64.)
    );
    assert_eq!(
        place(Module::Card(Tile::Bluetooth)),
        Rect::new(0., 76., 140., 64.)
    );
    assert_eq!(place(Module::Media), Rect::new(152., 0., 140., 140.));
    assert_eq!(
        place(Module::Card(Tile::Camera)),
        Rect::new(152., 216., 64., 64.)
    );
    assert!(center_layout(&separate, ModulesStyle::Separate, m, f64::NAN, 1.).is_none());
    assert!(center_layout(&separate, ModulesStyle::Separate, m, 0., 0.).is_none());
}
#[test]
fn source_detail_rows_flags_and_profile_order() {
    let s = observed();
    let network = PanelState::from_state(Detail::Network, &s).unwrap();
    assert_eq!(network.switch, Some((true, true)));
    assert!(network.body_visible);
    assert_eq!(network.rows[0].action, RowAction::StopHotspot);
    assert_eq!(network.rows[0].detail, "Hotspot");
    assert!(
        network.rows[1].active
            && network.rows[1].bold
            && network.rows[1].locked
            && network.rows[1].enabled
    );
    assert!(network.rows[2].busy && network.rows[2].locked && !network.rows[2].enabled);
    assert!(!network.rows[3].locked && network.rows[3].enabled);
    let b = PanelState::from_state(Detail::Bluetooth, &s).unwrap();
    assert_eq!(b.rows[0].glyph, "bluetooth");
    assert_eq!(b.rows[0].trailing, "80%");
    let e = PanelState::from_state(Detail::Ethernet, &s).unwrap();
    assert_eq!(e.title_detail, "Connected");
    assert_eq!(e.labels, ["192.0.2.1", "2001:db8::1"]);
    let audio = PanelState::from_state(Detail::Volume, &s).unwrap();
    assert_eq!(audio.volume, Some(0.5));
    assert_eq!(audio.heading, Some("Output".into()));
    assert!(audio.rows[0].active);
    let p = PanelState::from_state(Detail::Battery, &s).unwrap();
    assert_eq!(p.title_detail, "67%");
    assert_eq!(p.labels, ["Power Source: Battery", "2 hours remaining"]);
    assert_eq!(
        p.rows.iter().map(|r| r.action.clone()).collect::<Vec<_>>(),
        PowerProfile::ALL
            .into_iter()
            .map(RowAction::PowerProfile)
            .collect::<Vec<_>>()
    );
    assert!(p.rows[1].active);
}
#[test]
fn privacy_badge_and_media_capabilities_are_source_ordered() {
    let users = [
        DeviceUser {
            name: "Recording".into(),
            system_audio: true,
            ..Default::default()
        },
        DeviceUser {
            name: "Mic".into(),
            microphone: true,
            ..Default::default()
        },
        DeviceUser {
            name: "Video".into(),
            camera: true,
            microphone: true,
            ..Default::default()
        },
        DeviceUser {
            name: "No observed use".into(),
            ..Default::default()
        },
    ];
    let view = ViewState::from_state(
        &ServiceState {
            device_users: Some(users.to_vec()),
            media: Some(MediaState {
                has_player: true,
                identity: "Player".into(),
                playing: true,
                can_control: true,
                can_go_next: true,
                can_pause: true,
                ..Default::default()
            }),
            ..Default::default()
        },
        ModulesStyle::Grouped,
    )
    .unwrap();
    let t = view.users;
    assert_eq!(t.badge, Some(UsageBadge::Camera));
    assert_eq!(t.names, "Recording, Mic, Video");
    assert_eq!(t.rows[2].text, "Video is using the camera and microphone");
    let m = view.media;
    assert_eq!(m.title, "Player");
    assert!(m.allows(MediaAction::Pause));
    assert!(!m.allows(MediaAction::Play));
    assert!(m.allows(MediaAction::Next));
    assert!(!m.allows(MediaAction::Previous));
}
#[test]
fn detail_morph_stays_bounded_and_matches_source_endpoints() {
    let m = PageMetrics {
        width: 330.,
        main_height: 334.,
        detail_bottom: Some(210.),
        source: Some(Rect::new(10., 10., 150., 56.)),
        source_radius: 12.,
        page_radius: 16.,
        progress: 0.5,
        scale: 1.,
    };
    let p = page_presentation(DetailsStyle::FromModule, m).unwrap();
    assert!(p.holds_room);
    assert_eq!(p.window_height, 334.);
    assert_eq!(p.sheet, Some(Rect::new(5., 5., 240., 133.)));
    let p = page_presentation(DetailsStyle::FromModule, PageMetrics { progress: 1., ..m }).unwrap();
    assert!(!p.holds_room);
    assert_eq!(p.window_height, 210.);
    assert_eq!(p.detail_opacity, 1.);
    let p = page_presentation(DetailsStyle::Slide, m).unwrap();
    assert_eq!(p.window_height, 272.);
    assert_eq!(p.main_offset, -45.);
    assert_eq!(p.detail_offset, 45.);
    assert!(p.sheet.is_none());
}

#[test]
fn public_projections_reject_unvalidated_raw_rows_and_text() {
    let mut duplicate = observed();
    duplicate.network.as_mut().unwrap().networks.push(wireless(
        "1",
        WirelessState::Deactivated,
        Security::None,
    ));
    let mut large = observed();
    large.media.as_mut().unwrap().title = "x".repeat(MAX_TEXT_BYTES + 1);
    let mut many = observed();
    many.device_users = Some(vec![DeviceUser::default(); MAX_ROWS + 1]);
    for (s, err) in [
        (duplicate, ObservationError::DuplicateIdentity),
        (large, ObservationError::TextLimit),
        (many, ObservationError::TooManyRows),
    ] {
        assert_eq!(ViewState::from_state(&s, ModulesStyle::Grouped), Err(err));
        assert_eq!(PanelState::from_state(Detail::Network, &s), Err(err));
    }
}

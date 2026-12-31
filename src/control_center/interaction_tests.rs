// SPDX-License-Identifier: GPL-3.0-only
//! Source-derived causal tests; all requests are inert data.
use super::{adapters::*, interaction::*, projection::*, slider::*, state::*, tests::observed};

fn current(c: &ControlCenter) -> Frame {
    c.frame().unwrap().unwrap()
}
fn action(c: &mut ControlCenter, i: Intent, now: u64) -> Option<Vec<ServiceRequest>> {
    c.dispatch(current(c).pin, i, now)
        .unwrap()
        .map(|d| d.requests)
}
fn shown() -> ControlCenter {
    let mut c = ControlCenter::default();
    c.observe(observed(), 0).unwrap();
    c.open_main(ModulesStyle::Grouped).unwrap();
    c
}
#[test]
fn typed_calls_match_source_and_no_new_dnd_or_settings_bus() {
    assert_eq!(
        ServiceRequest::SetDarkMode(true).bool_call(),
        Some(BoolCall {
            bus: Bus::Session,
            service: "org.cutefish.Services",
            path: "/org/cutefish/Services/Appearance",
            interface: "org.cutefish.Services.Appearance",
            method: "setDarkMode",
            enabled: true,
        })
    );
    for (device, method, signal, marker) in [
        (
            PrivacyDevice::Camera,
            "setCameraEnabled",
            "cameraEnabledChanged",
            "/var/lib/cutefish-privacy/camera-off",
        ),
        (
            PrivacyDevice::Microphone,
            "setMicrophoneEnabled",
            "microphoneEnabledChanged",
            "/var/lib/cutefish-privacy/microphone-off",
        ),
    ] {
        assert_eq!(
            ServiceRequest::SetPrivacy {
                device,
                enabled: false
            }
            .bool_call(),
            Some(BoolCall {
                bus: Bus::System,
                service: "org.cutefish.Privacy",
                path: "/org/cutefish/Privacy",
                interface: "org.cutefish.Privacy",
                method,
                enabled: false,
            })
        );
        assert_eq!(device.change_signal(), signal);
        assert_eq!(device.legacy_marker(), marker);
    }
    assert_eq!(ServiceRequest::SetDoNotDisturb(true).bool_call(), None);
    assert_eq!(
        SettingsRequest::page(Detail::Volume).arguments(),
        ["-m", "sound"]
    );
    assert_eq!(
        ServiceRequest::Settings(SettingsRequest::page(Detail::Volume)).bool_call(),
        None
    );
}
#[test]
fn unknown_disabled_and_stale_frames_can_never_dispatch() {
    let mut c = ControlCenter::default();
    c.open_main(ModulesStyle::Grouped).unwrap();
    for i in [
        Intent::Tile(Tile::Camera),
        Intent::Tile(Tile::Wireless),
        Intent::Brightness(50),
        Intent::Volume(0.5),
        Intent::Media(MediaAction::Play),
    ] {
        let pin = current(&c).pin;
        assert!(action(&mut c, i, 0).is_none());
        assert_eq!(current(&c).pin, pin);
    }
    c.observe(observed(), 0).unwrap();
    let old = current(&c).pin;
    c.observe(observed(), 0).unwrap();
    assert!(
        c.dispatch(old, Intent::Tile(Tile::DarkMode), 0)
            .unwrap()
            .is_none()
    );
    let fresh = current(&c).pin;
    assert_eq!(
        c.dispatch(fresh, Intent::Tile(Tile::DarkMode), 0)
            .unwrap()
            .unwrap()
            .requests,
        [ServiceRequest::SetDarkMode(true)]
    );
    assert_eq!(
        current(&c).view.card(Tile::DarkMode).unwrap().checked,
        Some(false)
    );
    assert!(
        c.dispatch(fresh, Intent::Tile(Tile::DarkMode), 0)
            .unwrap()
            .is_none()
    );
    let last = current(&c).pin;
    c.invalidate().unwrap();
    c.observe(observed(), 0).unwrap();
    c.open_main(ModulesStyle::Grouped).unwrap();
    assert!(
        c.dispatch(last, Intent::Tile(Tile::DarkMode), 0)
            .unwrap()
            .is_none()
    );
    let mut malformed = observed();
    let duplicate = malformed.network.as_ref().unwrap().networks[0].clone();
    malformed.network.as_mut().unwrap().networks.push(duplicate);
    assert_eq!(
        c.observe(malformed, 0).err(),
        Some(ObservationError::DuplicateIdentity)
    );
    assert!(c.frame().unwrap().is_none());
}
#[test]
fn network_scan_lifetime_follows_confirmed_wireless_and_detail() {
    let mut c = shown();
    assert_eq!(
        action(&mut c, Intent::OpenDetail(Detail::Network), 10),
        Some(vec![ServiceRequest::Framework(
            FrameworkRequest::RequestScan
        )])
    );
    assert!(c.tick(15_009).unwrap().requests.is_empty());
    assert_eq!(
        c.tick(15_010).unwrap().requests,
        [ServiceRequest::Framework(FrameworkRequest::RequestScan)]
    );
    assert_eq!(
        c.tick(1_000_000).unwrap().requests,
        [ServiceRequest::Framework(FrameworkRequest::RequestScan)]
    );
    assert!(c.tick(1_000_000).unwrap().requests.is_empty());
    assert_eq!(
        action(&mut c, Intent::Toggle(false), 1_000_001),
        Some(vec![ServiceRequest::Framework(
            FrameworkRequest::EnableWireless(false)
        )])
    );
    assert_eq!(current(&c).detail.unwrap().switch, Some((true, true)));
    let mut off = observed();
    off.network.as_mut().unwrap().network.wireless_enabled = false;
    c.observe(off, 1_000_002).unwrap();
    assert!(c.tick(2_000_000).unwrap().requests.is_empty());
    assert_eq!(
        action(&mut c, Intent::Toggle(true), 2_000_001),
        Some(vec![ServiceRequest::Framework(
            FrameworkRequest::EnableWireless(true)
        )])
    );
    assert!(c.tick(2_000_002).unwrap().requests.is_empty());
    assert_eq!(
        c.observe(observed(), 2_000_003).unwrap().requests,
        [ServiceRequest::Framework(FrameworkRequest::RequestScan)]
    );
    action(&mut c, Intent::Escape, 2_000_004).unwrap();
    assert_eq!(current(&c).page, Page::Main);
    assert!(c.tick(3_000_000).unwrap().requests.is_empty());
}
#[test]
fn bluetooth_pending_never_manufactures_readback_or_retries() {
    let mut c = shown();
    assert_eq!(
        action(&mut c, Intent::Tile(Tile::Bluetooth), 100),
        Some(vec![ServiceRequest::Framework(
            FrameworkRequest::SetBluetoothEnabled(false)
        )])
    );
    assert_eq!(current(&c).pending_bluetooth, Some(false));
    assert_eq!(
        current(&c).view.card(Tile::Bluetooth).unwrap().checked,
        Some(true)
    );
    assert!(action(&mut c, Intent::Tile(Tile::Bluetooth), 101).is_none());
    assert!(c.tick(5100).unwrap().requests.is_empty());
    assert_eq!(current(&c).pending_bluetooth, None);
    action(&mut c, Intent::Tile(Tile::Bluetooth), 5101).unwrap();
    let mut s = observed();
    s.bluetooth.as_mut().unwrap().enabled = false;
    c.observe(s, 5102).unwrap();
    assert_eq!(current(&c).pending_bluetooth, None);
    assert_eq!(
        current(&c).view.card(Tile::Bluetooth).unwrap().checked,
        Some(false)
    );
}
#[test]
fn row_identity_and_source_network_activation_branches() {
    let mut c = shown();
    action(&mut c, Intent::OpenDetail(Detail::Network), 0).unwrap();
    assert!(action(&mut c, Intent::Row(RowAction::Network("2".into())), 0).is_none()); // activating
    assert_eq!(
        action(&mut c, Intent::Row(RowAction::Network("1".into())), 0),
        Some(vec![ServiceRequest::Framework(FrameworkRequest::Network(
            NetworkCommand::Deactivate {
                connection: "/org/example/Connection/1".into(),
                device: "/org/example/Device/1".into()
            }
        ))])
    );
    assert_eq!(
        action(&mut c, Intent::Row(RowAction::Network("3".into())), 0),
        Some(vec![ServiceRequest::Framework(FrameworkRequest::Network(
            NetworkCommand::AddAndActivate {
                device: "/org/example/Device/1".into(),
                specific: "/org/example/AccessPoint/3".into()
            }
        ))])
    );
    let mut n = observed().network.unwrap().networks.pop().unwrap();
    n.security = Security::Password;
    assert!(plan_network_activation(&n).unwrap().close_panel);
    n.connection_path = "/org/example/Connection/9".into();
    assert!(!plan_network_activation(&n).unwrap().close_panel);
    assert!(matches!(
        plan_network_activation(&n).unwrap().request,
        FrameworkRequest::Network(NetworkCommand::Activate { .. })
    ));
    n.device_path.clear();
    assert!(plan_network_activation(&n).is_none());
}
#[test]
fn enterprise_resolver_requires_exact_original_ap_device_and_verified_scan() {
    let mut n = observed().network.unwrap().networks.pop().unwrap();
    n.security = Security::Enterprise;
    let plan = plan_network_activation(&n).unwrap();
    assert!(plan.close_panel);
    let FrameworkRequest::ResolveEnterprise(join) = plan.request else {
        panic!("enterprise resolver");
    };
    let ap = join.access_point().to_owned();
    let device = join.device().to_owned();
    assert!(
        join.resolve(EnterpriseLookup::Scanned {
            access_point: ap.clone(),
            device: "/other".into(),
            scanned_path: "/scanned".into()
        })
        .is_none()
    );
    assert!(
        join.resolve(EnterpriseLookup::Remembered {
            access_point: ap.clone(),
            device: device.clone(),
            interface: "../wlan0".into()
        })
        .is_none()
    );
    let Some(EnterpriseStep::Scan { request, pending }) =
        join.resolve(EnterpriseLookup::Remembered {
            access_point: ap.clone(),
            device: device.clone(),
            interface: "wlan0".into(),
        })
    else {
        panic!("source scan");
    };
    assert_eq!(request, NetworkCommand::ScanInterface("wlan0".into()));
    assert!(
        pending
            .finish_verified_scan("/other", &device, "/scanned".into())
            .is_none()
    );
    assert!(
        pending
            .finish_verified_scan(&ap, &device, "/".into())
            .is_none()
    );
    assert_eq!(
        pending
            .finish_verified_scan(&ap, &device, "/scanned".into())
            .unwrap()
            .arguments(),
        ["--join-wifi", "/scanned"]
    );
}
#[test]
fn volume_media_settings_and_power_rows_are_page_and_capability_bound() {
    let mut c = shown();
    assert!(action(&mut c, Intent::Media(MediaAction::Play), 0).is_none());
    assert!(action(&mut c, Intent::Volume(f64::NAN), 0).is_none());
    assert_eq!(
        action(&mut c, Intent::Volume(0.), 0),
        Some(vec![
            ServiceRequest::Framework(FrameworkRequest::SetVolume(0.)),
            ServiceRequest::Framework(FrameworkRequest::SetMuted(true))
        ])
    );
    action(&mut c, Intent::OpenDetail(Detail::Volume), 0).unwrap();
    assert!(action(&mut c, Intent::Row(RowAction::AudioOutput(1)), 0).is_none());
    assert_eq!(
        action(&mut c, Intent::Row(RowAction::AudioOutput(2)), 0),
        Some(vec![ServiceRequest::Framework(
            FrameworkRequest::SetDefaultOutput(2)
        )])
    );
    assert_eq!(
        action(&mut c, Intent::Settings, 0),
        Some(vec![ServiceRequest::Settings(SettingsRequest::page(
            Detail::Volume
        ))])
    );
    assert!(c.frame().unwrap().is_none());
    c.open_standalone(Detail::Battery, 0).unwrap();
    assert_eq!(
        action(
            &mut c,
            Intent::Row(RowAction::PowerProfile(PowerProfile::Performance)),
            0
        ),
        Some(vec![ServiceRequest::Framework(
            FrameworkRequest::SetPowerProfile(PowerProfile::Performance)
        )])
    );
    assert!(action(&mut c, Intent::Volume(0.5), 0).is_none());
}
#[test]
fn slider_source_math_and_one_shot_power_review() {
    assert_eq!(
        SliderKind::Brightness.pointer(10., 100., 20., true),
        Some(1.)
    );
    assert_eq!(
        SliderKind::Brightness.pointer(90., 100., 20., true),
        Some(100.)
    );
    assert_eq!(
        SliderKind::Brightness.pointer(50., 100., 20., false),
        Some(51.)
    );
    assert_eq!(SliderKind::Volume.wheel(0.5, 0., -120., 0., 0.), Some(0.55));
    assert_eq!(SliderKind::Volume.wheel(0.5, 120., 0., 0., 0.), Some(0.55));
    assert!(
        SliderKind::Volume
            .pointer(f64::NAN, 100., 20., true)
            .is_none()
    );
    assert!(SliderKind::Volume.pointer(10., 20., 20., true).is_none());
    let mut d = PowerReview::default();
    let old = d.open(PowerAction::Restart).unwrap();
    let fresh = d.open(PowerAction::Shutdown).unwrap();
    assert!(d.finish(old, true).is_none());
    assert!(d.finish(fresh, false).is_none());
    assert!(d.finish(fresh, true).is_none());
    let logout = d.open(PowerAction::Logout).unwrap();
    assert_eq!(
        d.finish(logout, true).unwrap().action(),
        PowerAction::Logout
    );
    assert!(d.finish(logout, true).is_none());
}

#[test]
fn passive_bluetooth_remains_visible_without_power_or_device_action_and_clears_pending() {
    let mut c = shown();
    assert!(action(&mut c, Intent::Tile(Tile::Bluetooth), 1).is_some());
    assert!(current(&c).pending_bluetooth.is_some());
    let mut passive = observed();
    passive.bluetooth.as_mut().unwrap().read_only = true;
    c.observe(passive, 2).unwrap();
    let frame = current(&c);
    assert!(frame.pending_bluetooth.is_none());
    let card = frame.view.card(Tile::Bluetooth).unwrap();
    assert_eq!(card.checked, Some(true));
    assert!(!card.enabled);
    assert!(action(&mut c, Intent::Tile(Tile::Bluetooth), 3).is_none());
    assert!(action(&mut c, Intent::OpenDetail(Detail::Bluetooth), 4).is_some());
    let frame = current(&c);
    let detail = frame.detail.unwrap();
    assert_eq!(detail.switch, Some((false, true)));
    assert!(detail.known && detail.body_visible);
    assert_eq!(detail.rows.len(), 1);
    assert!(detail.rows[0].active);
    assert!(!detail.rows[0].enabled);
    assert!(
        detail
            .labels
            .iter()
            .any(|label| label == "Controls unavailable")
    );
    assert!(action(&mut c, Intent::Toggle(false), 5).is_none());
    assert!(
        action(
            &mut c,
            Intent::Row(RowAction::Bluetooth("/org/bluez/hci0/dev_AA".into())),
            6
        )
        .is_none()
    );
}

#[test]
fn passive_manager_overview_retires_full_rows_scan_and_settings_actions() {
    use super::observations::{Domain, ObservationBook, Update};
    let mut book = ObservationBook::default();
    let session = book.begin_session().unwrap();
    let owner = book.bind_owner(session, Domain::Network).unwrap().unwrap();
    let full = observed().network.unwrap();
    book.signal(owner, Update::Network(full.clone())).unwrap();
    let mut c = ControlCenter::default();
    c.sync_observations(&book, 0).unwrap();
    c.open_main(ModulesStyle::Grouped).unwrap();
    let opened = action(&mut c, Intent::OpenDetail(Detail::Network), 1).unwrap();
    assert!(opened.contains(&ServiceRequest::Framework(FrameworkRequest::RequestScan)));
    let old = current(&c).pin;
    let overview = NetworkOverview {
        state: ManagerState::Global,
        last_connectivity: ManagerConnectivity::Limited,
        wireless_hardware_enabled: true,
        wireless_enabled: true,
        primary_kind: PrimaryKind::Ethernet,
    };
    let ticket = book.begin_read(owner).unwrap().unwrap();
    assert!(
        book.finish_read(ticket, Update::NetworkOverview(overview))
            .unwrap()
    );
    assert!(book.snapshot().unwrap().network.is_none());
    assert_eq!(book.snapshot().unwrap().network_overview, Some(overview));
    assert!(c.sync_observations(&book, 2).unwrap().requests.is_empty());
    assert!(c.tick(50_000).unwrap().requests.is_empty());
    assert!(
        c.dispatch(old, Intent::Row(RowAction::StopHotspot), 50_001)
            .unwrap()
            .is_none()
    );
    let detail = current(&c).detail.unwrap();
    assert_eq!(detail.title, "Network");
    assert!(detail.known && detail.switch.is_none() && detail.rows.is_empty());
    assert!(!detail.settings_available);
    assert!(
        detail
            .labels
            .iter()
            .any(|l| l == "Last connectivity check: Limited")
    );
    assert!(
        detail
            .labels
            .iter()
            .any(|l| l == "Primary connection: Ethernet")
    );
    assert!(action(&mut c, Intent::Toggle(false), 50_002).is_none());
    assert!(action(&mut c, Intent::Row(RowAction::Network("1".into())), 50_003).is_none());
    assert!(action(&mut c, Intent::Row(RowAction::StopHotspot), 50_004).is_none());
    assert!(action(&mut c, Intent::Settings, 50_005).is_none());
    c.open_main(ModulesStyle::Grouped).unwrap();
    let frame = current(&c);
    let card = frame.view.card(Tile::Wireless).unwrap();
    assert!(card.manager_overview && !card.enabled && card.checked.is_none());
    assert!(frame.view.card(Tile::Ethernet).is_none()); // type is not device status
    assert!(action(&mut c, Intent::Tile(Tile::Wireless), 50_006).is_none());
    assert!(
        action(&mut c, Intent::OpenDetail(Detail::Network), 50_007)
            .unwrap()
            .is_empty()
    );
    // Raw snapshots can't combine partial info with old actionable rows.
    let conflicting = ServiceState {
        network: Some(full.clone()),
        network_overview: Some(overview),
        ..Default::default()
    };
    assert_eq!(
        conflicting.validate(),
        Err(ObservationError::DuplicateIdentity)
    );
    book.signal(owner, Update::Network(full)).unwrap();
    assert!(book.snapshot().unwrap().network_overview.is_none());
    assert!(book.snapshot().unwrap().network.is_some());
    c.sync_observations(&book, 50_008).unwrap();
    assert!(current(&c).detail.unwrap().settings_available);
}

#[test]
fn passive_network_unknown_owner_and_session_loss_do_not_restore_settings() {
    use super::observations::{Domain, ObservationBook, Update};
    let full = observed().network.unwrap();
    let mut book = ObservationBook::default();
    let session = book.begin_session().unwrap();
    let owner = book.bind_owner(session, Domain::Network).unwrap().unwrap();
    book.signal(owner, Update::Network(full.clone())).unwrap();
    let mut c = ControlCenter::default();
    c.sync_observations(&book, 0).unwrap();
    c.open_main(ModulesStyle::Grouped).unwrap();
    action(&mut c, Intent::OpenDetail(Detail::Network), 1).unwrap();
    let old = current(&c).pin;
    // Legacy never-passive Unknown still allows its pre-existing settings
    // navigation, but selecting the passive route retires that affordance.
    book.signal(owner, Update::Unavailable(Domain::Network))
        .unwrap();
    c.sync_observations(&book, 2).unwrap();
    assert!(current(&c).detail.unwrap().settings_available);
    book.signal(owner, Update::NetworkOverviewUnavailable)
        .unwrap();
    assert!(book.snapshot().unwrap().network_is_passive());
    c.sync_observations(&book, 3).unwrap();
    let assert_passive_unknown = |c: &ControlCenter| {
        let frame = current(c);
        let detail = frame.detail.expect("network detail");
        assert_eq!(detail.title, "Network");
        assert!(!detail.known && !detail.settings_available);
        assert_eq!(detail.title_detail, "Unavailable");
        assert!(detail.switch.is_none() && detail.rows.is_empty());
        assert_eq!(detail.labels, ["Read-only manager overview"]);
    };
    assert_passive_unknown(&c);
    assert!(c.dispatch(old, Intent::Settings, 4).unwrap().is_none());
    assert!(action(&mut c, Intent::Settings, 5).is_none());
    assert!(action(&mut c, Intent::Toggle(false), 6).is_none());
    assert!(action(&mut c, Intent::Row(RowAction::StopHotspot), 7).is_none());
    assert!(c.tick(50_000).unwrap().requests.is_empty());
    c.open_main(ModulesStyle::Grouped).unwrap();
    let frame = current(&c);
    let card = frame.view.card(Tile::Wireless).unwrap();
    assert!(card.manager_overview && !card.enabled && card.checked.is_none());
    assert_eq!(card.status, "Unavailable");
    assert!(
        action(&mut c, Intent::OpenDetail(Detail::Network), 50_001)
            .unwrap()
            .is_empty()
    );

    let passive = NetworkOverview {
        state: ManagerState::Global,
        last_connectivity: ManagerConnectivity::Full,
        wireless_hardware_enabled: true,
        wireless_enabled: true,
        primary_kind: PrimaryKind::Wifi,
    };
    book.signal(owner, Update::NetworkOverview(passive))
        .unwrap();
    c.sync_observations(&book, 50_002).unwrap();
    assert!(current(&c).detail.unwrap().known);
    let old_passive = current(&c).pin;
    let mut malformed = full.clone();
    malformed.networks[0].name = "x".repeat(MAX_TEXT_BYTES + 1);
    assert_eq!(
        book.signal(owner, Update::Network(malformed)),
        Err(super::observations::BookError::Invalid(
            ObservationError::TextLimit
        ))
    );
    assert!(book.snapshot().unwrap().network_is_passive());
    assert!(book.snapshot().unwrap().network_overview.is_none());
    c.sync_observations(&book, 50_003).unwrap();
    assert_passive_unknown(&c);
    assert!(
        c.dispatch(old_passive, Intent::Settings, 50_004)
            .unwrap()
            .is_none()
    );
    assert!(action(&mut c, Intent::Settings, 50_005).is_none());

    assert!(book.lose_owner(owner));
    c.sync_observations(&book, 50_006).unwrap();
    assert_passive_unknown(&c);
    let next = book.bind_owner(session, Domain::Network).unwrap().unwrap();
    assert!(!book.signal(owner, Update::Network(full.clone())).unwrap());
    assert!(book.snapshot().unwrap().network_passive);
    c.sync_observations(&book, 50_007).unwrap();
    assert!(action(&mut c, Intent::Settings, 50_008).is_none());

    assert!(book.revoke_session(session));
    c.sync_observations(&book, 50_009).unwrap();
    assert!(c.frame().unwrap().is_none());
    let replacement = book.begin_session().unwrap();
    assert_ne!(replacement, session);
    assert!(book.snapshot().unwrap().network_passive);
    assert!(book.snapshot().unwrap().network_overview.is_none());
    c.sync_observations(&book, 50_010).unwrap();
    c.open_standalone(Detail::Network, 50_011).unwrap();
    assert_passive_unknown(&c);
    assert!(action(&mut c, Intent::Settings, 50_012).is_none());

    // Even a newly constructed book with no prior observations must not
    // make this existing passive UI route actionable. Its true snapshot stays
    // untouched so another domain's typed review still compares exactly.
    let mut recreated = ObservationBook::default();
    let s = recreated.begin_session().unwrap();
    let n = recreated.bind_owner(s, Domain::Network).unwrap().unwrap();
    let appearance = recreated
        .bind_owner(s, Domain::Appearance)
        .unwrap()
        .unwrap();
    recreated
        .signal(appearance, Update::Appearance(false))
        .unwrap();
    assert!(!recreated.snapshot().unwrap().network_passive);
    c.sync_observations(&recreated, 50_013).unwrap();
    c.open_standalone(Detail::Network, 50_014).unwrap();
    assert_passive_unknown(&c);
    assert!(action(&mut c, Intent::Settings, 50_015).is_none());
    c.open_main(ModulesStyle::Grouped).unwrap();
    #[cfg(feature = "dbus")]
    {
        let pin = current(&c).pin;
        let token = c
            .review_bool(&recreated, appearance, pin, Tile::DarkMode, 50_016)
            .unwrap()
            .unwrap();
        assert!(token.consume(&c, &recreated, appearance).is_some());
    }
    #[cfg(not(feature = "dbus"))]
    assert!(action(&mut c, Intent::Tile(Tile::DarkMode), 50_016).is_some());
    let stale_owner_frame = current(&c).pin;
    // Even a valid *unscoped* full snapshot is not an independent verified
    // Network owner observation and must not restore controls.
    c.observe(
        ServiceState {
            network: Some(full.clone()),
            ..Default::default()
        },
        50_017,
    )
    .unwrap();
    c.open_standalone(Detail::Network, 50_018).unwrap();
    assert_passive_unknown(&c);
    assert!(action(&mut c, Intent::Settings, 50_019).is_none());
    c.sync_observations(&recreated, 50_020).unwrap();
    c.open_standalone(Detail::Network, 50_021).unwrap();
    let passive_unknown_pin = current(&c).pin;
    assert!(!book.signal(next, Update::Network(full.clone())).unwrap());
    recreated.signal(n, Update::Network(full)).unwrap();
    assert!(!recreated.snapshot().unwrap().network_passive);
    c.sync_observations(&recreated, 50_022).unwrap();
    let detail = current(&c).detail.unwrap();
    assert!(
        detail.known
            && detail.settings_available
            && detail.switch.is_some()
            && !detail.rows.is_empty()
    );
    assert!(
        c.dispatch(stale_owner_frame, Intent::Settings, 50_023)
            .unwrap()
            .is_none()
    );
    assert!(
        c.dispatch(passive_unknown_pin, Intent::Settings, 50_024)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        action(&mut c, Intent::Settings, 50_025).unwrap().as_slice(),
        [ServiceRequest::Settings(_)]
    ));
}

#[test]
fn initial_absent_passive_owner_selection_is_inert_and_exact() {
    use super::observations::{Domain, ObservationBook, Update};
    let mut book = ObservationBook::default();
    let old_session = book.begin_session().unwrap();
    let current_session = book.begin_session().unwrap();
    assert!(!book.select_network_overview_route(old_session, None));
    assert!(!book.snapshot().unwrap().network_is_passive());
    assert!(book.select_network_overview_route(current_session, None));
    assert!(book.select_network_overview_route(current_session, None));
    assert!(book.owner_pin(Domain::Network).is_none());
    assert!(book.snapshot().unwrap().network_is_passive());
    assert!(book.snapshot().unwrap().network_overview.is_none());
    let mut c = ControlCenter::default();
    c.sync_observations(&book, 0).unwrap();
    c.open_main(ModulesStyle::Grouped).unwrap();
    let frame = current(&c);
    let tile = frame.view.card(Tile::Wireless).unwrap();
    assert!(tile.manager_overview && !tile.enabled);
    assert_eq!(tile.status, "Unavailable");
    assert!(
        action(&mut c, Intent::OpenDetail(Detail::Network), 1)
            .unwrap()
            .is_empty()
    );
    assert!(!current(&c).detail.unwrap().settings_available);
    assert!(action(&mut c, Intent::Settings, 2).is_none());

    let old = book
        .bind_owner(current_session, Domain::Network)
        .unwrap()
        .unwrap();
    let ticket = book.begin_read(old).unwrap().unwrap();
    assert!(!book.select_network_overview_route(current_session, None)); // owner no longer absent
    assert!(book.ticket_current(ticket));
    assert!(book.select_network_overview_route(current_session, Some(old)));
    assert!(book.owner_pin(Domain::Network).is_none());
    assert!(
        !book
            .finish_read(ticket, Update::Network(observed().network.unwrap()))
            .unwrap()
    );
    let replacement = book
        .bind_owner(current_session, Domain::Network)
        .unwrap()
        .unwrap();
    assert!(!book.select_network_overview_route(current_session, Some(old)));
    assert_eq!(book.owner_pin(Domain::Network), Some(replacement));
    book.signal(replacement, Update::Network(observed().network.unwrap()))
        .unwrap();
    assert!(!book.snapshot().unwrap().network_is_passive());
    c.sync_observations(&book, 3).unwrap();
    assert!(current(&c).detail.unwrap().settings_available);
}

// SPDX-License-Identifier: GPL-3.0-only
use super::*;
#[cfg(feature = "ui-tests")]
use gpui::AppContext;
use jiff::{
    civil::{date, datetime},
    tz::Offset,
};
use std::time::UNIX_EPOCH;

fn prefs(seconds: bool) -> ClockPreferences {
    ClockPreferences {
        twenty_four_hour: true,
        show_date: false,
        show_seconds: seconds,
    }
}

fn config(seconds: bool, zone: TimeZone) -> LiveClockConfig {
    LiveClockConfig::new(
        prefs(seconds),
        Locale::new("en_US"),
        ClockZone::Explicit(zone),
    )
}

fn wall(text: &str) -> SystemTime {
    SystemTime::try_from(text.parse::<Timestamp>().unwrap()).unwrap()
}

#[test]
fn local_midnight_and_exact_submillisecond_boundary() {
    let config = config(
        false,
        TimeZone::fixed(Offset::from_seconds(5 * 3600).unwrap()),
    );
    let now = wall("2024-02-28T18:59:59.999999999Z");
    let (value, wait) = config.sample(now).unwrap();
    assert_eq!(value, datetime(2024, 2, 28, 23, 59, 59, 999_999_999));
    assert_eq!(wait, Duration::from_nanos(1));
    let (value, wait) = config.sample(now + Duration::from_nanos(1)).unwrap();
    assert_eq!(value.date(), date(2024, 2, 29));
    assert_eq!(value, datetime(2024, 2, 29, 0, 0, 0, 0));
    assert_eq!(wait, Duration::from_secs(60));
}

#[test]
fn seconds_and_minutes_follow_fresh_wall_time_across_clock_changes() {
    let config = config(true, TimeZone::UTC);
    let (_, delay) = config.sample(wall("1969-12-31T23:59:59.9995Z")).unwrap();
    assert_eq!(delay, Duration::from_micros(500));
    let (value, delay) = config
        .sample(UNIX_EPOCH + Duration::from_millis(10_125))
        .unwrap();
    assert_eq!(value, datetime(1970, 1, 1, 0, 0, 10, 125_000_000));
    assert_eq!(delay, Duration::from_millis(875));
    let (value, delay) = config
        .sample(UNIX_EPOCH - Duration::from_millis(125))
        .unwrap();
    assert_eq!(value, datetime(1969, 12, 31, 23, 59, 59, 875_000_000));
    assert_eq!(delay, Duration::from_millis(125));
}

#[test]
fn daylight_saving_transition_uses_real_local_time_not_arithmetic() {
    let zone = TimeZone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap();
    let config = config(false, zone);
    let (before, delay) = config.sample(wall("2024-03-10T06:59:59.999Z")).unwrap();
    assert_eq!(before, datetime(2024, 3, 10, 1, 59, 59, 999_000_000));
    assert_eq!(delay, Duration::from_millis(1));
    let (after, delay) = config.sample(wall("2024-03-10T07:00:00Z")).unwrap();
    assert_eq!(after, datetime(2024, 3, 10, 3, 0, 0, 0));
    assert_eq!(delay, Duration::from_secs(60));
}

#[test]
fn unknown_timezone_is_unavailable_no_silent_utc_fallback() {
    let config = config(false, TimeZone::unknown());
    assert!(config.sample(UNIX_EPOCH).is_none());
}

#[test]
fn source_existing_settings_are_read_only_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shell.conf");
    let mut settings = Settings::new(&path);
    let locale = Locale::new("en_US");
    let cfg = LiveClockConfig::from_settings(
        &settings,
        locale.clone(),
        ClockZone::Explicit(TimeZone::UTC),
    );
    assert!(cfg.preferences.show_date);
    assert!(!cfg.preferences.show_seconds);
    settings.set_bool("MenuBar/ShowClockDate", false);
    settings.set_bool("MenuBar/ShowClockSeconds", true);
    let cfg = LiveClockConfig::from_settings(&settings, locale, ClockZone::Explicit(TimeZone::UTC));
    assert!(!cfg.preferences.show_date);
    assert!(cfg.preferences.show_seconds);
    assert!(!path.exists());
}
#[cfg(feature = "ui-tests")]
#[gpui::test]
fn production_clock_entity_owns_one_rearmed_task_and_retirement(cx: &mut gpui::TestAppContext) {
    let executor = cx.background_executor.clone();
    executor.allow_parking();
    let initial_config = config(false, TimeZone::UTC);
    let now = executor.utc_now();
    let (current, delay) = initial_config.sample(now).unwrap();
    let first = initial_config
        .preferences
        .format(current, &initial_config.locale);
    let clock = cx.update(|cx| cx.new(|cx| LivePanelClock::new(initial_config, cx)));
    cx.update(|cx| {
        let live = clock.read(cx);
        assert_eq!(live.text(), Some(first.as_str()));
        assert_eq!(live.date(), Some(current.date()));
        assert!(live.task.is_some());
        assert_eq!(live.epoch, 1);
    });
    executor.run_until_parked();
    executor.advance_clock(delay);
    executor.run_until_parked();
    cx.update(|cx| {
        let live = clock.read(cx);
        assert!(live.task.is_some());
        assert_eq!(live.epoch, 2);
        assert_ne!(live.text(), Some(first.as_str()));
    });

    // Change preferences mid-period; old minute task must never win.
    cx.update(|cx| {
        clock.update(cx, |live, cx| {
            assert!(live.reconfigure(config(true, TimeZone::UTC), cx));
            assert_eq!(live.epoch, 3);
            assert!(live.text().unwrap().len() > first.len());
            let current = live.text().unwrap().to_owned();
            live.on_timer(2, cx);
            assert_eq!(live.epoch, 3);
            assert_eq!(live.text(), Some(current.as_str()));
        })
    });
    executor.run_until_parked();
    executor.advance_clock(Duration::from_secs(1));
    executor.run_until_parked();
    cx.update(|cx| {
        clock.update(cx, |live, cx| {
            assert_eq!(live.epoch, 4);
            assert!(live.retire(cx));
            assert!(live.task.is_none());
            assert!(!live.retire(cx));
            assert!(!live.reconfigure(config(false, TimeZone::UTC), cx));
            assert!(!live.refresh_now(cx));
            live.on_timer(4, cx);
            assert!(live.text().is_none());
        })
    });
    executor.advance_clock(Duration::from_secs(120));
    executor.run_until_parked();
    cx.update(|cx| {
        let live = clock.read(cx);
        assert_eq!(live.text(), None);
        assert_eq!(live.date(), None);
        assert!(live.task.is_none());
        assert!(live.presentation().is_none());
        assert_eq!(live.epoch, 4);
    });
    executor.forbid_parking();
}

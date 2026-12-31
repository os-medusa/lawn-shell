// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use lawn_toolkit::base::locale::{CalendarDate, ClockTime};

#[test]
fn verified_native_short_date_is_recorded_local_time_in_explicit_locale() {
    // The test command runs with TZ=UTC; no live time, host locale or account.
    let explicit = Locale::new("en_US");
    let seconds = 1_760_000_000;
    let date = DateTime::from_seconds_since_epoch(seconds);
    assert_eq!(
        date.date,
        CalendarDate {
            year: 2025,
            month: 10,
            day: 9
        }
    );
    assert_eq!(
        date.time,
        ClockTime {
            hour: 8,
            minute: 53,
            second: 20,
            millisecond: 0
        }
    );
    assert_eq!(date.utc_offset, 0);
    let expected = explicit.format_date_time(&date, FormatType::Short);
    assert!(!expected.is_empty());
    assert_eq!(format_short_date(seconds, &explicit), expected);
    let other = Locale::new("ru_RU");
    let localized = format_short_date(seconds, &other);
    assert_eq!(localized, other.format_date_time(&date, FormatType::Short));
    assert_ne!(expected, localized);
    eprintln!("native ICU UTC en_US={expected:?}; ru_RU={localized:?}");
}

#[test]
fn native_binding_uses_original_negative_epoch_floor_and_not_wall_time() {
    let locale = Locale::new("en_US");
    let date = DateTime::from_seconds_since_epoch(-2);
    assert_eq!(
        date.date,
        CalendarDate {
            year: 1969,
            month: 12,
            day: 31
        }
    );
    assert_eq!(
        date.time,
        ClockTime {
            hour: 23,
            minute: 59,
            second: 58,
            millisecond: 0
        }
    );
    let expected = locale.format_date_time(&date, FormatType::Short);
    let label = native_label(Some(-1001), 2_000_000_000, &locale, |_| {
        panic!("absolute label must not call translator")
    });
    assert!(!label.is_empty());
    assert_eq!(label, expected);
    eprintln!("native ICU UTC negative epoch={label:?}");
}

#[test]
fn native_binding_keeps_relative_translation_seam_and_missing_empty() {
    let locale = Locale::new("C");
    assert_eq!(
        native_label(Some(0), 30_000, &locale, |message| {
            assert_eq!(
                message,
                Message::Plural {
                    one: "{n} minute ago",
                    many: "{n} minutes ago",
                    n: 1
                }
            );
            message.neutral_pattern().into()
        }),
        "1 minute ago"
    );
    assert_eq!(
        native_label(None, 0, &locale, |_| panic!(
            "missing time must not translate"
        )),
        ""
    );
}

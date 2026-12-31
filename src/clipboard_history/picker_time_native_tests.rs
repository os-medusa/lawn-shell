// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use crate::clipboard_history::content::{ClipboardEntry, Kind};
use lawn_toolkit::base::locale::ClockTime;
fn image(copied: Option<i64>) -> ClipboardEntry {
    ClipboardEntry {
        key: "fixture".into(),
        kind: Kind::Image,
        copied,
        image_type: "image/png".into(),
        ..Default::default()
    }
}
#[test]
fn source_recorded_short_time_uses_explicit_native_locale() {
    // Command uses TZ=UTC and LC_ALL=C; no real wall clock or account locale.
    let en = Locale::new("en_US");
    let ru = Locale::new("ru_RU");
    let seconds = 1_760_000_000;
    let time = ClockTime {
        hour: 8,
        minute: 53,
        second: 20,
        millisecond: 0,
    };
    assert_eq!(DateTime::from_seconds_since_epoch(seconds).time, time);
    let expected = en.format_time(time, FormatType::Short);
    let other = ru.format_time(time, FormatType::Short);
    assert_eq!(format_short_time(seconds, &en), expected);
    assert_eq!(format_short_time(seconds, &ru), other);
    assert_ne!(expected, other);
    assert_eq!(
        native_title(&image(Some(seconds * 1000 + 999)), &en, |m| m
            .neutral_pattern()
            .into()),
        format!("Image, {expected}")
    );
}
#[test]
fn source_negative_epoch_milliseconds_truncate_toward_zero_not_floor() {
    let locale = Locale::new("en_US");
    let midnight = locale.format_time(
        ClockTime {
            hour: 0,
            minute: 0,
            second: 0,
            millisecond: 0,
        },
        FormatType::Short,
    );
    let previous = locale.format_time(
        ClockTime {
            hour: 23,
            minute: 59,
            second: 59,
            millisecond: 0,
        },
        FormatType::Short,
    );
    assert_ne!(midnight, previous);
    assert_eq!(
        native_title(&image(Some(-999)), &locale, |m| m.neutral_pattern().into()),
        format!("Image, {midnight}")
    );
    assert_eq!(
        native_title(&image(Some(-1001)), &locale, |m| m.neutral_pattern().into()),
        format!("Image, {previous}")
    );
    assert_eq!(
        native_title(&image(None), &locale, |m| m.neutral_pattern().into()),
        "Image, "
    );
}

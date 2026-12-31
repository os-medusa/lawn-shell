// SPDX-License-Identifier: GPL-3.0-only
use super::*;

const NOW: i64 = 1_760_000_000_000;

fn age(ms: i64) -> FriendlyTime {
    classify(Some(NOW - ms), NOW)
}

#[test]
fn missing_future_and_original_examples() {
    assert_eq!(classify(None, NOW), FriendlyTime::Missing);
    assert_eq!(classify(Some(NOW + 50_000), NOW), FriendlyTime::Now);
    assert_eq!(age(20_000), FriendlyTime::Now);
    assert_eq!(age(60_000), FriendlyTime::Minutes(1));
    assert_eq!(age(5 * 60_000), FriendlyTime::Minutes(5));
    assert_eq!(age(90 * 60_000), FriendlyTime::Hours(2));
    assert_eq!(age(30 * 3_600_000), FriendlyTime::Days(1));
    assert_eq!(age(3 * 86_400_000), FriendlyTime::Days(3));
}

#[test]
fn source_rounding_boundaries_are_staged_not_single_division() {
    assert_eq!(age(29_999), FriendlyTime::Now);
    assert_eq!(age(30_000), FriendlyTime::Minutes(1));
    assert_eq!(age(89_999), FriendlyTime::Minutes(1));
    assert_eq!(age(90_000), FriendlyTime::Minutes(2));
    assert_eq!(age(59 * 60_000 + 29_999), FriendlyTime::Minutes(59));
    assert_eq!(age(59 * 60_000 + 30_000), FriendlyTime::Hours(1));
    // Minutes round first, so the 90-minute rounded threshold is 89m30s.
    assert_eq!(age(89 * 60_000 + 29_999), FriendlyTime::Hours(1));
    assert_eq!(age(89 * 60_000 + 30_000), FriendlyTime::Hours(2));
    let day_threshold = (23 * 3600 + 29 * 60 + 30) * 1000;
    assert_eq!(age(day_threshold - 1), FriendlyTime::Hours(23));
    assert_eq!(age(day_threshold), FriendlyTime::Days(1));
    let date_threshold = (10 * 86400 + 11 * 3600 + 29 * 60 + 30) * 1000;
    assert_eq!(age(date_threshold - 1), FriendlyTime::Days(10));
    assert_eq!(
        age(date_threshold),
        FriendlyTime::ShortDateTime((NOW - date_threshold).div_euclid(1000))
    );
}

#[test]
fn extreme_and_negative_epoch_values_do_not_overflow() {
    assert_eq!(classify(Some(i64::MAX), i64::MIN), FriendlyTime::Now);
    assert_eq!(
        classify(Some(i64::MIN), i64::MAX),
        FriendlyTime::ShortDateTime(i64::MIN.div_euclid(1000))
    );
    assert_eq!(
        classify(Some(-1), 2_000_000_000),
        FriendlyTime::ShortDateTime(-1)
    );
    assert_eq!(
        classify(Some(-1001), 2_000_000_000),
        FriendlyTime::ShortDateTime(-2)
    );
}

#[test]
fn explicit_locale_translation_and_short_date_seams() {
    let locale = Locale::new("ar_EG");
    let label = FriendlyTime::Minutes(5).label_with(
        &locale,
        |message| {
            assert_eq!(
                message,
                Message::Plural {
                    one: "{n} minute ago",
                    many: "{n} minutes ago",
                    n: 5
                }
            );
            "five = {n}".to_owned()
        },
        |_, _| panic!("relative labels must not format a date"),
    );
    assert_eq!(label, format!("five = {}", locale.format_integer(5)));
    let label = FriendlyTime::ShortDateTime(-2).label_with(
        &locale,
        |_| panic!("absolute date must not translate relative msgids"),
        |seconds, passed| {
            assert_eq!(seconds, -2);
            assert_eq!(passed.name(), locale.name());
            "short date".into()
        },
    );
    assert_eq!(label, "short date");
    assert_eq!(
        FriendlyTime::Missing.label_with(&locale, |_| panic!("missing"), |_, _| panic!("missing")),
        ""
    );
}

#[test]
fn neutral_msgids_match_source_pairs() {
    let locale = Locale::new("C");
    let label = |time: FriendlyTime| {
        time.label_with(
            &locale,
            |m| m.neutral_pattern().into(),
            |_, _| panic!("relative"),
        )
    };
    assert_eq!(label(FriendlyTime::Now), "Now");
    assert_eq!(label(FriendlyTime::Minutes(1)), "1 minute ago");
    assert_eq!(label(FriendlyTime::Minutes(2)), "2 minutes ago");
    assert_eq!(label(FriendlyTime::Hours(1)), "1 hour ago");
    assert_eq!(label(FriendlyTime::Hours(2)), "2 hours ago");
    assert_eq!(label(FriendlyTime::Days(1)), "1 day ago");
    assert_eq!(label(FriendlyTime::Days(2)), "2 days ago");
}

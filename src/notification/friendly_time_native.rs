// SPDX-License-Identifier: GPL-3.0-only
//! Native Toolkit short-date formatting for recorded notification history.
//! This optional adapter uses the same local epoch conversion and Short
//! format as lawn-compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321
//! src/shell/notification/notification_models.rs::friendly_time.
//! The locale and wall clock are explicit; the local timezone is the
//! runtime's native timezone, as in the original Toolkit implementation.
use super::friendly_time::{Message, classify};
use lawn_toolkit::base::locale::{DateTime, FormatType, Locale};

pub fn format_short_date(epoch_seconds: i64, locale: &Locale) -> String {
    locale.format_date_time(
        &DateTime::from_seconds_since_epoch(epoch_seconds),
        FormatType::Short,
    )
}

pub fn native_label(
    created_ms: Option<i64>,
    wall_ms: i64,
    locale: &Locale,
    translate: impl FnOnce(Message) -> String,
) -> String {
    classify(created_ms, wall_ms).label_with(locale, translate, format_short_date)
}

#[cfg(test)]
#[path = "friendly_time_native_tests.rs"]
mod tests;

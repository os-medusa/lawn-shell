// SPDX-License-Identifier: GPL-3.0-only
//! Optional native Toolkit binding of the source clipboard image timestamp.
//! Pinned lawn-compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321,
//! src/shell/clipboard/clipboard_history.rs::title. The caller supplies the
//! exact locale and recorded timestamp; local timezone conversion follows
//! Toolkit original behavior, not a live clock or host account locale read.
use super::{
    content::ClipboardEntry,
    picker::{TitleMessage, title},
};
use lawn_toolkit::base::locale::{DateTime, FormatType, Locale};

/// `epoch_seconds` is supplied by the source-compatible pure title model
/// (recorded milliseconds / 1000, truncation toward zero including negatives).
pub fn format_short_time(epoch_seconds: i64, locale: &Locale) -> String {
    let local = DateTime::from_seconds_since_epoch(epoch_seconds);
    if !local.date.is_valid() || !local.time.is_valid() {
        return String::new();
    }
    locale.format_time(local.time, FormatType::Short)
}
/// The existing neutral caller/translation seam remains unchanged without
/// the feature. Native callers can bind this adapter directly.
pub fn native_title(
    entry: &ClipboardEntry,
    locale: &Locale,
    translate: impl FnOnce(TitleMessage) -> String,
) -> String {
    title(entry, locale, translate, format_short_time)
}

#[cfg(test)]
#[path = "picker_time_native_tests.rs"]
mod tests;

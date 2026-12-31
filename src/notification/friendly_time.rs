// SPDX-License-Identifier: GPL-3.0-only
// Historical source notice (Lawn Compositor SOURCE-NOTICES.txt):
// Copyright 2026 Reion Wong <reionwong@gmail.com>
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file. Original terms: LICENSES/Cutefish-BSD-3-Clause.txt.
//! Recorded-notification time projection, adapted from
//! lawn-compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321
//! src/shell/notification/notification_models.rs::friendly_time.
//!
//! Wall time, locale, translation and local short-date formatting are supplied
//! by the owning runtime. This module never reads the system clock, the system
//! locale, or a locale catalog. Toolkit's native-locale date formatter is an
//! explicit deferred runtime dependency, not an invented date representation.
use lawn_toolkit::base::{i18n, locale::Locale};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FriendlyTime {
    Missing,
    Now,
    Minutes(u8),
    Hours(u8),
    Days(u8),
    /// Recorded Unix epoch seconds for Toolkit's local Short date/time format.
    ShortDateTime(i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    Now,
    Plural {
        one: &'static str,
        many: &'static str,
        n: u64,
    },
}

impl Message {
    /// Neutral untranslated source msgid, for a caller without a catalog.
    pub fn neutral_pattern(self) -> &'static str {
        match self {
            Self::Now => "Now",
            Self::Plural { one, many, n } => {
                if n == 1 {
                    one
                } else {
                    many
                }
            }
        }
    }
}

// Positive nearest integer with half ties rounded up. Splitting quotient
// and remainder avoids overflowing even at the ends of i64.
fn round_positive(value: i64, divisor: i64) -> i64 {
    value / divisor + i64::from(value % divisor >= divisor / 2)
}

/// Match the source's sequential rounded minutes, hours and days, rather
/// than rounding a single elapsed-time division at each threshold.
pub fn classify(created_ms: Option<i64>, wall_ms: i64) -> FriendlyTime {
    let Some(created) = created_ms else {
        return FriendlyTime::Missing;
    };
    // Source uses saturated difference and whole seconds. A future stamp
    // also falls into Now, irrespective of the magnitude of clock skew.
    let seconds = wall_ms.saturating_sub(created).max(0) / 1000;
    let minutes = round_positive(seconds, 60);
    if minutes < 1 {
        return FriendlyTime::Now;
    }
    if minutes < 60 {
        return FriendlyTime::Minutes(minutes as u8);
    }
    let hours = round_positive(minutes, 60);
    if hours < 24 {
        return FriendlyTime::Hours(hours as u8);
    }
    let days = round_positive(hours, 24);
    if days <= 10 {
        return FriendlyTime::Days(days as u8);
    }
    // Unix seconds are floored for negative recorded milliseconds, exactly as
    // the source's DateTime::from_seconds_since_epoch argument.
    FriendlyTime::ShortDateTime(created.div_euclid(1000))
}

impl FriendlyTime {
    /// Project to a display label using Toolkit's named argument substitution
    /// and the caller's exact Locale. The translator receives source singular
    /// and plural msgids plus count and returns the selected translated pattern
    /// (or an already formatted label when the runtime translation API does
    /// so). Short dates are delegated to the runtime's native formatter; the
    /// intended binding is Toolkit DateTime::from_seconds_since_epoch and
    /// Locale::format_date_time(..., FormatType::Short).
    pub fn label_with(
        self,
        locale: &Locale,
        translate: impl FnOnce(Message) -> String,
        short_date: impl FnOnce(i64, &Locale) -> String,
    ) -> String {
        let (one, many, n) = match self {
            Self::Missing => return String::new(),
            Self::Now => return translate(Message::Now),
            Self::Minutes(n) => ("{n} minute ago", "{n} minutes ago", n),
            Self::Hours(n) => ("{n} hour ago", "{n} hours ago", n),
            Self::Days(n) => ("{n} day ago", "{n} days ago", n),
            Self::ShortDateTime(seconds) => return short_date(seconds, locale),
        };
        let pattern = translate(Message::Plural {
            one,
            many,
            n: u64::from(n),
        });
        let number = locale.format_integer(i64::from(n));
        i18n::format(&pattern, &[("n", &number)])
    }
}

#[cfg(test)]
#[path = "friendly_time_tests.rs"]
mod tests;

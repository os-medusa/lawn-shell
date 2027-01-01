// SPDX-License-Identifier: GPL-3.0-only
//! Source panel fallback clock pattern and Toolkit formatting; caller
//! explicitly supplies civil local/UTC time and Locale. No system reads,
//! new clock timer, dynamic ICU loader or timezone inference.
use jiff::civil::DateTime as CivilDateTime;
use lawn_toolkit::base::locale::Locale;
#[cfg(feature = "native-locale")]
use lawn_toolkit::base::locale::{CalendarDate, ClockTime, DateTime};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClockPreferences {
    pub twenty_four_hour: bool,
    pub show_date: bool,
    pub show_seconds: bool,
}
impl ClockPreferences {
    /// Exact fallback from lawn-panel clock_format.rs. Native locale-specific
    /// ICU skeleton generation is not yet exposed by the shared Toolkit.
    pub fn fallback_pattern(self) -> String {
        let mut pattern = if self.show_date {
            "ddd MMM d  ".to_owned()
        } else {
            String::new()
        };
        pattern.push_str(if self.twenty_four_hour {
            "HH:mm"
        } else {
            "h:mm"
        });
        if self.show_seconds {
            pattern.push_str(":ss");
        }
        if !self.twenty_four_hour {
            pattern.push_str(" AP");
        }
        pattern
    }
    #[cfg(feature = "native-locale")]
    pub fn format(self, value: CivilDateTime, locale: &Locale) -> String {
        let dt = DateTime::utc(
            CalendarDate {
                year: i32::from(value.year()),
                month: i32::from(value.month()),
                day: i32::from(value.day()),
            },
            ClockTime {
                hour: i32::from(value.hour()),
                minute: i32::from(value.minute()),
                second: i32::from(value.second()),
                millisecond: 0,
            },
        );
        locale.format_date_time_pattern(&dt, &self.fallback_pattern())
    }
    /// Without native-locale the source fallback is deterministic English
    /// date names and ASCII time. Do not claim localized skeleton parity.
    #[cfg(not(feature = "native-locale"))]
    pub fn format(self, value: CivilDateTime, _locale: &Locale) -> String {
        const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let mut result = if self.show_date {
            format!(
                "{} {} {}  ",
                WEEKDAYS[value.weekday().to_monday_zero_offset() as usize],
                MONTHS[(value.month() - 1) as usize],
                value.day()
            )
        } else {
            String::new()
        };
        let hour = value.hour();
        if self.twenty_four_hour {
            result.push_str(&format!("{hour:02}:{:02}", value.minute()));
        } else {
            result.push_str(&format!(
                "{}:{:02}",
                if hour % 12 == 0 { 12 } else { hour % 12 },
                value.minute()
            ));
        }
        if self.show_seconds {
            result.push_str(&format!(":{:02}", value.second()));
        }
        if !self.twenty_four_hour {
            result.push_str(if hour < 12 { " AM" } else { " PM" });
        }
        result
    }
    /// Derive the next tick delay from explicit caller-owned wall time. Does
    /// not arm a timer; the shared foreground host owns timer reconciliation.
    pub fn next_tick_millis(self, seconds: u8, millis: u16) -> Option<u32> {
        if seconds > 59 || millis > 999 {
            return None;
        }
        let elapsed = u32::from(millis)
            + if self.show_seconds {
                0
            } else {
                u32::from(seconds) * 1000
            };
        Some(if self.show_seconds {
            1000 - elapsed
        } else {
            60_000 - elapsed
        })
    }
}

/// Passive clock text with a single presentation lifetime. The caller owns
/// the civil time, locale, and scheduling; this state never reads a system
/// clock or arms a timer. Retirement is terminal for this instance.
pub struct ClockPresentation {
    preferences: ClockPreferences,
    text: Option<String>,
}
impl ClockPresentation {
    pub fn new(preferences: ClockPreferences, value: CivilDateTime, locale: &Locale) -> Self {
        Self {
            preferences,
            text: Some(preferences.format(value, locale)),
        }
    }

    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    /// True only when a live presentation's displayed text changes.
    pub fn observe(&mut self, value: CivilDateTime, locale: &Locale) -> bool {
        let Some(text) = &mut self.text else {
            return false;
        };
        let next = self.preferences.format(value, locale);
        if *text == next {
            return false;
        }
        *text = next;
        true
    }

    /// Withdraw the text once; late observations cannot restore it.
    pub fn retire(&mut self) -> bool {
        self.text.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::datetime;
    #[test]
    fn source_patterns_and_exact_numeric_time() {
        let value = datetime(2024, 2, 29, 13, 4, 5, 0);
        let l = Locale::new("en_US");
        let m = ClockPreferences {
            twenty_four_hour: true,
            show_date: false,
            show_seconds: true,
        };
        assert_eq!(m.fallback_pattern(), "HH:mm:ss");
        assert_eq!(m.format(value, &l), "13:04:05");
        let with_date = ClockPreferences {
            twenty_four_hour: false,
            show_date: true,
            show_seconds: false,
        };
        assert_eq!(with_date.fallback_pattern(), "ddd MMM d  h:mm AP");
        let label = with_date.format(value, &l);
        assert!(label.contains("1:04"));
        assert!(label.contains("PM"));
    }
    #[test]
    fn caller_driven_tick_deadline() {
        let mut prefs = ClockPreferences {
            twenty_four_hour: true,
            show_date: false,
            show_seconds: false,
        };
        assert_eq!(prefs.next_tick_millis(59, 999), Some(1));
        assert_eq!(prefs.next_tick_millis(0, 0), Some(60_000));
        prefs.show_seconds = true;
        assert_eq!(prefs.next_tick_millis(43, 200), Some(800));
        assert_eq!(prefs.next_tick_millis(60, 0), None);
    }

    #[test]
    fn passive_clock_observes_changed_minutes_and_retires_once() {
        let locale = Locale::new("en_US");
        let preferences = ClockPreferences {
            twenty_four_hour: true,
            show_date: false,
            show_seconds: false,
        };
        let at = |minute, second, nanos| datetime(2024, 2, 29, 12, minute, second, nanos);
        let mut clock = ClockPresentation::new(preferences, at(34, 0, 0), &locale);
        assert_eq!(clock.text(), Some("12:34"));
        assert!(!clock.observe(at(34, 59, 999_000_000), &locale));
        assert_eq!(clock.text(), Some("12:34"));
        assert_eq!(preferences.next_tick_millis(59, 999), Some(1));
        assert!(clock.observe(at(35, 0, 0), &locale));
        assert_eq!(clock.text(), Some("12:35"));
        assert!(!clock.observe(at(35, 1, 0), &locale));
        assert!(clock.retire());
        assert_eq!(clock.text(), None);
        assert!(!clock.retire());
        assert!(!clock.observe(at(36, 0, 0), &locale));
        assert_eq!(clock.text(), None);

        let replacement = ClockPresentation::new(preferences, at(36, 0, 0), &locale);
        assert_eq!(replacement.text(), Some("12:36"));
        assert!(!clock.observe(at(37, 0, 0), &locale));
        assert_eq!(clock.text(), None);
        assert_eq!(replacement.text(), Some("12:36"));
    }
}

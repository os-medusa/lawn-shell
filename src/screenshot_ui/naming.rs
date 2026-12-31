// SPDX-License-Identifier: GPL-3.0-only
//! Source-informed basename spelling, not an allocator or file operation.
//! lawn-compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321
//! src/shell/screenshot/{recording_owner.rs::timestamp, SavingNames,
//! native_runtime.rs::prepare_delivery, publish_png}. Original source
//! notice: Copyright 2026 Reion Wong; see LICENSES/Cutefish-BSD-3-Clause.txt.
//! The future authorized result owner supplies the already resolved local
//! civil timestamp and candidate ordinal; Shell never reads a clock, time
//! zone, environment, destination or file in this helper.
use super::model::Kind;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CivilTimestamp {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}
impl CivilTimestamp {
    fn valid(self) -> bool {
        let leap = self.year.is_multiple_of(4)
            && (!self.year.is_multiple_of(100) || self.year.is_multiple_of(400));
        let days = match self.month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => return false,
        };
        (1..=9999).contains(&self.year)
            && (1..=days).contains(&self.day)
            && self.hour <= 23
            && self.minute <= 59
            && self.second <= 59
    }
}
/// Candidate 1 is bare; the source starts collision suffixes at (2).
/// No collision check/reservation or permission is represented by this
/// returned display-only basename.
pub(super) fn basename(kind: Kind, at: CivilTimestamp, ordinal: u64) -> Option<String> {
    if !at.valid() || ordinal == 0 {
        return None;
    }
    let (prefix, suffix) = match kind {
        Kind::Image => ("Screenshot", "png"),
        Kind::Video => ("Screen Recording", "mp4"),
    };
    let stem = format!(
        "{prefix} {:04}-{:02}-{:02} at {:02}.{:02}.{:02}",
        at.year, at.month, at.day, at.hour, at.minute, at.second
    );
    Some(if ordinal == 1 {
        format!("{stem}.{suffix}")
    } else {
        format!("{stem} ({ordinal}).{suffix}")
    })
}
/// The saved-result receipt carries a bounded display basename, not a path,
/// URI, locator, capability or arbitrary control/bidi string.
pub(super) fn valid_result_basename(label: &str, max_bytes: usize) -> bool {
    let unsafe_char=label.chars().any(|c|
        c.is_control() || matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
    );
    !label.is_empty()
        && label.len() <= max_bytes
        && label.trim() == label
        && !matches!(label, "." | "..")
        && !label.contains(['/', '\\', ':'])
        && !unsafe_char
}
#[cfg(test)]
mod tests {
    use super::*;
    fn stamp() -> CivilTimestamp {
        CivilTimestamp {
            year: 2024,
            month: 2,
            day: 29,
            hour: 3,
            minute: 4,
            second: 5,
        }
    }
    #[test]
    fn source_png_mp4_prefix_and_collision_ordinals() {
        let at = stamp();
        assert_eq!(
            basename(Kind::Image, at, 1).as_deref(),
            Some("Screenshot 2024-02-29 at 03.04.05.png")
        );
        assert_eq!(
            basename(Kind::Image, at, 2).as_deref(),
            Some("Screenshot 2024-02-29 at 03.04.05 (2).png")
        );
        assert_eq!(
            basename(Kind::Video, at, 1).as_deref(),
            Some("Screen Recording 2024-02-29 at 03.04.05.mp4")
        );
        assert_eq!(
            basename(Kind::Video, at, 3).as_deref(),
            Some("Screen Recording 2024-02-29 at 03.04.05 (3).mp4")
        );
        assert_eq!(basename(Kind::Image, at, 0), None);
        assert!(basename(Kind::Image, at, u64::MAX).is_some());
    }
    #[test]
    fn civil_bounds_and_gregorian_leap_days() {
        let at = stamp();
        for invalid in [
            CivilTimestamp { year: 1900, ..at },
            CivilTimestamp { year: 2023, ..at },
            CivilTimestamp { year: 0, ..at },
            CivilTimestamp { year: 10000, ..at },
            CivilTimestamp { month: 0, ..at },
            CivilTimestamp { month: 13, ..at },
            CivilTimestamp { day: 0, ..at },
            CivilTimestamp { day: 30, ..at },
            CivilTimestamp {
                month: 4,
                day: 31,
                ..at
            },
            CivilTimestamp { hour: 24, ..at },
            CivilTimestamp { minute: 60, ..at },
            CivilTimestamp { second: 60, ..at },
        ] {
            assert_eq!(basename(Kind::Image, invalid, 1), None);
        }
        assert!(basename(Kind::Image, CivilTimestamp { year: 2000, ..at }, 1).is_some());
        assert!(
            basename(
                Kind::Image,
                CivilTimestamp {
                    year: 9999,
                    month: 12,
                    day: 31,
                    hour: 23,
                    minute: 59,
                    second: 59
                },
                1
            )
            .is_some()
        );
    }
    #[test]
    fn label_is_a_bounded_inert_basename_only() {
        assert!(valid_result_basename(
            "Screenshot 2024-02-29 at 03.04.05 (2).png",
            256
        ));
        for invalid in [
            "",
            " ",
            ".",
            "..",
            "../fixture.png",
            "/tmp/fixture.png",
            "C:\\fake.png",
            "file:///private.png",
            "line\nbreak.png",
            "x\u{202e}gnp.exe",
            "a\0.png",
            " fixture.png",
        ] {
            assert!(!valid_result_basename(invalid, 256), "{invalid:?}");
        }
        assert!(!valid_result_basename(&"x".repeat(257), 256));
        assert!(valid_result_basename("é.png", 256));
    }
}

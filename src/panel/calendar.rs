// SPDX-License-Identifier: MIT
// Ported from lawn-panel 0df756f44a76d6649207ac0d00cee4740ded09c2, src/calendar_model.rs.
//! Calendar data only: local civil dates, a Monday-first fixed six-week grid,
//! and month navigation that does not drift across short months.
use jiff::{Span, civil::Date};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonthCalendar {
    month: Date,
    selected: Date,
    today: Date,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Day {
    pub date: Date,
    pub in_month: bool,
    pub selected: bool,
    pub today: bool,
}
impl MonthCalendar {
    pub fn new(today: Date) -> Self {
        Self {
            month: today.first_of_month(),
            selected: today,
            today,
        }
    }
    pub fn month(&self) -> Date {
        self.month
    }
    pub fn selected(&self) -> Date {
        self.selected
    }
    pub fn label(&self) -> String {
        format!("{:04}-{:02}", self.month.year(), self.month.month())
    }
    pub fn select(&mut self, date: Date) {
        self.selected = date;
        self.month = date.first_of_month();
    }
    pub fn go_today(&mut self) {
        self.select(self.today);
    }
    /// Update today's marker while preserving the user's selected date/month.
    pub fn set_today(&mut self, date: Date) {
        self.today = date;
    }
    pub fn previous_month(&mut self) -> bool {
        match self.month.yesterday() {
            Ok(date) => {
                self.month = date.first_of_month();
                true
            }
            Err(_) => false,
        }
    }
    pub fn next_month(&mut self) -> bool {
        match self.month.last_of_month().tomorrow() {
            Ok(date) => {
                self.month = date;
                true
            }
            Err(_) => false,
        }
    }
    pub fn cells(&self) -> [Option<Day>; 42] {
        let first = self.month;
        let weekday = i64::from(first.weekday().to_monday_zero_offset());
        std::array::from_fn(|index| {
            let date = first
                .checked_add(Span::new().days(index as i64 - weekday))
                .ok()?;
            Some(Day {
                date,
                in_month: date.first_of_month() == self.month,
                selected: date == self.selected,
                today: date == self.today,
            })
        })
    }
}

#[cfg(test)]
mod source_tests {
    use super::*;
    use jiff::civil::date;
    #[test]
    fn leap_february_and_monday_grid() {
        let cal = MonthCalendar::new(date(2024, 2, 29));
        let cells = cal.cells();
        assert_eq!(cells[0].unwrap().date, date(2024, 1, 29));
        assert_eq!(cells[3].unwrap().date, date(2024, 2, 1));
        assert_eq!(cells.iter().flatten().filter(|d| d.in_month).count(), 29);
        let selected = cells.iter().flatten().find(|d| d.selected).unwrap();
        assert_eq!(selected.date, date(2024, 2, 29));
        assert!(selected.today);
        assert_eq!(cells[41].unwrap().date, date(2024, 3, 10));
    }
    #[test]
    fn navigation_across_december_and_short_months_preserves_selection() {
        let mut cal = MonthCalendar::new(date(2025, 12, 31));
        assert!(cal.next_month());
        assert_eq!(cal.month(), date(2026, 1, 1));
        assert!(cal.next_month());
        assert_eq!(cal.month(), date(2026, 2, 1));
        assert_eq!(cal.selected(), date(2025, 12, 31));
        assert!(cal.previous_month());
        assert!(cal.previous_month());
        assert_eq!(cal.month(), date(2025, 12, 1));
        cal.select(date(2026, 1, 4));
        assert_eq!(cal.month(), date(2026, 1, 1));
        cal.go_today();
        assert_eq!(cal.selected(), date(2025, 12, 31));
    }
    #[test]
    fn today_marker_refreshes_without_stealing_user_selection() {
        let mut cal = MonthCalendar::new(date(2026, 1, 1));
        cal.select(date(2026, 2, 12));
        cal.set_today(date(2026, 1, 2));
        assert_eq!(cal.selected(), date(2026, 2, 12));
        cal.go_today();
        assert_eq!(cal.selected(), date(2026, 1, 2));
    }
    #[test]
    fn supported_date_boundaries_do_not_overflow() {
        let mut min = MonthCalendar::new(Date::MIN);
        assert!(!min.previous_month());
        assert!(min.cells().iter().flatten().any(|d| d.date == Date::MIN));
        let mut max = MonthCalendar::new(Date::MAX);
        assert!(!max.next_month());
        assert!(max.cells().iter().flatten().any(|d| d.date == Date::MAX));
        assert!(max.cells().iter().any(Option::is_none));
    }
}

/// Exact popup-local generation, supplied by its actual host lifecycle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Pin {
    generation: u64,
    revision: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Previous,
    Next,
    Today,
    Select(Date),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Intent {
    pub pin: Pin,
    pub operation: Operation,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CalendarState {
    pin: Pin,
    model: MonthCalendar,
}
impl CalendarState {
    pub fn new(generation: u64, today: Date) -> Option<Self> {
        (generation != 0).then_some(Self {
            pin: Pin {
                generation,
                revision: 1,
            },
            model: MonthCalendar::new(today),
        })
    }
    pub fn pin(&self) -> Pin {
        self.pin
    }
    pub fn model(&self) -> &MonthCalendar {
        &self.model
    }
    fn apply_change(&mut self, next: MonthCalendar) -> bool {
        if next == self.model {
            return false;
        }
        let Some(revision) = self.pin.revision.checked_add(1) else {
            return false;
        };
        self.pin.revision = revision;
        self.model = next;
        true
    }
    pub fn update_today(&mut self, date: Date) -> bool {
        let mut next = self.model.clone();
        next.set_today(date);
        self.apply_change(next)
    }
    /// Only updates local date selection; never launches a program, sets the
    /// system clock or creates another timer. Exact host/receipt checks remain.
    pub fn apply(&mut self, intent: Intent) -> bool {
        if intent.pin != self.pin {
            return false;
        }
        let mut next = self.model.clone();
        match intent.operation {
            Operation::Previous => {
                if !next.previous_month() {
                    return false;
                }
            }
            Operation::Next => {
                if !next.next_month() {
                    return false;
                }
            }
            Operation::Today => next.go_today(),
            Operation::Select(date) => {
                if !next.cells().iter().flatten().any(|day| day.date == date) {
                    return false;
                }
                next.select(date);
            }
        }
        self.apply_change(next)
    }
}
#[cfg(test)]
mod state_tests {
    use super::*;
    use jiff::civil::date;
    #[test]
    fn stale_selection_and_reopen_are_inert() {
        let mut s = CalendarState::new(1, date(2024, 2, 29)).unwrap();
        let pin = s.pin();
        assert!(s.apply(Intent {
            pin,
            operation: Operation::Next
        }));
        assert!(!s.apply(Intent {
            pin,
            operation: Operation::Select(date(2024, 2, 1))
        }));
        let pin = s.pin();
        assert!(!s.apply(Intent {
            pin,
            operation: Operation::Select(date(2025, 1, 1))
        }));
        let mut reopened = CalendarState::new(2, date(2024, 2, 29)).unwrap();
        assert!(!reopened.apply(Intent {
            pin,
            operation: Operation::Today
        }));
    }
    #[test]
    fn rollover_does_not_steal_selection() {
        let mut s = CalendarState::new(1, date(2024, 2, 29)).unwrap();
        let pin = s.pin();
        assert!(s.apply(Intent {
            pin,
            operation: Operation::Select(date(2024, 3, 1))
        }));
        let pin = s.pin();
        assert!(s.update_today(date(2024, 3, 2)));
        assert_eq!(s.model().selected(), date(2024, 3, 1));
        assert!(!s.apply(Intent {
            pin,
            operation: Operation::Today
        }));
        assert!(s.apply(Intent {
            pin: s.pin(),
            operation: Operation::Today
        }));
        assert_eq!(s.model().selected(), date(2024, 3, 2));
    }
}

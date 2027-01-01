// SPDX-License-Identifier: GPL-3.0-only
//! Production Panel clock content, owned by the caller's existing GPUI App.
//! This module starts no window, role, service, settings writer or event loop.
//! The host supplies the current settings/locale, owns the Entity, and
//! retires it when the corresponding Panel lifetime ends.
use super::clock::{ClockPreferences, ClockPresentation};
use gpui::{Context, Task};
use jiff::{
    Timestamp,
    civil::{Date, DateTime as CivilDateTime},
    tz::TimeZone,
};
use lawn_toolkit::base::{locale::Locale, settings::Settings};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// An explicit choice of session-local time. System resolution uses
/// Jiff's existing TZ and /etc/localtime support (including Jiff 1.1.1's
/// process-global five-minute system-zone cache), not a second time service.
/// For an observed timezone change or resume requiring immediate fresh
/// timezone correctness, the host supplies Explicit with its freshly
/// observed TimeZone; System/refresh_now do not invalidate that cache.
#[derive(Clone)]
pub enum ClockZone {
    System,
    Explicit(TimeZone),
}

#[derive(Clone)]
pub struct LiveClockConfig {
    preferences: ClockPreferences,
    locale: Locale,
    zone: ClockZone,
}
impl LiveClockConfig {
    pub fn new(preferences: ClockPreferences, locale: Locale, zone: ClockZone) -> Self {
        Self {
            preferences,
            locale,
            zone,
        }
    }

    /// Project the original MenuBar keys from the host's already-open
    /// read-only settings observation. No filesystem or global locale
    /// mutation occurs here. With native locale support, the original
    /// regional time-format choice is used; otherwise the existing
    /// explicit 24-hour fallback applies. Callers may supply their own
    /// exact ClockPreferences via new() instead.
    pub fn from_settings(settings: &Settings, locale: Locale, zone: ClockZone) -> Self {
        #[cfg(feature = "native-locale")]
        let twenty_four_hour = locale.uses_twenty_four_hour_time();
        #[cfg(not(feature = "native-locale"))]
        let twenty_four_hour = true;
        Self::new(
            ClockPreferences {
                twenty_four_hour,
                show_date: settings.bool_value("MenuBar/ShowClockDate", true),
                show_seconds: settings.bool_value("MenuBar/ShowClockSeconds", false),
            },
            locale,
            zone,
        )
    }

    pub fn preferences(&self) -> ClockPreferences {
        self.preferences
    }

    /// One wall sample determines both local civil value and the next
    /// boundary. A missing/unknown timezone does not display a guessed UTC
    /// clock. The live module may resample on the next requested boundary.
    fn sample(&self, now: SystemTime) -> Option<(CivilDateTime, Duration)> {
        let zone = match &self.zone {
            ClockZone::System => TimeZone::try_system().ok()?,
            ClockZone::Explicit(zone) => zone.clone(),
        };
        if zone.is_unknown() {
            return None;
        }
        let value = Timestamp::try_from(now)
            .ok()?
            .to_zoned_datetime(zone)
            .datetime();
        let nanos = u64::try_from(value.subsec_nanosecond()).ok()?;
        let seconds = u8::try_from(value.second()).ok()?;
        let millis = u16::try_from(nanos / 1_000_000).ok()?;
        // Reuse the existing source minute/second boundary policy and
        // retain the sub-millisecond fraction for the actual timer.
        let delay = Duration::from_millis(u64::from(
            self.preferences.next_tick_millis(seconds, millis)?,
        )) - Duration::from_nanos(nanos % 1_000_000);
        Some((value, delay))
    }
}

/// Bounded resampling when civil time is unavailable. This is the original
/// wall-boundary calculation, including signed pre-epoch wall time, not a
/// fixed-rate polling loop or a substitute displayed UTC value.
fn retry_delay(now: SystemTime, show_seconds: bool) -> Duration {
    let period: i128 = if show_seconds {
        1_000_000_000
    } else {
        60_000_000_000
    };
    let nanos = match now.duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_nanos() as i128,
        Err(error) => -(error.duration().as_nanos() as i128),
    };
    Duration::from_nanos((period - nanos.rem_euclid(period)) as u64)
}

/// A single live clock projection and a single owned foreground timer.
/// Create with the existing App's cx.new and observe its entity in the
/// actual Panel. No detached task, separate view/window or process-global
/// clock is created. A retired instance is terminal.
pub struct LivePanelClock {
    config: LiveClockConfig,
    presentation: Option<ClockPresentation>,
    date: Option<Date>,
    task: Option<Task<()>>,
    epoch: u64,
    retired: bool,
}

impl LivePanelClock {
    pub fn new(config: LiveClockConfig, cx: &mut Context<Self>) -> Self {
        let mut state = Self {
            config,
            presentation: None,
            date: None,
            task: None,
            epoch: 0,
            retired: false,
        };
        state.resample_and_arm(false, false, cx);
        state
    }

    /// Use the existing shared Panel strip or the Panel's current status
    /// projection; this exposes content only, never a role or input grant.
    pub fn presentation(&self) -> Option<&ClockPresentation> {
        self.presentation.as_ref()
    }

    pub fn text(&self) -> Option<&str> {
        self.presentation()?.text()
    }

    /// The corresponding real local civil date, also useful for the
    /// existing calendar. Hide it when local time is unavailable or retired.
    pub fn date(&self) -> Option<Date> {
        self.date
    }

    pub fn is_retired(&self) -> bool {
        self.retired
    }

    /// A current settings/locale/timezone observation replaces the prior
    /// configuration and resamples the wall clock immediately. If a timezone
    /// change was observed, supply the freshly observed Explicit zone;
    /// System may still resolve Jiff's cached zone. It does not authorize an
    /// inactive or retired Panel instance. Return false after retirement.
    pub fn reconfigure(&mut self, config: LiveClockConfig, cx: &mut Context<Self>) -> bool {
        if self.retired {
            return false;
        }
        self.config = config;
        self.resample_and_arm(true, true, cx);
        !self.retired
    }

    /// The existing host may request a fresh wall sample on resume or a
    /// clock-change observation. This does not force a refresh of Jiff's
    /// cached system zone; reconfigure with a freshly observed Explicit zone
    /// when immediate timezone correctness is needed. No new watcher is
    /// started by this module.
    pub fn refresh_now(&mut self, cx: &mut Context<Self>) -> bool {
        if self.retired {
            return false;
        }
        self.resample_and_arm(false, true, cx);
        !self.retired
    }

    /// Stop this exact lifetime. Dropping its owned task cancels the waiting
    /// timer; a stale queued update also fails the epoch/retirement check.
    pub fn retire(&mut self, cx: &mut Context<Self>) -> bool {
        if self.retired {
            return false;
        }
        self.retired = true;
        self.task = None;
        if let Some(mut presentation) = self.presentation.take() {
            presentation.retire();
        }
        self.date = None;
        cx.notify();
        true
    }

    fn resample_and_arm(&mut self, config_changed: bool, notify: bool, cx: &mut Context<Self>) {
        if self.retired {
            return;
        }
        let executor = cx.background_executor().clone();
        let began = executor.now();
        let now = executor.utc_now();
        let previous_date = self.date;
        let (delay, text_changed) = match self.config.sample(now) {
            Some((value, delay)) => {
                self.date = Some(value.date());
                let changed = match self.presentation.as_mut() {
                    Some(current) if !config_changed => current.observe(value, &self.config.locale),
                    _ => {
                        let next = ClockPresentation::new(
                            self.config.preferences,
                            value,
                            &self.config.locale,
                        );
                        let changed = self.text() != next.text();
                        self.presentation = Some(next);
                        changed
                    }
                };
                (delay, changed)
            }
            None => {
                self.date = None;
                let changed = self.presentation.take().is_some();
                (
                    retry_delay(now, self.config.preferences.show_seconds),
                    changed,
                )
            }
        };
        if notify && (text_changed || self.date != previous_date) {
            cx.notify();
        }
        // One timer at a time. Reconfiguration/resume invalidates the old
        // epoch even if its completion has been queued before cancellation.
        self.task = None;
        let Some(epoch) = self.epoch.checked_add(1) else {
            self.retire(cx);
            return;
        };
        self.epoch = epoch;
        let delay = delay
            .saturating_sub(executor.now().saturating_duration_since(began))
            .max(Duration::from_nanos(1));
        let timer = executor.timer(delay);
        self.task = Some(cx.spawn(async move |weak, cx| {
            timer.await;
            let _ = weak.update(cx, |state, cx| {
                state.on_timer(epoch, cx);
            });
        }));
    }

    fn on_timer(&mut self, epoch: u64, cx: &mut Context<Self>) {
        if !self.retired && self.epoch == epoch && self.task.is_some() {
            self.resample_and_arm(false, true, cx);
        }
    }
}

#[cfg(test)]
#[path = "live_clock_tests.rs"]
mod tests;

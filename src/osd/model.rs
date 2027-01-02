// SPDX-License-Identifier: GPL-3.0-only
// Historical source notice (Lawn Compositor SOURCE-NOTICES.txt):
// Copyright 2026 Reion Wong <reionwong@gmail.com>
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file. Original terms: LICENSES/Cutefish-BSD-3-Clause.txt.

//! Internal OSD state and effect planning, adapted from Lawn Compositor
//! 3b2dad0c87e13a240acd3f4da1e8bd651538a321 src/shell/osd/{osd,osd_levels}.rs
//! and Cutefish osd.cpp. No device access, worker, timer, window or bus here.
//! The trusted host supplies current session/output admission and ordered
//! confirmed level observations. A submitted control is not a confirmed device
//! state: source-style pending values are shown for at most the settle window.
//! TODO(osd-host): bind the actual level-control owner, bar anchors/style and
//! configured OSD receipt to the shared Shell runtime. Never borrow a
//! notification banner/center role or fabricate compositor acknowledgment.

use crate::notification::presentation::Admission;

pub const WIDTH: u32 = 280;
pub const TRACK_HEIGHT: u32 = 22;
pub const PADDING: u32 = 16;
pub const HEIGHT: u32 = 54;
pub const TOP_MARGIN: u32 = 6;
pub const RADIUS: f64 = 18.0;
pub const MODULE_WIDTH: u32 = 292;
pub const SEPARATE_MODULE_HEIGHT: u32 = 64;
pub const VOLUME_STEPS: u32 = 25;
pub const BRIGHTNESS_STEPS: u32 = 16;
pub const HIDE_DELAY_MS: u64 = 1500;
pub const SETTLE_MS: u64 = 500;
pub const TRACK_ANIMATION_MS: u64 = 120;
pub const KNOB_FADE_MS: u64 = 150;
const VOLUME_STEP: f64 = 1.0 / VOLUME_STEPS as f64;
const BRIGHTNESS_STEP: f64 = 100.0 / BRIGHTNESS_STEPS as f64;
const MAX_LAYOUT_BYTES: usize = 128;
const MAX_SINK_NAME_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Volume,
    Microphone,
    Brightness,
    KeyboardBrightness,
    KeyboardLayout,
}

/// Exactly the source org.cutefish.Osd controls. Layout and firmware
/// observations, slider values and authority never come from this wire enum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    VolumeDown,
    VolumeUp,
    ToggleMute,
    ToggleMicrophoneMute,
    BrightnessDown,
    BrightnessUp,
    KeyboardBrightnessDown,
    KeyboardBrightnessUp,
}

/// Typed desired changes for the future trusted platform level owner. No
/// setter or shell/device access is implemented here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LevelChange {
    Volume(f64),
    Muted(bool),
    MicrophoneMuted(bool),
    Brightness(i32),
    KeyboardBrightness(i32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SoundLevel {
    pub volume: f64,
    pub muted: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyboardLevel {
    pub value: i32,
    pub maximum: i32,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Levels {
    pub sink: Option<SoundLevel>,
    pub sink_name: String,
    pub microphone: Option<SoundLevel>,
    pub brightness: Option<i32>,
    /// Present only with the actual shared Framework native read's opaque
    /// owner revision. Legacy observations retain their zero-capable lane.
    pub native_brightness: Option<crate::control_center::observations::NativeBrightnessStamp>,
    pub keyboard: Option<KeyboardLevel>,
}
impl Levels {
    fn validated(mut self) -> Self {
        self.sink = self.sink.filter(|level| {
            level.volume.is_finite()
                && level.volume >= 0.0
                && (level.volume / VOLUME_STEP).is_finite()
        });
        self.microphone = self
            .microphone
            .filter(|level| level.volume.is_finite() && level.volume >= 0.0);
        self.brightness = self.brightness.filter(|value| (0..=100).contains(value));
        if self.brightness.is_none() {
            self.native_brightness = None;
        }
        self.keyboard = self
            .keyboard
            .filter(|level| level.maximum > 0 && (0..=level.maximum).contains(&level.value));
        if self.sink.is_none()
            || self.sink_name.len() > MAX_SINK_NAME_BYTES
            || self.sink_name.contains('\0')
        {
            self.sink_name.clear();
        }
        self
    }
}

/// Host-local observation ordering (not a D-Bus or compositor wire field).
/// Allocate a fresh non-reused epoch when the trusted device/authority changes,
/// increment revision for observations from that exact owner. A retired epoch
/// cannot deliver stale values or firmware events after source loss.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LevelStamp {
    pub epoch: u64,
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Placement {
    #[default]
    Floating,
    BarItem {
        separate: bool,
        module_height: u32,
    },
}
impl Placement {
    fn attached(self) -> bool {
        matches!(self, Self::BarItem { .. })
    }
    fn size(self) -> (u32, u32) {
        match self {
            Self::Floating => (WIDTH, HEIGHT),
            Self::BarItem { separate: true, .. } => (MODULE_WIDTH, SEPARATE_MODULE_HEIGHT),
            Self::BarItem { module_height, .. } => (MODULE_WIDTH, module_height),
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BarControls {
    pub volume: bool,
    pub display: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OsdPin {
    pub admission: Admission,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    VolumeMuted,
    VolumeLow,
    VolumeMedium,
    VolumeHigh,
    MicrophoneMuted,
    Microphone,
    Brightness,
    KeyboardBrightness,
}
impl Icon {
    /// Source asset names only. The view must resolve trusted local assets or
    /// stock theme icons; never treat a device label as an icon path.
    pub fn source_name(self) -> &'static str {
        match self {
            Self::VolumeMuted => "audio-volume-muted-symbolic.svg",
            Self::VolumeLow => "audio-volume-low-symbolic.svg",
            Self::VolumeMedium => "audio-volume-medium-symbolic.svg",
            Self::VolumeHigh => "audio-volume-high-symbolic.svg",
            Self::MicrophoneMuted => "microphone-muted.svg",
            Self::Microphone => "microphone.svg",
            Self::Brightness => "brightness.svg",
            Self::KeyboardBrightness => "keyboard-brightness.svg",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub pin: OsdPin,
    pub kind: Kind,
    pub placement: Placement,
    pub size: (u32, u32),
    pub fraction: Option<f64>,
    pub icon: Option<Icon>,
    pub title: String,
    pub layout_label: Option<String>,
    /// True only while displaying an optimistic accepted effect, not a device
    /// confirmation. The confirmed snapshot remains separately readable.
    pub pending: bool,
    pub accepts_input: bool,
    pub slider_enabled: bool,
    pub step_positions: Vec<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestOutcome {
    Unavailable,
    Presented { kind: Kind, submitted: bool },
    Suppressed { kind: Kind, submitted: bool },
}

#[derive(Clone, Copy, Default)]
struct Pending {
    volume: Option<f64>,
    muted: Option<bool>,
    microphone_muted: Option<bool>,
    brightness: Option<i32>,
    keyboard: Option<i32>,
}
impl Pending {
    fn is_empty(self) -> bool {
        self.volume.is_none()
            && self.muted.is_none()
            && self.microphone_muted.is_none()
            && self.brightness.is_none()
            && self.keyboard.is_none()
    }
}
struct Plan {
    kind: Kind,
    pending: Pending,
    effects: Vec<LevelChange>,
}
struct Visible {
    pin: OsdPin,
    kind: Kind,
    hide_since: Option<u64>,
    hovered: bool,
    pressed: bool,
}

pub struct OsdModel {
    admission: Option<Admission>,
    highest_source_epoch: u64,
    source_revision: u64,
    source_active: bool,
    firmware_candidate: Option<(Admission, LevelStamp)>,
    levels: Levels,
    pending: Pending,
    // Native backlight is not an optimistic cumulative target. A timed-out
    // presentation or unrelated aggregate level update cannot release it.
    native_brightness_pending: Option<crate::control_center::observations::NativeBrightnessStamp>,
    settle_since: Option<u64>,
    next_generation: Option<u64>,
    visible: Option<Visible>,
    placement: Placement,
    bar_controls: BarControls,
    highest_layout_epoch: u64,
    layout_revision: u64,
    last_layout: Option<String>,
    layout_label: String,
}
impl Default for OsdModel {
    fn default() -> Self {
        Self {
            admission: None,
            highest_source_epoch: 0,
            source_revision: 0,
            source_active: false,
            firmware_candidate: None,
            levels: Levels::default(),
            pending: Pending::default(),
            native_brightness_pending: None,
            settle_since: None,
            next_generation: Some(1),
            visible: None,
            placement: Placement::default(),
            bar_controls: BarControls::default(),
            highest_layout_epoch: 0,
            layout_revision: 0,
            last_layout: None,
            layout_label: String::new(),
        }
    }
}

fn expired(since: u64, duration: u64, now: u64) -> bool {
    now.checked_sub(since)
        .is_some_and(|elapsed| elapsed >= duration)
}
fn delay(since: u64, duration: u64, now: u64) -> u64 {
    if let Some(elapsed) = now.checked_sub(since) {
        duration.saturating_sub(elapsed)
    } else {
        since.saturating_sub(now).saturating_add(duration)
    }
}
fn keyboard_step(maximum: i32) -> i32 {
    ((f64::from(maximum) / 10.0).round() as i32).max(1)
}
fn uniform_steps(n: u32) -> Vec<f64> {
    (0..=n)
        .map(|index| f64::from(index) / f64::from(n))
        .collect()
}
fn keyboard_steps(maximum: i32) -> Vec<f64> {
    let step = i64::from(keyboard_step(maximum));
    let max = i64::from(maximum);
    let count = (max + step - 1) / step;
    (0..=count)
        .map(|index| (index * step).min(max) as f64 / f64::from(maximum))
        .collect()
}

impl OsdModel {
    fn clear_pending(&mut self) {
        self.pending = Pending::default();
        self.settle_since = None;
    }
    fn cut(&mut self) {
        self.visible = None;
    }
    /// Current trusted session/output gate only. No frame receipt is created.
    /// On epoch loss/change, hide and discard optimistic device state.
    pub fn set_admission(&mut self, admission: Option<Admission>) {
        let admission = admission.filter(|a| a.session_epoch != 0 && a.output_epoch != 0);
        if self.admission != admission {
            if self.admission.map(|a| a.session_epoch) != admission.map(|a| a.session_epoch) {
                // A session transition revokes device and keyboard-layout authority.
                // The trusted host must renew owner epochs and capture fresh snapshots.
                self.source_active = false;
                self.levels = Levels::default();
                self.last_layout = None;
                self.layout_label.clear();
            }
            self.admission = admission;
            // Even output-only replacement may retain confirmed hardware
            // state, but a previous output's firmware presentation is not
            // a current event and must not reappear on the new output.
            self.firmware_candidate = None;
            self.cut();
            self.clear_pending();
            self.native_brightness_pending = None;
        }
    }
    pub fn confirmed_levels(&self) -> &Levels {
        &self.levels
    }
    /// The exact accepted current owner observation, only while admitted.
    /// A local stamp is not external authentication or native surface proof.
    pub fn level_authority(&self) -> Option<(Admission, LevelStamp)> {
        self.source_active.then_some(())?;
        Some((
            self.admission?,
            LevelStamp {
                epoch: self.highest_source_epoch,
                revision: self.source_revision,
            },
        ))
    }

    pub fn observe_levels(
        &mut self,
        session_epoch: u64,
        stamp: LevelStamp,
        levels: Levels,
    ) -> bool {
        if self
            .admission
            .is_none_or(|a| a.session_epoch != session_epoch)
            || stamp.epoch == 0
            || stamp.revision == 0
            || stamp.epoch < self.highest_source_epoch
            || stamp.epoch == self.highest_source_epoch
                && (!self.source_active || stamp.revision <= self.source_revision)
        {
            return false;
        }
        if stamp.epoch != self.highest_source_epoch {
            self.cut();
            self.clear_pending();
            self.native_brightness_pending = None;
        }
        self.highest_source_epoch = stamp.epoch;
        self.source_revision = stamp.revision;
        self.source_active = true;
        let previous_keyboard_max = self.levels.keyboard.map(|level| level.maximum);
        let previous_native_brightness = self.levels.native_brightness;
        self.levels = levels.validated();
        if previous_native_brightness != self.levels.native_brightness {
            self.pending.brightness = None;
            self.native_brightness_pending = None;
            let owner_changed = match (previous_native_brightness, self.levels.native_brightness) {
                (Some(old), Some(current)) => !old.same_owner(current),
                (None, None) => false,
                _ => true,
            };
            // A changed native owner must not inherit the original
            // visible slider/input pin even when the host's aggregate
            // epoch did not change or the new percentage is identical.
            if owner_changed
                && self
                    .visible
                    .as_ref()
                    .is_some_and(|v| v.kind == Kind::Brightness)
            {
                self.cut();
            }
        }
        // A trusted host may report one firmware event for this exact
        // accepted observation at its current session/output. No event is
        // inferred from a value difference or from an ordinary level report.
        self.firmware_candidate = self
            .admission
            .filter(|_| self.levels.keyboard.is_some())
            .map(|admission| (admission, stamp));
        // A changed reported keyboard device range cannot preserve an
        // optimistic target or slider geometry from its former range, even
        // if the trusted adapter has not yet rotated its device epoch.
        if previous_keyboard_max != self.levels.keyboard.map(|level| level.maximum) {
            self.pending.keyboard = None;
            if self
                .visible
                .as_ref()
                .is_some_and(|v| v.kind == Kind::KeyboardBrightness)
            {
                self.cut();
            }
        }
        // The source pending overlay cannot authorize an unavailable device.
        if self.levels.sink.is_none() {
            self.pending.volume = None;
            self.pending.muted = None;
        }
        if self.levels.microphone.is_none() {
            self.pending.microphone_muted = None;
        }
        if self.levels.brightness.is_none() {
            self.pending.brightness = None;
        }
        if self.levels.keyboard.is_none() {
            self.pending.keyboard = None;
        }
        if self.pending.is_empty() {
            self.settle_since = None;
        }
        if self
            .visible
            .as_ref()
            .is_some_and(|visible| !self.kind_available(visible.kind))
        {
            self.cut();
        }
        true
    }
    pub fn forget_levels(&mut self, epoch: u64) -> bool {
        if !self.source_active || self.highest_source_epoch != epoch {
            return false;
        }
        self.source_active = false;
        self.firmware_candidate = None;
        self.levels = Levels::default();
        self.clear_pending();
        self.native_brightness_pending = None;
        self.cut();
        true
    }
    fn kind_available(&self, kind: Kind) -> bool {
        match kind {
            Kind::Volume => self.levels.sink.is_some(),
            Kind::Microphone => self.levels.microphone.is_some(),
            Kind::Brightness => self.levels.brightness.is_some(),
            Kind::KeyboardBrightness => self.levels.keyboard.is_some(),
            Kind::KeyboardLayout => !self.layout_label.is_empty(),
        }
    }
    /// A changed shape is not a receipt for the old view. Cut instead of
    /// moving an already-presented logical pin to a differently sized surface.
    pub fn set_placement(&mut self, placement: Placement) -> bool {
        if self.placement == placement
            || matches!(
                placement,
                Placement::BarItem {
                    separate: false,
                    module_height: 0
                }
            )
        {
            return false;
        }
        self.placement = placement;
        self.cut();
        true
    }
    fn suppressed(&self, kind: Kind) -> bool {
        self.placement.attached()
            && match kind {
                Kind::Volume => self.bar_controls.volume,
                Kind::Brightness => self.bar_controls.display,
                _ => false,
            }
    }
    pub fn set_bar_controls(&mut self, controls: BarControls) {
        self.bar_controls = controls;
        if self
            .visible
            .as_ref()
            .is_some_and(|v| self.suppressed(v.kind))
        {
            self.cut();
        }
    }
    fn pending_at(&self, now: u64) -> Pending {
        if self
            .settle_since
            .is_some_and(|since| !expired(since, SETTLE_MS, now))
        {
            self.pending
        } else {
            Pending::default()
        }
    }

    fn plan(&self, control: Control, now: u64) -> Option<Plan> {
        let mut pending = self.pending_at(now);
        let mut effects = Vec::with_capacity(2);
        let kind = match control {
            Control::VolumeUp => {
                let sink = self.levels.sink?;
                if pending.muted.unwrap_or(sink.muted) {
                    pending.muted = Some(false);
                    effects.push(LevelChange::Muted(false));
                }
                let current = pending.volume.unwrap_or(sink.volume);
                let value = current.max(
                    ((current / VOLUME_STEP).round() + 1.0)
                        .mul_add(VOLUME_STEP, 0.0)
                        .min(1.0),
                );
                if !value.is_finite() {
                    return None;
                }
                pending.volume = Some(value);
                effects.push(LevelChange::Volume(value));
                Kind::Volume
            }
            Control::VolumeDown => {
                let sink = self.levels.sink?;
                if !pending.muted.unwrap_or(sink.muted) {
                    let value = (((pending.volume.unwrap_or(sink.volume) / VOLUME_STEP).round()
                        - 1.0)
                        * VOLUME_STEP)
                        .max(0.0);
                    if !value.is_finite() {
                        return None;
                    }
                    pending.volume = Some(value);
                    effects.push(LevelChange::Volume(value));
                    if value == 0.0 {
                        pending.muted = Some(true);
                        effects.push(LevelChange::Muted(true));
                    }
                }
                Kind::Volume
            }
            Control::ToggleMute => {
                let sink = self.levels.sink?;
                let muted = !pending.muted.unwrap_or(sink.muted);
                pending.muted = Some(muted);
                effects.push(LevelChange::Muted(muted));
                Kind::Volume
            }
            Control::ToggleMicrophoneMute => {
                let mic = self.levels.microphone?;
                let muted = !pending.microphone_muted.unwrap_or(mic.muted);
                pending.microphone_muted = Some(muted);
                effects.push(LevelChange::MicrophoneMuted(muted));
                Kind::Microphone
            }
            Control::BrightnessDown | Control::BrightnessUp => {
                let native = self.levels.native_brightness.is_some();
                if native && self.native_brightness_pending.is_some() {
                    return None;
                }
                let confirmed = self.levels.brightness?;
                let current = if native {
                    confirmed
                } else {
                    pending.brightness.unwrap_or(confirmed)
                };
                let steps = if control == Control::BrightnessUp {
                    1.0
                } else {
                    -1.0
                };
                // Native writes cannot extinguish the kernel backlight. At
                // an observed zero, a down key never increases brightness.
                if !native || control == Control::BrightnessUp || current > 1 {
                    let minimum = if native { 1.0 } else { 0.0 };
                    let value = (((f64::from(current) / BRIGHTNESS_STEP).round() + steps)
                        * BRIGHTNESS_STEP)
                        .round()
                        .clamp(minimum, 100.0) as i32;
                    if !native {
                        pending.brightness = Some(value);
                    }
                    if !native || value != current {
                        effects.push(LevelChange::Brightness(value));
                    }
                }
                Kind::Brightness
            }
            Control::KeyboardBrightnessDown | Control::KeyboardBrightnessUp => {
                let level = self.levels.keyboard?;
                let current = pending.keyboard.unwrap_or(level.value);
                let step = keyboard_step(level.maximum);
                let delta = if control == Control::KeyboardBrightnessUp {
                    1i64
                } else {
                    -1
                };
                let index = (f64::from(current) / f64::from(step)).round() as i64 + delta;
                let value = (index * i64::from(step)).clamp(0, i64::from(level.maximum)) as i32;
                pending.keyboard = Some(value);
                effects.push(LevelChange::KeyboardBrightness(value));
                Kind::KeyboardBrightness
            }
        };
        Some(Plan {
            kind,
            pending,
            effects,
        })
    }

    fn present(&mut self, kind: Kind, now: u64, submitted: bool) -> RequestOutcome {
        if self.suppressed(kind) {
            self.cut();
            return RequestOutcome::Suppressed { kind, submitted };
        }
        let (Some(admission), Some(generation)) = (self.admission, self.next_generation) else {
            return RequestOutcome::Unavailable;
        };
        self.next_generation = generation.checked_add(1);
        // A new pin requires fresh hover/press observation; never prolong it
        // forever with an old frame's input state. Source hide interval is reset.
        self.visible = Some(Visible {
            pin: OsdPin {
                admission,
                generation,
            },
            kind,
            hide_since: Some(now),
            hovered: false,
            pressed: false,
        });
        RequestOutcome::Presented { kind, submitted }
    }

    /// The sole trusted level owner accepts or rejects the complete typed
    /// request batch. No optimistic state changes on rejection. A submitted
    /// batch may still fail or be partially applied by the real backend; only
    /// later confirmed observations represent the actual device state.
    pub fn request<E>(
        &mut self,
        control: Control,
        now: u64,
        submit: impl FnOnce(&[LevelChange]) -> Result<(), E>,
    ) -> Result<RequestOutcome, E> {
        if self.admission.is_none() || !self.source_active {
            return Ok(RequestOutcome::Unavailable);
        }
        let Some(plan) = self.plan(control, now) else {
            return Ok(RequestOutcome::Unavailable);
        };
        if !self.suppressed(plan.kind) && self.next_generation.is_none() {
            return Ok(RequestOutcome::Unavailable);
        }
        let submitted = !plan.effects.is_empty();
        if submitted {
            submit(&plan.effects)?;
        }
        // An accepted newer local keyboard action retires the earlier
        // observation's unconsumed firmware presentation. A rejected
        // submission or other device's control has no such effect.
        if plan.kind == Kind::KeyboardBrightness {
            self.firmware_candidate = None;
        }
        self.tick(now);
        if submitted {
            self.pending = plan.pending;
            self.settle_since = Some(now);
            if plan.kind == Kind::Brightness {
                self.native_brightness_pending = self.levels.native_brightness;
            }
        }
        Ok(self.present(plan.kind, now, submitted))
    }

    fn current_visible(&self, now: u64) -> Option<&Visible> {
        self.visible.as_ref().filter(|v| {
            self.admission == Some(v.pin.admission)
                && !v
                    .hide_since
                    .is_some_and(|since| expired(since, HIDE_DELAY_MS, now))
        })
    }
    fn hold(&mut self, pin: OsdPin, held: bool, press: bool, now: u64) -> bool {
        if !self.placement.attached()
            || !self.current_visible(now).is_some_and(|v| {
                v.pin == pin
                    && v.kind != Kind::KeyboardLayout
                    && (!press || v.kind != Kind::Microphone)
            })
        {
            return false;
        }
        let Some(v) = self.visible.as_mut() else {
            return false;
        };
        let value = if press {
            &mut v.pressed
        } else {
            &mut v.hovered
        };
        if *value == held {
            return false;
        }
        *value = held;
        v.hide_since = if v.hovered || v.pressed {
            None
        } else {
            Some(now)
        };
        true
    }
    pub fn set_hovered(&mut self, pin: OsdPin, hovered: bool, now: u64) -> bool {
        self.hold(pin, hovered, false, now)
    }
    pub fn set_pressed(&mut self, pin: OsdPin, pressed: bool, now: u64) -> bool {
        self.hold(pin, pressed, true, now)
    }
    pub fn dismiss(&mut self, pin: OsdPin, now: u64) -> bool {
        if !self.placement.attached() || !self.current_visible(now).is_some_and(|v| v.pin == pin) {
            return false;
        }
        self.cut();
        true
    }

    /// Local attached slider only, never a D-Bus method. The actual native
    /// configured/visible receipt must also be checked by the future host.
    pub fn move_slider<E>(
        &mut self,
        pin: OsdPin,
        fraction: f64,
        now: u64,
        submit: impl FnOnce(&[LevelChange]) -> Result<(), E>,
    ) -> Result<RequestOutcome, E> {
        if !fraction.is_finite()
            || !(0.0..=1.0).contains(&fraction)
            || !self.placement.attached()
            || !self.source_active
        {
            return Ok(RequestOutcome::Unavailable);
        }
        let Some(kind) = self
            .current_visible(now)
            .filter(|v| v.pin == pin)
            .map(|v| v.kind)
        else {
            return Ok(RequestOutcome::Unavailable);
        };
        let mut pending = self.pending_at(now);
        let mut effects = Vec::with_capacity(2);
        match kind {
            Kind::Volume => {
                let Some(sink) = self.levels.sink else {
                    return Ok(RequestOutcome::Unavailable);
                };
                pending.volume = Some(fraction);
                effects.push(LevelChange::Volume(fraction));
                let muted = fraction <= 0.0;
                if pending.muted.unwrap_or(sink.muted) != muted {
                    pending.muted = Some(muted);
                    effects.push(LevelChange::Muted(muted));
                }
            }
            Kind::Brightness => {
                if self.levels.brightness.is_none() || self.native_brightness_pending.is_some() {
                    return Ok(RequestOutcome::Unavailable);
                }
                let native = self.levels.native_brightness.is_some();
                let minimum = if native { 1 } else { 0 };
                let value = ((fraction * 100.0).round() as i32).max(minimum);
                if !native {
                    pending.brightness = Some(value);
                }
                effects.push(LevelChange::Brightness(value));
            }
            Kind::KeyboardBrightness => {
                let Some(level) = self.levels.keyboard else {
                    return Ok(RequestOutcome::Unavailable);
                };
                let value = (fraction * f64::from(level.maximum)).round() as i32;
                pending.keyboard = Some(value);
                effects.push(LevelChange::KeyboardBrightness(value));
            }
            _ => return Ok(RequestOutcome::Unavailable),
        }
        submit(&effects)?;
        if kind == Kind::KeyboardBrightness {
            self.firmware_candidate = None;
        }
        self.tick(now);
        self.pending = pending;
        self.settle_since = Some(now);
        if kind == Kind::Brightness {
            self.native_brightness_pending = self.levels.native_brightness;
        }
        Ok(RequestOutcome::Presented {
            kind,
            submitted: true,
        })
    }

    fn bounded_layout(active: &str) -> Option<String> {
        if active.is_empty() || active.len() > MAX_LAYOUT_BYTES || active.contains('\0') {
            return None;
        }
        let label = active.to_uppercase();
        (label.len() <= MAX_LAYOUT_BYTES).then_some(label)
    }
    /// Establish the initial layout without presenting it.
    pub fn follow_layout(&mut self, session_epoch: u64, stamp: LevelStamp, active: &str) -> bool {
        if self
            .admission
            .is_none_or(|a| a.session_epoch != session_epoch)
            || stamp.epoch == 0
            || stamp.revision == 0
            || stamp.epoch < self.highest_layout_epoch
            || (stamp.epoch == self.highest_layout_epoch
                && (self.last_layout.is_none() || stamp.revision <= self.layout_revision))
        {
            return false;
        }
        let Some(label) = Self::bounded_layout(active) else {
            return false;
        };
        if (stamp.epoch != self.highest_layout_epoch || self.last_layout.as_deref() != Some(active))
            && self
                .visible
                .as_ref()
                .is_some_and(|v| v.kind == Kind::KeyboardLayout)
        {
            self.cut();
        }
        self.highest_layout_epoch = stamp.epoch;
        self.layout_revision = stamp.revision;
        self.last_layout = Some(active.into());
        self.layout_label = label;
        true
    }
    /// Revoke only the current layout owner; a renewed owner must establish a
    /// new baseline at a greater epoch before any change can present.
    pub fn forget_layout(&mut self, session_epoch: u64, owner_epoch: u64) -> bool {
        if self
            .admission
            .is_none_or(|a| a.session_epoch != session_epoch)
            || self.last_layout.is_none()
            || owner_epoch != self.highest_layout_epoch
        {
            return false;
        }
        self.last_layout = None;
        self.layout_label.clear();
        if self
            .visible
            .as_ref()
            .is_some_and(|v| v.kind == Kind::KeyboardLayout)
        {
            self.cut();
        }
        true
    }
    /// Trusted keyboard-layout observation only; not a wire control.
    pub fn keyboard_layout_changed(
        &mut self,
        session_epoch: u64,
        stamp: LevelStamp,
        active: &str,
        now: u64,
    ) -> bool {
        if self
            .admission
            .is_none_or(|a| a.session_epoch != session_epoch)
            || self.last_layout.is_none()
            || stamp.epoch != self.highest_layout_epoch
            || stamp.revision <= self.layout_revision
        {
            return false;
        }
        let Some(label) = Self::bounded_layout(active) else {
            return false;
        };
        self.layout_revision = stamp.revision;
        if self.last_layout.as_deref() == Some(active) {
            return false;
        }
        self.last_layout = Some(active.into());
        self.layout_label = label;
        if self.admission.is_none() || self.next_generation.is_none() {
            return false;
        }
        self.tick(now);
        matches!(
            self.present(Kind::KeyboardLayout, now, false),
            RequestOutcome::Presented { .. }
        )
    }
    /// One exact firmware event from the trusted level owner, after a
    /// fresh confirmed observation at the same session/output admission.
    /// Old/repeated revision, output replacement, owner loss, invalid levels
    /// and guessed firmware events cannot present. No hardware request.
    pub fn keyboard_brightness_changed_by_firmware(
        &mut self,
        admission: Admission,
        stamp: LevelStamp,
        now: u64,
    ) -> bool {
        if self.admission != Some(admission)
            || self.next_generation.is_none()
            || !self.source_active
            || self.firmware_candidate != Some((admission, stamp))
            || stamp.epoch != self.highest_source_epoch
            || stamp.revision != self.source_revision
            || self.levels.keyboard.is_none()
        {
            return false;
        }
        self.firmware_candidate = None;
        // Firmware observation is authoritative for this device level;
        // discard only its old optimistic target, not another device's
        // pending transition or the confirmed backend observation.
        self.pending.keyboard = None;
        if self.pending.is_empty() {
            self.settle_since = None;
        }
        self.tick(now);
        matches!(
            self.present(Kind::KeyboardBrightness, now, false),
            RequestOutcome::Presented { .. }
        )
    }

    pub fn tick(&mut self, now: u64) -> bool {
        let settled = self
            .settle_since
            .is_some_and(|since| expired(since, SETTLE_MS, now));
        if settled {
            self.clear_pending();
        }
        let hidden = self
            .visible
            .as_ref()
            .and_then(|v| v.hide_since)
            .is_some_and(|since| expired(since, HIDE_DELAY_MS, now));
        if hidden {
            self.cut();
        }
        settled || hidden
    }
    /// Relative delay for the shared runtime's timer selection; no independent
    /// periodic timer or wall-clock reads. Elapsed comparisons cannot wrap.
    pub fn next_wake_delay_ms(&self, now: u64) -> Option<u64> {
        let settle = self.settle_since.map(|since| delay(since, SETTLE_MS, now));
        let hide = self
            .visible
            .as_ref()
            .and_then(|v| v.hide_since)
            .map(|since| delay(since, HIDE_DELAY_MS, now));
        match (settle, hide) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    pub fn snapshot(&self, now: u64) -> Option<Snapshot> {
        let visible = self.current_visible(now)?;
        let pending = self.pending_at(now);
        let kind = visible.kind;
        let (fraction, icon, title, layout_label, is_pending, step_positions) = match kind {
            Kind::Volume => {
                let sink = self.levels.sink?;
                let value = pending.volume.unwrap_or(sink.volume);
                let muted = pending.muted.unwrap_or(sink.muted);
                let percent = value * 100.0;
                let icon = if muted || percent <= 0.0 {
                    Icon::VolumeMuted
                } else if percent <= 25.0 {
                    Icon::VolumeLow
                } else if percent <= 75.0 {
                    Icon::VolumeMedium
                } else {
                    Icon::VolumeHigh
                };
                let title = if matches!(self.placement, Placement::BarItem { separate: true, .. })
                    && !self.levels.sink_name.is_empty()
                {
                    self.levels.sink_name.clone()
                } else {
                    "Sound".into()
                };
                (
                    Some(if muted { 0.0 } else { value.clamp(0.0, 1.0) }),
                    Some(icon),
                    title,
                    None,
                    pending.volume.is_some() || pending.muted.is_some(),
                    uniform_steps(VOLUME_STEPS),
                )
            }
            Kind::Microphone => {
                let mic = self.levels.microphone?;
                let muted = pending.microphone_muted.unwrap_or(mic.muted);
                (
                    Some(if muted {
                        0.0
                    } else {
                        mic.volume.clamp(0.0, 1.0)
                    }),
                    Some(if muted {
                        Icon::MicrophoneMuted
                    } else {
                        Icon::Microphone
                    }),
                    "Microphone".into(),
                    None,
                    pending.microphone_muted.is_some(),
                    Vec::new(),
                )
            }
            Kind::Brightness => {
                let confirmed = self.levels.brightness?;
                let native = self.levels.native_brightness.is_some();
                let value = if native {
                    confirmed
                } else {
                    pending.brightness.unwrap_or(confirmed)
                };
                (
                    Some(f64::from(value) / 100.0),
                    Some(Icon::Brightness),
                    "Display".into(),
                    None,
                    if native {
                        self.native_brightness_pending.is_some()
                    } else {
                        pending.brightness.is_some()
                    },
                    uniform_steps(BRIGHTNESS_STEPS),
                )
            }
            Kind::KeyboardBrightness => {
                let level = self.levels.keyboard?;
                let value = pending.keyboard.unwrap_or(level.value);
                (
                    Some(f64::from(value) / f64::from(level.maximum)),
                    Some(Icon::KeyboardBrightness),
                    "Keyboard Brightness".into(),
                    None,
                    pending.keyboard.is_some(),
                    keyboard_steps(level.maximum),
                )
            }
            Kind::KeyboardLayout => (
                None,
                None,
                String::new(),
                Some(self.layout_label.clone()),
                false,
                Vec::new(),
            ),
        };
        Some(Snapshot {
            pin: visible.pin,
            kind,
            placement: self.placement,
            size: self.placement.size(),
            fraction,
            icon,
            title,
            layout_label,
            pending: is_pending,
            accepts_input: self.placement.attached() && kind != Kind::KeyboardLayout,
            slider_enabled: self.placement.attached()
                && !matches!(kind, Kind::Microphone | Kind::KeyboardLayout),
            step_positions,
        })
    }
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;

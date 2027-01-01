// SPDX-License-Identifier: GPL-3.0-only
// Source-informed from lawn-compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321
// src/shell/screenshot/{screen_capture,capture_overlay,capture_toolbar,capture_settings}.rs.
// Original source notice: Copyright 2026 Reion Wong; see LICENSES/Cutefish-BSD-3-Clause.txt.
//! Bounded local screenshot toolbar/selection model. Capture, authorization,
//! native picking, file destinations and clipboard remain compositor-owned.
use super::naming::{self, CivilTimestamp};
pub const MAX_OUTPUTS: usize = 16;
pub const MAX_EXTENT: u32 = 32768;
#[allow(
    dead_code,
    reason = "authentication and native host binding is not wired yet"
)]
const MAX_LABEL_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Image,
    Video,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    Screen,
    Window,
    Region,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Mode {
    pub kind: Kind,
    pub source: Source,
}
pub const MODES: [Mode; 6] = [
    Mode {
        kind: Kind::Image,
        source: Source::Screen,
    },
    Mode {
        kind: Kind::Image,
        source: Source::Window,
    },
    Mode {
        kind: Kind::Image,
        source: Source::Region,
    },
    Mode {
        kind: Kind::Video,
        source: Source::Screen,
    },
    Mode {
        kind: Kind::Video,
        source: Source::Window,
    },
    Mode {
        kind: Kind::Video,
        source: Source::Region,
    },
];
impl Mode {
    pub fn index(self) -> usize {
        MODES
            .iter()
            .position(|m| *m == self)
            .expect("six exhaustive modes")
    }
    pub fn label(self) -> &'static str {
        match (self.kind, self.source) {
            (Kind::Image, Source::Screen) => "Capture Entire Screen",
            (Kind::Image, Source::Window) => "Capture Selected Window",
            (Kind::Image, Source::Region) => "Capture Selected Portion",
            (Kind::Video, Source::Screen) => "Record Entire Screen",
            (Kind::Video, Source::Window) => "Record Selected Window",
            (Kind::Video, Source::Region) => "Record Selected Portion",
        }
    }
    pub fn action(self) -> &'static str {
        if self.kind == Kind::Video {
            "Record"
        } else {
            "Capture"
        }
    }
    pub fn action_visible(self) -> bool {
        self.source != Source::Window
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Timer {
    #[default]
    None,
    Five,
    Ten,
}
impl Timer {
    pub fn ms(self) -> u64 {
        match self {
            Self::None => 0,
            Self::Five => 5000,
            Self::Ten => 10000,
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FolderChoice {
    token: u64,
    label: String,
}
impl FolderChoice {
    /// Only an actual authorized host folder-picker result.
    #[allow(
        dead_code,
        reason = "authentication and native host binding is not wired yet"
    )]
    pub(crate) fn from_host(token: u64, label: String) -> Option<Self> {
        (token != 0 && !label.is_empty() && label.len() <= MAX_LABEL_BYTES)
            .then_some(Self { token, label })
    }
    pub fn label(&self) -> &str {
        &self.label
    }
    pub fn token(&self) -> u64 {
        self.token
    }
}
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Destination {
    #[default]
    Default,
    Desktop,
    Documents,
    Clipboard,
    Custom(FolderChoice),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Options {
    pub image_destination: Destination,
    pub video_destination: Destination,
    pub timer: Timer,
    pub show_pointer: bool,
    pub record_pointer: bool,
    pub remember_selection: bool,
    pub microphone: Option<u64>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            image_destination: Destination::Default,
            video_destination: Destination::Default,
            timer: Timer::None,
            show_pointer: false,
            record_pointer: true,
            remember_selection: true,
            microphone: None,
        }
    }
}
impl Options {
    pub fn destination(&self, kind: Kind) -> &Destination {
        if kind == Kind::Video {
            &self.video_destination
        } else {
            &self.image_destination
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}
impl Rect {
    pub fn valid(self) -> bool {
        self.width > 0
            && self.height > 0
            && self.width <= MAX_EXTENT
            && self.height <= MAX_EXTENT
            && self.right() <= i64::from(i32::MAX)
            && self.bottom() <= i64::from(i32::MAX)
    }
    fn right(self) -> i64 {
        i64::from(self.x) + i64::from(self.width)
    }
    fn bottom(self) -> i64 {
        i64::from(self.y) + i64::from(self.height)
    }
    pub fn center(self) -> Point {
        Point {
            x: (i64::from(self.x) + i64::from(self.width.saturating_sub(1)) / 2) as i32,
            y: (i64::from(self.y) + i64::from(self.height.saturating_sub(1)) / 2) as i32,
        }
    }
    pub fn contains(self, p: Point) -> bool {
        self.valid()
            && i64::from(p.x) >= i64::from(self.x)
            && i64::from(p.x) < self.right()
            && i64::from(p.y) >= i64::from(self.y)
            && i64::from(p.y) < self.bottom()
    }
    pub fn intersect(self, other: Self) -> Option<Self> {
        if !self.valid() || !other.valid() {
            return None;
        }
        let x = i64::from(self.x.max(other.x));
        let y = i64::from(self.y.max(other.y));
        let r = self.right().min(other.right());
        let b = self.bottom().min(other.bottom());
        if r <= x || b <= y {
            return None;
        }
        Some(Self {
            x: x as i32,
            y: y as i32,
            width: (r - x) as u32,
            height: (b - y) as u32,
        })
    }
    pub fn contains_rect(self, other: Self) -> bool {
        self.intersect(other) == Some(other)
    }
}
pub fn default_selection(bounds: Rect) -> Option<Rect> {
    if !bounds.valid() {
        return None;
    }
    let c = bounds.center();
    let w = bounds.width / 2;
    let h = bounds.height / 2;
    let r = Rect {
        x: c.x - (w / 2) as i32,
        y: c.y - (h / 2) as i32,
        width: w,
        height: h,
    };
    r.valid().then_some(r)
}
pub fn between(bounds: Rect, a: Point, b: Point) -> Option<Rect> {
    if !bounds.valid() {
        return None;
    }
    let clamp = |p: Point| Point {
        x: i64::from(p.x).clamp(i64::from(bounds.x), bounds.right()) as i32,
        y: i64::from(p.y).clamp(i64::from(bounds.y), bounds.bottom()) as i32,
    };
    let (a, b) = (clamp(a), clamp(b));
    let r = Rect {
        x: a.x.min(b.x),
        y: a.y.min(b.y),
        width: a.x.abs_diff(b.x),
        height: a.y.abs_diff(b.y),
    };
    r.valid().then_some(r)
}
/// Source partial-selection drag: Alt draws from the centre; Shift locks the
/// previous draft's perpendicular extent while following the dominant axis.
pub fn partial_drag_rect(bounds: Rect, anchor: Point, p: Point, alt: bool) -> Option<Rect> {
    PartialDrag::new(bounds, anchor)?.update(p, alt, false)
}

/// Internal gesture geometry, including zero extents before a valid selection.
/// The source locks the *previous* draft at the first Shift sample, not the
/// newly calculated rectangle; retain that draft even if it has a zero extent.
#[derive(Clone, Copy)]
pub(super) struct PartialDrag {
    bounds: Rect,
    anchor: Point,
    draft: Rect,
    shift_lock: Option<(Point, Rect)>,
    last: Point,
    space_held: bool,
    live: bool,
}

impl PartialDrag {
    pub(super) fn new(bounds: Rect, anchor: Point) -> Option<Self> {
        if !bounds.valid() {
            return None;
        }
        let anchor = Point {
            x: i64::from(anchor.x).clamp(i64::from(bounds.x), bounds.right()) as i32,
            y: i64::from(anchor.y).clamp(i64::from(bounds.y), bounds.bottom()) as i32,
        };
        Some(Self {
            bounds,
            anchor,
            draft: Rect {
                x: anchor.x,
                y: anchor.y,
                width: 0,
                height: 0,
            },
            shift_lock: None,
            last: anchor,
            space_held: false,
            live: true,
        })
    }

    #[cfg(any(feature = "gui", test))]
    pub(super) fn set_space(&mut self, held: bool) {
        self.space_held = held && self.live;
    }

    #[cfg(test)]
    pub(super) fn space_held(self) -> bool {
        self.space_held
    }

    pub(super) fn update(&mut self, p: Point, alt: bool, shift: bool) -> Option<Rect> {
        if !self.live {
            return None;
        }
        let last = std::mem::replace(&mut self.last, p);
        if self.space_held {
            // Space translates both the last draft and the anchor, without
            // modifying the Shift lock or clamping to the output. The view
            // clips display only; the selection model checks the final target.
            let dx = i64::from(p.x) - i64::from(last.x);
            let dy = i64::from(p.y) - i64::from(last.y);
            let translate = |x: i32, y: i32| {
                Some(Point {
                    x: i32::try_from(i64::from(x) + dx).ok()?,
                    y: i32::try_from(i64::from(y) + dy).ok()?,
                })
            };
            let moved =
                translate(self.anchor.x, self.anchor.y).zip(translate(self.draft.x, self.draft.y));
            if let Some((anchor, origin)) = moved
                && i64::from(origin.x) + i64::from(self.draft.width) <= i64::from(i32::MAX)
                && i64::from(origin.y) + i64::from(self.draft.height) <= i64::from(i32::MAX)
            {
                self.anchor = anchor;
                self.draft.x = origin.x;
                self.draft.y = origin.y;
                return self.draft.valid().then_some(self.draft);
            }
            self.live = false;
            self.space_held = false;
            return None;
        }
        let (x, y) = (i64::from(self.anchor.x), i64::from(self.anchor.y));
        let (px, py) = (i64::from(p.x), i64::from(p.y));
        let (mut left, mut top, mut right, mut bottom) = if alt {
            let dx = (px - x).abs();
            let dy = (py - y).abs();
            (x - dx, y - dy, x + dx, y + dy)
        } else {
            (x.min(px), y.min(py), x.max(px), y.max(py))
        };
        if shift {
            let (first, locked) = *self.shift_lock.get_or_insert((p, self.draft));
            let dx = (px - i64::from(first.x)).abs();
            let dy = (py - i64::from(first.y)).abs();
            if dx >= dy {
                top = i64::from(locked.y);
                bottom = locked.bottom();
            } else {
                left = i64::from(locked.x);
                right = locked.right();
            }
        } else {
            self.shift_lock = None;
        }
        let bounds = self.bounds;
        let clamp_x = |x: i64| x.clamp(i64::from(bounds.x), bounds.right()) as i32;
        let clamp_y = |y: i64| y.clamp(i64::from(bounds.y), bounds.bottom()) as i32;
        let (left, right) = (clamp_x(left), clamp_x(right));
        let (top, bottom) = (clamp_y(top), clamp_y(bottom));
        self.draft = Rect {
            x: left,
            y: top,
            width: left.abs_diff(right),
            height: top.abs_diff(bottom),
        };
        self.draft.valid().then_some(self.draft)
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Handle {
    TopLeft,
    TopRight,
    BottomRight,
    BottomLeft,
    Top,
    Right,
    Bottom,
    Left,
    Inside,
    Outside,
}
pub fn handle_at(r: Rect, p: Point) -> Handle {
    if !r.valid() {
        return Handle::Outside;
    }
    let (x, y) = (i64::from(p.x), i64::from(p.y));
    let (l, t, b, rr) = (i64::from(r.x), i64::from(r.y), r.bottom(), r.right());
    for (hx, hy, k) in [
        (l, t, Handle::TopLeft),
        (rr, t, Handle::TopRight),
        (rr, b, Handle::BottomRight),
        (l, b, Handle::BottomLeft),
    ] {
        if (x - hx).abs() <= 8 && (y - hy).abs() <= 8 {
            return k;
        }
    }
    let in_x = x >= l && x <= rr;
    let in_y = y >= t && y <= b;
    if in_x && (y - t).abs() <= 5 {
        return Handle::Top;
    }
    if in_y && (x - rr).abs() <= 5 {
        return Handle::Right;
    }
    if in_x && (y - b).abs() <= 5 {
        return Handle::Bottom;
    }
    if in_y && (x - l).abs() <= 5 {
        return Handle::Left;
    }
    if in_x && in_y {
        Handle::Inside
    } else {
        Handle::Outside
    }
}
/// Bounded source-aligned new/move/corner/edge geometry, only logical points.
pub fn drag_rect(
    bounds: Rect,
    old: Option<Rect>,
    handle: Handle,
    anchor: Point,
    p: Point,
) -> Option<Rect> {
    if !bounds.valid() {
        return None;
    }
    let Some(old) = old.filter(|r| bounds.contains_rect(*r)) else {
        return between(bounds, anchor, p);
    };
    if handle == Handle::Outside {
        return between(bounds, anchor, p);
    }
    let dx = i64::from(p.x) - i64::from(anchor.x);
    let dy = i64::from(p.y) - i64::from(anchor.y);
    if handle == Handle::Inside {
        return Some(Rect {
            x: (i64::from(old.x) + dx)
                .clamp(i64::from(bounds.x), bounds.right() - i64::from(old.width))
                as i32,
            y: (i64::from(old.y) + dy)
                .clamp(i64::from(bounds.y), bounds.bottom() - i64::from(old.height))
                as i32,
            ..old
        });
    }
    let (mut l, mut t, mut r, mut b) = (old.x, old.y, old.right() as i32, old.bottom() as i32);
    let x = |x: i32| (i64::from(x) + dx).clamp(i64::from(bounds.x), bounds.right()) as i32;
    let y = |y: i32| (i64::from(y) + dy).clamp(i64::from(bounds.y), bounds.bottom()) as i32;
    if matches!(handle, Handle::TopLeft | Handle::BottomLeft | Handle::Left) {
        l = x(l);
    }
    if matches!(
        handle,
        Handle::TopRight | Handle::BottomRight | Handle::Right
    ) {
        r = x(r);
    }
    if matches!(handle, Handle::TopLeft | Handle::TopRight | Handle::Top) {
        t = y(t);
    }
    if matches!(
        handle,
        Handle::BottomLeft | Handle::BottomRight | Handle::Bottom
    ) {
        b = y(b);
    }
    between(bounds, Point { x: l, y: t }, Point { x: r, y: b })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct HostStamp {
    pub connection: u64,
    pub session: u64,
    pub output_revision: u64,
    pub revision: u64,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Output {
    pub id: u64,
    pub label: String,
    pub bounds: Rect,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PickKind {
    Window,
    Dock,
    Panel,
    Desktop,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Picked {
    pub token: u64,
    pub kind: PickKind,
    pub output: u64,
    pub geometry: Rect,
}
/// One-shot native selection request, minted after the authenticated host
/// presents the current selection context. Not proof of a picked surface.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PickRequest {
    pub id: u64,
    pub stamp: HostStamp,
    pub mode: Mode,
    pub output: u64,
    pub view_revision: u64,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MicrophoneChoice {
    pub token: u64,
    pub label: String,
}
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Capabilities {
    pub modes: [bool; 6],
    pub choose_folder: bool,
    pub microphone: bool,
    pub stop_recording: bool,
}
impl Capabilities {
    pub fn supports(&self, mode: Mode) -> bool {
        self.modes[mode.index()]
    }
}
/// Internal future host-protocol observation, not authentication. The
/// compositor must authenticate session, output and actual capability first.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostSnapshot {
    pub stamp: HostStamp,
    pub active_unlocked: bool,
    pub capabilities: Capabilities,
    pub outputs: Vec<Output>,
    pub microphones: Vec<MicrophoneChoice>,
    pub recording: bool,
}
impl HostSnapshot {
    #[allow(
        dead_code,
        reason = "authentication and native host binding is not wired yet"
    )]
    fn valid(&self) -> bool {
        self.stamp.connection > 0
            && self.stamp.session > 0
            && self.outputs.len() <= MAX_OUTPUTS
            && self.outputs.iter().enumerate().all(|(i, o)| {
                o.id > 0
                    && o.label.len() <= MAX_LABEL_BYTES
                    && o.bounds.valid()
                    && !self.outputs[..i].iter().any(|p| p.id == o.id)
            })
            && self.microphones.len() <= 64
            && self.microphones.iter().enumerate().all(|(i, m)| {
                m.token > 0
                    && !m.label.is_empty()
                    && m.label.len() <= MAX_LABEL_BYTES
                    && !self.microphones[..i].iter().any(|p| p.token == m.token)
            })
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Style {
    Toolbar,
    Partial,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Target {
    Screens(Vec<u64>),
    Region { output: u64, rect: Rect },
    Picked(Picked),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Request {
    pub id: u64,
    pub stamp: HostStamp,
    pub mode: Mode,
    pub target: Target,
    pub destination: Destination,
    pub cursor: bool,
    pub microphone: Option<u64>,
    pub pointer_settle_ms: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FolderRequest {
    pub id: u64,
    pub stamp: HostStamp,
    pub kind: Kind,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Outcome {
    Saved(String),
    /// Trusted terminal image-file publication retained a strict prefix of
    /// the exact full-screen output set. Counts stay local; a generic
    /// notification is never evidence of this result or its cardinality.
    IncompleteFiles {
        saved: usize,
        unsaved: usize,
    },
    Copied,
    Taken,
    RecordingStarted(u64),
    Failed(String),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Phase {
    Editing,
    Countdown { request: Request, deadline_ms: u64 },
    Awaiting(Request),
    Finished(Outcome),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Effect {
    Submit(Request),
    Cancel(Request),
    ChooseFolder(FolderRequest),
}

pub struct CaptureUi {
    host: Option<HostSnapshot>,
    #[allow(
        dead_code,
        reason = "authentication and native host binding is not wired yet"
    )]
    high: Option<HostStamp>,
    serial: u64,
    view_revision: u64,
    mode: Mode,
    options: Options,
    style: Style,
    phase: Phase,
    output: Option<u64>,
    selection: Option<Rect>,
    picked: Option<Picked>,
    pick_pending: Option<PickRequest>,
    remembered: Option<Rect>,
    clipboard_shortcut: bool,
    folder_pending: Option<FolderRequest>,
    confirmed_recording: Option<u64>,
}
impl Default for CaptureUi {
    fn default() -> Self {
        Self {
            host: None,
            high: None,
            serial: 0,
            view_revision: 1,
            mode: MODES[2],
            options: Options::default(),
            style: Style::Toolbar,
            phase: Phase::Editing,
            output: None,
            selection: None,
            picked: None,
            pick_pending: None,
            remembered: None,
            clipboard_shortcut: false,
            folder_pending: None,
            confirmed_recording: None,
        }
    }
}
impl CaptureUi {
    pub fn host(&self) -> Option<&HostSnapshot> {
        self.host.as_ref().filter(|h| h.active_unlocked)
    }
    pub fn mode(&self) -> Mode {
        self.mode
    }
    pub fn options(&self) -> &Options {
        &self.options
    }
    pub fn style(&self) -> Style {
        self.style
    }
    pub fn phase(&self) -> &Phase {
        &self.phase
    }
    pub fn output(&self) -> Option<u64> {
        self.output
    }
    pub fn selection(&self) -> Option<Rect> {
        self.selection
    }
    pub fn picked(&self) -> Option<Picked> {
        self.picked
    }
    pub fn view_revision(&self) -> u64 {
        self.view_revision
    }
    fn clear_authority(&mut self) {
        self.host = None;
        self.output = None;
        self.selection = None;
        self.picked = None;
        self.pick_pending = None;
        self.phase = Phase::Editing;
        self.style = Style::Toolbar;
        self.clipboard_shortcut = false;
        self.folder_pending = None;
        self.options.microphone = None;
        self.confirmed_recording = None;
        if matches!(self.options.image_destination, Destination::Custom(_)) {
            self.options.image_destination = Destination::Default;
        }
        if matches!(self.options.video_destination, Destination::Custom(_)) {
            self.options.video_destination = Destination::Default;
        }
    }
    fn bump(&mut self) -> bool {
        let Some(n) = self.view_revision.checked_add(1) else {
            self.clear_authority();
            return false;
        };
        self.view_revision = n;
        self.pick_pending = None;
        true
    }
    /// Revokes only local state. The trusted compositor owner must revoke actual in-flight capture work; late results are ignored here.
    #[allow(
        dead_code,
        reason = "authentication and native host binding is not wired yet"
    )]
    pub(crate) fn revoke(&mut self) {
        self.clear_authority();
        let _ = self.bump();
    }
    /// Called only after trusted owner verifies ordered session/output facts.
    #[allow(
        dead_code,
        reason = "authentication and native host binding is not wired yet"
    )]
    pub(crate) fn observe_host(&mut self, h: HostSnapshot) -> bool {
        if self.high.is_some_and(|s| h.stamp <= s) {
            return false;
        }
        self.high = Some(h.stamp);
        self.revoke();
        if !h.valid() || !h.active_unlocked || !self.bump() {
            return false;
        }
        let output = h.outputs.first().map(|o| o.id);
        self.host = Some(h);
        if let Some(id) = output
            && !self.select_output(id)
        {
            self.revoke();
            return false;
        }
        true
    }
    pub fn supported(&self, mode: Mode) -> bool {
        self.host().is_some_and(|h| {
            h.capabilities.supports(mode)
                && !(mode.kind == Kind::Video
                    && (h.recording || self.confirmed_recording.is_some()))
        })
    }
    fn editing(&self) -> bool {
        matches!(self.phase, Phase::Editing | Phase::Finished(_))
    }
    pub fn select_mode(&mut self, mode: Mode) -> bool {
        if !self.editing() || !self.supported(mode) || !self.bump() {
            return false;
        }
        self.phase = Phase::Editing;
        self.mode = mode;
        self.picked = None;
        self.folder_pending = None;
        true
    }
    pub fn select_output(&mut self, id: u64) -> bool {
        if !self.editing() {
            return false;
        }
        let Some(bounds) = self
            .host()
            .and_then(|h| h.outputs.iter().find(|o| o.id == id))
            .map(|o| o.bounds)
        else {
            return false;
        };
        if !self.bump() {
            return false;
        }
        self.output = Some(id);
        self.selection = self
            .remembered
            .filter(|r| self.options.remember_selection && bounds.contains_rect(*r))
            .or_else(|| default_selection(bounds));
        self.picked = None;
        self.folder_pending = None;
        true
    }
    pub fn selected_bounds(&self) -> Option<Rect> {
        let id = self.output?;
        self.host()?
            .outputs
            .iter()
            .find(|o| o.id == id)
            .map(|o| o.bounds)
    }
    pub fn set_region(&mut self, r: Rect) -> bool {
        if !self.editing() || self.mode.source != Source::Region || !self.supported(self.mode) {
            return false;
        }
        if !r.valid()
            || !self.host().is_some_and(|h| {
                h.outputs
                    .iter()
                    .any(|o| o.bounds.contains(r.center()) && o.bounds.intersect(r).is_some())
            })
            || !self.bump()
        {
            return false;
        }
        self.selection = Some(r);
        true
    }
    /// Future authenticated native selection host only. A local snapshot is
    /// not a presentation receipt; the adapter must first verify the current
    /// native view and input generation. No caller or transport is wired yet.
    #[allow(
        dead_code,
        reason = "authentication and native host binding is not wired yet"
    )]
    pub(crate) fn begin_pick(&mut self) -> Option<PickRequest> {
        if !self.editing() || self.mode.source != Source::Window || !self.supported(self.mode) {
            return None;
        }
        let stamp = self.host()?.stamp;
        let output = self.output?;
        let id = self.serial.checked_add(1)?;
        if !self.bump() {
            return None;
        }
        self.serial = id;
        self.picked = None;
        let ticket = PickRequest {
            id,
            stamp,
            mode: self.mode,
            output,
            view_revision: self.view_revision,
        };
        self.pick_pending = Some(ticket);
        Some(ticket)
    }
    /// Verified compositor pick only, never guessed from name/app-ID/pointer.
    /// Consume the exact outstanding request even when its result is invalid.
    #[allow(
        dead_code,
        reason = "authentication and native host binding is not wired yet"
    )]
    pub(crate) fn set_picked(&mut self, ticket: PickRequest, pick: Picked) -> bool {
        if self.pick_pending != Some(ticket) {
            return false;
        }
        self.pick_pending = None;
        if !self.editing()
            || self.mode.source != Source::Window
            || !self.supported(self.mode)
            || ticket.mode != self.mode
            || self.output != Some(ticket.output)
            || ticket.view_revision != self.view_revision
            || pick.output != ticket.output
            || pick.token == 0
            || !pick.geometry.valid()
            || self.mode.kind == Kind::Video && pick.kind != PickKind::Window
        {
            return false;
        }
        if !self.host().is_some_and(|h| {
            h.stamp == ticket.stamp
                && h.outputs
                    .iter()
                    .any(|o| o.id == pick.output && o.bounds.intersect(pick.geometry).is_some())
        }) || !self.bump()
        {
            return false;
        }
        self.picked = Some(pick);
        true
    }
    pub fn start_partial(&mut self, clipboard: bool) -> bool {
        if !self.select_mode(MODES[2]) {
            return false;
        }
        self.style = Style::Partial;
        self.clipboard_shortcut = clipboard;
        self.selection = None;
        true
    }
    pub fn toggle_partial_window(&mut self) -> bool {
        if self.style != Style::Partial {
            return false;
        }
        self.select_mode(if self.mode.source == Source::Window {
            MODES[2]
        } else {
            MODES[1]
        })
    }
    pub fn set_timer(&mut self, timer: Timer) -> bool {
        if !self.editing() || !self.bump() {
            return false;
        }
        self.options.timer = timer;
        true
    }
    pub fn set_pointer(&mut self, kind: Kind, show: bool) -> bool {
        if !self.editing() || kind != self.mode.kind || !self.bump() {
            return false;
        }
        if kind == Kind::Video {
            self.options.record_pointer = show;
        } else {
            self.options.show_pointer = show;
        }
        true
    }
    pub fn set_remember_selection(&mut self, remember: bool) -> bool {
        if !self.editing() || !self.bump() {
            return false;
        }
        self.options.remember_selection = remember;
        if !remember {
            self.remembered = None;
        }
        true
    }
    pub fn set_destination(&mut self, kind: Kind, value: Destination) -> bool {
        if !self.editing()
            || kind != self.mode.kind
            || kind == Kind::Video && value == Destination::Clipboard
            || matches!(value, Destination::Custom(_))
            || !self.bump()
        {
            return false;
        }
        self.folder_pending = None;
        if kind == Kind::Video {
            self.options.video_destination = value;
        } else {
            self.options.image_destination = value;
        }
        true
    }
    pub fn choose_folder(&mut self) -> Option<Effect> {
        if !self.editing() {
            return None;
        }
        let h = self.host()?;
        if !h.capabilities.choose_folder {
            return None;
        }
        let stamp = h.stamp;
        let id = self.serial.checked_add(1)?;
        if !self.bump() {
            return None;
        }
        self.serial = id;
        let ticket = FolderRequest {
            id,
            stamp,
            kind: self.mode.kind,
        };
        self.folder_pending = Some(ticket);
        Some(Effect::ChooseFolder(ticket))
    }
    #[allow(
        dead_code,
        reason = "authentication and native host binding is not wired yet"
    )]
    pub(crate) fn folder_selected(&mut self, ticket: FolderRequest, folder: FolderChoice) -> bool {
        if self.folder_pending != Some(ticket) {
            return false;
        }
        self.folder_pending = None;
        if !self.editing()
            || !self
                .host()
                .is_some_and(|h| h.stamp == ticket.stamp && h.capabilities.choose_folder)
            || ticket.kind != self.mode.kind
            || !self.bump()
        {
            return false;
        }
        if ticket.kind == Kind::Video {
            self.options.video_destination = Destination::Custom(folder);
        } else {
            self.options.image_destination = Destination::Custom(folder);
        }
        true
    }
    pub fn set_microphone(&mut self, token: Option<u64>) -> bool {
        if !self.editing()
            || self.mode.kind != Kind::Video
            || !self.host().is_some_and(|h| {
                h.capabilities.microphone
                    && token.is_none_or(|t| h.microphones.iter().any(|m| m.token == t))
            })
            || !self.bump()
        {
            return false;
        }
        self.options.microphone = token;
        true
    }
    fn target(&self) -> Option<Target> {
        let h = self.host()?;
        match self.mode.source {
            Source::Screen => {
                let ids = if self.mode.kind == Kind::Video {
                    vec![self.output?]
                } else {
                    h.outputs.iter().map(|o| o.id).collect()
                };
                (!ids.is_empty()).then_some(Target::Screens(ids))
            }
            Source::Window => self.picked.map(Target::Picked),
            Source::Region => {
                let r = self.selection?;
                if r.width < 2 || r.height < 2 {
                    return None;
                }
                let o = h.outputs.iter().find(|o| o.bounds.contains(r.center()))?;
                let rect = r.intersect(o.bounds)?;
                if rect.width < 2 || rect.height < 2 {
                    return None;
                }
                Some(Target::Region { output: o.id, rect })
            }
        }
    }
    pub fn can_capture(&self) -> bool {
        self.editing() && self.supported(self.mode) && self.target().is_some()
    }
    /// User activation produces a pinned request, never a result or capture itself.
    pub fn activate(&mut self, now_ms: u64) -> Option<Effect> {
        if !self.can_capture() {
            return None;
        }
        let h = self.host()?;
        let stamp = h.stamp;
        let target = self.target()?;
        let video = self.mode.kind == Kind::Video;
        let microphone = if video && h.capabilities.microphone {
            self.options
                .microphone
                .filter(|t| h.microphones.iter().any(|m| m.token == *t))
        } else {
            None
        };
        let destination = if self.clipboard_shortcut && !video {
            Destination::Clipboard
        } else {
            self.options.destination(self.mode.kind).clone()
        };
        if video && destination == Destination::Clipboard {
            return None;
        }
        let id = self.serial.checked_add(1)?;
        let delay = if self.style == Style::Toolbar {
            self.options.timer.ms()
        } else {
            0
        };
        let deadline = now_ms.checked_add(delay)?;
        let cursor = if video {
            self.options.record_pointer
        } else {
            self.options.show_pointer
        };
        let request = Request {
            id,
            stamp,
            mode: self.mode,
            target,
            destination,
            cursor,
            microphone,
            pointer_settle_ms: if video || !cursor { 0 } else { 150 },
        };
        if !self.bump() {
            return None;
        }
        self.serial = id;
        self.folder_pending = None;
        if self.options.remember_selection && self.style == Style::Toolbar {
            self.remembered = self.selection;
        }
        if delay > 0 {
            self.phase = Phase::Countdown {
                request,
                deadline_ms: deadline,
            };
            None
        } else {
            self.phase = Phase::Awaiting(request.clone());
            Some(Effect::Submit(request))
        }
    }
    pub fn finish_drag(&mut self, region: Rect, now_ms: u64) -> Option<Effect> {
        if !self.set_region(region) {
            return None;
        }
        if self.style == Style::Partial {
            self.activate(now_ms)
        } else {
            None
        }
    }
    pub fn tick(&mut self, now_ms: u64) -> Option<Effect> {
        let Phase::Countdown {
            request,
            deadline_ms,
        } = &self.phase
        else {
            return None;
        };
        if now_ms < *deadline_ms {
            return None;
        }
        let request = request.clone();
        if !self
            .host()
            .is_some_and(|h| h.stamp == request.stamp && h.capabilities.supports(request.mode))
        {
            self.phase = Phase::Editing;
            let _ = self.bump();
            return None;
        }
        if !self.bump() {
            return None;
        }
        self.phase = Phase::Awaiting(request.clone());
        Some(Effect::Submit(request))
    }
    pub fn remaining(&self, now_ms: u64) -> Option<u64> {
        match &self.phase {
            Phase::Countdown { deadline_ms, .. } => {
                Some(deadline_ms.saturating_sub(now_ms).div_ceil(1000))
            }
            _ => None,
        }
    }
    pub fn cancel(&mut self) -> Option<Effect> {
        if self.options.remember_selection && self.style == Style::Toolbar {
            self.remembered = self.selection.filter(|r| r.valid());
        }
        let old = std::mem::replace(&mut self.phase, Phase::Editing);
        self.picked = None;
        self.clipboard_shortcut = false;
        self.style = Style::Toolbar;
        self.folder_pending = None;
        let _ = self.bump();
        match old {
            Phase::Awaiting(request) => Some(Effect::Cancel(request)),
            _ => None,
        }
    }
    /// An inert suggested basename for the exact current submitted file
    /// request. The authorized future delivery owner supplies civil time
    /// at the source capture/recording phase and candidate ordinal. This
    /// method never reserves a name, reads a clock or grants access.
    pub fn suggested_basename(
        &self,
        stamp: HostStamp,
        id: u64,
        at: CivilTimestamp,
        ordinal: u64,
    ) -> Option<String> {
        let Phase::Awaiting(request) = &self.phase else {
            return None;
        };
        if request.id != id
            || request.stamp != stamp
            || !self
                .host()
                .is_some_and(|host| host.stamp == stamp && host.capabilities.supports(request.mode))
            || request.destination == Destination::Clipboard
        {
            return None;
        }
        naming::basename(request.mode.kind, at, ordinal)
    }
    /// Exact current trusted result only; never interpret an arbitrary path as success.
    #[allow(
        dead_code,
        reason = "authentication and native host binding is not wired yet"
    )]
    pub(crate) fn complete(&mut self, stamp: HostStamp, id: u64, result: Outcome) -> bool {
        let Phase::Awaiting(request) = &self.phase else {
            return false;
        };
        if request.id != id
            || request.stamp != stamp
            || !self.host().is_some_and(|h| h.stamp == stamp)
        {
            return false;
        }
        let valid = match &result {
            Outcome::Saved(label) => {
                request.mode.kind == Kind::Image
                    && request.destination != Destination::Clipboard
                    && naming::valid_result_basename(label, MAX_LABEL_BYTES)
            }
            Outcome::IncompleteFiles { saved, unsaved } => {
                request.mode.kind == Kind::Image
                    && request.mode.source == Source::Screen
                    && request.destination != Destination::Clipboard
                    && *saved > 0
                    && *unsaved > 0
                    && matches!(
                        &request.target,
                        Target::Screens(outputs)
                            if outputs.len() > 1
                                && saved.checked_add(*unsaved) == Some(outputs.len())
                    )
            }
            Outcome::Copied => {
                request.mode.kind == Kind::Image && request.destination == Destination::Clipboard
            }
            Outcome::Taken => {
                request.mode.kind == Kind::Image && request.destination != Destination::Clipboard
            }
            Outcome::RecordingStarted(token) => request.mode.kind == Kind::Video && *token != 0,
            Outcome::Failed(reason) => !reason.is_empty() && reason.len() <= MAX_LABEL_BYTES,
        };
        if !self.bump() {
            return false;
        }
        if !valid {
            self.phase = Phase::Finished(Outcome::Failed("Invalid capture result".into()));
            return false;
        }
        if let Outcome::RecordingStarted(token) = &result {
            self.confirmed_recording = Some(*token);
        }
        self.phase = Phase::Finished(result);
        true
    }
    pub fn recording_indicated(&self) -> bool {
        self.confirmed_recording.is_some() || self.host().is_some_and(|h| h.recording)
    }
    /// TODO: Requires an exact nonreused recording-owner token and one-use
    /// stop request/receipt contract from the compositor. A recording bool
    /// or generic capability flag does not authorize stopping real work.
    pub fn stop_recording(&self) -> Option<Effect> {
        None
    }
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;

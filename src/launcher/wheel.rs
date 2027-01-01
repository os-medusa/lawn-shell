// SPDX-License-Identifier: GPL-3.0-only
//! Detached local page-wheel proposal, preserving lawn-launcher
//! 543924e46a8a50b5faa59fe6758534d07fefe81b src/ui.rs::wheel and
//! src/motion.rs::wheel source units/settling. Host supplies the current
//! exact admitted view and its actual monotonic input observations.
use super::{
    launch::ViewPin,
    menu::Scope,
    motion::{PageMotion, SwipeEnd, SwipeSource},
};
use std::{sync::Arc, time::Instant};
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WheelDelta {
    Lines(f64, f64),
    Pixels(f64, f64),
    Pages(f64, f64),
}
impl WheelDelta {
    fn value120(self) -> (f64, f64) {
        match self {
            Self::Lines(x, y) => (-40. * x, -40. * y),
            Self::Pixels(x, y) => (-x, -y),
            Self::Pages(x, y) => (-120. * x, -120. * y),
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub pin: ViewPin,
    pub scope: Scope,
    pub width: f64,
    pub pages: usize,
    pub page: usize,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PageIntent {
    pub pin: ViewPin,
    pub scope: Scope,
    pub page: usize,
}
/// One view-owned pointer gesture. Only PageMotion can choose its terminal
/// target; the shared gate verifies the exact frame before proposing it.
pub struct RootSwipe {
    frame: Frame,
    epoch: Arc<()>,
    motion: PageMotion,
    last: Instant,
    retired: bool,
}
impl RootSwipe {
    pub fn update(&mut self, x: f64, now: Instant) -> Option<bool> {
        if self.retired
            || !x.is_finite()
            || !(0. ..self.frame.width).contains(&x)
            || now < self.last
        {
            self.retired = true;
            return None;
        }
        self.last = now;
        self.motion.update_swipe(SwipeSource::Pointer, x, now);
        Some(self.motion.swiping())
    }
}
pub enum PointerEnd {
    Ignored,
    Click,
    Settled(Option<PageIntent>),
}
struct State {
    frame: Frame,
    motion: PageMotion,
    pending: Option<usize>,
    pointer_epoch: Arc<()>,
}
#[derive(Default)]
pub struct WheelGate {
    high: u64,
    last: Option<Instant>,
    state: Option<State>,
}
fn valid(f: &Frame) -> bool {
    f.pin.context.authority != 0
        && f.pin.context.session != 0
        && f.pin.context.output != 0
        && f.pin.context_revision != 0
        && f.pin.catalog != 0
        && f.pin.frame != 0
        && f.width.is_finite()
        && (1. ..=32768.).contains(&f.width)
        && (1..=4096).contains(&f.pages)
        && f.page < f.pages
}
fn same_route(a: &Frame, b: &Frame) -> bool {
    a.pin.context == b.pin.context
        && a.pin.context_revision == b.pin.context_revision
        && a.pin.catalog == b.pin.catalog
        && a.scope == b.scope
        && a.width == b.width
        && a.pages == b.pages
}
impl WheelGate {
    fn clock(&mut self, now: Instant) -> bool {
        if self.last.is_some_and(|last| now < last) {
            return false;
        }
        self.last = Some(now);
        true
    }
    /// A newer exact visual frame may acknowledge a pending page intent or
    /// replace it. No retry/second page proposal until that observed frame.
    /// Stale or inconsistent same-frame geometry never changes state.
    pub fn observe(&mut self, frame: Frame, now: Instant) -> bool {
        if frame.pin.frame < self.high {
            return false;
        }
        if frame.pin.frame == self.high {
            return self.state.as_ref().is_some_and(|s| s.frame == frame) && self.clock(now);
        }
        if !self.clock(now) {
            return false;
        }
        self.high = frame.pin.frame;
        if !valid(&frame) {
            self.state = None;
            return false;
        }
        if let Some(state) = self.state.as_mut()
            && same_route(&state.frame, &frame)
            && state.pending == Some(frame.page)
            && state.motion.page() == Some(frame.page)
        {
            state.motion.set_layout(frame.width, frame.pages, now);
            state.frame = frame;
            state.pending = None;
            return true;
        }
        let mut motion = PageMotion::new(frame.width, frame.pages);
        motion.jump_to_page(frame.page, now);
        self.state = Some(State {
            frame,
            motion,
            pending: None,
            pointer_epoch: Arc::new(()),
        });
        true
    }
    /// Read-only exact current local frame membership for sibling focused
    /// navigation intents. In particular, no same-pin A→B revoke→A revival.
    /// Actual native presentation is still a separate host receipt.
    pub fn matches_current(&self, frame: &Frame) -> bool {
        self.high == frame.pin.frame && self.state.as_ref().is_some_and(|s| &s.frame == frame)
    }
    /// A sibling local gesture must not close against a page transition that
    /// still awaits its exact replacement projection.
    pub fn has_pending(&self) -> bool {
        self.state
            .as_ref()
            .is_some_and(|state| state.pending.is_some())
    }
    /// Modal context/drag begins: lose partial wheel accumulation and any
    /// local pending proposal. Current same pin may later resume cleanly.
    /// Actual in-flight/native effects must still be revoked by host.
    pub fn suspend(&mut self, now: Instant) {
        if !self.clock(now) {
            return;
        }
        if let Some(s) = self.state.as_mut() {
            s.motion = PageMotion::new(s.frame.width, s.frame.pages);
            s.motion.jump_to_page(s.frame.page, now);
            s.pending = None;
            s.pointer_epoch = Arc::new(());
        }
    }
    /// Native lock/unknown session/owner loss must revoke real input too.
    pub fn revoke(&mut self) {
        self.state = None;
    }
    /// Detached current-root gesture, with no optimistic page projection.
    /// The view must drop this token on any retired paint/input context.
    pub fn begin_pointer(
        &mut self,
        frame: &Frame,
        x: f64,
        now: Instant,
    ) -> Option<RootSwipe> {
        if frame.scope != Scope::Root
            || !self.matches_current(frame)
            || self.has_pending()
            || !x.is_finite()
            || !(0. ..frame.width).contains(&x)
            || !self.clock(now)
        {
            return None;
        }
        let mut motion = PageMotion::new(frame.width, frame.pages);
        motion.jump_to_page(frame.page, now);
        if !motion.begin_swipe(SwipeSource::Pointer, x, now) {
            return None;
        }
        let state = self.state.as_mut().expect("exact current frame");
        state.pointer_epoch = Arc::new(());
        Some(RootSwipe {
            frame: frame.clone(),
            epoch: state.pointer_epoch.clone(),
            motion,
            last: now,
            retired: false,
        })
    }

    /// One terminal page proposal shares wheel's exact pending/reprojection
    /// slot. An edge/return-to-origin flick is consumed without dismissal or
    /// a new page. The sampled motion is retained only for settle timing;
    /// the view still renders the owner's committed page.
    pub fn end_pointer(
        &mut self,
        mut swipe: RootSwipe,
        x: f64,
        now: Instant,
    ) -> PointerEnd {
        if swipe.retired
            || !x.is_finite()
            || !(0. ..swipe.frame.width).contains(&x)
            || now < swipe.last
            || !self.matches_current(&swipe.frame)
            || self.has_pending()
            || self
                .state
                .as_ref()
                .is_none_or(|s| !Arc::ptr_eq(&s.pointer_epoch, &swipe.epoch))
            || !self.clock(now)
        {
            return PointerEnd::Ignored;
        }
        match swipe.motion.end_swipe(SwipeSource::Pointer, x, now) {
            SwipeEnd::Ignored => PointerEnd::Ignored,
            SwipeEnd::Click => PointerEnd::Click,
            SwipeEnd::Settled { page } => {
                let state = self.state.as_mut().expect("exact current frame");
                state.motion = swipe.motion;
                if page == state.frame.page {
                    return PointerEnd::Settled(None);
                }
                state.pending = Some(page);
                PointerEnd::Settled(Some(PageIntent {
                    pin: state.frame.pin,
                    scope: state.frame.scope.clone(),
                    page,
                }))
            }
        }
    }

    pub fn wheel(
        &mut self,
        pin: ViewPin,
        scope: &Scope,
        delta: WheelDelta,
        now: Instant,
    ) -> Option<PageIntent> {
        let s = self.state.as_ref()?;
        if s.frame.pin != pin || &s.frame.scope != scope || s.pending.is_some() {
            return None;
        }
        if !self.clock(now) {
            return None;
        }
        let s = self.state.as_mut()?;
        // A wheel event replaces the pointer gesture even before the
        // wheel accumulator has enough movement to turn a page.
        s.pointer_epoch = Arc::new(());
        let (x, y) = delta.value120();
        if !s.motion.wheel(x, y, now) {
            return None;
        }
        let page = s.motion.page()?;
        if page == s.frame.page {
            return None;
        }
        s.pending = Some(page);
        Some(PageIntent {
            pin,
            scope: scope.clone(),
            page,
        })
    }
}
#[cfg(test)]
#[path = "wheel_tests.rs"]
mod tests;

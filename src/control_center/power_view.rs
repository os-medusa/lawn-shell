// SPDX-License-Identifier: GPL-3.0-only
//! Stock Toolkit AlertView from the pinned Cutefish power_dialog content.
//! Local confirmation only, not a window, compositor/power/logind client or
//! execution authority; actual host must validate its current native review.
use super::adapters::{POWER_REVIEW_TEXT, PowerReview, PowerReviewPin};
use gpui::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Render, Styled, Subscription, Window, div, px,
};
use lawn_toolkit::ui::{
    button::ButtonClicked,
    dialog_window::{ALERT_WIDTH, AlertView},
    theme::Theme,
};
use std::rc::Rc;

pub type ReviewDispatch = Rc<dyn Fn(PowerReviewPin, bool, &mut App)>;
pub struct PowerReviewView {
    alert: Option<Entity<AlertView>>,
    current: Option<PowerReviewPin>,
    last_generation: u64,
    dispatch: ReviewDispatch,
    subscriptions: Vec<Subscription>,
}
impl PowerReviewView {
    pub fn new(dispatch: ReviewDispatch) -> Self {
        Self {
            alert: None,
            current: None,
            last_generation: 0,
            dispatch,
            subscriptions: vec![],
        }
    }
    /// Called with the current owner review, not arbitrary UI text. A repeat
    /// of an already retired local generation cannot revive the buttons.
    pub fn bind(&mut self, review: &PowerReview, cx: &mut Context<Self>) -> bool {
        let Some(pin) = review.pending() else {
            self.revoke(cx);
            return false;
        };
        if pin.generation() <= self.last_generation {
            return false;
        }
        self.revoke(cx);
        self.last_generation = pin.generation();
        let alert = AlertView::new(pin.action().title(), POWER_REVIEW_TEXT, cx);
        alert.confirm.update(cx, |b, cx| {
            b.set_text(pin.action().confirm_text());
            cx.notify();
        });
        for (button, accept) in [(&alert.confirm, true), (&alert.cancel, false)] {
            self.subscriptions
                .push(cx.subscribe(button, move |view, _, _: &ButtonClicked, cx| {
                    view.emit(pin, accept, cx);
                }));
        }
        self.alert = Some(cx.new(|_| alert));
        self.current = Some(pin);
        cx.notify();
        true
    }
    /// The actual native host may focus Cancel after its own frame receipt.
    /// This detached content never requests focus or opens a window.
    pub fn cancel_focus(&self, cx: &App) -> Option<gpui::FocusHandle> {
        Some(self.alert.as_ref()?.read(cx).cancel.read(cx).focus_handle())
    }
    pub fn revoke(&mut self, cx: &mut Context<Self>) {
        self.current = None;
        self.alert = None;
        self.subscriptions.clear();
        cx.notify();
    }
    fn emit(&mut self, pin: PowerReviewPin, accept: bool, cx: &mut Context<Self>) {
        if self.current != Some(pin) {
            return;
        }
        self.current = None;
        self.alert = None;
        cx.notify();
        // The host still has to consume the matching PowerReview pin, verify
        // current unlocked session/owner/frame, and handle user confirmation.
        (self.dispatch)(pin, accept, cx);
    }
}
impl Render for PowerReviewView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((pin, alert)) = self.current.zip(self.alert.clone()) else {
            return div();
        };
        let theme = Theme::current(cx);
        div()
            .w(px(ALERT_WIDTH as f32))
            .rounded(px(theme.window_radius as f32))
            .bg(gpui::Rgba::from(theme.background))
            .occlude()
            // Source cancel-first behavior: bare Escape cancels the exact
            // review; never use a held or modified shortcut to confirm.
            .capture_key_down(cx.listener(move |view, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                    if !event.is_held {
                        view.emit(pin, false, cx);
                    }
                    cx.stop_propagation();
                }
            }))
            .child(alert)
    }
}
#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::super::adapters::PowerAction;
    use super::*;
    use gpui::{Modifiers, TestAppContext, point};
    use std::cell::RefCell;
    #[gpui::test]
    fn current_power_review_is_one_shot_and_old_buttons_cannot_apply(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let mut review = PowerReview::default();
        let old = review.open(PowerAction::Restart).unwrap();
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let capture = emitted.clone();
        let (host, visual) = cx.add_window_view(|_, cx| {
            let mut view = PowerReviewView::new(Rc::new(move |pin, accept, _| {
                capture.borrow_mut().push((pin, accept))
            }));
            assert!(view.bind(&review, cx));
            view
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let current = review.open(PowerAction::Shutdown).unwrap();
        visual.update(|_, cx| {
            host.update(cx, |view, cx| {
                assert!(view.bind(&review, cx));
                let alert = view.alert.as_ref().unwrap().read(cx);
                assert_eq!(alert.title.text(), "Shut down now?");
                assert_eq!(alert.confirm.read(cx).text(), "Shut Down");
                assert_eq!(alert.cancel.read(cx).text(), "Cancel");
                assert!(view.cancel_focus(cx).is_some());
                view.emit(old, true, cx);
                assert!(emitted.borrow().is_empty());
            })
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let cancel = visual.update(|w, cx| {
            let alert = host.read(cx).alert.as_ref().unwrap().read(cx);
            let rect = alert.layout(ALERT_WIDTH, w, cx).cancel.unwrap();
            point(
                px((rect.x + rect.width / 2.) as f32),
                px((rect.y + rect.height / 2.) as f32),
            )
        });
        visual.simulate_click(cancel, Modifiers::default());
        assert_eq!(&*emitted.borrow(), &[(current, false)]);
        visual.update(|_, cx| {
            host.update(cx, |view, cx| {
                assert!(view.cancel_focus(cx).is_none());
                view.emit(current, true, cx);
                assert!(!view.bind(&review, cx));
            })
        });
        assert!(review.finish(current, false).is_none());
        assert!(review.finish(current, true).is_none());
        let next = review.open(PowerAction::Logout).unwrap();
        visual.update(|_, cx| host.update(cx, |view, cx| assert!(view.bind(&review, cx))));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let confirm = visual.update(|w, cx| {
            let rect = host
                .read(cx)
                .alert
                .as_ref()
                .unwrap()
                .read(cx)
                .layout(ALERT_WIDTH, w, cx)
                .confirm;
            point(
                px((rect.x + rect.width / 2.) as f32),
                px((rect.y + rect.height / 2.) as f32),
            )
        });
        visual.simulate_click(confirm, Modifiers::default());
        assert_eq!(&*emitted.borrow(), &[(current, false), (next, true)]);
        assert_eq!(
            review.finish(next, true).unwrap().action(),
            PowerAction::Logout
        );
        assert!(review.finish(next, true).is_none());
    }
}

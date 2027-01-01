// SPDX-License-Identifier: GPL-3.0-only
//! Source-informed screenshot controls rendered with stock Lawn Toolkit/Base.
//! This is a local fixture/host view; it never creates a capture backend.
use super::model::*;
use gpui::{
    App, Bounds, Div, FocusHandle, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Pixels, Point as GPoint, StatefulInteractiveElement, Styled, Subscription, Window, canvas, div,
    px, svg,
};
use lawn_toolkit::ui::{
    color_id::ColorId, color_provider::ColorProvider, controls, label::Label, theme::Theme,
};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ViewStamp {
    host: Option<HostStamp>,
    revision: u64,
    mode: Mode,
    output: Option<u64>,
}
impl ViewStamp {
    fn current(ui: &CaptureUi) -> Self {
        Self {
            host: ui.host().map(|h| h.stamp),
            revision: ui.view_revision(),
            mode: ui.mode(),
            output: ui.output(),
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UiOp {
    Close,
    ToggleOptions,
    Mode(Mode),
    Capture,
    Destination(Kind, Destination),
    ChooseFolder,
    Timer(Timer),
    Pointer(Kind, bool),
    Remember(bool),
    Microphone(Option<u64>),
    SelectOutput(u64),
    FinishRegion(Rect),
    StopRecording,
    TogglePartialWindow,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ViewAction {
    stamp: ViewStamp,
    pub op: UiOp,
}
impl ViewAction {
    pub fn matches(&self, ui: &CaptureUi) -> bool {
        self.stamp == ViewStamp::current(ui)
    }
}
pub type Dispatch = Rc<dyn Fn(ViewAction, &mut App)>;
fn send(dispatch: &Dispatch, stamp: &ViewStamp, op: UiOp, cx: &mut App) {
    dispatch(
        ViewAction {
            stamp: stamp.clone(),
            op,
        },
        cx,
    )
}
fn color(id: ColorId, cx: &App) -> gpui::Rgba {
    ColorProvider::current(cx).get(id).into()
}
fn icon_bytes(mode: Mode) -> &'static [u8] {
    match mode.index() {
        0 => include_bytes!("icons/capture-screen.svg"),
        1 => include_bytes!("icons/capture-window.svg"),
        2 => include_bytes!("icons/capture-selection.svg"),
        3 => include_bytes!("icons/record-screen.svg"),
        4 => include_bytes!("icons/record-window.svg"),
        _ => include_bytes!("icons/record-selection.svg"),
    }
}
fn busy(ui: &CaptureUi) -> bool {
    matches!(ui.phase(), Phase::Countdown { .. } | Phase::Awaiting(_))
}
fn mode_button(mode: Mode, ui: &CaptureUi, dispatch: Dispatch, cx: &App) -> controls::Button {
    let theme = Theme::current(cx);
    let enabled = ui.supported(mode) && !busy(ui);
    let selected = ui.mode() == mode;
    let stamp = ViewStamp::current(ui);
    let hover = color(ColorId::ButtonBackgroundHovered, cx);
    let pressed = color(ColorId::ButtonBackgroundPressed, cx);
    let focus = color(ColorId::ButtonFocusRing, cx);
    let selected_fill = color(ColorId::ItemPressed, cx);
    let ink: gpui::Rgba = (if enabled {
        theme.text
    } else {
        theme.disabled_text
    })
    .into();
    controls::Button::new(format!("capture-mode-{}", mode.index()))
        .debug_selector(move || format!("capture-mode-bounds-{}", mode.index()))
        .accessibility_label(mode.label())
        .selected(selected)
        .disabled(!enabled)
        .w(px(40.))
        .h(px(36.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(theme.medium_radius as f32))
        .border_1()
        .border_color(gpui::transparent_black())
        .bg(gpui::transparent_black())
        .styles(move |s| s.selected(move |s| s.bg(selected_fill)))
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(pressed))
        .focus_visible(move |s| s.border_color(focus))
        .child(svg().data(icon_bytes(mode)).size(px(24.)).text_color(ink))
        .on_click(move |_, _, cx| send(&dispatch, &stamp, UiOp::Mode(mode), cx))
}
#[allow(
    clippy::too_many_arguments,
    reason = "Explicit local intent, current snapshot and Toolkit render context; no hidden state."
)]
fn text_button(
    id: &str,
    label: &str,
    enabled: bool,
    op: UiOp,
    ui: &CaptureUi,
    dispatch: Dispatch,
    w: &Window,
    cx: &App,
) -> controls::Button {
    let stamp = ViewStamp::current(ui);
    controls::button_with_state(id.to_owned(), label, !enabled, w, cx)
        .h(px(36.))
        .on_click(move |_, _, cx| send(&dispatch, &stamp, op.clone(), cx))
}
fn separator(cx: &App) -> Div {
    div()
        .flex_none()
        .w(px(1.))
        .h(px(20.))
        .bg(color(ColorId::Separator, cx))
        .mx(px(4.))
}
pub fn toolbar(
    ui: &CaptureUi,
    options_open: bool,
    dispatch: Dispatch,
    w: &Window,
    cx: &App,
) -> Div {
    let theme = Theme::current(cx);
    let mut row = div()
        .flex()
        .items_center()
        .gap(px(2.))
        .p(px(6.))
        .rounded(px(theme.huge_radius as f32))
        .bg(gpui::Rgba::from(theme.second_background))
        .child(
            text_button(
                "screenshot-close",
                "×",
                true,
                UiOp::Close,
                ui,
                dispatch.clone(),
                w,
                cx,
            )
            .w(px(40.))
            .accessibility_label("Close capture toolbar"),
        )
        .child(separator(cx));
    for (i, mode) in MODES.into_iter().enumerate() {
        row = row.child(mode_button(mode, ui, dispatch.clone(), cx));
        if i == 2 || i == 5 {
            row = row.child(separator(cx));
        }
    }
    row = row.child(text_button(
        "capture-options",
        if options_open {
            "Options ▴"
        } else {
            "Options ▾"
        },
        !busy(ui),
        UiOp::ToggleOptions,
        ui,
        dispatch.clone(),
        w,
        cx,
    ));
    if ui.mode().action_visible() {
        row = row.child(text_button(
            "capture-action",
            ui.mode().action(),
            ui.can_capture(),
            UiOp::Capture,
            ui,
            dispatch.clone(),
            w,
            cx,
        ));
    }
    if ui.recording_indicated() {
        row = row.child(text_button(
            "capture-stop",
            "Stop recording",
            false,
            UiOp::StopRecording,
            ui,
            dispatch,
            w,
            cx,
        ));
    }
    row
}
fn heading(text: &str, w: &Window, cx: &App) -> Div {
    let mut l = Label::new(text);
    l.set_weight(600);
    l.element(w, cx)
}
#[allow(
    clippy::too_many_arguments,
    reason = "Explicit local intent, current snapshot and Toolkit render context; no hidden state."
)]
fn choice(
    id: String,
    label: String,
    checked: bool,
    enabled: bool,
    op: UiOp,
    ui: &CaptureUi,
    dispatch: Dispatch,
    cx: &App,
) -> impl IntoElement {
    let stamp = ViewStamp::current(ui);
    controls::radio(id, label, checked, !enabled, cx).on_change(move |on, _, _, cx| {
        if on {
            send(&dispatch, &stamp, op.clone(), cx)
        }
    })
}
pub fn options_panel(ui: &CaptureUi, dispatch: Dispatch, w: &Window, cx: &App) -> Div {
    let theme = Theme::current(cx);
    let mode = ui.mode();
    let opts = ui.options();
    let enabled = !busy(ui);
    let stamp = ViewStamp::current(ui);
    let mut panel = div()
        .w(px(300.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .p(px(12.))
        .rounded(px(theme.big_radius as f32))
        .bg(gpui::Rgba::from(theme.second_background))
        .child(heading("Save to", w, cx));
    let mut destinations = vec![
        (
            Destination::Default,
            if mode.kind == Kind::Video {
                "Videos"
            } else {
                "Screenshots"
            },
        ),
        (Destination::Desktop, "Desktop"),
        (Destination::Documents, "Documents"),
    ];
    if mode.kind == Kind::Image {
        destinations.push((Destination::Clipboard, "Clipboard"));
    }
    for (i, (dest, label)) in destinations.into_iter().enumerate() {
        panel = panel.child(choice(
            format!("capture-dest-{i}"),
            label.into(),
            opts.destination(mode.kind) == &dest,
            enabled,
            UiOp::Destination(mode.kind, dest),
            ui,
            dispatch.clone(),
            cx,
        ));
    }
    if let Destination::Custom(folder) = opts.destination(mode.kind) {
        panel = panel.child(Label::new(folder.label()).element(w, cx));
    }
    panel = panel
        .child(text_button(
            "capture-other-location",
            "Other Location…",
            enabled && ui.host().is_some_and(|h| h.capabilities.choose_folder),
            UiOp::ChooseFolder,
            ui,
            dispatch.clone(),
            w,
            cx,
        ))
        .child(heading("Timer", w, cx));
    for (i, (timer, label)) in [
        (Timer::None, "None"),
        (Timer::Five, "5 Seconds"),
        (Timer::Ten, "10 Seconds"),
    ]
    .into_iter()
    .enumerate()
    {
        panel = panel.child(choice(
            format!("capture-timer-{i}"),
            label.into(),
            opts.timer == timer,
            enabled,
            UiOp::Timer(timer),
            ui,
            dispatch.clone(),
            cx,
        ));
    }
    if mode.kind == Kind::Video {
        panel = panel.child(heading("Microphone", w, cx));
        let allowed = enabled && ui.host().is_some_and(|h| h.capabilities.microphone);
        panel = panel.child(choice(
            "capture-mic-none".into(),
            "None".into(),
            opts.microphone.is_none(),
            allowed,
            UiOp::Microphone(None),
            ui,
            dispatch.clone(),
            cx,
        ));
        if let Some(h) = ui.host() {
            for m in &h.microphones {
                panel = panel.child(choice(
                    format!("capture-mic-{}", m.token),
                    m.label.clone(),
                    opts.microphone == Some(m.token),
                    allowed,
                    UiOp::Microphone(Some(m.token)),
                    ui,
                    dispatch.clone(),
                    cx,
                ));
            }
        }
    }
    panel = panel.child(heading("Options", w, cx));
    let pointer = if mode.kind == Kind::Video {
        opts.record_pointer
    } else {
        opts.show_pointer
    };
    let p = dispatch.clone();
    let ps = stamp.clone();
    panel
        .child(
            controls::switch(
                "capture-pointer",
                "Show Mouse Pointer",
                pointer,
                !enabled,
                cx,
            )
            .on_change(move |next, _, _, cx| send(&p, &ps, UiOp::Pointer(mode.kind, next), cx)),
        )
        .child(
            controls::switch(
                "capture-remember",
                "Remember Last Selection",
                opts.remember_selection,
                !enabled,
                cx,
            )
            .on_change(move |next, _, _, cx| send(&dispatch, &stamp, UiOp::Remember(next), cx)),
        )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PreviewContext {
    stamp: HostStamp,
    revision: u64,
    output: u64,
    mode: Mode,
    style: Style,
    bounds: Rect,
    enabled: bool,
}
#[derive(Clone, Copy)]
struct Gesture {
    ctx: PreviewContext,
    anchor: Point,
    original: Option<Rect>,
    handle: Handle,
    partial: Option<PartialDrag>,
    draft: Option<Rect>,
}
#[derive(Default)]
pub struct PreviewState {
    context: Option<PreviewContext>,
    bounds: Option<Bounds<Pixels>>,
    gesture: Option<Gesture>,
    focus: Option<FocusHandle>,
    focus_out: Option<Subscription>,
}
impl PreviewState {
    fn record_bounds(&mut self, context: PreviewContext, bounds: Bounds<Pixels>) {
        if self.context == Some(context) {
            self.bounds = Some(bounds);
        }
    }

    // Check before taking: a retired callback must not consume a newer drag.
    fn take_gesture(&mut self, context: PreviewContext) -> Option<Gesture> {
        if self.context != Some(context) || self.gesture.is_none_or(|g| g.ctx != context) {
            return None;
        }
        self.gesture.take()
    }

    fn retire_unfocused(
        &mut self,
        context: PreviewContext,
        focus: &FocusHandle,
        window: &Window,
    ) -> bool {
        self.context == Some(context)
            && self.focus.as_ref() == Some(focus)
            && !focus.is_focused(window)
            && self.take_gesture(context).is_some()
    }

    fn set_space(&mut self, context: PreviewContext, held: bool, repeat: bool) -> bool {
        if self.context != Some(context) {
            return false;
        }
        let Some(gesture) = self.gesture.as_mut().filter(|g| g.ctx == context) else {
            return false;
        };
        let Some(partial) = gesture.partial.as_mut() else {
            return false;
        };
        if !repeat {
            partial.set_space(held);
        }
        true
    }
}
fn preview_context(ui: &CaptureUi) -> Option<PreviewContext> {
    let host = ui.host()?;
    Some(PreviewContext {
        stamp: host.stamp,
        revision: ui.view_revision(),
        output: ui.output()?,
        mode: ui.mode(),
        style: ui.style(),
        bounds: ui.selected_bounds()?,
        enabled: ui.mode().source == Source::Region && ui.supported(ui.mode()) && !busy(ui),
    })
}
fn logical_point(bounds: Bounds<Pixels>, output: Rect, p: GPoint<Pixels>) -> Option<Point> {
    let w = f64::from(bounds.size.width);
    let h = f64::from(bounds.size.height);
    if w <= 0. || h <= 0. {
        return None;
    }
    let x = (f64::from(p.x - bounds.origin.x) / w).clamp(0., 1.);
    let y = (f64::from(p.y - bounds.origin.y) / h).clamp(0., 1.);
    Some(Point {
        x: (f64::from(output.x) + x * f64::from(output.width) + 0.5).floor() as i32,
        y: (f64::from(output.y) + y * f64::from(output.height) + 0.5).floor() as i32,
    })
}
/// A schematic, blank logical selection fixture, never captured screen pixels.
/// The empty canvas only records native GPUI layout bounds, not image content.
pub fn selection_preview(
    ui: &CaptureUi,
    retained: Rc<RefCell<PreviewState>>,
    dispatch: Dispatch,
    w: &Window,
    cx: &App,
) -> Div {
    let theme = Theme::current(cx);
    let Some(context) = preview_context(ui) else {
        let mut state = retained.borrow_mut();
        state.context = None;
        state.bounds = None;
        state.gesture = None;
        state.focus = None;
        state.focus_out = None;
        return div()
            .w(px(420.))
            .h(px(240.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(theme.medium_radius as f32))
            .bg(gpui::Rgba::from(theme.alternate_background))
            .child(
                Label::new("Capture unavailable: compositor presentation not connected")
                    .element(w, cx),
            );
    };
    let focus = {
        let mut state = retained.borrow_mut();
        if state.context != Some(context) {
            state.context = Some(context);
            state.bounds = None;
            state.gesture = None;
            state.focus_out = None;
            state.focus =
                (context.enabled && context.style == Style::Partial).then(|| cx.focus_handle());
        }
        state.focus.clone()
    };
    let output = context.bounds;
    let scale = (420. / f64::from(output.width)).min(240. / f64::from(output.height));
    let width = f64::from(output.width) * scale;
    let height = f64::from(output.height) * scale;
    let active_draft = retained
        .borrow()
        .gesture
        .filter(|g| g.ctx == context)
        .map(|g| g.draft);
    let selection = if let Some(draft) = active_draft {
        draft.and_then(|r| r.intersect(output))
    } else {
        match context.mode.source {
            Source::Region => ui.selection().and_then(|r| r.intersect(output)),
            Source::Window => ui.picked().and_then(|p| p.geometry.intersect(output)),
            Source::Screen => None,
        }
    };
    let mut preview = div()
        .id("capture-selection-preview")
        .debug_selector(|| "capture-selection-preview".into())
        .relative()
        .w(px(width as f32))
        .h(px(height as f32))
        .flex_none()
        .rounded(px(theme.small_radius as f32))
        .bg(gpui::Rgba::from(theme.alternate_background));
    if let Some(r) = selection {
        let l = (i64::from(r.x) - i64::from(output.x)) as f64 * scale;
        let t = (i64::from(r.y) - i64::from(output.y)) as f64 * scale;
        preview = preview.child(
            div()
                .absolute()
                .left(px(l as f32))
                .top(px(t as f32))
                .w(px((f64::from(r.width) * scale) as f32))
                .h(px((f64::from(r.height) * scale) as f32))
                .border_1()
                .border_color(gpui::Rgba::from(theme.highlight))
                .debug_selector(|| "capture-region-bounds".into()),
        );
    }
    let measured = retained.clone();
    preview = preview.child(
        canvas(
            move |bounds, _, _| measured.borrow_mut().record_bounds(context, bounds),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0(),
    );
    if !context.enabled {
        return div().child(preview);
    }
    let original = if context.style == Style::Toolbar {
        ui.selection()
    } else {
        None
    };
    let stamp = ViewStamp::current(ui);
    let down = retained.clone();
    let moved = retained.clone();
    let up = retained.clone();
    let out = retained.clone();
    preview = preview
        .on_mouse_down(MouseButton::Left, move |event, w, cx| {
            let mut s = down.borrow_mut();
            if s.context != Some(context) {
                return;
            }
            let Some(p) = s
                .bounds
                .and_then(|b| logical_point(b, output, event.position))
            else {
                return;
            };
            let handle = original.map_or(Handle::Outside, |r| handle_at(r, p));
            s.gesture = Some(Gesture {
                ctx: context,
                anchor: p,
                original,
                handle,
                partial: if context.style == Style::Partial {
                    PartialDrag::new(output, p)
                } else {
                    None
                },
                draft: original,
            });
            let focus = s.focus.clone();
            let subscribe = s.focus_out.is_none();
            drop(s);
            if let Some(focus) = focus {
                if subscribe {
                    let weak = Rc::downgrade(&down);
                    let lost_focus = focus.clone();
                    let subscription = w.on_focus_out(&focus, cx, move |_, w, _| {
                        if let Some(retained) = weak.upgrade()
                            && retained
                                .borrow_mut()
                                .retire_unfocused(context, &lost_focus, w)
                        {
                            w.refresh();
                        }
                    });
                    down.borrow_mut().focus_out = Some(subscription);
                }
                // Only an explicit pointer press in this enabled Partial
                // preview gives its own local element focus, never global focus.
                focus.focus(w, cx);
            }
            w.refresh();
        })
        .on_mouse_move(move |event, w, _| {
            if !event.dragging() {
                return;
            }
            let mut s = moved.borrow_mut();
            let Some(mut g) = s.gesture.filter(|g| g.ctx == context) else {
                return;
            };
            if context.style == Style::Partial && !s.focus.as_ref().is_some_and(|f| f.is_focused(w))
            {
                let _ = s.take_gesture(context);
                drop(s);
                w.refresh();
                return;
            }
            let Some(p) = s
                .bounds
                .and_then(|b| logical_point(b, output, event.position))
            else {
                return;
            };
            let draft = if context.style == Style::Partial {
                g.partial
                    .as_mut()
                    .and_then(|draft| draft.update(p, event.modifiers.alt, event.modifiers.shift))
            } else {
                drag_rect(output, g.original, g.handle, g.anchor, p)
            };
            if let Some(current) = s.gesture.as_mut() {
                current.partial = g.partial;
                current.draft = draft;
            }
            drop(s);
            w.refresh();
        })
        .on_mouse_up(MouseButton::Left, move |event, w, cx| {
            let mut s = up.borrow_mut();
            let Some(g) = s.take_gesture(context) else {
                return;
            };
            if context.style == Style::Partial && !s.focus.as_ref().is_some_and(|f| f.is_focused(w))
            {
                drop(s);
                w.refresh();
                return;
            }
            let draft = if context.style == Style::Partial {
                // The source commits the last moved partial draft, not a
                // new geometry inferred from release modifiers or position.
                g.draft.filter(|r| r.width >= 2 && r.height >= 2)
            } else {
                s.bounds
                    .and_then(|b| logical_point(b, output, event.position))
                    .and_then(|p| drag_rect(output, g.original, g.handle, g.anchor, p))
            };
            drop(s);
            w.refresh();
            if let Some(r) = draft {
                send(&dispatch, &stamp, UiOp::FinishRegion(r), cx);
            }
        })
        .on_mouse_up_out(MouseButton::Left, move |_, w, _| {
            if out.borrow_mut().take_gesture(context).is_some() {
                w.refresh();
            }
        });
    if let Some(focus) = focus {
        let press = retained.clone();
        let release = retained.clone();
        let down_focus = focus.clone();
        let up_focus = focus.clone();
        preview = preview
            .track_focus(&focus)
            .on_key_down(move |event, w, cx| {
                if event.keystroke.key == "space"
                    && down_focus.is_focused(w)
                    && press.borrow_mut().set_space(context, true, event.is_held)
                {
                    cx.stop_propagation();
                }
            })
            .on_key_up(move |event, w, cx| {
                if event.keystroke.key == "space"
                    && up_focus.is_focused(w)
                    && release.borrow_mut().set_space(context, false, false)
                {
                    cx.stop_propagation();
                }
            });
    }
    // Idle overlay Space toggles selection mode and repicks the native
    // surface in the source; that requires the separate host focus contract.
    div().child(preview)
}

pub fn status_text(ui: &CaptureUi, now_ms: u64) -> String {
    match ui.phase() {
        Phase::Editing => {
            if ui.host().is_some() {
                "Ready for host-supported selection".into()
            } else {
                "Capture unavailable".into()
            }
        }
        Phase::Countdown { .. } => {
            format!("Capture in {} seconds", ui.remaining(now_ms).unwrap_or(0))
        }
        Phase::Awaiting(_) => "Waiting for compositor result".into(),
        Phase::Finished(Outcome::Saved(_)) => "Screenshot saved".into(),
        Phase::Finished(Outcome::IncompleteFiles { .. }) => {
            "Some screenshots were saved; others could not be saved.".into()
        }
        Phase::Finished(Outcome::Copied) => "Copied to the clipboard".into(),
        Phase::Finished(Outcome::Taken) => "Capture completed".into(),
        Phase::Finished(Outcome::RecordingStarted(_)) => "Recording started".into(),
        Phase::Finished(Outcome::Failed(reason)) => format!("Capture failed: {reason}"),
    }
}
/// Local fixture composition, not a LayerShell opener or capture controller.
pub fn panel(
    ui: &CaptureUi,
    options_open: bool,
    retained: Rc<RefCell<PreviewState>>,
    dispatch: Dispatch,
    now_ms: u64,
    w: &Window,
    cx: &App,
) -> Div {
    let stamp = ViewStamp::current(ui);
    let key_dispatch = dispatch.clone();
    let mut panel = div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.))
        .child(selection_preview(ui, retained, dispatch.clone(), w, cx));
    if let Some(h) = ui.host() {
        let mut outputs = div().flex().gap(px(6.));
        for output in &h.outputs {
            outputs = outputs.child(choice(
                format!("capture-output-{}", output.id),
                output.label.clone(),
                ui.output() == Some(output.id),
                !busy(ui),
                UiOp::SelectOutput(output.id),
                ui,
                dispatch.clone(),
                cx,
            ));
        }
        panel = panel.child(outputs);
    }
    panel = panel
        .child(toolbar(ui, options_open, dispatch.clone(), w, cx))
        .child(Label::new(status_text(ui, now_ms)).element(w, cx));
    if options_open {
        panel = panel.child(options_panel(ui, dispatch, w, cx));
    }
    // Escape is local to the focused subtree. Enter/Space remain stock control
    // activation keys; source overlay-specific shortcuts require the real
    // authenticated selection-overlay focus contract, not a global handler.
    panel.on_key_down(move |event, _, cx| {
        if !event.is_held
            && !event.keystroke.modifiers.modified()
            && event.keystroke.key == "escape"
        {
            cx.stop_propagation();
            send(&key_dispatch, &stamp, UiOp::Close, cx);
        }
    })
}

#[cfg(all(test, feature = "ui-tests"))]
#[path = "view_tests.rs"]
mod tests;

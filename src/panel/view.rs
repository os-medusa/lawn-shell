// SPDX-License-Identifier: GPL-3.0-only
//! Source MenuBar strip composition using the one shared Toolkit App. The
//! panel owns no private bus, Wayland connection or separate popup renderer.
use super::clock::ClockPresentation;
use super::model::{HEIGHT, Intent, Menu, Operation, Projection, Stamp};
use gpui::{
    AnyElement, App, Bounds, DisplayId, Div, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, WindowBackgroundAppearance, WindowBounds,
    WindowKind, WindowOptions, div,
    layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions},
    point, px, size,
};
use lawn_toolkit::ui::{button::size_for_label, controls, label::Label, theme::Theme};
use std::rc::Rc;
pub type Dispatch = Rc<dyn Fn(Intent, &mut App)>;
const ITEM_PAD: f32 = 12.;

fn strip_surface(cx: &App) -> Div {
    let theme = Theme::current(cx);
    div()
        .w_full()
        .h(px(HEIGHT as f32))
        .overflow_hidden()
        .flex()
        .items_center()
        .text_color(gpui::Rgba::from(theme.text))
        .bg(gpui::Rgba::from(theme.second_background))
}

/// Read-only clock contents on the shared panel chrome. No action, host
/// role, exclusive reservation, or input is installed by this view builder.
pub fn passive_clock_strip(clock: &ClockPresentation, window: &Window, cx: &App) -> Option<Div> {
    passive_panel_sources(clock.text(), None, PanelLabels::default(), window, cx)
}

#[derive(Default, Clone, Copy)]
pub(crate) struct PanelLabels<'a> {
    pub title: &'a str,
    pub tops: &'a [String],
    pub unplaced_status: Option<usize>,
}
impl PanelLabels<'_> {
    fn visible_tops(&self) -> impl Iterator<Item = String> {
        self.tops
            .iter()
            .map(|label| plain_label(label))
            .filter(|label| !label.trim().is_empty())
            .take(4)
    }
    pub(crate) fn has_visible_content(&self, clock: Option<&str>) -> bool {
        clock.is_some_and(|text| !text.trim().is_empty())
            || !self.title.trim().is_empty()
            || self.visible_tops().next().is_some()
    }
}
pub(crate) fn passive_panel_sources(
    clock: Option<&str>,
    paint: Option<ClockPaint>,
    labels: PanelLabels<'_>,
    window: &Window,
    cx: &App,
) -> Option<Div> {
    use lawn_toolkit::ui::geometry::Color;
    let foreground = paint
        .as_ref()
        .map(|p| Color::rgb(if p.light_contents { 0xffffff } else { 0x000000 }));
    let make_label = |value: &str| {
        let mut label = Label::new(value);
        if let Some(color) = foreground {
            label.set_color(Some(color.into()));
        }
        label.element(window, cx)
    };
    if !labels.has_visible_content(clock) {
        // Unplaced status metadata and a blank clock are not visible root content.
        return None;
    }
    let clock = clock.filter(|s| !s.trim().is_empty()).map(make_label);
    let mut strip = strip_surface(cx).relative();
    if let Some(paint) = paint {
        strip = strip.bg(gpui::Rgba::from(Color::from_argb(paint.fill)));
        if let Some(top) = paint.gradient {
            let top = Color::from_argb(top);
            strip = strip.child(div().absolute().size_full().bg(gpui::linear_gradient(
                180.,
                gpui::linear_color_stop(gpui::Rgba::from(top), 0.),
                gpui::linear_color_stop(gpui::Rgba::from(top.with_alpha(0.)), 1.),
            )));
        }
    }
    let mut left = div()
        .min_w_0()
        .flex_1()
        .overflow_hidden()
        .flex()
        .items_center()
        .gap(px(ITEM_PAD));
    if !labels.title.trim().is_empty() {
        left = left.child(
            div()
                .max_w(px(240.))
                .overflow_hidden()
                .pl(px(ITEM_PAD))
                .child(make_label(labels.title)),
        );
    }
    // Plain display, not buttons: no open, activate, proxy invocation or popup.
    for text in labels.visible_tops() {
        left = left.child(
            div()
                .flex_none()
                .max_w(px(160.))
                .overflow_hidden()
                .child(make_label(&text)),
        );
    }
    let clock = clock.map(|clock| {
        div()
            .id("panel-clock")
            .role(gpui::Role::Group)
            .aria_label("Clock")
            .h_full()
            .flex_none()
            .flex()
            .items_center()
            .px(px(ITEM_PAD))
            .debug_selector(|| "passive-panel-clock".into())
            .child(clock)
    });
    // Unplaced native surfaces are not tray icons. Report complete metadata
    // only to accessibility clients; never invent a visible item or rectangle.
    let strip = strip.debug_selector(|| "passive-panel-strip".into());
    if labels.title.is_empty() && labels.tops.is_empty() && labels.unplaced_status.is_none() {
        return Some(strip.justify_end().child(clock?));
    }
    let group = div()
        .id("panel-contents")
        .role(gpui::Role::Group)
        .aria_label("Panel")
        .size_full()
        .flex()
        .items_center()
        .justify_between()
        .child(left)
        .children(clock);
    let group = if let Some(count) = labels.unplaced_status {
        group.aria_description(format!("Unplaced native status items: {count}"))
    } else {
        group
    };
    Some(strip.child(group))
}
pub(crate) struct ClockPaint {
    pub fill: u32,
    pub gradient: Option<u32>,
    pub light_contents: bool,
}
/// True LayerShell, opposing left/right anchors with requested width zero
/// delegate output width to compositor. No simulated global position.
pub fn options(display: DisplayId) -> WindowOptions {
    options_on(Some(display))
}

pub(crate) fn options_on(display: Option<DisplayId>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.), px(0.)),
            size: size(px(0.), px(HEIGHT as f32)),
        })),
        kind: WindowKind::LayerShell(LayerShellOptions {
            namespace: "lawn-shell-panel".into(),
            layer: Layer::Top,
            anchor: Anchor::TOP | Anchor::LEFT | Anchor::RIGHT,
            exclusive_zone: Some(px(HEIGHT as f32)),
            exclusive_edge: Some(Anchor::TOP),
            margin: None,
            keyboard_interactivity: KeyboardInteractivity::None,
        }),
        display_id: display,
        titlebar: None,
        focus: false,
        show: true,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("lawn-shell".into()),
        ..Default::default()
    }
}
/// Original panel menu mnemonics: one underscore marks, doubled escapes.
fn plain_label(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '_' {
            result.push(ch);
        } else if chars.peek() == Some(&'_') {
            chars.next();
            result.push('_');
        }
    }
    result
}
fn measured_width(label: &str, window: &Window, cx: &App) -> f32 {
    size_for_label(Label::new(label).size_hint(window, cx), Theme::current(cx))
        .width
        .ceil() as f32
}
fn control(
    (id, label, full_width): (String, String, Option<f32>),
    stamp: Stamp,
    op: Option<Operation>,
    dispatch: Dispatch,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let disabled = op.is_none();
    let button = controls::button_with_state(id.clone(), label, disabled, window, cx);
    let button = if let Some(width) = full_width {
        button.w(px(width))
    } else {
        button
    };
    let b = button
        .h(px(24.))
        .px(px(ITEM_PAD))
        .on_click(move |_, _, cx| {
            if let Some(operation) = &op {
                dispatch(
                    Intent {
                        stamp,
                        operation: operation.clone(),
                    },
                    cx,
                );
            }
        });
    div()
        .h_full()
        .flex()
        .items_center()
        .flex_none()
        .debug_selector(move || id.clone())
        .child(b)
        .into_any_element()
}
/// Stock semantic tokens (no custom desktop or global palette). Atomic
/// projection is hidden after lock/invalid observation, never guessed.
pub fn strip(p: &Projection, dispatch: Dispatch, window: &Window, cx: &App) -> Div {
    strip_inner(p, dispatch, None, window, cx)
}
/// New tray art binds the current configured visual frame; a stale/missing
/// binding deliberately shows no active tray label fallback.
pub fn strip_with_tray(
    p: &Projection,
    pin: super::tray_view::FramePin,
    visuals: &super::tray_view::TrayVisuals,
    dispatch: Dispatch,
    window: &mut Window,
    cx: &App,
) -> Div {
    let tray = visuals.controls(p, pin, dispatch.clone(), window, cx);
    strip_inner(p, dispatch, Some(tray), window, cx)
}
fn strip_inner(
    p: &Projection,
    dispatch: Dispatch,
    tray_controls: Option<Vec<AnyElement>>,
    window: &Window,
    cx: &App,
) -> Div {
    let mut left = div()
        .h_full()
        .min_w_0()
        .flex_1()
        .overflow_hidden()
        .flex()
        .items_center();
    let s = &p.observation;
    let natural = |label: &str| measured_width(label, window, cx);
    // Size only the two observed eliding trailing labels to measured
    // stock content plus rounding/border reserve, when the actual current
    // strip can also fit all its other controls. Narrow surfaces keep the
    // existing stock widths/elision and left overflow behavior.
    let tray_width = tray_controls.as_ref().map_or_else(
        || s.tray.iter().map(|row| natural(&row.name)).sum::<f32>(),
        |items| items.len() as f32 * super::tray_view::TRAY_WIDTH,
    );
    let left_width = if s.user_menu { natural("User") } else { 0. }
        + s.menu.as_ref().map_or(0., |menu| {
            Label::new(menu.title.as_str())
                .size_hint(window, cx)
                .width
                .ceil() as f32
                + 2. * ITEM_PAD
                + menu
                    .children(0)
                    .into_iter()
                    .filter(|row| !row.separator)
                    .map(|row| natural(&plain_label(&row.label)))
                    .sum::<f32>()
        });
    let right_width = tray_width
        + s.statuses
            .iter()
            .map(|row| natural(&row.label))
            .sum::<f32>()
        + if s.control_center {
            natural("Control Center") + 2.
        } else {
            0.
        }
        + s.clock.as_ref().map_or(0., |clock| natural(clock) + 2.);
    let fit_trailing = left_width + right_width <= f32::from(window.bounds().size.width);
    let render = |id: String, label: String, op: Option<Operation>| {
        let width = (fit_trailing
            && matches!(op, Some(Operation::ControlCenter | Operation::Calendar)))
        .then(|| natural(&label) + 2.);
        control(
            (id, label, width),
            p.stamp,
            op,
            dispatch.clone(),
            window,
            cx,
        )
    };
    if s.user_menu {
        left = left.child(render(
            "panel-user".into(),
            "User".into(),
            Some(Operation::UserMenu),
        ));
    }
    if let Some(menu) = &s.menu {
        left = left.child(
            div()
                .px(px(ITEM_PAD))
                .flex_none()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(menu.title.clone()),
        );
        for row in menu.children(0).into_iter().filter(|r| !r.separator) {
            let op = row.enabled.then_some(Operation::Menu {
                owner: menu.owner,
                revision: menu.revision,
                id: row.id,
                submenu: row.submenu,
            });
            left = left.child(render(
                format!("panel-menu-{}", row.id),
                plain_label(&row.label),
                op,
            ));
        }
    }
    let mut right = div().h_full().flex().items_center().flex_shrink_0();
    if let Some(controls) = tray_controls {
        right = right.children(controls);
    } else {
        for (n, tray) in s.tray.iter().enumerate() {
            right = right.child(render(
                format!("panel-tray-{n}"),
                tray.name.clone(),
                Some(Operation::Tray(tray.key)),
            ));
        }
    }
    for status in &s.statuses {
        right = right.child(render(
            format!("panel-status-{:?}", status.kind),
            status.label.clone(),
            Some(Operation::Status(status.kind)),
        ));
    }
    if s.control_center {
        right = right.child(render(
            "panel-control-center".into(),
            "Control Center".into(),
            Some(Operation::ControlCenter),
        ));
    }
    if let Some(clock) = &s.clock {
        right = right.child(render(
            "panel-clock".into(),
            clock.clone(),
            Some(Operation::Calendar),
        ));
    }
    strip_surface(cx).child(left).child(right)
}
/// Popup contents only; no parent coordinate guess or native popup create.
/// Host must bind actual parent/press, and retire exact incarnation on close.
pub fn menu_rows(
    menu: &Menu,
    root: i32,
    stamp: Stamp,
    dispatch: Dispatch,
    window: &Window,
    cx: &App,
) -> Div {
    let theme = Theme::current(cx);
    let mut column = div()
        .flex_col()
        .gap(px(2.))
        .p(px(8.))
        .bg(gpui::Rgba::from(theme.second_background))
        .rounded(px(theme.medium_radius as f32));
    for row in menu.children(root) {
        if row.separator {
            column = column.child(div().h(px(1.)).bg(gpui::Rgba::from(theme.disabled_text)));
            continue;
        }
        let op = row.enabled.then_some(Operation::Menu {
            owner: menu.owner,
            revision: menu.revision,
            id: row.id,
            submenu: row.submenu,
        });
        column = column.child(control(
            (
                format!("panel-popup-row-{}", row.id),
                plain_label(&row.label),
                None,
            ),
            stamp,
            op,
            dispatch.clone(),
            window,
            cx,
        ));
    }
    column
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn real_panel_top_layer_and_source_height() {
        let w = options(DisplayId::new(1));
        let WindowKind::LayerShell(layer) = w.kind else {
            panic!("ordinary window forbidden")
        };
        assert_eq!(layer.anchor, Anchor::TOP | Anchor::LEFT | Anchor::RIGHT);
        assert_eq!(layer.exclusive_zone, Some(px(32.)));
        assert_eq!(layer.keyboard_interactivity, KeyboardInteractivity::None);
        assert!(!w.focus);
        let WindowBounds::Windowed(bounds) = w.window_bounds.unwrap() else {
            panic!()
        };
        assert_eq!(bounds.size.width, px(0.));
        assert_eq!(bounds.size.height, px(32.));
    }
    #[test]
    fn mnemonic_rules() {
        assert_eq!(plain_label("_File & __Name"), "File & _Name");
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod passive_clock_tests {
    use super::*;
    use crate::panel::clock::ClockPreferences;
    use gpui::{Context, Render, TestAppContext};
    use jiff::civil::datetime;
    use lawn_toolkit::base::locale::Locale;

    struct PassiveFixture {
        clock: ClockPresentation,
    }
    impl Render for PassiveFixture {
        fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            passive_clock_strip(&self.clock, w, cx).unwrap_or_else(div)
        }
    }

    #[gpui::test]
    fn passive_clock_uses_the_shared_strip_and_retires(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let locale = Locale::new("en_US");
        let clock = ClockPresentation::new(
            ClockPreferences {
                twenty_four_hour: true,
                show_date: false,
                show_seconds: false,
            },
            datetime(2024, 2, 29, 12, 34, 0, 0),
            &locale,
        );
        let (host, visual) = cx.add_window_view(move |_, _| PassiveFixture { clock });
        visual.simulate_resize(size(px(640.), px(32.)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let strip = visual.debug_bounds("passive-panel-strip").unwrap();
        let clock = visual.debug_bounds("passive-panel-clock").unwrap();
        assert_eq!(strip.size, size(px(640.), px(HEIGHT as f32)));
        assert_eq!(clock.size.height, strip.size.height);
        assert_eq!(clock.right(), strip.right());
        assert!(clock.left() > strip.left() && clock.size.width > px(0.));
        assert!(visual.debug_bounds("panel-clock").is_none());

        visual.update(|_, cx| {
            host.update(cx, |fixture, cx| {
                assert!(fixture.clock.retire());
                cx.notify();
            })
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.debug_bounds("passive-panel-strip").is_none());
        assert!(visual.debug_bounds("passive-panel-clock").is_none());
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod native_tests {
    use super::*;
    use crate::panel::model::{MenuItem, Observation, PanelModel, Session, Status, StatusKind};
    use gpui::{Context, Modifiers, Render, TestAppContext};
    use std::cell::RefCell;
    struct Fixture {
        p: Projection,
        dispatch: Dispatch,
    }
    impl Render for Fixture {
        fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            strip(&self.p, self.dispatch.clone(), w, cx)
        }
    }
    #[gpui::test]
    fn panel_actual_strip_click_and_order(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let mut model = PanelModel::default();
        let session = Session {
            connection: 1,
            generation: 1,
        };
        assert!(model.begin(session));
        assert!(model.observe(
            session,
            1,
            Observation {
                menu: Some(Menu {
                    owner: 2,
                    revision: 7,
                    title: "Editor".into(),
                    complete: true,
                    rows: vec![MenuItem {
                        id: 1,
                        parent: 0,
                        position: 0,
                        label: "_File".into(),
                        visible: true,
                        enabled: true,
                        separator: false,
                        submenu: true
                    }]
                }),
                statuses: vec![Status {
                    kind: StatusKind::Battery,
                    label: "80%".into()
                }],
                tray: vec![],
                clock: Some("Thu 12:34".into()),
                control_center: true,
                user_menu: true,
            }
        ));
        let p = model.project().unwrap();
        let initial = p.clone();
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let sink = emitted.clone();
        let (_, visual) = cx.add_window_view(move |_, _| Fixture {
            p: initial,
            dispatch: Rc::new(move |i, _| sink.borrow_mut().push(i)),
        });
        visual.simulate_resize(size(px(1280.), px(32.)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let user = visual.debug_bounds("panel-user").unwrap();
        let menu = visual.debug_bounds("panel-menu-1").unwrap();
        let battery = visual.debug_bounds("panel-status-Battery").unwrap();
        let control = visual.debug_bounds("panel-control-center").unwrap();
        let clock = visual.debug_bounds("panel-clock").unwrap();
        let (need_control, need_clock) = visual.update(|w, cx| {
            let measured = |text| {
                lawn_toolkit::ui::button::size_for_label(
                    lawn_toolkit::ui::label::Label::new(text).size_hint(w, cx),
                    Theme::current(cx),
                )
                .width
                .ceil() as f32
                    + 2.
            };
            (measured("Control Center"), measured("Thu 12:34"))
        });
        assert!(
            f32::from(control.size.width) >= need_control
                && f32::from(clock.size.width) >= need_clock,
            "actual control {:?} clock {:?}, measured targets {need_control}/{need_clock}",
            control.size.width,
            clock.size.width
        );
        assert!(
            user.right() < menu.left()
                && menu.right() <= battery.left()
                && battery.right() <= control.left()
                && control.right() <= clock.left()
        );
        visual.simulate_resize(size(px(300.), px(32.)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let narrow_control = visual.debug_bounds("panel-control-center").unwrap();
        let narrow_clock = visual.debug_bounds("panel-clock").unwrap();
        assert!(
            f32::from(narrow_control.size.width) < need_control
                && f32::from(narrow_clock.size.width) < need_clock,
            "narrow strip must not force full trailing widths"
        );
        visual.simulate_resize(size(px(1280.), px(32.)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let clock = visual.debug_bounds("panel-clock").unwrap();
        visual.simulate_click(
            point(
                clock.left() + clock.size.width / 2.,
                clock.top() + clock.size.height / 2.,
            ),
            Modifiers::default(),
        );
        assert_eq!(
            emitted.borrow().as_slice(),
            &[Intent {
                stamp: p.stamp,
                operation: Operation::Calendar
            }]
        );
        assert!(model.current_proposal(&emitted.borrow()[0]));
        assert!(model.withdraw(session));
        assert!(!model.current_proposal(&emitted.borrow()[0]));
    }
}

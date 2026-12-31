// SPDX-License-Identifier: GPL-3.0-only
//! Source MenuBar strip composition using the one shared Toolkit App. The
//! panel owns no private bus, Wayland connection or separate popup renderer.
use super::model::{HEIGHT, Intent, Menu, Operation, Projection, Stamp};
use gpui::{
    AnyElement, App, Bounds, DisplayId, Div, InteractiveElement, IntoElement, ParentElement,
    Styled, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div,
    layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions},
    point, px, size,
};
use lawn_toolkit::ui::{controls, theme::Theme};
use std::rc::Rc;
pub type Dispatch = Rc<dyn Fn(Intent, &mut App)>;
const ITEM_PAD: f32 = 12.;
/// True LayerShell, opposing left/right anchors with requested width zero
/// delegate output width to compositor. No simulated global position.
pub fn options(display: DisplayId) -> WindowOptions {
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
        display_id: Some(display),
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
fn control(
    id: String,
    label: String,
    stamp: Stamp,
    op: Option<Operation>,
    dispatch: Dispatch,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let disabled = op.is_none();
    let b = controls::button_with_state(id.clone(), label, disabled, window, cx)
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
    let theme = Theme::current(cx);
    let mut left = div()
        .h_full()
        .min_w_0()
        .flex_1()
        .overflow_hidden()
        .flex()
        .items_center();
    let s = &p.observation;
    let render = |id: String, label: String, op| {
        control(id, label, p.stamp, op, dispatch.clone(), window, cx)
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
    div()
        .w_full()
        .h(px(HEIGHT as f32))
        .overflow_hidden()
        .flex()
        .items_center()
        .text_color(gpui::Rgba::from(theme.text))
        .bg(gpui::Rgba::from(theme.second_background))
        .child(left)
        .child(right)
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
            format!("panel-popup-row-{}", row.id),
            plain_label(&row.label),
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
                clock: Some("12:30".into()),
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
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let user = visual.debug_bounds("panel-user").unwrap();
        let menu = visual.debug_bounds("panel-menu-1").unwrap();
        let battery = visual.debug_bounds("panel-status-Battery").unwrap();
        let control = visual.debug_bounds("panel-control-center").unwrap();
        let clock = visual.debug_bounds("panel-clock").unwrap();
        assert!(
            user.right() < menu.left()
                && menu.right() <= battery.left()
                && battery.right() <= control.left()
                && control.right() <= clock.left()
        );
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

// SPDX-License-Identifier: GPL-3.0-only
//! One App-owned Toolkit view; no process/window creation, registration or
//! actual task dispatch. Source strip order: Apps, pinned, running, minimized,
//! Trash. The native host must gate input on genuine configure/presentation.
use super::{
    model::{Intent, Operation, Projection},
    presentation::{Direction, DockMetrics, DockOptions, Visibility, fixed_reservation},
};
use crate::application_icons::{self, DisplayIcons, IconRef};
use gpui::{
    App, Bounds, DisplayId, Div, InteractiveElement, ParentElement, Styled, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div,
    layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions},
    point, px, size,
};
use lawn_toolkit::ui::{controls, theme::Theme};
use std::rc::Rc;

pub type Dispatch = Rc<dyn Fn(Intent, &mut App)>;

/// Real LayerShell options, not a native receipt. Dynamic hide remains a
/// compositor policy: do not reserve hidden space or watch global pointers.
pub fn options(
    display: DisplayId,
    settings: DockOptions,
    width: u32,
    height: u32,
    metrics: DockMetrics,
) -> Option<WindowOptions> {
    options_on(Some(display), settings, width, height, metrics)
}

pub(crate) fn options_on(
    display: Option<DisplayId>,
    settings: DockOptions,
    width: u32,
    height: u32,
    metrics: DockMetrics,
) -> Option<WindowOptions> {
    layer_options(display, settings, width, height, metrics, false)
}

/// Source native_dock::{requested, anchor}: restore the standalone strip's
/// full-along layout on its exact compositor-selected work area, with the
/// original opposite anchors. The host still owns actual typed native role
/// preparation and empty input; this is just window geometry.
pub(crate) fn passive_options(
    settings: DockOptions,
    width: u32,
    height: u32,
    metrics: DockMetrics,
) -> Option<WindowOptions> {
    layer_options(None, settings, width, height, metrics, true)
}

fn layer_options(
    display: Option<DisplayId>,
    settings: DockOptions,
    width: u32,
    height: u32,
    metrics: DockMetrics,
    passive: bool,
) -> Option<WindowOptions> {
    let shape_valid = if passive {
        if settings.direction == Direction::Bottom {
            width == 0 && height > 0
        } else {
            width > 0 && height == 0
        }
    } else {
        width > 0 && height > 0
    };
    if !shape_valid
        || width > 32_768
        || height > 32_768
        || !(1..=128).contains(&metrics.icon_size)
        || metrics != DockMetrics::for_icon_size(metrics.icon_size)
        || !(0..=128).contains(&settings.edge_margins)
    {
        return None;
    }
    let anchor = match settings.direction {
        Direction::Left => Anchor::LEFT,
        Direction::Right => Anchor::RIGHT,
        Direction::Bottom => Anchor::BOTTOM,
    };
    let anchor = if passive {
        anchor
            | if settings.direction == Direction::Bottom {
                Anchor::LEFT | Anchor::RIGHT
            } else {
                Anchor::TOP | Anchor::BOTTOM
            }
    } else {
        anchor
    };
    let reserve = if !passive && settings.visibility == Visibility::AlwaysShow {
        fixed_reservation(settings, metrics)
    } else {
        0
    };
    let mut options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.), px(0.)),
            size: size(px(width as f32), px(height as f32)),
        })),
        kind: WindowKind::LayerShell(LayerShellOptions {
            namespace: "lawn-shell-dock".into(),
            layer: Layer::Top,
            anchor,
            exclusive_zone: Some(px(reserve as f32)),
            exclusive_edge: None,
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
    };
    if passive {
        // The standalone source requests native animation cadence for its
        // non-focusable layer, while keeping GPUI low-power/thermal policy.
        options.inactive_frame_interval = None;
    }
    Some(options)
}
pub(crate) fn strip_chrome(horizontal: bool, metrics: DockMetrics, cx: &App) -> Div {
    let theme = Theme::current(cx);
    let root = div()
        .flex()
        .items_center()
        .gap(px(metrics.icon_gap as f32))
        .p(px(metrics.length_padding as f32))
        .bg(gpui::Rgba::from(theme.second_background))
        .rounded(px(theme.medium_radius as f32));
    if horizontal {
        root.flex_row()
    } else {
        root.flex_col()
    }
}

/// Bounded resting layout using source metrics and transparent root; stock
/// semantic palette and actual Toolkit button semantics. Unknown catalog
/// artwork uses embedded stock glyphs; no filesystem/path fallback.
pub fn strip(
    projection: &Projection,
    settings: DockOptions,
    bound: u32,
    dispatch: Dispatch,
    window: &mut Window,
    cx: &App,
) -> Option<Div> {
    strip_with_icons(projection, settings, bound, dispatch, None, window, cx)
}
pub fn strip_with_icons(
    projection: &Projection,
    settings: DockOptions,
    bound: u32,
    dispatch: Dispatch,
    icons: Option<&DisplayIcons>,
    window: &mut Window,
    cx: &App,
) -> Option<Div> {
    if !(1..=128).contains(&settings.icon_size)
        || !(0..=128).contains(&settings.edge_margins)
        || !(1..=32768).contains(&bound)
    {
        return None;
    }
    let count = projection
        .rows
        .len()
        .checked_add(projection.minimized.len())?
        .checked_add(2)?;
    let separators = if projection.rows.iter().any(|r| !r.pinned) {
        2
    } else {
        1
    };
    let m = DockMetrics::fit(
        settings.icon_size,
        Some(bound as i32),
        i32::try_from(count).ok()?,
        separators,
        settings.edge_gap(),
    );
    if m.length(count as i32)
        .checked_add(separators * m.section_extent())?
        > bound as i32
    {
        return None;
    }
    let theme = Theme::current(cx);
    let horizontal = settings.direction == Direction::Bottom;
    let icon_size = px(m.icon_size as f32);
    let mut root = strip_chrome(horizontal, m, cx);
    let mut control = |id: String,
                       label: String,
                       op: Option<Operation>,
                       running: bool,
                       art: Option<(&str, Option<&IconRef>)>| {
        let emit = dispatch.clone();
        let stamp = projection.stamp;
        let omitted = op.is_none();
        let key = id.clone();
        let indicator_key = format!("{key}-indicator");
        let control = if let Some((fallback, icon)) = art {
            controls::Button::new(id)
                .disabled(omitted)
                .flex()
                .items_center()
                .justify_center()
                .child(application_icons::element(
                    icon,
                    projection.catalogue_revision,
                    m.icon_size as u32,
                    fallback,
                    window,
                    cx,
                ))
        } else {
            controls::button_with_state(id, label.clone(), omitted, window, cx)
        };
        let control = control
            .w(icon_size)
            .h(icon_size)
            .px(px(0.))
            .overflow_hidden()
            .accessibility_label(label)
            .on_click(move |_, _, cx| {
                if let Some(op) = &op {
                    emit(
                        Intent {
                            stamp,
                            operation: op.clone(),
                        },
                        cx,
                    );
                }
            });
        let el = div()
            .flex()
            .items_center()
            .gap(px(m.dot_gap as f32))
            .debug_selector(move || key.clone());
        let dot = div()
            .size(px(m.dot_size as f32))
            .rounded_full()
            .debug_selector(move || indicator_key.clone())
            .bg(if running {
                gpui::Rgba::from(theme.text)
            } else {
                gpui::rgba(0)
            });
        match settings.direction {
            Direction::Bottom => el.flex_col().child(control).child(dot),
            Direction::Left => el.flex_row().child(dot).child(control),
            Direction::Right => el.flex_row().child(control).child(dot),
        }
    };
    root = root.child(control(
        "dock-apps".into(),
        "Apps".into(),
        Some(Operation::ToggleLauncher),
        false,
        Some(("grid", None)),
    ));
    let divider = || {
        let el = div().bg(gpui::Rgba::from(theme.disabled_text)).flex_none();
        if horizontal {
            el.w(px(1.)).h(icon_size)
        } else {
            el.h(px(1.)).w(icon_size)
        }
    };
    let mut separated = false;
    for (index, row) in projection.rows.iter().enumerate() {
        if !row.pinned && !separated {
            root = root.child(divider());
            separated = true;
        }
        root = root.child(control(
            format!("dock-app-{index}"),
            row.label.clone(),
            projection.row_operation(&row.id),
            !row.windows.is_empty(),
            Some((
                "info",
                icons
                    .filter(|_| row.installed)
                    .and_then(|icons| icons.dock(projection.catalogue_revision, &row.id)),
            )),
        ));
    }
    root = root.child(divider());
    for (index, task) in projection.minimized.iter().enumerate() {
        root = root.child(control(
            format!("dock-min-{index}"),
            if !task.title.is_empty() {
                task.title.clone()
            } else if !task.app.is_empty() {
                task.app.clone()
            } else {
                "Window".into()
            },
            projection.minimized_operation(task.id),
            false,
            Some((
                "window-restore",
                icons.and_then(|icons| icons.dock(projection.catalogue_revision, &task.app)),
            )),
        ));
    }
    Some(root.child(control(
        "dock-trash".into(),
        "Trash".into(),
        Some(Operation::OpenTrash),
        false,
        None,
    )))
}
#[cfg(test)]
mod tests {

    #[test]
    fn source_stretched_passive_role_preserves_actual_empty_input_and_zone_shape() {
        for direction in [Direction::Bottom, Direction::Left, Direction::Right] {
            let settings = DockOptions {
                direction,
                ..Default::default()
            };
            let (width, height) = if direction == Direction::Bottom {
                (0, 128)
            } else {
                (128, 0)
            };
            let options = passive_options(settings, width, height, DockMetrics::default()).unwrap();
            let WindowKind::LayerShell(layer) = options.kind else {
                panic!("not LayerShell")
            };
            let anchor = match direction {
                Direction::Bottom => Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
                Direction::Left => Anchor::LEFT | Anchor::TOP | Anchor::BOTTOM,
                Direction::Right => Anchor::RIGHT | Anchor::TOP | Anchor::BOTTOM,
            };
            assert_eq!(layer.anchor, anchor);
            assert_eq!(layer.exclusive_zone, Some(px(0.)));
            assert!(layer.exclusive_edge.is_none());
            assert_eq!(layer.keyboard_interactivity, KeyboardInteractivity::None);
            assert!(options.display_id.is_none() && !options.focus);
            assert_eq!(options.inactive_frame_interval, None);
            assert!(passive_options(settings, 128, 128, DockMetrics::default()).is_none());
        }
    }

    use super::*;
    #[test]
    fn layer_role_reservation_is_resting_only() {
        for (direction, anchor) in [
            (Direction::Bottom, Anchor::BOTTOM),
            (Direction::Left, Anchor::LEFT),
            (Direction::Right, Anchor::RIGHT),
        ] {
            for visibility in [
                Visibility::AlwaysShow,
                Visibility::AlwaysHide,
                Visibility::IntellHide,
            ] {
                let settings = DockOptions {
                    direction,
                    visibility,
                    ..Default::default()
                };
                let window = options(
                    DisplayId::new(1),
                    settings,
                    600,
                    100,
                    DockMetrics::default(),
                )
                .unwrap();
                assert!(!window.focus && window.titlebar.is_none());
                let WindowKind::LayerShell(layer) = window.kind else {
                    panic!("not LayerShell");
                };
                assert_eq!(layer.anchor, anchor);
                assert_eq!(layer.keyboard_interactivity, KeyboardInteractivity::None);
                assert_eq!(
                    layer.exclusive_zone,
                    Some(px(if visibility == Visibility::AlwaysShow {
                        fixed_reservation(settings, DockMetrics::default()) as f32
                    } else {
                        0.
                    }))
                );
            }
        }
    }
}
#[cfg(all(test, feature = "ui-tests"))]
mod native_tests {
    use super::*;
    use crate::dock::model::{Application, DockModel, Scope, Task, TaskId};
    use gpui::{Context, IntoElement, Modifiers, Render, TestAppContext};
    use std::cell::RefCell;
    struct Fixture {
        projection: Projection,
        dispatch: Dispatch,
    }
    impl Render for Fixture {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            strip(
                &self.projection,
                DockOptions::default(),
                800,
                self.dispatch.clone(),
                window,
                cx,
            )
            .unwrap()
        }
    }
    #[gpui::test]
    fn actual_strip_current_click_and_order(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let mut model = DockModel::default();
        let scope = Scope {
            connection: 1,
            session: 1,
            epoch: 1,
        };
        assert!(model.begin(scope));
        assert!(model.catalogue(
            scope,
            1,
            vec![Application {
                id: "mail.desktop".into(),
                name: "Mail".into()
            }],
            vec!["mail.desktop".into()]
        ));
        let id = TaskId { scope, binding: 7 };
        assert!(model.observe(
            scope,
            1,
            vec![Task {
                id,
                app: "mail.desktop".into(),
                title: "Mail".into(),
                active: true,
                minimized: false,
                hidden: false,
                other_workspace: false,
                closeable: true
            }]
        ));
        let projection = model.project().unwrap();
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let sink = emitted.clone();
        let initial = projection.clone();
        let (_, visual) = cx.add_window_view(move |_, _| Fixture {
            projection: initial,
            dispatch: Rc::new(move |i, _| sink.borrow_mut().push(i)),
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let apps = visual.debug_bounds("dock-apps").unwrap();
        let mail = visual.debug_bounds("dock-app-0").unwrap();
        let trash = visual.debug_bounds("dock-trash").unwrap();
        assert!(apps.right() < mail.left() && mail.right() < trash.left());
        visual.simulate_click(
            point(mail.left() + mail.size.width / 2., mail.top() + px(20.)),
            Modifiers::default(),
        );
        assert_eq!(
            emitted.borrow().as_slice(),
            &[Intent {
                stamp: projection.stamp,
                operation: Operation::Minimize(id)
            }]
        );
        assert!(model.current_proposal(&emitted.borrow()[0]));
        assert!(model.withdraw(scope));
        assert!(!model.current_proposal(&emitted.borrow()[0]));
    }
    #[gpui::test]
    fn actual_running_indicator_is_on_screen_edge_for_every_direction(cx: &mut TestAppContext) {
        struct DirectionalFixture {
            projection: Projection,
            direction: Direction,
            dispatch: Dispatch,
        }
        impl Render for DirectionalFixture {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                strip(
                    &self.projection,
                    DockOptions {
                        direction: self.direction,
                        ..Default::default()
                    },
                    800,
                    self.dispatch.clone(),
                    window,
                    cx,
                )
                .unwrap()
            }
        }
        cx.update(lawn_toolkit::ui::init);
        let scope = Scope {
            connection: 1,
            session: 1,
            epoch: 1,
        };
        let mut model = DockModel::default();
        assert!(model.begin(scope));
        assert!(model.catalogue(
            scope,
            1,
            vec![Application {
                id: "mail.desktop".into(),
                name: "Mail".into(),
            }],
            vec!["mail.desktop".into()]
        ));
        let id = TaskId { scope, binding: 7 };
        assert!(model.observe(
            scope,
            1,
            vec![Task {
                id,
                app: "mail.desktop".into(),
                title: "Mail".into(),
                active: true,
                minimized: false,
                hidden: false,
                other_workspace: false,
                closeable: true,
            }]
        ));
        let projection = model.project().unwrap();
        for direction in [Direction::Left, Direction::Right, Direction::Bottom] {
            let emitted = Rc::new(RefCell::new(Vec::new()));
            let sink = emitted.clone();
            let initial = projection.clone();
            let (_, visual) = cx.add_window_view(move |_, _| DirectionalFixture {
                projection: initial,
                direction,
                dispatch: Rc::new(move |intent, _| sink.borrow_mut().push(intent)),
            });
            visual.simulate_accessibility_activation();
            visual.update(|w, cx| w.draw(cx).clear(cx));
            let row = visual.debug_bounds("dock-app-0").unwrap();
            let dot = visual.debug_bounds("dock-app-0-indicator").unwrap();
            let half_icon = px(DockMetrics::default().icon_size as f32 / 2.);
            let click = match direction {
                Direction::Left => {
                    assert_eq!(dot.left(), row.left());
                    point(row.right() - half_icon, row.top() + row.size.height / 2.)
                }
                Direction::Right => {
                    assert_eq!(dot.right(), row.right());
                    point(row.left() + half_icon, row.top() + row.size.height / 2.)
                }
                Direction::Bottom => {
                    assert_eq!(dot.bottom(), row.bottom());
                    point(row.left() + row.size.width / 2., row.top() + half_icon)
                }
            };
            // The inert indicator is not an extra hit target; the existing
            // icon still emits exactly one unchanged, current local intent.
            visual.simulate_click(
                point(
                    dot.left() + dot.size.width / 2.,
                    dot.top() + dot.size.height / 2.,
                ),
                Modifiers::default(),
            );
            assert!(emitted.borrow().is_empty());
            visual.simulate_click(click, Modifiers::default());
            assert_eq!(
                emitted.borrow().as_slice(),
                &[Intent {
                    stamp: projection.stamp,
                    operation: Operation::Minimize(id),
                }]
            );
            assert!(model.current_proposal(&emitted.borrow()[0]));
        }
    }
    struct IconFixture {
        projection: Projection,
        dispatch: Dispatch,
        icons: DisplayIcons,
    }
    impl Render for IconFixture {
        fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            strip_with_icons(
                &self.projection,
                DockOptions::default(),
                800,
                self.dispatch.clone(),
                Some(&self.icons),
                w,
                cx,
            )
            .unwrap()
        }
    }
    #[gpui::test]
    fn exact_catalog_icon_projection_keeps_same_dock_click_without_host_lookup(
        cx: &mut TestAppContext,
    ) {
        use crate::{
            application_catalog::{Catalog, Record, Stamp},
            launcher::{launch::EntryKind, model::App as InstalledApp},
        };
        cx.update(lawn_toolkit::ui::init);
        let mut catalog = Catalog::default();
        assert!(catalog.begin(1));
        assert!(catalog.replace(
            Stamp {
                owner: 1,
                revision: 1
            },
            vec![Record {
                app: InstalledApp {
                    id: "source".into(),
                    name: "Fixture".into(),
                    icon: "fixture-theme-icon".into(),
                    ..Default::default()
                },
                kind: EntryKind::Desktop,
                launcher_visible: true,
                dock_id: Some("explicit.desktop".into()),
                notification: None
            }]
        ));
        let mut model = DockModel::default();
        let scope = Scope {
            connection: 1,
            session: 1,
            epoch: 1,
        };
        assert!(model.begin(scope));
        assert!(model.observe(scope, 1, vec![]));
        assert!(catalog.apply_dock(&mut model, scope, vec!["explicit.desktop".into()]));
        let projection = model.project().unwrap();
        let icons = catalog.current().unwrap().display_icons();
        assert!(
            icons
                .dock(projection.catalogue_revision, "explicit.desktop")
                .is_some()
        );
        assert!(
            icons
                .dock(projection.catalogue_revision + 1, "explicit.desktop")
                .is_none()
        );
        let stamp = projection.stamp;
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let capture = emitted.clone();
        let (_, visual) = cx.add_window_view(move |_, _| IconFixture {
            projection,
            icons,
            dispatch: Rc::new(move |intent, _| capture.borrow_mut().push(intent)),
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let tile = visual.debug_bounds("dock-app-0").unwrap();
        // No shared lookup admission is installed in this fixture. Actual
        // stock embedded fallback still has exactly the same typed click.
        visual.simulate_click(
            point(
                tile.left() + tile.size.width / 2.,
                tile.top() + tile.size.height / 2.,
            ),
            Modifiers::default(),
        );
        assert_eq!(
            &*emitted.borrow(),
            &[Intent {
                stamp,
                operation: Operation::Launch("explicit.desktop".into())
            }]
        );
    }
    #[gpui::test]
    fn actual_pending_unavailable_and_filtered_task_rows_never_emit_launch(
        cx: &mut TestAppContext,
    ) {
        use crate::dock::model::RosterStatus;
        cx.update(lawn_toolkit::ui::init);
        let mut model = DockModel::default();
        let scope = Scope {
            connection: 1,
            session: 1,
            epoch: 1,
        };
        assert!(model.begin(scope));
        assert!(model.catalogue(
            scope,
            1,
            vec![Application {
                id: "mail.desktop".into(),
                name: "Mail".into()
            }],
            vec!["mail.desktop".into()]
        ));
        model.separate_minimized(true);
        let mail = Task {
            id: TaskId { scope, binding: 7 },
            app: "mail.desktop".into(),
            title: "Mail".into(),
            active: false,
            minimized: true,
            hidden: false,
            other_workspace: false,
            closeable: true,
        };
        let other = Task {
            id: TaskId { scope, binding: 8 },
            app: "other.desktop".into(),
            title: "Other".into(),
            active: false,
            minimized: false,
            hidden: false,
            other_workspace: false,
            closeable: true,
        };
        let first = model.refresh(scope).unwrap();
        assert!(model.complete_refresh(first, 1, vec![mail.clone(), other]));
        let initial = model.project().unwrap();
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let sink = emitted.clone();
        let (view, visual) = cx.add_window_view(move |_, _| Fixture {
            projection: initial,
            dispatch: Rc::new(move |i, _| sink.borrow_mut().push(i)),
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.debug_bounds("dock-app-1").is_some());
        assert!(visual.debug_bounds("dock-min-0").is_some());
        let tile = visual.debug_bounds("dock-app-0").unwrap();
        visual.simulate_click(
            point(tile.left() + tile.size.width / 2., tile.top() + px(20.)),
            Modifiers::default(),
        );
        let live_intent = emitted.borrow()[0].clone();
        assert_eq!(live_intent.operation, Operation::Restore(mail.id));
        assert!(model.current_proposal(&live_intent));
        let refresh = model.refresh(scope).unwrap();
        let pending = model.project().unwrap();
        assert_eq!(pending.roster, RosterStatus::Pending);
        visual.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.projection = pending;
                cx.notify();
            })
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.debug_bounds("dock-app-1").is_none());
        assert!(visual.debug_bounds("dock-min-0").is_none());
        let tile = visual.debug_bounds("dock-app-0").unwrap();
        visual.simulate_click(
            point(tile.left() + tile.size.width / 2., tile.top() + px(20.)),
            Modifiers::default(),
        );
        assert_eq!(
            emitted.borrow().as_slice(),
            std::slice::from_ref(&live_intent)
        );
        assert!(!model.current_proposal(&live_intent));
        assert!(model.fail_refresh(refresh));
        let unavailable = model.project().unwrap();
        assert_eq!(unavailable.roster, RosterStatus::Unavailable);
        visual.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.projection = unavailable;
                cx.notify();
            })
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let tile = visual.debug_bounds("dock-app-0").unwrap();
        visual.simulate_click(
            point(tile.left() + tile.size.width / 2., tile.top() + px(20.)),
            Modifiers::default(),
        );
        assert_eq!(emitted.borrow().len(), 1);
        let filter = model.refresh(scope).unwrap();
        let mut hidden = mail;
        hidden.hidden = true;
        assert!(model.complete_refresh(filter, 2, vec![hidden]));
        let filtered = model.project().unwrap();
        assert_eq!(filtered.roster, RosterStatus::Confirmed);
        assert!(filtered.rows[0].windows.is_empty());
        visual.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.projection = filtered;
                cx.notify();
            })
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let tile = visual.debug_bounds("dock-app-0").unwrap();
        visual.simulate_click(
            point(tile.left() + tile.size.width / 2., tile.top() + px(20.)),
            Modifiers::default(),
        );
        assert_eq!(emitted.borrow().len(), 1);
        let latest = model.refresh(scope).unwrap();
        assert!(model.complete_refresh(latest, 3, vec![]));
        let empty = model.project().unwrap();
        let stamp = empty.stamp;
        visual.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.projection = empty;
                cx.notify();
            })
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let tile = visual.debug_bounds("dock-app-0").unwrap();
        visual.simulate_click(
            point(tile.left() + tile.size.width / 2., tile.top() + px(20.)),
            Modifiers::default(),
        );
        assert_eq!(
            emitted.borrow().as_slice(),
            &[
                live_intent,
                Intent {
                    stamp,
                    operation: Operation::Launch("mail.desktop".into())
                }
            ]
        );
        assert!(model.current_proposal(&emitted.borrow()[1]));
    }
}

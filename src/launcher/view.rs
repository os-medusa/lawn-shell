// SPDX-License-Identifier: GPL-3.0-only
//! Shared Toolkit launcher view. Source composition: lawn-launcher
//! 543924e46a8a50b5faa59fe6758534d07fefe81b, ui.rs render/category_button/tile,
//! metrics.rs. This view only emits local, frame-pinned intents. It neither
//! opens a window nor claims native admission, and does not launch anything.
//! Current verified icon references share Toolkit theme lookup; unknown entries
//! use stock embedded glyphs. Native drag/menu/activation remain later bindings.
use super::{
    folder::{self, BoxF, FolderGeometry},
    indicator::IndicatorGeometry,
    launch::ViewPin,
    metrics::{Margins, Metrics, Rect, pages_for},
    model::{Model, Row},
};
use crate::application_icons::{self, DisplayIcons};
use gpui::{
    App, AppContext, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use lawn_toolkit::ui::{
    controls,
    icon::Icon,
    input::{FieldFrame, InputEvent, InputMode, InputState},
    label::Label,
    theme::Theme,
};
use std::{rc::Rc, sync::Arc};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Style {
    Classic,
    Fullscreen(Margins),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Op {
    Search(String),
    Category(String),
    OpenFolder(String),
    CloseFolder(String),
    FolderPage { folder: String, page: usize },
    FolderLaunch { folder: String, app: String },
    Launch(String),
    Page(usize),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Intent {
    pub pin: ViewPin,
    pub operation: Op,
}
pub type Dispatch = Rc<dyn Fn(Intent, &mut App)>;

/// One model snapshot. The owning host projects rows from the current trusted
/// catalog; frame receipt and input admission stay independent of rendering.
#[derive(Clone)]
pub struct FolderSnapshot {
    id: String,
    page: usize,
    selected: Option<String>,
}

#[derive(Clone)]
pub struct Snapshot {
    pub pin: ViewPin,
    pub style: Style,
    pub rows: Vec<Row>,
    pub categories: Vec<String>,
    pub category: String,
    pub query: String,
    pub page: usize,
    pub selected: Option<String>,
    pub catalog_ready: bool,
    folder: Option<FolderSnapshot>,
    icons: Option<Arc<DisplayIcons>>,
}
impl Snapshot {
    pub fn from_model(
        pin: ViewPin,
        style: Style,
        model: &Model,
        page: usize,
        selected: Option<String>,
        catalog_ready: bool,
    ) -> Self {
        Self {
            pin,
            style,
            rows: if catalog_ready {
                model.visible_rows()
            } else {
                vec![]
            },
            categories: model.categories(),
            category: model.category().into(),
            query: model.query().into(),
            page,
            selected,
            catalog_ready,
            folder: None,
            icons: None,
        }
    }
    /// Host supplies the shared current verified catalog icon snapshot.
    /// A mismatched catalog or unavailable projection gets stock glyphs.
    pub fn with_display_icons(mut self, icons: Arc<DisplayIcons>) -> Self {
        self.icons =
            (self.catalog_ready && icons.generation() == self.pin.catalog).then_some(icons);
        self
    }
    /// The host supplies the exact open folder and selection in its current
    /// projection. An unknown or disappeared folder stays modal but inert until
    /// a fresh host snapshot closes it. Never silently grant root actions.
    pub fn with_folder(mut self, id: String, page: usize, selected: Option<String>) -> Self {
        self.folder = Some(FolderSnapshot { id, page, selected });
        self
    }
    fn folder_projection(&self) -> Option<(&FolderSnapshot, &Row)> {
        let f = self.folder.as_ref()?;
        if !self.catalog_ready {
            return None;
        }
        let row = self.rows.iter().find(|r| r.id == f.id && r.is_folder())?;
        if row.children.is_empty() || row.children.iter().any(|r| r.is_folder()) {
            return None;
        }
        Some((f, row))
    }
    fn page_rows(&self, m: &Metrics) -> &[Row] {
        let cap = m.page_count.max(1) as usize;
        let page = self
            .page
            .min(pages_for(self.rows.len(), cap).saturating_sub(1));
        let start = page.saturating_mul(cap).min(self.rows.len());
        &self.rows[start..start.saturating_add(cap).min(self.rows.len())]
    }
}
fn place(el: Div, rect: Rect) -> Div {
    el.absolute()
        .left(px(rect.x as f32))
        .top(px(rect.y as f32))
        .w(px(rect.w.max(0) as f32))
        .h(px(rect.h.max(0) as f32))
}
fn clip(text: &str, cap: usize) -> &str {
    &text[..text.floor_char_boundary(text.len().min(cap))]
}
fn label(text: &str, window: &Window, cx: &App) -> impl IntoElement {
    Label::new(clip(text, 512)).element(window, cx)
}
pub struct LauncherView {
    snapshot: Snapshot,
    search: Entity<InputState>,
    search_frame: Entity<FieldFrame<InputMode>>,
    dispatch: Dispatch,
    _search_subscription: Subscription,
}
impl LauncherView {
    pub fn new(
        snapshot: Snapshot,
        dispatch: Dispatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let prompt = "Search all applications";
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(prompt));
        let search_frame = cx.new(|cx| FieldFrame::search(&search, prompt, cx).font_size(px(13.)));
        search.update(cx, |f, cx| f.set_value(snapshot.query.as_str(), window, cx));
        let subscription = cx.subscribe_in(
            &search,
            window,
            |view, field, event: &InputEvent, window, cx| {
                if view.snapshot.folder.is_some() {
                    return;
                }
                let value = field.read(cx).value().to_string();
                match event {
                    InputEvent::Change if value != view.snapshot.query && value.len() <= 4096 => {
                        let intent = Intent {
                            pin: view.snapshot.pin,
                            operation: Op::Search(value),
                        };
                        (view.dispatch)(intent, cx);
                    }
                    InputEvent::PressEnter { .. }
                        if !field.read(cx).is_composing() && value == view.snapshot.query =>
                    {
                        let m = view.metrics(window);
                        let selected = view.snapshot.selected.as_ref().and_then(|id| {
                            view.snapshot.page_rows(&m).iter().find(|r| &r.id == id)
                        });
                        if let Some(row) = selected {
                            let op = if row.is_folder() {
                                Op::OpenFolder(row.id.clone())
                            } else {
                                Op::Launch(row.id.clone())
                            };
                            (view.dispatch)(
                                Intent {
                                    pin: view.snapshot.pin,
                                    operation: op,
                                },
                                cx,
                            );
                        }
                    }
                    _ => {}
                }
            },
        );
        Self {
            snapshot,
            search,
            search_frame,
            dispatch,
            _search_subscription: subscription,
        }
    }
    /// Host refreshes the exact model projection. No focus is claimed here;
    /// the native frame admission adapter must reject callbacks for pending
    /// or revoked frames, including search changes.
    pub fn replace_snapshot(
        &mut self,
        snapshot: Snapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.snapshot = snapshot;
        if self.search.read(cx).value() != self.snapshot.query {
            self.search.update(cx, |f, cx| {
                f.set_value(self.snapshot.query.as_str(), window, cx)
            });
        }
        cx.notify();
    }
    fn metrics(&self, window: &Window) -> Metrics {
        let b = window.bounds().size;
        let width = (f32::from(b.width) as i32).clamp(1, 32768);
        let height = (f32::from(b.height) as i32).clamp(1, 32768);
        match self.snapshot.style {
            Style::Classic => Metrics::classic(width, height),
            Style::Fullscreen(margins) => Metrics::fullscreen(width, height, margins),
        }
    }
}
fn leaf_icon(s: &Snapshot, row: &Row, size: i32, w: &mut Window, cx: &App) -> gpui::AnyElement {
    let icon = s
        .icons
        .as_ref()
        .and_then(|icons| icons.launcher(s.pin.catalog, &row.id, &row.icon));
    application_icons::element(icon, s.pin.catalog, size.max(1) as u32, "info", w, cx)
}
// Source cell_motion.rs preview_slot: a 3x3 grid with 12% padding,
// rounded 4% gap and floor child size. No image/identity lookup in geometry.
fn preview_slot(size: f64, index: usize) -> Option<BoxF> {
    if index >= 9 || !size.is_finite() || size <= 0. {
        return None;
    }
    let pad = super::indicator::round(size * 0.12);
    let gap = super::indicator::round(size * 0.04).max(1.);
    let icon = ((size - 2. * pad - 2. * gap) / 3.).floor();
    (icon > 0.).then(|| {
        BoxF::new(
            pad + (index % 3) as f64 * (icon + gap),
            pad + (index / 3) as f64 * (icon + gap),
            icon,
            icon,
        )
    })
}
fn row_icon(s: &Snapshot, row: &Row, size: i32, w: &mut Window, cx: &App) -> gpui::AnyElement {
    if !row.is_folder() {
        return leaf_icon(s, row, size, w, cx);
    }
    let size = f64::from(size.max(1));
    let theme = Theme::current(cx);
    let mut plate = div()
        .relative()
        .size(px(size as f32))
        .rounded(px((size * 0.22 + 0.5).floor() as f32))
        .bg(gpui::Rgba::from(theme.second_background));
    let mut count = 0;
    for (index, child) in row.children.iter().take(9).enumerate() {
        if child.is_folder() {
            continue;
        }
        if let Some(slot) = preview_slot(size, index) {
            count += 1;
            plate = plate.child(place(div(), box_rect(slot)).child(leaf_icon(
                s,
                child,
                slot.w as i32,
                w,
                cx,
            )));
        }
    }
    if count == 0 {
        Icon::new("folder", size).element(cx)
    } else {
        plate.into_any_element()
    }
}
fn box_rect(b: BoxF) -> Rect {
    Rect::new(
        b.x.round() as i32,
        b.y.round() as i32,
        b.w.round() as i32,
        b.h.round() as i32,
    )
}
fn folder_geometry(m: &Metrics, count: usize, w: &Window, cx: &App) -> FolderGeometry {
    let mut font = gpui::Font::default();
    let family = &Theme::current(cx).font_family;
    if !family.is_empty() {
        font.family = family.clone().into();
    }
    let text = w.text_system();
    let id = text.resolve_font(&font);
    let size = px(folder::name_font(m) as f32);
    let a = f64::from(f32::from(text.ascent(id, size)));
    let d = f64::from(f32::from(text.descent(id, size))).abs();
    FolderGeometry::new(m, count, (folder::name_height(m) - a - d) / 2. + a)
}
impl LauncherView {
    fn render_folder(&self, m: &Metrics, window: &mut Window, cx: &App) -> Div {
        let s = &self.snapshot;
        let theme = Theme::current(cx);
        let mut root = div()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(gpui::Rgba::from(theme.background));
        // Source keeps the root grid visible, but its input is not current.
        // This decorative copy has no controls, focus, click or drag handlers.
        for (index, row) in s.page_rows(m).iter().enumerate() {
            root = root.child(
                place(div(), m.cell_rect(index))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(m.cell_spacing.max(0) as f32))
                    .child(row_icon(s, row, m.icon_size, window, cx))
                    .child(label(&row.name, window, cx)),
            );
        }
        let Some(request) = s.folder.as_ref() else {
            return root;
        };
        let emit = self.dispatch.clone();
        let pin = s.pin;
        let folder_id = request.id.clone();
        let backdrop = div()
            .id("launcher-folder-dismiss")
            .absolute()
            .size_full()
            .bg(gpui::Rgba::from(theme.text.with_alpha(0.15)))
            .on_click(move |_, _, cx| {
                emit(
                    Intent {
                        pin,
                        operation: Op::CloseFolder(folder_id.clone()),
                    },
                    cx,
                )
            });
        let mut overlay = div().absolute().size_full().occlude().child(backdrop);
        let emit = self.dispatch.clone();
        let folder_id = request.id.clone();
        // A stock focused leaf button owns Enter; do not synthesize a second
        // launch in the bubbling folder key handler. Host-native navigation
        // still needs the current focused-frame/input receipt.
        overlay = overlay.on_key_down(move |event, _, cx| {
            if event.keystroke.key == "escape"
                && !event.keystroke.modifiers.modified()
                && !event.is_held
            {
                cx.stop_propagation();
                emit(
                    Intent {
                        pin,
                        operation: Op::CloseFolder(folder_id.clone()),
                    },
                    cx,
                );
            }
        });
        let Some((f, row)) = s.folder_projection() else {
            return root.child(
                overlay.child(
                    div()
                        .absolute()
                        .top(px(24.))
                        .w_full()
                        .flex()
                        .justify_center()
                        .child(label("Folder unavailable", window, cx)),
                ),
            );
        };
        let g = folder_geometry(m, row.children.len(), window, cx);
        let page = f.page.min(g.pages.saturating_sub(1));
        let start = page.saturating_mul(g.capacity);
        let end = start.saturating_add(g.capacity).min(row.children.len());
        let children = &row.children[start..end];
        let mut panel = place(div(), box_rect(g.panel))
            .id("launcher-folder-panel")
            .occlude()
            .overflow_hidden()
            .rounded(px((f64::from(m.icon_size) * 0.3).round() as f32))
            .bg(gpui::Rgba::from(theme.second_background))
            .debug_selector(|| "launcher-folder-panel".into());
        for (i, child) in children.iter().enumerate() {
            let slot = g.cell(m, i, 0.);
            if slot.right() <= 0.
                || slot.x >= f64::from(m.width)
                || slot.bottom() <= 0.
                || slot.y >= f64::from(m.height)
            {
                continue;
            }
            let rect = BoxF::new(slot.x - g.panel.x, slot.y - g.panel.y, slot.w, slot.h);
            let emit = self.dispatch.clone();
            let folder_id = f.id.clone();
            let app = child.id.clone();
            let id = app.clone();
            let tile = controls::Button::new(format!("launcher-folder-tile-{app}"))
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(m.cell_spacing.max(0) as f32))
                .accessibility_label(child.name.clone())
                .aria_selected(f.selected.as_ref() == Some(&app))
                .child(leaf_icon(s, child, m.icon_size, window, cx))
                .child(label(&child.name, window, cx))
                .on_click(move |_, _, cx| {
                    emit(
                        Intent {
                            pin,
                            operation: Op::FolderLaunch {
                                folder: folder_id.clone(),
                                app: app.clone(),
                            },
                        },
                        cx,
                    )
                });
            panel = panel.child(
                place(div(), box_rect(rect))
                    .debug_selector(move || format!("launcher-folder-leaf-{id}"))
                    .child(tile),
            );
        }
        overlay = overlay.child(panel).child(
            place(div(), box_rect(g.title))
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .child({
                    let mut title = Label::new(clip(&row.name, 512));
                    title.set_font_size(f64::from(folder::name_font(m)));
                    title.element(window, cx)
                }),
        );
        if g.pages > 1 {
            let indicator_geometry =
                IndicatorGeometry::at(g.indicator, f64::from(m.indicator_dot_size.max(1)), g.pages);
            for index in indicator_geometry.visible(0., f64::from(m.width)) {
                let bounds = indicator_geometry.dot_rect(index);
                if bounds.right() <= 0. || bounds.x >= f64::from(m.width) {
                    continue;
                }
                let emit = self.dispatch.clone();
                let folder_id = f.id.clone();
                let hit = BoxF::new(
                    bounds.x - indicator_geometry.spacing / 2.,
                    g.indicator.y,
                    indicator_geometry.dot + indicator_geometry.spacing,
                    g.indicator.h,
                );
                overlay = overlay.child(
                    place(div(), box_rect(hit)).child(
                        controls::Button::new(format!("launcher-folder-page-{index}"))
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .aria_selected(index == page)
                            .accessibility_label(format!("Folder page {}", index + 1))
                            .child(
                                div()
                                    .size(px(indicator_geometry.dot as f32))
                                    .rounded_full()
                                    .bg(gpui::Rgba::from(if index == page {
                                        theme.highlight
                                    } else {
                                        theme.disabled_text
                                    })),
                            )
                            .on_click(move |_, _, cx| {
                                emit(
                                    Intent {
                                        pin,
                                        operation: Op::FolderPage {
                                            folder: folder_id.clone(),
                                            page: index,
                                        },
                                    },
                                    cx,
                                )
                            }),
                    ),
                );
            }
        }
        root.child(overlay)
    }
}
impl Render for LauncherView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.metrics(window);
        if self.snapshot.folder.is_some() {
            return self.render_folder(&m, window, cx);
        }
        let s = &self.snapshot;
        let theme = Theme::current(cx);
        let mut root = div()
            .size_full()
            .relative()
            .bg(gpui::Rgba::from(theme.background));
        if matches!(s.style, Style::Classic) {
            let mut side = place(div(), m.sidebar)
                .flex()
                .flex_col()
                .gap(px(3.))
                .overflow_hidden();
            for category in s.categories.iter().take(16) {
                let key = category.clone();
                let emit = self.dispatch.clone();
                let pin = s.pin;
                let selected = s.category == *category && s.query.is_empty();
                let mut button = controls::button(
                    format!("launcher-category-{category}"),
                    category,
                    window,
                    cx,
                )
                .w_full()
                .accessibility_label(category.clone())
                .aria_selected(selected)
                .on_click(move |_, _, cx| {
                    emit(
                        Intent {
                            pin,
                            operation: Op::Category(key.clone()),
                        },
                        cx,
                    )
                });
                if selected {
                    button = button.bg(gpui::Rgba::from(theme.second_background));
                }
                side = side.child(button);
            }
            root = root.child(side);
        }
        root = root.child(
            place(div(), m.search_row)
                .debug_selector(|| "launcher-search-bounds".into())
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(m.search_field_width.max(1) as f32))
                        .max_w_full()
                        .child(self.search_frame.clone()),
                ),
        );
        if !s.catalog_ready || s.rows.is_empty() {
            root = root.child(
                place(div(), m.grid_area)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(label(
                        if s.catalog_ready {
                            "No applications"
                        } else {
                            "Application catalogue unavailable"
                        },
                        window,
                        cx,
                    )),
            );
        } else {
            for (idx, row) in s.page_rows(&m).iter().enumerate() {
                let emit = self.dispatch.clone();
                let pin = s.pin;
                let operation = if row.is_folder() {
                    Op::OpenFolder(row.id.clone())
                } else {
                    Op::Launch(row.id.clone())
                };
                let title = clip(&row.name, 512).to_string();
                let badge = row.new_installed;
                let mut tile = controls::Button::new(format!("launcher-tile-{}", row.id))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(m.cell_spacing.max(0) as f32))
                    .size_full()
                    .accessibility_label(title.clone())
                    .aria_selected(s.selected.as_ref() == Some(&row.id))
                    .child(row_icon(s, row, m.icon_size, window, cx))
                    .child(label(&title, window, cx))
                    .on_click(move |_, _, cx| {
                        emit(
                            Intent {
                                pin,
                                operation: operation.clone(),
                            },
                            cx,
                        )
                    });
                if badge {
                    tile = tile.child(label("New", window, cx));
                }
                let id = row.id.clone();
                root = root.child(
                    place(div(), m.cell_rect(idx))
                        .debug_selector(move || format!("launcher-tile-bounds-{id}"))
                        .child(tile),
                );
            }
        }
        let pages = pages_for(s.rows.len(), m.page_count.max(1) as usize);
        if pages > 1 && m.indicator_row.w > 0 && m.indicator_row.h > 0 {
            let page = s.page.min(pages - 1);
            let row = m.indicator_row;
            let dot = f64::from(m.indicator_dot_size.max(1));
            let g = IndicatorGeometry::centered(
                BoxF::new(0., 0., f64::from(row.w), f64::from(row.h)),
                dot,
                pages,
            );
            let mut indicator = place(div(), row).overflow_hidden();
            for index in g.visible(0., f64::from(row.w)) {
                let r = g.dot_rect(index);
                let emit = self.dispatch.clone();
                let pin = s.pin;
                let hit = (g.dot + g.spacing) as f32;
                let control = controls::Button::new(format!("launcher-page-{index}"))
                    .absolute()
                    .left(px((r.x - g.spacing / 2.) as f32))
                    .top(px(0.))
                    .w(px(hit))
                    .h(px(row.h as f32))
                    .flex()
                    .items_center()
                    .justify_center()
                    .accessibility_label(format!("Page {}", index + 1))
                    .aria_selected(index == page)
                    .child(
                        div()
                            .size(px(dot as f32))
                            .rounded_full()
                            .bg(gpui::Rgba::from(if index == page {
                                theme.highlight
                            } else {
                                theme.disabled_text
                            })),
                    )
                    .on_click(move |_, _, cx| {
                        emit(
                            Intent {
                                pin,
                                operation: Op::Page(index),
                            },
                            cx,
                        )
                    });
                indicator = indicator.child(control);
            }
            root = root.child(indicator);
        }
        root
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::*;
    use crate::launcher::{
        launch::ContextPin,
        model::{App as InstalledApp, Layout},
    };
    use gpui::{Modifiers, TestAppContext, point};
    use std::cell::RefCell;

    #[gpui::test]
    fn exact_visible_tile_and_unavailable_catalog(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let mut model = Model::new(Layout::default());
        model.reconcile(vec![InstalledApp {
            id: "fixture.desktop".into(),
            name: "Fixture app".into(),
            generic_name: String::new(),
            comment: String::new(),
            icon: String::new(),
            categories: vec!["Utility".into()],
        }]);
        let pin = ViewPin {
            context: ContextPin {
                authority: 1,
                session: 2,
                output: 3,
            },
            context_revision: 4,
            catalog: 5,
            frame: 6,
        };
        let snapshot = Snapshot::from_model(pin, Style::Classic, &model, 0, None, true);
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let capture = emitted.clone();
        let (host, visual) = cx.add_window_view(move |w, cx| {
            LauncherView::new(
                snapshot,
                Rc::new(move |event, _| capture.borrow_mut().push(event)),
                w,
                cx,
            )
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let tile = visual
            .debug_bounds("launcher-tile-bounds-fixture.desktop")
            .unwrap();
        let search = visual.debug_bounds("launcher-search-bounds").unwrap();
        assert!(tile.bottom() <= search.top());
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
                pin,
                operation: Op::Launch("fixture.desktop".into())
            }]
        );
        let next = ViewPin { frame: 7, ..pin };
        let snapshot = Snapshot::from_model(
            next,
            Style::Classic,
            &model,
            0,
            Some("fixture.desktop".into()),
            false,
        );
        visual.update(|w, cx| host.update(cx, |view, cx| view.replace_snapshot(snapshot, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(
            visual
                .debug_bounds("launcher-tile-bounds-fixture.desktop")
                .is_none()
        );
        assert_eq!(emitted.borrow().len(), 1);
    }
    #[gpui::test]
    fn folder_modal_uses_exact_parent_leaf_and_disappears_on_catalog_loss(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let app = |id: &str, name: &str| InstalledApp {
            id: id.into(),
            name: name.into(),
            generic_name: String::new(),
            comment: String::new(),
            icon: String::new(),
            categories: vec!["Utility".into()],
        };
        let mut model = Model::new(Layout::default());
        model.reconcile(vec![
            app("one.desktop", "One"),
            app("two.desktop", "Two"),
            app("outside.desktop", "Outside"),
        ]);
        let folder = model
            .create_folder("one.desktop", "Fixture folder")
            .unwrap();
        assert!(model.move_to_folder("two.desktop", &folder));
        let pin = ViewPin {
            context: ContextPin {
                authority: 1,
                session: 2,
                output: 3,
            },
            context_revision: 4,
            catalog: 5,
            frame: 10,
        };
        let snapshot = Snapshot::from_model(
            pin,
            Style::Fullscreen(Margins::default()),
            &model,
            0,
            None,
            true,
        )
        .with_folder(folder.clone(), 0, Some("two.desktop".into()));
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let capture = emitted.clone();
        let (host, visual) = cx.add_window_view(move |w, cx| {
            LauncherView::new(
                snapshot,
                Rc::new(move |event, _| capture.borrow_mut().push(event)),
                w,
                cx,
            )
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(
            visual
                .debug_bounds("launcher-tile-bounds-outside.desktop")
                .is_none()
        );
        let leaf = visual
            .debug_bounds("launcher-folder-leaf-two.desktop")
            .unwrap();
        let panel = visual.debug_bounds("launcher-folder-panel").unwrap();
        assert!(leaf.left() >= panel.left() && leaf.right() <= panel.right());
        visual.simulate_click(
            point(
                leaf.left() + leaf.size.width / 2.,
                leaf.top() + leaf.size.height / 2.,
            ),
            Modifiers::default(),
        );
        assert_eq!(
            &*emitted.borrow(),
            &[Intent {
                pin,
                operation: Op::FolderLaunch {
                    folder: folder.clone(),
                    app: "two.desktop".into()
                }
            }]
        );
        let next = ViewPin { frame: 11, ..pin };
        let unknown = Snapshot::from_model(
            next,
            Style::Fullscreen(Margins::default()),
            &model,
            0,
            None,
            false,
        )
        .with_folder(folder.clone(), 0, Some("two.desktop".into()));
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(unknown, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.debug_bounds("launcher-folder-panel").is_none());
        assert!(
            visual
                .debug_bounds("launcher-folder-leaf-two.desktop")
                .is_none()
        );
        assert!(
            visual
                .debug_bounds("launcher-tile-bounds-outside.desktop")
                .is_none()
        );
        visual.simulate_click(point(px(2.), px(2.)), Modifiers::default());
        assert_eq!(
            emitted.borrow().last(),
            Some(&Intent {
                pin: next,
                operation: Op::CloseFolder(folder)
            })
        );
    }
    #[test]
    fn source_folder_preview_geometry_and_exact_icon_snapshot() {
        use crate::application_catalog::{Catalog, Record, Stamp};
        use crate::launcher::launch::EntryKind;
        let first = preview_slot(100., 0).unwrap();
        let last = preview_slot(100., 8).unwrap();
        assert_eq!(first, BoxF::new(12., 12., 22., 22.));
        assert_eq!(last, BoxF::new(64., 64., 22., 22.));
        assert!(preview_slot(100., 9).is_none());
        let mut model = Model::new(Layout::default());
        let app = InstalledApp {
            id: "source".into(),
            name: "Fixture".into(),
            icon: "fixture-icon".into(),
            ..Default::default()
        };
        model.reconcile(vec![app.clone()]);
        let mut catalog = Catalog::default();
        assert!(catalog.begin(1));
        assert!(catalog.replace(
            Stamp {
                owner: 1,
                revision: 1
            },
            vec![Record {
                app,
                kind: EntryKind::Desktop,
                launcher_visible: true,
                dock_id: None,
                notification: None
            }]
        ));
        let icons = Arc::new(catalog.current().unwrap().display_icons());
        let pin = ViewPin {
            context: ContextPin {
                authority: 1,
                session: 1,
                output: 1,
            },
            context_revision: 1,
            catalog: catalog.generation(),
            frame: 1,
        };
        let current = Snapshot::from_model(pin, Style::Classic, &model, 0, None, true)
            .with_display_icons(icons.clone());
        assert!(
            current
                .icons
                .as_ref()
                .unwrap()
                .launcher(pin.catalog, "source", "fixture-icon")
                .is_some()
        );
        let stale = Snapshot::from_model(
            ViewPin {
                catalog: pin.catalog + 1,
                ..pin
            },
            Style::Classic,
            &model,
            0,
            None,
            true,
        )
        .with_display_icons(icons);
        assert!(stale.icons.is_none());
    }
}

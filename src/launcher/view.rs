// SPDX-License-Identifier: GPL-3.0-only
//! Shared Toolkit launcher view. Source composition: lawn-launcher
//! 543924e46a8a50b5faa59fe6758534d07fefe81b, ui.rs render/category_button/tile,
//! metrics.rs. This view only emits local, frame-pinned intents. It neither
//! opens a window nor claims native admission, and does not launch anything.
//! Current placeholder icons are stock embedded glyphs; verified installed
//! icon/preview resolution and native drag/menu/activation are later bindings.
use super::{
    folder::BoxF,
    indicator::IndicatorGeometry,
    launch::ViewPin,
    metrics::{Margins, Metrics, Rect, pages_for},
    model::{Model, Row},
};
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
use std::rc::Rc;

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
        }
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
impl Render for LauncherView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.metrics(window);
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
                let glyph = if row.is_folder() { "folder" } else { "info" };
                let mut tile = controls::Button::new(format!("launcher-tile-{}", row.id))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(m.cell_spacing.max(0) as f32))
                    .size_full()
                    .accessibility_label(title.clone())
                    .aria_selected(s.selected.as_ref() == Some(&row.id))
                    .child(Icon::new(glyph, f64::from(m.icon_size.max(1))).element(cx))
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
}

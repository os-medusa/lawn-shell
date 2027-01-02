// SPDX-License-Identifier: GPL-3.0-only
//! Shared Toolkit launcher view. Source composition: lawn-launcher
//! 543924e46a8a50b5faa59fe6758534d07fefe81b, ui.rs render/category_button/tile,
//! metrics.rs. This view only emits local, frame-pinned intents. It neither
//! opens a window nor claims native admission, and does not launch anything.
//! Current verified icon references share Toolkit theme lookup; unknown entries
//! use stock embedded glyphs. Native drag/menu/activation remain later bindings.
use super::{
    category::{FAVORITE_GLYPH, category_glyph, category_label, glyph_name, register_glyphs},
    drag::DropTarget,
    drag_session::Ticket as DragTicket,
    folder::{self, BoxF, FolderGeometry},
    indicator::IndicatorGeometry,
    launch::ViewPin,
    menu::{
        Action as MenuAction, MenuPresentation, MenuTicket, Scope as MenuScope,
        Target as MenuTarget,
    },
    metrics::{Direction, Margins, Metrics, Rect, pages_for},
    model::{ALL, FAVORITES, Model, Row},
    motion::FLICK_THRESHOLD,
    rename::{self, Presentation as RenamePresentation, Ticket as RenameTicket},
    search::{
        Frame as SearchFrame, Outcome as SearchOutcome, Scope as SearchScope,
        Ticket as SearchTicket,
    },
    wheel::{Frame as WheelFrame, PageSwipe, PointerEnd, WheelDelta, WheelGate},
};
use crate::application_icons::{self, DisplayIcons};
use gpui::{
    App, AppContext, Bounds, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Pixels, Point, Render, StatefulInteractiveElement,
    Styled, Subscription, Task, Window, div, prelude::FluentBuilder, px,
};
use lawn_toolkit::base::i18n::tr;
use lawn_toolkit::ui::{
    color_id::ColorId,
    color_mixer::ColorRecipe,
    controls,
    icon::Icon,
    input::{FieldFrame, InputEvent, InputMode, InputState},
    label::{Label, TextAlignment},
    search_field::SearchFieldStyle,
    theme::Theme,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Instant,
};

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
    FolderPage {
        folder: String,
        page: usize,
    },
    FolderLaunch {
        folder: String,
        app: String,
    },
    Launch(String),
    Page(usize),
    Navigate {
        scope: MenuScope,
        direction: Direction,
        selected: Option<String>,
    },
    DismissLauncher,
    RequestRename(String),
    RenameApply {
        ticket: RenameTicket,
        opened: ViewPin,
        folder: String,
        name: String,
    },
    RenameCancel {
        ticket: RenameTicket,
        opened: ViewPin,
    },
    RequestMenu {
        target: MenuTarget,
        anchor: (i32, i32),
    },
    MenuChoice {
        ticket: MenuTicket,
        action: MenuAction,
    },
    DismissMenu {
        ticket: MenuTicket,
        opened: ViewPin,
    },
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Intent {
    pub pin: ViewPin,
    pub operation: Op,
}
pub type Dispatch = Rc<dyn Fn(Intent, &mut App)>;
/// Local GPUI gesture proposal only. Host-owned callback must verify the
/// actual admitted frame and captured input before using DragSession.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DragBegin {
    pub pin: ViewPin,
    pub scope: MenuScope,
    pub id: String,
    pub visible: Vec<String>,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DragMove {
    pub ticket: DragTicket,
    pub pin: ViewPin,
    pub scope: MenuScope,
    pub visible: Vec<String>,
    pub target: DropTarget,
}
pub type BeginDrag = Rc<dyn Fn(DragBegin, &mut App) -> Option<DragTicket>>;
pub type MoveDrag = Rc<dyn Fn(DragMove, &mut App)>;
pub type CancelDrag = Rc<dyn Fn(DragTicket, &mut App)>;
#[derive(Clone)]
pub struct DragBridge {
    pub begin: BeginDrag,
    pub hover: MoveDrag,
    pub drop_at: MoveDrag,
    pub cancel: CancelDrag,
}
/// Optional local model bridge. The existing owner supplies the durable
/// SearchSession and model/navigation state, and must independently validate
/// current native admission before invoking it. No bridge is installed by
/// default; the view never creates a second catalog or model. Callbacks may
/// schedule a fresh projection, but must not synchronously re-enter this
/// view or the same borrowed owner.
pub trait SearchHost {
    fn observe(&mut self, frame: SearchFrame, now: Instant) -> bool;
    fn revoke_exact(&mut self, frame: &SearchFrame);
    fn editor_value(&self, frame: &SearchFrame) -> Option<String>;
    fn edit(
        &mut self,
        frame: &SearchFrame,
        text: &str,
        composing: bool,
        now: Instant,
    ) -> Option<SearchTicket>;
    fn deadline(&self, frame: &SearchFrame, ticket: SearchTicket) -> Option<Instant>;
    fn apply(
        &mut self,
        frame: &SearchFrame,
        ticket: SearchTicket,
        now: Instant,
        flush: bool,
        cx: &mut App,
    ) -> SearchOutcome;
    fn category(
        &mut self,
        frame: &SearchFrame,
        category: &str,
        now: Instant,
        cx: &mut App,
    ) -> SearchOutcome;
}
pub type SearchBridge = Rc<RefCell<dyn SearchHost>>;

struct DragPayload {
    pin: ViewPin,
    scope: MenuScope,
    id: String,
    leaf: bool,
    ticket: Rc<Cell<Option<DragTicket>>>,
}
struct DragBadge {
    label: String,
    _release: Subscription,
}
impl Render for DragBadge {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .rounded(px(6.))
            .p(px(6.))
            .bg(gpui::Rgba::from(Theme::current(cx).second_background))
            .child(label(&self.label, w, cx))
    }
}
#[derive(Default)]
struct PaintedGrid {
    bounds: Option<Bounds<Pixels>>,
    tiles: Vec<PaintedTile>,
}
struct PaintedTile {
    id: String,
    slot: Option<Bounds<Pixels>>,
    icon: Option<Bounds<Pixels>>,
}
type PaintGrid = Rc<RefCell<PaintedGrid>>;
impl PaintedGrid {
    fn visible(&self) -> Vec<String> {
        self.tiles
            .iter()
            .filter(|t| {
                self.bounds.zip(t.slot).is_some_and(|(grid, slot)| {
                    slot.left() < grid.right()
                        && slot.right() > grid.left()
                        && slot.top() < grid.bottom()
                        && slot.bottom() > grid.top()
                })
            })
            .map(|t| t.id.clone())
            .collect()
    }
    fn target(&self, payload: &DragPayload, scope: &MenuScope, point: Point<Pixels>) -> DropTarget {
        if &payload.scope != scope || self.bounds.is_none_or(|b| !b.contains(&point)) {
            return DropTarget::Outside;
        }
        let Some(tile) = self
            .tiles
            .iter()
            .rev()
            .find(|t| t.id != payload.id && t.slot.is_some_and(|b| b.contains(&point)))
        else {
            return DropTarget::Empty;
        };
        let Some(icon) = tile.icon else {
            return DropTarget::Outside;
        };
        if *scope == MenuScope::Root && payload.leaf && icon.contains(&point) {
            DropTarget::Merge(tile.id.clone())
        } else {
            DropTarget::Reorder(tile.id.clone())
        }
    }
}
fn grid_marker(grid: PaintGrid) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, _, _| grid.borrow_mut().bounds = Some(bounds),
    )
    .absolute()
    .left(px(0.))
    .top(px(0.))
    .size_full()
}
fn slot_marker(grid: PaintGrid, index: usize) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, _, _| {
            if let Some(t) = grid.borrow_mut().tiles.get_mut(index) {
                t.slot = Some(bounds);
            }
        },
    )
    .absolute()
    .left(px(0.))
    .top(px(0.))
    .size_full()
}
fn icon_marker(grid: PaintGrid, index: usize) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, _, _| {
            if let Some(t) = grid.borrow_mut().tiles.get_mut(index) {
                t.icon = Some(bounds);
            }
        },
    )
    .absolute()
    .left(px(0.))
    .top(px(0.))
    .size_full()
}
/// One completed local render's measured blank-background hit regions.
/// This is not a compositor input/presentation receipt.
#[derive(Clone, PartialEq)]
enum BlankSurface {
    Root,
    Folder {
        id: String,
        geometry: FolderGeometry,
    },
}
impl BlankSurface {
    fn matches_scope(&self, scope: &MenuScope) -> bool {
        match (self, scope) {
            (Self::Root, MenuScope::Root) => true,
            (Self::Folder { id, .. }, MenuScope::Folder(current)) => id == current,
            _ => false,
        }
    }
}
#[derive(Clone, PartialEq)]
struct BlankFrame {
    pin: ViewPin,
    style: Style,
    metrics: Metrics,
    surface: BlankSurface,
    root: Bounds<Pixels>,
    zone: Bounds<Pixels>,
    blocked: Vec<Bounds<Pixels>>,
}
impl BlankFrame {
    fn hit(&self, point: Point<Pixels>) -> bool {
        self.inside(point)
            && !self
                .blocked
                .iter()
                .any(|bounds| Self::contains(bounds, point))
    }
    fn contains(bounds: &Bounds<Pixels>, point: Point<Pixels>) -> bool {
        point.x >= bounds.left()
            && point.x < bounds.right()
            && point.y >= bounds.top()
            && point.y < bounds.bottom()
    }
    fn inside(&self, point: Point<Pixels>) -> bool {
        Self::contains(&self.root, point) && Self::contains(&self.zone, point)
    }
    fn local_x(&self, point: Point<Pixels>) -> f64 {
        f64::from(f32::from(point.x - self.zone.left()))
    }
}
struct BlankPaint {
    pin: ViewPin,
    style: Style,
    metrics: Metrics,
    surface: BlankSurface,
    root: Cell<Option<Bounds<Pixels>>>,
    search: Cell<Option<Bounds<Pixels>>>,
    search_field: Cell<Option<Bounds<Pixels>>>,
    indicator: Cell<Option<Bounds<Pixels>>>,
    folder_panel: Cell<Option<Bounds<Pixels>>>,
    folder_title: Cell<Option<Bounds<Pixels>>>,
    folder_dots: RefCell<Vec<Option<Bounds<Pixels>>>>,
    tiles: PaintGrid,
}
impl BlankPaint {
    fn frame(&self) -> Option<BlankFrame> {
        let valid = |bounds: &Bounds<Pixels>| {
            [bounds.left(), bounds.top(), bounds.right(), bounds.bottom()]
                .iter()
                .all(|p| f32::from(*p).is_finite())
                && bounds.left() < bounds.right()
                && bounds.top() < bounds.bottom()
        };
        let root = self.root.get()?;
        if !valid(&root)
            || f32::from(root.size.width) as i32 != self.metrics.width
            || f32::from(root.size.height) as i32 != self.metrics.height
        {
            return None;
        }
        let mut blocked = Vec::new();
        let zone = match &self.surface {
            BlankSurface::Root => {
                // Search is rendered even on degenerate fullscreen layouts.
                // Never infer blank when interactive bounds are unavailable.
                if self.metrics.search_row.is_empty() {
                    return None;
                }
                blocked.push(self.search.get()?);
                blocked.push(self.search_field.get()?);
                if !self.metrics.indicator_row.is_empty() {
                    blocked.push(self.indicator.get()?);
                }
                root
            }
            BlankSurface::Folder { geometry, .. } => {
                let panel = self.folder_panel.get()?;
                let expected = box_rect(geometry.panel);
                if !valid(&panel)
                    || panel.left() != root.left() + px(expected.x as f32)
                    || panel.top() != root.top() + px(expected.y as f32)
                    || panel.size.width != px(expected.w as f32)
                    || panel.size.height != px(expected.h as f32)
                {
                    return None;
                }
                blocked.push(self.folder_title.get()?);
                for dot in self.folder_dots.borrow().iter() {
                    blocked.push((*dot)?);
                }
                panel
            }
        };
        for tile in &self.tiles.borrow().tiles {
            blocked.push(tile.slot?);
        }
        if !blocked.iter().all(valid) {
            return None;
        }
        Some(BlankFrame {
            pin: self.pin,
            style: self.style,
            metrics: self.metrics.clone(),
            surface: self.surface.clone(),
            root,
            zone,
            blocked,
        })
    }
}
struct BlankPress {
    frame: BlankFrame,
    start: Point<Pixels>,
    swipe: Option<PageSwipe>,
}
impl BlankPress {
    fn matches_click(&self, frame: &BlankFrame, point: Point<Pixels>) -> bool {
        &self.frame == frame
            && frame.hit(point)
            && f64::from(f32::from(point.x - self.start.x)).abs() < FLICK_THRESHOLD
    }
}
struct BlankRelease {
    intent: Option<Intent>,
}
/// This local render token identifies the editor and current owner projection;
/// it grants no native keyboard or surface authority.
struct RootSearchKey {
    frame: SearchFrame,
    metrics: Metrics,
    wheel: Option<WheelFrame>,
    editor: gpui::EntityId,
}
fn printable_search_key(event: &gpui::KeyDownEvent) -> Option<&str> {
    let key = &event.keystroke;
    let modifiers = key.modifiers;
    if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
        return None;
    }
    // Existing Lawn Launcher prefers the layout's printable key_char and
    // falls back only to a single scalar. Shift itself is not a shortcut.
    let fallback = (key.key.chars().count() == 1).then_some(key.key.as_str());
    key.key_char.as_deref().or(fallback).filter(|text| {
        !text.is_empty() && text.len() <= 4096 && !text.chars().any(char::is_control)
    })
}
enum BlankZone {
    SearchRow,
    SearchField,
    Indicator,
    FolderPanel,
    FolderTitle,
    FolderDot(usize),
}
fn blank_zone(paint: Rc<BlankPaint>, zone: BlankZone) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, _, _| match zone {
            BlankZone::SearchRow => paint.search.set(Some(bounds)),
            BlankZone::SearchField => paint.search_field.set(Some(bounds)),
            BlankZone::Indicator => paint.indicator.set(Some(bounds)),
            BlankZone::FolderPanel => paint.folder_panel.set(Some(bounds)),
            BlankZone::FolderTitle => paint.folder_title.set(Some(bounds)),
            BlankZone::FolderDot(index) => {
                if let Some(dot) = paint.folder_dots.borrow_mut().get_mut(index) {
                    *dot = Some(bounds);
                }
            }
        },
    )
    .absolute()
    .left(px(0.))
    .top(px(0.))
    .size_full()
}
/// A no-hitbox canvas records actual root bounds and captures only this
/// window's pointer events, even if a child consumes the bubble event.
fn blank_capture(paint: Rc<BlankPaint>, weak: gpui::WeakEntity<LauncherView>) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, w, _| {
            paint.root.set(Some(bounds));
            let down = weak.clone();
            let down_paint = paint.clone();
            w.on_mouse_event(move |e: &gpui::MouseDownEvent, phase, w, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    let _ = down.update(cx, |view, cx| {
                        if view.blank_down(&down_paint, e, w, cx) {
                            cx.stop_propagation();
                        }
                    });
                }
            });
            let moved = weak.clone();
            let move_paint = paint.clone();
            w.on_mouse_event(move |e: &gpui::MouseMoveEvent, phase, w, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    let _ = moved.update(cx, |view, cx| {
                        if view.blank_move(&move_paint, e, w, cx) {
                            cx.stop_propagation();
                        }
                    });
                }
            });
            let up = weak.clone();
            let up_paint = paint.clone();
            w.on_mouse_event(move |e: &gpui::MouseUpEvent, phase, w, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    let _ = up.update(cx, |view, cx| {
                        if let Some(release) = view.blank_up(&up_paint, e, w, cx) {
                            cx.stop_propagation();
                            if let Some(intent) = release.intent {
                                (view.dispatch)(intent, cx);
                            }
                        }
                    });
                }
            });
            let exited = weak.clone();
            let exit_paint = paint.clone();
            w.on_mouse_event(move |_: &gpui::MouseExitEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    let _ = exited.update(cx, |view, _| {
                        view.cancel_blank(&exit_paint);
                    });
                }
            });
        },
    )
    .absolute()
    .left(px(0.))
    .top(px(0.))
    .size_full()
}
fn arm_tile_drag(
    tile: controls::Button,
    bridge: Option<&DragBridge>,
    grid: PaintGrid,
    source: DragPayload,
    name: String,
) -> controls::Button {
    let Some(bridge) = bridge.cloned() else {
        return tile;
    };
    tile.on_drag(source, move |payload, _, _, cx| {
        if let Some(old) = payload.ticket.take() {
            (bridge.cancel)(old, cx);
        }
        let visible = grid.borrow().visible();
        let ticket = visible
            .iter()
            .any(|id| id == &payload.id)
            .then(|| {
                (bridge.begin)(
                    DragBegin {
                        pin: payload.pin,
                        scope: payload.scope.clone(),
                        id: payload.id.clone(),
                        visible,
                    },
                    cx,
                )
            })
            .flatten();
        // The callback owns exactly the returned local ticket. A late old
        // avatar release must never read/cancel a newly assigned ticket.
        payload.ticket.set(ticket);
        let cell = payload.ticket.clone();
        let cancel = bridge.cancel.clone();
        let name = name.clone();
        cx.new(|cx| DragBadge {
            label: name,
            _release: cx.on_release(move |_, cx| {
                if let Some(ticket) = ticket {
                    if cell.get() == Some(ticket) {
                        cell.set(None);
                    }
                    cancel(ticket, cx);
                }
            }),
        })
    })
}
fn bind_drag_grid(
    root: Div,
    bridge: Option<&DragBridge>,
    pin: ViewPin,
    scope: MenuScope,
    grid: PaintGrid,
) -> Div {
    let Some(bridge) = bridge.cloned() else {
        return root;
    };
    let hover_grid = grid.clone();
    let hover_scope = scope.clone();
    let hover = bridge.hover.clone();
    root.on_drag_move::<DragPayload>(move |event, _, cx| {
        let Some(payload) = event.dragged_item().downcast_ref::<DragPayload>() else {
            return;
        };
        let Some(ticket) = payload.ticket.get() else {
            return;
        };
        let (target, visible) = {
            let grid = hover_grid.borrow();
            (
                grid.target(payload, &hover_scope, event.event.position),
                grid.visible(),
            )
        };
        hover(
            DragMove {
                ticket,
                pin,
                scope: hover_scope.clone(),
                visible,
                target,
            },
            cx,
        );
    })
    .on_drop(move |payload: &DragPayload, w, cx| {
        let Some(ticket) = payload.ticket.take() else {
            return;
        };
        let (target, visible) = {
            let grid = grid.borrow();
            (
                grid.target(payload, &scope, w.mouse_position()),
                grid.visible(),
            )
        };
        (bridge.drop_at)(
            DragMove {
                ticket,
                pin,
                scope: scope.clone(),
                visible,
                target,
            },
            cx,
        );
        cx.stop_propagation();
    })
}

/// One model snapshot. The owning host projects rows from the current trusted
/// catalog; frame receipt and input admission stay independent of rendering.
#[derive(Clone)]
pub struct FolderSnapshot {
    id: String,
    page: usize,
    selected: Option<String>,
}

#[derive(Clone)]
pub struct MenuOverlay {
    presentation: MenuPresentation,
    anchor: (i32, i32),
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
    menu: Option<MenuOverlay>,
    rename: Option<RenamePresentation>,
    search_dragging: bool,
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
            menu: None,
            rename: None,
            search_dragging: false,
        }
    }
    /// The host's exact current structural drag phase, on a freshly
    /// projected frame. GPUI's generic active-drag bit only suspends local
    /// input; it does not prove a Launcher transaction or create a frame.
    pub fn with_search_dragging(mut self, dragging: bool) -> Self {
        self.search_dragging = dragging;
        self
    }
    /// Inert exact draft from RenameOwner; view never persists or renames
    /// until the owner resolves an explicit current Apply intent.
    pub fn with_rename(mut self, presentation: RenamePresentation) -> Self {
        self.rename = Some(presentation);
        self
    }
    /// The host supplies a cloneable inert menu projection, owned by its
    /// exact one-shot MenuOwner. Invalid projection remains modal and inert.
    pub fn with_menu(mut self, presentation: MenuPresentation, anchor: (i32, i32)) -> Self {
        self.menu = Some(MenuOverlay {
            presentation,
            anchor,
        });
        self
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
// Source lawn-launcher ui.rs center_label and EmptyFavorites visual geometry;
// original attribution retained in SOURCE-NOTICES.md. No process/host authority.
fn source_label(text: impl Into<String>, font: i32, weight: i32, w: &Window, cx: &App) -> Div {
    let mut label = Label::new(text);
    label.set_font_size(font as f64);
    label.set_weight(weight);
    label.set_vertically_centered(true);
    label.element(w, cx)
}
fn center_label(text: impl Into<String>, font: i32, w: &Window, cx: &App) -> gpui::Div {
    let mut label = Label::new(text);
    label.set_font_size(font as f64);
    label.set_text_alignment(TextAlignment::Center);
    label.set_vertically_centered(true);
    label.element(w, cx)
}
/// Classic's original EmptyFavorites widget, centered in the grid rather
/// than the whole window. Both lines wrap at the source's measured width;
/// a short grid omits the decorative star without removing the guidance.
fn empty_favorites(grid: Rect, w: &Window, cx: &App) -> gpui::Div {
    let mut title = Label::new(tr("No favorites yet"));
    title.set_font_size(16.);
    title.set_weight(600);
    title.set_wrap(true);
    title.set_text_alignment(TextAlignment::Center);
    let mut hint = Label::new(tr("Right-click an app and choose “Add to Favorites”."));
    hint.set_font_size(13.);
    hint.set_wrap(true);
    hint.set_text_alignment(TextAlignment::Center);

    let width = (grid.w - 16).clamp(1, 340);
    let title_height = title.height_for_width(f64::from(width), w, cx).ceil() as i32;
    let hint_height = hint.height_for_width(f64::from(width), w, cx).ceil() as i32;
    let show_star = grid.h >= title_height + hint_height + 60;
    let height = if show_star { 39 } else { 0 } + title_height + 5 + hint_height;
    let x = (f64::from(grid.w - width) / 2.).round() as i32;
    let mut y = ((f64::from(grid.h - height) / 2.).round() as i32).max(0);
    let mut body = place(div(), grid).overflow_hidden();
    if show_star {
        let icon_x = (f64::from(grid.w - 28) / 2.).round() as i32;
        body = body.child(
            place(div(), Rect::new(icon_x, y, 28, 28))
                .debug_selector(|| "empty-favorites-star".into())
                .opacity(0.6)
                .child(Icon::new(glyph_name(FAVORITE_GLYPH), 28.).element(cx)),
        );
        y += 39;
    }
    body.child(
        place(title.element(w, cx), Rect::new(x, y, width, title_height))
            .debug_selector(|| "empty-favorites-title".into()),
    )
    .child(
        place(
            hint.element(w, cx),
            Rect::new(x, y + title_height + 5, width, hint_height),
        )
        .debug_selector(|| "empty-favorites-hint".into())
        .opacity(0.78),
    )
}

fn compact_categories_rect(m: &Metrics) -> Option<Rect> {
    if m.sidebar.w != 0 || m.grid_header.w <= 0 || m.grid_header.h <= 0 {
        return None;
    }
    Some(Rect::new(
        m.grid_header.x,
        m.grid_header.y,
        190.min(m.grid_header.w),
        m.grid_header.h,
    ))
}

fn categories_control_visible(m: &Metrics) -> bool {
    (m.sidebar.w > 0 && m.sidebar.h > 0) || compact_categories_rect(m).is_some()
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct RenameGeometry {
    width: i32,
    height: i32,
    title: BoxF,
    panel: BoxF,
    page: usize,
    capacity: usize,
}
struct RenameModal {
    presentation: RenamePresentation,
    submitted: Rc<Cell<bool>>,
    retired: bool,
}
struct RenameField {
    presentation: RenamePresentation,
    geometry: RenameGeometry,
    input: Entity<InputState>,
    frame: Entity<FieldFrame<InputMode>>,
    submitted: Rc<Cell<bool>>,
    _subscription: Subscription,
}
enum SearchBlock {
    LocalDrag(SearchFrame),
    OwnerWaiting(SearchFrame),
    Input(SearchFrame),
}
impl SearchBlock {
    fn frame(&self) -> &SearchFrame {
        match self {
            Self::LocalDrag(frame) | Self::OwnerWaiting(frame) | Self::Input(frame) => frame,
        }
    }
}

pub struct LauncherView {
    snapshot: Snapshot,
    search: Entity<InputState>,
    search_frame: Entity<FieldFrame<InputMode>>,
    dispatch: Dispatch,
    _search_subscription: Subscription,
    search_bridge: Option<SearchBridge>,
    search_pending: Option<SearchTicket>,
    search_task: Option<(SearchTicket, Instant, Task<()>)>,
    search_blocked: Option<SearchBlock>,
    search_observed: Option<SearchFrame>,
    search_active: bool,
    search_revoked: bool,
    search_composing: bool,
    search_expected_query: Option<String>,
    search_resync: bool,
    drag_bridge: Option<DragBridge>,
    wheel: WheelGate,
    blank_paint: Option<Rc<BlankPaint>>,
    blank_press: Option<BlankPress>,
    root_search_key: Option<Rc<RootSearchKey>>,
    focus: FocusHandle,
    rename_field: Option<RenameField>,
    rename_modal: Option<RenameModal>,
    rename_high: Option<RenameTicket>,
}
impl Drop for LauncherView {
    fn drop(&mut self) {
        self.search_task = None;
        if let (Some(bridge), Some(frame)) = (&self.search_bridge, &self.search_observed)
            && let Ok(mut host) = bridge.try_borrow_mut()
        {
            // Best-effort local release only; the native host independently
            // owns actual surface/input lifetime. No old view can revoke a
            // replacement projection or panic on a concurrent local borrow.
            host.revoke_exact(frame);
        }
    }
}
fn search_entities(
    query: &str,
    window: &mut Window,
    cx: &mut Context<LauncherView>,
) -> (
    Entity<InputState>,
    Entity<FieldFrame<InputMode>>,
    Subscription,
) {
    let prompt = tr("Search all applications");
    let search = cx.new(|cx| InputState::new(window, cx).placeholder(prompt.clone()));
    let search_frame = cx.new(|cx| {
        FieldFrame::search(&search, prompt, cx)
            .search_style(SearchFieldStyle {
                inset: 12.,
                gap: 6.,
                fill: Some(ColorRecipe::new(|p| p.get(ColorId::Text).with_alpha(0.083))),
                ..Default::default()
            })
            .font_size(px(13.))
    });
    search.update(cx, |f, cx| f.set_value(query, window, cx));
    let subscription = cx.subscribe_in(
        &search,
        window,
        |view, field, event: &InputEvent, window, cx| {
            if field.entity_id() != view.search.entity_id() {
                return;
            }
            if matches!(event, InputEvent::Change | InputEvent::PressEnter { .. }) {
                view.blank_press = None;
            }
            if view.search_bridge.is_some() {
                view.on_search(event, window, cx);
                return;
            }
            if view.snapshot.folder.is_some()
                || view.snapshot.menu.is_some()
                || view.snapshot.rename.is_some()
            {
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
                    let selected =
                        view.snapshot.selected.as_ref().and_then(|id| {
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
    (search, search_frame, subscription)
}
impl LauncherView {
    pub fn new(
        snapshot: Snapshot,
        dispatch: Dispatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        register_glyphs();
        let (search, search_frame, subscription) = search_entities(&snapshot.query, window, cx);
        let mut view = Self {
            snapshot,
            search,
            search_frame,
            dispatch,
            _search_subscription: subscription,
            search_bridge: None,
            search_pending: None,
            search_task: None,
            search_blocked: None,
            search_observed: None,
            search_active: false,
            search_revoked: false,
            search_composing: false,
            search_expected_query: None,
            search_resync: false,
            drag_bridge: None,
            wheel: WheelGate::default(),
            blank_paint: None,
            blank_press: None,
            root_search_key: None,
            focus: cx.focus_handle(),
            rename_field: None,
            rename_modal: None,
            rename_high: None,
        };
        view.sync_rename(window, cx);
        view
    }
    /// Future verified host may focus this exact local view only after
    /// native input/frame admission. Construction never forces focus.
    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }
    /// Actual host may focus the exact current editor only after its native
    /// frame is admitted; this accessor never forces focus.
    pub fn rename_focus_handle(&self, cx: &App) -> Option<FocusHandle> {
        self.rename_field
            .as_ref()
            .map(|field| field.input.read(cx).focus_handle(cx))
    }
    /// No drag owner is installed by default. Actual native capture and
    /// frame admission remain a host requirement; fixtures may attach a
    /// local model-only bridge without any real surface authority.
    pub fn with_drag_bridge(mut self, bridge: DragBridge) -> Self {
        self.drag_bridge = Some(bridge);
        self
    }
    /// Optional owner-controlled model-only search route, not native authority.
    pub fn with_search_bridge(mut self, bridge: SearchBridge) -> Self {
        self.search_bridge = Some(bridge);
        self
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
        self.blank_paint = None;
        self.blank_press = None;
        self.root_search_key = None;
        self.snapshot = snapshot;
        if self.search_bridge.is_some() {
            self.sync_search(window, cx);
        } else if self.search.read(cx).value() != self.snapshot.query {
            self.search.update(cx, |f, cx| {
                f.set_value(self.snapshot.query.as_str(), window, cx)
            });
        }
        self.sync_rename(window, cx);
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
impl LauncherView {
    fn blank_surface(&self, metrics: &Metrics, w: &Window, cx: &App) -> Option<BlankSurface> {
        let s = &self.snapshot;
        if s.pin.context.authority == 0
            || s.pin.context.session == 0
            || s.pin.context.output == 0
            || s.pin.context_revision == 0
            || s.pin.catalog == 0
            || s.pin.frame == 0
            || s.menu.is_some()
            || s.rename.is_some()
            || s.search_dragging
            || cx.has_active_drag()
            || self.search.read(cx).is_composing()
            || self.search_pending.is_some()
            || self.wheel.has_pending()
        {
            return None;
        }
        if s.folder.is_some() {
            let (folder, row) = s.folder_projection()?;
            let geometry = folder_geometry(metrics, row.children.len(), w, cx);
            let wheel = self.wheel_frame(metrics, w, cx)?;
            if geometry.pages < 2
                || folder.page != wheel.page
                || !self.wheel.matches_current(&wheel)
                || !matches!(&wheel.scope, MenuScope::Folder(id) if id == &folder.id)
            {
                return None;
            }
            return Some(BlankSurface::Folder {
                id: folder.id.clone(),
                geometry,
            });
        }
        (matches!(s.style, Style::Fullscreen(_))
            && super::model::normalize_query(self.search.read(cx).value().as_str()) == s.query
            && self.current_search_frame(w).is_some()
            && self.search_results_current(w, cx))
        .then_some(BlankSurface::Root)
    }

    fn prepare_blank(
        &mut self,
        metrics: &Metrics,
        tiles: PaintGrid,
        w: &Window,
        cx: &App,
    ) -> Option<Rc<BlankPaint>> {
        let Some(surface) = self.blank_surface(metrics, w, cx) else {
            self.blank_paint = None;
            self.blank_press = None;
            return None;
        };
        // A redraw can preserve a held press only if the previous completed
        // paint still matches it. A→B→A geometry must not revive the press.
        if self.blank_press.as_ref().is_some_and(|press| {
            self.blank_paint
                .as_ref()
                .and_then(|old| old.frame())
                .as_ref()
                != Some(&press.frame)
                || press.frame.pin != self.snapshot.pin
                || press.frame.style != self.snapshot.style
                || &press.frame.metrics != metrics
                || press.frame.surface != surface
        }) {
            self.blank_press = None;
        }
        let paint = Rc::new(BlankPaint {
            pin: self.snapshot.pin,
            style: self.snapshot.style,
            metrics: metrics.clone(),
            surface,
            root: Cell::new(None),
            search: Cell::new(None),
            search_field: Cell::new(None),
            indicator: Cell::new(None),
            folder_panel: Cell::new(None),
            folder_title: Cell::new(None),
            folder_dots: RefCell::new(Vec::new()),
            tiles,
        });
        self.blank_paint = Some(paint.clone());
        Some(paint)
    }

    fn current_blank_paint(&self, paint: &Rc<BlankPaint>) -> bool {
        self.blank_paint
            .as_ref()
            .is_some_and(|p| Rc::ptr_eq(p, paint))
    }

    fn blank_frame(&self, paint: &Rc<BlankPaint>, w: &Window, cx: &App) -> Option<BlankFrame> {
        if !self.current_blank_paint(paint)
            || self.snapshot.pin != paint.pin
            || self.snapshot.style != paint.style
            || self.metrics(w) != paint.metrics
            || self.blank_surface(&paint.metrics, w, cx).as_ref() != Some(&paint.surface)
        {
            return None;
        }
        paint.frame()
    }

    fn blank_down(
        &mut self,
        paint: &Rc<BlankPaint>,
        event: &gpui::MouseDownEvent,
        w: &Window,
        cx: &App,
    ) -> bool {
        if !self.current_blank_paint(paint) {
            return false;
        }
        self.blank_press = None;
        if event.button != MouseButton::Left {
            return false;
        }
        let Some(frame) = self
            .blank_frame(paint, w, cx)
            .filter(|frame| frame.hit(event.position))
        else {
            return false;
        };
        let swipe = self
            .wheel_frame(&paint.metrics, w, cx)
            .filter(|wheel| frame.surface.matches_scope(&wheel.scope))
            .and_then(|wheel| {
                self.wheel.begin_pointer(
                    &wheel,
                    frame.local_x(event.position),
                    cx.background_executor().now(),
                )
            });
        if matches!(&frame.surface, BlankSurface::Folder { .. }) && swipe.is_none() {
            return false;
        }
        self.blank_press = Some(BlankPress {
            frame,
            start: event.position,
            swipe,
        });
        true
    }

    fn blank_move(
        &mut self,
        paint: &Rc<BlankPaint>,
        event: &gpui::MouseMoveEvent,
        w: &Window,
        cx: &App,
    ) -> bool {
        if !self.current_blank_paint(paint) {
            return false;
        }
        let Some(mut press) = self.blank_press.take() else {
            return false;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            return false;
        }
        let Some(frame) = self
            .blank_frame(paint, w, cx)
            .filter(|frame| press.frame == *frame && frame.inside(event.position))
        else {
            return false;
        };
        let moving = if let Some(swipe) = press.swipe.as_mut() {
            let Some(moving) = swipe.update(
                frame.local_x(event.position),
                cx.background_executor().now(),
            ) else {
                return false;
            };
            moving
        } else {
            false
        };
        // A click remains strictly blank. A genuine threshold-crossing swipe
        // owns pointer movement inside this exact surface, including over tiles.
        if moving || press.matches_click(&frame, event.position) {
            self.blank_press = Some(press);
            return moving;
        }
        false
    }

    fn blank_up(
        &mut self,
        paint: &Rc<BlankPaint>,
        event: &gpui::MouseUpEvent,
        w: &Window,
        cx: &App,
    ) -> Option<BlankRelease> {
        if !self.current_blank_paint(paint) {
            return None;
        }
        let mut press = self.blank_press.take()?;
        if event.button != MouseButton::Left {
            return None;
        }
        let frame = self.blank_frame(paint, w, cx)?;
        if press.frame != frame || !frame.inside(event.position) {
            return None;
        }
        let click = || BlankRelease {
            intent: matches!(&frame.surface, BlankSurface::Root).then_some(Intent {
                pin: frame.pin,
                operation: Op::DismissLauncher,
            }),
        };
        if let Some(swipe) = press.swipe.take() {
            match self.wheel.end_pointer(
                swipe,
                frame.local_x(event.position),
                cx.background_executor().now(),
            ) {
                PointerEnd::Ignored => None,
                PointerEnd::Click => press.matches_click(&frame, event.position).then(click),
                PointerEnd::Settled(target) => Some(BlankRelease {
                    intent: target.map(|target| Intent {
                        pin: target.pin,
                        operation: match target.scope {
                            MenuScope::Root => Op::Page(target.page),
                            MenuScope::Folder(folder) => Op::FolderPage {
                                folder,
                                page: target.page,
                            },
                        },
                    }),
                }),
            }
        } else {
            press.matches_click(&frame, event.position).then(click)
        }
    }

    fn bind_blank_capture(
        mut root: Div,
        blank: Option<&Rc<BlankPaint>>,
        cx: &mut Context<Self>,
    ) -> Div {
        if let Some(paint) = blank {
            let key_paint = paint.clone();
            root = root
                .child(blank_capture(paint.clone(), cx.weak_entity()))
                .capture_key_down(cx.listener(move |view, event: &gpui::KeyDownEvent, _, cx| {
                    let held = view.current_blank_paint(&key_paint) && view.blank_press.is_some();
                    view.cancel_blank(&key_paint);
                    // A held background gesture cannot be turned into an
                    // editor focus/commit by this same key. Escape retains
                    // the existing explicit cancellation/dismissal path.
                    if held && event.keystroke.key != "escape" {
                        cx.stop_propagation();
                    }
                }));
        }
        root
    }

    fn cancel_blank(&mut self, paint: &Rc<BlankPaint>) {
        if self.current_blank_paint(paint) {
            self.blank_press = None;
        }
    }

    fn current_search_frame(&self, w: &Window) -> Option<SearchFrame> {
        let s = &self.snapshot;
        if !s.catalog_ready {
            return None;
        }
        let m = self.metrics(w);
        let capacity = m.page_count.max(1) as usize;
        let page = s
            .page
            .min(pages_for(s.rows.len(), capacity).saturating_sub(1));
        // Reject a contradictory projection instead of silently replacing
        // the host's selected identity or geometry.
        if page != s.page
            || s.selected
                .as_ref()
                .is_some_and(|id| !s.page_rows(&m).iter().any(|row| &row.id == id))
        {
            return None;
        }
        let scope = if s.folder.is_some() || s.menu.is_some() || s.rename.is_some() {
            SearchScope::Covered
        } else if s.search_dragging {
            SearchScope::Drag
        } else {
            SearchScope::Root
        };
        Some(SearchFrame {
            pin: s.pin,
            scope,
            category: s.category.clone(),
            query: s.query.clone(),
            page,
            capacity,
            selected: s.selected.clone(),
        })
    }
    fn search_results_current(&self, w: &Window, cx: &App) -> bool {
        self.search_bridge.is_none()
            || (self.search_active
                && !cx.has_active_drag()
                && self.search_pending.is_none()
                && !self.search.read(cx).is_composing()
                && self.current_search_frame(w).as_ref() == self.search_observed.as_ref()
                && self.search_observed.as_ref().is_some_and(|f| {
                    f.scope == SearchScope::Root
                        && super::model::normalize_query(self.search.read(cx).value().as_str())
                            == f.query
                }))
    }
    fn sync_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(bridge) = self.search_bridge.clone() else {
            return;
        };
        let Some(frame) = self.current_search_frame(w) else {
            self.search_task = None;
            self.search_active = false;
            if self
                .search_observed
                .as_ref()
                .is_some_and(|old| self.snapshot.pin.frame < old.pin.frame)
            {
                // Old invalid projection must not destroy the newer owner draft.
                return;
            }
            if let Some(old) = self.search_observed.as_ref() {
                bridge.borrow_mut().revoke_exact(old);
            }
            self.search_pending = None;
            self.search_blocked = None;
            self.search_expected_query = None;
            self.search_revoked = true;
            return;
        };
        let now = cx.background_executor().now();
        if !bridge.borrow_mut().observe(frame.clone(), now) {
            self.search_task = None;
            self.search_active = false;
            let harmless = self.search_observed.as_ref().is_some_and(|old| {
                frame.pin.frame < old.pin.frame
                    || (old == &frame && self.search_expected_query.is_some())
            });
            if !harmless {
                self.search_revoked = true;
                self.search_pending = None;
                self.search_expected_query = None;
            }
            return; // no old model text overwrite while waiting for a fresh host frame
        }
        let expected = self.search_expected_query.as_deref() == Some(frame.query.as_str());
        let projection_changed = self
            .search_observed
            .as_ref()
            .is_none_or(|old| old.query != frame.query || old.category != frame.category);
        let new_route = self.search_observed.as_ref().is_some_and(|old| {
            old.pin.context != frame.pin.context
                || old.pin.context_revision != frame.pin.context_revision
                || old.pin.catalog != frame.pin.catalog
                || old.category != frame.category
                || ((old.scope == SearchScope::Covered) != (frame.scope == SearchScope::Covered))
                || self.search_revoked
                || (old.query != frame.query && !expected && self.search_composing)
        });
        // A detached old entity/subscription must not commit preedit or
        // queued events into a different route. Same-route reflows keep
        // the actual editor, including its IME session.
        if new_route && (self.search_revoked || self.search_observed.as_ref() != Some(&frame)) {
            let (input, field, subscription) = search_entities(&frame.query, w, cx);
            self.search = input;
            self.search_frame = field;
            self._search_subscription = subscription;
            self.search_pending = None;
            self.search_task = None;
            self.search_blocked = None;
            self.search_composing = false;
        }
        self.search_expected_query = None;
        self.search_observed = Some(frame.clone());
        self.search_active = true;
        self.search_revoked = false;
        if self.search_blocked.as_ref().is_some_and(|blocked| {
            blocked.frame() != &frame
                || (matches!(blocked, SearchBlock::LocalDrag(_)) && !cx.has_active_drag())
        }) {
            self.search_blocked = None;
        }
        if frame.scope == SearchScope::Covered {
            self.search_pending = None;
            self.search_task = None;
            self.search_blocked = None;
            return;
        }
        let composing = self.search.read(cx).is_composing();
        if composing != self.search_composing {
            let text = self.search.read(cx).value().to_string();
            let ticket = bridge.borrow_mut().edit(&frame, &text, composing, now);
            self.search_composing = composing;
            if !composing {
                self.search_pending = ticket;
                self.search_blocked = None;
            }
        }
        let value = bridge.borrow().editor_value(&frame);
        if !composing
            && (projection_changed || self.search_resync)
            && let Some(value) = value
            && self.search.read(cx).value() != value
        {
            self.search
                .update(cx, |field, cx| field.set_value(value, w, cx));
        }
        if !composing {
            self.search_resync = false;
        }
        self.arm_search(&frame, w, cx);
    }
    fn arm_search(&mut self, frame: &SearchFrame, w: &mut Window, cx: &mut Context<Self>) {
        let Some(bridge) = self.search_bridge.as_ref() else {
            return;
        };
        let eligible = frame.scope == SearchScope::Root
            && !cx.has_active_drag()
            && !self.search.read(cx).is_composing()
            && self
                .search_blocked
                .as_ref()
                .is_none_or(|blocked| blocked.frame() != frame);
        let deadline = eligible
            .then(|| {
                self.search_pending.and_then(|ticket| {
                    bridge
                        .borrow()
                        .deadline(frame, ticket)
                        .map(|deadline| (ticket, deadline))
                })
            })
            .flatten();
        let Some((ticket, deadline)) = deadline else {
            self.search_task = None;
            return;
        };
        if self
            .search_task
            .as_ref()
            .is_some_and(|(old, at, _)| *old == ticket && *at == deadline)
        {
            return;
        }
        let now = cx.background_executor().now();
        let timer = cx
            .background_executor()
            .timer(deadline.saturating_duration_since(now));
        self.search_task = Some((
            ticket,
            deadline,
            cx.spawn_in(w, async move |weak, cx| {
                timer.await;
                let _ = weak.update_in(cx, |view, w, cx| {
                    if view
                        .search_task
                        .as_ref()
                        .is_some_and(|(active, at, _)| *active == ticket && *at == deadline)
                    {
                        view.search_task = None;
                        view.apply_search(ticket, false, w, cx);
                    }
                });
            }),
        ));
    }
    fn on_search(&mut self, event: &InputEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(bridge) = self.search_bridge.clone() else {
            return;
        };
        let Some(frame) = self.current_search_frame(w) else {
            return;
        };
        if frame.scope == SearchScope::Covered
            || !self.search_active
            || self.search_observed.as_ref() != Some(&frame)
        {
            return;
        }
        let now = cx.background_executor().now();
        let state = self.search.read(cx);
        let composing = state.is_composing();
        let value = state.value().to_string();
        let focused = state.focus_handle(cx).is_focused(w);
        if !composing && self.search_composing && !matches!(event, InputEvent::Change) {
            self.search_pending = bridge.borrow_mut().edit(&frame, &value, false, now);
            self.search_composing = false;
            self.search_blocked = None;
        }
        match event {
            InputEvent::Change => {
                // Programmatic model echo is not a new user edit. Match the
                // exact current owner's value, never an older snapshot.
                if !composing
                    && bridge.borrow().editor_value(&frame).as_deref() == Some(value.as_str())
                {
                    if self.search_pending.is_some()
                        && self.search_blocked.as_ref().is_some_and(|blocked| {
                            blocked.frame() == &frame
                                && matches!(
                                    blocked,
                                    SearchBlock::LocalDrag(_) | SearchBlock::Input(_)
                                )
                        })
                        && !cx.has_active_drag()
                    {
                        self.search_blocked = None;
                        self.arm_search(&frame, w, cx);
                    }
                    return;
                }
                let ticket = bridge.borrow_mut().edit(&frame, &value, composing, now);
                self.search_composing = composing;
                if composing {
                    self.search_task = None;
                } else {
                    self.search_pending = ticket;
                    self.search_blocked = None;
                    self.arm_search(&frame, w, cx);
                }
            }
            InputEvent::PressEnter {
                secondary: false,
                shift: false,
            } if !composing && focused => {
                if let Some(ticket) = self.search_pending {
                    self.search_task = None;
                    self.apply_search(ticket, true, w, cx);
                } else if self.search_results_current(w, cx) {
                    let m = self.metrics(w);
                    if let Some(row) = self
                        .snapshot
                        .selected
                        .as_ref()
                        .and_then(|id| self.snapshot.page_rows(&m).iter().find(|r| &r.id == id))
                    {
                        let operation = if row.is_folder() {
                            Op::OpenFolder(row.id.clone())
                        } else {
                            Op::Launch(row.id.clone())
                        };
                        (self.dispatch)(
                            Intent {
                                pin: frame.pin,
                                operation,
                            },
                            cx,
                        );
                    }
                }
                // A query flush never chains into activation. A subsequent
                // explicit Enter requires the separately presented result frame.
            }
            _ => {}
        }
        cx.notify();
    }
    fn apply_search(
        &mut self,
        ticket: SearchTicket,
        flush: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bridge) = self.search_bridge.clone() else {
            return;
        };
        let Some(frame) = self.current_search_frame(w) else {
            return;
        };
        if self.search_pending != Some(ticket)
            || !self.search_active
            || self.search_observed.as_ref() != Some(&frame)
        {
            return;
        }
        // A local drag or input mismatch must not downgrade a prior owner
        // wait on the same frame. Explicit committed edits or a fresh frame
        // supersede that wait; a drag release alone does not.
        let owner_waiting = matches!(
            self.search_blocked.as_ref(),
            Some(SearchBlock::OwnerWaiting(waiting)) if waiting == &frame
        );
        if frame.scope != SearchScope::Root || self.search.read(cx).is_composing() {
            if !owner_waiting {
                self.search_blocked = Some(SearchBlock::Input(frame));
            }
            return;
        }
        if cx.has_active_drag() {
            // GPUI can start a local drag before the owner accepts a ticket.
            // A rejected drag can end without any newer host projection.
            // Only this transient local block may rearm on the same frame.
            if !owner_waiting {
                self.search_blocked = Some(SearchBlock::LocalDrag(frame));
            }
            return;
        }
        let Some(text) = bridge.borrow().editor_value(&frame) else {
            return;
        };
        if text != self.search.read(cx).value().as_str() {
            // A newer input change may still be queued in the same event
            // loop. Never commit an older draft or overwrite that editor.
            if !owner_waiting {
                self.search_blocked = Some(SearchBlock::Input(frame));
            }
            return;
        }
        let now = cx.background_executor().now();
        match bridge.borrow_mut().apply(&frame, ticket, now, flush, cx) {
            SearchOutcome::Waiting => self.search_blocked = Some(SearchBlock::OwnerWaiting(frame)),
            SearchOutcome::Changed => {
                self.search_expected_query = Some(super::model::normalize_query(&text).into());
                self.search_pending = None;
                self.search_blocked = None;
                self.search_active = false;
            }
            SearchOutcome::Unchanged => {
                self.search_pending = None;
                self.search_blocked = None;
                self.search_resync = true;
            }
            SearchOutcome::Stale => {
                self.search_pending = None;
                self.search_blocked = None;
                self.search_active = false;
                self.search_revoked = true;
            }
        }
        cx.notify();
    }
    fn choose_search_category(
        &mut self,
        key: &str,
        pin: ViewPin,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bridge) = self.search_bridge.clone() else {
            (self.dispatch)(
                Intent {
                    pin,
                    operation: Op::Category(key.into()),
                },
                cx,
            );
            return;
        };
        let Some(frame) = self.current_search_frame(w) else {
            return;
        };
        if frame.pin != pin
            || frame.scope != SearchScope::Root
            || cx.has_active_drag()
            || !self.search_active
            || self.search_observed.as_ref() != Some(&frame)
        {
            return;
        }
        let now = cx.background_executor().now();
        let result = bridge.borrow_mut().category(&frame, key, now, cx);
        if matches!(result, SearchOutcome::Changed | SearchOutcome::Unchanged) {
            if result == SearchOutcome::Changed {
                self.search_expected_query = Some(String::new());
                self.search_active = false;
                self.search_revoked = true; // explicit choice retires old input/IME on next projection
            } else {
                // Explicit category selection supersedes pending text even
                // when the category already is current. Detach its old IME
                // instead of allowing a delayed commit into the new choice.
                let (input, field, subscription) = search_entities(&frame.query, w, cx);
                self.search = input;
                self.search_frame = field;
                self._search_subscription = subscription;
                self.search_composing = false;
            }
            self.search_pending = None;
            self.search_task = None;
            self.search_blocked = None;
            self.search_resync = true;
        }
        cx.notify();
    }
}
impl LauncherView {
    fn rename_geometry(
        &self,
        p: &RenamePresentation,
        m: &Metrics,
        w: &Window,
        cx: &App,
    ) -> Option<RenameGeometry> {
        let s = &self.snapshot;
        if !s.catalog_ready
            || s.menu.is_some()
            || p.pin() != s.pin
            || !s.query.is_empty()
            || s.category != super::model::ALL
        {
            return None;
        }
        let (folder, row) = s.folder_projection()?;
        if folder.id != p.folder() || row.name != p.original() {
            return None;
        }
        let g = folder_geometry(m, row.children.len(), w, cx);
        if g.title.w <= 0.
            || g.title.h <= 0.
            || g.title.right() <= 0.
            || g.title.x >= f64::from(m.width)
            || g.title.bottom() <= 0.
            || g.title.y >= f64::from(m.height)
        {
            return None;
        }
        let page = folder.page.min(g.pages.saturating_sub(1));
        let start = page.saturating_mul(g.capacity);
        let visible: Vec<_> = row
            .children
            .iter()
            .skip(start)
            .take(g.capacity)
            .enumerate()
            .filter_map(|(i, child)| {
                let slot = g.cell(m, i, 0.);
                (slot.right() > 0.
                    && slot.x < f64::from(m.width)
                    && slot.bottom() > 0.
                    && slot.y < f64::from(m.height))
                .then_some(child.id.clone())
            })
            .collect();
        if visible != p.visible() {
            return None;
        }
        Some(RenameGeometry {
            width: m.width,
            height: m.height,
            title: g.title,
            panel: g.panel,
            page,
            capacity: g.capacity,
        })
    }
    fn rename_valid(&self, p: &RenamePresentation, m: &Metrics, w: &Window, cx: &App) -> bool {
        self.rename_modal
            .as_ref()
            .is_some_and(|modal| !modal.retired && &modal.presentation == p)
            && self.rename_field.as_ref().is_some_and(|field| {
                &field.presentation == p
                    && self.rename_geometry(p, m, w, cx) == Some(field.geometry)
            })
    }
    fn retire_rename(&mut self) {
        if let Some(modal) = self.rename_modal.as_mut() {
            modal.retired = true;
        }
        self.rename_field = None;
    }
    fn sync_rename(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(presentation) = self.snapshot.rename.clone() else {
            self.rename_modal = None;
            self.rename_field = None;
            return;
        };
        if self
            .rename_modal
            .as_ref()
            .is_none_or(|modal| modal.presentation != presentation)
        {
            let fresh = self
                .rename_high
                .is_none_or(|high| presentation.ticket() > high);
            if fresh {
                self.rename_high = Some(presentation.ticket());
            }
            self.rename_field = None;
            self.rename_modal = Some(RenameModal {
                presentation: presentation.clone(),
                submitted: Rc::new(Cell::new(false)),
                retired: !fresh,
            });
        }
        let Some(modal) = self.rename_modal.as_ref() else {
            return;
        };
        if modal.retired {
            return;
        }
        let m = self.metrics(w);
        let Some(geometry) = self.rename_geometry(&presentation, &m, w, cx) else {
            self.retire_rename();
            return;
        };
        if let Some(field) = self.rename_field.as_ref() {
            if field.presentation != presentation || field.geometry != geometry {
                self.retire_rename();
            }
            return;
        }
        let submitted = modal.submitted.clone();
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .default_value(presentation.original().to_owned())
                .validate(|s, _| rename::valid_name(s))
        });
        let frame = cx.new(|cx| {
            FieldFrame::input(&input, "Folder name", cx).font_size(px(folder::name_font(&m) as f32))
        });
        let subscription = cx.subscribe_in(&input, w, |view, field, event: &InputEvent, w, cx| {
            let Some(draft) = view.rename_field.as_ref() else {
                return;
            };
            if draft.input.entity_id() != field.entity_id()
                || view.snapshot.rename.as_ref() != Some(&draft.presentation)
                || !view.rename_valid(&draft.presentation, &view.metrics(w), w, cx)
            {
                return;
            }
            if matches!(
                event,
                InputEvent::PressEnter {
                    secondary: false,
                    shift: false
                }
            ) && field.read(cx).focus_handle(cx).is_focused(w)
                && !field.read(cx).is_composing()
                && !cx.has_active_drag()
            {
                let name = field.read(cx).value().to_string();
                if rename::valid_name(&name) && !draft.submitted.replace(true) {
                    let p = &draft.presentation;
                    (view.dispatch)(
                        Intent {
                            pin: view.snapshot.pin,
                            operation: Op::RenameApply {
                                ticket: p.ticket(),
                                opened: p.pin(),
                                folder: p.folder().into(),
                                name,
                            },
                        },
                        cx,
                    );
                }
            }
            cx.notify();
        });
        self.rename_field = Some(RenameField {
            presentation,
            geometry,
            input,
            frame,
            submitted,
            _subscription: subscription,
        });
    }
}
fn display_leaf_icon(
    generation: u64,
    icons: Option<&DisplayIcons>,
    row: &Row,
    size: i32,
    w: &mut Window,
    cx: &App,
) -> gpui::AnyElement {
    let icon = icons.and_then(|icons| icons.launcher(generation, &row.id, &row.icon));
    application_icons::element(icon, generation, size.max(1) as u32, "info", w, cx)
}
fn leaf_icon(s: &Snapshot, row: &Row, size: i32, w: &mut Window, cx: &App) -> gpui::AnyElement {
    display_leaf_icon(s.pin.catalog, s.icons.as_deref(), row, size, w, cx)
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
    display_row_icon(s.pin.catalog, s.icons.as_deref(), row, size, w, cx)
}
fn display_row_icon(
    generation: u64,
    icons: Option<&DisplayIcons>,
    row: &Row,
    size: i32,
    w: &mut Window,
    cx: &App,
) -> gpui::AnyElement {
    if !row.is_folder() {
        return display_leaf_icon(generation, icons, row, size, w, cx);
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
            plate = plate.child(place(div(), box_rect(slot)).child(display_leaf_icon(
                generation,
                icons,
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
fn menu_position(pos: gpui::Point<gpui::Pixels>) -> Option<(i32, i32)> {
    let x = f32::from(pos.x);
    let y = f32::from(pos.y);
    (x.is_finite() && y.is_finite() && (0. ..=32768.).contains(&x) && (0. ..=32768.).contains(&y))
        .then_some((x as i32, y as i32))
}
fn menu_target_visible(
    s: &Snapshot,
    m: &Metrics,
    w: &Window,
    cx: &App,
    target: &MenuTarget,
) -> bool {
    if !s.catalog_ready {
        return false;
    }
    match target {
        MenuTarget::Categories => {
            s.folder.is_none() && matches!(s.style, Style::Classic) && categories_control_visible(m)
        }
        MenuTarget::Item {
            scope: MenuScope::Root,
            id,
        } => s.folder.is_none() && s.page_rows(m).iter().any(|r| &r.id == id),
        MenuTarget::Item {
            scope: MenuScope::Folder(parent),
            id,
        } => {
            let Some((f, row)) = s.folder_projection() else {
                return false;
            };
            if &f.id != parent {
                return false;
            }
            let g = folder_geometry(m, row.children.len(), w, cx);
            let start = f
                .page
                .min(g.pages.saturating_sub(1))
                .saturating_mul(g.capacity);
            row.children
                .iter()
                .skip(start)
                .take(g.capacity)
                .enumerate()
                .any(|(i, r)| {
                    let slot = g.cell(m, i, 0.);
                    &r.id == id
                        && slot.right() > 0.
                        && slot.x < f64::from(m.width)
                        && slot.bottom() > 0.
                        && slot.y < f64::from(m.height)
                })
        }
    }
}
// The existing modal background's original inert Launcher grid. This paint
// owns no view pin, dispatcher, pointer region, focus or native receipt.
fn inert_grid(
    rows: &[Row],
    generation: u64,
    icons: Option<&DisplayIcons>,
    m: &Metrics,
    w: &mut Window,
    cx: &App,
) -> Div {
    let theme = Theme::current(cx);
    let mut root = div()
        .size_full()
        .relative()
        .overflow_hidden()
        .bg(gpui::Rgba::from(theme.background));
    for (i, row) in rows.iter().enumerate() {
        root = root.child(
            place(div(), m.cell_rect(i))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(m.cell_spacing.max(0) as f32))
                .child(display_row_icon(generation, icons, row, m.icon_size, w, cx))
                .child(label(&row.name, w, cx)),
        );
    }
    root
}

/// The ordinary preview paints only the existing source inert grid. Caller
/// supplies the current shared catalogue and its accepted Launcher model;
/// no ViewPin, fake presented frame, LaunchRequest, or action callback.
pub(crate) fn preview_grid(
    catalogue: &crate::application_catalog::Snapshot,
    model: &Model,
    m: &Metrics,
    w: &mut Window,
    cx: &App,
) -> (Div, usize, usize) {
    let rows = model.visible_rows();
    let count = rows.len();
    let shown = count.min(m.page_count.max(1) as usize);
    let icons = catalogue.display_icons();
    let root = inert_grid(
        &rows[..shown],
        catalogue.generation(),
        Some(&icons),
        m,
        w,
        cx,
    );
    (root, shown, count)
}

impl LauncherView {
    fn inert_root(&self, m: &Metrics, w: &mut Window, cx: &App) -> Div {
        let s = &self.snapshot;
        inert_grid(s.page_rows(m), s.pin.catalog, s.icons.as_deref(), m, w, cx)
    }
    fn render_menu(&self, m: &Metrics, w: &mut Window, cx: &App) -> Div {
        let s = &self.snapshot;
        let root = if s.folder.is_some() {
            self.render_folder(m, w, cx, false, None)
        } else {
            self.inert_root(m, w, cx)
        };
        let Some(menu) = s.menu.as_ref() else {
            return root;
        };
        let p = &menu.presentation;
        let pin = s.pin;
        let ticket = p.ticket();
        let opened = p.pin();
        let valid = p.pin() == pin && menu_target_visible(s, m, w, cx, p.target());
        let emit = self.dispatch.clone();
        let backdrop = div()
            .id("launcher-menu-dismiss")
            .absolute()
            .size_full()
            .occlude()
            .on_click(move |_, _, cx| {
                emit(
                    Intent {
                        pin,
                        operation: Op::DismissMenu { ticket, opened },
                    },
                    cx,
                )
            });
        let count = if valid { p.items().len().max(1) } else { 1 };
        let mw = 220.min(m.width.saturating_sub(12)).max(1);
        let mh = (count
            .saturating_mul(30)
            .saturating_add(12)
            .min(i32::MAX as usize) as i32)
            .min(m.height.saturating_sub(12))
            .max(1);
        let left = (m.width - mw).clamp(0, 6);
        let top = (m.height - mh).clamp(0, 6);
        let right = (m.width - mw - 6).max(left);
        let bottom = (m.height - mh - 6).max(top);
        let x = menu.anchor.0.clamp(left, right);
        let y = menu.anchor.1.clamp(top, bottom);
        let theme = Theme::current(cx);
        let mut body = place(div(), Rect::new(x, y, mw, mh))
            .id("launcher-menu-body")
            .occlude()
            .overflow_y_scroll()
            .rounded(px(theme.medium_radius as f32))
            .bg(gpui::Rgba::from(theme.second_background))
            .p(px(6.))
            .debug_selector(|| "launcher-menu-body".into());
        if valid {
            for (index, item) in p.items().iter().enumerate() {
                let action = item.action.clone();
                // The original Category names are display labels; only the
                // existing typed action carries its exact canonical ID.
                let title = match &action {
                    MenuAction::Category(id) => category_label(id),
                    _ => clip(&item.label, 4096).to_string(),
                };
                let emit = self.dispatch.clone();
                body = body.child(
                    div()
                        .debug_selector(move || format!("launcher-menu-choice-{index}"))
                        .child(
                            controls::button(format!("launcher-menu-choice-{index}"), title, w, cx)
                                .w_full()
                                .h(px(30.))
                                .on_click(move |_, _, cx| {
                                    emit(
                                        Intent {
                                            pin,
                                            operation: Op::MenuChoice {
                                                ticket,
                                                action: action.clone(),
                                            },
                                        },
                                        cx,
                                    )
                                }),
                        ),
                );
            }
        } else {
            body = body.child(label("Menu unavailable", w, cx));
        }
        let emit = self.dispatch.clone();
        root.on_key_down(move |e, _, cx| {
            if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() && !e.is_held {
                cx.stop_propagation();
                emit(
                    Intent {
                        pin,
                        operation: Op::DismissMenu { ticket, opened },
                    },
                    cx,
                );
            }
        })
        .child(
            div()
                .absolute()
                .size_full()
                .occlude()
                .child(backdrop)
                .child(body),
        )
    }
}
impl LauncherView {
    fn render_folder(
        &self,
        m: &Metrics,
        window: &mut Window,
        cx: &App,
        interactive: bool,
        blank: Option<&Rc<BlankPaint>>,
    ) -> Div {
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
                if interactive {
                    emit(
                        Intent {
                            pin,
                            operation: Op::CloseFolder(folder_id.clone()),
                        },
                        cx,
                    );
                }
            });
        let mut overlay = div().absolute().size_full().occlude().child(backdrop);
        let emit = self.dispatch.clone();
        let folder_id = request.id.clone();
        // A stock focused leaf button owns Enter; do not synthesize a second
        // launch in the bubbling folder key handler. Host-native navigation
        // still needs the current focused-frame/input receipt.
        overlay = overlay.on_key_down(move |event, _, cx| {
            if interactive
                && event.keystroke.key == "escape"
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
        let drag_bridge = self
            .drag_bridge
            .as_ref()
            .filter(|_| interactive && s.query.is_empty() && s.category == super::model::ALL);
        let painted = blank.map_or_else(PaintGrid::default, |paint| paint.tiles.clone());
        let grid_rect = BoxF::new(
            g.grid.x - g.panel.x,
            g.grid.y - g.panel.y,
            g.grid.w,
            g.grid.h,
        );
        let mut panel = place(div(), box_rect(g.panel))
            .id("launcher-folder-panel")
            .occlude()
            .overflow_hidden()
            .rounded(px((f64::from(m.icon_size) * 0.3).round() as f32))
            .bg(gpui::Rgba::from(theme.second_background))
            .debug_selector(|| "launcher-folder-panel".into());
        if let Some(paint) = blank {
            panel = panel.child(blank_zone(paint.clone(), BlankZone::FolderPanel));
        }
        if drag_bridge.is_some() {
            panel =
                panel.child(place(div(), box_rect(grid_rect)).child(grid_marker(painted.clone())));
        }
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
            let drag_index = {
                let mut p = painted.borrow_mut();
                let i = p.tiles.len();
                p.tiles.push(PaintedTile {
                    id: app.clone(),
                    slot: None,
                    icon: None,
                });
                i
            };
            let icon_id = child.id.clone();
            let mut icon = div()
                .relative()
                .size(px(m.icon_size.max(1) as f32))
                .debug_selector(move || format!("launcher-drag-icon-{icon_id}"))
                .child(leaf_icon(s, child, m.icon_size, window, cx));
            if drag_bridge.is_some() {
                icon = icon.child(icon_marker(painted.clone(), drag_index));
            }
            let menu_target = MenuTarget::Item {
                scope: MenuScope::Folder(f.id.clone()),
                id: app.clone(),
            };
            let menu_emit = self.dispatch.clone();
            let tile = controls::Button::new(format!("launcher-folder-tile-{app}"))
                .disabled(!interactive)
                .on_mouse_up(MouseButton::Right, move |e, _, cx| {
                    if interactive && let Some(anchor) = menu_position(e.position) {
                        cx.stop_propagation();
                        menu_emit(
                            Intent {
                                pin,
                                operation: Op::RequestMenu {
                                    target: menu_target.clone(),
                                    anchor,
                                },
                            },
                            cx,
                        );
                    }
                })
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(m.cell_spacing.max(0) as f32))
                .accessibility_label(child.name.clone())
                .aria_selected(f.selected.as_ref() == Some(&app))
                .child(icon)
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
            let tile = arm_tile_drag(
                tile,
                drag_bridge,
                painted.clone(),
                DragPayload {
                    pin,
                    scope: MenuScope::Folder(f.id.clone()),
                    id: child.id.clone(),
                    leaf: true,
                    ticket: Rc::new(Cell::new(None)),
                },
                child.name.clone(),
            );
            let mut wrapper = place(div(), box_rect(rect))
                .debug_selector(move || format!("launcher-folder-leaf-{id}"))
                .child(tile);
            if drag_bridge.is_some() || blank.is_some() {
                wrapper = wrapper.child(slot_marker(painted.clone(), drag_index));
            }
            panel = panel.child(wrapper);
        }
        let folder_id = f.id.clone();
        let rename_emit = self.dispatch.clone();
        let title_can_rename = interactive && s.query.is_empty() && s.category == super::model::ALL;
        let mut title = place(div(), box_rect(g.title))
            .id("launcher-folder-title")
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .debug_selector(|| "launcher-folder-title".into())
            .child({
                let mut title = Label::new(clip(&row.name, 512));
                title.set_font_size(f64::from(folder::name_font(m)));
                title.element(window, cx)
            })
            .on_click(move |_, _, cx| {
                if title_can_rename && !cx.has_active_drag() {
                    rename_emit(
                        Intent {
                            pin,
                            operation: Op::RequestRename(folder_id.clone()),
                        },
                        cx,
                    );
                }
            });
        if let Some(paint) = blank {
            title = title.child(blank_zone(paint.clone(), BlankZone::FolderTitle));
        }
        overlay = overlay.child(panel).child(title);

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
                // The indicator's actual hit area must not also click the
                // full-window folder-dismiss backdrop beneath it.
                let mut dot = place(div(), box_rect(hit)).occlude().child(
                    controls::Button::new(format!("launcher-folder-page-{index}"))
                        .disabled(!interactive)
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
                );
                if let Some(paint) = blank {
                    let index = {
                        let mut dots = paint.folder_dots.borrow_mut();
                        let index = dots.len();
                        dots.push(None);
                        index
                    };
                    dot = dot.child(blank_zone(paint.clone(), BlankZone::FolderDot(index)));
                }
                overlay = overlay.child(dot);
            }
        }
        bind_drag_grid(
            root.child(overlay),
            drag_bridge,
            pin,
            MenuScope::Folder(f.id.clone()),
            painted,
        )
    }
}
impl LauncherView {
    fn render_rename(&self, m: &Metrics, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let root = if s.folder.is_some() {
            self.render_folder(m, w, cx, false, None)
        } else {
            self.inert_root(m, w, cx)
        };
        let Some(p) = s.rename.as_ref() else {
            return root;
        };
        let pin = s.pin;
        let ticket = p.ticket();
        let opened = p.pin();
        let draft = self
            .rename_field
            .as_ref()
            .filter(|d| &d.presentation == p && self.rename_valid(p, m, w, cx));
        let theme = Theme::current(cx);
        let title = s
            .folder_projection()
            .map(|(_, row)| folder_geometry(m, row.children.len(), w, cx).title);
        // The stock control's fractional width hint can round below the
        // actual label's elision boundary. Reserve two logical pixels for
        // rounding only here; retain the original constrained layout when
        // the available window cannot contain both action buttons.
        let measured = |text| {
            lawn_toolkit::ui::button::size_for_label(Label::new(text).size_hint(w, cx), theme)
                .width
                .ceil() as f32
                + 2.
        };
        let cancel_width = measured("Cancel");
        let apply_width = measured("Apply");
        let required = 12.
            + cancel_width
            + if draft.is_some() {
                4. + apply_width
            } else {
                0.
            };
        let width = title
            .map_or(320, |r| r.w.round() as i32)
            .max(160)
            .max(required.ceil() as i32)
            .min(m.width.saturating_sub(12).max(1));
        let fit_actions = width as f32 >= required;
        let height = 84.min(m.height.max(1));
        let x = ((m.width - width) / 2).max(0);
        let y = title
            .map_or((m.height - height) / 2, |r| r.y.round() as i32)
            .clamp(0, (m.height - height).max(0));
        let mut body = place(div(), Rect::new(x, y, width, height))
            .id("launcher-rename-panel")
            .occlude()
            .overflow_hidden()
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .rounded(px(theme.medium_radius as f32))
            .bg(gpui::Rgba::from(theme.second_background));
        let mut actions = div().flex().items_center().justify_end().gap(px(4.));
        let submitted = self
            .rename_modal
            .as_ref()
            .filter(|modal| &modal.presentation == p)
            .map_or_else(
                || Rc::new(Cell::new(false)),
                |modal| modal.submitted.clone(),
            );
        if let Some(draft) = draft {
            body = body.child(
                div()
                    .debug_selector(|| "launcher-rename-input".into())
                    .child(draft.frame.clone()),
            );
            let current = draft.input.read(cx);
            let disabled = current.is_composing()
                || !rename::valid_name(current.value().as_str())
                || submitted.get();
            actions = actions.child(
                div()
                    .debug_selector(|| "launcher-rename-apply".into())
                    .when(fit_actions, |d| d.flex_none())
                    .child(
                        controls::button_with_state(
                            "launcher-rename-apply",
                            "Apply",
                            disabled,
                            w,
                            cx,
                        )
                        .when(fit_actions, |b| b.w(px(apply_width)))
                        .on_click(cx.listener(move |view, _, w, cx| {
                            let Some(draft) = view.rename_field.as_ref() else {
                                return;
                            };
                            if cx.has_active_drag()
                                || view.snapshot.pin != pin
                                || draft.presentation.ticket() != ticket
                                || draft.presentation.pin() != opened
                                || view.snapshot.rename.as_ref() != Some(&draft.presentation)
                                || !view.rename_valid(&draft.presentation, &view.metrics(w), w, cx)
                            {
                                return;
                            }
                            let state = draft.input.read(cx);
                            let name = state.value().to_string();
                            if state.is_composing()
                                || !rename::valid_name(&name)
                                || draft.submitted.replace(true)
                            {
                                return;
                            }
                            let folder = draft.presentation.folder().to_owned();
                            cx.notify();
                            (view.dispatch)(
                                Intent {
                                    pin,
                                    operation: Op::RenameApply {
                                        ticket,
                                        opened,
                                        folder,
                                        name,
                                    },
                                },
                                cx,
                            );
                        })),
                    ),
            );
        } else {
            body = body.child(label("Rename unavailable", w, cx));
        }
        let current_submit = submitted.clone();
        actions = actions.child(
            div()
                .debug_selector(|| "launcher-rename-cancel".into())
                .when(fit_actions, |d| d.flex_none())
                .child(
                    controls::button_with_state(
                        "launcher-rename-cancel",
                        "Cancel",
                        submitted.get(),
                        w,
                        cx,
                    )
                    .when(fit_actions, |b| b.w(px(cancel_width)))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if view.snapshot.pin != pin
                            || view
                                .snapshot
                                .rename
                                .as_ref()
                                .is_none_or(|p| p.ticket() != ticket || p.pin() != opened)
                            || current_submit.replace(true)
                        {
                            return;
                        }
                        cx.notify();
                        (view.dispatch)(
                            Intent {
                                pin,
                                operation: Op::RenameCancel { ticket, opened },
                            },
                            cx,
                        );
                    })),
                ),
        );
        // Explicit pointer Cancel may discard a draft. Escape first belongs
        // to native IME when it is composing; blur never implicitly commits.
        root.track_focus(&self.focus)
            .on_key_down(cx.listener(move |view, event: &gpui::KeyDownEvent, _, cx| {
                if view.snapshot.pin != pin
                    || view
                        .snapshot
                        .rename
                        .as_ref()
                        .is_none_or(|p| p.ticket() != ticket || p.pin() != opened)
                {
                    return;
                }
                if event.keystroke.key == "escape"
                    && !event.is_held
                    && !event.keystroke.modifiers.modified()
                    && view
                        .rename_field
                        .as_ref()
                        .is_none_or(|d| !d.input.read(cx).is_composing())
                    && !submitted.replace(true)
                {
                    cx.stop_propagation();
                    cx.notify();
                    (view.dispatch)(
                        Intent {
                            pin,
                            operation: Op::RenameCancel { ticket, opened },
                        },
                        cx,
                    );
                }
            }))
            .child(div().absolute().size_full().occlude())
            .child(body.child(actions))
    }
}
impl LauncherView {
    fn wheel_frame(&self, m: &Metrics, w: &Window, cx: &App) -> Option<WheelFrame> {
        let s = &self.snapshot;
        if !s.catalog_ready || s.menu.is_some() || s.rename.is_some() {
            return None;
        }
        if s.folder.is_some() {
            let (f, row) = s.folder_projection()?;
            let g = folder_geometry(m, row.children.len(), w, cx);
            return Some(WheelFrame {
                pin: s.pin,
                scope: MenuScope::Folder(f.id.clone()),
                width: g.panel.w,
                pages: g.pages,
                page: f.page.min(g.pages.saturating_sub(1)),
            });
        }
        let pages = pages_for(s.rows.len(), m.page_count.max(1) as usize);
        if pages == 0 {
            return None;
        }
        Some(WheelFrame {
            pin: s.pin,
            scope: MenuScope::Root,
            width: f64::from(m.width),
            pages,
            page: s.page.min(pages - 1),
        })
    }
    fn exact_visible_selection(
        &self,
        m: &Metrics,
        w: &Window,
        cx: &App,
        scope: &MenuScope,
    ) -> Option<String> {
        let s = &self.snapshot;
        match scope {
            MenuScope::Root => s
                .selected
                .as_ref()
                .filter(|id| {
                    s.page_rows(m).iter().enumerate().any(|(i, row)| {
                        let r = m.cell_rect(i);
                        &row.id == *id
                            && r.x + r.w > 0
                            && r.x < m.width
                            && r.y + r.h > 0
                            && r.y < m.height
                    })
                })
                .cloned(),
            MenuScope::Folder(parent) => {
                let (f, row) = s.folder_projection()?;
                if &f.id != parent {
                    return None;
                }
                let g = folder_geometry(m, row.children.len(), w, cx);
                let start = f
                    .page
                    .min(g.pages.saturating_sub(1))
                    .saturating_mul(g.capacity);
                f.selected
                    .as_ref()
                    .filter(|id| {
                        row.children
                            .iter()
                            .skip(start)
                            .take(g.capacity)
                            .enumerate()
                            .any(|(i, row)| {
                                let slot = g.cell(m, i, 0.);
                                &row.id == *id
                                    && slot.right() > 0.
                                    && slot.x < f64::from(m.width)
                                    && slot.bottom() > 0.
                                    && slot.y < f64::from(m.height)
                            })
                    })
                    .cloned()
            }
        }
    }
    fn prepare_root_search_key(
        &self,
        wheel: Option<&WheelFrame>,
        w: &Window,
        cx: &App,
    ) -> Option<RootSearchKey> {
        let frame = self.current_search_frame(w)?;
        let pin = frame.pin;
        let metrics = self.metrics(w);
        if frame.scope != SearchScope::Root
            || pin.context.authority == 0
            || pin.context.session == 0
            || pin.context.output == 0
            || pin.context_revision == 0
            || pin.catalog == 0
            || pin.frame == 0
            || self.wheel.has_pending()
            || self.blank_press.is_some()
            || cx.has_active_drag()
            || self.search.read(cx).is_composing()
            || self.search_pending.is_some()
            || !self.search_results_current(w, cx)
            || super::model::normalize_query(self.search.read(cx).value().as_str()) != frame.query
            || self.wheel_frame(&metrics, w, cx).as_ref() != wheel
            || wheel.is_some_and(|frame| !self.wheel.matches_current(frame))
        {
            return None;
        }
        Some(RootSearchKey {
            frame,
            metrics,
            wheel: wheel.cloned(),
            editor: self.search.entity_id(),
        })
    }

    fn type_to_search(
        &mut self,
        expected: &Rc<RootSearchKey>,
        event: &gpui::KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(text) = printable_search_key(event) else {
            return false;
        };
        if !self
            .root_search_key
            .as_ref()
            .is_some_and(|current| Rc::ptr_eq(current, expected))
            || !self.focus.is_focused(w)
            || self.search.read(cx).focus_handle(cx).is_focused(w)
        {
            return false;
        }
        let Some(current) = self.prepare_root_search_key(expected.wheel.as_ref(), w, cx) else {
            return false;
        };
        if current.frame != expected.frame
            || current.metrics != expected.metrics
            || current.wheel != expected.wheel
            || current.editor != expected.editor
        {
            return false;
        }
        let mut value = self.search.read(cx).value().to_string();
        if value
            .len()
            .checked_add(text.len())
            .is_none_or(|len| len > 4096)
        {
            return false;
        }
        value.push_str(text);
        // A real local root key owns this first edit. Further native input
        // goes to the now-focused stock editor and its existing subscription;
        // do not issue a second Search intent or activate a result here.
        self.root_search_key = None;
        cx.stop_propagation();
        self.search
            .update(cx, |field, cx| field.replace_all(value, w, cx));
        w.focus(&self.search.read(cx).focus_handle(cx), cx);
        cx.notify();
        true
    }

    fn bind_navigation(
        &mut self,
        root: Div,
        frame: Option<WheelFrame>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let pin = self.snapshot.pin;
        let scope = self
            .snapshot
            .folder
            .as_ref()
            .map_or(MenuScope::Root, |f| MenuScope::Folder(f.id.clone()));
        let key_frame = frame.clone();
        let key_scope = scope.clone();
        let key_search = self
            .prepare_root_search_key(frame.as_ref(), window, cx)
            .map(Rc::new);
        self.root_search_key = key_search.clone();
        let selected = self.exact_visible_selection(&self.metrics(window), window, cx, &scope);
        let root = root.track_focus(&self.focus).on_key_down(cx.listener(
            move |view, event: &gpui::KeyDownEvent, w, cx| {
                if view.snapshot.pin != pin
                    || view.snapshot.menu.is_some()
                    || view.snapshot.rename.is_some()
                    || cx.has_active_drag()
                    || view.search.read(cx).is_composing()
                {
                    return;
                }
                let current_scope = view
                    .snapshot
                    .folder
                    .as_ref()
                    .map_or(MenuScope::Root, |f| MenuScope::Folder(f.id.clone()));
                if current_scope != key_scope {
                    return;
                }
                if let Some(expected) = key_search.as_ref()
                    && view.type_to_search(expected, event, w, cx)
                {
                    return;
                }
                // Existing navigation/escape stays unmodified-only. The
                // first printable search key above may use Shift.
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let key = event.keystroke.key.as_str();
                if key == "escape" && !event.is_held {
                    let operation = match &key_scope {
                        MenuScope::Root => Op::DismissLauncher,
                        MenuScope::Folder(id) => Op::CloseFolder(id.clone()),
                    };
                    cx.stop_propagation();
                    (view.dispatch)(Intent { pin, operation }, cx);
                    return;
                }
                if key_scope == MenuScope::Root && !view.search_results_current(w, cx) {
                    return;
                }
                let Some(expected) = key_frame.as_ref() else {
                    return;
                };
                let m = view.metrics(w);
                if !view.wheel.matches_current(expected)
                    || view.wheel_frame(&m, w, cx).as_ref() != Some(expected)
                {
                    view.wheel.revoke();
                    return;
                }
                let dir = match key {
                    "left" => Direction::Left,
                    "right" => Direction::Right,
                    "up" => Direction::Up,
                    "down" => Direction::Down,
                    _ => return,
                };
                if matches!(dir, Direction::Left | Direction::Right)
                    && view.search.read(cx).focus_handle(cx).is_focused(w)
                {
                    return;
                }
                let current_selected = view.exact_visible_selection(&m, w, cx, &key_scope);
                if current_selected != selected {
                    return;
                }
                cx.stop_propagation();
                (view.dispatch)(
                    Intent {
                        pin,
                        operation: Op::Navigate {
                            scope: key_scope.clone(),
                            direction: dir,
                            selected: current_selected,
                        },
                    },
                    cx,
                );
            },
        ));
        let Some(frame) = frame else {
            return root;
        };
        let pointer_paint = self.blank_paint.clone();
        root.on_scroll(cx.listener(move |view, event: &gpui::ScrollEvent, w, cx| {
            if view.snapshot.pin != pin {
                return;
            }
            // A retained callback for old fullscreen/folder paint must not
            // cancel a newer background gesture, even with the same pin.
            if (matches!(frame.scope, MenuScope::Folder(_))
                || matches!(view.snapshot.style, Style::Fullscreen(_)))
                && match (&pointer_paint, &view.blank_paint) {
                    (Some(old), Some(current)) => !Rc::ptr_eq(old, current),
                    (None, None) => false,
                    _ => true,
                }
            {
                return;
            }
            let now = cx.background_executor().now();
            if view.snapshot.menu.is_some()
                || view.snapshot.rename.is_some()
                || cx.has_active_drag()
                || view.search.read(cx).is_composing()
                || (frame.scope == MenuScope::Root && !view.search_results_current(w, cx))
            {
                view.wheel.suspend(now);
                cx.stop_propagation();
                return;
            }
            let m = view.metrics(w);
            if !view.wheel.matches_current(&frame)
                || view.wheel_frame(&m, w, cx).as_ref() != Some(&frame)
            {
                view.wheel.revoke();
                return;
            }
            view.blank_press = None;
            let delta = match event.delta {
                gpui::ScrollDelta::Lines(p) => WheelDelta::Lines(f64::from(p.x), f64::from(p.y)),
                gpui::ScrollDelta::Pixels(p) => {
                    WheelDelta::Pixels(f64::from(f32::from(p.x)), f64::from(f32::from(p.y)))
                }
                gpui::ScrollDelta::Pages(p) => WheelDelta::Pages(f64::from(p.x), f64::from(p.y)),
            };
            if let Some(target) = view.wheel.wheel(pin, &frame.scope, delta, now) {
                let operation = match target.scope {
                    MenuScope::Root => Op::Page(target.page),
                    MenuScope::Folder(folder) => Op::FolderPage {
                        folder,
                        page: target.page,
                    },
                };
                (view.dispatch)(Intent { pin, operation }, cx);
            }
            cx.stop_propagation();
        }))
    }
}
impl LauncherView {
    // Source ui.rs::category_button. Keep the actual source visual controls,
    // but route selections through the existing frame-pinned local bridge.
    fn category_button(
        &self,
        id: &str,
        height: i32,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = Theme::current(cx).clone();
        let selected = self.snapshot.query.is_empty() && self.snapshot.category == id;
        let target = id.to_owned();
        let pin = self.snapshot.pin;
        let icon = glyph_name(category_glyph(id));
        let title = category_label(id);
        let el = controls::Button::new(format!("launcher-category-{id}"))
            .focusable(false)
            .accessibility_label(title.clone())
            .aria_selected(selected)
            .relative()
            .h(px(height as f32))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(10.))
            .rounded(px(7.))
            .cursor_pointer()
            .hover(move |s| s.bg(gpui::Rgba::from(theme.highlight.with_alpha(0.11))))
            .justify_start()
            .child(Icon::new(icon, 20.).element(cx))
            .child(source_label(title, 13, if selected { 600 } else { 400 }, w, cx).flex_1())
            .on_click(cx.listener(move |view, _, w, cx| {
                if view.snapshot.pin == pin
                    && view.snapshot.catalog_ready
                    && matches!(view.snapshot.style, Style::Classic)
                    && view.snapshot.folder.is_none()
                    && view.snapshot.menu.is_none()
                    && view.snapshot.rename.is_none()
                    && view.snapshot.categories.contains(&target)
                    && view.metrics(w).sidebar.w > 0
                    && !cx.has_active_drag()
                {
                    view.choose_search_category(&target, pin, w, cx);
                }
            }));
        if selected {
            el.bg(gpui::Rgba::from(theme.highlight.with_alpha(0.20)))
                .child(
                    div()
                        .absolute()
                        .left(px(2.))
                        .top(px((height - 14) as f32 / 2.))
                        .w(px(3.))
                        .h(px(14.))
                        .rounded(px(1.5))
                        .bg(gpui::Rgba::from(theme.highlight)),
                )
                .into_any_element()
        } else {
            el.into_any_element()
        }
    }
    fn request_categories_menu(
        &mut self,
        pin: ViewPin,
        control: Rect,
        compact: bool,
        position: Point<Pixels>,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        // An intent only. A late callback cannot replace the current
        // exact projection or make a category menu visible on Fullscreen.
        let m = self.metrics(w);
        if self.snapshot.pin != pin
            || !self.snapshot.catalog_ready
            || self.snapshot.folder.is_some()
            || self.snapshot.menu.is_some()
            || self.snapshot.rename.is_some()
            || !matches!(self.snapshot.style, Style::Classic)
            || !categories_control_visible(&m)
            || (if compact {
                compact_categories_rect(&m) != Some(control)
            } else {
                m.sidebar != control || m.sidebar.is_empty()
            })
            || cx.has_active_drag()
        {
            return;
        }
        if let Some(anchor) = menu_position(position)
            && anchor.0 >= control.x
            && anchor.0 < control.right()
            && anchor.1 >= control.y
            && anchor.1 < control.bottom()
        {
            cx.stop_propagation();
            (self.dispatch)(
                Intent {
                    pin,
                    operation: Op::RequestMenu {
                        target: MenuTarget::Categories,
                        anchor,
                    },
                },
                cx,
            );
        }
    }
}

impl Render for LauncherView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.root_search_key = None;
        let m = self.metrics(window);
        let now = cx.background_executor().now();
        self.sync_search(window, cx);
        let mut wheel_frame = self.wheel_frame(&m, window, cx);
        if !self.snapshot.catalog_ready {
            self.wheel.revoke();
            wheel_frame = None;
        } else if self.snapshot.menu.is_some()
            || self.snapshot.rename.is_some()
            || cx.has_active_drag()
            || (self.snapshot.folder.is_none() && !self.search_results_current(window, cx))
        {
            self.wheel.suspend(now);
            wheel_frame = None;
        } else if let Some(frame) = wheel_frame.as_ref() {
            if !self.wheel.observe(frame.clone(), now) {
                self.wheel.revoke();
                wheel_frame = None;
            }
        } else {
            self.wheel.revoke();
        }
        let painted = PaintGrid::default();
        let blank = self.prepare_blank(&m, painted.clone(), window, cx);
        if self.snapshot.rename.is_some() {
            self.sync_rename(window, cx);
            return self.render_rename(&m, window, cx);
        }
        if self.snapshot.menu.is_some() {
            return self.render_menu(&m, window, cx).track_focus(&self.focus);
        }
        if self.snapshot.folder.is_some() {
            let root = self.render_folder(&m, window, cx, true, blank.as_ref());
            let root = Self::bind_blank_capture(root, blank.as_ref(), cx);
            return self.bind_navigation(root, wheel_frame, window, cx);
        }

        let s = &self.snapshot;
        let background = gpui::Rgba::from(Theme::current(cx).background);
        let mut root = Self::bind_blank_capture(
            div().size_full().relative().bg(background),
            blank.as_ref(),
            cx,
        );
        let theme = Theme::current(cx).clone();
        if matches!(s.style, Style::Classic) {
            let menu_pin = s.pin;
            let title = if !s.query.is_empty() {
                tr("Search results")
            } else if s.category == ALL {
                tr("My apps")
            } else {
                category_label(&s.category)
            };
            if m.sidebar.w > 0 {
                let control = m.sidebar;
                let sidebar = place(div(), control)
                    .on_mouse_up(
                        MouseButton::Right,
                        cx.listener(move |view, e: &gpui::MouseUpEvent, w, cx| {
                            view.request_categories_menu(
                                menu_pin, control, false, e.position, w, cx,
                            );
                        }),
                    )
                    .flex()
                    .flex_col()
                    .child(self.category_button(FAVORITES, 35, window, cx))
                    .child(div().h(px(13.)).flex_none())
                    .child(
                        source_label(tr("Categories"), 15, 600, window, cx)
                            .h(px(m.grid_header.h as f32))
                            .pl(px(4.))
                            .flex_none(),
                    )
                    .child(
                        div()
                            .id("launcher-category-list")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .children(
                                s.categories
                                    .iter()
                                    .filter(|id| id.as_str() != FAVORITES)
                                    .map(|id| self.category_button(id, 34, window, cx)),
                            ),
                    );
                root = root.child(sidebar).child(place(
                    source_label(title, 15, 600, window, cx),
                    m.grid_header,
                ));
            } else if let Some(rect) = compact_categories_rect(&m) {
                // Source compact category picker; unlike the old simplified
                // zero-width sidebar it is a real visible semantic control.
                root = root.child(place(
                    div().debug_selector(|| "compact-categories".into()).child(
                        controls::Button::new("compact-categories")
                            .focusable(false)
                            .accessibility_label(category_label(&s.category))
                            .size_full()
                            .rounded(px(7.))
                            .bg(gpui::Rgba::from(theme.text.with_alpha(0.07)))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .px(px(7.))
                            .cursor_pointer()
                            .child(
                                Icon::new(glyph_name(category_glyph(&s.category)), 18.).element(cx),
                            )
                            .child(
                                source_label(category_label(&s.category), 13, 400, window, cx)
                                    .flex_1(),
                            )
                            .child(Icon::new("chevron-down", 12.).element(cx))
                            .on_click(cx.listener(move |view, e: &gpui::ClickEvent, w, cx| {
                                view.request_categories_menu(
                                    menu_pin,
                                    rect,
                                    true,
                                    e.position(),
                                    w,
                                    cx,
                                );
                            })),
                    ),
                    rect,
                ));
            }
        }
        let mut search_field = div()
            .relative()
            .w(px(m.search_field_width.max(1) as f32))
            .max_w_full()
            .child(self.search_frame.clone());
        if let Some(paint) = blank.as_ref() {
            search_field = search_field.child(blank_zone(paint.clone(), BlankZone::SearchField));
        }
        let mut search = place(div(), m.search_row)
            .debug_selector(|| "launcher-search-bounds".into())
            .flex()
            .items_center()
            .justify_center()
            .child(search_field);
        if let Some(paint) = blank.as_ref() {
            search = search.child(blank_zone(paint.clone(), BlankZone::SearchRow));
        }
        root = root.child(search);
        let drag_bridge = self
            .drag_bridge
            .as_ref()
            .filter(|_| s.catalog_ready && s.query.is_empty() && s.category == super::model::ALL);
        if drag_bridge.is_some() {
            root = root.child(place(div(), m.grid_area).child(grid_marker(painted.clone())));
        }
        if s.catalog_ready
            && s.rows.is_empty()
            && s.query.is_empty()
            && matches!(s.style, Style::Classic)
            && s.category == FAVORITES
        {
            root = root.child(empty_favorites(m.grid_area, window, cx));
        } else if !s.catalog_ready || s.rows.is_empty() {
            let message = if !s.catalog_ready {
                tr("Application catalogue unavailable")
            } else if !s.query.is_empty() {
                tr("Not found")
            } else if s.category == FAVORITES {
                tr("No favorites")
            } else {
                tr("No applications")
            };
            root = root.child(place(
                center_label(message, m.not_found_pixel_size, window, cx),
                m.grid_area,
            ));
        } else {
            for (idx, row) in s.page_rows(&m).iter().enumerate() {
                let pin = s.pin;
                let operation = if row.is_folder() {
                    Op::OpenFolder(row.id.clone())
                } else {
                    Op::Launch(row.id.clone())
                };
                let title = clip(&row.name, 512).to_string();
                let badge = row.new_installed;
                let drag_index = {
                    let mut p = painted.borrow_mut();
                    let i = p.tiles.len();
                    p.tiles.push(PaintedTile {
                        id: row.id.clone(),
                        slot: None,
                        icon: None,
                    });
                    i
                };
                let icon_id = row.id.clone();
                let mut icon = div()
                    .relative()
                    .size(px(m.icon_size.max(1) as f32))
                    .debug_selector(move || format!("launcher-drag-icon-{icon_id}"))
                    .child(row_icon(s, row, m.icon_size, window, cx));
                if drag_bridge.is_some() {
                    icon = icon.child(icon_marker(painted.clone(), drag_index));
                }
                let menu_target = MenuTarget::Item {
                    scope: MenuScope::Root,
                    id: row.id.clone(),
                };
                let mut tile = controls::Button::new(format!("launcher-tile-{}", row.id))
                    .on_mouse_up(
                        MouseButton::Right,
                        cx.listener(move |view, e: &gpui::MouseUpEvent, w, cx| {
                            if view.snapshot.pin == pin
                                && view.search_results_current(w, cx)
                                && let Some(anchor) = menu_position(e.position)
                            {
                                cx.stop_propagation();
                                (view.dispatch)(
                                    Intent {
                                        pin,
                                        operation: Op::RequestMenu {
                                            target: menu_target.clone(),
                                            anchor,
                                        },
                                    },
                                    cx,
                                );
                            }
                        }),
                    )
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(m.cell_spacing.max(0) as f32))
                    .size_full()
                    .accessibility_label(title.clone())
                    .aria_selected(s.selected.as_ref() == Some(&row.id))
                    .child(icon)
                    .child(label(&title, window, cx))
                    .on_click(cx.listener(move |view, _, w, cx| {
                        if view.snapshot.pin == pin
                            && view.search_results_current(w, cx)
                            && !cx.has_active_drag()
                        {
                            (view.dispatch)(
                                Intent {
                                    pin,
                                    operation: operation.clone(),
                                },
                                cx,
                            );
                        }
                    }));
                if badge {
                    tile = tile.child(label("New", window, cx));
                }
                let tile = arm_tile_drag(
                    tile,
                    drag_bridge,
                    painted.clone(),
                    DragPayload {
                        pin,
                        scope: MenuScope::Root,
                        id: row.id.clone(),
                        leaf: !row.is_folder(),
                        ticket: Rc::new(Cell::new(None)),
                    },
                    row.name.clone(),
                );
                let id = row.id.clone();
                let mut wrapper = place(div(), m.cell_rect(idx))
                    .debug_selector(move || format!("launcher-tile-bounds-{id}"))
                    .child(tile);
                if drag_bridge.is_some() || blank.is_some() {
                    wrapper = wrapper.child(slot_marker(painted.clone(), drag_index));
                }
                root = root.child(wrapper);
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
            if let Some(paint) = blank.as_ref() {
                indicator = indicator.child(blank_zone(paint.clone(), BlankZone::Indicator));
            }
            for index in g.visible(0., f64::from(row.w)) {
                let r = g.dot_rect(index);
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
                    .on_click(cx.listener(move |view, _, w, cx| {
                        if view.snapshot.pin == pin && view.search_results_current(w, cx) {
                            (view.dispatch)(
                                Intent {
                                    pin,
                                    operation: Op::Page(index),
                                },
                                cx,
                            );
                        }
                    }));
                indicator = indicator.child(control);
            }
            root = root.child(indicator);
        } else if let Some(paint) = blank.as_ref()
            && !m.indicator_row.is_empty()
        {
            // The source excludes the entire indicator row, including when
            // no dot is drawn. Record it without any interactive child.
            root = root.child(
                place(div(), m.indicator_row)
                    .child(blank_zone(paint.clone(), BlankZone::Indicator)),
            );
        }
        let root = bind_drag_grid(root, drag_bridge, s.pin, MenuScope::Root, painted);
        self.bind_navigation(root, wheel_frame, window, cx)
    }
}

#[cfg(test)]
mod original_category_geometry_tests {
    use super::*;
    #[test]
    fn compact_classic_keeps_visible_source_category_picker() {
        let narrow = Metrics::classic(600, 500);
        assert_eq!(narrow.sidebar.w, 0);
        let r = compact_categories_rect(&narrow).expect("source compact picker");
        assert_eq!(r.x, narrow.grid_header.x);
        assert_eq!(r.y, narrow.grid_header.y);
        assert_eq!(r.w, narrow.grid_header.w.min(190));
        assert_eq!(r.h, narrow.grid_header.h);
        assert!(categories_control_visible(&narrow));

        let wide = Metrics::classic(800, 500);
        assert!(wide.sidebar.w > 0);
        assert!(compact_categories_rect(&wide).is_none());
        assert!(categories_control_visible(&wide));

        let full = Metrics::fullscreen(800, 500, Margins::default());
        assert!(!categories_control_visible(&full));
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
    fn original_compact_category_picker_emits_existing_local_intent(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let mut model = Model::new(Layout::default());
        model.reconcile(vec![InstalledApp {
            id: "fixture.desktop".into(),
            name: "Fixture".into(),
            categories: vec!["Network".into()],
            ..Default::default()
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
                Rc::new(move |intent, _| capture.borrow_mut().push(intent)),
                w,
                cx,
            )
        });
        visual.simulate_resize(gpui::size(px(600.), px(500.)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let control = visual
            .debug_bounds("compact-categories")
            .expect("source compact picker");
        let click = gpui::point(
            control.left() + control.size.width / 2.,
            control.top() + control.size.height / 2.,
        );
        visual.simulate_click(click, Modifiers::default());
        assert_eq!(
            emitted.borrow().as_slice(),
            &[Intent {
                pin,
                operation: Op::RequestMenu {
                    target: MenuTarget::Categories,
                    anchor: menu_position(click).unwrap(),
                },
            }]
        );
        emitted.borrow_mut().clear();
        let unavailable = Snapshot::from_model(pin, Style::Classic, &model, 0, None, false);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(unavailable, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_click(click, Modifiers::default());
        assert!(emitted.borrow().is_empty());
        // EmptyFavorites is the actual source widget rather than a generic
        // "No applications" label, and has no independent launch action.
        model.select_category(FAVORITES);
        let favorites = Snapshot::from_model(pin, Style::Classic, &model, 0, None, true);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(favorites, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.debug_bounds("empty-favorites-title").is_some());
        assert!(visual.debug_bounds("empty-favorites-hint").is_some());
        assert!(emitted.borrow().is_empty());
    }
    #[gpui::test]
    fn fullscreen_background_requires_exact_blank_press_and_release(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let mut model = Model::new(Layout::default());
        model.reconcile(vec![InstalledApp {
            id: "fixture.desktop".into(),
            name: "Fixture".into(),
            ..Default::default()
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
        let style = Style::Fullscreen(Margins::default());
        let snapshot = Snapshot::from_model(pin, style, &model, 0, None, true);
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
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let blank = visual.update(|_, cx| {
            let frame = host.read(cx).blank_paint.as_ref().unwrap().frame().unwrap();
            let p = point(frame.root.left() + px(2.), frame.root.top() + px(2.));
            assert!(frame.hit(p));
            assert!(frame.hit(point(p.x + px(20.), p.y)));
            p
        });
        let tile = visual
            .debug_bounds("launcher-tile-bounds-fixture.desktop")
            .unwrap();
        let tile = point(
            tile.left() + tile.size.width / 2.,
            tile.top() + tile.size.height / 2.,
        );
        let search = visual.debug_bounds("launcher-search-bounds").unwrap();
        let search = point(
            search.left() + search.size.width / 2.,
            search.top() + search.size.height / 2.,
        );
        let no_mod = Modifiers::default();

        // Ordinary redraw of the exact same geometry preserves a legitimate
        // held background press, but it can be consumed only once.
        visual.simulate_mouse_down(blank, MouseButton::Left, no_mod);
        assert!(visual.update(|_, cx| host.read(cx).blank_press.is_some()));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_mouse_up(point(blank.x + px(5.), blank.y), MouseButton::Left, no_mod);
        visual.simulate_mouse_up(blank, MouseButton::Left, no_mod);
        assert_eq!(
            &*emitted.borrow(),
            &[Intent {
                pin,
                operation: Op::DismissLauncher,
            }]
        );
        emitted.borrow_mut().clear();

        // Stock controls keep their own click semantics and cannot dismiss.
        visual.simulate_click(tile, no_mod);
        assert_eq!(
            &*emitted.borrow(),
            &[Intent {
                pin,
                operation: Op::Launch("fixture.desktop".into()),
            }]
        );
        emitted.borrow_mut().clear();
        visual.simulate_click(search, no_mod);
        assert!(emitted.borrow().is_empty());
        for (down, up) in [
            (blank, tile),
            (tile, blank),
            (blank, search),
            (search, blank),
        ] {
            visual.simulate_mouse_down(down, MouseButton::Left, no_mod);
            visual.simulate_mouse_up(up, MouseButton::Left, no_mod);
            assert!(emitted.borrow().is_empty());
        }
        for button in [MouseButton::Right, MouseButton::Middle] {
            visual.simulate_mouse_down(blank, button, no_mod);
            visual.simulate_mouse_up(blank, button, no_mod);
        }
        visual.simulate_mouse_down(blank, MouseButton::Left, no_mod);
        visual.simulate_mouse_up(blank, MouseButton::Right, no_mod);
        visual.simulate_mouse_up(blank, MouseButton::Left, no_mod);
        assert!(emitted.borrow().is_empty());

        // Crossing the source flick threshold and returning never becomes
        // a dismissal. This single-page catalogue cannot turn a page.
        visual.simulate_mouse_down(blank, MouseButton::Left, no_mod);
        visual.simulate_mouse_move(point(blank.x + px(10.), blank.y), MouseButton::Left, no_mod);
        visual.simulate_mouse_move(blank, MouseButton::Left, no_mod);
        visual.simulate_mouse_up(blank, MouseButton::Left, no_mod);
        assert!(emitted.borrow().is_empty());

        visual.simulate_mouse_down(blank, MouseButton::Left, no_mod);
        visual.simulate_event(gpui::MouseExitEvent {
            position: point(px(-1.), blank.y),
            pressed_button: Some(MouseButton::Left),
            modifiers: no_mod,
        });
        visual.simulate_mouse_up(blank, MouseButton::Left, no_mod);
        visual.simulate_mouse_down(blank, MouseButton::Left, no_mod);
        visual.simulate_mouse_move(blank, None, no_mod);
        visual.simulate_mouse_up(blank, MouseButton::Left, no_mod);
        assert!(emitted.borrow().is_empty());

        // At this height the stock Search FieldFrame is taller than its
        // logical row. The actual protruding child remains excluded.
        visual.simulate_resize(gpui::size(px(1000.), px(600.)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let protrusion = visual.update(|_, cx| {
            let paint = host.read(cx).blank_paint.as_ref().unwrap();
            let frame = paint.frame().unwrap();
            let row = paint.search.get().unwrap();
            let field = paint.search_field.get().unwrap();
            assert!(field.top() < row.top());
            let p = point(field.left() + field.size.width / 2., field.top() + px(1.));
            assert!(p.y < row.top());
            assert!(!frame.hit(p));

            let mut metrics = paint.metrics.clone();
            metrics.search_row = Default::default();
            let degenerate = BlankPaint {
                pin: paint.pin,
                style: paint.style,
                metrics,
                surface: paint.surface.clone(),
                root: Cell::new(paint.root.get()),
                search: Cell::new(paint.search.get()),
                search_field: Cell::new(paint.search_field.get()),
                indicator: Cell::new(paint.indicator.get()),
                folder_panel: Cell::new(None),
                folder_title: Cell::new(None),
                folder_dots: RefCell::new(Vec::new()),
                tiles: paint.tiles.clone(),
            };
            assert!(degenerate.frame().is_none());
            p
        });
        visual.simulate_click(protrusion, no_mod);
        assert!(emitted.borrow().is_empty());

        let classic = Snapshot::from_model(
            ViewPin { frame: 7, ..pin },
            Style::Classic,
            &model,
            0,
            None,
            true,
        );
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(classic, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_click(blank, no_mod);
        assert!(emitted.borrow().is_empty());
        let unknown =
            Snapshot::from_model(ViewPin { frame: 8, ..pin }, style, &model, 0, None, false);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(unknown, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_click(blank, no_mod);
        assert!(emitted.borrow().is_empty());
    }

    #[gpui::test]
    fn fullscreen_background_swipe_proposes_current_page_once_and_waits_for_owner(
        cx: &mut TestAppContext,
    ) {
        use std::time::Duration;
        cx.update(lawn_toolkit::ui::init);
        let mut model = Model::new(Layout::default());
        model.reconcile(
            (0..60)
                .map(|i| InstalledApp {
                    id: format!("fixture-{i:02}"),
                    name: format!("Fixture {i:02}"),
                    ..Default::default()
                })
                .collect(),
        );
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
        let style = Style::Fullscreen(Margins::default());
        let boot = ViewPin { frame: 5, ..pin };
        let snapshot = Snapshot::from_model(boot, style, &model, 0, None, true);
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
        // add_window_view opens its maximized initial frame. A resize with
        // the same owner pin deliberately retires the old wheel geometry.
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.update(|w, cx| {
            let view = host.read(cx);
            let frame = view.wheel_frame(&view.metrics(w), w, cx).unwrap();
            view.wheel.matches_current(&frame)
        }));
        visual.simulate_resize(gpui::size(px(1000.), px(600.)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(!visual.update(|w, cx| {
            let view = host.read(cx);
            let frame = view.wheel_frame(&view.metrics(w), w, cx).unwrap();
            view.wheel.matches_current(&frame)
        }));
        let snapshot = Snapshot::from_model(pin, style, &model, 0, None, true);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(snapshot, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let executor = visual.update(|_, cx| cx.background_executor().clone());
        let (left, right) = visual.update(|w, cx| {
            let view = host.read(cx);
            let wheel = view.wheel_frame(&view.metrics(w), w, cx).unwrap();
            assert!(wheel.pages > 1);
            assert!(view.wheel.matches_current(&wheel));
            let frame = view.blank_paint.as_ref().unwrap().frame().unwrap();
            let y = frame.root.top() + px(2.);
            let left = point(frame.root.left() + frame.root.size.width / 4., y);
            let right = point(frame.root.right() - frame.root.size.width / 4., y);
            assert!(frame.hit(left));
            assert!(frame.hit(right));
            (left, right)
        });
        let no_mod = Modifiers::default();
        fn flick(
            visual: &mut gpui::VisualTestContext,
            executor: &gpui::BackgroundExecutor,
            host: &Entity<LauncherView>,
            from: Point<Pixels>,
            to: Point<Pixels>,
            admitted: bool,
        ) {
            let no_mod = Modifiers::default();
            visual.simulate_mouse_down(from, MouseButton::Left, no_mod);
            assert_eq!(
                visual.update(|_, cx| {
                    host.read(cx)
                        .blank_press
                        .as_ref()
                        .is_some_and(|press| press.swipe.is_some())
                }),
                admitted
            );
            executor.advance_clock(Duration::from_millis(10));
            let first = point(from.x + (to.x - from.x) / 10., from.y);
            visual.simulate_mouse_move(first, MouseButton::Left, no_mod);
            executor.advance_clock(Duration::from_millis(10));
            visual.simulate_mouse_move(to, MouseButton::Left, no_mod);
            executor.advance_clock(Duration::from_millis(10));
            visual.simulate_mouse_up(to, MouseButton::Left, no_mod);
        }
        flick(visual, &executor, &host, right, left, true);
        assert_eq!(
            &*emitted.borrow(),
            &[Intent {
                pin,
                operation: Op::Page(1),
            }]
        );
        assert!(visual.update(|_, cx| host.read(cx).wheel.has_pending()));
        assert_eq!(visual.update(|_, cx| host.read(cx).snapshot.page), 0);
        visual.simulate_mouse_up(left, MouseButton::Left, no_mod);
        visual.simulate_click(left, no_mod);
        flick(visual, &executor, &host, right, left, false);
        visual.simulate_event(gpui::ScrollEvent {
            position: left,
            delta: gpui::ScrollDelta::Pages(gpui::point(0., -1.)),
            modifiers: no_mod,
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        assert_eq!(emitted.borrow().len(), 1);

        let next = ViewPin { frame: 7, ..pin };
        let snapshot = Snapshot::from_model(next, style, &model, 1, None, true);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(snapshot, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        executor.advance_clock(Duration::from_millis(400));
        flick(visual, &executor, &host, left, right, true);
        assert_eq!(emitted.borrow().len(), 2);
        assert_eq!(
            emitted.borrow().last(),
            Some(&Intent {
                pin: next,
                operation: Op::Page(0),
            })
        );

        let home = ViewPin { frame: 8, ..pin };
        let snapshot = Snapshot::from_model(home, style, &model, 0, None, true);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(snapshot, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        executor.advance_clock(Duration::from_millis(400));
        flick(visual, &executor, &host, left, right, true); // First-page edge never dismisses.
        assert_eq!(emitted.borrow().len(), 2);
        assert!(!visual.update(|_, cx| host.read(cx).wheel.has_pending()));

        // A threshold-crossing gesture retired by geometry A→B→A cannot
        // finish against the restored geometry.
        visual.simulate_mouse_down(right, MouseButton::Left, no_mod);
        visual.simulate_mouse_move(point(right.x - px(20.), right.y), MouseButton::Left, no_mod);
        assert!(visual.update(|_, cx| host.read(cx).blank_press.is_some()));
        visual.simulate_resize(gpui::size(px(500.), px(400.)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_resize(gpui::size(px(1000.), px(600.)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_mouse_up(left, MouseButton::Left, no_mod);
        assert_eq!(emitted.borrow().len(), 2);

        // The contradictory same-pin reflow retired frame8's wheel gate.
        // Only a fresh owner projection may admit another gesture.
        let fresh = ViewPin { frame: 9, ..pin };
        let snapshot = Snapshot::from_model(fresh, style, &model, 0, None, true);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(snapshot, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));

        // Wheel input replaces the held pointer, then the shared pending slot
        // blocks every further pointer/wheel proposal until the owner's frame.
        executor.advance_clock(Duration::from_millis(400));
        visual.simulate_mouse_down(right, MouseButton::Left, no_mod);
        visual.simulate_mouse_move(point(right.x - px(20.), right.y), MouseButton::Left, no_mod);
        visual.simulate_event(gpui::ScrollEvent {
            position: right,
            delta: gpui::ScrollDelta::Pages(gpui::point(0., -1.)),
            modifiers: no_mod,
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        visual.simulate_mouse_up(left, MouseButton::Left, no_mod);
        assert_eq!(emitted.borrow().len(), 3);
        assert_eq!(
            emitted.borrow().last(),
            Some(&Intent {
                pin: fresh,
                operation: Op::Page(1),
            })
        );
    }

    #[gpui::test]
    fn fullscreen_background_reflow_and_retired_paint_cannot_consume_new_press(
        cx: &mut TestAppContext,
    ) {
        cx.update(lawn_toolkit::ui::init);
        let mut model = Model::new(Layout::default());
        model.reconcile(vec![InstalledApp {
            id: "fixture.desktop".into(),
            name: "Fixture".into(),
            ..Default::default()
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
        let style = Style::Fullscreen(Margins::default());
        let snapshot = Snapshot::from_model(pin, style, &model, 0, None, true);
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
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let (blank, size, old) = visual.update(|_, cx| {
            let old = host.read(cx).blank_paint.clone().unwrap();
            let frame = old.frame().unwrap();
            (
                point(frame.root.left() + px(2.), frame.root.top() + px(2.)),
                frame.root.size,
                old,
            )
        });
        let no_mod = Modifiers::default();
        visual.simulate_mouse_down(blank, MouseButton::Left, no_mod);
        assert!(visual.update(|_, cx| host.read(cx).blank_press.is_some()));
        visual.simulate_resize(gpui::size(px(500.), px(400.)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_resize(size);
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_mouse_up(blank, MouseButton::Left, no_mod);
        assert!(emitted.borrow().is_empty());

        let next = ViewPin { frame: 7, ..pin };
        let snapshot = Snapshot::from_model(next, style, &model, 0, None, true);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(snapshot, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_mouse_down(blank, MouseButton::Left, no_mod);
        visual.update(|w, cx| {
            host.update(cx, |v, cx| {
                assert!(v.blank_press.is_some());
                assert!(!v.blank_down(
                    &old,
                    &gpui::MouseDownEvent {
                        position: blank,
                        button: MouseButton::Left,
                        modifiers: no_mod,
                        click_count: 1,
                        first_mouse: false,
                    },
                    w,
                    cx,
                ));
                assert!(
                    v.blank_up(
                        &old,
                        &gpui::MouseUpEvent {
                            position: blank,
                            button: MouseButton::Left,
                            modifiers: no_mod,
                            click_count: 1,
                        },
                        w,
                        cx,
                    )
                    .is_none()
                );
                v.cancel_blank(&old);
                assert!(v.blank_press.is_some());
            });
        });
        visual.simulate_mouse_up(blank, MouseButton::Left, no_mod);
        assert_eq!(
            &*emitted.borrow(),
            &[Intent {
                pin: next,
                operation: Op::DismissLauncher,
            }]
        );
    }

    fn exercise_folder_panel_swipe(cx: &mut TestAppContext, style: Style) {
        use std::time::Duration;
        cx.update(lawn_toolkit::ui::init);
        let mut model = Model::new(Layout::default());
        model.reconcile(
            (0..37)
                .map(|i| InstalledApp {
                    id: format!("fixture-{i:02}"),
                    name: format!("Fixture {i:02}"),
                    ..Default::default()
                })
                .collect(),
        );
        let folder = model.create_folder("fixture-00", "Many").unwrap();
        for i in 1..36 {
            assert!(model.move_to_folder(&format!("fixture-{i:02}"), &folder));
        }
        let single = model.create_folder("fixture-36", "Single").unwrap();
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
        let boot = ViewPin { frame: 5, ..pin };
        let snapshot = Snapshot::from_model(boot, style, &model, 0, None, true).with_folder(
            folder.clone(),
            0,
            None,
        );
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
        // Actual initial window and subsequent resize are different frames.
        visual.simulate_resize(gpui::size(px(1000.), px(600.)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let snapshot = Snapshot::from_model(pin, style, &model, 0, None, true).with_folder(
            folder.clone(),
            0,
            None,
        );
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(snapshot, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let executor = visual.update(|_, cx| cx.background_executor().clone());
        let (left, right, leaf, title, dot, outside) = visual.update(|w, cx| {
            let view = host.read(cx);
            let wheel = view.wheel_frame(&view.metrics(w), w, cx).unwrap();
            assert_eq!(wheel.scope, MenuScope::Folder(folder.clone()));
            assert!(wheel.pages > 1);
            assert!(view.wheel.matches_current(&wheel));
            let paint = view.blank_paint.as_ref().unwrap();
            let frame = paint.frame().unwrap();
            assert!(frame.surface.matches_scope(&wheel.scope));
            let panel = paint.folder_panel.get().unwrap();
            let y = panel.top() + px(2.);
            let left = point(panel.left() + panel.size.width / 4., y);
            let right = point(panel.right() - panel.size.width / 4., y);
            assert!(frame.hit(left));
            assert!(frame.hit(right));
            let center = |b: Bounds<Pixels>| {
                point(b.left() + b.size.width / 2., b.top() + b.size.height / 2.)
            };
            let leaf = center(paint.tiles.borrow().tiles[0].slot.unwrap());
            let title = center(paint.folder_title.get().unwrap());
            let dot = center(paint.folder_dots.borrow()[1].unwrap());
            assert!(!frame.hit(leaf));
            assert!(!frame.hit(title));
            assert!(!frame.hit(dot));
            let outside = point(frame.root.left() + px(2.), frame.root.top() + px(2.));
            assert!(!frame.inside(outside));
            (left, right, leaf, title, dot, outside)
        });
        let no_mod = Modifiers::default();
        visual.simulate_click(left, no_mod);
        assert!(emitted.borrow().is_empty()); // Panel click never dismisses.
        visual.simulate_click(leaf, no_mod);
        assert_eq!(
            emitted.borrow().last(),
            Some(&Intent {
                pin,
                operation: Op::FolderLaunch {
                    folder: folder.clone(),
                    app: "fixture-00".into(),
                },
            })
        );
        assert_eq!(emitted.borrow().len(), 1);
        visual.simulate_click(title, no_mod);
        assert_eq!(
            emitted.borrow().last(),
            Some(&Intent {
                pin,
                operation: Op::RequestRename(folder.clone()),
            })
        );
        assert_eq!(emitted.borrow().len(), 2);
        visual.simulate_click(dot, no_mod);
        assert_eq!(
            emitted.borrow().last(),
            Some(&Intent {
                pin,
                operation: Op::FolderPage {
                    folder: folder.clone(),
                    page: 1,
                },
            })
        );
        assert_eq!(emitted.borrow().len(), 3);
        visual.simulate_click(outside, no_mod);
        assert_eq!(
            emitted.borrow().last(),
            Some(&Intent {
                pin,
                operation: Op::CloseFolder(folder.clone()),
            })
        );
        assert_eq!(emitted.borrow().len(), 4);
        emitted.borrow_mut().clear();

        // No input over a leaf/title/indicator can own the blank-panel swipe.
        for start in [leaf, title, dot] {
            visual.simulate_mouse_down(start, MouseButton::Left, no_mod);
            assert!(visual.update(|_, cx| host.read(cx).blank_press.is_none()));
            visual.simulate_mouse_move(left, MouseButton::Left, no_mod);
            visual.simulate_mouse_up(left, MouseButton::Left, no_mod);
        }
        assert!(emitted.borrow().is_empty());

        visual.simulate_mouse_down(right, MouseButton::Left, no_mod);
        visual.simulate_mouse_move(point(right.x - px(20.), right.y), MouseButton::Left, no_mod);
        visual.simulate_mouse_move(outside, MouseButton::Left, no_mod);
        visual.simulate_mouse_up(outside, MouseButton::Left, no_mod);
        assert!(emitted.borrow().is_empty());

        fn flick(
            visual: &mut gpui::VisualTestContext,
            executor: &gpui::BackgroundExecutor,
            host: &Entity<LauncherView>,
            from: Point<Pixels>,
            to: Point<Pixels>,
            admitted: bool,
        ) {
            let no_mod = Modifiers::default();
            visual.simulate_mouse_down(from, MouseButton::Left, no_mod);
            assert_eq!(
                visual.update(|_, cx| {
                    host.read(cx)
                        .blank_press
                        .as_ref()
                        .is_some_and(|press| press.swipe.is_some())
                }),
                admitted
            );
            executor.advance_clock(Duration::from_millis(10));
            let first = point(from.x + (to.x - from.x) / 10., from.y);
            visual.simulate_mouse_move(first, MouseButton::Left, no_mod);
            executor.advance_clock(Duration::from_millis(10));
            visual.simulate_mouse_move(to, MouseButton::Left, no_mod);
            executor.advance_clock(Duration::from_millis(10));
            visual.simulate_mouse_up(to, MouseButton::Left, no_mod);
        }
        flick(visual, &executor, &host, right, left, true);
        assert_eq!(
            &*emitted.borrow(),
            &[Intent {
                pin,
                operation: Op::FolderPage {
                    folder: folder.clone(),
                    page: 1,
                },
            }]
        );
        assert!(visual.update(|_, cx| host.read(cx).wheel.has_pending()));
        assert_eq!(
            visual.update(|_, cx| host.read(cx).snapshot.folder.as_ref().unwrap().page),
            0
        );
        flick(visual, &executor, &host, right, left, false);
        visual.simulate_event(gpui::ScrollEvent {
            position: left,
            delta: gpui::ScrollDelta::Pages(gpui::point(0., -1.)),
            modifiers: no_mod,
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        assert_eq!(emitted.borrow().len(), 1);

        let next = ViewPin { frame: 7, ..pin };
        let snapshot = Snapshot::from_model(next, style, &model, 0, None, true).with_folder(
            folder.clone(),
            1,
            None,
        );
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(snapshot, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        executor.advance_clock(Duration::from_millis(400));
        flick(visual, &executor, &host, left, right, true);
        assert_eq!(
            emitted.borrow().last(),
            Some(&Intent {
                pin: next,
                operation: Op::FolderPage {
                    folder: folder.clone(),
                    page: 0,
                },
            })
        );
        assert_eq!(emitted.borrow().len(), 2);

        let home = ViewPin { frame: 8, ..pin };
        let snapshot = Snapshot::from_model(home, style, &model, 0, None, true).with_folder(
            folder.clone(),
            0,
            None,
        );
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(snapshot, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        executor.advance_clock(Duration::from_millis(400));
        flick(visual, &executor, &host, left, right, true); // Edge.
        assert_eq!(emitted.borrow().len(), 2);

        // Same-pin reflow retires the captured panel; returning to its
        // original geometry cannot revive the old gesture.
        visual.simulate_mouse_down(right, MouseButton::Left, no_mod);
        visual.simulate_mouse_move(point(right.x - px(20.), right.y), MouseButton::Left, no_mod);
        assert!(visual.update(|_, cx| host.read(cx).blank_press.is_some()));
        visual.simulate_resize(gpui::size(px(500.), px(400.)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_resize(gpui::size(px(1000.), px(600.)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_mouse_up(left, MouseButton::Left, no_mod);
        assert_eq!(emitted.borrow().len(), 2);
        let fresh = ViewPin { frame: 9, ..pin };
        let snapshot = Snapshot::from_model(fresh, style, &model, 0, None, true).with_folder(
            folder.clone(),
            0,
            None,
        );
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(snapshot, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));

        // Retire an actual in-flight gesture on owner/folder replacement.
        visual.simulate_mouse_down(right, MouseButton::Left, no_mod);
        visual.simulate_mouse_move(point(right.x - px(20.), right.y), MouseButton::Left, no_mod);
        assert!(visual.update(|_, cx| host.read(cx).blank_press.is_some()));
        let replacement = ViewPin { frame: 10, ..pin };
        let snapshot = Snapshot::from_model(replacement, style, &model, 0, None, true)
            .with_folder(single, 0, None);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(snapshot, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.update(|_, cx| host.read(cx).blank_paint.is_none()));
        visual.simulate_mouse_up(left, MouseButton::Left, no_mod);
        assert_eq!(emitted.borrow().len(), 2);

        // The display/wheel projection still clamps a contradictory folder
        // page, but a new pointer gesture must never acquire that authority.
        let malformed = ViewPin { frame: 11, ..pin };
        let snapshot = Snapshot::from_model(malformed, style, &model, 0, None, true).with_folder(
            folder.clone(),
            usize::MAX,
            None,
        );
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(snapshot, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.update(|w, cx| {
            let view = host.read(cx);
            let wheel = view.wheel_frame(&view.metrics(w), w, cx).unwrap();
            wheel.page == wheel.pages - 1 && view.blank_paint.is_none()
        }));
        flick(visual, &executor, &host, right, left, false);
        assert_eq!(emitted.borrow().len(), 2);
    }

    #[gpui::test]
    fn classic_folder_panel_swipe_preserves_controls_and_exact_page_owner(cx: &mut TestAppContext) {
        exercise_folder_panel_swipe(cx, Style::Classic);
    }

    #[gpui::test]
    fn fullscreen_folder_panel_swipe_preserves_controls_and_exact_page_owner(
        cx: &mut TestAppContext,
    ) {
        exercise_folder_panel_swipe(cx, Style::Fullscreen(Margins::default()));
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
    #[gpui::test]
    fn actual_context_menu_click_emits_exact_one_shot_choice_without_root_launch(
        cx: &mut TestAppContext,
    ) {
        use crate::launcher::menu::{Frame, MenuOwner};
        cx.update(lawn_toolkit::ui::init);
        let mut model = Model::new(Layout::default());
        model.reconcile(vec![InstalledApp {
            id: "fixture".into(),
            name: "Fixture".into(),
            ..Default::default()
        }]);
        let pin = ViewPin {
            context: ContextPin {
                authority: 1,
                session: 1,
                output: 1,
            },
            context_revision: 1,
            catalog: 2,
            frame: 3,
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
        let tile = visual.debug_bounds("launcher-tile-bounds-fixture").unwrap();
        let point = point(
            tile.left() + tile.size.width / 2.,
            tile.top() + tile.size.height / 2.,
        );
        visual.simulate_mouse_down(point, MouseButton::Right, Modifiers::default());
        visual.simulate_mouse_up(point, MouseButton::Right, Modifiers::default());
        let target = MenuTarget::Item {
            scope: MenuScope::Root,
            id: "fixture".into(),
        };
        let first = emitted.borrow().first().cloned().unwrap();
        let Op::RequestMenu {
            target: requested,
            anchor,
        } = first.operation.clone()
        else {
            panic!("{first:?}");
        };
        assert_eq!(first.pin, pin);
        assert_eq!(requested, target);
        assert_eq!(emitted.borrow().len(), 1);
        let scope = MenuScope::Root;
        let visible = vec!["fixture".into()];
        let frame = Frame {
            pin,
            scope: &scope,
            visible: &visible,
            has_categories: true,
            categories_control_visible: true,
        };
        let mut owner = MenuOwner::default();
        let menu = owner.open(&frame, &model, None, target).unwrap();
        let action = MenuAction::Favorite {
            id: "fixture".into(),
            value: true,
        };
        let index = menu
            .items()
            .iter()
            .position(|i| i.action == action)
            .unwrap();
        let ticket = menu.ticket();
        let snapshot = Snapshot::from_model(pin, Style::Classic, &model, 0, None, true)
            .with_menu(menu, anchor);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(snapshot, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(
            visual
                .debug_bounds("launcher-tile-bounds-fixture")
                .is_none()
        );
        assert_eq!(index, 2); // Open, New Folder, Add to Favorites in this fixture.
        let choice = visual.debug_bounds("launcher-menu-choice-2").unwrap();
        visual.simulate_click(
            gpui::point(
                choice.left() + choice.size.width / 2.,
                choice.top() + choice.size.height / 2.,
            ),
            Modifiers::default(),
        );
        assert_eq!(emitted.borrow().len(), 2);
        assert_eq!(
            emitted.borrow().last(),
            Some(&Intent {
                pin,
                operation: Op::MenuChoice {
                    ticket,
                    action: action.clone()
                }
            })
        );
        assert_eq!(
            owner.select(ticket, &frame, &model, None, &action),
            Some(action.clone())
        );
        assert!(model.set_favorite("fixture", true));
        assert!(
            owner
                .select(ticket, &frame, &model, None, &action)
                .is_none()
        );
    }
    #[test]
    fn current_painted_target_geometry_uses_exact_icon_not_guessed_slot() {
        let p = |x: f32, y: f32| gpui::point(px(x), px(y));
        let b = |x: f32, y: f32, w: f32, h: f32| Bounds {
            origin: p(x, y),
            size: gpui::size(px(w), px(h)),
        };
        let root = MenuScope::Root;
        let pin = ViewPin {
            context: ContextPin {
                authority: 1,
                session: 1,
                output: 1,
            },
            context_revision: 1,
            catalog: 2,
            frame: 3,
        };
        let payload = DragPayload {
            pin,
            scope: root.clone(),
            id: "a".into(),
            leaf: true,
            ticket: Rc::new(Cell::new(None)),
        };
        let grid = PaintedGrid {
            bounds: Some(b(0., 0., 100., 100.)),
            tiles: vec![
                PaintedTile {
                    id: "a".into(),
                    slot: Some(b(0., 0., 30., 30.)),
                    icon: Some(b(5., 5., 20., 20.)),
                },
                PaintedTile {
                    id: "b".into(),
                    slot: Some(b(30., 0., 30., 30.)),
                    icon: Some(b(35., 5., 20., 20.)),
                },
                PaintedTile {
                    id: "outside".into(),
                    slot: Some(b(150., 0., 30., 30.)),
                    icon: None,
                },
            ],
        };
        assert_eq!(grid.visible(), ["a", "b"]);
        assert_eq!(
            grid.target(&payload, &root, p(40., 10.)),
            DropTarget::Merge("b".into())
        );
        assert_eq!(
            grid.target(&payload, &root, p(31., 1.)),
            DropTarget::Reorder("b".into())
        );
        assert_eq!(grid.target(&payload, &root, p(90., 90.)), DropTarget::Empty);
        assert_eq!(
            grid.target(&payload, &root, p(150., 10.)),
            DropTarget::Outside
        );
        assert_eq!(
            grid.target(&payload, &MenuScope::Folder("folder:1".into()), p(40., 10.)),
            DropTarget::Outside
        );
    }
    #[gpui::test]
    fn actual_local_drag_hit_and_drop_routes_exact_ticket_to_model_without_launch(
        cx: &mut TestAppContext,
    ) {
        use crate::launcher::drag_session::{DragSession, Effect, Frame};
        use std::time::Instant;
        cx.update(lawn_toolkit::ui::init);
        let mut model = Model::new(Layout::default());
        model.reconcile(vec![
            InstalledApp {
                id: "a".into(),
                name: "A".into(),
                ..Default::default()
            },
            InstalledApp {
                id: "b".into(),
                name: "B".into(),
                ..Default::default()
            },
        ]);
        let pin = ViewPin {
            context: ContextPin {
                authority: 1,
                session: 1,
                output: 1,
            },
            context_revision: 1,
            catalog: 2,
            frame: 3,
        };
        let snapshot = Snapshot::from_model(pin, Style::Classic, &model, 0, None, true);
        let state = Rc::new(RefCell::new((model, DragSession::default())));
        let now = Instant::now();
        let begin_state = state.clone();
        let hover_state = state.clone();
        let drop_state = state.clone();
        let cancel_state = state.clone();
        let effects = Rc::new(RefCell::new(Vec::new()));
        let drop_effects = effects.clone();
        let moves = Rc::new(RefCell::new(Vec::new()));
        let hover_moves = moves.clone();
        let drop_moves = moves.clone();
        let bridge = DragBridge {
            begin: Rc::new(move |event, _| {
                let (m, d) = &mut *begin_state.borrow_mut();
                d.begin(
                    m,
                    &Frame {
                        pin: event.pin,
                        scope: &event.scope,
                        visible: &event.visible,
                    },
                    &event.id,
                )
            }),
            hover: Rc::new(move |event, _| {
                hover_moves.borrow_mut().push(("hover", event.clone()));
                let (m, d) = &mut *hover_state.borrow_mut();
                d.motion(
                    m,
                    event.ticket,
                    &Frame {
                        pin: event.pin,
                        scope: &event.scope,
                        visible: &event.visible,
                    },
                    event.target,
                    now,
                );
            }),
            drop_at: Rc::new(move |event, _| {
                drop_moves.borrow_mut().push(("drop", event.clone()));
                let (m, d) = &mut *drop_state.borrow_mut();
                drop_effects.borrow_mut().push(d.drop_at(
                    m,
                    event.ticket,
                    &Frame {
                        pin: event.pin,
                        scope: &event.scope,
                        visible: &event.visible,
                    },
                    event.target,
                    now,
                    "New Folder",
                ));
            }),
            cancel: Rc::new(move |ticket, _| {
                let (m, d) = &mut *cancel_state.borrow_mut();
                d.cancel(m, ticket);
            }),
        };
        let intents = Rc::new(RefCell::new(Vec::new()));
        let capture = intents.clone();
        let (_, visual) = cx.add_window_view(move |w, cx| {
            LauncherView::new(
                snapshot,
                Rc::new(move |event, _| capture.borrow_mut().push(event)),
                w,
                cx,
            )
            .with_drag_bridge(bridge)
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let a = visual.debug_bounds("launcher-drag-icon-a").unwrap();
        let b = visual.debug_bounds("launcher-drag-icon-b").unwrap();
        let centre = |r: Bounds<Pixels>| {
            gpui::point(r.left() + r.size.width / 2., r.top() + r.size.height / 2.)
        };
        let from = centre(a);
        let to = centre(b);
        visual.simulate_mouse_move(from, None, Modifiers::default());
        visual.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_move(
            gpui::point(from.x + px(12.), from.y),
            MouseButton::Left,
            Modifiers::default(),
        );
        visual.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_move(
            gpui::point(to.x + px(1.), to.y),
            MouseButton::Left,
            Modifiers::default(),
        );
        visual.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        assert!(intents.borrow().is_empty());
        let recorded = moves.borrow();
        assert!(
            recorded
                .iter()
                .any(|(kind, event)| *kind == "hover"
                    && event.target == DropTarget::Merge("b".into())),
            "actual hover targets {recorded:?}"
        );
        let drops: Vec<_> = recorded
            .iter()
            .filter(|(kind, _)| *kind == "drop")
            .map(|(_, event)| &event.target)
            .collect();
        assert_eq!(drops, vec![&DropTarget::Merge("b".into())]);
        let effects = effects.borrow();
        let [
            Effect::Committed {
                merged: Some(folder),
            },
        ] = effects.as_slice()
        else {
            panic!("{effects:?}; actual local moves {recorded:?}");
        };
        let state = state.borrow();
        assert_eq!(
            state
                .0
                .row(folder)
                .unwrap()
                .children
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["b", "a"]
        );
        assert!(!state.0.has_active_reorder());
    }
    #[gpui::test]
    fn stale_menu_projection_dismisses_exact_original_ticket_from_new_frame(
        cx: &mut TestAppContext,
    ) {
        use crate::launcher::menu::{Frame, MenuOwner};
        cx.update(lawn_toolkit::ui::init);
        let mut model = Model::new(Layout::default());
        model.reconcile(vec![InstalledApp {
            id: "fixture".into(),
            name: "Fixture".into(),
            ..Default::default()
        }]);
        let old = ViewPin {
            context: ContextPin {
                authority: 1,
                session: 1,
                output: 1,
            },
            context_revision: 1,
            catalog: 2,
            frame: 3,
        };
        let current = ViewPin { frame: 4, ..old };
        let scope = MenuScope::Root;
        let visible = vec!["fixture".into()];
        let frame = Frame {
            pin: old,
            scope: &scope,
            visible: &visible,
            has_categories: true,
            categories_control_visible: true,
        };
        let target = MenuTarget::Item {
            scope: scope.clone(),
            id: "fixture".into(),
        };
        let mut owner = MenuOwner::default();
        let menu = owner.open(&frame, &model, None, target.clone()).unwrap();
        let ticket = menu.ticket();
        let snapshot = Snapshot::from_model(current, Style::Classic, &model, 0, None, true)
            .with_menu(menu, (80, 80));
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let capture = emitted.clone();
        let (_, visual) = cx.add_window_view(move |w, cx| {
            LauncherView::new(
                snapshot,
                Rc::new(move |event, _| capture.borrow_mut().push(event)),
                w,
                cx,
            )
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.debug_bounds("launcher-menu-choice-0").is_none());
        visual.simulate_click(gpui::point(px(2.), px(2.)), Modifiers::default());
        assert_eq!(
            &*emitted.borrow(),
            &[Intent {
                pin: current,
                operation: Op::DismissMenu {
                    ticket,
                    opened: old
                }
            }]
        );
        assert!(owner.close(ticket, old));
        let next = Frame {
            pin: current,
            ..frame
        };
        let replacement = owner.open(&next, &model, None, target).unwrap();
        assert!(!owner.close(ticket, old));
        assert!(owner.close(replacement.ticket(), current));
    }
    #[gpui::test]
    fn actual_local_wheel_page_and_focused_arrow_only_emit_typed_current_intents(
        cx: &mut TestAppContext,
    ) {
        cx.update(lawn_toolkit::ui::init);
        let mut model = Model::new(Layout::default());
        model.reconcile(
            (0..70)
                .map(|i| InstalledApp {
                    id: format!("fixture-{i:02}"),
                    name: format!("Fixture {i:02}"),
                    ..Default::default()
                })
                .collect(),
        );
        let pin = ViewPin {
            context: ContextPin {
                authority: 1,
                session: 1,
                output: 1,
            },
            context_revision: 1,
            catalog: 2,
            frame: 3,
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
            .debug_bounds("launcher-tile-bounds-fixture-00")
            .unwrap();
        let pos = gpui::point(
            tile.left() + tile.size.width / 2.,
            tile.top() + tile.size.height / 2.,
        );
        visual.simulate_mouse_move(pos, None, Modifiers::default());
        for n in 0..3 {
            visual.simulate_event(gpui::ScrollEvent {
                position: pos,
                delta: gpui::ScrollDelta::Lines(gpui::point(0., -1.)),
                modifiers: Modifiers::default(),
                touch_phase: gpui::TouchPhase::Moved,
                source: gpui::ScrollSource::Pointer,
            });
            assert_eq!(emitted.borrow().len(), if n < 2 { 0 } else { 1 });
        }
        assert_eq!(
            emitted.borrow().last(),
            Some(&Intent {
                pin,
                operation: Op::Page(1)
            })
        );
        visual.simulate_event(gpui::ScrollEvent {
            position: pos,
            delta: gpui::ScrollDelta::Pages(gpui::point(0., -1.)),
            modifiers: Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        assert_eq!(emitted.borrow().len(), 1);
        let next = ViewPin { frame: 4, ..pin };
        let snapshot = Snapshot::from_model(next, Style::Classic, &model, 1, None, true);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(snapshot, w, cx)));
        visual.update(|w, cx| {
            let focus = host.read(cx).focus_handle();
            w.focus(&focus, cx);
            w.draw(cx).clear(cx);
        });
        visual.simulate_keystrokes("right");
        assert_eq!(
            emitted.borrow().last(),
            Some(&Intent {
                pin: next,
                operation: Op::Navigate {
                    scope: MenuScope::Root,
                    direction: Direction::Right,
                    selected: None
                }
            })
        );
        assert_eq!(emitted.borrow().len(), 2);
    }
    #[gpui::test]
    fn unknown_catalog_focused_escape_still_emits_exact_dismiss(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let model = Model::new(Layout::default());
        let pin = ViewPin {
            context: ContextPin {
                authority: 1,
                session: 1,
                output: 1,
            },
            context_revision: 1,
            catalog: 2,
            frame: 3,
        };
        let snapshot = Snapshot::from_model(pin, Style::Classic, &model, 0, None, false);
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let capture = emitted.clone();
        let (host, visual) = cx.add_window_view(move |w, cx| {
            LauncherView::new(
                snapshot,
                Rc::new(move |e, _| capture.borrow_mut().push(e)),
                w,
                cx,
            )
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| {
            let focus = host.read(cx).focus_handle();
            w.focus(&focus, cx);
            w.draw(cx).clear(cx);
        });
        visual.simulate_keystrokes("escape");
        assert_eq!(
            &*emitted.borrow(),
            &[Intent {
                pin,
                operation: Op::DismissLauncher
            }]
        );
    }
    #[gpui::test]
    fn contradictory_same_pin_resize_revokes_old_wheel_before_new_frame(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let mut model = Model::new(Layout::default());
        model.reconcile(
            (0..70)
                .map(|i| InstalledApp {
                    id: format!("fixture-{i:02}"),
                    name: format!("Fixture {i:02}"),
                    ..Default::default()
                })
                .collect(),
        );
        let pin = ViewPin {
            context: ContextPin {
                authority: 1,
                session: 1,
                output: 1,
            },
            context_revision: 1,
            catalog: 2,
            frame: 3,
        };
        let snapshot = Snapshot::from_model(pin, Style::Classic, &model, 0, None, true);
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let capture = emitted.clone();
        let (host, visual) = cx.add_window_view(move |w, cx| {
            LauncherView::new(
                snapshot,
                Rc::new(move |e, _| capture.borrow_mut().push(e)),
                w,
                cx,
            )
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let pos = gpui::point(px(200.), px(200.));
        let scroll = |delta| gpui::ScrollEvent {
            position: pos,
            delta,
            modifiers: Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        };
        visual.simulate_mouse_move(pos, None, Modifiers::default());
        visual.simulate_event(scroll(gpui::ScrollDelta::Lines(gpui::point(0., -2.))));
        assert!(emitted.borrow().is_empty());
        visual.simulate_resize(gpui::size(px(500.), px(400.)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_event(scroll(gpui::ScrollDelta::Pages(gpui::point(0., -1.))));
        assert!(emitted.borrow().is_empty());
        let next = ViewPin { frame: 4, ..pin };
        let snapshot = Snapshot::from_model(next, Style::Classic, &model, 0, None, true);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(snapshot, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_event(scroll(gpui::ScrollDelta::Pages(gpui::point(0., -1.))));
        assert_eq!(
            &*emitted.borrow(),
            &[Intent {
                pin: next,
                operation: Op::Page(1)
            }]
        );
    }
    #[gpui::test]
    fn actual_local_folder_title_rename_ime_and_explicit_apply_once(cx: &mut TestAppContext) {
        use crate::launcher::rename::{Frame as RenameFrame, Outcome, RenameOwner};
        use gpui::EntityInputHandler;
        cx.update(lawn_toolkit::ui::init);
        let mut model = Model::new(Layout::default());
        model.reconcile(vec![
            InstalledApp {
                id: "a".into(),
                name: "A".into(),
                ..Default::default()
            },
            InstalledApp {
                id: "b".into(),
                name: "B".into(),
                ..Default::default()
            },
        ]);
        let folder = model.create_folder("a", "Original").unwrap();
        assert!(model.move_to_folder("b", &folder));
        let pin = ViewPin {
            context: ContextPin {
                authority: 1,
                session: 1,
                output: 1,
            },
            context_revision: 1,
            catalog: 2,
            frame: 3,
        };
        let snapshot = Snapshot::from_model(
            pin,
            Style::Fullscreen(Margins::default()),
            &model,
            0,
            None,
            true,
        )
        .with_folder(folder.clone(), 0, None);
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let capture = emitted.clone();
        let (host, visual) = cx.add_window_view(move |w, cx| {
            LauncherView::new(
                snapshot,
                Rc::new(move |e, _| capture.borrow_mut().push(e)),
                w,
                cx,
            )
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let title = visual.debug_bounds("launcher-folder-title").unwrap();
        visual.simulate_click(
            gpui::point(
                title.left() + title.size.width / 2.,
                title.top() + title.size.height / 2.,
            ),
            Modifiers::default(),
        );
        assert_eq!(
            &*emitted.borrow(),
            &[Intent {
                pin,
                operation: Op::RequestRename(folder.clone())
            }]
        );
        let scope = MenuScope::Folder(folder.clone());
        let visible = vec!["a".into(), "b".into()];
        let f = RenameFrame {
            pin,
            scope: &scope,
            visible: &visible,
            title_visible: true,
        };
        let mut owner = RenameOwner::default();
        let draft = owner.open(&model, &f, &folder).unwrap();
        let ticket = draft.ticket();
        let snapshot = Snapshot::from_model(
            pin,
            Style::Fullscreen(Margins::default()),
            &model,
            0,
            None,
            true,
        )
        .with_folder(folder.clone(), 0, None)
        .with_rename(draft);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(snapshot, w, cx)));
        visual.update(|_, cx| {
            let input = host.read(cx).rename_field.as_ref().unwrap().input.clone();
            input.update(cx, |_, cx| {
                cx.emit(InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                })
            });
        });
        assert_eq!(emitted.borrow().len(), 1); // no actual local editor focus
        visual.update(|w, cx| {
            let focus = host.read(cx).rename_focus_handle(cx).unwrap();
            w.focus(&focus, cx);
            w.draw(cx).clear(cx);
        });
        visual.update(|_, cx| {
            let input = host.read(cx).rename_field.as_ref().unwrap().input.clone();
            input.update(cx, |_, cx| {
                cx.emit(InputEvent::PressEnter {
                    secondary: true,
                    shift: false,
                });
                cx.emit(InputEvent::PressEnter {
                    secondary: false,
                    shift: true,
                });
            });
        });
        assert_eq!(emitted.borrow().len(), 1);
        visual.update(|w, cx| {
            let input = host.read(cx).rename_field.as_ref().unwrap().input.clone();
            input.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(None, "仮", None, w, cx);
                assert!(state.is_composing());
                cx.emit(InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                });
            });
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert_eq!(emitted.borrow().len(), 1); // preedit Enter never commits
        visual.update(|w, cx| {
            let input = host.read(cx).rename_field.as_ref().unwrap().input.clone();
            input.update(cx, |state, cx| {
                state.unmark_text(w, cx);
                state.set_value("Renamed", w, cx);
            });
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert_eq!(emitted.borrow().len(), 1); // Change/blur never commits
        let apply = visual.debug_bounds("launcher-rename-apply").unwrap();
        let pos = gpui::point(
            apply.left() + apply.size.width / 2.,
            apply.top() + apply.size.height / 2.,
        );
        visual.simulate_click(pos, Modifiers::default());
        visual.simulate_click(pos, Modifiers::default());
        assert_eq!(emitted.borrow().len(), 2);
        assert_eq!(
            emitted.borrow().last(),
            Some(&Intent {
                pin,
                operation: Op::RenameApply {
                    ticket,
                    opened: pin,
                    folder: folder.clone(),
                    name: "Renamed".into()
                }
            })
        );
        assert_eq!(
            owner.apply(&mut model, &f, ticket, "Renamed"),
            Outcome::Changed
        );
        assert_eq!(model.row(&folder).unwrap().name, "Renamed");
    }
    #[gpui::test]
    fn stale_rename_modal_cancel_uses_original_ticket_and_current_pin(cx: &mut TestAppContext) {
        use crate::launcher::rename::{Frame as RenameFrame, RenameOwner};
        cx.update(lawn_toolkit::ui::init);
        let mut model = Model::new(Layout::default());
        model.reconcile(vec![InstalledApp {
            id: "a".into(),
            name: "A".into(),
            ..Default::default()
        }]);
        let folder = model.create_folder("a", "Original").unwrap();
        let old = ViewPin {
            context: ContextPin {
                authority: 1,
                session: 1,
                output: 1,
            },
            context_revision: 1,
            catalog: 2,
            frame: 3,
        };
        let current = ViewPin { frame: 4, ..old };
        let scope = MenuScope::Folder(folder.clone());
        let visible = vec!["a".into()];
        let f = RenameFrame {
            pin: old,
            scope: &scope,
            visible: &visible,
            title_visible: true,
        };
        let mut owner = RenameOwner::default();
        let draft = owner.open(&model, &f, &folder).unwrap();
        let ticket = draft.ticket();
        let snapshot = Snapshot::from_model(
            current,
            Style::Fullscreen(Margins::default()),
            &model,
            0,
            None,
            true,
        )
        .with_folder(folder.clone(), 0, None)
        .with_rename(draft);
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let capture = emitted.clone();
        let (_, visual) = cx.add_window_view(move |w, cx| {
            LauncherView::new(
                snapshot,
                Rc::new(move |e, _| capture.borrow_mut().push(e)),
                w,
                cx,
            )
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.debug_bounds("launcher-rename-apply").is_none());
        let cancel = visual.debug_bounds("launcher-rename-cancel").unwrap();
        visual.simulate_click(
            gpui::point(
                cancel.left() + cancel.size.width / 2.,
                cancel.top() + cancel.size.height / 2.,
            ),
            Modifiers::default(),
        );
        assert_eq!(
            &*emitted.borrow(),
            &[Intent {
                pin: current,
                operation: Op::RenameCancel {
                    ticket,
                    opened: old
                }
            }]
        );
        assert!(owner.cancel(ticket, old));
        let next = RenameFrame { pin: current, ..f };
        let replacement = owner.open(&model, &next, &folder).unwrap();
        assert!(!owner.cancel(ticket, old));
        assert!(owner.cancel(replacement.ticket(), current));
        assert_eq!(model.row(&folder).unwrap().name, "Original");
    }
    #[gpui::test]
    fn same_pin_rename_geometry_aba_retires_editor_and_cancel_stays_one_shot(
        cx: &mut TestAppContext,
    ) {
        use crate::launcher::rename::{Frame as RenameFrame, RenameOwner};
        cx.update(lawn_toolkit::ui::init);
        let mut model = Model::new(Layout::default());
        model.reconcile(vec![InstalledApp {
            id: "a".into(),
            name: "A".into(),
            ..Default::default()
        }]);
        let folder = model.create_folder("a", "Original").unwrap();
        let pin = ViewPin {
            context: ContextPin {
                authority: 1,
                session: 1,
                output: 1,
            },
            context_revision: 1,
            catalog: 2,
            frame: 3,
        };
        let scope = MenuScope::Folder(folder.clone());
        let visible = vec!["a".into()];
        let f = RenameFrame {
            pin,
            scope: &scope,
            visible: &visible,
            title_visible: true,
        };
        let mut owner = RenameOwner::default();
        let draft = owner.open(&model, &f, &folder).unwrap();
        let ticket = draft.ticket();
        let old_presentation = draft.clone();
        let snapshot = Snapshot::from_model(
            pin,
            Style::Fullscreen(Margins::default()),
            &model,
            0,
            None,
            true,
        )
        .with_folder(folder.clone(), 0, None);
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let capture = emitted.clone();
        let (host, visual) = cx.add_window_view(move |w, cx| {
            LauncherView::new(
                snapshot,
                Rc::new(move |e, _| capture.borrow_mut().push(e)),
                w,
                cx,
            )
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let original_size = visual.update(|w, _| w.bounds().size);
        let snapshot = Snapshot::from_model(
            pin,
            Style::Fullscreen(Margins::default()),
            &model,
            0,
            None,
            true,
        )
        .with_folder(folder.clone(), 0, None)
        .with_rename(draft);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(snapshot, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.debug_bounds("launcher-rename-apply").is_some());
        // Actual painted stock button width must accommodate measured text
        // and two logical pixels of layout/rounding reserve.
        let cancel = visual.debug_bounds("launcher-rename-cancel").unwrap();
        let need = visual.update(|w, cx| {
            lawn_toolkit::ui::button::size_for_label(
                Label::new("Cancel").size_hint(w, cx),
                Theme::current(cx),
            )
            .width
            .ceil() as f32
                + 2.
        });
        assert!(
            f32::from(cancel.size.width) >= need,
            "Cancel actual width {:?}, measured content target {need}",
            cancel.size.width
        );
        let old_input =
            visual.update(|_, cx| host.read(cx).rename_field.as_ref().unwrap().input.clone());
        visual.simulate_resize(gpui::size(px(500.), px(400.)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.debug_bounds("launcher-rename-apply").is_none());
        visual.simulate_resize(original_size);
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.debug_bounds("launcher-rename-apply").is_none());
        visual.update(|w, cx| {
            old_input.update(cx, |state, cx| {
                state.set_value("Stale", w, cx);
                cx.emit(InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                });
            });
        });
        assert!(emitted.borrow().is_empty());
        let cancel = visual.debug_bounds("launcher-rename-cancel").unwrap();
        let point = gpui::point(
            cancel.left() + cancel.size.width / 2.,
            cancel.top() + cancel.size.height / 2.,
        );
        visual.simulate_click(point, Modifiers::default());
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_click(point, Modifiers::default());
        assert_eq!(
            &*emitted.borrow(),
            &[Intent {
                pin,
                operation: Op::RenameCancel {
                    ticket,
                    opened: pin
                }
            }]
        );
        assert!(owner.cancel(ticket, pin));
        let base = Snapshot::from_model(
            pin,
            Style::Fullscreen(Margins::default()),
            &model,
            0,
            None,
            true,
        )
        .with_folder(folder.clone(), 0, None);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(base.clone(), w, cx)));
        visual.update(|w, cx| {
            host.update(cx, |v, cx| {
                v.replace_snapshot(base.clone().with_rename(old_presentation), w, cx)
            })
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.debug_bounds("launcher-rename-apply").is_none());
        let replacement = owner.open(&model, &f, &folder).unwrap();
        let replacement_ticket = replacement.ticket();
        visual.update(|w, cx| {
            host.update(cx, |v, cx| {
                v.replace_snapshot(base.with_rename(replacement), w, cx)
            })
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.debug_bounds("launcher-rename-apply").is_some());
        assert_eq!(model.row(&folder).unwrap().name, "Original");
        visual.update(|w, cx| {
            let field = host.read(cx).rename_field.as_ref().unwrap().input.clone();
            field.update(cx, |state, cx| state.set_value("Keyboard", w, cx));
            let focus = host.read(cx).rename_focus_handle(cx).unwrap();
            w.focus(&focus, cx);
            w.draw(cx).clear(cx);
        });
        visual.simulate_keystrokes("enter");
        visual.simulate_keystrokes("enter");
        assert_eq!(emitted.borrow().len(), 2);
        assert_eq!(
            emitted.borrow().last(),
            Some(&Intent {
                pin,
                operation: Op::RenameApply {
                    ticket: replacement_ticket,
                    opened: pin,
                    folder: folder.clone(),
                    name: "Keyboard".into()
                }
            })
        );
        assert_eq!(
            owner.apply(&mut model, &f, replacement_ticket, "Keyboard"),
            crate::launcher::rename::Outcome::Changed
        );
        assert_eq!(model.row(&folder).unwrap().name, "Keyboard");
    }
    struct SearchFixture {
        gate: crate::launcher::search::SearchSession,
        model: Model,
        nav: crate::launcher::navigation::Navigation,
        selected: crate::launcher::navigation::StableSelection,
        applied: usize,
        apply_attempts: usize,
    }
    impl SearchFixture {
        fn new() -> Self {
            let mut model = Model::new(Layout::default());
            model.reconcile(vec![
                InstalledApp {
                    id: "a".into(),
                    name: "Alpha".into(),
                    ..Default::default()
                },
                InstalledApp {
                    id: "b".into(),
                    name: "Needle".into(),
                    ..Default::default()
                },
                InstalledApp {
                    id: "c".into(),
                    name: "Zulu".into(),
                    ..Default::default()
                },
            ]);
            let mut nav = crate::launcher::navigation::Navigation::default();
            nav.selected = Some(2);
            let mut selected = crate::launcher::navigation::StableSelection::default();
            selected.capture(&model.visible_rows(), nav.selected);
            Self {
                gate: Default::default(),
                model,
                nav,
                selected,
                applied: 0,
                apply_attempts: 0,
            }
        }
        fn snapshot(&self, pin: ViewPin, drag: bool) -> Snapshot {
            let rows = self.model.visible_rows();
            Snapshot::from_model(
                pin,
                Style::Fullscreen(Margins::default()),
                &self.model,
                self.nav.page,
                self.nav
                    .selected
                    .and_then(|i| rows.get(i))
                    .map(|r| r.id.clone()),
                true,
            )
            .with_search_dragging(drag)
        }
    }
    impl SearchHost for SearchFixture {
        fn observe(&mut self, f: SearchFrame, now: Instant) -> bool {
            self.gate.observe(f, now)
        }
        fn revoke_exact(&mut self, frame: &SearchFrame) {
            self.gate.revoke_exact(frame);
        }
        fn editor_value(&self, f: &SearchFrame) -> Option<String> {
            self.gate.editor_value(f).map(str::to_owned)
        }
        fn edit(
            &mut self,
            f: &SearchFrame,
            text: &str,
            composing: bool,
            now: Instant,
        ) -> Option<SearchTicket> {
            self.gate.edit(f, text, composing, now)
        }
        fn deadline(&self, f: &SearchFrame, t: SearchTicket) -> Option<Instant> {
            self.gate.deadline(f, t)
        }
        fn apply(
            &mut self,
            f: &SearchFrame,
            t: SearchTicket,
            now: Instant,
            flush: bool,
            _: &mut App,
        ) -> SearchOutcome {
            self.apply_attempts += 1;
            let result = self.gate.apply(
                f,
                t,
                now,
                flush,
                &mut self.model,
                &mut self.nav,
                &mut self.selected,
                Model::visible_rows,
            );
            if result == SearchOutcome::Changed {
                self.applied += 1;
            }
            result
        }
        fn category(
            &mut self,
            f: &SearchFrame,
            category: &str,
            now: Instant,
            _: &mut App,
        ) -> SearchOutcome {
            self.gate.category(
                f,
                category,
                now,
                &mut self.model,
                &mut self.nav,
                &mut self.selected,
                Model::visible_rows,
            )
        }
    }
    fn exercise_root_type_to_search(cx: &mut TestAppContext, style: Style) {
        use std::time::Duration;
        cx.update(lawn_toolkit::ui::init);
        let owner = Rc::new(RefCell::new(SearchFixture::new()));
        let bridge: SearchBridge = owner.clone();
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
        let mut snapshot = owner.borrow().snapshot(pin, false);
        snapshot.style = style;
        let intents = Rc::new(RefCell::new(Vec::new()));
        let capture = intents.clone();
        let (host, visual) = cx.add_window_view(move |w, cx| {
            LauncherView::new(
                snapshot,
                Rc::new(move |i, _| capture.borrow_mut().push(i)),
                w,
                cx,
            )
            .with_search_bridge(bridge)
        });
        visual.update(|w, cx| {
            w.focus(&host.read(cx).focus_handle(), cx);
            w.draw(cx).clear(cx);
        });
        let executor = visual.update(|_, cx| cx.background_executor().clone());
        let old_key = visual.update(|w, cx| {
            let view = host.read(cx);
            assert!(view.focus.is_focused(w));
            assert!(!view.search.read(cx).focus_handle(cx).is_focused(w));
            view.root_search_key.as_ref().unwrap().clone()
        });

        // A printable shifted key is consumed once by the actual focused root
        // and transferred to the stock editor. GPUI dispatches native text
        // only when the originating key still propagates.
        visual.simulate_keystrokes("shift-n");
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let first = visual.update(|w, cx| {
            let view = host.read(cx);
            assert_eq!(view.search.read(cx).value().as_str(), "N");
            assert!(view.search.read(cx).focus_handle(cx).is_focused(w));
            view.search_pending.unwrap()
        });
        assert_eq!(owner.borrow().model.query(), "");
        assert_eq!(owner.borrow().applied, 0);

        // Subsequent input follows the focused editor's actual GPUI input
        // handler, not the root handoff or a second synthetic insertion.
        visual.simulate_keystrokes("e");
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let second = visual.update(|w, cx| {
            let view = host.read(cx);
            assert_eq!(view.search.read(cx).value().as_str(), "Ne");
            assert!(view.search.read(cx).focus_handle(cx).is_focused(w));
            view.search_pending.unwrap()
        });
        assert_ne!(first, second);
        assert!(intents.borrow().is_empty());

        // A root re-focus before the exact owner's debounce must not append
        // through the retired search handoff, or destroy its pending draft.
        visual.update(|w, cx| {
            w.focus(&host.read(cx).focus_handle(), cx);
            w.draw(cx).clear(cx);
        });
        visual.simulate_keystrokes("x");
        assert_eq!(
            visual.update(|_, cx| {
                let view = host.read(cx);
                (
                    view.search.read(cx).value().to_string(),
                    view.search_pending,
                )
            }),
            ("Ne".into(), Some(second))
        );
        executor.advance_clock(Duration::from_millis(149));
        visual.run_until_parked();
        assert_eq!(owner.borrow().applied, 0);
        executor.advance_clock(Duration::from_millis(1));
        visual.run_until_parked();
        assert_eq!(owner.borrow().model.query(), "Ne");
        assert_eq!(owner.borrow().applied, 1);
        assert!(intents.borrow().is_empty());

        let mut snapshot = owner.borrow().snapshot(ViewPin { frame: 7, ..pin }, false);
        snapshot.style = style;
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(snapshot, w, cx)));
        visual.update(|w, cx| {
            w.focus(&host.read(cx).focus_handle(), cx);
            w.draw(cx).clear(cx);
        });
        visual.update(|w, cx| {
            host.update(cx, |view, cx| {
                assert!(view.root_search_key.is_some());
                assert!(!view.type_to_search(
                    &old_key,
                    &gpui::KeyDownEvent {
                        keystroke: gpui::Keystroke {
                            modifiers: Modifiers::default(),
                            key: "x".into(),
                            key_char: Some("x".into()),
                        },
                        is_held: false,
                        prefer_character_input: false,
                    },
                    w,
                    cx,
                ));
                assert_eq!(view.search.read(cx).value().as_str(), "Ne");
            })
        });
    }

    #[gpui::test]
    fn classic_root_type_to_search_once_then_native_editor_debounce(cx: &mut TestAppContext) {
        exercise_root_type_to_search(cx, Style::Classic);
    }

    #[gpui::test]
    fn fullscreen_root_type_to_search_once_then_native_editor_debounce(cx: &mut TestAppContext) {
        exercise_root_type_to_search(cx, Style::Fullscreen(Margins::default()));
    }

    #[gpui::test]
    fn root_type_to_search_without_bridge_emits_each_real_edit_once(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let mut model = Model::new(Layout::default());
        model.reconcile(vec![InstalledApp {
            id: "fixture".into(),
            name: "Fixture".into(),
            ..Default::default()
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
        let intents = Rc::new(RefCell::new(Vec::new()));
        let capture = intents.clone();
        let (host, visual) = cx.add_window_view(move |w, cx| {
            LauncherView::new(
                snapshot,
                Rc::new(move |i, _| capture.borrow_mut().push(i)),
                w,
                cx,
            )
        });
        visual.update(|w, cx| {
            w.focus(&host.read(cx).focus_handle(), cx);
            w.draw(cx).clear(cx);
        });
        visual.simulate_keystrokes("a");
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert_eq!(
            &*intents.borrow(),
            &[Intent {
                pin,
                operation: Op::Search("a".into()),
            }]
        );
        visual.simulate_keystrokes("b");
        assert_eq!(
            &*intents.borrow(),
            &[
                Intent {
                    pin,
                    operation: Op::Search("a".into()),
                },
                Intent {
                    pin,
                    operation: Op::Search("ab".into()),
                },
            ]
        );
    }

    #[gpui::test]
    fn root_type_to_search_rejects_shortcuts_unavailable_modal_and_held_gesture(
        cx: &mut TestAppContext,
    ) {
        use gpui::EntityInputHandler;
        cx.update(lawn_toolkit::ui::init);
        let owner = Rc::new(RefCell::new(SearchFixture::new()));
        let bridge: SearchBridge = owner.clone();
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
        let snapshot = owner.borrow().snapshot(pin, false);
        let drag = DragBridge {
            begin: Rc::new(|_, _| None),
            hover: Rc::new(|_, _| {}),
            drop_at: Rc::new(|_, _| {}),
            cancel: Rc::new(|_, _| {}),
        };
        let intents = Rc::new(RefCell::new(Vec::new()));
        let capture = intents.clone();
        let (host, visual) = cx.add_window_view(move |w, cx| {
            LauncherView::new(
                snapshot,
                Rc::new(move |i, _| capture.borrow_mut().push(i)),
                w,
                cx,
            )
            .with_search_bridge(bridge)
            .with_drag_bridge(drag)
        });
        visual.update(|w, cx| {
            w.focus(&host.read(cx).focus_handle(), cx);
            w.draw(cx).clear(cx);
        });
        let event = |modifiers: Modifiers, key: &str, text: &str| gpui::KeyDownEvent {
            keystroke: gpui::Keystroke {
                modifiers,
                key: key.into(),
                key_char: Some(text.into()),
            },
            is_held: false,
            prefer_character_input: false,
        };
        for modifiers in [
            Modifiers {
                control: true,
                ..Default::default()
            },
            Modifiers {
                alt: true,
                ..Default::default()
            },
            Modifiers {
                platform: true,
                ..Default::default()
            },
            Modifiers {
                function: true,
                ..Default::default()
            },
        ] {
            visual.simulate_event(event(modifiers, "x", "x"));
        }
        visual.simulate_event(event(Modifiers::default(), "enter", "\n"));
        visual.simulate_event(event(Modifiers::default(), "x", "\u{0007}"));
        assert!(visual.update(|w, cx| {
            let view = host.read(cx);
            view.focus.is_focused(w)
                && view.search.read(cx).value().is_empty()
                && view.search_pending.is_none()
        }));
        assert!(intents.borrow().is_empty());

        // A same-pin actual resize retires the Search/Wheel projection;
        // restoring the old geometry alone cannot re-admit a root key.
        let original_size = visual.update(|w, _| w.bounds().size);
        visual.simulate_resize(gpui::size(px(500.), px(400.)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_resize(original_size);
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.update(|_, cx| host.read(cx).root_search_key.is_none()));
        visual.simulate_event(event(Modifiers::default(), "x", "x"));
        assert!(visual.update(|_, cx| host.read(cx).search.read(cx).value().is_empty()));

        let fresh = owner.borrow().snapshot(ViewPin { frame: 7, ..pin }, false);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(fresh, w, cx)));
        visual.update(|w, cx| {
            w.focus(&host.read(cx).focus_handle(), cx);
            w.draw(cx).clear(cx);
            assert!(host.read(cx).root_search_key.is_some());
        });
        let blank = visual.update(|_, cx| {
            let view = host.read(cx);
            let frame = view.blank_paint.as_ref().unwrap().frame().unwrap();
            let p = point(frame.root.left() + px(2.), frame.root.top() + px(2.));
            assert!(frame.hit(p));
            p
        });
        visual.simulate_mouse_down(blank, MouseButton::Left, Modifiers::default());
        assert!(visual.update(|_, cx| host.read(cx).blank_press.is_some()));
        visual.simulate_event(event(Modifiers::default(), "x", "x"));
        visual.simulate_mouse_up(blank, MouseButton::Left, Modifiers::default());
        assert!(visual.update(|_, cx| {
            let view = host.read(cx);
            view.blank_press.is_none()
                && view.search.read(cx).value().is_empty()
                && view.search_pending.is_none()
        }));
        assert!(intents.borrow().is_empty());

        // Actual GPUI drag before the owner publishes its Drag frame.
        let a = visual.debug_bounds("launcher-drag-icon-a").unwrap();
        let tile = point(a.left() + a.size.width / 2., a.top() + a.size.height / 2.);
        let no_mod = Modifiers::default();
        visual.simulate_mouse_move(tile, None, no_mod);
        visual.simulate_mouse_down(tile, MouseButton::Left, no_mod);
        visual.simulate_mouse_move(point(tile.x + px(30.), tile.y), MouseButton::Left, no_mod);
        assert!(visual.update(|_, cx| cx.has_active_drag()));
        visual.update(|w, cx| {
            w.focus(&host.read(cx).focus_handle(), cx);
            w.draw(cx).clear(cx);
        });
        visual.simulate_event(event(no_mod, "x", "x"));
        assert!(visual.update(|_, cx| host.read(cx).search.read(cx).value().is_empty()));
        visual.simulate_mouse_move(blank, MouseButton::Left, no_mod);
        visual.simulate_mouse_up(blank, MouseButton::Left, no_mod);
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(intents.borrow().is_empty());

        let covered = owner
            .borrow()
            .snapshot(ViewPin { frame: 8, ..pin }, false)
            .with_folder("missing-folder".into(), 0, None);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(covered, w, cx)));
        visual.update(|w, cx| {
            w.focus(&host.read(cx).focus_handle(), cx);
            w.draw(cx).clear(cx);
        });
        visual.simulate_event(event(Modifiers::default(), "x", "x"));
        assert!(visual.update(|_, cx| host.read(cx).root_search_key.is_none()));

        let mut unavailable = owner.borrow().snapshot(ViewPin { frame: 9, ..pin }, false);
        unavailable.catalog_ready = false;
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(unavailable, w, cx)));
        visual.update(|w, cx| {
            w.focus(&host.read(cx).focus_handle(), cx);
            w.draw(cx).clear(cx);
        });
        visual.simulate_event(event(Modifiers::default(), "x", "x"));
        assert!(visual.update(|_, cx| {
            let view = host.read(cx);
            view.root_search_key.is_none() && view.search.read(cx).value().is_empty()
        }));
        assert!(intents.borrow().is_empty());

        // A marked editor composition remains owned by its input handler.
        let current = owner.borrow().snapshot(ViewPin { frame: 10, ..pin }, false);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(current, w, cx)));
        let before = visual.update(|w, cx| {
            w.focus(&host.read(cx).focus_handle(), cx);
            w.draw(cx).clear(cx);
            let input = host.read(cx).search.clone();
            input.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(None, "仮", None, w, cx);
                assert!(state.is_composing());
                state.value().to_string()
            })
        });
        visual.simulate_event(event(no_mod, "x", "x"));
        assert!(visual.update(|_, cx| {
            let input = host.read(cx).search.read(cx);
            input.is_composing() && input.value().as_str() == before
        }));
        assert!(intents.borrow().is_empty());
    }

    #[gpui::test]
    fn search_bridge_preserves_committed_edit_during_drag_stale_echo_and_exact_category_clear(
        cx: &mut TestAppContext,
    ) {
        use std::time::Duration;
        cx.update(lawn_toolkit::ui::init);
        let owner = Rc::new(RefCell::new(SearchFixture::new()));
        let bridge: SearchBridge = owner.clone();
        let pin = ViewPin {
            context: ContextPin {
                authority: 1,
                session: 1,
                output: 1,
            },
            context_revision: 1,
            catalog: 2,
            frame: 3,
        };
        let snapshot = owner.borrow().snapshot(pin, false);
        let intents = Rc::new(RefCell::new(Vec::new()));
        let capture = intents.clone();
        let (host, visual) = cx.add_window_view(move |w, cx| {
            LauncherView::new(
                snapshot,
                Rc::new(move |i, _| capture.borrow_mut().push(i)),
                w,
                cx,
            )
            .with_search_bridge(bridge)
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let executor = visual.update(|_, cx| cx.background_executor().clone());
        let input = visual.update(|w, cx| {
            let input = host.read(cx).search.clone();
            let focus = input.read(cx).focus_handle(cx);
            w.focus(&focus, cx);
            input.update(cx, |state, cx| state.replace_all("Needle", w, cx));
            input
        });
        // replace_all is the toolkit committed-edit path; set_value intentionally
        // emits no Change. Explicit draw
        // and deterministic test scheduler make delayed publication causal.
        visual.run_until_parked();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.update(|_, cx| host.read(cx).search_pending.is_some()));
        let echo = owner.borrow().snapshot(pin, false);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(echo, w, cx)));
        assert_eq!(
            visual.update(|_, cx| input.read(cx).value().to_string()),
            "Needle"
        );
        executor.advance_clock(Duration::from_millis(149));
        visual.run_until_parked();
        assert_eq!(owner.borrow().model.query(), "");
        let mut older = owner.borrow().snapshot(ViewPin { frame: 2, ..pin }, false);
        older.catalog_ready = false;
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(older, w, cx)));
        let current = owner.borrow().snapshot(pin, false);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(current, w, cx)));
        assert!(visual.update(|_, cx| host.read(cx).search_pending.is_some()));
        assert_eq!(
            visual.update(|_, cx| input.read(cx).value().to_string()),
            "Needle"
        );
        assert!(owner.borrow_mut().model.begin_reorder());
        let drag_pin = ViewPin { frame: 4, ..pin };
        let drag = owner.borrow().snapshot(drag_pin, true);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(drag, w, cx)));
        executor.advance_clock(Duration::from_millis(500));
        visual.run_until_parked();
        assert_eq!(owner.borrow().applied, 0);
        assert_eq!(
            visual.update(|_, cx| input.read(cx).value().to_string()),
            "Needle"
        );
        assert!(owner.borrow_mut().model.end_reorder(false));
        let root_pin = ViewPin { frame: 5, ..pin };
        let root = owner.borrow().snapshot(root_pin, false);
        let stale = root.clone();
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(root, w, cx)));
        executor.advance_clock(Duration::from_millis(1));
        visual.run_until_parked();
        assert_eq!(owner.borrow().applied, 1);
        assert_eq!(owner.borrow().model.query(), "Needle");
        assert!(intents.borrow().is_empty()); // no automatic activation
        // Same old frame after the transaction is rejected, no stale model
        // echo can overwrite the committed input.
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(stale, w, cx)));
        assert_eq!(
            visual.update(|_, cx| input.read(cx).value().to_string()),
            "Needle"
        );
        let search_pin = ViewPin { frame: 6, ..pin };
        let projected = owner.borrow().snapshot(search_pin, false);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(projected, w, cx)));
        visual.update(|w, cx| {
            host.update(cx, |v, cx| {
                v.choose_search_category(crate::launcher::model::ALL, search_pin, w, cx)
            })
        });
        let owner_ref = owner.borrow();
        assert_eq!(owner_ref.model.query(), "");
        assert_eq!(owner_ref.nav.selected, Some(2));
        assert_eq!(owner_ref.model.visible_rows()[2].id, "c");
        assert!(intents.borrow().is_empty());
    }
    #[gpui::test]
    fn search_bridge_ime_is_not_overwritten_and_old_editor_cannot_commit_new_catalog(
        cx: &mut TestAppContext,
    ) {
        use gpui::EntityInputHandler;
        use std::time::Duration;
        cx.update(lawn_toolkit::ui::init);
        let owner = Rc::new(RefCell::new(SearchFixture::new()));
        let bridge: SearchBridge = owner.clone();
        let pin = ViewPin {
            context: ContextPin {
                authority: 1,
                session: 1,
                output: 1,
            },
            context_revision: 1,
            catalog: 2,
            frame: 3,
        };
        let snapshot = owner.borrow().snapshot(pin, false);
        let intents = Rc::new(RefCell::new(Vec::new()));
        let capture = intents.clone();
        let (host, visual) = cx.add_window_view(move |w, cx| {
            LauncherView::new(
                snapshot,
                Rc::new(move |i, _| capture.borrow_mut().push(i)),
                w,
                cx,
            )
            .with_search_bridge(bridge)
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let executor = visual.update(|_, cx| cx.background_executor().clone());
        let old = visual.update(|w, cx| {
            let input = host.read(cx).search.clone();
            let focus = input.read(cx).focus_handle(cx);
            w.focus(&focus, cx);
            input.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(None, "仮", None, w, cx);
                assert!(state.is_composing());
            });
            input
        });
        visual.run_until_parked();
        let echo = owner.borrow().snapshot(pin, false);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(echo, w, cx)));
        executor.advance_clock(Duration::from_millis(600));
        visual.run_until_parked();
        assert!(visual.update(|_, cx| old.read(cx).is_composing()));
        assert_eq!(owner.borrow().model.query(), "");
        let old_frame = visual.update(|_, cx| host.read(cx).search_observed.clone().unwrap());
        let replacement = ViewPin {
            catalog: 3,
            frame: 4,
            ..pin
        };
        let projection = owner.borrow().snapshot(replacement, false);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(projection, w, cx)));
        assert_ne!(
            visual.update(|_, cx| host.read(cx).search.entity_id()),
            old.entity_id()
        );
        let current_frame = visual.update(|_, cx| host.read(cx).search_observed.clone().unwrap());
        owner.borrow_mut().revoke_exact(&old_frame);
        assert_eq!(
            owner.borrow().editor_value(&current_frame).as_deref(),
            Some("")
        );
        visual.update(|w, cx| {
            old.update(cx, |state, cx| {
                state.unmark_text(w, cx);
                state.replace_all("Needle", w, cx);
                cx.emit(InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                });
            })
        });
        executor.advance_clock(Duration::from_millis(600));
        visual.run_until_parked();
        assert_eq!(owner.borrow().applied, 0);
        assert_eq!(owner.borrow().model.query(), "");
        let category_editor = visual.update(|w, cx| {
            let input = host.read(cx).search.clone();
            input.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(None, "仮", None, w, cx)
            });
            input
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.update(|_, cx| category_editor.read(cx).is_composing()));
        visual.update(|w, cx| {
            host.update(cx, |v, cx| {
                v.choose_search_category(crate::launcher::model::ALL, replacement, w, cx)
            })
        });
        assert_ne!(
            visual.update(|_, cx| host.read(cx).search.entity_id()),
            category_editor.entity_id()
        );
        visual.update(|w, cx| category_editor.update(cx, |state, cx| state.unmark_text(w, cx)));
        executor.advance_clock(Duration::from_millis(600));
        visual.run_until_parked();
        assert_eq!(owner.borrow().applied, 0);
        assert_eq!(owner.borrow().model.query(), "");
        assert!(intents.borrow().is_empty());
    }
    #[gpui::test]
    fn fullscreen_background_is_inert_during_search_ime_drag_and_modal(cx: &mut TestAppContext) {
        use gpui::EntityInputHandler;
        cx.update(lawn_toolkit::ui::init);
        let owner = Rc::new(RefCell::new(SearchFixture::new()));
        let bridge: SearchBridge = owner.clone();
        let pin = ViewPin {
            context: ContextPin {
                authority: 1,
                session: 1,
                output: 1,
            },
            context_revision: 1,
            catalog: 2,
            frame: 3,
        };
        let snapshot = owner.borrow().snapshot(pin, false);
        let drag = DragBridge {
            begin: Rc::new(|_, _| None),
            hover: Rc::new(|_, _| {}),
            drop_at: Rc::new(|_, _| {}),
            cancel: Rc::new(|_, _| {}),
        };
        let intents = Rc::new(RefCell::new(Vec::new()));
        let capture = intents.clone();
        let (host, visual) = cx.add_window_view(move |w, cx| {
            LauncherView::new(
                snapshot,
                Rc::new(move |i, _| capture.borrow_mut().push(i)),
                w,
                cx,
            )
            .with_search_bridge(bridge)
            .with_drag_bridge(drag)
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let blank = visual.update(|_, cx| {
            let frame = host.read(cx).blank_paint.as_ref().unwrap().frame().unwrap();
            let p = point(frame.root.left() + px(2.), frame.root.top() + px(2.));
            assert!(frame.hit(p));
            p
        });
        let no_mod = Modifiers::default();
        let a = visual.debug_bounds("launcher-drag-icon-a").unwrap();
        let tile = point(a.left() + a.size.width / 2., a.top() + a.size.height / 2.);
        visual.simulate_mouse_move(tile, None, no_mod);
        visual.simulate_mouse_down(tile, MouseButton::Left, no_mod);
        visual.simulate_mouse_move(point(tile.x + px(30.), tile.y), MouseButton::Left, no_mod);
        assert!(visual.update(|_, cx| cx.has_active_drag()));
        visual.simulate_mouse_move(blank, MouseButton::Left, no_mod);
        visual.simulate_mouse_up(blank, MouseButton::Left, no_mod);
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(intents.borrow().is_empty());

        // Entering composition after a real press invalidates that gesture
        // even before a different host projection is available.
        visual.simulate_mouse_down(blank, MouseButton::Left, no_mod);
        visual.update(|w, cx| {
            assert!(host.read(cx).blank_press.is_some());
            let input = host.read(cx).search.clone();
            let focus = input.read(cx).focus_handle(cx);
            w.focus(&focus, cx);
            input.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(None, "仮", None, w, cx);
                assert!(state.is_composing());
            });
        });
        visual.simulate_mouse_up(blank, MouseButton::Left, no_mod);
        assert!(intents.borrow().is_empty());
        visual.update(|w, cx| {
            let input = host.read(cx).search.clone();
            input.update(cx, |state, cx| {
                state.unmark_text(w, cx);
                state.replace_all("Needle", w, cx);
            });
        });
        visual.run_until_parked();
        visual.update(|w, cx| {
            assert!(host.read(cx).search_pending.is_some());
            w.draw(cx).clear(cx);
        });
        visual.simulate_click(blank, no_mod);
        assert!(intents.borrow().is_empty());

        let covered = owner
            .borrow()
            .snapshot(ViewPin { frame: 4, ..pin }, false)
            .with_folder("missing-folder".into(), 0, None);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(covered, w, cx)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.update(|_, cx| host.read(cx).blank_paint.is_none()));
        visual.simulate_click(blank, no_mod);
        assert!(
            !intents
                .borrow()
                .iter()
                .any(|i| i.operation == Op::DismissLauncher)
        );
    }

    #[gpui::test]
    fn active_local_gpui_drag_before_host_reprojection_blocks_search_enter(
        cx: &mut TestAppContext,
    ) {
        cx.update(lawn_toolkit::ui::init);
        let owner = Rc::new(RefCell::new(SearchFixture::new()));
        let bridge: SearchBridge = owner.clone();
        let pin = ViewPin {
            context: ContextPin {
                authority: 1,
                session: 1,
                output: 1,
            },
            context_revision: 1,
            catalog: 2,
            frame: 3,
        };
        let snapshot = owner.borrow().snapshot(pin, false);
        // A GPUI drag can appear before the actual Launcher owner accepts
        // the proposal and publishes a new Drag frame. No fabricated ticket.
        let drag = DragBridge {
            begin: Rc::new(|_, _| None),
            hover: Rc::new(|_, _| {}),
            drop_at: Rc::new(|_, _| {}),
            cancel: Rc::new(|_, _| {}),
        };
        let intents = Rc::new(RefCell::new(Vec::new()));
        let capture = intents.clone();
        let (host, visual) = cx.add_window_view(move |w, cx| {
            LauncherView::new(
                snapshot,
                Rc::new(move |i, _| capture.borrow_mut().push(i)),
                w,
                cx,
            )
            .with_search_bridge(bridge)
            .with_drag_bridge(drag)
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let a = visual.debug_bounds("launcher-drag-icon-a").unwrap();
        let start = gpui::point(a.left() + a.size.width / 2., a.top() + a.size.height / 2.);
        let moved = gpui::point(start.x + px(30.), start.y);
        visual.simulate_mouse_move(start, None, Modifiers::default());
        visual.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_move(moved, MouseButton::Left, Modifiers::default());
        visual.update(|w, cx| {
            assert!(cx.has_active_drag());
            let focus = host.read(cx).search.read(cx).focus_handle(cx);
            w.focus(&focus, cx);
            assert!(focus.is_focused(w));
            assert!(!host.read(cx).search_results_current(w, cx));
            host.update(cx, |view, cx| {
                view.on_search(
                    &InputEvent::PressEnter {
                        secondary: false,
                        shift: false,
                    },
                    w,
                    cx,
                )
            });
        });
        assert!(intents.borrow().is_empty());
        // The same local GPUI drag rejected by the owner has no Drag
        // ticket and need not produce a new host frame. A committed edit
        // must still be resumed once that real local drag ends.
        let executor = visual.update(|w, cx| {
            assert!(cx.has_active_drag());
            let input = host.read(cx).search.clone();
            input.update(cx, |state, cx| state.replace_all("Needle", w, cx));
            cx.background_executor().clone()
        });
        visual.run_until_parked();
        visual.update(|w, cx| {
            assert!(cx.has_active_drag());
            assert!(host.read(cx).search_pending.is_some());
            host.update(cx, |view, cx| {
                view.on_search(
                    &InputEvent::PressEnter {
                        secondary: false,
                        shift: false,
                    },
                    w,
                    cx,
                )
            });
            assert!(host.read(cx).search_blocked.is_some());
        });
        executor.advance_clock(std::time::Duration::from_millis(200));
        visual.run_until_parked();
        assert_eq!(owner.borrow().apply_attempts, 0);
        assert_eq!(owner.borrow().model.query(), "");
        visual.simulate_mouse_up(moved, MouseButton::Left, Modifiers::default());
        visual.update(|w, cx| {
            assert!(!cx.has_active_drag());
            assert_eq!(host.read(cx).snapshot.pin, pin);
            w.draw(cx).clear(cx);
        });
        executor.advance_clock(std::time::Duration::from_millis(1));
        visual.run_until_parked();
        assert_eq!(owner.borrow().apply_attempts, 1);
        assert_eq!(owner.borrow().applied, 1);
        assert_eq!(owner.borrow().model.query(), "Needle");
        assert!(intents.borrow().is_empty());
    }

    #[gpui::test]
    fn owner_waiting_search_never_rearms_on_same_frame(cx: &mut TestAppContext) {
        use std::time::Duration;
        cx.update(lawn_toolkit::ui::init);
        let owner = Rc::new(RefCell::new(SearchFixture::new()));
        let bridge: SearchBridge = owner.clone();
        let pin = ViewPin {
            context: ContextPin {
                authority: 1,
                session: 1,
                output: 1,
            },
            context_revision: 1,
            catalog: 2,
            frame: 3,
        };
        let snapshot = owner.borrow().snapshot(pin, false);
        let drag = DragBridge {
            begin: Rc::new(|_, _| None),
            hover: Rc::new(|_, _| {}),
            drop_at: Rc::new(|_, _| {}),
            cancel: Rc::new(|_, _| {}),
        };
        let intents = Rc::new(RefCell::new(Vec::new()));
        let capture = intents.clone();
        let (host, visual) = cx.add_window_view(move |w, cx| {
            LauncherView::new(
                snapshot,
                Rc::new(move |i, _| capture.borrow_mut().push(i)),
                w,
                cx,
            )
            .with_search_bridge(bridge)
            .with_drag_bridge(drag)
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let executor = visual.update(|w, cx| {
            let input = host.read(cx).search.clone();
            let focus = input.read(cx).focus_handle(cx);
            w.focus(&focus, cx);
            input.update(cx, |state, cx| state.replace_all("Needle", w, cx));
            cx.background_executor().clone()
        });
        visual.run_until_parked();
        assert!(owner.borrow_mut().model.begin_reorder());
        executor.advance_clock(Duration::from_millis(151));
        visual.run_until_parked();
        assert_eq!(owner.borrow().apply_attempts, 1);
        assert_eq!(owner.borrow().applied, 0);
        visual.update(|w, cx| {
            assert!(host.read(cx).search_blocked.is_some());
            // A queued Change carrying the exact unchanged editor text is
            // a programmatic echo, not a distinct committed user edit.
            host.update(cx, |view, cx| view.on_search(&InputEvent::Change, w, cx));
            assert!(host.read(cx).search_blocked.is_some());
        });
        // A later *rejected* local GPUI drag and explicit Enter while
        // that drag is active cannot downgrade the existing owner's wait.
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let a = visual.debug_bounds("launcher-drag-icon-a").unwrap();
        let start = gpui::point(a.left() + a.size.width / 2., a.top() + a.size.height / 2.);
        let moved = gpui::point(start.x + px(30.), start.y);
        visual.simulate_mouse_move(start, None, Modifiers::default());
        visual.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_move(moved, MouseButton::Left, Modifiers::default());
        visual.update(|w, cx| {
            assert!(cx.has_active_drag());
            let focus = host.read(cx).search.read(cx).focus_handle(cx);
            w.focus(&focus, cx);
            host.update(cx, |view, cx| {
                view.on_search(
                    &InputEvent::PressEnter {
                        secondary: false,
                        shift: false,
                    },
                    w,
                    cx,
                )
            });
        });
        assert_eq!(owner.borrow().apply_attempts, 1);
        visual.simulate_mouse_up(moved, MouseButton::Left, Modifiers::default());
        visual.update(|w, cx| {
            assert!(!cx.has_active_drag());
            assert_eq!(host.read(cx).snapshot.pin, pin);
            w.draw(cx).clear(cx);
        });
        // Without an actual new owner projection, repeated draws and clock
        // advances must not retry the blocked host request, even if its
        // transaction happens to have ended internally.
        assert!(owner.borrow_mut().model.end_reorder(false));
        for _ in 0..2 {
            visual.update(|w, cx| w.draw(cx).clear(cx));
            executor.advance_clock(Duration::from_millis(500));
            visual.run_until_parked();
        }
        assert_eq!(owner.borrow().apply_attempts, 1);
        assert_eq!(owner.borrow().model.query(), "");
        let fresh = owner.borrow().snapshot(ViewPin { frame: 4, ..pin }, false);
        visual.update(|w, cx| host.update(cx, |v, cx| v.replace_snapshot(fresh, w, cx)));
        executor.advance_clock(Duration::from_millis(1));
        visual.run_until_parked();
        assert_eq!(owner.borrow().apply_attempts, 2);
        assert_eq!(owner.borrow().applied, 1);
        assert_eq!(owner.borrow().model.query(), "Needle");
        assert!(intents.borrow().is_empty());
    }
}

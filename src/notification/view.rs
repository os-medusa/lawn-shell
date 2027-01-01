// SPDX-License-Identifier: GPL-3.0-only
//! Source-informed composition: lawn-compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321,
//! src/shell/notification/{notification_card,centre_card_content,notification_centre}.rs.
#[cfg(test)]
use super::model::MAX_ICON_NAME_BYTES;
use super::{
    admission::Controller,
    friendly_time::{Message, classify},
    markup::{ProjectionLimits, project_body},
    model::{Notification, simple_theme_name},
    presentation::{BannerKey, CARD_WIDTH, CentreEntry, FramePin, GAP, Stack, centre_entries},
    thumbnails::{RowImages, ThumbnailSnapshot},
};
use gpui::{AnyElement, ObjectFit, RenderImage, StyledImage, img};
use gpui::{
    App, Div, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
    Window, div, px,
};
use lawn_toolkit::base::locale::Locale;
use lawn_toolkit::ui::{
    button, controls,
    geometry::Color,
    label::{Label, Span},
    theme::Theme,
};
use lawn_toolkit::ui::{
    icon::{Icon, ThemeIcon, theme_icon_path},
    progress::{ProgressModel, progress},
};
use std::{cell::RefCell, collections::BTreeSet, rc::Rc, sync::Arc};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BannerOp {
    Click,
    Dismiss,
    Action(String),
    Hover(bool),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CentreOp {
    Close,
    Clear,
    Remove(Vec<usize>),
    ToggleGroup(String),
    ToggleDetail(usize),
    SetDnd { expected: bool, next: bool },
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Intent {
    Banner {
        frame: FramePin,
        key: BannerKey,
        op: BannerOp,
    },
    Centre {
        frame: FramePin,
        generation: u64,
        op: CentreOp,
    },
}
pub type Dispatch = Rc<dyn Fn(Intent, &mut App)>;
impl Intent {
    /// The foreground host must use the actual current admission controller
    /// and current model row, not a frame copied from an old callback.
    /// Pending frames, hidden controls and stale model generations are inert.
    pub fn admitted(
        &self,
        controller: &Controller,
        note: Option<(&Notification, u64)>,
        history_generation: u64,
        dnd: bool,
    ) -> bool {
        match self {
            Self::Banner { frame, key, op } => {
                let Some((note, generation)) = note else {
                    return false;
                };
                note.id == key.id
                    && generation == key.generation
                    && controller.banner_visible(*frame, *key)
                    && match op {
                        BannerOp::Action(action) => {
                            visible_actions(note).iter().any(|a| &a.key == action)
                        }
                        _ => true,
                    }
            }
            Self::Centre {
                frame,
                generation,
                op,
            } => {
                *generation == history_generation
                    && controller.centre_current(*frame, *generation)
                    && match op {
                        CentreOp::SetDnd { expected, .. } => *expected == dnd,
                        CentreOp::ToggleDetail(index) => {
                            controller.centre_row_visible(*frame, *generation, *index)
                        }
                        CentreOp::Remove(rows) => {
                            !rows.is_empty()
                                && rows.iter().all(|index| {
                                    controller.centre_row_visible(*frame, *generation, *index)
                                })
                        }
                        // Clear applies to the current center as a whole; a
                        // group toggle only changes its local view projection.
                        _ => true,
                    }
            }
        }
    }
}
fn preview(text: &str, limit: usize, lines: usize) -> String {
    let end = text.floor_char_boundary(text.len().min(limit));
    let prefix = &text[..end];
    let cut = prefix
        .match_indices('\n')
        .nth(lines.saturating_sub(1))
        .map_or(prefix.len(), |(i, _)| i);
    let mut out = prefix[..cut].to_owned();
    if cut < text.len() {
        out.push('…');
    }
    out
}
struct Text {
    app: Label,
    title: Label,
    body: Label,
}
fn labels(note: &Notification, detail: bool) -> Text {
    let mut app = Label::new(preview(&note.app_name, 4096, 1));
    app.set_weight(500);
    let mut title = Label::new(preview(&note.summary, 4096, 1));
    title.set_weight(600);
    let projection = project_body(
        &note.body,
        if detail {
            ProjectionLimits::details()
        } else {
            ProjectionLimits::default()
        },
    );
    let mut body = Label::default();
    if let [span] = projection.spans.as_slice()
        && !span.bold
        && !span.italic
        && !span.underline
    {
        body.set_text(&span.text);
    } else {
        body.set_spans(
            projection
                .spans
                .into_iter()
                .map(|span| Span {
                    text: span.text,
                    weight: if span.bold { 700 } else { 0 },
                    italic: span.italic,
                    underline: span.underline,
                    // No link, source-derived color, URI or clickable element.
                    ..Default::default()
                })
                .collect(),
        );
    }
    body.set_wrap(true);
    body.set_maximum_line_count(if detail { 1000 } else { 4 });
    Text { app, title, body }
}
fn rgba(color: Color) -> gpui::Rgba {
    color.into()
}
fn action_caption(label: &str) -> String {
    preview(label, 512, 1)
}
const ICON_SIZE: f64 = 38.;
const ICON_GAP: f64 = 11.;
const CARD_PAD_X: f64 = 14.;
const MAX_ICON_LOOKUPS: usize = 256;
const FALLBACK_ICON: &str = "preferences-desktop-notification";
const MAX_VISIBLE_ACTIONS: usize = 3;
const ACTION_GAP: f64 = 8.;
const ACTION_TOP_PAD: f64 = 4.;

/// The original Cutefish card shows at most three non-default actions.
/// Preserve the canonical model list; this is only the displayed subset.
pub fn visible_actions(note: &Notification) -> Vec<super::model::Action> {
    note.action_list()
        .into_iter()
        .take(MAX_VISIBLE_ACTIONS)
        .collect()
}
#[derive(Default)]
struct IconNames(RefCell<BTreeSet<String>>);
impl gpui::Global for IconNames {}
impl IconNames {
    fn admit(&self, name: &str) -> bool {
        if !simple_theme_name(name) {
            return false;
        }
        let mut names = self.0.borrow_mut();
        if names.contains(name) {
            return true;
        }
        if names.len() >= MAX_ICON_LOOKUPS {
            return false;
        }
        names.insert(name.to_owned());
        true
    }
}
/// Install one bounded name-admission cache in the shared Toolkit App.
/// The Toolkit itself owns the actual theme resolution/cache.
pub fn init_notification_icons(cx: &mut App) {
    if !cx.has_global::<IconNames>() {
        cx.set_global(IconNames::default());
    }
}
fn app_icon(note: &Notification, w: &mut Window, cx: &App) -> gpui::AnyElement {
    let Some(names) = cx.try_global::<IconNames>() else {
        // No theme lookup until the actual shared App installs the cache.
        return Icon::new("info", ICON_SIZE).element(cx);
    };
    let theme = Theme::current(cx);
    let scale = f64::from(w.scale_factor());
    let name: &str = if names.admit(&note.app_icon)
        && theme_icon_path(&theme.icon_theme, &note.app_icon, ICON_SIZE as i32, scale).is_some()
    {
        &note.app_icon
    } else {
        FALLBACK_ICON
    };
    if theme_icon_path(&theme.icon_theme, name, ICON_SIZE as i32, scale).is_some() {
        ThemeIcon::new(name, ICON_SIZE).element(w, cx)
    } else {
        Icon::new("info", ICON_SIZE).element(cx)
    }
}
fn banner_body_width() -> f64 {
    f64::from(CARD_WIDTH) - 2. * CARD_PAD_X - ICON_SIZE - ICON_GAP
}
fn close_button_height(window: &Window, cx: &App) -> f64 {
    button::size_for_label(Label::new("×").size_hint(window, cx), Theme::current(cx)).height
}
fn compact_close_button(
    id: impl Into<gpui::ElementId>,
    window: &Window,
    cx: &App,
) -> controls::Button {
    let size = px(close_button_height(window, cx) as f32);
    controls::button(id, "×", window, cx)
        .w(size)
        .h(size)
        .px(px(0.))
        .rounded_full()
        .accessibility_label("Dismiss notification")
}
fn progress_model(note: &Notification) -> Option<ProgressModel> {
    if note.value < 0 {
        return None;
    }
    let mut model = ProgressModel::new();
    model.set_value(f64::from(note.value.clamp(0, 100)) / 100.);
    model.set_preferred_width(Some(banner_body_width()));
    Some(model)
}
fn action_button_height(action: &super::model::Action, window: &Window, cx: &App) -> f64 {
    let label = Label::new(action_caption(&action.label));
    button::size_for_label(label.size_hint(window, cx), Theme::current(cx)).height
}
fn action_row_height(actions: &[super::model::Action], window: &Window, cx: &App) -> f64 {
    actions
        .iter()
        .map(|a| action_button_height(a, window, cx))
        .fold(0., f64::max)
}
fn action_button_width(count: usize) -> f64 {
    debug_assert!((1..=MAX_VISIBLE_ACTIONS).contains(&count));
    (f64::from(CARD_WIDTH) - 2. * CARD_PAD_X - ACTION_GAP * (count - 1) as f64) / count as f64
}
const THUMB_SIZE: f64 = 40.;
const THUMB_GAP: f64 = 10.;
fn has_thumb(images: Option<&RowImages>) -> bool {
    images.is_some_and(|images| images.thumbnail.is_some())
}
fn body_width(full: f64, images: Option<&RowImages>) -> f64 {
    (full
        - if has_thumb(images) {
            THUMB_SIZE + THUMB_GAP
        } else {
            0.
        })
    .max(1.)
}
fn body_height(
    label: &Label,
    full: f64,
    images: Option<&RowImages>,
    window: &Window,
    cx: &App,
) -> f64 {
    label
        .height_for_width(body_width(full, images), window, cx)
        .max(if has_thumb(images) { THUMB_SIZE } else { 0. })
}
fn verified_image(image: &Arc<RenderImage>, size: f64, selector: String, cx: &App) -> AnyElement {
    // The Render variant is already decoded verified pixels. Never give img
    // a string/URI or an unverified path from the notification model.
    div()
        .size(px(size as f32))
        .flex_none()
        .rounded(px(Theme::current(cx).small_radius as f32))
        .overflow_hidden()
        .debug_selector(move || selector)
        .child(img(image.clone()).size_full().object_fit(ObjectFit::Cover))
        .into_any_element()
}
fn projected_icon(
    note: &Notification,
    images: Option<&RowImages>,
    selector: String,
    window: &mut Window,
    cx: &App,
) -> AnyElement {
    if let Some(icon) = images.and_then(|i| i.icon.as_ref()) {
        verified_image(icon, ICON_SIZE, selector, cx)
    } else {
        app_icon(note, window, cx)
    }
}
fn projected_body(
    label: &Label,
    images: Option<&RowImages>,
    selector: String,
    window: &Window,
    cx: &App,
) -> Div {
    let mut row = div()
        .flex()
        .items_start()
        .min_w_0()
        .gap(px(THUMB_GAP as f32))
        .child(label.element(window, cx).flex_1().min_w_0());
    if let Some(thumb) = images.and_then(|i| i.thumbnail.as_ref()) {
        row = row.child(verified_image(thumb, THUMB_SIZE, selector, cx));
    }
    row
}
/// Uses the same native toolkit shaper and button hint as the rendered card.
pub fn measured_banner_height(note: &Notification, window: &Window, cx: &App) -> u32 {
    measured_banner_height_with_images(note, None, window, cx)
}
/// Use the exact immutable projection that will be rendered for this frame.
pub fn measured_banner_height_with_images(
    note: &Notification,
    images: Option<&RowImages>,
    window: &Window,
    cx: &App,
) -> u32 {
    let text = labels(note, false);
    let close_height = close_button_height(window, cx);
    let header = text.app.size_hint(window, cx).height.max(close_height);
    let actions = visible_actions(note);
    let action_height = if actions.is_empty() {
        0.
    } else {
        6. + ACTION_TOP_PAD + action_row_height(&actions, window, cx)
    };
    let text_h = header
        + 6.
        + text.title.size_hint(window, cx).height
        + 6.
        + body_height(&text.body, banner_body_width(), images, window, cx)
        + progress_model(note).map_or(0., |p| 6. + p.size_hint().height);
    (24. + text_h.max(ICON_SIZE) + action_height)
        .ceil()
        .min(u32::MAX as f64) as u32
}
fn banner_intent(frame: FramePin, key: BannerKey, op: BannerOp) -> Intent {
    Intent::Banner { frame, key, op }
}
fn banner_card(
    note: &Notification,
    key: BannerKey,
    frame: FramePin,
    dispatch: Dispatch,
    images: Option<&RowImages>,
    window: &mut Window,
    cx: &App,
) -> impl IntoElement {
    let text = labels(note, false);
    let theme = Theme::current(cx);
    let close = dispatch.clone();
    let click = dispatch.clone();
    let hover = dispatch.clone();
    let icon = div()
        .size(px(ICON_SIZE as f32))
        .flex_none()
        .child(projected_icon(
            note,
            images,
            format!("banner-image-icon-{}", key.id),
            window,
            cx,
        ));
    let mut column = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .flex_1()
        .min_w_0()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(text.app.element(window, cx).flex_1().min_w_0())
                .child(
                    compact_close_button(format!("banner-close-{}", key.id), window, cx)
                        .focusable(false)
                        .accessibility_label("Dismiss notification")
                        .on_click(move |_, _, cx| {
                            close(banner_intent(frame, key, BannerOp::Dismiss), cx)
                        }),
                ),
        )
        .child(
            div()
                .id(format!("banner-body-{}", key.id))
                .flex()
                .flex_col()
                .gap(px(6.))
                .on_click(move |_, _, cx| click(banner_intent(frame, key, BannerOp::Click), cx))
                .child(text.title.element(window, cx))
                .child(projected_body(
                    &text.body,
                    images,
                    format!("banner-thumbnail-{}", key.id),
                    window,
                    cx,
                )),
        );
    if let Some(mut model) = progress_model(note) {
        model.set_preferred_width(Some(body_width(banner_body_width(), images)));
        column = column.child(
            progress(format!("banner-progress-{}", key.id), &model, cx)
                .accessibility_label("Notification progress"),
        );
    }
    let mut root = div()
        .id(format!("banner-{}-{}", key.id, key.generation))
        .debug_selector(move || format!("banner-bounds-{}", key.id))
        .w(px(CARD_WIDTH as f32))
        .flex()
        .flex_col()
        .gap(px(6.))
        .px(px(CARD_PAD_X as f32))
        .py(px(12.))
        .rounded(px(theme.huge_radius as f32))
        .bg(rgba(theme.second_background))
        .on_hover(move |v, _, cx| hover(banner_intent(frame, key, BannerOp::Hover(*v)), cx))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(ICON_GAP as f32))
                .child(icon)
                .child(column),
        );
    let actions_list = visible_actions(note);
    if !actions_list.is_empty() {
        let width = action_button_width(actions_list.len());
        let height = action_row_height(&actions_list, window, cx);
        let mut actions = div()
            .flex()
            .w_full()
            .gap(px(ACTION_GAP as f32))
            .pt(px(ACTION_TOP_PAD as f32));
        for (i, action) in actions_list.into_iter().enumerate() {
            let send = dispatch.clone();
            let exact_key = action.key;
            let caption = action_caption(&action.label);
            actions = actions.child(
                controls::button(format!("banner-action-{}-{i}", key.id), caption, window, cx)
                    .debug_selector(move || format!("banner-action-bounds-{}-{i}", key.id))
                    .w(px(width as f32))
                    .min_w_0()
                    .flex_1()
                    .h(px(height as f32))
                    .focusable(false)
                    .on_click(move |_, _, cx| {
                        send(
                            banner_intent(frame, key, BannerOp::Action(exact_key.clone())),
                            cx,
                        )
                    }),
            );
        }
        root = root.child(actions);
    }
    root
}
/// Caller provides measured, configured frame and matching exact note revisions.
/// No mismatched or partially rendered stack. The input region is installed by host.
pub fn banner_stack(
    stack: &Stack,
    frame: FramePin,
    notes: &[(BannerKey, Notification)],
    dispatch: Dispatch,
    window: &mut Window,
    cx: &App,
) -> Option<Div> {
    banner_stack_with_thumbnails(stack, frame, notes, None, dispatch, window, cx)
}
pub fn banner_stack_with_thumbnails(
    stack: &Stack,
    frame: FramePin,
    notes: &[(BannerKey, Notification)],
    thumbnails: Option<&ThumbnailSnapshot>,
    dispatch: Dispatch,
    window: &mut Window,
    cx: &App,
) -> Option<Div> {
    if stack.admission != frame.admission || stack.width != CARD_WIDTH {
        return None;
    }
    let mut root = div()
        .flex()
        .flex_col()
        .w(px(stack.width as f32))
        .gap(px(GAP as f32));
    for (key, _, height) in &stack.cards {
        let (_, note) = notes
            .iter()
            .find(|(candidate, note)| candidate == key && note.id == key.id)?;
        let images = thumbnails.and_then(|t| t.banner(frame.admission, *key, note));
        if measured_banner_height_with_images(note, images, window, cx) != *height {
            return None;
        }
        root = root.child(banner_card(
            note,
            *key,
            frame,
            dispatch.clone(),
            images,
            window,
            cx,
        ));
    }
    Some(root)
}
/// A single caller-supplied wall-clock/locale snapshot for this history
/// revision. The shell recomputes it when the center opens, time/locale
/// changes, or the recorded rows change. No real clock is read in Render.
pub struct HistoryTimeLabels {
    generation: u64,
    rows: Vec<(Option<i64>, String)>,
}
impl HistoryTimeLabels {
    pub fn project(
        history: &[Notification],
        generation: u64,
        wall_ms: i64,
        locale: &Locale,
        translate: impl Fn(Message) -> String,
    ) -> Option<Self> {
        if history.len() > super::model::HISTORY_LIMIT {
            return None;
        }
        let rows = history
            .iter()
            .map(|note| {
                let label = classify(note.created, wall_ms).label_with(
                    locale,
                    &translate,
                    |epoch, locale| {
                        #[cfg(feature = "native-locale")]
                        {
                            super::friendly_time_native::format_short_date(epoch, locale)
                        }
                        #[cfg(not(feature = "native-locale"))]
                        {
                            let _ = (epoch, locale);
                            String::new()
                        }
                    },
                );
                (note.created, label)
            })
            .collect();
        Some(Self { generation, rows })
    }
    #[cfg(all(
        feature = "dbus",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(super) fn matches_history(&self, generation: u64, history: &[Notification]) -> bool {
        self.generation == generation
            && self.rows.len() == history.len()
            && self
                .rows
                .iter()
                .zip(history)
                .all(|((created, _), note)| *created == note.created)
    }
    pub fn label(&self, generation: u64, index: usize, created: Option<i64>) -> Option<&str> {
        if self.generation != generation {
            return None;
        }
        let (recorded, label) = self.rows.get(index)?;
        (*recorded == created && !label.is_empty()).then_some(label.as_str())
    }
}
pub struct CentreSnapshot<'a> {
    pub frame: FramePin,
    pub generation: u64,
    pub dnd: bool,
    pub history: &'a [Notification],
    pub expanded: &'a BTreeSet<String>,
    pub detailed: &'a BTreeSet<usize>,
    pub times: &'a HistoryTimeLabels,
}
fn centre_intent(frame: FramePin, generation: u64, op: CentreOp) -> Intent {
    Intent::Centre {
        frame,
        generation,
        op,
    }
}
fn centre_button(
    id: impl Into<gpui::ElementId>,
    label: &str,
    snapshot: &CentreSnapshot<'_>,
    op: CentreOp,
    dispatch: Dispatch,
    window: &Window,
    cx: &App,
) -> controls::Button {
    let frame = snapshot.frame;
    let generation = snapshot.generation;
    controls::button(id, label, window, cx)
        .on_click(move |_, _, cx| dispatch(centre_intent(frame, generation, op.clone()), cx))
}
fn centre_close_row_button(
    index: usize,
    snapshot: &CentreSnapshot<'_>,
    dispatch: Dispatch,
    window: &Window,
    cx: &App,
) -> controls::Button {
    let frame = snapshot.frame;
    let generation = snapshot.generation;
    compact_close_button(format!("history-remove-{index}"), window, cx).on_click(move |_, _, cx| {
        dispatch(
            centre_intent(frame, generation, CentreOp::Remove(vec![index])),
            cx,
        )
    })
}
// Cutefish notification_centre_items.cpp:70–89,188–195.
// Only these decorative overhangs are ported; no compositor glass material.
const MAX_PEEK_CARDS: usize = 2;
const PEEK_STEP: f32 = 8.;
const PEEK_INSET: f32 = 10.;
const PEEK_HEIGHT: f32 = 48.;
#[derive(Clone, Copy, Debug, PartialEq)]
struct PeekLayer {
    level: usize,
    inset: f32,
    bottom: f32,
}
fn peek_layers(hidden: usize, expanded: bool) -> Vec<PeekLayer> {
    let count = if expanded {
        0
    } else {
        hidden.min(MAX_PEEK_CARDS)
    };
    (1..=count)
        .rev()
        .map(|level| PeekLayer {
            level,
            inset: level as f32 * PEEK_INSET,
            bottom: (count - level) as f32 * PEEK_STEP,
        })
        .collect()
}
type ObserveRow = Rc<dyn Fn(usize, gpui::Bounds<gpui::Pixels>)>;

// Transparent GPUI element adapter: the lead card's actual laid out bounds
// and effective ancestor clip determine geometric visibility. Backing peek
// layers and group headers never represent a notification row.
struct ObservedRow {
    inner: AnyElement,
    index: usize,
    observe: ObserveRow,
}
impl gpui::Element for ObservedRow {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<gpui::ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        w: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, ()) {
        (self.inner.request_layout(w, cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) {
        // GPUI fast scroll layers can prepaint overscan beyond content_mask's
        // real viewport. surface_clip intersects that mask with the actual
        // compositing viewport, rather than counting retained backing pixels.
        let clip = bounds.intersect(&w.surface_clip());
        (self.observe)(self.index, clip);
        self.inner.prepaint(w, cx);
    }
    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) {
        self.inner.paint(w, cx);
    }
}

fn centre_peek(
    card: Div,
    index: usize,
    hidden: usize,
    expanded: bool,
    observe: Option<&ObserveRow>,
    cx: &App,
) -> AnyElement {
    let theme = Theme::current(cx);
    let layers = peek_layers(hidden, expanded);
    let lead = card
        .w_full()
        .flex_none()
        .debug_selector(move || format!("centre-lead-{index}"));
    let lead = lead.into_any_element();
    let lead = if let Some(observe) = observe {
        gpui::Element::into_any(ObservedRow {
            inner: lead,
            index,
            observe: observe.clone(),
        })
    } else {
        lead
    };
    if layers.is_empty() {
        return lead;
    }
    let mut row = div()
        .relative()
        .flex()
        .flex_col()
        .w_full()
        .flex_none()
        .pb(px(layers.len() as f32 * PEEK_STEP))
        .debug_selector(move || format!("centre-stack-{index}"));
    for layer in layers {
        let level = layer.level;
        // No IDs, hitboxes, actions or hidden note contents; the backing
        // cards are painted before the lead using only stock theme colors.
        row = row.child(
            div()
                .absolute()
                .left(px(layer.inset))
                .right(px(layer.inset))
                .bottom(px(layer.bottom))
                .h(px(PEEK_HEIGHT))
                .rounded(px((theme.huge_radius as f32 - level as f32 * 2.).max(8.)))
                .bg(rgba(theme.alternate_background))
                .border_1()
                .border_color(rgba(
                    lawn_toolkit::ui::color_provider::ColorProvider::current(cx)
                        .get(lawn_toolkit::ui::color_id::ColorId::Separator),
                ))
                .opacity(1. - level as f32 * 0.22)
                .debug_selector(move || format!("centre-peek-{index}-{level}")),
        );
    }
    row.child(lead).into_any_element()
}
// Source center uses a short subdued group count inside the lead card.
// Preserve the real Button semantics, not a fake clickable text element.
fn group_more_button(
    index: usize,
    hidden: usize,
    key: String,
    snapshot: &CentreSnapshot<'_>,
    dispatch: Dispatch,
    window: &Window,
    cx: &App,
) -> controls::Button {
    let caption = if hidden == 1 {
        "1 more notification".to_owned()
    } else {
        format!("{hidden} more notifications")
    };
    let theme = Theme::current(cx);
    let mut label = Label::new(&caption);
    label.set_font_size(theme.small_font_size());
    label.set_weight(500);
    label.set_color(Some(theme.disabled_text.into()));
    let hint = label.size_hint(window, cx);
    let provider = lawn_toolkit::ui::color_provider::ColorProvider::current(cx);
    use lawn_toolkit::ui::color_id::ColorId;
    let hover = rgba(provider.get(ColorId::ButtonBackgroundHovered));
    let pressed = rgba(provider.get(ColorId::ButtonBackgroundPressed));
    let focus = rgba(provider.get(ColorId::ButtonFocusRing));
    let frame = snapshot.frame;
    let generation = snapshot.generation;
    controls::Button::new(format!("history-expand-{index}"))
        .accessibility_label(caption)
        .self_start()
        .min_w_0()
        .max_w_full()
        // Leave room for the stock Label ellipsis/layout rounding within the Button.
        .w(px((hint.width + 24.) as f32))
        .h(px((hint.height + 4.).max(20.) as f32))
        .flex()
        .items_center()
        .justify_start()
        .px(px(3.))
        .rounded(px(theme.small_radius as f32))
        .border_1()
        .border_color(gpui::transparent_black())
        .bg(gpui::transparent_black())
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(pressed))
        .focus_visible(move |s| s.border_color(focus))
        .child(label.element(window, cx))
        .debug_selector(move || format!("history-expand-bounds-{index}"))
        .on_click(move |_, _, cx| {
            dispatch(
                centre_intent(frame, generation, CentreOp::ToggleGroup(key.clone())),
                cx,
            )
        })
}
pub fn centre_panel(
    snapshot: &CentreSnapshot<'_>,
    dispatch: Dispatch,
    window: &mut Window,
    cx: &App,
) -> Div {
    centre_panel_with_thumbnails(snapshot, None, dispatch, window, cx)
}
pub fn centre_panel_with_thumbnails(
    snapshot: &CentreSnapshot<'_>,
    thumbnails: Option<&ThumbnailSnapshot>,
    dispatch: Dispatch,
    window: &mut Window,
    cx: &App,
) -> Div {
    centre_panel_impl(snapshot, thumbnails, dispatch, None, window, cx)
}

#[cfg(all(
    feature = "dbus",
    feature = "native-frame-presentation",
    feature = "native-output-inventory"
))]
pub(super) fn tracked_centre_panel(
    snapshot: &CentreSnapshot<'_>,
    thumbnails: &ThumbnailSnapshot,
    dispatch: Dispatch,
    scroll: &gpui::ScrollHandle,
    observer: ObserveRow,
    window: &mut Window,
    cx: &App,
) -> Div {
    centre_panel_impl(
        snapshot,
        Some(thumbnails),
        dispatch,
        Some((scroll, observer)),
        window,
        cx,
    )
}

fn centre_panel_impl(
    snapshot: &CentreSnapshot<'_>,
    thumbnails: Option<&ThumbnailSnapshot>,
    dispatch: Dispatch,
    tracked: Option<(&gpui::ScrollHandle, ObserveRow)>,
    window: &mut Window,
    cx: &App,
) -> Div {
    let theme = Theme::current(cx);
    let frame = snapshot.frame;
    let generation = snapshot.generation;
    let expected = snapshot.dnd;
    let change = dispatch.clone();
    let mut title = Label::new("Notification Center");
    title.set_weight(600);
    let title_pill = div()
        .flex()
        .items_center()
        .min_w_0()
        .px(px(12.))
        .py(px(6.))
        .rounded_full()
        .bg(rgba(theme.second_background))
        .child(title.element(window, cx));
    let mut header = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(title_pill)
        .child(div().flex_1());
    if !snapshot.history.is_empty() {
        header = header.child(
            centre_button(
                "centre-clear",
                "Clear",
                snapshot,
                CentreOp::Clear,
                dispatch.clone(),
                window,
                cx,
            )
            .rounded_full(),
        );
    }
    let close = dispatch.clone();
    header = header.child(
        compact_close_button("centre-close", window, cx)
            .accessibility_label("Close notification center")
            .on_click(move |_, _, cx| close(centre_intent(frame, generation, CentreOp::Close), cx)),
    );
    let dnd = div()
        .self_start()
        .flex()
        .items_center()
        .rounded_full()
        .px(px(6.))
        .bg(rgba(theme.second_background))
        .child(
            controls::switch("centre-dnd", "Do not disturb", expected, false, cx).on_change(
                move |next, _, _, cx| {
                    change(
                        centre_intent(frame, generation, CentreOp::SetDnd { expected, next }),
                        cx,
                    )
                },
            ),
        );
    let mut list = div()
        .id("notification-history-list")
        .flex()
        .flex_col()
        .gap(px(8.))
        .flex_1()
        .min_h_0()
        .overflow_y_scroll();
    if let Some((scroll, _)) = tracked.as_ref() {
        list = list.track_scroll(scroll);
    }
    if snapshot.history.is_empty() {
        list = list.child(
            div()
                .h(px(72.))
                .rounded(px(theme.huge_radius as f32))
                .bg(rgba(theme.second_background))
                .flex()
                .justify_center()
                .items_center()
                .child(Label::new("No Notifications").element(window, cx)),
        );
    }
    for entry in centre_entries(snapshot.history, snapshot.expanded) {
        match entry {
            CentreEntry::Header { key, rows } => {
                let first = rows[0];
                let name = preview(&snapshot.history[first].app_name, 4096, 1);
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .rounded_full()
                                .px(px(12.))
                                .py(px(6.))
                                .bg(rgba(theme.second_background))
                                .child(Label::new(name).element(window, cx)),
                        )
                        .child(centre_button(
                            format!("group-collapse-{first}"),
                            "Collapse",
                            snapshot,
                            CentreOp::ToggleGroup(key),
                            dispatch.clone(),
                            window,
                            cx,
                        ))
                        .child(centre_button(
                            format!("group-clear-{first}"),
                            "Clear group",
                            snapshot,
                            CentreOp::Remove(rows),
                            dispatch.clone(),
                            window,
                            cx,
                        )),
                );
            }
            CentreEntry::Row {
                index,
                key,
                hidden,
                expanded,
            } => {
                let note = &snapshot.history[index];
                let images =
                    thumbnails.and_then(|t| t.history(frame.admission, generation, index, note));
                let detail = snapshot.detailed.contains(&index);
                let mut text = labels(note, detail);
                if note.summary.is_empty() {
                    text.title.set_text(preview(&note.app_name, 4096, 1));
                }
                let has_subtitle = !note.summary.is_empty()
                    && !note.app_name.is_empty()
                    && note.app_name != note.summary;
                text.app.set_font_size(theme.small_font_size());
                text.app.set_color(Some(theme.disabled_text.into()));
                let icon = div()
                    .size(px(ICON_SIZE as f32))
                    .flex_none()
                    .child(projected_icon(
                        note,
                        images,
                        format!("history-image-icon-{index}"),
                        window,
                        cx,
                    ));
                let mut title_row = div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(text.title.element(window, cx).flex_1().min_w_0());
                if let Some(time) = snapshot.times.label(generation, index, note.created) {
                    let mut time_label = Label::new(preview(time, 256, 1));
                    time_label.set_font_size(theme.small_font_size());
                    time_label.set_color(Some(theme.disabled_text.into()));
                    title_row = title_row.child(
                        time_label
                            .element(window, cx)
                            .id(format!("history-time-{index}"))
                            .role(gpui::Role::Label)
                            .aria_label(time_label.text().to_owned())
                            .flex_none(),
                    );
                }
                title_row = title_row.child(centre_close_row_button(
                    index,
                    snapshot,
                    dispatch.clone(),
                    window,
                    cx,
                ));
                let mut column = div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .flex_1()
                    .min_w_0()
                    .child(title_row);
                if has_subtitle {
                    column = column.child(text.app.element(window, cx));
                }
                if !text.body.text().is_empty() || has_thumb(images) {
                    column = column.child(projected_body(
                        &text.body,
                        images,
                        format!("history-thumbnail-{index}"),
                        window,
                        cx,
                    ));
                }
                if hidden > 0 {
                    column = column.child(group_more_button(
                        index,
                        hidden,
                        key,
                        snapshot,
                        dispatch.clone(),
                        window,
                        cx,
                    ));
                }
                // History never displays live actions or progress.
                let mut card = div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .px(px(CARD_PAD_X as f32))
                    .py(px(12.))
                    .rounded(px(theme.huge_radius as f32))
                    .bg(rgba(theme.second_background))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(ICON_GAP as f32))
                            .child(icon)
                            .child(column),
                    );
                let available = (f64::from(window.bounds().size.width)
                    - 24.
                    - 2. * CARD_PAD_X
                    - ICON_SIZE
                    - ICON_GAP)
                    .max(1.);
                let available = body_width(available, images);
                let expandable = !note.body.is_empty()
                    && (project_body(&note.body, ProjectionLimits::default()).truncated
                        || (!detail
                            && labels(note, true)
                                .body
                                .height_for_width(available, window, cx)
                                > labels(note, false)
                                    .body
                                    .height_for_width(available, window, cx)
                                    + 1.));
                if detail || expandable {
                    card = card.child(centre_button(
                        format!("history-detail-{index}"),
                        if detail { "Less" } else { "More" },
                        snapshot,
                        CentreOp::ToggleDetail(index),
                        dispatch.clone(),
                        window,
                        cx,
                    ));
                }
                list = list.child(centre_peek(
                    card,
                    index,
                    hidden,
                    expanded,
                    tracked.as_ref().map(|(_, observer)| observer),
                    cx,
                ));
            }
        }
    }
    // No full opaque panel; each stock card and control pill is its own
    // surface content over the transparent LayerShell background.
    div()
        .size_full()
        .flex()
        .flex_col()
        .gap(px(8.))
        .p(px(12.))
        .on_key_down(move |event, _, cx| {
            if event.keystroke.key == "escape"
                && !event.keystroke.modifiers.modified()
                && !event.is_held
            {
                cx.stop_propagation();
                dispatch(centre_intent(frame, generation, CentreOp::Close), cx);
            }
        })
        .child(header)
        .child(dnd)
        .child(list)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_time_labels_are_recorded_and_generation_pinned() {
        let locale = Locale::new("C");
        let wall = 1_760_000_000_000;
        let notes = vec![
            Notification {
                created: Some(wall - 60_000),
                ..Default::default()
            },
            Notification {
                created: None,
                ..Default::default()
            },
        ];
        let labels = HistoryTimeLabels::project(&notes, 7, wall, &locale, |m| {
            m.neutral_pattern().to_owned()
        })
        .unwrap();
        assert_eq!(labels.label(7, 0, notes[0].created), Some("1 minute ago"));
        assert_eq!(labels.label(8, 0, notes[0].created), None);
        assert_eq!(labels.label(7, 0, Some(wall)), None);
        assert_eq!(labels.label(7, 1, None), None);
        assert_eq!(labels.label(7, 3, None), None);
    }

    #[test]
    fn body_markup_maps_to_inert_native_label_spans_without_mutating_note() {
        let note = Notification {
            body: "<b>Bold</b> <i>Italic</i> <a href='file:///private'>Link</a> &amp; <u>Under</u>"
                .into(),
            ..Default::default()
        };
        let text = labels(&note, false);
        assert_eq!(text.body.text(), "Bold Italic Link & Under");
        assert!(
            text.body
                .spans()
                .iter()
                .any(|s| s.text == "Bold" && s.weight == 700)
        );
        assert!(
            text.body
                .spans()
                .iter()
                .any(|s| s.text == "Italic" && s.italic)
        );
        assert!(
            text.body
                .spans()
                .iter()
                .any(|s| s.text == "Under" && s.underline)
        );
        assert!(
            text.body
                .spans()
                .iter()
                .all(|s| s.link.is_empty() && s.color.is_none())
        );
        assert!(note.body.contains("file:///private"));
    }

    #[test]
    fn preview_preserves_utf8_and_bounds_lines() {
        assert_eq!(preview("aЖб", 2, 1), "a…");
        assert_eq!(preview("one\ntwo\nthree", 100, 2), "one\ntwo…");
        assert_eq!(preview("hello", 100, 1), "hello");
    }
    fn controller() -> (Controller, super::super::admission::Owner) {
        use super::super::admission::{Output, SessionStamp, SessionStatus};
        let mut c = Controller::default();
        let owner = c.attach_authenticated_owner().unwrap();
        let session = SessionStamp {
            generation: 1,
            revision: 1,
        };
        assert!(c.observe_session(owner, session, SessionStatus::ActiveUnlocked));
        assert!(c.observe_output(
            owner,
            session,
            1,
            Some(Output {
                identity: 1,
                display: 1,
                x: 0,
                y: 0,
                width: 1200,
                height: 900,
                scale_milli: 1000,
                transform: 0
            })
        ));
        (c, owner)
    }
    #[test]
    fn intent_requires_frame_membership_and_current_note_generation() {
        use super::super::admission::{Content, SessionStamp, SessionStatus};
        let (mut c, owner) = controller();
        let key = BannerKey {
            id: 1,
            generation: 2,
        };
        let note = Notification {
            id: 1,
            actions: [
                "default", "Open", "a", "One", "b", "Two", "c", "Three", "d", "Four",
            ]
            .map(str::to_owned)
            .to_vec(),
            ..Default::default()
        };
        let frame = c
            .prepare(
                c.admission().unwrap(),
                1,
                c.selected_output().unwrap(),
                360,
                200,
                Content::Banners(vec![key]),
            )
            .unwrap();
        let click = banner_intent(frame.pin, key, BannerOp::Click);
        assert!(!click.admitted(&c, Some((&note, 2)), 0, false));
        assert!(c.presented(frame.clone()));
        assert!(click.admitted(&c, Some((&note, 2)), 0, false));
        assert!(!click.admitted(&c, Some((&note, 3)), 0, false));
        assert!(!click.admitted(&c, None, 0, false));
        let exact = banner_intent(frame.pin, key, BannerOp::Action("c".into()));
        let hidden = banner_intent(frame.pin, key, BannerOp::Action("d".into()));
        let default = banner_intent(frame.pin, key, BannerOp::Action("default".into()));
        assert!(exact.admitted(&c, Some((&note, 2)), 0, false));
        assert!(note.has_action("d"));
        assert!(!hidden.admitted(&c, Some((&note, 2)), 0, false));
        assert!(!default.admitted(&c, Some((&note, 2)), 0, false));
        let reflow = c
            .prepare(
                c.admission().unwrap(),
                1,
                c.selected_output().unwrap(),
                360,
                200,
                Content::Banners(vec![key]),
            )
            .unwrap();
        assert!(!click.admitted(&c, Some((&note, 2)), 0, false));
        assert!(c.presented(reflow.clone()));
        assert!(!click.admitted(&c, Some((&note, 2)), 0, false));
        let new_click = banner_intent(reflow.pin, key, BannerOp::Click);
        assert!(new_click.admitted(&c, Some((&note, 2)), 0, false));
        assert!(c.observe_session(
            owner,
            SessionStamp {
                generation: 1,
                revision: 2
            },
            SessionStatus::Locked
        ));
        assert!(!new_click.admitted(&c, Some((&note, 2)), 0, false));
    }
    #[test]
    fn centre_intent_requires_current_history_visible_rows_and_dnd() {
        use super::super::admission::Content;
        let (mut c, owner) = controller();
        let center = c
            .prepare(
                c.admission().unwrap(),
                1,
                c.selected_output().unwrap(),
                404,
                600,
                Content::Centre {
                    history_generation: 9,
                    rows: vec![0, 2],
                },
            )
            .unwrap();
        let dnd = centre_intent(
            center.pin,
            9,
            CentreOp::SetDnd {
                expected: false,
                next: true,
            },
        );
        assert!(!dnd.admitted(&c, None, 9, false));
        assert!(c.presented(center.clone()));
        assert!(dnd.admitted(&c, None, 9, false));
        assert!(!dnd.admitted(&c, None, 9, true));
        assert!(!dnd.admitted(&c, None, 10, false));
        assert!(
            centre_intent(center.pin, 9, CentreOp::Remove(vec![0, 2])).admitted(&c, None, 9, false)
        );
        assert!(
            !centre_intent(center.pin, 9, CentreOp::Remove(vec![0, 1]))
                .admitted(&c, None, 9, false)
        );
        assert!(
            !centre_intent(center.pin, 9, CentreOp::Remove(vec![])).admitted(&c, None, 9, false)
        );
        assert!(
            !centre_intent(center.pin, 9, CentreOp::ToggleDetail(1)).admitted(&c, None, 9, false)
        );
        assert!(c.disconnect(owner));
        assert!(!dnd.admitted(&c, None, 9, false));
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod native_tests {
    use super::super::presentation::{Admission, layout};
    use super::*;
    use gpui::{Context, Render, TestAppContext};
    struct Fixture {
        notes: Vec<Notification>,
        expanded: BTreeSet<String>,
        detail: BTreeSet<usize>,
        frame: FramePin,
    }
    impl Render for Fixture {
        fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let locale = Locale::new("C");
            let times =
                HistoryTimeLabels::project(&self.notes, 1, 1_760_000_000_000, &locale, |m| {
                    m.neutral_pattern().to_owned()
                })
                .unwrap();
            centre_panel(
                &CentreSnapshot {
                    frame: self.frame,
                    generation: 1,
                    dnd: false,
                    history: &self.notes,
                    expanded: &self.expanded,
                    detailed: &self.detail,
                    times: &times,
                },
                Rc::new(|_, _| {}),
                w,
                cx,
            )
        }
    }
    fn frame() -> FramePin {
        FramePin {
            admission: Admission {
                session_epoch: 1,
                output_epoch: 2,
            },
            frame_epoch: 3,
        }
    }
    #[gpui::test]
    fn centre_native_controls_and_history_actions_are_inert(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let (_, visual) = cx.add_window_view(|_, _| Fixture {
            notes: vec![
                Notification {
                    app_name: "Fixture mail".into(),
                    summary: "Offline fixture".into(),
                    body: "Synthetic content".into(),
                    created: Some(1_760_000_000_000 - 120_000),
                    actions: vec!["launch".into(), "Do not launch".into()],
                    value: 80,
                    ..Default::default()
                },
                Notification {
                    app_name: "Fixture mail".into(),
                    summary: "Older fixture".into(),
                    ..Default::default()
                },
            ],
            expanded: BTreeSet::new(),
            detail: BTreeSet::new(),
            frame: frame(),
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let tree = visual.update(|w, _| w.debug_a11y_tree_json().unwrap());
        let json: serde_json::Value = serde_json::from_str(&tree).unwrap();
        let nodes = json["nodes"].as_object().unwrap();
        let named = |name: &str| nodes.values().any(|n| n["aria"]["label"] == name);
        assert!(named("Clear"));
        assert!(named("Close notification center"));
        assert!(named("Do not disturb"));
        assert!(named("1 more notification"));
        assert!(nodes.values().any(|n| {
            let aria = &n["aria"];
            aria["role"] == "Label"
                && aria["label"] == "2 minutes ago"
                && aria["on_action"].as_array().is_none_or(Vec::is_empty)
        }));
        assert!(!named("Do not launch"));
        assert!(
            !nodes
                .values()
                .any(|n| n["aria"]["role"] == "ProgressIndicator")
        );
    }
    #[gpui::test]
    fn real_toolkit_measurement_and_stack_projection(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let (_, visual) = cx.add_window_view(|_, _| Fixture {
            notes: vec![],
            expanded: BTreeSet::new(),
            detail: BTreeSet::new(),
            frame: frame(),
        });
        visual.update(|w, cx| {
            let a = Notification {
                id: 1,
                summary: "Synthetic message".into(),
                body: "Short body".into(),
                ..Default::default()
            };
            let b = Notification {
                id: 1,
                body: "First line\nSecond line\nThird line\nFourth line".into(),
                actions: vec!["a".into(), "Synthetic action".into()],
                ..a.clone()
            };
            let h0 = measured_banner_height(&a, w, cx);
            let h1 = measured_banner_height(&b, w, cx);
            assert!(h1 > h0);
            let key = BannerKey {
                id: 1,
                generation: 2,
            };
            let lease = frame();
            let stack = layout(Some(lease.admission), 1200, 900, &[(key, h1)]).unwrap();
            assert!(banner_stack(&stack, lease, &[(key, b)], Rc::new(|_, _| {}), w, cx).is_some());
        });
    }
}

#[cfg(test)]
mod metadata_tests {
    use super::*;
    #[test]
    fn icon_names_are_plain_and_budgeted() {
        for valid in ["org.mozilla.firefox", "google-chrome", "mail_unread", "A0"] {
            assert!(simple_theme_name(valid));
        }
        for invalid in [
            "",
            "/etc/passwd",
            "../icon",
            "folder/icon",
            "file:///tmp/icon",
            "https://x/icon",
            "data:image/png",
            "a\\b",
            "a..b",
            "x.png",
            "x.SVG",
            ".hidden",
            "☃",
            "x\0y",
        ] {
            assert!(!simple_theme_name(invalid), "{invalid:?}");
        }
        assert!(!simple_theme_name(&"a".repeat(MAX_ICON_NAME_BYTES + 1)));
        let names = IconNames::default();
        for n in 0..MAX_ICON_LOOKUPS {
            assert!(names.admit(&format!("icon-{n}")));
        }
        assert!(names.admit("icon-0"));
        assert!(!names.admit("new-icon"));
        assert_eq!(names.0.borrow().len(), MAX_ICON_LOOKUPS);
    }
    #[test]
    fn progress_matches_source_visibility_and_fraction() {
        for (value, expected) in [
            (i32::MIN, None),
            (-1, None),
            (0, Some(0.)),
            (37, Some(0.37)),
            (100, Some(1.)),
            (i32::MAX, Some(1.)),
        ] {
            let n = Notification {
                value,
                ..Default::default()
            };
            let p = progress_model(&n);
            assert_eq!(p.as_ref().map(|p| p.value()), expected);
            if let Some(p) = p {
                assert!(!p.is_indeterminate());
                assert_eq!(p.size_hint().height, 6.);
            }
        }
    }
    #[test]
    fn only_first_three_non_default_actions_render_without_mutating_model() {
        let note = Notification {
            actions: [
                "default", "Open", "a", "One", "b", "Two", "c", "Three", "d", "Four",
            ]
            .map(str::to_owned)
            .to_vec(),
            ..Default::default()
        };
        let shown = visible_actions(&note);
        assert_eq!(
            shown.iter().map(|a| a.key.as_str()).collect::<Vec<_>>(),
            vec!["a", "b", "c"]
        );
        assert_eq!(note.action_list().len(), 4);
        assert!(note.has_action("d"));
        assert!(note.has_action("default"));
        for n in 1..=3 {
            assert!(
                (action_button_width(n) * n as f64 + ACTION_GAP * (n - 1) as f64 - 332.).abs()
                    < 0.001
            );
        }
    }
}
#[cfg(all(test, feature = "ui-tests"))]
mod native_metadata_tests {
    use super::super::presentation::{Admission, layout};
    use super::*;
    use gpui::{Context, Render, TestAppContext};
    struct Fixture {
        note: Notification,
    }
    impl Render for Fixture {
        fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let admission = Admission {
                session_epoch: 1,
                output_epoch: 2,
            };
            let frame = FramePin {
                admission,
                frame_epoch: 3,
            };
            let key = BannerKey {
                id: self.note.id,
                generation: 1,
            };
            let height = measured_banner_height(&self.note, w, cx);
            let stack = layout(Some(admission), 1200, 900, &[(key, height)]).unwrap();
            banner_stack(
                &stack,
                frame,
                &[(key, self.note.clone())],
                Rc::new(|_, _| {}),
                w,
                cx,
            )
            .unwrap()
        }
    }
    #[gpui::test]
    fn stock_progress_and_action_cap_render_native(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let mut note = Notification {
            id: 1,
            app_name: "Synthetic app".into(),
            summary: "Offline".into(),
            body: "Fixture".into(),
            value: 250,
            actions: vec![
                "a".into(),
                "One".into(),
                "b".into(),
                "Ж".repeat(250),
                "c".into(),
                "Three".into(),
            ],
            ..Default::default()
        };
        let initial = note.clone();
        let (host, visual) = cx.add_window_view(move |_, _| Fixture { note: initial });
        visual.update(|w, cx| {
            let h3 = measured_banner_height(&note, w, cx);
            note.actions.extend(["d".into(), "Four".into()]);
            assert_eq!(h3, measured_banner_height(&note, w, cx));
        });
        host.update(visual, |h, cx| {
            h.note = note.clone();
            cx.notify();
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let tree = visual.update(|w, _| w.debug_a11y_tree_json().unwrap());
        let json: serde_json::Value = serde_json::from_str(&tree).unwrap();
        let nodes = json["nodes"].as_object().unwrap();
        assert_eq!(
            nodes
                .values()
                .filter(|n| n["aria"]["role"] == "ProgressIndicator")
                .count(),
            1
        );
        assert!(
            nodes
                .values()
                .any(|n| n["aria"]["role"] == "ProgressIndicator"
                    && n["aria"]["numeric_value"].as_f64() == Some(100.))
        );
        assert!(!nodes.values().any(|n| n["aria"]["label"] == "Four"));
        let a = visual.debug_bounds("banner-action-bounds-1-0").unwrap();
        let b = visual.debug_bounds("banner-action-bounds-1-1").unwrap();
        let c = visual.debug_bounds("banner-action-bounds-1-2").unwrap();
        let card = visual.debug_bounds("banner-bounds-1").unwrap();
        let close = |x: gpui::Pixels, y: gpui::Pixels| f32::from(x - y).abs() <= 1.;
        assert!(close(a.top(), b.top()) && close(b.top(), c.top()));
        assert!(close(a.size.width, b.size.width) && close(b.size.width, c.size.width));
        assert!(close(b.left() - a.right(), px(8.)) && close(c.left() - b.right(), px(8.)));
        assert!(a.left() >= card.left() + px(13.) && c.right() <= card.right() - px(13.));
        let measured = visual.update(|w, cx| measured_banner_height(&note, w, cx));
        assert!(close(card.size.height, px(measured as f32)));
        host.update(visual, |h, cx| {
            h.note.value = -1;
            cx.notify();
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let tree = visual.update(|w, _| w.debug_a11y_tree_json().unwrap());
        let json: serde_json::Value = serde_json::from_str(&tree).unwrap();
        assert!(
            !json["nodes"]
                .as_object()
                .unwrap()
                .values()
                .any(|n| n["aria"]["role"] == "ProgressIndicator")
        );
    }
}

#[cfg(test)]
mod peek_tests {
    use super::*;
    #[test]
    fn collapsed_cards_cap_and_back_to_front() {
        assert!(peek_layers(0, false).is_empty());
        assert!(peek_layers(3, true).is_empty());
        assert_eq!(
            peek_layers(1, false),
            vec![PeekLayer {
                level: 1,
                inset: 10.,
                bottom: 0.
            }]
        );
        assert_eq!(
            peek_layers(usize::MAX, false),
            vec![
                PeekLayer {
                    level: 2,
                    inset: 20.,
                    bottom: 0.
                },
                PeekLayer {
                    level: 1,
                    inset: 10.,
                    bottom: 8.
                }
            ]
        );
    }
}
#[cfg(all(test, feature = "ui-tests"))]
mod native_peek_tests {
    use super::super::presentation::Admission;
    use super::*;
    use gpui::{Context, Modifiers, Render, TestAppContext, point};
    struct PeekFixture {
        notes: Vec<Notification>,
        expanded: BTreeSet<String>,
        emitted: Rc<RefCell<Vec<Intent>>>,
    }
    impl Render for PeekFixture {
        fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let frame = FramePin {
                admission: Admission {
                    session_epoch: 1,
                    output_epoch: 2,
                },
                frame_epoch: 3,
            };
            let locale = Locale::new("C");
            let times =
                HistoryTimeLabels::project(&self.notes, 1, 1_760_000_000_000, &locale, |m| {
                    m.neutral_pattern().to_owned()
                })
                .unwrap();
            let detail = BTreeSet::new();
            let emitted = self.emitted.clone();
            centre_panel(
                &CentreSnapshot {
                    frame,
                    generation: 1,
                    dnd: false,
                    history: &self.notes,
                    expanded: &self.expanded,
                    detailed: &detail,
                    times: &times,
                },
                Rc::new(move |i, _| emitted.borrow_mut().push(i)),
                w,
                cx,
            )
        }
    }
    #[gpui::test]
    fn focused_centre_escape_emits_exact_close_intent(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let capture = emitted.clone();
        let (_, visual) = cx.add_window_view(move |_, _| PeekFixture {
            notes: vec![Notification {
                app_name: "Fixture".into(),
                summary: "Offline".into(),
                ..Default::default()
            }],
            expanded: BTreeSet::new(),
            emitted: capture,
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| {
            w.draw(cx).clear(cx);
            w.focus_next(cx);
            assert!(w.focused(cx).is_some(), "synthetic center must have focus");
            w.draw(cx).clear(cx);
        });
        visual.simulate_keystrokes("shift-escape");
        assert!(emitted.borrow().is_empty());
        visual.simulate_keystrokes("escape");
        assert_eq!(
            emitted.borrow().as_slice(),
            &[centre_intent(
                FramePin {
                    admission: Admission {
                        session_epoch: 1,
                        output_epoch: 2,
                    },
                    frame_epoch: 3,
                },
                1,
                CentreOp::Close
            )]
        );
    }
    #[gpui::test]
    fn collapsed_centre_peek_is_two_real_decorative_layers(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let capture = emitted.clone();
        let (host, visual) = cx.add_window_view(move |_, _| PeekFixture {
            notes: (0..4)
                .map(|i| Notification {
                    app_name: "Fixture mail".into(),
                    summary: format!("Offline {i}"),
                    body: "Synthetic content".into(),
                    ..Default::default()
                })
                .collect(),
            expanded: BTreeSet::new(),
            emitted: capture,
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let lead = visual.debug_bounds("centre-lead-0").unwrap();
        let a = visual.debug_bounds("centre-peek-0-1").unwrap();
        let b = visual.debug_bounds("centre-peek-0-2").unwrap();
        let group = visual.debug_bounds("centre-stack-0").unwrap();
        let near = |a: gpui::Pixels, b: gpui::Pixels| {
            assert!(f32::from(a - b).abs() <= 1., "{a:?} != {b:?}")
        };
        near(a.left(), lead.left() + px(10.));
        near(a.right(), lead.right() - px(10.));
        near(a.bottom(), lead.bottom() + px(8.));
        near(a.size.height, px(48.));
        near(b.left(), lead.left() + px(20.));
        near(b.right(), lead.right() - px(20.));
        near(b.bottom(), lead.bottom() + px(16.));
        near(b.size.height, px(48.));
        near(group.bottom(), lead.bottom() + px(16.));
        assert!(visual.debug_bounds("centre-peek-0-3").is_none());
        visual.simulate_click(
            point(b.left() + b.size.width / 2., b.bottom() - px(2.)),
            Modifiers::default(),
        );
        assert!(emitted.borrow().is_empty());
        let more = visual.debug_bounds("history-expand-bounds-0").unwrap();
        assert!(more.size.width + px(40.) < lead.size.width);
        assert!(more.left() >= lead.left() + px(14. + 38. + 11.) - px(1.));
        assert!(more.bottom() <= lead.bottom());
        visual.simulate_click(
            point(
                more.left() + more.size.width / 2.,
                more.top() + more.size.height / 2.,
            ),
            Modifiers::default(),
        );
        assert_eq!(
            emitted.borrow().as_slice(),
            &[centre_intent(
                FramePin {
                    admission: Admission {
                        session_epoch: 1,
                        output_epoch: 2
                    },
                    frame_epoch: 3
                },
                1,
                CentreOp::ToggleGroup("fixture mail".into())
            )]
        );
        host.update(visual, |h, cx| {
            h.expanded.insert("fixture mail".into());
            cx.notify();
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.debug_bounds("centre-peek-0-1").is_none());
        assert!(visual.debug_bounds("centre-peek-0-2").is_none());
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod native_thumbnail_tests {
    use super::super::{
        cache_image::{PinnedNotificationImages, load_cache_image},
        presentation::{Admission, layout},
        thumbnails::{ThumbnailBuilder, ThumbnailRequest},
    };
    use super::*;
    use gpui::{Context, Render, TestAppContext};
    use std::{fs, os::unix::fs::PermissionsExt};
    fn sample() -> (String, super::super::cache_image::VerifiedCacheImage) {
        let temp = tempfile::tempdir().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let p = temp.path().join(format!(
            "{}.png",
            lawn_toolkit::base::uuid::Uuid::generate()
        ));
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 2, 2);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[20u8, 40, 60].repeat(4)).unwrap();
            writer.finish().unwrap();
        }
        fs::write(&p, bytes).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
        let pixels = load_cache_image(temp.path(), &p).unwrap().unwrap();
        (p.to_str().unwrap().to_owned(), pixels)
    }
    struct BannerFixture {
        note: Notification,
        snapshot: ThumbnailSnapshot,
    }
    impl Render for BannerFixture {
        fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let admission = Admission {
                session_epoch: 1,
                output_epoch: 2,
            };
            let frame = FramePin {
                admission,
                frame_epoch: 3,
            };
            let key = BannerKey {
                id: self.note.id,
                generation: 1,
            };
            let images = self.snapshot.banner(admission, key, &self.note);
            let height = measured_banner_height_with_images(&self.note, images, w, cx);
            let stack = layout(Some(admission), 1200, 900, &[(key, height)]).unwrap();
            banner_stack_with_thumbnails(
                &stack,
                frame,
                &[(key, self.note.clone())],
                Some(&self.snapshot),
                Rc::new(|_, _| {}),
                w,
                cx,
            )
            .unwrap()
        }
    }
    #[gpui::test]
    fn native_verified_thumbnail_uses_source_geometry(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let (reference, pixels) = sample();
        let (_host, visual) = cx.add_window_view(move |_, cx| {
            let note = Notification {
                id: 1,
                app_name: "Synthetic".into(),
                app_icon: "example".into(),
                summary: "Thumbnail".into(),
                body: "Short body".into(),
                image: reference.clone(),
                ..Default::default()
            };
            let admission = Admission {
                session_epoch: 1,
                output_epoch: 2,
            };
            let key = BannerKey {
                id: 1,
                generation: 1,
            };
            let r = ThumbnailRequest::banner(admission, 1, key, &note).unwrap();
            let mut b = ThumbnailBuilder::new(admission, 1, 0);
            assert!(b.accept(
                &r,
                &r,
                PinnedNotificationImages {
                    pin: r.pin(),
                    icon_reference: note.app_icon.clone(),
                    image_reference: reference,
                    icon: None,
                    image: Some(pixels)
                },
                cx
            ));
            let snapshot = b.finish();
            assert_eq!(
                body_width(283., snapshot.banner(admission, key, &note)),
                233.
            );
            BannerFixture { note, snapshot }
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let thumb = visual.debug_bounds("banner-thumbnail-1").unwrap();
        let card = visual.debug_bounds("banner-bounds-1").unwrap();
        let near = |a: gpui::Pixels, b: gpui::Pixels| assert!(f32::from(a - b).abs() <= 1.);
        near(thumb.size.width, px(40.));
        near(thumb.size.height, px(40.));
        near(thumb.right(), card.right() - px(14.));
    }
}

// SPDX-License-Identifier: GPL-3.0-only
// Source-informed from lawn-compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321
// src/shell/clipboard/{clipboard_picker_view,picker_content}.rs.
// Original source notice: Copyright 2026 Reion Wong; see LICENSES/Cutefish-BSD-3-Clause.txt.
//! Retained Toolkit picker content. The unified Shell host may mount it only
//! after a trusted current unlocked session and configured LayerShell frame.
//! No window, independent runtime, clipboard API, image/path read or input
//! injection is performed here. Selection/paste effects are semantic only.
use super::{
    content::{ClipboardEntry, Kind},
    image_preview::{PreviewBox, PreviewPixels, PreviewRequest},
    picker::{self, PickerAction, PickerKey, PickerState, RowPin, TitleMessage},
    preview_queue::{Completion, MAX_VISIBLE_ROWS},
    preview_surface::PreviewSurface,
};
use gpui::{
    ClickEvent, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseMoveEvent, Pixels,
    Point, Rgba, ScrollHandle, Subscription, Window, div, prelude::*, px,
};
#[cfg(all(test, feature = "ui-tests"))]
use gpui::{Keystroke, TestAppContext};
use lawn_toolkit::{
    base::{i18n, locale::Locale},
    ui::{
        color_id::ColorId,
        color_provider::ColorProvider,
        controls,
        icon::ThemeIcon,
        label::{Label, TextAlignment},
        text_field::TextField,
        text_field_view::{Accept as TextFieldAccept, TextFieldEvent, TextFieldView},
        theme::Theme,
    },
};
use std::{io, rc::Rc};

pub const WIDTH: f32 = 720.;
pub const HEIGHT: f32 = 440.;
const PADDING: f32 = 12.;
const HEADER: f32 = 40.;
const ROW: f32 = 36.;
const MAX_PREVIEW_BREAKS: usize = 128;

pub type ShortTime = Rc<dyn Fn(i64, &Locale) -> String>;

/// A view admission witness supplied by the one shared host, not session
/// authentication. The receiver must validate the live frame, store incarnation,
/// generation and current session before consuming anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Intent {
    pub frame: u64,
    pub generation: u64,
    pub action: PickerAction,
}

/// Local rendered image scope. This is not an authenticated presentation
/// receipt: the shared owner must prove actual unlocked current configured
/// LayerShell frame and exact visible rows before requesting a body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageScope {
    pub frame: u64,
    pub revision: u64,
    pub generation: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageInterest {
    Selected,
    Visible(usize),
}

pub struct ClipboardPickerView {
    admitted: Option<u64>,
    editor_frame: Option<u64>,
    image_painted: Option<ImageScope>,
    last_frame: u64,
    revision: u64,
    generation: u64,
    awaiting: bool,
    entries: Vec<ClipboardEntry>,
    images: PreviewSurface,
    state: PickerState,
    locale: Locale,
    short_time: ShortTime,
    filter: Entity<TextFieldView>,
    scroll: ScrollHandle,
    confirm_focus: FocusHandle,
    focus_dirty: bool,
    last_pointer: Option<Point<Pixels>>,
    _sub: Subscription,
}
impl EventEmitter<Intent> for ClipboardPickerView {}

impl ClipboardPickerView {
    pub fn new(
        locale: Locale,
        short_time: ShortTime,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut field = TextField::new("");
        field.placeholder = i18n::tr("Search Clipboard");
        field.text_margins = Some((PADDING, PADDING));
        field.frame_visible = false;
        // Search uses native editor/IME but explicitly no ambient clipboard.
        field.clipboard_enabled = false;
        field.context_menu_enabled = false;
        field.maximum_length = super::content::INDEXED_TEXT_LENGTH;
        field.set_validator(Some(Rc::new(|s| s.len() <= 32768)));
        let filter = cx.new(|cx| TextFieldView::new(field, w, cx));
        let sub = cx.subscribe_in(&filter, w, |this, field, event: &TextFieldEvent, _, cx| {
            if *event == TextFieldEvent::Changed
                && this.admitted.is_some()
                && this.editor_frame == this.admitted
                && !this.awaiting
            {
                let text = field.read(cx).field.text();
                if this.state.set_filter(text, &this.entries, this.generation) {
                    this.invalidate();
                    this.scroll.scroll_to_top_of_item(0);
                    cx.notify();
                }
            }
        });
        Self {
            admitted: None,
            editor_frame: None,
            image_painted: None,
            last_frame: 0,
            revision: 0,
            generation: 0,
            awaiting: false,
            entries: Vec::new(),
            images: PreviewSurface::default(),
            state: PickerState::default(),
            locale,
            short_time,
            filter,
            scroll: ScrollHandle::new(),
            confirm_focus: cx.focus_handle(),
            focus_dirty: true,
            last_pointer: None,
            _sub: sub,
        }
    }
    fn invalidate(&mut self) {
        self.image_painted = None;
        self.images.retire_projection();
        if let Some(next) = self.revision.checked_add(1).filter(|n| *n < u64::MAX) {
            self.revision = next;
        } else {
            self.revision = u64::MAX;
            self.admitted = None;
            self.editor_frame = None;
            self.awaiting = false;
            self.images.revoke();
            self.entries.clear();
            self.state.reset(&[], 0);
        }
    }
    /// Rebind only a newly configured monotonically ordered local frame.
    /// Reject invalid metadata *before* cloning. On rejection no prior history
    /// remains admitted. Actual trusted frame/session verification is external.
    pub fn bind(
        &mut self,
        frame: u64,
        generation: u64,
        entries: &[ClipboardEntry],
        cx: &mut Context<Self>,
    ) -> bool {
        if frame == 0 || frame <= self.last_frame {
            return false;
        }
        self.last_frame = frame;
        self.images.revoke();
        self.editor_frame = None;
        self.invalidate();
        if self.revision == u64::MAX || generation == u64::MAX || !picker::valid_snapshot(entries) {
            self.revoke(cx);
            return false;
        }
        let fresh = self.admitted.is_none();
        self.admitted = Some(frame);
        self.generation = generation;
        self.awaiting = false;
        self.entries = entries.to_vec();
        if fresh {
            self.state.reset(&self.entries, generation);
        } else {
            self.state.refresh(&self.entries, generation);
        }
        self.focus_dirty = true;
        self.last_pointer = None;
        // Rebind retires the old native editor composition before paint.
        // The shared host remains responsible for draining old queued
        // platform events across session/frame lifecycle changes.
        let intended_filter = self.state.filter().to_owned();
        self.filter.update(cx, |field, cx| {
            field.field.enabled = false;
            field.field.cancel_composition();
            field.field.set_text(intended_filter);
            cx.notify();
        });
        self.reveal_selection();
        cx.notify();
        true
    }
    /// Call on hide, lock, seat/session loss and frame retirement. No private
    /// row metadata survives in this view's admitted state.
    pub fn revoke(&mut self, cx: &mut Context<Self>) {
        self.images.revoke();
        self.admitted = None;
        self.editor_frame = None;
        self.awaiting = false;
        self.filter.update(cx, |field, cx| {
            field.field.enabled = false;
            field.field.set_text("");
            field.field.cancel_composition();
            cx.notify();
        });
        self.entries.clear();
        self.state.reset(&[], 0);
        self.generation = 0;
        self.last_pointer = None;
        self.focus_dirty = true;
        self.invalidate();
        cx.notify();
    }
    /// Current locally rendered scope. Host must separately prove actual
    /// configured frame/session/seat and visible row geometry before request.
    pub fn image_scope(&self) -> Option<ImageScope> {
        let frame = self.admitted?;
        let scope = ImageScope {
            frame,
            revision: self.revision,
            generation: self.generation,
        };
        (!self.awaiting
            && !self.state.confirming_clear()
            && self.editor_frame == Some(frame)
            && self.image_painted == Some(scope))
        .then_some(scope)
    }
    /// No disk or clipboard operation here. Only one exact row request is
    /// admitted to the existing serial worker. `visible_rows` are projection
    /// indices from the owner's actual current painted viewport, never all
    /// history rows. Caller must use the pane's verified physical extent.
    pub fn request_image(
        &mut self,
        scope: ImageScope,
        visible_rows: &[usize],
        pane: PreviewBox,
        interest: ImageInterest,
        cx: &mut Context<Self>,
    ) -> Option<PreviewRequest> {
        if self.image_scope() != Some(scope) {
            return None;
        }
        if visible_rows.len() > MAX_VISIBLE_ROWS
            || visible_rows.iter().any(|row| {
                self.state
                    .rows()
                    .get(*row)
                    .and_then(|i| self.entries.get(*i))
                    .is_none()
            })
        {
            self.images.revoke();
            if self.images.take_dirty() {
                cx.notify();
            }
            return None;
        }
        let selected = self
            .state
            .current_index()
            .and_then(|row| self.state.rows().get(row))
            .and_then(|index| self.entries.get(*index));
        let mut visible = Vec::with_capacity(visible_rows.len());
        for row in visible_rows {
            visible.push(self.entries.get(*self.state.rows().get(*row)?)?);
        }
        let requested = match interest {
            ImageInterest::Selected => None,
            ImageInterest::Visible(row) if visible_rows.contains(&row) => {
                Some(self.entries.get(*self.state.rows().get(row)?)?.key.as_str())
            }
            ImageInterest::Visible(_) => {
                self.images.revoke();
                if self.images.take_dirty() {
                    cx.notify();
                }
                return None;
            }
        };
        if !self.images.bind(
            scope.frame,
            scope.revision,
            scope.generation,
            selected,
            &visible,
            pane,
        ) {
            if self.images.take_dirty() {
                cx.notify();
            }
            return None;
        }
        if self.images.take_dirty() {
            cx.notify();
        }
        match interest {
            ImageInterest::Selected => self.images.request_selected(),
            ImageInterest::Visible(_) => self.images.request_visible(requested?),
        }
    }
    /// Accept exactly the existing worker's correlated result. Retired
    /// requests still release the physical slot but never display pixels.
    pub fn complete_image(
        &mut self,
        ticket: &PreviewRequest,
        result: io::Result<Option<PreviewPixels>>,
        cx: &mut Context<Self>,
    ) -> Completion {
        let outcome = self.images.complete(ticket, result);
        if self.images.take_dirty() {
            cx.notify();
        }
        outcome
    }
    pub fn cancelled_image(
        &mut self,
        ticket: &PreviewRequest,
        cx: &mut Context<Self>,
    ) -> Completion {
        let outcome = self.images.cancelled(ticket);
        if self.images.take_dirty() {
            cx.notify();
        }
        outcome
    }
    fn reveal_selection(&self) {
        if let Some(row) = self.state.current_index() {
            self.scroll.scroll_to_item(row);
        }
    }
    fn emit(&mut self, action: PickerAction, cx: &mut Context<Self>) {
        if self.awaiting {
            return;
        }
        let Some(frame) = self.admitted else {
            return;
        };
        let admitted = match &action {
            PickerAction::None => false,
            PickerAction::Close => true,
            PickerAction::Copy(pin) | PickerAction::Paste(pin) | PickerAction::Remove(pin) => self
                .state
                .accepts_row_pin(pin, &self.entries, self.generation),
            PickerAction::Clear(pin) => self.state.take_clear_pin(pin, self.generation),
        };
        if admitted {
            // After dispatch do not issue another action from the same painted
            // callback. Completion/rebind is host-owned, never optimistic IO.
            self.invalidate();
            if self.admitted == Some(frame) {
                self.awaiting = true;
                cx.emit(Intent {
                    frame,
                    generation: self.generation,
                    action,
                });
            }
        }
    }
    /// Toolkit binds plain Enter to its native TextField Accept action,
    /// which GPUI dispatches before raw KeyDown. Capture that exact action
    /// at the painted parent; never infer a picker command from a generic
    /// later editor Accepted/EditingFinished event. The one-action awaiting
    /// gate prevents duplicate acceptance within this admitted frame; the
    /// shared host must still drain held/queued input across frame rebinds.
    fn accept_text_field(
        &mut self,
        frame: u64,
        revision: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.admitted != Some(frame)
            || self.revision != revision
            || self.awaiting
            || self.state.confirming_clear()
        {
            return;
        }
        let field = self.filter.read(cx);
        if !field.field.enabled
            || !field.focus_handle(cx).is_focused(w)
            || field.field.marked_bytes().is_some()
        {
            return;
        }
        self.apply_key(PickerKey::Enter { shift: false }, cx);
        w.prevent_default();
        cx.stop_propagation();
    }
    fn key(&mut self, frame: u64, revision: u64, e: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.admitted != Some(frame) || self.revision != revision || self.awaiting {
            return;
        }
        // A native IME candidate acceptance is not a history action.
        if self.filter.read(cx).field.marked_bytes().is_some() {
            return;
        }
        let m = e.keystroke.modifiers;
        if m.platform || m.control || m.alt {
            return;
        }
        let key = match e.keystroke.key.as_str() {
            "escape" => PickerKey::Escape,
            "up" => PickerKey::Up,
            "down" => PickerKey::Down,
            "pageup" => PickerKey::PageUp,
            "pagedown" => PickerKey::PageDown,
            "home" => PickerKey::Home,
            "end" => PickerKey::End,
            "enter" | "return" | "keypadenter" => PickerKey::Enter { shift: m.shift },
            "delete" => PickerKey::Delete { shift: m.shift },
            _ => return,
        };
        // Navigation may repeat, but never a destructive/copy/paste action.
        if e.is_held
            && matches!(
                key,
                PickerKey::Enter { .. } | PickerKey::Delete { .. } | PickerKey::Escape
            )
        {
            cx.stop_propagation();
            return;
        }
        self.apply_key(key, cx);
        cx.stop_propagation();
    }
    fn apply_key(&mut self, key: PickerKey, cx: &mut Context<Self>) {
        let old = self.state.confirming_clear();
        let action = self.state.handle_key(key, &self.entries, self.generation);
        if old != self.state.confirming_clear() {
            self.focus_dirty = true;
        }
        self.invalidate();
        self.reveal_selection();
        self.emit(action, cx);
        cx.notify();
    }
    fn row(&mut self, frame: u64, revision: u64, pin: RowPin, cx: &mut Context<Self>) {
        if self.admitted != Some(frame) || self.revision != revision {
            return;
        }
        self.emit(PickerAction::Paste(pin), cx);
        cx.notify();
    }
    fn hover_selection(&mut self, frame: u64, revision: u64, row: usize, cx: &mut Context<Self>) {
        if self.admitted != Some(frame)
            || self.revision != revision
            || self.awaiting
            || self.state.confirming_clear()
            || row >= self.state.rows().len()
        {
            return;
        }
        let previous = self.state.current_index();
        self.state.select(row as i32);
        if self.state.current_index() != previous {
            self.invalidate();
            cx.notify();
        }
    }
    fn clear_button(&mut self, frame: u64, revision: u64, confirm: bool, cx: &mut Context<Self>) {
        if self.admitted != Some(frame)
            || self.revision != revision
            || !self.state.confirming_clear()
        {
            return;
        }
        self.apply_key(
            if confirm {
                PickerKey::Enter { shift: false }
            } else {
                PickerKey::Escape
            },
            cx,
        );
    }
}
fn display_text(s: &str) -> String {
    let mut breaks = 0usize;
    for (index, c) in s.char_indices() {
        if matches!(c, '\r' | '\n') {
            breaks += 1;
        }
        if breaks > MAX_PREVIEW_BREAKS || index + c.len_utf8() > 32768 {
            return format!("{}…", &s[..index]);
        }
    }
    s.into()
}
fn label(text: impl Into<String>, selected: bool, theme: &Theme) -> Label {
    let mut l = Label::new(text);
    if selected {
        l.set_color(Some(theme.highlighted_text.into()));
    }
    l.set_font_size(theme.font_size());
    l.set_font_family(theme.font_family.clone());
    l.set_vertically_centered(true);
    l
}
impl Render for ClipboardPickerView {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Clear native TextField buffer on revoked/hidden render; its own
        // clipboard and context-menu path is disabled even when focused.
        let filter = self.state.filter().to_owned();
        let active = self.admitted.is_some() && !self.awaiting && !self.state.confirming_clear();
        let theme = Theme::current(cx).clone();
        self.editor_frame = None;
        self.image_painted = None;
        self.filter.update(cx, |field, cx| {
            field.field.enabled = active;
            let font = (theme.font_size() * 1.4) as f32;
            let placeholder = i18n::tr("Search Clipboard");
            if field.field.font_size != font
                || field.field.font_family != theme.font_family
                || field.field.placeholder != placeholder
            {
                field.field.font_size = font;
                field.field.font_family = theme.font_family.clone();
                field.field.placeholder = placeholder;
                cx.notify();
            }
            if field.field.text() != filter {
                field.set_text(filter, w, cx);
            }
        });
        let Some(frame) = self.admitted else {
            return div().size_full();
        };
        if self.focus_dirty {
            self.focus_dirty = false;
            let focus = if self.state.confirming_clear() {
                self.confirm_focus.clone()
            } else {
                self.filter.read(cx).focus_handle(cx)
            };
            focus.focus(w, cx);
        }
        let revision = self.revision;
        // The host must separately admit the actual configured visible frame;
        // these local callbacks only witness the rendered view revision.
        self.editor_frame = Some(frame);
        if active {
            self.image_painted = Some(ImageScope {
                frame,
                revision,
                generation: self.generation,
            });
        }
        let divider = Rgba::from(ColorProvider::current(cx).get(ColorId::Separator));
        let mut list = div()
            .id("clipboard-list")
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll);
        for (row, index) in self.state.rows().iter().copied().enumerate() {
            let Some(entry) = self.entries.get(index) else {
                continue;
            };
            let Some(pin) = self.state.pin_row(row, &self.entries, self.generation) else {
                continue;
            };
            let selected = self.state.current_index() == Some(row);
            let title = picker::title(
                entry,
                &self.locale,
                |m| match m {
                    TitleMessage::ImageTime => i18n::tr("Image, {time}"),
                    TitleMessage::Files { n } => i18n::trn("{n} File", "{n} Files", n),
                },
                |sec, loc| (self.short_time)(sec, loc),
            );
            let mut item = div()
                .id(("clipboard-row", row))
                .w_full()
                .h(px(ROW))
                .flex_shrink_0()
                .px(px(PADDING))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(6.))
                .when(selected, |s| s.bg(Rgba::from(theme.highlight)))
                .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                    if this.admitted == Some(frame)
                        && this.revision == revision
                        && !this.awaiting
                        && !this.state.confirming_clear()
                        && this
                            .last_pointer
                            .replace(e.position)
                            .is_some_and(|p| p != e.position)
                    {
                        this.hover_selection(frame, revision, row, cx);
                    }
                }))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.row(frame, revision, pin.clone(), cx)
                }));
            // Only bounded in-memory image rows or fixed generic theme
            // resources. Never resolve clipboard URI metadata as paths or
            // inspect the target file to guess its MIME/icon.
            if entry.kind != Kind::Text {
                let graphic = if entry.kind == Kind::Image {
                    self.images
                        .thumbnail(frame, revision, self.generation, &entry.key, row)
                        .unwrap_or_else(|| ThemeIcon::new("image-x-generic", 24.).element(w, cx))
                } else {
                    ThemeIcon::new("text-x-generic", 24.).element(w, cx)
                };
                item = item.child(div().w(px(24.)).h(px(24.)).flex_shrink_0().child(graphic));
            }
            list = list.child(
                item.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(label(title, selected, &theme).element(w, cx)),
                ),
            );
        }
        let mut body = div().flex().flex_1().min_h_0().gap(px(PADDING));
        if let Some(empty) = self.state.empty_reason() {
            let mut l = Label::new(i18n::tr(empty.msgid()));
            l.set_text_alignment(TextAlignment::Center);
            l.set_vertically_centered(true);
            l.set_fades_when_disabled(false);
            l.set_font_size(theme.font_size() * 1.2);
            l.set_font_family(theme.font_family.clone());
            l.set_color(Some(ColorId::DisabledText.into()));
            body = body.child(l.element(w, cx).size_full());
        } else {
            let mut preview = div().flex_1().min_w_0().overflow_hidden();
            if let Some(entry) = self
                .state
                .current_index()
                .and_then(|r| self.state.rows().get(r))
                .and_then(|i| self.entries.get(*i))
            {
                let viewport = w.viewport_size();
                let body_height =
                    (f64::from(viewport.height) - f64::from(3. * PADDING + HEADER + 1.)).max(0.);
                let body_width = (f64::from(viewport.width) - f64::from(2. * PADDING)).max(0.);
                let left = ((body_width - 1.) / 2.).floor() - f64::from(PADDING);
                let preview_width = (body_width - left - f64::from(2. * PADDING + 1.)).max(0.);
                if let Some(image) = self.images.selected(
                    frame,
                    revision,
                    self.generation,
                    &entry.key,
                    preview_width,
                    body_height,
                ) {
                    preview = preview.child(image);
                } else {
                    let mut detail = Label::new(
                        picker::detail(entry)
                            .map(display_text)
                            .unwrap_or_else(|| i18n::tr("Image preview unavailable")),
                    );
                    detail.set_wrap(true);
                    detail.set_fades_when_disabled(false);
                    detail.set_font_size(theme.font_size());
                    detail.set_font_family(theme.font_family.clone());
                    let text_height = detail.ascent(w, cx) + detail.descent(w, cx);
                    let line_height = detail.size_hint(w, cx).height;
                    // Use the same actual source body height as the image pane.
                    let top = ((f64::from(ROW) - text_height) / 2.).round().max(0.);
                    if line_height > 0. {
                        detail.set_maximum_line_count(
                            ((body_height - top) / line_height).floor().clamp(1., 128.) as usize,
                        );
                    }
                    preview = preview
                        .pt(px(top as f32))
                        .child(detail.element(w, cx).w_full());
                }
            }
            body = body
                .child(div().flex_1().min_w_0().overflow_hidden().child(list))
                .child(div().w(px(1.)).flex_shrink_0().bg(divider))
                .child(preview);
        }
        let root = div()
            .relative()
            .size_full()
            .overflow_hidden()
            .capture_key_down(
                cx.listener(move |this, e: &KeyDownEvent, _, cx| this.key(frame, revision, e, cx)),
            )
            .capture_action(cx.listener(move |this, _: &TextFieldAccept, w, cx| {
                this.accept_text_field(frame, revision, w, cx)
            }))
            .child(
                div()
                    .size_full()
                    .p(px(PADDING))
                    .flex_col()
                    .child(
                        div()
                            .h(px(HEADER))
                            .w_full()
                            .flex_shrink_0()
                            .child(self.filter.clone()),
                    )
                    .child(div().h(px(1.)).w_full().flex_shrink_0().bg(divider))
                    .child(body.mt(px(PADDING))),
            );
        if !self.state.confirming_clear() {
            return root;
        }
        // Native Toolkit buttons, opaque modal capture, no background click.
        let mut question = Label::new(i18n::tr("Clear the clipboard history?"));
        question.set_font_size(theme.font_size() * 1.2);
        question.set_font_family(theme.font_family.clone());
        root.child(
            div()
                .id("clipboard-clear-overlay")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(Rgba::from(theme.background))
                .occlude()
                .track_focus(&self.confirm_focus)
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(16.))
                .child(question.element(w, cx))
                .child(
                    div()
                        .flex()
                        .gap(px(PADDING))
                        .child(
                            controls::button("clipboard-cancel", i18n::tr("Cancel"), w, cx)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.clear_button(frame, revision, false, cx)
                                })),
                        )
                        .child(
                            controls::button("clipboard-clear", i18n::tr("Clear"), w, cx).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.clear_button(frame, revision, true, cx)
                                }),
                            ),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_budget_is_utf8_safe_and_does_not_change_original() {
        let source = "line\n".repeat(130) + "tail";
        let shown = display_text(&source);
        assert_eq!(shown.matches('\n').count(), 128);
        assert!(shown.ends_with('…'));
        assert!(source.ends_with("tail"));
        let source = "🦀".repeat(9000);
        let shown = display_text(&source);
        assert!(shown.ends_with('…'));
        assert_eq!(shown.chars().count(), 8193);
    }
    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn native_picker_filter_confirm_pins_and_old_painted_key(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let rows = [
            ClipboardEntry {
                key: "old".into(),
                text: "first fixture".into(),
                ..Default::default()
            },
            ClipboardEntry {
                key: "new".into(),
                text: "second fixture".into(),
                ..Default::default()
            },
        ];
        let initial = rows.clone();
        let (view, visual) = cx.add_window_view(move |w, cx| {
            let mut view =
                ClipboardPickerView::new(Locale::new("C"), Rc::new(|_, _| String::new()), w, cx);
            assert!(view.bind(1, 10, &initial, cx));
            view
        });
        visual.simulate_resize(gpui::size(px(WIDTH), px(HEIGHT)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let emitted = Rc::new(std::cell::RefCell::new(Vec::<Intent>::new()));
        let sink = emitted.clone();
        let _sub = visual.update(|_, cx| {
            cx.subscribe(&view, move |_, intent: &Intent, _| {
                sink.borrow_mut().push(intent.clone())
            })
        });
        view.update(visual, |v, cx| {
            v.filter.update(cx, |field, cx| {
                field.field.set_marked(None, "fixture-action-IME", None);
                assert!(field.field.marked_bytes().is_some());
                cx.notify();
            });
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_keystrokes("enter");
        assert!(
            emitted.borrow().is_empty(),
            "native Accept during IME must not paste"
        );
        let old_revision = view.update(visual, |v, cx| {
            assert!(!v.filter.read(cx).field.clipboard_enabled);
            assert!(!v.filter.read(cx).field.context_menu_enabled);
            let old = v.revision;
            v.filter.update(cx, |f, cx| {
                f.field.set_marked(None, "fixture-IME", None);
                assert!(f.field.marked_bytes().is_some());
                cx.notify();
            });
            let composition_enter = KeyDownEvent {
                keystroke: Keystroke::parse("enter").unwrap(),
                is_held: false,
                prefer_character_input: false,
            };
            v.key(1, old, &composition_enter, cx);
            assert!(!v.awaiting);
            assert!(v.bind(2, 11, &rows, cx));
            v.filter.update(cx, |f, _| {
                assert!(!f.field.enabled);
                assert!(f.field.marked_bytes().is_none());
                assert_eq!(f.field.text(), "");
                assert!(!f.field.commit_ime(None, "late fixture"));
            });
            old
        });
        view.update(visual, |v, cx| {
            // A dispatch from the earlier painted frame must not target the
            // new current frame even if its rows happen to be identical.
            let old = KeyDownEvent {
                keystroke: Keystroke::parse("enter").unwrap(),
                is_held: false,
                prefer_character_input: false,
            };
            v.key(1, old_revision, &old, cx);
            assert!(!v.awaiting);
        });
        visual.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.accept_text_field(1, old_revision, w, cx);
                assert!(!v.awaiting);
            })
        });
        assert!(emitted.borrow().is_empty());
        visual.update(|w, cx| w.draw(cx).clear(cx));
        view.update(visual, |v, cx| {
            let old = v.revision;
            v.hover_selection(2, old, 1, cx);
            assert_ne!(v.revision, old);
            let old_enter = KeyDownEvent {
                keystroke: Keystroke::parse("enter").unwrap(),
                is_held: false,
                prefer_character_input: false,
            };
            v.key(2, old, &old_enter, cx);
            assert!(!v.awaiting);
        });
        assert!(emitted.borrow().is_empty());
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_input("second");
        visual.update(|w, cx| w.draw(cx).clear(cx));
        view.update(visual, |v, _| assert_eq!(v.state.rows(), &[1]));
        visual.simulate_keystrokes("shift-delete");
        visual.update(|w, cx| w.draw(cx).clear(cx));
        view.update(visual, |v, _| assert!(v.state.confirming_clear()));
        visual.simulate_keystrokes("escape");
        visual.update(|w, cx| w.draw(cx).clear(cx));
        view.update(visual, |v, _| assert!(!v.state.confirming_clear()));
        visual.simulate_keystrokes("enter");
        assert!(
            matches!(emitted.borrow().as_slice(), [Intent{frame:2,generation:11,action:PickerAction::Paste(pin)}] if pin.key()=="new")
        );
        visual.simulate_keystrokes("enter");
        assert_eq!(emitted.borrow().len(), 1);
        view.update(visual, |v, cx| {
            v.revoke(cx);
            assert!(v.entries.is_empty());
            assert_eq!(v.filter.read(cx).field.text(), "");
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        visual.simulate_keystrokes("enter");
        assert_eq!(emitted.borrow().len(), 1);
    }
    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn native_verified_clipboard_image_current_view_only(cx: &mut TestAppContext) {
        use crate::clipboard_history::{
            content::{ClipboardPayload, DEFAULT_LIMIT},
            image_preview::load_preview,
            store::ClipboardStore,
        };
        use lawn_toolkit::base::file::TemporaryDirectory;
        cx.update(lawn_toolkit::ui::init);
        let tmp = TemporaryDirectory::new().unwrap();
        let mut store = ClipboardStore::open(tmp.path().join("history"), DEFAULT_LIMIT).unwrap();
        let mut bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut bytes, 3, 2);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header()
                .unwrap()
                .write_image_data(&[110; 18])
                .unwrap();
        }
        let payload: ClipboardPayload = vec![(b"image/png".to_vec(), bytes)];
        store.add(&payload, Some(1)).unwrap();
        let entries = store.entries().to_vec();
        let initial = entries.clone();
        let generation = store.generation();
        let (view, visual) = cx.add_window_view(move |w, cx| {
            let mut v =
                ClipboardPickerView::new(Locale::new("C"), Rc::new(|_, _| String::new()), w, cx);
            assert!(v.bind(1, generation, &initial, cx));
            v
        });
        visual.simulate_resize(gpui::size(px(WIDTH), px(HEIGHT)));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        view.update(visual, |v, cx| {
            let old = v.image_scope().expect("rendered fixture scope");
            assert!(v.bind(2, generation, &entries, cx));
            assert!(v.image_scope().is_none());
            assert!(
                v.request_image(
                    old,
                    &[0],
                    PreviewBox::new(336, 363).unwrap(),
                    ImageInterest::Selected,
                    cx
                )
                .is_none()
            );
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let (scope, request) = view.update(visual, |v, cx| {
            let scope = v.image_scope().expect("new rendered fixture");
            let req = v
                .request_image(
                    scope,
                    &[0],
                    PreviewBox::new(336, 363).unwrap(),
                    ImageInterest::Selected,
                    cx,
                )
                .unwrap();
            (scope, req)
        });
        let result = load_preview(&store, request.clone()).unwrap();
        view.update(visual, |v, cx| {
            assert_eq!(
                v.complete_image(&request, Ok(result), cx),
                Completion::Ready
            )
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        view.update(visual, |v, cx| {
            let key = entries[0].key.as_str();
            assert!(
                v.images
                    .selected(
                        scope.frame,
                        scope.revision,
                        scope.generation,
                        key,
                        336.,
                        363.
                    )
                    .is_some()
            );
            assert!(
                v.images
                    .thumbnail(scope.frame, scope.revision, scope.generation, key, 0)
                    .is_some()
            );
            assert_eq!(
                v.complete_image(&request, Ok(None), cx),
                Completion::Unrelated
            );
            assert!(v.bind(3, generation, &entries, cx));
            assert!(
                v.images
                    .selected(
                        scope.frame,
                        scope.revision,
                        scope.generation,
                        key,
                        336.,
                        363.
                    )
                    .is_none()
            );
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
    }
}

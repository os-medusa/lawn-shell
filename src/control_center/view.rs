// SPDX-License-Identifier: GPL-3.0-only
//! Source composition pinned compositor controlcenter view/layout/status.
//! Stock Lawn Toolkit GPUI controls and current semantic theme; no custom
//! renderer, surface or focus owner. A real host must admit the presented
//! frame and session before routing any UI intent to its current controller.
use super::{
    artwork::Glyph,
    interaction::{ControlCenter, Frame, FramePin, Intent, Page},
    layout::{Measurements, Module, center_layout},
    privacy_view,
    projection::{Card, Detail, MediaAction, ModulesStyle, PanelState, Tile},
    state::ObservationError,
};
use gpui::{
    App, AppContext, Context, Div, Entity, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window,
    div, px,
};
use lawn_toolkit::ui::{
    controls::{self, Slider, SliderEvent, SliderIndicator, SliderState, SliderThumb, SliderTrack},
    geometry::Color,
    icon::Icon,
    label::Label,
    theme::Theme,
};
use std::rc::Rc;
pub type Dispatch = Rc<dyn Fn(FramePin, Intent, &mut App)>;

fn escape_intent(pin: FramePin, event: &KeyDownEvent) -> Option<(FramePin, Intent)> {
    (event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() && !event.is_held)
        .then_some((pin, Intent::Escape))
}

fn clip(s: &str, limit: usize) -> &str {
    &s[..s.floor_char_boundary(s.len().min(limit))]
}
fn label(s: &str, window: &Window, cx: &App) -> impl IntoElement {
    Label::new(clip(s, 512)).element(window, cx)
}
fn title(s: &str, window: &Window, cx: &App) -> impl IntoElement {
    let mut l = Label::new(clip(s, 256));
    l.set_weight(600);
    l.element(window, cx)
}
/// The passive manager's read-only facts must be reachable by an actual
/// accessibility tree as well as visible Toolkit text. No role actions.
fn passive_network_label(
    id: impl Into<gpui::ElementId>,
    text: &str,
    heading: bool,
    window: &Window,
    cx: &App,
) -> gpui::AnyElement {
    let text = clip(text, if heading { 256 } else { 512 });
    let mut label = Label::new(text);
    if heading {
        label.set_weight(600);
    }
    label
        .element(window, cx)
        .id(id)
        .role(gpui::Role::Label)
        .aria_label(text.to_owned())
        .into_any_element()
}
fn tile_label(t: Tile) -> &'static str {
    match t {
        Tile::Wireless => "Wi-Fi",
        Tile::Ethernet => "Ethernet",
        Tile::Bluetooth => "Bluetooth",
        Tile::DarkMode => "Dark Mode",
        Tile::DoNotDisturb => "Do Not Disturb",
        Tile::Camera => "Camera",
        Tile::Microphone => "Microphone",
    }
}
fn tile_detail(t: Tile) -> Option<Detail> {
    match t {
        Tile::Wireless => Some(Detail::Network),
        Tile::Ethernet => Some(Detail::Ethernet),
        Tile::Bluetooth => Some(Detail::Bluetooth),
        _ => None,
    }
}
// All identifiers are fixed source glyphs, not service-supplied paths.
fn tile_icon(t: Tile, on: bool, size: f32, color: Color, cx: &App) -> gpui::AnyElement {
    let glyph = match t {
        Tile::Ethernet => Glyph::Ethernet,
        Tile::Bluetooth => Glyph::Bluetooth,
        Tile::DarkMode => Glyph::Dark,
        Tile::DoNotDisturb => Glyph::DoNotDisturb,
        Tile::Camera => Glyph::Camera,
        Tile::Microphone => Glyph::Microphone,
        Tile::Wireless => {
            let mut icon = Icon::new(
                if on {
                    "network-wireless-connected-100"
                } else {
                    "network-wireless-disabled"
                },
                f64::from(size),
            );
            icon.set_color(Some(color.into()));
            return icon.element(cx);
        }
    };
    glyph.element(size, color)
}

struct SliderBinding {
    state: Entity<SliderState>,
    focus: FocusHandle,
    _subscription: Subscription,
    label: &'static str,
}
impl SliderBinding {
    fn new(
        value: f64,
        brightness: bool,
        pin: FramePin,
        dispatch: Dispatch,
        window: &mut Window,
        cx: &mut Context<CenterView>,
    ) -> Self {
        let state = cx.new(|_| {
            if brightness {
                SliderState::new()
                    .min(1.)
                    .max(100.)
                    .step(1.)
                    .default_value(value as f32)
            } else {
                SliderState::new()
                    .min(0.)
                    .max(1.)
                    .step(0.01)
                    .default_value(value as f32)
            }
        });
        let subscription =
            cx.subscribe_in(&state, window, move |_, _, event: &SliderEvent, _, cx| {
                // A drag belongs to this exact immutable frame, not to a later
                // view after output/session/owner change. Stock release-only
                // controls permit one request per gesture; TODO source continuous
                // settle behavior requires native gesture/owner epoch proof.
                if let SliderEvent::Release(v) = event {
                    let value = f64::from(v.end());
                    let intent = if brightness {
                        Intent::Brightness(value.round() as i32)
                    } else {
                        Intent::Volume(value)
                    };
                    dispatch(pin, intent, cx);
                }
            });
        Self {
            state,
            focus: cx.focus_handle(),
            _subscription: subscription,
            label: if brightness { "Brightness" } else { "Volume" },
        }
    }
    fn element(&self, cx: &App) -> impl IntoElement {
        let theme = Theme::current(cx);
        let pct = self.state.read(cx).percentage().end.clamp(0., 1.);
        Slider::new(&self.state)
            .accessibility_label(self.label)
            .track_focus(&self.focus)
            .w_full()
            .h(px(24.))
            .flex()
            .items_center()
            .child(
                SliderTrack::new(&self.state)
                    .relative()
                    .flex_1()
                    .h(px(24.))
                    .child(
                        SliderIndicator::new(&self.state)
                            .absolute()
                            .left_0()
                            .right_0()
                            .top(px(8.))
                            .h(px(8.))
                            .rounded(px(4.))
                            .bg(gpui::Rgba::from(theme.alternate_background))
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(pct))
                                    .rounded(px(4.))
                                    .bg(gpui::Rgba::from(theme.highlight)),
                            ),
                    )
                    .child(
                        SliderThumb::new(&self.state)
                            .absolute()
                            .left(gpui::relative(pct))
                            .top(px(4.))
                            .size(px(16.))
                            .ml(px(-8.))
                            .rounded(px(8.))
                            .bg(gpui::Rgba::from(theme.text)),
                    ),
            )
    }
}
pub struct CenterView {
    frame: Option<Frame>,
    style: ModulesStyle,
    dispatch: Dispatch,
    brightness: Option<SliderBinding>,
    volume: Option<SliderBinding>,
}
impl CenterView {
    pub fn new(
        controller: &ControlCenter,
        dispatch: Dispatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Self, ObservationError> {
        let mut out = Self {
            frame: None,
            style: controller.style(),
            dispatch,
            brightness: None,
            volume: None,
        };
        out.replace(controller, window, cx)?;
        Ok(out)
    }
    /// Only the checked controller snapshot can construct a view. Replacing
    /// drops old slider entities/subscriptions; old buttons still carry old
    /// pin, so the host must reject them after revoke even at identical data.
    pub fn replace(
        &mut self,
        controller: &ControlCenter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), ObservationError> {
        self.frame = None;
        self.brightness = None;
        self.volume = None;
        self.style = controller.style();
        cx.notify();
        let frame = controller.frame()?;
        if let Some(f) = &frame {
            if f.page == Page::Main {
                self.brightness = f.view.brightness.map(|v| {
                    SliderBinding::new(f64::from(v), true, f.pin, self.dispatch.clone(), window, cx)
                });
            }
            if f.page == Page::Main
                || f.detail
                    .as_ref()
                    .is_some_and(|d| d.detail == Detail::Volume)
            {
                self.volume = f.view.sound.map(|v| {
                    SliderBinding::new(v, false, f.pin, self.dispatch.clone(), window, cx)
                });
            }
        }
        self.frame = frame;
        cx.notify();
        Ok(())
    }
    fn control(
        &self,
        frame: &Frame,
        id: impl Into<gpui::ElementId>,
        label: (&str, bool),
        intent: Intent,
        window: &Window,
        cx: &App,
    ) -> controls::Button {
        let pin = frame.pin;
        let dispatch = self.dispatch.clone();
        controls::button_with_state(id, label.0, label.1, window, cx)
            .on_click(move |_, _, cx| dispatch(pin, intent.clone(), cx))
    }
    fn card(&self, frame: &Frame, card: &Card, window: &Window, cx: &App) -> Div {
        let theme = Theme::current(cx);
        let detail = tile_detail(card.tile);
        let pending = card.tile == Tile::Bluetooth && frame.pending_bluetooth.is_some();
        let enabled = card.enabled && !pending;
        let checked = card.checked == Some(true);
        let dispatch = self.dispatch.clone();
        let pin = frame.pin;
        let tile = card.tile;
        let label_text = if card.manager_overview {
            "Network"
        } else {
            tile_label(tile)
        };
        let circle = self.style == ModulesStyle::Separate && detail.is_none();
        let status = if pending { "Pending" } else { &card.status };
        let mut click = controls::Button::new(format!("cc-card-{tile:?}"))
            .disabled(!enabled)
            .accessibility_label(format!("{label_text}: {status}"))
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(5.))
            .min_w_0()
            .rounded(px(if circle {
                32.
            } else {
                theme.medium_radius as f32
            }))
            .bg(gpui::Rgba::from(if circle && checked {
                theme.highlight
            } else {
                theme.second_background
            }))
            .child(
                div()
                    .flex_none()
                    .size(px(if circle { 36. } else { 28. }))
                    .rounded(px(if circle { 18. } else { 14. }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(if circle {
                        gpui::transparent_black()
                    } else if checked {
                        gpui::Hsla::from(gpui::Rgba::from(theme.highlight))
                    } else {
                        gpui::Hsla::from(gpui::Rgba::from(theme.alternate_background))
                    })
                    .child(if card.manager_overview {
                        // Standard Network preferences category icon, not
                        // an inferred Wi-Fi strength or live traffic icon.
                        let mut icon = Icon::new("preferences-system-network", 16.);
                        icon.set_color(Some(theme.text.into()));
                        icon.element(cx)
                    } else {
                        tile_icon(
                            tile,
                            checked,
                            if circle { 24. } else { 16. },
                            if checked {
                                theme.highlighted_text
                            } else {
                                theme.text
                            },
                            cx,
                        )
                    }),
            )
            .children((!circle).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .overflow_hidden()
                    .child(title(label_text, window, cx))
                    .child(label(status, window, cx))
            }))
            .on_click(move |_, _, cx| dispatch(pin, Intent::Tile(tile), cx));
        if !enabled {
            click = click.opacity(0.6);
        }
        div()
            .size_full()
            .flex()
            .items_center()
            .child(click)
            .children(detail.map(|d| {
                self.control(
                    frame,
                    format!("cc-detail-{d:?}"),
                    ("›", false),
                    Intent::OpenDetail(d),
                    window,
                    cx,
                )
                .w(px(24.))
                .h(px(32.))
            }))
    }
    fn media(&self, frame: &Frame, wide: bool, window: &Window, cx: &App) -> Div {
        let m = &frame.view.media;
        let play = if m.playing {
            MediaAction::Pause
        } else {
            MediaAction::Play
        };
        let theme = Theme::current(cx);
        let art = div()
            .size(px(if wide { 36. } else { 32. }))
            .flex_none()
            .rounded(px(theme.small_radius as f32))
            .bg(gpui::Rgba::from(theme.alternate_background))
            .flex()
            .items_center()
            .justify_center()
            // Source cover placeholder only; no art_reference URL/path IO.
            .child(Icon::new("image", 16.).element(cx));
        let text = div()
            .flex()
            .flex_col()
            .min_w_0()
            .overflow_hidden()
            .child(title(&m.title, window, cx))
            .children((!m.artist.is_empty()).then(|| label(&m.artist, window, cx)));
        let buttons = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .children(
                [
                    (MediaAction::Previous, Glyph::Previous, "Previous"),
                    (
                        play,
                        if m.playing { Glyph::Pause } else { Glyph::Play },
                        if m.playing { "Pause" } else { "Play" },
                    ),
                    (MediaAction::Next, Glyph::Next, "Next"),
                ]
                .into_iter()
                .map(|(action, glyph, text)| {
                    let enabled = m.allows(action);
                    let pin = frame.pin;
                    let dispatch = self.dispatch.clone();
                    controls::Button::new(format!("cc-media-{action:?}"))
                        .accessibility_label(text.to_owned())
                        .disabled(!enabled)
                        .w(px(30.))
                        .h(px(25.))
                        .rounded(px(theme.small_radius as f32))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(gpui::Rgba::from(theme.alternate_background))
                        .child(glyph.element(
                            16.,
                            if enabled {
                                theme.text
                            } else {
                                theme.disabled_text
                            },
                        ))
                        .on_click(move |_, _, cx| dispatch(pin, Intent::Media(action), cx))
                }),
            );
        let root = div()
            .size_full()
            .flex()
            .gap(px(4.))
            .rounded(px(theme.medium_radius as f32))
            .p(px(5.))
            .bg(gpui::Rgba::from(theme.second_background));
        // Source media tile stacks cover/title/transport in narrow or
        // separate modules, and keeps transport beside title in the wide row.
        if wide {
            root.items_center()
                .child(art)
                .child(text.flex_1())
                .child(buttons)
        } else {
            root.flex_col()
                .justify_between()
                .child(art)
                .child(text)
                .child(buttons)
        }
    }
    fn slider_card(
        &self,
        frame: &Frame,
        slider: &SliderBinding,
        volume: bool,
        window: &Window,
        cx: &App,
    ) -> Div {
        let theme = Theme::current(cx);
        div()
            .size_full()
            .rounded(px(theme.medium_radius as f32))
            .bg(gpui::Rgba::from(theme.second_background))
            .p(px(8.))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                (if volume {
                                    if frame.view.volume_icon == "audio-volume-muted-symbolic" {
                                        Glyph::Muted
                                    } else {
                                        Glyph::Volume
                                    }
                                } else {
                                    Glyph::Brightness
                                })
                                .element(16., theme.text),
                            )
                            .child(title(slider.label, window, cx)),
                    )
                    .children(volume.then(|| {
                        self.control(
                            frame,
                            "cc-sound-detail",
                            ("›", false),
                            Intent::OpenDetail(Detail::Volume),
                            window,
                            cx,
                        )
                        .w(px(24.))
                        .h(px(22.))
                    })),
            )
            .child(slider.element(cx))
    }
    fn main(&self, frame: &Frame, window: &Window, cx: &App) -> Div {
        let (privacy_width, privacy_height) =
            privacy_view::measure(&frame.view.users, self.style, window, cx);
        let m = Measurements {
            privacy_width,
            privacy_height,
            brightness_height: 64.,
            sound_height: 64.,
        };
        let Some(layout) = center_layout(
            &frame.view,
            self.style,
            m,
            frame.view.connection_target(self.style),
            f64::from(window.scale_factor()),
        ) else {
            return div();
        };
        let theme = Theme::current(cx);
        let mut root = div()
            .relative()
            .w(px(layout.size.width as f32))
            .h(px(layout.size.height as f32))
            .rounded(px(theme.window_radius as f32))
            .overflow_hidden();
        if self.style == ModulesStyle::Grouped {
            root = root.bg(gpui::Rgba::from(theme.background));
        }
        for place in layout.placements {
            let content = match place.module {
                Module::Card(tile) => frame
                    .view
                    .card(tile)
                    .map(|c| self.card(frame, c, window, cx)),
                Module::Media => Some(self.media(frame, place.bounds.width >= 250., window, cx)),
                Module::Brightness => self
                    .brightness
                    .as_ref()
                    .map(|s| self.slider_card(frame, s, false, window, cx)),
                Module::Sound => self
                    .volume
                    .as_ref()
                    .map(|s| self.slider_card(frame, s, true, window, cx)),
                Module::Privacy => Some(privacy_view::element(
                    &frame.view.users,
                    self.style,
                    window,
                    cx,
                )),
            };
            if let Some(content) = content {
                let module = place.module;
                root = root.child(
                    div()
                        .debug_selector(move || format!("cc-placement-{module:?}"))
                        .absolute()
                        .left(px(place.bounds.x as f32))
                        .top(px(place.bounds.y as f32))
                        .w(px(place.bounds.width as f32))
                        .h(px(place.bounds.height as f32))
                        .overflow_hidden()
                        .child(content),
                );
            }
        }
        root
    }
    fn detail(&self, frame: &Frame, panel: &PanelState, window: &Window, cx: &App) -> Div {
        let theme = Theme::current(cx);
        let pending = panel.detail == Detail::Bluetooth && frame.pending_bluetooth.is_some();
        let passive_network = panel.detail == Detail::Network && !panel.settings_available;
        let header_title = if passive_network {
            passive_network_label("cc-passive-network-title", panel.title, true, window, cx)
        } else {
            title(panel.title, window, cx).into_any_element()
        };
        let header_status = if passive_network {
            passive_network_label(
                "cc-passive-network-status",
                &panel.title_detail,
                false,
                window,
                cx,
            )
        } else {
            label(&panel.title_detail, window, cx).into_any_element()
        };
        let mut header = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                self.control(
                    frame,
                    "cc-detail-back",
                    (
                        if matches!(frame.page, Page::Detail(_)) {
                            "‹"
                        } else {
                            "×"
                        },
                        false,
                    ),
                    Intent::Escape,
                    window,
                    cx,
                )
                .w(px(28.))
                .h(px(28.)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(header_title)
                    .child(header_status),
            );
        if let Some((enabled, checked)) = panel.switch {
            let dispatch = self.dispatch.clone();
            let pin = frame.pin;
            header = header.child(
                controls::switch("cc-panel-switch", "", checked, !enabled || pending, cx)
                    .on_change(move |value, _, _, cx| dispatch(pin, Intent::Toggle(value), cx)),
            );
        }
        let mut root = div()
            .w(px(330.))
            .max_h_full()
            .rounded(px(theme.window_radius as f32))
            .bg(gpui::Rgba::from(theme.background))
            .p(px(10.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(header);
        if pending {
            root = root.child(label("Pending", window, cx));
        }
        for (index, text) in panel.labels.iter().enumerate() {
            root = if passive_network {
                root.child(passive_network_label(
                    ("cc-passive-network-fact", index),
                    text,
                    false,
                    window,
                    cx,
                ))
            } else {
                root.child(label(text, window, cx))
            };
        }
        if let Some(s) = &self.volume {
            root = root.child(s.element(cx));
        }
        if let Some(heading) = &panel.heading {
            root = root.child(title(heading, window, cx));
        }
        if panel.body_visible {
            let mut rows = div()
                .id("cc-panel-rows")
                .flex()
                .flex_col()
                .gap(px(3.))
                .min_h_0()
                .overflow_y_scroll()
                .max_h(px(360.));
            for (index, row) in panel.rows.iter().enumerate() {
                let pin = frame.pin;
                let dispatch = self.dispatch.clone();
                let intent = Intent::Row(row.action.clone());
                rows = rows.child(
                    controls::Button::new(("cc-row", index))
                        .accessibility_label(clip(&row.text, 256).to_owned())
                        .disabled(!row.enabled)
                        .w_full()
                        .min_h(px(40.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(8.))
                        .rounded(px(theme.medium_radius as f32))
                        .bg(gpui::Rgba::from(theme.second_background))
                        .child(
                            Icon::new(
                                if row.active {
                                    "check"
                                } else if row.locked {
                                    "lock"
                                } else {
                                    "info"
                                },
                                16.,
                            )
                            .element(cx),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .flex()
                                .flex_col()
                                .child(title(&row.text, window, cx))
                                .children(
                                    (!row.detail.is_empty())
                                        .then(|| label(&row.detail, window, cx)),
                                ),
                        )
                        .child(label(
                            if row.busy { "Pending" } else { &row.trailing },
                            window,
                            cx,
                        ))
                        .on_click(move |_, _, cx| dispatch(pin, intent.clone(), cx)),
                );
            }
            root = root.child(rows);
        }
        if panel.settings_available {
            root = root.child(
                self.control(
                    frame,
                    "cc-panel-settings",
                    (panel.settings_text, false),
                    Intent::Settings,
                    window,
                    cx,
                )
                .w_full(),
            );
        }
        root
    }
}
impl Render for CenterView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(frame) = &self.frame else {
            return div();
        };
        let pin = frame.pin;
        let dispatch = self.dispatch.clone();
        let content = if let Some(detail) = &frame.detail {
            self.detail(frame, detail, window, cx)
        } else {
            self.main(frame, window, cx)
        };
        // This callback belongs to the exact painted frame, not whatever
        // controller state exists when input eventually reaches the host.
        content.capture_key_down(move |event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                if let Some((pin, intent)) = escape_intent(pin, event) {
                    dispatch(pin, intent, cx);
                }
                // Do not let a held Escape fall through to an outer handler
                // and close a newer page after the first key changed it.
                cx.stop_propagation();
            }
        })
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::*;
    use crate::control_center::{state::ServiceState, tests::observed};
    use gpui::{Modifiers, TestAppContext, point};
    use std::cell::RefCell;

    #[test]
    fn escape_repeats_modifiers_and_old_painted_frames_are_inert() {
        let mut controller = ControlCenter::default();
        controller.observe(observed(), 0).unwrap();
        controller.open_main(ModulesStyle::Grouped).unwrap();
        let main = controller.frame().unwrap().unwrap().pin;
        controller
            .dispatch(main, Intent::OpenDetail(Detail::Volume), 0)
            .unwrap()
            .unwrap();
        let detail = controller.frame().unwrap().unwrap().pin;
        let event = |keys: &'static str, held| KeyDownEvent {
            keystroke: gpui::Keystroke::parse(keys).unwrap(),
            is_held: held,
            prefer_character_input: false,
        };
        let (pin, intent) = escape_intent(detail, &event("escape", false)).unwrap();
        controller.dispatch(pin, intent, 0).unwrap().unwrap();
        let next = controller.frame().unwrap().unwrap().pin;
        assert_eq!(controller.frame().unwrap().unwrap().page, Page::Main);
        assert!(escape_intent(next, &event("escape", true)).is_none());
        assert!(escape_intent(next, &event("shift-escape", false)).is_none());
        let (pin, intent) = escape_intent(detail, &event("escape", false)).unwrap();
        assert!(controller.dispatch(pin, intent, 0).unwrap().is_none());
        assert_eq!(controller.frame().unwrap().unwrap().page, Page::Main);
    }

    #[gpui::test]
    fn real_toolkit_layout_and_frame_pinned_tile(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let mut controller = ControlCenter::default();
        controller.observe(observed(), 0).unwrap();
        controller.open_main(ModulesStyle::Grouped).unwrap();
        let pin = controller.frame().unwrap().unwrap().pin;
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let capture = emitted.clone();
        let (host, visual) = cx.add_window_view(|w, cx| {
            CenterView::new(
                &controller,
                Rc::new(move |pin, intent, _| capture.borrow_mut().push((pin, intent))),
                w,
                cx,
            )
            .unwrap()
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let dark = visual.debug_bounds("cc-placement-Card(DarkMode)").unwrap();
        let media = visual.debug_bounds("cc-placement-Media").unwrap();
        assert!(dark.top() >= media.top());
        visual.simulate_click(
            point(
                dark.left() + dark.size.width / 2.,
                dark.top() + dark.size.height / 2.,
            ),
            Modifiers::default(),
        );
        assert_eq!(&*emitted.borrow(), &[(pin, Intent::Tile(Tile::DarkMode))]);
        controller.open_main(ModulesStyle::Separate).unwrap();
        visual
            .update(|w, cx| host.update(cx, |view, cx| view.replace(&controller, w, cx).unwrap()));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let circle = visual.debug_bounds("cc-placement-Card(DarkMode)").unwrap();
        assert_eq!(circle.size.width, px(64.));
        assert_eq!(circle.size.height, px(64.));
        controller.observe(ServiceState::default(), 1).unwrap();
        visual
            .update(|w, cx| host.update(cx, |view, cx| view.replace(&controller, w, cx).unwrap()));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.debug_bounds("cc-placement-Card(Wireless)").is_none());
        let unknown = visual.debug_bounds("cc-placement-Card(DarkMode)").unwrap();
        visual.simulate_click(
            point(
                unknown.left() + unknown.size.width / 2.,
                unknown.top() + unknown.size.height / 2.,
            ),
            Modifiers::default(),
        );
        assert_eq!(emitted.borrow().len(), 1);
        controller.invalidate().unwrap();
        visual
            .update(|w, cx| host.update(cx, |view, cx| view.replace(&controller, w, cx).unwrap()));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.debug_bounds("cc-placement-Card(DarkMode)").is_none());
    }
    #[gpui::test]
    fn passive_network_overview_native_card_and_detail_never_enable_actions(
        cx: &mut TestAppContext,
    ) {
        use crate::control_center::state::{
            ManagerConnectivity, ManagerState, NetworkOverview, PrimaryKind,
        };
        cx.update(lawn_toolkit::ui::init);
        let mut controller = ControlCenter::default();
        controller
            .observe(
                ServiceState {
                    network_overview: Some(NetworkOverview {
                        state: ManagerState::Global,
                        last_connectivity: ManagerConnectivity::Limited,
                        wireless_hardware_enabled: true,
                        wireless_enabled: true,
                        primary_kind: PrimaryKind::Ethernet,
                    }),
                    network_passive: true,
                    ..Default::default()
                },
                0,
            )
            .unwrap();
        controller.open_main(ModulesStyle::Grouped).unwrap();
        let pin = controller.frame().unwrap().unwrap().pin;
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let capture = emitted.clone();
        let (host, visual) = cx.add_window_view(|w, cx| {
            CenterView::new(
                &controller,
                Rc::new(move |pin, intent, _| capture.borrow_mut().push((pin, intent))),
                w,
                cx,
            )
            .unwrap()
        });
        visual.simulate_accessibility_activation();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let parse = |tree: &str| serde_json::from_str::<serde_json::Value>(tree).unwrap();
        let named = |json: &serde_json::Value, name: &str| {
            json["nodes"]
                .as_object()
                .unwrap()
                .values()
                .any(|n| n["aria"]["label"] == name)
        };
        let read_only_named = |json: &serde_json::Value, name: &str| {
            json["nodes"].as_object().unwrap().values().any(|n| {
                let aria = &n["aria"];
                aria["label"] == name
                    && aria["role"] == "Label"
                    && aria["on_action"].as_array().is_none_or(Vec::is_empty)
            })
        };
        let main = parse(&visual.update(|w, _| w.debug_a11y_tree_json().unwrap()));
        assert!(named(&main, "Network: Global (reported)"));
        assert!(!named(&main, "Wi-Fi: Global (reported)"));
        assert!(visual.debug_bounds("cc-placement-Card(Ethernet)").is_none());
        let card = visual.debug_bounds("cc-placement-Card(Wireless)").unwrap();
        let center = point(
            card.left() + card.size.width / 3.,
            card.top() + card.size.height / 2.,
        );
        visual.simulate_click(center, Modifiers::default());
        assert!(
            emitted.borrow().is_empty(),
            "passive network card must not toggle"
        );
        // The separate stock detail chevron is still accessible, read-only.
        visual.simulate_click(
            point(card.right() - px(12.), card.top() + card.size.height / 2.),
            Modifiers::default(),
        );
        assert_eq!(
            &*emitted.borrow(),
            &[(pin, Intent::OpenDetail(Detail::Network))]
        );
        let result = controller
            .dispatch(pin, Intent::OpenDetail(Detail::Network), 1)
            .unwrap()
            .unwrap();
        assert!(
            result.requests.is_empty(),
            "passive open starts no network scan"
        );
        visual
            .update(|w, cx| host.update(cx, |view, cx| view.replace(&controller, w, cx).unwrap()));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let detail = parse(&visual.update(|w, _| w.debug_a11y_tree_json().unwrap()));
        assert!(
            read_only_named(&detail, "Network"),
            "actual detail tree {detail}"
        );
        assert!(read_only_named(&detail, "Last connectivity check: Limited"));
        assert!(read_only_named(&detail, "Primary connection: Ethernet"));
        assert!(!named(&detail, "Wi-Fi Settings"));
        assert!(
            !detail["nodes"]
                .as_object()
                .unwrap()
                .values()
                .any(|n| n["aria"]["role"] == "Switch")
        );
        controller
            .observe(
                ServiceState {
                    network_passive: true,
                    ..Default::default()
                },
                2,
            )
            .unwrap();
        visual
            .update(|w, cx| host.update(cx, |view, cx| view.replace(&controller, w, cx).unwrap()));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let unavailable = parse(&visual.update(|w, _| w.debug_a11y_tree_json().unwrap()));
        assert!(read_only_named(&unavailable, "Network"));
        assert!(read_only_named(&unavailable, "Unavailable"));
        assert!(read_only_named(&unavailable, "Read-only manager overview"));
        assert!(!named(&unavailable, "Last connectivity check: Limited"));
        assert!(!named(&unavailable, "Wi-Fi Settings"));
        assert!(
            !unavailable["nodes"]
                .as_object()
                .unwrap()
                .values()
                .any(|n| n["aria"]["role"] == "Switch")
        );
        controller.open_main(ModulesStyle::Grouped).unwrap();
        visual
            .update(|w, cx| host.update(cx, |view, cx| view.replace(&controller, w, cx).unwrap()));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let main = parse(&visual.update(|w, _| w.debug_a11y_tree_json().unwrap()));
        assert!(named(&main, "Network: Unavailable"));
        let card = visual.debug_bounds("cc-placement-Card(Wireless)").unwrap();
        visual.simulate_click(
            point(
                card.left() + card.size.width / 3.,
                card.top() + card.size.height / 2.,
            ),
            Modifiers::default(),
        );
        assert_eq!(emitted.borrow().len(), 1);
    }
}

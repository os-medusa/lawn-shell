// SPDX-License-Identifier: GPL-3.0-only
//! Grouped source privacy rows and separate capsule from Cutefish tiles.cpp.
//! Only the validated controller's pure projection is rendered. The app-icon
//! metadata is not a path, and does not cause an image lookup.
use super::{
    artwork::Glyph,
    layout::{INNER_WIDTH, SEPARATE_WIDTH},
    projection::{DeviceUsersTile, ModulesStyle, UsageBadge},
};
use gpui::{
    App, Div, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, Window, div,
    px,
};
use lawn_toolkit::ui::{
    geometry::Color,
    icon::Icon,
    label::Label,
    theme::{Theme, accent},
};
const MAX_PRIVACY_HEIGHT: f64 = 240.;
const USAGE_ICON: f64 = 20.;
fn clip(s: &str, n: usize) -> &str {
    &s[..s.floor_char_boundary(s.len().min(n))]
}
fn usage_badge(badge: UsageBadge) -> (Glyph, Color) {
    match badge {
        UsageBadge::Camera => (Glyph::Camera, accent::GREEN),
        UsageBadge::Microphone => (Glyph::Microphone, accent::ORANGE),
        UsageBadge::SystemAudio => (Glyph::Volume, accent::PURPLE),
    }
}
fn usage_label(text: &str) -> Label {
    let mut l = Label::new(clip(text, 1024));
    l.set_wrap(true);
    l.set_maximum_line_count(2);
    l
}
fn names_label(names: &str) -> Label {
    let mut l = Label::new(clip(names, 512));
    l.set_weight(600);
    l
}
fn geometry(theme: &Theme) -> (f64, f64, f64) {
    let spacing = theme.small_spacing * 1.5;
    let inset = theme.large_spacing + (28. - USAGE_ICON) / 2.;
    let text_width =
        (INNER_WIDTH - inset - 6. - spacing - (theme.large_spacing + 28. + spacing)).max(1.);
    (spacing, inset, text_width)
}
pub(crate) fn measure(
    users: &DeviceUsersTile,
    style: ModulesStyle,
    window: &Window,
    cx: &App,
) -> (f64, f64) {
    if users.rows.is_empty() {
        return (0., 0.);
    }
    if style == ModulesStyle::Separate {
        // Original capsule: 26h, 18 badge, 4 inset, 6 gap, 12 trailing.
        return (
            (4. + 18. + 6. + names_label(&users.names).size_hint(window, cx).width.ceil() + 12.)
                .min(SEPARATE_WIDTH),
            26.,
        );
    }
    let (spacing, inset, text_width) = geometry(Theme::current(cx));
    let h = 2. * inset
        + (users.rows.len().saturating_sub(1) as f64) * spacing
        + users
            .rows
            .iter()
            .map(|row| {
                usage_label(&row.text)
                    .height_for_width(text_width, window, cx)
                    .max(USAGE_ICON)
            })
            .sum::<f64>();
    // Bound expanded lists to the module's scrollable area instead of making
    // the popup exceed the screen. The actual host still clips to configure.
    (INNER_WIDTH, h.ceil().min(MAX_PRIVACY_HEIGHT))
}
pub(crate) fn element(
    users: &DeviceUsersTile,
    style: ModulesStyle,
    window: &Window,
    cx: &App,
) -> Div {
    let theme = Theme::current(cx);
    let root = div()
        .size_full()
        .rounded(px(theme.medium_radius as f32))
        .bg(gpui::Rgba::from(theme.second_background));
    if style == ModulesStyle::Separate {
        let Some(badge) = users.badge else {
            return root;
        };
        let (glyph, color) = usage_badge(badge);
        return root
            .rounded(px(13.))
            .flex()
            .items_center()
            .pl(px(4.))
            .pr(px(12.))
            .gap(px(6.))
            .child(
                div()
                    .size(px(18.))
                    .flex_none()
                    .rounded(px(9.))
                    .bg(gpui::Rgba::from(color))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(glyph.element(12., theme.highlighted_text)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(names_label(&users.names).element(window, cx)),
            );
    }
    let (spacing, inset, text_width) = geometry(theme);
    let rows = div()
        .id("cc-privacy-rows")
        .size_full()
        .flex()
        .flex_col()
        .overflow_y_scroll()
        .gap(px(spacing as f32))
        .p(px(inset as f32))
        .children(users.rows.iter().map(|row| {
            let l = usage_label(&row.text);
            let height = l.height_for_width(text_width, window, cx).max(USAGE_ICON);
            let (glyph, color) = usage_badge(row.badge);
            div()
                .min_h(px(height as f32))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(spacing as f32))
                // The original app icon is deferred until verified shared
                // icon resolution can prove it is a theme glyph.
                .child(Icon::new("info", USAGE_ICON).element(cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(l.element(window, cx).w_full()),
                )
                .child(glyph.element(16., color))
        }));
    root.child(rows)
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::*;
    use crate::control_center::{
        projection::ViewState,
        state::{DeviceUser, ServiceState},
    };
    use gpui::{Context, Render, TestAppContext};
    struct Fixture {
        users: DeviceUsersTile,
    }
    impl Render for Fixture {
        fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
            element(&self.users, ModulesStyle::Grouped, w, cx)
        }
    }
    #[gpui::test]
    fn source_grouped_sentences_and_separate_capsule_use_bounded_native_measurement(
        cx: &mut TestAppContext,
    ) {
        cx.update(lawn_toolkit::ui::init);
        let state = ServiceState {
            device_users: Some(
                (0..128)
                    .map(|i| DeviceUser {
                        name: format!("Fixture {i}"),
                        camera: i == 0,
                        microphone: i != 0,
                        ..Default::default()
                    })
                    .collect(),
            ),
            ..Default::default()
        };
        let users = ViewState::from_state(&state, ModulesStyle::Grouped)
            .unwrap()
            .users;
        assert_eq!(users.rows.len(), 128);
        assert_eq!(users.badge, Some(UsageBadge::Camera));
        assert!(users.rows[0].text.ends_with("using the camera"));
        let (_, visual) = cx.add_window_view(|_, _| Fixture {
            users: users.clone(),
        });
        visual.update(|w, cx| {
            let grouped = measure(&users, ModulesStyle::Grouped, w, cx);
            let capsule = measure(&users, ModulesStyle::Separate, w, cx);
            assert_eq!(grouped, (INNER_WIDTH, MAX_PRIVACY_HEIGHT));
            assert_eq!(capsule.1, 26.);
            assert!(capsule.0 <= SEPARATE_WIDTH);
            assert_eq!(
                measure(&DeviceUsersTile::default(), ModulesStyle::Grouped, w, cx),
                (0., 0.)
            );
            w.draw(cx).clear(cx);
        });
    }
}

// SPDX-License-Identifier: GPL-3.0-only
//! Source-informed composition: lawn-compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321,
//! src/shell/notification/{notification_card,centre_card_content,notification_centre}.rs.
use super::{
    markup::{ProjectionLimits, project_body},
    model::Notification,
    presentation::{BannerKey, CARD_WIDTH, CentreEntry, FramePin, GAP, Stack, centre_entries},
};
use gpui::{
    App, Div, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
    Window, div, px,
};
use lawn_toolkit::ui::{
    button, controls,
    geometry::Color,
    label::{Label, Span},
    theme::Theme,
};
use std::{collections::BTreeSet, rc::Rc};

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
    /// `frame` must be the currently configured frame of the intent's own surface.
    /// `visible` contains only configured banner cards, never pending measurements.
    pub fn admitted(
        &self,
        frame: Option<FramePin>,
        visible: &[BannerKey],
        current_generation: Option<u64>,
        history_generation: u64,
        dnd: bool,
    ) -> bool {
        match self {
            Self::Banner {
                frame: pin, key, ..
            } => pin.matches(frame, visible, *key) && current_generation == Some(key.generation),
            Self::Centre {
                frame: pin,
                generation,
                op,
            } => {
                frame == Some(*pin)
                    && *generation == history_generation
                    && match op {
                        CentreOp::SetDnd { expected, .. } => *expected == dnd,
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
/// Uses the same native toolkit shaper and button hint as the rendered card.
pub fn measured_banner_height(note: &Notification, window: &Window, cx: &App) -> u32 {
    let text = labels(note, false);
    let theme = Theme::current(cx);
    let button_h = |caption: String| {
        button::size_for_label(Label::new(caption).size_hint(window, cx), theme).height
    };
    let header = text
        .app
        .size_hint(window, cx)
        .height
        .max(button_h("×".into()));
    let actions = note.action_list();
    let action_height = if actions.is_empty() {
        0.
    } else {
        6. + actions
            .iter()
            .map(|a| button_h(action_caption(&a.label)))
            .sum::<f64>()
            + 4. * (actions.len() - 1) as f64
    };
    (24. + header
        + 6.
        + text.title.size_hint(window, cx).height
        + 6.
        + text.body.height_for_width(332., window, cx)
        + action_height)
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
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let text = labels(note, false);
    let theme = Theme::current(cx);
    let close = dispatch.clone();
    let click = dispatch.clone();
    let hover = dispatch.clone();
    let mut root = div()
        .id(format!("banner-{}-{}", key.id, key.generation))
        .w(px(CARD_WIDTH as f32))
        .flex()
        .flex_col()
        .gap(px(6.))
        .px(px(14.))
        .py(px(12.))
        .rounded(px(theme.huge_radius as f32))
        .bg(rgba(theme.second_background))
        .on_hover(move |v, _, cx| hover(banner_intent(frame, key, BannerOp::Hover(*v)), cx))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(text.app.element(window, cx).flex_1())
                .child(
                    controls::button(format!("banner-close-{}", key.id), "×", window, cx)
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
                .child(text.body.element(window, cx)),
        );
    let actions_list = note.action_list();
    if !actions_list.is_empty() {
        let mut actions = div().flex().flex_col().gap(px(4.));
        for (i, action) in actions_list.into_iter().enumerate() {
            let send = dispatch.clone();
            let action_key = action.key;
            actions = actions.child(
                controls::button(
                    format!("banner-action-{}-{i}", key.id),
                    action_caption(&action.label),
                    window,
                    cx,
                )
                .w_full()
                .focusable(false)
                .on_click(move |_, _, cx| {
                    send(
                        banner_intent(frame, key, BannerOp::Action(action_key.clone())),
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
    window: &Window,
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
        if measured_banner_height(note, window, cx) != *height {
            return None;
        }
        root = root.child(banner_card(note, *key, frame, dispatch.clone(), window, cx));
    }
    Some(root)
}
pub struct CentreSnapshot<'a> {
    pub frame: FramePin,
    pub generation: u64,
    pub dnd: bool,
    pub history: &'a [Notification],
    pub expanded: &'a BTreeSet<String>,
    pub detailed: &'a BTreeSet<usize>,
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
pub fn centre_panel(
    snapshot: &CentreSnapshot<'_>,
    dispatch: Dispatch,
    window: &Window,
    cx: &App,
) -> Div {
    let theme = Theme::current(cx);
    let frame = snapshot.frame;
    let generation = snapshot.generation;
    let expected = snapshot.dnd;
    let change = dispatch.clone();
    let mut title = Label::new("Notifications");
    title.set_weight(600);
    let mut header = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(title.element(window, cx).flex_1());
    if !snapshot.history.is_empty() {
        header = header.child(centre_button(
            "centre-clear",
            "Clear",
            snapshot,
            CentreOp::Clear,
            dispatch.clone(),
            window,
            cx,
        ));
    }
    header = header.child(centre_button(
        "centre-close",
        "Close",
        snapshot,
        CentreOp::Close,
        dispatch.clone(),
        window,
        cx,
    ));
    let mut list = div()
        .id("notification-history-list")
        .flex()
        .flex_col()
        .gap(px(8.))
        .flex_1()
        .min_h_0()
        .overflow_y_scroll();
    if snapshot.history.is_empty() {
        list = list.child(
            div()
                .h(px(72.))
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
                        .child(Label::new(name).element(window, cx).flex_1())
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
                index, key, hidden, ..
            } => {
                let note = &snapshot.history[index];
                let detail = snapshot.detailed.contains(&index);
                let text = labels(note, detail);
                let mut card = div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .px(px(14.))
                    .py(px(12.))
                    .rounded(px(theme.huge_radius as f32))
                    .bg(rgba(theme.second_background))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(text.app.element(window, cx).flex_1())
                            .child(centre_button(
                                format!("history-remove-{index}"),
                                "×",
                                snapshot,
                                CentreOp::Remove(vec![index]),
                                dispatch.clone(),
                                window,
                                cx,
                            )),
                    )
                    .child(text.title.element(window, cx))
                    .child(text.body.element(window, cx));
                if !note.body.is_empty() {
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
                if hidden > 0 {
                    let label = format!("{hidden} more notifications");
                    card = card.child(centre_button(
                        format!("history-expand-{index}"),
                        &label,
                        snapshot,
                        CentreOp::ToggleGroup(key),
                        dispatch.clone(),
                        window,
                        cx,
                    ));
                }
                list = list.child(card);
            }
        }
    }
    div()
        .size_full()
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(12.))
        .bg(rgba(theme.background))
        .rounded(px(theme.huge_radius as f32))
        .child(header)
        .child(
            controls::switch("centre-dnd", "Do not disturb", expected, false, cx).on_change(
                move |next, _, _, cx| {
                    change(
                        centre_intent(frame, generation, CentreOp::SetDnd { expected, next }),
                        cx,
                    )
                },
            ),
        )
        .child(list)
}
#[cfg(test)]
mod tests {
    use super::super::presentation::Admission;
    use super::*;
    fn frame(n: u64) -> FramePin {
        FramePin {
            admission: Admission {
                session_epoch: 1,
                output_epoch: 2,
            },
            frame_epoch: n,
        }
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
    #[test]
    fn intent_requires_frame_membership_and_current_note_generation() {
        let key = BannerKey {
            id: 1,
            generation: 2,
        };
        let i = banner_intent(frame(3), key, BannerOp::Click);
        assert!(i.admitted(Some(frame(3)), &[key], Some(2), 0, false));
        assert!(!i.admitted(Some(frame(3)), &[], Some(2), 0, false));
        assert!(!i.admitted(Some(frame(4)), &[key], Some(2), 0, false));
        assert!(!i.admitted(Some(frame(3)), &[key], Some(3), 0, false));
    }
    #[test]
    fn centre_intent_requires_current_history_and_dnd() {
        let i = centre_intent(
            frame(3),
            9,
            CentreOp::SetDnd {
                expected: false,
                next: true,
            },
        );
        assert!(i.admitted(Some(frame(3)), &[], None, 9, false));
        assert!(!i.admitted(Some(frame(3)), &[], None, 9, true));
        assert!(!i.admitted(Some(frame(3)), &[], None, 10, false));
        assert!(!i.admitted(None, &[], None, 9, false));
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
            centre_panel(
                &CentreSnapshot {
                    frame: self.frame,
                    generation: 1,
                    dnd: false,
                    history: &self.notes,
                    expanded: &self.expanded,
                    detailed: &self.detail,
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
                    actions: vec!["launch".into(), "Do not launch".into()],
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
        assert!(named("Close"));
        assert!(named("Do not disturb"));
        assert!(named("1 more notifications"));
        assert!(!named("Do not launch"));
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

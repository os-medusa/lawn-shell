// SPDX-FileCopyrightText: 2026 Medusa OS contributors
// SPDX-License-Identifier: MIT AND GPL-3.0-only
//! CalendarView::render from os-medusa/lawn-panel
//! 17cb4b3fa1664d4f4e1242086a50847a1a20bd6b, src/calendar.rs.
//! Reuse the original contents in the shared Toolkit App, without its
//! standalone popup, clock or direct process launch.
use super::calendar::{CalendarState, Intent, Operation};
use gpui::{
    App, Div, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, Window, div,
    px, rgb,
};
use lawn_toolkit::{
    base::locale::Locale,
    ui::{color_id::ColorId, color_provider::ColorProvider, controls::Button, theme::Theme},
};
use std::rc::Rc;

pub type Dispatch = Rc<dyn Fn(Intent, &mut App)>;

pub fn grid(
    state: &CalendarState,
    locale: &Locale,
    dispatch: Dispatch,
    window: &Window,
    cx: &App,
) -> Div {
    // The standalone CalendarView took Palette::colors(); the shared App
    // already owns the same Toolkit color fields. Preserve source paint.
    let theme = Theme::current(cx);
    let background = theme.background.argb() & 0xffffff;
    let foreground = theme.text.argb() & 0xffffff;
    let secondary = theme.disabled_text.argb() & 0xffffff;
    let hover = theme.alternate_background.argb() & 0xffffff;
    let focus: gpui::Rgba = ColorProvider::current(cx)
        .get(ColorId::ButtonFocusRing)
        .into();
    let stroke = 1.0 / window.scale_factor();

    // Original div hit regions retain their geometry and paint. Base owns
    // keyboard/focus/accessibility, and emits only the current local intent.
    let pin = state.pin();
    let button = |id: String, label: String, op: Operation| {
        let emit = dispatch.clone();
        Button::new(id)
            .accessibility_label(label)
            .border(px(stroke))
            .border_color(gpui::transparent_black())
            .focus_visible(move |style| style.border_color(focus))
            .cursor_pointer()
            .on_click(move |_, _, cx| emit(Intent { pin, operation: op }, cx))
    };

    let cells = state.model().cells();
    let mut grid = div().flex().flex_col().gap(px(2.));
    {
        // Existing Shell locale input replaces the standalone fixed English
        // labels when actual native-locale formatting is available.
        #[cfg(feature = "native-locale")]
        let title: Vec<_> = (1..=7)
            .map(|day| locale.day_name(day, lawn_toolkit::base::locale::FormatType::Short, false))
            .collect();
        #[cfg(not(feature = "native-locale"))]
        let title = {
            let _ = locale;
            ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
        };
        grid = grid.child(div().flex().items_center().justify_between().children(
            title.into_iter().map(|day| {
                div()
                    .w(px(40.))
                    .h(px(24.))
                    .flex()
                    .justify_center()
                    .items_center()
                    .text_color(rgb(secondary))
                    .text_size(px(11.))
                    .child(day)
            }),
        ));
    }
    for week in 0..6 {
        let mut row = div().flex().items_center().justify_between();
        for weekday in 0..7 {
            let index = week * 7 + weekday;
            let item = div()
                .w(px(40.))
                .h(px(28.))
                .flex()
                .justify_center()
                .items_center()
                .rounded(px(5.));
            row = if let Some(day) = cells[index] {
                let ink = if day.in_month { foreground } else { secondary };
                let date = day.date;
                let id = format!("calendar-day-{index}");
                let label = if day.today {
                    format!("{date}, Today")
                } else {
                    date.to_string()
                };
                let control = button(id.clone(), label, Operation::Select(date))
                    .size_full()
                    .flex()
                    .justify_center()
                    .items_center()
                    .rounded(px(5.))
                    .text_color(rgb(ink))
                    .hover(move |style| style.bg(rgb(hover)))
                    .child(if day.today {
                        format!("•{}", date.day())
                    } else {
                        date.day().to_string()
                    });
                let control = if day.selected {
                    control.bg(rgb(hover))
                } else {
                    control
                };
                row.child(item.debug_selector(move || id.clone()).child(control))
            } else {
                row.child(item)
            };
        }
        grid = grid.child(row);
    }
    let content = div()
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    button(
                        "previous-month".into(),
                        "Previous month".into(),
                        Operation::Previous,
                    )
                    .px(px(12.))
                    .py(px(5.))
                    .rounded(px(4.))
                    .hover(move |s| s.bg(rgb(hover)))
                    .child("‹"),
                )
                .child(div().text_size(px(16.)).child(state.model().label()))
                .child(
                    button("next-month".into(), "Next month".into(), Operation::Next)
                        .px(px(12.))
                        .py(px(5.))
                        .rounded(px(4.))
                        .hover(move |s| s.bg(rgb(hover)))
                        .child("›"),
                ),
        )
        .child(grid)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(secondary))
                        .child(state.model().selected().to_string()),
                )
                .child(
                    button("today".into(), "Today".into(), Operation::Today)
                        .px(px(7.))
                        .py(px(4.))
                        .rounded(px(4.))
                        .hover(move |s| s.bg(rgb(hover)))
                        .child("Today"),
                ),
        )
        // The original settings link launches a process and Close removes a
        // window. Neither is an admitted local CalendarState operation; keep
        // the source unavailable label and let the popup's real host close it.
        .child(
            div()
                .text_size(px(12.))
                .text_color(rgb(secondary))
                .child("Date & time settings unavailable"),
        );
    div()
        .w(px(328.))
        .h_full()
        .p(px(10.))
        .overflow_hidden()
        .bg(rgb(background))
        .text_color(rgb(foreground))
        .text_size(px(13.))
        .child(
            div()
                .id("calendar-scroll")
                .size_full()
                .overflow_y_scroll()
                .child(content),
        )
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::*;
    use gpui::{Context, IntoElement, Modifiers, Render, TestAppContext, point};
    use jiff::civil::date;
    use std::cell::RefCell;
    struct Fixture {
        state: CalendarState,
        dispatch: Dispatch,
    }
    impl Render for Fixture {
        fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            grid(
                &self.state,
                &Locale::new("en_US"),
                self.dispatch.clone(),
                w,
                cx,
            )
        }
    }
    #[gpui::test]
    fn actual_calendar_grid_exact_date_click(cx: &mut TestAppContext) {
        cx.update(lawn_toolkit::ui::init);
        let mut state = CalendarState::new(1, date(2024, 2, 29)).unwrap();
        let initial = state.clone();
        let pin = state.pin();
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let sink = emitted.clone();
        let (_, visual) = cx.add_window_view(move |_, _| Fixture {
            state: initial,
            dispatch: Rc::new(move |i, _| sink.borrow_mut().push(i)),
        });
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let a = visual.debug_bounds("calendar-day-0").unwrap();
        let b = visual.debug_bounds("calendar-day-1").unwrap();
        let c = visual.debug_bounds("calendar-day-7").unwrap();
        assert!(a.right() <= b.left() && a.bottom() <= c.top());
        visual.simulate_click(
            point(a.left() + a.size.width / 2., a.top() + a.size.height / 2.),
            Modifiers::default(),
        );
        assert_eq!(
            emitted.borrow().as_slice(),
            &[Intent {
                pin,
                operation: Operation::Select(date(2024, 1, 29))
            }]
        );
        assert!(state.apply(emitted.borrow()[0]));
        assert!(!state.apply(emitted.borrow()[0]));
    }
}

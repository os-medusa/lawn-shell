// SPDX-License-Identifier: GPL-3.0-only
//! Calendar contents rendered with the already-owned Toolkit App. No native
//! popup opening or clock source; host owns exact popup incarnation.
use super::calendar::{CalendarState, Intent, Operation};
use gpui::{App, Div, InteractiveElement, ParentElement, Styled, Window, div, px};
use lawn_toolkit::{
    base::locale::Locale,
    ui::{controls, theme::Theme},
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
    let theme = Theme::current(cx);
    let pin = state.pin();
    let control = |id: String, label: String, op: Operation, w: f32| {
        let emit = dispatch.clone();
        controls::button(id, label, window, cx)
            .w(px(w))
            .h(px(28.))
            .px(px(0.))
            .on_click(move |_, _, cx| emit(Intent { pin, operation: op }, cx))
    };
    // Preserve standalone source's deterministic YYYY-MM header and
    // Monday-first labels. Native-locale optionally names weekdays via Toolkit.
    let title = state.model().label();
    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .child(
            control("calendar-prev".into(), "‹".into(), Operation::Previous, 34.)
                .accessibility_label("Previous month"),
        )
        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
        .child(
            control("calendar-next".into(), "›".into(), Operation::Next, 34.)
                .accessibility_label("Next month"),
        );
    #[cfg(feature = "native-locale")]
    let day_names: Vec<_> = (1..=7)
        .map(|day| locale.day_name(day, lawn_toolkit::base::locale::FormatType::Short, false))
        .collect();
    #[cfg(not(feature = "native-locale"))]
    let day_names: Vec<_> = {
        let _ = locale;
        ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    };
    let weekdays = div().flex().justify_between().children(
        day_names
            .into_iter()
            .map(|day| div().w(px(40.)).text_center().child(day)),
    );
    let mut root = div()
        .w(px(328.))
        .p(px(12.))
        .flex()
        .flex_col()
        .gap(px(2.))
        .rounded(px(theme.medium_radius as f32))
        .bg(gpui::Rgba::from(theme.second_background))
        .child(header)
        .child(weekdays);
    for (week, cells) in state.model().cells().chunks(7).enumerate() {
        let mut row = div().flex().justify_between();
        for (column, cell) in cells.iter().enumerate() {
            let label = format!("calendar-day-{}", week * 7 + column);
            row = if let Some(day) = cell {
                let text = if day.today {
                    format!("•{}", day.date.day())
                } else {
                    day.date.day().to_string()
                };
                let full = if day.today {
                    format!("{}, Today", day.date)
                } else {
                    day.date.to_string()
                };
                let button = control(label.clone(), text, Operation::Select(day.date), 40.)
                    .accessibility_label(full);
                let cell = div()
                    .w(px(40.))
                    .h(px(28.))
                    .debug_selector(move || label.clone())
                    .child(button);
                let cell = if day.selected {
                    cell.rounded(px(theme.medium_radius as f32))
                        .border_1()
                        .border_color(gpui::Rgba::from(theme.text))
                } else {
                    cell
                };
                let cell = if !day.in_month {
                    cell.opacity(0.5)
                } else {
                    cell
                };
                row.child(cell)
            } else {
                row.child(div().w(px(40.)).h(px(28.)))
            };
        }
        root = root.child(row);
    }
    root.child(
        div()
            .flex()
            .justify_end()
            .debug_selector(|| "calendar-today".into())
            .child(control(
                "calendar-go-today".into(),
                "Today".into(),
                Operation::Today,
                84.,
            )),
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

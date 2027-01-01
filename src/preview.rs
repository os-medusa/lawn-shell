// SPDX-License-Identifier: GPL-3.0-only
//! Explicit ordinary application-window preview. No LayerShell or session
//! roles, service names, application launch, capture or storage.
use crate::{
    launcher::config::StartupLayout,
    panel::{
        clock::ClockPreferences,
        live_clock::{ClockZone, LiveClockConfig, LivePanelClock},
        view::passive_clock_strip,
    },
    shell_app::{self, HostError},
};
use gpui::{
    App, AppContext, Context, Entity, GraphicalEnvironment, IntoElement, ParentElement, Render,
    Styled, Subscription, TitlebarOptions, Window, WindowKind, WindowOptions, div, px,
};
use lawn_toolkit::{
    base::locale::Locale,
    ui::{label::Label, theme::Theme},
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Debug)]
pub enum PreviewError {
    Host(HostError),
    Connection,
    Window(String),
}
impl From<HostError> for PreviewError {
    fn from(error: HostError) -> Self {
        Self::Host(error)
    }
}
impl std::fmt::Display for PreviewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Host(error) => std::fmt::Display::fmt(error, f),
            Self::Connection => f.write_str("ordinary Wayland preview connection unavailable"),
            Self::Window(error) => write!(f, "ordinary preview window could not open: {error}"),
        }
    }
}
impl std::error::Error for PreviewError {}

struct Preview {
    clock: Entity<LivePanelClock>,
    _clock_subscription: Subscription,
}
impl Preview {
    fn new(cx: &mut Context<Self>) -> Self {
        let config = LiveClockConfig::new(
            ClockPreferences {
                twenty_four_hour: true,
                show_date: true,
                show_seconds: false,
            },
            Locale::system(),
            ClockZone::System,
        );
        let clock = cx.new(|cx| LivePanelClock::new(config, cx));
        let subscription = cx.observe(&clock, |_, _, cx| cx.notify());
        Self {
            clock,
            _clock_subscription: subscription,
        }
    }
}
impl Render for Preview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current(cx);
        let clock = self
            .clock
            .read(cx)
            .presentation()
            .and_then(|clock| passive_clock_strip(clock, window, cx));
        div()
            .size_full()
            .bg(gpui::Rgba::from(theme.background))
            .text_color(gpui::Rgba::from(theme.text))
            .flex()
            .flex_col()
            .child(clock.unwrap_or_else(|| {
                div()
                    .p(px(12.))
                    .child(Label::new("Local time unavailable").element(window, cx))
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .p(px(20.))
                    .gap(px(8.))
                    .child(Label::new("Lawn Shell preview").element(window, cx))
                    .child(Label::new("Session not attached.").element(window, cx))
                    .child(
                        Label::new(
                            "Panel clock preview only; the existing desktop remains active.",
                        )
                        .element(window, cx),
                    ),
            )
    }
}

fn options() -> WindowOptions {
    WindowOptions {
        kind: WindowKind::Normal,
        titlebar: Some(TitlebarOptions {
            title: Some("Lawn Shell preview".into()),
            ..Default::default()
        }),
        app_id: Some("lawn-shell-preview".into()),
        ..Default::default()
    }
}

/// Uses the existing single GPUI App, using the explicit ordinary named
/// display only. The preview makes no positive session-readiness claim.
pub fn run() -> Result<(), PreviewError> {
    shell_app::process_launch_preflight()?;
    let environment = GraphicalEnvironment::detect();
    let display = environment.wayland_display.clone();
    let runtime = environment.xdg_runtime_dir.clone();
    let request = shell_app::wayland_request(environment)?;
    let opened = Rc::new(Cell::new(false));
    let created = opened.clone();
    let result = Rc::new(RefCell::new(None));
    let failure = result.clone();
    shell_app::run_host(
        request,
        StartupLayout::default(),
        result,
        move |cx: &mut App| {
            let actual = cx.graphical_environment().ok_or(PreviewError::Connection)?;
            if actual.wayland_display != display
                || actual.xdg_runtime_dir != runtime
                || actual.x11_display.is_some()
            {
                return Err(PreviewError::Connection);
            }
            // The shared run_host uses Explicit quit mode. This one ordinary
            // window's closure must also terminate its owning App and timer.
            let closed = created.clone();
            cx.on_window_closed(move |cx, _| {
                // This App opens only the preview window. A close observed
                // before the successful open waiter resumes still proves
                // that the local window existed, not that a frame presented.
                closed.set(true);
                cx.quit();
            })
            .detach();
            let opening = cx.open_window(options(), |_, cx| cx.new(Preview::new));
            // GPUI Fast 0.1.24 opens the window asynchronously. Await the
            // actual result in this App's foreground task, not a second loop.
            cx.spawn(async move |cx| match opening.await {
                Ok(_) => {
                    created.set(true);
                    eprintln!(
                        "Lawn Shell preview window opened; shared shell session not attached."
                    );
                }
                Err(error) => {
                    cx.update(|app| {
                        shell_app::fail_host(
                            app,
                            &failure,
                            PreviewError::Window(error.to_string()),
                        );
                    });
                }
            })
            .detach();
            Ok(())
        },
    )?;
    if !opened.get() {
        return Err(PreviewError::Connection);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_uses_a_regular_application_window() {
        let opts = options();
        assert_eq!(opts.kind, WindowKind::Normal);
        assert!(opts.display_id.is_none());
        assert_eq!(opts.app_id.as_deref(), Some("lawn-shell-preview"));
    }
}

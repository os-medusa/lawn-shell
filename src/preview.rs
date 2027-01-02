// SPDX-License-Identifier: GPL-3.0-only
//! Explicit ordinary application-window preview. No LayerShell or session
//! roles, service names, application launch or capture. Read only the same
//! Lawn preferences and installed-app catalogue as the existing Shell.
use crate::{
    dock::{
        presentation::{Direction, Visibility},
        settings::DockSettings,
        strip::{PassiveDockStrip, passive_window_size},
    },
    launcher::{
        config::StartupLayout,
        metrics::{Margins, Metrics},
        view::preview_grid,
    },
    panel::{
        clock::ClockPreferences,
        live_clock::{ClockZone, LiveClockConfig, LivePanelClock},
        model::HEIGHT as PANEL_HEIGHT,
        view::passive_clock_strip,
    },
    shell_app::{self, HostError},
    shell_modules::ShellModules,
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
    env,
    path::PathBuf,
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
    _catalog_subscription: Subscription,
    settings: Option<DockSettings>,
    dock: PassiveDockStrip,
}
impl Preview {
    fn new(settings: Option<DockSettings>, cx: &mut Context<Self>) -> Self {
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
            _catalog_subscription: cx.observe_global::<ShellModules>(|_, cx| cx.notify()),
            settings,
            dock: PassiveDockStrip::default(),
        }
    }
}
// The preview's local header and Dock reserve space inside this regular
// window only. These are not compositor output/role/zone observations.
const HEADER_BOTTOM: i32 = PANEL_HEIGHT as i32 + 108;

fn launcher_margins(
    size: (i32, i32),
    scale: f32,
    visible_dock: Option<&DockSettings>,
) -> Option<Margins> {
    let mut margins = Margins {
        top: HEADER_BOTTOM,
        ..Margins::default()
    };
    if let Some(settings) = visible_dock {
        if !scale.is_finite() || !(1. ..=4.).contains(&scale) {
            return None;
        }
        let (_, w, h) = passive_window_size(settings, size, (scale * 120.).round() as u32)?;
        match settings.options().direction {
            Direction::Left => margins.left = w as i32,
            Direction::Right => margins.right = w as i32,
            Direction::Bottom => margins.bottom = h as i32,
        }
    }
    Some(margins)
}

fn launcher_metrics(size: (i32, i32), margins: Margins) -> Option<Metrics> {
    let (width, height) = size;
    if !(1..=32768).contains(&width) || !(1..=32768).contains(&height) {
        return None;
    }
    let metrics = Metrics::fullscreen(width, height, margins);
    // Source minimum cell dimensions do not fit every tiny ordinary window.
    // Withhold rather than drawing tiles into the existing Panel/Dock/header.
    metrics
        .grid_area
        .contains(metrics.page_grid())
        .then_some(metrics)
}

impl Render for Preview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current(cx);
        let clock = self
            .clock
            .read(cx)
            .presentation()
            .and_then(|clock| passive_clock_strip(clock, window, cx));
        let modules = cx.try_global::<ShellModules>();
        let snapshot = modules.and_then(|m| m.catalog().current());
        let dock = self
            .settings
            .as_ref()
            .filter(|settings| settings.options().visibility == Visibility::AlwaysShow)
            .and_then(|settings| self.dock.render(settings, snapshot, window, cx));
        let dock_message = if dock.is_some() {
            "Original Dock and Panel visuals; session not attached."
        } else {
            "Dock unavailable at this size or under current preferences; session not attached."
        };
        let viewport = window.viewport_size();
        let size = (
            viewport.width.as_f32().round() as i32,
            viewport.height.as_f32().round() as i32,
        );
        let margins = launcher_margins(
            size,
            window.scale_factor(),
            self.settings.as_ref().filter(|_| dock.is_some()),
        );
        let metrics = margins.and_then(|m| launcher_metrics(size, m));
        // The existing registry route binds the same generation fence to
        // Catalog and Launcher. Do not paint retained rows while either
        // side's complete current projection is unavailable.
        let launcher = modules
            .filter(|m| m.launcher().has_catalog())
            .and_then(|m| snapshot.map(|s| (s, m.launcher().model())));
        let (grid, launcher_message) = match (launcher, metrics.as_ref()) {
            (Some((catalogue, model)), Some(metrics)) => {
                let (grid, shown, count) = preview_grid(catalogue, model, metrics, window, cx);
                (
                    Some(grid),
                    format!("Original Launcher grid: {shown} of {count} entries (read-only)."),
                )
            }
            (None, _) => (None, "Application catalogue unavailable.".to_owned()),
            (_, None) => (None, "Launcher grid unavailable at this size.".to_owned()),
        };
        let header_margins = margins.unwrap_or_default();
        let mut canvas = div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(gpui::Rgba::from(theme.background))
            .text_color(gpui::Rgba::from(theme.text));
        if let Some(grid) = grid {
            canvas = canvas.child(div().absolute().left_0().top_0().size_full().child(grid));
        }
        if let Some(view) = dock {
            canvas = canvas.child(view);
        }
        canvas
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top_0()
                    .h(px(PANEL_HEIGHT as f32))
                    .child(clock.unwrap_or_else(|| {
                        div()
                            .p(px(12.))
                            .child(Label::new("Local time unavailable").element(window, cx))
                    })),
            )
            .child(
                div()
                    .absolute()
                    .top(px(PANEL_HEIGHT as f32 + 12.))
                    .left(px(header_margins.left as f32 + 20.))
                    .right(px(header_margins.right as f32 + 20.))
                    .h(px((HEADER_BOTTOM - PANEL_HEIGHT as i32 - 12) as f32))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(Label::new("Lawn Shell preview").element(window, cx))
                    .child(Label::new(dock_message).element(window, cx))
                    .child(Label::new(launcher_message).element(window, cx))
                    .child(
                        Label::new("No Launcher actions/search, app launches or desktop roles.")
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
            if let Err(error) = crate::shell_startup::install_preview_catalog(cx, &actual) {
                eprintln!("Lawn Shell preview: application catalogue unavailable: {error}");
            }
            let config_home = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
            let home = env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.parent().is_some());
            let settings = DockSettings::load(config_home.as_deref(), home.as_deref()).ok();
            let opening =
                cx.open_window(options(), |_, cx| cx.new(|cx| Preview::new(settings, cx)));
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
    fn source_preview_grid_keeps_panel_and_existing_dock_space() {
        let size = (1280, 800);
        for (direction, side) in [
            ("bottom", Direction::Bottom),
            ("left", Direction::Left),
            ("right", Direction::Right),
        ] {
            let settings = DockSettings::parse(&format!(
                "pinned = ['mail.desktop']\n[dock]\ndirection = '{direction}'\n"
            ))
            .unwrap();
            assert_eq!(settings.options().direction, side);
            let margins = launcher_margins(size, 1.5, Some(&settings)).unwrap();
            let metrics = launcher_metrics(size, margins).unwrap();
            assert!(metrics.grid_area.y >= HEADER_BOTTOM);
            assert!(metrics.grid_area.contains(metrics.page_grid()));
            match side {
                Direction::Bottom => {
                    assert!(margins.bottom > 0);
                    assert!(metrics.grid_area.bottom() <= size.1 - margins.bottom);
                }
                Direction::Left => {
                    assert!(margins.left > 0);
                    assert!(metrics.grid_area.x >= margins.left);
                }
                Direction::Right => {
                    assert!(margins.right > 0);
                    assert!(metrics.grid_area.right() <= size.0 - margins.right);
                }
            }
        }
        assert!(launcher_metrics((80, 80), Margins::default()).is_none());
        assert!(
            launcher_metrics(
                (1280, 800),
                launcher_margins((1280, 800), 1., None).unwrap()
            )
            .is_some()
        );
    }

    #[test]
    fn preview_uses_a_regular_application_window() {
        let opts = options();
        assert_eq!(opts.kind, WindowKind::Normal);
        assert!(opts.display_id.is_none());
        assert_eq!(opts.app_id.as_deref(), Some("lawn-shell-preview"));
    }
}

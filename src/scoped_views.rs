// SPDX-License-Identifier: GPL-3.0-only
//! Passive content for the two supervised windows. A role observation is not a
//! presented frame, a task roster, a pointer region or an action capability.
use crate::{
    application_catalog::Snapshot,
    application_icons,
    dock::{
        presentation::{Direction, DockMetrics, Visibility},
        settings::DockSettings,
        view::strip_chrome,
    },
    panel::{
        clock::ClockPreferences,
        live_clock::{ClockZone, LiveClockConfig, LivePanelClock},
        view::passive_clock_strip,
    },
    scoped_roots::{Component, Target},
    shell_modules::ShellModules,
};
use gpui::{
    AnyWindowHandle, App, AppContext, Context, Div, Entity, IntoElement,
    LawnPassiveRoleObservation as Role, LawnPassiveRoleStatus as Status, ParentElement, Render,
    Styled, Subscription, Task, Window, WindowHandle, div, px,
};
use lawn_toolkit::{base::locale::Locale, ui::label::Label};
use std::{cell::RefCell, collections::BTreeMap, env, io, path::PathBuf, rc::Rc};

fn dock_component(settings: &DockSettings, (width, height): (i32, i32)) -> Option<Component> {
    let options = settings.options();
    let horizontal = options.direction == Direction::Bottom;
    let (along, across) = if horizontal {
        (width, height)
    } else {
        (height, width)
    };
    let count = i32::try_from(settings.pins().len()).ok()?.checked_add(2)?;
    let metrics = DockMetrics::fit(options.icon_size, Some(along), count, 1, options.edge_gap());
    let length = metrics
        .length(count)
        .checked_add(metrics.section_extent())?;
    let thickness = metrics.thickness().checked_add(options.edge_gap())?;
    if length > along || thickness > across {
        return None;
    }
    let (w, h) = if horizontal {
        (length, thickness)
    } else {
        (thickness, length)
    };
    Some(Component::Dock {
        settings: options,
        metrics,
        width: w.try_into().ok()?,
        height: h.try_into().ok()?,
    })
}

struct Clock {
    model: Entity<LivePanelClock>,
    _changes: Subscription,
}

enum Contents {
    Panel(Option<Clock>),
    Dock(DockSettings, Subscription),
}
struct Root {
    target: Target,
    component: Component,
    body: Contents,
}
impl Root {
    fn role(&self, window: &Window, cx: &App) -> Option<Role> {
        self.target.observe(self.component, window, cx)
    }
}

fn clock(cx: &mut Context<Root>) -> Clock {
    // The standalone panel reads Cutefish shell.conf. Do not import it.
    // Use the existing clock defaults and the session's actual local time.
    let locale = Locale::system();
    #[cfg(feature = "native-locale")]
    let twenty_four_hour = locale.uses_twenty_four_hour_time();
    #[cfg(not(feature = "native-locale"))]
    let twenty_four_hour = true;
    let config = LiveClockConfig::new(
        ClockPreferences {
            twenty_four_hour,
            show_date: true,
            show_seconds: false,
        },
        locale,
        ClockZone::System,
    );
    let model = cx.new(|cx| LivePanelClock::new(config, cx));
    let changes = cx.observe(&model, |_, _, cx| cx.notify());
    Clock {
        model,
        _changes: changes,
    }
}

// Only the immutable Lawn preference and the shared, current installed-app
// catalog contribute pins. Do not treat an unavailable roster as "no windows".
fn strip(
    settings: &DockSettings,
    metrics: DockMetrics,
    catalog: Option<&Snapshot>,
    window: &mut Window,
    cx: &App,
) -> Div {
    let horizontal = settings.options().direction == Direction::Bottom;
    let size = metrics.icon_size as u32;
    let tile = || {
        div()
            .size(px(size as f32))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
    };
    let mut row = strip_chrome(horizontal, metrics, cx).child(tile().child(
        application_icons::element(None, 0, size, "grid", window, cx),
    ));
    if let Some(snapshot) = catalog {
        let icons = snapshot.display_icons();
        let installed: BTreeMap<_, _> = snapshot
            .dock()
            .into_iter()
            .map(|app| (app.id, app.name))
            .collect();
        for id in settings.pins() {
            if let Some(label) = installed.get(id) {
                let content = match icons.dock(snapshot.generation(), id) {
                    Some(icon) => application_icons::element(
                        Some(icon),
                        snapshot.generation(),
                        size,
                        "info",
                        window,
                        cx,
                    ),
                    None => Label::new(label.as_str())
                        .element(window, cx)
                        .into_any_element(),
                };
                row = row.child(tile().child(content));
            }
        }
    }
    // Generic Trash label from the stock view, never an invented fullness state.
    row.child(tile().child(Label::new("Trash").element(window, cx)))
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.role(window, cx).and_then(|r| r.status()) != Some(Status::Accepted) {
            return div();
        }
        match &mut self.body {
            Contents::Panel(live) => {
                let live = live.get_or_insert_with(|| clock(cx));
                live.model
                    .read(cx)
                    .presentation()
                    .and_then(|value| passive_clock_strip(value, window, cx))
                    .unwrap_or_else(div)
            }
            Contents::Dock(settings, _subscription) => {
                let Component::Dock { metrics, .. } = self.component else {
                    return div();
                };
                // Until a scoped visibility source is available, an auto-hidden
                // dock must not be made permanently visible by the passive view.
                if settings.options().visibility != Visibility::AlwaysShow {
                    return div();
                }
                let snapshot = cx
                    .try_global::<ShellModules>()
                    .and_then(|m| m.catalog().current());
                strip(settings, metrics, snapshot, window, cx)
            }
        }
    }
}

pub(crate) struct OpenRoots {
    panel: WindowHandle<Root>,
    dock: WindowHandle<Root>,
    // Cancels both exact windows even if the caller drops a partially polled open().
    _lifetime: async_channel::Sender<()>,
}
impl OpenRoots {
    pub(crate) fn observe(&self, cx: &mut App) -> Option<[Role; 2]> {
        let mut read = |handle: WindowHandle<Root>| {
            handle
                .update(cx, |root, window, cx| {
                    let role = root.role(window, cx)?;
                    window.refresh();
                    Some(role)
                })
                .ok()
                .flatten()
        };
        Some([read(self.panel)?, read(self.dock)?])
    }
    pub(crate) fn close(self, cx: &mut App) {
        for window in [self.panel, self.dock] {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        }
    }
}

pub(crate) fn open(panel: Target, dock: Target, cx: &mut App) -> Task<gpui::Result<OpenRoots>> {
    let geometry = dock.geometry(cx);
    let config_home = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.parent().is_some());
    let settings = cx.background_executor().spawn(async move {
        DockSettings::load(config_home.as_deref(), home.as_deref())
            .map_err(|e| io::Error::other(format!("could not read Lawn Dock preferences: {e:?}")))
    });
    cx.spawn(async move |cx| {
        let settings = settings.await?;
        let component = geometry
            .and_then(|bounds| dock_component(&settings, bounds))
            .ok_or_else(|| io::Error::other("passive Dock does not fit its mapped output"))?;
        let (lifetime, cancelled) = async_channel::bounded::<()>(1);
        // Record handles inside the synchronous native build, not after an
        // await: cancellation in between must not orphan a successfully opened window.
        let created = Rc::new(RefCell::new(Vec::<AnyWindowHandle>::with_capacity(2)));
        let cleanup = created.clone();
        cx.spawn(async move |cx| {
            let _ = cancelled.recv().await;
            cx.update(|cx| {
                for handle in cleanup.take() {
                    let _ = handle.update(cx, |_, w, _| w.remove_window());
                }
            });
        })
        .detach();
        let owned = created.clone();
        let p = panel.clone();
        let panel = cx
            .update(|cx| {
                panel.open(Component::Panel, cx, move |w, cx| {
                    owned.borrow_mut().push(w.window_handle());
                    cx.new(|_| Root {
                        target: p,
                        component: Component::Panel,
                        body: Contents::Panel(None),
                    })
                })
            })
            .await?;
        let d = dock.clone();
        let dock = cx
            .update(|cx| {
                dock.open(component, cx, move |w, cx| {
                    created.borrow_mut().push(w.window_handle());
                    cx.new(|cx| {
                        let changes = cx.observe_global::<ShellModules>(|_, cx| cx.notify());
                        Root {
                            target: d,
                            component,
                            body: Contents::Dock(settings, changes),
                        }
                    })
                })
            })
            .await?;
        Ok(OpenRoots {
            panel,
            dock,
            _lifetime: lifetime,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fits_persisted_side_dock_to_the_selected_output() {
        let settings = DockSettings::parse(
            "pinned = ['mail.desktop']\n[dock]\ndirection = 'left'\nicon_size = 44",
        )
        .unwrap();
        let Component::Dock {
            settings,
            metrics,
            width,
            height,
        } = dock_component(&settings, (1000, 800)).unwrap()
        else {
            panic!()
        };
        assert_eq!(settings.direction, Direction::Left);
        assert_eq!(metrics.icon_size, 44);
        assert_eq!(width as i32, metrics.thickness() + settings.edge_gap());
        assert_eq!(height as i32, metrics.length(3) + metrics.section_extent());
    }
    #[test]
    fn dock_does_not_overrun_or_replace_an_unusable_output() {
        let settings = DockSettings::parse("pinned = []").unwrap();
        assert!(dock_component(&settings, (2, 100)).is_none());
        assert!(dock_component(&settings, (1920, 1)).is_none());
    }
}

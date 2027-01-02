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
        view::{ClockPaint, PanelLabels, passive_panel_sources},
    },
    scoped_roots::{Component, Target},
    shell_modules::ShellModules,
};
use gpui::{
    AnyWindowHandle, App, AppContext, Context, Div, Entity, InteractiveElement, IntoElement,
    LawnPassiveRoleObservation as Role, LawnPassiveRoleStatus as Status, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, WindowHandle, div, px,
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
    read_started: bool,
    facts: [Option<Facts>; 3],
    readers: Vec<Task<()>>,
    first_frame_observed: bool,
    frame: Option<Task<()>>,
}
impl Root {
    fn role(&self, window: &Window, cx: &App) -> Option<Role> {
        self.target.observe(self.component, window, cx)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Reader {
    Appearance,
    DockList,
    UnplacedStatus,
    GlobalMenu,
}
impl Reader {
    // The existing v1 scoped appearance/menu constructors can disconnect
    // the sole renderer if their optional service is unavailable. Unlike
    // status.revoked/list.finished, those legacy child protocols have no
    // nonfatal unavailable response. Never probe them from passive startup.
    fn supports_unavailable(self) -> bool {
        matches!(self, Self::DockList | Self::UnplacedStatus)
    }

    fn open(self, window: &Window, role: &Role) -> Option<Watch> {
        match self {
            Self::Appearance => window.watch_lawn_panel_appearance(role).map(Watch::Panel),
            Self::DockList => window.watch_lawn_dock_list(role).map(Watch::Dock),
            Self::UnplacedStatus => window.watch_lawn_panel_status(role).map(Watch::Status),
            Self::GlobalMenu => window.watch_lawn_panel_menu(role).map(Watch::Menu),
        }
    }
}

// Keep the existing scoped adapters and slot ownership. Only constructors
// with a defined nonfatal unavailable result run in the minimal host.
fn bootstrap_readers(component: Component) -> impl Iterator<Item = (usize, Reader)> {
    match component {
        Component::Panel => [
            Some(Reader::Appearance),
            Some(Reader::UnplacedStatus),
            Some(Reader::GlobalMenu),
        ],
        Component::Dock { .. } => [Some(Reader::DockList), None, None],
    }
    .into_iter()
    .enumerate()
    .filter_map(|(slot, reader)| {
        reader
            .filter(|reader| reader.supports_unavailable())
            .map(|reader| (slot, reader))
    })
}

enum Watch {
    Panel(gpui::LawnPanelAppearanceWatch),
    Dock(gpui::LawnDockListWatch),
    Status(gpui::LawnPanelStatusWatch),
    Menu(gpui::LawnPanelMenuWatch),
}
#[derive(Clone)]
enum Facts {
    Panel(gpui::LawnPanelAppearanceObservation),
    Dock(gpui::LawnDockListObservation),
    Status(gpui::LawnPanelStatusObservation),
    Menu(gpui::LawnPanelMenuObservation),
}
impl Watch {
    fn read(&self) -> Option<Facts> {
        match self {
            Self::Panel(w) => w.observation().map(Facts::Panel),
            Self::Dock(w) => w.observation().map(Facts::Dock),
            Self::Status(w) => w.observation().map(Facts::Status),
            Self::Menu(w) => w.observation().map(Facts::Menu),
        }
    }
}
impl Facts {
    async fn changed(&self) {
        match self {
            Self::Panel(row) => row.invalidated().await,
            Self::Dock(list) => list.invalidated().await,
            Self::Status(rows) => rows.invalidated().await,
            Self::Menu(rows) => rows.invalidated().await,
        }
    }
}
fn scoped_paint(row: Option<&gpui::LawnPanelPaint>, output: &str) -> Option<ClockPaint> {
    let row = row.filter(|row| row.output == output)?;
    Some(ClockPaint {
        fill: row.fill_argb,
        gradient: (row.flags & 32 != 0).then_some(row.gradient_argb),
        light_contents: row.flags & 1 != 0,
    })
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DockCensus {
    AtLeast(std::num::NonZeroUsize),
    Complete(usize),
}
impl DockCensus {
    fn from_list(state: &gpui::LawnDockListState) -> Option<Self> {
        match state {
            gpui::LawnDockListState::Observed(rows) => {
                std::num::NonZeroUsize::new(rows.len()).map(Self::AtLeast)
            }
            gpui::LawnDockListState::Complete { rows, .. } => Some(Self::Complete(rows.len())),
        }
    }
    fn badge(self) -> String {
        match self {
            Self::AtLeast(n) => format!("{n}+"),
            Self::Complete(n) => n.to_string(),
        }
    }
    fn description(self) -> String {
        match self {
            Self::AtLeast(n) => format!("Observed windows: at least {n}"),
            Self::Complete(n) => format!("Windows: {n}"),
        }
    }
}
impl Root {
    /// One diagnostic per root, only after *this* content reached its
    /// compositor-selected native output. No ready signal, input or strut.
    fn observe_frame(&mut self, role: &Role, window: &mut Window, cx: &mut Context<Self>) {
        if self.first_frame_observed || !self.target.facts_current() || !self.target.promoted(role)
        {
            return;
        }
        let Ok(receipt) = window.lawn_role_frame_presentation(role) else {
            return;
        };
        let expected = role.clone();
        self.frame = Some(cx.spawn(async move |weak, cx| {
            let Some(content) = receipt.await else { return };
            let _ = weak.update(cx, |root, _| {
                if !root.first_frame_observed
                    && root.target.facts_current()
                    && root.target.promoted(&expected)
                    && content.role() == Some(&expected)
                {
                    root.first_frame_observed = true;
                    let component = match root.component {
                        Component::Panel => "Panel",
                        Component::Dock { .. } => "Dock",
                    };
                    eprintln!(
                        "Lawn Shell: first {component} frame presented on its assigned output."
                    );
                }
            });
        }));
    }
    fn start_reader(&mut self, role: &Role, window: &Window, cx: &mut Context<Self>) {
        if self.read_started || !self.target.promoted(role) {
            return;
        }
        self.read_started = true;
        match self.component {
            Component::Panel => eprintln!(
                "Lawn Shell: passive Panel uses the Toolkit theme; scoped appearance and menu are deferred until unavailable services can be reported without disconnecting."
            ),
            Component::Dock { settings, .. } if settings.visibility != Visibility::AlwaysShow => {
                eprintln!(
                    "Lawn Shell: Dock stays hidden for the configured visibility policy until the scoped visibility source is available."
                );
            }
            _ => {}
        }
        for (slot, reader) in bootstrap_readers(self.component) {
            let Some(watch) = reader.open(window, role) else {
                continue;
            };
            self.readers.push(cx.spawn(async move |weak, cx| {
                loop {
                    let next = watch.read();
                    if weak
                        .update(cx, |root, cx| {
                            root.facts[slot] = next.clone();
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                    let Some(next) = next else { break };
                    next.changed().await;
                }
            }));
        }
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
    observed: Option<DockCensus>,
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
    let grid = tile()
        .relative()
        .id("application-grid")
        .role(gpui::Role::Image)
        .aria_label("Applications")
        .child(application_icons::element(
            None, 0, size, "grid", window, cx,
        ));
    let grid = if let Some(census) = observed {
        let theme = lawn_toolkit::ui::theme::Theme::current(cx);
        // A per-handle list has no complete delimiter. Only a committed v3
        // roster can replace its lower bound with an exact count, including zero.
        grid.aria_description(census.description()).child(
            div()
                .absolute()
                .bottom_0()
                .right_0()
                .rounded(px(5.))
                .px(px(3.))
                .bg(gpui::Rgba::from(theme.second_background))
                .text_color(gpui::Rgba::from(theme.text))
                .text_size(px(10.))
                .child(census.badge()),
        )
    } else {
        grid
    };
    let mut row = strip_chrome(horizontal, metrics, cx).child(grid);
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

fn panel_labels<'a>(
    status: Option<&gpui::LawnPanelStatusState>,
    menu: Option<&'a gpui::LawnPanelMenuState>,
) -> PanelLabels<'a> {
    let mut labels = PanelLabels::default();
    if let Some(gpui::LawnPanelStatusState::Snapshot { items, .. }) = status {
        labels.unplaced_status = Some(items.len());
    }
    if let Some(gpui::LawnPanelMenuState::Snapshot {
        title,
        has_menu,
        limited,
        top_labels,
        ..
    }) = menu
    {
        labels.title = title;
        if *has_menu && !*limited {
            labels.tops = top_labels;
        }
    }
    labels
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(role) = self
            .role(window, cx)
            .filter(|role| role.status() == Some(Status::Accepted))
        else {
            return div();
        };
        self.start_reader(&role, window, cx);
        let current = self.target.facts_current();
        let facts = self.facts[0].as_ref().filter(|_| current);
        let view = match &mut self.body {
            Contents::Panel(live) => {
                let live = live.get_or_insert_with(|| clock(cx));
                let paint = match facts {
                    Some(Facts::Panel(o)) => match o.value() {
                        Some(gpui::LawnPanelAppearanceState::Snapshot { row, .. }) => {
                            scoped_paint(row.as_ref(), self.target.output_name())
                        }
                        _ => None,
                    },
                    _ => None,
                };
                let status = match self.facts[1].as_ref().filter(|_| current) {
                    Some(Facts::Status(o)) => o.value(),
                    _ => None,
                };
                let menu = match self.facts[2].as_ref().filter(|_| current) {
                    Some(Facts::Menu(o)) => o.value(),
                    _ => None,
                };
                let labels = panel_labels(status, menu);
                passive_panel_sources(live.model.read(cx).text(), paint, labels, window, cx)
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
                let observed = match facts {
                    Some(Facts::Dock(o)) => o.value().and_then(DockCensus::from_list),
                    _ => None,
                };
                Some(strip(settings, metrics, snapshot, observed, window, cx))
            }
        };
        if let Some(view) = view {
            self.observe_frame(&role, window, cx);
            view
        } else {
            div()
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
                        read_started: false,
                        facts: Default::default(),
                        readers: Vec::new(),
                        first_frame_observed: false,
                        frame: None,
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
                            read_started: false,
                            facts: Default::default(),
                            readers: Vec::new(),
                            first_frame_observed: false,
                            frame: None,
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
    fn minimum_passive_host_does_not_probe_optional_children_that_can_disconnect_it() {
        assert_eq!(
            bootstrap_readers(Component::Panel).collect::<Vec<_>>(),
            vec![(1, Reader::UnplacedStatus)]
        );
        assert!(!Reader::Appearance.supports_unavailable());
        assert!(!Reader::GlobalMenu.supports_unavailable());
        // A configured hidden Dock observes the same nonfatal list; changing
        // its display policy is not a reason to open another service.
        for visibility in [
            Visibility::AlwaysShow,
            Visibility::AlwaysHide,
            Visibility::IntellHide,
        ] {
            let component = Component::Dock {
                settings: crate::dock::presentation::DockOptions {
                    visibility,
                    ..Default::default()
                },
                metrics: DockMetrics::default(),
                width: 160,
                height: 80,
            };
            assert_eq!(
                bootstrap_readers(component).collect::<Vec<_>>(),
                vec![(0, Reader::DockList)]
            );
        }
    }

    #[test]
    fn real_menu_outlives_clock_unavailability_but_status_counts_are_not_visible_frames() {
        let rows = ["_".to_string(), "_View".into()];
        let labels = PanelLabels {
            tops: &rows,
            ..Default::default()
        };
        assert!(labels.has_visible_content(None));
        let blank = PanelLabels {
            tops: &rows[..1],
            unplaced_status: Some(3),
            ..Default::default()
        };
        assert!(!blank.has_visible_content(None));
        assert!(!blank.has_visible_content(Some(" ")));
        assert!(blank.has_visible_content(Some("14:30")));
    }

    #[test]
    fn panel_projects_complete_metadata_without_placing_items_or_offering_actions() {
        use gpui::{LawnPanelMenuState as Menu, LawnPanelStatusState as Status};
        let empty = Status::Snapshot {
            revision: 4,
            items: Vec::new(),
        };
        let partial = Menu::Snapshot {
            revision: 8,
            title: "Document".into(),
            has_menu: true,
            limited: true,
            top_labels: vec!["Not complete".into()],
        };
        let pending = panel_labels(Some(&Status::Pending), Some(&Menu::Pending));
        assert_eq!((pending.title, pending.unplaced_status), ("", None));
        let labels = panel_labels(Some(&empty), Some(&partial));
        assert_eq!(
            (labels.title, labels.unplaced_status),
            ("Document", Some(0))
        );
        assert!(labels.tops.is_empty());
        let current = Menu::Snapshot {
            revision: 9,
            title: "Document".into(),
            has_menu: true,
            limited: false,
            top_labels: vec!["View".into()],
        };
        assert_eq!(panel_labels(None, Some(&current)).tops, &["View"]);
    }
    #[test]
    fn paint_uses_only_the_exact_correlated_output_and_premultiplies_nothing() {
        let row = gpui::LawnPanelPaint {
            output: "DP-2".into(),
            flags: 33,
            fill_argb: 0x70aabbcc,
            gradient_argb: 0x10ffffff,
        };
        assert!(scoped_paint(None, "DP-2").is_none());
        assert!(scoped_paint(Some(&row), "DP-1").is_none());
        let p = scoped_paint(Some(&row), "DP-2").unwrap();
        assert_eq!(p.fill, 0x70aabbcc);
        assert_eq!(p.gradient, Some(0x10ffffff));
        assert!(p.light_contents);
        assert!(
            scoped_paint(Some(&gpui::LawnPanelPaint { flags: 0, ..row }), "DP-2")
                .unwrap()
                .gradient
                .is_none()
        );
    }
    #[test]
    fn partial_handles_and_complete_rosters_never_share_an_empty_or_positive_count() {
        use gpui::{LawnDockListState as List, LawnObservedToplevel};
        assert_eq!(DockCensus::from_list(&List::Observed(vec![])), None);
        let row = LawnObservedToplevel {
            title: "same title".into(),
            app_id: "not a catalog identity".into(),
        };
        let partial = DockCensus::from_list(&List::Observed(vec![row.clone(), row])).unwrap();
        assert_eq!(partial.badge(), "2+");
        let empty = DockCensus::from_list(&List::Complete {
            revision: 12,
            rows: vec![],
        })
        .unwrap();
        assert_eq!(empty.badge(), "0");
        assert_ne!(DockCensus::Complete(2).description(), partial.description());
    }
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

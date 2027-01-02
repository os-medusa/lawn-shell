// SPDX-License-Identifier: GPL-3.0-only
//! Passive content for the two supervised windows. A role observation is not a
//! presented frame, a task roster, a pointer region or an action capability.
use crate::{
    dock::{
        presentation::Visibility,
        settings::DockSettings,
        strip::{PassiveDockStrip, passive_window_size},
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
    AnyWindowHandle, App, AppContext, Context, Entity, InteractiveElement, IntoElement,
    LawnPassiveRoleObservation as Role, LawnPassiveRoleStatus as Status, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, WindowHandle, div,
};
use lawn_toolkit::base::locale::Locale;
use std::{cell::RefCell, env, io, path::PathBuf, rc::Rc};

fn dock_component(settings: &DockSettings, work: (i32, i32), scale120: u32) -> Option<Component> {
    let (metrics, width, height) = passive_window_size(settings, work, scale120)?;
    Some(Component::Dock {
        settings: settings.options(),
        metrics,
        width,
        height,
    })
}

struct Clock {
    model: Entity<LivePanelClock>,
    _changes: Subscription,
}

enum Contents {
    Panel(Option<Clock>),
    Dock(DockSettings, Subscription, PassiveDockStrip),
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
    // The native typed optional wrappers must first negotiate the safe v2
    // factory on this exact role/renderer. They return None without a wire
    // request when absent, ambiguous or v1. The explicit _v2 API also
    // prevents compilation against the old fatal optional reader backend.
    fn open(self, window: &Window, role: &Role) -> Option<Watch> {
        match self {
            Self::Appearance => window
                .watch_lawn_panel_appearance_v2(role)
                .map(Watch::Panel),
            Self::DockList => window.watch_lawn_dock_list(role).map(Watch::Dock),
            Self::UnplacedStatus => window.watch_lawn_panel_status(role).map(Watch::Status),
            Self::GlobalMenu => window.watch_lawn_panel_menu_v2(role).map(Watch::Menu),
        }
    }
}

// Keep the existing scoped adapters and slot ownership. Candidates are not
// capabilities: the native watch gate alone decides safe optional support.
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
    .filter_map(|(slot, reader)| reader.map(|reader| (slot, reader)))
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
    fn role(&self) -> &Role {
        match self {
            Self::Panel(row) => row.role(),
            Self::Dock(list) => list.role(),
            Self::Status(rows) => rows.role(),
            Self::Menu(rows) => rows.role(),
        }
    }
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
        maximized: row.flags & 2 != 0,
        blur_allowed: row.flags & 8 != 0,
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
        if self.read_started
            || !self.target.promoted(role)
            || !self.target.facts_current()
            || role.status() != Some(Status::Accepted)
        {
            return;
        }
        self.read_started = true;
        match self.component {
            Component::Dock { settings, .. } if settings.visibility != Visibility::AlwaysShow => {
                eprintln!(
                    "Lawn Shell: Dock stays hidden for the configured visibility policy until the scoped visibility source is available."
                );
            }
            _ => {}
        }
        for (slot, reader) in bootstrap_readers(self.component) {
            // A missing factory or terminal optional source is not an empty
            // snapshot and never retries on a replacement role.
            let Some(watch) = reader.open(window, role) else {
                self.facts[slot] = None;
                continue;
            };
            let expected = role.clone();
            self.readers.push(cx.spawn(async move |weak, cx| {
                loop {
                    let next = watch.read().filter(|facts| facts.role() == &expected);
                    let updated = weak.update(cx, |root, cx| {
                        let live = root.target.promoted(&expected)
                            && expected.status() == Some(Status::Accepted);
                        root.facts[slot] = if live { next.clone() } else { None };
                        cx.notify();
                        live
                    });
                    if !matches!(updated, Ok(true)) {
                        break;
                    }
                    // An unavailable/revoked child has already cleared its
                    // slot. A valid empty replacement remains a live fact.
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
        let scoped = current && self.target.promoted(&role);
        let facts = self.facts[0]
            .as_ref()
            .filter(|fact| scoped && fact.role() == &role);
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
                let status = match self.facts[1]
                    .as_ref()
                    .filter(|fact| scoped && fact.role() == &role)
                {
                    Some(Facts::Status(o)) => o.value(),
                    _ => None,
                };
                let menu = match self.facts[2]
                    .as_ref()
                    .filter(|fact| scoped && fact.role() == &role)
                {
                    Some(Facts::Menu(o)) => o.value(),
                    _ => None,
                };
                let labels = panel_labels(status, menu);
                passive_panel_sources(live.model.read(cx).text(), paint, labels, window, cx)
            }
            Contents::Dock(settings, _subscription, strip) => {
                // A promoted native role and current facts are necessary. The
                // source strip uses the real configured viewport, not a stale
                // work-area mapping or a locally invented roster.
                if !current
                    || !self.target.promoted(&role)
                    || settings.options().visibility != Visibility::AlwaysShow
                {
                    return div();
                }
                let snapshot = cx
                    .try_global::<ShellModules>()
                    .and_then(|m| m.catalog().current());
                let observed = match facts {
                    Some(Facts::Dock(o)) => o.value().and_then(DockCensus::from_list),
                    _ => None,
                };
                strip.render(settings, snapshot, window, cx).map(|view| {
                    if let Some(census) = observed {
                        div().size_full().child(
                            div()
                                .id("dock-content")
                                .role(gpui::Role::Group)
                                .aria_description(census.description())
                                .size_full()
                                .child(view),
                        )
                    } else {
                        view
                    }
                })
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
    let geometry = dock.geometry_row(cx);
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
            .and_then(|row| {
                dock_component(&settings, (row.work.width, row.work.height), row.scale120)
            })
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
                            body: Contents::Dock(settings, changes, PassiveDockStrip::default()),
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
    use crate::dock::presentation::{Direction, DockMetrics};
    #[test]
    fn bootstrap_uses_one_distinct_slot_per_typed_candidate() {
        // No wire authorization comes from this candidate list. The
        // qualified Toolkit wrappers independently gate the v2 factory.
        assert_eq!(
            bootstrap_readers(Component::Panel).collect::<Vec<_>>(),
            vec![
                (0, Reader::Appearance),
                (1, Reader::UnplacedStatus),
                (2, Reader::GlobalMenu),
            ]
        );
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
        let valid_empty = Menu::Snapshot {
            revision: 10,
            title: String::new(),
            has_menu: false,
            limited: false,
            top_labels: Vec::new(),
        };
        let labels = panel_labels(Some(&empty), Some(&valid_empty));
        assert_eq!(
            (labels.title, labels.tops.len(), labels.unplaced_status),
            ("", 0, Some(0))
        );
        let withdrawn = panel_labels(None, None);
        assert_eq!(
            (
                withdrawn.title,
                withdrawn.tops.len(),
                withdrawn.unplaced_status
            ),
            ("", 0, None)
        );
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
        assert!(!p.maximized && !p.blur_allowed);
        let observed = scoped_paint(
            Some(&gpui::LawnPanelPaint {
                flags: 2 | 8 | 32,
                ..row.clone()
            }),
            "DP-2",
        )
        .unwrap();
        assert!(observed.maximized && observed.blur_allowed);
        // Exact source policy: maximized paint takes precedence, no blur
        // inference or native request from this display observation.
        let style = observed.appearance();
        assert_eq!(style.fill, crate::panel::bar::Fill::Flat(0x000000ff));
        assert!(style.maximized && style.light_contents && !style.blur_allowed);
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
        assert_eq!(partial.description(), "Observed windows: at least 2");
        let empty = DockCensus::from_list(&List::Complete {
            revision: 12,
            rows: vec![],
        })
        .unwrap();
        assert_eq!(empty.description(), "Windows: 0");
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
        } = dock_component(&settings, (1000, 800), 120).unwrap()
        else {
            panic!()
        };
        assert_eq!(settings.direction, Direction::Left);
        assert_eq!(metrics.icon_size, 44);
        assert!(width > 0 && width <= 1000);
        assert_eq!(height, 0);
    }
    #[test]
    fn dock_does_not_overrun_or_replace_an_unusable_output() {
        let settings = DockSettings::parse("pinned = []").unwrap();
        assert!(dock_component(&settings, (2, 100), 120).is_none());
        assert!(dock_component(&settings, (1920, 1), 120).is_none());
    }
}

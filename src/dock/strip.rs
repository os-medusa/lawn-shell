// SPDX-License-Identifier: GPL-3.0-only
//! Persistent source strip owned by one admitted Dock surface. The host
//! supplies the shared catalog, clock and exact surface state. No native
//! surface, global input, material capability, task or launch owner.
use super::{
    model::{Intent, Operation, Projection, RosterStatus, Stamp},
    presentation::{Direction, DockGeometry, DockMetrics, DockOptions, RectI},
    strip_layout::{self, Item, StripState},
    strip_paint::{self, Artwork, ArtworkCache, VisualFrame},
};
use crate::application_icons::DisplayIcons;
use gpui::{App, Div, Window};
use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

pub use super::strip_paint::{MaterialMode as DockMaterial, Rect as StripRect};

/// Actual host window geometry and one monotonic time origin.
pub struct StripSample {
    pub width: i32,
    pub height: i32,
    pub scale: f64,
    pub now_ms: f64,
    pub motion_allowed: bool,
    pub trash_full: bool,
    pub options: DockOptions,
}

/// A local proposal only. The native host must still admit the genuine
/// gesture, verify its presentation receipt and current DockModel proposal.
pub struct StripTarget {
    pub key: String,
    pub label: String,
    pub bounds: StripRect,
    pub intent: Intent,
}

pub struct DockStripFrame {
    owner: Rc<()>,
    sequence: u64,
    stamp: Stamp,
    catalogue_revision: u64,
    direction: Direction,
    scale: f64,
    visual: VisualFrame,
    geometry: DockGeometry,
    targets: Vec<StripTarget>,
}
impl DockStripFrame {
    /// Frame-local correlation, not a compositor receipt.
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
    pub fn stamp(&self) -> Stamp {
        self.stamp
    }
    pub fn geometry(&self) -> &DockGeometry {
        &self.geometry
    }
    /// Native host alone may install this proposed input region.
    pub fn input(&self) -> &[StripRect] {
        &self.visual.input
    }
    pub fn targets(&self) -> &[StripTarget] {
        &self.targets
    }
    /// As in the source renderer, last painted overlapping slot wins.
    pub fn target_at(&self, x: f32, y: f32) -> Option<&StripTarget> {
        if !self.input().iter().any(|r| r.contains(x, y)) {
            return None;
        }
        self.targets
            .iter()
            .rev()
            .find(|target| target.bounds.contains(x, y))
    }
}

#[derive(Default)]
pub struct DockStrip {
    owner: Rc<()>,
    strip: StripState,
    assets: ArtworkCache,
    // High-water survives transient content withdrawal and invalid geometry.
    stamp: Option<Stamp>,
    unavailable: bool,
    retired: bool,
    last_time: Option<f64>,
    motion_allowed: bool,
    sequence: u64,
    current_sequence: Option<u64>,
}

impl DockStrip {
    /// A lost surface/session/output is terminal for this owner. A new,
    /// genuinely admitted native lifetime must construct a new DockStrip.
    /// Neither an older projection nor a retained frame can reopen this one.
    pub fn retire(&mut self) {
        self.retired = true;
        self.clear_content();
    }

    pub fn is_retired(&self) -> bool {
        self.retired
    }

    /// Pending observation or invalid geometry can hide content temporarily,
    /// but must never forget the most recently observed exact model stamp,
    /// monotonic origin or frame sequence. The bounded stock artwork cache
    /// contains no task identity or private preview pixels.
    fn clear_content(&mut self) {
        self.strip = StripState::default();
        self.motion_allowed = false;
        self.current_sequence = None;
    }

    /// Source full reach for proposing an adequate window. This is separate
    /// from the compositor's effective resting reservation.
    pub fn window_across(&self, options: DockOptions, scale: f64) -> Option<i32> {
        if self.retired || !valid_options(options) || !valid_scale(scale) {
            return None;
        }
        Some(self.strip.layout.window_across(
            options,
            scale,
            self.strip.layout.window_thickness(options),
        ))
    }

    /// Unavailable/pending roster is not an empty one. Retire retained
    /// content rather than producing visits to a stale task or catalog.
    pub fn prepare(
        &mut self,
        projection: Option<&Projection>,
        sample: StripSample,
    ) -> Option<DockStripFrame> {
        if self.retired {
            return None;
        }
        let Some(p) = projection else {
            // No model projection (unlocked/session ownership lost). Only a
            // new, admitted native surface lifetime may construct a new strip.
            self.retire();
            return None;
        };
        if let Some(old) = self.stamp {
            if !p.stamp.same_owner(old) {
                self.retire();
                return None;
            }
            if !p.stamp.follows(old) {
                return None;
            }
            if p.stamp == old && self.unavailable {
                return None;
            }
            if !p.stamp.same_lifetime(old) {
                self.clear_content();
            }
        }
        self.stamp = Some(p.stamp);
        self.current_sequence = None;
        self.unavailable = !p.available || p.roster != RosterStatus::Confirmed;
        if self.unavailable {
            self.clear_content();
            return None;
        }
        let StripSample {
            width,
            height,
            scale,
            now_ms,
            options,
            motion_allowed,
            trash_full,
        } = sample;
        if !valid_options(options)
            || !valid_scale(scale)
            || !now_ms.is_finite()
            || !(1..=32768).contains(&width)
            || !(1..=32768).contains(&height)
            || p.rows.len() > 4096
            || p.minimized.len() > 512
        {
            self.clear_content();
            return None;
        }
        if self.last_time.is_some_and(|last| last > now_ms) {
            return None;
        }

        let bound = if options.direction == Direction::Bottom {
            width
        } else {
            height
        };
        let count = (p.rows.len() + p.minimized.len() + 2) as i32;
        let separators = if p.rows.iter().any(|row| !row.pinned) {
            2
        } else {
            1
        };
        let fit = DockMetrics::fit(
            options.icon_size,
            Some(bound),
            count,
            separators,
            options.edge_gap(),
        );
        if fit.length(count) + separators * fit.section_extent() > bound {
            self.clear_content();
            return None;
        }
        let mut actions = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut items = Vec::with_capacity(p.rows.len() + 1);
        let launcher = strip_layout::apps_item();
        actions.insert(launcher.key.clone(), Operation::ToggleLauncher);
        items.push(launcher);
        for row in &p.rows {
            if row.id.is_empty() || row.id.starts_with('@') || !seen.insert(row.id.clone()) {
                self.clear_content();
                return None;
            }
            let operation = p.row_operation(&row.id);
            let interactive = operation.is_some();
            if let Some(operation) = operation {
                actions.insert(row.id.clone(), operation);
            }
            let artwork = if row.installed {
                Artwork::Theme {
                    name: row.id.clone(),
                    fallback: "info".into(),
                }
            } else {
                Artwork::Missing
            };
            items.push(Item {
                key: row.id.clone(),
                label: row.label.clone(),
                artwork,
                running: !row.windows.is_empty(),
                pinned: row.pinned,
                interactive,
            });
        }
        let mut minimized = Vec::with_capacity(p.minimized.len());
        for task in &p.minimized {
            let scope = task.id.scope;
            if scope != p.stamp.scope {
                self.clear_content();
                return None;
            }
            let key = format!(
                "@min:{}:{}:{}:{}",
                scope.connection, scope.session, scope.epoch, task.id.binding
            );
            if !seen.insert(key.clone()) {
                self.clear_content();
                return None;
            }
            let operation = p.minimized_operation(task.id);
            let interactive = operation.is_some();
            if let Some(operation) = operation {
                actions.insert(key.clone(), operation);
            }
            minimized.push(Item {
                key,
                label: if !task.title.is_empty() {
                    task.title.clone()
                } else if !task.app.is_empty() {
                    task.app.clone()
                } else {
                    "Window".into()
                },
                artwork: Artwork::Theme {
                    name: task.app.clone(),
                    fallback: "window-restore".into(),
                },
                running: false,
                pinned: false,
                interactive,
            });
        }
        let trash = strip_layout::trash_item(trash_full);
        actions.insert(trash.key.clone(), Operation::OpenTrash);
        self.strip.set_minimized(minimized);
        self.strip
            .update(&items, trash, options, Some(bound), motion_allowed);
        self.strip.advance(now_ms);
        let Some((mut visual, geometry)) =
            self.strip
                .frame(options, RectI::new(0, 0, width, height), scale, None)
        else {
            self.clear_content();
            return None;
        };
        let native = StripRect::new(0., 0., width as f32, height as f32);
        visual.input = visual
            .input
            .iter()
            .filter_map(|r| r.clipped(native))
            .collect();
        let targets = visual
            .items
            .iter()
            .filter_map(|item| {
                if !item.interactive || item.opacity <= 0. {
                    return None;
                }
                Some(StripTarget {
                    key: item.key.clone(),
                    label: item.label.clone(),
                    bounds: item.slot.clipped(native)?,
                    intent: Intent {
                        stamp: p.stamp,
                        operation: actions.get(&item.key)?.clone(),
                    },
                })
            })
            .collect();

        let Some(next) = self.sequence.checked_add(1) else {
            self.retire();
            return None;
        };
        self.sequence = next;
        self.current_sequence = Some(self.sequence);
        self.last_time = Some(now_ms);
        self.motion_allowed = motion_allowed;
        Some(DockStripFrame {
            owner: self.owner.clone(),
            sequence: self.sequence,
            stamp: p.stamp,
            catalogue_revision: p.catalogue_revision,
            direction: options.direction,
            scale,
            visual,
            geometry,
            targets,
        })
    }

    pub fn is_current(&self, frame: &DockStripFrame) -> bool {
        !self.retired
            && !self.unavailable
            && Rc::ptr_eq(&self.owner, &frame.owner)
            && self.current_sequence == Some(frame.sequence)
            && self.stamp == Some(frame.stamp)
    }

    /// For a real host-delivered pointer observation, not a global poll.
    pub fn track(&mut self, frame: &DockStripFrame, x: f32, y: f32) -> bool {
        if !self.is_current(frame) {
            return false;
        }
        if !frame.input().iter().any(|r| r.contains(x, y)) {
            return self.strip.leave();
        }
        self.strip
            .track(f64::from(if frame.direction == Direction::Bottom {
                x
            } else {
                y
            }))
    }
    pub fn leave(&mut self) -> bool {
        self.strip.leave()
    }
    pub fn hold(&mut self, held: bool) -> bool {
        self.strip.held(held)
    }

    /// Host callback after its own verified successful application launch.
    /// This only animates the already-current source icon and starts no launch.
    pub fn bounce_after_launch(&mut self, app_id: &str) -> bool {
        self.current_sequence.is_some()
            && self.motion_allowed
            && app_id.ends_with(".desktop")
            && self.strip.bounce(app_id)
    }

    /// Clear transient hover/held/bounce motion on host cancellation.
    pub fn cancel_interaction(&mut self) -> bool {
        self.strip.reset_interaction_motion()
    }

    /// Hit targets are separate from artwork. The native host attaches its
    /// receipt-checked input handlers. Request actual GPUI animation frames
    /// only while the transplanted source motion remains active.
    pub fn render(
        &mut self,
        frame: &DockStripFrame,
        icons: Option<&DisplayIcons>,
        material: DockMaterial,
        window: &mut Window,
        cx: &App,
    ) -> Option<Div> {
        let viewport = window.viewport_size();
        if !self.is_current(frame)
            || viewport.width.as_f32().round() as i32 != frame.geometry.window.width
            || viewport.height.as_f32().round() as i32 != frame.geometry.window.height
            || f64::from(window.scale_factor()) != frame.scale
        {
            return None;
        }
        Some(self.paint(
            &frame.visual,
            icons,
            frame.catalogue_revision,
            material,
            window,
            cx,
        ))
    }

    fn paint(
        &mut self,
        frame: &VisualFrame,
        icons: Option<&DisplayIcons>,
        generation: u64,
        material: DockMaterial,
        window: &mut Window,
        cx: &App,
    ) -> Div {
        let root = strip_paint::render_strip(
            frame,
            &mut self.assets,
            material,
            icons,
            generation,
            window,
            cx,
        );
        if self.strip.moving() {
            window.request_animation_frame();
        }
        root
    }
}

/// The original native Dock's full-along layout and bounded cross-axis
/// window, on the already mapped output's settled work area. `scale120`
/// is the exact qualified OutputRow numerator. The original zero along
/// size allows the compositor to stretch between the opposite anchors;
/// these dimensions grant neither reservation nor input.
pub(crate) fn passive_window_size(
    settings: &super::settings::DockSettings,
    (width, height): (i32, i32),
    scale120: u32,
) -> Option<(DockMetrics, u32, u32)> {
    if !(1..=32768).contains(&width)
        || !(1..=32768).contains(&height)
        || !(120..=480).contains(&scale120)
    {
        return None;
    }
    let options = settings.options();
    let horizontal = options.direction == Direction::Bottom;
    let (along, across) = if horizontal {
        (width, height)
    } else {
        (height, width)
    };
    let count = i32::try_from(settings.retained_pins().len())
        .ok()?
        .checked_add(2)?;
    let metrics = DockMetrics::fit(options.icon_size, Some(along), count, 1, options.edge_gap());
    let length = metrics
        .length(count)
        .checked_add(metrics.section_extent())?;
    if length > along {
        return None;
    }
    // Standalone native_dock::cross_for uses DockLayout's existing window
    // thickness/bounce room and snapping. The already fitted metrics avoid
    // demanding space outside the original selected output.
    let layout = super::presentation::DockLayout::new(metrics);
    let cross = layout.window_across(
        options,
        f64::from(scale120) / 120.,
        layout.window_thickness(options),
    );
    if cross <= 0 || cross > across {
        return None;
    }
    let (w, h) = if horizontal { (0, cross) } else { (cross, 0) };
    Some((metrics, w.try_into().ok()?, h.try_into().ok()?))
}

/// Source native_dock.rs::items/group_for: preserve the persisted ordering
/// and the source artwork. Unknown entries have the original Missing art,
/// not a fabricated installed association. No partial task list can mark
/// a pin running or create an actionable task.
fn passive_items(
    settings: &super::settings::DockSettings,
    installed: &BTreeMap<String, String>,
) -> Vec<Item> {
    let mut apps = strip_layout::apps_item();
    apps.interactive = false;
    let mut items = vec![apps];
    for pin in settings.retained_pins() {
        let key = pin.id();
        let (label, artwork) = match installed.get(key) {
            Some(label) => (
                label.clone(),
                Artwork::Theme {
                    name: key.into(),
                    fallback: "info".into(),
                },
            ),
            None => (key.to_owned(), Artwork::Missing),
        };
        items.push(Item {
            key: key.into(),
            label,
            artwork,
            running: false,
            pinned: true,
            interactive: false,
        });
    }
    items
}

/// One passive native Dock root's original layout/motion/artwork owner.
/// The outer host must independently keep the original accepted role.
/// This wrapper exposes the same painter, not the interactive DockStrip's
/// proposed targets, local stamps, or a native capability. No second App.
pub(crate) struct PassiveDockStrip {
    source: DockStrip,
    clock: std::time::Instant,
    generation: Option<u64>,
    pins: Vec<super::settings::Pin>,
    items: Vec<Item>,
    icons: Option<DisplayIcons>,
}
impl Default for PassiveDockStrip {
    fn default() -> Self {
        Self {
            source: DockStrip::default(),
            clock: std::time::Instant::now(),
            generation: None,
            pins: Vec::new(),
            items: Vec::new(),
            icons: None,
        }
    }
}
impl PassiveDockStrip {
    fn update_catalogue(
        &mut self,
        settings: &super::settings::DockSettings,
        snapshot: Option<&crate::application_catalog::Snapshot>,
    ) {
        let generation = snapshot.map(crate::application_catalog::Snapshot::generation);
        if self.items.is_empty()
            || self.generation != generation
            || self.pins.as_slice() != settings.retained_pins()
        {
            let installed = snapshot
                .map(|s| s.dock().into_iter().map(|app| (app.id, app.name)).collect())
                .unwrap_or_default();
            self.items = passive_items(settings, &installed);
            self.icons = snapshot.map(crate::application_catalog::Snapshot::display_icons);
            self.generation = generation;
            self.pins = settings.retained_pins().to_vec();
        }
    }

    // The original native_dock::render's layout update, animation clock and
    // frame sequence, with only an untrusted-action-free content source.
    fn frame(
        &mut self,
        options: DockOptions,
        width: i32,
        height: i32,
        scale: f64,
        now_ms: f64,
        animate: bool,
    ) -> Option<VisualFrame> {
        if !valid_options(options)
            || !valid_scale(scale)
            || !now_ms.is_finite()
            || !(1..=32768).contains(&width)
            || !(1..=32768).contains(&height)
            || self.items.is_empty()
        {
            return None;
        }
        let bound = if options.direction == Direction::Bottom {
            width
        } else {
            height
        };
        // The original minimum/maximum fitting rule; fail rather than clip
        // a malformed viewport outside its real mapped output.
        let count = i32::try_from(self.items.len()).ok()?.checked_add(1)?;
        let fit = DockMetrics::fit(options.icon_size, Some(bound), count, 1, options.edge_gap());
        if fit.length(count).checked_add(fit.section_extent())? > bound {
            return None;
        }
        let layout = super::presentation::DockLayout::new(fit);
        let across = if options.direction == Direction::Bottom {
            height
        } else {
            width
        };
        if layout.window_across(options, scale, layout.window_thickness(options)) > across {
            return None;
        }
        let mut trash = strip_layout::trash_item(false);
        trash.artwork = Artwork::TrashUnknown;
        trash.interactive = false;
        self.source.strip.set_minimized(Vec::new());
        self.source
            .strip
            .update(&self.items, trash, options, Some(bound), animate);
        self.source.strip.advance(now_ms);
        let (mut visual, _) =
            self.source
                .strip
                .frame(options, RectI::new(0, 0, width, height), scale, None)?;
        // The compositor already supplies empty input. Never export a
        // generated region or interactive slot from this passive wrapper.
        visual.input.clear();
        Some(visual)
    }

    pub(crate) fn render(
        &mut self,
        settings: &super::settings::DockSettings,
        snapshot: Option<&crate::application_catalog::Snapshot>,
        window: &mut Window,
        cx: &App,
    ) -> Option<Div> {
        self.update_catalogue(settings, snapshot);
        let viewport = window.viewport_size();
        let width = viewport.width.as_f32().round() as i32;
        let height = viewport.height.as_f32().round() as i32;
        let scale = f64::from(window.scale_factor());
        let now_ms = self.clock.elapsed().as_secs_f64() * 1000.;
        let visual = self.frame(
            settings.options(),
            width,
            height,
            scale,
            now_ms,
            !cx.reduce_motion(),
        )?;
        // Exactly the existing renderer's genuine no-backdrop fallback.
        // No native material receipt, so do not claim Glass/Frosted.
        Some(self.source.paint(
            &visual,
            self.icons.as_ref(),
            self.generation.unwrap_or(0),
            DockMaterial::OpaqueFallback,
            window,
            cx,
        ))
    }
}

fn valid_options(options: DockOptions) -> bool {
    (1..=128).contains(&options.icon_size)
        && (0..=128).contains(&options.edge_margins)
        && (0..=128).contains(&options.magnified_icon_size)
        && options
            .radius_fraction
            .is_none_or(|r| r.is_finite() && (0. ..=1.).contains(&r))
}
fn valid_scale(scale: f64) -> bool {
    scale.is_finite() && (0.25..=8.).contains(&scale)
}

#[cfg(test)]
mod passive_tests {
    use super::*;
    use crate::dock::settings::DockSettings;

    #[test]
    fn source_window_and_strip_keep_original_geometry_on_each_edge() {
        for direction in ["bottom", "left", "right"] {
            for style in ["floating", "docked"] {
                let settings = DockSettings::parse(&format!(
                    "pinned = ['mail.desktop', 'editor.desktop']\n[dock]\ndirection = '{direction}'\nstyle = '{style}'"
                )).unwrap();
                let (metrics, request_w, request_h) =
                    passive_window_size(&settings, (1920, 1048), 150).unwrap();
                assert_eq!(metrics.icon_size, 54);
                let horizontal = direction == "bottom";
                assert_eq!(request_w == 0, horizontal);
                assert_eq!(request_h == 0, !horizontal);
                let width = if horizontal { 1920 } else { request_w as i32 };
                let height = if horizontal { request_h as i32 } else { 1048 };
                let mut owner = PassiveDockStrip::default();
                owner.update_catalogue(&settings, None);
                let frame = owner
                    .frame(settings.options(), width, height, 1.25, 0., false)
                    .unwrap();
                assert!(frame.panel.valid());
                assert_eq!(
                    frame
                        .items
                        .iter()
                        .map(|item| item.key.as_str())
                        .collect::<Vec<_>>(),
                    ["@apps", "mail.desktop", "editor.desktop", "@trash"]
                );
                assert!(frame.input.is_empty());
                assert!(frame.items.iter().all(|item| !item.interactive
                    && item.dot.is_none()
                    && item.raster_logical == 54
                    && item.icon.x >= 0.0
                    && item.icon.y >= 0.0
                    && item.icon.right() <= width as f32 + 0.001
                    && item.icon.bottom() <= height as f32 + 0.001));
                assert_eq!(
                    frame.docked_edge,
                    (style == "docked").then_some(settings.options().direction)
                );
                assert!(matches!(
                    frame.items.last().unwrap().artwork,
                    Artwork::TrashUnknown
                ));
            }
        }
    }

    #[test]
    fn exact_source_pin_order_and_missing_artwork_do_not_create_task_or_launch_state() {
        let settings = DockSettings::parse("pinned = ['mail.desktop', 'editor.desktop']").unwrap();
        let installed = BTreeMap::from([("mail.desktop".into(), "Mail".into())]);
        let items = passive_items(&settings, &installed);
        assert!(matches!(items[0].artwork, Artwork::Launchpad));
        assert!(
            matches!(items[1].artwork, Artwork::Theme { ref name, .. } if name == "mail.desktop")
        );
        assert!(matches!(items[2].artwork, Artwork::Missing));
        assert!(
            items
                .iter()
                .all(|item| item.pinned && !item.interactive && !item.running)
        );
        assert!(passive_window_size(&settings, (1920, 1), 120).is_none());
        assert!(passive_window_size(&settings, (1920, 1048), 0).is_none());
    }
}

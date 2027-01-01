// SPDX-License-Identifier: GPL-3.0-only
//! Passive native centre. Geometry is measured by actual GPUI card layout
//! under the scroll clip of the draw being submitted, not the history index
//! list. The verified host still owns pre-open measurement, row/locale
//! changes, surface reflow, secure lifecycle and input admission.
use super::{Bound, NativeRoot, SurfaceHost};
use crate::{
    display_geometry::mapping::MappingPin,
    notification::{
        admission::{Content, Frame, Output, Role},
        content_gate::ConfigureContent,
        coordinator::NotificationCoordinator,
        presentation::{CentreEntry, centre_entries},
        view::{CentreSnapshot, Dispatch, HistoryTimeLabels, tracked_centre_panel},
    },
};
use gpui::{
    AnyElement, App, Bounds, Context, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Point, ScrollHandle, WeakEntity, Window, px,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

/// Owned projection inputs used by the authentic host's measured frame. No
/// new view/group state, clock or translator is invented at mount time.
pub struct CentrePresentation {
    pub expanded: BTreeSet<String>,
    pub detailed: BTreeSet<usize>,
    pub times: HistoryTimeLabels,
}

pub(super) struct CentreState {
    appearance: CentrePresentation,
    dnd: bool,
    scroll: ScrollHandle,
    painted: Option<Painted>,
}

#[derive(PartialEq)]
struct Viewport {
    bounds: Bounds<Pixels>,
    offset: Point<Pixels>,
}

impl Viewport {
    fn observe(scroll: &ScrollHandle) -> Self {
        Self {
            bounds: scroll.bounds(),
            offset: scroll.offset(),
        }
    }
    fn usable(&self) -> bool {
        self.bounds.size.width > px(0.) && self.bounds.size.height > px(0.)
    }
}

struct Painted {
    configure: ConfigureContent,
    viewport: Viewport,
    rows: BTreeMap<usize, Bounds<Pixels>>,
}

impl CentreState {
    pub(super) fn bind(&mut self, service: &NotificationCoordinator, frame: &Frame) -> bool {
        self.dnd = service.settings().do_not_disturb;
        self.matches(service, frame)
    }
    fn matches(&self, service: &NotificationCoordinator, frame: &Frame) -> bool {
        let Content::Centre {
            history_generation, ..
        } = &frame.content
        else {
            return false;
        };
        let state = service.state();
        service.can_present()
            && service.center_open()
            && self.dnd == service.settings().do_not_disturb
            // History generations saturate; at MAX a later mutation no
            // longer changes the pin. Match the service's fail-closed rule.
            && *history_generation != u64::MAX
            && *history_generation == state.history_generation()
            && self
                .appearance
                .times
                .matches_history(*history_generation, state.history())
            && self.appearance.expanded.len() <= state.history().len()
            && self
                .appearance
                .detailed
                .iter()
                .all(|&index| index < state.history().len())
    }
}

impl SurfaceHost {
    /// Open only the exact already measured centre frame. The caller must
    /// have real FrameAssets::measure_layout evidence for this presentation;
    /// the mount never guesses a visible row list to obtain authorization.
    /// A different realized viewport retires the attempt, including empty
    /// versus unknown layout. No input, focus or expiry is enabled here.
    pub fn open_centre(
        &self,
        frame: Frame,
        mapping: MappingPin,
        appearance: CentrePresentation,
        dispatch: Dispatch,
        cx: &mut App,
    ) -> bool {
        if frame.role != Role::Centre {
            return false;
        }
        self.open_native(
            frame,
            mapping,
            dispatch,
            Some(CentreState {
                appearance,
                dnd: false,
                scroll: ScrollHandle::new(),
                painted: None,
            }),
            cx,
        )
    }
}

#[derive(Default)]
struct RowLayout {
    clips: BTreeMap<usize, Bounds<Pixels>>,
    duplicate: bool,
}

impl RowLayout {
    fn record(&mut self, index: usize, clip: Bounds<Pixels>) {
        self.duplicate |= self.clips.insert(index, clip).is_some();
    }

    /// Completeness matters even for off-screen cards: a skipped/cached
    /// prepaint must not silently become an invisible card.
    fn visible(&self, expected: &[usize]) -> Option<Vec<usize>> {
        if self.duplicate || self.clips.len() != expected.len() {
            return None;
        }
        let mut rows = Vec::new();
        for &index in expected {
            let clip = self.clips.get(&index)?;
            if clip.size.width > px(0.) && clip.size.height > px(0.) {
                rows.push(index);
            }
        }
        Some(rows)
    }
}

impl Bound {
    fn centre_native(&mut self, w: &Window, cx: &App) -> Option<(u64, Output)> {
        let actual = self.native_state(w, cx)?;
        let service = self.coordinator(cx)?;
        let state = self.centre.as_ref()?;
        if !state.matches(service, &self.requested) {
            return None;
        }
        let control = self.control.borrow();
        let assets = self.assets.borrow();
        let snapshot = assets.prepared_snapshot(&control, self.lease)?;
        (snapshot.history_generation() == service.state().history_generation()).then_some(actual)
    }

    fn logical_rows(&self, service: &NotificationCoordinator) -> Option<Vec<usize>> {
        let mode = self.centre.as_ref()?;
        Some(
            centre_entries(service.state().history(), &mode.appearance.expanded)
                .into_iter()
                .filter_map(|entry| {
                    if let CentreEntry::Row { index, .. } = entry {
                        Some(index)
                    } else {
                        None
                    }
                })
                .collect(),
        )
    }

    pub(super) fn render_centre(
        &mut self,
        w: &mut Window,
        cx: &mut Context<NativeRoot>,
    ) -> Option<AnyElement> {
        self.centre_native(w, cx)?;
        let service = self.coordinator(cx)?;
        let mode = self.centre.as_ref()?;
        let generation = service.state().history_generation();
        let control = self.control.borrow();
        let assets = self.assets.borrow();
        let images = assets.prepared_snapshot(&control, self.lease)?;
        let observed = Rc::new(RefCell::new(RowLayout::default()));
        let record = observed.clone();
        let body = tracked_centre_panel(
            &CentreSnapshot {
                frame: self.requested.pin,
                generation,
                dnd: mode.dnd,
                history: service.state().history(),
                expanded: &mode.appearance.expanded,
                detailed: &mode.appearance.detailed,
                times: &mode.appearance.times,
            },
            images,
            self.guarded_dispatch(),
            &mode.scroll,
            Rc::new(move |index, clip| record.borrow_mut().record(index, clip)),
            w,
            cx,
        );
        Some(Element::into_any(CentreDraw {
            body: body.into_any_element(),
            observed,
            root: cx.weak_entity(),
        }))
    }

    /// Run only during the actual paint of that root. A valid prepaint
    /// supplies complete lead card geometry; a mismatched measured frame
    /// never paints or receives a native receipt.
    fn paint_centre(
        &mut self,
        observed: &RowLayout,
        w: &mut Window,
        cx: &mut Context<NativeRoot>,
    ) -> bool {
        let sampled = (|| {
            let (epoch, output) = self.centre_native(w, cx)?;
            let service = self.coordinator(cx)?;
            let visible = observed.visible(&self.logical_rows(service)?)?;
            let content = Content::Centre {
                history_generation: service.state().history_generation(),
                rows: visible,
            };
            let frame = &self.requested;
            if content != frame.content {
                return None;
            }
            let configure = ConfigureContent {
                epoch,
                surface: frame.surface,
                role: Role::Centre,
                output,
                width: frame.width,
                height: frame.height,
                content,
            };
            let mode = self.centre.as_ref()?;
            let viewport = Viewport::observe(&mode.scroll);
            if !viewport.usable()
                || mode.painted.as_ref().is_some_and(|old| {
                    old.configure != configure
                        || old.viewport != viewport
                        || old.rows != observed.clips
                })
            {
                return None;
            }
            Some(Painted {
                configure,
                viewport,
                rows: observed.clips.clone(),
            })
        })();
        let Some(painted) = sampled else {
            self.retire(w, cx);
            return false;
        };
        if !self.accept_projection(painted.configure.clone(), w, cx) {
            return false;
        }
        self.centre.as_mut().expect("verified centre").painted = Some(painted);
        true
    }

    /// Terminal feedback revalidates the native identities, service/history
    /// and actual current scroll handle against the last complete paint.
    /// The stored layout is independently measured in paint, not copied
    /// from the feedback ticket or prepared visible IDs.
    pub(super) fn current_centre(&mut self, w: &Window, cx: &App) -> Option<ConfigureContent> {
        let (epoch, output) = self.centre_native(w, cx)?;
        let mode = self.centre.as_ref()?;
        let painted = mode.painted.as_ref()?;
        (painted.configure.epoch == epoch
            && painted.configure.output == output
            && painted.viewport == Viewport::observe(&mode.scroll))
        .then(|| painted.configure.clone())
    }
}

/// Delegates GPUI layout unchanged. A fresh per-draw collector is cleared
/// even on prepaint retry. Only the exact verified complete layout is painted.
struct CentreDraw {
    body: AnyElement,
    observed: Rc<RefCell<RowLayout>>,
    root: WeakEntity<NativeRoot>,
}

impl Element for CentreDraw {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        w: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.body.request_layout(w, cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) {
        *self.observed.borrow_mut() = RowLayout::default();
        self.body.prepaint(w, cx);
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) {
        let accepted = self
            .root
            .update(cx, |root, cx| {
                root.mount
                    .as_mut()
                    .is_some_and(|host| host.paint_centre(&self.observed.borrow(), w, cx))
            })
            .unwrap_or(false);
        if accepted {
            self.body.paint(w, cx);
        }
    }
}

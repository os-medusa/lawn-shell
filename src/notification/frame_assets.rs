// SPDX-License-Identifier: GPL-3.0-only
//! Foreground frame ownership for immutable thumbnail snapshots. No native
//! receipt is generated here, and pending content is not authority to paint.
use super::{
    admission::{Content, Controller, Frame, Owner, Role},
    model::Notification,
    presentation::{Admission, BannerKey, FramePin, Stack, layout},
    thumbnails::ThumbnailSnapshot,
    view::measured_banner_height_with_images,
};
use gpui::{App, ImageId, RenderImage, Window, WindowId};
#[cfg(all(
    feature = "dbus",
    feature = "native-frame-presentation",
    feature = "native-output-inventory"
))]
use std::{cell::RefCell, rc::Rc};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Weak},
};

const MAX_OWNERS: usize = 6;
fn index(role: Role) -> usize {
    match role {
        Role::Banners => 0,
        Role::Centre => 1,
    }
}
trait SnapshotAssets {
    type Id: Ord + Copy;
    type Asset: Clone;
    fn admission(&self) -> Admission;
    fn projection_epoch(&self) -> u64;
    fn history_generation(&self) -> u64;
    fn assets(&self) -> Vec<(Self::Id, Self::Asset)>;
}
impl SnapshotAssets for ThumbnailSnapshot {
    type Id = ImageId;
    type Asset = Arc<RenderImage>;
    fn admission(&self) -> Admission {
        self.admission()
    }
    fn projection_epoch(&self) -> u64 {
        self.projection_epoch()
    }
    fn history_generation(&self) -> u64 {
        self.history_generation()
    }
    fn assets(&self) -> Vec<(Self::Id, Self::Asset)> {
        self.images().map(|i| (i.id, i.clone())).collect()
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MeasurePin {
    owner: Owner,
    admission: Admission,
    role: Role,
    epoch: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ViewLease<W = WindowId> {
    owner: Owner,
    frame: FramePin,
    role: Role,
    surface: u64,
    window: W,
    epoch: u64,
}
#[derive(Clone, Debug, Eq, PartialEq)]
struct Layout {
    width: u32,
    height: u32,
    content: Content,
    stack: Option<Arc<Stack>>,
}
struct Measure<S> {
    pin: MeasurePin,
    snapshot: Arc<S>,
    layout: Option<Layout>,
}
struct Bound<S, W> {
    owner: Owner,
    frame: Frame,
    snapshot: Arc<S>,
    layout: Layout,
    view: Option<ViewLease<W>>,
}
struct Projection<S> {
    owner: Owner,
    admission: Admission,
    epoch: u64,
    snapshot: Weak<S>,
}
struct Registry<S: SnapshotAssets, W> {
    serial: u64,
    measuring: [Option<Measure<S>>; 2],
    pending: [Option<Bound<S, W>>; 2],
    configured: [Option<Bound<S, W>>; 2],
    retired: Vec<Bound<S, W>>,
    last_projection: [Option<Projection<S>>; 2],
}
impl<S: SnapshotAssets, W> Default for Registry<S, W> {
    fn default() -> Self {
        Self {
            serial: 0,
            measuring: [None, None],
            pending: [None, None],
            configured: [None, None],
            retired: Vec::new(),
            last_projection: [None, None],
        }
    }
}
impl<S: SnapshotAssets, W: Copy + Eq> Registry<S, W> {
    fn next(&mut self) -> Option<u64> {
        let next = self.serial.checked_add(1)?;
        self.serial = next;
        Some(next)
    }
    fn snapshots(&self) -> impl Iterator<Item = &Arc<S>> {
        self.measuring
            .iter()
            .flatten()
            .map(|m| &m.snapshot)
            .chain(self.pending.iter().flatten().map(|b| &b.snapshot))
            .chain(self.configured.iter().flatten().map(|b| &b.snapshot))
            .chain(self.retired.iter().map(|b| &b.snapshot))
    }
    fn count(&self) -> usize {
        self.snapshots().count()
    }
    fn at_capacity(&self, role: Role) -> bool {
        self.count() - usize::from(self.measuring[index(role)].is_some()) >= MAX_OWNERS
    }
    /// Deduplicate every removed image and exclude all live AND retained owners.
    fn drops(&self, removed: Vec<Arc<S>>) -> Vec<S::Asset> {
        let live: BTreeSet<_> = self
            .snapshots()
            .flat_map(|s| s.assets().into_iter().map(|(id, _)| id))
            .collect();
        let mut drop = BTreeMap::new();
        for (id, a) in removed.iter().flat_map(|s| s.assets()) {
            if !live.contains(&id) {
                drop.entry(id).or_insert(a);
            }
        }
        drop.into_values().collect()
    }
    fn begin(
        &mut self,
        c: &Controller,
        owner: Owner,
        role: Role,
        snapshot: Arc<S>,
    ) -> Option<(MeasurePin, Vec<S::Asset>)> {
        let admission = snapshot.admission();
        let projection = snapshot.projection_epoch();
        let i = index(role);
        if !c.is_admitted_owner(owner, admission) || projection == 0 || self.at_capacity(role) {
            return None;
        }
        if let Some(previous) = self.last_projection[i].as_ref()
            && previous.owner == owner
            && previous.admission == admission
            && (projection < previous.epoch
                || projection == previous.epoch
                    && (!Weak::ptr_eq(&previous.snapshot, &Arc::downgrade(&snapshot))
                        || !self.snapshots().any(|s| Arc::ptr_eq(s, &snapshot))))
        {
            return None;
        }
        let pin = MeasurePin {
            owner,
            admission,
            role,
            epoch: self.next()?,
        };
        self.last_projection[i] = Some(Projection {
            owner,
            admission,
            epoch: projection,
            snapshot: Arc::downgrade(&snapshot),
        });
        let old = self.measuring[i].replace(Measure {
            pin,
            snapshot,
            layout: None,
        });
        let removed = old.into_iter().map(|m| m.snapshot).collect();
        Some((pin, self.drops(removed)))
    }
    fn measure_snapshot(&self, c: &Controller, pin: MeasurePin) -> Option<&S> {
        if !c.is_admitted_owner(pin.owner, pin.admission) {
            return None;
        }
        self.measuring[index(pin.role)]
            .as_ref()
            .filter(|m| m.pin == pin)
            .map(|m| m.snapshot.as_ref())
    }
    fn record_layout(
        &mut self,
        c: &Controller,
        pin: MeasurePin,
        width: u32,
        height: u32,
        content: Content,
    ) -> bool {
        let role = match &content {
            Content::Banners(_) => Role::Banners,
            Content::Centre { .. } => Role::Centre,
        };
        let Some(snapshot) = self.measure_snapshot(c, pin) else {
            return false;
        };
        if width == 0
            || height == 0
            || role != pin.role
            || matches!(&content, Content::Centre { history_generation, .. } if *history_generation != snapshot.history_generation())
        {
            return false;
        }
        let Some(m) = self.measuring[index(pin.role)]
            .as_mut()
            .filter(|m| m.pin == pin && m.layout.is_none())
        else {
            return false;
        };
        m.layout = Some(Layout {
            width,
            height,
            content,
            stack: None,
        });
        true
    }
    fn record_stack(&mut self, c: &Controller, pin: MeasurePin, stack: Arc<Stack>) -> bool {
        if pin.role != Role::Banners || stack.admission != pin.admission {
            return false;
        }
        let content = Content::Banners(stack.cards.iter().map(|(key, _, _)| *key).collect());
        if !self.record_layout(c, pin, stack.width, stack.height, content) {
            return false;
        }
        // The preceding exact pin check and record operation happen without
        // yielding; the recorded measurement owns this computed stack.
        self.measuring[index(pin.role)]
            .as_mut()
            .and_then(|m| m.layout.as_mut())
            .expect("the exact measured layout was just recorded")
            .stack = Some(stack);
        true
    }
    fn cancel_measure(&mut self, pin: MeasurePin) -> Option<Vec<S::Asset>> {
        let i = index(pin.role);
        if !self.measuring[i].as_ref().is_some_and(|m| m.pin == pin) {
            return None;
        }
        let m = self.measuring[i].take()?;
        Some(self.drops(vec![m.snapshot]))
    }
    /// Session/owner/output loss and superseded configurations revoke all access,
    /// but old bound views retain pixels until exact host-release evidence.
    fn reconcile(&mut self, c: &Controller) -> Vec<S::Asset> {
        let mut removed = Vec::new();
        for i in 0..2 {
            if self.measuring[i]
                .as_ref()
                .is_some_and(|m| !c.is_admitted_owner(m.pin.owner, m.pin.admission))
                && let Some(m) = self.measuring[i].take()
            {
                removed.push(m.snapshot);
            }
            if self.pending[i].as_ref().is_some_and(|b| {
                !c.is_prepared(b.owner, &b.frame) && !c.is_current(b.owner, &b.frame)
            }) && let Some(b) = self.pending[i].take()
            {
                self.retired.push(b);
            }
            if self.configured[i]
                .as_ref()
                .is_some_and(|b| !c.is_current(b.owner, &b.frame))
                && let Some(b) = self.configured[i].take()
            {
                self.retired.push(b);
            }
        }
        self.drops(removed)
    }
    /// Moves same measured snapshot; caller reconciles first, never substitutes
    /// another snapshot even when content dimensions happen to match.
    fn bind_prepared(&mut self, c: &Controller, pin: MeasurePin, frame: Frame) -> bool {
        let i = index(pin.role);
        if frame.role != pin.role
            || frame.pin.admission != pin.admission
            || !c.is_prepared(pin.owner, &frame)
            || self.pending[i].is_some()
            || self.configured[i].is_some()
        {
            return false;
        }
        let valid = self.measuring[i].as_ref().is_some_and(|m| {
            m.pin == pin
                && m.layout.as_ref().is_some_and(|l| {
                    l.width == frame.width && l.height == frame.height && l.content == frame.content
                })
        });
        if !valid {
            return false;
        }
        let Some(measure) = self.measuring[i].take() else {
            return false;
        };
        self.pending[i] = Some(Bound {
            owner: pin.owner,
            frame,
            snapshot: measure.snapshot,
            layout: measure.layout.expect("validated measured layout"),
            view: None,
        });
        true
    }
    /// Host binds actual non-reused view incarnation and exact native window ID.
    fn bind_view(
        &mut self,
        c: &Controller,
        owner: Owner,
        frame: &Frame,
        window: W,
    ) -> Option<ViewLease<W>> {
        let i = index(frame.role);
        if !c.is_prepared(owner, frame)
            || !self.pending[i]
                .as_ref()
                .is_some_and(|b| b.owner == owner && b.frame == *frame && b.view.is_none())
        {
            return None;
        }
        // A retained native WindowId may reflow on its exact incarnation,
        // but cannot simultaneously stand in for another owner/role/surface.
        if self
            .pending
            .iter()
            .flatten()
            .chain(self.configured.iter().flatten())
            .chain(self.retired.iter())
            .filter_map(|b| b.view)
            .any(|v| {
                v.window == window
                    && (v.owner != owner || v.role != frame.role || v.surface != frame.surface)
            })
        {
            return None;
        }
        let view = ViewLease {
            owner,
            frame: frame.pin,
            role: frame.role,
            surface: frame.surface,
            window,
            epoch: self.next()?,
        };
        self.pending[i].as_mut()?.view = Some(view);
        Some(view)
    }
    /// Same immutable pixels used by measure. Only the future independent
    /// native configure adapter may use this pending borrow to stage content;
    /// it does NOT certify configure, input or presentation.
    fn prepared_snapshot(&self, c: &Controller, view: ViewLease<W>) -> Option<&S> {
        self.pending[index(view.role)]
            .as_ref()
            .filter(|b| b.view == Some(view) && c.is_prepared(view.owner, &b.frame))
            .map(|b| b.snapshot.as_ref())
    }
    fn prepared_stack(&self, c: &Controller, view: ViewLease<W>) -> Option<&Stack> {
        self.pending[index(view.role)]
            .as_ref()
            .filter(|b| b.view == Some(view) && c.is_prepared(view.owner, &b.frame))
            .and_then(|b| b.layout.stack.as_deref())
    }
    /// Never calls Controller::presented. External genuine native receipt must
    /// have already committed the exact frame in Controller before this move.
    fn observe_presented(&mut self, c: &Controller, view: ViewLease<W>) -> bool {
        let i = index(view.role);
        if self.configured[i].is_some()
            || !self.pending[i]
                .as_ref()
                .is_some_and(|b| b.view == Some(view) && c.is_current(view.owner, &b.frame))
        {
            return false;
        }
        self.configured[i] = self.pending[i].take();
        true
    }
    fn configured_snapshot(&self, c: &Controller, view: ViewLease<W>) -> Option<&S> {
        self.configured[index(view.role)]
            .as_ref()
            .filter(|b| b.view == Some(view) && c.is_current(view.owner, &b.frame))
            .map(|b| b.snapshot.as_ref())
    }
    fn configured_stack(&self, c: &Controller, view: ViewLease<W>) -> Option<&Stack> {
        self.configured[index(view.role)]
            .as_ref()
            .filter(|b| b.view == Some(view) && c.is_current(view.owner, &b.frame))
            .and_then(|b| b.layout.stack.as_deref())
    }
    /// Actual host releases exact view incarnation + frame + window. Active
    /// records cannot be released while controller still authorizes them.
    fn release_view(&mut self, view: ViewLease<W>) -> Option<Vec<S::Asset>> {
        let i = self.retired.iter().position(|b| b.view == Some(view))?;
        let old = self.retired.remove(i);
        Some(self.drops(vec![old.snapshot]))
    }
    /// Explicit cancellation of a retired, never-bound frame only.
    fn release_unbound(&mut self, owner: Owner, frame: &Frame) -> Option<Vec<S::Asset>> {
        let i = self
            .retired
            .iter()
            .position(|b| b.owner == owner && b.frame == *frame && b.view.is_none())?;
        let old = self.retired.remove(i);
        Some(self.drops(vec![old.snapshot]))
    }
}

#[derive(Default)]
pub struct FrameAssets {
    inner: Registry<ThumbnailSnapshot, WindowId>,
}
fn drop_assets(cx: &mut App, images: Vec<Arc<RenderImage>>) {
    for image in images {
        cx.drop_image(image, None);
    }
}
pub(super) fn measured_stack(
    admission: Admission,
    output: super::admission::Output,
    snapshot: &ThumbnailSnapshot,
    notes: &[(BannerKey, Notification)],
    window: &Window,
    cx: &App,
) -> Option<Stack> {
    let measured = notes
        .iter()
        .map(|(key, note)| {
            (
                *key,
                measured_banner_height_with_images(
                    note,
                    snapshot.banner(admission, *key, note),
                    window,
                    cx,
                ),
            )
        })
        .collect::<Vec<_>>();
    layout(Some(admission), output.width, output.height, &measured)
}

impl FrameAssets {
    /// Resource capacity is independent of admission. An exhausted caller
    /// waits only for an exact resource release, not for a timed retry.
    #[cfg(all(
        feature = "dbus",
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    pub(crate) fn has_capacity(&mut self, c: &Controller, role: Role, cx: &mut App) -> bool {
        self.reconcile(c, cx);
        !self.inner.at_capacity(role)
    }
    /// Transfer the shared snapshot into registry ownership. The runtime may
    /// retain another Arc solely for another tracked measurement, never for an
    /// unregistered view. Borrow the exact leased snapshot for rendering;
    /// its elements and image clones must be torn down before releasing the
    /// corresponding ViewLease. This registry is not an authority provider.
    pub fn begin_measure(
        &mut self,
        c: &Controller,
        owner: Owner,
        role: Role,
        snapshot: Arc<ThumbnailSnapshot>,
        cx: &mut App,
    ) -> Option<MeasurePin> {
        drop_assets(cx, self.inner.reconcile(c));
        let (pin, drops) = self.inner.begin(c, owner, role, snapshot)?;
        drop_assets(cx, drops);
        Some(pin)
    }
    /// Measure the actual current newest-first model rows directly using the
    /// one retained thumbnail snapshot and actual native text/window metrics.
    /// The returned dimensions and key list can be passed to Controller::prepare;
    /// the immutable measured Stack remains privately owned until exact release.
    pub fn measure_banners(
        &mut self,
        c: &Controller,
        pin: MeasurePin,
        notes: &[(BannerKey, Notification)],
        window: &Window,
        cx: &App,
    ) -> Option<(u32, u32, Content)> {
        if pin.role != Role::Banners
            || notes.len() > super::model::MAX_BANNERS
            || notes.iter().enumerate().any(|(i, (key, note))| {
                key.id == 0
                    || key.generation == 0
                    || key.id != note.id
                    || notes[..i].iter().any(|(old, _)| old.id == key.id)
            })
        {
            return None;
        }
        let snapshot = self.inner.measure_snapshot(c, pin)?;
        let output = c.selected_output()?;
        let stack = Arc::new(measured_stack(
            pin.admission,
            output,
            snapshot,
            notes,
            window,
            cx,
        )?);
        let result = (
            stack.width,
            stack.height,
            Content::Banners(stack.cards.iter().map(|(key, _, _)| *key).collect()),
        );
        self.inner.record_stack(c, pin, stack).then_some(result)
    }
    /// Only the future trusted center viewport adapter may assess the native
    /// center layout. Its result is bound to the exact retained history
    /// generation and cannot be used to bind arbitrary banner geometry.
    pub fn measure_layout(
        &mut self,
        c: &Controller,
        pin: MeasurePin,
        measure: impl FnOnce(&ThumbnailSnapshot) -> Option<(u32, u32, Content)>,
    ) -> Option<(u32, u32, Content)> {
        if pin.role != Role::Centre {
            return None;
        }
        let layout = measure(self.inner.measure_snapshot(c, pin)?)?;
        self.inner
            .record_layout(c, pin, layout.0, layout.1, layout.2.clone())
            .then_some(layout)
    }
    pub fn cancel_measure(&mut self, pin: MeasurePin, cx: &mut App) -> bool {
        let Some(drops) = self.inner.cancel_measure(pin) else {
            return false;
        };
        drop_assets(cx, drops);
        true
    }
    pub fn bind_prepared(
        &mut self,
        c: &Controller,
        pin: MeasurePin,
        frame: Frame,
        cx: &mut App,
    ) -> bool {
        drop_assets(cx, self.inner.reconcile(c));
        self.inner.bind_prepared(c, pin, frame)
    }
    /// The caller supplies the actual physical WindowId for this exact
    /// controller surface and role. The registry rejects conflicting retained
    /// identities, but cannot authenticate a native window or authorize paint.
    pub fn bind_view(
        &mut self,
        c: &Controller,
        owner: Owner,
        frame: &Frame,
        window: WindowId,
    ) -> Option<ViewLease> {
        self.inner.bind_view(c, owner, frame, window)
    }
    /// Borrows pixels only; not proof native surface, geometry, privacy or input
    /// is configured. Current blank host does not use this method to paint.
    pub fn prepared_snapshot(
        &self,
        c: &Controller,
        lease: ViewLease,
    ) -> Option<&ThumbnailSnapshot> {
        self.inner.prepared_snapshot(c, lease)
    }
    pub fn prepared_stack(&self, c: &Controller, lease: ViewLease) -> Option<&Stack> {
        self.inner.prepared_stack(c, lease)
    }
    pub fn observe_presented(&mut self, c: &Controller, lease: ViewLease, cx: &mut App) -> bool {
        drop_assets(cx, self.inner.reconcile(c));
        self.inner.observe_presented(c, lease)
    }
    pub fn configured_snapshot(
        &self,
        c: &Controller,
        lease: ViewLease,
    ) -> Option<&ThumbnailSnapshot> {
        self.inner.configured_snapshot(c, lease)
    }
    pub fn configured_stack(&self, c: &Controller, lease: ViewLease) -> Option<&Stack> {
        self.inner.configured_stack(c, lease)
    }
    pub fn reconcile(&mut self, c: &Controller, cx: &mut App) {
        drop_assets(cx, self.inner.reconcile(c));
    }
    /// Must be called only after actual host releases this exact old view/frame/
    /// window, not because another frame began or an Arc count changed.
    pub fn release_view(&mut self, c: &Controller, lease: ViewLease, cx: &mut App) -> bool {
        self.reconcile(c, cx);
        let Some(drops) = self.inner.release_view(lease) else {
            return false;
        };
        drop_assets(cx, drops);
        true
    }
    pub fn release_unbound(
        &mut self,
        c: &Controller,
        owner: Owner,
        frame: &Frame,
        cx: &mut App,
    ) -> bool {
        self.reconcile(c, cx);
        let Some(drops) = self.inner.release_unbound(owner, frame) else {
            return false;
        };
        drop_assets(cx, drops);
        true
    }
    pub fn is_drained(&self) -> bool {
        self.inner.count() == 0
    }
}

/// An exact native release can unblock the foreground projection only if
/// the real current Shell still owns both this controller and this registry.
/// Notify after dropping the resource borrow; never poll or re-enter it.
#[cfg(all(
    feature = "dbus",
    feature = "native-frame-presentation",
    feature = "native-output-inventory"
))]
fn wake_after_release(
    control: &Rc<RefCell<Controller>>,
    assets: &Rc<RefCell<FrameAssets>>,
    cx: &App,
) {
    if let Some(runtime) = cx
        .try_global::<crate::shell_modules::ShellModules>()
        .filter(|m| {
            Rc::ptr_eq(control, m.notification_controller())
                && Rc::ptr_eq(assets, m.notification_assets())
        })
        .and_then(crate::shell_modules::ShellModules::notification_runtime)
    {
        runtime.wake_from_release(cx);
    }
}

/// Shared native unbound cleanup: a false release (including an exact view
/// still bound to its root) provides no capacity notification.
#[cfg(all(
    feature = "dbus",
    feature = "native-frame-presentation",
    feature = "native-output-inventory"
))]
pub(crate) fn release_unbound_owned(
    control: &Rc<RefCell<Controller>>,
    assets: &Rc<RefCell<FrameAssets>>,
    owner: Owner,
    frame: &Frame,
    cx: &mut App,
) -> bool {
    let released = assets
        .borrow_mut()
        .release_unbound(&control.borrow(), owner, frame, cx);
    if released {
        wake_after_release(control, assets, cx);
    }
    released
}

/// Same capacity notification for an actual terminal native view release.
#[cfg(all(
    feature = "dbus",
    feature = "native-frame-presentation",
    feature = "native-output-inventory"
))]
pub(crate) fn release_view_owned(
    control: &Rc<RefCell<Controller>>,
    assets: &Rc<RefCell<FrameAssets>>,
    lease: ViewLease,
    cx: &mut App,
) -> bool {
    let released = assets
        .borrow_mut()
        .release_view(&control.borrow(), lease, cx);
    if released {
        wake_after_release(control, assets, cx);
    }
    released
}

#[cfg(test)]
mod tests {
    use super::super::{
        admission::{Output, SessionStamp, SessionStatus},
        presentation::BannerKey,
    };
    use super::*;
    struct Fake {
        admission: Admission,
        projection: u64,
        ids: Vec<u32>,
    }
    impl SnapshotAssets for Fake {
        type Id = u32;
        type Asset = u32;
        fn admission(&self) -> Admission {
            self.admission
        }
        fn projection_epoch(&self) -> u64 {
            self.projection
        }
        fn history_generation(&self) -> u64 {
            9
        }
        fn assets(&self) -> Vec<(u32, u32)> {
            self.ids.iter().map(|&i| (i, i)).collect()
        }
    }
    type R = Registry<Fake, u64>;
    fn setup() -> (Controller, Owner, SessionStamp) {
        let mut c = Controller::default();
        let o = c.attach_authenticated_owner().unwrap();
        let s = SessionStamp {
            generation: 1,
            revision: 1,
        };
        assert!(c.observe_session(o, s, SessionStatus::ActiveUnlocked));
        assert!(c.observe_output(
            o,
            s,
            1,
            Some(Output {
                identity: 1,
                display: 2,
                x: 0,
                y: 0,
                width: 1000,
                height: 800,
                scale_milli: 1000,
                transform: 0
            })
        ));
        (c, o, s)
    }
    fn snapshot(c: &Controller, projection: u64, ids: &[u32]) -> Arc<Fake> {
        Arc::new(Fake {
            admission: c.admission().unwrap(),
            projection,
            ids: ids.to_vec(),
        })
    }
    fn content(id: u32) -> Content {
        Content::Banners(vec![BannerKey { id, generation: 1 }])
    }
    fn bind(
        r: &mut R,
        c: &mut Controller,
        o: Owner,
        incarnation: u64,
        s: Arc<Fake>,
        id: u32,
        window: u64,
    ) -> (Frame, ViewLease<u64>) {
        let role = Role::Banners;
        let (pin, drops) = r.begin(c, o, role, s).unwrap();
        assert!(drops.is_empty());
        let content = content(id);
        assert!(r.record_layout(c, pin, 360, 200, content.clone()));
        let frame = c
            .prepare(
                c.admission().unwrap(),
                incarnation,
                c.selected_output().unwrap(),
                360,
                200,
                content,
            )
            .unwrap();
        r.reconcile(c);
        assert!(r.bind_prepared(c, pin, frame.clone()));
        let lease = r.bind_view(c, o, &frame, window).unwrap();
        (frame, lease)
    }
    #[test]
    fn equal_projection_requires_same_arc_and_stale_measure_cannot_bind() {
        let (mut c, o, _) = setup();
        let mut r = R::default();
        let a = snapshot(&c, 1, &[1]);
        let (old, _) = r.begin(&c, o, Role::Banners, a.clone()).unwrap();
        assert!(
            r.begin(&c, o, Role::Banners, snapshot(&c, 1, &[2]))
                .is_none()
        );
        let (new, drops) = r.begin(&c, o, Role::Banners, a.clone()).unwrap();
        assert!(drops.is_empty());
        assert!(r.measure_snapshot(&c, old).is_none());
        assert!(std::ptr::eq(
            r.measure_snapshot(&c, new).unwrap(),
            a.as_ref()
        ));
        assert!(!r.record_layout(&c, old, 360, 200, content(1)));
        assert!(r.record_layout(&c, new, 360, 200, content(2)));
        let wrong = c
            .prepare(
                c.admission().unwrap(),
                1,
                c.selected_output().unwrap(),
                360,
                200,
                content(1),
            )
            .unwrap();
        assert!(!r.bind_prepared(&c, new, wrong));
        let exact = c
            .prepare(
                c.admission().unwrap(),
                2,
                c.selected_output().unwrap(),
                360,
                200,
                content(2),
            )
            .unwrap();
        assert!(r.bind_prepared(&c, new, exact.clone()));
        let lease = r.bind_view(&c, o, &exact, 10).unwrap();
        assert!(std::ptr::eq(
            r.prepared_snapshot(&c, lease).unwrap(),
            a.as_ref()
        ));
        assert!(!r.observe_presented(&c, lease));
    }
    #[test]
    fn reflow_retains_old_view_and_deduplicates_shared_images() {
        let (mut c, o, _) = setup();
        let mut r = R::default();
        let old_snapshot = snapshot(&c, 1, &[1, 2, 2]);
        let (old, old_lease) = bind(&mut r, &mut c, o, 1, old_snapshot.clone(), 1, 10);
        assert!(c.presented(old.clone()));
        assert!(r.observe_presented(&c, old_lease));
        assert!(r.release_view(old_lease).is_none());
        let new_snapshot = snapshot(&c, 2, &[2, 3, 3]);
        let (new, new_lease) = bind(&mut r, &mut c, o, 2, new_snapshot.clone(), 2, 11);
        assert!(r.configured_snapshot(&c, old_lease).is_none());
        let mut wrong = old_lease;
        wrong.window = 11;
        assert!(r.release_view(wrong).is_none());
        assert_eq!(r.release_view(old_lease), Some(vec![1]));
        assert!(r.release_view(old_lease).is_none());
        assert!(c.presented(new.clone()));
        assert!(r.observe_presented(&c, new_lease));
        assert!(std::ptr::eq(
            r.configured_snapshot(&c, new_lease).unwrap(),
            new_snapshot.as_ref()
        ));
        assert!(c.observe_session(
            o,
            SessionStamp {
                generation: 1,
                revision: 2
            },
            SessionStatus::Locking
        ));
        assert!(r.reconcile(&c).is_empty());
        assert!(r.configured_snapshot(&c, new_lease).is_none());
        assert_eq!(r.release_view(new_lease), Some(vec![2, 3]));
        assert_eq!(r.count(), 0);
    }
    #[test]
    fn lock_rejects_late_commit_and_requires_explicit_unbound_release() {
        let (mut c, o, _) = setup();
        let mut r = R::default();
        let s = snapshot(&c, 1, &[7]);
        let (f, lease) = bind(&mut r, &mut c, o, 1, s, 1, 10);
        assert!(c.observe_session(
            o,
            SessionStamp {
                generation: 1,
                revision: 2
            },
            SessionStatus::Locked
        ));
        assert!(r.reconcile(&c).is_empty());
        assert!(!c.presented(f.clone()));
        assert!(!r.observe_presented(&c, lease));
        assert!(r.release_unbound(o, &f).is_none());
        assert_eq!(r.release_view(lease), Some(vec![7]));
        assert_eq!(r.count(), 0);
    }
    #[test]
    fn retired_backpressure_has_space_for_lock_and_only_exact_release_recovers() {
        let (mut c, o, _) = setup();
        let mut r = R::default();
        let mut leases = Vec::new();
        for i in 1..=MAX_OWNERS {
            let s = snapshot(&c, i as u64, &[i as u32]);
            let (_, lease) = bind(&mut r, &mut c, o, i as u64, s, i as u32, i as u64 + 20);
            leases.push(lease);
        }
        assert_eq!(r.count(), MAX_OWNERS);
        assert!(
            r.begin(&c, o, Role::Banners, snapshot(&c, 99, &[99]))
                .is_none()
        );
        assert!(c.observe_session(
            o,
            SessionStamp {
                generation: 1,
                revision: 2
            },
            SessionStatus::Locked
        ));
        assert!(r.reconcile(&c).is_empty());
        assert_eq!(r.retired.len(), MAX_OWNERS);
        assert_eq!(r.release_view(leases[0]), Some(vec![1]));
        assert_eq!(r.count(), MAX_OWNERS - 1);
        let s = SessionStamp {
            generation: 1,
            revision: 3,
        };
        assert!(c.observe_session(o, s, SessionStatus::ActiveUnlocked));
        assert!(c.observe_output(
            o,
            s,
            1,
            Some(Output {
                identity: 1,
                display: 2,
                x: 0,
                y: 0,
                width: 1000,
                height: 800,
                scale_milli: 1000,
                transform: 0
            })
        ));
        assert!(
            r.begin(&c, o, Role::Banners, snapshot(&c, 100, &[100]))
                .is_some()
        );
    }
    #[test]
    fn measurement_holds_shared_asset_even_when_retired_view_releases() {
        let (mut c, o, _) = setup();
        let mut r = R::default();
        let s = snapshot(&c, 1, &[4, 5, 5]);
        let (f, lease) = bind(&mut r, &mut c, o, 1, s, 1, 10);
        let (center, _) = r.begin(&c, o, Role::Centre, snapshot(&c, 1, &[5])).unwrap();
        assert!(c.withdraw(f.pin));
        r.reconcile(&c);
        assert_eq!(r.release_view(lease), Some(vec![4]));
        assert_eq!(r.cancel_measure(center), Some(vec![5]));
        assert_eq!(r.count(), 0);
    }
    #[test]
    fn same_epoch_other_role_cannot_substitute_snapshot_identity() {
        let (c, owner, _) = setup();
        let mut r = R::default();
        let first = snapshot(&c, 1, &[1]);
        let other = snapshot(&c, 1, &[2]);
        let (banner, _) = r.begin(&c, owner, Role::Banners, first.clone()).unwrap();
        let (centre, _) = r.begin(&c, owner, Role::Centre, other.clone()).unwrap();
        assert!(r.begin(&c, owner, Role::Banners, other).is_none());
        assert!(std::ptr::eq(
            r.measure_snapshot(&c, banner).unwrap(),
            first.as_ref()
        ));
        assert!(r.measure_snapshot(&c, centre).is_some());
        assert!(r.begin(&c, owner, Role::Banners, first).is_some());
    }

    #[test]
    fn native_window_identity_cannot_bind_different_role_or_surface_while_retained() {
        let (mut c, owner, _) = setup();
        let mut r = R::default();
        let s = snapshot(&c, 1, &[1]);
        let (old, old_lease) = bind(&mut r, &mut c, owner, 1, s, 1, 10);
        let (center_pin, _) = r
            .begin(&c, owner, Role::Centre, snapshot(&c, 2, &[2]))
            .unwrap();
        let centre_content = Content::Centre {
            history_generation: 9,
            rows: vec![],
        };
        assert!(r.record_layout(&c, center_pin, 360, 200, centre_content.clone()));
        let center = c
            .prepare(
                c.admission().unwrap(),
                2,
                c.selected_output().unwrap(),
                360,
                200,
                centre_content,
            )
            .unwrap();
        assert!(r.bind_prepared(&c, center_pin, center.clone()));
        assert!(r.bind_view(&c, owner, &center, 10).is_none());
        let center_lease = r.bind_view(&c, owner, &center, 11).unwrap();
        let (banner_pin, _) = r
            .begin(&c, owner, Role::Banners, snapshot(&c, 3, &[3]))
            .unwrap();
        let banner_content = content(2);
        assert!(r.record_layout(&c, banner_pin, 360, 200, banner_content.clone()));
        let new_banner = c
            .prepare(
                c.admission().unwrap(),
                3,
                c.selected_output().unwrap(),
                360,
                200,
                banner_content,
            )
            .unwrap();
        r.reconcile(&c);
        assert!(r.bind_prepared(&c, banner_pin, new_banner.clone()));
        // The old surface's exact lease still exists, so native WindowId 10
        // is not available even after controller revoked its old frame.
        assert!(r.bind_view(&c, owner, &new_banner, 10).is_none());
        assert!(r.release_view(old_lease).is_some());
        assert!(r.bind_view(&c, owner, &new_banner, 10).is_some());
        assert!(r.prepared_snapshot(&c, center_lease).is_some());
        assert!(!c.is_prepared(owner, &old));
    }

    #[test]
    fn center_measurement_rejects_stale_history_even_when_empty() {
        let (c, owner, _) = setup();
        let mut r = R::default();
        let (pin, _) = r
            .begin(&c, owner, Role::Centre, snapshot(&c, 1, &[]))
            .unwrap();
        assert!(!r.record_layout(
            &c,
            pin,
            360,
            200,
            Content::Centre {
                history_generation: 8,
                rows: vec![]
            }
        ));
        assert!(r.record_layout(
            &c,
            pin,
            360,
            200,
            Content::Centre {
                history_generation: 9,
                rows: vec![]
            }
        ));
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn native_banner_measurement_retains_exact_stack_and_snapshot(cx: &mut gpui::TestAppContext) {
        use super::super::thumbnails::ThumbnailBuilder;
        use gpui::{Context, IntoElement, Render, div};
        struct Blank;
        impl Render for Blank {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
            }
        }
        cx.update(lawn_toolkit::ui::init);
        let (_, visual) = cx.add_window_view(|_, _| Blank);
        visual.update(|window, app| {
            let (mut c, owner, _) = setup();
            let admission = c.admission().unwrap();
            let output = c.selected_output().unwrap();
            let snapshot = Arc::new(ThumbnailBuilder::new(admission, 1, 9).finish());
            let mut assets = FrameAssets::default();
            let measure = assets
                .begin_measure(&c, owner, Role::Banners, snapshot.clone(), app)
                .unwrap();
            // No generic caller layout for banners, even if dimensions happen to match.
            assert!(
                assets
                    .measure_layout(&c, measure, |_| Some((360, 100, content(1))))
                    .is_none()
            );
            let first = Notification {
                id: 2,
                summary: "Newer message".into(),
                body: "one line".into(),
                ..Default::default()
            };
            let second = Notification {
                id: 1,
                summary: "Earlier message".into(),
                body: "first line\nsecond line".into(),
                ..Default::default()
            };
            let notes = [
                (
                    BannerKey {
                        id: 2,
                        generation: 7,
                    },
                    first,
                ),
                (
                    BannerKey {
                        id: 1,
                        generation: 3,
                    },
                    second,
                ),
            ];
            let invalid = [(
                BannerKey {
                    id: 8,
                    generation: 1,
                },
                notes[0].1.clone(),
            )];
            assert!(
                assets
                    .measure_banners(&c, measure, &invalid, window, app)
                    .is_none()
            );
            let expected_measured = notes
                .iter()
                .map(|(key, note)| {
                    (
                        *key,
                        measured_banner_height_with_images(
                            note,
                            snapshot.banner(admission, *key, note),
                            window,
                            app,
                        ),
                    )
                })
                .collect::<Vec<_>>();
            let expected = layout(
                Some(admission),
                output.width,
                output.height,
                &expected_measured,
            )
            .unwrap();
            let (width, height, content) = assets
                .measure_banners(&c, measure, &notes, window, app)
                .unwrap();
            assert_eq!((width, height), (expected.width, expected.height));
            assert_eq!(content, Content::Banners(vec![notes[0].0, notes[1].0]));
            assert!(
                assets
                    .measure_banners(&c, measure, &notes, window, app)
                    .is_none()
            );
            let frame = c
                .prepare(admission, 1, output, width, height, content)
                .unwrap();
            assert!(assets.bind_prepared(&c, measure, frame.clone(), app));
            let lease = assets
                .bind_view(&c, owner, &frame, window.window_handle().window_id())
                .unwrap();
            assert!(std::ptr::eq(
                assets.prepared_snapshot(&c, lease).unwrap(),
                snapshot.as_ref()
            ));
            assert_eq!(assets.prepared_stack(&c, lease), Some(&expected));
            assert!(assets.configured_stack(&c, lease).is_none());
            assert!(!assets.observe_presented(&c, lease, app));
            // Synthetic lifecycle receipt only, never generated by the registry.
            assert!(c.presented(frame.clone()));
            assert!(assets.observe_presented(&c, lease, app));
            assert_eq!(assets.configured_stack(&c, lease), Some(&expected));
            assert!(assets.prepared_stack(&c, lease).is_none());
            assert!(c.withdraw(frame.pin));
            assert!(assets.configured_stack(&c, lease).is_none());
            assert!(assets.release_view(&c, lease, app));
            assert!(assets.is_drained());
        });
    }

    #[test]
    fn unbound_release_only_after_controller_revokes() {
        let (mut c, o, _) = setup();
        let mut r = R::default();
        let (p, _) = r
            .begin(&c, o, Role::Banners, snapshot(&c, 1, &[9]))
            .unwrap();
        assert!(r.record_layout(&c, p, 360, 200, content(1)));
        let f = c
            .prepare(
                c.admission().unwrap(),
                1,
                c.selected_output().unwrap(),
                360,
                200,
                content(1),
            )
            .unwrap();
        assert!(r.bind_prepared(&c, p, f.clone()));
        assert!(r.release_unbound(o, &f).is_none());
        assert!(c.withdraw(f.pin));
        r.reconcile(&c);
        assert_eq!(r.release_unbound(o, &f), Some(vec![9]));
        assert_eq!(r.count(), 0);
    }
}

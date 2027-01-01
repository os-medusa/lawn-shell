// SPDX-License-Identifier: GPL-3.0-only
//! Disposable hosted test only: stock Toolkit anchored popup + opt-in native
//! frame feedback, on one isolated headless output. No Shell role or authority.
use gpui::{
    AnyWindowHandle, App, AsyncApp, Bounds, Context, DisplayId, FramePresentation,
    FramePresentationOutcome, PresentationSurface, QuitMode, Render, Window,
    WindowBounds, WindowHandle, WindowId, WindowKind, WindowOptions, div,
    layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions},
    point, prelude::*, px, rgb, size,
};
use lawn_toolkit::ui::{
    geometry::RectF,
    platform_window::{PopupAnchor, PopupPlacement},
};
use std::{cell::Cell, rc::Rc};

type Result<T> = std::result::Result<T, String>;
const MAX_DRAWS: u64 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind { Parent, Popup }
impl Kind {
    fn name(self) -> &'static str {
        match self { Self::Parent => "parent", Self::Popup => "popup" }
    }
    fn dimensions(self) -> (f32, f32) {
        match self { Self::Parent => (96., 96.), Self::Popup => (48., 32.) }
    }
}
fn selected(cx: &App) -> Result<DisplayId> {
    let displays = cx.displays();
    let [d] = displays.as_slice() else { return Err("not exactly one display".into()); };
    if d.bounds() != Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.))) {
        return Err("unexpected selected display bounds".into());
    }
    Ok(d.id())
}
struct Registration {
    native: (WindowId, PresentationSurface),
    receipt: FramePresentation,
    held: Option<FramePresentation>,
}
struct Probe {
    pair: u64,
    kind: Kind,
    requested: u64,
    registered: u64,
    native: Option<(WindowId, PresentationSurface)>,
    reports: async_channel::Sender<Result<Registration>>,
}
impl Probe {
    fn sample(&self, w: &Window) -> Option<(WindowId, PresentationSurface)> {
        let current = (w.window_handle().window_id(), w.presentation_surface()?);
        if self.native.as_ref().is_some_and(|old| old != &current) {
            return None;
        }
        Some(current)
    }
}
impl Render for Probe {
    fn render(&mut self, w: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if self.registered != self.requested {
            self.registered = self.requested;
            let result = (|| {
                let native = self.sample(w).ok_or("missing or replaced native surface")?;
                self.native = Some(native.clone());
                eprintln!("POP-REGISTER pair={} kind={} draw={}", self.pair, self.kind.name(), self.requested);
                let receipt = w.frame_presentation().map_err(|err| format!("native receipt: {err:?}"))?;
                // A second observer of the *same authored scene*. Only the
                // first is consumed while this actual native child is live.
                let held = if self.pair == 1 && self.kind == Kind::Popup {
                    Some(w.frame_presentation().map_err(|err| format!("held receipt: {err:?}"))?)
                } else {
                    None
                };
                if receipt.surface() != &native.1
                    || held.as_ref().is_some_and(|other| other.surface() != &native.1)
                {
                    return Err("receipt does not name this native surface".into());
                }
                Ok(Registration { native, receipt, held })
            })();
            let _ = self.reports.try_send(result);
        }
        div().size_full().bg(rgb(if self.requested % 2 == 0 { 0x113366 } else { 0x442200 }))
    }
}
struct Presented {
    handle: WindowHandle<Probe>,
    native: (WindowId, PresentationSurface),
    draw: u64,
    held: Option<FramePresentation>,
}
async fn open_presented(
    cx: &mut AsyncApp, display: DisplayId, pair: u64, parent: Option<AnyWindowHandle>,
) -> Result<Presented> {
    let kind = if parent.is_some() { Kind::Popup } else { Kind::Parent };
    let native_kind = match parent {
        Some(parent) => PopupPlacement {
            anchor_rect: RectF { x: 12., y: 12., width: 16., height: 16. },
            anchor: PopupAnchor::BottomLeft,
            gravity: PopupAnchor::BottomRight,
            ..Default::default()
        }.native(parent, false),
        None => WindowKind::LayerShell(LayerShellOptions {
            namespace: "lawn-shell-popup-parent-fixture".into(),
            layer: Layer::Top, anchor: Anchor::TOP | Anchor::LEFT,
            exclusive_zone: Some(px(0.)), exclusive_edge: None, margin: None,
            keyboard_interactivity: KeyboardInteractivity::None,
        }),
    };
    let (width, height) = kind.dimensions();
    let (reports, receiver) = async_channel::bounded(1);
    eprintln!("POP-OPEN pair={pair} kind={}", kind.name());
    let handle = cx.open_window(WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)), size(px(width), px(height)),
        ))),
        titlebar: None, focus: false, show: true, display_id: Some(display),
        kind: native_kind, is_movable: false, is_resizable: false,
        is_minimizable: false, ..Default::default()
    }, move |w, cx| {
        w.set_input_region(Some(&[]));
        cx.new(|_| Probe { pair, kind, requested: 1, registered: 0, native: None, reports })
    }).await.map_err(|err| format!("open {kind:?}: {err:?}"))?;
    for draw in 1..=MAX_DRAWS {
        let Registration { native, receipt, held } = receiver.recv().await.map_err(|_| "missing registration")??;
        match receipt.await {
            FramePresentationOutcome::Presented { output } if output == Some(display) => {
                let current = handle.update(cx, |view, w, cx| {
                    view.requested == draw && view.registered == draw
                        && view.sample(w).as_ref() == Some(&native)
                        && selected(cx).ok() == Some(display)
                        && w.display(cx).is_some_and(|d| d.id() == display)
                        && w.scale_factor() == 1.0
                        && w.viewport_size() == size(px(width), px(height))
                        && w.bounds().size == size(px(width), px(height))
                }).map_err(|err| format!("current sample: {err:?}"))?;
                if !current { return Err("presented callback does not match current native viewport".into()); }
                eprintln!("POP-PRESENT pair={pair} kind={} draw={draw} output={output:?}", kind.name());
                if held.is_some() {
                    eprintln!("POP-HELD pair={pair} kind={} draw={draw} same_surface=true", kind.name());
                }
                return Ok(Presented { handle, native, draw, held });
            }
            terminal @ (FramePresentationOutcome::Cancelled | FramePresentationOutcome::Discarded) => {
                let reauthored = handle.update(cx, |view, w, cx| {
                    if draw >= MAX_DRAWS || view.requested != draw || view.registered != draw
                        || view.sample(w).as_ref() != Some(&native) {
                        return false;
                    }
                    view.requested += 1;
                    eprintln!("POP-REAUTHOR pair={pair} kind={} from={draw} to={} terminal={terminal:?}", kind.name(), view.requested);
                    cx.notify();
                    true
                }).map_err(|err| format!("reauthor: {err:?}"))?;
                if !reauthored { return Err("native feedback exhausted eight same-root draws".into()); }
            }
            other => return Err(format!("wrong or missing actual presentation output: {other:?}")),
        }
    }
    Err("missing positive native receipt".into())
}
fn close(cx: &mut AsyncApp, presented: &Presented) -> Result<()> {
    presented.handle.update(cx, |_, w, _| {
        w.set_input_region(Some(&[]));
        w.remove_window();
    }).map_err(|err| format!("close: {err:?}"))
}
async fn pair(cx: &mut AsyncApp, display: DisplayId, id: u64) -> Result<(Presented, Presented)> {
    let parent = open_presented(cx, display, id, None).await?;
    let parent_handle = parent.handle.update(cx, |_, w, _| w.window_handle())
        .map_err(|err| format!("current parent: {err:?}"))?;
    let popup = open_presented(cx, display, id, Some(parent_handle)).await?;
    if parent.native == popup.native || parent.native.1 == popup.native.1 {
        return Err("popup lacks its own native surface".into());
    }
    Ok((parent, popup))
}
async fn verify(cx: &mut AsyncApp) -> Result<()> {
    let display = cx.update(|cx| selected(cx))?;
    eprintln!("POP-SELECT output={:?} viewport=800x600", Some(display));
    let (old_parent, mut old_popup) = pair(cx, display, 1).await?;
    // Controlled teardown: explicitly close popup before its parent. This
    // does not claim host/compositor automatic parent-to-child retirement.
    close(cx, &old_popup)?;
    close(cx, &old_parent)?;
    eprintln!("POP-RETIRE pair=1 child-first=true");
    // The independent observer already proved positive wire feedback for this
    // authored draw. Do not poll the held observer until the actual child and
    // parent have been removed. Surface lifetime, not completed success,
    // determines whether that still-unconsumed receipt can be accepted.
    let held = old_popup.held.take().ok_or("missing unconsumed child receipt")?;
    if held.surface() != &old_popup.native.1
        || held.await != FramePresentationOutcome::Cancelled
    {
        return Err("retired child returned an unconsumed non-cancelled receipt".into());
    }
    eprintln!("POP-HELD-TERMINAL pair=1 kind=popup draw={} outcome=Cancelled", old_popup.draw);
    let (new_parent, new_popup) = pair(cx, display, 2).await?;
    if old_parent.native.1 == new_parent.native.1 || old_popup.native.1 == new_popup.native.1
        || old_parent.handle.update(cx, |_, _, _| ()).is_ok()
        || old_popup.handle.update(cx, |_, _, _| ()).is_ok()
        || new_parent.handle.update(cx, |view, w, _| view.sample(w)).ok().flatten().as_ref() != Some(&new_parent.native)
        || new_popup.handle.update(cx, |view, w, _| view.sample(w)).ok().flatten().as_ref() != Some(&new_popup.native)
    {
        return Err("retired native pair rebound or successor not current".into());
    }
    eprintln!("POP-STALE old=1 successor=2 old-handles-invalid=true");
    close(cx, &new_popup)?;
    close(cx, &new_parent)?;
    eprintln!("POP-RETIRE pair=2 child-first=true");
    eprintln!("PASS POPUP-OWN-FEEDBACK controlled-child-first single-output noninteractive");
    Ok(())
}
pub(crate) fn run() {
    let passed = Rc::new(Cell::new(false));
    let result = passed.clone();
    gpui_platform::application().with_quit_mode(QuitMode::Explicit).run(move |cx| {
        cx.spawn(async move |cx| {
            match verify(cx).await {
                Ok(()) => result.set(true),
                Err(err) => eprintln!("popup fixture: {err}"),
            }
            cx.update(|cx| cx.quit());
        }).detach();
    });
    assert!(passed.get(), "native popup fixture failed");
}

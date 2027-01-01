// SPDX-License-Identifier: GPL-3.0-only
//! Disposable, ordinary Wayland content-only qualification of the real
//! passive panel clock. This never opens a production Panel role, reserves
//! workarea, requests input, or proves visibility of an individual widget.
use crate::panel::{
    clock::{ClockPreferences, ClockPresentation},
    model::HEIGHT,
    view::passive_clock_strip,
};
use gpui::{
    App, AsyncApp, Bounds, Context, DisplayId, PresentationSurface, Render, Window, WindowBounds,
    WindowHandle, WindowId, WindowKind, WindowOptions, div,
    layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions},
    point,
    prelude::*,
    px, size,
};
use jiff::civil::datetime;
use lawn_toolkit::{
    base::locale::Locale,
    ui::frame_presentation::{FrameObservation, FramePresentationOutcome, track_frame},
};
use std::{cell::Cell, future::Future, pin::Pin, rc::Rc};

type Result<T> = std::result::Result<T, String>;
type Receipt = FrameObservation<ClockPin>;
type ReceiptFuture = Pin<Box<dyn Future<Output = Receipt>>>;
const WIDTH: f32 = 800.;
const DISPLAY_HEIGHT: f32 = 600.;
const MAX_ATTEMPTS: u8 = 8;

/// Test-only numeric display and geometry observation. The independent wire
/// checker also confirms the selected wl_output; this is not a live output
/// incarnation or authenticated session association.
fn single_display(cx: &App) -> Result<DisplayId> {
    let displays = cx.displays();
    let [display] = displays.as_slice() else {
        return Err("clock fixture requires exactly one display".into());
    };
    if display.bounds() != Bounds::new(point(px(0.), px(0.)), size(px(WIDTH), px(DISPLAY_HEIGHT))) {
        return Err("unexpected private clock display bounds".into());
    }
    Ok(display.id())
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ClockPin {
    phase: u8,
    attempt: u8,
    label: String,
}

struct Registration {
    pin: ClockPin,
    receipt: ReceiptFuture,
    held: ReceiptFuture,
}

struct Probe {
    clock: ClockPresentation,
    locale: Locale,
    selected: DisplayId,
    reports: async_channel::Sender<Result<Registration>>,
    phase: u8,
    attempt: u8,
    registered: Option<(u8, u8)>,
    native: Option<(WindowId, PresentationSurface)>,
}

impl Probe {
    fn sample(&self, w: &Window, cx: &App) -> Option<ClockPin> {
        let label = self.clock.text()?.to_owned();
        let actual = (w.window_handle().window_id(), w.presentation_surface()?);
        let geometry = size(px(WIDTH), px(HEIGHT as f32));
        if self.native.as_ref().is_some_and(|native| native != &actual)
            || single_display(cx).ok() != Some(self.selected)
            || w.display(cx)
                .is_none_or(|display| display.id() != self.selected)
            || w.scale_factor() != 1.
            || w.viewport_size() != geometry
            || w.bounds().size != geometry
        {
            return None;
        }
        Some(ClockPin {
            phase: self.phase,
            attempt: self.attempt,
            label,
        })
    }

    fn register(&mut self, w: &mut Window, cx: &App) -> Result<Registration> {
        let pin = self
            .sample(w, cx)
            .ok_or("clock root geometry/output unavailable")?;
        if self.native.is_none() {
            self.native = Some((
                w.window_handle().window_id(),
                w.presentation_surface()
                    .ok_or("clock native root unavailable")?,
            ));
        }
        eprintln!(
            "SHELL-CLOCK-REGISTER phase={} attempt={} text={}",
            pin.phase, pin.attempt, pin.label
        );
        let receipt = track_frame(w, pin.clone(), Some(self.selected))
            .map_err(|e| format!("clock track_frame: {e:?}"))?;
        // An independent observation of the same draw, retained across local
        // retirement below. Neither receipt authorizes an action.
        let held = track_frame(w, pin.clone(), Some(self.selected))
            .map_err(|e| format!("clock held track_frame: {e:?}"))?;
        Ok(Registration {
            pin,
            receipt: Box::pin(receipt),
            held: Box::pin(held),
        })
    }

    fn consume(&self, w: &Window, cx: &App, receipt: Receipt) -> Option<FramePresentationOutcome> {
        let current = self.sample(w, cx)?;
        receipt.for_current(w, &current)
    }
}

impl Render for Probe {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Register only for the actual live clock view authored in this draw.
        if let Some(strip) = passive_clock_strip(&self.clock, w, cx) {
            if self.registered != Some((self.phase, self.attempt)) {
                self.registered = Some((self.phase, self.attempt));
                let registration = self.register(w, cx);
                let _ = self.reports.try_send(registration);
            }
            strip
        } else {
            div()
        }
    }
}

async fn presented(
    cx: &mut AsyncApp,
    handle: WindowHandle<Probe>,
    reports: &async_channel::Receiver<Result<Registration>>,
    phase: u8,
    label: &str,
) -> Result<Receipt> {
    for attempt in 1..=MAX_ATTEMPTS {
        let Registration { pin, receipt, held } = reports
            .recv()
            .await
            .map_err(|_| "clock registration channel closed")??;
        if pin.phase != phase || pin.attempt != attempt || pin.label != label {
            return Err("unexpected clock registration pin".into());
        }
        let observation = receipt.await;
        let held = held.await;
        let accepted = handle.update(cx, |probe, w, cx| -> Result<bool> {
            if probe.sample(w, cx).as_ref() != Some(&pin) {
                return Err("stale clock root or content pin".into());
            }
            match probe.consume(w, cx, observation) {
                Some(FramePresentationOutcome::Presented { output })
                    if output == Some(probe.selected) =>
                {
                    eprintln!(
                        "SHELL-CLOCK-PRESENTED phase={phase} attempt={attempt} text={label} output={output:?}"
                    );
                    Ok(true)
                }
                Some(terminal @ (FramePresentationOutcome::Cancelled | FramePresentationOutcome::Discarded))
                    if attempt < MAX_ATTEMPTS =>
                {
                    // Configure can supersede the first draw. Each retry
                    // gets a fresh receipt on the same live root/content.
                    probe.attempt += 1;
                    eprintln!(
                        "SHELL-CLOCK-RETRY phase={phase} from={attempt} to={} terminal={terminal:?}",
                        probe.attempt
                    );
                    cx.notify();
                    Ok(false)
                }
                other => Err(format!("clock receipt unexpected: {other:?}")),
            }
        }).map_err(|err| format!("clock current update: {err:?}"))??;
        if accepted {
            return Ok(held);
        }
    }
    Err("no current clock receipt in eight attempts".into())
}

async fn verify(cx: &mut AsyncApp) -> Result<()> {
    let selected = cx.update(|cx| single_display(cx))?;
    eprintln!(
        "SHELL-CLOCK-SELECTED output={:?} viewport=800x600",
        Some(selected)
    );
    let (sender, receiver) = async_channel::bounded(1);
    let handle = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(WIDTH), px(HEIGHT as f32)),
                ))),
                titlebar: None,
                focus: false,
                show: true,
                display_id: Some(selected),
                kind: WindowKind::LayerShell(LayerShellOptions {
                    namespace: "lawn-shell-passive-clock-fixture".into(),
                    // Below ordinary applications; this harness has no incumbent
                    // Panel or user session. Not the production Panel options.
                    layer: Layer::Bottom,
                    anchor: Anchor::TOP | Anchor::LEFT | Anchor::RIGHT,
                    exclusive_zone: Some(px(0.)),
                    exclusive_edge: None,
                    margin: None,
                    keyboard_interactivity: KeyboardInteractivity::None,
                }),
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                ..Default::default()
            },
            move |w, cx| {
                // GPUI's open_window authors the first scene before returning.
                w.set_input_region(Some(&[]));
                let locale = Locale::new("en_US");
                let clock = ClockPresentation::new(
                    ClockPreferences {
                        twenty_four_hour: true,
                        show_date: false,
                        show_seconds: false,
                    },
                    datetime(2024, 2, 29, 12, 34, 0, 0),
                    &locale,
                );
                cx.new(|_| Probe {
                    clock,
                    locale,
                    selected,
                    reports: sender,
                    phase: 1,
                    attempt: 1,
                    registered: None,
                    native: None,
                })
            },
        )
        .await
        .map_err(|e| format!("open passive clock: {e:?}"))?;
    let first = presented(cx, handle, &receiver, 1, "12:34").await?;
    drop(first);
    handle
        .update(cx, |probe, w, cx| -> Result<()> {
            if probe.sample(w, cx).is_none()
                || probe.clock.observe(
                    datetime(2024, 2, 29, 12, 34, 59, 999_000_000),
                    &probe.locale,
                )
                || probe.clock.text() != Some("12:34")
            {
                return Err("same-minute clock changed".into());
            }
            // No notify for the same-minute observation.
            eprintln!("SHELL-CLOCK-UNCHANGED phase=1 text=12:34");
            if !probe
                .clock
                .observe(datetime(2024, 2, 29, 12, 35, 0, 0), &probe.locale)
                || probe.clock.text() != Some("12:35")
            {
                return Err("new-minute clock did not change".into());
            }
            probe.phase = 2;
            probe.attempt = 1;
            eprintln!("SHELL-CLOCK-CHANGED phase=2 text=12:35");
            cx.notify();
            Ok(())
        })
        .map_err(|e| format!("update passive clock: {e:?}"))??;
    let late = presented(cx, handle, &receiver, 2, "12:35").await?;
    handle.update(cx, |probe, w, cx| -> Result<()> {
        if !probe.clock.retire()
            || probe.clock.retire()
            || probe.clock.observe(datetime(2024, 2, 29, 12, 36, 0, 0), &probe.locale)
            || probe.clock.text().is_some()
            || probe.consume(w, cx, late).is_some()
        {
            return Err("retired clock did not ignore late observations".into());
        }
        eprintln!("SHELL-CLOCK-RETIRED phase=2 late_observation_ignored=true held_receipt_ignored=true");
        w.set_input_region(Some(&[]));
        w.remove_window();
        Ok(())
    }).map_err(|e| format!("retire passive clock: {e:?}"))??;
    eprintln!("PASS SHELL-PASSIVE-CLOCK content-only changed-minute retired no-actions");
    Ok(())
}

pub fn run(socket: &std::path::Path) -> std::result::Result<(), &'static str> {
    let passed = Rc::new(Cell::new(false));
    let result = passed.clone();
    crate::shell_app::run_private_diagnostic_host(socket, move |cx| {
        if cx
            .try_global::<crate::shell_modules::ShellModules>()
            .is_none()
        {
            cx.quit();
            return;
        }
        eprintln!("SHELL-CLOCK-HOST installed=true");
        cx.spawn(async move |cx| {
            match verify(cx).await {
                Ok(()) => result.set(true),
                Err(error) => eprintln!("passive clock fixture: {error}"),
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    })?;
    if passed.get() {
        Ok(())
    } else {
        Err("native passive clock smoke did not pass")
    }
}

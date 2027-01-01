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
#[cfg(feature = "isolated-output-smoke")]
use lawn_toolkit::ui::native_output::OutputInventory;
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

#[derive(Clone, Copy)]
enum Mode {
    Legacy,
    #[cfg(feature = "isolated-output-smoke")]
    ExactOutput,
}

#[derive(Clone)]
enum ClockTarget {
    Legacy(DisplayId),
    #[cfg(feature = "isolated-output-smoke")]
    Exact {
        inventory: Rc<OutputInventory>,
        resource: u64,
        name: String,
        display: DisplayId,
    },
}

impl ClockTarget {
    fn display(&self) -> DisplayId {
        match self {
            Self::Legacy(display) => *display,
            #[cfg(feature = "isolated-output-smoke")]
            Self::Exact { display, .. } => *display,
        }
    }

    fn options_display(&self) -> Option<DisplayId> {
        match self {
            Self::Legacy(display) => Some(*display),
            #[cfg(feature = "isolated-output-smoke")]
            Self::Exact { .. } => None,
        }
    }

    fn is_current(&self, cx: &App) -> bool {
        match self {
            Self::Legacy(display) => single_display(cx).ok() == Some(*display),
            #[cfg(feature = "isolated-output-smoke")]
            Self::Exact {
                inventory,
                resource,
                name,
                display,
            } => {
                // Keep the same live barrier observation, not a fresh snapshot
                // sampled in place of the one that selected this role.
                cx.wayland_output_revision().as_ref() == Some(inventory.revision())
                    && inventory.rows().is_some_and(|rows| {
                        rows.len() == 2
                            && rows.iter().all(|row| row.target.is_live())
                            && rows.iter().any(|row| {
                                row.target.id() == *resource
                                    && row.name == *name
                                    && row.display_id == *display
                            })
                    })
            }
        }
    }

    #[cfg(feature = "isolated-output-smoke")]
    fn exact_fixture(cx: &App, inventory: OutputInventory) -> Result<Self> {
        // Wayland does not designate a primary display. These are two
        // disposable fixture names, ordered by their numeric headless ordinal.
        let ordinal = |name: &str| -> Option<u32> {
            let suffix = name.strip_prefix("HEADLESS-")?;
            let n = suffix.parse::<u32>().ok()?;
            (n > 0 && n.to_string() == suffix).then_some(n)
        };
        let rows = inventory.rows().ok_or("stale Wayland inventory")?;
        let [first, second] = rows else {
            return Err("output fixture requires exactly two live named outputs".into());
        };
        if cx.wayland_output_revision().as_ref() != Some(inventory.revision())
            || first.display_id == second.display_id
            || first.target.id() == second.target.id()
            || first.name == second.name
            || rows
                .iter()
                .any(|row| !row.target.is_live() || row.target.id() == 0)
        {
            return Err("unexpected or stale private headless output inventory".into());
        }
        let first_ordinal = ordinal(&first.name).ok_or("invalid first fixture name")?;
        let second_ordinal = ordinal(&second.name).ok_or("invalid second fixture name")?;
        let (control, row) = if first_ordinal < second_ordinal {
            (first, second)
        } else if second_ordinal < first_ordinal {
            (second, first)
        } else {
            return Err("ambiguous fixture output names".into());
        };
        let display = row.display_id;
        let resource = row.target.id();
        let name = row.name.clone();
        let displays = cx.displays();
        let control_bounds = displays
            .iter()
            .find(|d| d.id() == control.display_id)
            .ok_or("control fixture bounds unavailable")?
            .bounds();
        let selected_bounds = displays
            .iter()
            .find(|d| d.id() == display)
            .ok_or("selected fixture bounds unavailable")?
            .bounds();
        let expected = size(px(WIDTH), px(DISPLAY_HEIGHT));
        // GPUI currently derives these bounds from legacy wl_output data,
        // whose x/y may be placeholders on virtual outputs. The private
        // runner separately requires distinct XDG logical rectangles before
        // and after each lifetime, matched to the exact global/name rows by
        // the wire checker. Keep the size/target/receipt checks here.
        if control_bounds.size != expected || selected_bounds.size != expected {
            return Err("unexpected private two-output display bounds".into());
        }
        eprintln!(
            "SHELL-CLOCK-INVENTORY rows=2 name={name} resource={resource} revision={} selected={display:?} control={}",
            inventory.revision().id(),
            control.name
        );
        Ok(Self::Exact {
            inventory: Rc::new(inventory),
            resource,
            name,
            display,
        })
    }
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
    target: ClockTarget,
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
            || !self.target.is_current(cx)
            || w.display(cx)
                .is_none_or(|display| display.id() != self.target.display())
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
        let receipt = track_frame(w, pin.clone(), Some(self.target.display()))
            .map_err(|e| format!("clock track_frame: {e:?}"))?;
        // An independent observation of the same draw, retained across local
        // retirement below. Neither receipt authorizes an action.
        let held = track_frame(w, pin.clone(), Some(self.target.display()))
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
                    if output == Some(probe.target.display()) =>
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

async fn verify(cx: &mut AsyncApp, mode: Mode) -> Result<()> {
    let target = match mode {
        Mode::Legacy => ClockTarget::Legacy(cx.update(|cx| single_display(cx))?),
        #[cfg(feature = "isolated-output-smoke")]
        Mode::ExactOutput => {
            // This is a disposable output-only witness, NOT a G1/G2 mapping.
            // The private host deliberately has no Lawn DisplayConfig1 bus.
            eprintln!("SHELL-CLOCK-INVENTORY-BEGIN output-only no-G1-G2");
            let inventory = cx
                .update(|cx| OutputInventory::after_geometry_read(cx))
                .await
                .map_err(|e| format!("native output barrier: {e:?}"))?;
            cx.update(|cx| ClockTarget::exact_fixture(cx, inventory))?
        }
    };
    eprintln!(
        "SHELL-CLOCK-SELECTED output={:?} viewport=800x600",
        Some(target.display())
    );
    let (sender, receiver) = async_channel::bounded(1);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(WIDTH), px(HEIGHT as f32)),
        ))),
        titlebar: None,
        focus: false,
        show: true,
        display_id: target.options_display(),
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
    };
    let probe_target = target.clone();
    let build = move |w: &mut Window, cx: &mut App| {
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
            target: probe_target,
            reports: sender,
            phase: 1,
            attempt: 1,
            registered: None,
            native: None,
        })
    };
    let handle = match &target {
        ClockTarget::Legacy(_) => cx.open_window(options, build).await,
        #[cfg(feature = "isolated-output-smoke")]
        ClockTarget::Exact {
            inventory,
            resource,
            ..
        } => {
            cx.update(|cx| inventory.open_layer_window(cx, *resource, options, build))
                .await
        }
    }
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
    run_mode(socket, Mode::Legacy)
}

#[cfg(feature = "isolated-output-smoke")]
pub fn run_exact_output(socket: &std::path::Path) -> std::result::Result<(), &'static str> {
    run_mode(socket, Mode::ExactOutput)
}

fn run_mode(socket: &std::path::Path, mode: Mode) -> std::result::Result<(), &'static str> {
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
            match verify(cx, mode).await {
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

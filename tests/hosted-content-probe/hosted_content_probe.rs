// SPDX-License-Identifier: GPL-3.0-only
//! DISPOSABLE HOSTED TEST ONLY. The Controller's owner/session/configure
//! are synthetic fixture values, never authenticated Lawn host facts.
//! Native GPUI content feedback, native window/surface identity and the
//! selected single display are real. No services, UI data, focus or actions.
use super::{
    admission::{Content, Controller, Output, Owner, Role, SessionStamp, SessionStatus},
    content_gate::{ConfigureContent, ContentTicket, Outcome},
    native_frame_presentation::{NativeContentGate, observe_root, track_root},
};
use gpui::{
    App, AsyncApp, Bounds, Context, DisplayId, FramePresentation, FramePresentationOutcome,
    GraphicalEnvironment, PresentationSurface, Render, Window, WindowBounds, WindowHandle,
    WindowId, WindowKind, WindowOptions, div,
    layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions},
    point,
    prelude::*,
    px, rgb, size,
};
use lawn_toolkit::ui::frame_presentation::FrameObservation;
use std::{
    cell::{Cell, RefCell},
    future::Future,
    pin::Pin,
    rc::Rc,
};

type Failure = String;
type Result<T> = std::result::Result<T, Failure>;
type Ticket = ContentTicket<WindowId, PresentationSurface>;
type Completion = (Ticket, FrameObservation<Ticket>);
type CompletionFuture = Pin<Box<dyn Future<Output = Completion>>>;
const SIDE: u32 = 96;
const MAX_ATTEMPTS: usize = 8;
const HISTORY: u64 = 1;

struct FixtureHost {
    controller: Controller,
    gate: NativeContentGate,
    owner: Owner,
    next_surface: u64,
    output: Output,
}

// App::displays and PlatformDisplay::bounds are real current platform observations.
// The harness additionally checks the single native wl_output resource and
// sync_output on the actual wire; never choose a display using the receipt.
fn single_display(cx: &App) -> Result<Output> {
    let displays = cx.displays();
    let [display] = displays.as_slice() else {
        return Err(format!(
            "expected exactly one actual display, got {}",
            displays.len()
        ));
    };
    let bounds = display.bounds();
    if bounds.origin != point(px(0.), px(0.)) || bounds.size != size(px(800.), px(600.)) {
        return Err(format!("unexpected headless display bounds: {bounds:?}"));
    }
    Ok(Output {
        identity: 1, // synthetic local identity, not a Lawn native output ID
        display: u64::from(display.id()),
        x: 0,
        y: 0,
        width: 800,
        height: 600,
        // fixed synthetic headless config; verified by the wire and window scale
        scale_milli: 1000,
        transform: 0,
    })
}

fn fixture_host(output: Output) -> Result<FixtureHost> {
    let mut controller = Controller::default();
    let owner = controller
        .attach_authenticated_owner()
        .ok_or("fixture owner exhausted")?;
    let session = SessionStamp {
        generation: 1,
        revision: 1,
    };
    if !controller.observe_session(owner, session, SessionStatus::ActiveUnlocked)
        || !controller.observe_output(owner, session, 1, Some(output))
    {
        return Err("failed to initialize synthetic fixture facts".into());
    }
    Ok(FixtureHost {
        controller,
        gate: NativeContentGate::default(),
        owner,
        next_surface: 0,
        output,
    })
}

struct Registration {
    witness: FramePresentation,
    completion: CompletionFuture,
}
struct Probe {
    host: Rc<RefCell<FixtureHost>>,
    reports: async_channel::Sender<Result<Registration>>,
    surface: u64,
    requested: u64,
    registered: u64,
    native: Option<(WindowId, PresentationSurface)>,
}

impl Probe {
    // Sample again in the actual window update, NOT from the captured ticket.
    // GPUI provides current root viewport/platform bounds and display. It does
    // not expose a verified native configure serial. surface/epoch below are
    // fixture generation only; exact wire configure+buffer acknowledgement is
    // checked externally. No actual notification rows are projected.
    fn sample(&self, w: &Window, cx: &App) -> Option<ConfigureContent> {
        let output = single_display(cx).ok()?;
        if output != self.host.borrow().output
            || w.display(cx)
                .is_none_or(|d| u64::from(d.id()) != output.display)
            || w.presentation_surface().is_none()
            || self.native.as_ref().is_some_and(|(id, native)| {
                *id != w.window_handle().window_id()
                    || w.presentation_surface().as_ref() != Some(native)
            })
            || w.scale_factor() != 1.0
            || w.viewport_size() != size(px(SIDE as f32), px(SIDE as f32))
            || w.bounds().size != size(px(SIDE as f32), px(SIDE as f32))
        {
            return None;
        }
        Some(ConfigureContent {
            epoch: self.requested,
            surface: self.surface,
            role: Role::Centre,
            output,
            width: SIDE,
            height: SIDE,
            content: Content::Centre {
                history_generation: HISTORY,
                rows: vec![],
            },
        })
    }

    fn register(&mut self, w: &mut Window, cx: &App) -> Result<Registration> {
        let configure = self
            .sample(w, cx)
            .ok_or("root viewport/display not current")?;
        let native = w.presentation_surface().ok_or("native root unavailable")?;
        let id = w.window_handle().window_id();
        if self.native.is_none() {
            self.native = Some((id, native));
        }
        eprintln!(
            "SHELL-FIXTURE-REGISTER attempt={} render={} expected={:?}",
            self.surface,
            self.requested,
            Some(DisplayId::new(configure.output.display))
        );
        let mut host = self.host.borrow_mut();
        let FixtureHost {
            controller,
            gate,
            owner,
            ..
        } = &mut *host;
        let admission = controller
            .admission()
            .ok_or("synthetic admission missing")?;
        let frame = controller
            .prepare(
                admission,
                configure.surface,
                configure.output,
                configure.width,
                configure.height,
                configure.content.clone(),
            )
            .ok_or("fixture frame unavailable")?;
        let completion = match track_root(gate, controller, *owner, &frame, w, configure) {
            Ok(value) => value,
            Err(err) => {
                controller.withdraw(frame.pin);
                let _ = gate.reconcile(controller);
                return Err(format!("track_root: {err:?}"));
            }
        };
        // Independent raw observer of the same real native root draw, solely
        // to show the held old attempt was presented before retirement.
        let witness = match w.frame_presentation() {
            Ok(value) => value,
            Err(err) => {
                controller.withdraw(frame.pin);
                let _ = gate.reconcile(controller);
                return Err(format!("raw witness: {err:?}"));
            }
        };
        Ok(Registration {
            witness,
            completion: Box::pin(completion),
        })
    }

    fn consume(&self, w: &Window, cx: &App, completed: Completion) -> Outcome {
        let configure = self.sample(w, cx);
        let mut host = self.host.borrow_mut();
        let FixtureHost {
            controller, gate, ..
        } = &mut *host;
        observe_root(gate, controller, w, configure.as_ref(), completed)
    }

    // A rejected feedback result retires only its exact frame, not the
    // still-live native window. GPUI configure may supersede the first
    // authored scene just after open_window. Reauthor different content
    // on that same current root; never reuse an old receipt or surface.
    fn reauthor(
        &mut self,
        w: &Window,
        cx: &mut Context<Self>,
        render: u64,
        terminal: &str,
    ) -> bool {
        if self.requested != render
            || self.registered != render
            || render >= MAX_ATTEMPTS as u64
            || self.sample(w, cx).is_none()
        {
            return false;
        }
        self.requested += 1;
        eprintln!(
            "SHELL-FIXTURE-REAUTHOR attempt={} from={render} to={} terminal={terminal}",
            self.surface, self.requested
        );
        cx.notify();
        true
    }

    fn retire_rejected(&self, w: &Window, cx: &App, completed: Completion) -> bool {
        let frame = completed.0.frame().clone();
        if self.consume(w, cx, completed) != Outcome::RetireExact {
            return false;
        }
        let host = self.host.borrow();
        !host.controller.is_prepared(host.owner, &frame)
            && !host.controller.is_current(host.owner, &frame)
            && !host.controller.centre_current(frame.pin, HISTORY)
    }

    fn check_content_only(&self, w: &Window, cx: &App, ticket: &Ticket) -> bool {
        let Some(configure) = self.sample(w, cx) else {
            return false;
        };
        let Some(native) = w.presentation_surface() else {
            return false;
        };
        let id = w.window_handle().window_id();
        let host = self.host.borrow();
        let frame = ticket.frame();
        host.gate
            .content_current(&host.controller, ticket, &id, &native, &configure)
            && host.controller.is_prepared(host.owner, frame)
            && !host.controller.is_current(host.owner, frame)
            && !host.controller.centre_current(frame.pin, HISTORY)
            && !host.controller.centre_row_visible(frame.pin, HISTORY, 0)
    }

    fn check_pending(&self, w: &Window, cx: &App, ticket: &Ticket) -> bool {
        let Some(configure) = self.sample(w, cx) else {
            return false;
        };
        let Some(native) = w.presentation_surface() else {
            return false;
        };
        let id = w.window_handle().window_id();
        let host = self.host.borrow();
        host.gate
            .pending_ticket(&host.controller, Role::Centre, &id, &native, &configure)
            == Some(ticket)
            && host.controller.is_prepared(host.owner, ticket.frame())
            && !host.controller.is_current(host.owner, ticket.frame())
    }
}

impl Render for Probe {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.registered != self.requested {
            self.registered = self.requested;
            let registration = self.register(w, cx);
            // Exactly one registration per newly authored root draw.
            let _ = self.reports.try_send(registration);
        }
        // Change the actual rendered scene for each fresh request. No public
        // content or interactive elements.
        div()
            .size_full()
            .bg(rgb(if (self.surface + self.requested) % 2 == 0 {
                0x113366
            } else {
                0x442200
            }))
    }
}

struct Opened {
    surface: u64,
    render: u64,
    handle: WindowHandle<Probe>,
    completed: Completion,
}

async fn close(
    cx: &mut AsyncApp,
    host: &Rc<RefCell<FixtureHost>>,
    surface: u64,
    handle: WindowHandle<Probe>,
) -> Result<()> {
    handle
        .update(cx, |_, w, _| {
            w.set_input_region(Some(&[]));
            w.remove_window();
        })
        .map_err(|err| format!("close fixture window: {err:?}"))?;
    let mut host = host.borrow_mut();
    let FixtureHost {
        controller,
        gate,
        owner,
        ..
    } = &mut *host;
    // Local fixture retirement only. This is not GPU release/teardown evidence.
    controller.surface_lost(*owner, surface);
    let _ = gate.reconcile(controller);
    Ok(())
}

async fn open_presented(cx: &mut AsyncApp, host: &Rc<RefCell<FixtureHost>>) -> Result<Opened> {
    let (surface, selected) = {
        let mut state = host.borrow_mut();
        state.next_surface = state
            .next_surface
            .checked_add(1)
            .ok_or("fixture surface overflow")?;
        (state.next_surface, DisplayId::new(state.output.display))
    };
    eprintln!(
        "SHELL-FIXTURE-OPEN attempt={surface} expected={:?}",
        Some(selected)
    );
    let shared = host.clone();
    let (reports, receiver) = async_channel::bounded(1);
    let handle = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(SIDE as f32), px(SIDE as f32)),
                ))),
                titlebar: None,
                focus: false,
                show: true,
                display_id: Some(selected),
                kind: WindowKind::LayerShell(LayerShellOptions {
                    namespace: "lawn-shell-content-feedback-fixture".into(),
                    layer: Layer::Top,
                    anchor: Anchor::TOP | Anchor::LEFT,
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
                // GPUI performs first draw during open_window; disallow input first.
                w.set_input_region(Some(&[]));
                cx.new(|_| Probe {
                    host: shared,
                    reports,
                    surface,
                    requested: 1,
                    registered: 0,
                    native: None,
                })
            },
        )
        .await
        .map_err(|err| format!("open fixture layer: {err:?}"))?;
    for render in 1..=MAX_ATTEMPTS as u64 {
        let registration = receiver.recv().await.map_err(|_| "no root registration")?;
        let Registration {
            witness,
            completion,
        } = match registration {
            Ok(r) => r,
            Err(error) => {
                // An initial inapplicable current sample/registration is not
                // evidence to re-label requested geometry. Fail explicitly.
                close(cx, host, surface, handle).await?;
                return Err(format!("fixture registration {surface}/{render}: {error}"));
            }
        };
        let terminal = witness.await;
        let completed = completion.await;
        match terminal {
            FramePresentationOutcome::Presented { output } if output == Some(selected) => {
                eprintln!("SHELL-FIXTURE-WIRE attempt={surface} render={render} output={output:?}");
                return Ok(Opened {
                    surface,
                    render,
                    handle,
                    completed,
                });
            }
            FramePresentationOutcome::Cancelled | FramePresentationOutcome::Discarded => {
                let terminal_name = format!("{terminal:?}");
                let retry = handle
                    .update(cx, |view, w, cx| {
                        view.retire_rejected(w, cx, completed)
                            && view.reauthor(w, cx, render, &terminal_name)
                    })
                    .map_err(|err| format!("retire/re-author update: {err:?}"))?;
                if !retry {
                    close(cx, host, surface, handle).await?;
                    return Err(format!(
                        "no exact fresh authoring possible for {surface}/{render}: {terminal_name}"
                    ));
                }
            }
            other => {
                close(cx, host, surface, handle).await?;
                return Err(format!("actual native witness unexpected: {other:?}"));
            }
        }
    }
    close(cx, host, surface, handle).await?;
    Err("no exact current native feedback in eight new draws of the same live root".into())
}

async fn positive(cx: &mut AsyncApp, opened: Opened) -> Result<(u64, WindowHandle<Probe>)> {
    let Opened {
        surface,
        render,
        handle,
        completed,
    } = opened;
    let ticket = completed.0.clone();
    let passed = handle
        .update(cx, |view, w, cx| {
            view.consume(w, cx, completed) == Outcome::ContentOnly
                && view.check_content_only(w, cx, &ticket)
        })
        .map_err(|err| format!("positive current update: {err:?}"))?;
    if !passed {
        return Err("actual receipt did not yield content-only on current prepared frame".into());
    }
    eprintln!(
        "SHELL-FIXTURE-CONTENT-ONLY attempt={surface} render={render} prepared=true current=false actions=false"
    );
    Ok((surface, handle))
}

async fn verify(cx: &mut AsyncApp) -> Result<()> {
    let selected = cx.update(|cx| single_display(cx))?;
    eprintln!(
        "SHELL-FIXTURE-SELECTED output={:?} viewport=800x600",
        Some(DisplayId::new(selected.display))
    );
    let host = Rc::new(RefCell::new(fixture_host(selected)?));
    // Positive exact Shell bridge, no Controller::presented or UI action.
    let first = open_presented(cx, &host).await?;
    let (surface, handle) = positive(cx, first).await?;
    close(cx, &host, surface, handle).await?;

    // Hold actual old callback after independent real positive witness.
    let old = open_presented(cx, &host).await?;
    let old_surface = old.surface;
    let old_render = old.render;
    let old_native = old.completed.0.native().clone();
    close(cx, &host, old_surface, old.handle).await?;
    let successor = open_presented(cx, &host).await?;
    let successor_ticket = successor.completed.0.clone();
    if old_native == *successor_ticket.native() {
        return Err("native surface incarnation unexpectedly reused".into());
    }
    let ignored = successor
        .handle
        .update(cx, |view, w, cx| {
            view.check_pending(w, cx, &successor_ticket)
                && view.consume(w, cx, old.completed) == Outcome::Ignored
                && view.check_pending(w, cx, &successor_ticket)
        })
        .map_err(|err| format!("stale current update: {err:?}"))?;
    if !ignored {
        return Err("old native completion disturbed successor pending slot".into());
    }
    eprintln!(
        "SHELL-FIXTURE-STALE old={old_surface}/{old_render} successor={}/{} ignored=true successor_pending=true",
        successor.surface, successor.render
    );
    let (surface, handle) = positive(cx, successor).await?;
    close(cx, &host, surface, handle).await?;
    eprintln!("PASS SHELL-CONTENT-FEEDBACK synthetic-owner native-layer content-only no-actions");
    Ok(())
}

/// Opt-in diagnostic only. No real owner is created by this entry point.
pub fn run(socket: &std::path::Path) -> std::result::Result<(), &'static str> {
    let runtime =
        super::isolated_smoke_target::private_target(socket, |key| std::env::var_os(key))?;
    let environment = GraphicalEnvironment {
        wayland_display: Some(socket.as_os_str().to_owned()),
        xdg_runtime_dir: Some(runtime.into_os_string()),
        x11_display: None,
        current_desktop: None,
        activation_token: None,
    };
    let passed = Rc::new(Cell::new(false));
    let result = passed.clone();
    crate::shell_app::run_wayland_host(environment, move |cx| {
        let Some(modules) = cx.try_global::<crate::shell_modules::ShellModules>() else {
            cx.quit();
            return;
        };
        if modules.notification_admission().admission().is_some() {
            cx.quit();
            return;
        }
        eprintln!("SHELL-SMOKE-HOST installed=true notification_admission=false");
        cx.spawn(async move |cx| {
            match verify(cx).await {
                Ok(()) => result.set(true),
                Err(error) => eprintln!("Shell content fixture: {error}"),
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    })
    .map_err(|_| "could not run the isolated Wayland host")?;
    if passed.get() {
        Ok(())
    } else {
        Err("native content smoke did not pass")
    }
}

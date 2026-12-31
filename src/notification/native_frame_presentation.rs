// SPDX-License-Identifier: GPL-3.0-only
//! Optional GPUI Fast/Toolkit content-feedback seam. Disabled in ordinary
//! builds and intentionally unwired: no producer of trusted native
//! ConfigureContent/authority, no production Render/open call, no native
//! input/focus installation and no Controller::presented call.
use super::{
    admission::{Controller, Frame, Owner},
    content_gate::{
        BeginError, ConfigureContent, ContentGate, ContentTicket, NativeOutcome, Outcome,
    },
};
use gpui::{DisplayId, PresentationSurface, Window, WindowId};
use lawn_toolkit::ui::frame_presentation::{
    FrameObservation, FramePresentationError, FramePresentationOutcome, track_frame,
};
use std::future::Future;

pub(super) type NativeContentGate = ContentGate<WindowId, PresentationSurface>;
type Ticket = ContentTicket<WindowId, PresentationSurface>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum TrackError {
    Begin(BeginError),
    MissingNativeSurface,
    Register(FramePresentationError),
}

/// The owning trusted role's root Render may register exactly once, only
/// after independent native configure, current authorized session/output
/// and actual root content/layout evidence. No caller can get those facts
/// from Toolkit's feedback or requested WindowOptions. There is deliberately
/// no production caller and no actual configure producer.
/// The future captures owned pin/native identity, no controller/window borrow.
pub(super) fn track_root(
    gate: &mut NativeContentGate,
    controller: &mut Controller,
    owner: Owner,
    frame: &Frame,
    window: &mut Window,
    configure: ConfigureContent,
) -> Result<impl Future<Output = (Ticket, FrameObservation<Ticket>)> + use<>, TrackError> {
    if !controller.is_prepared(owner, frame) {
        return Err(TrackError::Begin(BeginError::Stale));
    }
    let Some(native) = window.presentation_surface() else {
        // Exact pending frame cannot receive a positive. Existing slot is
        // reconciled by the caller for exact native cleanup; no new proof.
        controller.withdraw(frame.pin);
        return Err(TrackError::MissingNativeSurface);
    };
    let id = window.window_handle().window_id();
    let ticket = gate
        .begin(controller, owner, frame, id, native, configure)
        .map_err(TrackError::Begin)?;
    let required = Some(DisplayId::new(frame.output.display));
    let observation = match track_frame(window, ticket.clone(), required) {
        Ok(observation) => observation,
        Err(error) => {
            gate.reject_pending(controller, &ticket);
            return Err(TrackError::Register(error));
        }
    };
    Ok(async move { (ticket, observation.await) })
}

/// Apply a terminal result in the *current window update* after the await.
/// Caller independently captures current actual configure/layout facts and
/// supplies None if absent/unknown. Never obtain current data by echoing
/// captured callback fields. Actual registry/role/session also remain host
/// requirements; this local bridge has no public runtime entry.
pub(super) fn observe_root(
    gate: &mut NativeContentGate,
    controller: &mut Controller,
    window: &Window,
    configure: Option<&ConfigureContent>,
    awaited: (Ticket, FrameObservation<Ticket>),
) -> Outcome {
    let (captured, observation) = awaited;
    let id = window.window_handle().window_id();
    let Some(native) = window.presentation_surface() else {
        return gate.reject_pending(controller, &captured);
    };
    let Some(configure) = configure else {
        return gate.reject_pending(controller, &captured);
    };
    let Some(current) = gate
        .pending_ticket(controller, captured.frame().role, &id, &native, configure)
        .cloned()
    else {
        return gate.reject_pending(controller, &captured);
    };
    if current != captured {
        return gate.reject_pending(controller, &captured);
    }
    // for_current consumes the observation. None is ambiguous between a
    // stale content/surface and inapplicable required output. Our independently
    // checked exact still-pending slot means its own attempt must retire, not
    // retry and not activate another window. Do not invent an output or reason.
    let Some(outcome) = observation.for_current(window, &current) else {
        return gate.reject_pending(controller, &captured);
    };
    gate.receive(
        controller,
        &captured,
        &id,
        &native,
        configure,
        native_outcome(outcome),
    )
}

fn native_outcome(outcome: FramePresentationOutcome) -> NativeOutcome {
    match outcome {
        FramePresentationOutcome::Presented { output } => NativeOutcome::Presented {
            display: output.map(u64::from),
        },
        FramePresentationOutcome::Discarded => NativeOutcome::Discarded,
        FramePresentationOutcome::Cancelled => NativeOutcome::Cancelled,
        FramePresentationOutcome::Unavailable => NativeOutcome::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_candidate_outcome_type_mapping_is_not_native_authority() {
        let known = DisplayId::new(7);
        assert_eq!(
            native_outcome(FramePresentationOutcome::Presented {
                output: Some(known)
            }),
            NativeOutcome::Presented { display: Some(7) }
        );
        assert_eq!(
            native_outcome(FramePresentationOutcome::Presented { output: None }),
            NativeOutcome::Presented { display: None }
        );
        assert_eq!(
            native_outcome(FramePresentationOutcome::Discarded),
            NativeOutcome::Discarded
        );
        assert_eq!(
            native_outcome(FramePresentationOutcome::Cancelled),
            NativeOutcome::Cancelled
        );
        assert_eq!(
            native_outcome(FramePresentationOutcome::Unavailable),
            NativeOutcome::Unavailable
        );
        // This only exercises the actual published type, not a receipt.
    }
    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn toolkit_receipt_registration_outside_render_is_not_drawing(cx: &mut gpui::TestAppContext) {
        use gpui::{Context, IntoElement, Render, div};
        struct Blank;
        impl Render for Blank {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
            }
        }
        let (_, visual) = cx.add_window_view(|_, _| Blank);
        visual.update(|w, _| {
            assert!(matches!(
                track_frame(w, 7u64, None),
                Err(FramePresentationError::NotDrawing)
            ));
        });
        // No fake native configure, session, output or input proof.
    }
    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn toolkit_testplatform_root_has_no_native_feedback(cx: &mut gpui::TestAppContext) {
        use gpui::{Context, IntoElement, Render, div};
        use std::{cell::RefCell, rc::Rc};
        struct Probe(Rc<RefCell<Vec<FramePresentationError>>>);
        impl Render for Probe {
            fn render(&mut self, w: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                assert!(w.presentation_surface().is_none());
                match track_frame(w, 42u64, Some(DisplayId::new(7))) {
                    Err(error) => self.0.borrow_mut().push(error),
                    Ok(_) => panic!("TestPlatform unexpectedly offered native feedback"),
                }
                div()
            }
        }
        let events = Rc::new(RefCell::new(Vec::new()));
        let copy = events.clone();
        let (_, visual) = cx.add_window_view(move |_, _| Probe(copy));
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(!events.borrow().is_empty());
        assert!(
            events
                .borrow()
                .iter()
                .all(|error| *error == FramePresentationError::Unsupported)
        );
        // No fake native configure/session/input or real Wayland.
    }
}

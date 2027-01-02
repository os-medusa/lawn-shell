// SPDX-License-Identifier: GPL-3.0-only
//! One local launcher window lifetime for the shared App.
//! Behavior source: lawn-launcher 543924e46a8a50b5faa59fe6758534d07fefe81b, provider.rs.
//! The legacy providers' Show/Hide/Toggle behavior is retained, but switching
//! presentation must wait for the previous open or close to actually finish.
//! This owner does not open a window, obtain focus/input authority, read a
//! selection, register a provider, or launch applications. Those remain the
//! responsibility of the existing ordinary native host and Launcher model.

use std::{
    num::NonZeroU64,
    sync::atomic::{AtomicU64, Ordering},
};

// Local owner incarnations never repeat within this process, even when the
// shared App replaces its Launcher window owner. This is not a session stamp.
static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);
fn owner_incarnation() -> Option<NonZeroU64> {
    NEXT_OWNER
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
            next.checked_add(1)
        })
        .ok()
        .and_then(NonZeroU64::new)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presentation {
    Classic,
    FullScreen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Show(Presentation),
    Hide(Presentation),
    Toggle(Presentation),
}

/// Local async window generation only, never a native session or input stamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    owner: NonZeroU64,
    generation: NonZeroU64,
    presentation: Presentation,
}
impl Ticket {
    pub fn presentation(self) -> Presentation {
        self.presentation
    }
}

/// Effects for an already authorized ordinary host. Rejected completions
/// return the unexpected handle without affecting the current window; the
/// host remains responsible for disposing only its own stale open result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change<W> {
    None,
    Open(Ticket),
    Activate(Ticket, W),
    Close(Ticket, W),
    Rejected(W),
}

enum Phase<W> {
    Hidden,
    Opening { ticket: Ticket, cancelled: bool },
    Visible(Ticket, W),
    Closing(Ticket, W),
}

/// W is the local native window handle returned by the actual open operation.
/// There is never an independently opening second window while the first
/// result or release is pending. This deliberately does not admit any
/// Launcher ViewPin or boot an ordinary application.
pub struct WindowLifecycle<W> {
    incarnation: Option<NonZeroU64>,
    phase: Phase<W>,
    wanted: Option<Presentation>,
    next: Option<NonZeroU64>,
    stopped: bool,
}

/// Concrete handle for the existing shared Toolkit launcher view. The native
/// host still owns creation and actual frame admission; defining this type
/// neither constructs a view nor changes the shared application catalog.
#[cfg(feature = "gui")]
pub type NativeWindowLifecycle = WindowLifecycle<gpui::WindowHandle<super::view::LauncherView>>;
impl<W> Default for WindowLifecycle<W> {
    fn default() -> Self {
        let incarnation = owner_incarnation();
        Self {
            incarnation,
            phase: Phase::Hidden,
            wanted: None,
            next: NonZeroU64::new(1),
            stopped: incarnation.is_none(),
        }
    }
}

impl<W: Copy + Eq> WindowLifecycle<W> {
    /// Only an explicit local user request changes the desired presentation.
    /// Hide for the other provider must not dismiss the selected provider.
    pub fn request(&mut self, request: Request) -> Change<W> {
        if self.stopped {
            return Change::None;
        }

        let activate = matches!(request, Request::Show(provider) if self.wanted == Some(provider));
        self.wanted = match request {
            Request::Show(provider) => Some(provider),
            Request::Hide(provider) if self.wanted == Some(provider) => None,
            Request::Hide(_) => self.wanted,
            Request::Toggle(provider) if self.wanted == Some(provider) => None,
            Request::Toggle(provider) => Some(provider),
        };

        self.reconcile(activate)
    }

    fn reconcile(&mut self, activate: bool) -> Change<W> {
        match &mut self.phase {
            Phase::Opening { ticket, cancelled } => {
                // A rapid Hide followed by Show of the same presentation
                // cannot uncancel an already withdrawn pending open.
                *cancelled |= self.wanted != Some(ticket.presentation);
                Change::None
            }
            Phase::Closing(..) => Change::None,
            Phase::Visible(ticket, window) if self.wanted == Some(ticket.presentation) => {
                if activate {
                    Change::Activate(*ticket, *window)
                } else {
                    Change::None
                }
            }
            Phase::Visible(ticket, window) => {
                let (ticket, window) = (*ticket, *window);
                self.phase = Phase::Closing(ticket, window);
                Change::Close(ticket, window)
            }
            Phase::Hidden => self.start_requested(),
        }
    }

    fn start_requested(&mut self) -> Change<W> {
        let Some(presentation) = self.wanted.filter(|_| !self.stopped) else {
            return Change::None;
        };
        let Some((owner, generation)) = self.incarnation.zip(self.next) else {
            self.wanted = None;
            self.stopped = true;
            return Change::None;
        };
        self.next = generation.checked_add(1);
        let ticket = Ticket {
            owner,
            generation,
            presentation,
        };
        self.phase = Phase::Opening {
            ticket,
            cancelled: false,
        };
        Change::Open(ticket)
    }

    /// Complete only the exact outstanding async open with the handle (or
    /// failure) from the host. A cancelled successful open must be closed and
    /// released before any queued user request can open its replacement.
    pub fn complete_open(&mut self, ticket: Ticket, window: Option<W>) -> Change<W> {
        let Phase::Opening {
            ticket: pending,
            cancelled,
        } = self.phase
        else {
            return self.reject_unexpected(window);
        };
        if pending != ticket {
            return self.reject_unexpected(window);
        }

        match window {
            Some(window)
                if !cancelled && !self.stopped && self.wanted == Some(ticket.presentation) =>
            {
                self.phase = Phase::Visible(ticket, window);
                Change::None
            }
            Some(window) => {
                self.phase = Phase::Closing(ticket, window);
                Change::Close(ticket, window)
            }
            None => {
                self.phase = Phase::Hidden;
                // A failed ordinary open never retries itself. A distinct,
                // explicitly queued replacement may still be opened.
                if !cancelled && self.wanted == Some(ticket.presentation) {
                    self.wanted = None;
                }
                self.start_requested()
            }
        }
    }

    fn reject_unexpected(&self, window: Option<W>) -> Change<W> {
        let Some(window) = window else {
            return Change::None;
        };
        // A duplicated or late callback must not return the currently
        // retained handle to the caller as an unexpected window to close.
        match self.phase {
            Phase::Visible(_, current) | Phase::Closing(_, current) if current == window => {
                Change::None
            }
            _ => Change::Rejected(window),
        }
    }

    /// Actual native window release. Both the local generation and original
    /// returned window must match. A release while an open is in flight
    /// cannot clear its lifecycle or start another opening.
    pub fn released(&mut self, ticket: Ticket, window: W) -> Change<W> {
        match self.phase {
            Phase::Closing(current, handle) if current == ticket && handle == window => {
                self.phase = Phase::Hidden;
                self.start_requested()
            }
            Phase::Visible(current, handle) if current == ticket && handle == window => {
                self.phase = Phase::Hidden;
                self.wanted = None;
                Change::None
            }
            _ => Change::None,
        }
    }

    /// Terminal local host retirement. Never opens a new window, including
    /// after a successful late completion of an already pending open.
    pub fn stop(&mut self) -> Change<W> {
        self.stopped = true;
        self.wanted = None;
        self.reconcile(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Presentation::{Classic, FullScreen};
    use Request::{Hide, Show, Toggle};

    type Lifecycle = WindowLifecycle<u32>;
    fn opened(change: Change<u32>) -> Ticket {
        let Change::Open(ticket) = change else {
            panic!("expected an explicit local open request");
        };
        ticket
    }

    #[test]
    fn keeps_legacy_show_hide_toggle_and_other_provider_hide_semantics() {
        let mut owner = Lifecycle::default();
        let first = opened(owner.request(Show(Classic)));
        assert_eq!(first.presentation(), Classic);
        assert_eq!(owner.request(Show(Classic)), Change::None);
        assert_eq!(owner.complete_open(first, Some(11)), Change::None);
        assert_eq!(owner.request(Hide(FullScreen)), Change::None);
        assert_eq!(owner.request(Show(Classic)), Change::Activate(first, 11));
        assert_eq!(owner.request(Toggle(Classic)), Change::Close(first, 11));
        assert_eq!(owner.request(Hide(Classic)), Change::None);
        assert_eq!(owner.released(first, 11), Change::None);
    }

    #[test]
    fn switching_pending_presentation_waits_for_real_old_release() {
        let mut owner = Lifecycle::default();
        let first = opened(owner.request(Show(Classic)));
        assert_eq!(owner.request(Toggle(FullScreen)), Change::None);
        assert_eq!(owner.released(first, 11), Change::None);
        assert_eq!(
            owner.complete_open(first, Some(11)),
            Change::Close(first, 11)
        );
        assert_eq!(owner.request(Show(FullScreen)), Change::None);
        let second = opened(owner.released(first, 11));
        assert_eq!(second.presentation(), FullScreen);
        assert_ne!(first, second);
        assert_eq!(owner.complete_open(second, Some(20)), Change::None);
        assert_eq!(owner.released(first, 11), Change::None);
        assert_eq!(
            owner.request(Show(FullScreen)),
            Change::Activate(second, 20)
        );
    }

    #[test]
    fn hide_and_reshow_never_revives_cancelled_open() {
        let mut owner = Lifecycle::default();
        let first = opened(owner.request(Show(Classic)));
        assert_eq!(owner.request(Hide(Classic)), Change::None);
        assert_eq!(owner.request(Show(Classic)), Change::None);
        assert_eq!(
            owner.complete_open(first, Some(11)),
            Change::Close(first, 11)
        );
        let second = opened(owner.released(first, 11));
        assert_ne!(first, second);
        assert_eq!(owner.complete_open(second, Some(20)), Change::None);
        assert_eq!(owner.released(first, 11), Change::None);
        assert_eq!(owner.request(Show(Classic)), Change::Activate(second, 20));
    }

    #[test]
    fn visible_replacement_waits_even_if_user_changes_selection_twice() {
        let mut owner = Lifecycle::default();
        let first = opened(owner.request(Show(Classic)));
        owner.complete_open(first, Some(1));
        assert_eq!(owner.request(Show(FullScreen)), Change::Close(first, 1));
        assert_eq!(owner.request(Show(Classic)), Change::None);
        let second = opened(owner.released(first, 1));
        assert_eq!(second.presentation(), Classic);
        assert_eq!(owner.complete_open(second, Some(2)), Change::None);
        assert_eq!(owner.released(second, 2), Change::None);
        assert_eq!(owner.request(Hide(Classic)), Change::None);
    }

    #[test]
    fn failure_requires_explicit_retry_and_stale_completion_is_rejected() {
        let mut owner = Lifecycle::default();
        let first = opened(owner.request(Show(Classic)));
        assert_eq!(owner.complete_open(first, None), Change::None);
        let second = opened(owner.request(Show(Classic)));
        assert_eq!(owner.complete_open(first, Some(9)), Change::Rejected(9));
        assert_eq!(owner.complete_open(second, Some(2)), Change::None);
        assert_eq!(owner.request(Show(Classic)), Change::Activate(second, 2));
    }

    #[test]
    fn duplicate_completion_and_foreign_release_cannot_discard_current_handle() {
        let mut owner = Lifecycle::default();
        let first = opened(owner.request(Show(Classic)));
        assert_eq!(owner.complete_open(first, Some(1)), Change::None);
        assert_eq!(owner.complete_open(first, Some(1)), Change::None);
        assert_eq!(owner.released(first, 999), Change::None);
        assert_eq!(owner.request(Show(Classic)), Change::Activate(first, 1));
        assert_eq!(owner.request(Show(FullScreen)), Change::Close(first, 1));
        assert_eq!(owner.complete_open(first, Some(1)), Change::None);
        assert_eq!(owner.released(first, 999), Change::None);
        let second = opened(owner.released(first, 1));
        assert_eq!(second.presentation(), FullScreen);
        assert_eq!(owner.complete_open(second, Some(2)), Change::None);
        assert_eq!(owner.complete_open(first, Some(2)), Change::None);
        assert_eq!(owner.request(Show(FullScreen)), Change::Activate(second, 2));
    }

    #[test]
    fn tickets_from_a_replaced_local_owner_cannot_complete_or_release_new_owner() {
        let mut old_owner = Lifecycle::default();
        let old = opened(old_owner.request(Show(Classic)));
        let mut new_owner = Lifecycle::default();
        let new = opened(new_owner.request(Show(Classic)));
        assert_eq!(old.generation, new.generation);
        assert_ne!(old, new);
        assert_eq!(new_owner.complete_open(old, Some(1)), Change::Rejected(1));
        assert_eq!(new_owner.complete_open(new, Some(2)), Change::None);
        assert_eq!(new_owner.released(old, 2), Change::None);
        assert_eq!(new_owner.request(Show(Classic)), Change::Activate(new, 2));
        assert_eq!(new_owner.complete_open(old, Some(2)), Change::None);
    }

    #[test]
    fn stop_retires_pending_and_visible_windows_without_reopening() {
        let mut pending = Lifecycle::default();
        let first = opened(pending.request(Show(Classic)));
        assert_eq!(pending.request(Show(FullScreen)), Change::None);
        assert_eq!(pending.stop(), Change::None);
        assert_eq!(
            pending.complete_open(first, Some(1)),
            Change::Close(first, 1)
        );
        assert_eq!(pending.released(first, 1), Change::None);
        assert_eq!(pending.request(Show(FullScreen)), Change::None);

        let mut visible = Lifecycle::default();
        let first = opened(visible.request(Show(Classic)));
        visible.complete_open(first, Some(1));
        assert_eq!(visible.stop(), Change::Close(first, 1));
        assert_eq!(visible.stop(), Change::None);
        assert_eq!(visible.released(first, 1), Change::None);
        assert_eq!(visible.request(Show(Classic)), Change::None);
    }

    #[test]
    fn generations_never_wrap() {
        let mut owner = Lifecycle {
            next: NonZeroU64::new(u64::MAX),
            ..Default::default()
        };
        let first = opened(owner.request(Show(Classic)));
        assert_eq!(owner.complete_open(first, None), Change::None);
        assert_eq!(owner.request(Show(Classic)), Change::None);
        assert_eq!(owner.request(Show(FullScreen)), Change::None);
    }
}

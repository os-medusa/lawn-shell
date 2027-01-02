// SPDX-License-Identifier: GPL-3.0-only
//! Passive host-manager lifetime from the renderer already owned by this Shell App.
//! An inherited transport or a Current manager is not authority for a surface.
use gpui::{
    App, LawnShellHostObservation, LawnShellHostStatus, WaylandConnectionObservation,
    WaylandConnectionRoute,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObservationError {
    /// The App was installed without a scoped renderer (e.g. an ordinary named connection).
    Unavailable,
    /// The original renderer or manager was lost or the Shell host stopped.
    Retired,
}

pub(crate) struct Host {
    renderer: Option<WaylandConnectionObservation>,
    retired: std::cell::Cell<bool>,
}

impl Host {
    pub(crate) fn install(cx: &App) -> Self {
        Self::bind(cx.wayland_connection_observation())
    }

    fn bind(renderer: Option<WaylandConnectionObservation>) -> Self {
        Self {
            renderer: renderer
                .filter(|r| r.route() == Some(WaylandConnectionRoute::InheritedSocket)),
            retired: false.into(),
        }
    }

    pub(crate) fn retire(&self) {
        self.retired.set(true);
    }

    pub(crate) fn read(&self, cx: &App) -> Result<LawnShellHostObservation, ObservationError> {
        self.read_on(cx.wayland_connection_observation(), || {
            cx.lawn_shell_host_observation()
        })
    }

    // GPUI owns all protocol state and wakes readers when a revision changes.
    // Never send a request, reopen a socket, select a replacement host, or
    // cache the manager's last positive status across reads.
    fn read_on(
        &self,
        actual: Option<WaylandConnectionObservation>,
        sample: impl FnOnce() -> Option<LawnShellHostObservation>,
    ) -> Result<LawnShellHostObservation, ObservationError> {
        if self.retired.get() {
            return Err(ObservationError::Retired);
        }
        let original = self
            .renderer
            .as_ref()
            .ok_or(ObservationError::Unavailable)?;
        if original.route() == Some(WaylandConnectionRoute::InheritedSocket)
            && actual.as_ref() == Some(original)
            && let Some(host) = sample()
            && host.connection() == original
            && matches!(
                host.status(),
                Some(
                    LawnShellHostStatus::Awaiting
                        | LawnShellHostStatus::Inactive
                        | LawnShellHostStatus::Current
                )
            )
        {
            return Ok(host);
        }
        self.retire();
        Err(ObservationError::Retired)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::WaylandLifetimeOwner;

    fn renderer(owner: &WaylandLifetimeOwner) -> WaylandConnectionObservation {
        owner.connection_with_route(|| true, Some(WaylandConnectionRoute::InheritedSocket))
    }

    #[test]
    fn named_or_absent_renderer_never_queries_the_manager() {
        let owner = WaylandLifetimeOwner::default();
        let named = owner.connection_with_route(|| true, Some(WaylandConnectionRoute::NamedSocket));
        for route in [Some(named), None] {
            let host = Host::bind(route.clone());
            assert_eq!(
                host.read_on(route, || panic!("unexpected native lookup")),
                Err(ObservationError::Unavailable)
            );
        }
    }

    #[test]
    fn exposes_actual_manager_revisions_not_cached_status() {
        let connection = WaylandLifetimeOwner::default();
        let renderer = renderer(&connection);
        let host = Host::bind(Some(renderer.clone()));
        for status in [
            LawnShellHostStatus::Awaiting,
            LawnShellHostStatus::Current,
            LawnShellHostStatus::Inactive,
        ] {
            let mut revision = WaylandLifetimeOwner::default();
            let observed = host
                .read_on(Some(renderer.clone()), || {
                    Some(revision.lawn_shell_host(&renderer, status, || true))
                })
                .unwrap();
            assert_eq!(observed.status(), Some(status));
            drop(revision.retire());
            assert_eq!(observed.status(), None);
        }
    }

    #[test]
    fn retirement_and_renderer_replacement_never_rebind() {
        let a = WaylandLifetimeOwner::default();
        let b = WaylandLifetimeOwner::default();
        let revision = WaylandLifetimeOwner::default();
        let original = renderer(&a);
        let other = renderer(&b);
        for (actual, observation) in [
            (Some(original.clone()), None),
            (None, None),
            (
                Some(other.clone()),
                Some(revision.lawn_shell_host(&other, LawnShellHostStatus::Current, || true)),
            ),
            (
                Some(original.clone()),
                Some(revision.lawn_shell_host(&other, LawnShellHostStatus::Current, || true)),
            ),
            (
                Some(original.clone()),
                Some(revision.lawn_shell_host(&original, LawnShellHostStatus::Retired, || true)),
            ),
            (
                Some(original.clone()),
                Some(revision.lawn_shell_host(&original, LawnShellHostStatus::Current, || false)),
            ),
        ] {
            let host = Host::bind(Some(original.clone()));
            assert_eq!(
                host.read_on(actual, || observation),
                Err(ObservationError::Retired)
            );
            assert_eq!(
                host.read_on(Some(original.clone()), || panic!(
                    "terminal host queried again"
                )),
                Err(ObservationError::Retired)
            );
        }
    }
}

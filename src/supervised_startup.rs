// SPDX-License-Identifier: GPL-3.0-only
//! No-argument native entry point. GPUI consumes its ordinary inherited transport;
//! this host neither obtains a descriptor nor interprets it as a credential.
use crate::{
    launcher::config::StartupLayout, scoped_host::ObservationError, shell_app,
    shell_modules::ShellModules, shell_startup::StartupError,
};
use gpui::{App, Global, GraphicalEnvironment, LawnShellHostStatus, Task};
use std::{cell::RefCell, rc::Rc, time::Duration};

const MANAGER_TIMEOUT: Duration = Duration::from_secs(4);

struct Negotiation {
    _task: Task<()>,
}
impl Global for Negotiation {}

fn preflight(has_route: bool, has_token: bool) -> Result<(), StartupError> {
    if has_token {
        return Err(shell_app::HostError::InheritedLaunchState.into());
    }
    if !has_route {
        return Err(StartupError::SupervisedLaunchRequired);
    }
    Ok(())
}

fn handshake(status: Option<LawnShellHostStatus>) -> Result<(), StartupError> {
    match status {
        Some(LawnShellHostStatus::Awaiting) => Ok(()),
        Some(LawnShellHostStatus::Current) => Err(StartupError::SupervisedMappingUnavailable),
        Some(LawnShellHostStatus::Inactive) => Err(StartupError::NativeHostInactive),
        Some(LawnShellHostStatus::Retired) | None => Err(StartupError::NativeHostRetired),
    }
}

fn read(cx: &App) -> Result<gpui::LawnShellHostObservation, StartupError> {
    ShellModules::scoped_host_observation(cx).map_err(|error| match error {
        ObservationError::Unavailable => StartupError::NativeConnectionUnavailable,
        ObservationError::Retired => StartupError::NativeHostRetired,
    })
}

/// Run one GPUI App on its usual transport. Do not start services, read
/// user layout/catalogs, create surfaces or declare readiness from a manager.
pub fn run() -> Result<(), StartupError> {
    preflight(
        std::env::var_os("WAYLAND_SOCKET").is_some(),
        std::env::var_os("XDG_ACTIVATION_TOKEN").is_some(),
    )?;
    let request = shell_app::wayland_request(GraphicalEnvironment::detect())?;
    let result = Rc::new(RefCell::new(None));
    let failure = result.clone();
    shell_app::run_host_route(
        shell_app::HostRoute::InheritedOnly,
        request,
        StartupLayout::default(),
        result,
        move |cx| {
            let mut observed = read(cx)?;
            handshake(observed.status())?;

            // Await native revision changes without polling or making a second
            // connection. Deadline applies once GPUI has entered its event loop,
            // not to the platform's earlier synchronous connection establishment.
            let deadline = async_io::Timer::after(MANAGER_TIMEOUT);
            let task = cx.spawn(async move |cx| {
                let wait = async {
                    loop {
                        observed.invalidated().await;
                        let next = cx.update(|cx| {
                            let next = read(cx)?;
                            handshake(next.status())?;
                            Ok::<_, StartupError>(next)
                        });
                        match next {
                            Ok(new_revision) => observed = new_revision,
                            Err(error) => break error,
                        }
                    }
                };
                let error = futures_lite::future::or(
                    async {
                        deadline.await;
                        StartupError::NativeHostTimedOut
                    },
                    wait,
                )
                .await;
                cx.update(|cx| {
                    shell_app::fail_host(cx, &failure, error);
                });
            });
            cx.set_global(Negotiation { _task: task });
            Ok(())
        },
    )?;
    // The loop can also end before calling us, or through external shutdown.
    // Neither event completes the role handshake.
    Err(StartupError::NativeConnectionUnavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_hint_is_not_authentication_and_tokens_are_never_consumed_by_shell() {
        assert!(matches!(
            preflight(false, false),
            Err(StartupError::SupervisedLaunchRequired)
        ));
        assert!(preflight(true, false).is_ok());
        assert!(preflight(true, true).is_err());
        assert!(preflight(false, true).is_err());
    }

    #[test]
    fn manager_current_is_not_role_acceptance() {
        use LawnShellHostStatus::*;
        assert!(handshake(Some(Awaiting)).is_ok());
        assert!(matches!(
            handshake(Some(Current)),
            Err(StartupError::SupervisedMappingUnavailable)
        ));
        assert!(matches!(
            handshake(Some(Inactive)),
            Err(StartupError::NativeHostInactive)
        ));
        assert!(matches!(
            handshake(Some(Retired)),
            Err(StartupError::NativeHostRetired)
        ));
        assert!(matches!(
            handshake(None),
            Err(StartupError::NativeHostRetired)
        ));
    }
}

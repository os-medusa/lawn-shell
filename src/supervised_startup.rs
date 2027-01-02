// SPDX-License-Identifier: GPL-3.0-only
//! No-argument native entry point. GPUI consumes its ordinary inherited transport;
//! this host neither obtains a descriptor nor interprets it as a credential.
use crate::{
    launcher::config::StartupLayout, scoped_host::ObservationError, shell_app,
    shell_modules::ShellModules, shell_startup::StartupError,
};
use futures_lite::future::or;
use gpui::{
    App, AsyncApp, Global, GraphicalEnvironment, LawnShellHostObservation, LawnShellHostStatus,
    Task,
};
use std::{cell::RefCell, rc::Rc, time::Duration};

const MANAGER_TIMEOUT: Duration = Duration::from_secs(4);
#[cfg(feature = "dbus")]
const PASSIVE_ROOTS_TIMEOUT: Duration = Duration::from_secs(15);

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

fn handshake(status: Option<LawnShellHostStatus>) -> Result<bool, StartupError> {
    match status {
        Some(LawnShellHostStatus::Awaiting) => Ok(false),
        Some(LawnShellHostStatus::Current) => Ok(true),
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

async fn manager(
    mut current: LawnShellHostObservation,
    cx: &mut AsyncApp,
) -> Result<LawnShellHostObservation, StartupError> {
    loop {
        if handshake(current.status())? {
            return Ok(current);
        }
        current.invalidated().await;
        current = cx.update(|cx| read(cx))?;
    }
}

#[cfg(feature = "dbus")]
async fn publisher(
    watch: &gpui::LawnGeometryWatch,
) -> Result<gpui::LawnGeometryObservation, StartupError> {
    loop {
        let observation = watch
            .observation()
            .ok_or(StartupError::SupervisedPublisherUnavailable)?;
        match observation.state() {
            Some(gpui::LawnGeometryState::Published(_)) => return Ok(observation),
            Some(gpui::LawnGeometryState::Pending) => observation.invalidated().await,
            _ => return Err(StartupError::SupervisedPublisherUnavailable),
        }
    }
}

#[cfg(feature = "dbus")]
fn local_bus_address(address: zbus::Address, published_guid: &str) -> Option<zbus::Address> {
    use zbus::address::transport::{Transport, UnixSocket};
    let Transport::Unix(unix) = address.transport() else {
        return None;
    };
    let valid = match unix.path() {
        UnixSocket::File(path) => path.is_absolute(),
        #[cfg(target_os = "linux")]
        UnixSocket::Abstract(name) => !name.is_empty(),
        _ => false,
    };
    if !valid
        || !address
            .guid()
            .is_none_or(|actual| actual.as_str() == published_guid)
    {
        return None;
    }
    // Restrict the normal client handshake to this observed server GUID.
    // The actual connected GUID and unique service owner are rechecked later.
    address
        .set_guid(zbus::OwnedGuid::from(
            zbus::Guid::try_from(published_guid).ok()?,
        ))
        .ok()
}

#[cfg(feature = "dbus")]
async fn active(
    host: LawnShellHostObservation,
    entered: &std::cell::Cell<bool>,
    cx: &mut AsyncApp,
) -> Result<(), StartupError> {
    use crate::display_geometry::supervised::qualify;
    use gpui::LawnPassiveRoleStatus::{Accepted, Pending};
    let watch = cx
        .update(|app| app.watch_lawn_geometry(&host))
        .ok_or(StartupError::SupervisedPublisherUnavailable)?;
    let setup = async {
        let receipt = publisher(&watch).await?;
        let setup = async {
            let Some(gpui::LawnGeometryState::Published(p)) = receipt.state() else {
                return Err(StartupError::SupervisedPublisherUnavailable);
            };
            let address = local_bus_address(
                zbus::Address::session().map_err(|_| StartupError::SupervisedMappingUnavailable)?,
                &p.bus_guid,
            )
            .ok_or(StartupError::SupervisedMappingUnavailable)?;
            let bus = zbus::connection::Builder::address(address)
                .map_err(|_| StartupError::SupervisedMappingUnavailable)?
                .auth_mechanism(zbus::AuthMechanism::External)
                .build()
                .await
                .map_err(|_| StartupError::SupervisedMappingUnavailable)?;
            let q = qualify(bus, &receipt, cx).await?;
            Ok::<_, StartupError>(q)
        };
        let q = or(
            async {
                receipt.invalidated().await;
                Err(StartupError::SupervisedPublisherUnavailable)
            },
            setup,
        )
        .await?;
        Ok::<_, StartupError>((receipt, q))
    };
    let (receipt, mut q) = or(
        async {
            async_io::Timer::after(std::time::Duration::from_secs(8)).await;
            Err(StartupError::SupervisedMappingUnavailable)
        },
        setup,
    )
    .await?;

    let end = async {
        let bootstrap = async {
            let opening =
                cx.update(|app| crate::scoped_views::open(q.panel.clone(), q.dock.clone(), app));
            let pair = opening
                .await
                .map_err(|_| StartupError::PassiveRootsUnavailable)?;
            loop {
                let [p, d] = cx
                    .update(|app| pair.observe(app))
                    .ok_or(StartupError::PassiveRootsUnavailable)?;
                match (p.status(), d.status()) {
                    (Some(Accepted), Some(Accepted)) => return Ok((pair, p, d)),
                    (Some(Pending | Accepted), Some(Pending | Accepted)) => {
                        or(p.invalidated(), d.invalidated()).await
                    }
                    _ => return Err(StartupError::PassiveRootsUnavailable),
                }
            }
        };
        // One deadline spans both opens and both acceptances. A partially
        // constructed pair owns the cancellation of exactly its own windows.
        let (pair, p, d) = or(
            async {
                async_io::Timer::after(PASSIVE_ROOTS_TIMEOUT).await;
                Err(StartupError::PassiveRootsUnavailable)
            },
            bootstrap,
        )
        .await?;
        if p.status() != Some(Accepted) || d.status() != Some(Accepted) || receipt.state().is_none()
        {
            cx.update(|app| pair.close(app));
            return Err(StartupError::PassiveRootsUnavailable);
        }
        cx.update(crate::shell_startup::install_supervised_catalog)?;
        entered.set(true);
        // Both roles are still passive: no desktop-ready notification, input,
        // reservation or component service grant follows from this outcome.
        or(p.invalidated(), d.invalidated()).await;
        cx.update(|app| pair.close(app));
        Err(StartupError::PassiveRootsUnavailable)
    };
    let changed = async {
        q.transport.changed().await;
        Err(StartupError::SupervisedMappingUnavailable)
    };
    let retired = async {
        receipt.invalidated().await;
        Err(StartupError::SupervisedPublisherUnavailable)
    };
    let result = or(or(retired, changed), end).await;
    cx.update_global::<ShellModules, _>(|m, _| m.native_geometry_mut().revoke(q.scope));
    result
}

/// One App on the strict supervisor-provided renderer. Public paths and
/// labels alone cannot initiate either typed role, dispatch input or
/// advertise readiness. No second renderer or desktop service is started.
pub fn run() -> Result<(), StartupError> {
    preflight(
        std::env::var_os("WAYLAND_SOCKET").is_some(),
        std::env::var_os("XDG_ACTIVATION_TOKEN").is_some(),
    )?;
    let request = shell_app::wayland_request(GraphicalEnvironment::detect())?;
    let result = Rc::new(RefCell::new(None));
    let entered = Rc::new(std::cell::Cell::new(false));
    let live = entered.clone();
    let failure = result.clone();
    shell_app::run_host_route(
        shell_app::HostRoute::InheritedOnly,
        request,
        StartupLayout::default(),
        result,
        move |cx| {
            let initial = read(cx)?;
            // Deadline begins after GPUI synchronous native connection setup.
            let task = cx.spawn(async move |cx| {
                let observed = or(
                    async {
                        async_io::Timer::after(MANAGER_TIMEOUT).await;
                        Err(StartupError::NativeHostTimedOut)
                    },
                    manager(initial, cx),
                )
                .await;
                #[cfg(feature = "dbus")]
                let outcome = match observed {
                    Ok(host) => active(host, &live, cx).await,
                    Err(e) => Err(e),
                };
                #[cfg(not(feature = "dbus"))]
                let outcome: Result<(), StartupError> = {
                    let _ = &live;
                    observed.and_then(|_| Err(StartupError::SupervisedMappingUnavailable))
                };
                if let Err(e) = outcome {
                    cx.update(|app| {
                        shell_app::fail_host(app, &failure, e);
                    });
                }
            });
            cx.set_global(Negotiation { _task: task });
            Ok(())
        },
    )?;
    if entered.get() {
        Ok(())
    } else {
        Err(StartupError::NativeConnectionUnavailable)
    }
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

    #[cfg(feature = "dbus")]
    #[test]
    fn geometry_never_selects_a_remote_command_or_relative_bus_endpoint() {
        let guid = "959427fc35721bd0b154977489427565";
        assert!(local_bus_address("unix:path=/run/user/1000/bus".parse().unwrap(), guid).is_some());
        for value in [
            "tcp:host=example.test,port=1234",
            "unix:path=relative",
            "unix:path=/run/user/1000/bus,guid=11111111111111111111111111111111",
        ] {
            assert!(local_bus_address(value.parse().unwrap(), guid).is_none());
        }
    }

    #[test]
    fn manager_current_is_not_role_acceptance() {
        use LawnShellHostStatus::*;
        assert!(matches!(handshake(Some(Awaiting)), Ok(false)));
        // Only proceed to the independent publisher and role negotiations.
        assert!(matches!(handshake(Some(Current)), Ok(true)));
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

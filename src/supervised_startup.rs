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
use crate::display_geometry::{
    ordinary_transport::{Change, GeometryTransport},
    supervised::{Qualified, attach, fresh_scope, qualify},
};

#[cfg(feature = "dbus")]
fn same_session_targets(
    original: &gpui::LawnGeometryPublication,
    next: &gpui::LawnGeometryPublication,
) -> bool {
    original.bus_guid == next.bus_guid
        && original.unique_owner == next.unique_owner
        && original.lifecycle_revision == next.lifecycle_revision
        && original.dock_incarnation == next.dock_incarnation
        && original.panel_incarnation == next.panel_incarnation
        && next.geometry_revision >= original.geometry_revision
}

#[cfg(feature = "dbus")]
fn revoke(scope: crate::display_geometry::mapping::Scope, cx: &mut AsyncApp) {
    cx.update_global::<ShellModules, _>(|m, _| m.native_geometry_mut().revoke(scope));
}

#[cfg(feature = "dbus")]
async fn refresh(
    original: &gpui::LawnGeometryPublication,
    prior: &Qualified,
    transport: &mut GeometryTransport,
    host: &LawnShellHostObservation,
    cx: &mut AsyncApp,
) -> Result<
    (
        gpui::LawnGeometryWatch,
        gpui::LawnGeometryObservation,
        Qualified,
    ),
    StartupError,
> {
    // Repeated, explicitly observed changes may coalesce, but cannot loop
    // indefinitely or create concurrent children. The outer deadline covers all attempts.
    enum Wake {
        Bus(Change),
        Child(Result<gpui::LawnGeometryObservation, StartupError>),
    }
    use crate::display_geometry::{
        ordinary_transport::Observation,
        supervised::{Demand, admit_observed_revision, renewed_demand, source_floor},
    };
    let mut last_seen = original.geometry_revision;
    for attempt in 0..4 {
        if attempt > 0 {
            async_io::Timer::after(Duration::from_millis(32)).await;
        }
        let watch = cx
            .update(|app| app.watch_lawn_geometry(host))
            .ok_or(StartupError::SupervisedPublisherUnavailable)?;
        let receipt = match or(async { Wake::Bus(transport.changed().await) }, async {
            Wake::Child(publisher(&watch).await)
        })
        .await
        {
            Wake::Bus(Change::Geometry(_)) => continue,
            Wake::Bus(_) => return Err(StartupError::SupervisedPublisherUnavailable),
            Wake::Child(Ok(receipt)) => receipt,
            Wake::Child(Err(_)) => {
                // A one-shot child can withdraw while the display owner is
                // applying a new layout. Never follow a replacement host/bus.
                drop(watch);
                if host.status() != Some(LawnShellHostStatus::Current) {
                    return Err(StartupError::NativeHostRetired);
                }
                match transport.read().await {
                    Observation::Complete(Ok(read)) if read.revision >= source_floor(transport) => {
                        match renewed_demand(&read, last_seen, &prior.labels, original) {
                            Demand::Observe(revision) => {
                                last_seen = revision;
                                continue;
                            }
                            Demand::Wait => {
                                last_seen = last_seen.max(read.revision);
                                if matches!(transport.changed().await, Change::Geometry(_)) {
                                    continue;
                                }
                            }
                            Demand::Terminal => {}
                        }
                    }
                    Observation::Invalidated(Change::Geometry(_)) => continue,
                    _ => {}
                }
                return Err(StartupError::SupervisedPublisherUnavailable);
            }
        };
        let Some(gpui::LawnGeometryState::Published(next)) = receipt.state() else {
            return Err(StartupError::SupervisedPublisherUnavailable);
        };
        if receipt.host() != host
            || next.geometry_revision < last_seen
            || !same_session_targets(original, next)
            || !admit_observed_revision(transport, next.geometry_revision)
        {
            return Err(StartupError::SupervisedPublisherUnavailable);
        }
        last_seen = last_seen.max(next.geometry_revision);
        let scope =
            fresh_scope(Some(prior.scope)).ok_or(StartupError::SupervisedMappingUnavailable)?;
        let result = or(
            async {
                receipt.invalidated().await;
                Err(StartupError::SupervisedGeometryChanged)
            },
            qualify(transport, scope, &receipt, cx),
        )
        .await;
        match result {
            Ok(q)
                if prior.labels == q.labels
                    && prior.panel.same_binding(&q.panel)
                    && prior.dock.same_binding(&q.dock) =>
            {
                return Ok((watch, receipt, q));
            }
            Err(StartupError::SupervisedGeometryChanged) => revoke(scope, cx),
            _ => {
                revoke(scope, cx);
                return Err(StartupError::SupervisedMappingUnavailable);
            }
        }
    }
    Err(StartupError::SupervisedMappingUnavailable)
}

// Re-read the actual original native windows. A replaced receipt, an
// accepted role on a different root, or a prior successful stage is not
// a live accepted pair.
#[cfg(feature = "dbus")]
fn accepted_pair_current(
    pair: &crate::scoped_views::OpenRoots,
    panel: &gpui::LawnPassiveRoleObservation,
    dock: &gpui::LawnPassiveRoleObservation,
    cx: &mut App,
) -> bool {
    use gpui::LawnPassiveRoleStatus::Accepted;
    pair.observe(cx).is_some_and(|[p, d]| {
        &p == panel && &d == dock && p.status() == Some(Accepted) && d.status() == Some(Accepted)
    })
}

#[cfg(feature = "dbus")]
fn required_geometry_current(
    host: &LawnShellHostObservation,
    receipt: &gpui::LawnGeometryObservation,
    publication: &gpui::LawnGeometryPublication,
    q: &Qualified,
    cx: &App,
) -> bool {
    host.status() == Some(LawnShellHostStatus::Current)
        && receipt.host() == host
        && matches!(receipt.state(), Some(gpui::LawnGeometryState::Published(current)) if current == publication)
        && q.panel.geometry(cx).is_some()
        && q.dock.geometry(cx).is_some()
}

// The inherited HostRoute has no successful exit/ordinary-stop handshake
// of its own. The controller task reports actual failure through the first
// error sink; a renderer loop that stops before that task can report is
// still a failed lifecycle, even if both roots were accepted earlier.
fn unreported_loop_exit(entered: bool) -> StartupError {
    if entered {
        StartupError::PassiveRootsUnavailable
    } else {
        StartupError::NativeConnectionUnavailable
    }
}

#[cfg(feature = "dbus")]
async fn active(
    host: LawnShellHostObservation,
    entered: &std::cell::Cell<bool>,
    cx: &mut AsyncApp,
) -> Result<(), StartupError> {
    use gpui::LawnPassiveRoleStatus::{Accepted, Pending};
    let mut watch = cx
        .update(|app| app.watch_lawn_geometry(&host))
        .ok_or(StartupError::SupervisedPublisherUnavailable)?;
    let scope = fresh_scope(None).ok_or(StartupError::SupervisedMappingUnavailable)?;
    let setup = async {
        let receipt = publisher(&watch).await?;
        let Some(gpui::LawnGeometryState::Published(p)) = receipt.state() else {
            return Err(StartupError::SupervisedPublisherUnavailable);
        };
        let address = local_bus_address(
            zbus::Address::session().map_err(|_| StartupError::SupervisedMappingUnavailable)?,
            &p.bus_guid,
        )
        .ok_or(StartupError::SupervisedMappingUnavailable)?;
        let setup = async {
            let bus = zbus::connection::Builder::address(address)
                .map_err(|_| StartupError::SupervisedMappingUnavailable)?
                .auth_mechanism(zbus::AuthMechanism::External)
                .build()
                .await
                .map_err(|_| StartupError::SupervisedMappingUnavailable)?;
            let mut transport = attach(bus, &receipt).await?;
            let q = qualify(&mut transport, scope, &receipt, cx).await?;
            Ok((transport, q))
        };
        let (transport, q) = or(
            async {
                receipt.invalidated().await;
                Err(StartupError::SupervisedPublisherUnavailable)
            },
            setup,
        )
        .await?;
        Ok::<_, StartupError>((p.clone(), receipt, transport, q))
    };
    let setup = or(
        async {
            async_io::Timer::after(Duration::from_secs(8)).await;
            Err(StartupError::SupervisedMappingUnavailable)
        },
        setup,
    )
    .await;
    let (mut publication, mut receipt, mut transport, mut q) = match setup {
        Ok(value) => value,
        Err(e) => {
            revoke(scope, cx);
            return Err(e);
        }
    };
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
                (Some(Accepted), Some(Accepted)) => {
                    if receipt.state().is_none()
                        || !cx.update(|app| q.panel.promote(&p, app) && q.dock.promote(&d, app))
                    {
                        return Err(StartupError::PassiveRootsUnavailable);
                    }
                    return Ok((pair, p, d));
                }
                (Some(Pending | Accepted), Some(Pending | Accepted)) => {
                    or(p.invalidated(), d.invalidated()).await
                }
                _ => return Err(StartupError::PassiveRootsUnavailable),
            }
        }
    };
    let end = or(
        async {
            or(
                or(receipt.invalidated(), async {
                    transport.changed().await;
                }),
                async {
                    async_io::Timer::after(PASSIVE_ROOTS_TIMEOUT).await;
                },
            )
            .await;
            Err(StartupError::PassiveRootsUnavailable)
        },
        bootstrap,
    )
    .await;
    let (pair, p, d) = match end {
        Ok(value) => value,
        Err(e) => {
            revoke(scope, cx);
            return Err(e);
        }
    };
    let panel = q.panel.clone();
    let dock = q.dock.clone();
    panel.set_facts_current(false);
    dock.set_facts_current(false);
    let entry_deadline = std::time::Instant::now() + Duration::from_secs(8);
    let outcome = async {
        let mut catalog_attempted = false;
        loop {
            if !cx.update(|app| accepted_pair_current(&pair, &p, &d, app)) {
                return Err(StartupError::PassiveRootsUnavailable);
            }
            if receipt.host() != &host {
                return Err(StartupError::SupervisedPublisherUnavailable);
            }

            // The accepted native roots are necessary, but never a ready
            // claim. Required geometry can be replaced by the same checked
            // publisher during startup; none of the view readers is awaited.
            let mut current =
                cx.update(|app| required_geometry_current(&host, &receipt, &publication, &q, app));
            if current && !catalog_attempted {
                cx.update(crate::shell_startup::install_supervised_catalog)?;
                catalog_attempted = true;
                if !cx.update(|app| accepted_pair_current(&pair, &p, &d, app)) {
                    return Err(StartupError::PassiveRootsUnavailable);
                }
                // Catalog setup is not a native receipt. A concurrent change
                // must pass the existing bounded geometry refresh instead of
                // borrowing the pre-catalog proof or starting another reader.
                current = cx.update(|app| {
                    required_geometry_current(&host, &receipt, &publication, &q, app)
                });
            }
            if current {
                panel.set_facts_current(true);
                dock.set_facts_current(true);
                entered.set(true); // historical acceptance, not presentation
                let changed = or(
                    async {
                        or(receipt.invalidated(), q.panel.inventory_changed()).await;
                        Ok(())
                    },
                    async {
                        match transport.changed().await {
                            Change::Geometry(_) => Ok(()),
                            _ => Err(StartupError::SupervisedPublisherUnavailable),
                        }
                    },
                );
                let loss = || async {
                    or(p.invalidated(), d.invalidated()).await;
                    Err(StartupError::PassiveRootsUnavailable)
                };
                or(loss(), changed).await?;
            }

            // If the geometry is already stale, do not wait for a new
            // unrelated event: renew the actual original publisher now, with
            // the same existing bounded timeout/retry and exact root identity.
            panel.set_facts_current(false);
            dock.set_facts_current(false);
            if !cx.update(|app| accepted_pair_current(&pair, &p, &d, app)) {
                return Err(StartupError::PassiveRootsUnavailable);
            }
            let refresh_budget = if entered.get() {
                Duration::from_secs(8)
            } else {
                // A rapid sequence of apparent settlements must not restart
                // the initial required-enter deadline indefinitely.
                entry_deadline.saturating_duration_since(std::time::Instant::now())
            };
            if refresh_budget.is_zero() {
                return Err(StartupError::SupervisedMappingUnavailable);
            }
            revoke(q.scope, cx);
            drop(watch); // One live companion child on the original exact manager.
            let updated = or(
                async {
                    or(or(p.invalidated(), d.invalidated()), async {
                        async_io::Timer::after(refresh_budget).await;
                    })
                    .await;
                    Err(StartupError::SupervisedMappingUnavailable)
                },
                refresh(&publication, &q, &mut transport, &host, cx),
            )
            .await?;
            (watch, receipt, q) = updated;
            let Some(gpui::LawnGeometryState::Published(next)) = receipt.state() else {
                return Err(StartupError::SupervisedPublisherUnavailable);
            };
            publication = next.clone();
            // Keep facts withdrawn until the next iteration rechecks both
            // exact accepted windows and the actual renewed geometry.
        }
    }
    .await;
    cx.update(|app| pair.close(app));
    // If an outer cancellation cut a new G1/G2 short, retire the actual bound
    // generation, not just the previous q.scope. This owner never reuses an App.
    cx.update_global::<ShellModules, _>(|m, _| m.native_geometry_mut().retire());
    outcome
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
    Err(unreported_loop_exit(entered.get()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unreported_host_loop_exit_never_borrows_prior_role_acceptance() {
        assert!(matches!(
            unreported_loop_exit(false),
            StartupError::NativeConnectionUnavailable
        ));
        assert!(matches!(
            unreported_loop_exit(true),
            StartupError::PassiveRootsUnavailable
        ));
    }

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

    #[cfg(feature = "dbus")]
    #[test]
    fn work_area_update_can_renew_only_the_original_publisher_and_outputs() {
        let first = gpui::LawnGeometryPublication {
            bus_guid: "959427fc35721bd0b154977489427565".into(),
            unique_owner: ":1.12".into(),
            lifecycle_revision: 7,
            geometry_revision: 8,
            dock_incarnation: 12,
            panel_incarnation: 4,
        };
        let next = gpui::LawnGeometryPublication {
            geometry_revision: 9,
            ..first.clone()
        };
        assert!(same_session_targets(&first, &next));
        for replacement in [
            gpui::LawnGeometryPublication {
                bus_guid: "00000000000000000000000000000000".into(),
                ..next.clone()
            },
            gpui::LawnGeometryPublication {
                unique_owner: ":1.22".into(),
                ..next.clone()
            },
            gpui::LawnGeometryPublication {
                lifecycle_revision: 8,
                ..next.clone()
            },
            gpui::LawnGeometryPublication {
                geometry_revision: 6,
                ..next.clone()
            },
            gpui::LawnGeometryPublication {
                dock_incarnation: 4,
                ..next.clone()
            },
            gpui::LawnGeometryPublication {
                panel_incarnation: 12,
                ..next
            },
        ] {
            assert!(!same_session_targets(&first, &replacement));
        }
        let s = fresh_scope(None).unwrap();
        let renewed = fresh_scope(Some(s)).unwrap();
        assert!(renewed.generation > s.generation);
        assert_eq!(
            (s.session, s.dbus_owner, s.wayland_connection),
            (
                renewed.session,
                renewed.dbus_owner,
                renewed.wayland_connection
            )
        );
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

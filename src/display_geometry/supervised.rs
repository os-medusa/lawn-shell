// SPDX-License-Identifier: GPL-3.0-only
//! Qualify the compositor's ordinary publisher and both selected outputs
//! on the current rendering App. No name, display index or environment
//! variable can establish a publisher, geometry mapping or component role.
use super::{
    GeometryRead,
    mapping::{Scope, Step},
    ordinary_transport::{GeometryTransport, Observation},
    wire::lifecycle,
};
use crate::{scoped_roots::Target, shell_modules::ShellModules, shell_startup::StartupError};
use gpui::{App, AsyncApp, LawnGeometryObservation, LawnGeometryPublication, LawnGeometryState};
use std::sync::atomic::{AtomicU64, Ordering};
use zbus::{Connection, names::OwnedUniqueName};

pub(crate) struct Qualified {
    pub(crate) scope: Scope,
    pub(crate) labels: (String, String),
    pub(crate) panel: Target,
    pub(crate) dock: Target,
}

// These are process-local incarnations, allocated only after the actual
// host, bus, unique service owner and native session have all been attested.
pub(crate) fn fresh_scope(previous: Option<Scope>) -> Option<Scope> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let serial = NEXT
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .ok()?;
    Some(Scope {
        generation: serial,
        session: previous.map_or(serial, |s| s.session),
        dbus_owner: previous.map_or(serial, |s| s.dbus_owner),
        wayland_connection: previous.map_or(serial, |s| s.wayland_connection),
    })
}

fn unavailable() -> StartupError {
    StartupError::SupervisedMappingUnavailable
}
fn settled(r: &GeometryRead, p: &LawnGeometryPublication) -> bool {
    r.available
        && r.revision == p.geometry_revision
        && r.validate()
        && r.outputs
            .iter()
            .find(|o| o.primary)
            .is_some_and(|o| o.incarnation == p.dock_incarnation)
        && r.outputs
            .iter()
            .any(|o| o.incarnation == p.panel_incarnation)
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum Demand {
    Wait,
    Observe(u64),
    Terminal,
}

/// Read-only demand to re-open the companion that just withdrew. It never
/// authorizes a target or replaces either G1 or G2 of the next transaction.
pub(crate) fn renewed_demand(
    read: &GeometryRead,
    last_seen: u64,
    labels: &(String, String),
    p: &LawnGeometryPublication,
) -> Demand {
    if !read.validate() || read.revision < last_seen {
        return Demand::Terminal;
    }
    if !read.available {
        return Demand::Wait;
    }
    if (&read.instance, &read.seat) != (&labels.0, &labels.1)
        || !read
            .outputs
            .iter()
            .any(|o| o.primary && o.incarnation == p.dock_incarnation)
        || !read
            .outputs
            .iter()
            .any(|o| o.incarnation == p.panel_incarnation)
    {
        return Demand::Terminal;
    }
    if read.revision > last_seen {
        Demand::Observe(read.revision)
    } else {
        Demand::Wait
    }
}

pub(crate) fn admit_observed_revision(transport: &mut GeometryTransport, revision: u64) -> bool {
    transport.admit_scoped_revision(revision)
}
pub(crate) fn source_floor(transport: &GeometryTransport) -> u64 {
    transport.floor()
}

fn lifecycle_matches(r: &lifecycle::Read, observation: &LawnGeometryObservation, cx: &App) -> bool {
    let Some(LawnGeometryState::Published(p)) = observation.state() else {
        return false;
    };
    let Some(labels) = cx.lawn_display_instance_observation() else {
        return false;
    };
    r.status == lifecycle::Status::OrdinaryCurrentAdvisory
        && r.revision == p.lifecycle_revision
        && labels.connection() == observation.host().connection()
        && labels.labels() == Some((r.instance.as_str(), r.seat.as_str()))
        && ShellModules::scoped_host_observation(cx).ok().as_ref() == Some(observation.host())
}

fn complete<T>(step: Step<T>) -> Result<T, StartupError> {
    if let Step::Next(v) = step {
        Ok(v)
    } else {
        Err(unavailable())
    }
}

fn received<T>(reading: Observation<T>) -> Result<T, StartupError> {
    match reading {
        Observation::Complete(v) => Ok(v),
        Observation::Invalidated(super::ordinary_transport::Change::Geometry(_)) => {
            Err(StartupError::SupervisedGeometryChanged)
        }
        _ => Err(unavailable()),
    }
}

/// Caller holds observation owner and races the *whole* transaction against
/// its invalidation. The one ordinary D-Bus connection carries no role
/// authority; independently check its original GUID before any service call.
pub(crate) async fn attach(
    connection: Connection,
    receipt: &LawnGeometryObservation,
) -> Result<GeometryTransport, StartupError> {
    let Some(LawnGeometryState::Published(p)) = receipt.state() else {
        return Err(unavailable());
    };
    if !p.well_formed()
        || connection.is_closed()
        || !connection.is_bus()
        || connection.unique_name().is_none()
        || connection.server_guid().as_str() != p.bus_guid
    {
        return Err(unavailable());
    }
    let owner = OwnedUniqueName::try_from(p.unique_owner.as_str()).map_err(|_| unavailable())?;
    GeometryTransport::attach(connection, owner)
        .await
        .ok_or_else(unavailable)
}

/// Reuses the original subscribed connection and unique owner for the lifetime
/// of both accepted windows. Only a new geometry generation may replace G1/G2.
pub(crate) async fn qualify(
    transport: &mut GeometryTransport,
    scope: Scope,
    receipt: &LawnGeometryObservation,
    cx: &mut AsyncApp,
) -> Result<Qualified, StartupError> {
    let Some(LawnGeometryState::Published(p)) = receipt.state() else {
        return Err(unavailable());
    };
    if !transport.admit_scoped_revision(p.geometry_revision) {
        return Err(unavailable());
    }
    let first_lifecycle = received(transport.lifecycle().await)?.ok_or_else(unavailable)?;
    let first = cx
        .update(|app| {
            // ShellModules is moved temporarily by update_global; check it before
            // taking that lease. The native binder repeats the exact manager check.
            if !lifecycle_matches(&first_lifecycle, receipt, app) {
                return None;
            }
            use gpui::BorrowAppContext as _;
            app.update_global::<ShellModules, _>(|modules, app| {
                let geo = modules.native_geometry_mut();
                if !geo.bind_verified_supervised(
                    scope,
                    first_lifecycle.instance.clone(),
                    first_lifecycle.seat.clone(),
                    receipt.host(),
                    app,
                ) {
                    return None;
                }
                geo.begin_read(scope, 1)
            })
        })
        .ok_or_else(unavailable)?;
    let result = async {
        let g1 = received(transport.read().await)?.map_err(|_| unavailable())?;
        if g1.revision > p.geometry_revision && g1.validate() {
            return Err(StartupError::SupervisedGeometryChanged);
        }
        if g1.revision < transport.floor() || !settled(&g1, p) {
            return Err(unavailable());
        }
        let barrier = complete(cx.update_global::<ShellModules, _>(|m, app| {
            m.native_geometry_mut().finish_first(first, g1, app)
        }))?;
        let stamp = received(transport.roundtrip(barrier).await)?;
        // A real native roundtrip separates this foreground callback from G1.
        let second = complete(cx.update_global::<ShellModules, _>(|m, app| {
            m.native_geometry_mut().finish_roundtrip(stamp, 2, app)
        }))?;
        let g2 = received(transport.read().await)?.map_err(|_| unavailable())?;
        if g2.revision > p.geometry_revision && g2.validate() {
            return Err(StartupError::SupervisedGeometryChanged);
        }
        if g2.revision < transport.floor() || !settled(&g2, p) {
            return Err(unavailable());
        }
        let mapping = complete(cx.update_global::<ShellModules, _>(|m, app| {
            m.native_geometry_mut().finish_second(second, g2, 3, app)
        }))?;
        let last = received(transport.lifecycle().await)?.ok_or_else(unavailable)?;
        let (panel, dock) = cx
            .update(|app| {
                if last != first_lifecycle || !lifecycle_matches(&last, receipt, app) {
                    return None;
                }
                Some((
                    Target::bind(app, receipt.host(), mapping, p.panel_incarnation)?,
                    Target::bind(app, receipt.host(), mapping, p.dock_incarnation)?,
                ))
            })
            .ok_or_else(unavailable)?;
        Ok((panel, dock))
    }
    .await;
    match result {
        Ok((panel, dock)) => Ok(Qualified {
            scope,
            panel,
            dock,
            labels: (first_lifecycle.instance, first_lifecycle.seat),
        }),
        Err(e) => {
            cx.update_global::<ShellModules, _>(|m, _| m.native_geometry_mut().revoke(scope));
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display_geometry::{OutputRow, Rect};

    fn published() -> LawnGeometryPublication {
        LawnGeometryPublication {
            bus_guid: "959427fc35721bd0b154977489427565".into(),
            unique_owner: ":1.25".into(),
            lifecycle_revision: 5,
            geometry_revision: 8,
            dock_incarnation: 22,
            panel_incarnation: 11,
        }
    }
    fn row(name: &str, incarnation: u64, primary: bool, x: i32) -> OutputRow {
        let bounds = Rect {
            x,
            y: 0,
            width: 1920,
            height: 1080,
        };
        OutputRow {
            incarnation,
            logical_id: name.into(),
            wayland_name: name.into(),
            destinations: vec![name.into()],
            bounds,
            work: bounds,
            scale120: 120,
            rotation: 0,
            primary,
        }
    }
    fn geometry() -> GeometryRead {
        GeometryRead {
            instance: "test-instance".into(),
            seat: "seat0".into(),
            revision: 8,
            topology: 2,
            applied: 3,
            available: true,
            outputs: vec![row("DP-1", 11, false, -1920), row("DP-2", 22, true, 0)],
        }
    }
    #[test]
    fn dock_uses_configured_primary_and_panel_keeps_the_distinct_compositor_choice() {
        let p = published();
        let g = geometry();
        assert!(settled(&g, &p));
        assert!(!settled(
            &g,
            &LawnGeometryPublication {
                dock_incarnation: 11,
                ..p.clone()
            }
        ));
        assert!(!settled(
            &g,
            &LawnGeometryPublication {
                panel_incarnation: 33,
                ..p.clone()
            }
        ));
        assert!(settled(
            &g,
            &LawnGeometryPublication {
                panel_incarnation: 22,
                ..p
            }
        ));
    }
    #[test]
    fn withdrawn_child_cannot_retry_without_a_new_current_geometry_fact() {
        let mut g = geometry();
        let p = published();
        let labels = (g.instance.clone(), g.seat.clone());
        assert_eq!(renewed_demand(&g, 8, &labels, &p), Demand::Wait);
        g.revision = 9;
        assert_eq!(renewed_demand(&g, 8, &labels, &p), Demand::Observe(9));
        assert_eq!(renewed_demand(&g, 9, &labels, &p), Demand::Wait);
        assert_eq!(renewed_demand(&g, 10, &labels, &p), Demand::Terminal);
        assert_eq!(
            renewed_demand(&g, 8, &("other".into(), labels.1.clone()), &p),
            Demand::Terminal
        );
        g.outputs[0].incarnation = 32;
        assert_eq!(renewed_demand(&g, 8, &labels, &p), Demand::Terminal);
        g.available = false;
        g.outputs.clear();
        g.instance.clear();
        g.seat.clear();
        g.topology = 0;
        g.applied = 0;
        assert_eq!(renewed_demand(&g, 8, &labels, &p), Demand::Wait);
    }
    #[test]
    fn newer_revision_even_with_identical_rows_is_not_the_offered_snapshot() {
        let p = published();
        let mut g = geometry();
        g.revision += 1;
        assert!(!settled(&g, &p));
        g.revision -= 1;
        g.available = false;
        assert!(!settled(&g, &p));
    }
}

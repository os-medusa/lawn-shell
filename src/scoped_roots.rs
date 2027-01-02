// SPDX-License-Identifier: GPL-3.0-only
//! Passive Panel/Dock roots on an already correlated display mapping. The
//! session owner supplies its verified mapping; this module never chooses
//! the first output, queries a bus, or starts an alternate rendering App.
use crate::{
    display_geometry::{OutputRow, mapping::MappingPin},
    dock::presentation::{DockMetrics, DockOptions},
    shell_modules::ShellModules,
};
use gpui::{
    App, Entity, LawnPassiveRoleKind as Kind, LawnPassiveRoleObservation, LawnPassiveRoleStatus,
    LawnPassiveWindow, LawnShellHostObservation, LawnShellHostStatus, Render, Task,
    WaylandOutputRevision, WaylandOutputToken, Window, WindowHandle, WindowKind, WindowOptions, px,
};
use std::{
    cell::{Cell, RefCell},
    io,
    rc::Rc,
};

#[derive(Clone)]
pub struct Target {
    host: LawnShellHostObservation,
    mapping: MappingPin,
    incarnation: u64,
    output_name: String,
    output: WaylandOutputToken,
    revision: WaylandOutputRevision,
    withdrawn: async_channel::Receiver<()>,
    // Set only once both original roots are actually accepted under this mapping.
    accepted: Rc<RefCell<Option<LawnPassiveRoleObservation>>>,
    facts_current: Rc<Cell<bool>>,
}

#[derive(Clone, Copy)]
pub enum Component {
    Panel,
    Dock {
        settings: DockOptions,
        metrics: DockMetrics,
        width: u32,
        height: u32,
    },
}

impl Component {
    fn kind(self) -> Kind {
        match self {
            Self::Panel => Kind::Panel,
            Self::Dock { .. } => Kind::Dock,
        }
    }

    fn options(self, output_width: i32, output_height: i32) -> Option<WindowOptions> {
        let mut options = match self {
            Self::Panel => crate::panel::view::options_on(None),
            Self::Dock {
                settings,
                metrics,
                width,
                height,
            } => {
                if i32::try_from(width).ok()? > output_width
                    || i32::try_from(height).ok()? > output_height
                {
                    return None;
                }
                crate::dock::view::passive_options(settings, width, height, metrics)?
            }
        };
        let WindowKind::LayerShell(layer) = &mut options.kind else {
            return None;
        };
        // Neither component can reserve space during passive bootstrap.
        layer.exclusive_zone = Some(px(0.));
        layer.exclusive_edge = None;
        Some(options)
    }
}

impl Target {
    /// Pin the real current host and the exact output incarnation that the
    /// session owner selected from its settled G1/barrier/G2 mapping.
    pub fn bind(
        cx: &App,
        host: &LawnShellHostObservation,
        mapping: MappingPin,
        incarnation: u64,
    ) -> Option<Self> {
        if host.status() != Some(LawnShellHostStatus::Current)
            || ShellModules::scoped_host_observation(cx).ok().as_ref() != Some(host)
        {
            return None;
        }
        let geometry = cx.try_global::<ShellModules>()?.native_geometry();
        if !geometry.belongs_to(mapping.scope(), host) {
            return None;
        }
        let target = geometry.target(mapping, incarnation, cx)?;
        let (output, revision) = target.native_identity();
        Some(Self {
            host: host.clone(),
            mapping,
            incarnation,
            output_name: target.row().wayland_name.clone(),
            output: output.clone(),
            revision: revision.clone(),
            withdrawn: target.mapping_withdrawn(),
            accepted: Default::default(),
            facts_current: Rc::new(Cell::new(true)),
        })
    }

    /// Correlation only. The original token/revision and role still have to
    /// match; a protocol output string is never native window authority.
    pub(crate) fn output_name(&self) -> &str {
        &self.output_name
    }

    pub(crate) fn inventory_changed(&self) -> impl std::future::Future<Output = ()> + use<> {
        self.revision.invalidated()
    }

    pub(crate) fn same_binding(&self, other: &Self) -> bool {
        self.host == other.host
            && self.incarnation == other.incarnation
            && self.output == other.output
            && self.output.is_live()
            && self.output_name == other.output_name
    }

    pub(crate) fn promote(&self, role: &LawnPassiveRoleObservation, cx: &App) -> bool {
        if self.accepted.borrow().is_some()
            || self.geometry(cx).is_none()
            || role.host() != &self.host
            || role.output() != (&self.output, &self.revision)
            || role.status() != Some(LawnPassiveRoleStatus::Accepted)
        {
            return false;
        }
        *self.accepted.borrow_mut() = Some(role.clone());
        true
    }
    pub(crate) fn set_facts_current(&self, value: bool) {
        self.facts_current.set(value);
    }
    pub(crate) fn promoted(&self, role: &LawnPassiveRoleObservation) -> bool {
        self.accepted.borrow().as_ref() == Some(role)
    }
    pub(crate) fn facts_current(&self) -> bool {
        self.facts_current.get()
    }

    pub(crate) fn geometry_row(&self, cx: &App) -> Option<OutputRow> {
        if self.withdrawn.is_closed()
            || self.host.status() != Some(LawnShellHostStatus::Current)
            || ShellModules::scoped_host_observation(cx).ok().as_ref() != Some(&self.host)
        {
            return None;
        }
        let geometry = cx.try_global::<ShellModules>()?.native_geometry();
        if !geometry.belongs_to(self.mapping.scope(), &self.host) {
            return None;
        }
        let target = geometry.target(self.mapping, self.incarnation, cx)?;
        if target.native_identity() != (&self.output, &self.revision) {
            return None;
        }
        Some(target.row().clone())
    }

    pub(crate) fn geometry(&self, cx: &App) -> Option<(i32, i32)> {
        let row = self.geometry_row(cx)?;
        Some((row.bounds.width, row.bounds.height))
    }

    /// Opens an actual typed LayerShell root (not a preview). The caller owns
    /// the returned opening task. An opened root watches its original mapping
    /// and native lifetimes and closes itself on withdrawal. A window handle
    /// does not admit component actions. Recheck observe() before use.
    pub fn open<V: Render + 'static>(
        &self,
        component: Component,
        cx: &mut App,
        build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
    ) -> Task<gpui::Result<WindowHandle<V>>> {
        let target = self.clone();
        let retained = target.clone();
        cx.open_lawn_passive_role(
            move |cx| {
                let row = target
                    .geometry_row(cx)
                    .ok_or_else(|| io::Error::other("Shell output mapping withdrawn"))?;
                // Passive zone zero is arranged in the settled work area.
                let options = component
                    .options(row.work.width, row.work.height)
                    .ok_or_else(|| io::Error::other("invalid passive Shell geometry"))?;
                Ok(LawnPassiveWindow {
                    kind: component.kind(),
                    host: target.host,
                    output: target.output,
                    revision: target.revision,
                    options,
                })
            },
            move |window, cx| {
                // Native construction binds the actual root before calling this
                // closure. Never retain a window without that exact lifetime.
                let Some(root) = window.wayland_surface_observation() else {
                    window.remove_window();
                    return build(window, cx);
                };
                window
                    .spawn(cx, async move |cx| {
                        loop {
                            let role = match cx.update(|window, cx| {
                                let role = retained.observe(component, window, cx);
                                match role.as_ref().and_then(|role| role.status()) {
                                    Some(
                                        LawnPassiveRoleStatus::Pending
                                        | LawnPassiveRoleStatus::Accepted,
                                    ) => role,
                                    _ => {
                                        window.remove_window();
                                        None
                                    }
                                }
                            }) {
                                Ok(Some(role)) => role,
                                Ok(None) => return,
                                Err(_) if root.is_current() => {
                                    // An already-borrowed App also returns Err.
                                    // Do not abandon a still-live passive root.
                                    futures_lite::future::or(root.retired(), async {
                                        async_io::Timer::after(std::time::Duration::from_millis(
                                            16,
                                        ))
                                        .await;
                                    })
                                    .await;
                                    if root.is_current() {
                                        continue;
                                    }
                                    return;
                                }
                                Err(_) => return,
                            };
                            // A complete initial mapping is required until the session owner
                            // has admitted the pair. Accepted roots then follow *their own*
                            // native output bindings, not unrelated work-area revisions.
                            if retained.accepted.borrow().as_ref() == Some(&role) {
                                role.invalidated().await;
                                continue;
                            }
                            futures_lite::future::or(role.invalidated(), async {
                                let _ = retained.withdrawn.recv().await;
                            })
                            .await;
                        }
                    })
                    .detach();
                build(window, cx)
            },
        )
    }

    /// A status for this exact component/root/host/output. An accepted role
    /// is still passive; it does not prove presentation or install input.
    pub fn observe(
        &self,
        component: Component,
        window: &Window,
        cx: &App,
    ) -> Option<LawnPassiveRoleObservation> {
        let role = window.lawn_passive_role_observation()?;
        if self.accepted.borrow().as_ref() != Some(&role) {
            self.geometry(cx)?;
        } else if ShellModules::scoped_host_observation(cx).ok().as_ref() != Some(&self.host) {
            return None;
        }
        (role.kind() == component.kind()
            && role.host() == &self.host
            && role.output() == (&self.output, &self.revision)
            && window.wayland_surface_observation().as_ref() == Some(role.surface())
            && role.status().is_some())
        .then_some(role)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::layer_shell::KeyboardInteractivity;

    #[test]
    fn bootstrap_has_no_reservation_focus_or_provisional_display_id() {
        let dock = Component::Dock {
            settings: DockOptions::default(),
            metrics: DockMetrics::default(),
            width: 0,
            height: 80,
        };
        for component in [Component::Panel, dock] {
            let options = component.options(1920, 1080).unwrap();
            assert!(options.display_id.is_none() && !options.focus);
            let WindowKind::LayerShell(layer) = options.kind else {
                panic!("not LayerShell")
            };
            assert_eq!(layer.exclusive_zone, Some(px(0.)));
            assert!(layer.exclusive_edge.is_none());
            assert_eq!(layer.keyboard_interactivity, KeyboardInteractivity::None);
        }
        assert!(dock.options(1920, 70).is_none());
    }
}

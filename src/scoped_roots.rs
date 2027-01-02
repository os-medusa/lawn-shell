// SPDX-License-Identifier: GPL-3.0-only
//! Passive Panel/Dock roots on an already correlated display mapping. The
//! session owner supplies its verified mapping; this module never chooses
//! the first output, queries a bus, or starts an alternate rendering App.
use crate::{
    display_geometry::mapping::MappingPin,
    dock::presentation::{DockMetrics, DockOptions},
    shell_modules::ShellModules,
};
use gpui::{
    App, Entity, LawnPassiveRoleKind as Kind, LawnPassiveRoleObservation, LawnPassiveRoleStatus,
    LawnPassiveWindow, LawnShellHostObservation, LawnShellHostStatus, Render, Task,
    WaylandOutputRevision, WaylandOutputToken, Window, WindowHandle, WindowKind, WindowOptions, px,
};
use std::io;

#[derive(Clone)]
pub struct Target {
    host: LawnShellHostObservation,
    mapping: MappingPin,
    incarnation: u64,
    output: WaylandOutputToken,
    revision: WaylandOutputRevision,
    withdrawn: async_channel::Receiver<()>,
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
                crate::dock::view::options_on(None, settings, width, height, metrics)?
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
            output: output.clone(),
            revision: revision.clone(),
            withdrawn: target.mapping_withdrawn(),
        })
    }

    pub(crate) fn geometry(&self, cx: &App) -> Option<(i32, i32)> {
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
        Some((target.row().bounds.width, target.row().bounds.height))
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
                let (w, h) = target
                    .geometry(cx)
                    .ok_or_else(|| io::Error::other("Shell output mapping withdrawn"))?;
                let options = component
                    .options(w, h)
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
        self.geometry(cx)?;
        let role = window.lawn_passive_role_observation()?;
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
            width: 160,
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
        assert!(dock.options(150, 1080).is_none());
        assert!(dock.options(1920, 70).is_none());
    }
}

// SPDX-License-Identifier: GPL-3.0-only

//! The single shared Lawn application host. Windowing selection is not
//! presentation authority, and this module does not activate notification
//! names or open any storage. The production entry point must separately
//! obtain the documented session/output and legacy handoff evidence.
use crate::{launcher::config::StartupLayout, shell_modules::ShellModules};
use gpui::{App, GraphicalEnvironment, QuitMode, WindowingModes, WindowingRequest};
use lawn_toolkit::ui::application::Application;
use std::{cell::RefCell, os::unix::ffi::OsStrExt, path::Path, rc::Rc};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostError {
    MissingWayland,
    MissingRuntimeDirectory,
    InvalidRelativeDisplay,
    InheritedLaunchState,
    MissingInheritedTransport,
    AlreadyInstalled,
}
impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::MissingWayland => "Lawn Shell requires an explicit Wayland display",
            Self::MissingRuntimeDirectory => {
                "A relative Wayland socket requires an absolute runtime directory"
            }
            Self::InvalidRelativeDisplay => {
                "A relative Wayland display must be a single socket name"
            }
            Self::InheritedLaunchState => {
                "Inherited Wayland socket or activation token requires a verified launch adapter"
            }
            Self::MissingInheritedTransport => {
                "GPUI did not receive a usable inherited Wayland transport"
            }
            Self::AlreadyInstalled => "The shared Lawn Shell UI is already initialized",
        })
    }
}
impl std::error::Error for HostError {}

/// Use the verified launch environment supplied by the host adapter. Never
/// fall back to DISPLAY, inherit an activation token or mutate process env.
/// A valid value here is *not* proof that a session is unlocked or even that
/// the compositor is reachable.
pub fn wayland_request(
    mut environment: GraphicalEnvironment,
) -> Result<WindowingRequest, HostError> {
    let display = environment
        .wayland_display
        .as_deref()
        .filter(|value| !value.is_empty())
        .ok_or(HostError::MissingWayland)?;
    if !Path::new(display).is_absolute()
        && !environment
            .xdg_runtime_dir
            .as_deref()
            .is_some_and(|dir| !dir.is_empty() && Path::new(dir).is_absolute())
    {
        return Err(HostError::MissingRuntimeDirectory);
    }
    if display.as_bytes().contains(&0) {
        return Err(HostError::InvalidRelativeDisplay);
    }
    if !Path::new(display).is_absolute() {
        if display.as_bytes().contains(&b'/') {
            return Err(HostError::InvalidRelativeDisplay);
        }
        let mut components = Path::new(display).components();
        if !matches!(
            (components.next(), components.next()),
            (Some(std::path::Component::Normal(_)), None)
        ) {
            return Err(HostError::InvalidRelativeDisplay);
        }
    }
    environment.x11_display = None;
    environment.activation_token = None;
    Ok(WindowingRequest::Windowed(environment))
}

/// Install Toolkit state and common application-owned caches exactly once
/// into the supplied App; no extra platform instance, executor or loop.
pub fn install(cx: &mut App) -> Result<(), HostError> {
    install_with_launcher_layout(cx, StartupLayout::default())
}

/// The caller may supply an explicitly preloaded, validated dormant Launcher
/// layout. Its transfer performs no filesystem read or write and supplies no
/// launch/session authority. Installation keeps the same single-App check.
pub fn install_with_launcher_layout(
    cx: &mut App,
    launcher_layout: StartupLayout,
) -> Result<(), HostError> {
    install_for_route(cx, launcher_layout, HostRoute::Ordinary)
}

fn install_for_route(
    cx: &mut App,
    launcher_layout: StartupLayout,
    route: HostRoute,
) -> Result<(), HostError> {
    if cx.try_global::<Application>().is_some() || cx.try_global::<ShellModules>().is_some() {
        return Err(HostError::AlreadyInstalled);
    }
    let application = Application::default().with_id("lawn-shell");
    match route {
        HostRoute::Ordinary => application.install(cx),
        #[cfg(all(
            feature = "native-frame-presentation",
            feature = "native-output-inventory"
        ))]
        HostRoute::InheritedOnly => {
            if !application.install_with_process_locale(cx) {
                return Err(HostError::AlreadyInstalled);
            }
        }
    }
    crate::notification::view::init_notification_icons(cx);
    crate::application_icons::init(cx);
    let modules = ShellModules::new(cx, launcher_layout);
    cx.set_global(modules);
    Ok(())
}

/// Start the single application catalog only from the explicitly admitted
/// normal host callback, after installing ShellModules. Input roots, locale
/// and desktop identities belong to that caller; dormant/default installation
/// deliberately remains free of filesystem scanning. No session authority.
pub fn start_application_catalog(
    cx: &mut App,
    inputs: crate::catalog_runtime::CatalogInputs,
) -> std::io::Result<()> {
    crate::catalog_runtime::start(cx, inputs)
}

/// Exact owner stop for the normal host's session/lifetime teardown. Also
/// registered automatically by the live runtime for GPUI application quit.
pub fn stop_application_catalog(cx: &mut App) {
    if cx.has_global::<ShellModules>() {
        cx.global_mut::<ShellModules>().stop_application_catalog();
    }
}

// Pinned GPUI captures/removes both process environment variables when
// the Linux platform is constructed, before with_windowing is applied.
// The named-socket host must reject inherited credentials/FDs rather than
// silently consuming them or altering the launch environment itself.
fn inherited_launch_preflight(socket_present: bool, token_present: bool) -> Result<(), HostError> {
    if socket_present || token_present {
        Err(HostError::InheritedLaunchState)
    } else {
        Ok(())
    }
}

pub(crate) fn process_launch_preflight() -> Result<(), HostError> {
    inherited_launch_preflight(
        std::env::var_os("WAYLAND_SOCKET").is_some(),
        std::env::var_os("XDG_ACTIVATION_TOKEN").is_some(),
    )
}

/// A terminal startup failure belongs to the same App that owns its modules.
/// Store the first failure, retire the catalog if attached and leave native
/// role teardown to the existing App and host lifetimes. Do not call while
/// retaining a mutable borrow of one of those modules.
pub(crate) fn fail_host<E>(cx: &mut App, result: &RefCell<Option<E>>, error: E) -> bool {
    {
        let mut first = result.borrow_mut();
        if first.is_some() {
            return false;
        }
        *first = Some(error);
    }
    stop_application_catalog(cx);
    #[cfg(feature = "dbus")]
    crate::notification::host::stop_app(cx);
    #[cfg(feature = "native-output-inventory")]
    if cx.has_global::<ShellModules>() {
        let modules = cx.global_mut::<ShellModules>();
        modules.native_geometry_mut().retire();
        #[cfg(feature = "native-frame-presentation")]
        modules.retire_scoped_host();
        #[cfg(feature = "dbus")]
        modules.retire_panel_tray();
    }
    cx.quit();
    true
}

/// The one platform/loop/installation implementation for both the old
/// dormant wrapper and the normal explicit-layout host. Success here is
/// process-loop completion, not native admission or a readiness receipt.
pub(crate) fn run_host<E: From<HostError> + 'static>(
    request: WindowingRequest,
    layout: StartupLayout,
    error: Rc<RefCell<Option<E>>>,
    on_started: impl FnOnce(&mut App) -> Result<(), E> + 'static,
) -> Result<(), E> {
    run_host_route(HostRoute::Ordinary, request, layout, error, on_started)
}

#[derive(Clone, Copy)]
pub(crate) enum HostRoute {
    Ordinary,
    #[cfg(all(
        feature = "native-frame-presentation",
        feature = "native-output-inventory"
    ))]
    InheritedOnly,
}

pub(crate) fn run_host_route<E: From<HostError> + 'static>(
    route: HostRoute,
    request: WindowingRequest,
    layout: StartupLayout,
    error: Rc<RefCell<Option<E>>>,
    on_started: impl FnOnce(&mut App) -> Result<(), E> + 'static,
) -> Result<(), E> {
    let host = gpui_platform::linux(WindowingModes::WAYLAND)
        .with_windowing(request)
        .with_quit_mode(QuitMode::Explicit);
    let result = error.clone();
    let started = move |cx: &mut App| {
        if let Err(failure) = install_for_route(cx, layout, route) {
            *result.borrow_mut() = Some(failure.into());
            cx.quit();
            return;
        }
        if let Err(failure) = on_started(cx) {
            fail_host(cx, &result, failure);
        }
    };
    match route {
        HostRoute::Ordinary => host.run(started),
        #[cfg(all(
            feature = "native-frame-presentation",
            feature = "native-output-inventory"
        ))]
        HostRoute::InheritedOnly => host
            .run_on_inherited_wayland(started)
            .map_err(|_| HostError::MissingInheritedTransport)?,
    }
    let failure = error.borrow_mut().take();
    failure.map_or(Ok(()), Err)
}

/// Existing dormant entry. Called before other application tasks or threads
/// start. A verified inherited-FD launch needs its own reviewed adapter; it
/// is not silently substituted here. This wrapper keeps the original default
/// layout and callback behavior, including the isolated feature consumers.
pub fn run_wayland_host(
    environment: GraphicalEnvironment,
    on_started: impl FnOnce(&mut App) + 'static,
) -> Result<(), HostError> {
    process_launch_preflight()?;
    let request = wayland_request(environment)?;
    run_host(
        request,
        StartupLayout::default(),
        Rc::new(RefCell::new(None)),
        move |cx| {
            on_started(cx);
            Ok(())
        },
    )
}

/// Shared entry for disposable diagnostics, using the existing exact
/// private-runtime preflight and single App host. Not authentication.
#[cfg(feature = "isolated-content-smoke")]
pub(crate) fn run_private_diagnostic_host(
    socket: &Path,
    on_started: impl FnOnce(&mut App) + 'static,
) -> Result<(), &'static str> {
    let runtime = crate::notification::isolated_smoke_target::private_target(socket, |key| {
        std::env::var_os(key)
    })?;
    let environment = GraphicalEnvironment {
        wayland_display: Some(socket.as_os_str().to_owned()),
        xdg_runtime_dir: Some(runtime.into_os_string()),
        x11_display: None,
        current_desktop: None,
        activation_token: None,
    };
    run_wayland_host(environment, on_started).map_err(|_| "could not run the isolated Wayland host")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::{OsStr, OsString};
    fn env(display: Option<&str>, runtime: Option<&str>) -> GraphicalEnvironment {
        GraphicalEnvironment {
            wayland_display: display.map(OsString::from),
            x11_display: Some(OsStr::new(":9").to_os_string()),
            xdg_runtime_dir: runtime.map(OsString::from),
            current_desktop: None,
            activation_token: Some("synthetic unwanted focus token".into()),
        }
    }
    #[test]
    fn requires_wayland_and_never_preserves_x11_or_activation_token() {
        assert!(matches!(
            wayland_request(env(None, Some("/run/user/test"))),
            Err(HostError::MissingWayland)
        ));
        assert!(matches!(
            wayland_request(env(Some(""), Some("/run/user/test"))),
            Err(HostError::MissingWayland)
        ));
        assert!(matches!(
            wayland_request(env(Some("wayland-2"), Some("relative"))),
            Err(HostError::MissingRuntimeDirectory)
        ));
        assert!(matches!(
            wayland_request(env(Some("../unsafe"), Some("/run/user/test"))),
            Err(HostError::InvalidRelativeDisplay)
        ));
        let WindowingRequest::Windowed(environment) =
            wayland_request(env(Some("wayland-2"), Some("/run/user/test"))).unwrap()
        else {
            panic!("headless fallback forbidden")
        };
        assert_eq!(
            environment.wayland_display.as_deref(),
            Some(OsStr::new("wayland-2"))
        );
        assert!(environment.x11_display.is_none());
        assert!(environment.activation_token.is_none());
        assert!(wayland_request(env(Some("/tmp/fixture-wayland"), None)).is_ok());
    }
    #[test]
    fn inherited_fd_or_token_is_rejected_before_platform_creation() {
        assert!(inherited_launch_preflight(false, false).is_ok());
        for (socket, token) in [(true, false), (false, true), (true, true)] {
            assert_eq!(
                inherited_launch_preflight(socket, token),
                Err(HostError::InheritedLaunchState)
            );
        }
        assert!(matches!(
            wayland_request(env(Some("wayland-2/."), Some("/run/user/test"))),
            Err(HostError::InvalidRelativeDisplay)
        ));
    }
    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn one_toolkit_owner_in_existing_app(cx: &mut gpui::TestAppContext) {
        cx.update(|app| {
            assert!(install(app).is_ok());
            assert_eq!(Application::current(app).application_id(), "lawn-shell");
            assert_eq!(install(app), Err(HostError::AlreadyInstalled));
        });
    }
}

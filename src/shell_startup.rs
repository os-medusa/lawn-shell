// SPDX-License-Identifier: GPL-3.0-only
//! Production named-Wayland startup preparation and one shared App transaction.
//! Environment selects sources and a route, not authority. The real native
//! host must attach its same-connection observer and await actual correlated
//! session, role and output facts before starting the catalog or mounting UI.
use crate::{
    catalog_runtime::CatalogInputs,
    launcher::config::{CLASSIC_ID, FULLSCREEN_ID, Paths, StartupLayout},
    shell_app::{self, HostError},
};
use gpui::{App, Global, GraphicalEnvironment, WindowingRequest};
use lawn_toolkit::base::{application_bundle, paths};
use std::{
    cell::{Cell, RefCell},
    env,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
};

#[derive(Debug)]
pub enum StartupError {
    Host(HostError),
    MissingUserDirectory,
    MissingRuntimeDirectory,
    MissingDesktopNames,
    InvalidLocale,
    InvalidCatalog(io::Error),
    LauncherLayout(io::Error),
    CatalogAttachment(io::Error),
    SupervisedLaunchRequired,
    NativeHostInactive,
    NativeHostRetired,
    NativeHostTimedOut,
    SupervisedMappingUnavailable,
    SupervisedGeometryChanged,
    SupervisedPublisherUnavailable,
    PassiveRootsUnavailable,
    NativeConnectionUnavailable,
    NativeContractUnavailable,
}
impl std::fmt::Display for StartupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Host(error) => std::fmt::Display::fmt(error, f),
            Self::MissingUserDirectory => {
                f.write_str("required absolute user directory unavailable")
            }
            Self::MissingRuntimeDirectory => {
                f.write_str("explicit absolute session runtime directory unavailable")
            }
            Self::MissingDesktopNames => f.write_str("explicit session desktop names unavailable"),
            Self::InvalidLocale => f.write_str("invalid explicit collation locale"),
            Self::InvalidCatalog(_) => f.write_str("invalid application catalog inputs"),
            Self::LauncherLayout(_) => f.write_str("could not read the existing launcher layout"),
            Self::CatalogAttachment(_) => f.write_str("could not attach the application catalog"),
            Self::SupervisedLaunchRequired => f.write_str("start Lawn Shell through the compositor; no supervised render connection was supplied"),
            Self::NativeHostInactive => f.write_str("the compositor reports the Shell host is inactive"),
            Self::NativeHostRetired => f.write_str("the original Shell host or render connection was retired"),
            Self::NativeHostTimedOut => f.write_str("the compositor did not report a Shell host state before the startup deadline"),
            Self::SupervisedPublisherUnavailable => f.write_str("the compositor's scoped display publisher is unavailable"),
            Self::PassiveRootsUnavailable => f.write_str("scoped Dock or Panel could not open, was not accepted, or was withdrawn"),
            Self::SupervisedGeometryChanged => f.write_str("the compositor changed geometry during the display transaction"),
            Self::SupervisedMappingUnavailable => f.write_str("Shell host observed, but no verified display mapping is available for Dock and Panel"),
            Self::NativeConnectionUnavailable => {
                f.write_str("required Wayland render connection unavailable")
            }
            Self::NativeContractUnavailable => {
                f.write_str("required live Shell host contract unavailable")
            }
        }
    }
}
impl std::error::Error for StartupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Host(error) => Some(error),
            Self::InvalidCatalog(error)
            | Self::LauncherLayout(error)
            | Self::CatalogAttachment(error) => Some(error),
            _ => None,
        }
    }
}
impl From<HostError> for StartupError {
    fn from(error: HostError) -> Self {
        Self::Host(error)
    }
}

/// Name/roots/layout are prepared before platform construction. Not an
/// authentication token, installed service, presentation or readiness claim.
/// Fields are owned and private so the host cannot replace the preflight
/// request with a different ambient display or reload an arbitrary layout.
pub struct ProductionStartup {
    request: WindowingRequest,
    display: OsString,
    runtime_directory: OsString,
    layout: StartupLayout,
    catalog: CatalogInputs,
}

fn absolute_env(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}
fn selected_home() -> Option<PathBuf> {
    absolute_env("HOME").filter(|path| path != Path::new("/"))
}
fn user_directory(key: &str, suffix: &str, home: Option<&Path>) -> Result<PathBuf, StartupError> {
    absolute_env(key)
        .or_else(|| home.map(|home| home.join(suffix)))
        .ok_or(StartupError::MissingUserDirectory)
}
fn push_root(roots: &mut Vec<PathBuf>, root: PathBuf) {
    if !roots.contains(&root) {
        roots.push(root);
    }
}

/// Keep the legacy Lawn Launcher source precedence. In particular, an
/// explicit XDG_DATA_DIRS can contain lawn-session's private application
/// directory before system roots. Never replace it with Toolkit's defaults.
fn desktop_roots(home: Option<&Path>) -> Result<Vec<PathBuf>, StartupError> {
    let data_home = user_directory("XDG_DATA_HOME", ".local/share", home)?;
    let mut roots = vec![data_home.join("applications")];
    match env::var_os("XDG_DATA_DIRS").filter(|value| !value.is_empty()) {
        Some(dirs) => {
            for directory in env::split_paths(&dirs).filter(|path| path.is_absolute()) {
                push_root(&mut roots, directory.join("applications"));
            }
        }
        None => {
            // Documented historical launcher fallback only when no explicit
            // list exists. Relative/empty entries in supplied lists are ignored.
            push_root(
                &mut roots,
                data_home.join("flatpak/exports/share/applications"),
            );
            for directory in [
                "/var/lib/flatpak/exports/share/applications",
                "/usr/local/share/applications",
                "/usr/share/applications",
                "/var/lib/snapd/desktop/applications",
            ] {
                push_root(&mut roots, PathBuf::from(directory));
            }
        }
    }
    Ok(roots)
}
fn collation_locale() -> Result<String, StartupError> {
    for key in ["LC_ALL", "LC_COLLATE", "LANG"] {
        if let Some(value) = env::var_os(key).filter(|value| !value.is_empty()) {
            return value.into_string().map_err(|_| StartupError::InvalidLocale);
        }
    }
    // Same explicit POSIX default as the standalone Launcher.
    Ok("C".into())
}

/// Local identity of one App's startup failure sink, not a session/role token.
/// Its lifetime ends with the App, even if a stale observer retains a handle.
struct StartupLifetime {
    error: Rc<RefCell<Option<StartupError>>>,
    active: Rc<Cell<bool>>,
    #[cfg(all(feature = "dbus", feature = "native-output-inventory"))]
    lifecycle: Option<crate::display_geometry::ordinary_lifecycle::Observer>,
}
impl Global for StartupLifetime {}

/// A terminal failure recorder for the same startup transaction. A retained
/// observer can fail asynchronously after its registration callback returns.
/// Wrong App, expired lifetime and repeat reports are inert. This is not an
/// admission or readiness setter. Call after revoking the host's native
/// relations and releasing module borrows.
#[derive(Clone)]
pub struct StartupFailure(Weak<RefCell<Option<StartupError>>>);
impl StartupFailure {
    pub fn fail(&self, cx: &mut App, error: StartupError) -> bool {
        let Some(result) = self.0.upgrade() else {
            return false;
        };
        if !cx
            .try_global::<StartupLifetime>()
            .is_some_and(|lifetime| lifetime.active.get() && Rc::ptr_eq(&lifetime.error, &result))
        {
            return false;
        }
        shell_app::fail_host(cx, &result, error)
    }
}

fn desktop_names(environment: &GraphicalEnvironment) -> Result<Vec<String>, StartupError> {
    let desktops = environment
        .current_desktop
        .as_ref()
        .and_then(|value| value.to_str())
        .ok_or(StartupError::MissingDesktopNames)?
        .split(':')
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if desktops.is_empty() {
        return Err(StartupError::MissingDesktopNames);
    }
    Ok(desktops)
}

fn catalog_inputs(
    desktops: Vec<String>,
    home: Option<&Path>,
) -> Result<CatalogInputs, StartupError> {
    // Toolkit's existing Bundle search follows passwd home rather than
    // ambient HOME. Do not accept its '/' fallback on lookup failure.
    let bundle_home = paths::home();
    if !bundle_home.is_absolute() || bundle_home == Path::new("/") {
        return Err(StartupError::MissingUserDirectory);
    }
    let catalog = CatalogInputs {
        desktop_roots: desktop_roots(home)?,
        bundle_roots: application_bundle::applications_directories(),
        desktops,
        language: collation_locale()?,
        self_entries: [CLASSIC_ID, FULLSCREEN_ID].map(str::to_owned).into(),
    };
    catalog.validate().map_err(StartupError::InvalidCatalog)?;
    Ok(catalog)
}

fn optional_catalog_inputs(
    inputs: Result<CatalogInputs, StartupError>,
) -> Result<Option<CatalogInputs>, StartupError> {
    match inputs {
        Ok(inputs) => Ok(Some(inputs)),
        Err(
            error @ (StartupError::MissingUserDirectory
            | StartupError::MissingDesktopNames
            | StartupError::InvalidLocale
            | StartupError::InvalidCatalog(_)),
        ) => {
            // Inputs failed before reserving a registry owner. Leave the
            // catalogue unobserved, not an empty or fabricated snapshot.
            eprintln!("Lawn Shell: application catalogue unavailable: {error}");
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// The explicit ordinary diagnostic uses the same read-only installed-app
/// catalogue as the desktop; it acquires no session role or launch authority.
pub(crate) fn install_preview_catalog(
    cx: &mut App,
    environment: &GraphicalEnvironment,
) -> Result<(), StartupError> {
    let inputs = desktop_names(environment)
        .and_then(|desktops| catalog_inputs(desktops, selected_home().as_deref()));
    let Some(inputs) = optional_catalog_inputs(inputs)? else {
        return Ok(());
    };
    shell_app::start_application_catalog(cx, inputs).map_err(StartupError::CatalogAttachment)
}

#[cfg(all(
    feature = "native-frame-presentation",
    feature = "native-output-inventory",
    feature = "dbus"
))]
pub(crate) fn install_supervised_catalog(cx: &mut App) -> Result<(), StartupError> {
    // Called only after observing two actual accepted roots on the same
    // qualified session. Catalog input preflight is peripheral; the existing
    // role/geometry/owner transaction remains mandatory. No retry or second
    // catalogue; actual registry attachment failures still terminate.
    let inputs = desktop_names(&GraphicalEnvironment::detect())
        .and_then(|desktops| catalog_inputs(desktops, selected_home().as_deref()));
    let Some(inputs) = optional_catalog_inputs(inputs)? else {
        return Ok(());
    };
    crate::catalog_runtime::start_supervised(cx, inputs).map_err(StartupError::CatalogAttachment)
}

impl ProductionStartup {
    /// Prepare the ordinary named-socket user-session route. Inherited private
    /// socket/token launches require the separate real negotiated adapter.
    /// No service, writer handoff, scanner, platform or window starts here.
    pub fn prepare() -> Result<Self, StartupError> {
        shell_app::process_launch_preflight()?;
        let environment = GraphicalEnvironment::detect();
        let display = environment
            .wayland_display
            .clone()
            .ok_or(HostError::MissingWayland)?;
        let runtime_directory = environment
            .xdg_runtime_dir
            .clone()
            .filter(|value| Path::new(value).is_absolute())
            .ok_or(StartupError::MissingRuntimeDirectory)?;
        let desktops = desktop_names(&environment)?;
        let request = shell_app::wayland_request(environment)?;
        let home = selected_home();
        let config_home = user_directory("XDG_CONFIG_HOME", ".config", home.as_deref())?;
        let catalog = catalog_inputs(desktops, home.as_deref())?;
        let layout = Paths::new(config_home)
            .and_then(|paths| paths.load_startup_layout())
            .map_err(StartupError::LauncherLayout)?;
        Ok(Self {
            request,
            display,
            runtime_directory,
            layout,
            catalog,
        })
    }

    /// Run the existing single GPUI App with the prepared layout. The required
    /// callback attaches the actual same-connection observer and owns its
    /// lifetime. It receives catalog inputs by move, to start exactly once
    /// when real admission permits. Returning Ok means the callback attached,
    /// not that roles/session/catalog/frame are ready. While waiting, no new
    /// scanner, role, service or arbitrary retries are created here.
    pub fn run(
        self,
        attach: impl FnOnce(&mut App, CatalogInputs, StartupFailure) -> Result<(), StartupError>
        + 'static,
    ) -> Result<(), StartupError> {
        shell_app::process_launch_preflight()?;
        let Self {
            request,
            display,
            runtime_directory,
            layout,
            catalog,
        } = self;
        let result = Rc::new(RefCell::new(None));
        let failure = StartupFailure(Rc::downgrade(&result));
        let active = Rc::new(Cell::new(true));
        let lifetime = StartupLifetime {
            error: result.clone(),
            active: active.clone(),
            #[cfg(all(feature = "dbus", feature = "native-output-inventory"))]
            lifecycle: None,
        };
        let attached = Rc::new(Cell::new(false));
        let callback_attached = attached.clone();
        let outcome = shell_app::run_host(request, layout, result, move |cx| {
            // Require a live connected route if GPUI calls us at all.
            // Exact routing equality only; no authority from socket/name.
            let Some(actual) = cx.graphical_environment() else {
                return Err(StartupError::NativeConnectionUnavailable);
            };
            if actual.wayland_display.as_ref() != Some(&display)
                || actual.xdg_runtime_dir.as_ref() != Some(&runtime_directory)
                || actual.x11_display.is_some()
            {
                return Err(StartupError::NativeConnectionUnavailable);
            }
            // Native builds can also observe the route actually selected by
            // this current rendering connection, independently of the
            // environment. This is the existing named-only startup: reject
            // absent, retired or inherited-route evidence. This observation
            // neither identifies the peer nor admits any Shell role.
            #[cfg(any(
                feature = "native-output-inventory",
                feature = "native-frame-presentation"
            ))]
            if cx
                .wayland_connection_observation()
                .and_then(|connection| connection.route())
                != Some(gpui::WaylandConnectionRoute::NamedSocket)
            {
                return Err(StartupError::NativeConnectionUnavailable);
            }
            if cx.has_global::<StartupLifetime>() {
                return Err(HostError::AlreadyInstalled.into());
            }
            cx.set_global(lifetime);
            attach(cx, catalog, failure)?;
            callback_attached.set(true);
            Ok(())
        });
        active.set(false);
        outcome?;
        if attached.get() {
            Ok(())
        } else {
            Err(StartupError::NativeConnectionUnavailable)
        }
    }

    /// Native production host seam: the caller supplies its existing,
    /// independently verified user session bus connection. A unique name
    /// alone cannot identify that bus. Retain exactly one advisory observation task
    /// in this App's startup lifetime, before handing the read-only reader
    /// and other startup resources to the actual host. Returning from the
    /// callback, or receiving a positive advisory, grants no role, lock,
    /// presentation or dispatch authority.
    #[cfg(all(feature = "dbus", feature = "native-output-inventory"))]
    pub fn run_with_session_bus(
        self,
        connection: zbus::Connection,
        attach: impl FnOnce(
            &mut App,
            CatalogInputs,
            StartupFailure,
            crate::display_geometry::ordinary_lifecycle::AdvisoryLifecycle,
        ) -> Result<(), StartupError>
        + 'static,
    ) -> Result<(), StartupError> {
        if connection.unique_name().is_none() || connection.is_closed() {
            return Err(StartupError::NativeContractUnavailable);
        }
        self.run(move |cx, catalog, failure| {
            if !cx
                .global_mut::<crate::shell_modules::ShellModules>()
                .install_panel_tray(connection.clone())
            {
                return Err(HostError::AlreadyInstalled.into());
            }
            let (observer, reader) =
                crate::display_geometry::ordinary_lifecycle::Observer::start(cx, connection)
                    .ok_or(StartupError::NativeContractUnavailable)?;
            // StartupLifetime was just installed by the same run callback.
            // No duplicate observation owner or alternate UI event loop.
            let lifetime = cx.global_mut::<StartupLifetime>();
            if lifetime.lifecycle.is_some() {
                return Err(HostError::AlreadyInstalled.into());
            }
            lifetime.lifecycle = Some(observer);
            attach(cx, catalog, failure, reader)
        })
    }
}

#[cfg(all(
    test,
    feature = "native-frame-presentation",
    feature = "native-output-inventory",
    feature = "dbus"
))]
mod tests {
    use super::*;

    #[test]
    fn absent_catalog_preflight_leaves_the_source_unobserved() {
        for failure in [
            StartupError::MissingUserDirectory,
            StartupError::MissingDesktopNames,
            StartupError::InvalidLocale,
            StartupError::InvalidCatalog(io::Error::new(io::ErrorKind::InvalidInput, "roots")),
        ] {
            assert!(optional_catalog_inputs(Err(failure)).unwrap().is_none());
        }
        let empty = CatalogInputs {
            desktop_roots: vec!["/usr/share/applications".into()],
            bundle_roots: vec![],
            desktops: vec!["Lawn".into()],
            language: "C".into(),
            self_entries: vec![CLASSIC_ID.into()],
        };
        assert!(empty.validate().is_ok());
        let verified = optional_catalog_inputs(Ok(empty)).unwrap().unwrap();
        assert_eq!(verified.desktops, ["Lawn"]);
        assert_eq!(
            verified.desktop_roots,
            [PathBuf::from("/usr/share/applications")]
        );
    }

    #[test]
    fn native_and_single_registry_failures_remain_terminal() {
        for failure in [
            StartupError::NativeHostRetired,
            StartupError::SupervisedMappingUnavailable,
            StartupError::SupervisedPublisherUnavailable,
            StartupError::PassiveRootsUnavailable,
            HostError::AlreadyInstalled.into(),
            StartupError::CatalogAttachment(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "registry",
            )),
        ] {
            assert!(optional_catalog_inputs(Err(failure)).is_err());
        }
    }
}

// SPDX-License-Identifier: GPL-3.0-only
//! Diagnostics only. The harness creates the private server. These checks
//! prevent accidental reuse of a desktop; they do not authenticate a session.
use std::{
    ffi::{OsStr, OsString},
    fs,
    os::unix::fs::{FileTypeExt, PermissionsExt},
    path::{Path, PathBuf},
};

pub(super) fn private_target(
    socket: &Path,
    env: impl Fn(&str) -> Option<OsString>,
) -> Result<PathBuf, &'static str> {
    let runtime = env("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .ok_or("missing private runtime")?;
    // Under /tmp only: never accept the installed user's XDG_RUNTIME_DIR.
    if runtime.parent() != Some(Path::new("/tmp"))
        || !runtime
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|n| n.starts_with("lawn-shell-smoke."))
        || fs::canonicalize(&runtime).as_deref().ok() != Some(runtime.as_path())
        || !fs::symlink_metadata(&runtime)
            .is_ok_and(|m| m.is_dir() && m.permissions().mode() & 0o777 == 0o700)
        || socket.parent() != Some(runtime.as_path())
        || fs::canonicalize(socket).as_deref().ok() != Some(socket)
        || !fs::symlink_metadata(socket).is_ok_and(|m| m.file_type().is_socket())
    {
        return Err("expected an explicit socket in the private smoke runtime");
    }
    for name in [
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "WAYLAND_SOCKET",
        "XDG_ACTIVATION_TOKEN",
        "SWAYSOCK",
        "DBUS_STARTER_ADDRESS",
        "DBUS_STARTER_BUS_TYPE",
    ] {
        if env(name).is_some() {
            return Err("inherited desktop or bus environment");
        }
    }
    for (key, child) in [
        ("HOME", "home"),
        ("XDG_CACHE_HOME", "cache"),
        ("XDG_CONFIG_HOME", "config-home"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_STATE_HOME", "state"),
    ] {
        let dir = runtime.join(child);
        if env(key).as_deref() != Some(dir.as_os_str())
            || !fs::symlink_metadata(&dir)
                .is_ok_and(|m| m.is_dir() && m.permissions().mode() & 0o777 == 0o700)
        {
            return Err("expected private smoke home directories");
        }
    }
    for (key, name) in [
        ("DBUS_SESSION_BUS_ADDRESS", "no-session-bus"),
        ("DBUS_SYSTEM_BUS_ADDRESS", "no-system-bus"),
    ] {
        let path = runtime.join(name);
        let Some(address) = path.to_str().map(|s| format!("unix:path={s}")) else {
            return Err("invalid private bus path");
        };
        if env(key).as_deref() != Some(OsStr::new(&address))
            || !fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            return Err("smoke requires absent private bus endpoints");
        }
    }
    Ok(runtime)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::BTreeMap,
        os::unix::{fs::symlink, net::UnixListener},
    };

    #[test]
    fn only_explicit_private_socket_and_absent_bus_pass() {
        let runtime = tempfile::Builder::new()
            .prefix("lawn-shell-smoke.")
            .tempdir_in("/tmp")
            .unwrap();
        let root = runtime.path();
        fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
        let socket = root.join("wayland-1");
        let _server = UnixListener::bind(&socket).unwrap();
        let mut vars = BTreeMap::<&str, OsString>::new();
        vars.insert("XDG_RUNTIME_DIR", root.into());
        for (key, child) in [
            ("HOME", "home"),
            ("XDG_CACHE_HOME", "cache"),
            ("XDG_CONFIG_HOME", "config-home"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_STATE_HOME", "state"),
        ] {
            let dir = root.join(child);
            fs::create_dir(&dir).unwrap();
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
            vars.insert(key, dir.into());
        }
        for (key, name) in [
            ("DBUS_SESSION_BUS_ADDRESS", "no-session-bus"),
            ("DBUS_SYSTEM_BUS_ADDRESS", "no-system-bus"),
        ] {
            vars.insert(
                key,
                format!("unix:path={}", root.join(name).display()).into(),
            );
        }
        assert_eq!(
            private_target(&socket, |k| vars.get(k).cloned()),
            Ok(root.into())
        );
        let alias = root.join("alias");
        symlink(&socket, &alias).unwrap();
        assert!(private_target(&alias, |k| vars.get(k).cloned()).is_err());
        assert!(private_target(Path::new("wayland-1"), |k| vars.get(k).cloned()).is_err());
        for (key, value) in [
            ("DISPLAY", ":1"),
            ("WAYLAND_SOCKET", "3"),
            ("WAYLAND_DISPLAY", "wayland-1"),
            ("XDG_ACTIVATION_TOKEN", "test"),
            ("HOME", "/"),
            (
                "DBUS_SYSTEM_BUS_ADDRESS",
                "unix:path=/run/dbus/system_bus_socket",
            ),
        ] {
            assert!(
                private_target(&socket, |k| if k == key {
                    Some(value.into())
                } else {
                    vars.get(k).cloned()
                })
                .is_err(),
                "{key}"
            );
        }
        let _bus = UnixListener::bind(root.join("no-session-bus")).unwrap();
        assert!(private_target(&socket, |k| vars.get(k).cloned()).is_err());
    }
}

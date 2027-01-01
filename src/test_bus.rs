// SPDX-License-Identifier: GPL-3.0-only
use std::{fs, time::Duration};
use zbus::Connection;

/// Private daemon fixture. The address is exclusively constructed here from a
/// freshly created mode-0700 directory, never from caller environment. No
/// service activation directories or inherited session settings are used.
pub(crate) struct PrivateDaemon {
    child: std::process::Child,
    _directory: tempfile::TempDir,
    address: String,
}
impl PrivateDaemon {
    pub(crate) fn spawn() -> Self {
        use std::{
            io::{BufRead, BufReader},
            os::unix::fs::{FileTypeExt, PermissionsExt},
            process::{Command, Stdio},
            sync::mpsc,
        };
        let directory = tempfile::Builder::new()
            .prefix("lawn-shell-bus-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        assert_eq!(
            fs::metadata(directory.path()).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let socket = directory.path().join("bus.sock");
        let config = directory.path().join("bus.conf");
        let address = format!("unix:path={}", socket.display());
        // This bus is local to a private directory, has EXTERNAL auth and no
        // activation directories. The permissive policy is fixture-only.
        fs::write(
            &config,
            format!(
                r#"<busconfig>
  <type>session</type>
  <listen>{address}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow user="*"/>
    <allow own="*"/>
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
  </policy>
</busconfig>"#
            ),
        )
        .unwrap();
        let child = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", config.display()))
            .args(["--nofork", "--print-address=1"])
            .env_clear()
            // Even implementation-specific transient directories stay in
            // this fixture; never inherit the desktop's home/runtime paths.
            .env("HOME", directory.path())
            .env("XDG_RUNTIME_DIR", directory.path())
            .env("XDG_CONFIG_HOME", directory.path())
            .env("XDG_DATA_HOME", directory.path())
            .env("XDG_CACHE_HOME", directory.path())
            .env("TMPDIR", directory.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("fixture requires dbus-daemon and AF_UNIX support");
        // Install kill/wait guard before startup handshake can fail.
        let mut fixture = Self {
            child,
            _directory: directory,
            address,
        };
        let stdout = fixture.child.stdout.take().unwrap();
        let (send, receive) = mpsc::sync_channel(1);
        let reader = std::thread::spawn(move || {
            let mut line = String::new();
            let result = BufReader::new(stdout).read_line(&mut line).map(|_| line);
            let _ = send.send(result);
        });
        let printed = receive
            .recv_timeout(Duration::from_secs(5))
            .expect("private daemon readiness timeout")
            .expect("private daemon readiness read");
        reader.join().unwrap();
        let printed = printed.trim();
        assert!(
            printed == fixture.address
                || printed
                    .strip_prefix(&fixture.address)
                    .is_some_and(|suffix| suffix.starts_with(",guid=")),
            "unexpected fixture daemon address: {printed}"
        );
        assert!(
            fs::symlink_metadata(socket)
                .unwrap()
                .file_type()
                .is_socket()
        );
        fixture
    }
    pub(crate) fn builder(&self) -> zbus::connection::Builder<'_> {
        zbus::connection::Builder::address(self.address.as_str()).unwrap()
    }
    pub(crate) async fn connect(&self) -> Connection {
        self.builder().build().await.unwrap()
    }
}
impl Drop for PrivateDaemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

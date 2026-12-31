# Lawn Shell

Lawn Shell is the Rust desktop shell for Medusa OS: **one executable (`lawn-shell`), one process, and one shared UI runtime**. Individual shell features are internal modules with independent state and explicit interfaces.

## Responsibilities

```text
lawn-compositor (separate system process)
  Wayland, window management, input, outputs, surface lifecycle,
  scene, rendering, materials, frame capture
          │ documented client protocols
          ▼
lawn-shell (one process, shared Toolkit/Wayland/UI runtime)
  notifications → OSD → Control Center
  launcher, clipboard history, screenshot UI, Dock, Panel (later modules)
```

The compositor does not depend on this shell. The shell uses client-side Wayland and Lawn Toolkit, not the compositor source tree. Restarting the shell must not stop the compositor or user applications.

## Components

| Module | Status |
|---|---|
| Notifications (banner, center, DND, history, freedesktop API) | State, D-Bus adapter and compatible storage implemented; runtime and presentation in development |
| OSD | Planned after notification acceptance |
| Control Center | Planned after OSD |
| Launcher, clipboard history, screenshot UI, Dock, Panel | Planned; existing external components are unchanged |

The migration is based on the reviewed Lawn Compositor snapshot `3b2dad0c87e13a240acd3f4da1e8bd651538a321`; original Cutefish behavior is a reference for missing functionality. Source attribution and licenses will be retained with the individual transferred modules.

## Build and run

The workspace pins Rust 1.100.1 and Lawn Toolkit 85f7dcd1. On Linux with the
standard GPUI Fast Wayland build dependencies installed:

```sh
cargo build --locked
cargo test --locked --no-default-features
cargo test --locked --no-default-features --features dbus-tests
cargo test --locked
cargo run --locked -- --version
```

The initial executable is a scaffold; the notification runtime is not enabled
until its modules and initialization paths have been verified.

The isolated tests cover model lifecycle, D-Bus wire behavior and legacy history/settings fixtures. Real session ownership and native surfaces are not yet verified. Do not start a second owner of `org.freedesktop.Notifications` in a real desktop session. Native UI will use Wayland LayerShell, not ordinary application windows.

## Known boundaries

No X11/XWayland, DRM/KMS, window manager, or compositor renderer is implemented here. Session lock, secure input and authoritative output geometry must use real supported compositor/session contracts; missing authority is an explicit limitation, not a guessed state. Existing Lawn Compositor, Dock and Panel repositories are not modified by this migration.

### Presentation authority required for migration

The existing ScreenSaver `GetActive` / `ActiveChanged` interface reports
blocked state, not a complete, authenticated active-session and output
lifecycle. A normal LayerShell window role is not authorization to show
private notification content. Before enabling live banners or the center,
Lawn Shell needs the following read-only contract from the existing
session/compositor owner (not a new window manager):

- An authenticated current session identity, generation and ordered revision,
  with active/unlocked, locking, locked, inactive and unknown states. Only
  active + unlocked permits presentation. An initial snapshot, owner loss,
  disconnect, lock transition and session replacement must invalidate the
  previous admission. The compositor must remain responsible for preventing
  presentation/input leakage during the transition itself.
- Current output identity and revision mapped to the selected native Wayland
  display, its logical work area (including panel reservation), scale and
  transform. Removal, reconfiguration and owner changes revoke the old
  geometry. The shell does not infer the mapping from a display name.
- Each visible frame locally binds that session revision and output revision
  to the configured LayerShell surface, current rendered rows, and item
  generations. On revocation, display failure or replacement, old callbacks
  cannot activate or dismiss an item. Timers only start for actually shown
  banners.

Until there is supported evidence for this contract, the live UI must remain
hidden. A synthetic fixture may exercise layout and controls but cannot prove
session security or real compositor compatibility. No change to the
compositor is included in this repository.

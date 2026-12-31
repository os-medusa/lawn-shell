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
| Notifications (banner, center, DND, history, freedesktop API) | In development; first milestone |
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
cargo test --locked
cargo run --locked -- --version
```

The initial executable is a scaffold; the notification runtime is not enabled
until its modules and initialization paths have been verified.

The initial test environment will be isolated and headless. Do not start a second owner of `org.freedesktop.Notifications` in a real desktop session. Native UI will use Wayland LayerShell, not ordinary application windows.

## Known boundaries

No X11/XWayland, DRM/KMS, window manager, or compositor renderer is implemented here. Session lock, secure input and authoritative output geometry must use real supported compositor/session contracts; missing authority is an explicit limitation, not a guessed state. Existing Lawn Compositor, Dock and Panel repositories are not modified by this migration.

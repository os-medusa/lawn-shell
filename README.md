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
| Notifications (banner, center, DND, history, freedesktop API) | Model, D-Bus, history, DND, grouped center and thumbnails implemented and fixture-tested; live session integration pending |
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
cargo test --locked --features ui-tests,dbus-tests
cargo run --locked -- --version
```

For the optional original native short-date formatter, install ICU4C development files and pkg-config (Debian/Ubuntu: `libicu-dev`, `pkg-config`), then run `cargo build --locked --features native-locale`. Its deterministic native tests use `TZ=UTC LC_ALL=C cargo test --locked --no-default-features --features native-locale`.

The executable currently exposes help and version only. The module service
can be exercised with isolated fixtures; normal startup is deliberately not
enabled until the presentation authority contract below is available and
the actual native UI lifecycle is verified.

The isolated tests cover model lifecycle, D-Bus wire behavior, serial service
cancellation and failure, legacy history/settings, installed application
projection, storage exclusivity and presentation fencing. Native GPUI test
fixtures additionally cover stacked banner geometry, grouped center expansion,
markup, timestamps, thumbnail layout and the single shared Toolkit host.
The test-only D-Bus features do not enter the default build. The opt-in
migration ownership
fixture requires `dbus-daemon` and Unix-socket support. It spawns its own isolated
daemon with a unique fixture socket, never the desktop session bus:

```sh
cargo test --locked --no-default-features --features dbus-tests --lib \
  notification::service::tests::isolated_private_daemon_migration_acceptance -- --ignored --exact
```

This fixture cannot run in the restricted cloud sandbox and does not establish
compatibility with a running legacy compositor. Real session ownership and
native surfaces are not yet verified. Do not
start a second owner of `org.freedesktop.Notifications` in a real desktop
session. Native UI will use Wayland LayerShell, not ordinary application
windows.

## Known boundaries

No X11/XWayland, DRM/KMS, window manager, or compositor renderer is implemented here. Session lock, secure input and authoritative output geometry must use real supported compositor/session contracts; missing authority is an explicit limitation, not a guessed state. Existing Lawn Compositor, Dock and Panel repositories are not modified by this migration.

### Current compatibility limitations

- Legacy history and notification settings use the original Cutefish paths.
  Both D-Bus names are reserved before the storage lease or settings/history
  are opened. The cooperative lease prevents a replacement Lawn Shell from
  writing during an old shell's unfinished storage job, including after a
  bus disconnect. It does not lock unrelated legacy compositor writers. The pinned
  legacy history constructor independently starts a read and cache prune,
  before D-Bus service registration. A real cutover requires independent
  proof that the deployed legacy notification writer has stopped and all its
  storage work has drained, without stopping the compositor or user
  applications. Successful name acquisition alone is not that proof.
- The application settings projection only resolves existing policy keys
  against installed desktop entries. It does not authenticate the sender
  from app-name or desktop-entry hints; symlink-exported entries and new
  per-app registration are not yet supported.
- Notification text supports a bounded visual markup subset, without link
  activation or source-path loading. Inline image hints are accepted only as
  validated raw pixel tuples (at most 1 MiB retained per queued notification),
  normalized into private PNG thumbnails. Cache reads and new writes are
  bounded and descriptor-scoped; only exact current-instance files can be
  cleaned after durable history commit. Ambiguous writes may leave orphans.
  Inline thumbnails are rendered from immutable, validated in-memory pixels
  in native test fixtures; external image paths and URL loading are not
  supported. Optional image/link capabilities are not advertised in a live
  service based only on fixture results. Historical records never acquire
  live action authority from persisted IDs or sender strings.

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

The pinned GPUI Fast Wayland backend handles actual LayerShell configure
and close events internally. Its public window visibility and next-frame
hooks are not, by themselves, an exact receipt that a particular content
frame reached the compositor; the next-frame callback runs before the
subsequent draw/present in the pinned source. The native host must use a
supported configure/render/input receipt or an explicitly verified
equivalent before authorizing frame-specific callbacks.

Until there is supported evidence for this contract, the live UI must remain
hidden. A synthetic fixture may exercise layout and controls but cannot prove
session security or real compositor compatibility. No change to the
compositor is included in this repository.

## Migration order after notifications

Implementation of the next modules starts only after notification integration
has been verified on the supported session and Toolkit contracts.

- **OSD:** extract the state, timeout and icon/level presentation from
  `src/shell/osd/` and retain `org.cutefish.Osd` compatibility. The
  existing owners remain responsible for actual volume, brightness and
  input changes. The module uses the shared UI runtime and session fence.
- **Control Center:** port state projections and native panel views from
  `src/shell/controlcenter/` against existing system service APIs. Validate
  each real service's authorization and confirmed state; do not duplicate
  privileged network, audio, power or display services.
- **Clipboard history (plan only):** preserve the source's
  `ClipboardStore`/history projection and picker semantics, its 200-entry
  default and 16 MiB payload cap, including the password-manager hint
  exclusion. Move history storage and UI only; selection access and paste
  delivery remain mediated by an authorized session/Wayland contract. A
  selection-change generation, active unlocked session and exact reviewed
  picker entry must remain current at delivery. No background cross-session
  clipboard reads, file dereferencing from URI lists, or synthetic input
  outside the compositor's existing policy.
- **Screenshot UI (plan only):** transfer selection and toolbar state,
  destination choice and result notifications from `src/shell/screenshot/`.
  Keep capture and output mapping in the compositor and retain the current
  authorization and session-epoch checks. The pinned native runtime only
  supports full-screen capture; partial-screen/recording UI remains
  unavailable until supported capture contracts exist. Do not add a second
  DRM/capture renderer or advertise unsupported modes.
- **Launcher, Dock, Panel:** later independent internal module migrations;
  preserve the compositor's external surface/task contracts and keep the
  existing repositories unchanged until their respective migrations are
  explicitly authorized and verified.

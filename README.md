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
  notifications, OSD, Control Center, launcher,
  clipboard history, screenshot UI, Dock, Panel
```

The compositor does not depend on this shell. The shell uses client-side Wayland and Lawn Toolkit, not the compositor source tree. Restarting the shell must not stop the compositor or user applications.

## Components

| Module | Status |
|---|---|
| Notifications (banner, center, DND, history, freedesktop API) | Model, D-Bus, history, DND, grouped center and thumbnails implemented and fixture-tested; live session integration pending |
| OSD | Internal migration in progress |
| Control Center | Internal migration in progress |
| Launcher | Internal migration in progress |
| Clipboard history | Internal migration in progress |
| Screenshot UI | Internal migration in progress |
| Dock and Panel | Internal migration in progress; existing external components unchanged |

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
  applications. Successful name acquisition alone is not that proof. The
  history revision checks reject ordinary external changes before a write
  or image cleanup; they are not an atomic lock against a competing writer.
- The application settings projection only resolves existing policy keys
  against installed desktop entries. It does not authenticate the sender
  from app-name or desktop-entry hints; symlink-exported entries and new
  per-app registration are not yet supported. A mode edit cannot recreate
  an application group already removed from the freshly parsed settings;
  concurrent changes during Toolkit's own sync are not an atomic transaction.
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
- A focused center accepts unmodified Escape in native UI fixtures.
  Outside-click dismissal and group-wide confirmation from a collapsed
  card still require the verified native input/visibility lifecycle; the
  collapsed card currently dismisses its lead row only.

### Presentation authority required for migration

The pinned ScreenSaver and GPUI Wayland interfaces do not establish the
required complete session/output and exact presented-frame lifecycle. The
live notification UI remains disabled. See the [notification integration
contract requirements](docs/notification-integration.md) for the missing
facts, ownership handoff, shared resource lifecycle, integration gates and
questions to align with Lawn Auth after the compositor merges.

## Module migration and acceptance

The internal modules are developed independently and can be implemented and
fixture-tested before live notification integration is accepted. Missing
external contracts are recorded, not replaced with guessed authority. Normal
startup, native presentation and real system actions remain gated on verified
session, output, service-ownership and module-specific contracts. An isolated
model or rendered fixture is not evidence of a deployed desktop integration.

- **OSD:** extract the state, timeout and icon/level presentation from
  `src/shell/osd/` and retain `org.cutefish.Osd` compatibility. The
  existing owners remain responsible for actual volume, brightness and
  input changes. The module uses the shared UI runtime and session fence.
- **Control Center:** port state projections and native panel views from
  `src/shell/controlcenter/` against existing system service APIs. Validate
  each real service's authorization and confirmed state; do not duplicate
  privileged network, audio, power or display services.
- **Clipboard history:** preserve the source's
  `ClipboardStore`/history projection and picker semantics, its 200-entry
  default and 16 MiB payload cap, including the password-manager hint
  exclusion. Move history storage and UI only; selection access and paste
  delivery remain mediated by an authorized session/Wayland contract. A
  selection-change generation, active unlocked session and exact reviewed
  picker entry must remain current at delivery. No background cross-session
  clipboard reads, file dereferencing from URI lists, or synthetic input
  outside the compositor's existing policy.
- **Screenshot UI:** transfer selection and toolbar state,
  destination choice and result notifications from `src/shell/screenshot/`.
  Keep capture and output mapping in the compositor and retain the current
  authorization and session-epoch checks. The pinned native runtime only
  supports full-screen capture; partial-screen/recording UI remains
  unavailable until supported capture contracts exist. Do not add a second
  DRM/capture renderer or advertise unsupported modes.
- **Launcher, Dock, Panel:** independent internal module migrations;
  preserve the compositor's external surface/task contracts and keep the
  existing component repositories unchanged by this migration.

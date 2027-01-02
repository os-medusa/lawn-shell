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

The shared GPUI App installs one dormant ShellModules Global once. It owns
local module models and one shared application Catalog. Catalog observations
project the same current generation into Launcher/Dock and read-only existing
notification settings; there is no duplicate registry scan. With D-Bus support
the shared scheduler clock and worker retain one App executor and monotonic
origin. Each owner awaits its own work, not a global unrelated-job lock. No
service, file, native role or event loop is started by this installation.

## Components

| Module | Status |
|---|---|
| Notifications | Model, D-Bus, history, DND, grouped center and thumbnails; synthetic UI/transport fixtures, live ownership pending |
| OSD | Floating and attached level/content projections and local gesture fencing; no real role/device dispatch |
| Control Center | Source-informed state, grouped/expanded layout, stock Toolkit control fixtures; real service adapters and native role pending |
| Launcher | Internal model, layout/config codec and Classic/FullScreen stock view; catalog owner adapter available; native host activation/legacy handoff pending |
| Clipboard history | Local validated codec/picker/store and native synthetic view; actual authorized selection delivery and ownership pending |
| Screenshot UI | Local capture-mode/selection/result fencing and stock toolbar/selection fixtures; real capture remains compositor-owned |
| Dock and Panel | Task/status/menu models, native role options, stock strip and calendar/clock fixtures; supervised native integration pending |

The migration is based on the reviewed Lawn Compositor snapshot `3b2dad0c87e13a240acd3f4da1e8bd651538a321`; original Cutefish behavior is a reference for missing functionality. Source attribution and licenses will be retained with the individual transferred modules.

## Build and run

The workspace pins Rust 1.100.1. Lawn Toolkit follows its Git `main` branch.
The local, generated `Cargo.lock` records the exact dependency graph and Git
commit; it is not tracked in source control. Ordinary builds use
stock GPUI Fast 0.1.24; native frame feedback and exact output inventory are
not enabled by default. On Linux with the
standard GPUI Fast Wayland build dependencies installed:

```sh
./scripts/build-stock
cargo test --locked --no-default-features
cargo test --locked --no-default-features --features dbus-tests
cargo test --locked
cargo test --locked --features ui-tests,dbus-tests
cargo run --locked -- --version
```

For development, `./scripts/build-stock` (Bash and Python 3.11+) generates the
local `Cargo.lock` once on a clean checkout, otherwise reconciles it only when
`Cargo.toml` requires it. It then runs `cargo build --locked`.
On subsequent normal online builds it compares the locked Toolkit commit with its
published `main` branch. When it has moved, Cargo refreshes that dependency
with a source-qualified `cargo update -p … --precise <observed-commit>`.
An unchanged upstream does not trigger a new resolution.
Other dependencies retain their lock versions unless Cargo needs to change them
to resolve the manifest or the selected update. There is no blanket update.
Stock build options such as `--release` and `--features native-locale` are forwarded.
Lock resolution includes every target; the fetch downloads host dependencies,
and a cross-target build can download its additional locked dependencies.
`--offline`, `--locked`, and `--frozen` bypass preparation and go directly to
Cargo, avoiding downloads for unselected features. Offline builds may reconcile
a stale manifest from the cache; locked/frozen builds never change the lock.
Plain `cargo build` reconciles stale manifests but does not refresh a moving
Git dependency already in the lockfile.
Do not commit the local lock. `./scripts/build-stock --sync-only` creates it
when absent, or reconciles the existing lock without chasing moving branches.
Stock source validation resolves once in a dedicated job, stores the exact lock
with its source commit, tree and digest, and supplies that same artifact to both build
jobs; all locked steps compare back to it. To rerun resolution, rerun all jobs.
For a packaged release, retain the generated lock with its original source commit, tree and SHA-256
as an exact build input and publication receipt; verify them before reproducible locked
builds rather than resolving again. The package publisher must support this
handoff before using lockless sources. Native GPUI uses a separate disposable
[overlay lock](docs/native-frame-presentation.md), never copied into the
canonical local or released lock.

For the optional original native short-date formatter, install ICU4C development files and pkg-config (Debian/Ubuntu: `libicu-dev`, `pkg-config`), then run `./scripts/build-stock --features native-locale` for development, or
`cargo build --locked --features native-locale` to reproduce the retained lock. Its deterministic native tests use `TZ=UTC LC_ALL=C cargo test --locked --no-default-features --features native-locale`.

The optional, unmounted [native frame feedback adapter](docs/native-frame-presentation.md)
and optional `native-output-inventory` require explicitly prepared GPUI
overlays. Ordinary builds do not use them. A deployable native host must use
both features with the exact pinned overlays.

The ordinary GUI build also supports `./target/debug/lawn-shell --preview`
on an existing Wayland desktop. This regular application window presents
the existing Dock and Panel visual components with local read-only Lawn
preferences and the installed-app catalogue, without desktop roles, task
state, launches or a session service.
The stock executable cannot start a desktop session. With both native features,
no arguments start a supervised host handshake on GPUI's existing Wayland
connection. If GPUI did not capture an inherited transport, startup fails before
opening any named display; later windowing-mode changes are disabled for this
host. A current host must publish the scoped display-service identity and its
selected outputs on that same renderer. The Shell checks the real bus owner
and lifecycle before and after two display-geometry reads around a native
output barrier. Only matching snapshots can open the passive Dock and Panel.
Their separate server acceptances do not transfer input, reserve screen space
or authorize replacing the desktop. Existing components remain in use until
the compositor/session and package rollout are qualified. The named-Wayland `ProductionStartup` API and the
explicit preview are separate from this handshake.

The isolated tests cover model lifecycle, D-Bus wire behavior, serial service
cancellation and failure, legacy history/settings, installed application
projection, storage exclusivity and presentation fencing. Native GPUI test
fixtures additionally cover stacked banner geometry, grouped center expansion,
markup, timestamps, thumbnail layout and the single shared Toolkit host.
The [stock source validation workflow](.github/workflows/source-validation.yml)
checks locked neutral, D-Bus and stock GPUI test builds, strict Clippy and the
default Wayland-only backend graph. The [hosted stock GUI job](https://github.com/os-medusa/lawn-shell/actions/runs/53022251387/job/164178049179)
for validation commit `53a3ec1` passed 599 tests and built the default executable.
Its CLI smoke checks help/version and refusal of normal startup and unknown
options, without starting a session or service.

The test-only D-Bus features do not enter the default build. Fifteen private
transport tests remain intentionally ignored in ordinary suites to isolate
intermittent multi-test P2P stalls. The separate
[private transport validation workflow](.github/workflows/private-transport-validation.yml)
runs each in its own process with a timeout and no retries. The
[hosted isolated job](https://github.com/os-medusa/lawn-shell/actions/runs/53024721837/job/164186267098)
for validation commit `6f1402f` passed all 15/15: 14 private in-memory
Channel tests and the migration ownership fixture. The historical private-transport and notification-migration workflows require
their original source checkout with its tracked lock; they are not fresh
lockless-main validation lanes. No new diagnostics are enabled here.

The migration fixture requires `dbus-daemon` and Unix-socket support. It
spawns its own isolated daemon with a unique fixture socket, never the
desktop session bus:

```sh
cargo test --locked --no-default-features --features dbus-tests --lib \
  notification::service::tests::isolated_private_daemon_migration_acceptance -- --ignored --exact
```

These fixtures use synthetic data without contacting a desktop session or
system bus, accessing real devices, or performing a deployed legacy-writer
handoff. They do not verify real-session ownership
or native Wayland presentation. Do not start a second owner of
`org.freedesktop.Notifications` in a real desktop session. Native UI will use
Wayland LayerShell, not ordinary application windows.

## Known boundaries

No X11/XWayland, DRM/KMS, window manager, or compositor renderer is implemented here. Session lock, secure input and authoritative output geometry must use real supported compositor/session contracts; missing authority is an explicit limitation, not a guessed state. Existing Lawn Compositor, Dock and Panel repositories are not modified by this migration.

### Current compatibility limitations

- Legacy history and notification settings use the original Cutefish paths.
  Both D-Bus names are reserved before the storage lease or settings/history
  are opened. The cooperative lease prevents a replacement Lawn Shell from
  writing during an old shell's unfinished storage job, including after a
  bus disconnect. It does not lock noncooperating legacy writers. The reviewed
  compositor main [`384f249`](https://github.com/os-medusa/lawn-compositor/commit/384f24991a75d17f6428cd6e7796ddfe544499a7)
  does not instantiate a legacy notification/history owner in its canonical
  native startup; notification migration and single-writer coordination
  belong to Lawn Shell and the session supervisor. This source audit is not
  evidence about a running deployment. Older or alternate profiles may still
  have a writer whose constructor independently starts a history load and
  cache prune before registering its bus names. Independently verify absence
  or stop and drain any actual legacy writer before opening production data,
  without terminating the compositor or user applications. Successful name
  acquisition alone is insufficient. History revision checks reject ordinary
  external changes before a write or image cleanup; they are not an atomic
  lock against a competing writer.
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

The pinned ScreenSaver and GPUI Wayland client integration do not establish
the required complete session/output and verified per-frame receipt; even
where compositor presentation protocol exists, the client receipt gap remains. The
live notification UI remains disabled. See the [notification integration
contract requirements](docs/notification-integration.md) for the missing
facts, ownership handoff, shared resource lifecycle, integration gates and
questions to align with Lawn Auth after the compositor merges.

The [hosted anchored-popup probe](https://github.com/os-medusa/lawn-shell/actions/runs/53121220961/job/164496698379)
passed on the identical tree of [`4921d68`](https://github.com/os-medusa/lawn-shell/commit/4921d680a48a07aba2437221baaf1f490886e531).
On one isolated headless Sway output it qualifies separate actual Toolkit
LayerShell-parent and anchored-popup feedback, exact parent linkage, current
configure/ack/new-buffer evidence, empty input, controlled child-first teardown
and stale handles. A second observer of the same positively presented popup
draw remains unread until teardown, then reports `Cancelled`; the successor
presents independently. All 18 trace-checker tests passed. This does not qualify
automatic parent-to-child retirement, cancellation of an actually pending server
feedback callback, mixed-scale placement or actual Lawn session/role/input
authority; see [#16](https://github.com/os-medusa/lawn-compositor/issues/16#issuecomment-8278327605).

### Compositor integration contracts

External compositor contracts remain tracked in Lawn Compositor; the shell
does not replace missing native authority. Issue #17 records a closed
scope decision: notification storage/name migration belongs to Shell/session,
not a new compositor service.

| Contract | Issue |
|---|---|
| Authenticated session/lock lifecycle | [#14](https://github.com/os-medusa/lawn-compositor/issues/14) |
| Output identity, scale and workarea | [#15](https://github.com/os-medusa/lawn-compositor/issues/15) |
| Native role/configure/presentation/input and anchoring | [#16](https://github.com/os-medusa/lawn-compositor/issues/16) |
| Notification migration / writer exclusion (Shell/session; closed compositor scope decision) | [#17](https://github.com/os-medusa/lawn-compositor/issues/17) |
| OSD surface/interaction | [#18](https://github.com/os-medusa/lawn-compositor/issues/18) |
| Clipboard access and delivery | [#19](https://github.com/os-medusa/lawn-compositor/issues/19) |
| Capture operation/results | [#20](https://github.com/os-medusa/lawn-compositor/issues/20) |
| Supervised per-role capability on one connection | [#21](https://github.com/os-medusa/lawn-compositor/issues/21) |
| Dock task snapshots and actions | [#22](https://github.com/os-medusa/lawn-compositor/issues/22) |
| Panel native protocols | [#23](https://github.com/os-medusa/lawn-compositor/issues/23) |
| Menu/tray ownership | [#24](https://github.com/os-medusa/lawn-compositor/issues/24) |

The compositor `develop` snapshot [`d165943`](https://github.com/os-medusa/lawn-compositor/blob/d16594355dfc1d6f2e8c450b938cfadd034c39a5/docs/usable-output-geometry.md)
provides the advisory `DisplayConfig1.GetUsableGeometry` read and invalidation
hint. Shell validates exact wire rows and separates withdrawn geometry from a
settled empty output set. Its local gate requires G1, a complete post-G1 Wayland
inventory, then exactly matching G2; transient `Failed` permits only bounded
later-turn retries, not polling. The [hosted fixtures](https://github.com/os-medusa/lawn-shell/actions/runs/53091818623)
with the identical tree of [`c3dde50`](https://github.com/os-medusa/lawn-shell/commit/c3dde50b8eb1e114abc84c36de0385f67a61277a)
passed 630 GUI, 529 D-Bus-core and 410 neutral tests, including six constructed
wire/model scenarios. This is synthetic consumer evidence. Native qualification still needs the [existing shared GPUI/Toolkit lifecycle extension](https://github.com/os-medusa/lawn-compositor/issues/15#issuecomment-8273175355)
(#21/#22): a live non-reused output token, literal v4 name/done/removal,
asynchronous post-G1 barrier on the same rendering connection, independently
verified instance/session association, and exact-output LayerShell creation
rejecting stale/missing targets. No native mapping, role, input or visibility
grant follows from these local fixtures.

## Module migration and acceptance

The internal modules are developed independently and can be implemented and
fixture-tested before live notification integration is accepted. Missing
external contracts are recorded, not replaced with guessed authority. Normal
startup, native presentation and real system actions remain gated on verified
session, output, service-ownership and module-specific contracts. An isolated
model or rendered fixture is not evidence of a deployed desktop integration.

- **OSD:** local state, timeout and icon/level presentation follow
  `src/shell/osd/` and retain `org.cutefish.Osd` compatibility. The
  existing owners remain responsible for actual volume, brightness and
  input changes. The module uses the shared UI runtime and session fence.
- **Control Center:** local state projections and Toolkit panel views follow
  `src/shell/controlcenter/` against existing system service APIs. Validate
  each real service's authorization and confirmed state; do not duplicate
  privileged network, audio, power or display services.
- **Clipboard history:** the local codec, store and picker preserve the source's
  `ClipboardStore`/history projection and picker semantics, its 200-entry
  default and 16 MiB payload cap, including the password-manager hint
  exclusion and conservative own-marker exclusion. Storage, picker and
  single-writer migration remain Shell/session-owned; canonical native
  compositor startup at the reviewed baseline does not instantiate the old
  history owner. The existing restricted data-control protocol is subject
  to actual compositor authority; a D-Bus owner, application ID, Dock/Panel
  role or arbitrary session-launcher argument does not grant that access.
  See [clipboard integration](docs/clipboard-integration.md) for the native
  delivery and session requirements. No cross-session reads, path
  dereferencing from URI lists, or synthetic input bypass.
- **Screenshot UI:** local selection and toolbar state,
  destination choice and result fencing follow `src/shell/screenshot/`.
  Keep capture and output mapping in the compositor and retain the current
  authorization and session-epoch checks. The pinned native runtime only
  supports full-screen capture; partial-screen/recording UI remains
  unavailable until supported capture contracts exist. Do not add a second
  DRM/capture renderer or advertise unsupported modes.
- **Launcher, Dock, Panel:** independent internal modules;
  preserve the compositor's external surface/task contracts and keep the
  existing component repositories unchanged by this migration.

The [isolated startup smoke](docs/native-frame-presentation.md#run-the-real-shell-binary-in-a-disposable-fixture)
passed [hosted validation](https://github.com/os-medusa/lawn-shell/actions/runs/53121747550/job/164498358823)
at `07d9dfb`: two independent launches of the actual opt-in diagnostic
executable on a disposable inputless Sway, with native presentation and
clean exit. That historical diagnostic is not the supervised no-argument startup path.

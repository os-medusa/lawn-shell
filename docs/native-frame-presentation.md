# Opt-in native frame feedback

`native-frame-presentation` is a private, unmounted notification content-feedback
adapter. It is off by default. It does not open a Wayland surface, install input,
start timers, admit actions or call `Controller::presented`. The normal dependency
lock retains stock registry GPUI Fast 0.1.24; default and no-default builds do not
need the overlays below. Enabling this feature, including via `--all-features`,
requires the exact presentation overlays; a missing overlay is a build error,
not a silent fallback. All-features also requires the usual optional ICU4C SDK.

## Reproduce in a disposable checkout

Use the exact Shell commit, Rust 1.100.1 and standard Linux build dependencies.
Toolkit follows `main` for development; a native build must use the exact
Toolkit commit recorded in the canonical generated or retained Shell lock,
**not** the latest branch tip after resolution. Resolve once for a new build;
for reproducing a previous build, restore its exact source-bound lock.
The reviewed Toolkit reference `1abd27291bf6d2fb57171cfcba38929f61df4fe0` (tree
`fc2318cd8c93e89d806256310125a5eaed59a201`) includes the helper, the three
unchanged presentation patches for GPUI Fast presentation, exact output,
LayerShell configure, host lifecycle and advisory display instance labels
through GPUI `f837203be3caff8a9a70466ecb0fb8f4c0e8a80c`, and two separate local
route-observation patches derived from reviewed GPUI candidate tree
`b2736899a208ff7612441d8afc3f56eb5f6c48c2` on that parent. After that route delta,
the Linux constructor-cleanup patch derives from reviewed GPUI candidate tree
`2234331b70098022f52f41452714faaad2010b24` on the route tree. Both are local
release-overlay deltas, not published GPUI commits or registry releases.
The exact current rendering connection can report its actual named or
inherited socket route; this observation alone neither authenticates the
session or supervisor nor grants roles, input or permissions. No connection
selection, fallback or credential handling changes in these local patches.
The constructor delta holds the native root, role and extensions in a temporary
owner until renderer construction succeeds, releases unfinished objects on
failure, and retains the fractional-scale object until normal teardown. It does
not change successful request/render order. Finally, the two scoped-host patches
observe the canonical manager only on the existing inherited renderer. They do
not prepare roles, expose child services or grant authority. The separate inherited-startup
patches prohibit named fallback and subsequent windowing-mode changes for the
supervised executable without changing ordinary applications. The final passive-role
patches prepare a typed Dock or Panel on that renderer before assigning the native
window role. Shell requires the designated output from a verified mapping, watches
withdrawal of that mapping and of the native role, and does not infer readiness
from opening a passive window. The geometry-observer patches implement the
separate scoped read-only companion. The normal entry point compares its bus GUID,
unique DisplayConfig owner and lifecycle revision with real observations, and
requires both geometry reads around the native output barrier to agree with
the issued revision and selected Dock/Panel incarnations. Before both roles are
accepted, invalidating the mapping cancels opening. Afterwards a work-area update
renews the read-only mapping on the original manager, subscribed D-Bus connection
and unique owner. Native roots keep their original output bindings; losing the
owner, lifecycle or either selected output closes the pair. Strictly scoped
appearance and per-window observations supply passive chrome; an observed count
is a lower bound, never a complete task roster or an action grant. The final
scoped-frame delta observes the first visible-content submission of each role:
only a current, accepted role's matching native surface, output binding and
latest successfully submitted content qualify. The optional diagnostic is not
proof of an interactive desktop and never activates input or changes a zone.
On the same accepted current Panel root, status metadata and the optional
appearance and global-menu children expose completed read-only snapshots.
The latter two use the negotiated version-2 observation factory and explicitly
named `watch_lawn_panel_appearance_v2` and `watch_lawn_panel_menu_v2` methods.
The old overlay cannot compile these methods. An unsupported factory issues
no request; terminal unavailable withdraws the child without turning it into
an empty successful snapshot or retrying. Original source paint and menu
labels remain passive; unplaced status items have no visible icons or geometry.
None of these readers enables input, activation, blur or menu actions.
The Dock may join its original window list to its scoped native v3 task
manager. The count is exact only after a complete roster transaction pinned
to that list. Missing factory, stale generation or a partial list cannot
prove that there are zero windows. No task actions are exposed.
The helper verifies the original 0.1.24 registry archive bytes against its own
immutable SHA-256 constants, independently verifies the additional local patch byte
checksums and applies each patch without fuzz. Both native features are required by a
production native host; the commands below retain the existing opt-in
feedback-only validation scope. Historical hosted evidence below applies to
its original exact tree and older dependency pin, not this newer pin.

The ordinary native lib/bin check of the constructor delta used Rust 1.101.0,
Shell `4bcb1151e5b771888dcf9e47192fb49725dc9ff1` (tree
`d7296d42ff23b25196e7b0710be90b2768fd24fa`) and the previously resolved Toolkit
`dad1b86a272acdc44d919b4146a18a9580397428` plus the isolated cleanup overlay.
The published `bf33eff` helper reconstructs the exact same 326 files, including
file modes and contents. This distinguishes that compile evidence from resolving
and compiling a fresh canonical/derived lock with the published Toolkit revision
and this Shell source; it is not a runtime or installed-session qualification.
The original archive hashes are:

| Crate | SHA-256 |
|---|---|
| `gpui-fast` | `f7124dfc2d1ac20f672de5723b8bbe9d13e25e7c099854c80f9e8f9a86324c69` |
| `gpui-fast-linux` | `6cc51a31e5e6ced7a24010af692016d99c3748c5aaa00873e6f9179dd94e24ec` |
| `gpui-fast-wgpu` | `7df1e27a9689cb0d26b5107473baacd1210dae6ef12913b98f5f253a683731e9` |

From a clean Shell checkout (set `GPUI_ARCHIVES` to a directory containing these
three official `.crate` files; omit `--archives` if the helper should obtain the
exact archives from crates.io). Set `SHELL_LOCK_DIR` to the previously retained
canonical bundle (`Cargo.lock`, `source.sha`, `source.tree`,
`Cargo.lock.sha256`) to reproduce a build; verify its original source identity
and exact lock bytes, never relabel another lock with the current source.
Otherwise create one new lock and preserve its bundle. The
qualified Toolkit helper/patch set below does not need a Toolkit lock. Review
changes to all twenty-three files before updating the immutable overlay guard. The
additional patch checksums are
`b844f7b5130f84909e299ce76ecb2ede7459ea2400a26873e636e493c059dbfd`
(`gpui-fast`) and
`dca3b10dcc6a24c41c2a19a71e7408b99d5ce41cb2847a7df0b6f4935cf8f00d`
(`gpui-fast-linux` route observation), and
`b6091dc0995c9c2ac6897439fb10f4c28262a378edea386302e652f0e19dd127`
(`gpui-fast-linux` constructor cleanup); the original archive hashes above
remain unchanged.

```sh
set -eu
trial=$(mktemp -d)
mkdir "$trial/shell" "$trial/canonical"
shell_source=$(git rev-parse HEAD)
shell_tree=$(git rev-parse "$shell_source^{tree}")
git archive "$shell_source" | tar -x -C "$trial/shell"
test ! -e "$trial/shell/Cargo.lock" && test ! -L "$trial/shell/Cargo.lock"
if [ -n "${SHELL_LOCK_DIR:-}" ]; then
  test "$(cat "$SHELL_LOCK_DIR/source.sha")" = "$shell_source"
  test "$(cat "$SHELL_LOCK_DIR/source.tree")" = "$shell_tree"
  digest=$(sha256sum "$SHELL_LOCK_DIR/Cargo.lock" | cut -d' ' -f1)
  test "$(cat "$SHELL_LOCK_DIR/Cargo.lock.sha256")" = "$digest  Cargo.lock"
  for file in Cargo.lock source.sha source.tree Cargo.lock.sha256; do
    cp "$SHELL_LOCK_DIR/$file" "$trial/canonical/$file"
  done
else
  (cd "$trial/shell" && ./scripts/build-stock --sync-only)
  cp "$trial/shell/Cargo.lock" "$trial/canonical/Cargo.lock"
  printf '%s\n' "$shell_source" > "$trial/canonical/source.sha"
  printf '%s\n' "$shell_tree" > "$trial/canonical/source.tree"
  (cd "$trial/canonical" && sha256sum Cargo.lock > Cargo.lock.sha256)
fi
test "$(cat "$trial/canonical/source.sha")" = "$shell_source"
test "$(cat "$trial/canonical/source.tree")" = "$shell_tree"
digest=$(sha256sum "$trial/canonical/Cargo.lock" | cut -d' ' -f1)
test "$(cat "$trial/canonical/Cargo.lock.sha256")" = "$digest  Cargo.lock"
cp "$trial/canonical/Cargo.lock" "$trial/shell/Cargo.lock"
toolkit_rev=$(python3 "$trial/shell/scripts/locked-toolkit-rev" "$trial/canonical/Cargo.lock")
git init -q "$trial/toolkit"
git -C "$trial/toolkit" fetch --depth=1 --no-tags \
  https://github.com/os-medusa/lawn-toolkit.git "$toolkit_rev"
git -C "$trial/toolkit" checkout --detach FETCH_HEAD
test "$(git -C "$trial/toolkit" rev-parse HEAD)" = "$toolkit_rev"
# An unrelated Toolkit update is fine. A changed native helper or patch set
# must be reviewed before it can replace the qualified GPUI overlay.
overlay_files=$(git -C "$trial/toolkit" ls-tree -r HEAD -- scripts/prepare-gpui-presentation.py \
  patches/gpui-fast-0.1.24-presentation.patch patches/gpui-fast-linux-0.1.24-presentation.patch \
  patches/gpui-fast-wgpu-0.1.24-presentation.patch \
  patches/gpui-fast-0.1.24-route-observation.patch patches/gpui-fast-linux-0.1.24-route-observation.patch \
  patches/gpui-fast-linux-0.1.24-window-init.patch \
  patches/gpui-fast-0.1.24-shell-host-observation.patch patches/gpui-fast-linux-0.1.24-shell-host-observation.patch \
  patches/gpui-fast-0.1.24-inherited-startup.patch patches/gpui-fast-linux-0.1.24-inherited-startup.patch \
  patches/gpui-fast-0.1.24-passive-role.patch patches/gpui-fast-linux-0.1.24-passive-role.patch \
  patches/gpui-fast-0.1.24-geometry-observer.patch patches/gpui-fast-linux-0.1.24-geometry-observer.patch \
  patches/gpui-fast-0.1.24-accepted-readers.patch patches/gpui-fast-linux-0.1.24-accepted-readers.patch \
  patches/gpui-fast-0.1.24-scoped-frame.patch patches/gpui-fast-linux-0.1.24-scoped-frame.patch \
  patches/gpui-fast-0.1.24-panel-metadata.patch patches/gpui-fast-linux-0.1.24-panel-metadata.patch \
  patches/gpui-fast-0.1.24-dock-task-metadata.patch patches/gpui-fast-linux-0.1.24-dock-task-metadata.patch \
  patches/gpui-fast-0.1.24-panel-optional-readers.patch patches/gpui-fast-linux-0.1.24-panel-optional-readers.patch)
test "$(printf '%s\n' "$overlay_files" | sha256sum | cut -d' ' -f1)" = \
  ced3b1baa61904d3138cd8c6ccfe6c4bcb193d0eb3739dd7258499bc655cd888
# The pinned helper verifies archive bytes. Independently require that the
# canonical Shell lock selects the same upstream registry archives.
python3 - "$trial/canonical/Cargo.lock" <<'PY'
import sys, tomllib

expected = {
    "gpui-fast": "f7124dfc2d1ac20f672de5723b8bbe9d13e25e7c099854c80f9e8f9a86324c69",
    "gpui-fast-linux": "6cc51a31e5e6ced7a24010af692016d99c3748c5aaa00873e6f9179dd94e24ec",
    "gpui-fast-wgpu": "7df1e27a9689cb0d26b5107473baacd1210dae6ef12913b98f5f253a683731e9",
}
for path in sys.argv[1:]:
    with open(path, "rb") as lock:
        rows = [p for p in tomllib.load(lock)["package"]
                if p["name"] in expected and p["version"] == "0.1.24"
                and p.get("source") == "registry+https://github.com/rust-lang/crates.io-index"]
    if len(rows) != 3 or {p["name"]: p.get("checksum") for p in rows} != expected:
        sys.exit(f"qualified GPUI archive checksums differ in {path}")
PY
python3 "$trial/toolkit/scripts/prepare-gpui-presentation.py" "$trial/overlay" --archives "$GPUI_ARCHIVES"
cd "$trial/shell"
export CARGO_TARGET_DIR="$trial/target"
cargo fetch --locked --target x86_64-unknown-linux-gnu
cmp Cargo.lock "$trial/canonical/Cargo.lock"
# Only the disposable lock changes. The Linux overlay uses already-resolved
# wayland-scanner and bitflags 2 for the generated native protocol types.
cargo --config "$trial/overlay/patch.toml" metadata --offline --format-version=1 \
  --filter-platform x86_64-unknown-linux-gnu \
  --features native-frame-presentation,ui-tests,dbus-tests > "$trial/metadata.json"
python3 - "$trial/canonical/Cargo.lock" Cargo.lock <<'PY'
import sys, tomllib

def packages(path):
    with open(path, 'rb') as stream:
        rows = tomllib.load(stream)['package']
    result = {(row['name'], row['version']): row for row in rows}
    assert len(result) == len(rows), 'duplicate package identity'
    return result

old, new = map(packages, sys.argv[1:])
assert old.keys() == new.keys(), 'package/version drift'
changed = {key for key in old if old[key] != new[key]}
assert changed == {(name, '0.1.24') for name in
                   ('gpui-fast', 'gpui-fast-linux', 'gpui-fast-wgpu')}, changed
scanner = [key for key in old if key[0] == 'wayland-scanner']
assert len(scanner) == 1, 'expected existing unambiguous scanner package'
assert old[scanner[0]]['source'] == 'registry+https://github.com/rust-lang/crates.io-index'
assert 'checksum' in old[scanner[0]]
for key in changed:
    assert old[key]['source'] == 'registry+https://github.com/rust-lang/crates.io-index'
    assert 'checksum' in old[key]
    expected = {k: v for k, v in old[key].items()
                if k not in ('source', 'checksum')}
    if key == ('gpui-fast-linux', '0.1.24'):
        # Qualified Wayland scanner dependency edge, using the existing node.
        deps = expected['dependencies']
        assert 'wayland-scanner' not in deps
        bitflags = [version for name, version in old if name == 'bitflags' and version.startswith('2.')]
        assert len(bitflags) == 1 and ('bitflags', bitflags[0]) in new
        bitflags_edge = 'bitflags ' + bitflags[0] if sum(name == 'bitflags' for name, _ in old) > 1 else 'bitflags'
        assert bitflags_edge not in deps
        expected['dependencies'] = sorted([*deps, 'wayland-scanner', bitflags_edge])
    assert new[key] == expected, key
PY
cargo --config "$trial/overlay/patch.toml" test --locked --offline \
  --features native-frame-presentation,ui-tests,dbus-tests --lib
cargo clippy --config "$trial/overlay/patch.toml" --locked --offline \
  --all-targets --features native-frame-presentation,ui-tests,dbus-tests -- -D warnings
(cd "$trial/canonical" && sha256sum -c Cargo.lock.sha256)
```

Do not commit the generated patch directories, absolute paths, overlay config,
canonical generated lock, or disposable derived lock. Retain the canonical
bytes and their source/digest receipt separately and keep its ordinary feature
graph unchanged.
The library tests above use synthetic state and GPUI TestPlatform: positive
content-only reducer correlation, rejected stale/negative results, actual SDK
type mapping, unsupported TestPlatform feedback and registration outside drawing.

## Actual hosted content-feedback qualification

The separate disposable [validation commit `9f875c0`](https://github.com/os-medusa/lawn-shell/commit/9f875c0f0db7edf3e953420716014d9ddfef06a2)
passed [the hosted software Wayland probe](https://github.com/os-medusa/lawn-shell/actions/runs/52999248489/job/164101002658)
on December 31, 2026. It compiled the actual Shell adapter with the exact pinned
overlays and ran against a fresh inputless Sway compositor with one 800 × 600
software output, not an installed Lawn session. The temporary probe binary
and workflow stay on the validation branch; there is no production caller.

- The actual output was selected before feedback (`DisplayId(4)`, bound
  `wl_output@4`, scale 1, normal transform). Three distinct 96 × 96 native
  LayerShell roots were created. Each initial registration was cancelled during
  configure; a new scene and exact local frame were authored on the same root.
- All three second draws received actual `wp_presentation.presented`, tied
  to a new buffer commit, current acknowledged LayerShell configure and
  `sync_output(wl_output@4)`. The first and successor receipts were consumed
  by the Shell adapter as `ContentOnly`: prepared true, current false, no
  admitted action. The held middle receipt was ignored after its actual native
  surface was destroyed, without disturbing the successor's pending frame.
- The independent wire checker verified the empty input region, no keyboard
  interactivity and no exclusive reservation on every mapped commit, including
  commits retaining a buffer. Its eight synthetic checker regressions also
  passed; those regressions are not native feedback evidence.

The trace [artifact](https://github.com/os-medusa/lawn-shell/actions/runs/52999248489/artifacts/18344555875)
ZIP SHA-256 is `c26c0baefc56a57076246186d33656ec60f8b525e3067c7801bf99b4b221ce26`;
`shell.trace` SHA-256 is `93786dbe8f9c69217f23d29ffae13f8e59fc91788d1d135a1395b952e1577bdf`.
Artifact availability follows the validation job's retention policy.

This qualifies real native content feedback through the adapter, not authenticated
Lawn presentation. The fixture's owner/session, local output incarnation, role
and configure epochs are synthetic; the current window geometry, opaque native
surface, output binding, configure/ack and presentation events are real. No
notification data, production D-Bus ownership, input grant, focus, timer or
action was activated. Actual Lawn lock/session authority, usable output geometry,
per-surface role grant, input-install and exact teardown/asset release proofs
remain separate requirements. Production mounting stays disabled. See the
[notification contract](notification-integration.md).

## Run the real Shell binary in a disposable fixture

The separate `isolated-content-smoke` feature reuses the qualified
`9f875c0` fixture and checker above; the difference is that the normal
`lawn-shell` binary now enters its **one shared Wayland host** and installs its
dormant modules. The fixture constructs its own synthetic empty notification
controller, not an authenticated owner of any application service. The
production executable has **no** diagnostic option or startup change.

The following historical **Isolated Lawn Shell startup** GitHub Actions lane
uses the original source ref and its tracked lock, not a fresh lockless main.
The immutable older Toolkit pins in the native-frame, hosted-content and
hosted-popup workflows are preserved as historical fixtures.
The job builds Rust 1.100.1 with the same three exact disposable overlays and
`--no-default-features --features isolated-content-smoke --bin lawn-shell`
(no Shell D-Bus feature). The script owns an inputless headless Sway, private
home/runtime directories, absent session and system bus endpoints and a
software Vulkan device. It runs the actual binary twice against the same
temporary server. Each process must independently open, present and retire
three passive native roots under the wire check above and exit on its own.
The strengthened checker requires each root to be destroyed before the next
is opened (the last before completion); only the exact Top role, currently
mapped buffer/acknowledged configure and selected output can credit the
receipt. Unexpected LayerShell namespaces and XDG roles fail the check.
This is graceful restart smoke and Sway liveness, not an abrupt-disconnect
or surviving ordinary-client test.
The [hosted startup validation](https://github.com/os-medusa/lawn-shell/actions/runs/53121747550/job/164498358823)
passed at [`07d9dfb`](https://github.com/os-medusa/lawn-shell/commit/07d9dfbd9c0bdc9d677c04702c9ae659a455a0c1),
tree `60f019f40a4e6b5719b5ab96f2050807aa0f33d1`. The exact pinned overlay
build, one private-socket preflight test, 16 synthetic checker regressions
and two independent native process lifetimes passed. Each process installed
the shared ShellModules without notification admission, produced real
content-only LayerShell presentation evidence and exited cleanly while
the isolated Sway server remained alive.

The [trace artifact](https://github.com/os-medusa/lawn-shell/actions/runs/53121747550/artifacts/18394052615)
ZIP SHA-256 is `d83bd3722f8531ebcd77c8d3b3f93eaae8b11ab73cefca7aa19b1e94efd5e442`.
Artifact availability follows the validation job's retention policy. This
evidence is for that exact tree; later trees need their own run. Physical
scanout, ordinary-client continuity, crash recovery and live service
activation remain unqualified.

With the same dependencies (including Sway, wayland-utils and Lavapipe) and
an overlay-built executable, run under a non-root user:
```sh
env -i PATH=/usr/bin:/bin LC_ALL=C bash tests/hosted-content-probe/run.sh \
  /absolute/path/to/debug/lawn-shell tests/hosted-content-probe/check_trace.py /tmp/lawn-smoke-logs
```
The executable takes only the fixture's explicit private socket. The worker
rejects inherited displays/activation and non-fixture home/bus paths. These
checks prevent accidental connection to a desktop; they are not a security
boundary against the same account and grant no authority. Never use a live
Wayland socket here. Stock no-argument startup remains disabled.

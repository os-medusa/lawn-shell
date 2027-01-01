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
Toolkit commit recorded in the archived Shell lock, **not** the current branch tip.
The reviewed Toolkit reference `72ff3aef2aeddcdf82417314af0b2746384b4415` (tree
`a67a5d0fbe611fd3c280aed1a609261856bf35c7`) includes its helper and three patches
from GPUI Fast presentation and output runtime
`2d61e34d39c3995df3c5a204295331450cbe428d`.
The helper checks original 0.1.24 registry archive SHA-256 against its lock and
applies each patch without fuzz. Both native features are required by a
production native host; the commands below retain the existing opt-in
feedback-only validation scope. Historical hosted evidence below applies to
its original exact tree and older dependency pin, not this newer pin.
The original archive hashes are:

| Crate | SHA-256 |
|---|---|
| `gpui-fast` | `f7124dfc2d1ac20f672de5723b8bbe9d13e25e7c099854c80f9e8f9a86324c69` |
| `gpui-fast-linux` | `6cc51a31e5e6ced7a24010af692016d99c3748c5aaa00873e6f9179dd94e24ec` |
| `gpui-fast-wgpu` | `7df1e27a9689cb0d26b5107473baacd1210dae6ef12913b98f5f253a683731e9` |

From a clean Shell checkout (set `GPUI_ARCHIVES` to a directory containing these
three official `.crate` files; omit `--archives` if the helper should obtain the
exact archives from crates.io):

```sh
set -eu
trial=$(mktemp -d)
mkdir "$trial/shell"
git archive HEAD | tar -x -C "$trial/shell"
toolkit_rev=$(python3 "$trial/shell/scripts/locked-toolkit-rev" "$trial/shell/Cargo.lock")
git init -q "$trial/toolkit"
git -C "$trial/toolkit" fetch --depth=1 --no-tags \
  https://github.com/os-medusa/lawn-toolkit.git "$toolkit_rev"
git -C "$trial/toolkit" checkout --detach FETCH_HEAD
test "$(git -C "$trial/toolkit" rev-parse HEAD)" = "$toolkit_rev"
# An unrelated Toolkit update is fine. A changed native helper or patch set
# must be reviewed before it can replace the qualified GPUI overlay.
overlay_files=$(git -C "$trial/toolkit" ls-tree -r HEAD -- scripts/prepare-gpui-presentation.py \
  patches/gpui-fast-0.1.24-presentation.patch patches/gpui-fast-linux-0.1.24-presentation.patch \
  patches/gpui-fast-wgpu-0.1.24-presentation.patch)
test "$(printf '%s\n' "$overlay_files" | sha256sum | cut -d' ' -f1)" = \
  f0f2fb044324c5cb0adea6e427c8000e216e0f5c4557a4248fc38159727ea1c7
# The helper verifies archive bytes against its own lock; require the
# qualified upstream inputs in both checkouts, even after Toolkit moves.
python3 - "$trial/shell/Cargo.lock" "$trial/toolkit/Cargo.lock" <<'PY'
import sys, tomllib

expected = {
    "gpui-fast": "f7124dfc2d1ac20f672de5723b8bbe9d13e25e7c099854c80f9e8f9a86324c69",
    "gpui-fast-linux": "6cc51a31e5e6ced7a24010af692016d99c3748c5aaa00873e6f9179dd94e24ec",
    "gpui-fast-wgpu": "7df1e27a9689cb0d26b5107473baacd1210dae6ef12913b98f5f253a683731e9",
}
for path in sys.argv[1:]:
    with open(path, "rb") as lock:
        rows = [p for p in tomllib.load(lock)["package"]
                if p["name"] in expected and p["version"] == "0.1.24"]
    if len(rows) != 3 or {p["name"]: p.get("checksum") for p in rows} != expected:
        sys.exit(f"qualified GPUI archive checksums differ in {path}")
PY
python3 "$trial/toolkit/scripts/prepare-gpui-presentation.py" "$trial/overlay" --archives "$GPUI_ARCHIVES"
cd "$trial/shell"
export CARGO_TARGET_DIR="$trial/target"
cargo fetch --locked --target x86_64-unknown-linux-gnu
cp Cargo.lock "$trial/canonical.Cargo.lock"
# Only the disposable lock changes to resolve the three local overlay sources.
cargo --config "$trial/overlay/patch.toml" metadata --offline --format-version=1 \
  --filter-platform x86_64-unknown-linux-gnu \
  --features native-frame-presentation,ui-tests,dbus-tests > "$trial/metadata.json"
python3 - "$trial/canonical.Cargo.lock" Cargo.lock <<'PY'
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
for key in changed:
    assert old[key]['source'].startswith('registry+') and 'checksum' in old[key]
    assert new[key] == {k: v for k, v in old[key].items()
                       if k not in ('source', 'checksum')}, key
PY
cargo --config "$trial/overlay/patch.toml" test --locked --offline \
  --features native-frame-presentation,ui-tests,dbus-tests --lib
cargo clippy --config "$trial/overlay/patch.toml" --locked --offline \
  --all-targets --features native-frame-presentation,ui-tests,dbus-tests -- -D warnings
```

Do not commit the generated patch directories, absolute paths, overlay config
or disposable lock. Keep the canonical lock and ordinary feature graph unchanged.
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

In GitHub Actions choose **Isolated Lawn Shell startup** on the intended ref.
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

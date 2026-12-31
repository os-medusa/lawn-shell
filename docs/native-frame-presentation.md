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
The pinned Toolkit `6ba55a86d25c2b543159d9a282ab04f44f428304` (tree
`2036176b6c3287fd3733d62b17f104908dd82785`) includes its helper and three patches
from GPUI Fast presentation runtime `a9c02b894a65b308dbf80ece397921734e202159`.
The helper checks original 0.1.24 registry archive SHA-256 against its lock and
applies each patch without fuzz. The original archive hashes are:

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
git init -q "$trial/toolkit"
git -C "$trial/toolkit" fetch --depth=1 --no-tags \
  https://github.com/os-medusa/lawn-toolkit.git 6ba55a86d25c2b543159d9a282ab04f44f428304
git -C "$trial/toolkit" checkout --detach FETCH_HEAD
test "$(git -C "$trial/toolkit" rev-parse HEAD)" = 6ba55a86d25c2b543159d9a282ab04f44f428304
test "$(git -C "$trial/toolkit" rev-parse HEAD^{tree})" = 2036176b6c3287fd3733d62b17f104908dd82785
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
The tests use synthetic state and GPUI TestPlatform: positive content-only
reducer correlation, rejected stale/negative results, actual SDK type mapping,
unsupported TestPlatform feedback and registration outside drawing. A positive
native observation requires a real, independently authenticated current root
configure, opaque surface/window identity, output and rendered membership.
An actual secure session, role grant, input installation and exact teardown /
asset release remain separate requirements; this opt-in code does not establish
any of them. See the [notification contract](notification-integration.md).

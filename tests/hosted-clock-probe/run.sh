#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2022 - 2025 Zed Industries, Inc.
# Copyright 2026 Longbridge.
# Disposable clock content-only control. Sway is a CI harness, not a supported Lawn target.
# Derived from upstream GPUI Fast
# script/test-wayland-presentation; no user's desktop/bus or Lawn services.
set -euo pipefail
binary=$(realpath "${1:?path to fixture binary}")
checker=$(realpath "${2:?path to actual wire checker}")
logs=$(realpath -m "${3:?artifact log directory}")
mode=${4:-legacy}
case "$mode" in
    legacy) outputs=1; command=--isolated-clock-smoke; checker_args=() ;;
    exact) outputs=2; command=--isolated-output-smoke; checker_args=(--exact-output) ;;
    *) echo 'unexpected clock fixture mode' >&2; exit 1 ;;
esac
mkdir -p "$logs"
runtime=$(mktemp -d /tmp/lawn-shell-smoke.XXXXXXXX)
chmod 700 "$runtime"
sway_pid=
cleanup() {
    if [[ -n "$sway_pid" ]]; then kill "$sway_pid" 2>/dev/null || true; wait "$sway_pid" || true; fi
    cp "$runtime"/*.log "$runtime"/*.trace "$runtime"/globals "$logs/" 2>/dev/null || true
    if [[ "$mode" == exact ]]; then
        cp "$runtime"/layout-*.globals "$logs/" 2>/dev/null || true
    fi
    rm -rf -- "$runtime"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
export XDG_RUNTIME_DIR="$runtime"
export HOME="$runtime/home" XDG_CONFIG_HOME="$runtime/config-home" XDG_DATA_HOME="$runtime/data" XDG_CACHE_HOME="$runtime/cache" XDG_STATE_HOME="$runtime/state"
mkdir -m 700 "$HOME" "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_CACHE_HOME" "$XDG_STATE_HOME"
unset WAYLAND_DISPLAY DISPLAY SWAYSOCK WAYLAND_SOCKET XDG_ACTIVATION_TOKEN DBUS_STARTER_ADDRESS DBUS_STARTER_BUS_TYPE
export DBUS_SESSION_BUS_ADDRESS="unix:path=$runtime/no-session-bus"
export DBUS_SYSTEM_BUS_ADDRESS="unix:path=$runtime/no-system-bus"
export WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_HEADLESS_OUTPUTS="$outputs" WLR_LIBINPUT_NO_DEVICES=1
if [[ "$mode" == exact ]]; then
    # Let Sway arrange two private heads, never force an overlapping position.
    printf '%s\n' 'xwayland disable' 'output * resolution 800x600' 'output * scale 1' 'output * transform normal' 'seat seat0 fallback true' > "$runtime/config"
else
    printf '%s\n' 'xwayland disable' 'output * resolution 800x600' 'output * position 0 0' 'output * scale 1' 'output * transform normal' 'seat seat0 fallback true' > "$runtime/config"
fi
sway -c "$runtime/config" > "$runtime/sway.log" 2>&1 & sway_pid=$!
for ((i=0; i<150; i++)); do
    if ! kill -0 "$sway_pid" 2>/dev/null; then cat "$runtime/sway.log" >&2; exit 1; fi
    for socket in "$runtime"/wayland-*; do
        if [[ -S "$socket" ]]; then export WAYLAND_DISPLAY="${socket##*/}"; break 2; fi
    done
    sleep 0.1
done
: "${WAYLAND_DISPLAY:?Sway did not create a private Wayland socket}"
wayland-info > "$runtime/globals"
for protocol in wp_presentation zwlr_layer_shell_v1 wl_output; do
    grep -q "'$protocol'" "$runtime/globals" || { echo "missing $protocol"; exit 1; }
done
test "$(grep -c "interface: 'wl_output'" "$runtime/globals")" -eq "$outputs"
icds=(/usr/share/vulkan/icd.d/lvp_icd*.json)
test -f "${icds[0]}"
export VK_DRIVER_FILES="${icds[0]}"
socket="$runtime/$WAYLAND_DISPLAY"
for round in 1 2; do
    trace="$runtime/shell-$round.trace"
    result="$runtime/result-$round.log"
    if [[ "$mode" == exact ]]; then
        before="$runtime/layout-$round-before.globals"
        after="$runtime/layout-$round-after.globals"
        # Read the actual XDG logical layout from this same private server,
        # not the deprecated wl_output x/y placeholders.
        timeout -k 2s 10s wayland-info > "$before"
        python3 -I "$checker" --check-layout "$before"
        checker_args=(--exact-output "$before" "$after")
    fi
    if ! env -u WAYLAND_DISPLAY WAYLAND_DEBUG=client timeout -k 5s 90s "$binary" "$command" "$socket" > "$trace" 2>&1; then
        tail -160 "$trace" >&2
        exit 1
    fi
    if [[ "$mode" == exact ]]; then
        timeout -k 2s 10s wayland-info > "$after"
    fi
    if ! python3 -I "$checker" "$trace" "${checker_args[@]}" | tee "$result"; then
        tail -160 "$trace" >&2
        exit 1
    fi
    grep -Fx 'SHELL-CLOCK-HOST installed=true' "$trace"
    grep -F 'PASS SHELL-PASSIVE-CLOCK content-only changed-minute retired no-actions' "$trace"
    grep -F 'PASS SHELL-CLOCK-WIRE exact selected output, Bottom 800x32, zero reservation and empty input; two current root receipts and retirement' "$result"
    if [[ "$mode" == exact ]]; then
        grep -Fx 'PASS SHELL-CLOCK-XDG-LAYOUT matched independent distinct logical fixture rectangles before/after' "$result"
        grep -Fx 'PASS SHELL-CLOCK-EXACT-OUTPUT two named bindings, actual barrier and named second fixture target' "$result"
    fi
    kill -0 "$sway_pid"
done
if [[ "$mode" == exact ]]; then
    echo 'PASS two independently started and retired exact-output clock roots; disposable server survived; no G1/G2 claim'
else
    echo 'PASS two independently started and retired isolated passive clock roots; disposable server survived'
fi

#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright 2022 - 2025 Zed Industries, Inc.
# Copyright 2026 Longbridge.
"""Independent wire control for a disposable single-root passive clock.
Derived from the existing hosted-content-probe checker. This confirms root
content presentation, not glyph pixels, real Lawn session authority, or scanout.
"""
import re
import sys


def parse_fixture_layout(text):
    """Only the fixed disposable wayland-info two-head fixture.

    wl_output x/y can be placeholders. XDG logical rectangles are the
    independent fixture evidence; never use them as GPUI output tokens.
    """
    headers = []
    for line in text.splitlines():
        if line.startswith("interface:"):
            m = re.fullmatch(r"interface:\s+'([^']+)',\s+version:\s+(\d+),\s+name:\s+(\d+)\s*", line)
            assert m, "malformed fixture interface header"
            headers.append((m[1], int(m[2]), m[3], []))
        elif headers:
            headers[-1][3].append(line)

    def field(prefix, pattern, body):
        # Count the field itself, not just well-formed values. A second
        # malformed line cannot be hidden beside one plausible value.
        matches = [line.strip() for line in body.splitlines()
                   if line.strip().startswith(prefix)]
        assert len(matches) == 1, f"missing or ambiguous fixture field: {prefix}"
        value = re.fullmatch(pattern, matches[0])
        assert value, f"malformed fixture field: {prefix}"
        return value.groups()

    xdg = [(version, body) for interface, version, _, body in headers
           if interface == "zxdg_output_manager_v1"]
    assert len(xdg) == 1 and xdg[0][0] >= 3, "missing fixture XDG output manager"
    blocks = re.split(r"(?m)^[ \t]+xdg_output_v1[ \t]*$", "\n".join(xdg[0][1]))
    assert len(blocks) == 3 and not blocks[0].strip(), "expected two XDG output records"
    logical = {}
    for block in blocks[1:]:
        global_id, = field("output:", r"output: ([1-9]\d*)", block)
        name, = field("name:", r"name: '(HEADLESS-[1-9]\d*)'", block)
        x, y = map(int, field("logical_x:", r"logical_x: (-?\d+), logical_y: (-?\d+)", block))
        width, height = map(int, field("logical_width:", r"logical_width: (\d+), logical_height: (\d+)", block))
        assert global_id not in logical and (width, height) == (800, 600), "invalid or duplicate XDG fixture row"
        logical[global_id] = (name, x, y, width, height)
    assert len({row[0] for row in logical.values()}) == 2, "duplicate XDG fixture names"
    _, ax, ay, aw, ah = next(iter(logical.values()))
    _, bx, by, bw, bh = list(logical.values())[1]
    assert (ax + aw <= bx or bx + bw <= ax or ay + ah <= by or by + bh <= ay), "overlapping XDG fixture rectangles"

    # Match exact advertised globals and names, and the ordinary native
    # fixture's output properties. Legacy x/y are deliberately ignored.
    outputs = [(version, global_id, body) for interface, version, global_id, body in headers
               if interface == "wl_output"]
    assert len(outputs) == 2, "expected exactly two wl_output globals"
    native = {}
    for version, global_id, lines in outputs:
        body = "\n".join(lines)
        assert version >= 4 and global_id not in native, "invalid or duplicate wl_output global"
        name, = field("name:", r"name: (HEADLESS-[1-9]\d*)", body)
        field("x:", r"x: -?\d+, y: -?\d+, scale: 1,", body)
        field("subpixel_orientation:", r"subpixel_orientation: [^,]+, output_transform: normal,", body)
        field("mode:", r"mode:", body)
        field("width:", r"width: 800 px, height: 600 px, refresh: [0-9]+(?:\.[0-9]+)? Hz,", body)
        field("flags:", r"flags: (?:preferred[ \t]+)?current(?:[ \t]+preferred)?", body)
        native[global_id] = name
    assert native == {global_id: row[0] for global_id, row in logical.items()}, "XDG and wl_output fixture identities disagree"
    return logical


def same_fixture_layout(before, after):
    first, last = parse_fixture_layout(before), parse_fixture_layout(after)
    assert first == last, "private XDG fixture changed between observations"
    return first


def check(lines, exact_output=False, fixture_layout=None):
    assert exact_output == (fixture_layout is not None), "exact output trace requires independent fixture layout"

    selected = selected_display = None
    inventory_started = inventory_seen = barrier_done = False
    barrier_callbacks = set()
    inventory_registry = None
    inventory_bindings = {}
    layer_registries, presentation_registries = set(), set()
    names, done, versions = {}, set(), {}
    registry_for, globals_for, active = {}, {}, {}
    modes, scales, transforms, regions = {}, {}, {}, {}
    root = role = role_registry = None
    role_destroyed = root_destroyed = False
    geometry = configured = acknowledged = anchor = exclusive = keyboard = layer = None
    configure_generation = 0
    pending_configures = []
    committed_config = None
    empty_input = False
    attach = None
    mapped = False
    ever_mapped = False
    attachment_epoch = 0
    pending, positives = {}, {}
    next_pin = (1, 1)
    registered = None
    selected_marker = False
    accepted = []
    unchanged = changed = retired = passed = False
    labels = {1: "12:34", 2: "12:35"}

    def complete_outputs(registry):
        bindings = {
            obj: global_id for obj, (owner, global_id) in globals_for.items()
            if owner == registry
        }
        current = active.get(registry, set())
        if not exact_output:
            return current == {bindings.get(selected)}
        return (
            len(current) == len(bindings) == 2
            and set(bindings.values()) == current
            and all(obj in done and versions.get(obj, 0) >= 4 and re.fullmatch(r"HEADLESS-[1-9]\d*", names.get(obj, ""))
                    for obj in bindings)
            and len({names[obj] for obj in bindings}) == 2
            and selected in bindings
            and (not inventory_seen or (
                registry == inventory_registry and bindings == inventory_bindings
            ))
        )

    def safe_role():
        binding = globals_for.get(selected)
        return (
            root is not None and not root_destroyed and not role_destroyed
            and layer == 1 and anchor == 13 and exclusive == 0 and keyboard == 0
            and geometry == (800, 32) and empty_input
            and acknowledged is not None and acknowledged[2:] == (800, 32)
            and binding is not None and complete_outputs(role_registry)
            and modes.get(selected) == (800, 600)
            and scales.get(selected) == 1 and transforms.get(selected) == 0
        )

    def witness():
        if mapped and committed_config == acknowledged == configured and safe_role():
            return attachment_epoch, configured
        return None

    for original in lines:
        line = original.replace("@", "#")
        assert not re.search(r"wl_display#\d+\.error\(", line), "clock fixture protocol error"
        if "SHELL-CLOCK-INVENTORY-BEGIN output-only no-G1-G2" in line:
            assert exact_output and not inventory_started and selected is None
            inventory_started = True
        if m := re.search(r"wl_display#\d+\.sync\(new id wl_callback#(\d+)\)", line):
            if inventory_started and not inventory_seen:
                assert m[1] not in barrier_callbacks, "ambiguous pending barrier callback"
                barrier_callbacks.add(m[1])
        if m := re.search(r"wl_callback#(\d+)\.done\(", line):
            if m[1] in barrier_callbacks:
                barrier_callbacks.remove(m[1])
                barrier_done = True
        if m := re.search(
            r"SHELL-CLOCK-INVENTORY rows=2 name=(HEADLESS-[1-9]\d*) resource=(\d+) revision=(\d+) "
            r"selected=DisplayId\((\d+)\) control=(HEADLESS-[1-9]\d*)", line
        ):
            assert exact_output and inventory_started and barrier_done and not inventory_seen
            assert not barrier_callbacks, "retained output inventory precedes final sync completion"
            assert int(m[2]) > 0 and int(m[3]) > 0, "invalid retained target"
            assert int(m[1].split("-")[1]) > int(m[5].split("-")[1]), "not the named second fixture output"
            # GPUI's actual role/presentation registry owns these two live
            # bindings. Mesa/WSI may enumerate the same globals in auxiliary
            # registries; discovering those is not an inventory mutation.
            owners = layer_registries & presentation_registries
            matches = [
                obj for obj, name in names.items()
                if name == m[1] and obj in globals_for and globals_for[obj][0] in owners
            ]
            assert len(matches) == 1, "literal output name not unique in candidate owner registries"
            selected = matches[0]
            inventory_registry = globals_for[selected][0]
            assert complete_outputs(inventory_registry), "inventory lacks two complete named output bindings"
            inventory_bindings = {
                obj: global_id for obj, (owner, global_id) in globals_for.items()
                if owner == inventory_registry
            }
            assert {names[obj] for obj in inventory_bindings} == {m[1], m[5]}, "wrong literal control name"
            # The separate fixture observation supplies logical positions
            # only. Correlate its exact server-global/name rows to this
            # rendering registry; never substitute its local object IDs.
            assert {global_id: names[obj] for obj, global_id in inventory_bindings.items()} == {
                global_id: row[0] for global_id, row in fixture_layout.items()
            }, "retained rendering inventory differs from private XDG fixture"
            # The opaque resource ID and DisplayId are not wire object IDs.
            selected_display = m[4]
            inventory_seen = True
        if m := re.search(r"SHELL-CLOCK-SELECTED output=Some\(DisplayId\((\d+)\)\) viewport=800x600", line):
            if exact_output:
                assert inventory_seen and selected_display == m[1] and not selected_marker
            else:
                assert selected is None, "duplicate output selection"
                selected = selected_display = m[1]
                assert selected in globals_for, "selected output is not a live binding"
            selected_marker = True
        if m := re.search(r'wl_registry#(\d+)\.global\((\d+), "wl_output", \d+\)', line):
            if inventory_seen and m[1] == inventory_registry:
                assert retired, "output inventory changed after barrier"
            active.setdefault(m[1], set()).add(m[2])
        if m := re.search(r'wl_registry#(\d+)\.global_remove\((\d+)\)', line):
            if inventory_seen and m[1] == inventory_registry and m[2] in inventory_bindings.values():
                assert retired, "output inventory removed after barrier"
            assert retired or globals_for.get(selected) != (m[1], m[2]), "selected output removed before retirement"
            active.setdefault(m[1], set()).discard(m[2])
        if m := re.search(r'wl_registry#(\d+)\.bind\((\d+), "(wp_presentation|zwlr_layer_shell_v1|wl_output)", (\d+), new id [^#]+#(\d+)\)', line):
            registry_for[m[5]] = m[1]
            if m[3] == "wp_presentation":
                presentation_registries.add(m[1])
            elif m[3] == "zwlr_layer_shell_v1":
                layer_registries.add(m[1])
            elif m[3] == "wl_output":
                if inventory_seen and (m[1] == inventory_registry or m[5] in inventory_bindings):
                    assert retired, "output rebound after barrier"
                names.pop(m[5], None)
                done.discard(m[5])
                versions[m[5]] = int(m[4])
                globals_for[m[5]] = (m[1], m[2])
        if m := re.search(r"wl_output#(\d+)\.release\(", line):
            if inventory_seen and m[1] in inventory_bindings:
                assert retired, "output binding released after barrier"
            assert retired or m[1] != selected, "selected output released before retirement"
            names.pop(m[1], None)
            done.discard(m[1])
            versions.pop(m[1], None)
            globals_for.pop(m[1], None)
            registry_for.pop(m[1], None)
        if m := re.search(r"wl_output#(\d+)\.(geometry|mode|scale|name|description|done)\(", line):
            if exact_output and m[1] in globals_for:
                if inventory_seen and m[1] in inventory_bindings:
                    assert retired, "output event after retained inventory"
                if m[2] == "done":
                    done.add(m[1])
                else:
                    done.discard(m[1])
        if m := re.search(r'wl_output#(\d+)\.name\("([^"]+)"\)', line):
            if exact_output and m[1] in globals_for:
                names[m[1]] = m[2]
        if m := re.search(r'wl_output#(\d+)\.mode\((\d+), (\d+), (\d+), \d+\)', line):
            if int(m[2]) & 1:
                modes[m[1]] = (int(m[3]), int(m[4]))
        if m := re.search(r'wl_output#(\d+)\.scale\((\d+)\)', line):
            scales[m[1]] = int(m[2])
        if m := re.search(r'wl_output#(\d+)\.geometry\(.*?, (\d+)\)', line):
            transforms[m[1]] = int(m[2])
        assert not re.search(
            r"(?:xdg_wm_base#\d+\.get_xdg_surface|xdg_surface#\d+\.get_(?:toplevel|popup)|"
            r"wl_shell#\d+\.get_shell_surface|wl_subcompositor#\d+\.get_subsurface)\(",
            line), "unexpected native app/popup/subsurface role"
        if m := re.search(r'zwlr_layer_shell_v1#(\d+)\.get_layer_surface\(new id zwlr_layer_surface_v1#(\d+), wl_surface#(\d+), (wl_output#\d+|nil|null), (\d+), "lawn-shell-passive-clock-fixture"\)', line):
            manager, new_role, new_root, output, initial_layer = m.groups()
            assert selected_marker and selected is not None and root is None, "unexpected second fixture root"
            assert output == f"wl_output#{selected}" and initial_layer == "1", "unexpected output or non-Bottom layer"
            role_registry = registry_for[manager]
            assert globals_for.get(selected, (None, None))[0] == role_registry
            if exact_output:
                assert inventory_registry == role_registry, "role does not use the retained inventory owner"
            assert complete_outputs(role_registry)
            role, root, layer = new_role, new_root, int(initial_layer)
        elif re.search(r"zwlr_layer_shell_v1#\d+\.get_layer_surface\(", line):
            raise AssertionError("unexpected LayerShell namespace/role")
        if m := re.search(r"zwlr_layer_surface_v1#(\d+)\.set_size\((\d+), (\d+)\)", line):
            if m[1] == role:
                geometry = (int(m[2]), int(m[3]))
        if m := re.search(r"zwlr_layer_surface_v1#(\d+)\.set_anchor\((\d+)\)", line):
            if m[1] == role:
                anchor = int(m[2])
        if m := re.search(r"zwlr_layer_surface_v1#(\d+)\.set_exclusive_zone\((-?\d+)\)", line):
            if m[1] == role:
                exclusive = int(m[2])
        if m := re.search(r"zwlr_layer_surface_v1#(\d+)\.set_keyboard_interactivity\((\d+)\)", line):
            if m[1] == role:
                keyboard = int(m[2])
        if m := re.search(r"zwlr_layer_surface_v1#(\d+)\.set_layer\((\d+)\)", line):
            if m[1] == role:
                layer = int(m[2])
        if m := re.search(r"zwlr_layer_surface_v1#(\d+)\.configure\((\d+), (\d+), (\d+)\)", line):
            if m[1] == role:
                # A new observed event is a new configure incarnation, even
                # when the serial or dimensions happen to be the same.
                configure_generation += 1
                configured = (configure_generation, m[2], int(m[3]), int(m[4]))
                pending_configures.append(configured)
        if m := re.search(r"zwlr_layer_surface_v1#(\d+)\.ack_configure\((\d+)\)", line):
            if m[1] == role:
                # libwayland can log several received configure events
                # before dispatch handles/acks the first one. An ack may
                # consume any already observed pending configure and
                # supersedes all earlier ones, but never a future, duplicate,
                # superseded or ambiguous serial.
                matches = [(i, event) for i, event in enumerate(pending_configures)
                           if event[1] == m[2]]
                assert len(matches) == 1, "ack lacks unique pending observed configure"
                index, acknowledged = matches[0]
                del pending_configures[:index + 1]
        if m := re.search(r"zwlr_layer_surface_v1#(\d+)\.closed\(", line):
            if m[1] == role:
                assert retired, "clock role closed before deliberate retirement"
        if m := re.search(r"wl_compositor#\d+\.create_region\(new id wl_region#(\d+)\)", line):
            regions[m[1]] = True
        if m := re.search(r"wl_region#(\d+)\.(add|subtract)\(", line):
            regions[m[1]] = False
        if m := re.search(r"wl_surface#(\d+)\.set_input_region\(([^)]+)\)", line):
            if m[1] == root and not root_destroyed:
                region = re.fullmatch(r"wl_region#(\d+)", m[2])
                empty_input = bool(region and regions.get(region[1], False))
        if m := re.search(r"wl_region#(\d+)\.destroy\(", line):
            regions.pop(m[1], None)
        if m := re.search(r"SHELL-CLOCK-REGISTER phase=(\d+) attempt=(\d+) text=(\d+:\d+)", line):
            key = (int(m[1]), int(m[2]))
            assert root is not None and not root_destroyed and not retired, "no current clock root"
            assert key == next_pin and key != registered and 1 <= key[1] <= 8
            assert m[3] == labels.get(key[0]), "unexpected controlled clock label"
            registered = key
        if m := re.search(r"wp_presentation#(\d+)\.feedback\(wl_surface#(\d+), new id wp_presentation_feedback#(\d+)\)", line):
            if m[2] == root and not root_destroyed and registry_for.get(m[1]) == role_registry:
                assert registered is not None and not retired
                assert m[3] not in pending, "duplicate native receipt"
                pending[m[3]] = {"key": registered, "commit": None, "outputs": set()}
        if m := re.search(r"wl_surface#(\d+)\.attach\(([^,]+),", line):
            if m[1] == root and not root_destroyed:
                assert re.fullmatch(r"wl_buffer#\d+", m[2]) or m[2] in ("nil", "null")
                attach = re.fullmatch(r"wl_buffer#\d+", m[2]) is not None
        if m := re.search(r"wl_surface#(\d+)\.commit\(", line):
            if m[1] == root and not root_destroyed:
                submitted = attach
                attach = None
                if submitted is not None:
                    if submitted:
                        assert not retired, "clock submitted new content after retirement"
                        ever_mapped = True
                    else:
                        assert retired or not ever_mapped, "live clock detached before retirement"
                    attachment_epoch += 1
                    mapped = submitted
                    if not submitted:
                        configured = acknowledged = None
                        pending_configures.clear()
                if mapped:
                    # Every mapped commit, including retained buffer commits.
                    # An older observed/acked configure may legitimately be
                    # committed while a newer event is queued. It is safe
                    # geometry here, not a current positive witness.
                    assert safe_role(), "mapped clock lacks exact geometry, empty input, or zero reservation"
                    committed_config = acknowledged
                else:
                    committed_config = None
                for receipt in pending.values():
                    if receipt["commit"] is None:
                        receipt["commit"] = (submitted is True, witness())
        if m := re.search(r"wp_presentation_feedback#(\d+)\.sync_output\(([^)]+)\)", line):
            if receipt := pending.get(m[1]):
                observed = re.fullmatch(r"wl_output#(\d+)", m[2])
                receipt["outputs"].add(observed[1] if observed and registry_for.get(observed[1]) == role_registry else None)
        if m := re.search(r"wp_presentation_feedback#(\d+)\.(presented|discarded)\(", line):
            receipt = pending.pop(m[1], None)
            if receipt and m[2] == "presented" and witness() is not None:
                if receipt["commit"] == (True, witness()) and receipt["outputs"] == {selected}:
                    positives.setdefault(receipt["key"], set()).add(witness())
        if m := re.search(r"SHELL-CLOCK-RETRY phase=(\d+) from=(\d+) to=(\d+) terminal=(Cancelled|Discarded)", line):
            before = (int(m[1]), int(m[2]))
            assert registered == next_pin == before and before[0] not in accepted and not retired
            assert int(m[3]) == before[1] + 1 <= 8
            next_pin = (before[0], int(m[3]))
        if m := re.search(r"SHELL-CLOCK-PRESENTED phase=(\d+) attempt=(\d+) text=(\d+:\d+) output=Some\(DisplayId\((\d+)\)\)", line):
            key = (int(m[1]), int(m[2]))
            assert key == registered == next_pin and m[3] == labels.get(key[0]) and m[4] == selected_display
            assert witness() is not None and witness() in positives.get(key, set()), "clock receipt lacks matching current wire evidence"
            assert key[0] == len(accepted) + 1 and not retired and not root_destroyed
            accepted.append(key[0])
        if "SHELL-CLOCK-UNCHANGED phase=1 text=12:34" in line:
            assert accepted == [1] and not unchanged and not changed
            unchanged = True
        if "SHELL-CLOCK-CHANGED phase=2 text=12:35" in line:
            assert unchanged and accepted == [1] and not changed
            changed = True
            next_pin = (2, 1)
        if "SHELL-CLOCK-RETIRED phase=2 late_observation_ignored=true held_receipt_ignored=true" in line:
            assert accepted == [1, 2] and unchanged and changed and not retired
            retired = True
        if m := re.search(r"zwlr_layer_surface_v1#(\d+)\.destroy\(", line):
            if m[1] == role:
                assert retired and not role_destroyed
                role_destroyed = True
        if m := re.search(r"wl_surface#(\d+)\.destroy\(", line):
            if m[1] == root and not root_destroyed:
                assert retired
                root_destroyed = True
        if "PASS SHELL-PASSIVE-CLOCK content-only changed-minute retired no-actions" in line:
            assert not passed and root_destroyed and role_destroyed and retired
            passed = True
    assert passed and accepted == [1, 2] and unchanged and changed and retired
    assert root_destroyed and role_destroyed
    if exact_output:
        assert inventory_seen and barrier_done
        print("PASS SHELL-CLOCK-XDG-LAYOUT matched independent distinct logical fixture rectangles before/after")
        print("PASS SHELL-CLOCK-EXACT-OUTPUT two named bindings, actual barrier and named second fixture target")
    print("PASS SHELL-CLOCK-WIRE exact selected output, Bottom 800x32, zero reservation and empty input; two current root receipts and retirement")


if __name__ == "__main__":
    from pathlib import Path
    if len(sys.argv) == 3 and sys.argv[1] == "--check-layout":
        parse_fixture_layout(Path(sys.argv[2]).read_text())
        print("PASS SHELL-CLOCK-XDG-PREFLIGHT two distinct logical fixture rectangles")
    else:
        exact = len(sys.argv) == 5 and sys.argv[2] == "--exact-output"
        assert len(sys.argv) == 2 or exact
        layout = (same_fixture_layout(Path(sys.argv[3]).read_text(), Path(sys.argv[4]).read_text())
                  if exact else None)
        with open(sys.argv[1], encoding="utf-8", errors="replace") as trace:
            check(trace, exact_output=exact, fixture_layout=layout)

#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright 2022 - 2025 Zed Industries, Inc.
# Copyright 2026 Longbridge.
"""Verify actual libwayland wire evidence for the disposable Shell fixture.
Derived from GPUI Fast's presentation_trace.py (c645bb0), extended for the
test-only synthetic host, explicit output pin, LayerShell configure and input.
This is content-only qualification, not a secure Lawn host receipt.
"""
import re
import sys


def check(lines):
    selected = None
    current_attempt = None
    opens, roots, roles, registry_for = {}, {}, {}, {}
    globals_for, active_globals, modes, scales, transforms = {}, {}, {}, {}, {}
    regions, input_empty, attach, mapped, pending = {}, {}, {}, {}, {}
    role_state, positive_wire, prior, content = {}, {}, {}, []
    stale = None
    destroyed = set()
    passed = False
    for original in lines:
        line = original.replace("@", "#")
        if match := re.search(r"SHELL-FIXTURE-SELECTED output=Some\(DisplayId\((\d+)\)\) viewport=800x600", line):
            assert selected is None, "duplicate independent display selection"
            selected = match[1]
        if match := re.search(r"SHELL-FIXTURE-OPEN attempt=(\d+) expected=Some\(DisplayId\((\d+)\)\)", line):
            current_attempt = int(match[1])
            assert selected == match[2] and current_attempt not in opens, "attempt changed selected display"
            opens[current_attempt] = None
        if match := re.search(r'wl_registry#(\d+)\.global\((\d+), "wl_output", \d+\)', line):
            active_globals.setdefault(match[1], set()).add(match[2])
        if match := re.search(r'wl_registry#(\d+)\.global_remove\((\d+)\)', line):
            active_globals.setdefault(match[1], set()).discard(match[2])
        if match := re.search(r'wl_registry#(\d+)\.bind\((\d+), "(wp_presentation|zwlr_layer_shell_v1|wl_output)", \d+, new id [^#]+#(\d+)\)', line):
            registry_for[match[4]] = match[1]
            if match[3] == "wl_output":
                globals_for[match[4]] = (match[1], match[2])
        if match := re.search(r'wl_output#(\d+)\.mode\((\d+), (\d+), (\d+), \d+\)', line):
            if int(match[2]) & 1:
                modes[match[1]] = (int(match[3]), int(match[4]))
        if match := re.search(r'wl_output#(\d+)\.scale\((\d+)\)', line):
            scales[match[1]] = int(match[2])
        if match := re.search(r'wl_output#(\d+)\.geometry\(.*?, (\d+)\)', line):
            transforms[match[1]] = int(match[2])
        if match := re.search(r'zwlr_layer_shell_v1#(\d+)\.get_layer_surface\(new id zwlr_layer_surface_v1#(\d+), wl_surface#(\d+), (wl_output#\d+|nil|null), \d+, "lawn-shell-content-feedback-fixture"\)', line):
            manager, role, surface, output = match.groups()
            assert current_attempt is not None and opens[current_attempt] is None, "unexpected/duplicate fixture native root"
            registry = registry_for[manager]
            assert output == f"wl_output#{selected}", "role output differs from independently selected display"
            assert globals_for.get(selected, (None, None))[0] == registry, "selected output is not bound on role registry"
            assert active_globals.get(registry) == {globals_for[selected][1]}, "not one current output global"
            entry = (current_attempt, registry, role, surface)
            opens[current_attempt] = entry
            roots[surface] = entry
            roles[role] = entry
            role_state[role] = {"configure": None, "ack": None, "keyboard": None, "exclusive": None}
            input_empty.pop(surface, None)
            attach.pop(surface, None)
            mapped[surface] = False
        if match := re.search(r"zwlr_layer_surface_v1#(\d+)\.configure\((\d+), (\d+), (\d+)\)", line):
            if match[1] in role_state:
                role_state[match[1]]["configure"] = (match[2], int(match[3]), int(match[4]))
        if match := re.search(r"zwlr_layer_surface_v1#(\d+)\.ack_configure\((\d+)\)", line):
            if match[1] in role_state:
                role_state[match[1]]["ack"] = match[2]
        if match := re.search(r"zwlr_layer_surface_v1#(\d+)\.set_keyboard_interactivity\((\d+)\)", line):
            if match[1] in role_state:
                role_state[match[1]]["keyboard"] = int(match[2])
        if match := re.search(r"zwlr_layer_surface_v1#(\d+)\.set_exclusive_zone\((-?\d+)\)", line):
            if match[1] in role_state:
                role_state[match[1]]["exclusive"] = int(match[2])
        if match := re.search(r"wl_compositor#\d+\.create_region\(new id wl_region#(\d+)\)", line):
            regions[match[1]] = True
        if match := re.search(r"wl_region#(\d+)\.(add|subtract)\(", line):
            regions[match[1]] = False  # only a genuinely empty unmodified region qualifies
        if match := re.search(r"wl_surface#(\d+)\.set_input_region\(([^)]+)\)", line):
            if match[1] in roots:
                region = re.fullmatch(r"wl_region#(\d+)", match[2])
                input_empty[match[1]] = bool(region and regions.get(region[1], False))
        if match := re.search(r"wl_region#(\d+)\.destroy\(", line):
            regions.pop(match[1], None)
        if match := re.search(r"wp_presentation#(\d+)\.feedback\(wl_surface#(\d+), new id wp_presentation_feedback#(\d+)\)", line):
            entry = roots.get(match[2])
            # Mesa's separate manager is not the GPUI role owner.
            if entry and registry_for.get(match[1]) == entry[1]:
                pending[match[3]] = {"entry": entry, "commit": None, "outputs": set()}
        if match := re.search(r"wl_surface#(\d+)\.attach\(([^,]+),", line):
            if match[1] in roots:
                buffer = match[2]
                assert re.fullmatch(r"wl_buffer#\d+", buffer) or buffer in ("nil", "null"), "unknown attach state"
                attach[match[1]] = re.fullmatch(r"wl_buffer#\d+", buffer) is not None
        if match := re.search(r"wl_surface#(\d+)\.commit\(", line):
            surface = match[1]
            if surface in roots:
                entry = roots[surface]
                role = role_state[entry[2]]
                assert surface in mapped, "unknown current mapping state"
                submitted = attach.pop(surface, None)
                if submitted is not None:
                    mapped[surface] = submitted
                new_buffer = submitted is True
                # Input/role-only commits also apply to the retained mapped
                # buffer; checking only new attachments misses this case.
                if mapped[surface]:
                    assert input_empty.get(surface) is True, "fixture mapped with nonempty input region"
                    assert role["keyboard"] == 0 and role["exclusive"] == 0, "fixture role requested focus/reservation"
                for receipt in pending.values():
                    if receipt["entry"] == entry and receipt["commit"] is None:
                        config = role["configure"]
                        receipt["commit"] = (new_buffer, config, role["ack"])
        if match := re.search(r"wp_presentation_feedback#(\d+)\.sync_output\(([^)]+)\)", line):
            receipt = pending.get(match[1])
            if receipt:
                output = re.fullmatch(r"wl_output#(\d+)", match[2])
                receipt["outputs"].add(output[1] if output and registry_for.get(output[1]) == receipt["entry"][1] else None)
        if match := re.search(r"wp_presentation_feedback#(\d+)\.(presented|discarded)\(", line):
            receipt = pending.pop(match[1], None)
            if receipt and match[2] == "presented":
                attempt, registry, role_id, _ = receipt["entry"]
                commit = receipt["commit"]
                current = role_state.get(role_id)
                # Only exact live, current configure and newly attached buffer
                # with mapped selected output qualifies. Discarded/superseded
                # receipts do not contribute even if a later frame succeeds.
                if (commit is not None and commit[0] and commit[1] is not None
                    and commit[1][1:] == (96, 96) and commit[2] == commit[1][0]
                    and current is not None and current["configure"] == commit[1]
                    and receipt["outputs"] == {selected}
                    and active_globals.get(registry) == {globals_for[selected][1]}
                    and modes.get(selected) == (800, 600)
                    and scales.get(selected) == 1
                    and transforms.get(selected) == 0):
                    positive_wire[attempt] = positive_wire.get(attempt, 0) + 1
        if match := re.search(r"wl_surface#(\d+)\.destroy\(", line):
            removed = roots.pop(match[1], None)
            if removed is not None:
                destroyed.add(removed[0])
            attach.pop(match[1], None)
            mapped.pop(match[1], None)
            input_empty.pop(match[1], None)
        if match := re.search(r"SHELL-FIXTURE-WIRE attempt=(\d+) output=Some\(DisplayId\((\d+)\)\)", line):
            attempt = int(match[1])
            assert match[2] == selected and positive_wire.get(attempt, 0) > 0, "raw receipt lacks prior exact wire evidence"
            assert attempt not in prior, "duplicate accepted actual native witness"
            prior[attempt] = True
        if match := re.search(r"SHELL-FIXTURE-CONTENT-ONLY attempt=(\d+) prepared=true current=false actions=false", line):
            attempt = int(match[1])
            assert attempt in prior and attempt not in content, "content-only not backed by actual native witness"
            content.append(attempt)
        if match := re.search(r"SHELL-FIXTURE-STALE old=(\d+) successor=(\d+) ignored=true successor_pending=true", line):
            old, successor = map(int, match.groups())
            assert stale is None and old in prior and successor in prior and old < successor
            assert old in destroyed, "old actual native surface was not destroyed before stale consumption"
            stale = (old, successor)
        if "PASS SHELL-CONTENT-FEEDBACK synthetic-owner native-layer content-only no-actions" in line:
            passed = True
    assert passed and selected is not None and stale is not None
    assert len(prior) == 3 and len(content) == 2 and 3 <= len(opens) <= 24
    assert content[0] < stale[0] < stale[1] == content[1]
    assert set(prior) == {content[0], stale[0], stale[1]}
    print("PASS SHELL-WIRE exact actual preselected output + committed configure + noninteractive native LayerShell; positive and stale consumer fixture")


if __name__ == "__main__":
    with open(sys.argv[1], encoding="utf-8", errors="replace") as trace:
        check(trace)

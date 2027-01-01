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
    registrations, next_render = {}, {}
    globals_for, active_globals, modes, scales, transforms = {}, {}, {}, {}, {}
    regions, input_empty, attach, mapped, pending = {}, {}, {}, {}, {}
    role_state, positive_wire, prior, content = {}, {}, {}, []
    attachment_epoch = {}
    stale = None
    destroyed = set()
    passed = False

    def live_attempt(attempt):
        entry = opens.get(attempt)
        return (current_attempt == attempt and entry is not None
                and roots.get(entry[3]) == entry and roles.get(entry[2]) == entry
                and attempt not in destroyed)

    def mapped_witness(attempt):
        # Compare to the actual current committed attachment and configure,
        # never to a later remap of the same Wayland object ID.
        if not live_attempt(attempt):
            return None
        _, registry, role_id, surface = opens[attempt]
        role = role_state[role_id]
        configured = role["configure"]
        if (mapped.get(surface) is not True or configured is None
                or configured[1:] != (96, 96) or role["ack"] != configured[0]
                or role["keyboard"] != 0 or role["exclusive"] != 0 or role["layer"] != 2
                or input_empty.get(surface) is not True
                or active_globals.get(registry) != {globals_for[selected][1]}
                or modes.get(selected) != (800, 600)
                or scales.get(selected) != 1 or transforms.get(selected) != 0):
            return None
        return (attachment_epoch[surface], configured)

    def current_receipt(key):
        witness = mapped_witness(key[0])
        return witness is not None and witness in positive_wire.get(key, set())

    for original in lines:
        line = original.replace("@", "#")
        if match := re.search(r"SHELL-FIXTURE-SELECTED output=Some\(DisplayId\((\d+)\)\) viewport=800x600", line):
            assert selected is None, "duplicate independent display selection"
            selected = match[1]
        if match := re.search(r"SHELL-FIXTURE-OPEN attempt=(\d+) expected=Some\(DisplayId\((\d+)\)\)", line):
            assert not roots and not passed, "previous fixture native root not retired"
            current_attempt = int(match[1])
            assert selected == match[2] and current_attempt not in opens, "attempt changed selected display"
            opens[current_attempt] = None
            next_render[current_attempt] = 1
        if match := re.search(r"SHELL-FIXTURE-REGISTER attempt=(\d+) render=(\d+) expected=Some\(DisplayId\((\d+)\)\)", line):
            attempt, render = map(int, match.groups()[:2])
            assert match[3] == selected and live_attempt(attempt), "registration lacks current isolated root/output"
            assert next_render.get(attempt) == render and 1 <= render <= 8, "registration lacks exact new authoring"
            assert registrations.get(attempt, 0) < render, "duplicate/old registration"
            registrations[attempt] = render
        if match := re.search(r"SHELL-FIXTURE-REAUTHOR attempt=(\d+) from=(\d+) to=(\d+) terminal=(Cancelled|Discarded)", line):
            attempt, old_render, new_render = map(int, match.groups()[:3])
            assert live_attempt(attempt), "reauthor lacks current isolated root"
            assert registrations.get(attempt) == old_render and next_render.get(attempt) == old_render
            assert new_render == old_render + 1 and new_render <= 8 and (attempt, old_render) not in prior
            next_render[attempt] = new_render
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
        # No application window, popup, legacy shell role or subsurface
        # belongs in this three-root inputless fixture. Role-less helper
        # objects and protocol bindings are not application surfaces.
        assert not re.search(
            r"(?:xdg_wm_base#\d+\.get_xdg_surface|xdg_surface#\d+\.get_(?:toplevel|popup)|"
            r"wl_shell#\d+\.get_shell_surface|wl_subcompositor#\d+\.get_subsurface)\(",
            line), "unexpected non-fixture native role"
        layer_request = re.search(r"zwlr_layer_shell_v1#\d+\.get_layer_surface\(", line)
        if match := re.search(r'zwlr_layer_shell_v1#(\d+)\.get_layer_surface\(new id zwlr_layer_surface_v1#(\d+), wl_surface#(\d+), (wl_output#\d+|nil|null), (\d+), "lawn-shell-content-feedback-fixture"\)', line):
            manager, role, surface, output, layer = match.groups()
            assert layer == "2", "fixture layer is not Top"
            assert current_attempt is not None and opens[current_attempt] is None, "unexpected/duplicate fixture native root"
            registry = registry_for[manager]
            assert output == f"wl_output#{selected}", "role output differs from independently selected display"
            assert globals_for.get(selected, (None, None))[0] == registry, "selected output is not bound on role registry"
            assert active_globals.get(registry) == {globals_for[selected][1]}, "not one current output global"
            entry = (current_attempt, registry, role, surface)
            opens[current_attempt] = entry
            roots[surface] = entry
            roles[role] = entry
            role_state[role] = {"configure": None, "ack": None, "keyboard": None, "exclusive": None, "layer": int(layer)}
            input_empty.pop(surface, None)
            attach.pop(surface, None)
            mapped[surface] = False
            attachment_epoch[surface] = 0
        elif layer_request:
            raise AssertionError("unexpected non-fixture LayerShell namespace or role")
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
        if match := re.search(r"zwlr_layer_surface_v1#(\d+)\.set_layer\((\d+)\)", line):
            if match[1] in role_state:
                role_state[match[1]]["layer"] = int(match[2])
        if match := re.search(r"zwlr_layer_surface_v1#(\d+)\.destroy\(", line):
            roles.pop(match[1], None)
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
                render = registrations.get(entry[0])
                if render is not None:
                    pending[match[3]] = {"entry": entry, "render": render, "commit": None, "outputs": set()}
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
                    attachment_epoch[surface] += 1
                    mapped[surface] = submitted
                    if not submitted:
                        role["configure"] = None
                        role["ack"] = None
                new_buffer = submitted is True
                # Input/role-only commits also apply to the retained mapped
                # buffer; checking only new attachments misses this case.
                if mapped[surface]:
                    assert input_empty.get(surface) is True, "fixture mapped with nonempty input region"
                    assert role["keyboard"] == 0 and role["exclusive"] == 0, "fixture role requested focus/reservation"
                    assert role["layer"] == 2, "fixture layer is not Top"
                for receipt in pending.values():
                    if receipt["entry"] == entry and receipt["commit"] is None:
                        config = role["configure"]
                        receipt["commit"] = (new_buffer, config, role["ack"], attachment_epoch[surface])
        if match := re.search(r"wp_presentation_feedback#(\d+)\.sync_output\(([^)]+)\)", line):
            receipt = pending.get(match[1])
            if receipt:
                output = re.fullmatch(r"wl_output#(\d+)", match[2])
                receipt["outputs"].add(output[1] if output and registry_for.get(output[1]) == receipt["entry"][1] else None)
        if match := re.search(r"wp_presentation_feedback#(\d+)\.(presented|discarded)\(", line):
            receipt = pending.pop(match[1], None)
            if receipt and match[2] == "presented":
                attempt, _, _, _ = receipt["entry"]
                commit = receipt["commit"]
                witness = mapped_witness(attempt)
                # Only the exact current mapped attachment with a real
                # configure/ack and the preselected output qualifies.
                if (witness is not None and commit is not None and commit[0]
                    and witness == (commit[3], commit[1]) and commit[2] == commit[1][0]
                    and receipt["outputs"] == {selected}):
                    key = (attempt, receipt["render"])
                    positive_wire.setdefault(key, set()).add(witness)
        if match := re.search(r"wl_surface#(\d+)\.destroy\(", line):
            removed = roots.pop(match[1], None)
            if removed is not None:
                destroyed.add(removed[0])
                roles.pop(removed[2], None)
                role_state.pop(removed[2], None)
            attachment_epoch.pop(match[1], None)
            attach.pop(match[1], None)
            mapped.pop(match[1], None)
            input_empty.pop(match[1], None)
        if match := re.search(r"SHELL-FIXTURE-WIRE attempt=(\d+) render=(\d+) output=Some\(DisplayId\((\d+)\)\)", line):
            attempt, render = map(int, match.groups()[:2])
            key = (attempt, render)
            assert live_attempt(attempt), "wire marker lacks current isolated root"
            assert match[3] == selected and registrations.get(attempt) == render and current_receipt(key), "raw receipt lacks prior exact wire evidence for this new draw"
            assert key not in prior, "duplicate accepted actual native witness"
            prior[key] = True
        if match := re.search(r"SHELL-FIXTURE-CONTENT-ONLY attempt=(\d+) render=(\d+) prepared=true current=false actions=false", line):
            key = tuple(map(int, match.groups()))
            assert live_attempt(key[0]) and key in prior and key not in content and current_receipt(key), "content-only not backed by current actual native witness"
            content.append(key)
        if match := re.search(r"SHELL-FIXTURE-STALE old=(\d+)/(\d+) successor=(\d+)/(\d+) ignored=true successor_pending=true", line):
            old = tuple(map(int, match.groups()[:2]))
            successor = tuple(map(int, match.groups()[2:]))
            assert stale is None and old in prior and successor in prior and old[0] < successor[0]
            assert old[0] in destroyed and current_receipt(successor), "stale consumption lacks destroyed old/current successor native roots"
            stale = (old, successor)
        if "PASS SHELL-CONTENT-FEEDBACK synthetic-owner native-layer content-only no-actions" in line:
            assert not passed and not roots and destroyed == set(opens), "not all fixture native roots were destroyed before completion"
            passed = True
    assert passed and selected is not None and stale is not None
    assert len(prior) == 3 and len(content) == 2 and len(opens) == 3
    assert content[0][0] < stale[0][0] < stale[1][0] and stale[1] == content[1]
    assert set(prior) == {content[0], stale[0], stale[1]}
    assert not roots and destroyed == set(opens)
    print("PASS SHELL-WIRE exact actual preselected output + committed configure + noninteractive native LayerShell; positive and stale consumer fixture")


if __name__ == "__main__":
    with open(sys.argv[1], encoding="utf-8", errors="replace") as trace:
        check(trace)

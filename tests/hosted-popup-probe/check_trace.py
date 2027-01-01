#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Verify isolated actual parent + child presentation on the same output."""
import re
import sys


def check(lines):
    selected = None
    opening = None
    entries, surfaces, layer_roles, xdg, popups = {}, {}, {}, {}, {}
    registry_for, output_globals, globals_live = {}, {}, {}
    modes, scales, transforms, regions = {}, {}, {}, {}
    feedback, positives, accepted, retired = {}, {}, set(), set()
    stale = passed = False
    held = cancelled = None

    def add(key, surface, registry):
        assert opening == key and key not in entries and surface not in surfaces
        entry = dict(key=key, surface=surface, registry=registry,
                     draw=0, next=1, cfg=None, ack=None, mapped=False,
                     attach=None, input=False, dead=False, role_dead=False,
                     keyboard=None, exclusive=None, popup_size=None)
        entries[key] = entry
        surfaces[surface] = entry
        return entry

    for raw in lines:
        line = raw.replace("@", "#")
        if m := re.search(r"POP-SELECT output=Some\(DisplayId\((\d+)\)\) viewport=800x600", line):
            assert selected is None
            selected = m[1]
        if m := re.search(r"POP-OPEN pair=(\d+) kind=(parent|popup)", line):
            opening = (int(m[1]), m[2])
            assert opening not in entries and selected is not None
            if opening[1] == "popup":
                assert (opening[0], "parent") in accepted
            elif opening[0] == 2:
                assert 1 in retired and cancelled is not None
        if m := re.search(r'wl_registry#(\d+)\.global\((\d+), "wl_output", \d+\)', line):
            globals_live.setdefault(m[1], set()).add(m[2])
        if m := re.search(r"wl_registry#(\d+)\.global_remove\((\d+)\)", line):
            globals_live.setdefault(m[1], set()).discard(m[2])
        if m := re.search(r'wl_registry#(\d+)\.bind\((\d+), "(wp_presentation|zwlr_layer_shell_v1|xdg_wm_base|wl_output)", \d+, new id [^#]+#(\d+)\)', line):
            registry_for[m[4]] = m[1]
            if m[3] == "wl_output":
                output_globals[m[4]] = (m[1], m[2])
        if m := re.search(r"wl_output#(\d+)\.mode\((\d+), (\d+), (\d+), \d+\)", line):
            if int(m[2]) & 1:
                modes[m[1]] = (int(m[3]), int(m[4]))
        if m := re.search(r"wl_output#(\d+)\.scale\((\d+)\)", line):
            scales[m[1]] = int(m[2])
        if m := re.search(r"wl_output#(\d+)\.geometry\(.*?, (\d+)\)", line):
            transforms[m[1]] = int(m[2])
        if m := re.search(r'zwlr_layer_shell_v1#(\d+)\.get_layer_surface\(new id zwlr_layer_surface_v1#(\d+), wl_surface#(\d+), (wl_output#\d+|nil|null), \d+, "lawn-shell-popup-parent-fixture"\)', line):
            assert opening and opening[1] == "parent"
            assert m[4] == f"wl_output#{selected}"
            registry = registry_for[m[1]]
            assert output_globals[selected][0] == registry
            layer_roles[m[2]] = add(opening, m[3], registry)
        if m := re.search(r"xdg_wm_base#(\d+)\.get_xdg_surface\(new id xdg_surface#(\d+), wl_surface#(\d+)\)", line):
            xdg[m[2]] = (m[3], registry_for.get(m[1]))
        if m := re.search(r"xdg_surface#(\d+)\.get_popup\(new id xdg_popup#(\d+), (nil|null|xdg_surface#\d+), xdg_positioner#\d+\)", line):
            assert opening and opening[1] == "popup" and m[3] in ("nil", "null")
            surface, registry = xdg[m[1]]
            entry = add(opening, surface, registry)
            entry["xdg"] = m[1]
            entry["parent"] = None
            popups[m[2]] = entry
        if m := re.search(r"zwlr_layer_surface_v1#(\d+)\.get_popup\(xdg_popup#(\d+)\)", line):
            parent, popup = layer_roles[m[1]], popups[m[2]]
            assert parent["key"] == (popup["key"][0], "parent")
            assert parent["registry"] == popup["registry"] and not parent["dead"]
            assert popup["parent"] is None
            popup["parent"] = parent
        if m := re.search(r"xdg_popup#(\d+)\.grab\(", line):
            assert m[1] not in popups, "popup unexpectedly requested input grab"
        if m := re.search(r"zwlr_layer_surface_v1#(\d+)\.configure\((\d+), (\d+), (\d+)\)", line):
            if m[1] in layer_roles:
                layer_roles[m[1]]["cfg"] = (m[2], int(m[3]), int(m[4]))
        if m := re.search(r"zwlr_layer_surface_v1#(\d+)\.ack_configure\((\d+)\)", line):
            if m[1] in layer_roles:
                layer_roles[m[1]]["ack"] = m[2]
        if m := re.search(r"zwlr_layer_surface_v1#(\d+)\.set_keyboard_interactivity\((\d+)\)", line):
            if m[1] in layer_roles:
                layer_roles[m[1]]["keyboard"] = int(m[2])
        if m := re.search(r"zwlr_layer_surface_v1#(\d+)\.set_exclusive_zone\((-?\d+)\)", line):
            if m[1] in layer_roles:
                layer_roles[m[1]]["exclusive"] = int(m[2])
        if m := re.search(r"xdg_popup#(\d+)\.configure\((-?\d+), (-?\d+), (\d+), (\d+)\)", line):
            if m[1] in popups:
                popups[m[1]]["popup_size"] = (int(m[4]), int(m[5]))
        if m := re.search(r"xdg_surface#(\d+)\.configure\((\d+)\)", line):
            for e in popups.values():
                if e["xdg"] == m[1] and not e["dead"]:
                    assert e["popup_size"] is not None
                    e["cfg"] = (m[2], *e["popup_size"])
        if m := re.search(r"xdg_surface#(\d+)\.ack_configure\((\d+)\)", line):
            for e in popups.values():
                if e["xdg"] == m[1] and not e["dead"]:
                    e["ack"] = m[2]
        if m := re.search(r"wl_compositor#\d+\.create_region\(new id wl_region#(\d+)\)", line):
            regions[m[1]] = True
        if m := re.search(r"wl_region#(\d+)\.(add|subtract)\(", line):
            regions[m[1]] = False
        if m := re.search(r"wl_surface#(\d+)\.set_input_region\(([^)]+)\)", line):
            if m[1] in surfaces:
                region = re.fullmatch(r"wl_region#(\d+)", m[2])
                surfaces[m[1]]["input"] = bool(region and regions.get(region[1], False))
        if m := re.search(r"wl_region#(\d+)\.destroy\(", line):
            regions.pop(m[1], None)
        if m := re.search(r"POP-REGISTER pair=(\d+) kind=(parent|popup) draw=(\d+)", line):
            key = (int(m[1]), m[2])
            e, draw = entries[key], int(m[3])
            assert not e["dead"] and key == opening and e["draw"] < draw == e["next"] <= 8
            e["draw"] = draw
        if m := re.search(r"POP-REAUTHOR pair=(\d+) kind=(parent|popup) from=(\d+) to=(\d+) terminal=(Cancelled|Discarded)", line):
            key = (int(m[1]), m[2])
            e = entries[key]
            assert not e["dead"] and key == opening
            assert e["draw"] == e["next"] == int(m[3]) and int(m[4]) == int(m[3]) + 1 <= 8
            assert key not in accepted
            e["next"] = int(m[4])
        if m := re.search(r"wp_presentation#(\d+)\.feedback\(wl_surface#(\d+), new id wp_presentation_feedback#(\d+)\)", line):
            e = surfaces.get(m[2])
            if e and registry_for.get(m[1]) == e["registry"] and e["draw"]:
                feedback[m[3]] = dict(entry=e, draw=e["draw"], commit=None, outputs=set())
        if m := re.search(r"wl_surface#(\d+)\.attach\(([^,]+),", line):
            if e := surfaces.get(m[1]):
                assert re.fullmatch(r"wl_buffer#\d+", m[2]) or m[2] in ("nil", "null")
                e["attach"] = m[2] not in ("nil", "null")
        if m := re.search(r"wl_surface#(\d+)\.commit\(", line):
            if e := surfaces.get(m[1]):
                new = e["attach"]
                if new is not None:
                    e["mapped"] = new
                    if not new:
                        e["cfg"] = e["ack"] = None
                e["attach"] = None
                if e["mapped"]:
                    assert e["input"] and not e["role_dead"], "mapped with input or dead role"
                    if e["key"][1] == "parent":
                        assert e["keyboard"] == e["exclusive"] == 0
                    else:
                        parent = e["parent"]
                        assert parent is not None and parent["mapped"] and not parent["dead"]
                for f in feedback.values():
                    if f["entry"] is e and f["commit"] is None:
                        f["commit"] = (new is True, e["cfg"], e["ack"])
        if m := re.search(r"wp_presentation_feedback#(\d+)\.sync_output\(([^)]+)\)", line):
            if f := feedback.get(m[1]):
                output = re.fullmatch(r"wl_output#(\d+)", m[2])
                f["outputs"].add(output[1] if output and registry_for.get(output[1]) == f["entry"]["registry"] else None)
        if m := re.search(r"wp_presentation_feedback#(\d+)\.(presented|discarded)\(", line):
            f = feedback.pop(m[1], None)
            if f and m[2] == "presented":
                e, commit = f["entry"], f["commit"]
                dims = (96, 96) if e["key"][1] == "parent" else (48, 32)
                if (not e["dead"] and not e["role_dead"] and e["mapped"] and e["input"]
                    and commit and commit[0]
                    and commit[1] is not None and commit[1][1:] == dims and commit[2] == commit[1][0]
                    and e["cfg"] == commit[1] and f["outputs"] == {selected}
                    and output_globals.get(selected, (None, None))[0] == e["registry"]
                    and globals_live.get(e["registry"]) == {output_globals[selected][1]}
                    and modes.get(selected) == (800, 600) and scales.get(selected) == 1
                    and transforms.get(selected) == 0):
                    positives[(e["key"], f["draw"])] = commit[1]
        if m := re.search(r"POP-PRESENT pair=(\d+) kind=(parent|popup) draw=(\d+) output=Some\(DisplayId\((\d+)\)\)", line):
            key = (int(m[1]), m[2])
            e = entries[key]
            assert key == opening and key not in accepted and not e["dead"]
            assert not e["role_dead"] and e["mapped"] and e["input"]
            assert m[4] == selected and e["draw"] == int(m[3])
            assert output_globals.get(selected, (None, None))[0] == e["registry"]
            assert globals_live.get(e["registry"]) == {output_globals[selected][1]}
            assert modes.get(selected) == (800, 600) and scales.get(selected) == 1
            assert transforms.get(selected) == 0
            cfg = positives.get((key, e["draw"]))
            assert cfg is not None and e["cfg"] == cfg and e["ack"] == cfg[0]
            if key[1] == "parent":
                assert e["keyboard"] == e["exclusive"] == 0
            else:
                parent = e["parent"]
                assert parent is not None and parent["key"] in accepted
                assert not parent["dead"] and not parent["role_dead"] and parent["mapped"] and parent["input"]
                assert parent["keyboard"] == parent["exclusive"] == 0
                assert parent["cfg"] is not None and parent["ack"] == parent["cfg"][0]
            accepted.add(key)
        if m := re.search(r"POP-HELD pair=(\d+) kind=(parent|popup) draw=(\d+) same_surface=true", line):
            key, draw = (int(m[1]), m[2]), int(m[3])
            e = entries[key]
            assert held is None and key == (1, "popup") and key in accepted
            assert key == opening and not e["dead"] and not e["role_dead"] and e["mapped"] and e["input"]
            cfg = positives.get((key, draw))
            assert e["draw"] == draw and cfg is not None and e["cfg"] == cfg and e["ack"] == cfg[0]
            parent = e["parent"]
            assert parent is not None and not parent["dead"] and not parent["role_dead"] and parent["mapped"]
            held = (key, draw)
        if m := re.search(r"POP-HELD-TERMINAL pair=(\d+) kind=(parent|popup) draw=(\d+) outcome=Cancelled", line):
            key, draw = (int(m[1]), m[2]), int(m[3])
            assert cancelled is None and held == (key, draw)
            assert key == (1, "popup") and 1 in retired and (2, "parent") not in entries
            assert entries[key]["dead"] and entries[(1, "parent")]["dead"]
            cancelled = (key, draw)
        if m := re.search(r"xdg_popup#(\d+)\.destroy\(", line):
            if e := popups.pop(m[1], None):
                e["role_dead"] = True
        if m := re.search(r"zwlr_layer_surface_v1#(\d+)\.destroy\(", line):
            if e := layer_roles.pop(m[1], None):
                child = entries.get((e["key"][0], "popup"))
                assert child is not None and child["dead"], "parent role retired before its popup"
                e["role_dead"] = True
        if m := re.search(r"wl_surface#(\d+)\.destroy\(", line):
            if e := surfaces.pop(m[1], None):
                assert e["role_dead"]
                e["dead"] = True
        if m := re.search(r"POP-RETIRE pair=(\d+) child-first=true", line):
            pair = int(m[1])
            assert pair not in retired and all(entries[(pair, kind)]["dead"] for kind in ("parent", "popup"))
            retired.add(pair)
        if "POP-STALE old=1 successor=2 old-handles-invalid=true" in line:
            assert not stale and 1 in retired and (2, "parent") in accepted and (2, "popup") in accepted
            assert all(not entries[(2, kind)]["dead"] for kind in ("parent", "popup"))
            stale = True
        if "PASS POPUP-OWN-FEEDBACK controlled-child-first single-output noninteractive" in line:
            passed = True
    assert passed and stale and retired == {1, 2}
    assert held is not None and cancelled == held
    assert accepted == set(entries) == {(p, k) for p in (1, 2) for k in ("parent", "popup")}
    print("PASS POPUP-WIRE own configured child feedback + exact parent linkage + controlled child-first teardown")


if __name__ == "__main__":
    with open(sys.argv[1], encoding="utf-8", errors="replace") as trace:
        check(trace)

#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
import unittest
from check_trace import check


def trace():
    rows = [
        'wl_registry#2.global(9, "wl_output", 4)',
        'wl_registry#2.bind(9, "wl_output", 4, new id wl_output#4)',
        'wl_registry#2.bind(10, "wp_presentation", 1, new id wp_presentation#5)',
        'wl_registry#2.bind(11, "zwlr_layer_shell_v1", 4, new id zwlr_layer_shell_v1#6)',
        'wl_registry#2.bind(12, "xdg_wm_base", 6, new id xdg_wm_base#7)',
        'wl_output#4.mode(1, 800, 600, 60000)',
        'wl_output#4.scale(1)',
        'wl_output#4.geometry(0, 0, 0, 0, 0, "synthetic", "synthetic", 0)',
        'POP-SELECT output=Some(DisplayId(4)) viewport=800x600',
    ]
    for pair in (1, 2):
        p, c, l, x, r, f, g = (str(pair * 100 + i) for i in range(1, 8))
        rows += [
            f'POP-OPEN pair={pair} kind=parent',
            f'zwlr_layer_shell_v1#6.get_layer_surface(new id zwlr_layer_surface_v1#{l}, wl_surface#{p}, wl_output#4, 2, "lawn-shell-popup-parent-fixture")',
            f'zwlr_layer_surface_v1#{l}.set_keyboard_interactivity(0)',
            f'zwlr_layer_surface_v1#{l}.set_exclusive_zone(0)',
            f'zwlr_layer_surface_v1#{l}.configure(17, 96, 96)',
            f'zwlr_layer_surface_v1#{l}.ack_configure(17)',
            f'wl_compositor#8.create_region(new id wl_region#{r})',
            f'wl_surface#{p}.set_input_region(wl_region#{r})',
            f'wl_region#{r}.destroy()',
            f'POP-REGISTER pair={pair} kind=parent draw=1',
            f'wp_presentation#5.feedback(wl_surface#{p}, new id wp_presentation_feedback#{f})',
            f'wl_surface#{p}.attach(wl_buffer#90, 0, 0)',
            f'wl_surface#{p}.commit()',
            f'wp_presentation_feedback#{f}.sync_output(wl_output#4)',
            f'wp_presentation_feedback#{f}.presented(0, 0, 0, 0, 0, 0, 0)',
            f'POP-PRESENT pair={pair} kind=parent draw=1 output=Some(DisplayId(4))',
            f'POP-OPEN pair={pair} kind=popup',
            f'xdg_wm_base#7.get_xdg_surface(new id xdg_surface#{x}, wl_surface#{c})',
            f'xdg_surface#{x}.get_popup(new id xdg_popup#{r}, nil, xdg_positioner#91)',
            f'zwlr_layer_surface_v1#{l}.get_popup(xdg_popup#{r})',
            f'xdg_popup#{r}.configure(12, 28, 48, 32)',
            f'xdg_surface#{x}.configure(18)',
            f'xdg_surface#{x}.ack_configure(18)',
            'wl_compositor#8.create_region(new id wl_region#92)',
            f'wl_surface#{c}.set_input_region(wl_region#92)',
            'wl_region#92.destroy()',
            f'POP-REGISTER pair={pair} kind=popup draw=1',
            f'wp_presentation#5.feedback(wl_surface#{c}, new id wp_presentation_feedback#{g})',
            f'wl_surface#{c}.attach(wl_buffer#93, 0, 0)',
            f'wl_surface#{c}.commit()',
            f'wp_presentation_feedback#{g}.sync_output(wl_output#4)',
            f'wp_presentation_feedback#{g}.presented(0, 0, 0, 0, 0, 0, 0)',
            f'POP-PRESENT pair={pair} kind=popup draw=1 output=Some(DisplayId(4))',
        ]
        if pair == 1:
            rows.append("POP-HELD pair=1 kind=popup draw=1 same_surface=true")
        if pair == 2:
            rows.append("POP-STALE old=1 successor=2 old-handles-invalid=true")
        rows += [
            f'xdg_popup#{r}.destroy()',
            f'wl_surface#{c}.destroy()',
            f'zwlr_layer_surface_v1#{l}.destroy()',
            f'wl_surface#{p}.destroy()',
            f'POP-RETIRE pair={pair} child-first=true',
        ]
        if pair == 1:
            rows.append("POP-HELD-TERMINAL pair=1 kind=popup draw=1 outcome=Cancelled")
    return rows + ["PASS POPUP-OWN-FEEDBACK controlled-child-first single-output noninteractive"]


class TraceTests(unittest.TestCase):
    def reject(self, change):
        original = trace()
        modified = change(original)
        self.assertNotEqual(original, modified)
        with self.assertRaises((AssertionError, KeyError)):
            check(modified)

    def test_complete(self):
        check(trace())

    def test_parent_feedback_not_child_feedback(self):
        self.reject(lambda rows: [r.replace("feedback(wl_surface#102,", "feedback(wl_surface#101,") for r in rows])

    def test_child_without_parent_attachment(self):
        self.reject(lambda rows: [r for r in rows if r != "zwlr_layer_surface_v1#103.get_popup(xdg_popup#105)"])

    def test_child_grab(self):
        self.reject(lambda rows: [r for row in rows for r in ([row, "xdg_popup#105.grab(wl_seat#10, 1)"] if row.startswith("zwlr_layer_surface_v1#103.get_popup") else [row])])

    def test_child_input_only_commit(self):
        self.reject(lambda rows: [r for row in rows for r in ([row, "wl_surface#102.set_input_region(nil)", "wl_surface#102.commit()"] if row.startswith("POP-PRESENT pair=1 kind=popup") else [row])])

    def test_child_wrong_output(self):
        self.reject(lambda rows: [r.replace("wp_presentation_feedback#107.sync_output(wl_output#4)", "wp_presentation_feedback#107.sync_output(wl_output#99)") for r in rows])

    def test_parent_retired_before_child(self):
        self.reject(lambda rows: [r.replace("xdg_popup#105.destroy()", "zwlr_layer_surface_v1#103.destroy()") for r in rows])

    def test_child_role_dead_before_marker(self):
        self.reject(lambda rows: [r for row in rows for r in (
            ["xdg_popup#105.destroy()", row] if row.startswith("POP-PRESENT pair=1 kind=popup") else [row]
        ) if row != "xdg_popup#105.destroy()"])

    def test_child_detached_before_marker(self):
        self.reject(lambda rows: [r for row in rows for r in (
            ["wl_surface#102.attach(nil, 0, 0)", "wl_surface#102.commit()", row]
            if row.startswith("POP-PRESENT pair=1 kind=popup") else [row]
        )])

    def test_child_configure_changed_before_marker(self):
        self.reject(lambda rows: [r for row in rows for r in (
            ["xdg_popup#105.configure(12, 28, 48, 32)", "xdg_surface#104.configure(19)",
             "xdg_surface#104.ack_configure(19)", row]
            if row.startswith("POP-PRESENT pair=1 kind=popup") else [row]
        )])

    def test_parent_detached_before_child_marker(self):
        self.reject(lambda rows: [r for row in rows for r in (
            ["wl_surface#101.attach(nil, 0, 0)", "wl_surface#101.commit()", row]
            if row.startswith("POP-PRESENT pair=1 kind=popup") else [row]
        )])

    def test_no_new_child_buffer(self):
        self.reject(lambda rows: [r for r in rows if r != "wl_surface#102.attach(wl_buffer#93, 0, 0)"])

    def test_no_held_observer(self):
        self.reject(lambda rows: [r for r in rows if not r.startswith("POP-HELD pair=")])

    def test_held_wrong_scene(self):
        self.reject(lambda rows: [r.replace("POP-HELD pair=1 kind=popup draw=1", "POP-HELD pair=1 kind=popup draw=2") for r in rows])

    def test_held_wrong_surface(self):
        self.reject(lambda rows: [r.replace("POP-HELD pair=1 kind=popup", "POP-HELD pair=1 kind=parent") for r in rows])

    def test_held_terminal_not_cancelled(self):
        self.reject(lambda rows: [r.replace("outcome=Cancelled", "outcome=Presented") for r in rows])

    def test_held_terminal_before_teardown(self):
        self.reject(lambda rows: [r for row in rows for r in (
            [row, "POP-HELD-TERMINAL pair=1 kind=popup draw=1 outcome=Cancelled"]
            if row.startswith("POP-HELD pair=1 kind=popup") else [row]
        ) if not row.startswith("POP-HELD-TERMINAL")])

    def test_child_configure_mismatch(self):
        self.reject(lambda rows: [r.replace("xdg_surface#104.ack_configure(18)", "xdg_surface#104.ack_configure(17)") for r in rows])


if __name__ == "__main__":
    unittest.main()

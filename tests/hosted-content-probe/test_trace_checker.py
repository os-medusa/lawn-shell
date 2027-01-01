#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Synthetic wire-checker regression, not a real Wayland/GPUI test."""
import contextlib
import io
import unittest
from check_trace import check


def fixture(first_extra=(), first_retry=None, first_after_content=()):
    """Three actual-shaped but synthetic root sequences."""
    lines = [
        'wl_registry#2.global(7, "wl_output", 4)',
        'wl_registry#2.bind(7, "wl_output", 4, new id wl_output#17)',
        'wl_registry#2.bind(8, "wp_presentation", 1, new id wp_presentation#18)',
        'wl_registry#2.bind(9, "zwlr_layer_shell_v1", 1, new id zwlr_layer_shell_v1#19)',
        'wl_output#17.geometry(0, 0, 200, 150, 0, "headless", "test", 0)',
        'wl_output#17.mode(1, 800, 600, 60000)',
        'wl_output#17.scale(1)',
        'SHELL-FIXTURE-SELECTED output=Some(DisplayId(17)) viewport=800x600',
    ]
    for attempt in range(1, 4):
        surface = 20 + attempt
        layer = 30 + attempt
        region = 40 + attempt
        receipt = 50 + attempt
        buffer = 60 + attempt
        serial = 70 + attempt
        render = 1
        lines.extend([
            f'SHELL-FIXTURE-OPEN attempt={attempt} expected=Some(DisplayId(17))',
            f'zwlr_layer_shell_v1#19.get_layer_surface(new id zwlr_layer_surface_v1#{layer}, wl_surface#{surface}, wl_output#17, 2, "lawn-shell-content-feedback-fixture")',
            f'wl_compositor#3.create_region(new id wl_region#{region})',
            f'wl_surface#{surface}.set_input_region(wl_region#{region})',
            f'wl_region#{region}.destroy()',
            f'zwlr_layer_surface_v1#{layer}.set_keyboard_interactivity(0)',
            f'zwlr_layer_surface_v1#{layer}.set_exclusive_zone(0)',
            f'zwlr_layer_surface_v1#{layer}.configure({serial}, 96, 96)',
            f'zwlr_layer_surface_v1#{layer}.ack_configure({serial})',
            f'SHELL-FIXTURE-REGISTER attempt={attempt} render=1 expected=Some(DisplayId(17))',
            f'wp_presentation#18.feedback(wl_surface#{surface}, new id wp_presentation_feedback#{receipt})',
            f'wl_surface#{surface}.attach(wl_buffer#{buffer}, 0, 0)',
            f'wl_surface#{surface}.commit()',
            f'wp_presentation_feedback#{receipt}.sync_output(wl_output#17)',
            f'wp_presentation_feedback#{receipt}.presented(0, 1, 0, 0, 0, 1, 0)',
        ])
        if attempt == 1 and first_retry is not None:
            render = 2
            lines.extend([
                'SHELL-FIXTURE-REAUTHOR attempt=1 from=1 to=2 terminal=Cancelled',
                'SHELL-FIXTURE-REGISTER attempt=1 render=2 expected=Some(DisplayId(17))',
            ])
            if first_retry == "new-wire":
                lines.extend([
                    f'wp_presentation#18.feedback(wl_surface#{surface}, new id wp_presentation_feedback#91)',
                    f'wl_surface#{surface}.attach(wl_buffer#92, 0, 0)',
                    f'wl_surface#{surface}.commit()',
                    'wp_presentation_feedback#91.sync_output(wl_output#17)',
                    'wp_presentation_feedback#91.presented(0, 2, 0, 0, 0, 2, 0)',
                ])
        lines.append(f'SHELL-FIXTURE-WIRE attempt={attempt} render={render} output=Some(DisplayId(17))')
        if attempt == 1:
            lines.extend(first_extra)
        if attempt == 3:
            lines.append('SHELL-FIXTURE-STALE old=2/1 successor=3/1 ignored=true successor_pending=true')
        if attempt in (1, 3):
            lines.append(f'SHELL-FIXTURE-CONTENT-ONLY attempt={attempt} render={render} prepared=true current=false actions=false')
        if attempt == 1:
            lines.extend(first_after_content)
        lines.append(f'wl_surface#{surface}.destroy()')
    lines.append('PASS SHELL-CONTENT-FEEDBACK synthetic-owner native-layer content-only no-actions')
    return lines


class RetainedMappingTests(unittest.TestCase):
    def verify(self, extra=(), first_retry=None, first_after_content=()):
        # The synthetic regression must not print the real qualification marker.
        with contextlib.redirect_stdout(io.StringIO()):
            check(fixture(extra, first_retry, first_after_content))

    def test_mapped_no_buffer_commit_retains_empty_input(self):
        self.verify(['wl_surface#21.commit()'])

    def test_mapped_input_only_commit_cannot_enable_input(self):
        with self.assertRaisesRegex(AssertionError, "mapped with nonempty input"):
            self.verify([
                'wl_surface#21.set_input_region(nil)',
                'wl_surface#21.commit()',
            ])

    def test_mapped_role_only_commit_cannot_request_focus_or_reservation(self):
        for request in (
            'zwlr_layer_surface_v1#31.set_keyboard_interactivity(1)',
            'zwlr_layer_surface_v1#31.set_exclusive_zone(8)',
        ):
            with self.subTest(request=request), self.assertRaisesRegex(AssertionError, "requested focus/reservation"):
                self.verify([request, 'wl_surface#21.commit()'])

    def test_detach_is_not_mapped_and_reattach_checks_current_input(self):
        extra = [
            'wl_surface#21.attach(nil, 0, 0)',
            'wl_surface#21.commit()',
            'wl_surface#21.set_input_region(nil)',
            'wl_surface#21.commit()',
        ]
        self.verify(first_after_content=extra)
        with self.assertRaisesRegex(AssertionError, "mapped with nonempty input"):
            self.verify(first_after_content=extra + [
                'wl_surface#21.attach(wl_buffer#81, 0, 0)',
                'wl_surface#21.commit()',
            ])

    def test_same_root_reauthor_accepts_only_fresh_native_feedback(self):
        self.verify(first_retry="new-wire")
        with self.assertRaisesRegex(AssertionError, "prior exact wire evidence for this new draw"):
            self.verify(first_retry="old-only")

    def test_duplicate_or_unordered_registration_is_rejected(self):
        with self.assertRaisesRegex(AssertionError, "registration lacks exact new authoring"):
            self.verify(['SHELL-FIXTURE-REGISTER attempt=1 render=2 expected=Some(DisplayId(17))'])
        with self.assertRaisesRegex(AssertionError, "duplicate/old registration"):
            self.verify(['SHELL-FIXTURE-REGISTER attempt=1 render=1 expected=Some(DisplayId(17))'])

    def test_retired_native_root_cannot_register_or_credit_wire(self):
        lines = fixture()
        next_registration = lines.index('SHELL-FIXTURE-REGISTER attempt=2 render=1 expected=Some(DisplayId(17))')
        lines.insert(next_registration, 'SHELL-FIXTURE-REGISTER attempt=1 render=2 expected=Some(DisplayId(17))')
        with contextlib.redirect_stdout(io.StringIO()), self.assertRaisesRegex(AssertionError, "registration lacks current isolated root"):
            check(lines)
        lines = fixture()
        first_wire = lines.index('SHELL-FIXTURE-WIRE attempt=1 render=1 output=Some(DisplayId(17))')
        lines.insert(first_wire, 'wl_surface#21.destroy()')
        with contextlib.redirect_stdout(io.StringIO()), self.assertRaisesRegex(AssertionError, "wire marker lacks current isolated root"):
            check(lines)

    def test_all_three_native_roots_must_be_destroyed(self):
        for surface in (21, 22, 23):
            with self.subTest(surface=surface):
                lines = fixture()
                lines.remove(f'wl_surface#{surface}.destroy()')
                with contextlib.redirect_stdout(io.StringIO()), self.assertRaises(AssertionError):
                    check(lines)

    def test_layer_is_top_not_background_or_other_layer(self):
        lines = fixture()
        for other in (0, 1, 3):
            with self.subTest(other=other):
                malformed = [
                    line.replace('wl_output#17, 2, "lawn-shell-content-feedback-fixture"', f'wl_output#17, {other}, "lawn-shell-content-feedback-fixture"')
                    if line.startswith('zwlr_layer_shell_v1#19.get_layer_surface(') else line
                    for line in lines
                ]
                with contextlib.redirect_stdout(io.StringIO()), self.assertRaises(AssertionError):
                    check(malformed)

    def test_detach_after_actual_receipt_cannot_credit_current_wire(self):
        lines = fixture()
        first_wire = lines.index('SHELL-FIXTURE-WIRE attempt=1 render=1 output=Some(DisplayId(17))')
        lines[first_wire:first_wire] = ['wl_surface#21.attach(nil, 0, 0)', 'wl_surface#21.commit()']
        with contextlib.redirect_stdout(io.StringIO()), self.assertRaises(AssertionError):
            check(lines)

    def test_detach_after_wire_cannot_credit_current_content(self):
        with self.assertRaises(AssertionError):
            self.verify(['wl_surface#21.attach(nil, 0, 0)', 'wl_surface#21.commit()'])

    def test_additional_xdg_toplevel_and_layer_namespace_rejected(self):
        commands = (
            [
                'xdg_wm_base#80.get_xdg_surface(new id xdg_surface#81, wl_surface#82)',
                'xdg_surface#81.get_toplevel(new id xdg_toplevel#83)',
                'wl_surface#82.attach(wl_buffer#84, 0, 0)',
                'wl_surface#82.commit()',
            ],
            [
                'zwlr_layer_shell_v1#19.get_layer_surface(new id zwlr_layer_surface_v1#85, wl_surface#86, wl_output#17, 2, "unrelated")',
                'wl_surface#86.attach(wl_buffer#87, 0, 0)',
                'wl_surface#86.commit()',
            ],
        )
        for command in commands:
            with self.subTest(role=command[0]), self.assertRaises(AssertionError):
                self.verify(command)

    def test_fresh_configure_after_receipt_invalidates_old_witness(self):
        lines = fixture()
        first_wire = lines.index('SHELL-FIXTURE-WIRE attempt=1 render=1 output=Some(DisplayId(17))')
        lines[first_wire:first_wire] = [
            'zwlr_layer_surface_v1#31.configure(85, 256, 128)',
            'zwlr_layer_surface_v1#31.ack_configure(85)',
        ]
        with contextlib.redirect_stdout(io.StringIO()), self.assertRaisesRegex(AssertionError, "prior exact wire evidence"):
            check(lines)

    def test_new_attachment_after_receipt_requires_new_evidence(self):
        lines = fixture()
        first_wire = lines.index('SHELL-FIXTURE-WIRE attempt=1 render=1 output=Some(DisplayId(17))')
        lines[first_wire:first_wire] = ['wl_surface#21.attach(wl_buffer#89, 0, 0)', 'wl_surface#21.commit()']
        with contextlib.redirect_stdout(io.StringIO()), self.assertRaisesRegex(AssertionError, "prior exact wire evidence"):
            check(lines)

    def test_mapped_layer_change_cannot_keep_old_role(self):
        with self.assertRaisesRegex(AssertionError, "fixture layer is not Top"):
            self.verify(['zwlr_layer_surface_v1#31.set_layer(0)', 'wl_surface#21.commit()'])

    def test_unknown_attach_is_not_assumed_unmapped(self):
        with self.assertRaisesRegex(AssertionError, "unknown attach state"):
            self.verify(['wl_surface#21.attach(unrecognized, 0, 0)', 'wl_surface#21.commit()'])


if __name__ == "__main__":
    unittest.main()

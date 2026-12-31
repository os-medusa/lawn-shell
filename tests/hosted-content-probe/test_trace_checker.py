#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Synthetic wire-checker regression, not a real Wayland/GPUI test."""
import contextlib
import io
import unittest
from check_trace import check


def fixture(first_extra=()):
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
            f'wp_presentation#18.feedback(wl_surface#{surface}, new id wp_presentation_feedback#{receipt})',
            f'wl_surface#{surface}.attach(wl_buffer#{buffer}, 0, 0)',
            f'wl_surface#{surface}.commit()',
            f'wp_presentation_feedback#{receipt}.sync_output(wl_output#17)',
            f'wp_presentation_feedback#{receipt}.presented(0, 1, 0, 0, 0, 1, 0)',
            f'SHELL-FIXTURE-WIRE attempt={attempt} output=Some(DisplayId(17))',
        ])
        if attempt == 1:
            lines.extend(first_extra)
        if attempt == 3:
            lines.append('SHELL-FIXTURE-STALE old=2 successor=3 ignored=true successor_pending=true')
        if attempt in (1, 3):
            lines.append(f'SHELL-FIXTURE-CONTENT-ONLY attempt={attempt} prepared=true current=false actions=false')
        lines.append(f'wl_surface#{surface}.destroy()')
    lines.append('PASS SHELL-CONTENT-FEEDBACK synthetic-owner native-layer content-only no-actions')
    return lines


class RetainedMappingTests(unittest.TestCase):
    def verify(self, extra=()):
        # The synthetic regression must not print the real qualification marker.
        with contextlib.redirect_stdout(io.StringIO()):
            check(fixture(extra))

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
        self.verify(extra)
        with self.assertRaisesRegex(AssertionError, "mapped with nonempty input"):
            self.verify(extra + [
                'wl_surface#21.attach(wl_buffer#81, 0, 0)',
                'wl_surface#21.commit()',
            ])

    def test_unknown_attach_is_not_assumed_unmapped(self):
        with self.assertRaisesRegex(AssertionError, "unknown attach state"):
            self.verify(['wl_surface#21.attach(unrecognized, 0, 0)', 'wl_surface#21.commit()'])


if __name__ == "__main__":
    unittest.main()

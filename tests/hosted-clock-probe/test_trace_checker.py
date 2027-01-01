#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Synthetic regression of the clock wire checker, not native qualification."""
import contextlib
import io
import unittest
from pathlib import Path
from check_trace import check, parse_fixture_layout, same_fixture_layout


def fixture(retry=False):
    lines = [
        'wl_registry#2.global(7, "wl_output", 4)',
        'wl_registry#2.bind(7, "wl_output", 4, new id wl_output#17)',
        'wl_registry#2.bind(8, "wp_presentation", 1, new id wp_presentation#18)',
        'wl_registry#2.bind(9, "zwlr_layer_shell_v1", 1, new id zwlr_layer_shell_v1#19)',
        'wl_output#17.geometry(0, 0, 200, 150, 0, "headless", "test", 0)',
        'wl_output#17.mode(1, 800, 600, 60000)',
        'wl_output#17.scale(1)',
        'SHELL-CLOCK-SELECTED output=Some(DisplayId(17)) viewport=800x600',
        'zwlr_layer_shell_v1#19.get_layer_surface(new id zwlr_layer_surface_v1#31, wl_surface#21, wl_output#17, 1, "lawn-shell-passive-clock-fixture")',
        'zwlr_layer_surface_v1#31.set_anchor(13)',
        'zwlr_layer_surface_v1#31.set_size(800, 32)',
        'zwlr_layer_surface_v1#31.set_keyboard_interactivity(0)',
        'zwlr_layer_surface_v1#31.set_exclusive_zone(0)',
        'wl_compositor#3.create_region(new id wl_region#41)',
        'wl_surface#21.set_input_region(wl_region#41)',
        'wl_region#41.destroy()',
        'wl_surface#21.commit()',
        'zwlr_layer_surface_v1#31.configure(71, 800, 32)',
        'zwlr_layer_surface_v1#31.ack_configure(71)',
    ]

    def frame(phase, attempt, receipt, label, discard=False):
        lines.extend([
            f'SHELL-CLOCK-REGISTER phase={phase} attempt={attempt} text={label}',
            f'wp_presentation#18.feedback(wl_surface#21, new id wp_presentation_feedback#{receipt})',
            f'wl_surface#21.attach(wl_buffer#{receipt+10}, 0, 0)',
            'wl_surface#21.commit()',
            f'wp_presentation_feedback#{receipt}.sync_output(wl_output#17)',
            f'wp_presentation_feedback#{receipt}.' + ('discarded()' if discard else 'presented(0, 1, 0, 0, 0, 1, 0)'),
        ])
        if not discard:
            lines.append(f'SHELL-CLOCK-PRESENTED phase={phase} attempt={attempt} text={label} output=Some(DisplayId(17))')

    if retry:
        frame(1, 1, 50, '12:34', discard=True)
        lines.append('SHELL-CLOCK-RETRY phase=1 from=1 to=2 terminal=Discarded')
    frame(1, 2 if retry else 1, 51, '12:34')
    lines.extend([
        'SHELL-CLOCK-UNCHANGED phase=1 text=12:34',
        'SHELL-CLOCK-CHANGED phase=2 text=12:35',
    ])
    frame(2, 1, 52, '12:35')
    lines.extend([
        'SHELL-CLOCK-RETIRED phase=2 late_observation_ignored=true held_receipt_ignored=true',
        'zwlr_layer_surface_v1#31.destroy()',
        'wl_surface#21.destroy()',
        'PASS SHELL-PASSIVE-CLOCK content-only changed-minute retired no-actions',
    ])
    return lines


def exact_fixture():
    # Match the real hosted trace's repeated global 44 on auxiliary
    # registries, while preserving distinct local object IDs.
    lines = [line.replace('global(7, "wl_output"', 'global(45, "wl_output"')
             .replace('bind(7, "wl_output"', 'bind(45, "wl_output"') for line in fixture()]
    i = lines.index('SHELL-CLOCK-SELECTED output=Some(DisplayId(17)) viewport=800x600')
    lines[i:i] = [
        'wl_output#17.name("HEADLESS-2")',
        'wl_output#17.done()',
        'wl_registry#2.global(44, "wl_output", 4)',
        'wl_registry#2.bind(44, "wl_output", 4, new id wl_output#20)',
        'wl_output#20.name("HEADLESS-1")',
        'wl_output#20.done()',
        'SHELL-CLOCK-INVENTORY-BEGIN output-only no-G1-G2',
        'wl_display#1.sync(new id wl_callback#80)',
        'wl_callback#80.done(12)',
        'SHELL-CLOCK-INVENTORY rows=2 name=HEADLESS-2 resource=400 revision=401 selected=DisplayId(77) control=HEADLESS-1',
    ]
    # The wire output object #17 is deliberately NOT the opaque resource,
    # backend display ID or inventory revision.
    return [line.replace('Some(DisplayId(17))', 'Some(DisplayId(77))') for line in lines]


def actual_xdg_fixture():
    return (Path(__file__).parent / "fixtures/hosted-two-output-xdg.globals").read_text()


class ExactOutputClockWireTests(unittest.TestCase):
    def verify(self, lines, exact=True):
        layout = parse_fixture_layout(actual_xdg_fixture()) if exact else None
        with contextlib.redirect_stdout(io.StringIO()):
            check(lines, exact_output=exact, fixture_layout=layout)

    def reject(self, lines, exact=True):
        layout = parse_fixture_layout(actual_xdg_fixture()) if exact else None
        with contextlib.redirect_stdout(io.StringIO()), self.assertRaises(AssertionError):
            check(lines, exact_output=exact, fixture_layout=layout)

    def test_actual_hosted_fixture_logical_rects_not_legacy_placeholder_origins(self):
        raw = actual_xdg_fixture()
        # Both wl_output x/y are placeholders; actual XDG rectangles are distinct.
        self.assertEqual(raw.count("x: 0, y: 0, scale: 1,"), 2)
        self.assertEqual(parse_fixture_layout(raw), {
            "44": ("HEADLESS-1", 0, 0, 800, 600),
            "45": ("HEADLESS-2", 800, 0, 800, 600),
        })
        self.assertEqual(same_fixture_layout(raw, raw), parse_fixture_layout(raw))

    def test_incomplete_malformed_or_overlapping_xdg_layout_refused(self):
        raw = actual_xdg_fixture()
        for before, after in (
            ("logical_x: 800, logical_y: 0", "logical_x: 0, logical_y: 0"),
            ("logical_x: 800, logical_y: 0", "logical_x: 799, logical_y: 0"),
            ("logical_width: 800, logical_height: 600", "logical_width: 801, logical_height: 600"),
            ("output: 45", "output: 44"),
            ("name: 'HEADLESS-2'", "name: 'HEADLESS-1'"),
            ("name: HEADLESS-2", "name: HEADLESS-3"),
            ("logical_x: 800, logical_y: 0", "logical_x: invalid, logical_y: 0"),
            ("logical_x: 800, logical_y: 0", ""),
            ("logical_x: 800, logical_y: 0", "logical_x: 800, logical_y: 0\n\t\tlogical_x: malformed"),
            ("name: 'HEADLESS-2'", "name: 'HEADLESS-2'\n\t\tname: malformed"),
            ("scale: 1,", "scale: 2,"),
            ("output_transform: normal,", "output_transform: 90,"),
            ("flags: current", "flags: preferred"),
        ):
            with self.subTest(before=before, after=after), self.assertRaises(AssertionError):
                parse_fixture_layout(raw.replace(before, after, 1))

    def test_stale_layout_or_unrelated_registry_rows_never_credit_output(self):
        raw = actual_xdg_fixture()
        # Valid nonoverlapping layout, but logical positions exchanged.
        changed = raw.replace("logical_x: 800, logical_y: 0", "logical_x: 1600, logical_y: 0")
        parse_fixture_layout(changed)
        with self.assertRaises(AssertionError):
            same_fixture_layout(raw, changed)
        # A fixture on another display server, or stale global incarnation,
        # cannot prove the current rendering connection's exact row identity.
        lines = [line.replace('global(45, "wl_output"', 'global(46, "wl_output"')
                 .replace('bind(45, "wl_output"', 'bind(46, "wl_output"')
                 for line in exact_fixture()]
        self.reject(lines)

    def test_exact_trace_requires_independent_fixture_layout(self):
        with contextlib.redirect_stdout(io.StringIO()), self.assertRaises(AssertionError):
            check(exact_fixture(), exact_output=True)

    def test_two_complete_live_names_barrier_and_exact_role(self):
        self.verify(exact_fixture())
        self.reject(exact_fixture(), exact=False)
        self.reject(fixture())

    def test_actual_shaped_secondary_registry_discovery_does_not_retire_owner_inventory(self):
        lines = exact_fixture()
        i = lines.index('SHELL-CLOCK-UNCHANGED phase=1 text=12:34')
        # These three literal global announcements are from the qualified
        # prior clock trace, shell-1.trace sha256 e0e669f273607381f634de81b2969e17466bd1de3811d0026ed60735ad76033b.
        # Insertion into this two-head fixture is synthetic, not a two-head native log.
        lines[i:i] = [
            '[3306421.693] wl_registry@28.global(44, "wl_output", 4)',
            '[3306423.196] wl_registry@29.global(44, "wl_output", 4)',
            '[3306426.454] wl_registry@31.global(44, "wl_output", 4)',
            'wl_registry@28.bind(44, "wl_output", 4, new id wl_output@90)',
            'wl_output@90.name("HEADLESS-1")',
            'wl_output@90.done()',
            'wl_output@90.release()',
            'wl_registry@28.global_remove(44)',
        ]
        self.verify(lines)

    def test_auxiliary_named_binding_never_substitutes_for_owner_registry(self):
        lines = exact_fixture()
        marker = next(i for i, line in enumerate(lines) if line.startswith('SHELL-CLOCK-INVENTORY rows='))
        lines[marker:marker] = [
            'wl_registry@28.global(44, "wl_output", 4)',
            'wl_registry@28.bind(44, "wl_output", 4, new id wl_output@90)',
            'wl_registry@28.bind(16, "wp_presentation", 1, new id wp_presentation@91)',
            'wl_output@90.name("HEADLESS-1")',
            'wl_output@90.done()',
        ]
        self.verify(lines)
        # The original binding remains live, but an auxiliary role manager
        # is not the frozen inventory owner's manager.
        i = next(i for i, line in enumerate(lines) if '.get_layer_surface(' in line)
        lines.insert(i, 'wl_registry@28.bind(9, "zwlr_layer_shell_v1", 4, new id zwlr_layer_shell_v1@92)')
        self.reject([line.replace('zwlr_layer_shell_v1#19.get_layer_surface',
                                  'zwlr_layer_shell_v1@92.get_layer_surface') for line in lines])

    def test_followup_sync_must_also_complete_before_inventory(self):
        lines = exact_fixture()
        i = next(i for i, line in enumerate(lines) if line.startswith('SHELL-CLOCK-INVENTORY rows='))
        lines[i:i] = ['wl_display#1.sync(new id wl_callback#81)', 'wl_callback#81.done(13)']
        self.verify(lines)
        self.reject([line for line in lines if line != 'wl_callback#81.done(13)'])

    def test_missing_barrier_or_done_is_not_complete(self):
        for omission in (
            'wl_display#1.sync(new id wl_callback#80)',
            'wl_callback#80.done(12)',
            'wl_output#17.done()',
            'wl_output#20.done()',
            'wl_output#17.name("HEADLESS-2")',
        ):
            self.reject([line for line in exact_fixture() if line != omission])

    def test_ambiguous_or_wrong_fixture_selection_rejected(self):
        for before, after in (
            ('wl_output#20.name("HEADLESS-1")', 'wl_output#20.name("HEADLESS-2")'),
            ('control=HEADLESS-1', 'control=HEADLESS-2'),
            ('control=HEADLESS-1', 'control=HEADLESS-3'),
            ('resource=400', 'resource=0'),
            ('bind(44, "wl_output", 4,', 'bind(44, "wl_output", 3,'),
            ('revision=401', 'revision=0'),
            ('name=HEADLESS-2 resource=', 'name=HEADLESS-3 resource='),
        ):
            self.reject([line.replace(before, after) for line in exact_fixture()])

    def test_wrong_native_output_or_feedback_is_rejected_independently_of_display(self):
        for old, new in (
            ('wl_output#17, 1, "lawn-shell-passive-clock-fixture"', 'wl_output#20, 1, "lawn-shell-passive-clock-fixture"'),
            ('wl_output#17, 1, "lawn-shell-passive-clock-fixture"', 'nil, 1, "lawn-shell-passive-clock-fixture"'),
            ('sync_output(wl_output#17)', 'sync_output(wl_output#20)'),
            ('SHELL-CLOCK-SELECTED output=Some(DisplayId(77))', 'SHELL-CLOCK-SELECTED output=Some(DisplayId(17))'),
        ):
            self.reject([line.replace(old, new) for line in exact_fixture()])

    def test_retained_inventory_must_not_change_between_phases(self):
        for event in (
            'wl_registry#2.global_remove(45)',
            'wl_registry#2.global_remove(44)',
            'wl_registry#2.bind(44, "wl_output", 4, new id wl_output#91)',
            'wl_output#17.release()',
            'wl_output#20.release()',
            'wl_output#20.done()',
            'wl_output#20.name("HEADLESS-1")',
            'wl_registry#2.global(11, "wl_output", 4)',
        ):
            lines = exact_fixture()
            lines.insert(lines.index('SHELL-CLOCK-UNCHANGED phase=1 text=12:34'), event)
            self.reject(lines)


class ClockWireTests(unittest.TestCase):
    def verify(self, lines):
        with contextlib.redirect_stdout(io.StringIO()):
            check(lines)

    def reject(self, lines, reason=None):
        expected = self.assertRaises(AssertionError) if reason is None else self.assertRaisesRegex(AssertionError, reason)
        with contextlib.redirect_stdout(io.StringIO()), expected:
            check(lines)

    def test_two_exact_receipts_and_retirement(self):
        self.verify(fixture())
        self.verify(fixture(retry=True))

    def test_null_wrong_or_other_layer_output(self):
        for wrong in ('nil, 1', 'wl_output#99, 1', 'wl_output#17, 2'):
            self.reject([s.replace('wl_output#17, 1, "lawn-shell-passive-clock-fixture"', wrong+', "lawn-shell-passive-clock-fixture"') for s in fixture()])

    def test_wrong_native_geometry_or_anchor(self):
        for original, changed in [
            ('set_anchor(13)', 'set_anchor(1)'),
            ('set_size(800, 32)', 'set_size(800, 40)'),
            ('configure(71, 800, 32)', 'configure(71, 800, 40)'),
            ('ack_configure(71)', 'ack_configure(72)'),
        ]:
            self.reject([s.replace(original, changed) for s in fixture()])

    def test_mapped_commits_cannot_acquire_input_or_reservation(self):
        for request in (
            'wl_surface#21.set_input_region(nil)',
            'zwlr_layer_surface_v1#31.set_keyboard_interactivity(1)',
            'zwlr_layer_surface_v1#31.set_exclusive_zone(32)',
        ):
            lines = fixture()
            index = lines.index('SHELL-CLOCK-UNCHANGED phase=1 text=12:34')
            lines[index:index] = [request, 'wl_surface#21.commit()']
            self.reject(lines)

    def test_nonempty_region_before_first_mapping(self):
        lines = fixture()
        lines.insert(lines.index('wl_surface#21.set_input_region(wl_region#41)'), 'wl_region#41.add(0, 0, 800, 32)')
        self.reject(lines)

    def test_changed_minute_requires_own_native_receipt(self):
        self.reject([s for s in fixture() if not s.startswith('wp_presentation_feedback#52.presented(')])
        self.reject([s.replace('wp_presentation_feedback#52.sync_output(wl_output#17)', 'wp_presentation_feedback#52.sync_output(wl_output#99)') for s in fixture()])
        lines = fixture(retry=True)
        self.reject([s for s in lines if not s.startswith('wp_presentation_feedback#51.presented(')])

    def test_stale_detached_root_cannot_credit_receipt(self):
        lines = fixture()
        index = lines.index('SHELL-CLOCK-PRESENTED phase=2 attempt=1 text=12:35 output=Some(DisplayId(17))')
        lines[index:index] = ['wl_surface#21.attach(nil, 0, 0)', 'wl_surface#21.commit()']
        self.reject(lines)

    def test_missing_unchanged_or_changed_or_retirement(self):
        for marker in ('SHELL-CLOCK-UNCHANGED', 'SHELL-CLOCK-CHANGED', 'SHELL-CLOCK-RETIRED', 'zwlr_layer_surface_v1#31.destroy', 'wl_surface#21.destroy'):
            self.reject([s for s in fixture() if not s.startswith(marker)])

    def test_duplicate_registration_and_unexpected_xdg_role(self):
        lines = fixture()
        index = lines.index('SHELL-CLOCK-REGISTER phase=1 attempt=1 text=12:34')
        lines.insert(index, lines[index])
        self.reject(lines)
        self.reject(fixture() + ['xdg_wm_base#90.get_xdg_surface(new id xdg_surface#91, wl_surface#92)'])

    def test_own_close_or_protocol_error_cannot_continue_between_minutes(self):
        for event, reason in (
            ('zwlr_layer_surface_v1#31.closed()', 'role closed'),
            ('wl_display@1.error(wl_surface@21, 0, "fixture error")', 'protocol error'),
        ):
            with self.subTest(event=event):
                lines = fixture()
                index = lines.index('SHELL-CLOCK-CHANGED phase=2 text=12:35')
                lines.insert(index, event)
                self.reject(lines, reason)

    def test_selected_output_cannot_be_released_or_removed_and_restored(self):
        for events, reason in (
            (['wl_output@17.release()'], 'output released'),
            (['wl_registry#2.global_remove(7)', 'wl_registry#2.global(7, "wl_output", 4)'], 'output removed'),
        ):
            with self.subTest(events=events):
                lines = fixture()
                index = lines.index('SHELL-CLOCK-CHANGED phase=2 text=12:35')
                lines[index:index] = events
                self.reject(lines, reason)

    def test_null_detach_and_remap_break_continuity_between_minutes(self):
        lines = fixture()
        index = lines.index('SHELL-CLOCK-CHANGED phase=2 text=12:35')
        lines[index:index] = [
            'wl_surface#21.attach(nil, 0, 0)',
            'wl_surface#21.commit()',
            'zwlr_layer_surface_v1#31.configure(72, 800, 32)',
            'zwlr_layer_surface_v1#31.ack_configure(72)',
            'wl_surface#21.attach(wl_buffer#85, 0, 0)',
            'wl_surface#21.commit()',
        ]
        self.reject(lines, 'detached before retirement')

    def test_ack_must_follow_observed_configure(self):
        lines = fixture()
        configure = 'zwlr_layer_surface_v1#31.configure(71, 800, 32)'
        ack = 'zwlr_layer_surface_v1#31.ack_configure(71)'
        lines.remove(ack)
        lines.insert(lines.index(configure), ack)
        self.reject(lines, 'ack lacks unique pending observed configure')

    def test_same_serial_new_configure_cannot_credit_previous_commit(self):
        for events in (
            ['zwlr_layer_surface_v1#31.configure(71, 800, 32)'],
            ['zwlr_layer_surface_v1#31.configure(71, 800, 32)',
             'zwlr_layer_surface_v1#31.ack_configure(71)'],
            ['zwlr_layer_surface_v1#31.configure(71, 800, 32)',
             'zwlr_layer_surface_v1#31.ack_configure(71)', 'wl_surface#21.commit()'],
        ):
            with self.subTest(events=events):
                lines = fixture()
                marker = 'SHELL-CLOCK-PRESENTED phase=2 attempt=1 text=12:35 output=Some(DisplayId(17))'
                index = lines.index(marker)
                lines[index:index] = events
                self.reject(lines, 'lacks matching current wire evidence')

    def test_retired_clock_cannot_submit_another_buffer(self):
        lines = fixture()
        index = lines.index('zwlr_layer_surface_v1#31.destroy()')
        lines[index:index] = ['wl_surface#21.attach(wl_buffer#85, 0, 0)', 'wl_surface#21.commit()']
        self.reject(lines, 'submitted new content after retirement')

    def test_new_configure_retry_and_removal_cleanup_are_valid(self):
        lines = fixture(retry=True)
        index = lines.index('SHELL-CLOCK-REGISTER phase=1 attempt=2 text=12:34')
        lines[index:index] = [
            'zwlr_layer_surface_v1#31.configure(72, 800, 32)',
            'zwlr_layer_surface_v1#31.ack_configure(72)',
        ]
        index = lines.index('zwlr_layer_surface_v1#31.destroy()')
        # Actual probe clears/commits its already empty region before remove;
        # no new buffer is submitted. Final teardown can also detach/release.
        lines[index:index] = [
            'wl_compositor#3.create_region(new id wl_region#42)',
            'wl_surface#21.set_input_region(wl_region#42)',
            'wl_region#42.destroy()',
            'wl_surface#21.commit()',
            'wl_surface#21.attach(nil, 0, 0)',
            'wl_surface#21.commit()',
        ]
        index = lines.index('PASS SHELL-PASSIVE-CLOCK content-only changed-minute retired no-actions')
        lines[index:index] = ['wl_output#17.release()', 'wl_registry#2.global_remove(7)']
        self.verify([line.replace('#', '@') for line in lines])

    def test_literal_hosted_queued_configures(self):
        trace = Path(__file__).parent / "fixtures" / "queued-configures-hosted.trace"
        with trace.open(encoding="utf-8") as lines:
            self.verify(lines)

    def test_older_ack_commit_then_current_ack_and_fresh_receipt(self):
        lines = fixture()
        ack = lines.index('zwlr_layer_surface_v1#31.ack_configure(71)')
        lines.insert(ack, 'zwlr_layer_surface_v1#31.configure(72, 800, 32)')
        registration = lines.index('SHELL-CLOCK-REGISTER phase=1 attempt=1 text=12:34')
        lines[registration:registration] = [
            'wl_surface#21.attach(wl_buffer#84, 0, 0)',
            'wl_surface#21.commit()',
            'zwlr_layer_surface_v1#31.ack_configure(72)',
        ]
        self.verify(lines)

    def test_newest_pending_ack_may_supersede_older(self):
        lines = fixture()
        index = lines.index('zwlr_layer_surface_v1#31.ack_configure(71)')
        lines[index:index+1] = [
            'zwlr_layer_surface_v1#31.configure(72, 800, 32)',
            'zwlr_layer_surface_v1#31.ack_configure(72)',
        ]
        self.verify(lines)
        # A previously superseded configure must not be acknowledged again.
        lines.insert(index+2, 'zwlr_layer_surface_v1#31.ack_configure(71)')
        self.reject(lines, 'ack lacks unique pending observed configure')

    def test_older_commit_cannot_credit_receipt_with_newer_pending_or_acked(self):
        for ack_newer in (False, True):
            with self.subTest(ack_newer=ack_newer):
                lines = fixture()
                ack = lines.index('zwlr_layer_surface_v1#31.ack_configure(71)')
                lines.insert(ack, 'zwlr_layer_surface_v1#31.configure(72, 800, 32)')
                if ack_newer:
                    marker = lines.index('SHELL-CLOCK-PRESENTED phase=1 attempt=1 text=12:34 output=Some(DisplayId(17))')
                    lines.insert(marker, 'zwlr_layer_surface_v1#31.ack_configure(72)')
                self.reject(lines, 'lacks matching current wire evidence')

    def test_ambiguous_pending_serial_cannot_invent_ack_generation(self):
        lines = fixture()
        ack = lines.index('zwlr_layer_surface_v1#31.ack_configure(71)')
        lines.insert(ack, 'zwlr_layer_surface_v1#31.configure(71, 800, 32)')
        self.reject(lines, 'ack lacks unique pending observed configure')


if __name__ == "__main__":
    unittest.main()

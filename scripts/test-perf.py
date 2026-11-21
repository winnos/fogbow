"""Comparator checks use supplied readings; native scenario evidence remains app-owned."""
import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location('perf', Path(__file__).with_name('perf.py'))
perf = importlib.util.module_from_spec(spec)
spec.loader.exec_module(perf)


class ComparatorTests(unittest.TestCase):
    def test_main_display_uses_the_measuring_display_and_its_real_cadence(self):
        snapshot = """        GIGABYTE G24F:
          UI Looks like: 1920 x 1080 @ 60.00Hz
          Main Display: Yes
        DELL P2419H:
          UI Looks like: 1920 x 1080 @ 60.00Hz
"""
        self.assertEqual(perf.main_display(snapshot),('GIGABYTE G24F',60.0))
        self.assertEqual(perf.main_display(snapshot.replace('60.00Hz','100.00Hz')),('GIGABYTE G24F',100.0))
        with self.assertRaisesRegex(RuntimeError,'refresh rate'):
            perf.main_display(snapshot.replace('60.00Hz','unknown'))
        self.assertIn('pending user run',perf.compare({'keystroke_submitted_p95':(10,'ms')},{})[0][0])

    def test_missed_limit_and_exact_listing_count_fail(self):
        for value in [0, 2]:
            rows, missed = perf.compare({'folder_listings_before_interactive': (1, 'count')},
                                        {'folder_listings_before_interactive': value})
            self.assertTrue(missed, rows)
        self.assertTrue(perf.compare({'scroll_frame_p95': (1, 'ms')}, {'scroll_frame_p95': 2})[1])
        self.assertFalse(perf.compare({'scroll_frame_p95': (10, 'ms')}, {'scroll_frame_p95': 10})[1])
        self.assertTrue(perf.compare({'input_frame_max': (50, 'ms')}, {'input_frame_max': 50})[1])

    def test_missing_scroll_samples_are_rejected(self):
        with self.assertRaisesRegex(RuntimeError, 'samples are absent'):
            perf.readings(None, None, {'listings': [{'path': '/tests/baselines/reference',
                'entries': 10000, 'visible': 2, 'requested': 1}], 'scroll_samples': []})

    def test_file_open_requires_submitted_text_and_scroll_uses_worst_scenario(self):
        value = {'files': [{'requested': 5, 'text': 15, 'coloured': 25}], 'scroll_samples': [2, 4],
                 'scroll_ticks': 100, 'scroll_ticks_missed': 1, 'input_samples': [7]}
        other = {**value, 'scroll_samples': [8, 12], 'scroll_ticks_missed': 3}
        result = perf.readings(None, None, None, [('checker', value), ('typescript', other)])
        self.assertEqual(result['checker_open'], 10)
        self.assertEqual(result['checker_coloured'], 20)
        with self.assertRaisesRegex(RuntimeError, 'submitted coloured frame'):
            perf.readings(None, None, None, [('checker', {**value, 'files': [{'requested': 5, 'text': 15, 'coloured': None}]})])
        self.assertEqual(result['typescript_open'], 10)
        self.assertEqual(result['scroll_frame_p95'], 12)
        self.assertEqual(result['scroll_frame_max'], 12)
        self.assertEqual(result['scroll_ticks_missed'], 3)
        with self.assertRaisesRegex(RuntimeError, 'submitted text frame'):
            perf.readings(None, None, None, [('checker', {**value, 'files': [{'text': None}]})])

    def test_busy_server_requires_progress_and_contributes_to_worst_scroll(self):
        busy = {'lsp_progress': [[12, 'Loading project', None]], 'lsp_memory_limit_mb': 4096,
                'scroll_samples': [9, 17], 'scroll_ticks': 100, 'scroll_ticks_missed': 4,
                'input_samples': [20], 'server_resident_mb': 214,
                'scroll_window': [10, 100], 'definition_requests': [[15, None]]}
        values = perf.readings(None, None, None, busy=busy)
        self.assertEqual(values['scroll_frame_p95'], 17)
        self.assertEqual(values['scroll_frame_max'], 17)
        self.assertEqual(values['input_frame_max'], 20)
        self.assertEqual(values['tsserver_memory_default'], 4096)
        with self.assertRaisesRegex(RuntimeError, 'work-done progress'):
            perf.readings(None, None, None, busy={**busy, 'lsp_progress': []})

    def test_busy_server_requires_a_definition_pending_during_scroll(self):
        busy = {'lsp_progress': [[12, 'Loading project', None]], 'lsp_memory_limit_mb': 4096,
                'scroll_window': [10, 100]}
        for intervals in [[], [[0, 9]], [[101, None]], [[0, 10]]]:
            with self.assertRaisesRegex(RuntimeError, 'pending definition during scroll'):
                perf.readings(None, None, None, busy={**busy, 'definition_requests': intervals})

    def test_palette_keystroke_p95_uses_palette_samples(self):
        record = {'quick_open_results_samples': [1] * 100, 'palette_keystroke_samples': list(range(100, 0, -1)),
                  'quick_open_keystroke_samples': [3] * 100, 'keystroke_samples': [999] * 100}
        values = perf.readings(None, None, None, palette=record)
        self.assertEqual(values['palette_keystroke_p95'], 95)

    def test_quick_open_keystroke_p95_uses_quick_open_samples(self):
        record = {'quick_open_results_samples': [1] * 100, 'palette_keystroke_samples': [2] * 100,
                  'quick_open_keystroke_samples': list(range(101, 0, -1)),
                  'keystroke_samples': [999] * 100}
        values = perf.readings(None, None, None, palette=record)
        self.assertEqual(values['quick_open_keystroke_p95'], 96)

    def test_picker_phase_with_fewer_than_100_samples_is_rejected(self):
        for phase in ['palette', 'quick_open']:
            for count in [0, 99]:
                with self.subTest(phase=phase, count=count):
                    record = {'quick_open_results_samples': [1] * 100, 'palette_keystroke_samples': [2] * 100,
                              'quick_open_keystroke_samples': [3] * 100}
                    record[phase + '_keystroke_samples'] = [1] * count
                    with self.assertRaisesRegex(RuntimeError, phase + ' picker phase requires at least 100'):
                        perf.readings(None, None, None, palette=record)
            record.pop(phase + '_keystroke_samples')
            with self.assertRaisesRegex(RuntimeError, 'at least 100'):
                perf.readings(None, None, None, palette=record)

    def test_picker_miss_fails_the_comparison(self):
        targets = {name: (float(value), unit) for name, value, unit in
                   (line.split() for line in Path(__file__).with_name('perf-targets.txt').read_text().splitlines())}
        for phase in ['palette', 'quick_open']:
            row = phase + '_keystroke_p95'
            self.assertEqual(targets[row], (10, 'ms'))
            for reading, expected_miss in [(10, False), (10.001, True)]:
                record = {'quick_open_results_samples': [1] * 100, 'palette_keystroke_samples': [1] * 100,
                          'quick_open_keystroke_samples': [1] * 100}
                record[phase + '_keystroke_samples'] = [reading] * 100
                values = perf.readings(None, None, None, palette=record)
                rows, missed = perf.compare({row: targets[row]}, values)
                self.assertEqual(missed, expected_miss, rows)

    def test_quick_open_results_p95_is_a_gated_150ms_row(self):
        record = {'palette_keystroke_samples': [1] * 100,
                  'quick_open_keystroke_samples': [2] * 100,
                  'quick_open_results_samples': list(range(101, 0, -1)),
                  'quick_open_results_max_ms': 999}
        values = perf.readings(None, None, None, palette=record)
        self.assertEqual(values['quick_open_results_p95'], 96)
        targets = {name: (float(value), unit) for name, value, unit in
                   (line.split() for line in Path(__file__).with_name('perf-targets.txt').read_text().splitlines())}
        self.assertEqual(targets['quick_open_results_p95'], (150, 'ms'))
        for reading, miss in [(150, False), (150.001, True)]:
            rows, missed = perf.compare({'quick_open_results_p95': targets['quick_open_results_p95']},
                                       {'quick_open_results_p95': reading})
            self.assertEqual(missed, miss, rows)

    def test_quick_open_results_requires_100_applied_result_samples(self):
        for samples in [None, [], [1] * 99]:
            record = {'palette_keystroke_samples': [1] * 100, 'quick_open_keystroke_samples': [2] * 100}
            if samples is not None:
                record['quick_open_results_samples'] = samples
            with self.assertRaisesRegex(RuntimeError, '100 applied result samples'):
                perf.readings(None, None, None, palette=record)

    def test_memory_marks_require_all_real_scenario_points(self):
        source = {'memory': [{'name': 'interactive', 'resident_mb': 110},
                              {'name': 'source-tabs', 'resident_mb': 210},
                              {'name': 'closed-tabs', 'resident_mb': 120}]}
        performance = {'memory': [{'name': 'performance-tabs', 'resident_mb': 300}]}
        values = perf.readings(None, None, None, memory=(source, performance))
        self.assertEqual(values['source_tabs_resident'], 210)
        self.assertEqual(values['performance_tabs_resident'], 300)
        self.assertEqual(values['closed_tabs_resident_over_idle'], 10)
        with self.assertRaisesRegex(RuntimeError, 'memory mark missing'):
            perf.readings(None, None, None, memory=(source, {'memory': []}))

    def caret_record(self, samples=None, selections=100):
        return {'caret_phases': [
            {'selection_count': selections, 'samples': [2] * 100 if samples is None else samples},
            {'selection_count': 100, 'samples': [20] * 100},
            {'selection_count': 1000, 'samples': [60] * 50}],
            'keystroke_samples': [999] * 100}

    def test_multi_caret_keystroke_p95_uses_the_gated_phase_samples(self):
        values = perf.readings(None, None, None, carets=self.caret_record(list(range(100, 0, -1))))
        self.assertEqual(values['multi_caret_keystroke_p95'], 95)
        self.assertEqual(values['occurrence_caret_keystroke_p95'], 20)
        self.assertEqual(values['capped_caret_keystroke_p95'], 60)

    def test_multi_caret_phase_with_fewer_than_100_samples_is_rejected(self):
        for count in [0, 99]:
            with self.subTest(count=count), self.assertRaisesRegex(RuntimeError, 'at least 100 samples'):
                perf.readings(None, None, None, carets=self.caret_record([1] * count))
        with self.assertRaisesRegex(RuntimeError, 'at least 100 samples'):
            perf.readings(None, None, None, carets={})

    def test_multi_caret_phase_with_fewer_than_100_selections_is_rejected(self):
        for count in [0, 1, 99, 101]:
            with self.subTest(count=count), self.assertRaisesRegex(RuntimeError, '100 live selections'):
                perf.readings(None, None, None, carets=self.caret_record(selections=count))

    def test_multi_caret_miss_fails_the_comparison(self):
        targets = {name: (float(value), unit) for name, value, unit in
                   (line.split() for line in Path(__file__).with_name('perf-targets.txt').read_text().splitlines())}
        self.assertEqual(targets['multi_caret_keystroke_p95'], (10, 'ms'))
        for value, miss in [(10, False), (10.001, True)]:
            readings = perf.readings(None, None, None, carets=self.caret_record([value] * 100))
            rows, missed = perf.compare({'multi_caret_keystroke_p95': targets['multi_caret_keystroke_p95']}, readings)
            self.assertEqual(missed, miss, rows)

    def test_informational_caret_phases_do_not_gate(self):
        record = self.caret_record()
        for phase in record['caret_phases'][1:]:
            phase['samples'] = [999] * 100
        readings = perf.readings(None, None, None, carets=record)
        rows, missed = perf.compare({'multi_caret_keystroke_p95': (10, 'ms')}, readings)
        self.assertFalse(missed, rows)
        self.assertTrue(any('occurrence_caret_keystroke_p95 | informational | 999.000 ms' in row for row in rows))
        self.assertTrue(any('capped_caret_keystroke_p95 | informational | 999.000 ms' in row for row in rows))


    def find_record(self):
        return {'keystroke_samples': [999] * 100, 'quick_open_results_samples': [999] * 100,
                'find_phases': [
                    {'match_count': 20000, 'keystroke_samples': [2] * 100, 'result_samples': []},
                    {'match_count': 20000, 'keystroke_samples': [], 'result_samples': [3] * 100},
                    {'match_count': 20000, 'keystroke_samples': [4] * 100, 'result_samples': []}],
                'find_huge_results_samples': [5] * 100, 'find_huge_match_count': 20000,
                'find_next_sync_huge_ms': 6, 'find_huge_resident_before_mb': 7,
                'find_huge_resident_after_mb': 8}

    def test_find_keystroke_p95_uses_the_gated_phase_samples(self):
        record = self.find_record()
        record['find_phases'][0]['keystroke_samples'] = [6] * 95 + [999] * 5
        values = perf.readings(None, None, None, find=record)
        self.assertEqual(values['find_keystroke_p95'], 6)
        self.assertEqual(values['find_open_editor_keystroke_p95'], 4)

    def test_find_results_p95_uses_the_result_samples(self):
        record = self.find_record()
        record['find_phases'][1]['result_samples'] = [8] * 95 + [999] * 5
        values = perf.readings(None, None, None, find=record)
        self.assertEqual(values['find_results_p95'], 8)
        self.assertEqual(values['find_keystroke_p95'], 2)

    def test_find_phase_with_fewer_than_100_samples_is_rejected(self):
        for phase, field in [(0, 'keystroke_samples'), (1, 'result_samples'), (2, 'keystroke_samples')]:
            record = self.find_record()
            record['find_phases'][phase][field].pop()
            with self.assertRaisesRegex(RuntimeError, '100 samples'):
                perf.readings(None, None, None, find=record)

    def test_find_result_phase_without_matches_is_rejected(self):
        for phase in [1, 2]:
            record = self.find_record()
            record['find_phases'][phase]['match_count'] = 0
            with self.assertRaisesRegex(RuntimeError, 'non-zero match count'):
                perf.readings(None, None, None, find=record)

    def test_find_miss_fails_the_comparison(self):
        limits = {name: (float(value), unit) for name, value, unit in
                  (line.split() for line in (perf.ROOT / 'scripts/perf-targets.txt').read_text().splitlines())}
        for name, maximum in [('find_keystroke_p95', 10), ('find_results_p95', 50)]:
            self.assertEqual(limits[name], (maximum, 'ms'))
            rows, missed = perf.compare({name: limits[name]}, {name: maximum + 1})
            self.assertTrue(missed, rows)
            self.assertIn('missed', rows[0])

    def test_informational_find_phases_do_not_gate(self):
        record = self.find_record()
        record['find_phases'][2]['keystroke_samples'] = [999] * 100
        record['find_huge_results_samples'] = [999] * 100
        record['find_next_sync_huge_ms'] = 999
        values = perf.readings(None, None, None, find=record)
        rows, missed = perf.compare({'find_keystroke_p95': (10, 'ms'), 'find_results_p95': (50, 'ms')}, values)
        self.assertFalse(missed, rows)
        for name in ['find_open_editor_keystroke_p95', 'find_results_huge_p95', 'find_next_sync_huge_ms']:
            self.assertTrue(any(row.startswith(name + ' | informational | 999.000 ms') and 'above report threshold' in row for row in rows))

    def test_huge_file_readings_are_printed_and_not_gated(self):
        values = perf.readings(None, None, None, find=self.find_record())
        rows, missed = perf.compare({}, values)
        self.assertFalse(missed, rows)
        for reading in ['find_results_huge_p95 | informational | 5.000 ms',
                        'find_next_sync_huge_ms | informational | 6.000 ms',
                        'find_huge_resident_before_mb | informational | 7.000 MB',
                        'find_huge_resident_after_mb | informational | 8.000 MB']:
            self.assertTrue(any(row.startswith(reading) for row in rows))

    def test_replace_all_readings_are_printed_and_not_gated(self):
        record = self.find_record()
        for name, count in [('replace_all', 321), ('replace_all_line_start', 53777)]:
            record[name] = {'apply_ms': 999, 'undo_ms': 12, 'match_count': count}
        values = perf.readings(None, None, None, find=record)
        rows, missed = perf.compare({'find_keystroke_p95': (10, 'ms'), 'find_results_p95': (50, 'ms')}, values)
        self.assertFalse(missed, rows)
        for name, count in [('replace_all', 321), ('replace_all_line_start', 53777)]:
            self.assertTrue(any(row.startswith(name + '_ms | informational | 999.000 ms') and 'above report threshold 250 ms' in row for row in rows))
            self.assertTrue(any(row.startswith(name + '_undo_ms | informational | 12.000 ms') for row in rows))
            self.assertTrue(any(row.startswith(f'{name}_match_count | informational | {count} matches') for row in rows))
            record[name]['match_count'] = 0
            with self.assertRaisesRegex(RuntimeError, 'non-zero match count'):
                perf.readings(None, None, None, find=record)
            record[name]['match_count'] = count


if __name__ == '__main__':
    unittest.main()

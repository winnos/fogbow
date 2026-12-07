"""Comparator checks use supplied readings; native scenario evidence remains app-owned."""
import importlib.util
import json
from pathlib import Path
import unittest
import copy

spec = importlib.util.spec_from_file_location('perf', Path(__file__).with_name('perf.py'))
perf = importlib.util.module_from_spec(spec)
spec.loader.exec_module(perf)


def display_snapshot(name, display_id, mode):
    return json.dumps({'SPDisplaysDataType': [{'spdisplays_ndrvs': [
        {'_name': 'Other Display', '_spdisplays_displayID': '2',
         'spdisplays_resolution': '1920 x 1080 @ 60Hz'},
        {'_name': name, '_spdisplays_displayID': str(display_id),
         'spdisplays_resolution': mode, '_spdisplays_resolution': '1920 x 1080 @ 120Hz',
         'spdisplays_main': 'spdisplays_yes'},
    ]}]})


class ComparatorTests(unittest.TestCase):
    def completion_record(self):
        record = {'completion_phases': [], 'keystroke_samples': [9999] * 100}
        for phase in range(2):
            revisions = list(range(phase * 100 + 1, phase * 100 + 101))
            record['completion_phases'].append({
                'item_count': 1234, 'popup_visible_frames': 100, 'complete': True,
                'expected_revisions': revisions,
                'samples': [{'revision': revision, 'ms': phase + 2} for revision in revisions]})
        for name in ['completion_response_ms', 'completion_show_ms', 'completion_accept_ms',
                     'completion_resolve_ms', 'completion_doc_show_ms']:
            record[name] = [4]
        return record

    def test_completion_keystroke_p95_uses_its_phase_samples(self):
        record = self.completion_record()
        for sample, ms in zip(record['completion_phases'][0]['samples'], range(100, 0, -1)):
            sample['ms'] = ms
        values = perf.readings(None, None, None, completion=record)
        self.assertEqual(values['completion_keystroke_p95'], 95)
        self.assertEqual(values['completion_filter_p95'], 3)

    def test_completion_filter_p95_uses_its_revision_samples(self):
        record = self.completion_record()
        for sample, ms in zip(record['completion_phases'][1]['samples'], range(100, 0, -1)):
            sample['ms'] = ms
        values = perf.readings(None, None, None, completion=record)
        self.assertEqual(values['completion_filter_p95'], 95)
        self.assertEqual(values['completion_keystroke_p95'], 2)

    def test_completion_phase_with_too_few_items_is_rejected(self):
        for index in range(2):
            record = self.completion_record()
            record['completion_phases'][index]['item_count'] = 999
            with self.assertRaisesRegex(RuntimeError, '1000 underlying items'):
                perf.readings(None, None, None, completion=record)

    def test_completion_phase_without_a_visible_popup_is_rejected(self):
        record = self.completion_record()
        record['completion_phases'][0]['popup_visible_frames'] = 90
        perf.readings(None, None, None, completion=record)
        for index, visible in [(0, 89), (1, 99)]:
            record = self.completion_record()
            record['completion_phases'][index]['popup_visible_frames'] = visible
            with self.assertRaisesRegex(RuntimeError, 'visible popup'):
                perf.readings(None, None, None, completion=record)

    def test_duplicate_or_wrong_revision_filter_samples_are_rejected(self):
        for wrong in [101, 999]:
            record = self.completion_record()
            record['completion_phases'][1]['samples'][1]['revision'] = wrong
            with self.assertRaisesRegex(RuntimeError, 'revision'):
                perf.readings(None, None, None, completion=record)
        record = self.completion_record()
        record['completion_phases'][1]['samples'][1]['revision'] = 101
        record['completion_phases'][1]['expected_revisions'][1] = 101
        with self.assertRaisesRegex(RuntimeError, 'revision'):
            perf.readings(None, None, None, completion=record)

    def test_zero_completion_samples_are_rejected(self):
        for index in range(2):
            for count in [0, 99]:
                record = self.completion_record()
                record['completion_phases'][index]['samples'] = record['completion_phases'][index]['samples'][:count]
                with self.assertRaisesRegex(RuntimeError, 'at least 100'):
                    perf.readings(None, None, None, completion=record)

    def test_missing_completion_rows_read_not_measured_not_met(self):
        limits = {'completion_keystroke_p95': (10, 'ms'), 'completion_filter_p95': (50, 'ms')}
        rows, missed = perf.compare(limits, perf.readings(None, None, None))
        self.assertFalse(missed, rows)
        self.assertEqual(len(rows), 2)
        self.assertTrue(all(row.endswith('n/a | NOT MEASURED') for row in rows), rows)

    def test_a_completion_row_at_its_target_is_met_and_above_is_missed(self):
        targets = {name: (float(value), unit) for name, value, unit in
                   (line.split() for line in Path(__file__).with_name('perf-targets.txt').read_text().splitlines())}
        for index, (row, limit) in enumerate([('completion_keystroke_p95', 10), ('completion_filter_p95', 50)]):
            self.assertEqual(targets[row], (limit, 'ms'))
            for ms, miss in [(limit, False), (limit + .001, True)]:
                record = self.completion_record()
                for sample in record['completion_phases'][index]['samples']:
                    sample['ms'] = ms
                rows, missed = perf.compare({row: targets[row]}, perf.readings(None, None, None, completion=record))
                self.assertEqual(missed, miss, rows)

    def test_a_malformed_completion_record_is_rejected(self):
        record = self.completion_record()
        malformed = [[], {}, {'completion_phases': {}}, {'completion_phases': [None, None]}]
        for field, value in [('item_count', '1234'), ('item_count', True), ('popup_visible_frames', 101),
                             ('popup_visible_frames', -1), ('popup_visible_frames', True),
                             ('samples', {}), ('expected_revisions', None), ('expected_revisions', [1] * 99)]:
            candidate = copy.deepcopy(record)
            candidate['completion_phases'][0][field] = value
            malformed.append(candidate)
        for value in [None, 'fast', True, float('nan'), float('inf'), -1, 10 ** 400]:
            candidate = copy.deepcopy(record)
            candidate['completion_phases'][0]['samples'][0]['ms'] = value
            malformed.append(candidate)
        for value in [None, True, '101']:
            candidate = copy.deepcopy(record)
            candidate['completion_phases'][1]['samples'][0]['revision'] = value
            malformed.append(candidate)
        for candidate in malformed:
            with self.subTest(record=candidate), self.assertRaisesRegex(RuntimeError, 'malformed completion'):
                perf.readings(None, None, None, completion=candidate)

    def test_informational_completion_values_do_not_gate(self):
        record = self.completion_record()
        for name in ['completion_response_ms', 'completion_show_ms', 'completion_accept_ms',
                     'completion_resolve_ms', 'completion_doc_show_ms']:
            record[name] = [9999]
        rows, missed = perf.compare({'completion_keystroke_p95': (10, 'ms'), 'completion_filter_p95': (50, 'ms')},
                                   perf.readings(None, None, None, completion=record))
        self.assertFalse(missed, rows)
        self.assertEqual(sum('above report threshold' in row for row in rows), 5)
        self.assertEqual(sum('500 ms' in row for row in rows), 2)
        self.assertEqual(sum('16 ms' in row for row in rows), 3)

    def test_a_failed_informational_accept_leaves_the_gated_rows(self):
        record = self.completion_record()
        reason = 'timed out waiting for resolved completion row for informational accept'
        record['completion_informational_failure'] = reason
        failed = ['completion_accept_ms', 'completion_resolve_ms', 'completion_doc_show_ms']
        for name in failed:
            record[name] = []
        limits = {'completion_keystroke_p95': (10, 'ms'), 'completion_filter_p95': (50, 'ms')}
        values = perf.readings(None, None, None, completion=record)
        rows, missed = perf.compare(limits, values)
        self.assertFalse(missed, rows)
        self.assertIn('completion_keystroke_p95 | 10 ms | 2.000 ms | met', rows)
        self.assertIn('completion_filter_p95 | 50 ms | 3.000 ms | met', rows)
        for name in failed:
            self.assertIn(f'{name} | informational | n/a | FAILED ({reason})', rows)
        self.assertIn('completion_response_ms | informational | 4.000 ms | informational; report above 500 ms', rows)
        limits['completion_keystroke_p95'] = (1, 'ms')
        self.assertTrue(perf.compare(limits, values)[1])

    def test_missing_and_invalid_informational_completion_readings_do_not_gate(self):
        record = self.completion_record()
        del record['completion_show_ms']
        record['completion_doc_show_ms'] = []
        record['completion_resolve_ms'] = [-1]
        limits = {'completion_keystroke_p95': (10, 'ms'), 'completion_filter_p95': (50, 'ms')}
        rows, missed = perf.compare(limits, perf.readings(None, None, None, completion=record))
        self.assertFalse(missed, rows)
        for name in ['completion_show_ms', 'completion_doc_show_ms']:
            self.assertIn(f'{name} | informational | n/a | NOT MEASURED', rows)
        self.assertIn('completion_resolve_ms | informational | n/a | FAILED (invalid informational samples)', rows)

    def test_incomplete_completion_phase_is_rejected(self):
        for index in range(2):
            record = self.completion_record()
            record['completion_phases'][index]['complete'] = False
            with self.assertRaisesRegex(RuntimeError, 'incomplete'):
                perf.readings(None, None, None, completion=record)

    def test_completion_filter_sample_over_one_second_is_rejected(self):
        record = self.completion_record()
        record['completion_phases'][1]['samples'][0]['ms'] = 1000
        perf.readings(None, None, None, completion=record)
        record['completion_phases'][1]['samples'][0]['ms'] = 1000.001
        with self.assertRaisesRegex(RuntimeError, 'deadline'):
            perf.readings(None, None, None, completion=record)

    def test_main_display_uses_the_measuring_display_and_its_real_cadence(self):
        for hz in [60, 100, None]:
            snapshot = display_snapshot('GIGABYTE G24F', 5, f'1920 x 1080 @ {hz}Hz')
            self.assertEqual(perf.main_display(snapshot), {'name': 'GIGABYTE G24F', 'id': 5, 'hz': hz})
        self.assertIn('pending user run',perf.compare({'keystroke_submitted_p95':(10,'ms')},{})[0][0])

    def test_main_display_id_is_bare_hexadecimal(self):
        snapshot = display_snapshot('DELL P2425H', '2a', '1920 x 1080 @ 100Hz')
        self.assertEqual(perf.main_display(snapshot), {'name': 'DELL P2425H', 'id': 42, 'hz': 100})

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
        source = {'memory': [{'name': 'interactive', 'resident_mb': 110, 'footprint_mb': 50},
                              {'name': 'source-tabs', 'resident_mb': 210, 'footprint_mb': 180},
                              {'name': 'closed-tabs', 'resident_mb': 260, 'footprint_mb': 85}]}
        performance = {'memory': [{'name': 'performance-tabs', 'resident_mb': 300, 'footprint_mb': 220}]}
        values = perf.readings(None, None, None, memory=(source, performance))
        self.assertEqual(values['source_tabs_resident'], 210)
        self.assertEqual(values['performance_tabs_resident'], 300)
        self.assertEqual(values['closed_tabs_footprint_over_idle'], 35)
        self.assertEqual(values['closed_tabs_resident_over_idle'], 150)
        limits = perf.load_targets(Path(__file__).with_name('perf-targets.txt'))
        rows, missed = perf.compare(limits, values)
        self.assertFalse(missed)
        self.assertIn('closed_tabs_footprint_over_idle | 100 MB | 35.000 MB | met', rows)
        self.assertIn('closed_tabs_resident_over_idle | informational | 150.000 MB | '
                      'informational; Mach RSS, includes clean reusable malloc pages', rows)
        for name in ['interactive', 'closed-tabs']:
            for missing in [False, True]:
                with self.subTest(name=name, missing=missing):
                    incomplete = copy.deepcopy(source)
                    mark = next(mark for mark in incomplete['memory'] if mark['name'] == name)
                    if missing:
                        del mark['footprint_mb']
                    else:
                        mark['footprint_mb'] = None
                    with self.assertRaisesRegex(RuntimeError, 'memory mark missing footprint_mb: ' + name):
                        perf.readings(None, None, None, memory=(incomplete, performance))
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
                'find_huge_resident_after_mb': 8,
                'scope_match': {'complete': True, 'paths': 100_000, 'compile_ms': 1,
                                'patterns': [{'matches': count, 'expected': count, 'samples_ms': [10] * 5}
                                             for count in [16_667, 5_000, 42_666]]}}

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

    def test_scope_match_uses_the_median_of_the_slowest_pattern(self):
        record = self.find_record()
        for pattern, samples in zip(record['scope_match']['patterns'],
                                    [[8, 3, 2, 1, 4], [11, 4, 9, 3, 7], [80, 1, 2, 3, 6]]):
            pattern['samples_ms'] = samples
        values = perf.readings(None, None, None, find=record)
        self.assertEqual(values['scope_match_100k_ms'], 7)

    def test_scope_match_requires_a_record(self):
        record = self.find_record()
        del record['scope_match']
        with self.assertRaisesRegex(RuntimeError, 'missing scope match record'):
            perf.readings(None, None, None, find=record)

    def test_scope_match_requires_a_complete_record(self):
        record = self.find_record()
        record['scope_match']['complete'] = False
        with self.assertRaisesRegex(RuntimeError, 'requires a complete record'):
            perf.readings(None, None, None, find=record)

    def test_scope_match_requires_exactly_100000_paths(self):
        record = self.find_record()
        for count in [99_999, 100_001, 100_000.0]:
            record['scope_match']['paths'] = count
            with self.subTest(count=count), self.assertRaisesRegex(RuntimeError, 'exactly 100000 paths'):
                perf.readings(None, None, None, find=record)

    def test_scope_match_requires_five_valid_samples(self):
        record = self.find_record()
        for samples in [[1] * 4, *([1] * 4 + [invalid] for invalid in [None, True, -1, float('nan'), float('inf')])]:
            record['scope_match']['patterns'][-1]['samples_ms'] = samples
            with self.subTest(samples=samples), self.assertRaisesRegex(RuntimeError, 'five valid samples'):
                perf.readings(None, None, None, find=record)

    def test_scope_match_rejects_a_match_count_mismatch(self):
        record = self.find_record()
        record['scope_match']['patterns'][-1]['matches'] -= 1
        with self.assertRaisesRegex(RuntimeError, 'count differs from expected'):
            perf.readings(None, None, None, find=record)

    def test_scope_match_requires_three_pattern_readings(self):
        for patterns in [None, {}, [], self.find_record()['scope_match']['patterns'][:2],
                         self.find_record()['scope_match']['patterns'] * 2]:
            record = self.find_record()
            record['scope_match']['patterns'] = patterns
            with self.subTest(patterns=patterns), self.assertRaisesRegex(RuntimeError, 'three pattern readings'):
                perf.readings(None, None, None, find=record)
        record = self.find_record()
        record['scope_match']['patterns'][0] = [10] * 5
        with self.assertRaisesRegex(RuntimeError, 'invalid scope match pattern reading'):
            perf.readings(None, None, None, find=record)

    def test_scope_match_requires_a_valid_compile_time(self):
        for compile_ms in [None, True, -1, float('nan'), float('inf'), '1']:
            record = self.find_record()
            record['scope_match']['compile_ms'] = compile_ms
            with self.subTest(compile_ms=compile_ms), self.assertRaisesRegex(RuntimeError, 'valid compile time'):
                perf.readings(None, None, None, find=record)

    def test_scope_match_rejects_counts_that_are_not_path_counts(self):
        for matches in [True, 1.0, -1, 100_001, None]:
            record = self.find_record()
            pattern = record['scope_match']['patterns'][0]
            pattern['matches'] = pattern['expected'] = matches
            with self.subTest(matches=matches), self.assertRaisesRegex(RuntimeError, 'count differs from expected or is invalid'):
                perf.readings(None, None, None, find=record)

    def test_scope_match_records_the_compile_time(self):
        record = self.find_record()
        record['scope_match']['compile_ms'] = 3.5
        values = perf.readings(None, None, None, find=record)
        self.assertEqual(values['scope_compile_ms'], 3.5)
        self.assertEqual(values['scope_match_100k_ms'], 10)

    def test_scope_match_miss_fails_the_comparison(self):
        limits = {name: (float(value), unit) for name, value, unit in
                  (line.split() for line in (perf.ROOT / 'scripts/perf-targets.txt').read_text().splitlines())}
        name = 'scope_match_100k_ms'
        self.assertEqual(limits[name], (50, 'ms'))
        record = self.find_record()
        record['scope_match']['patterns'][-1]['samples_ms'] = [50.001] * 5
        rows, missed = perf.compare({name: limits[name]}, perf.readings(None, None, None, find=record))
        self.assertTrue(missed, rows)
        self.assertIn(f'{name} | 50 ms | 50.001 ms | missed', rows)

    def test_scope_compile_is_informational(self):
        record = self.find_record()
        record['scope_match']['compile_ms'] = 999
        values = perf.readings(None, None, None, find=record)
        rows, missed = perf.compare({'scope_match_100k_ms': (50, 'ms')}, values)
        self.assertFalse(missed, rows)
        self.assertIn('scope_compile_ms | informational | 999.000 ms | informational', rows)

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

    def language_record(self):
        return {'language_phases': [
                    {'samples': [2] * 100, 'popup_visible_frames': 100},
                    {'samples': [3] * 100, 'range_counts': [1200, 1400], 'request_count': 100},
                    {'samples': [4] * 100}],
                'keystroke_samples': [999] * 100,
                'signature_show_ms': [5], 'usage_apply_ms': [6] * 101, 'usage_response_ms': [7] * 101,
                'hover_show_ms': 8, 'hover_show_large_ms': 9,
                'hover_sweep_frames': [10] * 200, 'hover_sweep_points': 200}

    def test_signature_keystroke_p95_uses_its_phase_samples(self):
        record = self.language_record()
        record['language_phases'][0]['samples'] = list(range(100, 0, -1))
        self.assertEqual(perf.readings(None, None, None, lsp=record)['signature_keystroke_p95'], 95)

    def symbol_record(self):
        record = self.language_record()
        record['symbol_phases'] = [
            {'samples': [9999] * 100, 'result_samples': [5] * 100, 'symbol_count': 2400},
            {'samples': [6] * 100, 'result_samples': [8] * 20}]
        record['structure_open_ms'] = 40
        return record

    def test_structure_results_p95_uses_its_result_samples(self):
        record = self.symbol_record()
        record['symbol_phases'][0]['result_samples'] = list(range(100, 0, -1))
        self.assertEqual(perf.readings(None, None, None, lsp=record)['structure_results_p95'], 95)

    def test_symbol_keystroke_p95_uses_the_line_input_samples(self):
        record = self.symbol_record()
        record['symbol_phases'][1]['samples'] = list(range(100, 0, -1))
        self.assertEqual(perf.readings(None, None, None, lsp=record)['symbol_keystroke_p95'], 95)

    def test_structure_phase_without_symbols_is_rejected(self):
        record = self.symbol_record()
        record['symbol_phases'][0]['symbol_count'] = 0
        with self.assertRaisesRegex(RuntimeError, 'non-zero symbol count'):
            perf.readings(None, None, None, lsp=record)

    def test_symbol_picker_phase_with_incomplete_samples_is_rejected(self):
        for phase, field, samples in [(0, 'result_samples', [1] * 99),
                                       (1, 'samples', [1] * 99), (1, 'result_samples', [])]:
            record = self.symbol_record()
            record['symbol_phases'][phase][field] = samples
            with self.assertRaises(RuntimeError):
                perf.readings(None, None, None, lsp=record)

    def test_symbol_limits_gate_and_server_time_is_informational(self):
        record = self.symbol_record()
        record['symbol_phases'][1]['samples'] = [11] * 100
        record['symbol_phases'][1]['result_samples'] = [2000] * 10
        record['structure_open_ms'] = 2000
        values = perf.readings(None, None, None, lsp=record)
        rows, missed = perf.compare({'symbol_keystroke_p95': (10, 'ms')}, values)
        self.assertTrue(missed, rows)
        record['symbol_phases'][1]['samples'] = [6] * 100
        rows, missed = perf.compare({'symbol_keystroke_p95': (10, 'ms')}, perf.readings(None, None, None, lsp=record))
        self.assertFalse(missed, rows)

    def test_usage_keystroke_p95_uses_its_phase_samples(self):
        record = self.language_record()
        record['language_phases'][1]['samples'] = list(range(101, 0, -1))
        record['language_phases'][1]['request_count'] = 101
        self.assertEqual(perf.readings(None, None, None, lsp=record)['usage_keystroke_p95'], 96)

    def test_signature_phase_without_a_visible_popup_is_rejected(self):
        for count in [0, 89]:
            record = self.language_record()
            record['language_phases'][0]['popup_visible_frames'] = count
            with self.assertRaisesRegex(RuntimeError, 'visible popup'):
                perf.readings(None, None, None, lsp=record)
        record['language_phases'][0]['popup_visible_frames'] = 90
        perf.readings(None, None, None, lsp=record)

    def test_usage_phase_with_too_few_ranges_is_rejected(self):
        for counts in [[], [999, 1200], [1200, 999]]:
            record = self.language_record()
            record['language_phases'][1]['range_counts'] = counts
            with self.assertRaisesRegex(RuntimeError, '1000 ranges'):
                perf.readings(None, None, None, lsp=record)

    def test_usage_phase_with_fewer_requests_than_keys_is_rejected(self):
        record = self.language_record()
        record['language_phases'][1]['request_count'] = 99
        with self.assertRaisesRegex(RuntimeError, 'fewer requests than keys'):
            perf.readings(None, None, None, lsp=record)

    def test_language_phase_with_fewer_than_100_samples_is_rejected(self):
        for phase in range(3):
            for count in [0, 99]:
                record = self.language_record()
                record['language_phases'][phase]['samples'] = [1] * count
                with self.assertRaisesRegex(RuntimeError, 'at least 100 samples'):
                    perf.readings(None, None, None, lsp=record)

    def test_language_miss_fails_the_comparison(self):
        limits = {'signature_keystroke_p95': (10, 'ms'), 'usage_keystroke_p95': (10, 'ms'),
                  'symbol_keystroke_p95': (10, 'ms'), 'structure_results_p95': (150, 'ms')}
        for index in [0, 1]:
            record = self.language_record()
            record['language_phases'][index]['samples'] = [11] * 100
            rows, missed = perf.compare(limits, perf.readings(None, None, None, lsp=record))
            self.assertTrue(missed, rows)
            self.assertTrue(any('NOT MEASURED' in row and row.startswith('symbol_keystroke_p95') for row in rows))
            self.assertTrue(any('NOT MEASURED' in row and row.startswith('structure_results_p95') for row in rows))

    def test_informational_language_values_do_not_gate(self):
        record = self.language_record()
        record['language_phases'][2]['samples'] = [9999] * 100
        for name in ['signature_show_ms', 'usage_apply_ms', 'usage_response_ms', 'hover_sweep_frames']:
            record[name] = [9999] * len(record[name])
        record['hover_show_ms'] = record['hover_show_large_ms'] = 9999
        rows, missed = perf.compare({'signature_keystroke_p95': (10, 'ms'), 'usage_keystroke_p95': (10, 'ms')}, perf.readings(None, None, None, lsp=record))
        self.assertFalse(missed, rows)
        self.assertEqual(sum('above report threshold' in row for row in rows), 6)
        self.assertTrue(any(row.startswith('usage_kept_keystroke_p95 | informational | 9999.000 ms') for row in rows))

    def test_hover_not_run_is_printed_with_its_reason(self):
        record = self.language_record()
        record['hover_not_run_reason'] = 'Pointer geometry unavailable'
        record['hover_show_ms'] = record['hover_show_large_ms'] = None
        record['hover_sweep_frames'] = []
        rows, missed = perf.compare({}, perf.readings(None, None, None, lsp=record))
        self.assertFalse(missed, rows)
        self.assertEqual(sum('NOT RUN | Pointer geometry unavailable' in row for row in rows), 3)


class FrozenBinaryTests(unittest.TestCase):
    def setUp(self):
        import os
        import tempfile
        from unittest.mock import patch

        self.patch = patch
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch.object(perf, 'ROOT', self.root))
        self.env = self.enterContext(patch.dict(os.environ, {}, clear=True))
        self.display = {'name': 'DELL P2425H', 'id': 5, 'hz': 100}
        self.state = {'display': self.display, 'hid_at_ns': 50_000_000_000, 'hid_idle_ns': 50_000_000_000}
        self.before = self.enterContext(patch.object(perf, 'preflight', return_value=self.state))
        self.after = self.enterContext(patch.object(perf, 'launch_snapshot', return_value=self.state))
        self.enterContext(patch.object(perf, 'guarded_wait', side_effect=lambda process, *_: process.wait()))

    def test_default_binary_is_the_release_build(self):
        release = self.root / 'target/release/tempest'
        release.parent.mkdir(parents=True)
        release.write_bytes(b'release executable fixture')
        release.chmod(0o700)
        with perf.frozen_binary('TEMPEST_PERF_BINARY') as identity:
            self.assertEqual(identity['binary'], str(release.resolve()))
        other = release.with_name('other')
        other.symlink_to(release)
        self.env['TEMPEST_PERF_BINARY'] = str(other)
        with self.assertRaisesRegex(RuntimeError, 'only tempest'), perf.frozen_binary('TEMPEST_PERF_BINARY'):
            pass

    def test_selected_binary_is_launched_and_hashed(self):
        import hashlib

        self.env['TEMPEST_PERF_BINARY'] = '/bin/sh'
        script = self.root / 'scenario.sh'
        script.write_text("""printf 'launched\n'
printf '%s\n' 'tempest-measure-json {"submission_errors":[],"refresh_ms":10,"window_display_ids":[5]}' >&2
""")
        log = self.root / 'scenario.log'
        with self.patch.object(perf, 'command', return_value='snapshot'), \
                perf.frozen_binary('TEMPEST_PERF_BINARY') as identity:
            perf.run('perf-tree', script, log, identity, display=self.display)
        self.assertEqual(log.with_suffix('.stdout').read_text(), 'launched\n')
        self.assertEqual(identity['sha256'], hashlib.sha256(Path('/bin/sh').read_bytes()).hexdigest())

    def test_each_attempt_requires_the_set_display_and_records_the_windows_display(self):
        script = self.root / 'scenario.sh'
        identity = {'binary': '/bin/sh'}
        cases = [
            ('name', {**self.display, 'name': 'Other Display'}, self.display, [5], 10),
            ('id', {**self.display, 'id': 7}, self.display, [5], 10),
            ('cadence', {**self.display, 'hz': 60}, self.display, [5], 10),
            ('postflight', self.display, {**self.display, 'id': 7}, [5], 10),
            ('window', self.display, self.display, [7], 10),
            ('window-moved', self.display, self.display, [5, 7, 5], 10),
            ('window-cadence', self.display, self.display, [5], 16.67),
            ('matching', self.display, self.display, [5], 10),
        ]
        for name, before, after, ids, refresh in cases:
            with self.subTest(name=name):
                self.before.return_value = {**self.state, 'display': before}
                self.after.return_value = {**self.state, 'display': after}
                sample = {'submission_errors': [], 'refresh_ms': refresh, 'window_display_ids': ids}
                script.write_text(f"printf '%s\\n' 'tempest-measure-json {json.dumps(sample)}' >&2\n")
                log = self.root / f'{name}.log'
                if name == 'matching':
                    record = perf.run('perf-tree', script, log, identity, display=self.display)
                    self.assertEqual(record['window_display'], {'name': 'DELL P2425H', 'id': 5, 'refresh_ms': 10})
                else:
                    with self.assertRaisesRegex(perf.Interrupted, r'INVALID \(display\)'):
                        perf.run('perf-tree', script, log, identity, display=self.display)
                    self.assertFalse(log.with_suffix('.record.json').exists())
                    self.assertIn('INVALID (display)', log.with_suffix('.machine.json').read_text())

    def test_table_header_names_the_binary_hash(self):
        header = perf.table_header('Display', 100, {'binary': '/frozen/tempest', 'sha256': 'abc123'})
        self.assertIn('binary=/frozen/tempest; sha256=abc123', header)

    def test_a_missing_selected_binary_is_an_error(self):
        self.env['TEMPEST_PERF_BINARY'] = str(self.root / 'absent')
        with self.assertRaisesRegex(RuntimeError, 'executable is unavailable'), perf.frozen_binary('TEMPEST_PERF_BINARY'):
            pass

    def test_a_changed_binary_during_a_set_is_an_error(self):
        selected = self.root / 'selected'
        selected.write_bytes(b'initial')
        selected.chmod(0o700)
        self.env['TEMPEST_PERF_BINARY'] = str(selected)
        with self.assertRaisesRegex(RuntimeError, 'binary changed'), perf.frozen_binary('TEMPEST_PERF_BINARY'):
            selected.write_bytes(b'changed')

    def test_a_perturbing_environment_variable_refuses_the_run(self):
        import sys

        with self.patch.object(sys, 'argv', ['perf.py', 'perturbed']), self.patch.object(perf, 'run_set') as run:
            self.env['MallocNanoZone'] = '0'
            with self.assertRaisesRegex(RuntimeError, 'perturbing environment: MallocNanoZone'):
                perf.main()
            run.assert_not_called()

    def test_a_failed_attempt_keeps_its_output_and_reason(self):
        import sys

        self.env['TEMPEST_PERF_BINARY'] = '/bin/sh'
        script = self.root / 'fail.sh'
        script.write_text("printf 'stdout\n'; printf 'stderr\n' >&2; exit 3\n")
        with self.patch.object(sys, 'argv', ['perf.py', 'failed']), \
                self.patch.object(perf, 'command', return_value='snapshot'), \
                self.patch.object(perf, 'ensure_monitor', return_value=Path('/bin/sh')), \
                self.patch.object(perf, 'run_set', side_effect=lambda destination, scenarios, identity, window, options:
                                  perf.run('perf-tree', script, destination / 'attempt.log', identity)):
            with self.assertRaisesRegex(RuntimeError, 'exit=3'):
                perf.main()
        destination = self.root / 'target/perf/failed'
        self.assertEqual((destination / 'attempt.stdout').read_text(), 'stdout\n')
        self.assertEqual((destination / 'attempt.stderr').read_text(), 'stderr\n')
        self.assertIn('no table: perf-tree: exit=3', destination.with_suffix('.failed.txt').read_text())
        self.assertFalse(destination.with_suffix('.txt').exists())

    def test_shots_selects_and_records_the_binary(self):
        import json
        import sys
        from unittest.mock import MagicMock

        with self.patch.dict(sys.modules, {'perf': perf}):
            import shots
        self.assertEqual(shots.scene_capture_size('settings-debugger-small'), (640, 320))
        self.env['TEMPEST_SHOTS_BINARY'] = '/bin/sh'
        fixture = self.root / 'fixtures/ts-sample'
        fixture.mkdir(parents=True)
        (fixture / 'a.ts').touch()
        nav_workbench = fixture / 'src/nav-workbench'
        nav_workbench.mkdir(parents=True)
        (nav_workbench / 'bookmarks.ts').touch()
        for name in ('web-sample', 'tailwind-v4'):
            web = self.root / 'fixtures' / name
            (web / 'node_modules').mkdir(parents=True)
            (web / 'index.html').touch()
        eslint = self.root / 'fixtures/eslint-flat'
        eslint.mkdir()
        (eslint / 'flat.js').touch()
        process = MagicMock(pid=42)
        process.poll.return_value = None
        expected_widths = {
            'shell': 1440, 'header-narrow': 640, 'header-overflow-menu': 640,
            'welcome': 1440, 'welcome-search': 1440, 'welcome-empty': 1440,
            'quality-worker-live': 1440, 'quality-prettier-live': 1440,
            'web-css-highlight': 1440, 'web-stylelint-live': 1440,
            'web-tailwind-completion': 1440, 'settings-debugger': 1440,
            'bookmarks-gutter': 1440,
        }
        scene = None
        appearance = None
        project = None

        def start(args, **options):
            nonlocal scene, appearance, project
            self.assertEqual(args[0], str(Path('/bin/sh').resolve()))
            scene = options['env']['TEMPEST_SCENE']
            appearance = options['env']['TEMPEST_APPEARANCE']
            project = None
            if scene.startswith('welcome'):
                self.assertEqual(len(args), 1)
            else:
                self.assertEqual(len(args), 2)
                project = Path(args[1])
                self.assertTrue(project.is_dir())
            options['stderr'].write(b'tempest-scene-ready pid=42 window=7 scale=2\n')
            options['stderr'].flush()
            return process

        def command(args, **options):
            if args[1] == '--list-scenes':
                self.assertEqual(args[0], str(Path('/bin/sh').resolve()))
                return '\n'.join(expected_widths)
            width = expected_widths[scene]
            if args[0] == '/usr/bin/sips':
                return f'pixelWidth: {width * 2}\npixelHeight: 1800\n'
            return json.dumps({'window': 7, 'pid': 42, 'bounds': {'X': 0, 'Y': 0, 'Width': width, 'Height': 900}})

        def capture(args, **options):
            with self.subTest(scene=scene, appearance=appearance):
                if scene == 'quality-worker-live':
                    self.assertEqual(project.name, 'eslint-flat')
                    self.assertTrue((project / 'flat.js').is_file())
                elif scene == 'quality-prettier-live':
                    self.assertEqual(project.name, 'prettier-project')
                    self.assertEqual(json.loads((project / 'package.json').read_text()),
                                     {'devDependencies': {'prettier': '3.9.10'}})
                    self.assertEqual((project / 'prettier.ts').read_text(), 'let a=1;\n')
                    self.assertTrue((project / 'node_modules/.bin/node').stat().st_mode & 0o111)
                    self.assertTrue((project / 'node_modules/.bin/prettier').stat().st_mode & 0o111)
                elif scene.startswith('web-'):
                    self.assertEqual(project.name, 'tailwind-v4' if scene.startswith('web-tailwind-')
                                     else 'web-sample')
                    self.assertTrue((project / 'index.html').is_file())
                    self.assertEqual((project / 'node_modules').is_dir(), scene.endswith('-live'))
                elif scene == 'bookmarks-gutter':
                    self.assertEqual(project.name, 'ts-sample')
                    self.assertTrue((project / 'src/nav-workbench/bookmarks.ts').is_file())
                elif project is not None:
                    self.assertEqual(project.name, 'ts-sample')
                    self.assertTrue((project / 'a.ts').is_file())
            Path(args[-1]).touch()
            return MagicMock(returncode=0)

        with self.patch.object(sys, 'argv', ['shots.py', 'selected', *expected_widths]), \
                self.patch.object(shots, 'ROOT', self.root), \
                self.patch.object(shots.subprocess, 'check_output', side_effect=command), \
                self.patch.object(shots.subprocess, 'Popen', side_effect=start), \
                self.patch.object(shots.subprocess, 'run', side_effect=capture), \
                self.patch.object(shots.shutil, 'copytree', wraps=shots.shutil.copytree) as copytree:
            shots.main()
        fixture_copies = [call for call in copytree.call_args_list
                          if Path(call.args[0]).parent == self.root / 'fixtures']
        self.assertEqual(len(fixture_copies), 18)
        for scene, width in expected_widths.items():
            for appearance in ['dark', 'light']:
                path = self.root / f'target/shots/selected/{scene}-{appearance}.capture.json'
                metadata = json.loads(path.read_text())
                self.assertEqual(metadata['binary'], str(Path('/bin/sh').resolve()))
                self.assertEqual(metadata['sha256'], perf.binary_digest(Path('/bin/sh')))
                self.assertEqual(metadata['pixels'], [width * 2, 1800])


class GuardTests(unittest.TestCase):
    def test_scene_quit_hold_covers_monitor_interval(self):
        import re

        driver = (perf.ROOT / 'crates/tempest/src/perf_driver.rs').read_text()
        hold = re.search(
            r'^const MONITOR_QUIT_HOLD: Duration = Duration::from_millis\((\d+)\);$',
            driver, re.MULTILINE,
        )
        self.assertIsNotNone(hold, 'perf driver must declare MONITOR_QUIT_HOLD')
        self.assertGreaterEqual(int(hold[1]), perf.MONITOR_INTERVAL_MS + 50)
        self.assertRegex(driver, r'cx\.background_executor\(\)\.timer\(MONITOR_QUIT_HOLD\)\.await;\s*'
                                 r'cx\.update\(\|_, cx\| cx\.quit\(\)\)',
                         'the scene must hold for the monitor right before it quits')

    def test_main_thread_runs_at_user_interactive_qos_first(self):
        main = (perf.ROOT / 'crates/tempest/src/main.rs').read_text()
        self.assertRegex(main, r'\nfn main\(\) \{\n\s*tempest_project::set_current_thread_user_interactive_qos\(\);\n',
                         'main must raise its thread QoS before anything else runs')

    def test_driver_disables_code_vision_through_the_scene_predicate(self):
        import re

        driver = (perf.ROOT / 'crates/tempest/src/perf_driver.rs').read_text()
        start = re.search(r'\npub fn start\(scene: &\'static str.*?\n\}\n', driver, re.DOTALL)
        self.assertIsNotNone(start, 'perf driver must define start')
        self.assertRegex(start[0], r'if code_vision_off_for\(scene\) \{\s*'
                                   r'view\.update\(cx, \|view, _\| view\.disable_code_vision_for_driver\(\)\);\s*\}')

    def test_memory_scenario_settles_language_sync_before_closing_tabs(self):
        driver = (perf.ROOT / 'crates/tempest/src/perf_driver.rs').read_text()
        self.assertRegex(driver, r'(?s)if large \{\s*while !cx\s*'
                                 r'\.update\(\|_, cx\| view\.read\(cx\)\.language_server_documents_synced\(\)\)'
                                 r'.*?fail\("LSP document sync before closing memory-scenario tabs"\);'
                                 r'.*?\}\s*cx\.update\(\|_, cx\| \{\s*view\.update\(cx, \|view, cx\| \{\s*'
                                 r'for id in view\.open_document_ids\(\) \{\s*view\.close_document\(id, cx\);')

    def test_search_everywhere_driver_waits_for_results_samples(self):
        driver = (perf.ROOT / 'crates/tempest/src/perf_driver.rs').read_text()
        self.assertRegex(driver, r'let samples = if tab == Tab::All \{\s*&search\.everywhere_all_results_ms\s*'
                                 r'\} else \{\s*&search\.everywhere_files_results_ms\s*\};\s*'
                                 r'samples\.len\(\) == expected')

    def test_paste_history_driver_expects_the_painted_filter_before_its_key(self):
        driver = (perf.ROOT / 'crates/tempest/src/perf_driver/edit_assist.rs').read_text()
        self.assertRegex(driver, r'update_readings\(\|run\| run\.expect_history_filter\(has_match, requested\)\);\s*'
                                 r'window\.dispatch_keystroke\(Keystroke::parse\(key\)\.unwrap\(\), cx\);')

    def test_group_cleanup_waits_for_a_leader_still_exiting(self):
        import errno
        import os
        import select
        import subprocess
        import sys
        from unittest.mock import patch

        if sys.platform != 'darwin':
            self.skipTest('Darwin reports EPERM while a group leader exits')

        child_code = (
            'import signal, sys\n'
            'def stop(*_):\n'
            '    sys.stdin.readline()\n'
            '    sys.exit(0)\n'
            'signal.signal(signal.SIGTERM, stop)\n'
            'print("ready", flush=True)\n'
            'signal.pause()\n'
        )
        killpg = os.killpg
        probed = False
        with subprocess.Popen([sys.executable, '-c', child_code], stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, start_new_session=True) as child:
            def probe_exiting_group(pid, sig):
                nonlocal probed
                if sig == 0 and not probed:
                    # Reproduce the kernel observation while the real leader still cannot be reaped.
                    probed = True
                    self.assertIsNone(child.poll())
                    raise PermissionError(errno.EPERM, os.strerror(errno.EPERM))
                if sig == 0 and not child.stdin.closed:
                    child.stdin.close()
                killpg(pid, sig)

            try:
                self.assertTrue(select.select([child.stdout], [], [], 10)[0], 'child did not start')
                self.assertEqual(child.stdout.readline(), b'ready\n')
                with patch.object(perf.os, 'killpg', side_effect=probe_exiting_group):
                    try:
                        perf.terminate_group(child)
                    except PermissionError as error:
                        self.fail(f'cleanup raised while the leader was still exiting: {error}')
                self.assertTrue(probed)
                self.assertEqual(child.returncode, 0)
            finally:
                if child.poll() is None:
                    child.kill()

    def test_group_cleanup_reaps_a_child_that_exits_between_poll_and_killpg(self):
        import os
        import subprocess
        import sys
        from unittest.mock import patch

        if sys.platform != 'darwin':
            self.skipTest('Darwin reports EPERM for a zombie-only group')

        killpg = os.killpg
        with subprocess.Popen(['/bin/sleep', '5'], start_new_session=True) as child:
            def exit_between_poll_and_probe(pid, sig):
                if sig == perf.signal.SIGTERM:
                    # Deliver TERM at the probe, after the preceding poll.
                    return
                if sig == 0:
                    killpg(pid, perf.signal.SIGTERM)
                    os.waitid(os.P_PID, pid, os.WEXITED | os.WNOWAIT)
                killpg(pid, sig)

            with patch.object(perf.os, 'killpg', side_effect=exit_between_poll_and_probe):
                try:
                    perf.terminate_group(child)
                except PermissionError as error:
                    self.fail(f'cleanup raised for an exited child: {error}')
            self.assertEqual(child.returncode, -perf.signal.SIGTERM)

    @staticmethod
    def tick(idle=50_000_000_000, front=42, onscreen=True, overlap=0):
        return {'hid_idle_ns': idle, 'frontmost_pid': front, 'onscreen': onscreen,
                'higher_window_bounds_overlap_percent': overlap}

    def test_preflight_samples_hid_sources_together_after_slow_metadata(self):
        from unittest.mock import MagicMock, patch

        now = 70_000_000_000
        last_input = 15_000_000_000
        probe = str(perf.ROOT / 'target/perf-window-state')

        def command(*args):
            nonlocal now
            if args == ('/usr/sbin/system_profiler', 'SPDisplaysDataType', '-json'):
                now += 2_500_000_000
                return display_snapshot('Main Display', 1, '1920 x 1080 @ 100Hz')
            if args == ('/usr/sbin/ioreg', '-c', 'IOHIDSystem'):
                return f'"HIDIdleTime" = {now - last_input}'
            if args == (probe, '--preflight'):
                now += 25_000_000
                return json.dumps(self.tick(idle=now - last_input))
            return {('/usr/bin/pmset', '-g', 'therm'): 'nominal',
                    ('/bin/df', '-h', '/'): 'adequate',
                    ('/usr/sbin/sysctl', '-n', 'vm.loadavg'): '{ 20 20 20 }'}[args]

        window = MagicMock()
        with patch.object(perf, 'command', side_effect=command), \
                patch.object(perf.time, 'time_ns', side_effect=lambda: now):
            try:
                state = perf.preflight(window, {'attempt': 'tree'})
            except perf.NotRun as error:
                self.fail(f'slow metadata skewed the HID comparison: {error}')
        self.assertEqual(state['monitor']['hid_idle_ns'] - state['hid_idle_ns'], 25_000_000)
        self.assertEqual(state['hid_at_ns'] - state['hid_idle_ns'], last_input)
        window.wait.assert_not_called()

    def observed_launches(self, exits, *, front=42):
        from unittest.mock import MagicMock

        def launch(args, **options):
            if '--watch' in args:
                tick = self.tick(idle=50_250_000_000, front=front)
                return MagicMock(stdout=self.monitor_pipe(tick))
            code, stderr = next(exits)
            options['stderr'].write(stderr.encode())
            options['stderr'].flush()
            process = MagicMock(pid=42, returncode=code)
            process.poll.return_value = code
            return process

        return launch

    @staticmethod
    def monitor_pipe(tick):
        import os

        read_fd, write_fd = os.pipe()
        with os.fdopen(write_fd, 'wb') as writer:
            writer.write((json.dumps(tick) + '\n').encode())
        return os.fdopen(read_fd, 'rb')

    def test_driver_reported_focus_loss_retries_after_fresh_idle(self):
        import os
        import tempfile
        from unittest.mock import MagicMock, patch

        marker = 'tempest-perf-failed: foreground lost before scripted input\n'
        sample = 'tempest-measure-json {"submission_errors":[],"refresh_ms":10}\n'
        exits = iter([(1, marker), (0, sample), (0, sample)])
        clock = [100.0]
        window = MagicMock()
        window.wait.side_effect = lambda seconds, _: clock.__setitem__(0, clock[0] + seconds)
        state = {'load1': 20, 'hid_at_ns': 0, 'hid_idle_ns': 50_000_000_000,
                 'monitor': self.tick(front=7)}

        with tempfile.TemporaryDirectory() as root, patch.dict(os.environ, {}, clear=True), \
                patch.object(perf, 'launch_snapshot', return_value=state), \
                patch.object(perf.subprocess, 'Popen', side_effect=self.observed_launches(exits)), \
                patch.object(perf, 'terminate_group'), \
                patch.object(perf.time, 'monotonic', side_effect=lambda: clock[0]):
            destination = Path(root) / 'capture'
            destination.mkdir()

            def run(log, fresh):
                return perf.run('perf-tree', root, log, {'binary': '/tempest'}, window=window, fresh_since=fresh)

            try:
                result = perf.run_pair(run, destination, 'tree', window)
            except RuntimeError as error:
                self.fail(f'driver focus loss bypassed the idle retry: {error}')
            self.assertEqual(result['refresh_ms'], 10)
            window.wait.assert_called_once_with(45, 'idle')
            window.record.assert_called_once_with('invalid', label='capture', set_label='capture',
                                                  scenario='tree', status='INVALID (focus)')
            self.assertEqual((destination / 'tree-1.stderr').read_text(), marker)
            retry = destination.with_name('capture-i1')
            self.assertTrue((retry / 'tree-1.record.json').is_file())
            self.assertTrue((retry / 'tree-2.record.json').is_file())

    def test_startup_crash_is_a_failure_before_window_activation(self):
        import os
        import tempfile
        from unittest.mock import MagicMock, patch

        panic = "thread 'main' panicked at startup\n"
        exits = iter([(101, panic), (0, '')])
        state = {'hid_at_ns': 0, 'hid_idle_ns': 50_000_000_000, 'monitor': self.tick(front=7)}
        window = MagicMock()
        with tempfile.TemporaryDirectory() as root, patch.dict(os.environ, {}, clear=True), \
                patch.object(perf, 'preflight', return_value=state), \
                patch.object(perf, 'launch_snapshot', return_value=state), \
                patch.object(perf.subprocess, 'Popen', side_effect=self.observed_launches(exits, front=7)), \
                patch.object(perf, 'terminate_group'):
            log = Path(root) / 'tree.log'
            with self.assertRaisesRegex(RuntimeError, r'exit=101\n.*panicked at startup'):
                perf.run('perf-tree', root, log, {'binary': '/tempest'}, window=window)
            machine = json.loads(log.with_suffix('.machine.json').read_text())
            self.assertIn('exit=101', machine['status'])
            self.assertEqual(log.with_suffix('.stderr').read_text(), panic)
            with self.assertRaisesRegex(perf.Interrupted, r'INVALID \(monitor\)'):
                perf.run('perf-tree', root, Path(root) / 'no-window.log', {'binary': '/tempest'}, window=window)

    def test_postflight_rejects_hid_input_after_the_final_active_tick(self):
        import json
        import os
        import tempfile
        from unittest.mock import MagicMock, patch

        start = 100_000_000_000
        active = {**self.tick(idle=50_250_000_000), 'at_ns': start + 250_000_000}
        input_at = active['at_ns'] + 10_000_000
        before = {'hz': 100, 'monitor': self.tick(front=7)}
        postflight = {**before, 'hid_at_ns': input_at + 150_000, 'hid_idle_ns': 150_000}
        process = MagicMock(pid=42, returncode=0)
        process.poll.return_value = 0
        probe = MagicMock(stdout=self.monitor_pipe(active))

        def launch(args, **options):
            if '--watch' in args:
                return probe
            options['stderr'].write(b'tempest-measure-json {"submission_errors":[],"refresh_ms":10}\n')
            options['stderr'].flush()
            return process

        with tempfile.TemporaryDirectory() as root, patch.dict(os.environ, {}, clear=True), \
                patch.object(perf, 'preflight', return_value=before), \
                patch.object(perf, 'launch_snapshot', return_value=postflight), \
                patch.object(perf.subprocess, 'Popen', side_effect=launch), \
                patch.object(perf, 'terminate_group'), \
                patch.object(perf.time, 'time_ns', side_effect=[start, input_at + 100_000, postflight['hid_at_ns']]):
            log = Path(root) / 'attempt.log'
            with self.assertRaisesRegex(perf.Interrupted, r'INVALID \(hid\)'):
                perf.run('perf-tree', root, log, {'binary': '/tempest'}, window=MagicMock())
            self.assertEqual(log.with_suffix('.monitor.jsonl').read_text(), json.dumps(active) + '\n')
            self.assertIn('INVALID (hid)', log.with_suffix('.machine.json').read_text())

    def test_trip_on_hid_return(self):
        previous = self.tick()
        self.assertEqual(perf.trip(previous, self.tick(idle=0), 42, True), 'hid')

    def test_trip_on_focus_loss_after_activation(self):
        self.assertEqual(perf.trip(self.tick(), self.tick(front=7), 42, True), 'focus')

    def test_no_focus_trip_before_activation(self):
        previous = self.tick(front=7)
        self.assertIsNone(perf.trip(previous, self.tick(front=7, onscreen=False), 42, False))

    def test_trip_on_occlusion(self):
        for state in [self.tick(overlap=1), self.tick(onscreen=False)]:
            self.assertEqual(perf.trip(self.tick(), state, 42, True), 'occlusion')

    def test_trip_on_monitor_stall(self):
        import os
        import tempfile
        from unittest.mock import MagicMock, patch
        from itertools import count

        process = MagicMock(pid=42)
        process.poll.return_value = None
        read_fd, write_fd = os.pipe()
        with tempfile.TemporaryDirectory() as root, \
                os.fdopen(read_fd, 'rb') as reader, os.fdopen(write_fd, 'wb'), \
                patch.object(perf.subprocess, 'Popen', return_value=MagicMock(stdout=reader)), \
                patch.object(perf, 'terminate_group'), \
                patch.object(perf.time, 'monotonic', side_effect=count(step=0.6)):
            with self.assertRaisesRegex(perf.Interrupted, r'INVALID \(monitor\)'):
                perf.guarded_wait(process, Path(root) / 'attempt.log', {'monitor': self.tick()},
                                  MagicMock(), 45)

    def test_monitor_drains_ticks_buffered_at_process_exit(self):
        import os
        import tempfile
        from unittest.mock import MagicMock, patch

        for front in (42, 7):
            with self.subTest(front=front), tempfile.TemporaryDirectory() as root:
                read_fd, write_fd = os.pipe()
                first = json.dumps(self.tick(front=7)) + '\n'
                final = json.dumps(self.tick(front=front)) + '\n'
                split = len(final) // 2
                os.write(write_fd, (first + final[:split]).encode())
                with os.fdopen(read_fd, 'rb') as reader, os.fdopen(write_fd, 'wb') as writer:
                    process = MagicMock(pid=42)

                    def exit_after_tick():
                        writer.write(final[split:].encode())
                        writer.flush()
                        return 0

                    process.poll.side_effect = exit_after_tick
                    probe = MagicMock(stdout=reader)
                    log = Path(root) / 'attempt.log'
                    before = {'monitor': self.tick(front=7)}
                    with patch.object(perf.subprocess, 'Popen', return_value=probe), \
                            patch.object(perf, 'terminate_group'):
                        if front == process.pid:
                            perf.guarded_wait(process, log, before, MagicMock(), 45)
                        else:
                            with self.assertRaisesRegex(perf.Interrupted, r'INVALID \(monitor\)'):
                                perf.guarded_wait(process, log, before, MagicMock(), 45)
                    self.assertEqual(log.with_suffix('.monitor.jsonl').read_text(), first + final)
                    process.poll.assert_called_once()

    def guard_verdict(self, live, at_exit=b'', *, close=False, alive=True, delay=0, min_fd=0):
        """Feed monitor bytes through guarded_wait; return (trip reason or None, trace)."""
        import fcntl
        import os
        import tempfile
        from threading import Timer
        from unittest.mock import MagicMock, patch

        read_fd, write_fd = os.pipe()
        if min_fd:
            try:
                high_fd = fcntl.fcntl(read_fd, fcntl.F_DUPFD, min_fd)
            finally:
                os.close(read_fd)
            read_fd = high_fd
        os.write(write_fd, live)
        with tempfile.TemporaryDirectory() as root, os.fdopen(read_fd, 'rb') as reader, \
                os.fdopen(write_fd, 'wb') as writer:
            process = MagicMock(pid=42)

            def emit_at_exit():
                writer.write(at_exit)
                writer.flush()
                if close:
                    writer.close()

            timer = Timer(delay, emit_at_exit)

            def poll():
                if alive:
                    return None
                if delay:
                    timer.start()
                else:
                    emit_at_exit()
                return 0

            process.poll.side_effect = poll
            log = Path(root) / 'attempt.log'
            with patch.object(perf.subprocess, 'Popen', return_value=MagicMock(stdout=reader)), \
                    patch.object(perf, 'terminate_group'):
                try:
                    perf.guarded_wait(process, log, {'monitor': self.tick()}, MagicMock(), 45)
                    reason = None
                except perf.Interrupted as error:
                    reason = str(error)
                finally:
                    timer.cancel()
                    if timer.ident is not None:
                        timer.join()
            return reason, log.with_suffix('.monitor.jsonl').read_text()

    @staticmethod
    def lines(*ticks):
        return ''.join(json.dumps(tick) + '\n' for tick in ticks).encode()

    def test_live_guard_still_trips_on_focus_steal_occlusion_and_hid(self):
        cases = {
            'focus': self.lines(self.tick(front=42), self.tick(front=7)),
            'occlusion': self.lines(self.tick(front=42), self.tick(front=42, overlap=10)),
            'hid': self.lines(self.tick(front=7), self.tick(idle=1_000_000_000, front=7)),
        }
        for expected, live in cases.items():
            with self.subTest(expected=expected):
                reason, _ = self.guard_verdict(live)
                self.assertEqual(reason, f'INVALID ({expected})')

    def test_delayed_tick_at_exit_is_checked_for_activation(self):
        live = self.lines(self.tick(front=7))
        for front, expected in ((42, None), (7, 'INVALID (monitor)')):
            with self.subTest(front=front):
                drained = self.lines(self.tick(front=front))
                reason, trace = self.guard_verdict(live, drained, alive=False, delay=0.1)
                self.assertEqual(reason, expected)
                self.assertEqual(trace, (live + drained).decode())

    def test_drained_tick_still_trips_on_hid(self):
        reason, _ = self.guard_verdict(self.lines(self.tick(front=7)),
                                       self.lines(self.tick(idle=1_000_000_000, front=42)), alive=False)
        self.assertEqual(reason, 'INVALID (hid)')

    def test_drained_focus_or_occlusion_trip_is_tolerated_only_on_the_last_tick(self):
        live = self.lines(self.tick(front=7))
        active = self.tick(front=42)
        for reason, teardown in (('focus', self.tick(front=7)),
                                 ('occlusion', self.tick(front=42, onscreen=False))):
            with self.subTest(reason=reason, final=True):
                first = (active,) if reason == 'focus' else ()
                verdict, _ = self.guard_verdict(live, self.lines(*first, teardown), alive=False)
                self.assertIsNone(verdict)
            with self.subTest(reason=reason, final=False):
                verdict, _ = self.guard_verdict(live, self.lines(active, teardown, active),
                                                alive=False)
                self.assertEqual(verdict, f'INVALID ({reason})')

    def test_monitor_accepts_a_high_pipe_fd(self):
        live = self.lines(self.tick(front=42))
        reason, trace = self.guard_verdict(live, alive=False, min_fd=1024)
        self.assertIsNone(reason)
        self.assertEqual(trace, live.decode())

    def test_partial_tick_at_exit_never_counts_as_activation(self):
        partial = self.lines(self.tick(front=42))[:-10]
        reason, trace = self.guard_verdict(self.lines(self.tick(front=7)), partial, alive=False)
        self.assertEqual(reason, 'INVALID (monitor)')
        self.assertEqual(trace, self.lines(self.tick(front=7)).decode())

    def test_monitor_eof_at_exit_rules_on_the_drained_ticks(self):
        active = self.tick(front=42)
        for drained in (self.lines(active), self.lines(active, self.tick(front=7)), b''):
            with self.subTest(drained=drained):
                reason, trace = self.guard_verdict(self.lines(self.tick(front=7)), drained,
                                                   close=True, alive=False)
                self.assertEqual(reason, 'INVALID (monitor)')
                self.assertEqual(trace, (self.lines(self.tick(front=7)) + drained).decode())

    def test_malformed_drained_tick_is_a_monitor_failure_even_after_activation(self):
        for drained in (b'{"frontmost_pid": \n', self.lines(self.tick(front=42)) + b'not json\n',
                        self.lines({'frontmost_pid': 42})):
            with self.subTest(drained=drained):
                reason, _ = self.guard_verdict(self.lines(self.tick(front=7)), drained,
                                               alive=False)
                self.assertEqual(reason, 'INVALID (monitor)')

    def test_tripped_attempt_is_invalid_and_kept(self):
        import os
        import tempfile
        from unittest.mock import MagicMock, patch

        with tempfile.TemporaryDirectory() as root:
            log = Path(root) / 'attempt.log'
            process = MagicMock(pid=42)
            process.poll.return_value = None
            before = {'monitor': self.tick(), 'hz': 100}
            window = MagicMock()

            def launch(args, **options):
                options['stdout'].write(b'prior stdout')
                options['stderr'].write(b'prior stderr')
                options['stdout'].flush()
                options['stderr'].flush()
                self.assertTrue(options['start_new_session'])
                return process

            with patch.dict(os.environ, {}, clear=True), patch.object(perf, 'preflight', return_value=before), \
                    patch.object(perf, 'launch_snapshot', return_value=before), \
                    patch.object(perf.subprocess, 'Popen', side_effect=launch), \
                    patch.object(perf, 'guarded_wait', side_effect=perf.Interrupted('hid')), \
                    patch.object(perf, 'terminate_group') as terminate:
                with self.assertRaisesRegex(perf.Interrupted, r'INVALID \(hid\)'):
                    perf.run('perf-tree', root, log, {'binary': '/tempest'}, window=window)
                terminate.assert_called_once_with(process)
            self.assertEqual(log.with_suffix('.stdout').read_bytes(), b'prior stdout')
            self.assertEqual(log.with_suffix('.stderr').read_bytes(), b'prior stderr')
            self.assertIn('INVALID (hid)', log.with_suffix('.machine.json').read_text())

    def test_relaunch_waits_for_a_fresh_idle_window_without_activation(self):
        import tempfile
        from unittest.mock import MagicMock, patch

        with tempfile.TemporaryDirectory() as root:
            destination = Path(root) / 'capture'
            destination.mkdir()
            window = MagicMock()
            events = []
            state = {'load1': 20, 'hid_idle_ns': 50_000_000_000, 'monitor': self.tick()}
            clock = [100.0]

            def wait(seconds, reason):
                events.append(('wait', seconds, reason))
                clock[0] += seconds
            window.wait.side_effect = wait

            def launch(log, fresh_since):
                perf.preflight(window, {'attempt': log.stem}, fresh_since)
                events.append(('launch', log.parent.name, log.stem))
                if log.parent == destination and log.stem.endswith('-2'):
                    raise perf.Interrupted('focus')
                return log.stem

            with patch.object(perf.time, 'monotonic', side_effect=lambda: clock[0]), \
                    patch.object(perf, 'launch_snapshot', return_value=state), \
                    patch.object(perf.subprocess, 'Popen') as commands:
                self.assertEqual(perf.run_pair(launch, destination, 'tree', window), 'tree-2')
                commands.assert_not_called()
            self.assertEqual(events, [('launch', 'capture', 'tree-1'), ('launch', 'capture', 'tree-2'),
                                      ('wait', 45, 'idle'),
                                      ('launch', 'capture-i1', 'tree-1'), ('launch', 'capture-i1', 'tree-2')])

    def test_budget_refuses_a_unit_that_does_not_fit(self):
        import tempfile
        from unittest.mock import patch

        with tempfile.TemporaryDirectory() as root, patch.object(perf, 'ROOT', Path(root)), \
                patch.object(perf.time, 'monotonic', return_value=100):
            with perf.Window('window', 15) as window:
                window.open()
                window.record('complete', kind='trace', seconds=400)
            with perf.Window('window', 15) as window, patch.object(perf.time, 'monotonic', return_value=401):
                with self.assertRaisesRegex(perf.NotRun, r'NOT RUN \(budget\).*600 s'):
                    window.check_unit('trace')

    def test_diagnostic_mode_writes_no_comparator_table(self):
        import json
        import os
        import sys
        import tempfile
        from unittest.mock import patch

        with tempfile.TemporaryDirectory() as root:
            base = Path(root)
            helper = base / 'perf-window-state'
            helper.write_bytes(b'monitor binary')
            helper.with_name('perf-window-state-smoke.json').write_text(
                json.dumps({'monitor_sha256': perf.binary_digest(helper)}))
            (base / 'fixtures/ts-sample').mkdir(parents=True)
            display = display_snapshot('Display', 5, '1440 x 900 @ 100Hz')

            large = base / 'fixtures/large/TypeScript'
            large.mkdir(parents=True)

            def command(*args):
                if args[0].endswith('system_profiler'):
                    return display
                return perf.PIN if args[-1] == 'HEAD' else ''

            with patch.dict(os.environ, TEMPEST_PERF_BINARY='/bin/sh', clear=True), \
                    patch.object(sys, 'argv', ['perf.py', '--diagnostic', 'audit', 'perf-tree']), \
                    patch.object(perf, 'ROOT', base), patch.object(perf, 'LARGE', large), \
                    patch.object(perf, 'command', side_effect=command), \
                    patch.object(perf, 'ensure_monitor', return_value=helper), \
                    patch.object(perf, 'run', return_value={'sample': 1}) as launch, \
                    patch.object(perf, 'compare') as compare:
                self.assertEqual(perf.main(), 0)
                compare.assert_not_called()
                self.assertEqual(launch.call_count, 2)
                self.assertTrue(all(call.kwargs['diagnostic'].diagnostic for call in launch.call_args_list))
            self.assertFalse((base / 'target/perf/audit.txt').exists())
            record = json.loads((base / 'target/perf/audit.diagnostic.json').read_text())
            self.assertEqual(record['record'], {'sample': 1})
            self.assertEqual(record['scenario'], 'perf-tree')


class LanguageProcessTests(unittest.TestCase):
    def test_perf_lsp_process_limit_covers_its_phase_budgets_and_overhead(self):
        import re

        driver = (perf.ROOT / 'crates/tempest/src/perf_driver.rs').read_text()
        phases = dict((name, int(seconds)) for name, seconds in re.findall(
            r'Self::\w+ => \("([a-z/-]+)", (\d+)\)', driver))
        self.assertEqual(len(phases), 7)
        self.assertEqual(phases, perf.LANGUAGE_PHASE_BUDGETS)
        self.assertEqual(perf.process_limit('perf-lsp'), sum(phases.values()) + 15)

    def test_readiness_requires_driver_and_trace_evidence(self):
        import json
        import tempfile

        marker = 'tempest-perf-language-readiness settled=false progress_seen=true progress_end=false\n'
        with tempfile.TemporaryDirectory() as root:
            trace = Path(root) / 'wire.jsonl'

            def write(*kinds):
                rows = [{'direction': 'Received', 'message': {'method': '$/progress',
                         'params': {'token': 1, 'value': {'kind': kind}}}} for kind in kinds]
                trace.write_text(''.join(json.dumps(row) + '\n' for row in rows))

            write('begin')
            self.assertTrue(perf.language_readiness_delayed(marker, trace))
            self.assertFalse(perf.language_readiness_delayed('NOT RUN: symbols missing', trace))
            self.assertFalse(perf.language_readiness_delayed(marker + 'panicked at ...', trace))
            write('begin', 'end')
            self.assertFalse(perf.language_readiness_delayed(marker, trace))

    def test_language_process_overhead_excludes_the_phase_span(self):
        stderr = ('tempest-perf-language-phase readiness/adoption begin at_ms=200.000000\n'
                  'tempest-perf-language-phase hover end at_ms=10000.000000\n')
        self.assertEqual(perf.language_process_overhead(stderr, 10210), 410)
        self.assertIsNone(perf.language_process_overhead('', 10210))


class PauseTests(unittest.TestCase):
    def test_pause_samples_are_paired_with_their_mark(self):
        mark = {'name': 'source-tabs', 'resident_mb': 110.5}
        pause = {'point': 'source-tabs', 'pid': 42, 'rss_mb': 110.5, 'at_ns': 100,
                 'rss_samples': [(200, 111.0), (300, 115.0)],
                 'tools': [{'name': 'vmmap', 'start_ns': 195, 'end_ns': 290}]}
        actual, = perf.pair_pause_samples([pause], {'memory': [mark]}, 42)
        tool, = actual['tools']
        self.assertEqual(tool['start_rss_drift_mb'], 0.5)
        self.assertEqual(tool['end_rss_drift_mb'], 4.5)
        for pid, candidate in [(7, mark), (42, {**mark, 'name': 'closed-tabs'}),
                               (42, {**mark, 'resident_mb': 109.5})]:
            with self.assertRaisesRegex(RuntimeError, 'same-process Mach RSS mark'):
                perf.pair_pause_samples([pause], {'memory': [candidate]}, pid)


class FoldTests(unittest.TestCase):
    def record(self):
        return {
            'scroll_samples': [9999] * 300, 'keystroke_samples': [9999] * 100,
            'fold': {'complete': True, 'initial_fold_count': 10359, 'final_fold_count': 10359,
                     'typing_work': {'map_builds': 0, 'edit_visits': 2200},
                     'scroll_ms': list(range(300, 0, -1)),
                     'keystroke_ms': list(range(100, 0, -1))},
        }

    def test_fold_scroll_p95_uses_fold_samples(self):
        self.assertEqual(perf.fold_readings(self.record())['fold_scroll_frame_p95'], 285)

    def test_fold_keystroke_p95_uses_fold_samples(self):
        self.assertEqual(perf.fold_readings(self.record())['fold_keystroke_p95'], 95)

    def test_fold_phase_with_too_few_valid_samples_is_invalid(self):
        for field, minimum in [('scroll_ms', 300), ('keystroke_ms', 100)]:
            with self.subTest(field=field):
                record = self.record()
                record['fold'][field].pop()
                with self.assertRaisesRegex(RuntimeError, f'at least {minimum} valid submissions'):
                    perf.fold_readings(record)

    def test_fold_readings_are_informational_and_never_gate(self):
        limits = {name: (float(value), unit) for name, value, unit in
                  (line.split() for line in Path(__file__).with_name('perf-targets.txt').read_text().splitlines())}
        rows, missed = perf.compare(limits, perf.fold_readings(self.record()))
        self.assertFalse(missed, rows)
        self.assertEqual([row for row in rows if row.startswith('fold_')], [
            'fold_scroll_frame_p95 | informational | 285.000 ms | informational; above report threshold 10 ms',
            'fold_keystroke_p95 | informational | 95.000 ms | informational; above report threshold 10 ms',
        ])

    def test_missing_fold_readings_read_not_measured(self):
        rows, missed = perf.compare({}, perf.fold_readings(None))
        self.assertFalse(missed)
        self.assertEqual(rows, [
            'fold_scroll_frame_p95 | informational | n/a | NOT MEASURED',
            'fold_keystroke_p95 | informational | n/a | NOT MEASURED',
        ])

    def test_fold_display_guard_requires_the_pinned_main_display(self):
        perf.require_fold_display({'name': 'DELL P2425H', 'hz': 100})
        for name, hz in [('DELL P2425H', 60), ('GIGABYTE G24F', 100), ('DELL P2425H', None)]:
            with self.subTest(name=name, hz=hz), self.assertRaisesRegex(perf.NotRun, r'NOT RUN \(display\)'):
                perf.require_fold_display({'name': name, 'hz': hz})

    def test_fold_record_requires_completion_and_stable_map(self):
        for field, value in [('complete', False), ('final_fold_count', 1000),
                             ('typing_work', {'map_builds': 1, 'edit_visits': 2200})]:
            with self.subTest(field=field):
                record = self.record()
                record['fold'][field] = value
                with self.assertRaises(RuntimeError):
                    perf.fold_readings(record)


class GitTests(unittest.TestCase):
    def record(self):
        return {'keystroke_samples': [9999] * 100, 'git': {
            'complete': True, 'initial_marker_count': 1001, 'final_marker_count': 1000,
            'diff_open_ms': 120, 'diff_hunk_count': 1000,
            'diff_split_rows': 50000, 'diff_unified_rows': 51000,
            'diff_split_scroll_ms': list(range(1, 301)),
            'diff_unified_scroll_ms': [8] * 300,
            'merge_chunk_count': 200, 'merge_scroll_ms': list(range(1, 301)),
            'keystroke_ms': list(range(100, 0, -1)), 'recompute_ms': [4, 15, 9],
        }}

    def test_marker_keystroke_p95_uses_git_samples(self):
        values = perf.git_readings(self.record())
        self.assertEqual(values['marker_keystroke_p95'], 95)
        self.assertEqual(values['marker_recompute_ms'], 15)

    def test_diff_rows_use_git_samples(self):
        values = perf.git_readings(self.record())
        self.assertEqual(values['diff_open_ms'], 120)
        self.assertEqual(values['diff_scroll_frame_p95'], 285)
        self.assertEqual(values['diff_unified_scroll_frame_p95'], 8)
        for field in ('diff_split_scroll_ms', 'diff_unified_scroll_ms'):
            with self.subTest(field=field):
                record = self.record()
                record['git'][field].pop()
                with self.assertRaisesRegex(RuntimeError, 'at least 300 valid samples'):
                    perf.git_readings(record)

    def test_diff_workload_with_too_few_hunks_is_invalid(self):
        for field, count in [('diff_hunk_count', 999),
                             ('diff_split_rows', 49999), ('diff_unified_rows', 49999)]:
            with self.subTest(field=field):
                record = self.record()
                record['git'][field] = count
                with self.assertRaisesRegex(RuntimeError, field):
                    perf.git_readings(record)

    def test_merge_p95_requires_conflicts_and_submitted_scroll_frames(self):
        self.assertEqual(perf.git_readings(self.record())['merge_scroll_frame_p95'], 285)
        for field, value in [('merge_chunk_count', 199), ('merge_scroll_ms', [4] * 299),
                             ('merge_scroll_ms', [4] * 299 + [float('nan')])]:
            with self.subTest(field=field):
                record = self.record()
                record['git'][field] = value
                with self.assertRaisesRegex(RuntimeError, 'merge_'):
                    perf.git_readings(record)

    def test_git_workload_with_too_few_markers_is_invalid(self):
        for field in ['initial_marker_count', 'final_marker_count']:
            with self.subTest(field=field):
                record = self.record()
                record['git'][field] = 999
                with self.assertRaisesRegex(RuntimeError, 'at least 1000 markers'):
                    perf.git_readings(record)

    def test_git_workload_requires_completed_keystrokes_and_finite_recompute_samples(self):
        for field, value, message in [
            ('complete', False, 'completed workload'),
            ('keystroke_ms', [1] * 99, '100 valid samples'),
            ('recompute_ms', [], '1 valid samples'),
            ('recompute_ms', [float('inf')], 'invalid timings'),
        ]:
            with self.subTest(field=field, value=value):
                record = self.record()
                record['git'][field] = value
                with self.assertRaisesRegex(RuntimeError, message):
                    perf.git_readings(record)

    def test_git_readings_are_informational_and_never_gate(self):
        rows, missed = perf.compare({}, perf.git_readings(self.record()))
        self.assertFalse(missed)
        self.assertIn('marker_keystroke_p95 | informational | 95.000 ms | informational; above report threshold 10 ms', rows)
        self.assertIn('marker_recompute_ms | informational | 15.000 ms | informational', rows)

    def test_missing_git_readings_read_not_measured(self):
        rows, missed = perf.compare({}, perf.git_readings(None))
        self.assertFalse(missed)
        self.assertEqual(rows, [
            f'{name} | informational | n/a | NOT MEASURED'
            for name in ('marker_keystroke_p95', 'marker_recompute_ms', 'diff_open_ms',
                         'diff_scroll_frame_p95', 'diff_unified_scroll_frame_p95',
                         'merge_scroll_frame_p95')
        ])



class SearchTests(unittest.TestCase):
    def record(self):
        return {'scroll_samples': [9999] * 50, 'search': {
            'complete': True,
            'tree_rows': 5000,
            'tree_files': 300,
            'first_result_ms': 305,
            'search_ms': 953,
            'scroll_ms': list(range(1, 51)),
            'expand_all_ms': [8, 12],
            'collapse_all_ms': [6, 5],
        }}

    def test_find_tree_rows_use_search_samples(self):
        self.assertEqual(perf.search_readings(self.record()), {
            'find_tree_first_result_ms': 305,
            'find_tree_search_ms': 953,
            'find_tree_scroll_frame_p95': 48,
            'find_tree_expand_all_ms': 12,
            'find_tree_collapse_all_ms': 6,
        })

    def test_find_tree_with_too_few_rows_is_invalid(self):
        for field, value in [('tree_rows', 4999), ('tree_files', 299),
                             ('complete', False), ('scroll_ms', [1] * 49),
                             ('expand_all_ms', []), ('first_result_ms', float('nan'))]:
            with self.subTest(field=field):
                record = self.record()
                record['search'][field] = value
                with self.assertRaisesRegex(RuntimeError, 'perf-find-tree'):
                    perf.search_readings(record)

    def test_search_readings_are_informational_and_never_gate(self):
        values = perf.search_readings(self.record())
        values['find_tree_first_result_ms'] = 999
        values['find_tree_collapse_all_ms'] = 999
        rows, missed = perf.compare({}, values)
        self.assertFalse(missed)
        self.assertIn('find_tree_first_result_ms | informational | 999.000 ms | '
                      'informational; above report threshold 500 ms', rows)
        self.assertIn('find_tree_collapse_all_ms | informational | 999.000 ms | '
                      'informational; above report threshold 16 ms', rows)

    def test_missing_search_readings_read_not_measured(self):
        rows, missed = perf.compare({}, perf.search_readings(None))
        self.assertFalse(missed)
        self.assertEqual(rows, [
            f'{name} | informational | n/a | NOT MEASURED'
            for name in perf.SEARCH_INFORMATIONAL_ROWS
        ])


    def test_replace_preview_p95_uses_search_samples(self):
        record = self.record()
        record['search']['replace_preview_ms'] = list(reversed(range(501, 521)))
        values = perf.replace_preview_readings(record)
        self.assertEqual(values, {'replace_preview_keystroke_p95': 519})
        rows, missed = perf.compare({}, values)
        self.assertFalse(missed)
        self.assertIn('replace_preview_keystroke_p95 | informational | 519.000 ms | '
                      'informational; above report threshold 500 ms', rows)

    def test_replace_preview_with_too_few_samples_is_invalid(self):
        for field, value in [('replace_preview_ms', [1] * 19),
                             ('replace_preview_ms', [1] * 19 + [float('inf')]),
                             ('tree_rows', 4999), ('complete', False)]:
            with self.subTest(field=field, value=value):
                record = self.record()
                record['search']['replace_preview_ms'] = [1] * 20
                record['search'][field] = value
                with self.assertRaisesRegex(RuntimeError, 'perf-replace-preview'):
                    perf.replace_preview_readings(record)

    def test_usages_rows_use_search_samples(self):
        values = perf.usages_readings({'search': {
            'complete': True, 'usage_count': 174,
            'usages_response_ms': 600, 'usages_classify_ms': 120,
        }})
        self.assertEqual(values, {'usages_response_ms': 600, 'usages_tree_ms': 120})
        rows, missed = perf.compare({}, values)
        self.assertFalse(missed)
        self.assertIn('usages_response_ms | informational | 600.000 ms | '
                      'informational; above report threshold 500 ms', rows)
        self.assertIn('usages_tree_ms | informational | 120.000 ms | '
                      'informational; above report threshold 100 ms', rows)

    def test_usages_with_too_few_results_or_invalid_timings_is_invalid(self):
        for field, value in [('usage_count', 99), ('usage_count', True),
                             ('complete', False), ('usages_response_ms', -1),
                             ('usages_classify_ms', float('nan'))]:
            with self.subTest(field=field):
                search = {'complete': True, 'usage_count': 174,
                          'usages_response_ms': 1, 'usages_classify_ms': 2}
                search[field] = value
                with self.assertRaisesRegex(RuntimeError, 'perf-usages'):
                    perf.usages_readings({'search': search})

    def test_a_usages_timeout_reports_not_measured(self):
        for reason in ['warm-up hover timed out', 'references request timed out']:
            with self.subTest(reason=reason):
                values = perf.usages_readings({'search': {
                    'complete': False, 'usage_count': 0, 'usages_timeout': reason,
                }})
                rows, missed = perf.compare({}, values)
                self.assertFalse(missed)
                self.assertEqual(rows, [
                    f'usages_response_ms | informational | n/a | NOT MEASURED ({reason})',
                    f'usages_tree_ms | informational | n/a | NOT MEASURED ({reason})',
                ])

    def test_search_everywhere_rows_use_search_samples(self):
        values = perf.search_everywhere_readings({'search': {
            'complete': True, 'everywhere_index_files': 700,
            'everywhere_open_ms': 105, 'everywhere_files_ms': list(reversed(range(1, 21))),
            'everywhere_all_ms': [8] * 18,
            'everywhere_files_results_ms': list(range(141, 161)),
            'everywhere_all_results_ms': list(range(301, 321)),
        }})
        self.assertEqual(values, {
            'search_everywhere_open_ms': 105,
            'search_everywhere_files_keystroke_p95': 19,
            'search_everywhere_all_keystroke_p95': 8,
            'search_everywhere_files_results_p95': 159,
            'search_everywhere_all_results_p95': 319,
        })
        rows, missed = perf.compare({}, values)
        self.assertFalse(missed)
        self.assertIn('search_everywhere_open_ms | informational | 105.000 ms | '
                      'informational; above report threshold 100 ms', rows)
        self.assertIn('search_everywhere_files_keystroke_p95 | informational | 19.000 ms | '
                      'informational; above report threshold 16 ms', rows)
        self.assertIn('search_everywhere_files_results_p95 | informational | 159.000 ms | '
                      'informational; above report threshold 16 ms', rows)
        self.assertIn('search_everywhere_all_results_p95 | informational | 319.000 ms | '
                      'informational; above report threshold 16 ms', rows)

    def test_search_everywhere_with_too_few_samples_is_invalid(self):
        for field, value in [('everywhere_files_ms', [2] * 17),
                             ('everywhere_all_ms', [2] * 17),
                             ('everywhere_files_results_ms', [2] * 17),
                             ('everywhere_all_results_ms', [2] * 17),
                             ('everywhere_files_ms', [2] * 17 + [float('inf')]),
                             ('everywhere_open_ms', -1),
                             ('everywhere_index_files', 0),
                             ('everywhere_index_files', True),
                             ('complete', False)]:
            with self.subTest(field=field):
                search = {
                    'complete': True, 'everywhere_index_files': 700,
                    'everywhere_open_ms': 10, 'everywhere_files_ms': [3] * 18,
                    'everywhere_all_ms': [50] * 18,
                    'everywhere_files_results_ms': [50] * 18,
                    'everywhere_all_results_ms': [300] * 18,
                }
                search[field] = value
                with self.assertRaisesRegex(RuntimeError, 'perf-search-everywhere'):
                    perf.search_everywhere_readings({'search': search})

class DebugVarsTests(unittest.TestCase):
    def record(self):
        return {'scroll_samples': [9999] * 300, 'debug_vars': {
            'complete': True, 'row_count': 5000,
            'scroll_ms': list(range(300, 0, -1)),
            'expand_ms': list(range(20, 0, -1)),
        }}

    def test_debug_vars_is_an_explicit_scenario(self):
        import sys
        from unittest.mock import patch

        with patch.object(sys, 'argv', ['perf.py', 'debug-vars', 'perf-debug-vars']):
            self.assertEqual(perf.arguments().scenarios, ['perf-debug-vars'])
        self.assertNotIn('perf-debug-vars', perf.SCENARIOS)

    def test_scroll_p95_uses_debug_vars_samples(self):
        self.assertEqual(perf.debug_vars_readings(self.record())['debug_vars_scroll_frame_p95'], 285)

    def test_expand_p95_uses_expand_samples(self):
        self.assertEqual(perf.debug_vars_readings(self.record())['debug_vars_expand_p95'], 19)

    def test_too_few_rows_or_samples_is_invalid(self):
        for field, value, message in [
                ('row_count', 4999, 'at least 5000 rows'),
                ('row_count', 5000.0, 'at least 5000 rows'),
                ('scroll_ms', [1] * 299, 'at least 300 valid samples'),
                ('expand_ms', [1] * 19, 'at least 20 valid samples'),
                ('complete', False, 'completed workload record')]:
            with self.subTest(field=field, value=value):
                record = self.record()
                record['debug_vars'][field] = value
                with self.assertRaisesRegex(RuntimeError, message):
                    perf.debug_vars_readings(record)

    def test_non_finite_samples_are_invalid(self):
        for field in ('scroll_ms', 'expand_ms'):
            for value in (float('nan'), float('inf'), -1, True, '1'):
                with self.subTest(field=field, value=value):
                    record = self.record()
                    record['debug_vars'][field][-1] = value
                    with self.assertRaisesRegex(RuntimeError, 'invalid timings'):
                        perf.debug_vars_readings(record)

    def test_debug_vars_readings_are_informational_and_never_gate(self):
        limits = {name: (float(value), unit) for name, value, unit in
                  (line.split() for line in Path(__file__).with_name('perf-targets.txt').read_text().splitlines())}
        rows, missed = perf.compare(limits, perf.debug_vars_readings(self.record()))
        self.assertFalse(missed, rows)
        self.assertEqual([row for row in rows if row.startswith('debug_vars_')], [
            'debug_vars_scroll_frame_p95 | informational | 285.000 ms | informational; above report threshold 10 ms',
            'debug_vars_expand_p95 | informational | 19.000 ms | informational; above report threshold 16 ms',
        ])

    def test_missing_readings_read_not_measured(self):
        rows, missed = perf.compare({}, perf.debug_vars_readings(None))
        self.assertFalse(missed)
        self.assertEqual(rows, [
            'debug_vars_scroll_frame_p95 | informational | n/a | NOT MEASURED',
            'debug_vars_expand_p95 | informational | n/a | NOT MEASURED',
        ])

    def test_run_set_reports_debug_vars_alongside_tree(self):
        import tempfile
        from types import SimpleNamespace
        from unittest.mock import patch

        with tempfile.TemporaryDirectory() as root:
            base = Path(root)
            (base / 'fixtures/ts-sample').mkdir(parents=True)
            large = base / 'fixtures/large/TypeScript'
            large.mkdir(parents=True)
            (base / 'scripts').mkdir()
            (base / 'scripts/perf-targets.txt').write_text('scroll_frame_p95 10 ms\n')
            display = display_snapshot('Display', 5, '1440 x 900 @ 100Hz')

            def commands(*args):
                if args[0].endswith('system_profiler'):
                    return display
                return perf.PIN if args[-1] == 'HEAD' else ''

            tree = {'listings': [{'path': '/tests/baselines/reference', 'entries': 10000,
                                  'visible': 2, 'requested': 1}],
                    'scroll_samples': [3] * 300, 'scroll_ticks': 300, 'scroll_ticks_missed': 0,
                    'input_samples': [1]}

            def run(scenario, *args, **kwargs):
                return tree if scenario == 'perf-tree' else self.record()

            with patch.object(perf, 'ROOT', base), patch.object(perf, 'LARGE', large), \
                    patch.object(perf, 'command', side_effect=commands), patch.object(perf, 'run', side_effect=run), \
                    perf.Window('debug-vars', 1) as window:
                table, missed = perf.run_set(
                    base, ['perf-tree', 'perf-debug-vars'], {'binary': '/frozen/tempest', 'sha256': '1234'},
                    window, SimpleNamespace(snippet_only=False, diagnostic=False, guard_smoke=False))
            self.assertFalse(missed)
            self.assertIn('scroll_frame_p95 | 10 ms | 3.000 ms | met', table)
            self.assertIn('debug_vars_scroll_frame_p95 | informational | 285.000 ms', table)
            self.assertIn('debug_vars_expand_p95 | informational | 19.000 ms', table)


class TestTreeTests(unittest.TestCase):
    def record(self):
        return {'scroll_samples': [9999] * 300, 'test_tree': {
            'complete': True, 'file_count': 200, 'test_count': 5000,
            'scroll_ms': list(range(300, 0, -1)),
            'apply_ms': list(range(50, 0, -1)),
        }}

    def test_test_tree_is_an_explicit_scenario(self):
        import sys
        from unittest.mock import patch

        with patch.object(sys, 'argv', ['perf.py', 'test-tree', 'perf-test-tree']):
            self.assertEqual(perf.arguments().scenarios, ['perf-test-tree'])
        self.assertNotIn('perf-test-tree', perf.SCENARIOS)

    def test_p95_uses_each_submitted_workload_sample_set(self):
        self.assertEqual(perf.test_tree_readings(self.record()), {
            'test_tree_scroll_frame_p95': 285, 'test_tree_apply_p95': 48,
        })

    def test_incomplete_workloads_and_undersized_sample_sets_are_invalid(self):
        for field, value, message in [
                ('test_count', 4999, 'at least 5000 tests'),
                ('test_count', 5000.0, 'at least 5000 tests'),
                ('file_count', 199, 'at least 200 files'),
                ('file_count', 200.0, 'at least 200 files'),
                ('scroll_ms', [1] * 299, 'at least 300 valid samples'),
                ('apply_ms', [1] * 49, 'at least 50 valid samples'),
                ('complete', False, 'completed workload record')]:
            with self.subTest(field=field, value=value):
                record = self.record()
                record['test_tree'][field] = value
                with self.assertRaisesRegex(RuntimeError, message):
                    perf.test_tree_readings(record)

    def test_non_finite_samples_are_invalid(self):
        for field in ('scroll_ms', 'apply_ms'):
            for value in (float('nan'), float('inf'), -1, True, '1'):
                with self.subTest(field=field, value=value):
                    record = self.record()
                    record['test_tree'][field][-1] = value
                    with self.assertRaisesRegex(RuntimeError, 'invalid timings'):
                        perf.test_tree_readings(record)

    def test_readings_are_informational_and_never_gate(self):
        limits = {name: (float(value), unit) for name, value, unit in
                  (line.split() for line in Path(__file__).with_name('perf-targets.txt').read_text().splitlines())}
        rows, missed = perf.compare(limits, perf.test_tree_readings(self.record()))
        self.assertFalse(missed, rows)
        self.assertEqual([row for row in rows if row.startswith('test_tree_')], [
            'test_tree_scroll_frame_p95 | informational | 285.000 ms | informational; above report threshold 10 ms',
            'test_tree_apply_p95 | informational | 48.000 ms | informational',
        ])

    def test_missing_readings_read_not_measured(self):
        rows, missed = perf.compare({}, perf.test_tree_readings(None))
        self.assertFalse(missed)
        self.assertEqual(rows, [
            'test_tree_scroll_frame_p95 | informational | n/a | NOT MEASURED',
            'test_tree_apply_p95 | informational | n/a | NOT MEASURED',
        ])

    def test_run_set_preserves_project_tree_readings(self):
        import tempfile
        from types import SimpleNamespace
        from unittest.mock import patch

        with tempfile.TemporaryDirectory() as root:
            base = Path(root)
            (base / 'fixtures/ts-sample').mkdir(parents=True)
            large = base / 'fixtures/large/TypeScript'
            large.mkdir(parents=True)
            (base / 'scripts').mkdir()
            (base / 'scripts/perf-targets.txt').write_text('scroll_frame_p95 10 ms\n')
            display = display_snapshot('Display', 5, '1440 x 900 @ 100Hz')
            tree = {'listings': [{'path': '/tests/baselines/reference', 'entries': 10000,
                                  'visible': 2, 'requested': 1}],
                    'scroll_samples': [3] * 300, 'scroll_ticks': 300, 'scroll_ticks_missed': 0,
                    'input_samples': [1]}
            records = {'perf-tree': tree, 'perf-test-tree': self.record()}

            def commands(*args):
                if args[0].endswith('system_profiler'):
                    return display
                return perf.PIN if args[-1] == 'HEAD' else ''

            def run(scenario, *args, **kwargs):
                return records[scenario]

            with patch.object(perf, 'ROOT', base), patch.object(perf, 'LARGE', large), \
                    patch.object(perf, 'command', side_effect=commands), patch.object(perf, 'run', side_effect=run), \
                    perf.Window('test-tree', 1) as window:
                table, missed = perf.run_set(
                    base, ['perf-tree', 'perf-test-tree'], {'binary': '/frozen/tempest', 'sha256': '1234'},
                    window, SimpleNamespace(snippet_only=False, diagnostic=False, guard_smoke=False))
            self.assertFalse(missed)
            self.assertIn('scroll_frame_p95 | 10 ms | 3.000 ms | met', table)
            self.assertIn('test_tree_scroll_frame_p95 | informational | 285.000 ms', table)
            self.assertIn('test_tree_apply_p95 | informational | 48.000 ms', table)


class SnippetTests(unittest.TestCase):
    def test_snippet_readings_are_informational(self):
        record = {'snippet': {'seed': 'setCachedType', 'participant_count': 100,
                             'stop_count': 3, 'stop': 1, 'session_live': True,
                             'keystroke_ms': list(range(1, 101)), 'submissions_ms': list(range(100)),
                             'accept_ms': 17, 'tab_ms': 16}}
        values = perf.snippet_readings(record)
        self.assertEqual(values['snippet_keystroke_p95'], 95)
        rows, missed = perf.compare({}, {}, (values, None))
        self.assertFalse(missed)
        self.assertEqual(len(rows), 3)
        self.assertEqual(sum('above report threshold' in row for row in rows), 2)
        self.assertEqual(perf.process_limit('perf-completion', snippet=True), 120)

    def test_a_failed_snippet_invocation_leaves_the_gated_rows(self):
        import json
        import tempfile
        from types import SimpleNamespace
        from unittest.mock import patch

        with tempfile.TemporaryDirectory() as root:
            base = Path(root)
            destination = base / 'target/perf/isolated'
            destination.mkdir(parents=True)
            (base / 'fixtures/ts-sample').mkdir(parents=True)
            large = base / 'fixtures/large/TypeScript'
            large.mkdir(parents=True)
            (base / 'scripts').mkdir()
            (base / 'scripts/perf-targets.txt').write_text(
                'completion_keystroke_p95 10 ms\ncompletion_filter_p95 50 ms\n')
            display = display_snapshot('Test Display', 5, '1440 x 900 @ 100Hz')

            def commands(*args):
                if args[0].endswith('system_profiler'):
                    return display
                return perf.PIN if args[-1] == 'HEAD' else ''

            def run(*args, snippet=False, **kwargs):
                if snippet:
                    raise RuntimeError('no snippet session')
                return ComparatorTests().completion_record()

            with patch.object(perf, 'ROOT', base), patch.object(perf, 'LARGE', large), \
                    patch.object(perf, 'command', side_effect=commands), patch.object(perf, 'run', side_effect=run):
                with perf.Window('test', 15) as window:
                    table, missed = perf.run_set(destination, ['perf-completion'],
                                                {'binary': '/frozen/tempest', 'sha256': '1234'},
                                               window, SimpleNamespace(snippet_only=False, diagnostic=False,
                                                                       guard_smoke=False))
            self.assertFalse(missed)
            self.assertIn('completion_keystroke_p95 | 10 ms | 2.000 ms | met', table)
            self.assertIn('completion_filter_p95 | 50 ms | 3.000 ms | met', table)
            self.assertIn('snippet_keystroke_p95 | informational | n/a | FAILED (no snippet session)', table)
            evidence = json.loads(destination.with_suffix('.snippet.json').read_text())
            self.assertEqual(evidence['status'], 'FAILED (no snippet session)')

    def test_missing_snippet_readings_read_not_measured(self):
        rows, missed = perf.compare({}, {}, (perf.snippet_readings(None), None))
        self.assertFalse(missed)
        self.assertTrue(all(row.endswith('n/a | NOT MEASURED') for row in rows), rows)
        self.assertEqual(len(rows), 3)


def check_foreground_trace(ticks, target_pid, next_pid=None):
    active = False
    for tick in ticks:
        if tick['target_pid'] != target_pid:
            raise AssertionError(f'wrong watched process, expected PID {target_pid}')
        foreground = tick['frontmost_pid']
        active |= foreground == target_pid and tick['onscreen']
        if active and next_pid is not None and foreground == next_pid:
            return
    if not active:
        raise AssertionError(f'Tempest PID {target_pid} never appeared as frontmost and onscreen')
    if next_pid is not None:
        raise AssertionError(f'foreground never changed from Tempest to PID {next_pid}')


class ForegroundTraceTests(unittest.TestCase):
    def test_foreground_trace_rejects_a_stale_pid(self):
        stale = {'target_pid': 42, 'frontmost_pid': 7, 'onscreen': True}
        active = {**stale, 'frontmost_pid': 42}
        departed = {**stale, 'frontmost_pid': 11}
        with self.assertRaisesRegex(AssertionError, 'never appeared as frontmost'):
            check_foreground_trace([stale, stale], 42)
        with self.assertRaisesRegex(AssertionError, 'foreground never changed'):
            check_foreground_trace([stale, active, active], 42, 11)
        check_foreground_trace([stale, active, departed], 42, 11)


class RefactorReadingsTests(unittest.TestCase):
    def record(self):
        return {'refactor': {
            'complete': True, 'action_count': 5_000, 'preview_edit_count': 10_000,
            'preview_file_count': 500, 'code_action_open_ms': 110,
            'code_action_filter_ms': list(range(100, 0, -1)),
            'code_action_scroll_ms': list(range(300, 0, -1)),
            'refactor_preview_open_ms': 510,
            'refactor_preview_scroll_ms': list(range(600, 0, -2)),
        }}

    def test_complete_refactor_record_reports_all_five_informational_rows(self):
        values = perf.refactor_readings(self.record())
        rows, missed = perf.compare({}, values)
        self.assertFalse(missed)
        self.assertEqual(rows, [
            'code_action_open_ms | informational | 110.000 ms | informational; above report threshold 100 ms',
            'code_action_filter_keystroke_p95 | informational | 95.000 ms | informational; above report threshold 10 ms',
            'code_action_scroll_frame_p95 | informational | 285.000 ms | informational; above report threshold 10 ms',
            'refactor_preview_open_ms | informational | 510.000 ms | informational; above report threshold 500 ms',
            'refactor_preview_scroll_frame_p95 | informational | 570.000 ms | informational; above report threshold 10 ms',
        ])

    def test_no_refactor_run_reports_all_five_rows_as_not_measured(self):
        rows, missed = perf.compare({}, perf.refactor_readings(None))
        self.assertFalse(missed)
        self.assertEqual(rows, [
            f'{name} | informational | n/a | NOT MEASURED'
            for name in ('code_action_open_ms', 'code_action_filter_keystroke_p95',
                         'code_action_scroll_frame_p95', 'refactor_preview_open_ms',
                         'refactor_preview_scroll_frame_p95')
        ])

    def test_missing_or_incomplete_workload_record_is_rejected(self):
        for record in ({}, {'refactor': None}, {'refactor': {'complete': False}}):
            with self.subTest(record=record):
                with self.assertRaisesRegex(RuntimeError, 'completed workload record'):
                    perf.refactor_readings(record)

    def test_insufficient_workload_rows_or_files_are_rejected(self):
        for field in ('action_count', 'preview_edit_count', 'preview_file_count'):
            with self.subTest(field=field):
                record = self.record()
                record['refactor'][field] -= 1
                with self.assertRaisesRegex(RuntimeError, field):
                    perf.refactor_readings(record)

    def test_each_sample_series_rejects_too_few_or_invalid_timings(self):
        for field in ('code_action_filter_ms', 'code_action_scroll_ms', 'refactor_preview_scroll_ms'):
            for update in (lambda samples: samples.pop(), lambda samples: samples.__setitem__(0, float('nan'))):
                with self.subTest(field=field, update=update):
                    record = self.record()
                    update(record['refactor'][field])
                    with self.assertRaisesRegex(RuntimeError, 'valid samples'):
                        perf.refactor_readings(record)

    def test_open_timings_must_be_present_and_nonnegative(self):
        for field in ('code_action_open_ms', 'refactor_preview_open_ms'):
            for invalid in (None, -1, True, float('inf')):
                with self.subTest(field=field, invalid=invalid):
                    record = self.record()
                    record['refactor'][field] = invalid
                    with self.assertRaisesRegex(RuntimeError, 'invalid timing'):
                        perf.refactor_readings(record)


class ProblemsTreeTests(unittest.TestCase):
    def record(self):
        return {'problems_tree': {'complete': True, 'file_count': 200, 'problem_count': 10_000,
                                  'scroll_ms': list(range(1, 301)), 'update_ms': 42}}

    def test_perf_problems_tree_requires_a_completed_workload_record(self):
        with self.assertRaisesRegex(RuntimeError, 'completed workload record'):
            perf.problems_tree_readings({})
        for field, value, message in [
                ('complete', False, 'completed workload record'),
                ('file_count', 199, 'file_count to be 200'),
                ('problem_count', 9999, 'problem_count to be 10000'),
                ('scroll_ms', [1] * 299, 'at least 300 submitted pages'),
                ('scroll_ms', [1] * 299 + [float('inf')], 'invalid timings'),
                ('update_ms', None, 'invalid timings'),
                ('update_ms', True, 'invalid timings')]:
            with self.subTest(field=field, value=value):
                record = self.record()
                record['problems_tree'][field] = value
                with self.assertRaisesRegex(RuntimeError, message):
                    perf.problems_tree_readings(record)

    def test_perf_problems_tree_is_informational(self):
        import sys
        from unittest.mock import patch

        with patch.object(sys, 'argv', ['perf.py', 'problems', 'perf-problems-tree']):
            self.assertEqual(perf.arguments().scenarios, ['perf-problems-tree'])
        self.assertNotIn('perf-problems-tree', perf.SCENARIOS)
        limits = {name: (float(value), unit) for name, value, unit in
                  (line.split() for line in Path(__file__).with_name('perf-targets.txt').read_text().splitlines())}
        values = perf.problems_tree_readings(self.record())
        self.assertTrue(limits.keys().isdisjoint(values))
        rows, missed = perf.compare(limits, values)
        self.assertFalse(missed, rows)
        self.assertEqual([row for row in rows if row.startswith('problems_tree_')], [
            'problems_tree_scroll_frame_p95 | informational | 285.000 ms | informational',
            'problems_tree_update_ms | informational | 42.000 ms | informational',
        ])


class TodoTreeTests(unittest.TestCase):
    @staticmethod
    def record():
        return {'todo_tree': {'complete': True, 'hit_count': 20_000, 'scroll_frames': 300,
                              'first_scan_ms': 42, 'open_to_frame_ms': 65,
                              'scroll_frame_p95': 4.125, 'rss_delta_mb': 12.5}}

    def test_requires_the_complete_workload_and_finite_readings(self):
        with self.assertRaisesRegex(RuntimeError, 'completed workload record'):
            perf.todo_tree_readings({})
        for field, value, message in [
                ('complete', False, 'completed workload record'),
                ('hit_count', 19_999, 'exactly 20000 hits'),
                ('hit_count', 20_000.0, 'exactly 20000 hits'),
                ('scroll_frames', 299, 'at least 300 submitted pages'),
                ('first_scan_ms', -1, 'invalid first_scan_ms'),
                ('open_to_frame_ms', None, 'invalid open_to_frame_ms'),
                ('open_to_frame_ms', 41, 'before the scan finished'),
                ('scroll_frame_p95', True, 'invalid scroll_frame_p95'),
                ('scroll_frame_p95', float('nan'), 'invalid scroll_frame_p95'),
                ('rss_delta_mb', float('inf'), 'invalid rss_delta_mb')]:
            with self.subTest(field=field, value=value):
                record = self.record()
                record['todo_tree'][field] = value
                with self.assertRaisesRegex(RuntimeError, message):
                    perf.todo_tree_readings(record)
        record = self.record()
        record['todo_tree']['rss_delta_mb'] = -1
        self.assertEqual(perf.todo_tree_readings(record)['todo_tree_rss_delta_mb'], -1)

    def test_reports_non_gating_rows(self):
        limits = perf.load_targets(Path(__file__).with_name('perf-targets.txt'))
        values = perf.todo_tree_readings(self.record())
        self.assertTrue(limits.keys().isdisjoint(values))
        rows, missed = perf.compare(limits, values)
        self.assertFalse(missed)
        self.assertEqual([row for row in rows if row.startswith('todo_tree_')], [
            'todo_tree_first_scan_ms | informational | 42.000 ms | informational',
            'todo_tree_open_to_frame_ms | informational | 65.000 ms | informational',
            'todo_tree_scroll_frame_p95 | informational | 4.125 ms | informational',
            'todo_tree_rss_delta_mb | informational | 12.500 MB | informational',
            'todo_tree_hit_count | informational | 20000 hits | informational',
        ])
        rows, _ = perf.compare({}, perf.todo_tree_readings(None))
        self.assertEqual(len(rows), 5)
        self.assertTrue(all(row.endswith('NOT MEASURED') for row in rows))

    def test_todo_and_coverage_opt_in_without_a_typescript_fixture(self):
        import sys
        from tempfile import TemporaryDirectory
        from unittest.mock import patch

        with TemporaryDirectory() as directory:
            destination = Path(directory)
            display = display_snapshot('Main', '1', '1920x1080 @ 60Hz')
            identity = {'binary': '/frozen/tempest', 'sha256': '1234'}

            def record(scenario, project, *_args, **_options):
                if scenario == 'perf-coverage':
                    self.assertEqual(project.name, 'test-debug')
                    self.assertTrue((project / 'README.md').is_file())
                    return TestDebugWorkloadTests.coverage_record()
                self.assertEqual(scenario, 'perf-todo-tree')
                self.assertIsNone(project)
                return self.record()

            argv = ['perf.sh', 'coverage-todo', 'perf-coverage', 'perf-todo-tree']
            with patch.object(sys, 'argv', argv), \
                 patch.object(perf, 'LARGE', destination / 'missing-typescript'), \
                 patch.object(perf, 'command', return_value=display), \
                 patch.object(perf, 'run_pair', side_effect=lambda run, *_, **__: run(destination / 'log', None)), \
                 patch.object(perf, 'run', side_effect=record) as launch:
                options = perf.arguments()
                table, missed = perf.run_set(destination, options.scenarios, identity, None, options)
            self.assertEqual([call.args[0] for call in launch.call_args_list], argv[2:])
            self.assertFalse(missed)
            coverage = table.index('coverage_apply_p95 | informational | 18.000 ms')
            todo = table.index('todo_tree_hit_count | informational | 20000 hits')
            self.assertLess(coverage, todo)
            self.assertNotIn('perf-todo-tree', perf.SCENARIOS)


class CodeVisionTests(unittest.TestCase):
    @staticmethod
    def record():
        return {'code_vision': {'complete': True, 'lens_rows': 800, 'requests_per_screen': 9,
                                'scroll_frames': 300, 'scroll_frames_off': 300,
                                'scroll_frame_p95': 4.5, 'scroll_frame_p95_off': 3}}

    def test_requires_both_complete_scroll_phases_and_scheduler_reading(self):
        with self.assertRaisesRegex(RuntimeError, 'completed workload record'):
            perf.code_vision_readings({})
        for field, value in [('complete', False), ('lens_rows', 799), ('requests_per_screen', 0),
                             ('requests_per_screen', 801), ('scroll_frames', 299),
                             ('scroll_frames_off', 299), ('scroll_frame_p95', float('nan')),
                             ('scroll_frame_p95_off', True)]:
            with self.subTest(field=field, value=value):
                record = self.record()
                record['code_vision'][field] = value
                with self.assertRaisesRegex(RuntimeError, 'perf-code-vision'):
                    perf.code_vision_readings(record)

    def test_opt_in_run_reports_all_four_rows_without_a_typescript_fixture(self):
        import sys
        from tempfile import TemporaryDirectory
        from unittest.mock import patch

        with TemporaryDirectory() as directory:
            destination = Path(directory)
            display = display_snapshot('Main', '1', '1920x1080 @ 60Hz')
            identity = {'binary': '/frozen/tempest', 'sha256': '1234'}
            with patch.object(sys, 'argv', ['perf.sh', 'vision', 'perf-code-vision']), \
                 patch.object(perf, 'LARGE', destination / 'missing-typescript'), \
                 patch.object(perf, 'command', return_value=display), \
                 patch.object(perf, 'run_pair', side_effect=lambda run, *_, **__: run(destination / 'log', None)), \
                 patch.object(perf, 'run', return_value=self.record()) as launch:
                options = perf.arguments()
                table, missed = perf.run_set(destination, options.scenarios, identity, None, options)
            launch.assert_called_once()
            self.assertEqual(launch.call_args.args[:2], ('perf-code-vision', None))
            self.assertFalse(missed)
            self.assertNotIn('perf-code-vision', perf.SCENARIOS)
            for row in [
                    'code_vision_scroll_frame_p95 | informational | 4.500 ms',
                    'code_vision_scroll_frame_p95_off | informational | 3.000 ms',
                    'code_vision_requests_per_screen | informational | 9 requests/screen',
                    'code_vision_lens_rows | informational | 800 rows']:
                self.assertIn(row, table)
        rows, _ = perf.compare({}, perf.code_vision_readings(None))
        self.assertEqual(len(rows), 4)
        self.assertTrue(all(row.endswith('NOT MEASURED') for row in rows))


class NavigationDropdownTests(unittest.TestCase):
    def test_opt_in_run_reports_the_large_folder_open_time(self):
        import sys
        from tempfile import TemporaryDirectory
        from unittest.mock import patch

        with TemporaryDirectory() as directory:
            destination = Path(directory)
            display = display_snapshot('Main', '1', '1920x1080 @ 60Hz')
            identity = {'binary': '/frozen/tempest', 'sha256': '1234'}
            record = {'navigation_dropdown': {'open_to_frame_ms': 4.25}}
            with patch.object(sys, 'argv', ['perf.sh', 'navigation', 'perf-navigation-dropdown']), \
                 patch.object(perf, 'LARGE', destination / 'missing-typescript'), \
                 patch.object(perf, 'command', return_value=display), \
                 patch.object(perf, 'run_pair', side_effect=lambda run, *_, **__: run(destination / 'log', None)), \
                 patch.object(perf, 'run', return_value=record) as launch:
                options = perf.arguments()
                table, missed = perf.run_set(destination, options.scenarios, identity, None, options)
            launch.assert_called_once()
            self.assertEqual(launch.call_args.args[:2], ('perf-navigation-dropdown', None))
            self.assertFalse(missed)
            self.assertNotIn('perf-navigation-dropdown', perf.SCENARIOS)
            self.assertIn('navigation_dropdown_open_to_frame_ms | informational | 4.250 ms', table)

    def test_rejects_missing_and_invalid_frame_readings(self):
        for reading in [None, -1, True, float('nan')]:
            with self.subTest(reading=reading), self.assertRaisesRegex(RuntimeError, 'perf-navigation-dropdown'):
                perf.navigation_dropdown_readings({'navigation_dropdown': {'open_to_frame_ms': reading}})


class JsonValidateTests(unittest.TestCase):
    @staticmethod
    def record():
        return {'json_validate': {
            'complete': True, 'lines': 5005, 'large_bytes': 2 * 1024 * 1024 + 1024,
            'normal': [{'elapsed_ms': i * 4, 'ui_ms': i} for i in range(1, 21)],
            'large': [{'elapsed_ms': i * 8, 'ui_ms': i * 2} for i in range(1, 21)],
        }}

    def test_json_validate_is_an_explicit_scenario(self):
        import sys
        from unittest.mock import patch

        with patch.object(sys, 'argv', ['perf.py', 'json', 'perf-json-validate']):
            self.assertEqual(perf.arguments().scenarios, ['perf-json-validate'])
        self.assertNotIn('perf-json-validate', perf.SCENARIOS)

    def test_records_both_paths_and_ui_cost_as_informational_rows(self):
        values = perf.json_validate_readings(self.record())
        self.assertEqual(values, {'json_validate_p95': 76, 'json_validate_large_p95': 152,
                                  'json_validate_ui_p95': 19, 'json_validate_large_ui_p95': 38})
        rows, missed = perf.compare({}, values)
        self.assertFalse(missed)
        self.assertTrue(any(row.startswith('json_validate_large_p95 | informational | 152.000 ms')
                            and 'above report threshold 50 ms' in row for row in rows))
        empty, missed = perf.compare({}, perf.json_validate_readings(None))
        self.assertFalse(missed)
        self.assertEqual(sum(row.startswith('json_validate_') and row.endswith('NOT MEASURED')
                             for row in empty), 4)

    def test_requires_both_fixture_sizes_and_all_edits(self):
        for key, value in [('complete', False), ('lines', 100), ('large_bytes', 2 * 1024 * 1024),
                           ('normal', []), ('large', [{}] * 20)]:
            with self.subTest(key=key):
                record = self.record()
                record['json_validate'][key] = value
                with self.assertRaises(RuntimeError):
                    perf.json_validate_readings(record)
        record = self.record()
        record['json_validate']['large'][0]['ui_ms'] = float('inf')
        with self.assertRaises(RuntimeError):
            perf.json_validate_readings(record)


class DebugBreakpointsTests(unittest.TestCase):
    def record(self):
        return {'scroll_samples': [9999] * 300, 'debug_breakpoints': {
            'complete': True, 'breakpoint_count': 5000, 'file_count': 200,
            'scroll_ms': list(range(1, 301)), 'toggle_ms': list(range(1, 21)),
        }}

    def test_debug_breakpoints_is_an_explicit_scenario(self):
        import sys
        from unittest.mock import patch

        with patch.object(sys, 'argv', ['perf.sh', 'debug', 'perf-debug-breakpoints']):
            self.assertEqual(perf.arguments().scenarios, ['perf-debug-breakpoints'])

    def test_parse_and_report_both_informational_rows(self):
        values = perf.debug_breakpoints_readings(self.record())
        self.assertEqual(values, {
            'debug_breakpoints_scroll_frame_p95': 285,
            'debug_breakpoints_toggle_p95': 19,
        })
        rows, missed = perf.compare({}, values)
        self.assertFalse(missed)
        self.assertEqual([row for row in rows if row.startswith('debug_breakpoints_')], [
            'debug_breakpoints_scroll_frame_p95 | informational | 285.000 ms | informational; above report threshold 10 ms',
            'debug_breakpoints_toggle_p95 | informational | 19.000 ms | informational; above report threshold 16 ms',
        ])

    def test_rejects_incomplete_and_invalid_workloads(self):
        for field, value in [('complete', False), ('breakpoint_count', 4999), ('file_count', 199),
                             ('scroll_ms', [2] * 299), ('toggle_ms', [2] * 19),
                             ('toggle_ms', [2] * 19 + [float('nan')])]:
            with self.subTest(field=field, value=value):
                record = self.record()
                record['debug_breakpoints'][field] = value
                with self.assertRaises(RuntimeError):
                    perf.debug_breakpoints_readings(record)


class DebugConsoleTests(unittest.TestCase):
    def record(self):
        return {'debug_console': {
            'complete': True, 'row_count': 10_000, 'object_entries': 50,
            'index_rebuilds_streaming': 50,
            'stream_ms': list(range(1, 301)), 'scroll_ms': list(range(1, 301)),
        }}

    def test_explicit_scenario(self):
        import sys
        from unittest.mock import patch

        self.assertNotIn('perf-debug-console', perf.SCENARIOS)
        with patch.object(sys, 'argv', ['perf.sh', 'debug', 'perf-debug-console']):
            self.assertEqual(perf.arguments().scenarios, ['perf-debug-console'])

    def test_both_p95_rows(self):
        self.assertEqual(perf.debug_console_readings(self.record()), {
            'debug_console_stream_frame_p95': 285, 'debug_console_scroll_frame_p95': 285,
        })

    def test_incomplete_workload_is_invalid(self):
        for field, value in [('complete', False), ('row_count', 9999), ('object_entries', 49),
                             ('stream_ms', [2] * 199), ('scroll_ms', [2] * 299)]:
            with self.subTest(field=field, value=value):
                record = self.record()
                record['debug_console'][field] = value
                with self.assertRaises(RuntimeError):
                    perf.debug_console_readings(record)

    def test_more_rebuilds_than_objects_is_invalid(self):
        record = self.record()
        record['debug_console']['index_rebuilds_streaming'] = 51
        with self.assertRaises(RuntimeError):
            perf.debug_console_readings(record)

    def test_non_finite_samples_are_invalid(self):
        for field in ['stream_ms', 'scroll_ms']:
            with self.subTest(field=field):
                record = self.record()
                record['debug_console'][field][-1] = float('inf')
                with self.assertRaises(RuntimeError):
                    perf.debug_console_readings(record)

    def test_threshold_is_informational(self):
        rows, missed = perf.compare({}, perf.debug_console_readings(self.record()))
        self.assertFalse(missed)
        self.assertEqual([row for row in rows if row.startswith('debug_console_')], [
            'debug_console_stream_frame_p95 | informational | 285.000 ms | informational; above report threshold 10 ms',
            'debug_console_scroll_frame_p95 | informational | 285.000 ms | informational; above report threshold 10 ms',
        ])

    def test_missing_reads_are_not_measured(self):
        rows, missed = perf.compare({}, perf.debug_console_readings(None))
        self.assertFalse(missed)
        self.assertEqual([row for row in rows if row.startswith('debug_console_')], [
            'debug_console_stream_frame_p95 | informational | n/a | NOT MEASURED',
            'debug_console_scroll_frame_p95 | informational | n/a | NOT MEASURED',
        ])


class AgentChatTests(unittest.TestCase):
    def record(self):
        return {'agent_chat': {
            'complete': True, 'item_count': 500, 'coloured_tail_samples': 200,
            'render_thread_parses': 0, 'render_thread_highlights': 0,
            'tail_follow_held': True, 'stream_frames_over_budget': 1,
            'stream_ms': [8] * 199 + [17], 'scroll_ms': [12] * 300,
        }}

    def test_explicit_in_memory_scenario(self):
        import sys
        from unittest.mock import patch

        self.assertNotIn('perf-agent-chat', perf.SCENARIOS)
        with patch.object(sys, 'argv', ['perf.sh', 'chat', 'perf-agent-chat']):
            self.assertEqual(perf.arguments().scenarios, ['perf-agent-chat'])
        self.assertGreater(perf.process_limit('perf-agent-chat', False), 210)

    def test_both_p95_readings_and_the_streaming_budget_count(self):
        self.assertEqual(perf.agent_chat_readings(self.record()), {
            'agent_chat_stream_frame_p95': 8,
            'agent_chat_scroll_frame_p95': 12,
            'agent_chat_stream_frames_over_budget': 1,
        })

    def test_missing_fields_and_incomplete_workloads_are_invalid(self):
        for field, value, error in [
            ('complete', False, 'completed workload'),
            ('item_count', 499, 'item_count'),
            ('coloured_tail_samples', 0, 'coloured_tail_samples'),
            ('render_thread_parses', 1, 'render_thread_parses'),
            ('render_thread_highlights', 1, 'render_thread_highlights'),
            ('tail_follow_held', False, 'tail_follow_held'),
            ('stream_frames_over_budget', 0, 'stream_frames_over_budget'),
            ('stream_ms', [2] * 199, 'agent_chat_stream_frame_p95'),
            ('scroll_ms', [2] * 299, 'agent_chat_scroll_frame_p95'),
        ]:
            with self.subTest(field=field):
                record = self.record()
                del record['agent_chat'][field]
                with self.assertRaisesRegex(RuntimeError, error):
                    perf.agent_chat_readings(record)
                record['agent_chat'][field] = value
                with self.assertRaisesRegex(RuntimeError, error):
                    perf.agent_chat_readings(record)

    def test_frame_budget_miss_is_visible_even_when_streaming_p95_meets_its_limit(self):
        rows, missed = perf.compare({}, perf.agent_chat_readings(self.record()))
        self.assertTrue(missed)
        self.assertEqual([row for row in rows if row.startswith('agent_chat_')], [
            'agent_chat_stream_frame_p95 | 10 ms | 8.000 ms | met',
            'agent_chat_stream_frames_over_budget | 0 frames | 1 frames | missed',
            'agent_chat_scroll_frame_p95 | informational | 12.000 ms | informational; above report threshold 10 ms',
        ])

    def test_streaming_p95_miss_is_visible_even_when_no_frame_exceeds_budget(self):
        record = self.record()
        record['agent_chat'].update(stream_ms=[11] * 200, stream_frames_over_budget=0)
        rows, missed = perf.compare({}, perf.agent_chat_readings(record))
        self.assertTrue(missed)
        self.assertIn('agent_chat_stream_frame_p95 | 10 ms | 11.000 ms | missed', rows)

    def test_streaming_meets_both_limits_at_the_boundary(self):
        record = self.record()
        record['agent_chat'].update(stream_ms=[10] * 199 + [16.7], stream_frames_over_budget=0)
        _, missed = perf.compare({}, perf.agent_chat_readings(record))
        self.assertFalse(missed)


class DebugAttachPickerTests(unittest.TestCase):
    def record(self):
        return {'debug_attach_picker': {
            'complete': True, 'row_count': 5_000, 'open_ms': 120,
            'filter_ms': list(range(1, 21)),
        }}

    def test_explicit_scenario(self):
        import sys
        from unittest.mock import patch

        self.assertNotIn('perf-debug-attach-picker', perf.SCENARIOS)
        with patch.object(sys, 'argv', ['perf.sh', 'debug', 'perf-debug-attach-picker']):
            self.assertEqual(perf.arguments().scenarios, ['perf-debug-attach-picker'])

    def test_open_and_filter_rows(self):
        self.assertEqual(perf.debug_attach_picker_readings(self.record()), {
            'debug_attach_picker_open_ms': 120, 'debug_attach_picker_filter_p95': 19,
        })

    def test_incomplete_or_small_workload_is_invalid(self):
        for field, value in [('complete', False), ('row_count', 4_999)]:
            with self.subTest(field=field, value=value):
                record = self.record()
                record['debug_attach_picker'][field] = value
                with self.assertRaises(RuntimeError):
                    perf.debug_attach_picker_readings(record)

    def test_too_few_filter_samples_are_invalid(self):
        record = self.record()
        record['debug_attach_picker']['filter_ms'].pop()
        with self.assertRaises(RuntimeError):
            perf.debug_attach_picker_readings(record)

    def test_non_finite_timings_are_invalid(self):
        for field, value in [('open_ms', float('inf')), ('filter_ms', [1] * 19 + [float('nan')])]:
            with self.subTest(field=field):
                record = self.record()
                record['debug_attach_picker'][field] = value
                with self.assertRaises(RuntimeError):
                    perf.debug_attach_picker_readings(record)

    def test_threshold_is_informational(self):
        rows, missed = perf.compare({}, perf.debug_attach_picker_readings(self.record()))
        self.assertFalse(missed)
        self.assertEqual([row for row in rows if row.startswith('debug_attach_picker_')], [
            'debug_attach_picker_open_ms | informational | 120.000 ms | informational; above report threshold 100 ms',
            'debug_attach_picker_filter_p95 | informational | 19.000 ms | informational; above report threshold 16 ms',
        ])

    def test_missing_reads_are_not_measured(self):
        rows, missed = perf.compare({}, perf.debug_attach_picker_readings(None))
        self.assertFalse(missed)
        self.assertEqual([row for row in rows if row.startswith('debug_attach_picker_')], [
            'debug_attach_picker_open_ms | informational | n/a | NOT MEASURED',
            'debug_attach_picker_filter_p95 | informational | n/a | NOT MEASURED',
        ])


class StructureNavTests(unittest.TestCase):
    def record(self):
        return {'structure_nav': {
            'complete': True, 'symbol_count': 50000, 'apply_ms': 18,
            'scroll_ms': [9] * 300, 'filter_ms': [151] * 100,
            'baseline_ms': [8] * 100, 'typing_ms': [11] * 100, 'caret_ms': [7] * 100,
            'call_hierarchy_count': 5000, 'call_hierarchy_adopt_ms': 17,
            'call_hierarchy_scroll_ms': [8] * 285 + [11] * 15,
            'recent_locations_count': 50, 'recent_locations_disk_count': 25,
            'recent_locations_open_ms': 101,
        }}

    def test_structure_nav_is_an_explicit_scenario(self):
        import sys
        from unittest.mock import patch

        with patch.object(sys, 'argv', ['perf.sh', 'debug', 'perf-structure-nav']):
            self.assertEqual(perf.arguments().scenarios, ['perf-structure-nav'])

    def test_complete_record_reports_all_informational_rows(self):
        values = perf.structure_nav_readings(self.record())
        self.assertEqual(values, {
            'structure_window_scroll_frame_p95': 9,
            'structure_window_filter_results_p95': 151,
            'structure_window_apply_ms': 18,
            'structure_nav_keystroke_p95': 11,
            'breadcrumbs_caret_p95': 7,
            'structure_nav_keystroke_delta_p95': 3,
            'call_hierarchy_scroll_frame_p95': 8,
            'call_hierarchy_adopt_ms': 17,
            'call_hierarchy_expand_ms': None,
            'recent_locations_open_ms': 101,
        })
        rows, missed = perf.compare({}, values)
        self.assertFalse(missed)
        self.assertIn('structure_nav_keystroke_delta_p95 | informational | 3.000 ms | informational; above report threshold 2 ms', rows)
        rows, _ = perf.compare({}, perf.structure_nav_readings(None))
        self.assertIn('breadcrumbs_caret_p95 | informational | n/a | NOT MEASURED', rows)

    def test_call_hierarchy_and_recent_locations_rows_are_informational(self):
        values = perf.structure_nav_readings(self.record())
        rows, missed = perf.compare({}, values)
        self.assertFalse(missed)
        self.assertIn('call_hierarchy_scroll_frame_p95 | informational | 8.000 ms | informational; report above 10 ms', rows)
        self.assertIn('call_hierarchy_adopt_ms | informational | 17.000 ms | informational; above report threshold 16 ms', rows)
        self.assertIn('recent_locations_open_ms | informational | 101.000 ms | informational; above report threshold 100 ms', rows)

    def test_server_expansion_is_reported_as_unmeasured_with_its_reason(self):
        for record in [self.record(), None]:
            with self.subTest(measured=record is not None):
                values = perf.structure_nav_readings(record)
                self.assertIsNone(values['call_hierarchy_expand_ms'])
                rows, _ = perf.compare({}, values)
                self.assertIn('call_hierarchy_expand_ms | informational | n/a | NOT MEASURED (server-bound; in-memory workload)', rows)

    def test_call_hierarchy_requires_full_tree_and_scroll_sample_count(self):
        for field, value, message in [
            ('call_hierarchy_count', 4999, '5000 caller rows'),
            ('call_hierarchy_scroll_ms', [8] * 299, '300 valid samples'),
        ]:
            with self.subTest(field=field):
                record = self.record()
                record['structure_nav'][field] = value
                with self.assertRaisesRegex(RuntimeError, message):
                    perf.structure_nav_readings(record)

    def test_recent_locations_requires_full_list_and_disk_snippets(self):
        for field, value, message in [
            ('recent_locations_count', 49, '50 recent locations'),
            ('recent_locations_disk_count', 24, '25 snippets from disk'),
        ]:
            with self.subTest(field=field):
                record = self.record()
                record['structure_nav'][field] = value
                with self.assertRaisesRegex(RuntimeError, message):
                    perf.structure_nav_readings(record)

    def test_each_phase_requires_its_sample_minimum(self):
        for field in ['scroll_ms', 'filter_ms', 'baseline_ms', 'typing_ms', 'caret_ms']:
            with self.subTest(field=field):
                record = self.record()
                record['structure_nav'][field].pop()
                with self.assertRaisesRegex(RuntimeError, 'requires at least'):
                    perf.structure_nav_readings(record)

    def test_incomplete_workload_is_rejected(self):
        record = self.record()
        record['structure_nav']['complete'] = False
        with self.assertRaisesRegex(RuntimeError, 'completed workload'):
            perf.structure_nav_readings(record)

    def test_fewer_than_fifty_thousand_symbols_is_rejected(self):
        record = self.record()
        record['structure_nav']['symbol_count'] = 49999
        with self.assertRaisesRegex(RuntimeError, '50000 symbols'):
            perf.structure_nav_readings(record)

    def test_non_finite_timings_are_rejected(self):
        for field in ['apply_ms', 'scroll_ms', 'filter_ms', 'baseline_ms', 'typing_ms', 'caret_ms',
                      'call_hierarchy_adopt_ms', 'call_hierarchy_scroll_ms', 'recent_locations_open_ms']:
            with self.subTest(field=field):
                record = self.record()
                value = record['structure_nav'][field]
                if isinstance(value, list):
                    value[0] = float('inf')
                else:
                    record['structure_nav'][field] = float('nan')
                with self.assertRaisesRegex(RuntimeError, 'invalid timing'):
                    perf.structure_nav_readings(record)


class InlayTests(unittest.TestCase):
    def record(self):
        def samples(timings):
            return [{'ms': ms, 'visible_hints': 80, 'shaped_labels': 80} for ms in timings]

        return {'inlay': {
            'complete': True,
            'scroll': samples([18] * 15 + [12] + [8] * 284),
            'keystrokes': samples([15] * 5 + [9] + [7] * 94),
        }}

    def test_explicit_scenario(self):
        import sys
        from unittest.mock import patch

        self.assertNotIn('perf-inlay', perf.SCENARIOS)
        with patch.object(sys, 'argv', ['perf.sh', 'debug', 'perf-inlay']):
            self.assertEqual(perf.arguments().scenarios, ['perf-inlay'])

    def test_readings_report_both_nearest_rank_percentiles(self):
        self.assertEqual(perf.inlay_readings(self.record()), {
            'inlay_scroll_frame_p95': 12, 'inlay_keystroke_p95': 9,
        })

    def test_requires_completed_workload(self):
        record = self.record()
        record['inlay']['complete'] = False
        with self.assertRaisesRegex(RuntimeError, 'completed workload'):
            perf.inlay_readings(record)

    def test_requires_enough_samples_in_both_phases(self):
        for field, minimum in [('scroll', 300), ('keystrokes', 100)]:
            with self.subTest(field=field):
                record = self.record()
                record['inlay'][field].pop()
                with self.assertRaisesRegex(RuntimeError, f'at least {minimum}'):
                    perf.inlay_readings(record)

    def test_rejects_invalid_frames_in_both_phases(self):
        for field in ['scroll', 'keystrokes']:
            for changes in [{'visible_hints': 0, 'shaped_labels': 0}, {'shaped_labels': 81},
                            {'ms': float('nan')}]:
                with self.subTest(field=field, changes=changes):
                    record = self.record()
                    record['inlay'][field][-1].update(changes)
                    with self.assertRaisesRegex(RuntimeError, 'invalid sample'):
                        perf.inlay_readings(record)

    def test_compare_reports_both_rows_without_gating(self):
        rows, missed = perf.compare({}, perf.inlay_readings(self.record()))
        self.assertFalse(missed)
        self.assertEqual([row for row in rows if row.startswith('inlay_')], [
            'inlay_scroll_frame_p95 | informational | 12.000 ms | informational; above report threshold 10 ms',
            'inlay_keystroke_p95 | informational | 9.000 ms | informational; report above 10 ms',
        ])

    def test_compare_reports_both_unmeasured_rows(self):
        rows, missed = perf.compare({}, perf.inlay_readings(None))
        self.assertFalse(missed)
        self.assertEqual([row for row in rows if row.startswith('inlay_')], [
            'inlay_scroll_frame_p95 | informational | n/a | NOT MEASURED',
            'inlay_keystroke_p95 | informational | n/a | NOT MEASURED',
        ])


class EditorViewTests(unittest.TestCase):
    def record(self):
        return {'editor_view': {
            'complete': True, 'wrapped_rows': 173, 'wrap_rewrap_ms': 19,
            'wrap_scroll_ms': [4] * 285 + [14] * 15,
            'wrap_keystroke_ms': list(range(1, 101)),
            'guides_sticky_scroll_ms': [7] * 300,
            'column_block_keystroke_ms': [8] * 100,
            'split_scroll_ms': [9] * 300,
        }}

    def test_editor_view_is_an_explicit_scenario(self):
        import sys
        from unittest.mock import patch

        with patch.object(sys, 'argv', ['perf.sh', 'editor', 'perf-editor-view']):
            self.assertEqual(perf.arguments().scenarios, ['perf-editor-view'])

    def test_editor_view_readings_use_their_samples(self):
        self.assertEqual(perf.editor_view_readings(self.record()), {
            'wrap_scroll_frame_p95': 4,
            'wrap_keystroke_p95': 95,
            'wrap_rewrap_ms': 19,
            'guides_sticky_scroll_frame_p95': 7,
            'column_block_keystroke_p95': 8,
            'split_scroll_frame_p95': 9,
        })

    def test_editor_view_rows_are_informational_with_thresholds(self):
        values = dict.fromkeys(perf.editor_view_readings(self.record()), 20)
        rows, missed = perf.compare({}, values)
        self.assertFalse(missed)
        for name in values:
            threshold = 16 if name == 'wrap_rewrap_ms' else 10
            self.assertIn(f'{name} | informational | 20.000 ms | informational; '
                          f'above report threshold {threshold} ms', rows)

    def test_incomplete_or_short_records_are_rejected(self):
        for field, value, message in [
            ('complete', False, 'completed workload'),
            ('wrap_scroll_ms', [1] * 299, 'requires at least 300 valid samples'),
            ('wrap_keystroke_ms', [1] * 99, 'requires at least 100 valid samples'),
            ('guides_sticky_scroll_ms', [1] * 299, 'requires at least 300 valid samples'),
            ('column_block_keystroke_ms', [1] * 99, 'requires at least 100 valid samples'),
            ('split_scroll_ms', [1] * 299, 'requires at least 300 valid samples'),
            ('wrap_rewrap_ms', float('inf'), 'invalid timing'),
            ('split_scroll_ms', [1] * 299 + [float('nan')], 'invalid timing'),
        ]:
            with self.subTest(field=field, message=message):
                record = self.record()
                record['editor_view'][field] = value
                with self.assertRaisesRegex(RuntimeError, message):
                    perf.editor_view_readings(record)

    def test_wrap_rewrap_requires_wrapped_rows(self):
        for count in [0, None, True, -1]:
            with self.subTest(count=count):
                record = self.record()
                record['editor_view']['wrapped_rows'] = count
                with self.assertRaisesRegex(RuntimeError, 'continuation rows'):
                    perf.editor_view_readings(record)

    def test_rows_are_not_measured_without_the_scenario(self):
        values = perf.editor_view_readings(None)
        self.assertEqual(values, dict.fromkeys(perf.editor_view_readings(self.record())))
        rows, missed = perf.compare({}, values)
        self.assertFalse(missed)
        for name in values:
            self.assertIn(f'{name} | informational | n/a | NOT MEASURED', rows)


class HistoryTests(unittest.TestCase):
    @staticmethod
    def record():
        return {'history': {
            'complete': True, 'revision_count': 5000, 'event_count': 10000,
            'external_change_count': 5000, 'vcs_file_count': 1000,
            'rebuild_ms': list(range(1, 21)), 'scroll_ms': list(range(1, 301)),
            'filter_ms': list(range(2, 22)), 'external_ui_ms': list(range(3, 23)),
            'vcs_ms': 1234,
        }}

    def test_history_is_an_explicit_scenario(self):
        import sys
        from unittest.mock import patch

        with patch.object(sys, 'argv', ['perf.sh', 'history', 'perf-history']):
            self.assertEqual(perf.arguments().scenarios, ['perf-history'])
        self.assertNotIn('perf-history', perf.SCENARIOS)

    def test_complete_history_workload_reports_all_five_rows(self):
        self.assertEqual(perf.history_readings(self.record()), {
            'history_list_rebuild_ms': 19,
            'history_list_scroll_frame_p95': 285,
            'recent_changes_filter_ms': 20,
            'history_external_snapshot_ui_ms': 21,
            'history_vcs_snapshot_ms': 1234,
        })

    def test_history_requires_complete_workload_and_valid_samples(self):
        for field, value in [('complete', False), ('revision_count', 4999),
                             ('event_count', 9999), ('external_change_count', 4999),
                             ('vcs_file_count', 999), ('rebuild_ms', [1] * 19),
                             ('scroll_ms', [1] * 299), ('filter_ms', [1] * 19),
                             ('external_ui_ms', [1] * 19), ('vcs_ms', float('inf')),
                             ('filter_ms', [1] * 19 + [float('nan')])]:
            with self.subTest(field=field):
                record = self.record()
                record['history'][field] = value
                with self.assertRaises(RuntimeError):
                    perf.history_readings(record)
        record = self.record()
        del record['history']['scroll_ms']
        with self.assertRaises(RuntimeError):
            perf.history_readings(record)

    def test_history_rows_are_informational_even_above_threshold(self):
        rows, missed = perf.compare({}, perf.history_readings(self.record()))
        self.assertFalse(missed)
        self.assertEqual([row for row in rows if row.split(' | ')[0] in perf.HISTORY_INFORMATIONAL_ROWS], [
            'history_list_rebuild_ms | informational | 19.000 ms | informational; above report threshold 16 ms',
            'history_list_scroll_frame_p95 | informational | 285.000 ms | informational; above report threshold 10 ms',
            'recent_changes_filter_ms | informational | 20.000 ms | informational; above report threshold 16 ms',
            'history_external_snapshot_ui_ms | informational | 21.000 ms | informational; above report threshold 4 ms',
            'history_vcs_snapshot_ms | informational | 1234.000 ms | informational',
        ])
        rows, missed = perf.compare({}, perf.history_readings(None))
        self.assertFalse(missed)
        self.assertTrue(all(f'{name} | informational | n/a | NOT MEASURED' in rows
                            for name in perf.HISTORY_INFORMATIONAL_ROWS))

    def test_run_set_reports_history_alongside_tree(self):
        import tempfile
        from types import SimpleNamespace
        from unittest.mock import patch

        with tempfile.TemporaryDirectory() as root:
            base = Path(root)
            (base / 'fixtures/ts-sample').mkdir(parents=True)
            large = base / 'fixtures/large/TypeScript'
            large.mkdir(parents=True)
            (base / 'scripts').mkdir()
            (base / 'scripts/perf-targets.txt').write_text('scroll_frame_p95 10 ms\n')
            display = display_snapshot('Display', 5, '1440 x 900 @ 100Hz')
            tree = {'listings': [{'path': '/tests/baselines/reference', 'entries': 10000,
                                  'visible': 2, 'requested': 1}],
                    'scroll_samples': [3] * 300, 'scroll_ticks': 300, 'scroll_ticks_missed': 0,
                    'input_samples': [1]}
            records = {'perf-tree-large': tree, 'perf-history-large': self.record()}

            def commands(*args):
                if args[0].endswith('system_profiler'):
                    return display
                return perf.PIN if args[-1] == 'HEAD' else ''

            def run_pair(_, destination, key, window, **kwargs):
                return records[key]

            with patch.object(perf, 'ROOT', base), patch.object(perf, 'LARGE', large), \
                    patch.object(perf, 'command', side_effect=commands), \
                    patch.object(perf, 'run_pair', side_effect=run_pair), perf.Window('history', 1) as window:
                table, missed = perf.run_set(
                    base, ['perf-tree', 'perf-history'], {'binary': '/frozen/tempest', 'sha256': '1234'},
                    window, SimpleNamespace(snippet_only=False, diagnostic=False, guard_smoke=False))
            self.assertFalse(missed)
            self.assertIn('scroll_frame_p95 | 10 ms | 3.000 ms | met', table)
            self.assertIn('history_list_scroll_frame_p95 | informational | 285.000 ms', table)
            self.assertIn('history_vcs_snapshot_ms | informational | 1234.000 ms', table)


class EditAssistTests(unittest.TestCase):
    def record(self):
        return {'edit_assist': {
            'complete': True,
            'history_entries': 2000,
            'history_entry_bytes': 65536,
            'chooser_files': 4999,
            'word_expansion_press_ms': list(range(1, 101)),
            'word_expansion_exhaust_ms': 42,
            'paste_history_filter_ms': [3] * 100,
            'paste_history_scroll_ms': [4] * 285 + [40] * 15,
            'move_chooser_filter_ms': [7] * 100,
        }}

    def test_edit_assist_is_an_explicit_scenario(self):
        import sys
        from unittest.mock import patch

        self.assertNotIn('perf-edit-assist', perf.SCENARIOS)
        with patch.object(sys, 'argv', ['perf.sh', 'assist', 'perf-edit-assist']):
            self.assertEqual(perf.arguments().scenarios, ['perf-edit-assist'])

    def test_edit_assist_readings_use_their_samples(self):
        self.assertEqual(perf.edit_assist_readings(self.record()), {
            'word_expansion_press_p95': 95,
            'word_expansion_exhaust_ms': 42,
            'paste_history_filter_keystroke_p95': 3,
            'paste_history_scroll_frame_p95': 4,
            'move_chooser_filter_keystroke_p95': 7,
        })

    def test_edit_assist_rows_are_informational_with_thresholds(self):
        values = dict.fromkeys(perf.edit_assist_readings(self.record()), 101)
        rows, missed = perf.compare({}, values)
        self.assertFalse(missed)
        for name in values:
            threshold = 100 if name == 'word_expansion_exhaust_ms' else 10
            self.assertIn(f'{name} | informational | 101.000 ms | informational; '
                          f'above report threshold {threshold} ms', rows)

    def test_edit_assist_rejects_incomplete_or_invalid_records(self):
        for field, value, message in [
            ('complete', False, 'completed workload'),
            ('history_entries', 1999, '2000 history entries'),
            ('history_entry_bytes', 4096, '65536 bytes'),
            ('chooser_files', 4998, '4999 chooser files'),
            ('chooser_files', 4999.0, '4999 chooser files'),
            ('word_expansion_press_ms', [1] * 99, 'at least 100 valid samples'),
            ('word_expansion_exhaust_ms', float('inf'), 'invalid timing'),
            ('paste_history_filter_ms', [1] * 99 + [True], 'invalid timings'),
            ('paste_history_scroll_ms', [1] * 299, 'at least 300 valid samples'),
            ('move_chooser_filter_ms', [1] * 99 + [float('nan')], 'invalid timings'),
        ]:
            with self.subTest(field=field):
                record = self.record()
                record['edit_assist'][field] = value
                with self.assertRaisesRegex(RuntimeError, message):
                    perf.edit_assist_readings(record)

    def test_edit_assist_rows_are_not_measured_when_omitted(self):
        values = perf.edit_assist_readings(None)
        self.assertEqual(values, dict.fromkeys(perf.edit_assist_readings(self.record())))
        rows, missed = perf.compare({}, values)
        self.assertFalse(missed)
        for name in values:
            self.assertIn(f'{name} | informational | n/a | NOT MEASURED', rows)

    def test_run_set_uses_the_copied_stress_folder_as_the_project(self):
        import tempfile
        from types import SimpleNamespace
        from unittest.mock import patch

        with tempfile.TemporaryDirectory() as root:
            base = Path(root)
            stress = base / 'fixtures/ts-sample/stress'
            stress.mkdir(parents=True)
            source = 'export const value = 0;\n'
            (stress / 'entry-00000.ts').write_text(source)
            large = base / 'fixtures/large/TypeScript'
            large.mkdir(parents=True)
            (base / 'scripts').mkdir()
            (base / 'scripts/perf-targets.txt').touch()
            display = display_snapshot('Display', 5, '1440 x 900 @ 100Hz')

            def commands(*args):
                if args[0].endswith('system_profiler'):
                    return display
                return perf.PIN if args[-1] == 'HEAD' else ''

            def run(scenario, project, *args, **kwargs):
                self.assertEqual(scenario, 'perf-edit-assist')
                self.assertEqual(project.name, 'stress')
                self.assertNotEqual(project, stress)
                self.assertEqual((project / 'entry-00000.ts').read_text(), source)
                return self.record()

            with patch.object(perf, 'ROOT', base), patch.object(perf, 'LARGE', large), \
                    patch.object(perf, 'command', side_effect=commands), \
                    patch.object(perf, 'run', side_effect=run) as launch, \
                    perf.Window('edit-assist', 1) as window:
                scenarios = ['perf-edit-assist']
                identity = {'binary': '/frozen/tempest', 'sha256': '1234'}
                options = SimpleNamespace(snippet_only=False, diagnostic=False, guard_smoke=False,
                                          scenarios=scenarios, file=None, memory_kind=None)
                table, missed = perf.run_set(
                    base, scenarios, identity, window, options)
                options.diagnostic = True
                diagnostic = perf.run_set(base, scenarios, identity, window, options)
            self.assertEqual(launch.call_count, 4)
            self.assertEqual(diagnostic['record'], self.record())
            self.assertFalse(missed)
            self.assertIn('paste_history_scroll_frame_p95 | informational | 4.000 ms', table)


class LargeUntrackedTests(unittest.TestCase):
    def record(self):
        edits = [[445 + i * 30, 450 + i * 30, 460 + i * 30] for i in range(100)]
        edits[0] = [420, 450, 470]
        edits[20][2] = 1074  # 24 ms draw, after the scan ended
        return {
            'interactive': 400,
            'peak_resident_mb': 300,
            'work_profiles': [{'scope': 'git.status', 'start': 405, 'wall_ms': 635}],
            'large_untracked': {
                'untracked_count': 27_600, 'peak_footprint_mb': 300, 'typing_edits': edits,
            },
        }

    def test_targets_parse_and_enforce_inclusive_limits(self):
        workload_limits = {
            'large_untracked_interactive': (400, 'ms'),
            'large_untracked_peak_footprint': (300, 'MB'),
            'large_untracked_typing_frame_p95': (10, 'ms'),
            'large_untracked_typing_frame_max': (20, 'ms'),
            'large_untracked_typing_latency_max': (50, 'ms'),
            'large_untracked_peak_resident': (300, 'MB'),
        }
        limits = perf.load_targets(Path(__file__).with_name('perf-targets.txt'))
        tail = [*workload_limits.items(), ('rust_keystroke_p95', (10, 'ms'))]
        self.assertEqual(list(limits.items())[-len(tail):], tail)
        self.assertEqual(limits['folder_interactive'], limits['large_untracked_interactive'])
        values = perf.large_untracked_readings(self.record())
        rows, missed = perf.compare(limits, values)
        self.assertFalse(missed)
        for name, (limit, unit) in workload_limits.items():
            with self.subTest(name=name):
                self.assertIn(f'{name} | {limit:g} {unit} | {limit:.3f} {unit} | met', rows)
                above = limit + 0.125
                failing, missed = perf.compare(limits, {**values, name: above})
                self.assertTrue(missed)
                self.assertIn(f'{name} | {limit:g} {unit} | {above:.3f} {unit} | missed', failing)
        omitted, missed = perf.compare(limits, {})
        self.assertFalse(missed)
        self.assertIn('large_untracked_peak_footprint | 300 MB | n/a | NOT MEASURED', omitted)

    def test_rejects_missing_scan_overlap_or_incomplete_workload(self):
        for mutate, reason in [
            (lambda r: r['work_profiles'][0].update(start=4000), 'overlapping'),
            (lambda r: r['large_untracked'].update(untracked_count=10_000), '27,600'),
            (lambda r: r['large_untracked'].update(peak_footprint_mb=None), 'physical footprint'),
            (lambda r: r.pop('peak_resident_mb'), 'peak resident memory'),
            (lambda r: r['large_untracked']['typing_edits'].pop(), '100 distinct'),
        ]:
            with self.subTest(reason=reason):
                record = self.record()
                mutate(record)
                with self.assertRaisesRegex(RuntimeError, reason):
                    perf.large_untracked_readings(record)

    def test_only_frames_overlapping_a_scan_are_scored(self):
        record = self.record()
        # Edit 20 is dispatched at 1045 and drawn at 1050.
        record['work_profiles'][0]['wall_ms'] = 645
        self.assertEqual(perf.large_untracked_readings(record)['large_untracked_typing_frame_max'], 20)
        record['work_profiles'][0]['wall_ms'] = 646
        self.assertEqual(perf.large_untracked_readings(record)['large_untracked_typing_frame_max'], 24)

    def test_requires_ten_overlapping_edits(self):
        record = self.record()
        scan = record['work_profiles'][0]
        scan['wall_ms'] = 310  # Ends at edit 9's dispatch.
        with self.assertRaisesRegex(RuntimeError, 'at least 10 typing edits'):
            perf.large_untracked_readings(record)
        scan['wall_ms'] += 1
        perf.large_untracked_readings(record)

    def test_latency_catches_a_pre_draw_stall_during_status(self):
        record = self.record()
        record['large_untracked']['typing_edits'][0][0] = 410
        record['work_profiles'] = [
            {'scope': 'git.status', 'start': 415, 'wall_ms': 15},
            {'scope': 'git.status', 'start': 475, 'wall_ms': 565},
        ]
        readings = perf.large_untracked_readings(record)
        self.assertEqual(readings['large_untracked_typing_latency_max'], 60)
        self.assertEqual(readings['large_untracked_typing_frame_max'], 10)
        targets = perf.load_targets(Path(__file__).with_name('perf-targets.txt'))
        rows, missed = perf.compare(targets, readings)
        self.assertTrue(missed)
        self.assertIn('large_untracked_typing_latency_max | 50 ms | 60.000 ms | missed', rows)

    def test_manifest_rejects_same_count_with_different_paths_or_sizes(self):
        import tempfile

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            manifest = root / perf.LARGE_UNTRACKED_MANIFEST
            manifest.parent.mkdir()
            first, second = root / 'log.txt', root / 'image.png'
            first.write_bytes(b'abc')
            with second.open('wb') as image:
                image.truncate(1_000_000)
            manifest.write_text(perf.large_untracked_manifest(root) + '\n')
            perf.verify_large_untracked_manifest(root)
            renamed = first.rename(root / 'other.txt')
            with self.assertRaisesRegex(perf.NotRun, 'manifest mismatch'):
                perf.verify_large_untracked_manifest(root)
            renamed.rename(first)
            second.write_bytes(b'placeholder')
            with self.assertRaisesRegex(perf.NotRun, 'manifest mismatch'):
                perf.verify_large_untracked_manifest(root)

    def test_scenario_is_opt_in(self):
        from unittest.mock import patch

        with patch.object(sys, 'argv', ['perf.sh', 'untracked', 'perf-large-untracked']):
            self.assertEqual(perf.arguments().scenarios, ['perf-large-untracked'])
        self.assertNotIn('perf-large-untracked', perf.SCENARIOS)


class PowerSaveTests(unittest.TestCase):
    def record(self):
        return {"power_save": {
            "complete": True,
            "off_keystrokes": [18] * 5 + [12] + [8] * 94,
            "on_keystrokes": [15] * 5 + [9] + [7] * 94,
            "ports_scan_ms": 4.25,
            "off_port_scans": 1,
            "on_port_scans": 0,
        }}

    def test_opt_in(self):
        import sys
        from unittest.mock import patch

        self.assertNotIn("perf-power-save", perf.SCENARIOS)
        with patch.object(sys, "argv", ["perf.sh", "debug", "perf-power-save"]):
            self.assertEqual(perf.arguments().scenarios, ["perf-power-save"])

    def test_readings_are_informational(self):
        values = perf.power_save_readings(self.record())
        self.assertEqual(values, {
            "power_save_off_keystroke_p95": 12, "power_save_on_keystroke_p95": 9,
            "ports_scan_ms": 4.25, "power_save_on_port_scans": 0,
        })
        rows, missed = perf.compare({}, values)
        self.assertFalse(missed)
        self.assertEqual([row for row in rows if row.split(" | ")[0] in values], [
            "power_save_off_keystroke_p95 | informational | 12.000 ms | informational; above report threshold 10 ms",
            "power_save_on_keystroke_p95 | informational | 9.000 ms | informational; report above 10 ms",
            "ports_scan_ms | informational | 4.250 ms | informational; report above 10 ms",
            "power_save_on_port_scans | informational | 0 scans | informational",
        ])

    def test_incomplete_or_invalid_workload_is_rejected(self):
        for field, value, error in [
            ("complete", False, "completed workload"),
            ("off_keystrokes", [1] * 99, "exactly 100"),
            ("on_keystrokes", [1] * 101, "exactly 100"),
            ("on_keystrokes", [1] * 99 + [float("nan")], "invalid timing"),
            ("off_port_scans", 0, "at least one port scan"),
            ("off_port_scans", True, "at least one port scan"),
            ("on_port_scans", 1, "zero port scans"),
            ("on_port_scans", False, "zero port scans"),
            ("ports_scan_ms", -1, "invalid timing"),
            ("ports_scan_ms", float("inf"), "invalid timing"),
        ]:
            with self.subTest(field=field, error=error):
                record = self.record()
                record["power_save"][field] = value
                with self.assertRaisesRegex(RuntimeError, error):
                    perf.power_save_readings(record)

    def test_omitted_workload_reports_all_unmeasured_rows(self):
        values = perf.power_save_readings(None)
        rows, missed = perf.compare({}, values)
        self.assertFalse(missed)
        self.assertEqual([row for row in rows if row.split(" | ")[0] in values], [
            "power_save_off_keystroke_p95 | informational | n/a | NOT MEASURED",
            "power_save_on_keystroke_p95 | informational | n/a | NOT MEASURED",
            "ports_scan_ms | informational | n/a | NOT MEASURED",
            "power_save_on_port_scans | informational | n/a | NOT MEASURED",
        ])


class GitLogTests(unittest.TestCase):
    @staticmethod
    def record():
        return {'git_log': {
            'complete': True, 'rows': 100_000,
            'first_page_ms': 985, 'all_pages_ms': 23_000, 'rss_delta_mb': 205,
            'scroll_ms': [11] * 16 + [9] * 284,
            'page_adopt_ms': [17] * 3 + [15] * 46,
        }}

    def test_git_log_readings_require_a_completed_workload(self):
        record = self.record()
        record['git_log']['complete'] = False
        with self.assertRaisesRegex(RuntimeError, 'completed workload record'):
            perf.git_log_readings(record)

    def test_git_log_readings_require_100000_rows(self):
        record = self.record()
        record['git_log']['rows'] = 98_000
        with self.assertRaisesRegex(RuntimeError, 'exactly 100000 rows'):
            perf.git_log_readings(record)

    def test_git_log_scroll_requires_300_samples(self):
        record = self.record()
        record['git_log']['scroll_ms'].pop()
        with self.assertRaisesRegex(RuntimeError, 'at least 300 valid samples'):
            perf.git_log_readings(record)

    def test_git_log_page_adoption_requires_49_samples(self):
        record = self.record()
        record['git_log']['page_adopt_ms'].pop()
        with self.assertRaisesRegex(RuntimeError, 'at least 49 valid samples'):
            perf.git_log_readings(record)

    def test_git_log_rows_are_emitted_with_their_thresholds(self):
        rows, missed = perf.compare({}, perf.git_log_readings(self.record()))
        self.assertFalse(missed)
        self.assertEqual(rows, [
            'log_first_page_ms | informational | 985.000 ms | informational; report above 1000 ms',
            'log_scroll_frame_p95 | informational | 11.000 ms | informational; above report threshold 10 ms',
            'log_page_adopt_frame_p95 | informational | 17.000 ms | informational; above report threshold 16 ms',
            'log_all_pages_ms | informational | 23000.000 ms | informational',
            'log_rss_delta_mb | informational | 205.000 MB | informational; above report threshold 200 MB',
        ])

    def test_perf_git_log_is_not_run_without_the_fixture(self):
        from tempfile import TemporaryDirectory
        from types import SimpleNamespace
        from unittest.mock import patch

        with TemporaryDirectory() as directory:
            destination = Path(directory)
            with patch.object(perf, 'LARGE_LOG', destination / 'missing'), \
                 patch.object(perf, 'LARGE', destination / 'missing-typescript'), \
                 patch.object(perf, 'command', return_value=display_snapshot('Main', '1', '1920x1080 @ 60Hz')), \
                 patch.object(perf, 'run_pair', side_effect=AssertionError('fixture gate must run before launch')):
                options = SimpleNamespace(snippet_only=False, diagnostic=False, guard_smoke=False)
                with self.assertRaisesRegex(perf.NotRun, 'run sh scripts/prepare-large-log.sh'):
                    perf.run_set(destination, ['perf-git-log'], {}, None, options)

    def test_perf_git_log_refuses_a_fixture_with_a_commit_graph(self):
        from tempfile import TemporaryDirectory
        from unittest.mock import patch

        with TemporaryDirectory() as directory:
            root = Path(directory)
            info = root / '.git/objects/info'
            info.mkdir(parents=True)
            (root / 'README.md').touch()
            graph = info / 'commit-graph'
            with patch.object(perf, 'command', side_effect=[perf.LARGE_LOG_PIN, '100000', ''] * 2):
                graph.touch()
                with self.assertRaisesRegex(perf.NotRun, 'contains a commit graph'):
                    perf.verify_large_log(root)
                graph.unlink()
                (info / 'commit-graphs').mkdir()
                with self.assertRaisesRegex(perf.NotRun, 'contains a commit graph'):
                    perf.verify_large_log(root)

    def test_perf_git_log_has_its_own_process_limit(self):
        self.assertEqual(perf.process_limit('perf-git-log'), 120)
        self.assertEqual(perf.process_limit('perf-git'), 45)

    def test_perf_git_log_launches_only_its_own_fixture_and_reports_the_rows(self):
        import sys
        from tempfile import TemporaryDirectory
        from unittest.mock import patch

        with TemporaryDirectory() as directory:
            destination = Path(directory)
            root = destination / 'large-log'
            display = display_snapshot('Main', '1', '1920x1080 @ 60Hz')
            identity = {'binary': '/frozen/tempest', 'sha256': '1234'}
            with patch.object(sys, 'argv', ['perf.sh', 'git-log', 'perf-git-log']), \
                 patch.object(perf, 'LARGE_LOG', root), \
                 patch.object(perf, 'LARGE', destination / 'missing-typescript'), \
                 patch.object(perf, 'command', return_value=display), \
                 patch.object(perf, 'verify_large_log') as verify, \
                 patch.object(perf, 'run_pair', side_effect=lambda run, *_, **__: run(destination / 'log', None)), \
                 patch.object(perf, 'run', return_value=self.record()) as launch:
                options = perf.arguments()
                table, missed = perf.run_set(destination, options.scenarios, identity, None, options)
            verify.assert_called_once_with(root)
            self.assertEqual(launch.call_args.args[:2], ('perf-git-log', root))
            self.assertFalse(missed)
            self.assertIn('log_all_pages_ms | informational | 23000.000 ms', table)
            self.assertNotIn('perf-git-log', perf.SCENARIOS)


class PostfixTests(unittest.TestCase):
    def record(self):
        return {"postfix": {
            "complete": True,
            "off_reply_to_popup": list(range(1, 21)),
            "on_reply_to_popup": list(range(2, 22)),
            "prepared": list(range(10, 30)),
        }}

    def test_opt_in(self):
        import sys
        from unittest.mock import patch

        self.assertNotIn("perf-postfix", perf.SCENARIOS)
        with patch.object(sys, "argv", ["perf.sh", "debug", "perf-postfix"]):
            self.assertEqual(perf.arguments().scenarios, ["perf-postfix"])

    def test_readings_compare_first_popup_and_merged_postfix(self):
        values = perf.postfix_readings(self.record())
        self.assertEqual(values, {
            "postfix_off_reply_to_popup_p50": 10,
            "postfix_off_reply_to_popup_p95": 19,
            "postfix_on_reply_to_popup_p50": 11,
            "postfix_on_reply_to_popup_p95": 20,
            "postfix_prepare_p50": 19,
            "postfix_prepare_p95": 28,
        })
        rows, missed = perf.compare({}, values)
        self.assertFalse(missed)
        self.assertIn("postfix_prepare_p95 | informational | 28.000 ms | informational", rows)

    def test_incomplete_or_invalid_workload_is_rejected(self):
        for field, value, error in [
            ("complete", False, "completed workload"),
            ("off_reply_to_popup", [1] * 19, "exactly 20"),
            ("on_reply_to_popup", [1] * 21, "exactly 20"),
            ("prepared", [1] * 19 + [float("nan")], "invalid timing"),
        ]:
            with self.subTest(field=field, error=error):
                record = self.record()
                record["postfix"][field] = value
                with self.assertRaisesRegex(RuntimeError, error):
                    perf.postfix_readings(record)

    def test_omitted_workload_reports_unmeasured_rows(self):
        rows, missed = perf.compare({}, perf.postfix_readings(None))
        self.assertFalse(missed)
        self.assertEqual([row for row in rows if row.startswith("postfix_")], [
            f"{name} | informational | n/a | NOT MEASURED"
            for name in perf.POSTFIX_INFORMATIONAL_ROWS
        ])


class SafeDeleteTests(unittest.TestCase):
    def record(self):
        return {'safe_delete': {
            'complete': True, 'usages': 5000,
            'dialog_ready_ms': 110.25, 'scroll_ms': list(range(3, 35)),
        }}

    def test_safe_delete_is_opt_in_and_reports_both_rows(self):
        from unittest.mock import patch
        self.assertNotIn('perf-safe-delete', perf.SCENARIOS)
        with patch.object(sys, 'argv', ['perf.sh', 'debug', 'perf-safe-delete']):
            self.assertEqual(perf.arguments().scenarios, ['perf-safe-delete'])
        values = perf.safe_delete_readings(self.record())
        self.assertEqual(values, {
            'safe_delete_dialog_ready_ms': 110.25, 'safe_delete_scroll_frame_p95': 33,
        })
        rows, missed = perf.compare({}, values)
        self.assertFalse(missed)
        self.assertIn('safe_delete_dialog_ready_ms | informational | 110.250 ms | informational', rows)

    def test_safe_delete_rejects_incomplete_or_invalid_records(self):
        for field, value in [
            ('complete', False), ('usages', 4999), ('dialog_ready_ms', float('nan')),
            ('scroll_ms', [1.0] * 31), ('scroll_ms', [-1.0] * 32),
        ]:
            with self.subTest(field=field, value=value):
                record = self.record()
                record['safe_delete'][field] = value
                with self.assertRaisesRegex(RuntimeError, 'perf-safe-delete'):
                    perf.safe_delete_readings(record)
        self.assertEqual(perf.safe_delete_readings(None), {
            'safe_delete_dialog_ready_ms': None, 'safe_delete_scroll_frame_p95': None,
        })


class WebTests(unittest.TestCase):
    def record(self):
        return {
            'files': [{'path': '/tmp/Dự án thử/web-sample/perf/large.css', 'coloured': 12}],
            'scroll_samples': list(range(300, 0, -1)),
            'completion_phases': [{}, {
                'item_count': 20000,
                'complete': True,
                'popup_visible_frames': 100,
                'expected_revisions': list(range(1, 101)),
                'samples': [{'revision': revision, 'ms': revision} for revision in range(1, 101)],
            }],
            'web': {
                'structure_rows': 20000,
                'outline_build_ms': 17,
                'structure_scroll_frames': list(range(1, 301)),
                'cold_index_build_ms': 43,
                'cold_index_copies': 3,
                'swatches': {
                    'complete': True,
                    'scroll': [{'ms': ms, 'visible_hints': 4, 'shaped_labels': 0}
                               for ms in range(1, 301)],
                    'keystrokes': [{'ms': ms, 'visible_hints': 4, 'shaped_labels': 0}
                                   for ms in range(1, 101)],
                },
                'picker_drag_frames': [{'ms': ms, 'edits': 1} for ms in range(1, 301)],
                'tailwind_completion_scroll_frames': list(range(1, 301)),
                'tag_keystrokes': list(range(1, 101)),
                'emmet_tabs': list(range(100, 0, -1)),
            },
        }

    def test_opt_in(self):
        import sys
        from unittest.mock import patch

        self.assertNotIn('perf-web', perf.SCENARIOS)
        with patch.object(sys, 'argv', ['perf.sh', 'web', 'perf-web']):
            self.assertEqual(perf.arguments().scenarios, ['perf-web'])

    def test_scroll_reading_is_informational(self):
        values = perf.web_readings(self.record())
        self.assertEqual(values, {
            'web_css_scroll_frame_p95': 285,
            'web_outline_build_ms': 17,
            'web_structure_scroll_frame_p95': 285,
            'web_stylesheet_index_cold_build_ms': 43,
            'web_swatch_scroll_frame_p95': 285,
            'web_swatch_keystroke_p95': 95,
            'web_picker_drag_frame_p95': 285,
            'web_tailwind_completion_filter_p95': 95,
            'web_tailwind_completion_scroll_frame_p95': 285,
            'web_tag_keystroke_p95': 95,
            'web_emmet_tab_p95': 95,
        })
        rows, missed = perf.compare({}, values)
        self.assertFalse(missed)
        self.assertIn('web_css_scroll_frame_p95 | informational | 285.000 ms | informational', rows)
        self.assertIn('web_swatch_keystroke_p95 | informational | 95.000 ms | informational; above report threshold 10 ms', rows)

    def test_omitted_workload_is_unmeasured(self):
        rows, missed = perf.compare({}, perf.web_readings(None))
        self.assertFalse(missed)
        self.assertIn('web_css_scroll_frame_p95 | informational | n/a | NOT MEASURED', rows)

    def test_tailwind_measurement_requires_filter_revisions_and_scrolled_frames(self):
        record = self.record()
        record['completion_phases'][1]['samples'][1]['revision'] = 1
        with self.assertRaisesRegex(RuntimeError, 'distinct submitted frame'):
            perf.web_readings(record)
        record = self.record()
        record['web']['tailwind_completion_scroll_frames'].pop()
        with self.assertRaisesRegex(RuntimeError, '300 submitted Tailwind completion scroll frames'):
            perf.web_readings(record)

    def test_requires_100_valid_submitted_html_tag_keystrokes(self):
        for tags in [list(range(1, 100)), [1] * 99 + [float('nan')]]:
            record = self.record()
            record['web']['tag_keystrokes'] = tags
            with self.assertRaisesRegex(RuntimeError, '100 valid submitted HTML tag keystrokes'):
                perf.web_readings(record)

    def test_requires_100_valid_submitted_emmet_tabs(self):
        for tabs in [list(range(1, 100)), [1] * 99 + [float('nan')]]:
            record = self.record()
            record['web']['emmet_tabs'] = tabs
            with self.assertRaisesRegex(RuntimeError, '100 valid submitted Emmet Tabs'):
                perf.web_readings(record)

    def test_requires_the_highlighted_css_file_and_valid_submissions(self):
        record = self.record()
        record['files'][0]['path'] = '/tmp/perf/large.html'
        with self.assertRaisesRegex(RuntimeError, 'highlighted frame'):
            perf.web_readings(record)
        record = self.record()
        record['files'][0]['coloured'] = None
        with self.assertRaisesRegex(RuntimeError, 'highlighted frame'):
            perf.web_readings(record)
        record = self.record()
        record['scroll_samples'].pop()
        with self.assertRaisesRegex(RuntimeError, 'at least 300'):
            perf.web_readings(record)
        record = self.record()
        record['scroll_samples'][-1] = float('nan')
        with self.assertRaisesRegex(RuntimeError, 'invalid submission timings'):
            perf.web_readings(record)

    def test_requires_all_structure_and_cold_index_readings(self):
        for field, value, message in [
            ('structure_rows', 19999, 'Structure list with 20,000 rows'),
            ('outline_build_ms', None, 'measured outline build'),
            ('structure_scroll_frames', [1] * 299, '300 valid submitted Structure'),
            ('structure_scroll_frames', [1] * 299 + [float('nan')], 'valid submitted Structure'),
            ('cold_index_copies', 2, 'three fixture copies'),
            ('cold_index_build_ms', float('nan'), 'cold index build'),
        ]:
            with self.subTest(field=field):
                record = self.record()
                record['web'][field] = value
                with self.assertRaisesRegex(RuntimeError, message):
                    perf.web_readings(record)

    def test_requires_submitted_swatches_without_shaped_labels(self):
        for phase, count in [('scroll', 300), ('keystrokes', 100)]:
            with self.subTest(phase=phase):
                record = self.record()
                samples = record['web']['swatches'][phase]
                samples.pop()
                with self.assertRaisesRegex(RuntimeError, f'at least {count} samples'):
                    perf.web_readings(record)
                samples.append({'ms': 1, 'visible_hints': 0, 'shaped_labels': 0})
                with self.assertRaisesRegex(RuntimeError, 'invalid sample'):
                    perf.web_readings(record)
                samples[-1].update(visible_hints=4, shaped_labels=1)
                with self.assertRaisesRegex(RuntimeError, 'invalid sample'):
                    perf.web_readings(record)

    def test_requires_submitted_drag_timings_and_one_edit_per_frame(self):
        record = self.record()
        frames = record['web']['picker_drag_frames']
        frames.pop()
        with self.assertRaisesRegex(RuntimeError, 'at least 300 submitted picker drag frames'):
            perf.web_readings(record)
        frames.append({'ms': 1, 'edits': 2})
        with self.assertRaisesRegex(RuntimeError, 'one picker edit per frame'):
            perf.web_readings(record)
        frames[-1].update(ms=float('nan'), edits=1)
        with self.assertRaisesRegex(RuntimeError, 'valid drag timings'):
            perf.web_readings(record)


class TestDebugWorkloadTests(unittest.TestCase):
    @staticmethod
    def inline_record():
        return {'inline_values': {
            'complete': True, 'variable_count': 200,
            'step_ms': list(reversed(range(100))), 'scroll_ms': list(range(300)),
        }}

    @staticmethod
    def coverage_record():
        return {'coverage': {
            'complete': True, 'file_count': 20_000, 'folder_count': 1_000,
            'apply_ms': list(range(20)), 'tree_scroll_ms': list(range(300)),
            'gutter_scroll_ms': list(reversed(range(300))),
        }}

    def test_inline_values_is_an_explicit_scenario(self):
        import sys
        from unittest.mock import patch

        with patch.object(sys, 'argv', ['perf.py', 'inline-values', 'perf-inline-values']):
            self.assertEqual(perf.arguments().scenarios, ['perf-inline-values'])
        self.assertNotIn('perf-inline-values', perf.SCENARIOS)

    def test_inline_values_readings_take_the_p95(self):
        self.assertEqual(perf.inline_values_readings(self.inline_record()), {
            'inline_values_step_p95': 94, 'inline_values_scroll_frame_p95': 284,
        })

    def test_inline_values_rejects_an_incomplete_record(self):
        for field, value in [('complete', False), ('variable_count', 199),
                             ('step_ms', [1] * 99), ('scroll_ms', [1] * 299)]:
            with self.subTest(field=field):
                record = self.inline_record()
                record['inline_values'][field] = value
                with self.assertRaises(RuntimeError):
                    perf.inline_values_readings(record)

    def test_coverage_is_an_explicit_scenario(self):
        import sys
        from unittest.mock import patch

        with patch.object(sys, 'argv', ['perf.py', 'coverage', 'perf-coverage']):
            self.assertEqual(perf.arguments().scenarios, ['perf-coverage'])
        self.assertNotIn('perf-coverage', perf.SCENARIOS)

    def test_coverage_readings_take_the_p95(self):
        values = perf.coverage_readings(self.coverage_record())
        self.assertEqual(values, {
            'coverage_apply_p95': 18, 'coverage_tree_scroll_frame_p95': 284,
            'coverage_gutter_scroll_frame_p95': 284,
        })
        rows, missed = perf.compare({}, values | {'inline_values_scroll_frame_p95': 11})
        self.assertFalse(missed)
        self.assertIn('coverage_apply_p95 | informational | 18.000 ms | informational; above report threshold 16 ms', rows)
        self.assertIn('inline_values_scroll_frame_p95 | informational | 11.000 ms | informational; above report threshold 10 ms', rows)

    def test_coverage_rejects_too_few_files_or_samples(self):
        for field, value in [('file_count', 19_999), ('folder_count', 999),
                             ('apply_ms', [1] * 19), ('tree_scroll_ms', [1] * 299),
                             ('gutter_scroll_ms', [1] * 299), ('complete', 1),
                             ('apply_ms', [1] * 19 + [float('nan')])]:
            with self.subTest(field=field):
                record = self.coverage_record()
                record['coverage'][field] = value
                with self.assertRaises(RuntimeError):
                    perf.coverage_readings(record)


class FrameworksTests(unittest.TestCase):
    def test_live_svelte_scene_uses_the_prepared_local_launcher(self):
        import subprocess
        import sys
        import tempfile
        from unittest.mock import patch

        with patch.dict(sys.modules, {'perf': perf}):
            import shots
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fixtures = root / 'fixtures'
            sample = fixtures / 'svelte-sample/src/lib'
            sample.mkdir(parents=True)
            (sample / 'Counter.svelte').write_text('<p>Counter</p>')
            modules = fixtures / 'frameworks-live/svelte/node_modules'
            server = modules / 'svelte-language-server/bin/server.js'
            server.parent.mkdir(parents=True)
            server.write_text('#!/bin/sh\nprintf "ready\\n"\n')
            server.chmod(0o755)
            bin_dir = modules / '.bin'
            bin_dir.mkdir()
            (bin_dir / 'svelteserver').symlink_to('../svelte-language-server/bin/server.js')
            clean_env = {'PATH': '/usr/bin:/bin'}

            with patch.object(shots, 'ROOT', root):
                live = shots.scene_project('fw-svelte-server-live', root / 'live')
                static = shots.scene_project('fw-svelte-highlight', root / 'static')

            self.assertEqual((live / 'src/lib/Counter.svelte').read_text(), '<p>Counter</p>')
            launcher = live / 'node_modules/.bin/svelteserver'
            self.assertEqual(launcher.resolve(), server.resolve())
            self.assertEqual(subprocess.check_output([launcher], env=clean_env, text=True), 'ready\n')
            self.assertFalse((static / 'node_modules').exists())

    def test_frameworks_scenario_is_opt_in(self):
        import sys
        from unittest.mock import patch

        self.assertNotIn('perf-frameworks', perf.SCENARIOS)
        with patch.object(sys, 'argv', ['perf.sh', 'frameworks', 'perf-frameworks']):
            self.assertEqual(perf.arguments().scenarios, ['perf-frameworks'])
        self.assertEqual(perf.frameworks_readings(None), {
            'sfc_split_parse_ms': None, 'sfc_vue_scroll_frame_p95': None,
            'sfc_vue_keystroke_p95': None, 'sfc_vue_keystroke_template_p95': None,
            'vue_structure_build_ms': None,
            'watchers_save_to_start_ms': None, 'watchers_console_stream_frame_p95': None,
            'alias_table_build_ms': None, 'alias_completion_enumerate_ms': None,
            'alias_reverse_usages_ms': None,
            'npm_hints_cacache_cold_ms': None, 'npm_hints_warm_recompute_ms': None,
            'npm_hints_keystroke_p95': None, 'npm_hints_ready_p95': None,
        })

    def test_frameworks_requires_all_submitted_phases(self):
        record = {'frameworks': {
            'complete': True, 'line_count': 20_000, 'cold_ms': 22,
            'scroll': list(range(1, 301)),
            'script_keys': list(range(1, 101)),
            'template_keys': list(range(101, 201)),
            'structure_ms': 25,
            'watchers_save_ms': 27, 'watchers_frames': list(range(1, 301)),
            'alias_table_ms': 3, 'alias_enumerate_ms': 4,
            'alias_reverse_ms': 5,
            'npm_cold_ms': 15, 'npm_warm_ms': 2, 'npm_keys': list(range(1, 101)),
            'npm_ready': list(range(101, 201)),
        }}
        values = perf.frameworks_readings(record)
        self.assertEqual(values, {
            'sfc_split_parse_ms': 22, 'sfc_vue_scroll_frame_p95': 285,
            'sfc_vue_keystroke_p95': 95, 'sfc_vue_keystroke_template_p95': 195,
            'vue_structure_build_ms': 25,
            'watchers_save_to_start_ms': 27, 'watchers_console_stream_frame_p95': 285,
            'alias_table_build_ms': 3, 'alias_completion_enumerate_ms': 4,
            'alias_reverse_usages_ms': 5,
            'npm_hints_cacache_cold_ms': 15, 'npm_hints_warm_recompute_ms': 2,
            'npm_hints_keystroke_p95': 95, 'npm_hints_ready_p95': 195,
        })
        rows, missed = perf.compare({}, values)
        self.assertIn('sfc_vue_keystroke_template_p95 | informational | 195.000 ms | informational', rows)
        self.assertIn('npm_hints_ready_p95 | informational | 195.000 ms | informational', rows)
        self.assertFalse(missed)
        record['frameworks']['template_keys'].pop()
        with self.assertRaisesRegex(RuntimeError, 'sfc_vue_keystroke_template_p95.*100'):
            perf.frameworks_readings(record)
        record['frameworks']['template_keys'].append(200)
        del record['frameworks']['structure_ms']
        with self.assertRaisesRegex(RuntimeError, 'vue_structure_build_ms'):
            perf.frameworks_readings(record)
        record['frameworks']['structure_ms'] = 25
        record['frameworks']['watchers_frames'].pop()
        with self.assertRaisesRegex(RuntimeError, 'watchers_console_stream_frame_p95.*300'):
            perf.frameworks_readings(record)
        record['frameworks']['watchers_frames'].append(300)
        del record['frameworks']['watchers_save_ms']
        with self.assertRaisesRegex(RuntimeError, 'watchers_save_to_start_ms'):
            perf.frameworks_readings(record)
        record['frameworks']['watchers_save_ms'] = 27
        del record['frameworks']['alias_enumerate_ms']
        with self.assertRaisesRegex(RuntimeError, 'alias_completion_enumerate_ms'):
            perf.frameworks_readings(record)
        record['frameworks']['alias_enumerate_ms'] = 4
        del record['frameworks']['alias_reverse_ms']
        with self.assertRaisesRegex(RuntimeError, 'alias_reverse_usages_ms'):
            perf.frameworks_readings(record)
        record['frameworks']['alias_reverse_ms'] = 5
        record['frameworks']['npm_keys'].pop()
        with self.assertRaisesRegex(RuntimeError, 'npm_hints_keystroke_p95.*100'):
            perf.frameworks_readings(record)
        record['frameworks']['npm_keys'].append(100)
        record['frameworks']['npm_ready'].pop()
        with self.assertRaisesRegex(RuntimeError, 'npm_hints_ready_p95.*100'):
            perf.frameworks_readings(record)
        del record['frameworks']['npm_ready']
        self.assertIsNone(perf.frameworks_readings(record)['npm_hints_ready_p95'])
        del record['frameworks']['npm_warm_ms']
        with self.assertRaisesRegex(RuntimeError, 'npm_hints_warm_recompute_ms'):
            perf.frameworks_readings(record)

    def test_frameworks_keeps_both_npm_clocks_and_uses_readiness_for_sfc(self):
        import re

        driver = (perf.ROOT / 'crates/tempest/src/perf_driver.rs').read_text()
        self.assertTrue(re.search(
            r'let npm_typing = frameworks_typing\([^)]*Foundation::perf_npm_ready,', driver
        ), 'npm must use the submitted keystroke clock')
        self.assertTrue(re.search(
            r'Foundation::perf_sfc_ready,\s*\)\s*\.await\s*\.ready', driver
        ), 'Vue SFC must keep the readiness clock')
        self.assertTrue(re.search(
            r'samples\.ready\.push\(started\.elapsed\(\)\.as_secs_f64\(\) \* 1_000\.\);\s*'
            r'samples\s*\.submitted\s*\.push\(\s*'
            r'measurement::record\(\|record\| record\.keystroke_samples\[prior_keys\]\)', driver
        ), 'both clocks must sample the same dispatched key after the readiness wait')
        frameworks = (perf.ROOT / 'crates/tempest-ui/src/frameworks_perf.rs').read_text()
        self.assertIn('"npm_keys": npm_typing.submitted', frameworks)
        self.assertIn('"npm_ready": npm_typing.ready', frameworks)


class PythonTypingPerfTests(unittest.TestCase):
    def test_python_typing_scenario_is_opt_in(self):
        from unittest.mock import patch

        self.assertNotIn('perf-python-typing', perf.SCENARIOS)
        with patch.object(sys, 'argv', ['perf.sh', 'python', 'perf-python-typing']):
            self.assertEqual(perf.arguments().scenarios, ['perf-python-typing'])

    def test_python_typing_dispatches_from_the_next_frame(self):
        import re

        driver = (perf.ROOT / 'crates/tempest/src/perf_driver.rs').read_text()
        _, _, typing = driver.partition("fn run_python_typing<'a>(")
        typing = typing.split('\nfn ', 1)[0]
        frame = re.search(
            r'^([ ]*)window\.on_next_frame\(move \|window, cx\| \{\n(.*?)^\1\}\);',
            typing, re.MULTILINE | re.DOTALL,
        )
        self.assertIsNotNone(frame, 'Python typing must schedule a next-frame callback')
        self.assertIn('window.dispatch_keystroke(key, cx)', frame[2])

    def test_python_typing_requires_100_valid_submissions(self):
        workload = {'complete': True, 'line_count': 10_000, 'discovery': 'scene-seeded',
                    'keystrokes': list(range(100, 0, -1))}
        record = {'python_typing': workload}
        values = perf.python_typing_readings(record)
        self.assertEqual(values, {'python_keystroke_p95': 95})
        workload['keystrokes'].pop()
        with self.assertRaisesRegex(RuntimeError, '100 valid submissions'):
            perf.python_typing_readings(record)
        for invalid in (float('nan'), float('inf'), -1, True):
            workload['keystrokes'] = [1] * 99 + [invalid]
            with self.subTest(invalid=invalid), self.assertRaisesRegex(RuntimeError, '100 valid submissions'):
                perf.python_typing_readings(record)

    def test_python_typing_rejects_an_incomplete_record(self):
        self.assertEqual(perf.python_typing_readings(None), {'python_keystroke_p95': None})
        with self.assertRaisesRegex(RuntimeError, 'completed workload'):
            perf.python_typing_readings({})
        workload = {'complete': False, 'line_count': 10_000, 'discovery': 'scene-seeded',
                    'keystrokes': [1] * 100}
        with self.assertRaisesRegex(RuntimeError, 'completed workload'):
            perf.python_typing_readings({'python_typing': workload})
        workload.update(complete=True, discovery='PATH')
        with self.assertRaisesRegex(RuntimeError, 'discovery disabled'):
            perf.python_typing_readings({'python_typing': workload})

    def test_python_typing_is_gated_at_10_ms(self):
        name = 'python_keystroke_p95'
        limits = perf.load_targets(Path(__file__).with_name('perf-targets.txt'))
        self.assertEqual(limits.get(name), (10, 'ms'))
        for value, reading, verdict in (
            (None, 'n/a', 'NOT MEASURED'),
            (10, '10.000 ms', 'met'),
            (10.001, '10.001 ms', 'missed'),
        ):
            with self.subTest(value=value):
                rows, missed = perf.compare(limits, {name: value})
                self.assertEqual([row for row in rows if row.startswith(f'{name} |')],
                                 [f'{name} | 10 ms | {reading} | {verdict}'])
                self.assertEqual(missed, verdict == 'missed')


class RustTests(unittest.TestCase):
    def record(self):
        return {'rust': {
            'complete': True,
            'line_count': 50_010,
            'typing': {'submitted_ms': [0] * 94 + [11] + [50] * 5},
            'structure': {
                'outline_build_ms': 25, 'adopt_ms': 8,
                'filter_ms': [0] * 94 + [149] + [455] * 5,
            },
        }}

    def test_rust_scenario_is_opt_in_with_the_frameworks_process_limit(self):
        import sys
        from unittest.mock import patch

        self.assertNotIn('perf-rust', perf.SCENARIOS)
        with patch.object(sys, 'argv', ['perf.sh', 'rust', 'perf-rust']):
            self.assertEqual(perf.arguments().scenarios, ['perf-rust'])
        self.assertEqual(perf.process_limit('perf-rust'), 180)
        self.assertEqual(perf.process_limit('perf-rust'), perf.process_limit('perf-frameworks'))

    def test_gates_rust_editor_typing_and_reports_structure_timings(self):
        values = perf.rust_readings(self.record())
        self.assertEqual(values, {
            'rust_keystroke_p95': 11,
            'rust_outline_build_ms': 25,
            'rust_structure_adopt_ms': 8,
            'rust_structure_filter_p95': 149,
        })
        limits = perf.load_targets(perf.ROOT / 'scripts/perf-targets.txt')
        self.assertEqual(values.keys() & limits.keys(), {'rust_keystroke_p95'})
        self.assertEqual(limits['rust_keystroke_p95'], (10, 'ms'))
        rows, missed = perf.compare(limits, values)
        self.assertTrue(missed)
        self.assertEqual([row for row in rows if row.startswith('rust_keystroke_p95 |')],
                         ['rust_keystroke_p95 | 10 ms | 11.000 ms | missed'])
        self.assertIn('rust_structure_filter_p95 | 150 ms (report only) | 149.000 ms | within report threshold', rows)
        self.assertIn('rust_outline_build_ms | informational | 25.000 ms | informational', rows)
        self.assertIn('rust_structure_adopt_ms | informational | 8.000 ms | informational', rows)
        self.assertIn('rust_physical_key_p95 | 10 ms (report only) | n/a | pending user run', rows)
        self.assertEqual(perf.rust_readings(None), dict.fromkeys(values))
        rows, missed = perf.compare(limits, {
            **values, 'rust_keystroke_p95': 10, 'rust_structure_filter_p95': 151,
        })
        self.assertFalse(missed)
        self.assertIn('rust_keystroke_p95 | 10 ms | 10.000 ms | met', rows)
        self.assertIn('rust_structure_filter_p95 | 150 ms (report only) | 151.000 ms | above report threshold', rows)

    def test_rejects_incomplete_or_invalid_rust_workloads(self):
        for mutate, message in [
            (lambda r: r.clear(), 'completed workload'),
            (lambda r: r['rust'].update(complete=1), 'completed workload'),
            (lambda r: r['rust'].update(line_count=49_999), '50,000 Rust source lines'),
            (lambda r: r['rust'].pop('typing'), 'rust_keystroke_p95 requires at least 100 valid samples'),
            (lambda r: r['rust']['typing']['submitted_ms'].pop(), 'rust_keystroke_p95 requires at least 100 valid samples'),
            (lambda r: r['rust']['structure']['filter_ms'].pop(), 'rust_structure_filter_p95 requires at least 100 valid samples'),
            (lambda r: r['rust']['structure'].update(filter_ms=[0] * 99 + [True]), 'rust_structure_filter_p95'),
            (lambda r: r['rust']['structure'].pop('outline_build_ms'), 'rust_outline_build_ms requires a valid timing'),
            (lambda r: r['rust']['structure'].update(adopt_ms=float('inf')), 'rust_structure_adopt_ms requires a valid timing'),
        ]:
            with self.subTest(message=message):
                record = self.record()
                mutate(record)
                with self.assertRaisesRegex(RuntimeError, message):
                    perf.rust_readings(record)

    def test_rust_run_set_requires_the_prepared_fixture_and_routes_it(self):
        import tempfile
        from types import SimpleNamespace
        from unittest.mock import patch

        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        fixture = root / 'fixtures/rust-sample'
        (root / 'scripts').mkdir()
        (root / 'scripts/perf-targets.txt').touch()
        display = display_snapshot('Display', 5, '1440 x 900 @ 100Hz')
        options = SimpleNamespace(snippet_only=False, diagnostic=False, guard_smoke=False,
                                  scenarios=['perf-rust'], file=None, memory_kind=None)
        identity = {'binary': '/frozen/tempest', 'sha256': '1234'}
        with patch.object(perf, 'ROOT', root), patch.object(perf, 'LARGE', root / 'absent'), \
                patch.object(perf, 'command', return_value=display), \
                patch.object(perf, 'run', return_value=self.record()) as launch:
            with self.assertRaisesRegex(perf.NotRun, 'Run fixtures/rust-sample/prepare.sh first'):
                perf.run_set(root, options.scenarios, identity, None, options)
            launch.assert_not_called()
            (fixture / 'perf').mkdir(parents=True)
            (fixture / 'perf/large.rs').touch()
            table, missed = perf.run_set(root, options.scenarios, identity, None, options)
            self.assertFalse(missed)
            self.assertIn('rust_structure_filter_p95 | 150 ms (report only) | 149.000 ms', table)
            options.diagnostic = True
            result = perf.run_set(root, options.scenarios, identity, None, options)
            self.assertEqual(result['record'], self.record())
        self.assertEqual([call.args[:2] for call in launch.call_args_list],
                         [('perf-rust', fixture)] * 4)

    def test_rust_attempt_copies_the_fixture_and_extracts_exactly_one_stderr_record(self):
        import os
        import shlex
        import tempfile
        from unittest.mock import patch

        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        fixture = root / 'rust-sample'
        (fixture / 'perf').mkdir(parents=True)
        (fixture / 'target').mkdir()
        (fixture / 'perf/large.rs').write_text('source fixture\n')
        binary = root / 'tempest'
        script = """#!/bin/sh
set -eu
test "$1" != "${0%/*}/rust-sample"
test "$(/bin/cat "$1/perf/large.rs")" = 'source fixture'
test ! -e "$1/target"
test "$(/bin/cat "$TMPDIR/trust.json")" = '[]'
printf '%s\n' "$1"
printf '%s\n' 'tempest-measure-json {"submission_errors":[]}' >&2
"""
        payload = 'tempest-perf-rust-json ' + json.dumps(self.record()['rust'])
        state = {'hid_at_ns': 1, 'hid_idle_ns': 1}
        with patch.dict(os.environ, {}, clear=True), \
                patch.object(perf, 'preflight', return_value=state), \
                patch.object(perf, 'launch_snapshot', return_value=state), \
                patch.object(perf, 'guarded_wait', side_effect=lambda process, *_: process.wait()):
            for count in (0, 1, 2):
                with self.subTest(count=count):
                    binary.write_text(script + ''.join(
                        f"printf '%s\\n' {shlex.quote(payload)} >&2\n" for _ in range(count)))
                    binary.chmod(0o700)
                    log = root / f'run-{count}.log'
                    identity = {'binary': str(binary)}
                    if count != 1:
                        with self.assertRaisesRegex(RuntimeError, 'requires exactly one workload record'):
                            perf.run('perf-rust', fixture, log, identity)
                        continue
                    record = perf.run('perf-rust', fixture, log, identity)
                    self.assertEqual(record['rust'], self.record()['rust'])
                    copy_path = Path(log.with_suffix('.stdout').read_text().strip())
                    self.assertNotEqual(copy_path, fixture)
                    self.assertFalse(copy_path.exists())
                    self.assertTrue((fixture / 'target').is_dir())


if __name__ == '__main__':
    import sys

    if sys.argv[1:2] == ['--check-foreground-trace']:
        import argparse
        import json

        parser = argparse.ArgumentParser()
        parser.add_argument('--check-foreground-trace', type=Path, required=True)
        parser.add_argument('target_pid', type=int)
        parser.add_argument('--next-pid', type=int)
        args = parser.parse_args()
        with args.check_foreground_trace.open() as trace:
            check_foreground_trace(map(json.loads, trace), args.target_pid, args.next_pid)
        print('foreground trace matches the observed activation')
    else:
        unittest.main()

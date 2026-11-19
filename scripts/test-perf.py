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


if __name__ == '__main__':
    unittest.main()

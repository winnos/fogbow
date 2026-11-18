"""Comparator checks use supplied readings; native scenario evidence remains app-owned."""
import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location('perf', Path(__file__).with_name('perf.py'))
perf = importlib.util.module_from_spec(spec)
spec.loader.exec_module(perf)


class ComparatorTests(unittest.TestCase):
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


if __name__ == '__main__':
    unittest.main()

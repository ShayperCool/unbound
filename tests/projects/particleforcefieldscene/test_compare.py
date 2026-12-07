#!/usr/bin/env python3
"""Unit tests for compare.py."""
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import compare  # noqa: E402


class CompareTests(unittest.TestCase):
    def test_exact_and_within_tolerance_pass(self):
        ref = {'a': [1.0, 2.0], 'complete': [1]}
        cand = {'a': [1.0001, 2.0002], 'complete': [1]}
        passing, failures = compare.compare(ref, cand)
        self.assertEqual(passing, 2)
        self.assertEqual(failures, [])

    def test_missing_extra_length_and_value_failures_all_reported(self):
        ref = {'only_ref': [1.0], 'len': [1.0, 2.0], 'val': [1.0, 2.0], 'complete': [1]}
        cand = {'only_cand': [1.0], 'len': [1.0], 'val': [1.0, 2.5], 'complete': [1]}
        passing, failures = compare.compare(ref, cand)
        self.assertEqual(passing, 1)
        by_key = {k: reason for k, reason, _, _ in failures}
        self.assertEqual(by_key, {
            'only_ref': 'missing',
            'only_cand': 'extra',
            'len': 'length 2 != 1',
            'val': 'values at 1',
        })

    def test_incomplete_file_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp)/'bad.jsonl'
            p.write_text(json.dumps({'key': 'a', 'value': [1]}) + '\n')
            with self.assertRaises(ValueError):
                compare.read(p)


if __name__ == '__main__':
    unittest.main()

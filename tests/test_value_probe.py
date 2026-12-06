"""value_probe.same: numbers within the tolerance, equal numbers and NaNs match; normalized texts.

    python3 tests/test_value_probe.py
"""
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from value_probe import normalized, same  # noqa: E402

INF = float('inf')
NAN = float('nan')


class SameTests(unittest.TestCase):
    def test_normalized_rewrites_texts_inside_lists_and_objects_only(self):
        upper = str.upper
        self.assertEqual(normalized('ab', upper), 'AB')
        self.assertEqual(normalized(['a', {'k': 'b', 'n': 1}], upper), ['A', {'k': 'B', 'n': 1}])
        self.assertEqual(normalized(1.5, upper), 1.5)

    def test_numbers_within_the_tolerance(self):
        self.assertTrue(same(1.0, 1.0001, 2e-4))
        self.assertFalse(same(1.0, 1.001, 2e-4))
        self.assertTrue(same(3, 3.0, 0))

    def test_equal_infinities_match_and_others_do_not(self):
        self.assertTrue(same(INF, INF, 2e-4))
        self.assertTrue(same(-INF, -INF, 0))
        self.assertTrue(same([[INF, INF, INF], [0, 0, 0]], [[INF, INF, INF], [0, 0, 0]], 2e-4))
        self.assertFalse(same(INF, -INF, 2e-4))
        self.assertFalse(same(INF, 3.4e38, 2e-4))
        self.assertFalse(same(INF, NAN, 2e-4))

    def test_nan_matches_nan_only(self):
        self.assertTrue(same(NAN, NAN, 0))
        self.assertFalse(same(NAN, 0.0, 1.0))

    def test_booleans_take_no_tolerance(self):
        self.assertFalse(same(True, False, 1.0))
        self.assertTrue(same(False, False, 0))

    def test_gate_refreshes_display_env_before_running_engine(self):
        import contextlib
        import io
        import json
        import tempfile
        from unittest import mock
        import value_probe
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            probe = root/'probe'
            ref = probe/'Reference/unity-6000.0.71f1'
            ref.mkdir(parents=True)
            (ref/'values.jsonl').write_text(json.dumps({'k': 'a', 'v': 1}) + '\n' + json.dumps({'k': 'complete', 'v': True}) + '\n')
            seen = {}

            def fake_run(command, env, stdout, stderr):
                seen['env'] = dict(env)
                out = Path(env['TEST_PROBE_OUT'])
                (out/'values.jsonl').write_text((ref/'values.jsonl').read_text())
                return mock.Mock(returncode=0)

            with mock.patch.object(value_probe, 'run_root', return_value=root/'run'), \
                 mock.patch.object(value_probe, 'assemble', return_value=root/'proj'), \
                 mock.patch.object(value_probe, 'reference_dir', return_value=ref), \
                 mock.patch.object(value_probe, 'refresh_display_env',
                                   return_value={'DISPLAY': ':0', 'XAUTHORITY': '/live/auth'}) as refresh, \
                 mock.patch.object(value_probe.subprocess, 'run', side_effect=fake_run), \
                 contextlib.redirect_stdout(io.StringIO()):
                code = value_probe.gate(probe, 'TEST_PROBE_OUT', 'lbl', 0, ['--frames', '1'])
            self.assertEqual(code, 0)
            refresh.assert_called_once()
            self.assertEqual(seen['env']['XAUTHORITY'], '/live/auth')


if __name__ == '__main__':
    unittest.main()

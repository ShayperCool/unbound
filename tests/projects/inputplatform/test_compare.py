import copy
from pathlib import Path
import unittest
from compare import read, compare, compare_fields


class ComparatorTests(unittest.TestCase):
    def setUp(self):
        self.reference = read(Path(__file__).parent/'Reference/unity-6000.0.71f1/xvfb/values.jsonl')
        self.candidate = copy.deepcopy(self.reference)

    def test_matching_record(self):
        self.assertEqual([], compare(self.reference, self.candidate))

    def test_missing_extra_and_raw_failures_remain_visible(self):
        del self.candidate['clipboard.empty']
        self.candidate['extra'] = True
        self.candidate['clipboard.external'] = 'wrong'
        errors = compare(self.reference, self.candidate)
        self.assertEqual(3, len(errors))
        self.assertTrue(any('clipboard.empty' in error for error in errors))
        self.assertTrue(any('extra' in error for error in errors))
        self.assertTrue(any('clipboard.external' in error for error in errors))

    def test_window_offset_is_allowed_but_displacement_is_checked(self):
        for key in self.candidate:
            if key.startswith('warp.'):
                self.candidate[key] = [value + 100 for value in self.candidate[key]]
        self.assertEqual([], compare(self.reference, self.candidate))
        self.candidate['warp.240.legacy'][0] += 2
        self.assertTrue(compare(self.reference, self.candidate))

    def test_wrong_host_ratio_and_density_fail(self):
        self.candidate['mainWindowDisplayInfo'][4] = 1000
        self.candidate['dpi'] = 96
        self.assertEqual(3, len(compare(self.reference, self.candidate)))

    def test_nonfinite_pointer_fails(self):
        self.candidate['warp.240.legacy'] = [float('nan'), float('nan')]
        self.candidate['warp.240.mouse'] = self.candidate['warp.240.legacy']
        self.assertTrue(compare(self.reference, self.candidate))

    def test_macos_clipboard_references_match_and_catch_differences(self):
        ref_dir = Path(__file__).parent/'Reference/unity-6000.0.71f1'
        windowed = read(ref_dir/'macos-clipboard/values.jsonl')
        batch = read(ref_dir/'macos-clipboard-batch/values.jsonl')
        self.assertEqual([], compare_fields(windowed, batch))
        mutated = copy.deepcopy(windowed)
        mutated['clipboard.clear'] = 'stale'
        del mutated['clipboard.nontext']
        errors = compare_fields(windowed, mutated)
        self.assertEqual(2, len(errors))
        self.assertTrue(any('clipboard.clear' in e for e in errors))
        self.assertTrue(any('clipboard.nontext' in e for e in errors))

    def test_macos_clipboard_restore_preserves_newer_external_copy(self):
        import macos_clipboard

        restored = []
        self.assertTrue(
            macos_clipboard.restore_if_unchanged(
                [('public.utf8-plain-text', b'before')],
                expected_change_count=42,
                get_change_count=lambda: 42,
                restore=lambda s: restored.append(s),
            )
        )
        self.assertEqual(1, len(restored))

        # If another process copied after the probe's final write, changeCount advances and we must not overwrite it.
        restored.clear()
        self.assertFalse(
            macos_clipboard.restore_if_unchanged(
                [('public.utf8-plain-text', b'before')],
                expected_change_count=42,
                get_change_count=lambda: 43,
                restore=lambda s: restored.append(s),
            )
        )
        self.assertEqual([], restored)

        # If the engine stalls after a tracked GUIUtility write (changeCount 40 -> 41), cleanup still restores.
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            cc_file = Path(tmp)/'last-change-count.txt'
            cc_file.write_text('41\n', encoding='utf-8')
            expected = macos_clipboard.read_recorded_change_count(cc_file, fallback=40)
            self.assertEqual(41, expected)
            self.assertTrue(
                macos_clipboard.restore_if_unchanged(
                    [('public.utf8-plain-text', b'before')],
                    expected_change_count=expected,
                    get_change_count=lambda: 41,
                    restore=lambda s: restored.append(s),
                )
            )
            self.assertEqual(1, len(restored))

    def test_macos_warp_reference_matches_and_catches_differences(self):
        import macos_warp

        ref = read(Path(__file__).parent/'Reference/unity-6000.0.71f1/macos-warp/values.jsonl')
        cand = copy.deepcopy(ref)
        self.assertEqual([], macos_warp.compare_windowed(ref, cand))

        # 1px fractional quantization difference (e.g. 2x Retina display) is accepted for frac only.
        cand_retina = copy.deepcopy(ref)
        cand_retina['warp.frac.next.legacy'] = [180, 112]
        cand_retina['warp.frac.next.mouse'] = [180, 112]
        cand_retina['warp.frac.settled.legacy'] = [180, 112]
        cand_retina['warp.frac.settled.mouse'] = [180, 112]
        self.assertEqual([], macos_warp.compare_windowed(ref, cand_retina))

        # >1px error on frac fails, and any error on integer/outside-window/locked/delta fails.
        cand_bad_frac = copy.deepcopy(cand_retina)
        cand_bad_frac['warp.frac.next.legacy'] = [180, 113]
        cand_bad_frac['warp.frac.next.mouse'] = [180, 113]
        cand_bad_frac['warp.frac.settled.legacy'] = [180, 113]
        cand_bad_frac['warp.frac.settled.mouse'] = [180, 113]
        self.assertTrue(macos_warp.compare_windowed(ref, cand_bad_frac))

        # Simultaneous integer and fractional mismatches are both reported (no short-circuiting).
        cand_both = copy.deepcopy(cand_bad_frac)
        cand_both['warp.in1.next.legacy'] = [121, 80]
        both_errors = macos_warp.compare_windowed(ref, cand_both)
        self.assertTrue(any('warp.in1.next.legacy' in e for e in both_errors))
        self.assertTrue(any('warp.frac.next.legacy' in e for e in both_errors))
        self.assertTrue(any('warp.frac.settled.legacy' in e for e in both_errors))

        # Deleting one fractional key must NOT hide a wrong value in another fractional key.
        cand_missing_plus_wrong = copy.deepcopy(ref)
        del cand_missing_plus_wrong['warp.frac.next.legacy']
        cand_missing_plus_wrong['warp.frac.settled.legacy'] = [0, 0]
        mpw_errors = macos_warp.compare_windowed(ref, cand_missing_plus_wrong)
        self.assertTrue(any('warp.frac.next.legacy' in e and 'missing' in e for e in mpw_errors), mpw_errors)
        self.assertTrue(any('warp.frac.settled.legacy' in e and '[0, 0]' in e for e in mpw_errors), mpw_errors)

        # A lone missing fractional key is reported once (not duplicated).
        cand_missing_frac = copy.deepcopy(ref)
        del cand_missing_frac['warp.frac.next.legacy']
        missing_errors = macos_warp.compare_windowed(ref, cand_missing_frac)
        self.assertEqual(1, len(missing_errors))
        self.assertIn('warp.frac.next.legacy', missing_errors[0])

        cand_bad = copy.deepcopy(ref)
        cand_bad['warp.outNegX.next.legacy'] = [0, 80]
        cand_bad['warp.lockedIn1.next.delta'] = [10, 0]
        del cand_bad['warp.afterUnlock.settled.mouse']
        errors = macos_warp.compare_windowed(ref, cand_bad)
        self.assertEqual(3, len(errors))
        self.assertTrue(any('warp.outNegX.next.legacy' in e for e in errors))
        self.assertTrue(any('warp.lockedIn1.next.delta' in e for e in errors))
        self.assertTrue(any('warp.afterUnlock.settled.mouse' in e for e in errors))

        # Malformed/non-list/bool/NaN fractional coordinates must report failures without raising TypeError.
        for bad_val in (None, 42, ['bad', 1], [True, 1], [float('nan'), 1]):
            cand_malformed = copy.deepcopy(ref)
            for k in ('warp.frac.next.legacy', 'warp.frac.next.mouse', 'warp.frac.settled.legacy', 'warp.frac.settled.mouse'):
                cand_malformed[k] = bad_val
            malformed_errors = macos_warp.compare_windowed(ref, cand_malformed)
            self.assertTrue(any('warp.frac' in e for e in malformed_errors), f'bad_val={bad_val!r}: {malformed_errors}')

    def test_macos_warp_host_verify_checks_hidpi_scale_and_locked_motion(self):
        import macos_warp

        good = {
            'hidpi.available': True,
            'hidpi.scale': 2.0,
            'hidpi.screen': [1280, 720],
            'hidpi.in1.next.legacy': [120, 80],
            'hidpi.in1.next.mouse': [120, 80],
            'hidpi.in1.next.delta': [0, 0],
            'hidpi.in1.next.legacyDelta': [0, 0],
            'hidpi.in1.hostPoints': [-1372, 120],
            'hidpi.in2.next.legacy': [240, 140],
            'hidpi.in2.next.mouse': [240, 140],
            'hidpi.in2.next.delta': [0, 0],
            'hidpi.in2.next.legacyDelta': [0, 0],
            'hidpi.in2.hostPoints': [-1312, 150],
            'hidpi.outNegX.next.legacy': [-40, 80],
            'hidpi.outNegX.next.mouse': [-40, 80],
            'hidpi.outNegX.next.delta': [0, 0],
            'hidpi.outNegX.next.legacyDelta': [0, 0],
            'hidpi.outNegX.hostPoints': [-1452, 120],
            'unlockedMotion.after.legacy': [260, 152],
            'unlockedMotion.after.mouse': [260, 152],
            'unlockedMotion.after.delta': [20, 12],
            'unlockedMotion.after.legacyDelta': [20, 12],
            'confinedWarp.lock': 2,
            'confinedWarp.legacy': [180, 100],
            'confinedWarp.mouse': [180, 100],
            'sameFrameLocked.lock': 1,
            'sameFrameLocked.legacy': [160, 96],
            'sameFrameLocked.mouse': [160, 96],
            'lockedMotion.warped.legacy': [200, 110],
            'lockedMotion.warped.mouse': [200, 110],
            'lockedMotion.warped.delta': [0, 0],
            'lockedMotion.warped.legacyDelta': [0, 0],
            'lockedMotion.warped.lock': 1,
            'lockedMotion.after.lock': 1,
            'lockedMotion.after.legacy': [200, 110],
            'lockedMotion.after.mouse': [200, 110],
            'lockedMotion.after.delta': [12, 7],
            'lockedMotion.after.legacyDelta': [12, 7],
            'lockedMotion.second.delta': [5, 3],
            'lockedMotion.second.legacyDelta': [5, 3],
            'lockedMotion.zeroEvent.delta': [30, 15],
            'lockedMotion.zeroEvent.legacyDelta': [30, 15],
            'lockedMotion.afterZero.delta': [7, 4],
            'lockedMotion.afterZero.legacyDelta': [7, 4],
            'hostVerify.logs': [],
            'complete': True,
        }
        self.assertEqual([], macos_warp.verify_host_capture(good))

        # Retina-first launch (`--size 640x360` starting and staying on a 2x display) is valid.
        retina_first = copy.deepcopy(good)
        retina_first['hidpi.screen'] = [640, 360]
        self.assertEqual([], macos_warp.verify_host_capture(retina_first))

        # Hard-coded 1.0 scale at AppKit call site doubles host point displacement -> fails.
        bad_scale = copy.deepcopy(good)
        bad_scale['hidpi.in2.hostPoints'] = [-1252, 180]
        self.assertTrue(any('hostPoints' in e for e in macos_warp.verify_host_capture(bad_scale)))

        # Re-associated or dropped locked motion fails.
        bad_locked = copy.deepcopy(good)
        bad_locked['lockedMotion.after.delta'] = [0, 0]
        self.assertTrue(any('lockedMotion.after.delta' in e for e in macos_warp.verify_host_capture(bad_locked)))

        # Missing key + corrupted value + invalid hidpi.screen + unexpected extra key are ALL reported together.
        bad_concurrent = copy.deepcopy(good)
        del bad_concurrent['lockedMotion.second.delta']
        bad_concurrent['lockedMotion.after.delta'] = [99, 99]
        bad_concurrent['hidpi.screen'] = [800, 600]
        bad_concurrent['unexpected.extra'] = 123
        concurrent_errors = macos_warp.verify_host_capture(bad_concurrent)
        self.assertTrue(any('lockedMotion.second.delta' in e and 'missing' in e for e in concurrent_errors), concurrent_errors)
        self.assertTrue(any('lockedMotion.after.delta' in e for e in concurrent_errors), concurrent_errors)
        self.assertTrue(any('hidpi.screen' in e for e in concurrent_errors), concurrent_errors)
        self.assertTrue(any('unexpected.extra' in e for e in concurrent_errors), concurrent_errors)

        # Invalid hidpi.scale does not hide other failures.
        bad_scale_and_delta = copy.deepcopy(good)
        bad_scale_and_delta['hidpi.scale'] = True
        bad_scale_and_delta['lockedMotion.after.delta'] = [0, 0]
        scale_errors = macos_warp.verify_host_capture(bad_scale_and_delta)
        self.assertTrue(any('hidpi.scale' in e for e in scale_errors), scale_errors)
        self.assertTrue(any('lockedMotion.after.delta' in e for e in scale_errors), scale_errors)

        # Incomplete JSONL capture (missing or false complete) must STILL report concurrent wrong
        # delta, invalid screen size, and extra key instead of short-circuiting on `incomplete capture`.
        import json, tempfile
        with tempfile.TemporaryDirectory() as tmp:
            incomplete_host = copy.deepcopy(good)
            del incomplete_host['complete']
            incomplete_host['lockedMotion.after.delta'] = [99, 99]
            incomplete_host['hidpi.screen'] = [0, 0]
            incomplete_host['unexpected.extra'] = 'oops'
            host_path = Path(tmp)/'values.jsonl'
            host_path.write_text(
                ''.join(json.dumps({'k': k, 'v': v}) + '\n' for k, v in incomplete_host.items()),
                encoding='utf-8',
            )
            _, file_errors = macos_warp.evaluate_host_capture(host_path)
            self.assertTrue(any('incomplete capture' in e for e in file_errors), file_errors)
            self.assertTrue(any('lockedMotion.after.delta' in e for e in file_errors), file_errors)
            self.assertTrue(any('hidpi.screen' in e for e in file_errors), file_errors)
            self.assertTrue(any('unexpected.extra' in e for e in file_errors), file_errors)

            # Malformed non-string keys ({"k":[],"v":0}, {"k":42,"v":0}) must not raise TypeError
            # and nonzero engine exit (e.g. timeout 124) must still evaluate partial rows & CG trace.
            malformed_path = Path(tmp)/'malformed-host.jsonl'
            trace_path = Path(tmp)/'cg-trace.log'
            trace_path.write_text('warp 0.00 0.00\n', encoding='utf-8')
            malformed_path.write_text(
                '{"k":[],"v":0}\n'
                '{"k":42,"v":0}\n'
                + json.dumps({'k': 'hidpi.scale', 'v': 2.0}) + '\n'
                + json.dumps({'k': 'lockedMotion.after.delta', 'v': [99, 99]}) + '\n',
                encoding='utf-8',
            )
            _, timeout_errors = macos_warp.evaluate_host_capture(
                malformed_path, trace_log=trace_path, engine_exit=124, log_path=Path(tmp)/'unbound.log'
            )
            self.assertTrue(any('engine exit 124' in e for e in timeout_errors), timeout_errors)
            self.assertTrue(any('non-string key []' in e for e in timeout_errors), timeout_errors)
            self.assertTrue(any('non-string key 42' in e for e in timeout_errors), timeout_errors)
            self.assertTrue(any('lockedMotion.after.delta' in e for e in timeout_errors), timeout_errors)
            self.assertTrue(any('hidpi.screen' in e and 'missing' in e for e in timeout_errors), timeout_errors)
            self.assertTrue(any('cg-trace:' in e for e in timeout_errors), timeout_errors)

            # Same for an incomplete windowed parity capture with a wrong value, malformed key, and exit 124.
            ref = read(Path(__file__).parent/'Reference/unity-6000.0.71f1/macos-warp/values.jsonl')
            malformed_win_path = Path(tmp)/'malformed-win.jsonl'
            malformed_win_path.write_text(
                '{"k":[],"v":0}\n'
                '{"k":42,"v":0}\n'
                + json.dumps({'k': 'warp.in1.next.legacy', 'v': [0, 0]}) + '\n',
                encoding='utf-8',
            )
            _, win_timeout_errors = macos_warp.evaluate_windowed_capture(
                ref, malformed_win_path, engine_exit=124, log_path=Path(tmp)/'unbound.log'
            )
            self.assertTrue(any('engine exit 124' in e for e in win_timeout_errors), win_timeout_errors)
            self.assertTrue(any('non-string key []' in e for e in win_timeout_errors), win_timeout_errors)
            self.assertTrue(any('non-string key 42' in e for e in win_timeout_errors), win_timeout_errors)
            self.assertTrue(any('warp.in1.next.legacy' in e for e in win_timeout_errors), win_timeout_errors)
            self.assertTrue(any('missing' in e for e in win_timeout_errors), win_timeout_errors)
            incomplete_win = copy.deepcopy(ref)
            incomplete_win['complete'] = False
            incomplete_win['warp.in1.next.legacy'] = [0, 0]
            win_path = Path(tmp)/'windowed.jsonl'
            win_path.write_text(
                ''.join(json.dumps({'k': k, 'v': v}) + '\n' for k, v in incomplete_win.items()),
                encoding='utf-8',
            )
            _, win_errors = macos_warp.evaluate_windowed_capture(ref, win_path)
            self.assertTrue(any('incomplete capture' in e for e in win_errors), win_errors)
            self.assertTrue(any('warp.in1.next.legacy' in e for e in win_errors), win_errors)

            # Truncated mid-UTF-8 byte at EOF must not raise UnicodeDecodeError and must preserve
            # earlier valid rows, engine exit code, and CG trace diagnostics.
            trunc_path = Path(tmp)/'truncated.jsonl'
            trunc_trace = Path(tmp)/'trunc-trace.log'
            trunc_trace.write_text('warp 1.00 2.00\nwarp 3.00 4.00\nassoc 1\n', encoding='utf-8')
            trunc_path.write_bytes(
                (json.dumps({'k': 'lockedMotion.after.delta', 'v': [99, 99]}) + '\n').encode('utf-8')
                + b'{"k":"hostVerify.logs","v":["\xe2'
            )
            _, trunc_errors = macos_warp.evaluate_host_capture(
                trunc_path, trace_log=trunc_trace, engine_exit=124, log_path=Path(tmp)/'unbound.log'
            )
            self.assertTrue(any('engine exit 124' in e for e in trunc_errors), trunc_errors)
            self.assertTrue(any('invalid UTF-8' in e for e in trunc_errors), trunc_errors)
            self.assertTrue(any('lockedMotion.after.delta' in e for e in trunc_errors), trunc_errors)
            self.assertTrue(any('missing marker before_unlock' in e for e in trunc_errors), trunc_errors)
            self.assertTrue(any('did not cancel suppression' in e for e in trunc_errors), trunc_errors)

            # Duplicate rows (wrong followed by expected, OR expected followed by wrong) must report
            # BOTH the duplicate AND the failing value without overwriting/losing it.
            dup_wrong_first = Path(tmp)/'dup-wrong-first.jsonl'
            dup_lines = [json.dumps({'k': k, 'v': v}) for k, v in good.items() if k != 'complete']
            dup_lines.insert(0, json.dumps({'k': 'lockedMotion.after.delta', 'v': [99, 99]}))
            dup_lines.append(json.dumps({'k': 'complete', 'v': True}))
            dup_wrong_first.write_text('\n'.join(dup_lines) + '\n', encoding='utf-8')
            _, dup1_errors = macos_warp.evaluate_host_capture(dup_wrong_first)
            self.assertTrue(any('duplicate record' in e and 'lockedMotion.after.delta' in e for e in dup1_errors), dup1_errors)
            self.assertTrue(any('expected [12, 7], got [99, 99]' in e for e in dup1_errors), dup1_errors)

            dup_wrong_second = Path(tmp)/'dup-wrong-second.jsonl'
            dup2_lines = [json.dumps({'k': k, 'v': v}) for k, v in good.items() if k != 'complete']
            dup2_lines.append(json.dumps({'k': 'lockedMotion.after.delta', 'v': [88, 88]}))
            dup2_lines.append(json.dumps({'k': 'complete', 'v': True}))
            dup_wrong_second.write_text('\n'.join(dup2_lines) + '\n', encoding='utf-8')
            _, dup2_errors = macos_warp.evaluate_host_capture(dup_wrong_second)
            self.assertTrue(any('duplicate record' in e and 'lockedMotion.after.delta' in e for e in dup2_errors), dup2_errors)
            self.assertTrue(any('expected [12, 7], got [88, 88]' in e for e in dup2_errors), dup2_errors)

            # Duplicate hostPoints that break displacement must also report the displacement failure.
            dup_host_pts = Path(tmp)/'dup-host-pts.jsonl'
            dup_pts_lines = [json.dumps({'k': k, 'v': v}) for k, v in good.items() if k != 'complete']
            dup_pts_lines.append(json.dumps({'k': 'hidpi.in2.hostPoints', 'v': [-1252, 180]}))
            dup_pts_lines.append(json.dumps({'k': 'complete', 'v': True}))
            dup_host_pts.write_text('\n'.join(dup_pts_lines) + '\n', encoding='utf-8')
            _, dup_pts_errors = macos_warp.evaluate_host_capture(dup_host_pts)
            self.assertTrue(any('duplicate record' in e and 'hidpi.in2.hostPoints' in e for e in dup_pts_errors), dup_pts_errors)
            self.assertTrue(any('hostPoints displacement' in e for e in dup_pts_errors), dup_pts_errors)

            # Duplicate fractional value within 1px tolerance breaking backend & next-vs-settled agreement.
            dup_frac = Path(tmp)/'dup-frac.jsonl'
            dup_frac_lines = [json.dumps({'k': k, 'v': v}) for k, v in ref.items() if k != 'complete']
            dup_frac_lines.append(json.dumps({'k': 'warp.frac.next.legacy', 'v': [180, 112]}))
            dup_frac_lines.append(json.dumps({'k': 'complete', 'v': True}))
            dup_frac.write_text('\n'.join(dup_frac_lines) + '\n', encoding='utf-8')
            _, dup_frac_errors = macos_warp.evaluate_windowed_capture(ref, dup_frac)
            self.assertTrue(any('duplicate record' in e and 'warp.frac.next.legacy' in e for e in dup_frac_errors), dup_frac_errors)
            self.assertTrue(any('legacy [180, 112] != mouse [180, 111]' in e for e in dup_frac_errors), dup_frac_errors)
            self.assertTrue(any('next [180, 112] != settled [180, 111]' in e for e in dup_frac_errors), dup_frac_errors)

        # CoreGraphics call trace verification: unlocked & Confined warps re-associate;
        # same-frame Locked warp disassociates before warping and no locked warp re-associates.
        good_trace = [
            'warp -1372.00 1320.00', 'assoc 1',
            'warp -1312.00 1290.00', 'assoc 1',
            'warp -1452.00 1320.00', 'assoc 1',
            'warp -1342.00 1310.00', 'assoc 1',
            'assoc 0',
            'warp -1352.00 1312.00',
            'assoc 0',
            'warp -1332.00 1305.00',
            'warp -1362.00 1320.00',
            'marker before_unlock',
            'assoc 1',
        ]
        self.assertEqual([], macos_warp.verify_cg_trace(good_trace))
        # Unlocked warps omitting assoc 1 fail.
        self.assertTrue(macos_warp.verify_cg_trace([
            'warp -1372.00 1320.00',
            'warp -1312.00 1290.00',
            'warp -1452.00 1320.00',
            'warp -1342.00 1310.00',
            'assoc 0', 'warp -1352.00 1312.00', 'warp -1332.00 1305.00', 'warp -1362.00 1320.00',
            'marker before_unlock', 'assoc 1',
        ]))
        # Same-frame locked warp running BEFORE assoc 0 fails (only 2 warps while disassociated).
        self.assertTrue(macos_warp.verify_cg_trace([
            'warp -1372.00 1320.00', 'assoc 1',
            'warp -1312.00 1290.00', 'assoc 1',
            'warp -1452.00 1320.00', 'assoc 1',
            'warp -1342.00 1310.00', 'assoc 1',
            'warp -1352.00 1312.00', 'assoc 0',
            'warp -1332.00 1305.00', 'warp -1362.00 1320.00', 'marker before_unlock', 'assoc 1',
        ]))
        # Locked warp calling assoc 1 before before_unlock fails (even with no second assoc 1).
        self.assertTrue(macos_warp.verify_cg_trace([
            'warp -1372.00 1320.00', 'assoc 1',
            'warp -1312.00 1290.00', 'assoc 1',
            'warp -1452.00 1320.00', 'assoc 1',
            'warp -1342.00 1310.00', 'assoc 1',
            'assoc 0', 'warp -1352.00 1312.00', 'warp -1332.00 1305.00', 'warp -1362.00 1320.00',
            'assoc 1', 'marker before_unlock', 'assoc 1',
        ]))
        self.assertTrue(macos_warp.verify_cg_trace([
            'warp -1372.00 1320.00', 'assoc 1',
            'warp -1312.00 1290.00', 'assoc 1',
            'warp -1452.00 1320.00', 'assoc 1',
            'warp -1342.00 1310.00', 'assoc 1',
            'assoc 0', 'warp -1352.00 1312.00', 'warp -1332.00 1305.00', 'warp -1362.00 1320.00',
            'assoc 1', 'marker before_unlock',
        ]))
        # Ending disassociated after unlock (`marker before_unlock`, `assoc 1`, `assoc 0`) fails.
        end_locked_errors = macos_warp.verify_cg_trace([
            'warp -1372.00 1320.00', 'assoc 1',
            'warp -1312.00 1290.00', 'assoc 1',
            'warp -1452.00 1320.00', 'assoc 1',
            'warp -1342.00 1310.00', 'assoc 1',
            'assoc 0', 'warp -1352.00 1312.00', 'warp -1332.00 1305.00', 'warp -1362.00 1320.00',
            'marker before_unlock', 'assoc 1', 'assoc 0',
        ])
        self.assertTrue(any('ended disassociated' in e for e in end_locked_errors), end_locked_errors)

    def test_linux_warp_reference_matches_and_catches_differences(self):
        import linux_warp

        ref_path = Path(__file__).parent / 'Reference/unity-6000.0.71f1/linux-warp/values.jsonl'
        if not ref_path.is_file():
            self.skipTest('linux-warp reference not yet published')
        ref = read(ref_path)
        cand = copy.deepcopy(ref)
        # Normalize candidate to Unbound's zero-toolbar-offset geometry for exact candidate checks.
        cand['warp.in1.next.legacy'] = cand['warp.in1.next.mouse'] = [120, 80]
        cand['warp.in1.settled.legacy'] = cand['warp.in1.settled.mouse'] = [120, 80]
        cand['warp.in2.next.legacy'] = cand['warp.in2.next.mouse'] = [240, 140]
        cand['warp.in2.settled.legacy'] = cand['warp.in2.settled.mouse'] = [240, 140]
        cand['warp.fracPosLow.next.legacy'] = cand['warp.fracPosLow.next.mouse'] = [180, 111]
        cand['warp.fracPosLow.settled.legacy'] = cand['warp.fracPosLow.settled.mouse'] = [180, 111]
        cand['warp.fracPosHigh.next.legacy'] = cand['warp.fracPosHigh.next.mouse'] = [180, 111]
        cand['warp.fracPosHigh.settled.legacy'] = cand['warp.fracPosHigh.settled.mouse'] = [180, 111]
        cand['warp.fracNegLow.next.legacy'] = cand['warp.fracNegLow.next.mouse'] = [-41, -30]
        cand['warp.fracNegLow.settled.legacy'] = cand['warp.fracNegLow.settled.mouse'] = [-41, -30]
        cand['warp.fracNegHigh.next.legacy'] = cand['warp.fracNegHigh.next.mouse'] = [-41, -30]
        cand['warp.fracNegHigh.settled.legacy'] = cand['warp.fracNegHigh.settled.mouse'] = [-41, -30]
        cand['warp.outNegX.next.legacy'] = cand['warp.outNegX.next.mouse'] = [-40, 80]
        cand['warp.outNegX.settled.legacy'] = cand['warp.outNegX.settled.mouse'] = [-40, 80]
        cand['warp.outNegY.next.legacy'] = cand['warp.outNegY.next.mouse'] = [120, -30]
        cand['warp.outNegY.settled.legacy'] = cand['warp.outNegY.settled.mouse'] = [120, -30]
        cand['warp.outPosX.next.legacy'] = cand['warp.outPosX.next.mouse'] = [680, 140]
        cand['warp.outPosX.settled.legacy'] = cand['warp.outPosX.settled.mouse'] = [680, 140]
        cand['warp.outPosY.next.legacy'] = cand['warp.outPosY.next.mouse'] = [240, 400]
        cand['warp.outPosY.settled.legacy'] = cand['warp.outPosY.settled.mouse'] = [240, 400]
        cand['warp.backIn.next.legacy'] = cand['warp.backIn.next.mouse'] = [160, 100]
        cand['warp.backIn.settled.legacy'] = cand['warp.backIn.settled.mouse'] = [160, 100]
        cand['warp.samePos.next.legacy'] = cand['warp.samePos.next.mouse'] = [160, 100]
        cand['warp.samePos.settled.legacy'] = cand['warp.samePos.settled.mouse'] = [160, 100]
        cand['warp.reenter.next.legacy'] = cand['warp.reenter.next.mouse'] = [200, 180]
        cand['warp.reenter.settled.legacy'] = cand['warp.reenter.settled.mouse'] = [200, 180]
        cand['sameFrameLock.next.mouse'] = [320, 180]
        cand['sameFrameLock.next.x11'] = [600, 340]
        cand['locked.centerX11'] = [600, 340]
        cand['warp.preConfined.next.x11'] = cand['warp.preConfined.settled.x11'] = [400, 440]
        cand['warp.preConfined.next.delta'] = [-1170, -50]
        cand['warp.preConfined.next.legacyDelta'] = [-1170, -50]
        cand['warp.preConfined.next.axis'] = [-117, -5]
        cand['warp.preConfined.next.x11Delta'] = [-1170, 50]
        cand['warp.confinedIn.next.x11'] = cand['warp.confinedIn.settled.x11'] = [480, 400]
        cand['warp.confinedOutGV.next.x11'] = cand['warp.confinedOutGV.settled.x11'] = [960, 400]
        for k in ('lockedIn1', 'lockedIn2', 'lockedOut', 'lockedOutRoot'):
            cand[f'warp.{k}.next.legacy'] = cand[f'warp.{k}.next.mouse'] = [320, 180]
            cand[f'warp.{k}.settled.legacy'] = cand[f'warp.{k}.settled.mouse'] = [320, 180]
            cand[f'warp.{k}.next.x11'] = cand[f'warp.{k}.settled.x11'] = [600, 340]
        cand['warp.lockedIn1.next.delta'] = [-140, -90]
        cand['warp.lockedIn1.next.legacyDelta'] = [-35, -22.5]
        cand['warp.lockedIn1.next.axis'] = [-3.5, -2.25]
        cand['warp.lockedIn2.next.delta'] = [-20, -10]
        cand['warp.lockedIn2.next.legacyDelta'] = [-5, -2.5]
        cand['warp.lockedIn2.next.axis'] = [-0.5, -0.25]
        cand['warp.lockedOut.next.delta'] = [-350, -90]
        cand['warp.lockedOut.next.legacyDelta'] = [-87.5, -22.5]
        cand['warp.lockedOut.next.axis'] = [-8.75, -2.25]
        cand['warp.lockedOutRoot.next.delta'] = [-600, -90]
        cand['warp.lockedOutRoot.next.legacyDelta'] = [-150, -22.5]
        cand['warp.lockedOutRoot.next.axis'] = [-15, -2.25]
        cand['warp.afterUnlock.next.legacy'] = cand['warp.afterUnlock.next.mouse'] = [150, 110]
        cand['warp.afterUnlock.settled.legacy'] = cand['warp.afterUnlock.settled.mouse'] = [150, 110]
        cand['warp.afterUnlock.next.x11'] = cand['warp.afterUnlock.settled.x11'] = [430, 410]
        cand['warp.afterUnlock.next.delta'] = [-170, -70]
        cand['warp.afterUnlock.next.legacyDelta'] = [-170, -70]
        cand['warp.afterUnlock.next.axis'] = [-17, -7]
        cand['warp.afterUnlock.next.x11Delta'] = [-170, 70]
        self.assertEqual([], linux_warp.compare_windowed(ref, cand))

        # Catch missing key, wrong locked scaling, wrong locked outside delta, non-empty logs,
        # non-excluded geometry-independent keys (in1.delta, outWindow.x11Delta, preLock.delta),
        # and malformed/NaN/None excluded fields (lockedOutRoot, lockedOut.legacy, afterUnlock.axis, preConfined.x11Delta).
        bad = copy.deepcopy(cand)
        del bad['lockedMotion1.next.delta']
        bad['warp.in1.next.delta'] = [0, 0]
        bad['warp.outWindow.next.x11Delta'] = [0, 0]
        bad['warp.preLock.next.delta'] = [float('nan'), float('nan')]
        bad['warp.lockedIn1.next.legacyDelta'] = [-140, -90]
        bad['warp.lockedOut.next.delta'] = [-320, -90]
        bad['warp.lockedOut.next.legacy'] = [999, 999]
        bad['warp.lockedOutRoot.next.delta'] = [float('nan'), float('nan')]
        bad['warp.lockedOutRoot.next.legacyDelta'] = None
        bad['warp.afterUnlock.next.axis'] = [999, 999]
        bad['warp.preConfined.next.x11Delta'] = [0, 0]
        bad['warp.logs'] = ['Warning: outside window']
        errors = linux_warp.compare_windowed(ref, bad)
        for needle in (
            'lockedMotion1.next.delta',
            'warp.in1.next.delta',
            'warp.outWindow.next.x11Delta',
            'warp.preLock.next.delta',
            'warp.lockedIn1.next.legacyDelta',
            'lockedOut-lockedIn1',
            'warp.lockedOut.next.legacy',
            'warp.lockedOutRoot.next.delta',
            'warp.lockedOutRoot.next.legacyDelta',
            'warp.afterUnlock.next.axis',
            'warp.preConfined.next.x11Delta',
            'warp.logs',
        ):
            self.assertTrue(any(needle in e for e in errors), (needle, errors))

        # Also catch Y-only corruption on lockedOutRoot.next.delta.
        bad_root_y = copy.deepcopy(cand)
        bad_root_y['warp.lockedOutRoot.next.delta'] = [-600, 0]
        root_y_errors = linux_warp.compare_windowed(ref, bad_root_y)
        self.assertTrue(any('lockedOutRoot.next.delta' in e for e in root_y_errors), root_y_errors)

        # Empty values.jsonl raises IndexError in compare.read(), which check() catches cleanly.
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            empty_path = Path(tmp) / 'values.jsonl'
            empty_path.write_text('', encoding='utf-8')
            with self.assertRaises((OSError, ValueError, KeyError, IndexError)):
                read(empty_path)

    def test_linux_warp_standalone_verifier(self):
        import linux_warp

        good = {
            'standalone.screen': [640, 360],
            'standalone.in1.legacy': [120, 80],
            'standalone.in1.mouse': [120, 80],
            'standalone.in1.x11': [520, 480],
            'standalone.in2.legacy': [240, 140],
            'standalone.in2.mouse': [240, 140],
            'standalone.in2.delta': [120, 60],
            'standalone.in2.legacyDelta': [120, 60],
            'standalone.in2.axis': [12, 6],
            'standalone.in2.x11': [640, 420],
            'standalone.frac.legacy': [180, 111],
            'standalone.frac.mouse': [180, 111],
            'standalone.outNegX.x11': [360, 480],
            'standalone.outNegX.frozen': True,
            'standalone.outNegX.delta': [0, 0],
            'standalone.outNegX.legacyDelta': [0, 0],
            'standalone.outNegY.x11': [520, 590],
            'standalone.outNegY.frozen': True,
            'standalone.outNegY.delta': [0, 0],
            'standalone.outNegY.legacyDelta': [0, 0],
            'standalone.outPosX.x11': [1080, 420],
            'standalone.outPosX.frozen': True,
            'standalone.outPosX.delta': [0, 0],
            'standalone.outPosX.legacyDelta': [0, 0],
            'standalone.outPosY.x11': [640, 160],
            'standalone.outPosY.frozen': True,
            'standalone.outPosY.delta': [0, 0],
            'standalone.outPosY.legacyDelta': [0, 0],
            'standalone.reenter.legacy': [200, 120],
            'standalone.reenter.mouse': [200, 120],
            'standalone.reenter.delta': [20, 9],
            'standalone.reenter.legacyDelta': [20, 9],
            'standalone.sameFrameLock.legacy': [320, 180],
            'standalone.sameFrameLock.mouse': [320, 180],
            'standalone.sameFrameLock.delta': [60, 30],
            'standalone.sameFrameLock.legacyDelta': [15, 7.5],
            'standalone.sameFrameLock.x11': [720, 380],
            'standalone.lockedOut.legacy': [320, 180],
            'standalone.lockedOut.mouse': [320, 180],
            'standalone.lockedOut.delta': [-350, -90],
            'standalone.lockedOut.legacyDelta': [-87.5, -22.5],
            'standalone.lockedOut.x11': [720, 380],
            'standalone.lockedMotion.delta': [16, 8],
            'standalone.lockedMotion.legacyDelta': [4, 2],
            'standalone.lockedMotion.axis': [0.4, 0.2],
            'standalone.lockedMotion.x11': [720, 380],
            'standalone.sameFrameUnlockOut.lock': 0,
            'standalone.sameFrameUnlockOut.x11': [360, 480],
            'standalone.visible.initial': True,
            'standalone.visible.whileLocked': True,
            'standalone.visible.afterUnlockFalse': False,
            'standalone.logs': [],
            'complete': True,
        }
        failures, count = linux_warp.verify_standalone(good)
        self.assertEqual([], failures)
        self.assertEqual(53, count)

        bad = copy.deepcopy(good)
        bad['standalone.sameFrameUnlockOut.x11'] = [400, 480]  # clamped to window left edge!
        bad['standalone.extra'] = 1
        del bad['standalone.outNegX.x11']
        bad_failures, _ = linux_warp.verify_standalone(bad)
        self.assertEqual(3, len(bad_failures), bad_failures)


if __name__ == '__main__':
    unittest.main()

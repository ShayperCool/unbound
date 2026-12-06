#!/usr/bin/env python3
"""Post-land checker: ranges, flake rule, bisection, reverts, reports and coalescing."""
import contextlib
import fcntl
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import land
import postland

REAL_RUN = subprocess.run


class PostlandTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.repo = self.root/'repo'
        self.repo.mkdir()
        self.state = self.root/'state'
        for patcher in (mock.patch.object(land, 'STATE', self.state),
                        mock.patch.object(land, 'integration_root', lambda: self.root/'trains'),
                        contextlib.redirect_stdout(io.StringIO())):
            patcher.__enter__()
            self.addCleanup(patcher.__exit__, None, None, None)
        self.git('init', '-q', '-b', 'main')
        self.git('config', 'user.name', 'Control')
        self.git('config', 'user.email', 'control@example.invalid')
        (self.repo/'value.txt').write_text('0\n')
        for name in ('probe', 'old', 'flaky', 'shared', 'left', 'a', 'b'):
            (self.repo/'tests/projects'/name).mkdir(parents=True)
            (self.repo/'tests/projects'/name/'gate.json').write_text('{}\n')
        self.git('add', '.')
        self.git('commit', '-qm', 'base')
        self.base = self.git('rev-parse', 'HEAD')
        self.rows = []

    def git(self, *args):
        return REAL_RUN(['git', *args], cwd=self.repo, check=True, capture_output=True, text=True).stdout.strip()

    def land_branch(self, name, files, checks):
        old = self.git('rev-parse', 'main')
        for path, text in files.items():
            (self.repo/path).write_text(text)
        self.git('add', '.')
        self.git('commit', '-qm', f'feat(control): {name}')
        new = self.git('rev-parse', 'HEAD')
        row = {'branch': name, 'old': old, 'new': new, 'commits': 1, 'request_id': name*4,
               'log': f'/logs/{name}.log', 'automatic': checks, 'probes': [], 'releases': []}
        self.rows.append(row)
        self.state.mkdir(parents=True, exist_ok=True)
        with (self.state/'landed.jsonl').open('a') as stream:
            stream.write(json.dumps(row)+'\n')
        return row

    def checker(self, outcome):
        """A checker whose checks fail where outcome(commit, check, label) is true."""
        checker = postland.Checker(self.repo)
        calls = []

        def run(commit, checks, label):
            calls.append((commit, [check[0] for check in checks], label))
            results = [(list(check), f'/logs/{label}-{commit[:7]}-{check[0]}.log', outcome(commit, check, label))
                       for check in checks]
            # outcome: False passes, True fails, or an exit code.
            return [(check, log, 1 if code is True else code) for check, log, code in results if code]
        checker.run = run
        checker.calls = calls

        def no_landing():
            raise AssertionError('a test reached the real revert landing')
        checker.land_revert = no_landing
        return checker

    def reports(self):
        return [json.loads(path.read_text()) for path in sorted((self.state/'postland').glob('*.json'))
                if path.name != 'state.json']

    def test_range_union_runs_once_and_advances_the_checked_main(self):
        shared = ['shared', 'shared-fast', 'fast check', '6000.0.71f1']
        self.land_branch('first', {'a.txt': '1'}, [shared, ['left', 'left-check', 'engine paths', '6000.0.71f1']])
        self.land_branch('second', {'b.txt': '1'}, [shared])
        checker = self.checker(lambda *args: False)
        self.assertTrue(checker.round())
        self.assertEqual(checker.calls, [(self.git('rev-parse', 'main'), ['shared', 'left'], 'main')])
        self.assertEqual(checker.state()['checked'], self.git('rev-parse', 'main'))
        # Nothing new: no further checks.
        self.assertTrue(checker.round())
        self.assertEqual(len(checker.calls), 1)
        self.assertEqual(self.reports(), [])

    def test_rows_written_before_the_checker_and_checked_landings_are_skipped(self):
        legacy = {'branch': 'legacy', 'old': self.base, 'new': self.base}
        self.state.mkdir(parents=True)
        (self.state/'landed.jsonl').write_text(json.dumps(legacy)+'\n')
        first = self.land_branch('first', {'a.txt': '1'}, [['a', 'a-check', 'fast check', 'r']])
        checker = self.checker(lambda *args: False)
        checker.save(checked=first['new'])
        second = self.land_branch('second', {'b.txt': '1'}, [['b', 'b-check', 'fast check', 'r']])
        self.assertEqual([row['branch'] for row in checker.pending(first['new'], second['new'])], ['second'])
        self.assertTrue(checker.round())
        self.assertEqual(checker.calls[0][1], ['b'])

    def test_a_failure_that_passes_alone_is_summarised_and_blames_nobody(self):
        check = ['flaky', 'flaky-check', 'fast check', 'r']
        self.land_branch('first', {'a.txt': '1'}, [check])
        checker = self.checker(lambda commit, check, label: label == 'main')
        self.assertTrue(checker.round())
        self.assertEqual([call[2] for call in checker.calls], ['main', 'alone'])
        # A load effect needs nobody's attention: a summary line, no finding.
        self.assertEqual(self.reports(), [])
        lines = (self.state/'postland/passed-alone.jsonl').read_text().splitlines()
        self.assertEqual([json.loads(line)['probe'] for line in lines], ['flaky'])
        self.assertEqual(json.loads(lines[0])['release'], 'r')
        self.assertEqual(json.loads(lines[0])['logs'], [f'/logs/main-{checker.calls[0][0][:7]}-flaky.log'])
        self.assertEqual(checker.state()['checked'], self.git('rev-parse', 'main'))

    def test_background_checks_follow_the_free_capacity(self):
        cases = [(16, 58.0, 1), (16, 0.5, 3), (16, 9.0, 3), (16, 11.5, 2), (2, 0.0, 1), (64, 0.0, 3)]
        for threads, load, expected in cases:
            with self.subTest(threads=threads, load=load), \
                 mock.patch.object(os, 'cpu_count', return_value=threads), \
                 mock.patch.object(os, 'getloadavg', return_value=(load, load, load)), \
                 mock.patch.object(land, 'retry_workers', return_value=3):
                self.assertEqual(postland.background_workers(), expected)

    def test_suite_checks_get_time_by_their_recorded_durations(self):
        summary = self.root/'summary.json'
        summary.write_text(json.dumps({'probes': {
            'realtimegi': {'seconds': 1139.2, 'release': '6000.0.71f1'}, 'quick': {'seconds': 12.0},
            'huge': {'seconds': 4735.7}, 'edge': {'seconds': 1800}, 'classids': {'seconds': 900},
            'untimed': {'status': 'pass'}}}))
        suite = 'python3 tools/agents/suite.py --only {} --jobs 1'
        def check(name, command=None, release='6000.0.71f1'):
            return [name, command or suite.format(name), 'engine paths', release]
        checks = [check('realtimegi'), check('quick'), check('huge'), check('edge'), check('untimed'),
                  check('unknown'),
                  # Another release than the baseline's run of the probe: not its duration.
                  check('realtimegi', release='2022.3.10f1'),
                  # A fast check is not the suite's run of the probe: the gate's limit stays.
                  check('classids', 'python3 tests/projects/classids/run.py check')]
        key = land.automatic_limit_key
        self.assertEqual(postland.recorded_limits(checks, summary),
                         {key(checks[0]): 2278, key(checks[1]): land.AUTO_PROBE_TIMEOUT_SECONDS,
                          key(checks[3]): postland.RECORDED_LIMIT_MAX_SECONDS})
        self.assertEqual(postland.too_long(checks, summary), [(checks[2], 4735.7)])
        self.assertEqual(postland.recorded_limits(checks, self.root/'missing.json'), {})
        summary.write_text('{')
        self.assertEqual(postland.recorded_limits(checks, summary), {})
        self.assertEqual(postland.too_long(checks, summary), [])

    def test_a_baseline_slowed_by_other_work_does_not_stretch_the_limits(self):
        summary = self.root/'summary.json'
        release = '6000.0.71f1'
        summary.write_text(json.dumps({'probes': {
            'slowed': {'seconds': 2000, 'release': release, 'status': 'pass'},
            'steady': {'seconds': 600, 'release': release, 'status': 'fail'},
            'new': {'seconds': 500, 'release': release, 'status': 'pass'}}}))
        def baseline(label, **probes):
            return {'label': label, 'probes': {name: dict(zip(('seconds', 'status', 'release'), (*value, release)))
                                               for name, value in probes.items()}}
        def write(*baselines):
            (self.root/'durations.json').write_text(json.dumps({'baselines': list(baselines)}))
        suite = 'python3 tools/agents/suite.py --only {} --jobs 1'
        checks = [[name, suite.format(name), 'engine paths', release] for name in ('slowed', 'steady', 'new')]
        key = land.automatic_limit_key
        # Without earlier durations the current baseline decides, as before: 2x2000 is over the cap.
        self.assertEqual(postland.recorded_seconds(checks, summary),
                         {key(checks[0]): 2000, key(checks[1]): 600, key(checks[2]): 500})
        self.assertEqual(postland.too_long(checks, summary), [(checks[0], 2000)])
        write(baseline('oldest', slowed=(10, 'pass'), steady=(10, 'pass')),
              baseline('older', slowed=(900, 'pass'), steady=(30, 'fail')),
              # A run cut short by a failure, or of another release, says nothing about the length.
              {'label': 'other release', 'probes': {'slowed': {'seconds': 20, 'status': 'pass',
                                                               'release': '2022.3.10f1'}}},
              baseline('current', slowed=(2000, 'pass'), steady=(600, 'fail'), new=(500, 'pass')))
        # The three most recent baselines count (the oldest no longer does): the shortest complete run.
        self.assertEqual(postland.recorded_seconds(checks, summary),
                         {key(checks[0]): 900, key(checks[1]): 600, key(checks[2]): 500})
        self.assertEqual(postland.recorded_limits(checks, summary),
                         {key(checks[0]): 1800, key(checks[1]): 1200, key(checks[2]): 1000})
        self.assertEqual(postland.too_long(checks, summary), [])
        # An unreadable record leaves the current baseline's durations.
        for text in ('{', '{"baselines": 3}', '{"baselines": [7, {"probes": []}]}', '[]'):
            (self.root/'durations.json').write_text(text)
            with self.subTest(text=text):
                self.assertEqual(postland.recorded_seconds(checks, summary)[key(checks[0])], 2000)

    def test_a_check_recorded_beyond_the_cap_is_reported_for_an_explicit_probe_not_run(self):
        (self.state/'baseline').mkdir(parents=True)
        (self.state/'baseline/summary.json').write_text(json.dumps({'probes': {'a': {'seconds': 4000}}}))
        suite = 'python3 tools/agents/suite.py --only a --jobs 1'
        self.land_branch('one', {'value.txt': '1\n'}, [['a', suite, 'changed files', '6000.0.71f1'],
                                                     ['b', 'check b', 'fast check', '6000.0.71f1']])
        checker = self.checker(lambda commit, check, label: False)
        self.assertTrue(checker.round())
        self.assertEqual([names for _, names, _ in checker.calls], [['b']])
        reports = self.reports()
        self.assertEqual([(r['probe'], r['kind'], r['recorded_seconds']) for r in reports],
                         [('a', 'longer than the post-land limit', 4000)])
        self.assertIn('--probe', reports[0]['advice'])
        self.assertEqual(checker.state()['checked'], self.git('rev-parse', 'main'))

    def test_the_checker_gives_its_gate_the_recorded_limits(self):
        (self.state/'baseline').mkdir(parents=True)
        summary = self.state/'baseline/summary.json'
        summary.write_text(json.dumps({'probes': {'probe': {'seconds': 400}}}))
        checks = [['probe', 'python3 tools/agents/suite.py --only probe --jobs 1', 'changed files', '6000.0.71f1']]
        checker = postland.Checker(self.repo)
        gates = []
        class Gate:
            def __init__(self, *args, **kwargs):
                self.automatic = kwargs['automatic']
                gates.append(self)
            def check_only(self):
                pass
        with mock.patch.object(checker, 'checkout'), mock.patch.object(land, 'Gate', Gate):
            self.assertEqual(checker.run(self.base, checks, 'control'), [])
            # The gate runs the frozen command; its limit is found under that row.
            row = gates[0].automatic[0]
            self.assertIn('--against', row[1])
            self.assertEqual(gates[0].automatic_limits[land.automatic_limit_key(row)], 800)
            self.assertFalse(gates[0].automatic_budget)
            # Within a round the limits read at its start stay, whatever the baseline says later.
            checker.limits = postland.recorded_limits(checks)
            summary.write_text(json.dumps({'probes': {'probe': {'seconds': 1000}}}))
            checker.run(self.base, checks, 'alone')
            self.assertEqual(gates[1].automatic_limits[land.automatic_limit_key(gates[1].automatic[0])], 800)

    def debug_gate(self, results):
        """A gate whose Debug managed tests fail with the next of results (a set, or an exception)."""
        runs = []
        class Gate:
            def __init__(self, worktree, commit, *args, **kwargs):
                self.commit = commit
            def build(self):
                return None, self_root/'target'
            def managed_test_failures(self, target, configuration='Release'):
                runs.append((self.commit, configuration))
                result = results.pop(0)
                if isinstance(result, BaseException):
                    raise result
                if isinstance(result, tuple):
                    return 1, set(result[0]), result[1]
                return 1, set(result), False
        self_root = self.root
        return Gate, runs

    def test_managed_changes_run_the_debug_tests_and_report_new_failures(self):
        (self.repo/'managed').mkdir()
        check = ['probe', 'probe-check', 'fast check', 'r']
        checker = self.checker(lambda *args: False)
        Gate, runs = self.debug_gate([{'A', 'B', 'Known'}, {'B', 'C'}])
        with mock.patch.object(checker, 'checkout'), mock.patch.object(land, 'Gate', Gate), \
             mock.patch.object(land, 'known_test_failures', return_value={'Known'}):
            first = self.land_branch('first', {'managed/x.cs': '1'}, [check])
            self.assertTrue(checker.round())
            self.land_branch('second', {'value.txt': '2\n'}, [check])  # no managed change: no Debug run
            self.assertTrue(checker.round())
            third = self.land_branch('third', {'managed/x.cs': '3'}, [])
            self.assertTrue(checker.round())
        self.assertEqual(runs, [(first['new'], 'Debug'), (third['new'], 'Debug')])
        reports = sorted(self.reports(), key=lambda report: report['failures'])
        self.assertEqual([(r['kind'], r['failures']) for r in reports],
                         [('managed Debug test failures', ['A', 'B']), ('managed Debug test failures', ['C'])])
        self.assertEqual(reports[0]['range'], [self.base, first['new']])
        self.assertEqual(reports[1]['range'], [self.rows[1]['new'], third['new']])
        self.assertEqual(checker.state()['debug_failures'], ['B', 'C'])
        self.assertEqual(checker.state()['checked'], third['new'])

    def test_debug_tests_that_cannot_run_are_reported_and_the_checks_still_run(self):
        (self.repo/'managed').mkdir()
        check = ['probe', 'probe-check', 'fast check', 'r']
        checker = self.checker(lambda *args: False)
        checker.save(debug_failures=['A'])
        # A build that fails, a test host that exits non-zero without a failing test, and an aborted
        # run beside a known failure (a crashed host lists only the tests that finished).
        Gate, runs = self.debug_gate([SystemExit(5), set(), (['A'], True)])
        with mock.patch.object(checker, 'checkout'), mock.patch.object(land, 'Gate', Gate):
            for number in range(3):
                self.land_branch(f'b{number}', {'managed/x.cs': str(number)}, [check])
                self.assertTrue(checker.round())
        self.assertEqual(sorted((r['probe'], r['kind'], r['result']) for r in self.reports()),
                         [('managed-tests-debug', 'undecided', 'Debug test run aborted (exit 1)'),
                          ('managed-tests-debug', 'undecided', 'Debug test run aborted (exit 1)'),
                          ('managed-tests-debug', 'undecided', 'Debug tests could not run')])
        self.assertEqual([names for _, names, _ in checker.calls], [['probe']]*3)
        self.assertEqual(checker.state()['debug_failures'], ['A'])  # nothing learned from either run

    def test_a_failure_before_the_range_is_reported_without_a_revert(self):
        check = ['old', 'old-check', 'fast check', 'r']
        self.land_branch('first', {'a.txt': '1'}, [check])
        checker = self.checker(lambda *args: True)
        self.assertTrue(checker.round())
        self.assertEqual([report['kind'] for report in self.reports()], ['fails before the range'])
        self.assertEqual(self.git('rev-parse', 'main'), self.rows[-1]['new'])

    def test_findings_are_not_written_again_when_a_revert_reruns_the_range(self):
        old = ['old', 'old-check', 'fast check', 'r']
        probe = ['probe', 'probe-check', 'engine paths', 'r']
        self.land_branch('first', {'value.txt': 'broken\n'}, [old, probe])
        broken = lambda commit, check, label: (check[0] == 'old'
                                               or self.git('show', f'{commit}:value.txt') == 'broken')
        checker = self.checker(broken)

        def land_revert():
            head = REAL_RUN(['git', 'rev-parse', 'HEAD'], cwd=checker.worktree, capture_output=True,
                            text=True).stdout.strip()
            self.git('merge', '--ff-only', '-q', head)
            return subprocess.CompletedProcess([], 0, 'landed', '')
        checker.land_revert = land_revert
        self.assertFalse(checker.round())
        self.assertTrue(checker.round())
        kinds = sorted(report['kind'] for report in self.reports())
        self.assertEqual(kinds, ['fails before the range', 'reverted'])
        # Control: a later range reports the same failure again.
        self.land_branch('second', {'b.txt': '1'}, [old])
        self.assertTrue(checker.round())
        kinds = sorted(report['kind'] for report in self.reports())
        self.assertEqual(kinds, ['fails before the range', 'fails before the range', 'reverted'])

    def test_bisection_reverts_the_landing_that_turned_the_check(self):
        check = ['probe', 'probe-check', 'engine paths', 'r']
        self.land_branch('first', {'a.txt': '1'}, [check])
        culprit = self.land_branch('second', {'value.txt': 'broken\n'}, [check])
        self.land_branch('third', {'c.txt': '1'}, [check])
        broken = lambda commit, check, label: (self.git('show', f'{commit}:value.txt') == 'broken')
        checker = self.checker(broken)
        landed = []

        def land_revert():
            # Stand-in for land.py: fast-forward main to the revert branch.
            head = REAL_RUN(['git', 'rev-parse', 'HEAD'], cwd=checker.worktree, capture_output=True,
                            text=True).stdout.strip()
            self.git('merge', '--ff-only', '-q', head)
            landed.append(head)
            return subprocess.CompletedProcess([], 0, 'landed', '')
        checker.land_revert = land_revert
        self.assertFalse(checker.round())
        self.assertEqual(len(landed), 1)
        self.assertEqual((self.repo/'value.txt').read_text(), '0\n')
        message = self.git('log', '-1', '--format=%B', 'main')
        self.assertIn('revert second', message)
        self.assertIn('probe', message)
        report = self.reports()[-1]
        self.assertEqual(report['kind'], 'reverted')
        self.assertEqual(report['culprit']['new'], culprit['new'])
        self.assertEqual(checker.state()['reverted'], [culprit['new']])
        # The range is checked again with the revert, so the state did not advance past it.
        self.assertNotEqual(checker.state().get('checked'), self.git('rev-parse', 'main'))
        labels = [call[2] for call in checker.calls]
        self.assertEqual(labels[:3], ['main', 'alone', 'base'])
        self.assertEqual(labels[-4:], ['confirm']*4)
        self.assertTrue(all(label == 'bisect' for label in labels[3:-4]))
        self.assertGreaterEqual(labels.count('bisect'), 1)

    def test_a_revert_that_does_not_apply_is_reported(self):
        check = ['probe', 'probe-check', 'engine paths', 'r']
        self.land_branch('first', {'value.txt': 'broken\n'}, [check])
        self.land_branch('second', {'value.txt': 'broken and edited\n'}, [])
        checker = self.checker(lambda commit, check, label: self.git('show', f'{commit}:value.txt') != '0')
        before = self.git('rev-parse', 'main')
        self.assertTrue(checker.round())
        self.assertEqual(self.git('rev-parse', 'main'), before)
        report = self.reports()[-1]
        self.assertEqual(report['kind'], 'revert does not apply')
        self.assertEqual(report['culprit']['branch'], 'first')
        self.assertEqual(subprocess.run(['git', 'status', '--porcelain'], cwd=checker.worktree,
                                        capture_output=True, text=True).stdout, '')
        self.assertNotIn('postland/', self.git('branch', '--list', 'postland/*'))

    def test_a_landing_is_never_reverted_twice(self):
        check = ['probe', 'probe-check', 'engine paths', 'r']
        culprit = self.land_branch('first', {'value.txt': 'broken\n'}, [check])
        checker = self.checker(lambda commit, check, label: self.git('show', f'{commit}:value.txt') != '0')
        checker.save(reverted=[culprit['new']])
        self.assertTrue(checker.round())
        self.assertEqual(self.reports()[-1]['kind'], 'fails after its revert')

    def test_a_running_checker_absorbs_new_requests(self):
        (self.state/'postland').mkdir(parents=True)
        with (self.state/'postland/lock').open('a') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            with mock.patch.object(postland.Checker, 'round', side_effect=AssertionError('second checker ran')):
                self.assertEqual(postland.run(self.repo), 0)

    def test_landings_during_a_round_get_another_round(self):
        check = ['probe', 'probe-check', 'fast check', 'r']
        self.land_branch('first', {'a.txt': '1'}, [check])
        rounds = []
        original = postland.Checker.round

        def round_and_land(checker):
            rounds.append(checker.git('rev-parse', 'main'))
            checker.run = lambda commit, checks, label: []
            result = original(checker)
            if len(rounds) == 1:
                self.land_branch('second', {'b.txt': '1'}, [check])
            return result
        with mock.patch.object(postland.Checker, 'round', round_and_land):
            self.assertEqual(postland.run(self.repo), 0)
        self.assertEqual(len(rounds), 2)
        self.assertEqual(json.loads((self.state/'postland/state.json').read_text())['checked'],
                         self.git('rev-parse', 'main'))

    def test_time_limits_never_lead_to_a_revert(self):
        check = ['probe', 'probe-check', 'engine paths', 'r']
        self.land_branch('first', {'a.txt': '1'}, [check])
        self.land_branch('second', {'value.txt': 'broken\n'}, [check])
        self.land_branch('third', {'c.txt': '1'}, [check])
        middle = self.rows[1]['new']

        def outcome(commit, check, label):
            # The check really fails from the second landing on, but that bisection point times out.
            if commit == middle and label == 'bisect':
                return land.TIME_LIMIT_EXIT
            return self.git('show', f'{commit}:value.txt') == 'broken'
        checker = self.checker(outcome)
        before = self.git('rev-parse', 'main')
        self.assertTrue(checker.round())
        self.assertEqual(self.git('rev-parse', 'main'), before)
        report = self.reports()[-1]
        self.assertEqual(report['kind'], 'undecided')
        self.assertEqual(report['result'], 'time limit then time limit')

    def test_a_time_limit_alone_at_main_is_reported_without_bisecting(self):
        check = ['probe', 'probe-check', 'engine paths', 'r']
        self.land_branch('first', {'a.txt': '1'}, [check])
        checker = self.checker(lambda commit, check, label: land.TIME_LIMIT_EXIT)
        self.assertTrue(checker.round())
        self.assertEqual(self.reports()[-1]['result'], 'time limit alone')
        self.assertEqual([call[2] for call in checker.calls], ['main', 'alone'])

    def test_a_flaky_parent_blocks_the_revert(self):
        check = ['probe', 'probe-check', 'engine paths', 'r']
        culprit = self.land_branch('first', {'value.txt': 'broken\n'}, [check])
        confirms = []

        def outcome(commit, check, label):
            if label == 'confirm' and commit == culprit['old']:
                confirms.append(commit)
                return len(confirms) == 2  # passes once, then fails
            return self.git('show', f'{commit}:value.txt') == 'broken'
        checker = self.checker(outcome)
        self.assertTrue(checker.round())
        report = self.reports()[-1]
        self.assertEqual(report['kind'], 'undecided')
        self.assertEqual(report['result'], 'tip fail, parent pass then fail')

    def test_an_unbuildable_bisection_point_is_reported_and_the_checker_moves_on(self):
        check = ['probe', 'probe-check', 'engine paths', 'r']
        self.land_branch('first', {'a.txt': '1'}, [check])
        self.land_branch('second', {'value.txt': 'broken\n'}, [check])
        self.land_branch('third', {'c.txt': '1'}, [check])
        middle = self.rows[1]['new']
        checker = self.checker(lambda commit, check, label: self.git('show', f'{commit}:value.txt') == 'broken')
        original = checker.run

        def run(commit, checks, label):
            if commit == middle:
                raise postland.CheckerError('build failed')
            return original(commit, checks, label)
        checker.run = run
        self.assertTrue(checker.round())
        report = self.reports()[-1]
        self.assertEqual(report['kind'], 'undecided')
        self.assertIn('unchecked', report['result'])
        self.assertEqual(checker.state()['checked'], self.git('rev-parse', 'main'))

    def test_a_probe_added_by_the_range_is_not_blamed_on_the_base(self):
        check = ['newprobe', 'newprobe-check', 'changed files', 'r']
        self.land_branch('first', {'a.txt': '1'}, [])
        (self.repo/'tests/projects/newprobe').mkdir()
        culprit = self.land_branch('second', {'tests/projects/newprobe/gate.json': '{}'}, [check])
        checker = self.checker(lambda commit, check, label: True)
        landed = []
        checker.land_revert = lambda: landed.append(1) or subprocess.CompletedProcess([], 1, '', 'refused')
        self.assertTrue(checker.round())
        kinds = [report['kind'] for report in self.reports()]
        self.assertNotIn('fails before the range', kinds)
        self.assertNotIn('base', [call[2] for call in checker.calls])
        self.assertEqual(self.reports()[-1]['culprit']['new'], culprit['new'])
        self.assertEqual(landed, [1])

    def test_a_probe_removed_in_the_range_never_blames_a_later_landing(self):
        check = ['probe', 'probe-check', 'engine paths', 'r']
        self.land_branch('first', {'a.txt': '1'}, [check])
        self.git('rm', '-q', '-r', 'tests/projects/probe')
        self.land_branch('removal', {'b.txt': '1'}, [])
        self.land_branch('innocent', {'c.txt': '1'}, [])
        removal = self.rows[1]['new']
        checker = self.checker(lambda commit, check, label:
                               subprocess.run(['git', 'cat-file', '-e', f'{commit}:tests/projects/probe'],
                                              cwd=self.repo).returncode != 0)
        self.assertTrue(checker.round())
        report = self.reports()[-1]
        self.assertEqual(report['kind'], 'undecided')
        self.assertEqual(report['result'], 'probe missing')
        self.assertEqual([call[2] for call in checker.calls], ['main', 'alone'])

    def test_a_removal_as_the_last_landing_is_not_reverted(self):
        check = ['probe', 'probe-check', 'engine paths', 'r']
        self.land_branch('first', {'a.txt': '1'}, [check])
        self.git('rm', '-q', '-r', 'tests/projects/probe')
        self.land_branch('removal', {'b.txt': '1'}, [])
        missing = lambda commit, check, label: subprocess.run(
            ['git', 'cat-file', '-e', f'{commit}:tests/projects/probe'], cwd=self.repo).returncode != 0
        checker = self.checker(missing)
        self.assertTrue(checker.round())
        self.assertEqual(self.reports()[-1]['result'], 'probe missing')

    def test_a_probe_added_then_removed_in_the_range_is_not_blamed_on_a_later_landing(self):
        check = ['newprobe', 'newprobe-check', 'changed files', 'r']
        (self.repo/'tests/projects/newprobe').mkdir()
        self.land_branch('adder', {'tests/projects/newprobe/gate.json': '{}'}, [check])
        self.git('rm', '-q', '-r', 'tests/projects/newprobe')
        self.land_branch('removal', {'b.txt': '1'}, [])
        self.land_branch('innocent', {'c.txt': '1'}, [])
        checker = self.checker(lambda commit, check, label: True)
        self.assertTrue(checker.round())
        self.assertEqual(self.reports()[-1]['result'], 'probe missing')

    def test_a_probe_removed_and_readded_in_the_range_never_blames_a_landing(self):
        check = ['probe', 'probe-check', 'engine paths', 'r']
        self.land_branch('breaker', {'value.txt': 'broken\n'}, [check])
        self.git('rm', '-q', '-r', 'tests/projects/probe')
        self.land_branch('removal', {'b.txt': '1'}, [])
        (self.repo/'tests/projects/probe').mkdir()
        self.land_branch('readd', {'tests/projects/probe/gate.json': '{}\n'}, [check])
        self.land_branch('innocent', {'c.txt': '1'}, [])
        checker = self.checker(lambda commit, check, label: self.git('show', f'{commit}:value.txt') == 'broken')
        self.assertTrue(checker.round())
        self.assertEqual(self.reports()[-1]['result'], 'probe missing')

    def test_unexpected_errors_are_written_for_the_orchestrator(self):
        self.land_branch('first', {'a.txt': '1'}, [['probe', 'probe-check', 'fast check', 'r']])
        with mock.patch.object(postland.Checker, 'round', side_effect=ValueError('bad landed line')):
            self.assertEqual(postland.run(self.repo), 1)
        errors = [json.loads(path.read_text()) for path in (self.state/'postland').glob('*-checker.json')]
        self.assertEqual([error['error'] for error in errors], ['ValueError: bad landed line'])

    def test_checker_errors_are_written_for_the_orchestrator(self):
        self.land_branch('first', {'a.txt': '1'}, [['probe', 'probe-check', 'fast check', 'r']])
        with mock.patch.object(postland.Checker, 'run', side_effect=postland.CheckerError('build failed')):
            self.assertEqual(postland.run(self.repo), 1)
        errors = [json.loads(path.read_text()) for path in (self.state/'postland').glob('*-checker.json')]
        self.assertEqual([error['kind'] for error in errors], ['checker error'])
        self.assertNotIn('checked', json.loads((self.state/'postland/state.json').read_text())
                         if (self.state/'postland/state.json').exists() else {})

    def test_checks_run_in_a_locked_worktree_with_the_gates_rules(self):
        self.land_branch('first', {'a.txt': '1'}, [])
        checker = postland.Checker(self.repo)
        captured = {}

        def check_only(gate):
            captured.update(automatic=gate.automatic, env=gate.env, worktree=gate.worktree,
                            workers=gate.automatic_workers, budget=gate.automatic_budget)
        with mock.patch.object(land.Gate, 'check_only', check_only), \
             mock.patch.object(postland, 'background_workers', return_value=1), \
             mock.patch.dict(os.environ, {'UNBOUND_LAND_GATE': '1', 'CARGO_TARGET_DIR': '/elsewhere'}):
            failures = checker.run(self.git('rev-parse', 'main'),
                                   [['probe', 'python3 tools/agents/suite.py --only probe --label x', 'engine paths', 'r']],
                                   'main')
        self.assertEqual(failures, [])
        self.assertEqual(captured['worktree'], checker.worktree)
        self.assertNotIn('UNBOUND_LAND_GATE', captured['env'])
        self.assertNotIn('CARGO_TARGET_DIR', captured['env'])
        self.assertIn('--against', captured['automatic'][0][1])
        # No land lock held: the machine's free capacity sets the drivers, and no shared budget.
        self.assertEqual((captured['workers'], captured['budget']), (1, False))
        locked = self.git('worktree', 'list', '--porcelain')
        self.assertIn('locked post-land checker', locked)

    def test_failing_checks_map_to_their_requests(self):
        self.land_branch('first', {'a.txt': '1'}, [])
        checker = postland.Checker(self.repo)
        checks = [['a', 'a-check', 'fast check', 'r'], ['b', 'b-check', 'fast check', 'r']]

        def check_only(gate):
            logs = gate.log.with_suffix('.automatic')
            gate.failures = [(('auto b', 'b-check', 'r', logs/'002.log', False), 1)]
            raise SystemExit(5)
        with mock.patch.object(land.Gate, 'check_only', check_only):
            failures = checker.run(self.git('rev-parse', 'main'), checks, 'main')
        self.assertEqual([(check, code) for check, _, code in failures], [(checks[1], 1)])
        with mock.patch.object(land.Gate, 'check_only', side_effect=SystemExit(5)):
            with self.assertRaises(postland.CheckerError):
                checker.run(self.git('rev-parse', 'main'), checks, 'main')


class RequestTests(unittest.TestCase):
    def test_landing_starts_a_background_checker_and_never_fails(self):
        with tempfile.TemporaryDirectory() as temporary:
            main = Path(temporary)
            (main/'tools/agents').mkdir(parents=True)
            (main/'tools/agents/postland.py').write_text('')
            with mock.patch.object(land.subprocess, 'run') as run, contextlib.redirect_stdout(io.StringIO()), \
                 mock.patch.dict(os.environ, {'UNBOUND_LAND_GATE': '1', 'DISPLAY': ':7'}):
                land.request_postland(main)
                command = run.call_args.args[0]
                self.assertEqual(command[:2], ['systemd-run', '--user'])
                self.assertIn('--property=Nice=15', command)
                self.assertIn('--setenv=DISPLAY=:7', command)
                self.assertFalse(any('UNBOUND_LAND_GATE' in part for part in command))
                self.assertEqual(command[-3:], [str(main/'tools/agents/postland.py'), '--repo', str(main)])
                run.side_effect = subprocess.CalledProcessError(1, command, stderr='no manager')
                with contextlib.redirect_stderr(io.StringIO()) as errors:
                    land.request_postland(main)
                self.assertIn('the next landing covers this range', errors.getvalue())

    def test_postland_and_request_refresh_stale_xauthority(self):
        with tempfile.TemporaryDirectory() as temporary:
            main = Path(temporary)
            (main/'tools/agents').mkdir(parents=True)
            (main/'tools/agents/postland.py').write_text('')
            refreshed = {'DISPLAY': ':0', 'XAUTHORITY': '/live/.mutter-Xwaylandauth.NEW', 'CARGO_TARGET_DIR': '/drop'}
            with mock.patch.object(land, 'STATE', main/'state'), \
                 mock.patch.object(land, 'integration_root', return_value=main/'trains'), \
                 mock.patch.object(land, 'refresh_display_env', return_value=refreshed) as refresh, \
                 mock.patch.object(subprocess, 'run') as run, \
                 contextlib.redirect_stdout(io.StringIO()):
                land.request_postland(main)
                command = run.call_args_list[0].args[0]
                self.assertIn('--setenv=XAUTHORITY=/live/.mutter-Xwaylandauth.NEW', command)
                checker = postland.Checker(main)
                env = checker.environment()
                self.assertEqual(env['XAUTHORITY'], '/live/.mutter-Xwaylandauth.NEW')
                self.assertNotIn('CARGO_TARGET_DIR', env)
                checker.land_revert()
                revert_command = run.call_args_list[1].args[0]
                self.assertIn('--setenv=XAUTHORITY=/live/.mutter-Xwaylandauth.NEW', revert_command)
            self.assertEqual(refresh.call_count, 3)


if __name__ == '__main__':
    unittest.main()

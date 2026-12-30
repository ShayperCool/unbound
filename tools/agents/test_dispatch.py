"""Placement tests use no real worker or network connections."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import dispatch


def machine(name='linux', count=3, **changes):
    row = dict(host=name, time=100, main='abc', limit=5, active={}, memory_gib=20,
               disk_gib=120, io_full=0, busy_cpu=False, queue=None,
               slots=[dict(name=f'slot-{i:02d}', expect='abc:', warm=True, subsystem='')
                      for i in range(1, count+1)])
    row.update(changes)
    return row


class DispatchTests(unittest.TestCase):
    def test_pressure_limits_new_work_only(self):
        self.assertEqual(dispatch.capacity(machine()), 3)
        self.assertEqual(dispatch.capacity(machine(limit=2)), 2)
        self.assertEqual(dispatch.capacity(machine(memory_gib=4)), 1)
        self.assertEqual(dispatch.capacity(machine(memory_gib=1)), 0)
        for field in [dict(io_full=32), dict(disk_gib=8), dict(busy_cpu=True),
                      dict(queue={'waiting': 1, 'running': 2, 'capacity': 3})]:
            with self.subTest(field=field):
                self.assertEqual(dispatch.capacity(machine(**field)), 1)
                self.assertEqual(dispatch.capacity(machine(active={'slot-06': 'audio'}, **field)), 0)
        self.assertEqual(dispatch.capacity(machine(queue={'waiting': 0, 'running': 3, 'capacity': 3})), 1)

    def test_prefer_warm_affinity_and_never_reuse_a_slot_or_an_active_subsystem(self):
        host = machine(active={'slot-09': 'audio'})
        host['slots'][1].update(warm=False, subsystem='render')
        host['slots'][2].update(subsystem='render')
        result = dispatch.assign([host], ['render', 'ui', 'audio'], ['physics'])
        self.assertEqual([r['slot'] for r in result['start']], ['slot-03', 'slot-01', 'slot-02'])
        self.assertEqual(result['defer'], ['audio'])
        self.assertEqual(result['start'][0]['expect'], 'abc:')

    def test_only_portable_tasks_use_idle_peers(self):
        here = machine(io_full=55, active={'slot-07': 'build'})
        there = machine('mac', limit=1)
        result = dispatch.assign([here, there], ['linux-graphics'], ['assets', 'audio'])
        self.assertEqual(result['defer'], ['linux-graphics', 'audio'])
        self.assertEqual([(r['host'], r['subsystem']) for r in result['start']], [('mac', 'assets')])
        # A busy peer is not a pressure relief valve.
        there['active'] = {'slot-05': 'runtime'}
        self.assertFalse(dispatch.assign([here, there], [], ['ui'])['start'])

    def test_keep_a_warm_slot_for_a_later_task(self):
        host = machine(count=2)
        host['slots'][0].update(subsystem='audio')
        result = dispatch.assign([host], ['editor'], ['audio'])
        self.assertEqual([s['slot'] for s in result['start']], ['slot-02', 'slot-01'])

    def test_peer_must_be_current_distinct_and_on_same_base(self):
        for bad in [machine(), machine('mac', time=-500), machine('mac', time=500),
                    machine('mac', main='behind')]:
            with self.subTest(peer=bad['host']), self.assertRaises(ValueError):
                dispatch.assign([machine(), bad], [], ['render'])

    def test_host_counters(self):
        self.assertEqual(dispatch.memory_gib('linux', 'MemTotal: 16777216 kB\nMemAvailable: 8388608 kB\n'), 8)
        vm = 'Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free: 65536.\nPages inactive: 131072.\n'
        self.assertEqual(dispatch.memory_gib('darwin', vm), 3)
        with self.assertRaises(ValueError):
            dispatch.memory_gib('darwin', 'missing page count')
        self.assertEqual(dispatch.io_stall('some avg10=1.00 avg60=42.30\nfull avg10=0.00 avg60=13.21 avg300=9.1'), 13.21)

    def test_cli_transfers_snapshot_and_filters_unedited_active_slots(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            env = dict(os.environ, UNBOUND_SLOT_ROOT=str(root/'slots'), UNBOUND_BUILD_ROOT=str(root/'builds'),
                       UNBOUND_JOB_RUNNER_STATE=str(root/'pool'))
            def run(*cmd):
                return subprocess.run(cmd, cwd=root, env=env, check=True, text=True, capture_output=True).stdout
            run('git', 'init', '-q', '-b', 'main')
            run('git', '-c', 'user.name=test', '-c', 'user.email=t@example.org', 'commit', '--allow-empty', '-qm', 'base')
            run(sys.executable, dispatch.slot.__file__, 'create', '--count', '2')
            peer = root/'peer.json'
            # Exercise the snapshot CLI without depending on actual available RAM or I/O.
            probe = json.loads(run(sys.executable, dispatch.__file__, '--host', 'mac', '--limit', '0'))
            self.assertFalse(probe['slots'])
            snap = machine(probe['host'], count=2, time=probe['time'], main=probe['main'],
                           active={'slot-01': 'physics'})
            peer.write_text(json.dumps(snap))
            result = json.loads(run(sys.executable, dispatch.__file__, '--limit', '0', '--peer', str(peer),
                                    '--portable', 'render', '--local', 'editor'))
            self.assertEqual(result['start'][0]['host'], 'mac')
            self.assertEqual(result['start'][0]['slot'], 'slot-02')
            self.assertEqual(result['defer'], ['editor'])
            self.assertEqual(run('git', '-C', str(root/'slots/slot-02'), 'branch', '--show-current'), '')

    def test_no_worktree_scan_while_under_pressure(self):
        with (mock.patch.object(dispatch.slot, 'main_checkout', return_value=Path.cwd()),
              mock.patch.object(dispatch.slot, 'git', return_value='abc'),
              mock.patch.object(dispatch.job_runner, 'CONFIG', **{'exists.return_value': False}),
              mock.patch.object(dispatch.janitor, 'free_space', return_value={'/': 1024}),
              mock.patch.object(dispatch.slot, 'available_slots') as scan):
            snap = dispatch.snapshot('here', 5, {'slot-01': 'physics'})
            self.assertEqual(dispatch.capacity(snap), 0)
            scan.assert_not_called()


if __name__ == '__main__':
    unittest.main()

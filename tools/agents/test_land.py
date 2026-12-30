#!/usr/bin/env python3
"""Touched-crate coverage for the serialized landing gate."""
from pathlib import Path
import contextlib
import fcntl
import io
import json
import signal
import shlex
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock
import os
import re

sys.path.insert(0, str(Path(__file__).resolve().parent))
import land
import land_train
import probe_runtime
import suite as suite_module


class TouchedCratesTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        source = Path(__file__).resolve().parents[2]
        # Use the real native build recipes and importer dependencies so the
        # model-cache guard cannot silently stop being selected as they evolve.
        for name in ['unbound-assets', 'unbound-host']:
            for file in ['Cargo.toml', 'build.rs']:
                self.write(f'crates/{name}/{file}', (source/'crates'/name/file).read_text())
        self.write('crates/core/Cargo.toml', '[package]\nname = "unbound-core"\nversion = "0.1.0"\n')
        self.write('Cargo.toml', '[workspace]\nmembers = ["crates/*"]\n')
        self.write('Cargo.lock', 'version = 4\n\n[[package]]\nname = "ufbx"\nversion = "0.11.0"\n')
        self.git('init', '-q')
        self.git('config', 'user.email', 'infra-test@example.invalid')
        self.git('config', 'user.name', 'Infra test')
        self.git('config', 'core.hooksPath', '/dev/null')
        self.commit()
        self.base = self.git('rev-parse', 'HEAD')
        self.gate = land.Gate(self.root, self.base, [], False, self.root/'gate.log')

    def write(self, path, text):
        target = self.root/path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text)

    def git(self, *args):
        return subprocess.run(['git', *args], cwd=self.root, check=True,
                              capture_output=True, text=True).stdout.strip()

    def commit(self):
        self.git('add', '.')
        self.git('commit', '-qm', 'test(infra): selection fixture')

    def test_rust_sources_select_manifest_names_and_deduplicate(self):
        self.assertEqual(self.gate.touched_crates([
            'crates/core/src/lib.rs', 'crates/core/src/other.rs',
            'crates/unbound-assets/src/model/mod.rs']), ['unbound-assets', 'unbound-core'])

    def test_native_sources_select_their_build_crates(self):
        for path, expected in [
            ('native/glu_tess/src/tess.c', ['unbound-assets']),
            ('native/unbound_model_tess.c', ['unbound-assets']),
            ('native/vorbis/lib/block.c', ['unbound-assets']),
            ('native/unbound_physx.cpp', ['unbound-host']),
            ('native/physx/source/file.cpp', ['unbound-host']),
            ('native/unrelated/file.c', []),
        ]:
            with self.subTest(path=path):
                self.assertEqual(self.gate.touched_crates([path]), expected)

    def test_locked_importer_dependency_bump_selects_model_guard(self):
        self.write('Cargo.lock', 'version = 4\n\n[[package]]\nname = "ufbx"\nversion = "0.11.1"\n')
        self.commit()
        self.assertEqual(self.gate.touched_crates(['Cargo.lock']), ['unbound-assets'])

    def test_unrelated_lock_change_does_not_select_importer(self):
        self.write('Cargo.lock', 'version = 4\n\n[[package]]\nname = "ufbx"\nversion = "0.11.0"\n'
                   + '\n[[package]]\nname = "unrelated"\nversion = "1.0.0"\n')
        self.commit()
        self.assertEqual(self.gate.touched_crates(['Cargo.lock']), [])

    def test_transitive_dependency_change_selects_importer(self):
        dependency = '\n[[package]]\nname = "decoder"\nversion = "1.0.0"\nchecksum = "aaa"\n'
        importer = 'version = 4\n\n[[package]]\nname = "ufbx"\nversion = "0.11.0"\ndependencies = ["decoder"]\n'
        self.write('Cargo.lock', importer+dependency)
        self.commit()
        self.gate.base = self.git('rev-parse', 'HEAD')
        self.write('Cargo.lock', importer+dependency.replace('aaa', 'bbb'))
        self.commit()
        self.assertEqual(self.gate.touched_crates(['Cargo.lock']), ['unbound-assets'])

    def test_renamed_target_dependency_selects_consumer(self):
        self.write('crates/core/Cargo.toml', '[package]\nname = "unbound-core"\nversion = "0.1.0"\n'
                   + '[target.\'cfg(unix)\'.build-dependencies]\nalias = { package = "ufbx", version = "0.11" }\n')
        self.write('Cargo.lock', 'version = 4\n\n[[package]]\nname = "ufbx"\nversion = "0.11.1"\n')
        self.commit()
        self.assertEqual(self.gate.touched_crates(['Cargo.lock']), ['unbound-assets', 'unbound-core'])

    def test_crate_manifest_selects_its_crate(self):
        self.assertEqual(self.gate.touched_crates(['crates/unbound-assets/Cargo.toml']), ['unbound-assets'])

    def test_workspace_manifest_selects_all_crates(self):
        self.assertEqual(self.gate.touched_crates(['Cargo.toml']),
                         ['unbound-assets', 'unbound-core', 'unbound-host'])

    def test_docs_only_select_no_crates(self):
        self.assertEqual(self.gate.touched_crates(['README.md', 'docs/ARCHITECTURE.md']), [])

    def test_managed_only_select_no_crates(self):
        self.assertEqual(self.gate.touched_crates(['managed/UnityEngine/Object.cs']), [])

    def test_probe_inputs_select_crates_whose_tests_read_them(self):
        # The real model output guard, so its probe list cannot silently stop selecting it.
        source = Path(__file__).resolve().parents[2]
        guard = 'crates/unbound-assets/src/model/version_guard.rs'
        self.write(guard, (source/guard).read_text())
        self.write('crates/core/src/lib.rs',
                   'const R: &str = include_str!("../../../tests/projects/sample/Reference/a");\n')
        for path, expected in [
            ('tests/projects/humanoid/Assets/Resources/HumanA.fbx.meta', ['unbound-assets']),
            ('tests/projects/modelimport/Assets/Models/Cube.fbx', ['unbound-assets']),
            ('tests/projects/sample/README.md', ['unbound-core']),
            ('tests/projects/sampled/README.md', []),
            ('tests/projects/unreferenced/Assets/Probe.cs', []),
            ('tests/projects/README.md', []),
        ]:
            with self.subTest(path=path):
                self.assertEqual(self.gate.touched_crates([path]), expected)

    def test_deleted_crate_is_not_tested(self):
        self.assertEqual(self.gate.touched_crates(['crates/removed/src/lib.rs']), [])


class GatePriorityTests(unittest.TestCase):
    def test_only_lock_holding_gates_mark_all_their_child_jobs(self):
        root = Path('/tmp/priority-control')
        with mock.patch.dict(os.environ, {'UNBOUND_LAND_GATE': '1'}):
            check = land.Gate(root, 'HEAD', [], False, root/'check.log')
            gate = land.Gate(root, 'HEAD', [], False, root/'land.log', priority=True)
        self.assertNotIn('UNBOUND_LAND_GATE', check.env)
        self.assertEqual(gate.env['UNBOUND_LAND_GATE'], '1')

    def test_environment_discovery_preserves_the_gate_priority_choice(self):
        class StopBuild(Exception):
            pass
        for priority in (False, True):
            with self.subTest(priority=priority), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                with mock.patch.dict(os.environ, {'UNBOUND_LAND_GATE': '1'}):
                    gate = land.Gate(root, 'main', [], False, root/'gate.log', priority=priority)
                    def run(command, **kwargs):
                        selected = {'CARGO_TARGET_DIR': str(root/'target')}
                        flag = kwargs.get('env', os.environ).get('UNBOUND_LAND_GATE')
                        if flag is not None:
                            selected['UNBOUND_LAND_GATE'] = flag
                        return subprocess.CompletedProcess(command, 0, json.dumps(selected))
                    with mock.patch.object(land, 'git', return_value='tools/agents/land.py'), \
                         mock.patch.object(land.subprocess, 'run', side_effect=run), \
                         mock.patch.object(gate, 'step', return_value=1), \
                         mock.patch.object(gate, 'fail', side_effect=StopBuild), \
                         contextlib.redirect_stdout(io.StringIO()):
                        with self.assertRaises(StopBuild):
                            gate.run()
                self.assertEqual(gate.env.get('UNBOUND_LAND_GATE'), '1' if priority else None)


class GateCheckoutTests(unittest.TestCase):
    """A gate step that writes into the checkout fails the gate and lists every file."""

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        git = lambda *args: subprocess.run(['git', *args], cwd=self.root, check=True, capture_output=True)
        git('init', '-q')
        (self.root/'tests/projects/a/Assets').mkdir(parents=True)
        (self.root/'tests/projects/a/Assets/Probe.cs').write_text('class Probe {}')
        git('add', '.')
        git('-c', 'user.name=t', '-c', 'user.email=t@t', 'commit', '-q', '-m', 'probe')
        self.gate = land.Gate(self.root, 'HEAD', [], False, self.root/'gate.log')

    def write_meta(self):
        (self.root/'tests/projects/a/Assets/Probe.cs.meta').write_text('guid')

    def test_a_step_that_wrote_into_the_checkout_fails_the_gate(self):
        with mock.patch.object(self.gate, 'steps', side_effect=self.write_meta), \
             contextlib.redirect_stderr(io.StringIO()) as error:
            with self.assertRaises(SystemExit) as failed:
                self.gate.run()
        self.assertEqual(failed.exception.code, 5)
        self.assertIn('?? tests/projects/a/Assets/Probe.cs.meta', error.getvalue())
        log = (self.root/'gate.log').read_text()
        self.assertIn('wrote into the checkout', log)
        self.assertNotIn('gate passed', log)
        # The file stays for inspection.
        self.assertTrue((self.root/'tests/projects/a/Assets/Probe.cs.meta').is_file())

    def test_a_failing_gate_keeps_its_failure_and_reports_the_writes(self):
        class ProbeFailed(Exception):
            pass

        def fail():
            self.write_meta()
            raise ProbeFailed()
        with mock.patch.object(self.gate, 'steps', side_effect=fail), \
             contextlib.redirect_stderr(io.StringIO()) as error:
            with self.assertRaises(ProbeFailed):
                self.gate.run()
        self.assertIn('?? tests/projects/a/Assets/Probe.cs.meta', error.getvalue())

    def test_a_clean_gate_passes(self):
        with mock.patch.object(self.gate, 'steps'):
            self.gate.run()
        self.assertIn('gate passed', (self.root/'gate.log').read_text())


class GateTimingTests(unittest.TestCase):
    def test_steps_and_phases_are_timestamped_in_their_logs(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            gate = land.Gate(root, 'HEAD', [], False, root/'gate.log')
            private = root/'step.log'
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(gate.step('control', [sys.executable, '-c', 'print("body")']), 0)
                self.assertEqual(gate.step('failing', [sys.executable, '-c', 'raise SystemExit(3)'], log=private), 3)
            gate.note('phase marker')
            stamp = r'\d{4}-\d\d-\d\d \d\d:\d\d:\d\d'
            text = (root/'gate.log').read_text()
            self.assertRegex(text, rf'=== control: .*\nland: control: started {stamp}\nbody\n')
            self.assertRegex(text, rf'land: control: exit 0 after \d+s, finished {stamp}\n')
            self.assertRegex(text, rf'land: phase marker {stamp}\n')
            self.assertNotIn('failing', text)
            self.assertRegex(private.read_text(), rf'land: failing: exit 3 after \d+s, finished {stamp}\n')
            self.assertIn(private, gate.durations)

    def test_every_lock_hold_is_journaled_even_when_the_holder_fails(self):
        with tempfile.TemporaryDirectory() as temporary, \
             mock.patch.object(land, 'STATE', Path(temporary)), \
             contextlib.redirect_stdout(io.StringIO()):
            with land.land_lock('slot/first', request='a'*32):
                self.assertTrue((Path(temporary)/'land.holder').is_file())
            with self.assertRaises(SystemExit):
                with land.land_lock('slot/second'):
                    land.die(5, 'control failure')
            rows = [json.loads(line) for line in (Path(temporary)/'land-lock.jsonl').read_text().splitlines()]
        self.assertEqual([row['branch'] for row in rows], ['slot/first', 'slot/second'])
        self.assertEqual([row['request'] for row in rows], ['a'*32, None])
        for row in rows:
            self.assertLessEqual(row['requested'], row['acquired'])
            self.assertLessEqual(row['acquired'], row['released'])
            self.assertEqual(row['pid'], os.getpid())
            self.assertGreaterEqual(row['held_s'], 0)

    def hold(self, lock, mode, seconds):
        """A process that holds `lock` (LOCK_EX or LOCK_SH) for `seconds` without recording itself."""
        child = subprocess.Popen([sys.executable, '-c', 'import fcntl, sys, time\n'
                                  'f = open(sys.argv[1], "a+"); fcntl.flock(f, int(sys.argv[2]))\n'
                                  'print("held", flush=True); time.sleep(float(sys.argv[3]))',
                                  str(lock), str(mode), str(seconds)], stdout=subprocess.PIPE, text=True)
        self.addCleanup(lambda: (child.kill(), child.wait()))
        self.assertEqual(child.stdout.readline().strip(), 'held')
        return child

    @unittest.skipUnless(Path('/proc/locks').is_file(), 'needs the kernel lock table')
    def test_a_waiting_landing_names_the_process_that_holds_the_lock(self):
        with tempfile.TemporaryDirectory() as temporary, mock.patch.object(land, 'STATE', Path(temporary)), \
                mock.patch.object(land, 'LOCK_REPORT_SECONDS', 0.05):
            state = Path(temporary)
            # A landing killed outright left its record; the lock is held by a process that does
            # not record itself (the push worker's receipts take it shared).
            (state/'land.holder').write_text('slot/killed pid 999999999 since 2026-11-17 00:00:00\n')
            child = self.hold(state/'land.lock', fcntl.LOCK_SH, 1)
            self.assertEqual(land.lock_holders(state/'land.lock'), [(child.pid, True)])
            output = io.StringIO()
            with contextlib.redirect_stdout(output):
                with land.land_lock('slot/waiting'):
                    self.assertRegex((state/'land.holder').read_text(), rf'^slot/waiting pid {os.getpid()} since ')
                    self.assertEqual(land.lock_holders(state/'land.lock'), [(os.getpid(), False)])
            text = output.getvalue()
            self.assertIn(f'land: waiting for the land lock, held by pid {child.pid} (shared): ', text)
            self.assertIn('-c import fcntl', text)
            self.assertNotIn('slot/killed', text)
            self.assertFalse((state/'land.holder').exists())
            self.assertEqual(land.lock_holders(state/'land.lock'), [])
            # A holder that recorded itself is named by its record.
            (state/'land.holder').write_text(f'slot/live pid {os.getpid()} since now\n')
            with open(state/'land.lock') as handle:
                fcntl.flock(handle, fcntl.LOCK_EX)
                self.assertEqual(land.describe_lock_holders(state/'land.lock', state/'land.holder'),
                                 f'slot/live pid {os.getpid()} since now')
            self.assertEqual(land.describe_lock_holders(state/'land.lock', state/'land.holder'), 'nobody now')

    def test_without_a_lock_table_an_ended_holder_is_not_named_as_the_holder(self):
        with tempfile.TemporaryDirectory() as temporary, mock.patch.object(land, 'lock_holders', return_value=None):
            holder = Path(temporary)/'land.holder'
            holder.write_text('slot/killed pid 999999999 since then\n')
            self.assertEqual(land.describe_lock_holders(Path(temporary)/'land.lock', holder),
                             'an unknown process (slot/killed pid 999999999 since then has ended)')
            holder.write_text(f'slot/live pid {os.getpid()} since then\n')
            self.assertEqual(land.describe_lock_holders(Path(temporary)/'land.lock', holder),
                             f'slot/live pid {os.getpid()} since then')
            holder.unlink()
            self.assertEqual(land.describe_lock_holders(Path(temporary)/'land.lock', holder), 'an unknown process')

    def test_a_long_wait_reports_each_new_holder(self):
        with tempfile.TemporaryDirectory() as temporary, mock.patch.object(land, 'STATE', Path(temporary)), \
                mock.patch.object(land, 'LOCK_REPORT_SECONDS', 0.05):
            self.hold(Path(temporary)/'land.lock', fcntl.LOCK_EX, 1)
            answers = iter(['first leader', 'first leader', 'second leader'])
            output = io.StringIO()
            with mock.patch.object(land, 'describe_lock_holders', side_effect=lambda *_: next(answers, 'second leader')), \
                    contextlib.redirect_stdout(output):
                with land.land_lock('slot/waiting'):
                    pass
            self.assertEqual(output.getvalue().splitlines(),
                             ['land: waiting for the land lock, held by first leader',
                              'land: still waiting for the land lock, now held by second leader'])

    def test_journal_write_failure_does_not_affect_landing(self):
        with tempfile.TemporaryDirectory() as temporary, \
             mock.patch.object(land, 'STATE', Path(temporary)), \
             contextlib.redirect_stdout(io.StringIO()):
            (Path(temporary)/'land-lock.jsonl').mkdir()
            with land.land_lock('slot/first'):
                pass
            self.assertFalse((Path(temporary)/'land.holder').exists())


class ProbePythonTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.chosen = probe_runtime.python_with_pil()
        if not probe_runtime.has_image_modules(self.chosen):
            self.skipTest('no interpreter here imports PIL and numpy')

    def interpreter_dir(self, name, target=None):
        directory = self.root/name
        directory.mkdir()
        if target:
            (directory/'python3').symlink_to(target)
        else:
            (directory/'python3').write_text('#!/bin/sh\nexit 1\n')
            (directory/'python3').chmod(0o755)
        return directory

    def test_a_first_python3_without_image_modules_is_shadowed_by_a_shim(self):
        bad = self.interpreter_dir('bad')
        path = os.pathsep.join([str(bad), '/usr/bin', '/bin'])
        shims = self.root/'shims'
        result = probe_runtime.probe_path({'PATH': path}, shims)
        first, rest = result.split(os.pathsep, 1)
        self.assertEqual(rest, path)
        self.assertEqual(Path(first).parent, shims)
        self.assertEqual(os.readlink(Path(first)/'python3'), self.chosen)
        resolved = shutil.which('python3', path=result)
        self.assertEqual(Path(resolved).parent, Path(first))
        self.assertEqual(subprocess.run([resolved, '-c', probe_runtime.IMAGE_MODULES]).returncode, 0)
        # Repeated gates reuse the same link.
        self.assertEqual(probe_runtime.probe_path({'PATH': path}, shims), result)
        self.assertEqual(sorted(child.name for child in Path(first).iterdir()), ['python3'])

    def test_a_capable_first_python3_and_a_machine_without_one_keep_path(self):
        good = self.interpreter_dir('good', self.chosen)
        path = os.pathsep.join([str(good), str(self.interpreter_dir('bad'))])
        self.assertEqual(probe_runtime.probe_path({'PATH': path}, self.root/'shims'), path)
        bad_only = str(self.root/'bad')
        with mock.patch.object(probe_runtime, 'has_image_modules', return_value=False):
            self.assertEqual(probe_runtime.probe_path({'PATH': bad_only}, self.root/'shims'), bad_only)
        self.assertFalse((self.root/'shims').exists())

    def test_gate_probe_environment_uses_the_probe_path(self):
        bad = self.interpreter_dir('bad')
        gate = land.Gate(self.root, 'HEAD', [], False, self.root/'gate.log',
                         environment={'PATH': str(bad)})
        with mock.patch.object(land, 'snapshot_runtime', return_value=self.root/'runtime'), \
             mock.patch.object(land, 'STATE', self.root/'state'):
            gate.env['UNBOUND'] = str(self.root/'unbound')
            gate.prepare_probe_runtime(self.root/'target')
        self.assertEqual(Path(gate.env['PATH'].split(os.pathsep)[0]).parent, self.root/'state/python')


class ParallelProbeTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        # Suite output roots as the fake suites below set them, so label reuse is read here too.
        for name, value in (('AGENTS', self.root/'agents'), ('CACHE', self.root/'cache')):
            patcher = mock.patch.object(suite_module, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)
        self.gate = land.Gate(self.root, 'HEAD', [], False, self.root/'gate.log', priority=True)
        self.script = self.root/'driver.py'
        self.script.write_text('''import json, os, sys, time
from pathlib import Path
name, peers, code = sys.argv[1:]
Path(name+'.start').touch()
deadline = time.monotonic()+8
while not all(Path(peer+'.start').exists() for peer in peers.split(',') if peer):
    if time.monotonic()>deadline: raise SystemExit(99)
    time.sleep(.01)
print(json.dumps({key:os.environ.get(key) for key in
 ('UNBOUND_PROBE_UNITY_VERSION', 'UNBOUND_SUITE_NO_EDITOR', 'UNBOUND_LAND_GATE')}),flush=True)
Path(name+'.finish').touch()
raise SystemExit(int(code))
''')

    def command(self, name, peers='', code=0):
        return shlex.join([sys.executable, str(self.script), name, peers, str(code)])

    def test_concurrent_success_has_separate_complete_logs_and_release_environments(self):
        self.gate.probes = [self.command(name, 'a,b,c') for name in ('a', 'b', 'c')]
        self.gate.releases = ['2022.3.10f1', '6000.0.71f1', '6000.0.62f1']
        self.gate.run_probes()
        self.assertEqual(len(list(self.root.glob('*.finish'))), 3)
        for index, release in enumerate(self.gate.releases, 1):
            log = self.root/f'gate.probes/{index:03d}.log'
            self.assertTrue(log.is_file())
            self.assertIn(release, log.read_text())
            self.assertIn('"UNBOUND_SUITE_NO_EDITOR": "1"', log.read_text())
            self.assertIn('"UNBOUND_LAND_GATE": "1"', log.read_text())
            self.assertIn(str(log), self.gate.log.read_text())

    def test_failure_retains_exit_code_and_owner_and_finishes_other_commands(self):
        self.gate.probes = [self.command('a', 'a,b,c'), self.command('b', 'a,b,c', 17),
                            self.command('c', 'a,b,c')]
        self.gate.probe_owners = [['first'], ['broken'], ['last']]
        with self.assertRaises(SystemExit) as error:
            self.gate.run_probes()
        self.assertEqual(error.exception.code, 5)
        self.assertEqual(len(list(self.root.glob('*.finish'))), 3)
        text = self.gate.log.read_text()
        self.assertIn('[broken]: exit 17', text)
        self.assertIn('[last]: exit 0', text)
        self.assertIn('UNBOUND_SUITE_NO_EDITOR', text)  # failing command's tail
        self.assertNotIn('UNBOUND_SUITE_NO_EDITOR', text.split('exit 17')[0])

    def test_exclusive_recipe_drains_both_sides_and_preserves_command_order(self):
        project = self.root/'tests/projects/private'
        project.mkdir(parents=True)
        script = project/'run.py'
        script.write_text("from pathlib import Path\nassert Path('a.finish').exists()\nassert Path('b.finish').exists()\nassert not Path('later.start').exists()\nPath('private.finish').touch()\n")
        (project/'gate.json').write_text('{"exclusive":true}')
        later = self.root/'later.py'
        later.write_text("from pathlib import Path\nassert Path('private.finish').exists()\nPath('later.start').touch()\n")
        self.gate.probes = [self.command('a', 'a,b'), self.command('b', 'a,b'),
                            f'{shlex.quote(sys.executable)} tests/projects/private/run.py',
                            shlex.join([sys.executable, str(later)])]
        self.gate.run_probes()
        self.assertTrue((self.root/'later.start').is_file())
        self.assertIn('(exclusive)', self.gate.log.read_text())

    def test_exclusive_legacy_helpers_order_setup_and_distinct_default_path_captures(self):
        project = self.root/'tests/projects/legacy'
        project.mkdir(parents=True)
        (project/'gate.json').write_text('{"exclusive":true}')
        (project/'run.py').write_text("import sys, time\nfrom pathlib import Path\nif sys.argv[1]=='prepare':\n    Path('shared-project').mkdir()\n    time.sleep(.1)\n    Path('shared-project/ready').touch()\nelse:\n    assert Path('shared-project/ready').exists()\n    lock=Path('shared-project/capturing')\n    with lock.open('x'): pass\n    result=Path('shared-project/result')\n    result.write_text(sys.argv[2])\n    time.sleep(.05)\n    assert result.read_text()==sys.argv[2]\n    Path(sys.argv[2]+'.finish').touch()\n    lock.unlink()\n")
        self.gate.probes = [f'{shlex.quote(sys.executable)} tests/projects/legacy/run.py {args}'
                            for args in ('prepare', 'capture left', 'capture right')]
        self.gate.run_probes()
        self.assertTrue((self.root/'left.finish').exists())
        self.assertTrue((self.root/'right.finish').exists())
        self.assertEqual((self.root/'shared-project/result').read_text(), 'right')

    def test_driver_pool_is_bounded(self):
        import threading
        lock = threading.Lock()
        active = peak = 0
        self.gate.probes = ['control']*9
        def step(*args, **kwargs):
            nonlocal active, peak
            with lock:
                active += 1
                peak = max(peak, active)
            time.sleep(.03)
            with lock:
                active -= 1
            return 0
        with mock.patch.object(land, 'EXPLICIT_PROBE_WORKERS', 2), mock.patch.object(self.gate, 'step', side_effect=step):
            self.gate.run_probes()
        self.assertEqual(peak, 2)

    def test_driver_exception_stops_other_running_process_trees(self):
        marker = self.root/'sleeping.pid'
        source = f'import os,time; from pathlib import Path; Path({str(marker)!r}).write_text(str(os.getpid())); time.sleep(30)'
        self.gate.probes = [shlex.join([sys.executable, '-c', source]), 'interrupt-control']
        original_step = self.gate.step
        def step(name, command, **kwargs):
            if command == 'interrupt-control':
                deadline = time.monotonic()+5
                while not marker.exists():
                    if time.monotonic() >= deadline:
                        raise AssertionError('peer never started')
                    time.sleep(.01)
                raise RuntimeError('interrupted control')
            return original_step(name, command, **kwargs)
        started = time.monotonic()
        with mock.patch.object(self.gate, 'step', side_effect=step), self.assertRaisesRegex(RuntimeError, 'interrupted control'):
            self.gate.run_probes()
        self.assertLess(time.monotonic()-started, 5)
        process = Path('/proc')/marker.read_text()/'stat'
        self.assertTrue(not process.exists() or process.read_text().rsplit(')', 1)[1].split()[0] == 'Z')
        self.assertFalse(self.gate.processes)

    def test_editor_guard_failure_is_local_to_its_command(self):
        self.gate.probes = [self.command('a', 'a,b'), self.command('b', 'a,b')]
        # Exercise the guard verdict without launching an Editor or a fake launcher.
        original_remove = land.EDITOR_WATCH.remove
        def verdict(pid):
            original_remove(pid)
            return 'guard control'
        with mock.patch.object(land.EDITOR_WATCH, 'remove', side_effect=verdict):
            with self.assertRaises(SystemExit) as error:
                self.gate.run_probes()
        self.assertEqual(error.exception.code, 5)
        self.assertEqual(len(list(self.root.glob('*.finish'))), 2)
        self.assertIn(f'exit {land.EDITOR_EXIT}', self.gate.log.read_text())

    def test_exclusive_suite_selection_and_declaration_lookup(self):
        project = self.root/'tests/projects/private'
        project.mkdir(parents=True)
        (project/'gate.json').write_text('{"exclusive":true,"commands":["custom-driver"]}')
        self.gate.probes = ['custom-driver', 'python3 tools/agents/suite.py --only private,ordinary',
                            'python3 tools/agents/suite.py --only private # --only ordinary',
                            'python3 tools/agents/suite.py --only=`printf private`',
                            'python3 tools/agents/suite.py --only private && true', 'ordinary']
        with mock.patch.object(self.gate, 'step', return_value=0):
            self.gate.run_probes()
        self.assertEqual(self.gate.log.read_text().count('(exclusive)'), 5)
        import suite
        (project/'gate.json').write_text('{"exclusive":true}')
        self.assertNotIsInstance(suite.declared('private', land.default_release(), self.root/'tests/projects'), suite.NoRecipe)

    def test_suite_also_runs_exclusive_probe_between_parallel_groups(self):
        import suite
        for name in ('a', 'b', 'c', 'd'):
            project = self.root/'tests/projects'/name
            (project/'Reference').mkdir(parents=True)
            if name == 'c':
                (project/'gate.json').write_text('{"exclusive":true}')
        private = self.root/'private.py'
        private.write_text("from pathlib import Path\nassert Path('a.finish').exists()\nassert Path('b.finish').exists()\nassert not Path('d.start').exists()\nPath('c.finish').touch()\n")
        later = self.root/'later.py'
        later.write_text("from pathlib import Path\nassert Path('c.finish').exists()\nPath('d.start').touch()\n")
        commands = {'a': shlex.split(self.command('a', 'a,b')), 'b': shlex.split(self.command('b', 'a,b')),
                    'c': [sys.executable, str(private)], 'd': [sys.executable, str(later)]}
        table = {name: [suite.Step('compare', command)] for name, command in commands.items()}
        cli = self.root/'cli'
        cli.symlink_to(sys.executable)
        argv = ['suite.py', '--cli', str(cli), '--label', 'exclusive', '--against', 'none', '--jobs', '4']
        with mock.patch.multiple(suite, REPO=self.root, PROJECTS=self.root/'tests/projects',
                                 CACHE=self.root/'cache', AGENTS=self.root/'agents'), \
             mock.patch.object(sys, 'argv', argv), mock.patch.object(suite, 'recipes', return_value=table), \
             mock.patch.object(suite, 'managed_for', return_value=self.root), \
             mock.patch.object(suite, 'make_runtime', return_value=self.root), \
             mock.patch.object(suite.signal, 'signal'):
            self.assertEqual(suite.main(), 0)
        self.assertTrue((self.root/'d.start').is_file())

    def fake_suite(self, names):
        source = self.root/'tools/agents/suite.py'
        source.parent.mkdir(parents=True, exist_ok=True)
        actual = Path(__file__).resolve().parent
        for name in names:
            (self.root/'tests/projects'/name/'Reference').mkdir(parents=True, exist_ok=True)
        source.write_text(f"import sys\nsys.path.insert(0, {str(actual)!r})\n" + 'from pathlib import Path\nimport suite\nroot=Path.cwd()\nsuite.REPO=root\nsuite.PROJECTS=root/\'tests/projects\'\nsuite.CACHE=root/\'cache\'\nsuite.AGENTS=root/\'agents\'\nsuite.default_cli=lambda: Path(sys.executable)\nsuite.managed_for=lambda cli: root\nsuite.make_runtime=lambda *args: root\nsuite.recipes=lambda release: {name:[suite.Step(\'compare\',[sys.executable,\'-c\',\'print("ok")\'])] for name in ' + repr(tuple(names)) + '}\nraise SystemExit(suite.main())\n')

    def test_fixed_explicit_suite_label_is_renewed_when_a_retry_runs_it_again(self):
        self.fake_suite(['a'])
        command = 'python3 tools/agents/suite.py --only a --label requested > out.log'
        self.gate.probes = [command]
        self.gate.run_probes()
        # Train failure isolation runs the same request again in a later gate.
        retry = land.Gate(self.root, 'HEAD', [command], False, self.root/'retry.log', priority=True)
        with contextlib.redirect_stdout(io.StringIO()) as shown:
            retry.run_probes()
        labels = sorted(path.parent.name for path in (self.root/'agents/suite').glob('*/summary.json'))
        self.assertEqual(len(labels), 2)
        self.assertEqual(labels[0], 'requested')
        self.assertRegex(labels[1], r'^requested-retry-\d+$')
        self.assertIn(f'this run uses label {labels[1]}', (self.root/'retry.log').read_text())
        self.assertIn(f'this run uses label {labels[1]}', shown.getvalue())
        self.assertIn(f'--label {labels[1]}', (self.root/'retry.log').read_text())
        self.assertNotIn('this run uses label', (self.root/'gate.log').read_text())

    def test_label_renewal_leaves_expansions_comments_and_other_commands_alone(self):
        (self.root/'agents/suite/used').mkdir(parents=True)
        (self.root/'cache/validation/suite/work-only').mkdir(parents=True)
        for command in ['python3 tools/agents/suite.py --only a --label "x-$(date +%s%N)"',
                        'python3 tools/agents/suite.py --only a --label used # keep',
                        'python3 tools/agents/suite.py --only a --label used\necho done',
                        'cd tests && python3 ../tools/agents/suite.py --only a --label used',
                        'python3 tests/projects/a/run.py --label used',
                        'python3 tools/agents/suite.py --only a --label fresh',
                        'python3 tools/agents/suite.py --only a']:
            self.assertEqual(land.fresh_suite_label(command), (command, None), command)
        for command, label in [('python3 tools/agents/suite.py --only a --label used', 'used'),
                               ('python3 tools/agents/suite.py --label=unused --only a --label=work-only', 'work-only'),
                               ('/usr/bin/python3 -u tools/agents/suite.py --label used --only a 2>&1', 'used')]:
            renewed, fresh = land.fresh_suite_label(command)
            self.assertRegex(fresh, rf'^{label}-retry-\d+$')
            self.assertEqual(land.suite_label(land.suite_arguments(renewed)), fresh)
            self.assertTrue(renewed.startswith(command))

    def test_explicit_suites_have_unique_labels_and_preserve_shell_expansions(self):
        source = self.root/'tools/agents/suite.py'
        source.parent.mkdir(parents=True)
        actual = Path(__file__).resolve().parent
        for name in ('a', 'b', 'c'):
            (self.root/'tests/projects'/name/'Reference').mkdir(parents=True)
        # Real suite.main in independent interpreters, using compare-only recipes and a
        # frozen default-label clock so the original collision is deterministic.
        source.write_text(f"import sys\nsys.path.insert(0, {str(actual)!r})\n" + 'import datetime, os\nfrom pathlib import Path\nimport suite\nclass FixedTime(datetime.datetime):\n    @classmethod\n    def now(cls, tz=None): return cls(2026, 11, 12, 12)\nsuite.datetime.datetime=FixedTime\nroot=Path.cwd()\nsuite.REPO=root\nsuite.PROJECTS=root/\'tests/projects\'\nsuite.CACHE=root/\'cache\'\nsuite.AGENTS=root/\'agents\'\nsuite.default_cli=lambda: Path(sys.executable)\nsuite.managed_for=lambda cli: root\nsuite.make_runtime=lambda *args: root\nsuite.recipes=lambda release: {name:[suite.Step(\'compare\',[sys.executable,\'-c\',\'import os; print(os.environ["UNBOUND_PROBE_UNITY_VERSION"])\'])] for name in (\'a\',\'b\',\'c\')}\nraise SystemExit(suite.main())\n')
        self.gate.probes = [
            'python3 tools/agents/suite.py --only a --release "$UNBOUND_PROBE_UNITY_VERSION" > first.log # trailing comment',
            'python3 tools/agents/suite.py --only=b --jobs "$CONTROL_JOBS" > second.log',
            'python3 tools/agents/suite.py --only c --label requested > third.log']
        self.gate.env['CONTROL_JOBS'] = '3'
        self.gate.run_probes()
        summaries = [json.loads(path.read_text()) for path in (self.root/'agents/suite').glob('*/summary.json')]
        self.assertEqual(len(summaries), 3)
        self.assertEqual(len({row['label'] for row in summaries}), 3)
        self.assertIn('requested', {row['label'] for row in summaries})
        for row in summaries:
            self.assertEqual(row['release'], land.default_release())
        self.assertIn('3 at a time', (self.root/'second.log').read_text())

    def test_invalid_exclusive_metadata_fails_before_any_command(self):
        project = self.root/'tests/projects/private'
        project.mkdir(parents=True)
        (project/'gate.json').write_text('{"exclusive":"yes"}')
        self.gate.probes = ['control']
        with mock.patch.object(self.gate, 'step') as step, self.assertRaises(SystemExit) as error:
            self.gate.run_probes()
        self.assertEqual(error.exception.code, 2)
        step.assert_not_called()


class ProbePreflightTests(unittest.TestCase):
    def test_invalid_explicit_commands_fail_before_build_or_cache_lookup(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'tools/agents').mkdir(parents=True)
            (root/'tools/agents/suite.py').touch()
            for probe in ('', '# comment', 'python3 "oops', 'bogus-executable-missing',
                          './tools/agents', 'tools/agents/suite.py',
                          'python3 tests/projects/lighting/run.py gate --release "$UNBOUND_PROBE_UNITY_VERSION"',
                          'bash "missing script.sh"', 'UNBOUND_OFFLINE=1 python3 -B -W ignore -- missing.py',
                          'python3 tools/agents/suite.py --only absent',
                          'python3 -B ./tools/agents/suite.py --only absent',
                          'python3 tools/agents/suite.py --only absent --release "$UNBOUND_PROBE_UNITY_VERSION"',
                          'python3 tools/agents/suite.py --only="$PROBE,absent" --jobs="$JOBS"',
                          'FOO=1 python3 ./tools/agents/suite.py --only',
                          'python3 tools/agents/suite.py --jobs zero',
                          'python3 tools/agents/suite.py --onyl absent',
                          'python3 tools/agents/suite.py --only=../projects',
                          'python3 tools/agents/suite.py --only='):
                errors = io.StringIO()
                with self.subTest(probe=probe), mock.patch.object(land, 'git') as git:
                    with contextlib.redirect_stderr(errors), self.assertRaises(SystemExit) as failure:
                        land.run_gate(root, 'main', [probe], False, 'control')
                    self.assertEqual(failure.exception.code, 2)
                    self.assertIn('--probe', errors.getvalue())
                    git.assert_not_called()

    def test_shell_and_generated_inputs_are_left_to_the_real_gate(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'script name.py').write_text('raise SystemExit(1)')
            (root/'script#1.py').write_text('raise SystemExit(1)')
            (root/'probe.sh').write_text('#!/bin/sh\ntouch marker\n')
            (root/'probe.sh').chmod(0o755)
            land.validate_probes(root, [
                'python3 script#1.py # optional comment',
                'python3 -B "script name.py"', 'python3 -m unittest discover', 'python3 -c "print(1)"',
                'true', './probe.sh', 'cd tests && python3 relative.py', '"$UNBOUND" doctor',
                'python3 "$WORK/generated.py"', './target/release/unbound --version',
                'python3 script*.py', 'echo $(touch marker)', 'echo missing.py > marker'])
            self.assertFalse((root/'marker').exists())

    def test_literal_suite_paths_with_valid_or_dynamic_arguments(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'tests/projects/control/Reference').mkdir(parents=True)
            script = root/'tools/agents/suite.py'
            script.parent.mkdir(parents=True)
            script.write_text('#!/usr/bin/env python3\nraise SystemExit(1)')
            script.chmod(0o755)
            land.validate_probes(root, [
                './tools/agents/suite.py --only control --jobs 1',
                'python3 -- ./tools/agents/suite.py --only=control # --ignored',
                'python3 -B tools/agents/suite.py --only "$PROBE" --jobs "$JOBS"',
                'python3 tools/agents/suite.py --only control --release "$UNBOUND_PROBE_UNITY_VERSION"',
                f'python3 {script} --only control',
            ])
            with self.assertRaises(SystemExit):
                land.validate_probes(root, [f'python3 {script} --only absent'])


class GateCacheTests(unittest.TestCase):
    def test_base_and_union_coverage_change_the_pass_key(self):
        root = Path('/tmp/train-key-control')
        options = dict(base='base', changed=['crates/alpha/src/lib.rs'], crates=['alpha'])
        original = land.stamp_path('tree', [], False, root, **options)
        for key, value in [('base', 'other'), ('changed', ['managed/Control.cs']), ('crates', ['beta'])]:
            changed = dict(options, **{key: value})
            with self.subTest(key=key):
                self.assertNotEqual(original, land.stamp_path('tree', [], False, root, **changed))


TRAIN_CALLER = r'''
import contextlib, json, os, sys, time
from pathlib import Path
sys.path.insert(0, sys.argv[1])
import land, land_train
land.STATE = Path(sys.argv[2])
os.environ['UNBOUND_RUNTIME_CACHE'] = str(land.STATE/'runtimes')
land.integration_root = lambda: land.STATE/'integration'
land_train.POLL_SECONDS = .02
if 'TRAIN_COLLECT_SECONDS' in os.environ:
    land_train.COLLECT_SECONDS = float(os.environ['TRAIN_COLLECT_SECONDS'])
events = Path(sys.argv[3])
def event(value):
    with events.open('a') as stream:
        stream.write(json.dumps(value)+'\n')
def gate(root, base, probes, full, branch, **options):
    values = {path.name: path.read_text().strip() for path in root.glob('*.txt')}
    if os.environ.get('TRAIN_MAKE_TARGET'):
        import build  # what tools/build.py claims for this checkout
        target = build.default_target(root, build.build_root(options['environment']))
        target.mkdir(parents=True, exist_ok=True)
        (target/'.unbound-source-root').write_text(str(Path(root).resolve())+'\n')
    event({'gate': values, 'root': str(root), 'probes': probes, 'crates': options['crates'],
           'changed': options['changed'], 'priority': options['priority'],
           'automatic': options.get('automatic', []), 'postland': [list(row) for row in options.get('postland', [])],
           'probe_owners': options.get('probe_owners', [])})
    log = options['log']
    log.write_text('fixture gate: '+json.dumps(values)+'\n')
    if probes and all(command.startswith('python3 -c ') for command in probes):
        real = land.Gate(root, base, probes, full, log, releases=options['releases'],
                         probe_owners=options.get('probe_owners'))
        real.run_probes()
    automatic = [row for row in options.get('automatic', []) if row[1].startswith('python3 -c ')]
    if automatic:
        real = land.Gate(root, base, [], full, log, automatic=automatic)
        real.run_automatic_probes()
    marker = land.STATE/'gate-running'
    marker.write_text('running')
    if (land.STATE/'pause-gate').exists():
        deadline = time.monotonic()+10
        while (land.STATE/'pause-gate').exists() and time.monotonic()<deadline:
            time.sleep(.02)
    if values.get('bad.txt') == 'fail' or ('probe-b' in probes and values.get('bad-probe.txt') == 'fail') or ('probe-a' in probes and (values.get('a.txt') != 'ok' or values.get('break-a.txt') == 'yes')):
        raise SystemExit(5)
    return None
if os.environ.get('TRAIN_PAUSE_SELECTION'):
    original_selection = land.automatic_checks
    def pause_selection(*args, **kwargs):
        land.automatic_checks = original_selection
        (land.STATE/'selecting').touch()
        while (land.STATE/'pause-selection').exists():
            time.sleep(.02)
        return original_selection(*args, **kwargs)
    land.automatic_checks = pause_selection
if os.environ.get('TRAIN_LEGACY_REQUEST'):
    original_selection = land.automatic_checks
    def legacy_selection(*args, **kwargs):
        land.automatic_checks = original_selection
        return []
    land.automatic_checks = legacy_selection
    original_register = land_train.Queue.register
    @contextlib.contextmanager
    def legacy_register(self, entry):
        entry = dict(entry)
        entry.pop('automatic', None)
        entry.pop('probe_environment', None)
        with original_register(self, entry) as value:
            yield value
    land_train.Queue.register = legacy_register
land.run_gate = gate
land.pin_main = lambda *args, **kwargs: None
# Processes outside the fixture never use its checkouts; a control names the ones that do.
land.live_process_paths = lambda: [path for path in os.environ.get('TRAIN_LIVE_PATHS', '').split(os.pathsep) if path]
land.request_postland = lambda main: event({'postland_request': str(main)})
if not os.environ.get('TRAIN_REAL_PUSH'):
    land.push_main = lambda *args: event({'push': True})
if os.environ.get('TRAIN_CRASH_AFTER_ADVANCE'):
    def crash(*args, **kwargs):
        os._exit(73)
    land_train.LandTrain.record = crash
if os.environ.get('TRAIN_PAUSE_LOCK'):
    original_lock = land.land_lock
    @contextlib.contextmanager
    def paused_lock(*args, **kwargs):
        (land.STATE/'before-lock').write_text('waiting')
        while (land.STATE/'pause-lock').exists():
            time.sleep(.02)
        with original_lock(*args, **kwargs) as value:
            yield value
    land.land_lock = paused_lock
if os.environ.get('TRAIN_PAUSE_LEADER'):
    original_lead = land_train.LandTrain.lead
    def paused_lead(self):
        (land.STATE/'leader-running').write_text('waiting')
        while (land.STATE/'pause-leader').exists():
            time.sleep(.02)
        return original_lead(self)
    land_train.LandTrain.lead = paused_lead
if any(os.environ.get(key) for key in ('TRAIN_CRASH_FINAL', 'TRAIN_CRASH_PREFIX', 'TRAIN_CRASH_AFTER_FINAL_RECORD')):
    original_record = land_train.LandTrain.record
    def crash_record(self, entry, result):
        if os.environ.get('TRAIN_CRASH_FINAL') and entry['branch'] == 'second':
            os._exit(73)
        original_record(self, entry, result)
        if ((os.environ.get('TRAIN_CRASH_PREFIX') and entry['branch'] == 'first') or
                (os.environ.get('TRAIN_CRASH_AFTER_FINAL_RECORD') and entry['branch'] == 'second')):
            os._exit(73)
    land_train.LandTrain.record = crash_record
sys.argv = ['land.py', *sys.argv[4:]]
raise SystemExit(land.main())
'''


class TrainIntegrationTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.repo = self.root/'repo'
        self.repo.mkdir()
        self.state = self.root/'state'
        self.state.mkdir()
        self.events = self.root/'events.jsonl'
        self.caller = self.root/'caller.py'
        self.caller.write_text(TRAIN_CALLER)
        # The fake gate handles these commands in-process, after normal command validation.
        for name in ('probe-a', 'probe-b', 'probe-common'):
            (self.root/name).symlink_to(shutil.which('true'))
        self.children = []
        self.addCleanup(self.stop_children)
        self.git('init', '-q', '-b', 'main')
        self.git('config', 'user.name', 'Train Control')
        self.git('config', 'user.email', 'train@example.invalid')
        self.git('config', 'core.hooksPath', '/dev/null')
        (self.repo/'shared.txt').write_text('base\n')
        for name in ('alpha', 'beta', 'gamma'):
            path = self.repo/'crates'/name
            (path/'src').mkdir(parents=True)
            (path/'Cargo.toml').write_text(f'[package]\nname = "{name}"\nversion = "0.1.0"\n')
            (path/'src/lib.rs').write_text('// base\n')
        reference = self.repo/'tests/projects/control/Reference'
        reference.mkdir(parents=True)
        (reference.parent/'gate.json').write_text(json.dumps({'commands': ['true']}))
        for name in ('a', 'b'):
            (reference/(name+'.json')).write_text('{"value":0}\n')
        self.git('add', '.')
        self.git('commit', '-qm', 'test(agents): train base')

    def stop_children(self):
        for process, stream in self.children:
            if process.poll() is None:
                os.killpg(process.pid, signal.SIGKILL)
            process.wait(timeout=5)
            stream.close()

    def git(self, *args, cwd=None):
        return subprocess.run(['git', *args], cwd=cwd or self.repo, check=True,
                              capture_output=True, text=True).stdout.strip()

    def branch(self, name, files, base='main', message=None):
        path = self.root/name
        self.git('worktree', 'add', '-q', '-b', name, str(path), base)
        for file, text in files.items():
            target = path/file
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(text)
        self.git('add', '.', cwd=path)
        self.git('commit', '-qm', message or f'test(agents): train {name}', cwd=path)
        return path

    def start(self, path, probes=(), *, crash=False, pause_lock=False, pause_leader=False,
              crash_final=False, crash_prefix=False, crash_after_final_record=False, probe_release=None, legacy=False,
              real_push=False, extra_env=None):
        log = self.root/(path.name+'.log')
        stream = log.open('w')
        env = dict(os.environ, UNBOUND_LAND_NO_PUSH='1', **(extra_env or {}))
        env['PATH'] = str(self.root)+os.pathsep+env['PATH']
        if real_push:
            env.pop('UNBOUND_LAND_NO_PUSH', None)
            env['TRAIN_REAL_PUSH'] = '1'
        if probe_release is not None:
            env[land.RELEASE_VARIABLE] = probe_release
        settings = {'TRAIN_LEGACY_REQUEST': legacy, 'TRAIN_CRASH_AFTER_ADVANCE': crash, 'TRAIN_PAUSE_LOCK': pause_lock,
                    'TRAIN_PAUSE_LEADER': pause_leader, 'TRAIN_CRASH_FINAL': crash_final,
                    'TRAIN_CRASH_PREFIX': crash_prefix,
                    'TRAIN_CRASH_AFTER_FINAL_RECORD': crash_after_final_record}
        for key, enabled in settings.items():
            env.pop(key, None)
            if enabled:
                env[key] = '1'
        command = [sys.executable, str(self.caller), str(Path(land.__file__).parent),
                   str(self.state), str(self.events)]
        for probe in probes:
            command += ['--probe', probe]
        process = subprocess.Popen(command, cwd=path, env=env, stdout=stream,
                                   stderr=subprocess.STDOUT, start_new_session=True)
        self.children.append((process, stream))
        return process, log

    def wait_for(self, predicate, message):
        deadline = time.monotonic()+15
        while time.monotonic()<deadline:
            if predicate():
                return
            time.sleep(.02)
        self.fail(message+'\n'+ '\n'.join(path.read_text() for path in self.root.glob('*.log')))

    def registered(self, count):
        def ready():
            path = self.state/'land-queue.json'
            return path.exists() and len(json.loads(path.read_text())['entries']) == count
        self.wait_for(ready, f'{count} callers did not register')

    def finish(self, workers):
        results = []
        for process, log in workers:
            try:
                code = process.wait(timeout=20)
            except subprocess.TimeoutExpired:
                self.fail('caller stalled:\n'+log.read_text())
            results.append((code, log.read_text()))
        return results

    def rows(self):
        path = self.state/'landed.jsonl'
        return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []

    def gates(self):
        if not self.events.exists():
            return []
        return [json.loads(line) for line in self.events.read_text().splitlines() if '"gate"' in line]

    @contextlib.contextmanager
    def hold(self):
        with (self.state/'land.lock').open('a') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            yield

    def test_missing_script_rejected_before_joining_or_blocking_the_train(self):
        branch = self.branch('first', {'a.txt': 'ok'})
        code, log = self.finish([self.start(branch, ['python3 tests/projects/lighting/run.py gate'])])[0]
        self.assertEqual(code, 2, log)
        self.assertIn('tests/projects/lighting/run.py', log)
        self.assertFalse((self.state/'land-queue.json').exists())
        self.assertEqual(self.gates(), [])

    def test_nearby_requests_share_a_gate_without_holding_the_land_lock_while_planning(self):
        first = self.branch('first', {'a.txt': 'ok'})
        second = self.branch('second', {'b.txt': 'ok'})
        pause = self.state/'pause-selection'
        pause.touch()
        preparing = self.start(second, extra_env={'TRAIN_PAUSE_SELECTION': '1'})
        self.wait_for((self.state/'selecting').exists, 'second caller did not start selecting')
        ready = self.start(first)
        self.wait_for(lambda: 'collecting' in ready[1].read_text() or (self.state/'gate-running').exists(),
                      'first caller did not reach the train')
        self.assertIn('collecting', ready[1].read_text())
        with self.hold():
            pause.unlink()
            self.registered(2)
        results = self.finish([ready, preparing])
        self.assertEqual([code for code, _ in results], [0, 0], results)
        self.assertEqual(len(self.gates()), 1)
        self.assertEqual([row['branch'] for row in self.rows()], ['first', 'second'])

    def test_slow_selection_does_not_stall_a_ready_train(self):
        first = self.branch('first', {'a.txt': 'ok'})
        second = self.branch('second', {'b.txt': 'ok'})
        pause = self.state/'pause-selection'
        pause.touch()
        preparing = self.start(second, extra_env={'TRAIN_PAUSE_SELECTION': '1'})
        self.wait_for((self.state/'selecting').exists, 'second caller did not start selecting')
        ready = self.start(first, extra_env={'TRAIN_COLLECT_SECONDS': '.1'})
        code, output = self.finish([ready])[0]
        self.assertEqual(code, 0, output)
        self.assertIn('collecting', output)
        self.assertEqual([row['branch'] for row in self.rows()], ['first'])
        pause.unlink()
        self.assertEqual(self.finish([preparing])[0][0], 0)
        self.assertEqual(len(self.gates()), 2)

    def test_affected_unit_checks_run_before_queue_and_remain_in_postland(self):
        checks = ['python3 -W ignore -m unittest discover -s tests/projects/control -p test_control.py',
                  'python3 tests/projects/control/test_control.py', 'python3 run_after_build.py']
        project = self.repo/'tests/projects/control'
        (project/'gate.json').write_text(json.dumps({'commands': ['true'], 'fast_commands': checks,
                                                     'engine_paths': ['crates/alpha/']}))
        (project/'test_control.py').write_text("""import os, unittest
from pathlib import Path
class Control(unittest.TestCase):
    def test_check(self):
        self.assertEqual(os.environ['UNBOUND_PROBE_UNITY_VERSION'], '2022.3.10f1')
        self.assertEqual(os.environ['UNBOUND_SUITE_NO_EDITOR'], '1')
        self.assertNotIn('UNBOUND_LAND_GATE', os.environ)
        with Path(os.environ['RESULT']).open('a') as result:
            result.write('x')
        self.assertNotIn('broken', Path('crates/alpha/src/lib.rs').read_text())
if __name__ == '__main__':
    unittest.main()
""")
        self.git('add', '.')
        self.git('commit', '-qm', 'test(agents): targeted unit checks')
        result = self.root/'result'
        def run(name, crate):
            path = self.branch(name, {f'crates/{crate}/src/lib.rs': f'// {name}\n'})
            return self.finish([self.start(path, probe_release='2022.3.10f1',
                                           extra_env={'RESULT': str(result)})])[0]
        code, log = run('broken', 'alpha')
        self.assertEqual(code, 5, log)
        self.assertIn('broken', log)
        self.assertFalse((self.state/'land-queue.json').exists())
        self.assertEqual(self.gates(), [])
        self.assertEqual(result.read_text(), 'xx')
        code, log = run('unaffected', 'beta')
        self.assertEqual(code, 0, log)
        self.assertEqual(result.read_text(), 'xx')
        code, log = run('fixed', 'alpha')
        self.assertEqual(code, 0, log)
        self.assertEqual(result.read_text(), 'xxxx')
        self.assertEqual([row[1] for row in self.rows()[-1]['automatic'] if row[2] == 'fast check'], checks)

    def test_unit_check_cannot_write_into_the_checkout(self):
        project = 'tests/projects/control'
        branch = self.branch('writer', {
            project+'/gate.json': json.dumps({'commands': ['true'],
                                              'fast_commands': [f'python3 {project}/test_writer.py']}),
            project+'/test_writer.py': 'from pathlib import Path\nPath("leak.txt").touch()\n'})
        code, log = self.finish([self.start(branch)])[0]
        self.assertEqual(code, 5, log)
        self.assertIn('leak.txt', log)
        self.assertEqual(self.gates(), [])

    def test_automatic_checks_union_each_branch_even_when_later_edits_revert_a_path(self):
        for name, crate in [('left', 'alpha'), ('right', 'beta')]:
            project = self.repo/'tests/projects'/name
            (project/'Reference').mkdir(parents=True)
            (project/'Reference/control.json').write_text('{}\n')
            (project/'gate.json').write_text(json.dumps({
                'commands': [name+'-check'], 'engine_paths': ['crates/'+crate+'/'],
                'fast_commands': ['shared-fast-check']}))
        self.git('add', '.')
        self.git('commit', '-qm', 'test(agents): automatic train fixtures')
        first = self.branch('first', {'crates/alpha/src/lib.rs': '// edited\n'})
        second = self.branch('second', {'crates/alpha/src/lib.rs': '// base\n',
                                        'crates/beta/src/lib.rs': '// edited\n'}, base='first')
        with self.hold():
            workers = [self.start(first)]
            self.registered(1)
            workers.append(self.start(second))
            self.registered(2)
        results = self.finish(workers)
        self.assertEqual([code for code, _ in results], [0, 0], results)
        gates = self.gates()
        self.assertEqual(len(gates), 1)
        self.assertEqual(gates[0]['automatic'], [])  # run after landing, outside the lock
        checks = gates[0]['postland']
        self.assertEqual(sum(row[1] == 'shared-fast-check' for row in checks), 1, gates)
        rows = self.rows()
        self.assertEqual(sorted(row[0] for row in rows[0]['automatic'] if 'suite.py' in row[1]), ['left'])
        self.assertEqual(sorted(row[0] for row in rows[1]['automatic'] if 'suite.py' in row[1]), ['left', 'right'])
        suites = [row[0] for row in checks if 'tools/agents/suite.py' in row[1]]
        self.assertEqual(sorted(suites), ['left', 'right'])
        self.assertEqual(len({land.automatic_key(row[1], row[3]) for row in checks}), len(checks))

    def test_automatic_checks_are_recorded_with_landings_and_never_fail_the_train(self):
        project = self.repo/'tests/projects/left'
        (project/'Reference').mkdir(parents=True)
        (project/'Reference/control.json').write_text('{}\n')
        (project/'gate.json').write_text(json.dumps({
            'commands': ['left-check'], 'engine_paths': ['crates/alpha/']}))
        self.git('add', '.')
        self.git('commit', '-qm', 'test(agents): automatic prefix fixture')
        first = self.branch('first', {'crates/alpha/src/lib.rs': '// edited\n'})
        second = self.branch('second', {'bad.txt': 'fail\n'})
        third = self.branch('third', {'break-left.txt': 'yes\n'})
        with self.hold():
            workers = []
            for count, path in enumerate((first, second, third), 1):
                workers.append(self.start(path))
                self.registered(count)
        results = self.finish(workers)
        self.assertEqual([code for code, _ in results], [0, 5, 0], results)
        rows = self.rows()
        self.assertEqual([row['branch'] for row in rows], ['first', 'third'])
        self.assertTrue(any(row[0] == 'left' for row in rows[0]['automatic']))
        self.assertEqual(rows[1]['automatic'], [])
        self.assertTrue(all(gate['automatic'] == [] for gate in self.gates()))

    def test_invalid_automatic_metadata_rejects_only_its_branch(self):
        first = self.branch('first', {'tests/projects/control/gate.json':
                                     '{"commands":["true"],"fast_commands":false}\n'})
        second = self.branch('second', {'good.txt': 'ok\n'})
        rejected = self.start(first)
        self.assertEqual(rejected[0].wait(timeout=5), 2)
        with self.hold():
            peer = self.start(second)
            self.registered(1)
        results = self.finish([peer])
        self.assertEqual(results[0][0], 0, results)
        self.assertEqual([row['branch'] for row in self.rows()], ['second'])

    def test_train_preserves_each_callers_automatic_release_override(self):
        metadata = self.repo/'tests/projects/control/gate.json'
        metadata.write_text(json.dumps({'commands': ['true'], 'fast_commands': ['shared-fast']}))
        self.git('add', '.')
        self.git('commit', '-qm', 'test(agents): release control metadata')
        first = self.branch('first', {'a.txt': 'ok\n'})
        second = self.branch('second', {'b.txt': 'ok\n'})
        with self.hold():
            workers = [self.start(first, probe_release='6000.0.71f1')]
            self.registered(1)
            workers.append(self.start(second, probe_release='2022.3.10f1'))
            self.registered(2)
        results = self.finish(workers)
        self.assertEqual([code for code, _ in results], [0, 0], results)
        checks = self.gates()[0]['postland']
        self.assertEqual({row[3] for row in checks}, {'6000.0.71f1', '2022.3.10f1'})
        self.assertEqual([row[1] for row in checks], ['shared-fast', 'shared-fast'])

    def test_rejected_leader_returns_before_a_peers_gate_completes(self):
        first = self.branch('first', {'shared.txt': 'branch edit\n'})
        second = self.branch('second', {'good.txt': 'ok\n'})
        (self.repo/'shared.txt').write_text('main edit\n')
        self.git('add', '.')
        self.git('commit', '-qm', 'test(agents): concurrent main control')
        (self.state/'pause-leader').write_text('pause')
        rejected = self.start(first, pause_leader=True)
        self.wait_for(lambda: (self.state/'leader-running').exists(), 'leader did not start')
        peer = self.start(second)
        self.registered(2)
        (self.state/'pause-gate').write_text('pause')
        (self.state/'pause-leader').unlink()
        self.assertEqual(rejected[0].wait(timeout=4), 3)
        self.wait_for(lambda: (self.state/'gate-running').exists(), 'peer did not take over')
        self.assertIsNone(peer[0].poll())
        self.assertEqual(self.rows(), [])
        (self.state/'pause-gate').unlink()
        self.assertEqual(self.finish([peer])[0][0], 0)
        self.assertEqual([row['branch'] for row in self.rows()], ['second'])

    def test_rejected_ancestor_automatic_checks_survive_a_leader_handoff(self):
        project = self.repo/'tests/projects/left'
        (project/'Reference').mkdir(parents=True)
        (project/'Reference/control.json').write_text('{}\n')
        (project/'gate.json').write_text(json.dumps({
            'commands': ['left-check'], 'engine_paths': ['crates/alpha/']}))
        self.git('add', '.')
        self.git('commit', '-qm', 'test(agents): inherited automatic control')
        first = self.branch('first', {'a.txt': 'wrong\n', 'crates/alpha/src/lib.rs': '// edited\n'})
        second = self.branch('second', {'a.txt': 'ok\n', 'crates/alpha/src/lib.rs': '// base\n',
                                       'break-left.txt': 'yes\n'}, base='first')
        (self.state/'pause-leader').write_text('pause')
        owner = self.start(first, ['probe-a'], pause_leader=True)
        self.wait_for(lambda: (self.state/'leader-running').exists(), 'leader did not start')
        peer = self.start(second)
        self.registered(2)
        (self.state/'pause-leader').unlink()
        results = self.finish([owner, peer])
        # The train gates the stacked tip, whose a.txt is fixed; the left check runs after landing.
        self.assertEqual([code for code, _ in results], [0, 0], results)
        rows = self.rows()
        self.assertEqual([row['branch'] for row in rows], ['first', 'second'])
        self.assertTrue(all(any(row[0] == 'left' for row in item['automatic']) for item in rows))

    def test_queued_metadata_edits_do_not_enter_a_stacked_peers_checks(self):
        metadata = self.repo/'tests/projects/control/gate.json'
        metadata.write_text(json.dumps({'commands': ['true'], 'fast_commands': ['good-check']}))
        self.git('add', '.')
        self.git('commit', '-qm', 'test(agents): queued metadata control')
        first = self.branch('first', {'a.txt': 'ok\n'})
        second = self.branch('second', {'b.txt': 'ok\n'}, base='first')
        (self.state/'pause-leader').write_text('pause')
        owner = self.start(first, pause_leader=True)
        self.wait_for(lambda: (self.state/'leader-running').exists(), 'leader did not start')
        peer = self.start(second)
        self.registered(2)
        edited = first/'tests/projects/control/gate.json'
        edited.write_text(json.dumps({'commands': ['true'], 'fast_commands': ['uncommitted-check']}))
        (self.state/'pause-leader').unlink()
        results = self.finish([owner, peer])
        self.assertEqual([code for code, _ in results], [2, 0], results)
        checks = self.gates()[-1]['postland']
        self.assertEqual([row[1] for row in checks], ['good-check'])
        self.assertIn('uncommitted-check', edited.read_text())

    def test_legacy_queue_requests_select_checks_with_current_callers(self):
        metadata = self.repo/'tests/projects/control/gate.json'
        metadata.write_text(json.dumps({'commands': ['true'], 'fast_commands': ['legacy-fast']}))
        self.git('add', '.')
        self.git('commit', '-qm', 'test(agents): legacy queue control')
        first = self.branch('first', {'a.txt': 'ok\n'})
        second = self.branch('second', {'b.txt': 'ok\n'})
        with self.hold():
            owner = self.start(first, legacy=True)
            self.registered(1)
            peer = self.start(second, probe_release='6000.0.71f1')
            self.registered(2)
        results = self.finish([owner, peer])
        self.assertEqual([code for code, _ in results], [0, 0], results)
        self.assertEqual([row[1] for row in self.gates()[0]['postland']], ['legacy-fast'])

    def test_rebased_selections_are_saved_before_gate_and_survive_handoff(self):
        project = self.repo/'tests/projects/left'
        (project/'Reference').mkdir(parents=True)
        (project/'Reference/control.json').write_text('{}\n')
        (project/'gate.json').write_text(json.dumps({'commands': ['left-check']}))
        self.git('add', '.')
        self.git('commit', '-qm', 'test(agents): late dependency control')
        first = self.branch('first', {'a.txt': 'wrong\n', 'crates/alpha/src/lib.rs': '// edited\n'})
        second = self.branch('second', {'a.txt': 'ok\n', 'crates/alpha/src/lib.rs': '// base\n',
                                       'break-left.txt': 'yes\n'}, base='first')
        (self.state/'pause-leader').write_text('pause')
        (self.state/'pause-lock').write_text('pause')
        (self.state/'pause-gate').write_text('pause')
        with self.hold():
            owner = self.start(first, ['probe-a'], pause_leader=True)
            self.registered(1)
            peer = self.start(second, pause_lock=True)
            self.registered(2)
            (project/'gate.json').write_text(json.dumps({'commands': ['left-check'],
                                                        'engine_paths': ['crates/alpha/']}))
            self.git('add', '.')
            self.git('commit', '-qm', 'test(agents): dependency added while queued')
        self.wait_for(lambda: (self.state/'leader-running').exists(), 'leader did not start')
        (self.state/'pause-lock').unlink()
        (self.state/'pause-leader').unlink()
        self.wait_for(lambda: (self.state/'gate-running').exists(), 'gate did not start')
        records = json.loads((self.state/'land-queue.json').read_text())['entries']
        self.assertTrue(all(any(row[0] == 'left' for row in entry['automatic']) for entry in records))
        (self.state/'pause-gate').unlink()
        results = self.finish([owner, peer])
        self.assertEqual([code for code, _ in results], [0, 0], results)
        rows = self.rows()
        self.assertEqual([row['branch'] for row in rows], ['first', 'second'])
        self.assertTrue(all(any(row[0] == 'left' for row in item['automatic']) for item in rows))

    def test_dirty_legacy_ancestor_reads_committed_metadata_and_keeps_inherited_fast_check(self):
        metadata_path = 'tests/projects/control/gate.json'
        original = (self.repo/metadata_path).read_text()
        first = self.branch('first', {metadata_path: json.dumps({
            'commands': ['true'], 'fast_commands': ['retained-fast']})})
        second = self.branch('second', {metadata_path: original, 'break-inherited.txt': 'yes\n'}, base='first')
        (self.state/'pause-leader').write_text('pause')
        owner = self.start(first, legacy=True, pause_leader=True)
        self.wait_for(lambda: (self.state/'leader-running').exists(), 'leader did not start')
        peer = self.start(second)
        self.registered(2)
        edited = first/metadata_path
        edited.write_text(json.dumps({'commands': ['true'], 'fast_commands': ['uncommitted-only']}))
        (self.state/'pause-leader').unlink()
        results = self.finish([owner, peer])
        self.assertEqual([code for code, _ in results], [2, 0], results)
        rows = self.rows()
        self.assertEqual([row['branch'] for row in rows], ['second'])
        checks = rows[0]['automatic']
        self.assertIn('retained-fast', [row[1] for row in checks])
        self.assertNotIn('uncommitted-only', [row[1] for row in checks])
        self.assertIn('uncommitted-only', edited.read_text())

    def legacy_metadata_repair(self, malformed):
        other = self.repo/'tests/projects/other'
        (other/'Reference').mkdir(parents=True)
        (other/'Reference/control.json').write_text('{}\n')
        valid = json.dumps({'commands': ['true']})
        (other/'gate.json').write_text(valid)
        self.git('add', '.')
        self.git('commit', '-qm', 'test(agents): legacy metadata repair control')
        metadata = 'tests/projects/control/gate.json'
        original = (self.repo/metadata).read_text()
        other_path = 'tests/projects/other/gate.json'
        first = self.branch('first', {metadata: json.dumps({
            'commands': ['true'], 'fast_commands': ['retained-fast']}),
            other_path: '{broken' if malformed else valid, 'a.txt': 'ok\n'})
        second = self.branch('second', {metadata: original, other_path: valid,
                                       'break-inherited.txt': 'yes\n'}, base='first')
        (self.state/'pause-leader').write_text('pause')
        owner = self.start(first, legacy=True, pause_leader=True)
        self.wait_for(lambda: (self.state/'leader-running').exists(), 'leader did not start')
        peer = self.start(second)
        self.registered(2)
        (self.state/'pause-leader').unlink()
        return self.finish([owner, peer])

    def test_legacy_metadata_selection_failure_rejects_stacked_peer(self):
        results = self.legacy_metadata_repair(malformed=True)
        self.assertEqual([code for code, _ in results], [2, 2], results)
        self.assertEqual(self.rows(), [])
        self.assertEqual(self.gates(), [])
        self.assertIn('coverage could not be recovered', results[1][1])

    def test_legacy_valid_metadata_preserves_fast_check_in_stacked_peer(self):
        results = self.legacy_metadata_repair(malformed=False)
        self.assertEqual([code for code, _ in results], [0, 0], results)
        rows = self.rows()
        self.assertEqual([row['branch'] for row in rows], ['first', 'second'])
        self.assertIn('retained-fast', [row[1] for row in rows[1]['automatic']])

    def test_all_branches_share_one_gate_and_one_push(self):
        first = self.branch('first', {'a.txt': 'ok', 'crates/alpha/src/lib.rs': '// changed\n'})
        second = self.branch('second', {'b.txt': 'ok', 'crates/beta/src/lib.rs': '// changed\n',
                                        'crates/alpha/src/lib.rs': '// base\n'}, base='first')
        third = self.branch('third', {'c.txt': 'ok', 'crates/gamma/src/lib.rs': '// changed\n'})
        with self.hold():
            workers = []
            for count, path in enumerate((first, second, third), 1):
                workers.append(self.start(path, ['probe-a'] if count == 1 else ['probe-common']))
                self.registered(count)
        results = self.finish(workers)
        self.assertEqual([code for code, _ in results], [0, 0, 0], results)
        gates = self.gates()
        self.assertEqual(len(gates), 1)
        self.assertEqual(gates[0]['crates'], ['alpha', 'beta', 'gamma'])
        self.assertEqual(gates[0]['probes'], ['probe-a', 'probe-common'])
        self.assertEqual(gates[0]['probe_owners'], [['first', 'second'], ['second', 'third']])
        self.assertTrue(gates[0]['priority'])
        # One publication starts the post-land checker once, on the main checkout.
        requests = [json.loads(line) for line in self.events.read_text().splitlines() if 'postland_request' in line]
        self.assertEqual(len(requests), 1)
        self.assertEqual(Path(requests[0]['postland_request']).resolve(), self.repo.resolve())
        rows = self.rows()
        self.assertEqual([row['branch'] for row in rows], ['first', 'second', 'third'])
        self.assertEqual(len({row['train_id'] for row in rows}), 1)
        self.assertEqual(json.loads((self.state/'land-publications.json').read_text())['trains'], {})
        self.assertEqual(self.git('for-each-ref', '--format=%(refname)', 'refs/unbound/land-publications/'), '')
        self.assertEqual(sum('"push"' in line for line in self.events.read_text().splitlines()), 1)
        for path in (first, second, third):
            head = self.git('rev-parse', 'HEAD', cwd=path)
            self.git('merge-base', '--is-ancestor', head, 'main')
            self.assertEqual(self.git('status', '--porcelain', cwd=path), '')

    def test_real_train_push_updates_all_receipts_and_retires_completed_task_runtime(self):
        import runtime_snapshot
        remote = self.root/'origin'
        subprocess.run(['git', 'init', '-q', '--bare', str(remote)], check=True)
        self.git('remote', 'add', 'origin', str(remote))
        first = self.branch('first', {'a.txt': 'ok'})
        second = self.branch('second', {'b.txt': 'ok'})
        third = self.branch('third', {'c.txt': 'ok'})
        cli = self.root/'fake-cli'
        cli.write_text('#!/bin/sh\nexit 0\n')
        cli.chmod(0o755)
        managed = self.root/'managed'
        managed.mkdir()
        (managed/'Unbound.Host.dll').write_bytes(b'fixture')
        with mock.patch.object(runtime_snapshot, 'task_owner', return_value={'worktree': str(first), 'branch': 'first'}):
            reference = runtime_snapshot.snapshot_runtime(cli, managed, self.state/'completed/runtime', cache=self.state/'runtimes')
        snapshot = reference.resolve()
        os.utime(snapshot, (0, 0))
        with self.hold():
            workers = []
            for count, path in enumerate((first, second, third), 1):
                workers.append(self.start(path, real_push=True))
                self.registered(count)
        results = self.finish(workers)
        self.assertEqual([code for code, _ in results], [0, 0, 0], results)
        self.wait_for(lambda: len(self.rows()) == 3 and all(row.get('push', {}).get('status') == 'pushed' for row in self.rows()),
                      'push receipt did not complete')
        self.assertEqual(subprocess.check_output(['git', '--git-dir', str(remote), 'rev-parse', 'main'], text=True).strip(),
                         self.git('rev-parse', 'main'))
        self.assertFalse(reference.is_symlink())
        self.assertFalse(snapshot.exists())

    def test_failed_middle_branch_does_not_block_independent_later_branch(self):
        paths = [self.branch('first', {'a.txt': 'ok'}),
                 self.branch('bad', {'bad.txt': 'fail'}), self.branch('last', {'c.txt': 'ok'})]
        with self.hold():
            workers = []
            for count, path in enumerate(paths, 1):
                workers.append(self.start(path, ['probe-a'] if count == 1 else []))
                self.registered(count)
        results = self.finish(workers)
        self.assertEqual([code for code, _ in results], [0, 5, 0], results)
        self.assertEqual([row['branch'] for row in self.rows()], ['first', 'last'])
        self.assertNotIn('bad.txt', self.git('ls-tree', '--name-only', 'main'))
        self.assertIn('full log:', results[1][1])
        self.assertLessEqual(len(self.gates()), 5)

    def test_conflict_drops_only_its_branch(self):
        paths = [self.branch('first', {'shared.txt': 'first'}),
                 self.branch('conflict', {'shared.txt': 'conflict'}),
                 self.branch('last', {'c.txt': 'ok'})]
        original = self.git('rev-parse', 'HEAD', cwd=paths[1])
        with self.hold():
            workers = []
            for count, path in enumerate(paths, 1):
                workers.append(self.start(path))
                self.registered(count)
        results = self.finish(workers)
        self.assertEqual([code for code, _ in results], [0, 3, 0], results)
        self.assertEqual([row['branch'] for row in self.rows()], ['first', 'last'])
        self.assertEqual(len(self.gates()), 1)
        self.assertEqual(self.git('rev-parse', 'HEAD', cwd=paths[1]), original)
        self.assertIn('conflicts with main', results[1][1])

    def test_later_gates_retain_checks_from_the_landed_prefix(self):
        paths = [self.branch('first', {'a.txt': 'ok'}), self.branch('bad', {'bad.txt': 'fail'}),
                 self.branch('last', {'break-a.txt': 'yes'})]
        with self.hold():
            workers = []
            for count, path in enumerate(paths, 1):
                workers.append(self.start(path, ['probe-a'] if count == 1 else []))
                self.registered(count)
        results = self.finish(workers)
        self.assertEqual(results[0][0], 0, results)
        self.assertEqual(results[1][0], 5, results)
        self.assertEqual(results[2][0], 5, results)
        self.assertEqual([row['branch'] for row in self.rows()], ['first'])

    def test_one_branch_cannot_authorize_another_branchs_oracle_edit(self):
        first = self.branch('first', {'tests/projects/control/Reference/a.json': '{"value":1}\n'},
                            message='test(agents): approved fixture\n\nOracle-Change: controlled test fixture')
        second = self.branch('second', {'tests/projects/control/Reference/b.json': '{"value":2}\n'})
        with self.hold():
            workers = [self.start(first)]
            self.registered(1)
            workers.append(self.start(second))
            self.registered(2)
        results = self.finish(workers)
        self.assertEqual([code for code, _ in results], [0, 4], results)
        self.assertEqual([row['branch'] for row in self.rows()], ['first'])
        self.assertEqual(len(self.gates()), 1)

    def test_parallel_probe_failure_returns_only_its_requesting_branch(self):
        first = self.branch('first', {'a.txt': 'ok'})
        second = self.branch('broken', {'b.txt': 'ok'})
        third = self.branch('last', {'c.txt': 'ok'})
        commands = [shlex.join(['python3', '-c', source]) for source in
                    ('print("first finished")', 'import sys; print("failure detail"); sys.exit(23)',
                     'import time; time.sleep(.1); print("last finished")')]
        with self.hold():
            workers = []
            for count, (path, command) in enumerate(zip((first, second, third), commands), 1):
                workers.append(self.start(path, [command]))
                self.registered(count)
        results = self.finish(workers)
        self.assertEqual([code for code, _ in results], [0, 5, 0], results)
        self.assertEqual([row['branch'] for row in self.rows()], ['first', 'last'])
        gates = self.gates()
        self.assertEqual(gates[0]['probe_owners'], [['first'], ['broken'], ['last']])
        failed_logs = [path.read_text() for path in (self.state/'logs').glob('*.log')]
        self.assertTrue(any('[broken]: exit 23' in log for log in failed_logs))
        # The original combined gate finishes the successful peer as well.
        combined_logs = list((self.state/'logs').glob('*.probes/003.log'))
        self.assertTrue(any('last finished' in path.read_text() for path in combined_logs))

    def test_automatic_failures_do_not_hold_the_land_lock(self):
        for name in ('left', 'right'):
            project = self.repo/'tests/projects'/name
            (project/'Reference').mkdir(parents=True)
            (project/'Reference/control.json').write_text('{}\n')
            (project/'gate.json').write_text(json.dumps({'commands': ['true']}))
        self.git('add', '.')
        self.git('commit', '-qm', 'test(agents): automatic parallel fixtures')
        commands = [shlex.join(['python3', '-c', source]) for source in
                    ('print("first automatic finished")',
                     'import sys; print("automatic failure detail"); sys.exit(23)',
                     'import time; time.sleep(.1); print("last automatic finished")')]
        paths = [self.branch(branch, {f'tests/projects/{project}/gate.json': json.dumps(
                    {'commands': ['true'], 'fast_commands': [command]})})
                 for branch, project, command in zip(('first', 'broken', 'last'),
                                                     ('left', 'control', 'right'), commands)]
        with self.hold():
            workers = []
            for count, path in enumerate(paths, 1):
                workers.append(self.start(path))
                self.registered(count)
        results = self.finish(workers)
        # The failing check is the post-land checker's: every branch lands, each with its checks.
        self.assertEqual([code for code, _ in results], [0, 0, 0], results)
        rows = self.rows()
        self.assertEqual([row['branch'] for row in rows], ['first', 'broken', 'last'])
        for row, command in zip(rows, commands):
            self.assertIn(command, [check[1] for check in row['automatic']])
        self.assertEqual(list((self.state/'logs').glob('*.automatic/*.log')), [])

    def test_rejected_ancestor_checks_follow_its_commits_in_a_stacked_branch(self):
        first = self.branch('first', {'a.txt': 'ok'})
        bad = self.branch('bad', {'bad-probe.txt': 'fail'})
        last = self.branch('last', {'c.txt': 'ok'}, base='bad')
        with self.hold():
            workers = []
            for count, path in enumerate((first, bad, last), 1):
                workers.append(self.start(path, ['probe-b'] if count == 2 else []))
                self.registered(count)
        results = self.finish(workers)
        self.assertEqual([code for code, _ in results], [0, 5, 5], results)
        self.assertEqual([row['branch'] for row in self.rows()], ['first'])

    def land_train(self, name, **env):
        """Land two branches in one train, which gates in an integration checkout; build targets
        go to a private root. Returns that checkout."""
        env = {'UNBOUND_BUILD_ROOT': str(self.root/'builds'), 'TRAIN_MAKE_TARGET': '1', **env}
        paths = [self.branch(f'{name}-{index}', {f'{name}-{index}.txt': 'ok'}) for index in (1, 2)]
        with self.hold():
            workers = []
            for count, path in enumerate(paths, 1):
                workers.append(self.start(path, extra_env=env))
                self.registered(count)
        results = self.finish(workers)
        self.assertEqual([code for code, _ in results], [0, 0], results)
        self.assertEqual(self.git('rev-parse', 'main'), self.git('rev-parse', f'{name}-2'))
        (self.state/'land-queue.json').unlink()
        return Path(self.gates()[-1]['root']).resolve()

    def integration_worktrees(self):
        """{path: lock reason} of the registered integration checkouts."""
        found, current = {}, None
        for line in self.git('worktree', 'list', '--porcelain').splitlines():
            if line.startswith('worktree '):
                current = Path(line[len('worktree '):]).resolve()
                if current.parent == (self.state/'integration').resolve():
                    found[current] = None
            elif current in found and line.startswith('locked'):
                found[current] = line[len('locked '):]
        return found

    def targets(self):
        """{checkout: target} of every target under the private build root."""
        root = self.root/'builds/targets'
        return {Path((target/'.unbound-source-root').read_text().strip()): target
                for target in (root.iterdir() if root.is_dir() else [])}

    def test_trains_reuse_one_locked_integration_worktree_and_its_build_target(self):
        stable = self.land_train('first')
        self.assertEqual(self.integration_worktrees(), {stable: land_train.IDLE_REASON})
        self.assertEqual(set(self.targets()), {stable})
        # A train that was interrupted leaves its clean checkout locked as active: still reused.
        self.git('worktree', 'unlock', str(stable))
        self.git('worktree', 'lock', '--reason', 'active land train interrupted', str(stable))
        self.assertEqual(self.land_train('second'), stable)
        self.assertEqual(self.integration_worktrees(), {stable: land_train.IDLE_REASON})
        self.assertEqual(set(self.targets()), {stable})

    def test_a_rebase_left_stopped_in_the_integration_worktree_gives_a_transient_checkout(self):
        stable = self.land_train('first')
        # A train killed inside a rebase: status is clean, but the checkout cannot switch commits.
        stopped = subprocess.run(['git', 'rebase', '--exec', 'false', 'HEAD~1'], cwd=stable, capture_output=True)
        self.assertNotEqual(stopped.returncode, 0)
        git_dir = Path(self.git('rev-parse', '--absolute-git-dir', cwd=stable))
        self.assertTrue((git_dir/'rebase-merge').exists())
        self.assertEqual(self.git('status', '--porcelain', cwd=stable), '')
        transient = self.land_train('second')
        self.assertNotEqual(transient, stable)
        self.assertFalse(transient.exists())
        self.assertEqual(set(self.targets()), {stable})

    def test_a_busy_integration_worktree_gives_a_transient_checkout_that_removes_its_target(self):
        stable = self.land_train('first')
        stable_target = self.targets()[stable]
        # A child of an interrupted gate still works in the stable checkout.
        transient = self.land_train('second', TRAIN_LIVE_PATHS=str(stable/'target/release/unbound'))
        self.assertNotEqual(transient, stable)
        self.assertTrue(transient.name.startswith(stable.name+'-'))
        self.assertFalse(transient.exists())
        self.assertEqual(self.integration_worktrees(), {stable: land_train.IDLE_REASON})
        self.assertEqual(self.targets(), {stable: stable_target})

    def test_a_train_reclaims_transient_checkouts_that_interrupted_trains_left(self):
        stable = self.land_train('first')
        import build
        left = {}
        for name in ('clean', 'changed', 'busy', 'deleted'):
            path = stable.with_name(f'{stable.name}-{name}')
            self.git('worktree', 'add', '-q', '--detach', str(path), 'main')
            self.git('worktree', 'lock', '--reason', 'active land train interrupted', str(path))
            target = build.default_target(path, self.root/'builds')
            target.mkdir(parents=True)
            (target/'.unbound-source-root').write_text(f'{path}\n')
            left[name] = (path, target)
        (left['changed'][0]/'keep.txt').write_text('inspect me\n')
        shutil.rmtree(left['deleted'][0])  # removed by hand: only git's record and the target remain
        busy = left['busy'][0]/'native'
        self.assertEqual(self.land_train('second', TRAIN_LIVE_PATHS=str(busy)), stable)
        for name in ('clean', 'deleted'):
            self.assertFalse(left[name][0].exists() or left[name][1].exists(), name)
            self.assertNotIn(left[name][0], self.integration_worktrees())
        for name in ('changed', 'busy'):
            path, target = left[name]
            self.assertTrue(path.exists() and target.exists(), name)
            self.assertEqual(self.integration_worktrees()[path], 'active land train interrupted')
        self.assertEqual((left['changed'][0]/'keep.txt').read_text(), 'inspect me\n')

    def test_work_added_while_gating_is_retained_and_the_branch_is_rejected(self):
        first = self.branch('first', {'a.txt': 'ok'})
        second = self.branch('second', {'b.txt': 'ok'})
        pause = self.state/'pause-gate'
        pause.write_text('pause')
        with self.hold():
            workers = [self.start(first)]
            self.registered(1)
            workers.append(self.start(second))
            self.registered(2)
        self.wait_for(lambda: (self.state/'gate-running').exists(), 'gate did not start')
        (second/'keep.txt').write_text('uncommitted work\n')
        pause.unlink()
        results = self.finish(workers)
        self.assertEqual([code for code, _ in results], [0, 2], results)
        self.assertEqual((second/'keep.txt').read_text(), 'uncommitted work\n')
        self.assertEqual([row['branch'] for row in self.rows()], ['first'])

    def test_another_caller_recovers_an_advance_before_its_result_was_written(self):
        first = self.branch('first', {'a.txt': 'ok'})
        second = self.branch('second', {'b.txt': 'ok'})
        pause = self.state/'pause-gate'
        pause.write_text('pause')
        workers = [self.start(first, crash=True)]
        self.wait_for(lambda: (self.state/'gate-running').exists(), 'first gate did not start')
        workers.append(self.start(second))
        self.registered(2)
        pause.unlink()
        results = self.finish(workers)
        self.assertEqual([code for code, _ in results], [73, 0], results)
        self.assertEqual({row['branch'] for row in self.rows()}, {'first', 'second'})
        self.assertEqual(len(self.rows()), 2)

    def test_terminal_recovery_pushes_after_the_last_main_advance(self):
        first = self.branch('first', {'a.txt': 'ok'})
        second = self.branch('second', {'b.txt': 'ok'})
        pause = self.state/'pause-leader'
        pause.write_text('pause')
        workers = [self.start(first, pause_leader=True, crash_final=True)]
        self.wait_for(lambda: (self.state/'leader-running').exists(), 'leader did not acquire lock')
        workers.append(self.start(second))
        self.registered(2)
        pause.unlink()
        results = self.finish(workers)
        self.assertEqual([code for code, _ in results], [73, 0], results)
        self.assertEqual([row['branch'] for row in self.rows()], ['first', 'second'])
        self.assertEqual(sum('"push"' in line for line in self.events.read_text().splitlines()), 1)

    def ready_caller_recovers(self, final, after_record=False):
        first = self.branch('first', {'a.txt': 'ok'})
        second = self.branch('second', {'b.txt': 'ok'})
        pause = self.state/'pause-lock'
        pause.write_text('pause')
        workers = [self.start(first, pause_lock=True)]
        self.wait_for(lambda: (self.state/'before-lock').exists(), 'first caller did not register')
        workers.append(self.start(second, crash_final=final and not after_record, crash_prefix=not final,
                                  crash_after_final_record=after_record))
        self.assertEqual(workers[1][0].wait(timeout=20), 73, workers[1][1].read_text())
        pause.unlink()
        results = self.finish(workers)
        self.assertEqual(results[0][0], 0, results)
        self.assertEqual([row['branch'] for row in self.rows()], ['first', 'second'] if final else ['first'])
        self.assertEqual(sum('"push"' in line for line in self.events.read_text().splitlines()), 1)

    def test_ready_caller_recovers_another_advanced_branch(self):
        self.ready_caller_recovers(True)

    def test_publication_survives_completion_of_every_caller_result(self):
        self.ready_caller_recovers(True, after_record=True)

    def test_ready_caller_pushes_an_advanced_prefix(self):
        self.ready_caller_recovers(False)

    def test_cancelled_waiter_is_removed_without_landing_its_branch(self):
        first = self.branch('first', {'a.txt': 'ok'})
        second = self.branch('second', {'b.txt': 'ok'})
        with self.hold():
            workers = [self.start(first)]
            self.registered(1)
            workers.append(self.start(second))
            self.registered(2)
            workers[0][0].terminate()
            workers[0][0].wait(timeout=5)
        results = self.finish(workers)
        self.assertEqual(results[1][0], 0, results)
        self.assertEqual([row['branch'] for row in self.rows()], ['second'])
        self.assertEqual(len(self.gates()), 1)
        self.assertNotIn('a.txt', self.git('ls-tree', '--name-only', 'main'))



class AutomaticProbeTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.gate = land.Gate(self.root, 'HEAD', [], False, self.root/'gate.log')

    def probe(self, name, spec=None):
        path = self.root/'tests/projects'/name
        (path/'Reference').mkdir(parents=True)
        if spec is not None:
            (path/'gate.json').write_text(json.dumps(spec))

    def select(self, changed, explicit=()):
        return land.automatic_probes(self.root, changed, explicit)

    def test_engine_only_changes_skip_cross_probe_scan_but_still_select_recipes(self):
        path = 'crates/example/src/lib.rs'
        self.assertEqual(self.select([path]), [])
        self.probe('example', {'commands': ['run'], 'engine_paths': [path]})
        with mock.patch('gate_paths.undeclared', return_value={}) as scan:
            self.assertEqual([row[0] for row in self.select([path])], ['example'])
            scan.assert_not_called()
            self.select(['tests/projects/example/run.py'])
            scan.assert_called_once_with(self.root, only={'example'})

    def test_changed_files_and_declared_engine_paths_select_full_recipes(self):
        self.probe('own', {'commands': ['own-command']})
        self.probe('dependent', {'commands': ['dependent-command'], 'engine_paths': ['managed/Animation/', 'crates/*/src/model*.rs']})
        self.probe('unrelated', {'commands': ['unrelated-command']})
        for changed, names in [
            (['tests/projects/own/Assets/Probe.cs'], ['own']),
            (['tests/projects/own/README.md'], ['own']),
            (['managed/Animation/Animator.cs'], ['dependent']),
            (['crates/assets/src/model.rs'], ['dependent']),
            (['managed/AnimationExtra/Animator.cs'], []),
            (['README.md'], []),
        ]:
            with self.subTest(changed=changed):
                selected = self.select(changed)
                self.assertEqual([row[0] for row in selected], names)
                for name, command, _ in selected:
                    argv = shlex.split(command)
                    self.assertEqual(argv[argv.index('--only') + 1], name)
                    self.assertNotIn('--against', argv)  # retain the suite's sheriff baseline policy

    def test_fast_checks_run_without_an_engine_path_match_and_are_deduplicated(self):
        self.probe('short', {'commands': ['long-run'], 'fast_commands': ['doctor-check', 'doctor-check']})
        selected = self.select(['crates/core/src/lib.rs'])
        self.assertEqual(selected, [('short', 'doctor-check', 'fast check')])
        self.assertEqual(self.select(['crates/core/src/lib.rs'], ['doctor-check']), [])
        selected = self.select(['tests/projects/short/run.py'])
        self.assertEqual(len(selected), 2)
        self.assertIn('tools/agents/suite.py', selected[0][1])
        self.assertEqual(selected[1][1], 'doctor-check')

    def test_explicit_complete_declared_recipe_is_not_repeated(self):
        self.probe('custom', {'commands': ['prepare', 'compare']})
        self.assertEqual(self.select(['tests/projects/custom/run.py'], ['prepare', 'compare']), [])
        self.assertEqual(len(self.select(['tests/projects/custom/run.py'], ['prepare'])), 1)

    def test_suite_only_probe_and_explicit_suite_command_are_supported(self):
        self.probe('humanfirstpose', {'engine_paths': ['tests/projects/humanoid/']})
        paths = ['tests/projects/humanoid/Assets/Scripts/Probe.cs']
        self.assertEqual([row[0] for row in self.select(paths)], ['humanfirstpose'])
        explicit = ['python3 tools/agents/suite.py --only humanfirstpose --against none']
        self.assertEqual(self.select(paths, explicit), [])
        echoed = ['echo python3 tools/agents/suite.py --only humanfirstpose']
        self.assertEqual([row[0] for row in self.select(paths, echoed)], ['humanfirstpose'])
        commented = ['python3 -c \"print(1)\" tools/agents/suite.py --only humanfirstpose']
        self.assertEqual([row[0] for row in self.select(paths, commented)], ['humanfirstpose'])

    def test_suite_coverage_requires_execution_final_selection_and_matching_release(self):
        self.probe('humanfirstpose', {'engine_paths': ['managed/Animation/']})
        paths = ['managed/Animation/Animator.cs']
        prefix = 'python3 tools/agents/suite.py --only humanfirstpose'
        for suffix in ('--list', '--help', '--promote existing', '--release 2022.3.10f1',
                       '--only other', '--only=other'):
            with self.subTest(suffix=suffix):
                self.assertEqual([row[0] for row in self.select(paths, [prefix+' '+suffix])], ['humanfirstpose'])
        self.assertEqual(self.select(paths, [prefix+' --release 6000.0.71f1']), [])
        check = ('humanfirstpose', prefix, 'engine paths', '6000.0.71f1')
        for command in (prefix+' --list', prefix+' --release 2022.3.10f1'):
            self.assertEqual(land.automatic_union([[check]], [(command, '6000.0.71f1')]), [check])
        self.assertEqual(land.automatic_union([[check]], [(prefix+' --release 6000.0.71f1', '2022.3.10f1')]), [])

    def test_recipe_validation_reads_the_candidate_suite_and_bounds_imports(self):
        self.probe('candidate')
        path = self.root/'tools/agents/suite.py'
        path.parent.mkdir(parents=True)
        (path.parent/'candidate_helper.py').write_text('marker = "candidate"\n')
        body = ('from dataclasses import dataclass\nimport candidate_helper\n'
                'print("candidate import diagnostic")\n@dataclass\nclass Step:\n    value: int = 1\n'
                'class NoRecipe:\n    def __init__(self, reason): self.reason = reason\n'
                'def recipes(release): return {candidate_helper.marker: [Step()]}\n'
                'def recipe_for(name, table, release, projects=None):\n'
                '    return table.get(name, NoRecipe("candidate missing recipe"))\n')
        path.write_text(body)
        paths = ['tests/projects/candidate/run.py']
        with mock.patch.dict(sys.modules, {'candidate_helper': mock.Mock(marker='leader-wrong')}):
            self.assertEqual([row[0] for row in self.select(paths)], ['candidate'])
        path.write_text(body.replace(', projects=None', ''))
        self.assertEqual([row[0] for row in self.select(paths)], ['candidate'])
        path.write_text(body.replace('{candidate_helper.marker: [Step()]}', '{}'))
        with self.assertRaises(SystemExit):
            self.select(paths)
        path.write_text('import time; time.sleep(30)\n')
        started = time.monotonic()
        with mock.patch.object(land, 'AUTO_SELECTION_TIMEOUT_SECONDS', .1), self.assertRaises(SystemExit):
            self.select(paths)
        self.assertLess(time.monotonic()-started, 5)

    def test_candidate_catalog_imports_each_release_without_claiming_priority(self):
        path = self.root/'tools/agents/suite.py'
        path.parent.mkdir(parents=True)
        path.write_text('import os\n'
                        'assert os.environ.get("UNBOUND_SUITE_NO_EDITOR") == "1"\n'
                        'assert "UNBOUND_LAND_GATE" not in os.environ\n'
                        'captured = os.environ["UNBOUND_PROBE_UNITY_VERSION"]\n'
                        'class NoRecipe: pass\n'
                        'def recipes(release):\n'
                        '    assert release == captured\n'
                        '    return {"probe-"+captured: ["step"]}\n'
                        'def recipe_for(name, table, release, projects=None): return table[name]\n')
        requested = [('probe-6000.0.71f1', '6000.0.71f1'), ('probe-2022.3.10f1', '2022.3.10f1')]
        with mock.patch.dict(os.environ, {'UNBOUND_LAND_GATE': '1'}):
            catalog = land.candidate_recipes(self.root, requested)
        self.assertEqual(set(catalog), {name for name, _ in requested})
        self.assertTrue(all(row['builtin'] and row['error'] is None for row in catalog.values()))

    def test_raw_explicit_checks_cover_only_the_same_release(self):
        self.probe('short', {'commands': ['prepare', 'compare'], 'fast_commands': ['doctor-check']})
        version = self.root/'tests/projects/short/ProjectSettings/ProjectVersion.txt'
        version.parent.mkdir()
        version.write_text('m_EditorVersion: 2022.3.10f1\n')
        with mock.patch.dict(os.environ, {land.RELEASE_VARIABLE: ''}):
            self.assertEqual(self.select(['crates/core/src/lib.rs'], ['doctor-check']),
                             [('short', 'doctor-check', 'fast check')])
            selected = self.select(['tests/projects/short/run.py'], ['prepare', 'compare'])
            self.assertTrue(any('tools/agents/suite.py' in row[1] for row in selected))
        with mock.patch.dict(os.environ, {land.RELEASE_VARIABLE: '2022.3.10f1'}):
            self.assertEqual(self.select(['crates/core/src/lib.rs'], ['doctor-check']), [])
            self.assertEqual(self.select(['tests/projects/short/run.py'], ['prepare', 'compare', 'doctor-check']), [])

    def test_invalid_metadata_fails_instead_of_omitting_checks(self):
        for spec in [{'commands': ['true'], 'engine_paths': 'crates/'},
                     {'commands': ['true'], 'engine_paths': ['/crates/']},
                     {'commands': ['true'], 'engine_paths': ['../crates/']},
                     {'commands': ['true'], 'fast_commands': [False]},
                     {'commands': ['true'], 'fast_command': ['true']}]:
            with self.subTest(spec=spec):
                path = self.root/'tests/projects/bad'
                (path/'Reference').mkdir(parents=True, exist_ok=True)
                (path/'gate.json').write_text(json.dumps(spec))
                with self.assertRaises(SystemExit) as error:
                    self.select(['crates/core/src/lib.rs'])
                self.assertEqual(error.exception.code, 2)

    def test_support_projects_without_references_do_not_add_automatic_recipes(self):
        for name in ('packages', 'query2dskinmerge'):
            project = self.root/'tests/projects'/name
            project.mkdir(parents=True)
            for filename in ('README.md', 'validate.py'):
                changed = [f'tests/projects/{name}/{filename}']
                self.assertEqual(self.select(changed), [])
                self.assertEqual(self.select(changed, [f'python3 tests/projects/{name}/validate.py']), [])
        self.probe('actual', {'commands': ['true'], 'engine_paths': ['tests/projects/packages/']})
        self.assertEqual([row[0] for row in self.select(['tests/projects/packages/Assets/Probe.cs'])], ['actual'])

    def test_a_touched_probe_using_an_undeclared_part_of_another_is_an_error(self):
        self.probe('shared', {'commands': ['shared-check']})
        (self.root/'tests/projects/shared/compare.py').write_text('')
        self.probe('user', {'commands': ['user-check']})
        (self.root/'tests/projects/user/run.py').write_text("COMPARE = PROBE.parent / 'shared/compare.py'\n")
        with self.assertRaises(SystemExit) as error:
            self.select(['tests/projects/user/run.py'])
        self.assertEqual(error.exception.code, 2)
        (self.root/'tests/projects/user/gate.json').write_text(json.dumps({'commands': ['user-check'], 'engine_paths': ['tests/projects/shared/compare.py']}))
        self.assertEqual(sorted(row[0] for row in self.select(['tests/projects/shared/compare.py'])), ['shared', 'user'])

    def test_a_gate_json_edit_of_engine_paths_alone_does_not_touch_its_probe(self):
        def git(*args):
            subprocess.run(['git', '-C', str(self.root), *args], check=True, capture_output=True)
        git('init', '-q', '-b', 'main')
        git('config', 'user.email', 'probe@example.com')
        git('config', 'user.name', 'probe')
        self.probe('own', {'commands': ['own-check']})
        git('add', '-A')
        git('commit', '-q', '-m', 'base')
        git('switch', '-q', '-c', 'work')
        path = 'tests/projects/own/gate.json'
        (self.root/path).write_text(json.dumps({'commands': ['own-check'], 'engine_paths': ['managed/']}))
        self.assertTrue(land.selection_only_change(self.root, path))
        self.assertEqual(self.select([path]), [])
        (self.root/path).write_text(json.dumps({'commands': ['own-check', 'more'], 'engine_paths': ['managed/']}))
        self.assertFalse(land.selection_only_change(self.root, path))
        self.assertEqual([row[0] for row in self.select([path])], ['own'])

    def test_an_engine_paths_edit_dropping_a_used_part_is_still_refused(self):
        def git(*args):
            subprocess.run(['git', '-C', str(self.root), *args], check=True, capture_output=True)
        git('init', '-q', '-b', 'main')
        git('config', 'user.email', 'probe@example.com')
        git('config', 'user.name', 'probe')
        self.probe('shared', {'commands': ['shared-check']})
        (self.root/'tests/projects/shared/compare.py').write_text('')
        self.probe('user', {'commands': ['user-check'], 'engine_paths': ['tests/projects/shared/compare.py']})
        (self.root/'tests/projects/user/run.py').write_text("COMPARE = PROBE.parent / 'shared/compare.py'\n")
        git('add', '-A')
        git('commit', '-q', '-m', 'base')
        git('switch', '-q', '-c', 'work')
        path = 'tests/projects/user/gate.json'
        (self.root/path).write_text(json.dumps({'commands': ['user-check'], 'engine_paths': []}))
        self.assertTrue(land.selection_only_change(self.root, path))
        with self.assertRaises(SystemExit) as error:
            self.select([path])
        self.assertEqual(error.exception.code, 2)

    def test_a_touched_probe_without_a_recipe_is_an_error(self):
        self.probe('missingrecipe')
        with self.assertRaises(SystemExit) as error:
            self.select(['tests/projects/missingrecipe/run.py'])
        self.assertEqual(error.exception.code, 2)

    def test_touched_recipe_keeps_300_second_limit_until_every_command_is_explicit(self):
        self.assertEqual(land.AUTO_PROBE_TIMEOUT_SECONDS, 300)
        self.probe('bounded', {'commands': ['prepare-control', 'compare-control']})
        changed = ['tests/projects/bounded/run.py']
        self.assertEqual(self.select(changed, ['prepare-control', 'compare-control']), [])
        partial = self.select(changed, ['prepare-control'])
        self.assertEqual([row[0] for row in partial], ['bounded'])
        # Run the selected suite command under a short version of the same deadline.
        source = self.root/'tools/agents/suite.py'
        source.parent.mkdir(parents=True)
        source.write_text('import time; time.sleep(30)\n')
        self.gate.automatic = partial
        with mock.patch.object(land, 'AUTO_PROBE_TIMEOUT_SECONDS', .1), self.assertRaises(SystemExit) as error:
            self.gate.run_automatic_probes()
        self.assertEqual(error.exception.code, 5)
        self.assertIn('exceeded its 0.1s time budget', self.gate.log.read_text())

    def test_a_failed_automatic_check_fails_the_gate(self):
        self.gate.automatic = [('a', 'exit 1', 'fast check')]
        self.gate.log.write_text('failing control\n')
        with mock.patch.object(self.gate, 'step', return_value=1):
            with self.assertRaises(SystemExit) as error:
                self.gate.run_automatic_probes()
        self.assertEqual(error.exception.code, 5)

    def test_automatic_checks_are_guarded_released_and_budgeted(self):
        self.gate.automatic = [('a', 'echo check', 'fast check', '2022.3.10f1')]
        with mock.patch.object(self.gate, 'step', return_value=0) as step, contextlib.redirect_stdout(io.StringIO()) as out:
            self.gate.run_automatic_probes()
        self.assertIn(f'budget {land.AUTO_PROBE_BUDGET_SECONDS}s total', out.getvalue())
        kwargs = step.call_args.kwargs
        self.assertTrue(kwargs['guard_editor'])
        self.assertEqual(kwargs['env'][land.NO_EDITOR], '1')
        self.assertEqual(kwargs['env'][land.RELEASE_VARIABLE], '2022.3.10f1')
        self.assertGreater(kwargs['timeout'], 0)
        self.assertLessEqual(kwargs['timeout'], land.AUTO_PROBE_TIMEOUT_SECONDS)

        self.gate.automatic = [('a', 'echo check', 'fast check')]
        with mock.patch.object(self.gate, 'step', return_value=0) as step:
            self.gate.run_automatic_probes()
        self.assertEqual(step.call_args.kwargs['env'][land.RELEASE_VARIABLE], land.default_release())

    def test_total_budget_exhaustion_starts_no_further_check_and_runs_it_alone_after(self):
        self.gate.automatic = [('a', 'first', 'fast check'), ('b', 'second', 'fast check')]
        with mock.patch.object(self.gate, 'step', return_value=0) as step, \
             mock.patch.object(land.time, 'monotonic', side_effect=[0, 0, land.AUTO_PROBE_BUDGET_SECONDS+1]), \
             contextlib.redirect_stdout(io.StringIO()):
            self.gate.run_automatic_probes()
        self.assertEqual([call.args[1] for call in step.call_args_list], ['first', 'second'])
        retry = step.call_args_list[1]
        self.assertTrue(retry.args[0].endswith('(retry)'))
        self.assertEqual(retry.kwargs['timeout'], land.AUTO_PROBE_TIMEOUT_SECONDS)
        self.assertIn('budget exhausted', (self.gate.log.with_suffix('.automatic')/'002.log').read_text())

    def test_a_check_still_over_its_limit_when_run_again_fails_the_gate(self):
        self.gate.automatic = [('a', 'first', 'fast check'), ('b', 'second', 'fast check')]
        codes = {'first': 0, 'second': land.TIME_LIMIT_EXIT}
        with mock.patch.object(self.gate, 'step', side_effect=lambda name, command, **k: codes[command]) as step, \
             contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()) as errors, \
             self.assertRaises(SystemExit) as error:
            self.gate.run_automatic_probes()
        self.assertEqual(error.exception.code, 5)
        self.assertEqual(step.call_count, 3)
        self.assertIn('auto b (fast check, ', errors.getvalue())
        self.assertIn('longer checks can be supplied with --probe', errors.getvalue())
        text = self.gate.log.read_text()
        self.assertIn('1 automatic checks reached a time limit with up to 2 checks running at once', text)
        self.assertRegex(text, r'land: auto b \(fast check, \S+\) \(retry\): exit 124')

    def test_time_limited_checks_pass_when_run_again_and_get_fresh_suite_labels(self):
        suite_command = 'python3 tools/agents/suite.py --only b --jobs 1 --label recorded'
        self.gate.automatic = [('a', 'first', 'fast check'), ('b', suite_command, 'changed files'),
                               ('c', 'third', 'fast check')]
        calls = []
        def step(name, command, **kwargs):
            calls.append((name, command, kwargs.get('timeout')))
            return 0 if name.endswith('(retry)') or command == 'first' else land.TIME_LIMIT_EXIT
        with mock.patch.object(self.gate, 'step', side_effect=step), contextlib.redirect_stdout(io.StringIO()):
            self.gate.run_automatic_probes()
        retries = [call for call in calls if call[0].endswith('(retry)')]
        self.assertEqual(len(retries), 2)
        first = next(call[1] for call in calls if 'suite.py' in call[1] and not call[0].endswith('(retry)'))
        again = next(call[1] for call in retries if 'suite.py' in call[1])
        labels = [land.suite_label(land.suite_arguments(command)) for command in (first, again)]
        self.assertNotEqual(labels[0], labels[1])
        self.assertTrue(all(label.startswith('land-') and label.endswith('-b') for label in labels))
        self.assertEqual(land.without_suite_label(land.suite_arguments(first)),
                         land.without_suite_label(land.suite_arguments(again)))
        self.assertTrue(all(call[2] == land.AUTO_PROBE_TIMEOUT_SECONDS for call in retries))
        logs = self.gate.log.with_suffix('.automatic')
        self.assertTrue((logs/'002.retry.log').is_file() and (logs/'003.retry.log').is_file())

    def test_a_limit_key_names_a_suite_check_with_or_without_its_frozen_baseline(self):
        recorded = ('a', 'python3 tools/agents/suite.py --only a --jobs 1 --label land-1-a', 'changed files', '6000.0.71f1')
        frozen = ('a', '/usr/bin/python3 tools/agents/suite.py --only a --jobs 1 --against /state/b.json',
                  'changed files', '6000.0.71f1')
        key = land.automatic_limit_key
        self.assertEqual(key(recorded), key(frozen))
        self.assertEqual(key(frozen), key(('a', frozen[1].replace(' /state', '=/state').replace('--against =', '--against='),
                                           'changed files', '6000.0.71f1')))
        self.assertNotEqual(key(recorded), key(recorded[:3]+('2022.3.10f1',)))
        self.assertNotEqual(key(recorded), key(('a', 'python3 tests/projects/a/run.py check', 'fast check', '6000.0.71f1')))
        self.assertNotEqual(key(recorded), key(('b',)+recorded[1:]))

    def test_checks_without_the_shared_budget_keep_their_own_limits_when_run_again(self):
        # The post-land checker: no shared budget, limits by probe from recorded durations.
        self.gate.automatic_budget = False
        long = ('long', 'first', 'changed files', '6000.0.71f1')
        self.gate.automatic_limits = {land.automatic_limit_key(long): 2278}
        # The same probe's fast check and its run at another release keep the gate's limit.
        self.gate.automatic = [long, ('long', 'second', 'fast check', '6000.0.71f1'),
                               ('long', 'first', 'changed files', '2022.3.10f1')]
        calls = []
        def step(name, command, **kwargs):
            calls.append((command, kwargs['env'][land.RELEASE_VARIABLE], name.endswith('(retry)'), kwargs.get('timeout')))
            return 0 if name.endswith('(retry)') else land.TIME_LIMIT_EXIT
        with mock.patch.object(self.gate, 'step', side_effect=step), \
             contextlib.redirect_stdout(io.StringIO()) as out:
            self.gate.run_automatic_probes()
        short = land.AUTO_PROBE_TIMEOUT_SECONDS
        self.assertEqual(sorted(calls), [('first', '2022.3.10f1', False, short), ('first', '2022.3.10f1', True, short),
                                         ('first', '6000.0.71f1', False, 2278), ('first', '6000.0.71f1', True, 2278),
                                         ('second', '6000.0.71f1', False, short), ('second', '6000.0.71f1', True, short)])
        self.assertIn('with the same limit each', self.gate.log.read_text())
        self.assertIn('no shared budget, 300s per check unless recorded longer (1 checks)', out.getvalue())

    def test_other_failures_fail_the_gate_without_running_time_limited_checks_again(self):
        self.gate.automatic = [('a', 'broken', 'fast check'), ('b', 'slow', 'fast check')]
        codes = {'broken': 1, 'slow': land.TIME_LIMIT_EXIT}
        with mock.patch.object(self.gate, 'step', side_effect=lambda name, command, **k: codes[command]) as step, \
             contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()), \
             self.assertRaises(SystemExit):
            self.gate.run_automatic_probes()
        self.assertEqual(step.call_count, 2)

    def test_time_limited_checks_run_again_at_most_engine_slots_at_a_time(self):
        self.gate.automatic = [(name, name, 'fast check') for name in 'abcdef']
        active, peak, lock = 0, 0, threading.Lock()
        def step(name, command, **kwargs):
            nonlocal active, peak
            if not name.endswith('(retry)'):
                return land.TIME_LIMIT_EXIT
            with lock:
                active += 1
                peak = max(peak, active)
            time.sleep(.2)
            with lock:
                active -= 1
            return 0
        with mock.patch.object(land, 'retry_workers', return_value=2), \
             mock.patch.object(self.gate, 'step', side_effect=step), contextlib.redirect_stdout(io.StringIO()):
            self.gate.run_automatic_probes()
        self.assertEqual(peak, 2)

    def test_time_limited_checks_never_run_again_wider_than_the_batch(self):
        # The post-land checker's load-aware driver count also bounds the retries.
        self.gate.automatic = [(name, name, 'fast check') for name in 'abcd']
        self.gate.automatic_workers = 1
        active, peak, lock = 0, 0, threading.Lock()
        def step(name, command, **kwargs):
            nonlocal active, peak
            with lock:
                active += 1
                peak = max(peak, active)
            time.sleep(.05)
            with lock:
                active -= 1
            return 0 if name.endswith('(retry)') else land.TIME_LIMIT_EXIT
        with mock.patch.object(land, 'retry_workers', return_value=4), \
             mock.patch.object(self.gate, 'step', side_effect=step), contextlib.redirect_stdout(io.StringIO()):
            self.gate.run_automatic_probes()
        self.assertEqual(peak, 1)
        self.assertIn('with up to 1 checks running at once; running each once more, at most 1 at a time',
                      self.gate.log.read_text())

    def test_retry_workers_follow_the_engine_pool(self):
        for text, expected in [('{"engine_slots": 3}', 3), ('{"engine_slots": 12}', 12), ('{"engine_slots": 0}', 2),
                               ('{"engine_slots": true}', 2), ('{}', 2), ('not json', 2)]:
            with self.subTest(text=text), tempfile.TemporaryDirectory() as temporary:
                (Path(temporary)/'job-limits.json').write_text(text)
                with mock.patch.object(land, 'LAUNCHER', Path(temporary)/'with-heavy-job'):
                    self.assertEqual(land.retry_workers(), expected)

    def test_automatic_drivers_overlap_with_separate_logs_and_releases(self):
        checks = []
        for name, peer, release in [('a', 'b', '6000.0.71f1'), ('b', 'a', '2022.3.10f1')]:
            source = (f'from pathlib import Path; import time,os; Path("{name}.started").touch(); '
                      f'end=time.monotonic()+3\n'
                      f'while not Path("{peer}.started").exists() and time.monotonic()<end: time.sleep(.01)\n'
                      f'assert Path("{peer}.started").exists(), "no overlap"\n'
                      f'print("{name}:"+os.environ["UNBOUND_PROBE_UNITY_VERSION"])')
            checks.append((name, shlex.join([sys.executable, '-c', source]), 'fast check', release))
        self.gate.automatic = checks
        self.gate.run_automatic_probes()
        logs = self.gate.log.with_suffix('.automatic')
        first, second = (logs/'001.log').read_text(), (logs/'002.log').read_text()
        self.assertIn('\na:6000.0.71f1\n', first)
        self.assertNotIn('\nb:2022.3.10f1\n', first)
        self.assertIn('\nb:2022.3.10f1\n', second)

    def test_automatic_exclusive_metadata_drains_both_sides(self):
        self.probe('c', {'commands': ['true'], 'exclusive': True})
        self.gate.automatic = [(name, name+'-command', 'fast check') for name in ('a', 'b', 'c', 'd')]
        barrier, lock, done = threading.Barrier(2), threading.Lock(), set()
        def step(label, *args, **kwargs):
            name = label.split()[1]
            if name in ('a', 'b'):
                barrier.wait(3)
            elif name == 'c':
                self.assertTrue({'a', 'b'} <= done)
            else:
                self.assertIn('c', done)
            with lock:
                done.add(name)
            return 0
        with mock.patch.object(self.gate, 'step', side_effect=step):
            self.gate.run_automatic_probes()
        self.assertEqual(done, {'a', 'b', 'c', 'd'})

    def test_automatic_budget_includes_queued_time(self):
        commands = [shlex.join([sys.executable, '-c',
                    f'from pathlib import Path; import time; Path("{name}.started").touch(); time.sleep(30)'])
                    for name in ('first', 'second', 'third')]
        self.gate.automatic = [(name, command, 'fast check')
                               for name, command in zip(('first', 'second', 'third'), commands)]
        began = time.monotonic()
        with mock.patch.object(land, 'EXPLICIT_PROBE_WORKERS', 1), \
             mock.patch.object(land, 'AUTO_PROBE_BUDGET_SECONDS', .15), \
             mock.patch.object(land, 'AUTO_PROBE_TIMEOUT_SECONDS', .08), \
             self.assertRaises(SystemExit) as error:
            self.gate.run_automatic_probes()
        self.assertEqual(error.exception.code, 5)
        self.assertLess(time.monotonic()-began, 10)
        logs = self.gate.log.with_suffix('.automatic')
        self.assertIn('budget exhausted', (logs/'003.log').read_text())
        # Each check ran once more alone, still within the per-check limit.
        for index in ('001', '002', '003'):
            self.assertIn('exceeded its 0.1s time budget', (logs/f'{index}.retry.log').read_text())

    def test_timeout_stops_the_process_tree_and_reports_failure(self):
        command = shlex.join([sys.executable, '-c', 'import time; time.sleep(30)'])
        started = time.monotonic()
        code = self.gate.step('bounded control', command, shell=True, guard_editor=True, timeout=0.1)
        self.assertEqual(code, 124)
        self.assertLess(time.monotonic() - started, 5)
        self.assertIn('exceeded its', self.gate.log.read_text())

    def test_docs_only_gate_retains_its_build_and_test_exemption(self):
        with mock.patch.object(land, 'git', return_value='docs/ARCHITECTURE.md'), mock.patch.object(land.subprocess, 'run') as run, mock.patch.object(self.gate, 'step') as step:
            run.return_value.returncode = 0
            self.gate.run()
        step.assert_not_called()
        self.assertEqual(run.call_count, 1)  # oracle guard still runs

    def test_repeated_automatic_suite_execution_uses_fresh_output_labels(self):
        self.gate.automatic = [('sample', 'python3 tools/agents/suite.py --only sample --label recorded',
                                'changed files', '6000.0.71f1')]
        with mock.patch.object(self.gate, 'step', return_value=0) as step:
            self.gate.run_automatic_probes()
            self.gate.run_automatic_probes()
        labels = []
        for call in step.call_args_list:
            argv = shlex.split(call.args[1])
            labels.append(argv[argv.index('--label')+1])
            self.assertEqual(argv[argv.index('--only')+1], 'sample')
        self.assertNotIn('recorded', labels)
        self.assertEqual(len(set(labels)), 2)

    def test_train_union_deduplicates_generated_labels_and_keeps_releases(self):
        def check(label, release):
            return ('sample', 'python3 tools/agents/suite.py --only sample --jobs 1 --label '+label,
                    'changed files', release)
        a, b = check('first', '6000.0.71f1'), check('second', '6000.0.71f1')
        b = (b[0], b[1].replace('python3', '/usr/bin/python3', 1), b[2], b[3])
        c = check('third', '2022.3.10f1')
        self.assertEqual(land.automatic_union([[a], [b, c]]), [a, c])
        self.assertEqual(land.automatic_union([[a, b]], [(a[1], a[3])]), [])
        self.assertEqual(land.automatic_union([[a, b]],
            [('python3 tools/agents/suite.py --only sample --against none', a[3])]), [])
        self.assertEqual(land.stamp_path('tree', [], False, self.root, automatic=[a]),
                         land.stamp_path('tree', [], False, self.root, automatic=[b]))
        self.assertNotEqual(land.stamp_path('tree', [], False, self.root, automatic=[a]),
                            land.stamp_path('tree', [], False, self.root, automatic=[c]))

    def test_automatic_suites_freeze_the_baseline_and_missing_baselines_still_fail(self):
        import suite
        state = self.root/'state'
        source = state/'baseline/summary.json'
        source.parent.mkdir(parents=True)
        source.write_text('{"probes":{"sample":{"status":"fail","failures":2}}}')
        row = ('sample', 'python3 tools/agents/suite.py --only sample --label selected',
               'changed files', '6000.0.71f1')
        with mock.patch.object(land, 'STATE', state):
            first = land.freeze_automatic_baseline([row])[0]
            argv = shlex.split(first[1])
            saved = Path(argv[argv.index('--against')+1])
            source.write_text('{"probes":{}}')
            second = land.freeze_automatic_baseline([row])[0]
            self.assertNotEqual(first[1], second[1])
            self.assertEqual(json.loads(saved.read_text())['probes']['sample']['failures'], 2)
            source.unlink()
            empty = land.freeze_automatic_baseline([row])[0]
            argv = shlex.split(empty[1])
            previous = json.loads(Path(argv[argv.index('--against')+1]).read_text())
            current = {'probes': {'sample': {'status': 'fail', 'failures': 1}}}
            self.assertTrue(suite.compare_runs(current, previous)[1])

    def test_full_keeps_static_checks_active_for_docs_only_changes(self):
        self.probe('short', {'commands': ['long-run'], 'fast_commands': ['doctor-check']})
        paths = ['docs/ARCHITECTURE.md']
        self.assertEqual(land.automatic_checks(self.root, paths, []), [])
        selected = land.automatic_checks(self.root, paths, [], full=True)
        self.assertEqual([(row[0], row[1]) for row in selected], [('short', 'doctor-check')])

    def test_gate_stamps_include_the_current_sheriff_baseline(self):
        state = self.root/'state'
        (state/'baseline').mkdir(parents=True)
        baseline = state/'baseline/summary.json'
        with mock.patch.object(land, 'STATE', state):
            before = land.stamp_path('tree', [], False, self.root, base='base')
            baseline.write_text('{"probes": {}}')
            first = land.stamp_path('tree', [], False, self.root, base='base')
            self.assertNotEqual(before, first)
            baseline.write_text('{"probes": {"a": {}}}')
            self.assertNotEqual(first, land.stamp_path('tree', [], False, self.root, base='base'))

    def test_gate_stamps_include_the_changed_range_and_automatic_release(self):
        a = land.stamp_path('tree', [], False, self.root, base='base-a')
        self.assertNotEqual(a, land.stamp_path('tree', [], False, self.root, base='base-b'))
        with mock.patch.dict(os.environ, {land.RELEASE_VARIABLE: '2022.3.10f1'}):
            self.assertNotEqual(a, land.stamp_path('tree', [], False, self.root, base='base-a'))


class ApiGateTests(unittest.TestCase):
    def test_gate_configuration_changes_select_managed_api_checks(self):
        for path in ['managed/UnityEngine/Core/Attributes.cs', 'managed/Unbound.StubGen/Program.cs',
                     'crates/unbound-compat/src/lib.rs',
                     'crates/unbound-project/src/install.rs', 'crates/unbound-project/src/editor_archive.rs',
                     'crates/unbound-project/src/compile.rs',
                     'crates/unbound/src/commands.rs', 'tools/agents/land.py', 'tools/agents/test_land.py']:
            self.assertIsNotNone(land.STUB_INPUTS.match(path), path)
        for path in ['docs/API_DECLARATIONS.md', 'crates/unbound-project/src/packages.rs', 'crates/unbound/src/main.rs']:
            self.assertIsNone(land.STUB_INPUTS.match(path), path)

    def test_declaration_failures_stop_managed_gate_after_generation(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            cli = root/'unbound'
            cli.write_bytes(str(root/'crates/unbound').encode())
            log = root/'gate.log'
            log.write_text('')
            gate = land.Gate(root, 'base', [], False, log,
                             environment={'UNBOUND_MANAGED_DIR': '/unrelated-runtime'})
            with mock.patch.object(land, 'git', return_value=''), \
                 mock.patch.object(gate, 'step', side_effect=[0, 1]) as step, \
                 mock.patch.object(gate, 'fail', side_effect=SystemExit(5)):
                gate.generate_stubs(cli)
                with self.assertRaises(SystemExit):
                    gate.api_checks(cli)
            self.assertEqual([call.args[0] for call in step.call_args_list],
                             ['generated stubs', 'API declarations and attribute lookups'])
            check = step.call_args_list[1]
            self.assertIn('api-check', check.args[1])
            self.assertNotIn('UNBOUND_MANAGED_DIR', check.kwargs['env'])

    def test_successful_declaration_check_runs_tooling_controls(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            cli = root/'unbound'
            cli.write_bytes(str(root/'crates/unbound').encode())
            gate = land.Gate(root, 'base', [], False, root/'gate.log', environment={})
            with mock.patch.object(land, 'git', return_value=''), \
                 mock.patch.object(gate, 'step', return_value=0) as step:
                gate.generate_stubs(cli)
                gate.api_checks(cli)
            self.assertEqual([call.args[0] for call in step.call_args_list],
                             ['generated stubs', 'API declarations and attribute lookups', 'API tooling tests'])
            self.assertIn('managed/Unbound.ApiTools.Tests/Unbound.ApiTools.Tests.csproj',
                          step.call_args_list[-1].args[1])



class InventoryGateTests(unittest.TestCase):
    def gate(self, root, probes=(), releases=None):
        log = root/'gate.log'
        log.write_text('')
        return land.Gate(root, 'base0', list(probes), False, log, environment={},
                         releases=releases)

    def check(self, gate, root, code):
        with mock.patch.object(gate, 'step', return_value=code) as step, \
             mock.patch.object(land, 'probe_release', return_value='6000.0.71f1'):
            gate.check_inventory(root/'unbound')
            gate.add_inventory_probe()
        return step

    def test_a_changed_inventory_adds_the_default_state_check(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            gate = self.gate(root, ['python3 tests/projects/foo/run.py gate'], releases=['6000.0.71f1'])
            gate.probe_owners = [['slot/a', 'slot/b']]
            step = self.check(gate, root, land.INVENTORY_CHANGED)
            command = step.call_args.args[1]
            self.assertEqual(command[1:], ['tests/projects/defaultstate/run.py', 'inventory', '--base', 'base0'])
            self.assertEqual(step.call_args.kwargs['env']['UNBOUND'], str(root/'unbound'))
            self.assertEqual(step.call_args.kwargs['env']['UNBOUND_INVENTORY_RECORD'], '1')
            self.assertEqual(gate.probes, ['python3 tests/projects/foo/run.py gate', land.INVENTORY_PROBE])
            self.assertEqual(gate.releases, ['6000.0.71f1', '6000.0.71f1'])
            self.assertEqual(gate.probe_owners, [['slot/a', 'slot/b'], ['slot/a', 'slot/b']])
            self.assertIn('public type inventory changed', (root/'gate.log').read_text())

    def test_the_check_runs_the_frozen_runtime(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            gate = self.gate(root)
            gate.probe_runtime = root/'frozen'
            step = self.check(gate, root, 0)
            self.assertEqual(step.call_args.kwargs['env']['UNBOUND'], str(root/'frozen'/'unbound'))
            self.assertEqual(step.call_args.kwargs['env']['UNBOUND_MANAGED_DIR'], str(root/'frozen'/'managed'))
            self.assertEqual(gate.probes, [])

    def test_an_explicit_default_state_check_skips_the_inventory_run(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for probe, coverage in [('python3 tests/projects/defaultstate/run.py check', set()),
                                    ('python3 tools/agents/suite.py --only defaultstate --against none', {('defaultstate', '6000.0.71f1')}),
                                    ('python3 tools/agents/suite.py --only defaultstate --against=none', {('defaultstate', '6000.0.71f1')})]:
                gate = self.gate(root, [probe], releases=['6000.0.71f1'])
                with mock.patch.object(gate, 'step') as step, \
                     mock.patch.object(land, 'suite_coverage', return_value=coverage):
                    gate.check_inventory(root/'unbound')
                    gate.add_inventory_probe()
                step.assert_not_called()
                self.assertEqual(gate.probes, [probe])

    def test_a_suite_judged_against_the_baseline_is_no_coverage(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            probe = 'python3 tools/agents/suite.py --only defaultstate'
            gate = self.gate(root, [probe], releases=['6000.0.71f1'])
            with mock.patch.object(land, 'suite_coverage', return_value={('defaultstate', '6000.0.71f1')}):
                step = self.check(gate, root, land.INVENTORY_CHANGED)
            step.assert_called_once()
            self.assertEqual(gate.probes, [probe, land.INVENTORY_PROBE])

    def test_a_failed_inventory_run_fails_the_gate(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            gate = self.gate(root)
            with mock.patch.object(gate, 'step', return_value=1), \
                 mock.patch.object(gate, 'fail', side_effect=SystemExit(5)) as fail:
                with self.assertRaises(SystemExit):
                    gate.check_inventory(root/'unbound')
            fail.assert_called_once_with('public type inventory')

    def test_the_gate_runs_the_check_for_managed_changes_only(self):
        """The wiring: a stub-input change runs the inventory step in the .NET lane and its probe
        reaches run_probes; a change outside the stub inputs never runs it."""
        for changed, expected in [('managed/UnityEngine/Core/Foo.cs', True), ('crates/unbound-control/src/lib.rs', False)]:
            with tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                gate = land.Gate(root, 'base0', [], False, root/'gate.log', environment={'UNBOUND': str(root/'unbound')},
                                 releases=[])
                (root/'gate.log').write_text('')
                gate.build = lambda: ([sys.executable, 'tools/build.py'], root/'target')
                gate.freeze_runtime = lambda target: setattr(gate, 'probe_runtime', root/'frozen')
                gate.use_probe_runtime = lambda: None
                gate.generate_stubs = gate.api_checks = gate.managed_tests = lambda *a: None
                gate.rust_tests = lambda command: None
                gate.touched_crates = lambda changed: []
                gate.automatic = []
                gate.run_automatic_probes = lambda: None
                seen = []
                gate.run_probes = lambda: seen.append(list(gate.probes))
                steps = []
                def step(name, command, **kwargs):
                    steps.append(name)
                    return land.INVENTORY_CHANGED
                gate.step = step
                guard = subprocess.CompletedProcess([], 0)
                with mock.patch.object(land, 'git', side_effect=lambda *a, **k: changed if a[0] == 'diff' else 'tree0'), \
                     mock.patch.object(land.subprocess, 'run', return_value=guard), \
                     mock.patch.object(land, 'probe_release', return_value='6000.0.71f1'), \
                     contextlib.redirect_stdout(io.StringIO()):
                    gate.run()
                self.assertEqual('public type inventory' in steps, expected, changed)
                self.assertEqual(seen, [[land.INVENTORY_PROBE] if expected else []], changed)


class GateLaneTests(unittest.TestCase):
    """Rust tests run beside the .NET steps, after the runtime snapshot and gen-stubs."""
    def gate(self, root, events, steps):
        gate = land.Gate(root, 'base', [], False, root/'gate.log', environment={'UNBOUND': str(root/'unbound')})
        record = lambda name: (lambda *a, **k: events.append(name))
        gate.build = lambda: ([sys.executable, 'tools/build.py'], root/'target')
        gate.freeze_runtime = lambda target: (events.append('snapshot'), setattr(gate, 'probe_runtime', root/'frozen'))
        gate.use_probe_runtime = record('probe runtime')
        gate.generate_stubs = record('generated stubs')
        gate.run_probes = record('probes')
        gate.run_automatic_probes = record('automatic')
        gate.automatic = []
        gate.touched_crates = lambda changed: ['unbound-control']
        gate.managed_tests = lambda target: gate.step('managed tests', steps['managed tests'])
        self.api_cli = []
        gate.api_checks = lambda cli: (self.api_cli.append(cli),
                                       gate.step('API declarations and attribute lookups', steps['api']))
        gate.check_inventory = lambda cli: None  # InventoryGateTests
        return gate

    def run_gate(self, gate, changed):
        """Run the gate; stderr and the runtime releases it requested."""
        guard = subprocess.CompletedProcess([], 0)
        errors = io.StringIO()
        with mock.patch.object(land, 'git', return_value=changed), \
             mock.patch.object(land.subprocess, 'run', return_value=guard), \
             mock.patch.object(land, 'release_reference') as release, \
             contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(errors):
            try:
                gate.run()
            finally:
                self.errors, self.released = errors.getvalue(), [call.args[0] for call in release.call_args_list]

    def test_rust_tests_overlap_the_dotnet_steps_after_the_snapshot_and_stub_generation(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            events = []
            # Each lane waits until the other has started: they finish only when they overlap.
            wait = lambda mine, other: [sys.executable, '-c',
                                        f'import pathlib,time; pathlib.Path({str(root/mine)!r}).touch(); end=time.time()+10\n'
                                        f'while not pathlib.Path({str(root/other)!r}).exists():\n'
                                        f'    assert time.time()<end, "no overlap"; time.sleep(.01)']
            gate = self.gate(root, events, {'api': [sys.executable, '-c', 'pass'],
                                            'managed tests': wait('dotnet', 'rust')})
            step = gate.step
            def recorded(name, command, **kwargs):
                events.append(name)
                if name == 'rust tests':
                    command = wait('rust', 'dotnet')
                return step(name, command, **kwargs)
            gate.step = recorded
            self.run_gate(gate, 'managed/UnityEngine/Core/Attributes.cs\ncrates/unbound-control/src/lib.rs')
            self.assertEqual(events[:2], ['snapshot', 'generated stubs'])
            self.assertEqual(set(events[2:5]), {'API declarations and attribute lookups', 'managed tests', 'rust tests'})
            self.assertLess(events.index('API declarations and attribute lookups'), events.index('managed tests'))
            # The tests run in the build's environment; the probes then use the frozen runtime.
            self.assertEqual(events[5:], ['probe runtime', 'probes', 'automatic'])
            self.assertEqual(self.api_cli, [root/'unbound'])
            self.assertEqual(self.released, [])
            log = (root/'gate.log').read_text()
            self.assertRegex(log, r'land: rust tests: exit 0 after \d+s')
            self.assertIn('-- test --release --locked -p unbound-control', log)
            self.assertIn('no overlap', (root/'gate.rust-tests.log').read_text())  # the command ran there

    def test_a_failing_rust_lane_stops_the_dotnet_lane_and_the_gate(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            events = []
            gate = self.gate(root, events, {'api': [sys.executable, '-c', 'pass'],
                                            'managed tests': [sys.executable, '-c', 'import time; time.sleep(60)']})
            step = gate.step
            def recorded(name, command, **kwargs):
                if name == 'rust tests':
                    command = [sys.executable, '-c', 'import time; time.sleep(.5); print("rust failure"); raise SystemExit(101)']
                return step(name, command, **kwargs)
            gate.step = recorded
            started = time.monotonic()
            with self.assertRaises(SystemExit) as error:
                self.run_gate(gate, 'crates/unbound-control/src/lib.rs')
            self.assertEqual(error.exception.code, 5)
            self.assertLess(time.monotonic()-started, 30)
            self.assertNotIn('probes', events)
            self.assertIn('rust failure', (root/'gate.rust-tests.log').read_text())
            # Only the failing lane reports; the stopped one stays quiet.
            self.assertEqual(re.findall(r'gate failed at ([a-z ]+)', self.errors), ['rust tests'])
            self.assertIn('rust failure', self.errors)
            self.assertEqual(self.released, [root/'gate.runtime'])

    def test_a_failing_dotnet_lane_stops_the_rust_lane_and_the_gate(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            events = []
            gate = self.gate(root, events, {'api': [sys.executable, '-c', 'import time; time.sleep(.5); raise SystemExit(1)'],
                                            'managed tests': [sys.executable, '-c', 'pass']})
            gate.api_checks = lambda cli: (gate.step('API declarations and attribute lookups',
                                                     [sys.executable, '-c', 'import time; time.sleep(.5); raise SystemExit(1)'])
                                           and gate.fail('API declarations and attribute lookups'))
            step = gate.step
            def recorded(name, command, **kwargs):
                if name == 'rust tests':
                    command = [sys.executable, '-c', 'import time; time.sleep(60)']
                return step(name, command, **kwargs)
            gate.step = recorded
            started = time.monotonic()
            with self.assertRaises(SystemExit) as error:
                self.run_gate(gate, 'managed/UnityEngine/Core/Attributes.cs\ncrates/unbound-control/src/lib.rs')
            self.assertEqual(error.exception.code, 5)
            self.assertLess(time.monotonic()-started, 30)
            self.assertEqual(re.findall(r'gate failed at ([A-Za-z ]+)', self.errors), ['API declarations and attribute lookups'])
            self.assertNotIn('probe runtime', events)

    def test_a_stub_failure_also_retires_the_frozen_runtime(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            events = []
            gate = self.gate(root, events, {'api': [sys.executable, '-c', 'pass'],
                                            'managed tests': [sys.executable, '-c', 'pass']})
            gate.generate_stubs = lambda cli: land.die(5, 'gate failed at generated stubs')
            with self.assertRaises(SystemExit):
                self.run_gate(gate, 'managed/UnityEngine/Core/Attributes.cs')
            self.assertEqual(self.released, [root/'gate.runtime'])
            # A release that cannot be written leaves the gate's own failure in place.
            with mock.patch.object(land, 'release_reference', side_effect=OSError('no space')), \
                 contextlib.redirect_stderr(io.StringIO()) as errors, self.assertRaises(SystemExit) as error:
                gate.run_lanes = lambda lanes: land.die(5, 'gate failed at rust tests')
                gate.generate_stubs = lambda cli: None
                guard = subprocess.CompletedProcess([], 0)
                with mock.patch.object(land, 'git', return_value='crates/unbound-control/src/lib.rs'), \
                     mock.patch.object(land.subprocess, 'run', return_value=guard), \
                     contextlib.redirect_stdout(io.StringIO()):
                    gate.run()
            self.assertEqual(error.exception.code, 5)
            self.assertIn('runtime release deferred: no space', errors.getvalue())

    def test_without_touched_crates_only_the_dotnet_lane_runs(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            events = []
            gate = self.gate(root, events, {'api': [sys.executable, '-c', 'pass'],
                                            'managed tests': [sys.executable, '-c', 'pass']})
            gate.touched_crates = lambda changed: []
            self.run_gate(gate, 'managed/Animation/Animator.cs')
            self.assertEqual(events, ['snapshot', 'generated stubs', 'probe runtime', 'probes', 'automatic'])
            self.assertFalse((root/'gate.rust-tests.log').exists())

class ManagedTestResultTests(unittest.TestCase):
    """The managed test step reads failures and aborted runs from the trx file."""
    TRX = ('''<?xml version="1.0" encoding="utf-8"?>
<TestRun xmlns="http://microsoft.com/schemas/VisualStudio/TeamTest/2010">
  <Results><UnitTestResult testName="A" outcome="Failed" /><UnitTestResult testName="B" outcome="Passed" /></Results>
  <ResultSummary outcome="{summary}"><RunInfos>{info}</RunInfos></ResultSummary>
</TestRun>''')

    def gate(self, summary, info=''):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        (root/'gate.log').write_text('')
        gate = land.Gate(root, 'base', [], False, root/'gate.log')
        def step(name, command, **kwargs):
            name = next(value for value in command if value.startswith('trx;')).split('=', 1)[1]
            results = Path(command[command.index('--results-directory')+1])
            results.mkdir(parents=True, exist_ok=True)
            (results/name).write_text(self.TRX.format(summary=summary, info=info))
            return 1
        gate.step = step
        return gate, root

    def test_failures_and_an_aborted_run_are_read(self):
        crash = '<RunInfo outcome="Error"><Text>The active test run was aborted. Reason: Test host process crashed</Text></RunInfo>'
        for summary, info, aborted in (('Failed', '', False), ('Failed', crash, True), ('Aborted', '', True)):
            with self.subTest(summary=summary, info=bool(info)):
                gate, root = self.gate(summary, info)
                self.assertEqual(gate.managed_test_failures(root/'target', 'Debug'), (1, {'A'}, aborted))
                self.assertTrue((root/'target/land-test-results/land-debug.trx').is_file())

    def test_an_aborted_release_run_fails_the_gate_beside_known_failures(self):
        crash = '<RunInfo outcome="Error"><Text>Test host process crashed</Text></RunInfo>'
        with mock.patch.object(land, 'known_test_failures', return_value={'A'}), \
             contextlib.redirect_stderr(io.StringIO()):
            gate, root = self.gate('Failed')
            gate.managed_tests(root/'target')  # only a known failure: passes
            gate, root = self.gate('Failed', crash)
            with self.assertRaises(SystemExit):
                gate.managed_tests(root/'target')

    def test_probe_runtime_refreshes_stale_display_auth(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root/'gate.log').write_text('')
            gate = land.Gate(root, 'base', [], False, root/'gate.log',
                             environment={'DISPLAY': ':0', 'XAUTHORITY': '/stale/auth', 'PATH': '/usr/bin'})
            gate.probe_runtime = root/'runtime'
            with mock.patch.object(land, 'probe_path', return_value='/usr/bin'), \
                 mock.patch.object(land, 'refresh_display_env',
                                   side_effect=lambda env: {**env, 'XAUTHORITY': '/live/auth'}) as refresh:
                gate.use_probe_runtime()
            refresh.assert_called_once()
            self.assertEqual(gate.env['XAUTHORITY'], '/live/auth')


if __name__ == '__main__':
    unittest.main()

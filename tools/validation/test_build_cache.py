"""Isolation and required side effects of the compiler-cache build environment."""
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import build


class BuildEnvironmentTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        base = Path(self.temp.name).resolve()
        self.cache = base/'cache'
        self.root = base/'source'
        self.root.mkdir(parents=True, exist_ok=True)

    def test_checkouts_never_share_targets_or_build_directories(self):
        a, _ = build.environment(self.root, self.cache, 'none', {})
        b, _ = build.environment(self.root/'other', self.cache, 'none', {})
        self.assertNotEqual(a['CARGO_TARGET_DIR'], b['CARGO_TARGET_DIR'])
        self.assertNotEqual(a['CARGO_BUILD_BUILD_DIR'], b['CARGO_BUILD_BUILD_DIR'])

    def test_inherited_shared_intermediates_are_replaced(self):
        target = self.cache/'owned'
        env, _ = build.environment(self.root, self.cache, 'none', {
            'CARGO_TARGET_DIR': str(target), 'CARGO_BUILD_BUILD_DIR': '/shared/unsafe'})
        self.assertEqual(env['CARGO_TARGET_DIR'], str(target))
        self.assertEqual(env['CARGO_BUILD_BUILD_DIR'], str(target/'build'))

    def test_relative_target_is_relative_to_the_checkout(self):
        env, _ = build.environment(self.root, self.cache, 'none', {'CARGO_TARGET_DIR': 'own'})
        self.assertEqual(env['CARGO_TARGET_DIR'], str(self.root/'own'))

    def test_external_manifest_copies_cannot_reuse_another_crates_test_binary(self):
        # Cargo can assign two workspaces the same crate hash when name, version
        # and relative source paths match, even if the tests have different bodies.
        def intermediate(*args):
            env, _ = build.environment(self.root, self.cache, 'none',
                                        {'CARGO_TARGET_DIR': 'own'}, cargo_args=('test', *args))
            self.assertEqual(Path(env['CARGO_TARGET_DIR']), self.root/'own')
            return Path(env['CARGO_BUILD_BUILD_DIR'])

        first = intermediate('--manifest-path', '../first/Cargo.toml')
        second = intermediate('--manifest-path=../second/Cargo.toml')
        self.assertNotEqual(first, second)
        self.assertNotEqual(first, intermediate())
        self.assertEqual(first, intermediate('--manifest-path', str(self.root.parent/'first/Cargo.toml')))
        self.assertEqual(intermediate(), intermediate('--manifest-path', 'crates/local/Cargo.toml'))
        self.assertEqual(intermediate(), intermediate('--', '--manifest-path', '../first/Cargo.toml'))

    def test_target_ownership_rejects_another_checkout(self):
        build.claim_target(self.cache, self.root)
        with self.assertRaisesRegex(ValueError, 'another checkout'):
            build.claim_target(self.cache, self.root/'other')

    def test_concurrent_claims_from_the_same_checkout_succeed(self):
        with ThreadPoolExecutor(max_workers=8) as pool:
            list(pool.map(lambda _: build.claim_target(self.cache, self.root), range(32)))
        self.assertEqual((self.cache/'.unbound-source-root').read_text(), str(self.root)+'\n')

    @patch.object(build.shutil, 'which', return_value='/installed/kache')
    def test_kache_never_replays_or_shares_build_script_side_effects(self, _):
        env, _ = build.environment(self.root, self.cache, 'kache', {
            'KACHE_BUILD_SCRIPT_CACHE': '1', 'KACHE_BUILD_SCRIPT_HERMETIC': '1',
            'KACHE_SEED_NEW_TARGETS': '1', 'KACHE_TRUST_DAEMON_EXECUTION': '1'})
        for key in ['KACHE_BUILD_SCRIPT_CACHE', 'KACHE_BUILD_SCRIPT_HERMETIC',
                    'KACHE_SEED_NEW_TARGETS', 'KACHE_SEED_INCREMENTAL',
                    'KACHE_AUTO_RECOVER_TARGETS', 'KACHE_TRUST_DAEMON_EXECUTION']:
            self.assertEqual(env[key], '0', key)
        self.assertEqual(env['KACHE_BASE_DIR'], str(self.root))

    @patch.object(build.shutil, 'which', return_value='/installed/sccache')
    def test_explicit_native_compilers_and_job_budget_are_preserved(self, _):
        env, _ = build.environment(self.root, self.cache, 'sccache', {
            'CC': 'custom-cc', 'CXX': 'custom-cxx', 'CARGO_BUILD_JOBS': '2'})
        self.assertEqual(env['CC'], 'custom-cc')
        self.assertEqual(env['CXX'], 'custom-cxx')
        self.assertEqual(env['CARGO_BUILD_JOBS'], '2')



class CacheDaemonTests(unittest.TestCase):
    """The compiler-cache daemon serves every later build of its cache, so a build starts it
    through the user service manager instead of letting a (possibly lowered-priority) compiler do it."""
    ENV = {'KACHE_CACHE_DIR': '/cache/kache', 'KACHE_LOCAL_ONLY': '1', 'PATH': '/bin', 'HOME': '/home/x',
           'CARGO_TARGET_DIR': '/target'}

    def fake(self, running, failing=()):
        calls = []
        state = {'running': running}

        def run(command, **kwargs):
            calls.append(command)
            if command[1:3] == ['daemon', 'status']:
                return subprocess.CompletedProcess(command, 0, json.dumps({'daemon_running': state['running']}), '')
            if command[0] in failing:
                raise FileNotFoundError(command[0])
            state['running'] = True
            return subprocess.CompletedProcess(command, 0)
        return calls, run

    def test_a_running_daemon_is_left_alone(self):
        calls, run = self.fake(True)
        with patch.object(build.subprocess, 'run', run):
            build.start_cache_daemon('/k/kache', self.ENV)
        self.assertEqual(calls, [['/k/kache', 'daemon', 'status', '--json']])

    def test_a_missing_daemon_starts_under_the_service_manager_at_its_priority(self):
        calls, run = self.fake(False)
        with patch.object(build.subprocess, 'run', run):
            build.start_cache_daemon('/k/kache', self.ENV)
        start = calls[1]
        self.assertEqual(start[:3], ['systemd-run', '--user', '--quiet'])
        self.assertIn('--property=Nice=0', start)
        self.assertEqual(start[-3:], ['/k/kache', 'daemon', 'run'])
        self.assertIn('--setenv=KACHE_CACHE_DIR=/cache/kache', start)
        self.assertIn('--setenv=KACHE_LOCAL_ONLY=1', start)
        self.assertNotIn('--setenv=CARGO_TARGET_DIR=/target', start)
        # One unit per cache directory: a second build of the same cache cannot start a twin.
        other = dict(self.ENV, KACHE_CACHE_DIR='/other/kache')
        calls2, run2 = self.fake(False)
        with patch.object(build.subprocess, 'run', run2):
            build.start_cache_daemon('/k/kache', other)
        unit = [arg for arg in start if arg.startswith('--unit=')]
        self.assertNotEqual(unit, [arg for arg in calls2[1] if arg.startswith('--unit=')])
        self.assertEqual(calls[-1], ['/k/kache', 'daemon', 'status', '--json'])

    def test_a_build_that_finds_the_unit_starting_waits_for_it(self):
        # Concurrent builds: the unit exists, so systemd-run fails; a plain start would run the
        # daemon at this build's niceness.
        calls, state = [], {'polls': 0}

        def run(command, **kwargs):
            calls.append(command)
            if command[1:3] == ['daemon', 'status']:
                state['polls'] += 1
                return subprocess.CompletedProcess(command, 0, json.dumps({'daemon_running': state['polls'] > 2}), '')
            return subprocess.CompletedProcess(command, 1)
        with patch.object(build.subprocess, 'run', run):
            build.start_cache_daemon('/k/kache', self.ENV)
        self.assertNotIn(['/k/kache', 'daemon', 'start'], calls)
        self.assertEqual(state['polls'], 3)

    def test_without_a_service_manager_the_daemon_starts_as_before(self):
        calls, run = self.fake(False, failing=('systemd-run',))
        with patch.object(build.subprocess, 'run', run):
            build.start_cache_daemon('/k/kache', self.ENV)
        self.assertIn(['/k/kache', 'daemon', 'start'], calls)

    def test_a_daemon_that_never_answers_does_not_fail_the_build(self):
        def run(command, **kwargs):
            raise subprocess.TimeoutExpired(command, 30)
        with patch.object(build.subprocess, 'run', run), patch.object(build, 'DAEMON_READY_SECONDS', .3):
            build.start_cache_daemon('/k/kache', self.ENV)

    def test_kache_builds_start_the_daemon_before_the_job(self):
        order = []
        with tempfile.TemporaryDirectory() as temporary, \
             patch.object(sys, 'argv', ['build.py', '--direct', '--', 'build']), \
             patch.object(build, 'build_root', return_value=Path(temporary)/'builds'), \
             patch.object(build.Path, 'cwd', return_value=Path(temporary)), \
             patch.object(build, 'environment', return_value=({'CARGO_TARGET_DIR': str(Path(temporary)/'t'),
                                                               'RUSTC_WRAPPER': '/k/kache'}, 'kache')), \
             patch.object(build, 'start_cache_daemon', side_effect=lambda *a: order.append('daemon')), \
             patch.object(build.os, 'execvpe', side_effect=lambda *a: order.append('exec')), \
             patch.object(build.sys, 'stderr'):
            build.main()
        self.assertEqual(order, ['daemon', 'exec'])


class ForgeBackendTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        base = Path(self.temp.name).resolve()
        self.cache = base/'cache'
        self.root = base/'source'
        self.root.mkdir(parents=True, exist_ok=True)
        self.home = base/'home'
        self.home.mkdir(parents=True, exist_ok=True)
        self.forge_home = base/'forge'

    def write_toolchain(self, channel):
        (self.root/'rust-toolchain.toml').write_text(f'[toolchain]\nchannel = "{channel}"\n')

    def install_fake_forge(self, toolchains, platform='darwin'):
        ext = 'dylib' if platform == 'darwin' else 'so'
        binary = self.forge_home/'bin'/'forge'
        binary.parent.mkdir(parents=True, exist_ok=True)
        binary.write_text('#!/bin/sh\n')
        binary.chmod(0o755)
        for index, tc in enumerate(toolchains):
            directory = (self.forge_home/'backend') if index == 0 else (self.forge_home/'backend'/tc)
            directory.mkdir(parents=True, exist_ok=True)
            (directory/f'librustc_codegen_forge.{ext}').write_bytes(b'')
            (directory/'librustc_codegen_forge.rustc-version').write_text(
                f'rustc {tc}\nrelease: {tc}\ntoolchain: {tc}\n')

    @patch.object(build.shutil, 'which', return_value=None)
    def test_macos_auto_picks_matching_minor_forge_plugin(self, _):
        self.write_toolchain('1.99.0')
        self.install_fake_forge(['1.100.1', '1.99.1'])
        env, backend = build.environment(
            self.root, self.cache, 'auto',
            {'HOME': str(self.home), 'FORGE_HOME': str(self.forge_home), 'RUSTC_WRAPPER': 'sccache'},
            platform='darwin')
        self.assertEqual(backend, 'forge')
        self.assertEqual(env['RUSTUP_TOOLCHAIN'], '1.99.1')
        self.assertEqual(env['FORGE_HOME'], str(self.forge_home))
        self.assertNotIn('RUSTC_WRAPPER', env)
        self.assertNotIn('CC', env)
        self.assertNotIn('CXX', env)

    @patch.object(build.shutil, 'which', return_value=None)
    def test_macos_auto_skips_forge_on_minor_version_mismatch(self, _):
        self.write_toolchain('1.99.0')
        self.install_fake_forge(['1.100.1'])
        env, backend = build.environment(
            self.root, self.cache, 'auto',
            {'HOME': str(self.home), 'FORGE_HOME': str(self.forge_home)},
            platform='darwin')
        self.assertEqual(backend, 'none')
        self.assertEqual(env['RUSTC_WRAPPER'], '')
        self.assertNotIn('RUSTUP_TOOLCHAIN', env)

    @patch.object(build.shutil, 'which', return_value=None)
    def test_macos_ci_skips_forge_in_auto_mode(self, _):
        self.write_toolchain('1.99.0')
        self.install_fake_forge(['1.99.1'])
        env, backend = build.environment(
            self.root, self.cache, 'auto',
            {'HOME': str(self.home), 'FORGE_HOME': str(self.forge_home), 'CI': 'true'},
            platform='darwin')
        self.assertEqual(backend, 'none')
        self.assertEqual(env['RUSTC_WRAPPER'], '')

    def linux_env(self, args, backend='auto', **extra):
        return build.environment(
            self.root, self.cache, backend,
            {'HOME': str(self.home), 'FORGE_HOME': str(self.forge_home), **extra},
            platform='linux', cargo_args=args)

    @patch.object(build.shutil, 'which', return_value='/installed/kache')
    def test_linux_local_iterations_select_forge_and_isolate_intermediates(self, _):
        self.write_toolchain('1.99.0')
        self.install_fake_forge(['1.99.1'], platform='linux')
        llvm, _ = self.linux_env(['check'], CARGO_TARGET_DIR='local')
        for args in [['build'], ['test', '--locked', '-p', 'a'], ['test', '--profile=dev'],
                     ['test', '--profile', 'test'], ['build', '--profile', 'dev'],
                     ['run', '--', '--release', '--target', 'android']]:
            with self.subTest(args=args):
                env, backend = self.linux_env(args, CARGO_TARGET_DIR='local', RUSTC_WRAPPER='old')
                self.assertEqual(backend, 'forge')
                self.assertEqual(env['RUSTUP_TOOLCHAIN'], '1.99.1')
                self.assertEqual(env['FORGE_STORE'], str(self.cache/'forge'))
                self.assertNotIn('RUSTC_WRAPPER', env)
                self.assertEqual(env['CARGO_TARGET_DIR'], llvm['CARGO_TARGET_DIR'])
                self.assertNotEqual(env['CARGO_BUILD_BUILD_DIR'], llvm['CARGO_BUILD_BUILD_DIR'])
                self.assertEqual(Path(env['CARGO_BUILD_BUILD_DIR']).parent, self.root/'local')
        env, _ = self.linux_env(['test'], FORGE_STORE='/custom/forge')
        self.assertEqual(env['FORGE_STORE'], '/custom/forge')

    @patch.object(build.shutil, 'which', side_effect=lambda name, **kw: '/usr/bin/sccache' if name == 'sccache' else None)
    def test_linux_auto_preserves_llvm_for_validation_and_cross_builds(self, _):
        self.write_toolchain('1.99.0')
        self.install_fake_forge(['1.99.1'], platform='linux')
        for args in [[], ['check'], ['bench'], ['test', '--release'], ['build', '-r'],
                     ['run', '-qr'], ['test', '--profile=release'], ['build', '--profile', 'player-release'],
                     ['build', '--target=wasm32-unknown-unknown'], ['test', '--target', 'aarch64-linux-android'],
                     ['test', '--benches'], ['test', '--', '--bench'], ['build', '--config', 'other.toml'],
                     ['+nightly', 'build']]:
            with self.subTest(args=args):
                env, backend = self.linux_env(args)
                self.assertEqual(backend, 'sccache')
                self.assertNotIn('RUSTUP_TOOLCHAIN', env)
        for extra in [{'CI': 'true'}, {'UNBOUND_LAND_GATE': '1'}, {'CARGO_BUILD_TARGET': 'wasm32-wasip1'},
                      {'RUSTUP_TOOLCHAIN': '1.99.0'}]:
            with self.subTest(extra=extra):
                self.assertEqual(self.linux_env(['test'], **extra)[1], 'sccache')
        self.assertEqual(self.linux_env(['test'], backend='none')[1], 'none')

    @patch.object(build.shutil, 'which', return_value=None)
    def test_linux_auto_falls_back_without_matching_plugin(self, _):
        self.write_toolchain('1.99.0')
        self.assertEqual(self.linux_env(['test'])[1], 'none')
        self.install_fake_forge(['1.100.1'], platform='linux')
        self.assertEqual(self.linux_env(['test'])[1], 'none')

    @patch.object(build.shutil, 'which', return_value=None)
    def test_linux_inherited_forge_cannot_override_final_checks(self, _):
        self.write_toolchain('1.99.0')
        self.install_fake_forge(['1.99.1'], platform='linux')
        for command, gate, expected in [
                (['test', '--release'], False, 'cargo'), (['bench'], False, 'cargo'),
                (['build', '--release'], True, 'cargo'), (['test'], True, 'cargo'),
                (['test'], False, str(self.forge_home/'bin/forge'))]:
            env = {'HOME': str(self.home), 'FORGE_HOME': str(self.forge_home),
                   'UNBOUND_BUILD_CACHE': 'forge'}
            if gate:
                env['UNBOUND_LAND_GATE'] = '1'
            with (self.subTest(command=command, gate=gate),
                  patch.object(sys, 'argv', ['build.py', '--direct', '--', *command]),
                  patch.object(sys, 'platform', 'linux'),
                  patch.object(build, 'build_root', return_value=self.cache),
                  patch.object(build.Path, 'cwd', return_value=self.root),
                  patch.dict(build.os.environ, env, clear=True),
                  patch.object(build.os, 'execvpe') as execute, patch.object(build.sys, 'stderr')):
                build.main()
                self.assertEqual(execute.call_args.args[0], expected)
        self.assertEqual(self.linux_env(['test'], backend='forge', UNBOUND_LAND_GATE='1')[1], 'none')

    def test_linux_auto_invokes_forge_through_one_build_lease(self):
        self.write_toolchain('1.99.0')
        self.install_fake_forge(['1.99.1'], platform='linux')
        launcher = self.home/'.cache/compat/with-heavy-job'
        launcher.parent.mkdir(parents=True)
        launcher.touch()
        args = ['test', '--locked', '--lib', '--', '--exact', 'example']
        with patch.object(sys, 'argv', ['build.py', '--', *args]), \
             patch.object(sys, 'platform', 'linux'), \
             patch.object(build, 'build_root', return_value=self.cache), \
             patch.object(build.Path, 'cwd', return_value=self.root), \
             patch.dict(build.os.environ, {'HOME': str(self.home), 'FORGE_HOME': str(self.forge_home)}, clear=True), \
             patch.object(build.os, 'execvpe') as execute, patch.object(build.sys, 'stderr'):
            build.main()
        execute.assert_called_once()
        exe, argv, _ = execute.call_args.args
        self.assertEqual(exe, str(launcher))
        self.assertEqual(argv, [str(launcher), '--kind', 'build', str(self.forge_home/'bin/forge'), *args])

    @patch.object(build.shutil, 'which', return_value=None)
    def test_explicit_forge_rejects_mismatched_toolchain(self, _):
        self.write_toolchain('1.99.0')
        self.install_fake_forge(['1.100.1'])
        with self.assertRaisesRegex(ValueError, 'no Forge plugin matches rust-toolchain 1.99.0'):
            build.environment(
                self.root, self.cache, 'forge',
                {'HOME': str(self.home), 'FORGE_HOME': str(self.forge_home)},
                platform='darwin')

    def test_main_execs_forge_from_forge_home_and_honors_plus_toolchain(self):
        self.write_toolchain('1.99.0')
        self.install_fake_forge(['1.99.1'], platform=sys.platform)
        captured = []
        with patch.object(sys, 'argv', ['build.py', '--direct', '--cache', 'forge', '--', '+1.99.0', 'build']), \
             patch.object(build, 'build_root', return_value=self.cache), \
             patch.object(build.Path, 'cwd', return_value=self.root), \
             patch.dict(build.os.environ, {'HOME': str(self.home), 'FORGE_HOME': str(self.forge_home)}, clear=True), \
             patch.object(build.os, 'execvpe', side_effect=lambda exe, argv, env: captured.append((exe, argv, env))), \
             patch.object(build.sys, 'stderr'):
            build.main()
        exe, argv, env = captured[0]
        self.assertEqual(exe, str(self.forge_home/'bin'/'forge'))
        self.assertEqual(argv, [str(self.forge_home/'bin'/'forge'), '+1.99.0', 'build'])
        self.assertNotIn('RUSTUP_TOOLCHAIN', env)


if __name__ == '__main__':
    unittest.main()

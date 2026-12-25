#!/usr/bin/env python3
"""Tests for tools/release/package.py Windows, Unix, and PlaybackEngine packaging helpers."""
import hashlib
import io
import json
import os
import sys
import tarfile
import tempfile
import unittest
import zipfile
from contextlib import redirect_stdout
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import package  # noqa: E402


def _make_fake_dotnet(root: Path, platform_name: str, version: str = '10.0.12') -> Path:
    dotnet = root / f'dotnet-{platform_name}'
    fxr = dotnet / 'host' / 'fxr' / version
    app = dotnet / 'shared' / 'Microsoft.NETCore.App' / version
    sdk = dotnet / 'sdk' / '10.0.100'
    fxr.mkdir(parents=True)
    app.mkdir(parents=True)
    sdk.mkdir(parents=True)
    (fxr / package.hostfxr_filename(platform_name)).write_bytes(b'FXR')
    (app / 'System.Private.CoreLib.dll').write_bytes(b'CORELIB')
    (sdk / 'should-not-be-copied.dll').write_bytes(b'SDK')
    (dotnet / package.dotnet_exe_filename(platform_name)).write_bytes(b'DOTNET')
    (dotnet / 'LICENSE.txt').write_text('MIT\n', encoding='utf-8')
    return dotnet


def _make_fake_target(root: Path, platform_name: str) -> Path:
    target = root / f'target-{platform_name}'
    (target / 'release').mkdir(parents=True)
    (target / 'managed').mkdir(parents=True)
    (target / 'release' / package.player_binary_filename(platform_name)).write_bytes(b'PLAYER')
    for name in package.REQUIRED_PLAYBACK_MANAGED_FILES:
        (target / 'managed' / name).write_bytes(b'MANAGED')
    native_name = (
        'unbound_physx.dll'
        if platform_name.startswith('windows-')
        else ('libunbound_physx.dylib' if platform_name.startswith('macos-') else 'libunbound_physx.so')
    )
    (target / 'managed' / native_name).write_bytes(b'NATIVE')
    return target


class PackageHelperTests(unittest.TestCase):
    def test_platform_names_and_archive_formats(self):
        with mock.patch.object(package.host, 'system', return_value='Linux'):
            self.assertFalse(package.is_windows_platform('linux-x86_64'))
            self.assertEqual(package.binary_filename('linux-x86_64'), 'unbound')
            self.assertEqual(package.native_library_glob('linux-x86_64'), 'libunbound_physx.*')
            self.assertEqual(package.archive_filename('linux-x86_64'), 'unbound-linux-x86_64.tar.gz')

            self.assertFalse(package.is_windows_platform('macos-arm64'))
            self.assertEqual(package.archive_filename('macos-arm64'), 'unbound-macos-arm64.tar.gz')

            self.assertTrue(package.is_windows_platform('windows-x86_64'))
            self.assertEqual(package.binary_filename('windows-x86_64'), 'unbound.exe')
            self.assertEqual(package.native_library_glob('windows-x86_64'), 'unbound_physx.dll')
            self.assertEqual(package.archive_filename('windows-x86_64'), 'unbound-windows-x86_64.zip')

        with mock.patch.object(package.host, 'system', return_value='Windows'):
            self.assertFalse(package.is_windows_platform('android'))
            self.assertFalse(package.is_windows_platform('ios'))
            self.assertFalse(package.is_windows_platform('linux-x86_64'))
            self.assertFalse(package.is_windows_platform('macos-arm64'))
            self.assertEqual(package.playback_archive_filename('android'), 'unbound-player-android.tar.gz')
            self.assertEqual(package.playback_archive_filename('ios'), 'unbound-player-ios.tar.gz')
            self.assertEqual(package.playback_archive_filename('windows-x86_64'), 'unbound-player-windows-x86_64.zip')

    def test_write_zip_archive_uses_posix_paths_under_unbound_root(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            pkg = root / 'unbound'
            (pkg / 'bin').mkdir(parents=True)
            (pkg / 'managed').mkdir(parents=True)
            (pkg / 'bin/unbound.exe').write_bytes(b'MZ')
            (pkg / 'managed/unbound_physx.dll').write_bytes(b'DLL')
            (pkg / 'VERSION').write_text('6.0.0\n', encoding='utf-8')

            archive = root / 'unbound-windows-x86_64.zip'
            package.write_zip_archive(pkg, archive)

            with zipfile.ZipFile(archive, 'r') as zf:
                names = set(zf.namelist())
                self.assertIn('unbound/bin/unbound.exe', names)
                self.assertIn('unbound/managed/unbound_physx.dll', names)
                self.assertIn('unbound/VERSION', names)
                self.assertEqual(zf.read('unbound/VERSION'), b'6.0.0\n')
                for name in names:
                    self.assertNotIn('\\', name)

    def test_validate_managed_dir_requires_split_assemblies_and_native_lib(self):
        with tempfile.TemporaryDirectory() as tmp:
            managed = Path(tmp) / 'managed'
            managed.mkdir()
            for name in package.REQUIRED_MANAGED_FILES:
                (managed / name).write_bytes(b'ok')
            (managed / 'libunbound_physx.so').write_bytes(b'elf')

            with mock.patch.object(package.host, 'system', return_value='Linux'):
                self.assertEqual(package.validate_managed_dir(managed, 'linux-x86_64'), [])
                # Control: removing a split assembly or native library must fail validation.
                (managed / 'UnityEditor.CoreModule.dll').unlink()
                missing = package.validate_managed_dir(managed, 'linux-x86_64')
                self.assertEqual(len(missing), 1)
                self.assertIn('UnityEditor.CoreModule.dll', missing[0])

                (managed / 'UnityEditor.CoreModule.dll').write_bytes(b'ok')
                (managed / 'Unbound.Mcp.dll').unlink()
                missing = package.validate_managed_dir(managed, 'linux-x86_64')
                self.assertEqual(len(missing), 1)
                self.assertIn('Unbound.Mcp.dll', missing[0])

                (managed / 'Unbound.Mcp.dll').write_bytes(b'ok')
                (managed / 'libunbound_physx.so').unlink()
                missing = package.validate_managed_dir(managed, 'linux-x86_64')
                self.assertEqual(len(missing), 1)
                self.assertIn('libunbound_physx.*', missing[0])

                # Windows expects unbound_physx.dll instead of libunbound_physx.*.
                (managed / 'unbound_physx.dll').write_bytes(b'pe')
                self.assertEqual(package.validate_managed_dir(managed, 'windows-x86_64'), [])

    def test_verify_macos_dylib_install_names(self):
        with tempfile.TemporaryDirectory() as tmp:
            managed = Path(tmp) / 'managed'
            managed.mkdir()
            (managed / 'libunbound_physx.dylib').write_bytes(b'macho')
            (managed / 'libunbound_launch_guard.dylib').write_bytes(b'macho')

            def fake_otool_ok(cmd, **_kwargs):
                dylib = Path(cmd[2])
                return mock.Mock(stdout=f'{dylib}:\n@rpath/{dylib.name}\n')

            self.assertEqual(
                package.verify_macos_dylib_install_names(managed, run_cmd=fake_otool_ok),
                [],
            )

            def fake_otool_abs(cmd, **_kwargs):
                dylib = Path(cmd[2])
                if dylib.name == 'libunbound_physx.dylib':
                    return mock.Mock(
                        stdout=f'{dylib}:\n/Users/runner/work/unbound/unbound/target/managed/libunbound_physx.dylib\n'
                    )
                return mock.Mock(stdout=f'{dylib}:\n@rpath/{dylib.name}\n')

            errors = package.verify_macos_dylib_install_names(managed, run_cmd=fake_otool_abs)
            self.assertEqual(len(errors), 1)
            self.assertIn('libunbound_physx.dylib', errors[0])
            self.assertIn('@rpath/libunbound_physx.dylib', errors[0])

    def test_playback_engine_metadata_and_dotnet_rids(self):
        with mock.patch.object(package.host, 'system', return_value='Linux'):
            self.assertEqual(package.dotnet_rid_for_platform('linux-x86_64'), 'linux-x64')
            self.assertEqual(package.dotnet_rid_for_platform('windows-x86_64'), 'win-x64')
            self.assertEqual(package.dotnet_rid_for_platform('macos-arm64'), 'osx-arm64')
            self.assertEqual(
                package.playback_archive_filename('linux-x86_64'),
                'unbound-player-linux-x86_64.tar.gz',
            )
            self.assertEqual(
                package.playback_archive_filename('windows-x86_64'),
                'unbound-player-windows-x86_64.zip',
            )
            self.assertEqual(
                package.playback_archive_filename('macos-arm64'),
                'unbound-player-macos-arm64.tar.gz',
            )
            with self.assertRaises(ValueError):
                package.dotnet_rid_for_platform('freebsd-x86_64')

    def test_stage_dotnet_runtime_copies_only_runtime_and_checks_platform_hostfxr(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with mock.patch.object(package.host, 'system', return_value='Linux'):
                dotnet = _make_fake_dotnet(root, 'linux-x86_64', '10.0.12')
                # Older 10.0.2 and prerelease 10.0.12-rc.1 should not beat stable 10.0.12.
                (dotnet / 'shared' / 'Microsoft.NETCore.App' / '10.0.2').mkdir(parents=True)
                (dotnet / 'shared' / 'Microsoft.NETCore.App' / '10.0.12-rc.1').mkdir(parents=True)
                dest = root / 'staged-dotnet'
                ver = package.stage_dotnet_runtime(dotnet, dest, 'linux-x86_64')
                self.assertEqual(ver, '10.0.12')
                self.assertTrue((dest / 'host/fxr/10.0.12/libhostfxr.so').is_file())
                self.assertTrue(
                    (dest / 'shared/Microsoft.NETCore.App/10.0.12/System.Private.CoreLib.dll').is_file()
                )
                self.assertFalse((dest / 'sdk').exists(), 'SDK must not be bundled into runtime')
                self.assertFalse((dest / 'shared/Microsoft.NETCore.App/10.0.2').exists())
                self.assertFalse((dest / 'shared/Microsoft.NETCore.App/10.0.12-rc.1').exists())

                # Control: using a Linux dotnet root for a Windows target must fail loudly.
                with self.assertRaises(FileNotFoundError):
                    package.find_dotnet_runtime_root('windows-x86_64', explicit_root=dotnet)

    def test_playback_engine_dry_run_and_archive_layout_linux_and_windows(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            out = root / 'dist'

            with mock.patch.object(package.host, 'system', return_value='Linux'):
                # 1. Dry run produces valid JSON without writing archive.
                target_lin = _make_fake_target(root, 'linux-x86_64')
                dotnet_lin = _make_fake_dotnet(root, 'linux-x86_64', '10.0.12')
                buf = io.StringIO()
                with redirect_stdout(buf):
                    package.package_playback_engine(
                        platform_name='linux-x86_64',
                        out=out,
                        target=target_lin,
                        version='6.0.5',
                        dotnet_root_override=dotnet_lin,
                        dry_run=True,
                    )
                plan = json.loads(buf.getvalue())
                self.assertEqual(plan['rootName'], 'unbound-player-linux-x86_64')
                self.assertEqual(plan['manifest']['format'], 'unbound-playback-engine-v1')
                self.assertEqual(plan['manifest']['platform'], 'linux-x86_64')
                self.assertEqual(plan['manifest']['dotnetRid'], 'linux-x64')
                self.assertFalse((out / 'unbound-player-linux-x86_64.tar.gz').exists())

                # 2. Full Linux tar.gz packaging (mocking strip + notices.py).
                def fake_run(cmd, **_kwargs):
                    if len(cmd) >= 4 and str(cmd[1]).endswith('notices.py'):
                        Path(cmd[3]).write_text('notices\n', encoding='utf-8')
                    return mock.Mock(returncode=0, stdout='')

                with mock.patch.object(package.subprocess, 'run', side_effect=fake_run):
                    archive = package.package_playback_engine(
                        platform_name='linux-x86_64',
                        out=out,
                        target=target_lin,
                        version='6.0.5',
                        dotnet_root_override=dotnet_lin,
                    )
                self.assertTrue(archive.is_file())
                sha_file = out / f'{archive.name}.sha256'
                self.assertTrue(sha_file.is_file())
                expected_sha = hashlib.sha256(archive.read_bytes()).hexdigest()
                self.assertEqual(
                    sha_file.read_text(encoding='utf-8').strip(),
                    f'{expected_sha}  {archive.name}',
                )
                with tarfile.open(archive, 'r:gz') as tf:
                    names = set(tf.getnames())
                    self.assertIn('unbound-player-linux-x86_64/bin/unbound-player', names)
                    self.assertIn('unbound-player-linux-x86_64/managed/Unbound.Host.dll', names)
                    self.assertIn(
                        'unbound-player-linux-x86_64/dotnet/host/fxr/10.0.12/libhostfxr.so',
                        names,
                    )
                    self.assertIn('unbound-player-linux-x86_64/VERSION', names)
                    self.assertIn('unbound-player-linux-x86_64/manifest.json', names)
                    manifest = json.loads(
                        tf.extractfile('unbound-player-linux-x86_64/manifest.json').read().decode('utf-8')
                    )
                    self.assertEqual(manifest['format'], 'unbound-playback-engine-v1')
                    self.assertEqual(manifest['version'], '6.0.5')

                # 3. Full Windows zip packaging.
                target_win = _make_fake_target(root, 'windows-x86_64')
                dotnet_win = _make_fake_dotnet(root, 'windows-x86_64', '10.0.12')
                with mock.patch.object(package.subprocess, 'run', side_effect=fake_run):
                    win_archive = package.package_playback_engine(
                        platform_name='windows-x86_64',
                        out=out,
                        target=target_win,
                        version='6.0.5',
                        dotnet_root_override=dotnet_win,
                    )
                self.assertEqual(win_archive.name, 'unbound-player-windows-x86_64.zip')
                with zipfile.ZipFile(win_archive, 'r') as zf:
                    names = set(zf.namelist())
                    self.assertIn('unbound-player-windows-x86_64/bin/unbound-player.exe', names)
                    self.assertIn(
                        'unbound-player-windows-x86_64/dotnet/host/fxr/10.0.12/hostfxr.dll',
                        names,
                    )
                    self.assertIn('unbound-player-windows-x86_64/VERSION', names)
                    self.assertIn('unbound-player-windows-x86_64/manifest.json', names)
                    for name in names:
                        self.assertNotIn('\\', name)

    def test_playback_engine_prefers_slim_managed_player_and_validates_runtimeconfig(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = _make_fake_target(root, 'windows-x86_64')
            dotnet = _make_fake_dotnet(root, 'windows-x86_64', '10.0.12')
            managed_player = target / 'managed-player'
            managed_player.mkdir(parents=True)
            for name in package.REQUIRED_PLAYER_HOST_MANAGED_FILES:
                (managed_player / name).write_bytes(b'PLAYER_DLL')
            (managed_player / 'unbound_physx.dll').write_bytes(b'PHYSX')

            self.assertEqual(
                package.validate_playback_managed_dir(managed_player, 'windows-x86_64'),
                [],
            )

            # Control: missing Unbound.PlayerHost.runtimeconfig.json must be rejected.
            (managed_player / 'Unbound.PlayerHost.runtimeconfig.json').unlink()
            missing = package.validate_playback_managed_dir(managed_player, 'windows-x86_64')
            self.assertTrue(
                any('Unbound.PlayerHost.runtimeconfig.json' in m for m in missing),
                missing,
            )
            (managed_player / 'Unbound.PlayerHost.runtimeconfig.json').write_bytes(b'{}')

            out = root / 'dist'

            def fake_run(cmd, **_kwargs):
                if len(cmd) >= 4 and str(cmd[1]).endswith('notices.py'):
                    Path(cmd[3]).write_text('notices\n', encoding='utf-8')
                return mock.Mock(returncode=0, stdout='')

            with mock.patch.object(package.subprocess, 'run', side_effect=fake_run):
                archive = package.package_playback_engine(
                    platform_name='windows-x86_64',
                    out=out,
                    target=target,
                    version='6.0.5',
                    dotnet_root_override=dotnet,
                )
            with zipfile.ZipFile(archive, 'r') as zf:
                names = set(zf.namelist())
                self.assertIn(
                    'unbound-player-windows-x86_64/managed/Unbound.PlayerHost.dll',
                    names,
                )
                self.assertIn(
                    'unbound-player-windows-x86_64/managed/unbound_physx.dll',
                    names,
                )
                self.assertNotIn(
                    'unbound-player-windows-x86_64/managed/Unbound.Host.dll',
                    names,
                )

    def test_strip_binary_for_host_macos_strips_resigns_and_verifies_in_order(self):
        binary = Path('/tmp/fake/unbound-player')

        # 1. Darwin + macos-arm64: strips debug info, immediately ad-hoc re-signs, and verifies.
        calls = []

        def record_run(cmd, **kwargs):
            calls.append((cmd, kwargs.get('check')))
            return mock.Mock(returncode=0, stdout='')

        with mock.patch.object(package.host, 'system', return_value='Darwin'), \
                mock.patch.object(package.subprocess, 'run', side_effect=record_run):
            package._strip_binary_for_host(binary, 'macos-arm64')

        self.assertEqual(
            calls,
            [
                (['strip', '-S', binary], True),
                (['codesign', '--force', '--sign', '-', binary], True),
                (['codesign', '--verify', '--strict', binary], True),
            ],
        )

        # 2. Control: non-Darwin host or cross-OS platform does not invoke macOS strip/codesign.
        calls.clear()
        with mock.patch.object(package.host, 'system', return_value='Linux'), \
                mock.patch.object(package.subprocess, 'run', side_effect=record_run):
            package._strip_binary_for_host(binary, 'macos-arm64')
        self.assertEqual(calls, [])

        calls.clear()
        with mock.patch.object(package.host, 'system', return_value='Darwin'), \
                mock.patch.object(package.subprocess, 'run', side_effect=record_run):
            package._strip_binary_for_host(binary, 'windows-x86_64')
        self.assertEqual(calls, [])

    def test_playback_engine_macos_on_darwin_strips_and_codesigns_player_binary(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = _make_fake_target(root, 'macos-arm64')
            dotnet = _make_fake_dotnet(root, 'macos-arm64', '10.0.12')
            out = root / 'dist'
            recorded = []

            def fake_run(cmd, **_kwargs):
                recorded.append([str(c) for c in cmd])
                if len(cmd) >= 4 and str(cmd[1]).endswith('notices.py'):
                    Path(cmd[3]).write_text('notices\n', encoding='utf-8')
                return mock.Mock(returncode=0, stdout='')

            with mock.patch.object(package.host, 'system', return_value='Darwin'), \
                    mock.patch.object(package.subprocess, 'run', side_effect=fake_run), \
                    mock.patch.object(package, 'verify_macos_dylib_install_names', return_value=[]):
                archive = package.package_playback_engine(
                    platform_name='macos-arm64',
                    out=out,
                    target=target,
                    version='6.0.5',
                    dotnet_root_override=dotnet,
                )

            self.assertEqual(archive.name, 'unbound-player-macos-arm64.tar.gz')
            strip_idx = next(
                i for i, cmd in enumerate(recorded)
                if cmd[:2] == ['strip', '-S'] and cmd[2].endswith('bin/unbound-player')
            )
            sign_idx = next(
                i for i, cmd in enumerate(recorded)
                if cmd[:4] == ['codesign', '--force', '--sign', '-']
                and cmd[4].endswith('bin/unbound-player')
            )
            verify_idx = next(
                i for i, cmd in enumerate(recorded)
                if cmd[:3] == ['codesign', '--verify', '--strict']
                and cmd[3].endswith('bin/unbound-player')
            )
            self.assertEqual(sign_idx, strip_idx + 1)
            self.assertEqual(verify_idx, sign_idx + 1)

    def test_android_playback_engine_packaging_and_dry_run(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = root / 'target'
            dotnet_dir = root / 'android-runtime'
            physx_dir = root / 'android-physx'
            out = root / 'dist'

            for abi, triple in (('arm64-v8a', 'aarch64-linux-android'), ('x86_64', 'x86_64-linux-android')):
                so_dir = target / triple / 'android-release'
                so_dir.mkdir(parents=True)
                (so_dir / 'libunbound.so').write_bytes(f'ELF-{abi}'.encode())

                px_abi = physx_dir / abi
                px_abi.mkdir(parents=True)
                (px_abi / 'libunbound_physx.so').write_bytes(f'PX-{abi}'.encode())
                (px_abi / 'libc++_shared.so').write_bytes(b'CPP')

                rt_abi = dotnet_dir / abi
                rt_abi.mkdir(parents=True)
                (rt_abi / 'libcoreclr.so').write_bytes(b'CORECLR')
                (rt_abi / 'libhostfxr.so').write_bytes(b'SKIP_ME')
                (rt_abi / 'Unbound.AndroidHost.dll').write_bytes(b'HOST')
                (rt_abi / 'UnityEngine.CoreModule.dll').write_bytes(b'CORE')
                (rt_abi / 'System.Private.CoreLib.dll').write_bytes(b'BCL')
                (rt_abi / 'debug.pdb').write_bytes(b'PDB_SKIP')

            buf = io.StringIO()
            with redirect_stdout(buf):
                package.package_android_playback_engine(
                    out=out,
                    target=target,
                    version='6.0.7',
                    abis=('arm64-v8a', 'x86_64'),
                    android_dotnet_dir=dotnet_dir,
                    android_physx_dir=physx_dir,
                    dry_run=True,
                )
            plan = json.loads(buf.getvalue())
            self.assertEqual(plan['rootName'], 'unbound-player-android')
            self.assertEqual(plan['manifest']['format'], 'unbound-android-playback-v1')
            self.assertEqual(plan['manifest']['abis'], ['arm64-v8a', 'x86_64'])
            self.assertFalse((out / 'unbound-player-android.tar.gz').exists())

            def fake_run(cmd, **_kwargs):
                if len(cmd) >= 4 and str(cmd[1]).endswith('notices.py'):
                    Path(cmd[3]).write_text('notices\n', encoding='utf-8')
                return mock.Mock(returncode=0, stdout='')

            with mock.patch.object(package.subprocess, 'run', side_effect=fake_run):
                archive = package.package_android_playback_engine(
                    out=out,
                    target=target,
                    version='6.0.7',
                    abis=('arm64-v8a', 'x86_64'),
                    android_dotnet_dir=dotnet_dir,
                    android_physx_dir=physx_dir,
                )

            self.assertEqual(archive.name, 'unbound-player-android.tar.gz')
            self.assertTrue((out / 'unbound-player-android.tar.gz.sha256').is_file())
            with tarfile.open(archive, 'r:gz') as tf:
                names = set(tf.getnames())
                self.assertIn('unbound-player-android/lib/arm64-v8a/libunbound.so', names)
                self.assertIn('unbound-player-android/lib/arm64-v8a/libunbound_physx.so', names)
                self.assertIn('unbound-player-android/lib/arm64-v8a/libc++_shared.so', names)
                self.assertIn('unbound-player-android/lib/x86_64/libunbound.so', names)
                self.assertIn('unbound-player-android/dotnet/arm64-v8a/libcoreclr.so', names)
                self.assertIn('unbound-player-android/dotnet/arm64-v8a/Unbound.AndroidHost.dll', names)
                self.assertNotIn('unbound-player-android/dotnet/arm64-v8a/libhostfxr.so', names)
                self.assertNotIn('unbound-player-android/dotnet/arm64-v8a/debug.pdb', names)
                manifest = json.loads(
                    tf.extractfile('unbound-player-android/manifest.json').read().decode('utf-8')
                )
                self.assertEqual(manifest['format'], 'unbound-android-playback-v1')
                self.assertEqual(manifest['abis'], ['arm64-v8a', 'x86_64'])

    def test_ios_playback_engine_packaging_and_csproj_rewrite(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = root / 'target'
            physx_dir = root / 'ios-physx'
            managed_dir = root / 'ios-managed'
            out = root / 'dist'
            abi_marker = (
                b'UNBOUND_PLAYBACK_ABI_V1:'
                b'jobs=1;world=4;render_world=11;particle=5;particle_mesh=2;skinning=2;END'
            )

            for sdk_name, (subdir, rust_target) in package.IOS_SDK_SPECS.items():
                lib_dir = target / rust_target / 'ios-release'
                lib_dir.mkdir(parents=True)
                (lib_dir / 'libunbound_ios.a').write_bytes(f'AR-{sdk_name}\0'.encode() + abi_marker)
                px_dir = physx_dir / subdir
                px_dir.mkdir(parents=True)
                (px_dir / 'libunbound_physx.a').write_bytes(f'PX-{sdk_name}'.encode())

            managed_dir.mkdir(parents=True)
            (managed_dir / 'UnityEngine.CoreModule.dll').write_bytes(b'CORE\0' + abi_marker)
            (managed_dir / 'UnityEngine.PhysicsModule.dll').write_bytes(b'PHYS')

            def fake_run(cmd, **_kwargs):
                if len(cmd) >= 4 and str(cmd[1]).endswith('notices.py'):
                    Path(cmd[3]).write_text('notices\n', encoding='utf-8')
                return mock.Mock(returncode=0, stdout='')

            with mock.patch.object(package.subprocess, 'run', side_effect=fake_run):
                archive = package.package_ios_playback_engine(
                    out=out,
                    target=target,
                    version='6.0.7',
                    sdks=('iphoneos', 'iphonesimulator'),
                    ios_physx_dir=physx_dir,
                    ios_managed_dir=managed_dir,
                )

            self.assertEqual(archive.name, 'unbound-player-ios.tar.gz')
            self.assertTrue((out / 'unbound-player-ios.tar.gz.sha256').is_file())
            with tarfile.open(archive, 'r:gz') as tf:
                names = set(tf.getnames())
                self.assertIn('unbound-player-ios/device/libunbound_ios.a', names)
                self.assertIn('unbound-player-ios/device/libunbound_physx.a', names)
                self.assertIn('unbound-player-ios/simulator/libunbound_ios.a', names)
                self.assertIn('unbound-player-ios/simulator/libunbound_physx.a', names)
                self.assertIn('unbound-player-ios/managed/UnityEngine.CoreModule.dll', names)
                self.assertIn('unbound-player-ios/managed/UnityEngine.PhysicsModule.dll', names)
                self.assertIn('unbound-player-ios/managed/Directory.Build.props', names)
                self.assertIn('unbound-player-ios/managed/TrimRoots.xml', names)
                self.assertIn('unbound-player-ios/managed/BinaryFormatterRd.xml', names)
                self.assertIn('unbound-player-ios/managed/Unbound.IosHost/Unbound.IosHost.csproj', names)
                self.assertIn('unbound-player-ios/managed/Unbound.IosHost/StandaloneHost/PackedShaderRegistry.cs', names)
                self.assertIn('unbound-player-ios/managed/Unbound.IosHost/StandaloneHost/StandaloneHostRuntime.cs', names)
                csproj = tf.extractfile(
                    'unbound-player-ios/managed/Unbound.IosHost/Unbound.IosHost.csproj'
                ).read().decode('utf-8')
                self.assertNotIn('ProjectReference', csproj)
                self.assertIn('<HintPath>../UnityEngine.CoreModule.dll</HintPath>', csproj)
                manifest = json.loads(
                    tf.extractfile('unbound-player-ios/manifest.json').read().decode('utf-8')
                )
                self.assertEqual(manifest['format'], 'unbound-ios-playback-v1')
                self.assertEqual(manifest['sdks'], ['iphoneos', 'iphonesimulator'])

    def test_ios_playback_abi_check_passes_when_matched_and_fails_on_mismatch_or_missing_marker(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = root / 'target'
            managed_dir = root / 'ios-managed'
            out = root / 'dist'
            managed_dir.mkdir(parents=True)

            matched_marker = (
                b'UNBOUND_PLAYBACK_ABI_V1:'
                b'jobs=1;world=4;render_world=11;particle=5;particle_mesh=2;skinning=2;END'
            )
            stale_particle_marker = (
                b'UNBOUND_PLAYBACK_ABI_V1:'
                b'jobs=1;world=4;render_world=11;particle=4;particle_mesh=2;skinning=2;END'
            )

            dev_lib = target / 'aarch64-apple-ios' / 'ios-release' / 'libunbound_ios.a'
            sim_lib = target / 'aarch64-apple-ios-sim' / 'ios-release' / 'libunbound_ios.a'
            dev_lib.parent.mkdir(parents=True)
            sim_lib.parent.mkdir(parents=True)
            dev_lib.write_bytes(b'AR-DEV\0' + matched_marker)
            sim_lib.write_bytes(b'AR-SIM\0' + matched_marker)
            core_dll = managed_dir / 'UnityEngine.CoreModule.dll'
            core_dll.write_bytes(b'MZ-CORE\0' + matched_marker)

            # 1. Matching markers pass dry-run and expose parsed ABI versions.
            buf = io.StringIO()
            with redirect_stdout(buf):
                package.package_ios_playback_engine(
                    out=out,
                    target=target,
                    version='6.0.7',
                    sdks=('iphoneos', 'iphonesimulator'),
                    ios_managed_dir=managed_dir,
                    dry_run=True,
                )
            plan = json.loads(buf.getvalue())
            self.assertEqual(plan['abi']['particle'], 5)
            self.assertEqual(plan['abi']['render_world'], 11)

            # 2. Stale simulator staticlib (particle=4 vs managed particle=5) fails loudly without writing archive.
            sim_lib.write_bytes(b'AR-SIM\0' + stale_particle_marker)
            with self.assertRaises(SystemExit) as ctx:
                package.package_ios_playback_engine(
                    out=out,
                    target=target,
                    version='6.0.7',
                    sdks=('iphoneos', 'iphonesimulator'),
                    ios_managed_dir=managed_dir,
                )
            msg = str(ctx.exception)
            self.assertIn('iphonesimulator', msg)
            self.assertIn('particle: native=4 vs managed=5', msg)
            self.assertFalse((out / 'unbound-player-ios.tar.gz').exists())

            # 3. Missing marker in staticlib fails loudly.
            sim_lib.write_bytes(b'AR-SIM-WITHOUT-MARKER')
            with self.assertRaises(SystemExit) as ctx:
                package.package_ios_playback_engine(
                    out=out,
                    target=target,
                    version='6.0.7',
                    sdks=('iphonesimulator',),
                    ios_managed_dir=managed_dir,
                    dry_run=True,
                )
            self.assertIn('missing a UNBOUND_PLAYBACK_ABI_V1 marker', str(ctx.exception))

            # 4. Missing marker in UnityEngine.CoreModule.dll fails loudly.
            sim_lib.write_bytes(b'AR-SIM\0' + matched_marker)
            core_dll.write_bytes(b'MZ-CORE-WITHOUT-MARKER')
            with self.assertRaises(SystemExit) as ctx:
                package.package_ios_playback_engine(
                    out=out,
                    target=target,
                    version='6.0.7',
                    sdks=('iphonesimulator',),
                    ios_managed_dir=managed_dir,
                    dry_run=True,
                )
            self.assertIn('UnityEngine.CoreModule.dll', str(ctx.exception))
            self.assertIn('missing a UNBOUND_PLAYBACK_ABI_V1 marker', str(ctx.exception))

            # 5. Conflicting duplicate markers in one archive fail loudly.
            core_dll.write_bytes(b'MZ-CORE\0' + matched_marker)
            sim_lib.write_bytes(b'SLICE1' + matched_marker + b'SLICE2' + stale_particle_marker)
            with self.assertRaises(ValueError) as vctx:
                package.read_playback_abi_marker(sim_lib)
            self.assertIn('conflicting UNBOUND_PLAYBACK_ABI_V1 markers', str(vctx.exception))

    def test_stage_managed_dir_skips_pdb_prunes_foreign_runtimes_and_strips_native_libs(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            src = root / 'managed-src'
            src.mkdir()
            (src / 'UnityEngine.CoreModule.dll').write_bytes(b'CORE')
            (src / 'UnityEngine.CoreModule.pdb').write_bytes(b'PDB_BLOAT')
            (src / 'Unbound.PlayerHost.dbg').write_bytes(b'DBG_BLOAT')
            (src / 'Mono.Cecil.Pdb.dll').write_bytes(b'CECIL_PDB_DLL')
            (src / 'libunbound_physx.so').write_bytes(b'ELF_PHYSX')
            (src / 'libunbound_physx.dylib').write_bytes(b'MACHO_PHYSX')
            for rid, fname in (
                ('win', 'System.Diagnostics.EventLog.dll'),
                ('win-x64', 'win_native.dll'),
                ('osx', 'osx_managed.dll'),
                ('osx-arm64', 'osx_native.dylib'),
                ('linux-x64', 'linux_native.so'),
                ('unix', 'unix_managed.dll'),
            ):
                d = src / 'runtimes' / rid / 'lib' / 'net10.0'
                d.mkdir(parents=True)
                (d / fname).write_bytes(b'RT')
                (d / 'nested.pdb').write_bytes(b'NESTED_PDB')

            # 1. Linux staging on Linux host: drops .pdb/.dbg and win/osx runtimes, keeps
            #    Mono.Cecil.Pdb.dll + linux/unix runtimes, strips libunbound_physx.so.
            lin_dest = root / 'staged-linux'
            calls = []

            def record_run(cmd, **kwargs):
                calls.append(([str(c) for c in cmd], kwargs.get('check')))
                return mock.Mock(returncode=0, stdout='')

            with mock.patch.object(package.host, 'system', return_value='Linux'), \
                    mock.patch.object(package.subprocess, 'run', side_effect=record_run):
                package.stage_managed_dir(src, lin_dest, 'linux-x86_64')

            self.assertTrue((lin_dest / 'UnityEngine.CoreModule.dll').is_file())
            self.assertTrue((lin_dest / 'Mono.Cecil.Pdb.dll').is_file())
            self.assertFalse((lin_dest / 'UnityEngine.CoreModule.pdb').exists())
            self.assertFalse((lin_dest / 'Unbound.PlayerHost.dbg').exists())
            self.assertFalse((lin_dest / 'runtimes' / 'win').exists())
            self.assertFalse((lin_dest / 'runtimes' / 'win-x64').exists())
            self.assertFalse((lin_dest / 'runtimes' / 'osx').exists())
            self.assertFalse((lin_dest / 'runtimes' / 'osx-arm64').exists())
            self.assertTrue((lin_dest / 'runtimes' / 'linux-x64' / 'lib' / 'net10.0' / 'linux_native.so').is_file())
            self.assertTrue((lin_dest / 'runtimes' / 'unix' / 'lib' / 'net10.0' / 'unix_managed.dll').is_file())
            self.assertFalse((lin_dest / 'runtimes' / 'unix' / 'lib' / 'net10.0' / 'nested.pdb').exists())
            self.assertEqual(
                calls,
                [(['strip', '--strip-unneeded', str(lin_dest / 'libunbound_physx.so')], True)],
            )

            # Control: executable stripping on Linux uses --strip-debug (retains function names for panics).
            calls.clear()
            exe_path = root / 'unbound-player'
            with mock.patch.object(package.host, 'system', return_value='Linux'), \
                    mock.patch.object(package.subprocess, 'run', side_effect=record_run):
                package._strip_binary_for_host(exe_path, 'linux-x86_64', shared=False)
            self.assertEqual(
                calls,
                [(['strip', '--strip-debug', str(exe_path)], True)],
            )

            # 2. Windows staging on Linux host: keeps win/win-x64, drops unix/linux/osx, no strip.
            win_dest = root / 'staged-win'
            calls.clear()
            with mock.patch.object(package.host, 'system', return_value='Linux'), \
                    mock.patch.object(package.subprocess, 'run', side_effect=record_run):
                package.stage_managed_dir(src, win_dest, 'windows-x86_64')

            self.assertTrue((win_dest / 'runtimes' / 'win' / 'lib' / 'net10.0' / 'System.Diagnostics.EventLog.dll').is_file())
            self.assertTrue((win_dest / 'runtimes' / 'win-x64' / 'lib' / 'net10.0' / 'win_native.dll').is_file())
            self.assertFalse((win_dest / 'runtimes' / 'linux-x64').exists())
            self.assertFalse((win_dest / 'runtimes' / 'unix').exists())
            self.assertFalse((win_dest / 'runtimes' / 'osx').exists())
            self.assertEqual(calls, [])

            # 3. Empty runtimes/ directory is removed when only foreign RIDs existed.
            win_only_src = root / 'managed-win-only'
            (win_only_src / 'runtimes' / 'win' / 'lib' / 'net10.0').mkdir(parents=True)
            (win_only_src / 'runtimes' / 'win' / 'lib' / 'net10.0' / 'EventLog.dll').write_bytes(b'W')
            lin_clean_dest = root / 'staged-lin-clean'
            with mock.patch.object(package.host, 'system', return_value='Linux'), \
                    mock.patch.object(package.subprocess, 'run', side_effect=record_run):
                package.stage_managed_dir(win_only_src, lin_clean_dest, 'linux-x86_64')
            self.assertFalse((lin_clean_dest / 'runtimes').exists())

            # 4. macOS staging on Darwin host: strips and ad-hoc re-signs libunbound_physx.dylib.
            mac_dest = root / 'staged-macos'
            calls.clear()
            with mock.patch.object(package.host, 'system', return_value='Darwin'), \
                    mock.patch.object(package.subprocess, 'run', side_effect=record_run):
                package.stage_managed_dir(src, mac_dest, 'macos-arm64')

            self.assertTrue((mac_dest / 'runtimes' / 'osx-arm64' / 'lib' / 'net10.0' / 'osx_native.dylib').is_file())
            self.assertTrue((mac_dest / 'runtimes' / 'unix' / 'lib' / 'net10.0' / 'unix_managed.dll').is_file())
            self.assertFalse((mac_dest / 'runtimes' / 'win').exists())
            self.assertFalse((mac_dest / 'runtimes' / 'linux-x64').exists())
            dylib_str = str(mac_dest / 'libunbound_physx.dylib')
            self.assertEqual(
                calls,
                [
                    (['strip', '-S', dylib_str], True),
                    (['codesign', '--force', '--sign', '-', dylib_str], True),
                    (['codesign', '--verify', '--strict', dylib_str], True),
                ],
            )

    def test_playback_engine_excludes_pdb_and_normalizes_unix_bin_permissions(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = _make_fake_target(root, 'linux-x86_64')
            dotnet = _make_fake_dotnet(root, 'linux-x86_64', '10.0.12')
            # Give source player binary group-writable 0o775 (on POSIX) and add stray .pdb + win runtime.
            if os.name == 'posix':
                (target / 'release' / 'unbound-player').chmod(0o775)
            (target / 'managed' / 'UnityEngine.CoreModule.pdb').write_bytes(b'STR_PDB')
            (target / 'managed' / 'runtimes' / 'win' / 'lib' / 'net10.0').mkdir(parents=True)
            (target / 'managed' / 'runtimes' / 'win' / 'lib' / 'net10.0' / 'EventLog.dll').write_bytes(b'WIN')
            (dotnet / 'shared' / 'Microsoft.NETCore.App' / '10.0.12' / 'System.Private.CoreLib.pdb').write_bytes(b'DOTNET_PDB')
            out = root / 'dist'

            def fake_run(cmd, **_kwargs):
                if len(cmd) >= 4 and str(cmd[1]).endswith('notices.py'):
                    Path(cmd[3]).write_text('notices\n', encoding='utf-8')
                return mock.Mock(returncode=0, stdout='')

            with mock.patch.object(package.host, 'system', return_value='Linux'), \
                    mock.patch.object(package.subprocess, 'run', side_effect=fake_run):
                archive = package.package_playback_engine(
                    platform_name='linux-x86_64',
                    out=out,
                    target=target,
                    version='6.0.7',
                    dotnet_root_override=dotnet,
                )

            with tarfile.open(archive, 'r:gz') as tf:
                names = set(tf.getnames())
                self.assertFalse(any(n.lower().endswith(('.pdb', '.dbg')) for n in names), names)
                self.assertFalse(any('/runtimes/win' in n for n in names), names)
                if os.name == 'posix':
                    player_member = tf.getmember('unbound-player-linux-x86_64/bin/unbound-player')
                    self.assertEqual(player_member.mode & 0o777, 0o755)


if __name__ == '__main__':
    unittest.main()

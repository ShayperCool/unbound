"""Independent and bundled Hub archives and the POSIX installer."""

import hashlib
import io
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from contextlib import redirect_stdout
from unittest import mock
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import package


class HubPackagingTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.out = self.root / 'dist'
        self.target = self.root / 'target'
        (self.target / 'release').mkdir(parents=True)
        self.version = package.hub_version()
        self.enter(redirect_stdout(io.StringIO()))
        self.enter(mock.patch.object(package, '_strip_binary_for_host'))
        self.enter(mock.patch.object(package.host, 'system', return_value='Linux'))

    def enter(self, context):
        context.__enter__()
        self.addCleanup(context.__exit__, None, None, None)

    def run_tools(self, cmd, **kwargs):
        if str(cmd[1]).endswith('notices.py'):
            Path(cmd[3]).write_text('hub' if '--hub' in cmd else 'engine')
            return
        self.assertEqual(cmd[1], '--version')
        return mock.Mock(stdout=Path(cmd[0]).read_text())

    def hub(self, platform):
        binary = self.target / 'release' / package.hub_filename(platform)
        binary.write_text(f'unbound-hub {self.version}\n')
        return package.package_hub(platform, self.out, self.target)

    def members(self, archive):
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        self.assertEqual(Path(f'{archive}.sha256').read_text(), f'{digest}  {archive.name}\n')
        if archive.suffix == '.zip':
            with zipfile.ZipFile(archive) as z:
                return {n: z.read(n) for n in z.namelist() if not n.endswith('/')}
        with tarfile.open(archive) as t:
            return {m.name: t.extractfile(m).read() for m in t if m.isfile()}

    def test_standalone_and_bundled(self):
        for platform in package.PLATFORM_DOTNET_RIDS:
            with self.subTest(platform=platform), mock.patch.object(
                    package.subprocess, 'run', self.run_tools):
                hub = self.hub(platform)
                name = package.hub_filename(platform)
                files = self.members(hub)
                self.assertEqual(set(files), {f'unbound-hub/bin/{name}', 'unbound-hub/VERSION',
                                              'unbound-hub/LICENSE', 'unbound-hub/THIRD_PARTY_NOTICES.md'})
                self.assertEqual(files['unbound-hub/THIRD_PARTY_NOTICES.md'], b'hub')
                # Engine assembly must use the verified archive even on a host with no Hub build.
                (self.target / 'release' / name).unlink()
                engine = self.target / 'release' / package.binary_filename(platform)
                engine.write_text('unbound ' + package.workspace_version())
                managed = self.target / 'managed'
                managed.mkdir(exist_ok=True)
                for required in package.REQUIRED_MANAGED_FILES:
                    (managed / required).touch()
                (managed / ('unbound_physx.dll' if platform.startswith('windows')
                            else 'libunbound_physx.so')).touch()
                with mock.patch.object(sys, 'argv', ['package.py', '--out', str(self.out),
                        '--platform', platform, '--target-dir', str(self.target), '--hub-archive', str(hub)]):
                    package.main()
                result = self.members(self.out / package.archive_filename(platform))
                self.assertEqual(result[f'unbound/bin/{name}'], files[f'unbound-hub/bin/{name}'])
                self.assertEqual(result['unbound/HUB_THIRD_PARTY_NOTICES.md'], b'hub')
                self.assertEqual(result['unbound/THIRD_PARTY_NOTICES.md'], b'engine')

    def test_wrong_tag_or_binary_prevents_release(self):
        for args in [['--hub', '--tag', 'v' + package.workspace_version()],
                     ['--tag', 'hub-v' + self.version]]:
            with self.assertRaisesRegex(SystemExit, 'expected tag'), mock.patch.object(
                    sys, 'argv', ['package.py', '--platform', 'linux-x86_64',
                                  '--out', str(self.out), *args]):
                package.main()
        with mock.patch.object(package.subprocess, 'run', return_value=mock.Mock(stdout='unbound 6.0.6')):
            with self.assertRaisesRegex(SystemExit, 'expected unbound-hub'):
                self.hub('linux-x86_64')
        self.assertFalse(list(self.out.glob('*.tar.gz')))

    @unittest.skipUnless(sys.platform.startswith('linux') and shutil.which('curl'),
                         'installer fixture uses Linux and curl file URLs')
    def test_install_conflict_upgrade_and_legacy_rollback(self):
        stage = self.root / 'unbound'
        (stage / 'bin').mkdir(parents=True)
        (stage / 'VERSION').write_text('6.0.6')
        for name in ('unbound', 'unbound-hub'):
            binary = stage / 'bin' / name
            binary.write_text(f'#!/bin/sh\necho {name}\n')
            binary.chmod(0o755)
        self.out.mkdir()
        commands = self.root / 'commands'
        commands.mkdir()
        hub = commands / 'unbound-hub'
        hub.write_text('user file')
        dest = self.root / 'install path'

        def install(success=True):
            package._write_archive(stage, self.out / package.archive_filename('linux-x86_64'),
                                   'linux-x86_64')
            result = subprocess.run(['sh', package.ROOT / 'install.sh'], capture_output=True,
                                    env={**os.environ, 'UNBOUND_DOWNLOAD_URL': self.out.as_uri(),
                                         'UNBOUND_BIN_DIR': str(commands), 'UNBOUND_INSTALL_DIR': str(dest)})
            self.assertEqual(result.returncode == 0, success, result.stderr)

        install(False)
        self.assertEqual(hub.read_text(), 'user file')
        self.assertFalse(dest.exists())
        hub.unlink()
        install()
        install()
        self.assertEqual(subprocess.check_output([hub]).strip(), b'unbound-hub')
        (stage / 'bin/unbound-hub').unlink()
        install()
        self.assertFalse(hub.is_symlink())
        self.assertEqual(subprocess.check_output([commands / 'unbound']).strip(), b'unbound')


if __name__ == '__main__':
    unittest.main()

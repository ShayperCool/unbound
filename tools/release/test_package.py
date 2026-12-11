#!/usr/bin/env python3
"""Tests for tools/release/package.py Windows and Unix packaging helpers."""
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest import mock

import package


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


if __name__ == '__main__':
    unittest.main()

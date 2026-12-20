"""Exercise promotion from GitHub release receipts with local artifacts and Git."""

import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import catalog
import release_index as registry


class CatalogTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.dist = root / 'dist'
        self.dist.mkdir()
        # Exercise the real branch creation and update without touching the user's remote.
        previous = Path.cwd()
        self.addCleanup(os.chdir, previous)
        os.chdir(root)
        registry.git('init', '-q', '-b', 'main')
        registry.git('init', '-q', '--bare', '-b', 'catalog', 'remote')
        registry.git('remote', 'add', 'origin', str(root / 'remote'))

    def archive(self, version, product):
        for platform in catalog.package.PLATFORM_DOTNET_RIDS:
            name = catalog.archive_name(product, version, platform)
            contents = f'{name} {version}'.encode()
            (self.dist / name).write_bytes(contents)
            sha = hashlib.sha256(contents).hexdigest()
            (self.dist / f'{name}.sha256').write_text(f'{sha}  {name}\n')

    def read_asset(self, url, destination=None):
        with (self.dist / url.split('/')[-1]).open('rb') as stream:
            return registry.check_artifact(stream, destination)

    def promote(self, tag):
        parent, previous = registry.previous_index()
        doc = registry.encode(catalog.receipt(tag, self.dist))
        with patch.object(registry, 'fetch', self.read_asset):
            result = catalog.promote(tag, registry.decode(doc), previous or catalog.empty())
        registry.publish(result, parent, tag)
        return registry.previous_index()

    def test_publish_and_reuse(self):
        self.archive('1.0.0', 'hub')
        self.archive('6.0.6', 'engines')
        first, old = self.promote('v6.0.6')
        self.assertEqual(len(old['engines']), 3)
        self.assertEqual(len(old['hub']), 3)
        self.archive('6.0.7', 'engines')
        _, next_index = self.promote('v6.0.7')
        self.assertEqual(len(next_index['engines']), 6)
        self.assertEqual(next_index['hub'], old['hub'])
        for f in self.dist.glob('unbound-hub-*'):
            f.unlink()
        self.archive('1.0.1', 'hub')
        _, new = self.promote('hub-v1.0.1')
        self.assertEqual(new['engines'], next_index['engines'])
        self.assertEqual(len(new['hub']), 6)
        target = self.dist / 'download'
        with patch.object(registry, 'fetch', self.read_asset):
            self.assertTrue(catalog.reuse_hub('linux-x86_64', target))
        file = 'unbound-hub-1.0.1-linux-x86_64.tar.gz'
        self.assertEqual((self.dist / file).read_bytes(), (target / file).read_bytes())
        with self.assertRaises(subprocess.CalledProcessError):
            registry.publish(old, first, 'v6.0.6')
        self.assertEqual(registry.previous_index()[1], new)

    def test_reuse_only_from_the_tagged_repository(self):
        index = catalog.empty()
        with patch.object(registry, 'previous_index', return_value=('head', index)), \
                patch.object(registry, 'fetch') as fetch:
            self.assertFalse(catalog.reuse_hub('linux-x86_64', self.dist))
            self.archive('1.0.0', 'hub')
            index.update(catalog.receipt('hub-v1.0.0', self.dist))
            info = index['hub'][0]['artifact']
            url = info['url']
            for bad in ['file:///tmp/bad', url.replace('ShayperCool', 'other'),
                        url.replace('hub-v1.0.0', 'v1.0.0')]:
                info['url'] = bad
                with self.assertRaises(ValueError):
                    catalog.reuse_hub('linux-x86_64', self.dist)
            fetch.assert_not_called()

    def test_reject_tampering_incomplete_or_stale_releases(self):
        self.archive('1.0.0', 'hub')
        _, index = self.promote('hub-v1.0.0')
        with self.assertRaisesRegex(ValueError, 'Unsupported'):
            registry.decode(b'{"schema":99}')
        with self.assertRaisesRegex(ValueError, 'version'):
            catalog.promote('hub-v2.0.0', index, catalog.empty())
        with self.assertRaisesRegex(ValueError, 'Incomplete'):
            catalog.promote('hub-v1.0.0', catalog.empty(), index)
        with self.assertRaisesRegex(ValueError, 'version'):
            catalog.receipt('hub-v2.0.0', self.dist)
        release = catalog.receipt('hub-v1.0.0', self.dist)
        file = self.dist / 'unbound-hub-1.0.0-linux-x86_64.tar.gz'
        file.write_bytes(b'changed archive')
        with self.assertRaisesRegex(ValueError, 'Checksum'):
            catalog.receipt('hub-v1.0.0', self.dist)
        with patch.object(registry, 'fetch', self.read_asset):
            with self.assertRaisesRegex(ValueError, 'receipt'):
                catalog.promote('hub-v1.0.0', release, index)
        (file.parent / f'{file.name}.sha256').write_text(
            f'{hashlib.sha256(file.read_bytes()).hexdigest()}  {file.name}\n')
        with self.assertRaisesRegex(ValueError, 'Cannot replace'):
            self.promote('hub-v1.0.0')
        self.assertEqual(registry.previous_index()[1], index)

    def module_archive(self, version, modules=None):
        for mod in (modules or catalog.package.ALL_PLAYBACK_MODULES):
            name = catalog.package.playback_archive_filename(mod)
            contents = f'{name} {version}'.encode()
            (self.dist / name).write_bytes(contents)
            sha = hashlib.sha256(contents).hexdigest()
            (self.dist / f'{name}.sha256').write_text(f'{sha}  {name}\n')

    def test_modules_receipt_promote_and_hub_tag_preserves_modules(self):
        self.archive('1.0.0', 'hub')
        self.archive('6.0.7', 'engines')
        self.module_archive('6.0.7')
        _, index = self.promote('v6.0.7')
        self.assertEqual(len(index['modules']), 5)
        self.assertEqual(
            {m['module'] for m in index['modules']},
            set(catalog.package.ALL_PLAYBACK_MODULES),
        )
        for m in index['modules']:
            self.assertEqual(m['version'], '6.0.7')
            expected_name = catalog.package.playback_archive_filename(m['module'])
            self.assertEqual(
                m['artifact']['url'],
                f'{catalog.RELEASES}/download/v6.0.7/{expected_name}',
            )

        # Hub-only tag must leave existing modules completely untouched.
        for f in self.dist.glob('unbound-hub-*'):
            f.unlink()
        for f in self.dist.glob('unbound-player-*'):
            f.unlink()
        self.archive('1.0.1', 'hub')
        _, after_hub = self.promote('hub-v1.0.1')
        self.assertEqual(after_hub['modules'], index['modules'])

    def test_modules_reject_duplicates_tampering_wrong_url_and_replacement(self):
        self.archive('1.0.0', 'hub')
        self.archive('6.0.7', 'engines')
        self.module_archive('6.0.7', ('android', 'ios'))
        release = catalog.receipt('v6.0.7', self.dist)

        # Duplicate (version, module) in a receipt is rejected.
        dup = dict(release, modules=list(release['modules']) + [release['modules'][0]])
        with patch.object(registry, 'fetch', self.read_asset):
            with self.assertRaisesRegex(ValueError, 'Duplicate'):
                catalog.promote('v6.0.7', dup, catalog.empty())

        # Hub tag cannot carry playback modules.
        hub_receipt = catalog.receipt('hub-v1.0.0', self.dist)
        hub_with_mod = dict(hub_receipt, modules=release['modules'])
        with patch.object(registry, 'fetch', self.read_asset):
            with self.assertRaisesRegex(ValueError, 'Hub release cannot publish'):
                catalog.promote('hub-v1.0.0', hub_with_mod, catalog.empty())

        # Wrong URL/tag on module artifact is rejected.
        bad_url_mod = dict(release['modules'][0])
        bad_url_mod['artifact'] = dict(
            bad_url_mod['artifact'],
            url=bad_url_mod['artifact']['url'].replace('v6.0.7', 'v6.0.6'),
        )
        bad_url_release = dict(release, modules=[bad_url_mod])
        with patch.object(registry, 'fetch', self.read_asset):
            with self.assertRaisesRegex(ValueError, 'does not match receipt'):
                catalog.promote('v6.0.7', bad_url_release, catalog.empty())

        # Promote cleanly, then verify replacing an already-released module fails.
        _, promoted = self.promote('v6.0.7')
        android_file = self.dist / 'unbound-player-android.tar.gz'
        android_file.write_bytes(b'tampered android archive')
        (self.dist / f'{android_file.name}.sha256').write_text(
            f'{hashlib.sha256(android_file.read_bytes()).hexdigest()}  {android_file.name}\n'
        )
        with self.assertRaisesRegex(ValueError, 'Cannot replace released module'):
            self.promote('v6.0.7')
        self.assertEqual(registry.previous_index()[1], promoted)


if __name__ == '__main__':
    unittest.main()

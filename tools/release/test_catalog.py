"""Exercise promotion from signed GitHub release receipts with local artifacts and Git."""

import base64
import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

sys.path.insert(0, str(Path(__file__).resolve().parent))
import catalog
import signed_index as signed


class CatalogTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.dist = root / 'dist'
        self.dist.mkdir()
        self.seed = os.urandom(32)
        self.key = Ed25519PrivateKey.from_private_bytes(self.seed).public_key()
        env = patch.dict(os.environ, CATALOG_SIGNING_KEY=base64.b64encode(self.seed).decode())
        env.start()
        self.addCleanup(env.stop)
        # Exercise the real branch creation and update without touching the user's remote.
        previous = Path.cwd()
        self.addCleanup(os.chdir, previous)
        os.chdir(root)
        signed.git('init', '-q', '-b', 'main')
        signed.git('init', '-q', '--bare', '-b', 'catalog', 'remote')
        signed.git('remote', 'add', 'origin', str(root / 'remote'))

    def archive(self, version, product):
        for platform in catalog.package.PLATFORM_DOTNET_RIDS:
            name = catalog.archive_name(product, version, platform)
            contents = f'{name} {version}'.encode()
            (self.dist / name).write_bytes(contents)
            sha = hashlib.sha256(contents).hexdigest()
            (self.dist / f'{name}.sha256').write_text(f'{sha}  {name}\n')

    def read_asset(self, url, destination=None):
        with (self.dist / url.split('/')[-1]).open('rb') as stream:
            return signed.check_artifact(stream, destination)

    def promote(self, tag):
        parent, previous = signed.previous_index(self.key)
        doc = signed.sign(catalog.receipt(tag, self.dist), self.key)
        with patch.object(signed, 'fetch', self.read_asset):
            result = catalog.promote(tag, signed.verify(doc, self.key), previous or catalog.empty())
        signed.publish(signed.sign(result, self.key), parent, tag)
        return signed.previous_index(self.key)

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
        with patch.object(signed, 'fetch', self.read_asset):
            self.assertTrue(catalog.reuse_hub('linux-x86_64', target, self.key))
        file = 'unbound-hub-1.0.1-linux-x86_64.tar.gz'
        self.assertEqual((self.dist / file).read_bytes(), (target / file).read_bytes())
        with self.assertRaises(subprocess.CalledProcessError):
            signed.publish(signed.sign(old, self.key), first, 'v6.0.6')
        self.assertEqual(signed.previous_index(self.key)[1], new)

    def test_reject_tampering_incomplete_or_stale_releases(self):
        self.archive('1.0.0', 'hub')
        _, index = self.promote('hub-v1.0.0')
        with self.assertRaises(InvalidSignature):
            signed.previous_index(Ed25519PrivateKey.generate().public_key())
        with self.assertRaises(InvalidSignature):
            signed.sign(index, Ed25519PrivateKey.generate().public_key())
        with self.assertRaisesRegex(ValueError, 'Incomplete'):
            catalog.promote('hub-v1.0.0', catalog.empty(), index)
        with self.assertRaisesRegex(ValueError, 'version'):
            catalog.receipt('hub-v2.0.0', self.dist)
        release = catalog.receipt('hub-v1.0.0', self.dist)
        file = self.dist / 'unbound-hub-1.0.0-linux-x86_64.tar.gz'
        file.write_bytes(b'changed archive')
        with self.assertRaisesRegex(ValueError, 'Checksum'):
            catalog.receipt('hub-v1.0.0', self.dist)
        with patch.object(signed, 'fetch', self.read_asset):
            with self.assertRaisesRegex(ValueError, 'signed receipt'):
                catalog.promote('hub-v1.0.0', release, index)
        (file.parent / f'{file.name}.sha256').write_text(
            f'{hashlib.sha256(file.read_bytes()).hexdigest()}  {file.name}\n')
        with self.assertRaisesRegex(ValueError, 'Cannot replace'):
            self.promote('hub-v1.0.0')
        self.assertEqual(signed.previous_index(self.key)[1], index)


if __name__ == '__main__':
    unittest.main()

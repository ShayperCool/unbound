"""Sign and verify static release indexes with an Ed25519 key pair."""

import base64
import hashlib
import json
import os
import subprocess
import urllib.request

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey, Ed25519PublicKey


def public_key(name):
    return Ed25519PublicKey.from_public_bytes(base64.b64decode(os.environ[name], validate=True))


def verify(envelope, key):
    doc = json.loads(envelope)
    payload = base64.b64decode(doc['payload'], validate=True)
    key.verify(base64.b64decode(doc['signature'], validate=True), payload)
    index = json.loads(payload)
    if index['schema'] != 1:
        raise ValueError('Unsupported release catalog format')
    return index


def sign(index, key):
    secret = base64.b64decode(os.environ['CATALOG_SIGNING_KEY'], validate=True)
    private = Ed25519PrivateKey.from_private_bytes(secret)
    payload = json.dumps(index, sort_keys=True, separators=(',', ':')).encode()
    signature = private.sign(payload)
    key.verify(signature, payload)  # Refuse a signing key the installed Hub would reject.
    return json.dumps({
        'payload': base64.b64encode(payload).decode(),
        'signature': base64.b64encode(signature).decode(),
    }).encode() + b'\n'


def check_artifact(stream, destination=None):
    digest = hashlib.sha256()
    size = 0
    for block in iter(lambda: stream.read(1024 * 1024), b''):
        if destination:
            destination.write(block)
        digest.update(block)
        size += len(block)
    if not size:
        raise ValueError('Empty release archive')
    return dict(size=size, sha256=digest.hexdigest())


def fetch(url, destination=None):
    with urllib.request.urlopen(url, timeout=120) as stream:
        return check_artifact(stream, destination)


def git(*args, data=None):
    return subprocess.check_output(['git', *args], input=data).strip().decode()


def previous_index(key):
    """Distinguish first publication from an unreadable or invalid previous index."""
    ref = 'refs/heads/catalog'
    if not git('ls-remote', '--heads', 'origin', ref):
        return None, None
    git('fetch', '--no-tags', 'origin', ref)
    parent = git('rev-parse', 'FETCH_HEAD')
    return parent, verify(git('show', f'{parent}:index.json'), key)


def publish(envelope, parent, tag):
    """Update the catalog branch without checking out unrelated source files."""
    blob = git('hash-object', '-w', '--stdin', data=envelope)
    tree = git('mktree', data=f'100644 blob {blob}\tindex.json\n'.encode())
    args = ['-p', parent] if parent else []
    commit = git('-c', 'user.name=github-actions[bot]', '-c',
                 'user.email=41898282+github-actions[bot]@users.noreply.github.com',
                 'commit-tree', tree, *args, '-m', f'chore(release): index {tag}')
    git('push', 'origin', f'{commit}:refs/heads/catalog')

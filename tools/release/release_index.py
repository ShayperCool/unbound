"""Manage a static GitHub release index and verify the bytes for each archive."""

import hashlib
import json
import subprocess
import urllib.request


def decode(raw):
    index = json.loads(raw)
    if index['schema'] != 1:
        raise ValueError('Unsupported release catalog format')
    return index


def encode(index):
    return json.dumps(index, indent=2, sort_keys=True).encode() + b'\n'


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


def previous_index():
    """Distinguish first publication from an unreadable or invalid previous index."""
    ref = 'refs/heads/catalog'
    if not git('ls-remote', '--heads', 'origin', ref):
        return None, None
    git('fetch', '--no-tags', 'origin', ref)
    parent = git('rev-parse', 'FETCH_HEAD')
    return parent, decode(git('show', f'{parent}:index.json'))


def publish(index, parent, tag):
    """Update the catalog branch without checking out unrelated source files."""
    blob = git('hash-object', '-w', '--stdin', data=encode(index))
    tree = git('mktree', data=f'100644 blob {blob}\tindex.json\n'.encode())
    args = ['-p', parent] if parent else []
    commit = git('-c', 'user.name=github-actions[bot]', '-c',
                 'user.email=41898282+github-actions[bot]@users.noreply.github.com',
                 'commit-tree', tree, *args, '-m', f'chore(release): index {tag}')
    git('push', 'origin', f'{commit}:refs/heads/catalog')

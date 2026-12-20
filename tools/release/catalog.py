"""Create a signed release receipt and promote only publicly verified archives."""

import argparse
from pathlib import Path
import re
import urllib.request

import package
import signed_index as signed

RELEASES = 'https://github.com/ShayperCool/unbound/releases'
VERSION = r'(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)'
RECEIPT = 'release-index.json'


def empty():
    return dict(schema=1, engines=[], hub=[])


def stable_tag(tag):
    if not re.fullmatch(f'(?:hub-)?v{VERSION}', tag):
        raise ValueError(f'Expected a stable vX.Y.Z or hub-vX.Y.Z tag, received {tag!r}')
    return tag


def archive_name(product, version, platform):
    if product == 'hub':
        return package.hub_archive_filename(platform, version)
    return package.archive_filename(platform)


def receipt(tag, dist):
    """Reference all three platforms, using the Hub version on the archive."""
    stable_tag(tag)
    result = empty()
    products = ['hub'] if tag.startswith('hub-') else ['engines', 'hub']
    versions = {m[1] for p in dist.glob('unbound-hub-*')
                if (m := re.match(rf'unbound-hub-({VERSION})-', p.name))}
    if len(versions) != 1:
        raise ValueError('Expected exactly one Hub version for all platforms')
    hub_version = versions.pop()
    if products == ['hub'] and tag != f'hub-v{hub_version}':
        raise ValueError('Hub version does not match the release tag')
    for product in products:
        version = hub_version if product == 'hub' else tag[1:]
        for platform in package.PLATFORM_DOTNET_RIDS:
            name = archive_name(product, version, platform)
            with (dist / name).open('rb') as source:
                artifact = signed.check_artifact(source)
            if (dist / f'{name}.sha256').read_text().split() != [artifact['sha256'], name]:
                raise ValueError(f'Checksum mismatch for {name}')
            artifact['url'] = f'{RELEASES}/download/{tag}/{name}'
            result[product].append(dict(version=version, platform=platform,
                                        protocol=1, artifact=artifact))
    return result


def reuse_hub(platform, dist, key):
    _, index = signed.previous_index(key)
    if index is None:
        return False  # The first engine release can bootstrap its own Hub.
    available = [r for r in index['hub'] if r['platform'] == platform and r['protocol'] == 1]
    current = max(available, key=lambda x: tuple(map(int, x['version'].split('.'))))
    name = archive_name('hub', current['version'], platform)
    info = current['artifact']
    path = dist / name
    dist.mkdir(parents=True, exist_ok=True)
    with path.open('wb') as target:
        actual = signed.fetch(info['url'], target)
    if dict(actual, url=info['url']) != info:
        raise ValueError(f'Invalid Hub download for {platform}')
    (dist / f'{name}.sha256').write_text(f"{info['sha256']}  {name}\n")
    return True


def promote(tag, release, previous):
    """Verify availability and bytes before adding any records to the signed index."""
    expected = set(package.PLATFORM_DOTNET_RIDS)
    for product in ['hub', 'engines']:
        entries = release[product]
        platforms = set() if product == 'engines' and tag.startswith('hub-') else expected
        if {r['platform'] for r in entries} != platforms or len(entries) != len(platforms):
            raise ValueError(f'Incomplete {product} release')
        for entry in entries:
            version, platform = entry['version'], entry['platform']
            name = archive_name(product, version, platform)
            url = f'{RELEASES}/download/{tag}/{name}'
            if entry['artifact'] != dict(signed.fetch(url), url=url):
                raise ValueError(f'Published archive does not match signed receipt for {name}')
            saved = next((r for r in previous[product] if
                          r['version'] == version and r['platform'] == platform), None)
            if saved is None:
                previous[product].append(entry)
            elif saved['artifact']['sha256'] != entry['artifact']['sha256']:
                raise ValueError(f'Cannot replace released {product} {version} on {platform}')
    return previous


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=['reuse-hub', 'receipt', 'promote'])
    parser.add_argument('--tag', type=stable_tag, required=True)
    parser.add_argument('--platform', choices=list(package.PLATFORM_DOTNET_RIDS))
    parser.add_argument('--dist', type=Path, default=Path('dist'))
    args = parser.parse_args()
    key = signed.public_key('UNBOUND_CATALOG_PUBLIC_KEY')
    if args.command == 'reuse-hub':
        signed.public_key('UNBOUND_PACKAGES_PUBLIC_KEY')
        if not args.platform:
            parser.error('reuse-hub requires --platform')
        if args.tag.startswith('v'):
            reuse_hub(args.platform, args.dist, key)
    elif args.command == 'receipt':
        release = receipt(args.tag, args.dist)
        (args.dist / RECEIPT).write_bytes(signed.sign(release, key))
    else:
        url = f'{RELEASES}/download/{args.tag}/{RECEIPT}'
        with urllib.request.urlopen(url, timeout=30) as source:
            release = signed.verify(source.read(1 << 20), key)
        parent, previous = signed.previous_index(key)
        index = promote(args.tag, release, previous or empty())
        signed.publish(signed.sign(index, key), parent, args.tag)


if __name__ == '__main__':
    main()

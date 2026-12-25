#!/usr/bin/env python3
"""Counts exact compressed blocks without ignoring any differing block or layout."""
import argparse
import base64
from collections import defaultdict
import gzip
import json
import os
import subprocess
import tempfile
from pathlib import Path

BLOCKS = {
    'DXT1': (4, 8), 'DXT5': (4, 16), 'BC4': (4, 8), 'BC5': (4, 16),
    'BC6H': (4, 16), 'BC7': (4, 16), 'ETC_RGB4': (4, 8),
    'ETC2_RGB': (4, 8), 'ETC2_RGBA1': (4, 8), 'ETC2_RGBA8': (4, 16),
    'EAC_R': (4, 8), 'EAC_RG': (4, 16),
    **{f'ASTC_{n}x{n}': (n, 16) for n in (4, 5, 6, 8, 10, 12)},
    **{f'ASTC_HDR_{n}x{n}': (n, 16) for n in (4, 5, 6, 8, 10, 12)},
}

CRUNCHED = {'DXT1Crunched', 'DXT5Crunched', 'ETC_RGB4Crunched', 'ETC2_RGBA8Crunched'}
BLOCKS.update({name: (4, 8 if name in ('DXT1Crunched', 'ETC_RGB4Crunched') else 16)
               for name in CRUNCHED})


def logical_blocks(width, height, mips, footprint):
    return sum(((max(1, width >> mip) + footprint - 1) // footprint)
               * ((max(1, height >> mip) + footprint - 1) // footprint) for mip in range(mips))


def resolve_path(path):
    p = Path(path)
    if not p.exists() and p.suffix != '.gz':
        gz = Path(str(p) + '.gz')
        if gz.exists():
            return gz
    return p


def profile_from_reference(path):
    name = Path(path).name
    if name.endswith('.gz'):
        name = name[:-3]
    if name.endswith('.jsonl'):
        name = name[:-6]
    return Path(name).stem


def read(path):
    resolved = resolve_path(path)
    opener = gzip.open if resolved.suffix == '.gz' else open
    result = {}
    with opener(resolved, 'rt', encoding='utf-8') as handle:
        for line in handle:
            if not line.strip():
                continue
            row = json.loads(line)
            if row['k'] in result:
                raise ValueError(f'duplicate key {row["k"]}')
            result[row['k']] = row['v']
    return result


def transcode_archive(archive, width, height, mips):
    """Compare decoded GPU blocks when archive entropy coding differs."""
    cli = os.environ.get('UNBOUND_CLI')
    if not cli:
        raise ValueError('different Crunch archives require UNBOUND_CLI for logical-block comparison')
    cache = Path(os.environ.get('XDG_CACHE_HOME', str(Path.home()/'.cache')))/'unbound'
    cache.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='crunch-block-report-', dir=cache) as directory:
        source, output = Path(directory)/'input.crn', Path(directory)/'blocks.bin'
        source.write_bytes(archive)
        launcher = Path.home()/'.cache/compat/with-heavy-job'
        command = [str(launcher), '--kind', 'tool', cli, 'crunch-blocks', str(source), str(output)]
        result = subprocess.run(command, capture_output=True, text=True, check=True)
        info = json.loads(result.stdout)
        if (info['width'], info['height'], info['mips']) != (width, height, mips):
            raise ValueError(f'Crunch header layout differs: {info}')
        return info['format'], output.read_bytes()


def report(reference, candidate, profile="Gamma"):
    totals = defaultdict(lambda: [0, 0])
    qualities = defaultdict(lambda: [0, 0])
    runtime_modes = defaultdict(lambda: [0, 0])
    cases = {}
    for line in (Path(__file__).parent/'Assets/Editor/TextureCases.txt').read_text().splitlines():
        fields = line.split()
        if fields:
            settings = dict(item.split('=', 1) for item in fields[1:])
            overridden = ('android' in settings) if profile.startswith('Android') else (
                'format' in settings and settings.get('override') != '0')
            quality = settings.get('quality', 50)
            cases[fields[0]] = int(quality if overridden else settings.get('defaultQuality', quality))
    for key, info in reference.items():
        if not key.endswith('.info'):
            continue
        fields = info.split()
        if len(fields) < 4 or fields[3] not in BLOCKS:
            continue
        prefix = key[:-5]
        raw_key = prefix + '.raw'
        if raw_key not in reference:
            continue
        footprint, size = BLOCKS[fields[3]]
        width, height = map(int, fields[0].split('x'))
        total = logical_blocks(width, height, int(fields[2]), footprint)
        expected = base64.b64decode(reference[raw_key], validate=True)
        actual = base64.b64decode(candidate.get(raw_key, ''), validate=True)
        actual_info = candidate.get(key, '').split()
        layout = len(actual_info) >= 4 and actual_info[:4] == fields[:4]
        archive = fields[3] in CRUNCHED
        if archive:
            # Archive bytes are never counted as fixed-size GPU blocks.
            if layout and actual == expected:
                exact = total
            elif layout and actual:
                expected_format, expected_blocks = transcode_archive(expected, width, height, int(fields[2]))
                actual_format, actual_blocks = transcode_archive(actual, width, height, int(fields[2]))
                if len(expected_blocks) != total * size:
                    raise ValueError(f'{raw_key}: transcoded reference length differs')
                exact = sum(expected_blocks[i:i+size] == actual_blocks[i:i+size]
                            for i in range(0, len(expected_blocks), size)) if (
                                expected_format == actual_format and len(actual_blocks) == len(expected_blocks)) else 0
            else:
                exact = 0
        else:
            if len(expected) != total * size:
                raise ValueError(f'{raw_key}: {len(expected)} bytes for {total} blocks of {size}')
            exact = sum(expected[i:i+size] == actual[i:i+size]
                        for i in range(0, len(expected), size)) if layout and len(actual) == len(expected) else 0
        mode = prefix.rsplit('.', 1)[-1]
        group = 'imports' if prefix.startswith('tex.') else (
            'compress' if prefix.startswith('compress.') and mode in ('fast', 'high') else 'runtime')
        totals[group, fields[3]][0] += exact
        totals[group, fields[3]][1] += total
        if group == 'imports':
            quality = cases[prefix.split('.')[1]]
            qualities[fields[3], quality][0] += exact
            qualities[fields[3], quality][1] += total
        elif group == 'compress':
            runtime_modes[fields[3], mode][0] += exact
            runtime_modes[fields[3], mode][1] += total
        print(f'blocks {prefix} {fields[3]} {exact}/{total} exact'
              + (' (different archives; compared transcoded GPU blocks)' if archive and layout and actual != expected
                 else '' if layout else ' (compressed storage, dimensions, mip count or byte length differs)'))
    for (group, fmt), (exact, total) in sorted(totals.items()):
        print(f'blocks total {group} {fmt} {exact}/{total} exact, {total-exact} residual')
    for (fmt, quality), (exact, total) in sorted(qualities.items()):
        print(f'blocks quality {fmt} q{quality} {exact}/{total} exact, {total-exact} residual')
    for (fmt, mode), (exact, total) in sorted(runtime_modes.items()):
        print(f'blocks runtime-quality {fmt} {mode} {exact}/{total} exact, {total-exact} residual')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('reference', type=Path)
    parser.add_argument('candidate', type=Path)
    parser.add_argument('--profile', help='capture profile; defaults to the reference filename stem')
    args = parser.parse_args()
    report(read(args.reference), read(args.candidate), args.profile or profile_from_reference(args.reference))

#!/usr/bin/env python3
"""Compare every key and value, retaining every raw failure in the report.

Counts, seed halves and mesh indices are exact. Other values use the unchanged gravity-probe
bound: 0.0002 absolute plus 0.0002 relative. The explicitly recorded residual fields below are
reported as known differences; missing/extra keys, lengths and every other field fail the gate.
"""
import json
import re
import sys

TOLERANCE = 2e-4
PARTICLE_FIELDS = 33
RESIDUALS = []


def read(path):
    result = {}
    for line in open(path):
        row = json.loads(line)
        if row['key'] in result:
            raise ValueError('duplicate key: ' + row['key'])
        result[row['key']] = row['value']
    if result.get('complete') != [1]:
        raise ValueError('incomplete recording: ' + str(path))
    return result


def stride(key):
    # Lifetime rows hold two exact seed halves and one start lifetime per particle.
    return 3 if key.startswith('mesh/') or key.endswith('/lifetimes') else 4 if '/custom' in key else PARTICLE_FIELDS


def near(key, index, x, y):
    if index == 0 or key.startswith('burst/') or key == 'complete':
        return x == y
    field = (index - 1) % stride(key)
    if key.startswith('mesh/') or '/custom' not in key and field < 2:
        return x == y
    return abs(x - y) <= TOLERANCE + TOLERANCE * abs(x)


def residual(key, index, reference, candidate):
    if index == 0 or stride(key) != PARTICLE_FIELDS or key.startswith('burst/'):
        return None
    particle, field = divmod(index - 1, PARTICLE_FIELDS)
    return next((reason for pattern, fields, reason in RESIDUALS if field in fields and re.search(pattern, key)), None)


def main():
    a, b = map(read, sys.argv[1:3])
    keys = sorted(a.keys() | b.keys())
    known, bad = [], []
    for key in keys:
        ra, rb = a.get(key), b.get(key)
        if ra is None or rb is None or len(ra) != len(rb):
            bad.append(key)
            print(f'{key}: reference {ra}, candidate {rb}')
            continue
        failures = [i for i, (x, y) in enumerate(zip(ra, rb)) if not near(key, i, x, y)]
        if not failures:
            continue
        reasons = {i: residual(key, i, ra[i], rb[i]) for i in failures}
        if all(reasons.values()):
            known.append(key)
            print(f'{key}: known differences {reasons}: reference {ra}, candidate {rb}')
        else:
            bad.append(key)
            print(f'{key}: failing indices {failures}, residuals {reasons}: reference {ra}, candidate {rb}')
    lifetime_keys = [key for key in keys if key.startswith('birthlife/')]
    lifetime_bad = [key for key in bad if key.startswith('birthlife/')]
    lifetime_known = [key for key in known if key.startswith('birthlife/')]
    print(f'Birth lifetime: {len(lifetime_keys) - len(lifetime_bad) - len(lifetime_known)}/{len(lifetime_keys)} '
          f'strict positional records match; {len(lifetime_known)} known residual(s); '
          f'{len(lifetime_bad)} functional failure(s)')
    groups = {}
    for key in bad:
        group = '/'.join(key.split('/')[:2])
        groups[group] = groups.get(group, 0) + 1
    print(f'{len(keys) - len(known) - len(bad)}/{len(keys)} records match; '
          f'{len(known)} known difference(s); {len(bad)} differ {groups}')
    return 1 if bad else 0


if __name__ == '__main__':
    sys.exit(main())

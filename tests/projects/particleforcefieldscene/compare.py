#!/usr/bin/env python3
"""Compare every key and value of a particleforcefieldscene capture with the reference.

Values agree within 0.0002 absolute plus 0.0002 relative (the particle probes' bound).
A missing or extra key, a different length, or any differing value fails, and every failure is
printed with both raw records.
"""
import argparse
import json
import sys

TOLERANCE = 2e-4


def read(path):
    result = {}
    with open(path) as stream:
        for line in stream:
            row = json.loads(line)
            if row['key'] in result:
                raise ValueError('duplicate key: ' + row['key'])
            result[row['key']] = row['value']
    if result.get('complete') != [1]:
        raise ValueError('incomplete recording: ' + str(path))
    return result


def near(x, y):
    return abs(x - y) <= TOLERANCE + TOLERANCE * abs(x)


def compare(reference, candidate):
    """Returns (passing keys, failures) where a failure is (key, reason, reference, candidate)."""
    failures = []
    passing = 0
    for key in sorted(set(reference) | set(candidate)):
        r, c = reference.get(key), candidate.get(key)
        if r is None or c is None:
            failures.append((key, 'extra' if r is None else 'missing', r, c))
        elif len(r) != len(c):
            failures.append((key, 'length %d != %d' % (len(r), len(c)), r, c))
        else:
            bad = [i for i, (x, y) in enumerate(zip(r, c)) if not near(x, y)]
            if bad:
                failures.append((key, 'values at ' + ','.join(map(str, bad)), r, c))
            else:
                passing += 1
    return passing, failures


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('reference')
    parser.add_argument('candidate')
    args = parser.parse_args()
    reference, candidate = read(args.reference), read(args.candidate)
    passing, failures = compare(reference, candidate)
    for key, reason, r, c in failures:
        print('FAIL', key, reason)
        print('  reference', r)
        print('  candidate', c)
    total = len(set(reference) | set(candidate))
    print('%d/%d records match; %d failing' % (passing, total, len(failures)))
    return 1 if failures else 0


if __name__ == '__main__':
    sys.exit(main())

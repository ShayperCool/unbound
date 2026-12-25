#!/usr/bin/env python3
"""Compares a humanoid probe capture with the Editor's reference: every record and every leaf
value, numbers within 2e-4 (absolute or relative); a four-number list (a quaternion) also matches
its negation. Lists every missing, extra and differing value with a per-section summary (the key's
first two parts, e.g. `HumanA.handler`); exits non-zero on any difference.

    compare.py Reference/unity-6000.0.71f1.jsonl <capture>/values.jsonl [-q] [--json <summary>] [--section PREFIX]...
"""
import collections
import gzip
import json
import math
import os
import re
import sys

TOLERANCE = 2e-4


def resolve_path(path):
    if not os.path.exists(path) and not path.endswith('.gz') and os.path.exists(path + '.gz'):
        return path + '.gz'
    return path


def load(path):
    resolved = resolve_path(path)
    opener = gzip.open if resolved.endswith('.gz') else open
    with opener(resolved, 'rt', encoding='utf-8') as handle:
        rows = [json.loads(line) for line in handle if line.strip()]
    values = {row['k']: row['v'] for row in rows}
    if len(values) != len(rows) or not rows:
        sys.exit(f'{path}: empty or duplicate keys')
    return values


def number(x):
    return isinstance(x, (int, float)) and not isinstance(x, bool)


def close(a, b):
    return math.isclose(a, b, rel_tol=TOLERANCE, abs_tol=TOLERANCE)


def leaves(value, path=''):
    """(path, value) of every leaf; a four-number list stays one leaf (a quaternion)."""
    if isinstance(value, dict):
        for k in value:
            yield from leaves(value[k], f'{path}.{k}' if path else k)
    elif isinstance(value, list) and not (len(value) == 4 and all(number(x) for x in value)):
        for i, x in enumerate(value):
            yield from leaves(x, f'{path}[{i}]')
    else:
        yield path, value


def same(a, b):
    if isinstance(a, list) and isinstance(b, list) and len(a) == len(b) == 4:
        return all(close(x, y) for x, y in zip(a, b)) or all(close(x, -y) for x, y in zip(a, b))
    if number(a) and number(b):
        return close(a, b)
    return a == b


def section(key):
    return '.'.join(key.split('.')[:2])


def read_known(path):
    """Known differences (known.json): per class a reason and either the exact '<key> <field>'
    entries (`keys`) or bounds. Listed differences are printed with their class and not counted;
    an entry that matches again is printed as NOW MATCHES.

    A bounded class names the values it covers instead of listing them: `bounds` entries
    (`key` and `field` regular expressions, `within`) accept a difference of a matching value up to
    `within` (a quaternion: each component, up to its sign), and `sums` entries (`key`, the summed
    `fields`, `within`) require the sum of those fields of every matching record to stay within
    `within` of the Editor's, whether or not the values themselves differ. A covered value beyond
    its bound, and a sum beyond its bound, count as differences."""
    if not os.path.isfile(path):
        return {}, []
    known, bounded = {}, []
    with open(path) as handle:
        for name, entry in json.load(handle).items():
            for key in entry.get('keys', []):
                known[key] = name
            if 'bounds' in entry or 'sums' in entry:
                bounded.append((name, [(re.compile(b['key']), re.compile(b['field']), b['within'])
                                       for b in entry.get('bounds', [])],
                                [(re.compile(b['key']), b['fields'], b['within']) for b in entry.get('sums', [])]))
    return known, bounded


def within_bound(a, b, bound):
    """Whether two values are within `bound` of each other (a quaternion also as its negation)."""
    if isinstance(a, list) and isinstance(b, list) and len(a) == len(b) == 4:
        return (all(abs(x - y) <= bound for x, y in zip(a, b))
                or all(abs(x + y) <= bound for x, y in zip(a, b)))
    return number(a) and number(b) and abs(a - b) <= bound


def bounded_class(bounded, key, field, a, b):
    """The bounded class covering a differing value, and whether the difference is within its bound."""
    for name, bounds, _ in bounded:
        for key_pattern, field_pattern, bound in bounds:
            if key_pattern.search(key) and field_pattern.search(field):
                return name, within_bound(a, b, bound)
    return None, False


def main():
    argv = sys.argv[1:]
    quiet = '-q' in argv
    summary = argv[argv.index('--json') + 1] if '--json' in argv else None
    sections = [argv[i + 1] for i, a in enumerate(argv) if a == '--section']
    args = [a for i, a in enumerate(argv) if not a.startswith('-') and (i == 0 or argv[i - 1] not in ('--json', '--section', '--known'))]
    reference, actual = load(args[0]), load(args[1])
    known_path = argv[argv.index('--known') + 1] if '--known' in argv else os.path.join(os.path.dirname(os.path.abspath(__file__)), 'known.json')
    known, bounded = read_known(known_path)
    keys = sorted(reference.keys() | actual.keys())
    if sections:
        keys = [k for k in keys if any(k.startswith(s) for s in sections)]
    stats = collections.OrderedDict()
    lines = []
    bounded_listed = []
    for key in keys:
        s = stats.setdefault(section(key), [0, 0])
        if key not in actual or key not in reference:
            n = sum(1 for _ in leaves(reference.get(key, actual.get(key))))
            s[1] += n
            lines.append(f'{"missing" if key not in actual else "extra"} {key} ({n} values)')
            continue
        a = dict(leaves(reference[key]))
        b = dict(leaves(actual[key]))
        for field in sorted(a.keys() | b.keys()):
            if field in a:
                s[1] += 1
            if field not in b:
                lines.append(f'{key} {field}: Unity {a[field]}, Unbound MISSING')
            elif field not in a:
                lines.append(f'{key} {field}: Unity MISSING, Unbound {b[field]}')
            elif not same(a[field], b[field]):
                line = f'{key} {field}: Unity {a[field]}, Unbound {b[field]}'
                name, inside = bounded_class(bounded, key, field, a[field], b[field])
                if name is None:
                    lines.append(line)
                elif inside:
                    bounded_listed.append((name, line))
                else:
                    lines.append(f'{line} (beyond the bound of {name})')
            else:
                s[0] += 1
        for name, _, sums in bounded:
            for key_pattern, fields, bound in sums:
                if not key_pattern.search(key) or not all(f in a and f in b and number(a[f]) and number(b[f]) for f in fields):
                    continue
                total_a, total_b = sum(a[f] for f in fields), sum(b[f] for f in fields)
                if abs(total_a - total_b) > bound:
                    lines.append(f'{key} {"+".join(fields)}: Unity {total_a}, Unbound {total_b} '
                                 f'(sum beyond the bound of {name})')
    listed = [line for line in lines if line.split(': Unity')[0] in known]
    lines = [line for line in lines if line.split(': Unity')[0] not in known]
    seen = {line.split(': Unity')[0] for line in listed}
    if not quiet:
        print('\n'.join(lines))
        for line in listed:
            print(f'known {known[line.split(": Unity")[0]]}: {line}')
        for name, line in bounded_listed:
            print(f'known {name} (within its bound): {line}')
    for entry in sorted(set(known) - seen):
        if not sections or any(entry.startswith(s) for s in sections):
            print(f'NOW MATCHES {known[entry]}: {entry}')
    for name, (ok, total) in stats.items():
        print(f'{name}: {ok}/{total}')
    ok = sum(s[0] for s in stats.values())
    total = sum(s[1] for s in stats.values())
    listed += [line for _, line in bounded_listed]
    print(f'humanoid: {ok}/{total} values match, {len(lines)} differences, {len(listed)} known')
    if summary:
        with open(summary, 'w') as handle:
            json.dump({'values': total, 'matching_values': ok, 'sections': stats, 'differences': lines, 'known': listed}, handle, indent=1)
    return int(bool(lines))


if __name__ == '__main__':
    sys.exit(main())

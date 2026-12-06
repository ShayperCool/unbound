#!/usr/bin/env python3
"""Compares a capture of the light probe async/per-scene witness with Reference async-perscene.jsonl.

    compare_async_perscene.py REFERENCE.jsonl CAPTURE.jsonl [--report REPORT.json]

Exact key/value comparison with zero tolerance changes. Every missing, extra, and differing key
is reported. Exit 0 only if every key matches and the completion marker is last.
"""
import argparse
import json
from pathlib import Path
import sys


def read_map(path):
    rows = []
    for line in Path(path).read_text().splitlines():
        if line.strip():
            rows.append(json.loads(line))
    complete = bool(rows) and rows[-1] == {'k': 'complete', 'v': True}
    values = {}
    for row in rows:
        if row.get('k') == 'complete':
            continue
        values[row['k']] = row['v']
    return values, complete


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('reference')
    parser.add_argument('capture')
    parser.add_argument('--report')
    args = parser.parse_args()

    ref, ref_complete = read_map(args.reference)
    cap, cap_complete = read_map(args.capture)

    passed = 0
    differ = []
    missing = []
    extra = []
    for k in ref:
        if k not in cap:
            missing.append({'k': k, 'reference': ref[k]})
        elif ref[k] == cap[k]:
            passed += 1
        else:
            differ.append({'k': k, 'reference': ref[k], 'capture': cap[k]})
    for k in cap:
        if k not in ref:
            extra.append({'k': k, 'capture': cap[k]})

    ok = ref_complete and cap_complete and not differ and not missing and not extra
    report = {
        'reference': str(args.reference),
        'capture': str(args.capture),
        'ok': ok,
        'complete_marker_last': cap_complete,
        'pass': passed,
        'total': len(ref),
        'differ': differ,
        'missing': missing,
        'extra': extra,
    }
    if args.report:
        Path(args.report).write_text(json.dumps(report, indent=1) + '\n')

    print(f"{passed}/{len(ref)} keys pass, {len(differ)} differ, {len(missing)} missing, {len(extra)} extra; "
          f"completion marker last: {cap_complete}")
    for d in differ:
        print(f"  DIFFER {d['k']}: ref={d['reference']!r} got={d['capture']!r}")
    for m in missing:
        print(f"  MISSING {m['k']}: ref={m['reference']!r}")
    for e in extra:
        print(f"  EXTRA {e['k']}: got={e['capture']!r}")
    return 0 if ok else 1


if __name__ == '__main__':
    sys.exit(main())

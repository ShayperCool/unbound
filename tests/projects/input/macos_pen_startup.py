#!/usr/bin/env python3
"""Record and publish the macOS 6000.0.71f1 Editor Pen startup reference for tests/projects/input."""
import argparse
import json
import os
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent
REPO = ROOT.parents[2]
sys.path.insert(0, str(REPO / 'tests'))
import macos_editor  # noqa: E402
from probe_paths import project_copy, run_root, unity_version  # noqa: E402

RELEASE = '6000.0.71f1'
OUT = 'startup.jsonl'
REF = ROOT / 'Reference' / f'macos-pen-startup-{RELEASE}.jsonl'


def extract_pen_startup(path):
    records = [json.loads(line) for line in Path(path).read_text().splitlines() if line.strip()]
    meta = next((r for r in records if r.get('k') == 'meta'), None)
    if meta is None or meta.get('unity') != RELEASE:
        raise RuntimeError(f'missing {RELEASE} meta record in {path}')
    pen_devices = [
        {k: v for k, v in r.items() if k != 'f'}
        for r in records
        if r.get('k') == 'device' and r.get('name') == 'Pen'
    ]
    pen_ioctls = [
        {k: v for k, v in r.items() if k != 'f'}
        for r in records
        if r.get('k') == 'ioctl' and r.get('device') == 'Pen'
    ]
    frame1_changes = [
        r for r in records
        if r.get('k') == 'deviceChange' and r.get('f') <= 2
    ]
    if len(pen_devices) != 1 or len(pen_ioctls) != 13:
        raise RuntimeError(
            f'expected 1 Pen device and 13 Pen ioctls in {path}, '
            f'got {len(pen_devices)} devices and {len(pen_ioctls)} ioctls'
        )
    if not any(r.get('device') == 'Pen' and r.get('change') == 'SoftReset' for r in frame1_changes):
        raise RuntimeError(f'missing Pen SoftReset deviceChange in {path}')
    extracted = [
        {'k': 'meta', 'unity': meta['unity'], 'inputSystem': meta['inputSystem']},
        *pen_devices,
        *pen_ioctls,
        *frame1_changes,
    ]
    return '\n'.join(json.dumps(r, separators=(',', ':')) for r in extracted) + '\n'


def record(label):
    if sys.platform != 'darwin':
        raise SystemExit('macos_pen_startup.py record requires macOS')
    os.environ.setdefault('UNBOUND_PROBE_UNITY_VERSION', RELEASE)
    if unity_version() != RELEASE:
        raise ValueError(f'the macOS pen startup probe requires Unity {RELEASE}')
    ok = True
    for idx in (1, 2):
        run_label = f'macos-pen-startup-{label}-{idx}'
        out = run_root(ROOT, run_label)
        if out.exists():
            raise FileExistsError(out)
        project = project_copy(ROOT, out / 'project', package_cache=False)
        trace = out / OUT
        env = {
            'INPUT_PROBE_OUT': str(trace),
            'INPUT_PROBE_MAC_STARTUP': '1',
            'INPUT_PROBE_END_FRAME': '2',
        }
        code = macos_editor.capture(
            project, out, ['-executeMethod', 'ProbeRunner.RecordMacPenStartup'], env,
            windowed=True, nographics=False, timeout=300,
        )
        print(f'{run_label}: exit {code} ({trace})', flush=True)
        valid = code == 0 and trace.is_file()
        if valid:
            try:
                extract_pen_startup(trace)
            except RuntimeError as exc:
                print(f'{run_label}: invalid trace: {exc}', flush=True)
                valid = False
        ok = ok and valid
    return 0 if ok else 1


def publish(labels):
    if len(labels) != 2 or labels[0] == labels[1]:
        raise SystemExit('publish requires two distinct capture labels')
    dirs = [run_root(ROOT, f'macos-pen-startup-{label}') for label in labels]
    for directory in dirs:
        exit_file = directory / macos_editor.EXIT
        code = exit_file.read_text().strip() if exit_file.exists() else 'missing'
        if code != '0':
            raise SystemExit(f'{directory.name}: Editor exit {code}; not publishing')
    s1 = extract_pen_startup(dirs[0] / OUT)
    s2 = extract_pen_startup(dirs[1] / OUT)
    if s1 != s2:
        raise SystemExit('the repeats differ; not publishing')
    REF.parent.mkdir(parents=True, exist_ok=True)
    REF.write_text(s1, encoding='utf-8')
    print(f'published {REF}')
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish'))
    parser.add_argument('--label')
    parser.add_argument('labels', nargs='*')
    args = parser.parse_intermixed_args()
    if args.mode == 'record':
        if not args.label or Path(args.label).name != args.label or args.label in ('', '.', '..'):
            parser.error('the label must be one directory name')
        return record(args.label)
    return publish(args.labels)


if __name__ == '__main__':
    sys.exit(main())

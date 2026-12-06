#!/usr/bin/env python3
"""Records the BatchRendererGroup probe in the Unity Editor or runs it in Unbound.

    run.py native --label L       two independent GPU Editor captures (L-1, L-2)
    run.py publish L-1 L-2        two identical captures become the device's reference
    run.py engine --label L       an Unbound capture (UNBOUND_CLI, else UNBOUND, else target/release)
    run.py check                  an Unbound capture compared with the reference (the land gate)
    run.py compare REF ACTUAL     compares two capture directories

--device selects the graphics device of both sides: opengl (the default: the Linux Editor's own
device, on a private display through VirtualGL; Unbound with --force-glcore; the reference is
Reference/unity-R/opengl) or vulkan (the Editor with -force-vulkan on the GPU-backed display :0,
Unbound with --force-vulkan; Reference/unity-R/vulkan) or metal (macOS arm64: the macOS Editor
in batch mode, which draws with Metal, through tests/macos_editor.py; Reference/unity-R/metal).
On macOS the engine draws with Metal, so every engine run and check there is a Metal one,
compared with the Metal reference (the device decides the probe's buffer target, refusals and
rounding: they follow the macOS Editor, AGENTS.md Platforms); it says so when another device is
named.

The probe's scripts are staged over a fresh copy of the shader graph probe's URP project
(tests/projects/shadergraph: its scene, pipeline asset and renderer; its own script is left out)
under $XDG_CACHE_HOME/unbound/validation/runs/brg/<label>, with unsafe code allowed and the
BatchRendererGroup variants kept, as the Manual's BRG setup asks; nothing is written here except
by publish.

A capture is values.jsonl (every OnPerformCulling call's context and the API's answers, one
{"k", "v"} row each) and one PNG per scenario. Values compare exactly over the union of keys;
every missing, extra and failing value is printed. Images print the mean of the per-pixel largest
channel difference, the worst one and the pixels over 8; an image fails above a mean of 0.5 or
with more than 0.5% of its pixels over 8. The exit status is nonzero when anything fails, except
for the keys residuals-<device>.json lists with their cause (a key may be a glob pattern), which are
printed with their reason. A new capture replaces a published reference only when it keeps every
row and image of it as they are (the probe recorded again with added scenarios).
"""
import argparse
import fnmatch
import json
import os
from pathlib import Path
import platform
import shutil
import struct
import subprocess
import sys
import time
import zlib

ROOT = Path(__file__).resolve().parent
REPO = ROOT.parents[2]
sys.path.insert(0, str(ROOT.parents[1]))
from probe_paths import reference_root, run_root, unity_version  # noqa: E402
import editor_runner  # noqa: E402
import macos_editor  # noqa: E402

LAUNCHER = Path.home()/'.cache/compat/with-heavy-job'
CAPTURE = 'capture'
VALUES = 'values.jsonl'
DEVICE = 'opengl'
MACOS = sys.platform == 'darwin' and platform.machine() == 'arm64'
MEAN_BOUND = 0.5
OVER_SHARE = 0.005
# The local shadow matrix records (`local_shadow_matrices.<i>`, JSON text) compare field by field,
# numbers within this share of their size (at least 1): the matrices, planes and spheres are
# computed in single precision, and the Editor's evaluation order is not Unbound's (the measured
# differences are at most 2e-6).
MATRIX_RECORDS = 'local_shadow_matrices.'
MATRIX_TOLERANCE = 1e-5


def reference():
    return reference_root(ROOT)/DEVICE


def residuals():
    path = ROOT/f'residuals-{DEVICE}.json'
    return json.loads(path.read_text()) if path.exists() else {}


def stage(label):
    work = run_root(ROOT, label)
    if work.exists():
        sys.exit(f'refusing to overwrite run: {work}')
    project = work/'project'
    source = ROOT.parent/'shadergraph'
    for part in ('Packages', 'ProjectSettings'):
        shutil.copytree(source/part, project/part)
    shutil.copytree(source/'Assets', project/'Assets', ignore=lambda d, names: ['Scripts', 'Scripts.meta', 'Editor', 'Editor.meta'] if Path(d) == source/'Assets' else [])
    (project/'ProjectSettings/ProjectVersion.txt').write_text('m_EditorVersion: '+unity_version()+'\n')
    settings = project/'ProjectSettings/ProjectSettings.asset'
    settings.write_text(settings.read_text().replace('allowUnsafeCode: 0', 'allowUnsafeCode: 1'))
    graphics = project/'ProjectSettings/GraphicsSettings.asset'
    graphics.write_text(graphics.read_text().replace('m_BrgStripping: 0', 'm_BrgStripping: 2'))
    for part in ('Scripts', 'Editor', 'Shaders'):
        shutil.copytree(ROOT/'Assets'/part, project/'Assets'/part)
        shutil.copy2(ROOT/'Assets'/(part+'.meta'), project/'Assets'/(part+'.meta'))
    # The URP probe's point and spot light shadow matrix records (BrgProbe.LocalShadowMatrices).
    for name in (SHARED_SCRIPT, SHARED_SCRIPT+'.meta'):
        shutil.copy2(ROOT.parent/'urp/Assets/Scripts'/name, project/'Assets/Scripts'/name)
    return work, project


SHARED_SCRIPT = 'LocalShadowMatrixProbe.cs'
# The errors the renderer reports for draw commands: the Editor logs each distinct one once,
# after the frame that drew it, so the probe cannot see them; the runner reads them from the log.
LOGGED_ERRORS = ('A BatchDrawCommand ',)


def logged_errors(log):
    """The log's draw command errors, each with its second line (the IDs it names) and how many
    times it was logged: rows `log.<i>` ("<count>x <first line> | <second line>", sorted) and
    `log.count`."""
    lines = Path(log).read_text(errors='replace').splitlines()
    counts = {}
    for i, line in enumerate(lines):
        at = min((line.find(start) for start in LOGGED_ERRORS if start in line), default=-1)
        if at < 0:
            continue
        message = line[at:]+' | '+(lines[i+1].strip() if i+1 < len(lines) else '')
        counts[message] = counts.get(message, 0)+1
    rows = [{'k': f'log.{i}', 'v': f'{counts[m]}x {m}'} for i, m in enumerate(sorted(counts))]
    return rows+[{'k': 'log.count', 'v': len(counts)}]


def add_logged_errors(capture, log):
    """The log's draw command errors added to the capture's values, before its completion row."""
    values = capture/VALUES
    text = values.read_text().splitlines()
    complete = [line for line in text if json.loads(line).get('k') == 'complete']
    rest = [line for line in text if line not in complete]
    added = [json.dumps(row, separators=(',', ':')) for row in logged_errors(log)]
    values.write_text('\n'.join(rest+added+complete)+'\n')


def native(label):
    if DEVICE == 'metal':
        codes = []
        for repeat in (f'{label}-1', f'{label}-2'):
            work, project = stage(repeat)
            codes.append(macos_editor.capture(project, work, ['-executeMethod', 'BrgRunner.Record'],
                                              {'BRG_PROBE_OUT': str(work/CAPTURE)}, timeout=1800))
            if (work/CAPTURE/VALUES).is_file():
                add_logged_errors(work/CAPTURE, work/'editor.log')
            print(repeat, 'exit', codes[-1])
        return 0 if not any(codes) and all((run_root(ROOT, f'{label}-{n}')/CAPTURE/VALUES).is_file() for n in (1, 2)) else 1
    jobs = []
    for repeat in (f'{label}-1', f'{label}-2'):
        work, project = stage(repeat)
        jobs.append(editor_runner.EditorJob(project, work/'editor.log', work, ['-executeMethod', 'BrgRunner.Record'],
                                            batch=True, graphics=True, env={'BRG_PROBE_OUT': str(work/CAPTURE)},
                                            vulkan=DEVICE == 'vulkan', timeout=1800, label='brg-'+repeat))
    # The Vulkan Editors share the display :0: one after the other.
    results = [editor_runner.run(job) for job in jobs] if DEVICE == 'vulkan' else editor_runner.run_parallel(jobs)
    for result in results:
        print(editor_runner.summary(result))
    for job in jobs:
        if (job.out/CAPTURE/VALUES).is_file():
            add_logged_errors(job.out/CAPTURE, job.out/'editor.log')
    return 0 if all((job.out/CAPTURE/VALUES).is_file() for job in jobs) else 1


def engine(label):
    work, project = stage(label)
    cli = os.environ.get('UNBOUND_CLI') or os.environ.get('UNBOUND') or str(REPO/'target/release/unbound')
    env = dict(os.environ, BRG_PROBE_OUT=str(work/CAPTURE))
    command = [str(LAUNCHER), '--kind', 'engine-gpu', 'timeout', '-s', 'KILL', '1500', cli, 'run', '-p', str(project),
               '--no-watch', '--frames', '30', '--size', '320x180',
               *([] if MACOS else ['--force-'+('vulkan' if DEVICE == 'vulkan' else 'glcore')])]
    with (work/'process.log').open('w') as log:
        code = subprocess.run(command, env=env, stdout=log, stderr=subprocess.STDOUT).returncode
    values = work/CAPTURE/VALUES
    if code or not values.is_file() or '"complete"' not in values.read_text():
        sys.exit(f'{label}: exit {code}, capture incomplete; see {work}')
    add_logged_errors(work/CAPTURE, work/'process.log')
    print('engine', work/CAPTURE)
    return work/CAPTURE


def capture_names(directory):
    return sorted(p.name for p in Path(directory).iterdir() if p.suffix in ('.png', '.jsonl'))


def kept(old, new):
    """Whether the capture `new` keeps every image of the reference `old` byte for byte and
    every row of its values as it is, in its order."""
    for name in capture_names(old):
        if name != VALUES and (not (new/name).exists() or (new/name).read_bytes() != (old/name).read_bytes()):
            return False
    rest = iter((new/VALUES).read_bytes().splitlines())
    return all(row in rest for row in (old/VALUES).read_bytes().splitlines())


def publish(labels):
    target = reference()
    fresh = target.with_name(target.name+'.new')
    if fresh.exists():
        shutil.rmtree(fresh)

    def write(path, first):
        path.mkdir(parents=True)
        for name in capture_names(first/CAPTURE):
            shutil.copyfile(first/CAPTURE/name, path/name)
    if DEVICE == 'metal':
        write(fresh, macos_editor.agreeing([run_root(ROOT, label) for label in labels], f'{CAPTURE}/{VALUES}',
                                           lambda d: [f'{CAPTURE}/{n}' for n in capture_names(d/CAPTURE)]))
    else:
        editor_runner.publish([run_root(ROOT, label) for label in labels], fresh,
                              lambda d: [f'{CAPTURE}/{n}' for n in capture_names(Path(d)/CAPTURE)], write,
                              complete=[editor_runner.jsonl_complete(f'{CAPTURE}/{VALUES}')], gpu=True)
    if target.exists():
        if not kept(target, fresh):
            shutil.rmtree(fresh)
            sys.exit(f'the captures change rows or images of the reference; not replacing {target}')
        shutil.rmtree(target)
    fresh.rename(target)
    print('published', target)
    return 0


def rows(path):
    result = {}
    for line in Path(path).read_text().splitlines():
        if line.strip():
            row = json.loads(line)
            if row['k'] in result:
                raise SystemExit(f'{path}: duplicate key {row["k"]}')
            result[row['k']] = row['v']
    return result


def read_png(path):
    data = Path(path).read_bytes()
    assert data[:8] == b'\x89PNG\r\n\x1a\n', path
    pos, idat = 8, b''
    while pos < len(data):
        length, kind = struct.unpack('>I4s', data[pos:pos+8])
        body = data[pos+8:pos+8+length]
        if kind == b'IHDR':
            width, height, depth, color, _, _, interlace = struct.unpack('>IIBBBBB', body)
            assert depth == 8 and interlace == 0 and color in (2, 6), (path, depth, color, interlace)
            channels = 3 if color == 2 else 4
        elif kind == b'IDAT':
            idat += body
        pos += 12+length
    raw = zlib.decompress(idat)
    stride = width*channels
    out, prev = [], bytearray(stride)
    for y in range(height):
        kind = raw[y*(stride+1)]
        line = bytearray(raw[y*(stride+1)+1:(y+1)*(stride+1)])
        for x in range(stride):
            a = line[x-channels] if x >= channels else 0
            b = prev[x]
            c = prev[x-channels] if x >= channels else 0
            if kind == 1:
                line[x] = (line[x]+a) & 255
            elif kind == 2:
                line[x] = (line[x]+b) & 255
            elif kind == 3:
                line[x] = (line[x]+(a+b)//2) & 255
            elif kind == 4:
                p = a+b-c
                pa, pb, pc = abs(p-a), abs(p-b), abs(p-c)
                line[x] = (line[x]+(a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        out.append([tuple(line[x*channels:x*channels+3]) for x in range(width)])
        prev = line
    return width, height, out


def residual(known, key):
    """The listed cause of a key's difference (a listed key or glob pattern), else None."""
    if key in known:
        return known[key]
    return next((cause for pattern, cause in known.items() if fnmatch.fnmatchcase(key, pattern)), None)


def same_record(expected, actual):
    """Whether two local shadow matrix records agree: the same fields, lists of the same lengths,
    equal non-numbers, equal infinities and numbers within MATRIX_TOLERANCE."""
    def read(text):
        return json.loads(text.replace('-Infinity', '"-inf"').replace('Infinity', '"inf"'))

    def same(a, b):
        if isinstance(a, list) and isinstance(b, list):
            return len(a) == len(b) and all(same(x, y) for x, y in zip(a, b))
        if isinstance(a, dict) and isinstance(b, dict):
            return a.keys() == b.keys() and all(same(a[k], b[k]) for k in a)
        if isinstance(a, bool) or isinstance(b, bool) or not isinstance(a, (int, float)) or not isinstance(b, (int, float)):
            return a == b
        return abs(a-b) <= MATRIX_TOLERANCE*max(1.0, abs(a))
    try:
        return same(read(expected), read(actual))
    except (TypeError, ValueError):
        return False


def compare(expected_dir, actual_dir):
    expected_dir, actual_dir = Path(expected_dir), Path(actual_dir)
    known = residuals()
    failures = 0
    want, got = rows(expected_dir/VALUES), rows(actual_dir/VALUES)
    matched = 0
    for key in sorted(set(want) | set(got)):
        cause = residual(known, key)
        if key in want and key in got and (want[key] == got[key] or (
                key.startswith(MATRIX_RECORDS) and same_record(want[key], got[key]))):
            matched += 1
            if key in known:
                print(f'resolved residual {key}')
            continue
        what = ('missing' if key not in got else 'extra' if key not in want else 'differs')
        line = f'{what} {key}: unity {json.dumps(want.get(key))} unbound {json.dumps(got.get(key))}'
        if cause is not None:
            print(f'residual {line} ({cause})')
        else:
            print(line)
            failures += 1
    for name in sorted(p.name for p in expected_dir.glob('*.png')):
        actual = actual_dir/name
        if not actual.exists():
            print(f'missing image {name}')
            failures += 1
            continue
        w1, h1, a = read_png(expected_dir/name)
        w2, h2, b = read_png(actual)
        if (w1, h1) != (w2, h2):
            print(f'image {name}: size {w2}x{h2}, expected {w1}x{h1}')
            failures += 1
            continue
        total = worst = over = 0
        for y in range(h1):
            for x in range(w1):
                d = max(abs(p-q) for p, q in zip(a[y][x], b[y][x]))
                total += d
                worst = max(worst, d)
                over += d > 8
        mean = total/(w1*h1)
        print(f'{name}: mean max-channel difference {mean:.2f}, worst {worst}, pixels over 8: {over} of {w1 * h1}')
        if mean > MEAN_BOUND or over > OVER_SHARE*w1*h1:
            failures += 1
    print(f'{matched}/{len(set(want) | set(got))} records match, {failures} failures')
    return 1 if failures else 0


def check():
    capture = engine(f'check-{DEVICE}-{time.time_ns()}')
    return compare(reference(), capture)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('mode', choices=['native', 'engine', 'publish', 'check', 'compare'])
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label')
    parser.add_argument('--device', choices=('opengl', 'vulkan', 'metal'), default='opengl')
    args = parser.parse_args()
    global DEVICE
    DEVICE = args.device
    if MACOS and DEVICE != 'metal' and args.mode in ('native', 'publish'):
        parser.error(f'the {DEVICE} Editor runs on Linux; on macOS record --device metal')
    if MACOS and DEVICE != 'metal' and args.mode in ('engine', 'check'):
        print(f'brg: macOS draws with Metal; checking the Metal reference, not the {DEVICE} one')
        DEVICE = 'metal'
    if DEVICE == 'metal' and not MACOS:
        parser.error('--device metal runs on macOS arm64 only')
    if args.mode == 'publish':
        if len(args.labels) != 2:
            parser.error('publish takes two native labels')
        return publish(args.labels)
    if args.mode == 'compare':
        if len(args.labels) != 2:
            parser.error('compare takes two capture directories')
        return compare(*args.labels)
    if args.mode == 'check':
        return check()
    if not args.label or Path(args.label).name != args.label:
        parser.error('--label must be a single directory name')
    if args.mode == 'native':
        return native(args.label)
    engine(args.label)
    return 0


if __name__ == '__main__':
    sys.exit(main())

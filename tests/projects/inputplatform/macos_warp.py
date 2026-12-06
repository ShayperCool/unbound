#!/usr/bin/env python3
"""Record, publish, or check macOS Mouse.WarpCursorPosition behavior in windowed Play mode."""
import argparse
import ctypes
from ctypes import Structure, c_bool, c_double, c_int32, c_void_p
import math
import os
from pathlib import Path
import subprocess
import sys
import time

P = Path(__file__).resolve().parent
REPO = P.parents[2]
sys.path.insert(0, str(REPO / 'tests'))
import macos_editor  # noqa: E402
from probe_paths import project_copy, reference_root, run_root  # noqa: E402
from compare import compare_fields, read  # noqa: E402

LAUNCHER = Path.home() / '.cache/compat/with-heavy-job'
OUT = 'values.jsonl'

WARP_TARGETS = {
    'in1': (120.0, 80.0),
    'in2': (240.0, 140.0),
    'frac': (180.4, 110.6),
    'outNegX': (-40.0, 80.0),
    'outNegY': (120.0, -30.0),
    'outPosX': (680.0, 140.0),
    'outPosY': (240.0, 400.0),
    'backIn': (160.0, 100.0),
    'samePos': (160.0, 100.0),
    'confinedIn': (200.0, 120.0),
    'confinedOut': (680.0, 120.0),
    'lockedIn1': (180.0, 90.0),
    'lockedIn2': (300.0, 170.0),
    'lockedOut': (-30.0, 90.0),
    'afterUnlock': (150.0, 110.0),
}
FRACTIONAL_STEPS = frozenset({'frac'})


class _CGPoint(Structure):
    _fields_ = [('x', c_double), ('y', c_double)]


def _core_graphics():
    cg = ctypes.CDLL('/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics')
    cf = ctypes.CDLL('/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation')
    cg.CGEventCreate.argtypes = [c_void_p]
    cg.CGEventCreate.restype = c_void_p
    cg.CGEventGetLocation.argtypes = [c_void_p]
    cg.CGEventGetLocation.restype = _CGPoint
    cf.CFRelease.argtypes = [c_void_p]
    cg.CGWarpMouseCursorPosition.argtypes = [_CGPoint]
    cg.CGWarpMouseCursorPosition.restype = c_int32
    cg.CGAssociateMouseAndMouseCursorPosition.argtypes = [c_bool]
    cg.CGAssociateMouseAndMouseCursorPosition.restype = c_int32
    return cg, cf


def save_macos_cursor():
    cg, cf = _core_graphics()
    ev = cg.CGEventCreate(None)
    if not ev:
        return None
    try:
        pt = cg.CGEventGetLocation(ev)
        return (pt.x, pt.y)
    finally:
        cf.CFRelease(ev)


def restore_macos_cursor(saved):
    cg, _ = _core_graphics()
    cg.CGAssociateMouseAndMouseCursorPosition(True)
    if saved is not None:
        cg.CGWarpMouseCursorPosition(_CGPoint(saved[0], saved[1]))


def reference_path():
    return reference_root(P) / 'macos-warp' / OUT


def env_for(out):
    return {
        **os.environ,
        'INPUTPLATFORM_OUT': str(out),
        'INPUTPLATFORM_MAC_WARP': '1',
    }


def record(label):
    ok = True
    for idx in (1, 2):
        run_label = f'macos-warp-{label}-{idx}'
        out = run_root(P, run_label)
        if out.exists():
            raise FileExistsError(out)
        saved = save_macos_cursor()
        try:
            project = project_copy(P, out / 'project', package_cache=False)
            args = ['-executeMethod', 'ProbeRunner.RecordMacWarpWindowed']
            code = macos_editor.capture(
                project, out, args, env_for(out),
                windowed=True, nographics=False, timeout=600,
            )
            print(f'{run_label}: exit {code} ({out / OUT})', flush=True)
            ok = ok and code == 0 and (out / OUT).is_file()
        finally:
            restore_macos_cursor(saved)
    return 0 if ok else 1


def publish(labels):
    if len(labels) != 2 or labels[0] == labels[1]:
        raise SystemExit('publish requires two distinct capture labels')
    dirs = [run_root(P, f'macos-warp-{label}') for label in labels]
    target = reference_path()
    code = macos_editor.publish(dirs, target, OUT)
    if code == 0:
        print(f'published {target}')
    return code


def compare_windowed(reference, candidate):
    """Compare windowed macOS warp records with exact checks on status, locks, deltas, and targets."""
    # Only fractional targets may differ by 1 physical pixel on 2x Retina displays due to
    # CoreGraphics integer-point truncation; every other record is compared exactly.
    fractional_keys = {
        f'warp.{name}.{phase}.{backend}'
        for name in FRACTIONAL_STEPS
        for phase in ('next', 'settled')
        for backend in ('legacy', 'mouse')
    }
    failures = compare_fields(reference, candidate, excluded=frozenset(fractional_keys))
    for key in sorted(fractional_keys):
        if key not in reference or key not in candidate:
            failures.append(f'{key}: missing from {"reference" if key not in reference else "candidate"}')
    if failures:
        return failures

    for name in sorted(FRACTIONAL_STEPS):
        for source_label, source in (('reference', reference), ('candidate', candidate)):
            for phase in ('next', 'settled'):
                leg = source[f'warp.{name}.{phase}.legacy']
                mus = source[f'warp.{name}.{phase}.mouse']
                if leg != mus:
                    failures.append(f'{source_label}: warp.{name}.{phase}: legacy {leg} != mouse {mus}')
            if source[f'warp.{name}.next.legacy'] != source[f'warp.{name}.settled.legacy']:
                failures.append(
                    f'{source_label}: warp.{name}: next {source[f"warp.{name}.next.legacy"]} != '
                    f'settled {source[f"warp.{name}.settled.legacy"]}'
                )
        ref_pos = reference[f'warp.{name}.settled.legacy']
        cand_pos = candidate[f'warp.{name}.settled.legacy']
        if len(cand_pos) != 2 or any(not math.isfinite(c) or abs(c - r) > 1.0 for c, r in zip(cand_pos, ref_pos)):
            failures.append(f'warp.{name}: expected {ref_pos} (tol 1.0px for backing scale), got {cand_pos}')
    return failures


def run_engine(cli):
    out = run_root(P, f'macos-warp-check-{time.time_ns()}')
    out.mkdir(parents=True, exist_ok=True)
    project = project_copy(P, out / 'project', package_cache=True)
    launcher = [str(LAUNCHER), '--kind', 'engine-gpu'] if LAUNCHER.is_file() else []
    command = [*launcher, 'timeout', '300', str(Path(cli).resolve()), 'run', '-p', str(project), '--no-watch', '--size', '640x360', '--frames', '1800']
    with (out / 'unbound.log').open('w') as log:
        result = subprocess.run(command, env=env_for(out), stdout=log, stderr=subprocess.STDOUT, cwd=REPO)
    if result.returncode:
        print(f'FAIL windowed: engine exit {result.returncode}, see {out / "unbound.log"}')
        return None, out
    try:
        return read(out / OUT), out
    except (OSError, ValueError, KeyError) as error:
        print(f'FAIL windowed: invalid capture: {error} ({out})')
        return None, out


def check(cli):
    if sys.platform != 'darwin':
        print('0/0 records match; macOS warp probe not applicable on this OS')
        return 0
    ref = read(reference_path())
    saved = save_macos_cursor()
    try:
        actual, out = run_engine(cli)
        if actual is None:
            print(f'0/{len(ref)} records match; {len(ref)} failures')
            return 1
        failures = compare_windowed(ref, actual)
        for failure in failures:
            print(f'FAIL {failure}')
        print(f'{len(ref) - len(failures)}/{len(ref)} records match; {len(failures)} failures; {out}')
        return int(bool(failures))
    finally:
        restore_macos_cursor(saved)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=['record', 'publish', 'check'])
    parser.add_argument('--release', default='6000.0.71f1')
    parser.add_argument('--label')
    parser.add_argument('--cli', default=os.environ.get('UNBOUND') or os.environ.get('UNBOUND_CLI'))
    parser.add_argument('labels', nargs='*')
    a = parser.parse_intermixed_args()
    os.environ['UNBOUND_PROBE_UNITY_VERSION'] = a.release
    if a.command == 'check':
        cli = a.cli or str(REPO / 'target/release/unbound')
        return check(cli)
    if sys.platform != 'darwin':
        raise SystemExit('macos_warp.py record/publish require macOS')
    if a.command == 'record':
        if not a.label:
            parser.error('record requires --label')
        return record(a.label)
    return publish(a.labels)


if __name__ == '__main__':
    sys.exit(main())

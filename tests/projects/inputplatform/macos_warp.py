#!/usr/bin/env python3
"""Record, publish, or check macOS Mouse.WarpCursorPosition behavior in windowed Play mode."""
import argparse
import ctypes
from ctypes import Structure, c_bool, c_double, c_int32, c_void_p
import json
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


def _is_vec2(value):
    return (
        isinstance(value, list)
        and len(value) == 2
        and all(
            isinstance(c, (int, float)) and not isinstance(c, bool) and math.isfinite(c)
            for c in value
        )
    )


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
    # compare_fields already reports missing/extra keys for every key (including excluded ones).
    failures = compare_fields(reference, candidate, excluded=frozenset(fractional_keys))

    for name in sorted(FRACTIONAL_STEPS):
        step_keys = [
            f'warp.{name}.{phase}.{backend}'
            for phase in ('next', 'settled')
            for backend in ('legacy', 'mouse')
        ]
        # Check backend and next/settled consistency for every available pair independently so a
        # single missing fractional key never hides other fractional failures.
        for source_label, source in (('reference', reference), ('candidate', candidate)):
            for phase in ('next', 'settled'):
                lk = f'warp.{name}.{phase}.legacy'
                mk = f'warp.{name}.{phase}.mouse'
                if lk in source and mk in source and source[lk] != source[mk]:
                    failures.append(f'{source_label}: warp.{name}.{phase}: legacy {source[lk]} != mouse {source[mk]}')
            for backend in ('legacy', 'mouse'):
                nk = f'warp.{name}.next.{backend}'
                sk = f'warp.{name}.settled.{backend}'
                if nk in source and sk in source and source[nk] != source[sk]:
                    failures.append(
                        f'{source_label}: warp.{name}.{backend}: next {source[nk]} != settled {source[sk]}'
                    )
        # Check every available fractional key independently against the 1px backing-scale tolerance.
        for key in step_keys:
            if key not in reference or key not in candidate:
                continue
            ref_pos = reference[key]
            cand_pos = candidate[key]
            if not _is_vec2(ref_pos):
                failures.append(f'reference: {key}: malformed position {ref_pos!r}')
            elif not _is_vec2(cand_pos):
                failures.append(f'{key}: malformed position {cand_pos!r}')
            elif any(abs(c - r) > 1.0 for c, r in zip(cand_pos, ref_pos)):
                failures.append(f'{key}: expected {ref_pos} (tol 1.0px for backing scale), got {cand_pos}')
    return failures


CG_TRACE_C = r'''
#include <CoreGraphics/CoreGraphics.h>
#include <stdio.h>
#include <stdlib.h>

static void log_line(const char *kind, double a, double b, int has_b) {
    const char *path = getenv("INPUTPLATFORM_CG_TRACE_LOG");
    if (!path || !*path) return;
    FILE *f = fopen(path, "a");
    if (!f) return;
    if (has_b) fprintf(f, "%s %.2f %.2f\n", kind, a, b);
    else fprintf(f, "%s %d\n", kind, (int)a);
    fclose(f);
}

static CGError traced_warp(CGPoint pt) {
    CGError err = CGWarpMouseCursorPosition(pt);
    if (err == kCGErrorSuccess) log_line("warp", pt.x, pt.y, 1);
    return err;
}

static CGError traced_associate(boolean_t connected) {
    CGError err = CGAssociateMouseAndMouseCursorPosition(connected);
    if (err == kCGErrorSuccess) log_line("assoc", connected ? 1 : 0, 0, 0);
    return err;
}

__attribute__((used, section("__DATA,__interpose")))
static struct { const void *replacement; const void *original; } interpose_cg[] = {
    { (const void *)traced_warp, (const void *)CGWarpMouseCursorPosition },
    { (const void *)traced_associate, (const void *)CGAssociateMouseAndMouseCursorPosition },
};
'''


CG_EXEC_C = r'''
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    const char *dylib = getenv("INPUTPLATFORM_CG_TRACE_DYLIB");
    if (dylib && *dylib) setenv("DYLD_INSERT_LIBRARIES", dylib, 1);
    execv(argv[1], argv + 1);
    perror("execv");
    return 127;
}
'''


def build_cg_trace_tools(out):
    src = out / 'cg_trace.c'
    dylib = out / 'cg_trace.dylib'
    src.write_text(CG_TRACE_C, encoding='utf-8')
    subprocess.run(
        ['clang', '-shared', '-fPIC', '-O2', str(src), '-framework', 'CoreGraphics', '-o', str(dylib)],
        check=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    exec_src = out / 'cg_exec.c'
    exec_bin = out / 'cg_exec'
    exec_src.write_text(CG_EXEC_C, encoding='utf-8')
    subprocess.run(
        ['clang', '-O2', str(exec_src), '-o', str(exec_bin)],
        check=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    return exec_bin, dylib


def verify_cg_trace(lines):
    """Verify live CoreGraphics calls: unlocked warps re-associate; locked warp keeps cursor disassociated."""
    events = []
    for raw in lines:
        parts = raw.strip().split()
        if not parts:
            continue
        if parts[0] in ('assoc', 'marker') and len(parts) >= 2:
            events.append(f'{parts[0]} {parts[1]}')
        else:
            events.append(parts[0])
    failures = []
    has_marker = 'marker before_unlock' in events
    if has_marker:
        marker_idx = events.index('marker before_unlock')
        before_unlock = events[:marker_idx]
        after_unlock = events[marker_idx + 1:]
    else:
        failures.append(f'cg-trace: missing marker before_unlock (events={events!r})')
        before_unlock = events
        after_unlock = []

    locked = False
    unlocked_warps = 0
    locked_warps = 0
    for idx, ev in enumerate(before_unlock):
        if ev == 'assoc 0':
            locked = True
        elif ev == 'assoc 1':
            if locked:
                failures.append(
                    f'cg-trace: unexpected assoc 1 while locked at index {idx} before unlock '
                    f'(events={events!r})'
                )
            locked = False
        elif ev == 'warp':
            nxt = before_unlock[idx + 1] if idx + 1 < len(before_unlock) else None
            if locked:
                locked_warps += 1
            else:
                unlocked_warps += 1
                if nxt != 'assoc 1':
                    failures.append(
                        f'cg-trace: unlocked warp at index {idx} did not cancel suppression via '
                        f'assoc 1 (next={nxt!r})'
                    )
    if unlocked_warps < 4:
        failures.append(f'cg-trace: expected at least 4 unlocked warps, got {unlocked_warps} (events={events!r})')
    if locked_warps < 3:
        failures.append(f'cg-trace: expected at least 3 locked warps while disassociated, got {locked_warps} (events={events!r})')
    if not locked:
        failures.append(f'cg-trace: cursor was not disassociated at before_unlock marker (events={events!r})')
    if has_marker:
        if 'assoc 1' not in after_unlock:
            failures.append(f'cg-trace: expected assoc 1 after before_unlock marker, got {after_unlock!r}')
        final_locked = locked
        for ev in after_unlock:
            if ev == 'assoc 0':
                final_locked = True
            elif ev == 'assoc 1':
                final_locked = False
        if final_locked:
            failures.append(f'cg-trace: cursor ended disassociated after unlock (after_unlock={after_unlock!r})')
    return failures


def read_candidate(path):
    """Read a JSONL capture line by line without losing earlier rows on truncation or duplicates."""
    records = {}
    duplicate_overrides = []
    errors = []
    rows = []
    try:
        raw_bytes = Path(path).read_bytes()
    except OSError as error:
        return None, [], [f'could not read {path}: {error}']
    for line_no, raw_line in enumerate(raw_bytes.splitlines(), 1):
        if not raw_line.strip():
            continue
        try:
            raw = raw_line.decode('utf-8')
        except UnicodeDecodeError as error:
            errors.append(f'line {line_no}: invalid UTF-8: {error}')
            continue
        try:
            row = json.loads(raw)
        except json.JSONDecodeError as error:
            errors.append(f'line {line_no}: invalid JSON: {error}')
            continue
        if not isinstance(row, dict) or 'k' not in row or 'v' not in row:
            errors.append(f'line {line_no}: malformed record {row!r}')
            continue
        key = row['k']
        if not isinstance(key, str):
            errors.append(f'line {line_no}: non-string key {key!r}')
            continue
        val = row['v']
        if key in records:
            errors.append(f'{key}: duplicate record (first={records[key]!r}, later={val!r})')
            if val != records[key]:
                duplicate_overrides.append((key, val))
        else:
            records[key] = val
        rows.append(row)
    if not rows or rows[-1] != {'k': 'complete', 'v': True}:
        errors.append('incomplete capture')
    return records, duplicate_overrides, errors


def verify_host_capture(actual):
    """Verify live macOS backingScaleFactor, host OS cursor point displacement, and locked motion."""
    failures = []
    required = [
        'hidpi.available', 'hidpi.scale', 'hidpi.screen',
        'hidpi.in1.next.legacy', 'hidpi.in1.next.mouse', 'hidpi.in1.next.delta', 'hidpi.in1.next.legacyDelta', 'hidpi.in1.hostPoints',
        'hidpi.in2.next.legacy', 'hidpi.in2.next.mouse', 'hidpi.in2.next.delta', 'hidpi.in2.next.legacyDelta', 'hidpi.in2.hostPoints',
        'hidpi.outNegX.next.legacy', 'hidpi.outNegX.next.mouse', 'hidpi.outNegX.next.delta', 'hidpi.outNegX.next.legacyDelta', 'hidpi.outNegX.hostPoints',
        'unlockedMotion.after.legacy', 'unlockedMotion.after.mouse', 'unlockedMotion.after.delta', 'unlockedMotion.after.legacyDelta',
        'confinedWarp.lock', 'confinedWarp.legacy', 'confinedWarp.mouse',
        'sameFrameLocked.lock', 'sameFrameLocked.legacy', 'sameFrameLocked.mouse',
        'lockedMotion.warped.legacy', 'lockedMotion.warped.mouse', 'lockedMotion.warped.delta', 'lockedMotion.warped.legacyDelta', 'lockedMotion.warped.lock',
        'lockedMotion.after.lock', 'lockedMotion.after.legacy', 'lockedMotion.after.mouse', 'lockedMotion.after.delta', 'lockedMotion.after.legacyDelta',
        'lockedMotion.second.delta', 'lockedMotion.second.legacyDelta',
        'lockedMotion.zeroEvent.delta', 'lockedMotion.zeroEvent.legacyDelta',
        'lockedMotion.afterZero.delta', 'lockedMotion.afterZero.legacyDelta',
        'hostVerify.logs', 'complete',
    ]
    allowed = set(required)
    for key in required:
        if key not in actual:
            failures.append(f'host-verify: {key}: missing')
    for key in sorted(actual):
        if key not in allowed:
            failures.append(f'host-verify: {key}: unexpected extra key {actual[key]!r}')
    if 'complete' in actual and actual['complete'] is not True:
        failures.append(f'host-verify: complete: expected True, got {actual["complete"]!r}')

    if 'hidpi.available' in actual and not isinstance(actual['hidpi.available'], bool):
        failures.append(f'host-verify: invalid hidpi.available {actual["hidpi.available"]!r}')

    scale = actual.get('hidpi.scale')
    scale_ok = (
        'hidpi.scale' in actual
        and isinstance(scale, (int, float))
        and not isinstance(scale, bool)
        and math.isfinite(scale)
        and scale > 0
    )
    if 'hidpi.scale' in actual and not scale_ok:
        failures.append(f'host-verify: invalid hidpi.scale {scale!r}')
    elif scale_ok and actual.get('hidpi.available') is True and scale < 2.0:
        failures.append(f'host-verify: HiDPI screen attached but window backingScaleFactor stayed {scale}')

    if 'hidpi.screen' in actual:
        screen = actual['hidpi.screen']
        if not _is_vec2(screen) or screen[0] <= 0 or screen[1] <= 0:
            failures.append(f'host-verify: invalid hidpi.screen {screen!r}')
        elif scale_ok:
            # `--size 640x360` requests physical pixels: launching directly on a Retina display
            # keeps `[640, 360]`, whereas launching on 1x and moving to a `scale`x display scales
            # the window's physical pixels to `[round(640 * scale), round(360 * scale)]`.
            valid_screens = ([640, 360], [round(640 * scale), round(360 * scale)])
            if screen not in valid_screens:
                failures.append(f'host-verify: hidpi.screen: expected one of {valid_screens}, got {screen}')

    targets = {'in1': [120, 80], 'in2': [240, 140], 'outNegX': [-40, 80]}
    for name, expected in targets.items():
        for backend in ('legacy', 'mouse'):
            key = f'hidpi.{name}.next.{backend}'
            if key in actual and actual[key] != expected:
                failures.append(f'host-verify: {key}: expected {expected}, got {actual[key]}')
        for dkey in ('delta', 'legacyDelta'):
            key = f'hidpi.{name}.next.{dkey}'
            if key in actual and actual[key] != [0, 0]:
                failures.append(f'host-verify: {key}: expected [0, 0], got {actual[key]}')

    # Actual host OS cursor displacement in AppKit points must scale by 1 / backingScaleFactor.
    for name in ('in1', 'in2', 'outNegX'):
        key = f'hidpi.{name}.hostPoints'
        if key in actual and not _is_vec2(actual[key]):
            failures.append(f'host-verify: malformed {key}={actual[key]!r}')
    if scale_ok:
        for prev_name, next_name in (('in1', 'in2'), ('in2', 'outNegX')):
            k0 = f'hidpi.{prev_name}.hostPoints'
            k1 = f'hidpi.{next_name}.hostPoints'
            if k0 not in actual or k1 not in actual:
                continue
            p0, p1 = actual[k0], actual[k1]
            if not (_is_vec2(p0) and _is_vec2(p1)):
                continue
            expected_pts = [(b - a) / scale for a, b in zip(targets[prev_name], targets[next_name])]
            got_pts = [b - a for a, b in zip(p0, p1)]
            if any(abs(g - e) > 0.5 for g, e in zip(got_pts, expected_pts)):
                failures.append(
                    f'host-verify: hostPoints displacement {prev_name}->{next_name} at scale {scale}: '
                    f'expected {expected_pts}, got {got_pts}'
                )

    # Immediate unlocked HID move (+10, -6) Quartz points after hidpi.in2 ([240, 140]).
    for suffix in ('legacy', 'mouse', 'delta', 'legacyDelta'):
        key = f'unlockedMotion.after.{suffix}'
        if key in actual and not _is_vec2(actual[key]):
            failures.append(f'host-verify: malformed {key}={actual[key]!r}')
    if scale_ok:
        expected_unlocked_delta = [round(10.0 * scale), round(6.0 * scale)]
        expected_unlocked_pos = [240 + expected_unlocked_delta[0], 140 + expected_unlocked_delta[1]]
        for backend in ('legacy', 'mouse'):
            key = f'unlockedMotion.after.{backend}'
            if key in actual and _is_vec2(actual[key]) and actual[key] != expected_unlocked_pos:
                failures.append(
                    f'host-verify: {key}: expected {expected_unlocked_pos}, got {actual[key]}'
                )
        for dkey in ('delta', 'legacyDelta'):
            key = f'unlockedMotion.after.{dkey}'
            if key in actual and _is_vec2(actual[key]) and actual[key] != expected_unlocked_delta:
                failures.append(
                    f'host-verify: {key}: expected {expected_unlocked_delta}, got {actual[key]}'
                )

    # Single zero-delta native NSEvent after locked warp (200, 110) -> (140, 80) subtracts
    # Quartz jump (-60/scale, +30/scale), yielding Unity delta (+60/scale, +30/scale).
    for dkey in ('delta', 'legacyDelta'):
        key = f'lockedMotion.zeroEvent.{dkey}'
        if key in actual and not _is_vec2(actual[key]):
            failures.append(f'host-verify: malformed {key}={actual[key]!r}')
    if scale_ok:
        expected_zero_event = [round(60.0 / scale), round(30.0 / scale)]
        for dkey in ('delta', 'legacyDelta'):
            key = f'lockedMotion.zeroEvent.{dkey}'
            if key in actual and _is_vec2(actual[key]) and actual[key] != expected_zero_event:
                failures.append(
                    f'host-verify: {key}: expected {expected_zero_event}, got {actual[key]}'
                )

    exact_checks = [
        ('confinedWarp.lock', 2),
        ('confinedWarp.legacy', [180, 100]),
        ('confinedWarp.mouse', [180, 100]),
        ('sameFrameLocked.lock', 1),
        ('sameFrameLocked.legacy', [160, 96]),
        ('sameFrameLocked.mouse', [160, 96]),
        ('lockedMotion.warped.lock', 1),
        ('lockedMotion.warped.legacy', [200, 110]),
        ('lockedMotion.warped.mouse', [200, 110]),
        ('lockedMotion.warped.delta', [0, 0]),
        ('lockedMotion.warped.legacyDelta', [0, 0]),
        ('lockedMotion.after.lock', 1),
        ('lockedMotion.after.legacy', [200, 110]),
        ('lockedMotion.after.mouse', [200, 110]),
        ('lockedMotion.after.delta', [12, 7]),
        ('lockedMotion.after.legacyDelta', [12, 7]),
        ('lockedMotion.second.delta', [5, 3]),
        ('lockedMotion.second.legacyDelta', [5, 3]),
        ('lockedMotion.afterZero.delta', [7, 4]),
        ('lockedMotion.afterZero.legacyDelta', [7, 4]),
        ('hostVerify.logs', []),
    ]
    for key, expected in exact_checks:
        if key in actual and actual[key] != expected:
            failures.append(f'host-verify: {key}: expected {expected!r}, got {actual[key]!r}')
    return failures


def _append_duplicate_failures(failures, base_failures, dup_failures):
    seen = set(base_failures) | set(failures)
    for err in dup_failures:
        if err not in seen:
            seen.add(err)
            failures.append(f'duplicate: {err}')


def evaluate_windowed_capture(reference, path, engine_exit=0, log_path=None):
    failures = []
    if engine_exit:
        suffix = f', see {log_path}' if log_path is not None else ''
        failures.append(f'windowed: engine exit {engine_exit}{suffix}')
    actual, duplicate_overrides, read_errors = read_candidate(path)
    failures.extend(f'parity: {err}' for err in read_errors)
    if actual is not None:
        base_failures = compare_windowed(reference, actual)
        failures.extend(base_failures)
        for dup_key, dup_val in duplicate_overrides:
            dup_failures = compare_windowed(reference, {**actual, dup_key: dup_val})
            _append_duplicate_failures(failures, base_failures, dup_failures)
    return actual, failures


def evaluate_host_capture(path, trace_log=None, engine_exit=0, log_path=None):
    failures = []
    if engine_exit:
        suffix = f', see {log_path}' if log_path is not None else ''
        failures.append(f'host-verify: engine exit {engine_exit}{suffix}')
    actual, duplicate_overrides, read_errors = read_candidate(path)
    failures.extend(f'host-verify: {err}' for err in read_errors)
    if actual is not None:
        base_failures = verify_host_capture(actual)
        failures.extend(base_failures)
        for dup_key, dup_val in duplicate_overrides:
            dup_failures = verify_host_capture({**actual, dup_key: dup_val})
            _append_duplicate_failures(failures, base_failures, dup_failures)
    if trace_log is not None:
        trace_path = Path(trace_log)
        if trace_path.is_file():
            trace_lines = []
            for line_no, raw_line in enumerate(trace_path.read_bytes().splitlines(), 1):
                try:
                    trace_lines.append(raw_line.decode('utf-8'))
                except UnicodeDecodeError as error:
                    failures.append(f'cg-trace: line {line_no}: invalid UTF-8: {error}')
            failures.extend(verify_cg_trace(trace_lines))
        else:
            failures.append('cg-trace: missing cg-trace.log')
    return actual, failures


def run_engine(cli, mode_label='windowed', extra_env=None, trace_cg=False):
    out = run_root(P, f'macos-warp-check-{mode_label}-{time.time_ns()}')
    out.mkdir(parents=True, exist_ok=True)
    project = project_copy(P, out / 'project', package_cache=True)
    launcher = [str(LAUNCHER), '--kind', 'engine-gpu'] if LAUNCHER.is_file() else []
    env = {**os.environ, 'INPUTPLATFORM_OUT': str(out), **(extra_env or {'INPUTPLATFORM_MAC_WARP': '1'})}
    trace_log = None
    exec_prefix = []
    if trace_cg:
        exec_bin, dylib = build_cg_trace_tools(out)
        trace_log = out / 'cg-trace.log'
        env['INPUTPLATFORM_CG_TRACE_DYLIB'] = str(dylib)
        env['INPUTPLATFORM_CG_TRACE_LOG'] = str(trace_log)
        exec_prefix = [str(exec_bin)]
    command = [*launcher, 'timeout', '300', *exec_prefix, str(Path(cli).resolve()), 'run', '-p', str(project), '--no-watch', '--size', '640x360', '--frames', '1800']
    with (out / 'unbound.log').open('w') as log:
        result = subprocess.run(command, env=env, stdout=log, stderr=subprocess.STDOUT, cwd=REPO)
    return result.returncode, out, trace_log


def check(cli):
    if sys.platform != 'darwin':
        print('0/0 records match; macOS warp probe not applicable on this OS')
        return 0
    ref = read(reference_path())
    saved = save_macos_cursor()
    total_records = len(ref)
    total_failures = 0
    try:
        rc, out, _ = run_engine(cli, 'windowed', {'INPUTPLATFORM_MAC_WARP': '1'})
        actual, failures = evaluate_windowed_capture(ref, out / OUT, engine_exit=rc, log_path=out / 'unbound.log')
        for failure in failures:
            print(f'FAIL {failure}')
        counted_failures = len(ref) if actual is None else len(failures)
        total_failures += counted_failures
        print(f'[parity] {max(0, len(ref) - counted_failures)}/{len(ref)} records match; {counted_failures} failures; {out}')

        host_rc, host_out, trace_log = run_engine(
            cli, 'host-verify', {'INPUTPLATFORM_MAC_WARP_HOST_VERIFY': '1'}, trace_cg=True
        )
        host_checks = 46
        total_records += host_checks
        host_actual, host_failures = evaluate_host_capture(
            host_out / OUT, trace_log=trace_log, engine_exit=host_rc, log_path=host_out / 'unbound.log'
        )
        for failure in host_failures:
            print(f'FAIL {failure}')
        counted_host_failures = host_checks if host_actual is None else len(host_failures)
        total_failures += counted_host_failures
        scale = host_actual.get('hidpi.scale') if host_actual is not None else None
        print(
            f'[host-verify scale={scale}] {max(0, host_checks - counted_host_failures)}/{host_checks} checks match; '
            f'{counted_host_failures} failures; {host_out}'
        )
    finally:
        restore_macos_cursor(saved)
    print(f'{max(0, total_records - total_failures)}/{total_records} records match; {total_failures} failures')
    return int(bool(total_failures))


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

#!/usr/bin/env python3
"""Record, publish, or check Linux X11 Mouse.WarpCursorPosition, outside-window motion, and
locked/confined cursor behavior in windowed Play mode."""
import argparse
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

P = Path(__file__).resolve().parent
REPO = P.parents[2]
sys.path.insert(0, str(REPO / 'tests'))
from editor_runner import EditorJob, jsonl_complete, publish as publish_repeats, run_parallel, summary  # noqa: E402
from probe_paths import project_copy, reference_root, refresh_display_env, run_root  # noqa: E402
from compare import compare_fields, read  # noqa: E402

LAUNCHER = Path.home() / '.cache/compat/with-heavy-job'
OUT = 'values.jsonl'

# Unlocked/confined steps that land inside the X11 window (in Game View or border).
UNLOCKED_IN_STEPS = (
    'in1', 'in2', 'fracPosLow', 'fracPosHigh', 'fracNegLow', 'fracNegHigh',
    'outNegX', 'outNegY', 'outPosX', 'outPosY', 'backIn', 'samePos',
    'reenter', 'preConfined', 'confinedIn', 'confinedOutGV', 'preLock', 'afterUnlock',
)
# Unlocked/confined steps that land outside the entire X11 window (OS cursor moves; Unity freezes).
UNLOCKED_OUT_STEPS = ('outWindow', 'confinedOutWindow')
# Settled locked warp steps.
LOCKED_WARP_STEPS = ('lockedIn1', 'lockedIn2', 'lockedOut', 'lockedOutRoot')
ALL_WARP_STEPS = UNLOCKED_IN_STEPS + UNLOCKED_OUT_STEPS + LOCKED_WARP_STEPS

# Expected step-to-step displacements for consecutive unlocked in-window warps (independent of
# Editor Game View toolbar offset).
UNLOCKED_DISPLACEMENTS = (
    ('in1', 'in2', [120, 60]),
    ('in2', 'fracPosLow', [-60, -29]),
    ('fracPosLow', 'fracPosHigh', [0, 0]),
    ('fracPosHigh', 'fracNegLow', [-221, -141]),
    ('fracNegLow', 'fracNegHigh', [0, 0]),
    ('fracNegHigh', 'outNegX', [1, 110]),
    ('outNegX', 'outNegY', [160, -110]),
    ('outNegY', 'outPosX', [560, 170]),
    ('outPosX', 'outPosY', [-440, 260]),
    ('outPosY', 'backIn', [-80, -300]),
    ('backIn', 'samePos', [0, 0]),
    ('preConfined', 'confinedIn', [80, 40]),
    ('confinedIn', 'confinedOutGV', [480, 0]),
)


def reference_path():
    return reference_root(P) / 'linux-warp' / OUT


def env_for(out, *, mode_var='INPUTPLATFORM_LINUX_WARP', engine=False):
    env = refresh_display_env(os.environ)
    env['INPUTPLATFORM_OUT'] = str(out)
    env[mode_var] = '1'
    if engine:
        env['INPUTPLATFORM_ENGINE'] = '1'
    return env


def record(label):
    work = run_root(P, f'linux-warp-{label}')
    jobs = []
    for name in ('native1', 'native2'):
        out = work / name
        out.mkdir(parents=True)
        project = project_copy(P, work / 'projects' / name, package_cache=False)
        jobs.append(EditorJob(
            project, out / 'editor.log', out, env=env_for(out),
            private_display=True, screen='1920x1080x24', timeout=900,
            progress_files=[out / OUT], progress_timeout=480,
            label=f'inputplatform-linux-warp-{name}',
        ))
    results = run_parallel(jobs)
    for result in results:
        print(summary(result), flush=True)
    return int(any(result['exit_code'] != 0 or result.get('forced_exit') for result in results))


def publish(label):
    work = run_root(P, f'linux-warp-{label}')
    def write(target, first):
        target.mkdir(parents=True)
        shutil.copyfile(first / OUT, target / OUT)
    return publish_repeats(
        [work / 'native1', work / 'native2'],
        reference_root(P) / 'linux-warp',
        lambda d: [OUT],
        write,
        complete=[jsonl_complete(OUT, {'k': 'complete', 'v': True})],
        gpu=True,
    )


def _is_vec2(value):
    return (
        isinstance(value, list)
        and len(value) == 2
        and all(
            isinstance(c, (int, float)) and not isinstance(c, bool) and math.isfinite(c)
            for c in value
        )
    )


def _vec_close(a, b, tol=1e-4):
    return _is_vec2(a) and _is_vec2(b) and all(abs(x - y) <= tol for x, y in zip(a, b))


def _require_vec2(failures, label, source, key):
    if key not in source:
        return None
    val = source[key]
    if not _is_vec2(val):
        failures.append(f'{label}: {key}: malformed vec2 {val!r}')
        return None
    return val


def _geometry_dependent_keys():
    """Keys whose absolute values depend on Editor Game View toolbar/container origin.
    Every key listed here is still strictly checked for presence, finite vec2 structure,
    displacement/scaling invariants, and candidate exact values in compare_windowed()."""
    keys = {
        'sameFrameLock.next.mouse', 'sameFrameLock.next.x11', 'locked.centerX11',
        # preConfined jumps from the absolute root drag target (1570, 390) back into the window;
        # afterUnlock jumps from locked center (Editor container [700, 450] vs Unbound Game View
        # [320, 180]) to (150, 110). Both are checked strictly by formula below.
        'warp.preConfined.next.delta', 'warp.preConfined.next.legacyDelta',
        'warp.preConfined.next.axis', 'warp.preConfined.next.x11Delta',
        'warp.afterUnlock.next.delta', 'warp.afterUnlock.next.legacyDelta',
        'warp.afterUnlock.next.axis', 'warp.afterUnlock.next.x11Delta',
    }
    for name in ALL_WARP_STEPS:
        for phase in ('next', 'settled'):
            keys.add(f'warp.{name}.{phase}.legacy')
            keys.add(f'warp.{name}.{phase}.mouse')
            keys.add(f'warp.{name}.{phase}.x11')
    # Locked warp deltas depend on the Editor's constant Game View toolbar offset relative to lock
    # center; their relative displacements between locked warps, 0.25x legacy scaling, axis scaling,
    # and X11 root-screen clamping are checked strictly below.
    for name in LOCKED_WARP_STEPS:
        keys.add(f'warp.{name}.next.delta')
        keys.add(f'warp.{name}.next.legacyDelta')
        keys.add(f'warp.{name}.next.axis')
    return frozenset(keys)


def compare_windowed(reference, candidate):
    """Compare Linux X11 warp records strictly while accounting only for Editor window/toolbar origin."""
    excluded = _geometry_dependent_keys()
    # compare_fields checks missing/extra keys for ALL keys (including excluded) and exact equality
    # for every non-excluded key.
    failures = compare_fields(reference, candidate, excluded=excluded)

    # 1. Verify finite vec2 validity, legacy == mouse agreement, and next == settled agreement on
    #    every unlocked/confined step in both reference and candidate.
    for source_label, source in (('reference', reference), ('candidate', candidate)):
        for name in UNLOCKED_IN_STEPS + UNLOCKED_OUT_STEPS:
            for phase in ('next', 'settled'):
                lv = _require_vec2(failures, source_label, source, f'warp.{name}.{phase}.legacy')
                mv = _require_vec2(failures, source_label, source, f'warp.{name}.{phase}.mouse')
                _require_vec2(failures, source_label, source, f'warp.{name}.{phase}.x11')
                if lv is not None and mv is not None and lv != mv:
                    failures.append(f'{source_label}: warp.{name}.{phase}: legacy {lv} != mouse {mv}')
            for backend in ('legacy', 'mouse', 'x11'):
                nv = source.get(f'warp.{name}.next.{backend}')
                sv = source.get(f'warp.{name}.settled.{backend}')
                if _is_vec2(nv) and _is_vec2(sv) and nv != sv:
                    failures.append(f'{source_label}: warp.{name}.{backend}: next {nv} != settled {sv}')

    # 2. Verify exact step-to-step displacements (position and X11 OS cursor) for every
    #    unlocked/confined pair.
    for source_label, source in (('reference', reference), ('candidate', candidate)):
        for prev_name, cur_name, expected in UNLOCKED_DISPLACEMENTS:
            p0 = source.get(f'warp.{prev_name}.settled.mouse')
            p1 = source.get(f'warp.{cur_name}.next.mouse')
            if _is_vec2(p0) and _is_vec2(p1):
                got = [p1[0] - p0[0], p1[1] - p0[1]]
                if not _vec_close(got, expected):
                    failures.append(f'{source_label}: displacement {prev_name}->{cur_name}: expected {expected}, got {got}')
            x0 = source.get(f'warp.{prev_name}.settled.x11')
            x1 = source.get(f'warp.{cur_name}.next.x11')
            if _is_vec2(x0) and _is_vec2(x1):
                got_x11 = [x1[0] - x0[0], x1[1] - x0[1]]
                expected_x11 = [expected[0], -expected[1]]
                if not _vec_close(got_x11, expected_x11):
                    failures.append(f'{source_label}: x11 displacement {prev_name}->{cur_name}: expected {expected_x11}, got {got_x11}')

    # 3. Verify geometry-dependent transition deltas (preConfined from root drag end [1570, 390],
    #    afterUnlock from locked center) including finite vec2 checks on every excluded delta/axis/x11Delta.
    for source_label, source in (('reference', reference), ('candidate', candidate)):
        pc_md = _require_vec2(failures, source_label, source, 'warp.preConfined.next.delta')
        pc_ld = _require_vec2(failures, source_label, source, 'warp.preConfined.next.legacyDelta')
        pc_ax = _require_vec2(failures, source_label, source, 'warp.preConfined.next.axis')
        pc_xd = _require_vec2(failures, source_label, source, 'warp.preConfined.next.x11Delta')
        pc_x11 = source.get('warp.preConfined.next.x11')
        if pc_md is not None and pc_ld is not None and not _vec_close(pc_md, pc_ld):
            failures.append(f'{source_label}: warp.preConfined.next: delta {pc_md} != legacyDelta {pc_ld}')
        if pc_ld is not None and pc_ax is not None and not _vec_close(pc_ax, [pc_ld[0] * 0.1, pc_ld[1] * 0.1]):
            failures.append(f'{source_label}: warp.preConfined.next: axis {pc_ax} != 0.1 * legacyDelta {pc_ld}')
        if pc_md is not None and pc_xd is not None and not _vec_close(pc_xd, [pc_md[0], -pc_md[1]]):
            failures.append(f'{source_label}: warp.preConfined.next: x11Delta {pc_xd} != [delta.x, -delta.y] {[pc_md[0], -pc_md[1]]}')
        if pc_xd is not None and _is_vec2(pc_x11):
            expected_pc_xd = [pc_x11[0] - 1570.0, pc_x11[1] - 390.0]
            if not _vec_close(pc_xd, expected_pc_xd):
                failures.append(f'{source_label}: warp.preConfined.next.x11Delta expected {expected_pc_xd}, got {pc_xd}')

        au_md = _require_vec2(failures, source_label, source, 'warp.afterUnlock.next.delta')
        au_ld = _require_vec2(failures, source_label, source, 'warp.afterUnlock.next.legacyDelta')
        au_ax = _require_vec2(failures, source_label, source, 'warp.afterUnlock.next.axis')
        au_xd = _require_vec2(failures, source_label, source, 'warp.afterUnlock.next.x11Delta')
        au_x11 = source.get('warp.afterUnlock.next.x11')
        center_x11_au = source.get('locked.centerX11')
        if au_ld is not None and au_ax is not None and not _vec_close(au_ax, [au_ld[0] * 0.1, au_ld[1] * 0.1]):
            failures.append(f'{source_label}: warp.afterUnlock.next: axis {au_ax} != 0.1 * legacyDelta {au_ld}')
        if au_md is not None and au_xd is not None and not _vec_close(au_xd, [au_md[0], -au_md[1]]):
            failures.append(f'{source_label}: warp.afterUnlock.next: x11Delta {au_xd} != [delta.x, -delta.y] {[au_md[0], -au_md[1]]}')
        if au_xd is not None and _is_vec2(au_x11) and _is_vec2(center_x11_au):
            expected_au_xd = [au_x11[0] - center_x11_au[0], au_x11[1] - center_x11_au[1]]
            if not _vec_close(au_xd, expected_au_xd):
                failures.append(f'{source_label}: warp.afterUnlock.next.x11Delta expected {expected_au_xd}, got {au_xd}')

    # 4. Verify locked cursor invariants: mouse, legacy, and X11 pinned consistently, 0.25x legacy
    #    delta scaling, 0.1x axis scaling, exact relative displacements between locked warps
    #    (including outside-window lockedOut), and X11 root-screen left-edge clamping on
    #    lockedOutRoot (both X and Y components).
    for source_label, source in (('reference', reference), ('candidate', candidate)):
        center_mouse = _require_vec2(failures, source_label, source, 'sameFrameLock.next.mouse')
        center_x11_sf = _require_vec2(failures, source_label, source, 'sameFrameLock.next.x11')
        center_x11 = _require_vec2(failures, source_label, source, 'locked.centerX11')
        if center_x11_sf is not None and center_x11 is not None and center_x11_sf != center_x11:
            failures.append(f'{source_label}: sameFrameLock.next.x11 {center_x11_sf} != locked.centerX11 {center_x11}')
        # In the Editor reference, locked Input.mousePosition reports the GTK container center
        # (center_x11); in Unbound it reports the Game View center (center_mouse == [320, 180]).
        expected_locked_legacy = center_x11 if source_label == 'reference' else center_mouse
        for name in LOCKED_WARP_STEPS:
            for phase in ('next', 'settled'):
                lp = _require_vec2(failures, source_label, source, f'warp.{name}.{phase}.legacy')
                mp = _require_vec2(failures, source_label, source, f'warp.{name}.{phase}.mouse')
                xp = _require_vec2(failures, source_label, source, f'warp.{name}.{phase}.x11')
                if lp is not None and expected_locked_legacy is not None and lp != expected_locked_legacy:
                    failures.append(f'{source_label}: warp.{name}.{phase}.legacy {lp} != expected {expected_locked_legacy}')
                if mp is not None and center_mouse is not None and mp != center_mouse:
                    failures.append(f'{source_label}: warp.{name}.{phase}.mouse {mp} != center {center_mouse}')
                if xp is not None and center_x11 is not None and xp != center_x11:
                    failures.append(f'{source_label}: warp.{name}.{phase}.x11 {xp} != center {center_x11}')
            md = _require_vec2(failures, source_label, source, f'warp.{name}.next.delta')
            ld = _require_vec2(failures, source_label, source, f'warp.{name}.next.legacyDelta')
            ax = _require_vec2(failures, source_label, source, f'warp.{name}.next.axis')
            if md is not None and ld is not None:
                expected_ld = [md[0] * 0.25, md[1] * 0.25]
                if not _vec_close(ld, expected_ld):
                    failures.append(f'{source_label}: warp.{name}.next.legacyDelta expected 0.25*delta={expected_ld}, got {ld}')
            if ld is not None and ax is not None:
                expected_ax = [ld[0] * 0.1, ld[1] * 0.1]
                if not _vec_close(ax, expected_ax):
                    failures.append(f'{source_label}: warp.{name}.next.axis expected 0.1*legacyDelta={expected_ax}, got {ax}')
        d1 = source.get('warp.lockedIn1.next.delta')
        d2 = source.get('warp.lockedIn2.next.delta')
        dout = source.get('warp.lockedOut.next.delta')
        droot = source.get('warp.lockedOutRoot.next.delta')
        if _is_vec2(d1) and _is_vec2(d2):
            diff = [d2[0] - d1[0], d2[1] - d1[1]]
            if not _vec_close(diff, [120, 80]):
                failures.append(f'{source_label}: lockedIn2-lockedIn1 delta expected [120, 80], got {diff}')
        if _is_vec2(d1) and _is_vec2(dout):
            diff = [dout[0] - d1[0], dout[1] - d1[1]]
            if not _vec_close(diff, [-210, 0]):
                failures.append(f'{source_label}: lockedOut-lockedIn1 delta expected [-210, 0], got {diff}')
        if _is_vec2(droot) and _is_vec2(d1) and center_x11 is not None:
            expected_root = [-center_x11[0], d1[1]]
            if not _vec_close(droot, expected_root):
                failures.append(f'{source_label}: lockedOutRoot.next.delta expected {expected_root}, got {droot}')

    # 5. Candidate-specific exact Unbound checks: no toolbar offset (exact targets & center [320, 180]).
    exact_candidate = {
        'warp.in1.next.legacy': [120, 80],
        'warp.in2.next.legacy': [240, 140],
        'warp.fracPosLow.next.legacy': [180, 111],
        'warp.fracNegLow.next.legacy': [-41, -30],
        'warp.outNegX.next.legacy': [-40, 80],
        'warp.outNegY.next.legacy': [120, -30],
        'warp.outPosX.next.legacy': [680, 140],
        'warp.outPosY.next.legacy': [240, 400],
        'warp.backIn.next.legacy': [160, 100],
        'warp.reenter.next.legacy': [200, 180],
        'warp.preConfined.next.delta': [-1170, -50],
        'warp.preConfined.next.legacyDelta': [-1170, -50],
        'warp.preConfined.next.axis': [-117, -5],
        'warp.preConfined.next.x11Delta': [-1170, 50],
        'sameFrameLock.next.mouse': [320, 180],
        'warp.lockedIn1.next.legacy': [320, 180],
        'warp.lockedIn1.next.delta': [-140, -90],
        'warp.lockedIn2.next.delta': [-20, -10],
        'warp.lockedOut.next.delta': [-350, -90],
        'warp.afterUnlock.next.legacy': [150, 110],
        'warp.afterUnlock.next.delta': [-170, -70],
        'warp.afterUnlock.next.legacyDelta': [-170, -70],
        'warp.afterUnlock.next.axis': [-17, -7],
        'warp.afterUnlock.next.x11Delta': [-170, 70],
    }
    for key, expected in exact_candidate.items():
        if key in candidate and not _vec_close(candidate[key], expected):
            failures.append(f'candidate: {key}: expected exact {expected}, got {candidate[key]}')

    return failures


def verify_standalone(actual):
    """Verify bare 640x360 standalone window at (400, 200) on 1920x1080 private Xvfb."""
    expected = {
        'standalone.screen': [640, 360],
        'standalone.in1.legacy': [120, 80],
        'standalone.in1.mouse': [120, 80],
        'standalone.in1.x11': [520, 480],
        'standalone.in2.legacy': [240, 140],
        'standalone.in2.mouse': [240, 140],
        'standalone.in2.delta': [120, 60],
        'standalone.in2.legacyDelta': [120, 60],
        'standalone.in2.axis': [12, 6],
        'standalone.in2.x11': [640, 420],
        'standalone.frac.legacy': [180, 111],
        'standalone.frac.mouse': [180, 111],
        'standalone.outNegX.x11': [360, 480],
        'standalone.outNegX.frozen': True,
        'standalone.outNegX.delta': [0, 0],
        'standalone.outNegX.legacyDelta': [0, 0],
        'standalone.outNegY.x11': [520, 590],
        'standalone.outNegY.frozen': True,
        'standalone.outNegY.delta': [0, 0],
        'standalone.outNegY.legacyDelta': [0, 0],
        'standalone.outPosX.x11': [1080, 420],
        'standalone.outPosX.frozen': True,
        'standalone.outPosX.delta': [0, 0],
        'standalone.outPosX.legacyDelta': [0, 0],
        'standalone.outPosY.x11': [640, 160],
        'standalone.outPosY.frozen': True,
        'standalone.outPosY.delta': [0, 0],
        'standalone.outPosY.legacyDelta': [0, 0],
        'standalone.reenter.legacy': [200, 120],
        'standalone.reenter.mouse': [200, 120],
        'standalone.reenter.delta': [20, 9],
        'standalone.reenter.legacyDelta': [20, 9],
        'standalone.sameFrameLock.legacy': [320, 180],
        'standalone.sameFrameLock.mouse': [320, 180],
        'standalone.sameFrameLock.delta': [60, 30],
        'standalone.sameFrameLock.legacyDelta': [15, 7.5],
        'standalone.sameFrameLock.x11': [720, 380],
        'standalone.lockedOut.legacy': [320, 180],
        'standalone.lockedOut.mouse': [320, 180],
        'standalone.lockedOut.delta': [-350, -90],
        'standalone.lockedOut.legacyDelta': [-87.5, -22.5],
        'standalone.lockedOut.x11': [720, 380],
        'standalone.lockedMotion.delta': [16, 8],
        'standalone.lockedMotion.legacyDelta': [4, 2],
        'standalone.lockedMotion.axis': [0.4, 0.2],
        'standalone.lockedMotion.x11': [720, 380],
        'standalone.sameFrameUnlockOut.lock': 0,
        'standalone.sameFrameUnlockOut.x11': [360, 480],
        'standalone.visible.initial': True,
        'standalone.visible.whileLocked': True,
        'standalone.visible.afterUnlockFalse': False,
        'standalone.logs': [],
        'complete': True,
    }
    failures = []
    for key in sorted(expected.keys() | actual.keys()):
        if key not in expected:
            failures.append(f'standalone: {key}: unexpected extra key {actual[key]!r}')
        elif key not in actual:
            failures.append(f'standalone: {key}: missing')
        elif isinstance(expected[key], list) and len(expected[key]) == 2 and all(isinstance(v, (int, float)) for v in expected[key]):
            if not _vec_close(actual[key], expected[key]):
                failures.append(f'standalone: {key}: expected {expected[key]!r}, got {actual[key]!r}')
        elif actual[key] != expected[key]:
            failures.append(f'standalone: {key}: expected {expected[key]!r}, got {actual[key]!r}')
    return failures, len(expected)


def run_engine(cli, *, size, mode_var, mode_label):
    out = run_root(P, f'linux-warp-check-{mode_label}-{time.time_ns()}')
    out.mkdir(parents=True, exist_ok=True)
    project = project_copy(P, out / 'project', package_cache=True)
    prefix = [str(LAUNCHER), '--kind', 'engine-gpu'] if LAUNCHER.is_file() else []
    command = [
        *prefix, 'timeout', '900', sys.executable,
        str(REPO / 'tests/private_display.py'), '--screen', '1920x1080x24', '--gpu', '--',
        str(Path(cli).resolve()), 'run', '-p', str(project), '--no-watch', '--size', size, '--frames', '1800',
    ]
    env = env_for(out, mode_var=mode_var, engine=True)
    with (out / 'unbound.log').open('w') as log:
        result = subprocess.run(command, env=env, stdout=log, stderr=subprocess.STDOUT, cwd=REPO)
    return result.returncode, out


def check(cli):
    if sys.platform != 'linux':
        print('0/0 records match; Linux X11 warp probe not applicable on this OS')
        return 0
    ref = read(reference_path())
    total_records = len(ref)
    total_failures = 0

    rc, out = run_engine(cli, size='1200x680', mode_var='INPUTPLATFORM_LINUX_WARP', mode_label='parity')
    failures = []
    if rc != 0:
        failures.append(f'parity: engine exit {rc}, see {out / "unbound.log"}')
    if (out / OUT).is_file():
        try:
            actual = read(out / OUT)
            failures.extend(compare_windowed(ref, actual))
        except (OSError, ValueError, KeyError, IndexError) as error:
            failures.append(f'parity: invalid capture: {error}')
    elif rc == 0:
        failures.append(f'parity: missing {out / OUT}')
    for failure in failures:
        print(f'FAIL {failure}')
    total_failures += len(failures)
    print(f'[parity] {max(0, len(ref) - len(failures))}/{len(ref)} records match; {len(failures)} failures; {out}')

    s_rc, s_out = run_engine(cli, size='640x360', mode_var='INPUTPLATFORM_LINUX_WARP_STANDALONE', mode_label='standalone')
    standalone_total = 53
    total_records += standalone_total
    s_failures = []
    if s_rc != 0:
        s_failures.append(f'standalone: engine exit {s_rc}, see {s_out / "unbound.log"}')
    if (s_out / OUT).is_file():
        try:
            s_actual = read(s_out / OUT)
            v_failures, standalone_total = verify_standalone(s_actual)
            total_records = len(ref) + standalone_total
            s_failures.extend(v_failures)
        except (OSError, ValueError, KeyError, IndexError) as error:
            s_failures.append(f'standalone: invalid capture: {error}')
    elif s_rc == 0:
        s_failures.append(f'standalone: missing {s_out / OUT}')
    for failure in s_failures:
        print(f'FAIL {failure}')
    total_failures += len(s_failures)
    print(f'[standalone] {max(0, standalone_total - len(s_failures))}/{standalone_total} checks match; {len(s_failures)} failures; {s_out}')

    print(f'{max(0, total_records - total_failures)}/{total_records} records match; {total_failures} failures')
    return int(bool(total_failures))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=['editor', 'publish', 'check'])
    parser.add_argument('--release', default='6000.0.71f1')
    parser.add_argument('--label')
    parser.add_argument('--cli', default=os.environ.get('UNBOUND') or os.environ.get('UNBOUND_CLI'))
    a = parser.parse_args()
    os.environ['UNBOUND_PROBE_UNITY_VERSION'] = a.release
    if a.command == 'check':
        cli = a.cli or str(REPO / 'target/release/unbound')
        return check(cli)
    if sys.platform != 'linux':
        raise SystemExit('linux_warp.py editor/publish require Linux')
    if not a.label:
        parser.error(f'{a.command} requires --label')
    if a.command == 'editor':
        return record(a.label)
    return publish(a.label)


if __name__ == '__main__':
    sys.exit(main())

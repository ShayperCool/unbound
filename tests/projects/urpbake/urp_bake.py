#!/usr/bin/env python3
"""URP baked GI probe (Q677 Slice 2b): measures Lightmapping.Bake() across URP 17 scenes
covering InverseSquared point falloff, AnalyticAndInnerAngle spot falloff, area lights through
URP's RequestLightsDelegate, CombinedDirectional, Shadowmask, Subtractive, compressed lightmaps,
LightProbeGroups, environment-only bakes, soft shadows, and linear color temperature."""
import argparse
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys

PROBE = Path(__file__).resolve().parent
REPO = PROBE.parents[2]
sys.path.insert(0, str(REPO/'tests'))
sys.dont_write_bytecode = True
import baked_files  # noqa: E402
import editor_runner  # noqa: E402
from probe_paths import private_label, project_copy, reference_root, run_root  # noqa: E402
sys.path.insert(0, str(REPO/'tests/projects/bakedbuffers'))
from bake_buffers import read_exr  # noqa: E402

WORK = run_root(PROBE, 'urpbake')
SCENES = [
    'UrpPoint',
    'UrpSpot',
    'UrpArea',
    'UrpDirectional',
    'UrpShadowmask',
    'UrpSubtractive',
    'UrpCompressed',
    'UrpEnvOnly',
    'UrpSoft',
]
EXR_TOLERANCE = 3.5e-3
PNG_TOLERANCE = 2
DATA_TOLERANCE = 2e-3
CUBE_TOLERANCE = 2e-2


def read_floats(data):
    from array import array
    a = array('f')
    a.frombytes(data)
    if sys.byteorder != 'little':
        a.byteswap()
    return a


def cube_difference(got, want, size, tol=CUBE_TOLERANCE):
    """Compare every mip level and face of a reflection cubemap (as in bakeenvironment)."""
    if len(got) != len(want):
        return f'{len(got)} values, expected {len(want)}'
    problems, at, level = [], 0, 0
    while at < len(want):
        side = max(1, size >> level)
        count = 6 * side * side * 4
        if at + count > len(want):
            return f'truncated at mip {level}'
        g = got[at:at + count]
        w = want[at:at + count]
        peak = max((abs(v) for v in w), default=0.0)
        limit = tol * max(1.0, peak)
        worst = 0.0
        bad = 0
        for gv, wv in zip(g, w):
            d = abs(gv - wv)
            if not math.isfinite(gv) or d > limit:
                bad += 1
                worst = max(worst, d)
        if bad:
            problems.append(f'mip {level}: {bad}/{count} values exceed {limit:.4g} (worst {worst:.4g})')
        at += count
        level += 1
    return '; '.join(problems) if problems else None


def exr_header(data):
    """An OpenEXR file's magic, version and attributes (for ReflectionProbe-0.exr)."""
    import struct
    at = 8
    while data[at] != 0:
        at = data.index(b'\0', at) + 1
        at = data.index(b'\0', at) + 1
        size, = struct.unpack_from('<i', data, at)
        at += 4 + size
    return data[:at + 1]


def image_diff(name, ref_bytes, got_bytes, exr_tol, png_tol):
    if name.startswith('ReflectionProbe-') and name.endswith('.exr'):
        rh, gh = exr_header(ref_bytes), exr_header(got_bytes)
        if rh != gh:
            return f'EXR header differs ({len(gh)} vs {len(rh)} bytes)'
        return None
    if name.endswith('.exr'):
        return exr_diff(ref_bytes, got_bytes, tol=exr_tol)
    return baked_files.image_difference(got_bytes, ref_bytes, png_tol)


def cli():
    return os.environ.get('UNBOUND_CLI') or os.environ.get('UNBOUND') or str(REPO/'target/release/unbound')


def editor(out, method, env, label, *, vulkan=False):
    job = editor_runner.EditorJob(out/'project', out/'editor.log', out, ['-executeMethod', method],
                                  batch=True, graphics=True, vulkan=vulkan, env=env, timeout=1800, label='urpbake-' + label)
    result = editor_runner.run(job)
    print(editor_runner.summary(result))
    return int(result.get('exit_code') != 0 or bool(result.get('forced_exit')))


def create(force=False):
    target = PROBE/'Assets/Scenes'
    if not force and any(target.glob('*.unity')):
        sys.exit(f'refusing to overwrite {target}')
    out = WORK/private_label('create')
    project_copy(PROBE, out/'project', package_cache=False)
    if editor(out, 'UrpBakeSetup.Create', {}, 'create'):
        return 1
    for path in sorted((out/'project/Assets/Scenes').iterdir()):
        if force or not (target/path.name).exists():
            shutil.copy2(path, target/path.name)
    return 0


def native(label, only=None):
    out = WORK/label
    if out.exists():
        sys.exit(f'refusing to overwrite {out}')
    project_copy(PROBE, out/'project', package_cache=False)
    (out/'raw').mkdir()
    env = {'URPBAKE_OUT': str(out/'raw')}
    if only:
        env['URPBAKE_ONLY'] = only
    code = editor(out, 'UrpBakeRecord.Record', env, label, vulkan=True)
    if code or not (out/'raw/summary.txt').is_file():
        return code or 1
    return 0


def engine(label, only=None):
    out = WORK/label
    if out.exists():
        shutil.rmtree(out)
    project = out/'project'
    project_copy(PROBE, project, package_cache=False)
    (project/'Assets/Editor/UrpBakeTestEntry.cs').write_text(
        'using NUnit.Framework;\n'
        'public static class UrpBakeTestEntry { [Test] public static void Run() { UrpBakeRecord.Record(); } }\n'
    )
    (out/'raw').mkdir()
    env = os.environ.copy()
    env['URPBAKE_OUT'] = str(out/'raw')
    env['URPBAKE_NO_EXIT'] = '1'
    if only:
        env['URPBAKE_ONLY'] = only
    cmd = [cli(), 'test', '--graphics', '-p', str(project), '--filter', 'UrpBakeTestEntry.Run']
    r = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=600)
    (out/'unbound.log').write_text(r.stdout + r.stderr)
    if r.returncode != 0 or not (out/'raw/summary.txt').is_file():
        print(f'unbound failed ({r.returncode}); log: {out/"unbound.log"}')
        print((r.stdout + r.stderr)[-2000:])
        return r.returncode or 1
    return 0


def exr_diff(ref_bytes, got_bytes, tol=EXR_TOLERANCE):
    rw, rh, rch = read_exr(ref_bytes)
    gw, gh, gch = read_exr(got_bytes)
    if (rw, rh) != (gw, gh):
        return f'size expected={rw}x{rh} actual={gw}x{gh}'
    if sorted(rch) != sorted(gch):
        return f'channels expected={sorted(rch)} actual={sorted(gch)}'
    alpha = rch.get('A')
    got_alpha = gch.get('A')
    bad = 0
    worst = 0.0
    for i in range(rw * rh):
        ra = alpha[i] if alpha is not None else 1.0
        ga = got_alpha[i] if got_alpha is not None else 1.0
        if (ra > 0.5) != (ga > 0.5):
            bad += 1
            continue
        if ra <= 0.5:
            continue
        for c in ('R', 'G', 'B'):
            if c in rch:
                rv, gv = rch[c][i], gch[c][i]
                limit = tol * max(1.0, abs(rv))
                d = abs(rv - gv)
                if not math.isfinite(gv) or d > limit:
                    bad += 1
                    worst = max(worst, d / max(1.0, abs(rv)))
                    break
    if bad:
        return f'{bad} occupied texels exceed tol {tol} (max rel diff {worst:.6f})'
    return None


def decode_scene(scene_dir, scene_name):
    folder = scene_dir/'written/Assets/Scenes'/scene_name
    if not folder.is_dir():
        raise FileNotFoundError(f'missing {folder}')
    log_text = (scene_dir/'log.txt').read_text()
    ld_path = folder/'LightingData.asset'
    ld = baked_files._by_renderer(baked_files.lighting_data_fields(ld_path, folder, cli())) if ld_path.is_file() else None
    images = {}
    metas = {}
    folder_meta = folder.parent/f'{scene_name}.meta'
    if folder_meta.is_file():
        metas[f'{scene_name}.meta'] = baked_files.normalized(f'{scene_name}.meta', folder_meta.read_bytes(), folder).decode('utf-8', errors='replace')
    for path in sorted(folder.iterdir()):
        if not path.is_file():
            continue
        name = path.name
        if name.endswith('.exr') or name.endswith('.png'):
            images[name] = path.read_bytes()
        elif name.endswith('.meta'):
            metas[name] = baked_files.normalized(name, path.read_bytes(), folder).decode('utf-8', errors='replace')
    cube = None
    if (scene_dir/'cube.f32').is_file() and (scene_dir/'cube_size.txt').is_file():
        cube = (int((scene_dir/'cube_size.txt').read_text().strip()), (scene_dir/'cube.f32').read_bytes())
    return log_text, ld, images, metas, cube


def compare_dirs(ref_root, got_raw, only=None):
    import zlib
    selected = [s for s in SCENES if not only or s in only.split(',')]
    failures = []
    passed = 0
    for name in selected:
        rdir = ref_root/name
        gdir = got_raw/'scenes'/name
        if not gdir.is_dir():
            failures.append(f'{name}: missing output directory')
            continue
        g_log, g_ld, g_imgs, g_metas, g_cube = decode_scene(gdir, name)
        r_log = (rdir/'log.txt').read_text()
        r_ld = json.loads((rdir/'lighting_data.json').read_text()) if (rdir/'lighting_data.json').is_file() else None
        r_metas = json.loads((rdir/'metas.json').read_text()) if (rdir/'metas.json').is_file() else {}
        r_imgs = {p.name: p.read_bytes() for p in sorted(rdir.iterdir()) if p.suffix in ('.exr', '.png')}
        r_cube = None
        if (rdir/'cube.f32.z').is_file() and (rdir/'cube_size.txt').is_file():
            r_cube = (int((rdir/'cube_size.txt').read_text().strip()), zlib.decompress((rdir/'cube.f32.z').read_bytes()))
        scene_errs = []
        if g_log != r_log:
            scene_errs.append(f'log differs:\n  want: {r_log.splitlines()}\n  got:  {g_log.splitlines()}')
        if (r_ld is None) != (g_ld is None):
            scene_errs.append(f'LightingData presence differs: want={r_ld is not None} got={g_ld is not None}')
        elif r_ld is not None:
            d = baked_files.lighting_data_difference(g_ld, r_ld, DATA_TOLERANCE)
            if d:
                scene_errs.append(f'LightingData: {d}')
        if sorted(r_metas) != sorted(g_metas):
            scene_errs.append(f'meta files differ: want={sorted(r_metas)} got={sorted(g_metas)}')
        else:
            for mname, rtext in r_metas.items():
                if g_metas[mname] != rtext:
                    scene_errs.append(f'meta {mname} differs')
        if sorted(r_imgs) != sorted(g_imgs):
            scene_errs.append(f'images differ: want={sorted(r_imgs)} got={sorted(g_imgs)}')
        else:
            for iname, rbytes in r_imgs.items():
                d = image_diff(iname, rbytes, g_imgs[iname], EXR_TOLERANCE, PNG_TOLERANCE)
                if d:
                    scene_errs.append(f'image {iname}: {d}')
        if (r_cube is None) != (g_cube is None):
            scene_errs.append(f'reflection cube presence differs: want={r_cube is not None} got={g_cube is not None}')
        elif r_cube is not None:
            if r_cube[0] != g_cube[0]:
                scene_errs.append(f'reflection cube size differs: want={r_cube[0]} got={g_cube[0]}')
            else:
                cd = cube_difference(read_floats(g_cube[1]), read_floats(r_cube[1]), r_cube[0])
                if cd:
                    scene_errs.append(f'reflection cube: {cd}')
        if scene_errs:
            failures.append(f'{name}:\n  ' + '\n  '.join(scene_errs))
        else:
            passed += 1
    if failures:
        print(f'FAIL: {passed}/{len(selected)} scenes match')
        for f in failures:
            print(f)
        return 1
    print(f'PASS: {passed}/{len(selected)} URP baked GI scenes match reference')
    return 0


def publish(label1, label2, release, only=None):
    import zlib
    raw1 = WORK/label1/'raw'
    raw2 = WORK/label2/'raw'
    ref = PROBE/'Reference'/f'unity-{release}'
    selected = [s for s in SCENES if not only or s in only.split(',')]
    if not only and ref.exists():
        shutil.rmtree(ref)
    ref.mkdir(parents=True, exist_ok=True)
    for name in selected:
        l1, ld1, imgs1, metas1, cube1 = decode_scene(raw1/'scenes'/name, name)
        l2, ld2, imgs2, metas2, cube2 = decode_scene(raw2/'scenes'/name, name)
        if l1 != l2:
            sys.exit(f'{name}: log.txt differs between repeats')
        if metas1 != metas2:
            sys.exit(f'{name}: metas differ between repeats')
        if sorted(imgs1) != sorted(imgs2):
            sys.exit(f'{name}: image sets differ between repeats')
        d = baked_files.lighting_data_difference(ld1, ld2, 1e-4)
        if d:
            sys.exit(f'{name}: LightingData differs between repeats: {d}')
        for iname in imgs1:
            err = image_diff(iname, imgs1[iname], imgs2[iname], 1e-4, 1)
            if err:
                sys.exit(f'{name}: {iname} differs between repeats: {err}')
        if (cube1 is None) != (cube2 is None):
            sys.exit(f'{name}: cube presence differs between repeats')
        if cube1 is not None:
            if cube1[0] != cube2[0]:
                sys.exit(f'{name}: cube size differs between repeats')
            cerr = cube_difference(read_floats(cube1[1]), read_floats(cube2[1]), cube1[0], tol=1e-3)
            if cerr:
                sys.exit(f'{name}: cube differs between repeats: {cerr}')
        sref = ref/name
        if sref.exists():
            shutil.rmtree(sref)
        sref.mkdir()
        (sref/'log.txt').write_text(l1)
        if ld1 is not None:
            (sref/'lighting_data.json').write_text(json.dumps(ld1, indent=2, sort_keys=True) + '\n')
        (sref/'metas.json').write_text(json.dumps(metas1, indent=2, sort_keys=True) + '\n')
        for iname, data in imgs1.items():
            (sref/iname).write_bytes(data)
        if cube1 is not None:
            (sref/'cube_size.txt').write_text(f'{cube1[0]}\n')
            (sref/'cube.f32.z').write_bytes(zlib.compress(cube1[1], 6))
    print(f'published {len(selected)} scenes to {ref}')
    return 0


def main():
    p = argparse.ArgumentParser()
    sub = p.add_subparsers(dest='cmd', required=True)
    cr = sub.add_parser('create')
    cr.add_argument('--force', action='store_true')
    n = sub.add_parser('native')
    n.add_argument('--label', required=True)
    n.add_argument('--only', default=None)
    pub = sub.add_parser('publish')
    pub.add_argument('label1')
    pub.add_argument('label2')
    pub.add_argument('--release', default='6000.0.71f1')
    pub.add_argument('--only', default=None)
    e = sub.add_parser('engine')
    e.add_argument('--label', required=True)
    e.add_argument('--only', default=None)
    c = sub.add_parser('compare')
    c.add_argument('--label', required=True)
    c.add_argument('--release', default='6000.0.71f1')
    c.add_argument('--only', default=None)
    chk = sub.add_parser('check')
    chk.add_argument('--release', default='6000.0.71f1')
    chk.add_argument('--only', default=None)
    args = p.parse_args()
    if args.cmd == 'create':
        return create(args.force)
    if args.cmd == 'native':
        return native(args.label, args.only)
    if args.cmd == 'publish':
        return publish(args.label1, args.label2, args.release, args.only)
    if args.cmd == 'engine':
        return engine(args.label, args.only)
    if args.cmd == 'compare':
        return compare_dirs(PROBE/'Reference'/f'unity-{args.release}', WORK/args.label/'raw', args.only)
    if args.cmd == 'check':
        label = private_label('check')
        rc = engine(label, args.only)
        if rc:
            return rc
        return compare_dirs(PROBE/'Reference'/f'unity-{args.release}', WORK/label/'raw', args.only)
    return 0


if __name__ == '__main__':
    sys.exit(main())

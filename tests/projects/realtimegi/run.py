#!/usr/bin/env python3
"""Precomputed realtime global illumination probe.

    run.py setup                              # Editor: (re)make the scenes and precompute them in a copy, copy them back
    run.py setup-systems                      # Editor: add the RoomSystems scene alone
    run.py setup-baked-environment            # Editor: add the RoomBakedEnvironment scene alone
    run.py setup-charts                       # Editor: add the RoomCharts scene alone
    run.py setup-auto                         # Editor: add the RoomAuto scene alone
    run.py setup-turned                       # Editor: add the RoomTurned scene alone
    run.py setup-holes                        # Editor: add the RoomHoles scene alone
    run.py setup-curved                       # Editor: add the RoomCurved scene alone
    run.py setup-rounding                     # Editor: add the RoomRounding scene alone
    run.py setup-small                        # Editor: add the RoomSmall scene alone
    run.py setup-edge                         # Editor: add the RoomEdge scene alone
    run.py record --label native1             # Editor capture (GPU, through the job pool)
    run.py publish native1 native2            # two identical captures become Reference/unity-<version>/
    run.py gate --label gate-1                # engine run compared with Reference/ (the land gate)
    run.py record|publish|gate --pipeline urp # the same project drawn by URP: its own reference set, Reference/unity-<version>/urp
    run.py record|publish|gate --color-space gamma # the same project in the gamma color space: Reference/unity-<version>/gamma
    run.py record|publish|gate --pipeline urp --color-space gamma # URP's sequence in a gamma-space project: Reference/unity-<version>/urp-gamma
    run.py record|publish|gate --linear-intensity # built-in, lights in linear intensity: Reference/unity-<version>/linear-intensity
    run.py record|publish|gate --linear-intensity --color-space gamma # built-in, lights in linear intensity in a gamma-space project: Reference/unity-<version>/linear-intensity-gamma
    run.py setup-bake                         # Editor: add the RoomBake and RoomBakeLoaded scenes (no lighting data, bake on load)
    run.py record|publish|gate --bake         # RoomBake opened (baked when it opens), then RoomBakeLoaded loaded: Reference/unity-<version>/bake
    run.py record|publish|gate --edge         # RoomEdge + RoomSystems directional runtime switch: Reference/unity-<version>/edge

The release is $UNBOUND_PROBE_UNITY_VERSION (default 6000.0.71f1). Run output stays under
$XDG_CACHE_HOME/unbound/validation/runs/realtimegi/<label>/.
"""
import argparse
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

PROBE = Path(__file__).resolve().parent
REPO = PROBE.parents[2]
sys.path.insert(0, str(PROBE.parents[1]))
from probe_paths import cache_artifact_path, reference_root, run_root, unity_version  # noqa: E402
import editor_runner  # noqa: E402

HEAVY = Path.home()/'.cache/compat/with-heavy-job'
OUT = 'values.jsonl'
END = {'case': 'end'}
MADE = ('Scenes', 'Settings')


# The scriptable render pipeline a run can give the project (`--pipeline`): its package, and the
# pipeline assets and graphics settings of the probe that owns them.
PIPELINES = {'urp': {'package': ('com.unity.render-pipelines.universal', '17.0.4'),
                     'modules': ('com.unity.modules.physics', 'com.unity.modules.terrain'),
                     'project': PROBE.parent/'urp',
                     'assets': ('Assets/Settings/ProbeURP.asset', 'Assets/Settings/ProbeRenderer.asset',
                                'Assets/UniversalRenderPipelineGlobalSettings.asset', 'Assets/DefaultVolumeProfile.asset')}}


# The color space a run can give the project (`--color-space`): PlayerSettings' m_ActiveColorSpace.
COLOR_SPACES = {'gamma': 0}

# The run that opens RoomBake, which has no lighting data and asks for a bake when the Editor opens
# it (`--bake`): the Editor's bake of it, Unbound's own precompute of it. Where the renderers lie
# in the atlas is each one's choice, so their places are not compared; each renderer's lightmap
# is, in its own realtime lightmap UV space (`.rlm`).
BAKE = 'bake'
EDGE = 'edge'

# The built-in pipeline with GraphicsSettings' lightsUseLinearIntensity (`--linear-intensity`): the
# light cases alone (RealtimeGIProbe.LinearIntensity), Reference/unity-<version>/linear-intensity.
LINEAR_INTENSITY = 'linear-intensity'


def variant(pipeline=None, color_space=None, bake=False, linear_intensity=False, edge=False):
    """How a run's project or sequence differs from the committed one, if it does: a pipeline, a
    color space, both ('urp-gamma': the pipeline's sequence in that color space), the bake, the
    edge-cases sequence, or linear light intensity (in linear or gamma color space)."""
    if bake and (pipeline or color_space or linear_intensity or edge):
        raise SystemExit('--bake cannot be combined with other variants')
    if edge and (pipeline or color_space or linear_intensity):
        raise SystemExit('--edge is recorded alone')
    if linear_intensity and pipeline:
        raise SystemExit('--linear-intensity with --pipeline is not recorded (a render pipeline sets it itself)')
    if edge:
        return EDGE
    parts_list = [pipeline, LINEAR_INTENSITY if linear_intensity else None, color_space]
    return '-'.join(part for part in parts_list if part) or (BAKE if bake else None)


def parts(variant):
    """The pipeline and color space of a variant (None for what it does not change)."""
    names = variant.split('-') if variant and variant not in (BAKE, EDGE, LINEAR_INTENSITY) else []
    return (next((name for name in names if name in PIPELINES), None),
            next((name for name in names if name in COLOR_SPACES), None))


def copy_project(target, variant=None):
    if target.exists():
        raise SystemExit(f'refusing to overwrite {target}')
    for folder in ('Assets', 'Packages', 'ProjectSettings'):
        shutil.copytree(PROBE/folder, target/folder)
    (target/'ProjectSettings/ProjectVersion.txt').write_text('m_EditorVersion: '+unity_version()+'\n')
    pipeline, color_space = parts(variant)
    if variant and (variant == LINEAR_INTENSITY or variant.startswith(LINEAR_INTENSITY + '-')):
        graphics = target/'ProjectSettings/GraphicsSettings.asset'
        text = graphics.read_text()
        off = '  m_LightsUseLinearIntensity: 0\n'
        if text.count(off) != 1:
            raise SystemExit(f'{graphics}: expected one m_LightsUseLinearIntensity: 0')
        graphics.write_text(text.replace(off, '  m_LightsUseLinearIntensity: 1\n'))
    if color_space:
        settings = target/'ProjectSettings/ProjectSettings.asset'
        text = settings.read_text()
        linear = '  m_ActiveColorSpace: 1\n'
        if text.count(linear) != 1:
            raise SystemExit(f'{settings}: expected one linear m_ActiveColorSpace')
        settings.write_text(text.replace(linear, f'  m_ActiveColorSpace: {COLOR_SPACES[color_space]}\n'))
    if pipeline:
        # The same project drawn by the pipeline: its package, its assets (with their GUIDs) and
        # the graphics settings that name them.
        made = PIPELINES[pipeline]
        manifest = json.loads((target/'Packages/manifest.json').read_text())
        manifest['dependencies'][made['package'][0]] = made['package'][1]
        manifest['dependencies'].update({module: '1.0.0' for module in made['modules']})
        (target/'Packages/manifest.json').write_text(json.dumps(manifest, indent=2)+'\n')
        (target/'Assets/Pipeline').mkdir()
        for asset in made['assets']:
            for name in (asset, asset+'.meta'):
                shutil.copy2(made['project']/name, target/'Assets/Pipeline'/Path(name).name)
        shutil.copy2(made['project']/'ProjectSettings/GraphicsSettings.asset', target/'ProjectSettings/GraphicsSettings.asset')
    return target


def reference(variant=None):
    """The reference set: the committed project's, or a variant's own beside it."""
    return reference_root(PROBE)/variant if variant else reference_root(PROBE)


def work(label):
    return cache_artifact_path(run_root(PROBE, label))


def outputs(directory):
    """The capture's files: values.jsonl, then every atlas, directionality and frame it wrote."""
    directory = Path(directory)
    names = sorted(p.name for p in directory.iterdir() if p.suffix in ('.atlas', '.dir', '.png', '.rlm'))
    return [OUT, *names]


def expected(variant=None):
    """Atlas and frame names the probe writes (from the committed reference when present)."""
    committed = reference(variant)
    return outputs(committed)[1:] if committed.is_dir() else []


def complete(directory, variant=None):
    problem = editor_runner.jsonl_complete(OUT, END)(directory)
    if problem:
        return problem
    missing = [name for name in expected(variant) if not (Path(directory)/name).is_file()]
    return f'missing {missing}' if missing else None


def setup(label):
    """Runs RealtimeGISetup.Create in a copy, then copies the made scenes, settings and data back."""
    out = work(label)
    project = out/'project'
    copy_project(project)
    for made in MADE:
        shutil.rmtree(project/'Assets'/made, ignore_errors=True)
        (project/'Assets'/(made+'.meta')).unlink(missing_ok=True)
    job = editor_runner.EditorJob(project, out/'editor.log', out, ['-executeMethod', 'RealtimeGISetup.Create'],
                                  batch=True, graphics=True, timeout=3600, label='realtimegi-'+label)
    result = editor_runner.run(job)
    print(editor_runner.summary(result))
    if result.get('exit_code') != 0:
        return 1
    for made in (*MADE, 'Scripts', 'Editor', 'Shaders'):
        shutil.rmtree(PROBE/'Assets'/made, ignore_errors=True)
        shutil.copytree(project/'Assets'/made, PROBE/'Assets'/made)
        shutil.copy2(project/'Assets'/(made+'.meta'), PROBE/'Assets'/(made+'.meta'))
    for name in ('EditorBuildSettings.asset', 'GraphicsSettings.asset'):
        shutil.copy2(project/'ProjectSettings'/name, PROBE/'ProjectSettings'/name)
    return 0


# The scenes added to the made ones one at a time: the mode's name, the scene and what makes it.
ADDED = {'setup-systems': ('RoomSystems', 'RealtimeGISetup.CreateSystems'),
         'setup-baked-environment': ('RoomBakedEnvironment', 'RealtimeGISetup.CreateBakedEnvironment'),
         'setup-charts': ('RoomCharts', 'RealtimeGISetup.CreateCharts'),
         'setup-auto': ('RoomAuto', 'RealtimeGISetup.CreateAuto'),
         'setup-turned': ('RoomTurned', 'RealtimeGISetup.CreateTurned'),
         'setup-holes': ('RoomHoles', 'RealtimeGISetup.CreateHoles'),
         'setup-curved': ('RoomCurved', 'RealtimeGISetup.CreateCurved'),
         'setup-rounding': ('RoomRounding', 'RealtimeGISetup.CreateRounding'),
         'setup-small': ('RoomSmall', 'RealtimeGISetup.CreateSmall'),
         'setup-edge': ('RoomEdge', 'RealtimeGISetup.CreateEdge'),
         'setup-bake': ('RoomBake', 'RealtimeGISetup.CreateBake')}


def setup_scene(label, scene, method):
    """Runs `method` in a copy, then copies the scene it adds, its settings and the build settings
    back (the other scenes stay as they are)."""
    out = work(label)
    project = out/'project'
    copy_project(project)
    job = editor_runner.EditorJob(project, out/'editor.log', out, ['-executeMethod', method],
                                  batch=True, graphics=True, timeout=3600, label='realtimegi-'+label)
    result = editor_runner.run(job)
    print(editor_runner.summary(result))
    if result.get('exit_code') != 0:
        return 1
    for made in MADE:
        for path in (project/'Assets'/made).iterdir():
            if path.name.startswith(scene):
                target = PROBE/'Assets'/made/path.name
                if path.is_dir():
                    shutil.rmtree(target, ignore_errors=True)
                    shutil.copytree(path, target)
                else:
                    shutil.copy2(path, target)
    shutil.copy2(project/'ProjectSettings'/'EditorBuildSettings.asset', PROBE/'ProjectSettings'/'EditorBuildSettings.asset')
    return 0


def record(label, variant=None):
    out = work(label)
    project = copy_project(out/'project', variant)
    if variant == BAKE:
        method, env = ('RealtimeGIRunner.RecordBake', {'REALTIME_GI_BAKE': '1'})
    elif variant == EDGE:
        method, env = ('RealtimeGIRunner.Record', {'REALTIME_GI_EDGE': '1'})
    else:
        method, env = ('RealtimeGIRunner.Record', {})
    job = editor_runner.EditorJob(project, out/'editor.log', out, ['-executeMethod', method],
                                  batch=True, graphics=True, env={'REALTIME_GI_OUT': str(out), **env},
                                  timeout=1800, label='realtimegi-'+label)
    print(editor_runner.summary(editor_runner.run(job)))
    problem = editor_runner.result_problem(out, gpu=True) or complete(out, variant)
    if problem:
        print(f'capture {label}: {problem}', file=sys.stderr)
        return 1
    return 0


def publish(labels, variant=None):
    target = reference(variant)

    def write(path, source):
        path.mkdir(parents=True)
        for name in outputs(source):
            shutil.copy2(source/name, path/name)
    return editor_runner.publish([work(label) for label in labels], target, outputs, write,
                                 complete=[lambda directory: complete(directory, variant)], gpu=True)


def gate(label, frames, variant=None):
    out = work(label)
    if out.exists():
        raise SystemExit(f'refusing to overwrite {out}')
    out.mkdir(parents=True)
    project = copy_project(out/'project', variant)
    cli = os.environ.get('UNBOUND_CLI') or os.environ.get('UNBOUND') or str(REPO/'target/release/unbound')
    env = {**os.environ, 'REALTIME_GI_OUT': str(out/'engine')}
    command = [str(HEAVY), '--kind', 'engine-gpu', 'timeout', '1500', cli, 'run', '-p', str(project),
               '--no-watch', '--frames', str(frames), '--size', '320x180']
    compare = []
    if variant == BAKE:
        # Unbound opens RoomBake as the Editor did.
        env['REALTIME_GI_BAKE'] = '1'
        command += ['--scene', 'Assets/Scenes/RoomBake.unity']
        compare = ['--own-layout']
    elif variant == EDGE:
        env['REALTIME_GI_EDGE'] = '1'
    with (out/'engine.log').open('w') as log:
        code = subprocess.run(command, env=env, stdout=log, stderr=subprocess.STDOUT).returncode
    print(f'engine exit {code}; log {out}/engine.log')
    return subprocess.run([sys.executable, str(PROBE/'compare.py'), str(reference(variant)),
                           str(out/'engine'), *compare]).returncode


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('mode', choices=['setup', *ADDED, 'record', 'publish', 'gate'])
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label', default='current')
    # Enough frames for every case to converge (each waits at least 360) and the run to end itself.
    parser.add_argument('--frames', type=int, default=40000)
    parser.add_argument('--pipeline', choices=sorted(PIPELINES),
                        help='record, publish or gate the project drawn by this render pipeline (its own reference set)')
    parser.add_argument('--color-space', choices=sorted(COLOR_SPACES),
                        help='record, publish or gate the project in this color space (its own reference set)')
    parser.add_argument('--linear-intensity', action='store_true',
                        help="record, publish or gate the built-in pipeline with GraphicsSettings' lights in linear intensity (its own reference set)")
    parser.add_argument('--bake', action='store_true',
                        help='record, publish or gate RoomBake opened and baked when it opens (its own reference set)')
    parser.add_argument('--edge', action='store_true',
                        help='record, publish or gate RoomEdge + RoomSystems directional runtime switch (its own reference set)')
    args = parser.parse_args()
    made = variant(args.pipeline, args.color_space, args.bake, args.linear_intensity, args.edge)
    if args.mode == 'setup':
        return setup(args.label)
    if args.mode in ADDED:
        return setup_scene(args.label, *ADDED[args.mode])
    if args.mode == 'record':
        return record(args.label, made)
    if args.mode == 'publish':
        return publish(args.labels, made)
    return gate(args.label, args.frames, made)


if __name__ == '__main__':
    sys.exit(main())

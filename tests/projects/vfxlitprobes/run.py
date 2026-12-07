#!/usr/bin/env python3
"""Visual Effect Graph lit outputs with Light Probes and Adaptive Probe Volumes (URP 17) in the
Editor and in Unbound; see README.md.

    run.py record --profile P --label L   one Editor capture (windowed, OpenGL Core)
    run.py publish --profile P A B        two byte-identical captures -> Reference/unity-<release>/P/
    run.py gate [--profile P] [--label L] Unbound on one or all profiles, compared with Reference/
"""
import argparse
import os
from pathlib import Path
import re
import shutil
import sys
import time

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
sys.dont_write_bytecode = True  # nothing is written into the checkout
import authored_project  # noqa: E402
import editor_runner  # noqa: E402
import value_probe  # noqa: E402
from probe_paths import run_root  # noqa: E402

VARIABLE = 'VFX_LIT_PROBES_OUT'
SET = 'baked'
ENGINE_ARGS = ['--frames', '40', '--size', '64x64']
CAPTURE = 'VfxLitProbesCapture'

# Profiles patch Assets/Settings/ProbeURP.asset and select the startup scene in
# ProjectSettings/EditorBuildSettings.asset in the private assembled project copy.
# m_LightProbeSystem: 0=LightProbes, 1=ProbeVolumes
# m_ShEvalMode: 0=Auto, 1=PerVertex, 2=Mixed, 3=PerPixel
# m_ProbeVolumeSHBands: 1=L1, 2=L2
PROFILES = {
    'lightprobes': {
        'scene': 'Assets/Scenes/LightProbes.unity',
        'urp': {
            'm_LightProbeSystem': 0,
            'm_ShEvalMode': 3,
            'm_ProbeVolumeSHBands': 1,
            'm_SupportsLightLayers': 1,
        },
    },
    'apv-l1': {
        'scene': 'Assets/Scenes/ProbeVolumes.unity',
        'urp': {
            'm_LightProbeSystem': 1,
            'm_ShEvalMode': 3,
            'm_ProbeVolumeSHBands': 1,
            'm_SupportsLightLayers': 1,
        },
    },
    'apv-l2': {
        'scene': 'Assets/Scenes/ProbeVolumes.unity',
        'urp': {
            'm_LightProbeSystem': 1,
            'm_ShEvalMode': 3,
            'm_ProbeVolumeSHBands': 2,
            'm_SupportsLightLayers': 1,
        },
    },
    'apv-l2-vertex': {
        'scene': 'Assets/Scenes/ProbeVolumes.unity',
        'urp': {
            'm_LightProbeSystem': 1,
            'm_ShEvalMode': 1,
            'm_ProbeVolumeSHBands': 2,
            'm_SupportsLightLayers': 1,
        },
    },
}


def release():
    return value_probe.unity_version()


def scene_guid(project, scene_path):
    meta = (project/(scene_path + '.meta')).read_text()
    match = re.search(r'(?m)^guid:\s*([0-9a-f]+)\s*$', meta)
    if not match:
        raise SystemExit(f'no guid in {scene_path}.meta')
    return match.group(1)


def configure_project(profile):
    spec = PROFILES[profile]

    def apply(project):
        target = project/'Assets'/CAPTURE
        if target.exists():
            raise SystemExit(f'{target} exists')
        shutil.copytree(PROBE/'Capture', target, ignore=shutil.ignore_patterns('*.pyc'))
        shutil.copyfile(PROBE/'Capture.meta', project/'Assets'/(CAPTURE+'.meta'))

        urp_path = project/'Assets/Settings/ProbeURP.asset'
        text = urp_path.read_text()
        for field, value in spec['urp'].items():
            text, count = re.subn(rf'(?m)^(\s*{re.escape(field)}:)\s*-?\d+$', rf'\g<1> {value}', text)
            if count != 1:
                raise SystemExit(f'{urp_path}: expected 1 match for {field}, got {count}')
        urp_path.write_text(text)

        scene = spec['scene']
        guid = scene_guid(project, scene)
        build_settings = project/'ProjectSettings/EditorBuildSettings.asset'
        build_settings.write_text(
            '%YAML 1.1\n'
            '%TAG !u! tag:unity3d.com,2011:\n'
            '--- !u!1045 &1\n'
            'EditorBuildSettings:\n'
            '  m_ObjectHideFlags: 0\n'
            '  serializedVersion: 2\n'
            '  m_Scenes:\n'
            '  - enabled: 1\n'
            f'    path: {scene}\n'
            f'    guid: {guid}\n'
            '  m_configObjects: {}\n'
            '  m_UseUCBPForAssetBundles: 0\n'
        )

    return apply


def editor(project, out, method, label, *, batch, vulkan=False, env=None, timeout=1800):
    job = editor_runner.EditorJob(project, out/'editor.log', out, ['-executeMethod', method], batch=batch,
                                  graphics=True, vulkan=vulkan, env=env or {}, timeout=timeout,
                                  label='vfxlitprobes-'+label)
    result = editor_runner.run(job)
    print(editor_runner.summary(result))
    return result


def record(profile, label):
    out = run_root(PROBE, label)
    if out.exists():
        raise SystemExit(f'refusing to overwrite {out}')
    project = out/'project'
    authored_project.assemble(PROBE.name, release(), SET, project)
    configure_project(profile)(project)
    capture = out/'capture'
    capture.mkdir(parents=True)
    result = editor(project, out, 'VfxLitProbesRunner.Record', f'{profile}-{label}', batch=False,
                    env={VARIABLE: str(capture)}, timeout=1200)
    problem = editor_runner.result_problem(out, gpu=True) or editor_runner.jsonl_complete()(capture)
    if problem:
        raise SystemExit(f'{out}: {problem}')
    print('captured', capture)
    return 0


def main():
    value_probe.METAL = value_probe.MACOS_ARM64
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--profile', choices=tuple(PROFILES), default=None)
    parser.add_argument('--label', default=None)
    args = parser.parse_args()
    label = args.label or time.strftime('check-%Y%m%d-%H%M%S-')+str(os.getpid())
    if args.mode == 'record':
        if not args.profile:
            parser.error('record needs --profile')
        return record(args.profile, label)
    if args.mode == 'publish':
        if not args.profile:
            parser.error('publish needs --profile')
        return value_probe.publish(PROBE, args.labels, profile=args.profile)
    profiles = (args.profile,) if args.profile else tuple(PROFILES)
    status = 0
    for profile in profiles:
        plabel = label if args.profile else f'{label}-{profile}'
        rc = value_probe.gate(PROBE, VARIABLE, plabel, 0, ENGINE_ARGS, authored=SET,
                              configure=configure_project(profile), profile=profile)
        if rc != 0:
            status = rc
    return status


if __name__ == '__main__':
    sys.exit(main())

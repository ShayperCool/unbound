#!/usr/bin/env python3
"""Authors and bakes the vfxlitprobes probe's scenes and VFX graphs (authored set `baked`); see README.md.

    bake.py create            makes Assets/Objects, Assets/Graphs, Assets/Materials, Assets/Scenes
                              (the Editor, batch mode)
    bake.py bake --label L    bakes LightProbes.unity (m_LightProbeSystem=0) and ProbeVolumes.unity
                              (m_LightProbeSystem=1, Vulkan Editor) and keeps what the Editor wrote
                              as Authored/unity-<release>/baked
"""
import argparse
from pathlib import Path
import re
import shutil
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
sys.dont_write_bytecode = True  # nothing is written into the checkout
import authored_project  # noqa: E402
import editor_runner  # noqa: E402
import value_probe  # noqa: E402
from probe_paths import private_label, project_copy, run_root  # noqa: E402

SET = 'baked'
BAKE_COMMAND = 'python3 tests/projects/vfxlitprobes/bake.py bake'


def editor(project, out, method, label, *, batch, vulkan=False, env=None, timeout=1800):
    out.mkdir(parents=True, exist_ok=True)
    job = editor_runner.EditorJob(project, out/f'editor-{label}.log', out, ['-executeMethod', method], batch=batch,
                                  graphics=True, vulkan=vulkan, env=env or {}, timeout=timeout,
                                  label='vfxlitprobes-'+label)
    result = editor_runner.run(job)
    print(editor_runner.summary(result))
    return result


def patch_urp_field(project, field, value):
    urp_path = project/'Assets/Settings/ProbeURP.asset'
    text = urp_path.read_text()
    text, count = re.subn(rf'(?m)^(\s*{re.escape(field)}:)\s*-?\d+$', rf'\g<1> {value}', text)
    if count != 1:
        raise SystemExit(f'{urp_path}: expected 1 match for {field}, got {count}')
    urp_path.write_text(text)


def create():
    """Makes the meshes, VFX graphs, Shader Graph, materials, Lighting Settings and both scenes."""
    for part in ('Assets/Objects', 'Assets/Graphs', 'Assets/Materials', 'Assets/Scenes'):
        if (PROBE/part).exists():
            raise SystemExit(f'refusing to overwrite {PROBE/part}')
    out = run_root(PROBE, private_label('create'))
    project_copy(PROBE, out/'project', package_cache=False)
    result = editor(out/'project', out, 'VfxLitProbesSetup.Create', 'create', batch=True)
    if result.get('exit_code') != 0 or result.get('forced_exit'):
        return 1
    for part in ('Assets/Objects', 'Assets/Graphs', 'Assets/Materials', 'Assets/Scenes'):
        shutil.copytree(out/'project'/part, PROBE/part)
        shutil.copyfile(out/'project'/(part+'.meta'), PROBE/(part+'.meta'))
    for path in ('Packages/packages-lock.json', 'ProjectSettings/EditorBuildSettings.asset'):
        shutil.copyfile(out/'project'/path, PROBE/path)
    return 0


def bake(label):
    out = run_root(PROBE, label)
    if out.exists():
        raise SystemExit(f'refusing to overwrite {out}')
    project = out/'project'
    value_probe.assemble(PROBE, out)
    urp_original = (project/'Assets/Settings/ProbeURP.asset').read_text()

    # Step 1: bake LightProbes.unity with m_LightProbeSystem = 0 (Light Probe Groups).
    patch_urp_field(project, 'm_LightProbeSystem', 0)
    result = editor(project, out/'lp', 'VfxLitProbesSetup.BakeLightProbes', f'{label}-lp', batch=True, vulkan=False)
    if result.get('exit_code') != 0 or result.get('forced_exit'):
        return 1

    # Step 2: bake ProbeVolumes.unity with m_LightProbeSystem = 1 (APV) in the Vulkan Editor.
    (project/'Assets/Settings/ProbeURP.asset').write_text(urp_original)
    patch_urp_field(project, 'm_LightProbeSystem', 1)
    result = editor(project, out/'apv', 'VfxLitProbesSetup.BakeProbeVolumes', f'{label}-apv', batch=True, vulkan=True)
    if result.get('exit_code') != 0 or result.get('forced_exit'):
        return 1

    # Restore ProbeURP.asset so only the baked assets and updated scenes are recorded in the overlay.
    (project/'Assets/Settings/ProbeURP.asset').write_text(urp_original)
    authored_project.record(PROBE.name, value_probe.unity_version(), SET, project, BAKE_COMMAND)
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('mode', choices=('create', 'bake'))
    parser.add_argument('--label')
    args = parser.parse_args()
    if args.mode == 'create':
        return create()
    if not args.label:
        parser.error('bake needs --label')
    return bake(args.label)


if __name__ == '__main__':
    sys.exit(main())

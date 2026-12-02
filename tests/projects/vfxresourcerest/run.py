#!/usr/bin/env python3
"""Measure VisualEffectUtility.GetExpression*, VisualEffectResource.{SetValueSheet,ValidateAsset,DeleteAtPath,SetAssetPath}, and VFXManager.ResyncMaterials in Edit mode."""
import argparse
import os
from pathlib import Path
import subprocess
import sys
import time

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
sys.dont_write_bytecode = True
import editor_runner  # noqa: E402
import value_probe  # noqa: E402
from probe_paths import run_root  # noqa: E402

VARIABLE = 'VFX_RESOURCE_REST_OUT'
BASE = (
    'Assets/DefaultVolumeProfile.asset', 'Assets/DefaultVolumeProfile.asset.meta',
    'Assets/Graphs', 'Assets/Graphs.meta',
    'Assets/Settings', 'Assets/Settings.meta',
    'Assets/UniversalRenderPipelineGlobalSettings.asset', 'Assets/UniversalRenderPipelineGlobalSettings.asset.meta',
    'Packages', 'ProjectSettings',
)
ENTRY = ('using NUnit.Framework;\n'
         'using UnityEngine;\n'
         'using UnityEngine.TestTools;\n'
         'public static class VfxResourceRestEntry {\n'
         '    [Test] public static void Run() {\n'
         '        LogAssert.Expect(LogType.Error, "Invalid shader source index");\n'
         '        LogAssert.Expect(LogType.Error, "Invalid shader source index");\n'
         '        LogAssert.Expect(LogType.Error, "Invalid path:Assets/Graphs/VfxResourceRestCustom.vfx");\n'
         '        LogAssert.Expect(LogType.Error, "Invalid path:Assets/Graphs/VfxResourceRestMoved.vfx");\n'
         '        VfxResourceRestProbe.Record();\n'
         '    }\n'
         '}\n')


def record(label):
    out = run_root(PROBE, label)
    project = value_probe.assemble(PROBE, out, base=(PROBE.parent/'vfxwrites', BASE))
    capture = out/'capture'
    capture.mkdir(parents=True)
    job = editor_runner.EditorJob(project, out/'editor.log', out, ['-executeMethod', 'VfxResourceRestProbe.RecordAndExit'],
                                  batch=True, graphics=True, env={VARIABLE: str(capture)}, timeout=600,
                                  label='vfxresourcerest-'+label)
    print(editor_runner.summary(editor_runner.run(job)))
    problem = editor_runner.result_problem(out, gpu=True) or editor_runner.jsonl_complete()(capture)
    if problem:
        raise SystemExit(f'{out}: {problem}')
    print('captured', capture)
    return 0


def gate(label):
    known = value_probe.residuals(PROBE)
    out = run_root(PROBE, label)
    project = value_probe.assemble(PROBE, out, base=(PROBE.parent/'vfxwrites', BASE))
    (project/'Assets/Editor/VfxResourceRestEntry.cs').write_text(ENTRY)
    capture = out/'engine'
    capture.mkdir(parents=True)
    with (out/'engine.log').open('w') as log:
        code = subprocess.run([str(value_probe.LAUNCHER), '--kind', 'engine-gpu', 'timeout', '600', value_probe.engine_cli(), 'test',
                               '--graphics', '-p', str(project), '--platform', 'EditMode', '--filter', 'VfxResourceRestEntry.Run'],
                              env={**os.environ, VARIABLE: str(capture)}, stdout=log, stderr=subprocess.STDOUT).returncode
    expected = value_probe.read_values(value_probe.reference_dir(PROBE)/value_probe.VALUES)
    try:
        actual = value_probe.read_values(capture/value_probe.VALUES)
    except (OSError, ValueError) as error:
        print(f'vfxresourcerest: no complete engine capture ({error}); engine exit {code}; log {out}/engine.log')
        return 1
    failures, residual = 0, 0
    for key in sorted(expected.keys() | actual.keys()):
        if expected.get(key) == actual.get(key):
            continue
        reason = known.get(key)
        print(f'{"known" if reason else "DIFF"} {key}\n  expected: {expected.get(key)!r}\n  actual:   {actual.get(key)!r}')
        if reason:
            residual += 1
        else:
            failures += 1
    matched = sum(1 for k in expected if expected[k] == actual.get(k))
    print(f'vfxresourcerest: {matched}/{len(expected)} values match, {failures} failures, {residual} known residuals; engine exit {code}; logs {out}')
    return 1 if failures or code else 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label', default=f'check-{time.time_ns()}')
    args = parser.parse_args()
    if any(Path(label).name != label for label in (args.label, *args.labels)):
        parser.error('labels must be single directory names')
    if args.mode == 'record':
        return record(args.label)
    if args.mode == 'publish':
        return value_probe.publish(PROBE, args.labels)
    return gate(args.label)


if __name__ == '__main__':
    sys.exit(main())

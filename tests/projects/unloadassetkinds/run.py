#!/usr/bin/env python3
"""Record and verify Resources.UnloadAsset and Resources.UnloadUnusedAssets across asset kinds."""
import argparse
from pathlib import Path
import shutil
import sys

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
sys.dont_write_bytecode = True
import editor_runner  # noqa: E402
import value_probe  # noqa: E402
from probe_paths import run_root  # noqa: E402

BASE = (PROBE.parent / 'video', ('Assets/Editor', 'Assets/Scenes', 'Packages', 'ProjectSettings'))


def create_assets():
    """Authoring mode: generate canonical serialized .asset fixtures in Assets/Resources via the Editor."""
    out = run_root(PROBE, 'author-create')
    if out.exists():
        shutil.rmtree(out)
    project = value_probe.assemble(PROBE, out, [BASE])
    job = editor_runner.EditorJob(project, out / 'editor.log', out,
                                  ['-executeMethod', 'UnloadAssetKindsCreator.Create'],
                                  batch=True, graphics=True, timeout=300, label='unloadassetkinds-create')
    print(editor_runner.summary(editor_runner.run(job)))
    problem = editor_runner.result_problem(out, gpu=True)
    if problem:
        raise SystemExit(f'create failed: {problem}')
    src_res = project / 'Assets/Resources'
    dst_res = PROBE / 'Assets/Resources'
    for name in (
        'SerTex2D.asset', 'SerTex2D.asset.meta',
        'SerCubemap.asset', 'SerCubemap.asset.meta',
        'SerTex2DArray.asset', 'SerTex2DArray.asset.meta',
        'SerTex3D.asset', 'SerTex3D.asset.meta',
        'TestClip.anim', 'TestClip.anim.meta',
        'SharedBundle.asset', 'SharedBundle.asset.meta',
        'CleanUnusedSO.asset', 'CleanUnusedSO.asset.meta',
        'CleanUnusedMat.mat', 'CleanUnusedMat.mat.meta',
        'DirtyUnusedMat.mat', 'DirtyUnusedMat.mat.meta',
        'SpriteTex.png.meta',
        'TestFont.ttf.meta',
        'TestAudio.wav.meta',
        'TestShader.shader.meta',
        'TestCompute.compute.meta',
    ):
        src = src_res / name
        if src.exists():
            shutil.copy2(src, dst_res / name)
    # Copy script .meta so SharedBundle.asset's script GUID stays stable across copies.
    src_script_meta = project / 'Assets/Scripts/UnloadSharedNode.cs.meta'
    if src_script_meta.exists():
        shutil.copy2(src_script_meta, PROBE / 'Assets/Scripts/UnloadSharedNode.cs.meta')
    print('created fixtures in', dst_res)
    return 0


if __name__ == '__main__':
    if len(sys.argv) >= 2 and sys.argv[1] == 'create':
        raise SystemExit(create_assets())
    raise SystemExit(value_probe.main(PROBE, 'ProbeRunner.Record', 'UNLOAD_ASSET_KINDS_OUT', tolerance=0,
                                      engine_args=['--frames', '15', '--size', '64x64'], batch=True,
                                      record_timeout=240, base=BASE))

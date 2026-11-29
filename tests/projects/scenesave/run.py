#!/usr/bin/env python3
"""Scene and asset saves, compared with the Unity Editor's files.

Each case runs the probe's tests (Unity Test Framework) on a fresh copy of the project, in the
Editor (`editor`) or in Unbound (`unbound`), and keeps the rows the tests log and every project
file the run added, changed or removed (Library, Logs, Temp and UserSettings aside). `compare`
checks a capture against `Reference/unity-<release>/` (or another capture); `gate` runs Unbound and
compares it with the reference.

Cases: `edit` (Edit Mode SaveEditTests), `play-nosave` and `play-save` (Play Mode SavePlayTests
NoSave and Save, each alone), `prefab-api` (Edit Mode PrefabApiTests), `prefab-writes` (Edit Mode
PrefabWriteTests), `create-assets` (Edit Mode CreateAssetTests), `engine-assets` (Edit Mode
EngineAssetTests), `prefab-nested` (Edit Mode NestedPrefabTests), `settings-writes` (Edit Mode
SettingsWriteTests), `settings-persistence` (Edit Mode SettingsPersistenceTests),
`settings-persistence-play` (Play Mode SettingsPersistencePlayTests), `build-identity` and `build-identity-defaults` (Edit Mode BuildIdentityTests), `mesh-bounds` (Edit Mode
MeshBoundsTests), `native-saves` (Edit Mode NativeSaveTests), `clip-assets` (Edit Mode ClipAssetTests), `controller-assets` (Edit Mode
ControllerAssetTests), `controller-additions` (Edit Mode ControllerAdditionTests), `modification-timing` (Edit Mode ModificationTimingTests), `scene-api-rest`
(Edit Mode SceneApiRestTests), `build-scenes` (Edit Mode BuildSceneTests), `generic-refs` (Edit Mode GenericRefTests),
`session-imports` (Edit Mode SessionImportTests), `build-index-edit` (Edit Mode BuildIndexTests) and
`build-index-play` (Play Mode BuildIndexPlayTests), `label-metas` (Edit Mode LabelMetaTests),
`refresh-changes` (Edit Mode RefreshChangeTests), `prefab-dirty-saves` (Edit Mode PrefabDirtySaveTests).
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import wave

PROBE = Path(__file__).resolve().parent
REPO = PROBE.parents[2]
sys.path.insert(0, str(REPO/"tests"))
sys.path.insert(0, str(PROBE))
from probe_paths import editor_path, reference_root, run_root  # noqa: E402
import scenesave_compare  # noqa: E402

CASES = {
    'edit': ('EditMode', 'SaveEditTests.SaveFlow'),
    'play-nosave': ('PlayMode', 'SavePlayTests.NoSave'),
    'play-save': ('PlayMode', 'SavePlayTests.Save'),
    'prefab-api': ('EditMode', 'PrefabApiTests.PrefabApi'),
    'prefab-writes': ('EditMode', 'PrefabWriteTests.PrefabWrites'),
    'create-assets': ('EditMode', 'CreateAssetTests.CreateAssets'),
    'engine-assets': ('EditMode', 'EngineAssetTests.EngineAssets'),
    'prefab-nested': ('EditMode', 'NestedPrefabTests.NestedPrefabs'),
    'settings-writes': ('EditMode', 'SettingsWriteTests.SettingsWrites'),
    'settings-persistence': ('EditMode', 'SettingsPersistenceTests.SettingsPersistence'),
    'settings-persistence-play': ('PlayMode', 'SettingsPersistencePlayTests.SettingsPersistencePlay'),
    'build-identity': ('EditMode', 'BuildIdentityTests.Persist'),
    'build-identity-defaults': ('EditMode', 'BuildIdentityTests.DefaultsAndPunctuation'),
    'mesh-bounds': ('EditMode', 'MeshBoundsTests.MeshBounds'),
    'native-saves': ('EditMode', 'NativeSaveTests.NativeSaves'),
    'clip-assets': ('EditMode', 'ClipAssetTests.ClipAssets'),
    'controller-assets': ('EditMode', 'ControllerAssetTests.ControllerAssets'),
    'controller-additions': ('EditMode', 'ControllerAdditionTests.ControllerAdditions'),
    'modification-timing': ('EditMode', 'ModificationTimingTests.ModificationTiming'),
    'scene-api-rest': ('EditMode', 'SceneApiRestTests.SceneApiRest'),
    'build-scenes': ('EditMode', 'BuildSceneTests.BuildScenes'),
    'generic-refs': ('EditMode', 'GenericRefTests.GenericRefs'),
    'generic-refs-ext': ('EditMode', 'GenericRefExtTests.GenericRefsExt'),
    'material-variants': ('EditMode', 'MaterialVariantTests.MaterialVariants'),
    'session-imports': ('EditMode', 'SessionImportTests.SessionImports'),
    'build-index-edit': ('EditMode', 'BuildIndexTests.EditMode'),
    'build-index-play': ('PlayMode', 'BuildIndexPlayTests.PlayMode'),
    'label-metas': ('EditMode', 'LabelMetaTests.LabelMetas'),
    'refresh-changes': ('EditMode', 'RefreshChangeTests.RefreshChanges'),
    'prefab-dirty-saves': ('EditMode', 'PrefabDirtySaveTests.PrefabDirtySaves'),
}
SKIPPED = {'Library', 'LibraryUnbound', 'Logs', 'Temp', 'UserSettings', 'obj', 'run.py', 'README.md', 'Reference',
           'gate.json', 'scenesave_compare.py', 'test_compare.py', '__pycache__'}


def project_files(root):
    files = {}
    for path in sorted(root.rglob('*')):
        rel = path.relative_to(root)
        if rel.parts[0] in SKIPPED or not path.is_file():
            continue
        files[rel.as_posix()] = path.read_bytes()
    return files


def copy_project(destination):
    """The probe's authored files (no Library: each run imports the project afresh)."""
    if destination.exists():
        shutil.rmtree(destination)
    destination.mkdir(parents=True)
    for name in ('Assets', 'Packages', 'ProjectSettings'):
        source = PROBE/name
        if source.exists():
            shutil.copytree(source, destination/name, symlinks=True)


def seed_identifier_defaults(project):
    settings = project/'ProjectSettings/ProjectSettings.asset'
    text = settings.read_bytes()
    for old, new in ((b'  productName: testrunner\n', b'  productName: My project\n'),
                     (b'  applicationIdentifier: {}\n', b'  applicationIdentifier:\n    Server: \n')):
        if text.count(old) != 1:
            raise ValueError(f'{settings}: expected one {old!r}')
        text = text.replace(old, new)
    settings.write_bytes(text)


def seed_stale_build_scene(project):
    """An EditorBuildSettings.asset listing Base.unity under a path it no longer has (a scene moved
    outside the Editor)."""
    settings = project/'ProjectSettings/EditorBuildSettings.asset'
    text = settings.read_bytes()
    old = b'  m_Scenes: []\n'
    if text.count(old) != 1:
        raise ValueError(f'{settings}: expected an empty scene list')
    settings.write_bytes(text.replace(old, b'  m_Scenes:\n  - enabled: 1\n    path: Assets/Old/Moved.unity\n'
                                           b'    guid: e0fd96c04ed5f4230bfb1fc1aa060f13\n'))


# A TextureImporter section as the Editor writes it, DefaultTexturePlatform, Android and iOS listed
# (the modules the recording and the gating installations may have: only a missing Standalone is
# added by either), without ignorePngGamma, swizzle, streamingMipmaps and the Standalone platform
# (as a .meta of an older release may lack them).
PARTIAL_TEXTURE_META = '''fileFormatVersion: 2
guid: GUIDHERE
TextureImporter:
  internalIDToNameTable: []
  externalObjects: {}
  serializedVersion: 13
  mipmaps:
    mipMapMode: 0
    enableMipMap: 1
    sRGBTexture: 1
    linearTexture: 0
    fadeOut: 0
    borderMipMap: 0
    mipMapsPreserveCoverage: 0
    alphaTestReferenceValue: 0.5
    mipMapFadeDistanceStart: 1
    mipMapFadeDistanceEnd: 3
  bumpmap:
    convertToNormalMap: 0
    externalNormalMap: 0
    heightScale: 0.25
    normalMapFilter: 0
    flipGreenChannel: 0
  isReadable: 0
  streamingMipmapsPriority: 0
  vTOnly: 0
  ignoreMipmapLimit: 0
  grayScaleToAlpha: 0
  generateCubemap: 6
  cubemapConvolution: 0
  seamlessCubemap: 0
  textureFormat: 1
  maxTextureSize: 2048
  textureSettings:
    serializedVersion: 2
    filterMode: 1
    aniso: 1
    mipBias: 0
    wrapU: 0
    wrapV: 0
    wrapW: 0
  nPOTScale: 1
  lightmap: 0
  compressionQuality: 50
  spriteMode: 0
  spriteExtrude: 1
  spriteMeshType: 1
  alignment: 0
  spritePivot: {x: 0.5, y: 0.5}
  spritePixelsToUnits: 100
  spriteBorder: {x: 0, y: 0, z: 0, w: 0}
  spriteGenerateFallbackPhysicsShape: 1
  alphaUsage: 1
  alphaIsTransparency: 0
  spriteTessellationDetail: -1
  textureType: 0
  textureShape: 1
  singleChannelComponent: 0
  flipbookRows: 1
  flipbookColumns: 1
  maxTextureSizeSet: 0
  compressionQualitySet: 0
  textureFormatSet: 0
  applyGammaDecoding: 0
  cookieLightType: 0
  platformSettings:
  - serializedVersion: 4
    buildTarget: DefaultTexturePlatform
    maxTextureSize: 2048
    resizeAlgorithm: 0
    textureFormat: -1
    textureCompression: 1
    compressionQuality: 50
    crunchedCompression: 0
    allowsAlphaSplitting: 0
    overridden: 0
    ignorePlatformSupport: 0
    androidETC2FallbackOverride: 0
    forceMaximumCompressionQuality_BC6H_BC7: 0
  - serializedVersion: 4
    buildTarget: Android
    maxTextureSize: 2048
    resizeAlgorithm: 0
    textureFormat: -1
    textureCompression: 1
    compressionQuality: 50
    crunchedCompression: 0
    allowsAlphaSplitting: 0
    overridden: 0
    ignorePlatformSupport: 0
    androidETC2FallbackOverride: 0
    forceMaximumCompressionQuality_BC6H_BC7: 0
  - serializedVersion: 4
    buildTarget: iOS
    maxTextureSize: 2048
    resizeAlgorithm: 0
    textureFormat: -1
    textureCompression: 1
    compressionQuality: 50
    crunchedCompression: 0
    allowsAlphaSplitting: 0
    overridden: 0
    ignorePlatformSupport: 0
    androidETC2FallbackOverride: 0
    forceMaximumCompressionQuality_BC6H_BC7: 0
  spriteSheet:
    serializedVersion: 2
    sprites: []
    outline: []
    customData: 
    physicsShape: []
    bones: []
    spriteID: 
    internalID: 0
    vertices: []
    indices: 
    edges: []
    weights: []
    secondaryTextures: []
    spriteCustomMetadata:
      entries: []
    nameFileIdTable: {}
  mipmapLimitGroupName: 
  pSDRemoveMatte: 0
  userData: 
  assetBundleName: 
  assetBundleVariant: 
'''


def seed_label_metas(project):
    """Assets/Labels: assets of each common kind with a .meta holding their GUID alone, and two
    textures whose TextureImporter section lacks some settings and the Standalone platform."""
    labels = project/'Assets/Labels'
    labels.mkdir()
    copies = {'Tex.png': 'Textures/Probe.png', 'MatEdit.mat': 'Materials/MatEdit.mat', 'Thing.prefab': 'Prefabs/Thing.prefab',
              'Level.unity': 'Scenes/Second.unity',
              'Bouncy.physicMaterial': 'Native/Bouncy.physicMaterial', 'Move.anim': 'Native/Move.anim',
              'Basic.controller': 'Existing/Basic.controller', 'DataSaved.asset': 'Data/DataSaved.asset',
              'Partial.png': 'Textures/Probe.png', 'PartialKept.png': 'Textures/Probe.png'}
    for name, source in copies.items():
        shutil.copyfile(project/'Assets'/source, labels/name)
    texts = {'Notes.txt': 'notes\n', 'Data.json': '{"a": 1}\n', 'Style.uss': '.probe { color: red; }\n', 'Other.xyz': 'xyz\n',
             'Unlit.shader': 'Shader "Probe/Unlit" { SubShader { Pass { Color (1,0,0,1) } } }\n'}
    for name, text in texts.items():
        (labels/name).write_bytes(text.encode())
    with wave.open(str(labels/'Beep.wav'), 'wb') as clip:
        clip.setnchannels(1)
        clip.setsampwidth(2)
        clip.setframerate(22050)
        clip.writeframes(bytes(2 * 2205))
    (labels/'Folder').mkdir()
    folder_meta = 'fileFormatVersion: 2\nguid: {}\nfolderAsset: yes\nDefaultImporter:\n  externalObjects: {{}}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n'
    (labels.parent/'Labels.meta').write_bytes(folder_meta.format('5a1b2c3d4e5f40718293a4b5c6d7e8f9').encode())
    names = sorted(list(copies) + list(texts) + ['Beep.wav', 'Folder'])
    for index, name in enumerate(names):
        guid = f'{0x7a5e0000 + index:08x}' + '4c1b4d2e8f3a6b5c7d9e0f12'
        if name.startswith('Partial'):
            text = PARTIAL_TEXTURE_META.replace('GUIDHERE', guid)
        else:
            text = f'fileFormatVersion: 2\nguid: {guid}\n'
        (labels/(name + '.meta')).write_bytes(text.encode())


def seed_build_index_list(project, play):
    """An EditorBuildSettings.asset listing Second disabled, Base, a missing scene, Second under a
    stale path, Base disabled and Assets/Scenes/Deep/Third.unity (a copy of Second added to the
    project); for Play mode also Base enabled again."""
    settings = project/'ProjectSettings/EditorBuildSettings.asset'
    text = settings.read_bytes()
    old = b'  m_Scenes: []\n'
    if text.count(old) != 1:
        raise ValueError(f'{settings}: expected an empty scene list')
    entries = ((0, b'Assets/Scenes/Second.unity', b'6f748856d2f6b48bba33779b860ce87a'),
               (1, b'Assets/Scenes/Base.unity', b'e0fd96c04ed5f4230bfb1fc1aa060f13'),
               (1, b'Assets/Scenes/Missing.unity', b'0123456789abcdef0123456789abcdef'),
               (1, b'Assets/Old/Moved.unity', b'6f748856d2f6b48bba33779b860ce87a'),
               (0, b'Assets/Scenes/Base.unity', b'e0fd96c04ed5f4230bfb1fc1aa060f13'))
    entries += ((1, b'Assets/Scenes/Deep/Third.unity', b'9a3e5c1d7b2f4e6a8c0d1e2f3a4b5c6d'),)
    if play:
        entries += ((1, b'Assets/Scenes/Base.unity', b'e0fd96c04ed5f4230bfb1fc1aa060f13'),)
    deep = project/'Assets/Scenes/Deep'
    deep.mkdir()
    shutil.copyfile(project/'Assets/Scenes/Second.unity', deep/'Third.unity')
    importer = b'DefaultImporter:\n  externalObjects: {}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n'
    (deep.parent/'Deep.meta').write_bytes(b'fileFormatVersion: 2\nguid: 3b6f0e2a9c1d4f5e8a7b6c5d4e3f2a1b\nfolderAsset: yes\n' + importer)
    (deep/'Third.unity.meta').write_bytes(b'fileFormatVersion: 2\nguid: 9a3e5c1d7b2f4e6a8c0d1e2f3a4b5c6d\n' + importer)
    seeded = b'  m_Scenes:\n' + b''.join(b'  - enabled: %d\n    path: %s\n    guid: %s\n' % entry for entry in entries)
    settings.write_bytes(text.replace(old, seeded))


# The prefab copies `prefab-dirty-saves` changes and saves (Thing.prefab's content), by GUID.
PREFAB_SAVE_COPIES = {
    'Fields': '0a1b2c3d4e5f40718293a4b5c6d7e8f9',
    'Unmarked': '1b2c3d4e5f6a41829304b5c6d7e8f90a',
    'Touched': '2c3d4e5f6a7b42930415c6d7e8f90a1b',
    'Untouched': '3d4e5f6a7b8c43a41526d7e8f90a1b2c',
    'Structure': '4e5f6a7b8c9d44b52637e8f90a1b2c3d',
    'Base': '5f6a7b8c9d0e45c63748f90a1b2c3d4e',
    'Single': '6a7b8c9d0e1f46d74859a0a1b2c3d4e5',
    'Exit': '7b8c9d0e1f2a47e8596ab1b2c3d4e5f6',
    'Base2': 'a1b2c3d4e5f64a7b8c9d0e1f2a3b4c5d',
    'Inner2': 'b2c3d4e5f6a74b8c9d0e1f2a3b4c5d6e',
    'Base3': 'c3d4e5f6a7b84c9d0e1f2a3b4c5d6e7f',
    'Base5': 'd4e5f6a7b8c94d0e1f2a3b4c5d6e7f80',
    'Base6': 'e5f6a7b8c9d04e1f2a3b4c5d6e7f8091',
    'Inner7': 'f6a7b8c9d0e14f2a3b4c5d6e7f8091a2',
    'Base8': '0a7b8c9d0e1f4a2b3c4d5e6f708192a3',
}
# Seeded variants (a chain: Chain1 of Base3, Chain2 of Chain1; Middle5 of Base5; Variant8 of Base8),
# as the Editor writes a variant with its root's name and Transform values: by name, its GUID, its
# PrefabInstance's file id and its base's name.
PREFAB_SAVE_VARIANTS = {
    'Chain1': ('0718293a4b5c4d6e7f8091a2b3c4d5e6', 465912938183332941, 'Base3'),
    'Chain2': ('18293a4b5c6d4e7f8091a2b3c4d5e6f7', 1792436981765209183, 'Chain1'),
    'Middle5': ('293a4b5c6d7e4f8091a2b3c4d5e6f708', 3528190547612093421, 'Base5'),
    'Variant8': ('3a4b5c6d7e8f4091a2b3c4d5e6f70819', 6120934213528190547, 'Base8'),
}
# Thing.prefab's root GameObject and its Transform.
THING_ROOT_IDS = (5150910721065944833, 2511078877221938635)


def seed_prefab_saves(project):
    """Copies of Thing.prefab (its .meta's importer section) under Assets/PrefabSaves, each with
    its own GUID, and variants of them, for `prefab-dirty-saves`."""
    folder = project/'Assets/PrefabSaves'
    folder.mkdir()
    (project/'Assets/PrefabSaves.meta').write_bytes(
        b'fileFormatVersion: 2\nguid: 8c9d0e1f2a3b48f96a7bc2c3d4e5f6a7\nfolderAsset: yes\nDefaultImporter:\n'
        b'  externalObjects: {}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n')
    source = project/'Assets/Prefabs/Thing.prefab'
    meta = (project/'Assets/Prefabs/Thing.prefab.meta').read_bytes()
    original = b'guid: cbd4e62ce7b3045a485591c760497429\n'
    if original not in meta:
        raise SystemExit('scenesave: Thing.prefab.meta does not hold its GUID line')
    for name, guid in PREFAB_SAVE_COPIES.items():
        shutil.copyfile(source, folder/f'{name}.prefab')
        (folder/f'{name}.prefab.meta').write_bytes(meta.replace(original, b'guid: %s\n' % guid.encode()))
    ids = {name: THING_ROOT_IDS for name in PREFAB_SAVE_COPIES}
    guids = dict(PREFAB_SAVE_COPIES)
    for name, (guid, instance, base) in PREFAB_SAVE_VARIANTS.items():
        guids[name] = guid
        root, transform = ids[base]
        # A variant's objects have the file ids (instance ^ source) & 0x7fffffffffffffff.
        ids[name] = tuple((instance ^ i) & 0x7fffffffffffffff for i in (root, transform))
        mods = [(transform, f'm_LocalPosition.{a}', '0') for a in 'xyz']
        mods += [(transform, 'm_LocalRotation.w', '1')] + [(transform, f'm_LocalRotation.{a}', '0') for a in 'xyz']
        mods += [(transform, f'm_LocalEulerAnglesHint.{a}', '0') for a in 'xyz'] + [(root, 'm_Name', name)]
        lines = ['%YAML 1.1', '%TAG !u! tag:unity3d.com,2011:', f'--- !u!1001 &{instance}', 'PrefabInstance:',
                 '  m_ObjectHideFlags: 0', '  serializedVersion: 2', '  m_Modification:', '    serializedVersion: 3',
                 '    m_TransformParent: {fileID: 0}', '    m_Modifications:']
        for target, path, value in mods:
            lines += [f'    - target: {{fileID: {target}, guid: {guids[base]}, type: 3}}', f'      propertyPath: {path}',
                      f'      value: {value}', '      objectReference: {fileID: 0}']
        lines += ['    m_RemovedComponents: []', '    m_RemovedGameObjects: []', '    m_AddedGameObjects: []',
                  '    m_AddedComponents: []', f'  m_SourcePrefab: {{fileID: 100100000, guid: {guids[base]}, type: 3}}', '']
        (folder/f'{name}.prefab').write_text('\n'.join(lines), newline='\n')
        (folder/f'{name}.prefab.meta').write_bytes(meta.replace(original, b'guid: %s\n' % guid.encode()))


# The cases with texture `.meta` files whose platform list is the installation's (a .meta that
# held its GUID alone, written by the importer), those files, and the modules of the Editor
# installation their reference was recorded with (the macOS Editor with the Android module,
# README label-metas). Other texture .meta files list what the probe wrote into them.
INSTALLATION_CASES = {
    'label-metas': {
        'modules': ('Android',),
        'files': ('Assets/Labels/Tex.png.meta', 'snapshot:labelled.Tex.png.meta', 'snapshot:cleared.Tex.png.meta'),
    },
}


def run_case(kind, case, out, cli=None):
    platform, test_filter = CASES[case]
    scratch = run_root(PROBE, 'work')
    scratch.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix=f'{case}-', dir=scratch))
    project = work/'scenesave'
    copy_project(project)
    if case == 'build-identity-defaults':
        seed_identifier_defaults(project)
    if case == 'build-scenes':
        seed_stale_build_scene(project)
    if case.startswith('build-index-'):
        seed_build_index_list(project, play=case == 'build-index-play')
    if case == 'label-metas':
        seed_label_metas(project)
    if case == 'prefab-dirty-saves':
        seed_prefab_saves(project)
    rows = work/'rows.jsonl'
    env = dict(os.environ, SCENESAVE_LOG=str(rows))
    results = work/'results.xml'
    log = work/'run.log'
    if kind == 'editor':
        command = [str(editor_path()), '-batchmode', '-nographics', '-accept-apiupdate', '-projectPath', str(project),
                   '-runTests', '-testPlatform', platform, '-testFilter', test_filter,
                   '-testResults', str(results), '-logFile', str(log)]
    else:
        command = [cli or os.environ.get('UNBOUND') or str(REPO/'target/release/unbound'), 'test', '-p', str(project),
                   '--platform', platform, '--filter', test_filter, '--results', str(results)]
    with open(log, 'ab') as output:
        code = subprocess.run(command, env=env, stdout=output, stderr=subprocess.STDOUT, timeout=1800).returncode
    before = project_files(PROBE)
    after = project_files(project)
    if out.exists():
        shutil.rmtree(out)
    (out/'files').mkdir(parents=True)
    changed = []
    for rel, data in after.items():
        if before.get(rel) != data:
            target = out/'files'/rel
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
            changed.append(rel)
    removed = [rel for rel in before if rel not in after]
    summary = {'case': case, 'exit': code, 'changed': changed, 'removed': removed}
    if kind != 'editor' and case in INSTALLATION_CASES:
        # The installation's platform modules, which decide a texture .meta's platform entries
        # (scenesave_compare leaves out those of the modules only one installation has).
        info = subprocess.run([command[0], 'info', '-p', str(project)], capture_output=True, text=True, timeout=600).stdout
        line = next((l for l in info.splitlines() if l.startswith('modules ')), None)
        if line is None:
            raise SystemExit(f'{case}: `unbound info` gives no modules line')
        summary['modules'] = [m for m in line.split(None, 1)[1].split(',') if m] if len(line.split(None, 1)) > 1 else []
    (out/'summary.json').write_text(json.dumps(summary, indent=2) + '\n')
    shutil.copy(rows, out/'rows.jsonl') if rows.exists() else (out/'rows.jsonl').write_text('')
    if (work/'snapshots').is_dir():
        shutil.copytree(work/'snapshots', out/'snapshots')
    if results.exists():
        shutil.copy(results, out/'results.xml')
    shutil.copy(log, out/'run.log')
    shutil.rmtree(work, ignore_errors=True)
    print(f'{case}: exit {code}, {len(changed)} files written, {len(removed)} removed -> {out}')
    return code


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest='command', required=True)
    for name in ('editor', 'unbound'):
        p = sub.add_parser(name)
        p.add_argument('--case', choices=sorted(CASES), action='append')
        p.add_argument('--out', type=Path)
        p.add_argument('--release')
    c = sub.add_parser('compare')
    c.add_argument('reference', type=Path)
    c.add_argument('actual', type=Path)
    c.add_argument('--case', choices=sorted(CASES), action='append')
    f = sub.add_parser('compare-file')
    f.add_argument('reference', type=Path)
    f.add_argument('actual', type=Path)
    g = sub.add_parser('gate')
    g.add_argument('--release')
    args = parser.parse_args()
    if getattr(args, 'release', None):
        os.environ['UNBOUND_PROBE_UNITY_VERSION'] = args.release
    if args.command in ('editor', 'unbound'):
        out = args.out or run_root(PROBE, args.command)
        for case in args.case or sorted(CASES):
            run_case(args.command, case, out/case)
        return 0
    if args.command == 'compare':
        return scenesave_compare.compare_runs(args.reference, args.actual, args.case or sorted(CASES))
    if args.command == 'compare-file':
        problem = scenesave_compare.compare_file(args.reference, args.actual, args.actual.name)
        print(problem or 'identical')
        return int(problem is not None)
    out = run_root(PROBE, 'gate')
    for case in sorted(CASES):
        run_case('unbound', case, out/case)
    return scenesave_compare.compare_runs(reference_root(PROBE), out, sorted(CASES), report=out/'report.json',
                                          installation_files=INSTALLATION_CASES)


if __name__ == '__main__':
    sys.exit(main())

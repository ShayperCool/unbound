#!/usr/bin/env python3
"""What importing SpeedTree 7 (.spm) trees gives; see README.md.

The trees are not part of the repository: every run stages them into its private project copy
from $UNBOUND_SPEEDTREE_SAMPLES, else $XDG_CACHE_HOME/unbound/speedtree-samples (~/.cache by
default), and stops when they are not there.

    python3 tests/projects/speedtree7/run.py record --label A   # Editor capture (macOS batch is fine)
    python3 tests/projects/speedtree7/run.py publish A B        # two identical captures
    python3 tests/projects/speedtree7/run.py gate               # the engine against Reference/
    python3 tests/projects/speedtree7/run.py gate --if-staged   # the same, a SKIPPED line without the samples

The landing gate (gate.json) runs `gate --if-staged`: where the samples are not staged it says so
and stops with success instead of failing every landing; everywhere else `gate` stops with an error.
"""
import argparse
import gzip
import os
from pathlib import Path
import re
import shutil
import struct
import sys
import time
import zlib

PROBE = Path(__file__).resolve().parent
sys.path.insert(0, str(PROBE.parents[1]))
import value_probe  # noqa: E402

VARIABLE = 'SPEEDTREE7_PROBE_OUT'
SAMPLE_SET = 'v7'
PROFILE_MARKER = 'SpeedTree7Profile.txt'


def samples():
    root = os.environ.get('UNBOUND_SPEEDTREE_SAMPLES')
    if not root:
        cache = os.environ.get('XDG_CACHE_HOME') or str(Path.home() / '.cache')
        root = str(Path(cache) / 'unbound' / 'speedtree-samples')
    source = Path(root) / SAMPLE_SET
    if not source.is_dir():
        raise SystemExit(
            f'speedtree7: the SpeedTree sample trees are not staged: no {source} '
            '(set UNBOUND_SPEEDTREE_SAMPLES to a directory with v7/; they are never part of the repository)'
        )
    return source


def split_spm(data):
    """Splits a .spm file into (gzip_prefix, srt_bytes_with_checksum)."""
    dec = zlib.decompressobj(16 + zlib.MAX_WBITS)
    dec.decompress(data)
    srt = bytearray(dec.unused_data)
    return data[: len(data) - len(srt)], srt


def with_checksum(prefix, srt):
    body = srt[:-2]
    s = 0
    for i in range(0, len(body) - 1, 2):
        s = (s + (body[i] | (body[i + 1] << 8))) & 0xffffffff
    if len(body) & 1:
        s = (s + body[-1]) & 0xffffffff
    while s >> 16:
        s = (s & 0xffff) + (s >> 16)
    chk = (~s) & 0xffff
    srt[-2] = chk & 0xff
    srt[-1] = (chk >> 8) & 0xff
    return prefix + bytes(srt)


def set_wind_options(data, options):
    prefix, srt = split_spm(data)
    for i in range(28):
        srt[1396 + i] = 0
    for opt in options:
        srt[1396 + opt] = 1
    return with_checksum(prefix, srt)


def strip_billboard(data):
    prefix, srt = split_spm(data)
    pos = 1440
    n_str = struct.unpack_from('<I', srt, pos)[0]
    pos += 4
    lens = [struct.unpack_from('<II', srt, pos + 8 * i)[1] for i in range(n_str)]
    pos += 8 * n_str + sum(lens)
    n_col = struct.unpack_from('<I', srt, pos)[0]
    pos += 4 + n_col * 36
    vb_start = pos
    vb_nimg = struct.unpack_from('<I', srt, pos + 12)[0]
    pos += 16 + 16 * vb_nimg + ((vb_nimg + 3) & ~3)
    vb_nv, vb_ni = struct.unpack_from('<II', srt, pos)
    pos += 8 + 8 * vb_nv + ((vb_ni * 2 + 3) & ~3)
    new_srt = bytearray(srt[:vb_start] + struct.pack('<3fIII', 0.0, 0.0, 0.0, 0, 0, 0) + srt[pos:])
    return with_checksum(prefix, new_srt)


def locate_render_states_and_geometry(srt):
    pos = 1440
    n_str = struct.unpack_from('<I', srt, pos)[0]
    pos += 4
    lens = [struct.unpack_from('<II', srt, pos + 8 * i)[1] for i in range(n_str)]
    pos += 8 * n_str + sum(lens)
    n_col = struct.unpack_from('<I', srt, pos)[0]
    pos += 4 + n_col * 36
    vb_nimg = struct.unpack_from('<I', srt, pos + 12)[0]
    pos += 16 + 16 * vb_nimg + ((vb_nimg + 3) & ~3)
    vb_nv, vb_ni = struct.unpack_from('<II', srt, pos)
    pos += 8 + 8 * vb_nv + ((vb_ni * 2 + 3) & ~3)
    pos += 4 + 32 + 48 + 20
    rs_pos = pos
    n_rs = struct.unpack_from('<I', srt, pos)[0]
    pos += 4 + (n_rs + 1) * 720
    return rs_pos, n_rs, pos


def flip_rs0_to_mesh(data):
    """Mutates render state 0 from Branch (byte 236) to GeometryKind.Mesh (byte 240)."""
    prefix, srt = split_spm(data)
    rs_pos, _, _ = locate_render_states_and_geometry(srt)
    rs0 = rs_pos + 4
    srt[rs0 + 236:rs0 + 241] = bytes([0, 0, 0, 0, 1])
    return with_checksum(prefix, srt)


def keep_lod0_only(data):
    """Keeps only mesh LOD 0 (plus vertical billboard) to produce a 2-LOD tree."""
    prefix, srt = split_spm(data)
    rs_pos, _, geom_pos = locate_render_states_and_geometry(srt)
    n_lods = struct.unpack_from('<I', srt, geom_pos + 12)[0]
    lod_headers_pos = geom_pos + 16
    lod0_ndc = struct.unpack_from('<I', srt, lod_headers_pos)[0]
    total_ndc = sum(struct.unpack_from('<I', srt, lod_headers_pos + i * 24)[0] for i in range(n_lods))
    dc_headers_pos = lod_headers_pos + n_lods * 24
    bufs_pos = dc_headers_pos + total_ndc * 40
    p = bufs_pos
    for di in range(lod0_ndc):
        dc_off = dc_headers_pos + di * 40
        rs_idx, nv = struct.unpack_from('<II', srt, dc_off + 8)
        ni = struct.unpack_from('<I', srt, dc_off + 24)[0]
        is32 = srt[dc_off + 28] != 0
        stride = srt[rs_pos + 4 + rs_idx * 720 + 712]
        p += nv * stride + ni * (4 if is32 else 2)
        if p & 3:
            p += 4 - (p & 3)
    new_srt = bytearray(srt[:geom_pos + 12])
    new_srt += struct.pack('<I', 1)
    new_srt += srt[lod_headers_pos:lod_headers_pos + 24]
    new_srt += srt[dc_headers_pos:dc_headers_pos + lod0_ndc * 40]
    new_srt += srt[bufs_pos:p]
    new_srt += b'\x00\x00'
    return with_checksum(prefix, new_srt)


def meta_v7(guid, *, file_id_type=2, material_location=1, scale_factor=0.3048, unit_conversion=1,
            motion_vector=-1, smooth=1, animate=1, bb_fade=0.25, fade_out=0.25, has_billboard=1,
            enable_hue=0, enable_bump=1, alpha_test=0.33, selected_wind=4, colliders=1, rigidbody=1,
            mesh_lods=3):
    if mesh_lods == 1:
        levels = [(0, 0.5, 1, 1, selected_wind)]
    elif mesh_lods == 2:
        levels = [
            (0, 0.5, 1, 1, selected_wind),
            (0, 0.25 if has_billboard else 0.01, 1, 1, selected_wind),
        ]
    else:
        levels = [
            (0, 0.5, 1, 1, selected_wind),
            (0, 0.25, 1, 1, selected_wind),
            (0, 0.125 if has_billboard else 0.01, 1, 1, selected_wind),
        ]
    if has_billboard:
        levels.append((1, 0.01, 0, 0, min(selected_wind, 1)))
    lod_yaml = ''
    for over, height, lp, rp, wq in levels:
        lod_yaml += (
            f'  - enableSettingOverride: {over}\n'
            f'    height: {height}\n'
            f'    castShadows: 1\n'
            f'    receiveShadows: 1\n'
            f'    useLightProbes: {lp}\n'
            f'    reflectionProbeUsage: {rp}\n'
            f'    enableBump: {enable_bump}\n'
            f'    enableHue: {enable_hue}\n'
            f'    enableSubsurface: 1\n'
            f'    windQuality: {wq}\n'
        )
    return (
        f'fileFormatVersion: 2\n'
        f'guid: {guid}\n'
        f'SpeedTreeImporter:\n'
        f'  externalObjects: {{}}\n'
        f'  serializedVersion: 7\n'
        f'  mainColor: {{r: 1, g: 1, b: 1, a: 1}}\n'
        f'  hueVariation: {{r: 1, g: 0.5, b: 0, a: 0.1}}\n'
        f'  alphaTestRef: {alpha_test}\n'
        f'  enableHueVariation: {enable_hue}\n'
        f'  enableBumpMapping: {enable_bump}\n'
        f'  enableSubsurfaceScattering: 1\n'
        f'  bestWindQuality: 4\n'
        f'  selectedWindQuality: {selected_wind}\n'
        f'  enableShadowCasting: 1\n'
        f'  enableShadowReceiving: 1\n'
        f'  enableLightProbes: 1\n'
        f'  reflectionProbeEnumValue: 1\n'
        f'  hasBillboard: {has_billboard}\n'
        f'  lODSettings:\n'
        f'{lod_yaml}'
        f'  enableSmoothLODTransition: {smooth}\n'
        f'  animateCrossFading: {animate}\n'
        f'  billboardTransitionCrossFadeWidth: {bb_fade}\n'
        f'  fadeOutWidth: {fade_out}\n'
        f'  scaleFactor: {scale_factor}\n'
        f'  unitConversionEnumValue: {unit_conversion}\n'
        f'  motionVectorModeEnumValue: {motion_vector}\n'
        f'  generateColliders: {colliders}\n'
        f'  generateRigidbody: {rigidbody}\n'
        f'  materialVersion: 3\n'
        f'  materialLocation: {material_location}\n'
        f'  fileIDType: {file_id_type}\n'
        f'  userData: \n'
        f'  assetBundleName: \n'
        f'  assetBundleVariant: \n'
    )


def variant_meta(text, guid, settings, remaps):
    text = re.sub(r'(?m)^guid: \w+$', 'guid: ' + guid, text)
    for key, value in settings.items():
        text, n = re.subn(rf'(?m)^( +){key}: .*$', rf'\g<1>{key}: {value}', text)
        if n != 1:
            raise SystemExit(f'speedtree7: the sample .meta has no single {key}')
    if remaps == 'dangling':
        text, n = re.subn(r'guid: \w+, type: 2\}', 'guid: 0123456789abcdef0123456789abcdef, type: 2}', text)
        if n == 0:
            raise SystemExit('speedtree7: the sample .meta has no material remap')
    return text


def stage(project):
    source = samples()
    target = project / 'Assets' / 'Trees' / SAMPLE_SET
    shutil.copytree(source, target)

    broadleaf = (source / 'Broadleaf_Desktop_OptionsOn.spm').read_bytes()
    beech = (source / 'EU_Beech/EuropeanBeech_Desktop.spm').read_bytes()

    # Embedded materials, non-animated cross-fade widths, hue variation, custom cutoff and wind quality.
    (target / 'Broadleaf_Embedded.spm').write_bytes(broadleaf)
    (target / 'Broadleaf_Embedded.spm.meta').write_text(meta_v7(
        '71a1b2c3d4e5f60718293a4b5c6d7e01',
        animate=0, bb_fade=0.3, fade_out=0.4, enable_hue=1, alpha_test=0.45, selected_wind=2,
    ))

    # fileIDType 1, smooth transitions off, bump off, motionVector=0, no colliders/rigidbody, custom scale.
    (target / 'Broadleaf_FileId1.spm').write_bytes(broadleaf)
    (target / 'Broadleaf_FileId1.spm.meta').write_text(meta_v7(
        '71a1b2c3d4e5f60718293a4b5c6d7e02',
        file_id_type=1, smooth=0, animate=0, enable_bump=0, motion_vector=0,
        colliders=0, rigidbody=0, unit_conversion=4, scale_factor=0.5,
    ))

    # Inches conversion + motionVector=1.
    (target / 'Broadleaf_Inches.spm').write_bytes(broadleaf)
    (target / 'Broadleaf_Inches.spm.meta').write_text(meta_v7(
        '71a1b2c3d4e5f60718293a4b5c6d7e03',
        unit_conversion=3, motion_vector=1,
    ))

    # Dangling InPrefab material remaps -> null slots on MeshRenderer and BillboardAsset.
    (target / 'Broadleaf_Dangling.spm').write_bytes(broadleaf)
    (target / 'Broadleaf_Dangling.spm.meta').write_text(variant_meta(
        (source / 'Broadleaf_Desktop_OptionsOn.spm.meta').read_text(),
        '71a1b2c3d4e5f60718293a4b5c6d7e04', {'materialLocation': '1'}, 'dangling',
    ))

    # Stripped vertical billboard -> 3 mesh LODs only, no BillboardAsset/BillboardRenderer.
    (target / 'Broadleaf_NoBillboard.spm').write_bytes(strip_billboard(broadleaf))
    (target / 'Broadleaf_NoBillboard.spm.meta').write_text(meta_v7(
        '71a1b2c3d4e5f60718293a4b5c6d7e05', has_billboard=0,
    ))

    # GeometryKind.Mesh render state -> Meshes_0 material, GEOM_TYPE_MESH, zero UV1/UV2/UV3.
    (target / 'Broadleaf_GeomMesh.spm').write_bytes(flip_rs0_to_mesh(broadleaf))
    (target / 'Broadleaf_GeomMesh.spm.meta').write_text(meta_v7(
        '71a1b2c3d4e5f60718293a4b5c6d7e09',
    ))

    # 1 mesh LOD + 1 billboard (lodCount == 2) with animateCrossFading=0 -> lod[0].fadeWidth stays 0.
    (target / 'Broadleaf_Lod2.spm').write_bytes(keep_lod0_only(broadleaf))
    (target / 'Broadleaf_Lod2.spm.meta').write_text(meta_v7(
        '71a1b2c3d4e5f60718293a4b5c6d7e0a', animate=0, bb_fade=0.3, fade_out=0.4, mesh_lods=1,
    ))

    # fileIDType 0 with embedded materials -> verifies legacy material class-counter file IDs (2100000 + 2n).
    (target / 'Broadleaf_Fid0Embedded.spm').write_bytes(broadleaf)
    (target / 'Broadleaf_Fid0Embedded.spm.meta').write_text(meta_v7(
        '71a1b2c3d4e5f60718293a4b5c6d7e0b', file_id_type=0,
    ))

    # Beech beside bark + detail textures -> verifies Branches_0._DetailTex=Detail_Lichen vs Branches_1._DetailTex=Bark.
    detail_dir = target / 'EU_Beech_Detail'
    detail_dir.mkdir(parents=True, exist_ok=True)
    (detail_dir / 'Beech_WithDetail.spm').write_bytes(beech)
    (detail_dir / 'Beech_WithDetail.spm.meta').write_text(meta_v7('71a1b2c3d4e5f60718293a4b5c6d7e06'))
    shutil.copyfile(source / 'BroadleafBark.tga', detail_dir / 'EuropeanBeechBark.tga')
    (detail_dir / 'EuropeanBeechBark.tga.meta').write_text(variant_meta(
        (source / 'BroadleafBark.tga.meta').read_text(), '71a1b2c3d4e5f60718293a4b5c6d7e07', {}, False,
    ))
    shutil.copyfile(source / 'Broadleaf_Desktop_Atlas.tga', detail_dir / 'Detail_Lichen.tga')
    (detail_dir / 'Detail_Lichen.tga.meta').write_text(variant_meta(
        (source / 'Broadleaf_Desktop_Atlas.tga.meta').read_text(), '71a1b2c3d4e5f60718293a4b5c6d7e08', {}, False,
    ))

    print(f'staged {sum(1 for p in target.rglob("*") if p.is_file())} sample files and variants from {source}')


def meta_texture_v13(guid, alpha_is_transparency=0, mip_maps_preserve_coverage=0):
    return (
        'fileFormatVersion: 2\n'
        f'guid: {guid}\n'
        'TextureImporter:\n'
        '  internalIDToNameTable: []\n'
        '  externalObjects: {}\n'
        '  serializedVersion: 13\n'
        '  mipmaps:\n'
        '    mipMapMode: 0\n'
        '    enableMipMap: 1\n'
        '    sRGBTexture: 1\n'
        '    linearTexture: 0\n'
        '    fadeOut: 0\n'
        '    borderMipMap: 0\n'
        f'    mipMapsPreserveCoverage: {mip_maps_preserve_coverage}\n'
        '    alphaTestReferenceValue: 0.5\n'
        '    mipMapFadeDistanceStart: 1\n'
        '    mipMapFadeDistanceEnd: 3\n'
        '  bumpmap:\n'
        '    convertToNormalMap: 0\n'
        '    externalNormalMap: 0\n'
        '    heightScale: 0.25\n'
        '    normalMapFilter: 0\n'
        '    flipGreenChannel: 0\n'
        '  isReadable: 0\n'
        '  streamingMipmaps: 0\n'
        '  streamingMipmapsPriority: 0\n'
        '  vTOnly: 0\n'
        '  ignoreMipmapLimit: 0\n'
        '  grayScaleToAlpha: 0\n'
        '  generateCubemap: 6\n'
        '  cubemapConvolution: 0\n'
        '  seamlessCubemap: 0\n'
        '  textureFormat: -1\n'
        '  maxTextureSize: 2048\n'
        '  textureSettings:\n'
        '    serializedVersion: 2\n'
        '    filterMode: 1\n'
        '    aniso: 1\n'
        '    mipBias: 0\n'
        '    wrapU: 0\n'
        '    wrapV: 0\n'
        '    wrapW: 0\n'
        '  nPOTScale: 1\n'
        '  lightmap: 0\n'
        '  compressionQuality: 50\n'
        '  spriteMode: 0\n'
        '  spriteExtrude: 1\n'
        '  spriteMeshType: 1\n'
        '  alignment: 0\n'
        '  spritePivot: {x: 0.5, y: 0.5}\n'
        '  spritePixelsToUnits: 100\n'
        '  spriteBorder: {x: 0, y: 0, z: 0, w: 0}\n'
        '  spriteGenerateFallbackPhysicsShape: 1\n'
        '  alphaUsage: 1\n'
        f'  alphaIsTransparency: {alpha_is_transparency}\n'
        '  spriteTessellationDetail: -1\n'
        '  textureType: 0\n'
        '  textureShape: 1\n'
        '  singleChannelComponent: 0\n'
        '  flipbookRows: 1\n'
        '  flipbookColumns: 1\n'
        '  maxTextureSizeSet: 0\n'
        '  compressionQualitySet: 0\n'
        '  textureFormatSet: 0\n'
        '  ignorePngGamma: 0\n'
        '  applyGammaDecoding: 1\n'
        '  swizzle: 50462976\n'
        '  cookieLightType: 1\n'
        '  platformSettings:\n'
        '  - serializedVersion: 4\n'
        '    buildTarget: DefaultTexturePlatform\n'
        '    maxTextureSize: 2048\n'
        '    resizeAlgorithm: 0\n'
        '    textureFormat: -1\n'
        '    textureCompression: 1\n'
        '    compressionQuality: 50\n'
        '    crunchedCompression: 0\n'
        '    allowsAlphaSplitting: 0\n'
        '    overridden: 0\n'
        '    ignorePlatformSupport: 0\n'
        '    androidETC2FallbackOverride: 0\n'
        '    forceMaximumCompressionQuality_BC6H_BC7: 1\n'
        '  - serializedVersion: 4\n'
        '    buildTarget: Standalone\n'
        '    maxTextureSize: 2048\n'
        '    resizeAlgorithm: 0\n'
        '    textureFormat: -1\n'
        '    textureCompression: 1\n'
        '    compressionQuality: 50\n'
        '    crunchedCompression: 0\n'
        '    allowsAlphaSplitting: 0\n'
        '    overridden: 0\n'
        '    ignorePlatformSupport: 0\n'
        '    androidETC2FallbackOverride: 0\n'
        '    forceMaximumCompressionQuality_BC6H_BC7: 1\n'
        '  spriteSheet:\n'
        '    serializedVersion: 2\n'
        '    sprites: []\n'
        '    outline: []\n'
        '    customData: \n'
        '    physicsShape: []\n'
        '    bones: []\n'
        '    spriteID: \n'
        '    internalID: 0\n'
        '    vertices: []\n'
        '    indices: \n'
        '    edges: []\n'
        '    weights: []\n'
        '    secondaryTextures: []\n'
        '    spriteCustomMetadata:\n'
        '      entries: []\n'
        '    nameFileIdTable: {}\n'
        '  mipmapLimitGroupName: \n'
        '  pSDRemoveMatte: 0\n'
        '  userData: \n'
        '  assetBundleName: \n'
        '  assetBundleVariant: \n'
    )


def stage_fresh(project):
    """The v7 samples without any .meta or material file, plus fresh wind/billboard/alpha variants."""
    source = samples()
    target = project / 'Assets' / 'Trees' / SAMPLE_SET
    for f in sorted(source.rglob('*')):
        rel = f.relative_to(source)
        if not f.is_file() or f.suffix in ('.meta', '.mat') or any(p == 'Materials' or p.endswith(' Materials') for p in rel.parts[:-1]):
            continue
        (target / rel).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(f, target / rel)

    broadleaf = (source / 'Broadleaf_Desktop_OptionsOn.spm').read_bytes()
    # Fresh wind quality variants (no .meta -> generated from SRT 07.0.0; covers all 6 qualities
    # 0..5, level-2/directional/computed flags staying at Fastest, and non-global flags staying at None).
    (target / 'Broadleaf_WindNone.spm').write_bytes(set_wind_options(broadleaf, []))
    (target / 'Broadleaf_WindNoGlobal.spm').write_bytes(set_wind_options(broadleaf, [4, 16]))
    (target / 'Broadleaf_WindFastest.spm').write_bytes(set_wind_options(broadleaf, [0]))
    (target / 'Broadleaf_WindFast.spm').write_bytes(set_wind_options(broadleaf, [0, 14]))
    (target / 'Broadleaf_WindBetter.spm').write_bytes(set_wind_options(broadleaf, [0, 2]))
    (target / 'Broadleaf_WindLevel2Only.spm').write_bytes(set_wind_options(broadleaf, [0, 3, 8, 10, 15, 19, 21]))
    (target / 'Broadleaf_WindPalm.spm').write_bytes(set_wind_options(broadleaf, [0, 4]))
    (target / 'Broadleaf_NoBillboard.spm').write_bytes(strip_billboard(broadleaf))

    # AlphaCheck: tree with existing .meta beside 24-bit Bark (stays alphaIsTransparency=0)
    # and 32-bit Atlas with alphaIsTransparency=0 (reimports to 1 + mipMapsPreserveCoverage=1).
    alpha_dir = target / 'AlphaCheck'
    alpha_dir.mkdir(parents=True, exist_ok=True)
    (alpha_dir / 'Broadleaf_Alpha.spm').write_bytes(broadleaf)
    (alpha_dir / 'Broadleaf_Alpha.spm.meta').write_text(meta_v7('72a1b2c3d4e5f60718293a4b5c6d7e01'))
    shutil.copyfile(source / 'BroadleafBark.tga', alpha_dir / 'BroadleafBark.tga')
    (alpha_dir / 'BroadleafBark.tga.meta').write_text(variant_meta(
        (source / 'BroadleafBark.tga.meta').read_text(), '72a1b2c3d4e5f60718293a4b5c6d7e02', {}, False,
    ))
    shutil.copyfile(source / 'Broadleaf_Desktop_Atlas.tga', alpha_dir / 'Broadleaf_Desktop_Atlas.tga')
    (alpha_dir / 'Broadleaf_Desktop_Atlas.tga.meta').write_text(
        meta_texture_v13('72a1b2c3d4e5f60718293a4b5c6d7e03', alpha_is_transparency=0, mip_maps_preserve_coverage=0)
    )

    (project / PROFILE_MARKER).write_text('fresh\n')
    print(f'staged {sum(1 for p in target.rglob("*") if p.is_file())} files of the fresh profile from {source}')


def _spm_checksum(body):
    s = 0
    n = len(body)
    for i in range(0, n - 1, 2):
        s = (s + (body[i] | (body[i + 1] << 8))) & 0xffffffff
    if n & 1:
        s = (s + body[-1]) & 0xffffffff
    while s >> 16:
        s = (s & 0xffff) + (s >> 16)
    return (~s) & 0xffff


def _set_vertex_prop(rs, prop, fmt, offsets):
    b = 465 + prop * 13
    rs[b] = fmt
    for i, off in enumerate(offsets):
        rs[b + 1 + i] = i
        rs[b + 5 + i] = i
        rs[b + 9 + i] = off


def _make_render_state(kind, tex_idxs, stride, props, *, has_seam=False, is_bb=False):
    rs = bytearray(720)
    for t, sidx in enumerate(tex_idxs):
        struct.pack_into('<I', rs, 8 + 8 * t + 4, sidx)
    if has_seam:
        struct.pack_into('<I', rs, 172, 1)
    if not is_bb:
        kind_off = {'Branch': 236, 'Frond': 237, 'Leaf': 238, 'FacingLeaf': 239, 'Mesh': 240}[kind]
        rs[kind_off] = 1
    for p in range(19):
        b = 465 + p * 13
        rs[b] = 255
        for k in range(1, 9):
            rs[b + k] = 255
    for prop, offsets in props.items():
        _set_vertex_prop(rs, prop, 0, offsets)
    rs[712] = stride
    return bytes(rs)


def build_synthetic_spm(has_billboard=True, wind_opts=(0, 16), mesh_lods=2):
    """Builds a clean self-contained SpeedTree 7 (.spm) tree with all 5 geometry kinds,
    a vertical billboard, capsule + sphere colliders, and SRT 07.0.0 wind data."""
    gz = gzip.compress(b'<?xml version="1.0"?><SpeedTree Version="5"/>', mtime=0)
    srt = bytearray()
    header = bytearray(1440)
    header[0:16] = b'SRT 07.0.0\x00\x00\x00\x00\x00\x00'
    header[16] = 0  # little-endian
    header[17] = 3  # Y-up left-handed (Unity)
    header[18] = 0  # unflipped texcoords
    struct.pack_into('<6f', header, 20, -2.0, 0.0, -2.0, 2.0, 10.0, 2.0)
    struct.pack_into('<4f', header, 64, 14.0, 12.0, 0.0, 1.5)
    for i in range(10):
        for j in range(10):
            struct.pack_into('<f', header, 64 + (4 + i * 10 + j) * 4, 0.1 * (j + 1))
    struct.pack_into('<2f', header, 64 + 104 * 4, 30.0, 1.0)
    for j in range(10):
        struct.pack_into('<f', header, 64 + (106 + j) * 4, 0.5 * (j + 1))
        struct.pack_into('<f', header, 64 + (116 + j) * 4, 0.25)
    struct.pack_into('<f', header, 64 + 126 * 4, 2.0)
    struct.pack_into('<f', header, 64 + 192 * 4, 1.5)
    struct.pack_into('<f', header, 64 + 304 * 4, 1.0)
    struct.pack_into('<f', header, 64 + 316 * 4, 0.002)
    struct.pack_into('<f', header, 64 + 322 * 4, 0.5)
    struct.pack_into('<2f', header, 64 + 327 * 4, 0.25, 0.55)
    for opt in wind_opts:
        header[1396 + opt] = 1
    struct.pack_into('<4f', header, 1424, -1.0, 2.0, 3.0, 12.0)
    srt += header

    strings = ['', 'SynthBark.tga', 'SynthBark_Normal.tga', 'SynthAtlas.tga', 'SynthAtlas_Normal.tga', 'SynthDetail.tga']
    encoded = []
    srt += struct.pack('<I', len(strings))
    for s in strings:
        raw = s.encode('utf-8')
        padded = ((len(raw) + 1) + 3) & ~3
        buf = bytearray(padded)
        buf[:len(raw)] = raw
        encoded.append(bytes(buf))
        srt += struct.pack('<II', 0, padded)
    for b in encoded:
        srt += b

    # 2 collisions: 1 capsule + 1 sphere.
    srt += struct.pack('<I', 2)
    srt += struct.pack('<II3f3ff', 0, 0, 0.0, 0.0, 0.0, 0.0, 6.0, 0.0, 0.5)
    srt += struct.pack('<II3f3ff', 0, 0, 0.0, 8.0, 0.0, 0.0, 8.0, 0.0, 1.0)

    # Vertical billboard.
    srt += struct.pack('<3f', 8.0, 10.0, -0.5)
    if has_billboard:
        srt += struct.pack('<I', 2)
        srt += struct.pack('<4f', 0.0, 0.0, 0.5, 1.0)
        srt += struct.pack('<4f', 0.5, 0.0, 0.5, 1.0)
        srt += bytes([0, 1, 0, 0])
        srt += struct.pack('<II', 4, 6)
        srt += struct.pack('<8f', 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0)
        srt += struct.pack('<6H', 0, 1, 2, 0, 2, 3)
    else:
        srt += struct.pack('<III', 0, 0, 0)

    srt += bytes(104)  # horizontal billboard + custom data

    common_props = {0: (0, 4, 8), 1: (12, 16), 2: (20, 24, 28), 16: (32, 36, 40), 18: (44,), 3: (48, 52, 56), 8: (60, 64)}
    rs_branch = _make_render_state('Branch', [1, 2, 5, 0, 0, 0, 0, 0], 96, {**common_props, 15: (84, 88)})
    rs_frond = _make_render_state('Frond', [3, 4, 0, 0, 0, 0, 0, 0], 96, {**common_props, 9: (68, 72, 76)})
    rs_leaf = _make_render_state('Leaf', [3, 4, 0, 0, 0, 0, 0, 0], 96, {**common_props, 9: (68, 72, 76), 10: (80,), 11: (84, 88, 92)})
    rs_facing = _make_render_state('FacingLeaf', [3, 4, 0, 0, 0, 0, 0, 0], 100, {**common_props, 9: (68, 72, 76), 10: (80,), 5: (84, 88, 92), 6: (96,)})
    rs_mesh = _make_render_state('Mesh', [1, 0, 0, 0, 0, 0, 0, 0], 96, common_props)
    rs_bb = _make_render_state('Billboard', [3, 4, 0, 0, 0, 0, 0, 0], 24, {}, is_bb=True)

    srt += struct.pack('<I', 5)
    srt += rs_branch + rs_frond + rs_leaf + rs_facing + rs_mesh + rs_bb

    def make_tri_vb(stride, y_base, extra_offset=0.0):
        buf = bytearray()
        verts = [
            (-1.0, y_base, 0.0, 0.0, 0.2),
            (1.0, y_base, 0.0, 1.0, 0.2),
            (0.0, y_base + 2.0, 0.5, 0.5, 0.8),
        ]
        for x, y, z, u, v in verts:
            rec = bytearray(stride)
            struct.pack_into('<3f', rec, 0, x, y, z)
            struct.pack_into('<2f', rec, 12, u, v)
            struct.pack_into('<3f', rec, 20, 0.0, 0.0, 1.0)
            struct.pack_into('<3f', rec, 32, 1.0, 0.0, 0.0)
            struct.pack_into('<f', rec, 44, 0.8)
            struct.pack_into('<3f', rec, 48, x * 0.9, y * 0.9, z * 0.9)
            struct.pack_into('<2f', rec, 60, 0.2, 0.4)
            struct.pack_into('<3f', rec, 68, 0.1, 0.2, 0.3)
            struct.pack_into('<f', rec, 80, 1.0)
            struct.pack_into('<3f', rec, 84, 0.1 + extra_offset, 0.2, 0.3)
            if stride >= 100:
                struct.pack_into('<f', rec, 96, 0.75)
            buf += rec
        return bytes(buf)

    lod_draws = [
        [(0, 3, make_tri_vb(96, 0.0), [0, 1, 2]),
         (1, 3, make_tri_vb(96, 2.0), [0, 1, 2]),
         (2, 3, make_tri_vb(96, 4.0, 0.5), [0, 1, 2]),
         (3, 3, make_tri_vb(100, 6.0, 0.2), [0, 1, 2]),
         (4, 3, make_tri_vb(96, 1.0), [0, 1, 2])],
    ]
    if mesh_lods >= 2:
        lod_draws.append([(0, 3, make_tri_vb(96, 0.0), [0, 1, 2])])

    srt += struct.pack('<4I', 0, 0, 0, len(lod_draws))
    for draws in lod_draws:
        srt += struct.pack('<I', len(draws)) + bytes(20)
    for draws in lod_draws:
        for rs_idx, nv, vb, inds in draws:
            dc = bytearray(40)
            struct.pack_into('<I', dc, 8, rs_idx)
            struct.pack_into('<I', dc, 12, nv)
            struct.pack_into('<I', dc, 24, len(inds))
            dc[28] = 0
            srt += dc
    for draws in lod_draws:
        for rs_idx, nv, vb, inds in draws:
            srt += vb
            for idx in inds:
                srt += struct.pack('<H', idx)
            if len(srt) & 3:
                srt += bytes(4 - (len(srt) & 3))

    srt += struct.pack('<H', _spm_checksum(bytes(srt)))
    return gz + bytes(srt)


def _make_tga(w, h, bpp, rgba):
    hdr = bytearray(18)
    hdr[2] = 2
    struct.pack_into('<HH', hdr, 12, w, h)
    hdr[16] = bpp
    hdr[17] = 8 if bpp == 32 else 0
    r, g, b, a = rgba
    pix = bytes(([b, g, r, a] if bpp == 32 else [b, g, r]) * (w * h))
    return bytes(hdr) + pix


def stage_synthetic(project):
    """Self-contained synthetic SpeedTree 7 fixtures requiring no external samples:
    all 5 geometry kinds, vertical billboard, colliders, wind, fresh .meta + alpha pass,
    OnPreprocessSpeedTree / OnPostprocessSpeedTree edits, SaveAndReimport, and corrupt .spm."""
    target = project / 'Assets' / 'Trees' / 'synth'
    target.mkdir(parents=True, exist_ok=True)
    (project / 'Assets' / 'Trees.meta').write_text('fileFormatVersion: 2\nguid: 73000000000000000000000000000001\nfolderAsset: yes\nDefaultImporter:\n  externalObjects: {}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n')
    (project / 'Assets' / 'Trees' / 'synth.meta').write_text('fileFormatVersion: 2\nguid: 73000000000000000000000000000002\nfolderAsset: yes\nDefaultImporter:\n  externalObjects: {}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n')

    # Synthetic textures with pre-configured alpha transparency so normal trees import cleanly once.
    tex_specs = [
        ('SynthBark.tga', 24, (120, 80, 50, 255), '73000000000000000000000000000011', 0, 0),
        ('SynthBark_Normal.tga', 24, (128, 128, 255, 255), '73000000000000000000000000000012', 0, 0),
        ('SynthAtlas.tga', 32, (60, 140, 50, 200), '73000000000000000000000000000013', 1, 1),
        ('SynthAtlas_Normal.tga', 24, (128, 128, 255, 255), '73000000000000000000000000000014', 0, 0),
        ('SynthDetail.tga', 32, (90, 110, 70, 180), '73000000000000000000000000000015', 1, 1),
    ]
    for name, bpp, rgba, guid, alpha_tr, cov in tex_specs:
        (target / name).write_bytes(_make_tga(4, 4, bpp, rgba))
        (target / (name + '.meta')).write_text(meta_texture_v13(guid, alpha_is_transparency=alpha_tr, mip_maps_preserve_coverage=cov))

    valid = build_synthetic_spm()
    for name, guid in [
        ('SynthTree.spm', '73000000000000000000000000000021'),
        ('SynthPreEdited.spm', '73000000000000000000000000000022'),
        ('SynthPostEdited.spm', '73000000000000000000000000000023'),
        ('SynthReimport.spm', '73000000000000000000000000000024'),
    ]:
        (target / name).write_bytes(valid)
        (target / (name + '.meta')).write_text(meta_v7(guid, scale_factor=0.5, unit_conversion=4, mesh_lods=2))

    # Fresh first-import tree without .meta beside 24-bit bark and 32-bit atlas (alphaIsTransparency=0 -> 1).
    fresh_dir = target / 'Fresh'
    fresh_dir.mkdir(parents=True, exist_ok=True)
    (target / 'Fresh.meta').write_text('fileFormatVersion: 2\nguid: 73000000000000000000000000000030\nfolderAsset: yes\nDefaultImporter:\n  externalObjects: {}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n')
    (fresh_dir / 'SynthFresh.spm').write_bytes(valid)
    (fresh_dir / 'SynthBark.tga').write_bytes(_make_tga(4, 4, 24, (120, 80, 50, 255)))
    (fresh_dir / 'SynthBark.tga.meta').write_text(meta_texture_v13('73000000000000000000000000000031', alpha_is_transparency=0, mip_maps_preserve_coverage=0))
    (fresh_dir / 'SynthAtlas.tga').write_bytes(_make_tga(4, 4, 32, (60, 140, 50, 200)))
    (fresh_dir / 'SynthAtlas.tga.meta').write_text(meta_texture_v13('73000000000000000000000000000032', alpha_is_transparency=0, mip_maps_preserve_coverage=0))

    # Corrupt .spm files (no .meta) matching Unity 6000.0.71f1's DefaultAsset + SpeedTreeImporter fallback.
    (target / 'CorruptEmpty.spm').write_bytes(b'')
    (target / 'CorruptText.spm').write_bytes(b'not a speedtree file\n')
    bad_chk = bytearray(valid)
    bad_chk[-1] ^= 0xff
    (target / 'CorruptChecksum.spm').write_bytes(bytes(bad_chk))
    (target / 'CorruptTruncated.spm').write_bytes(valid[:200])

    # Replace Probe.unity with an empty scene so missing Broadleaf/Beech GUIDs do not warn.
    (project / 'Assets' / 'Scenes' / 'Probe.unity').write_text(
        '%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n'
        '--- !u!29 &1\nOcclusionCullingSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 2\n'
        '--- !u!104 &2\nRenderSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 10\n'
        '--- !u!157 &3\nLightmapSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 13\n'
        '--- !u!196 &4\nNavMeshSettings:\n  serializedVersion: 2\n  m_ObjectHideFlags: 0\n'
    )

    (project / PROFILE_MARKER).write_text('synthetic\n')
    print(f'staged {sum(1 for p in target.rglob("*") if p.is_file())} synthetic SpeedTree 7 files')


PROFILES = {None: None, 'fresh': stage_fresh, 'synthetic': stage_synthetic}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('mode', choices=('record', 'publish', 'gate'))
    parser.add_argument('labels', nargs='*')
    parser.add_argument('--label', default=None)
    parser.add_argument('--profile', choices=[p for p in PROFILES if p], default=None,
                        help='fresh: samples without .meta; synthetic: self-contained authored .spm fixtures')
    parser.add_argument('--if-staged', action='store_true',
                        help='gate only where the samples are staged; elsewhere print SKIPPED and succeed')
    args = parser.parse_args()
    label = args.label or time.strftime('check-%Y%m%d-%H%M%S-') + str(os.getpid())
    configure = PROFILES[args.profile] or stage
    needs_samples = args.profile != 'synthetic'
    if args.mode == 'record':
        if needs_samples:
            samples()
        return value_probe.record(PROBE, 'ProbeRunner.Record', VARIABLE, label, True, macos_batch=True, configure=configure)
    if args.mode == 'publish':
        return value_probe.publish(PROBE, args.labels, profile=args.profile)
    if needs_samples:
        try:
            samples()
        except SystemExit as absent:
            if not args.if_staged:
                raise
            print(f'speedtree7: SKIPPED, nothing compared: {absent}')
            return 0
    residuals = f'residuals-{args.profile}.json' if args.profile else 'residuals.json'
    return value_probe.gate(
        PROBE, VARIABLE, label, 0, ['--frames', '10', '--size', '64x64'],
        configure=configure, profile=args.profile,
        residuals_file=residuals,
    )


if __name__ == '__main__':
    sys.exit(main())

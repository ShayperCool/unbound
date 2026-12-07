#!/usr/bin/env python3
"""Authoring script that generates deterministic textures, YAML assets, scripts, and .meta files
for tests/projects/maintypeunloaded. Run once to (re)create the committed assets."""
import hashlib
from pathlib import Path
import struct
import zlib

ROOT = Path(__file__).resolve().parent
ASSETS = ROOT / 'Assets'


def guid_for(key: str) -> str:
    return hashlib.md5(f'maintypeunloaded:{key}'.encode('utf-8')).hexdigest()


def write_text(path: Path, text: str):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding='utf-8', newline='\n')


def write_bytes(path: Path, data: bytes):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def folder_meta(path: Path, key: str):
    write_text(
        Path(str(path) + '.meta'),
        f'fileFormatVersion: 2\nguid: {guid_for("folder:" + key)}\nfolderAsset: yes\nDefaultImporter:\n  externalObjects: {{}}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n',
    )


def script_meta(path: Path, key: str) -> str:
    g = guid_for('script:' + key)
    write_text(
        Path(str(path) + '.meta'),
        f'fileFormatVersion: 2\nguid: {g}\nMonoImporter:\n  externalObjects: {{}}\n  serializedVersion: 2\n  defaultReferences: []\n  executionOrder: 0\n  icon: {{instanceID: 0}}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n',
    )
    return g


def native_meta(path: Path, key: str, main_id: int = 0) -> str:
    g = guid_for('native:' + key)
    write_text(
        Path(str(path) + '.meta'),
        f'fileFormatVersion: 2\nguid: {g}\nNativeFormatImporter:\n  externalObjects: {{}}\n  mainObjectFileID: {main_id}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n',
    )
    return g


def texture_meta(path: Path, key: str, texture_type: int, texture_shape: int,
                 sprite_mode: int = 0, light_type: int = 0,
                 rows: int = 1, cols: int = 1, npot_scale: int = 1) -> str:
    g = guid_for('tex:' + key)
    write_text(
        Path(str(path) + '.meta'),
        f'''fileFormatVersion: 2
guid: {g}
TextureImporter:
  internalIDToNameTable: []
  externalObjects: {{}}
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
  streamingMipmaps: 0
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
    filterMode: -1
    aniso: -1
    mipBias: -100
    wrapU: -1
    wrapV: -1
    wrapW: -1
  nPOTScale: {npot_scale}
  lightmap: 0
  compressionQuality: 50
  spriteMode: {sprite_mode}
  spriteExtrude: 1
  spriteMeshType: 1
  alignment: 0
  spritePivot: {{x: 0.5, y: 0.5}}
  spritePixelsToUnits: 100
  spriteBorder: {{x: 0, y: 0, z: 0, w: 0}}
  spriteGenerateFallbackPhysicsShape: 1
  alphaUsage: 1
  alphaIsTransparency: 0
  spriteTessellationDetail: -1
  textureType: {texture_type}
  textureShape: {texture_shape}
  singleChannelComponent: 0
  flipbookRows: {rows}
  flipbookColumns: {cols}
  maxTextureSizeSet: 0
  compressionQualitySet: 0
  textureFormatSet: 0
  ignorePngGamma: 0
  applyGammaDecoding: 0
  swizzle: 50462976
  cookieLightType: {light_type}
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
    nameFileIdTable: {{}}
  mipmapLimitGroupName: 
  pSDRemoveMatte: 0
  userData: 
  assetBundleName: 
  assetBundleVariant: 
''',
    )
    return g


def ihv_meta(path: Path, key: str) -> str:
    g = guid_for('ihv:' + key)
    write_text(
        Path(str(path) + '.meta'),
        f'''fileFormatVersion: 2
guid: {g}
IHVImageFormatImporter:
  externalObjects: {{}}
  serializedVersion: 1
  textureSettings:
    serializedVersion: 2
    filterMode: 1
    aniso: 1
    mipBias: 0
    wrapU: 0
    wrapV: 0
    wrapW: 0
  isReadable: 0
  sRGBTexture: 1
  streamingMipmaps: 0
  streamingMipmapsPriority: 0
  ignoreMipmapLimit: 0
  mipmapLimitGroupName: 
  userData: 
  assetBundleName: 
  assetBundleVariant: 
''',
    )
    return g


def make_png(width: int, height: int) -> bytes:
    def chunk(tag: bytes, data: bytes) -> bytes:
        return struct.pack('>I', len(data)) + tag + data + struct.pack('>I', zlib.crc32(tag + data) & 0xFFFFFFFF)
    ihdr = struct.pack('>IIBBBBB', width, height, 8, 6, 0, 0, 0)
    raw = bytearray()
    for y in range(height):
        raw.append(0)
        for x in range(width):
            raw.extend((int(x * 255 / max(1, width - 1)), int(y * 255 / max(1, height - 1)), 128, 255))
    return b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', ihdr) + chunk(b'IDAT', zlib.compress(bytes(raw))) + chunk(b'IEND', b'')


def make_exr(width: int, height: int) -> bytes:
    """Minimal valid uncompressed FLOAT RGBA OpenEXR."""
    def attr(name: bytes, kind: bytes, value: bytes) -> bytes:
        return name + b'\0' + kind + b'\0' + struct.pack('<I', len(value)) + value
    # Channels must be alphabetically ordered: A, B, G, R
    chlist = b''
    for ch in (b'A', b'B', b'G', b'R'):
        chlist += ch + b'\0' + struct.pack('<iB3xii', 2, 0, 1, 1)  # 2 = FLOAT
    chlist += b'\0'
    header = struct.pack('<II', 20000630, 2)
    header += attr(b'channels', b'chlist', chlist)
    header += attr(b'compression', b'compression', b'\x00')  # NO_COMPRESSION
    header += attr(b'dataWindow', b'box2i', struct.pack('<iiii', 0, 0, width - 1, height - 1))
    header += attr(b'displayWindow', b'box2i', struct.pack('<iiii', 0, 0, width - 1, height - 1))
    header += attr(b'lineOrder', b'lineOrder', b'\x00')
    header += attr(b'pixelAspectRatio', b'float', struct.pack('<f', 1.0))
    header += attr(b'screenWindowCenter', b'v2f', struct.pack('<ff', 0.0, 0.0))
    header += attr(b'screenWindowWidth', b'float', struct.pack('<f', 1.0))
    header += b'\0'
    line_bytes = width * 4 * 4  # 4 channels * 4 bytes/float
    offset_table_start = len(header)
    scanline_start = offset_table_start + height * 8
    offsets = bytearray()
    scanlines = bytearray()
    for y in range(height):
        offsets += struct.pack('<Q', scanline_start + len(scanlines))
        scanlines += struct.pack('<ii', y, line_bytes)
        for ch_val in (1.0, 0.25, 0.5, 1.5):  # A, B, G, R
            scanlines += struct.pack('<f', ch_val) * width
    return header + bytes(offsets) + bytes(scanlines)


def make_scripts() -> dict:
    scripts_dir = ASSETS / 'Scripts'
    scripts_dir.mkdir(parents=True, exist_ok=True)
    folder_meta(scripts_dir, 'Scripts')

    defs = {
        'PlainSo': 'using UnityEngine;\npublic class PlainSo : ScriptableObject { public int value; }\n',
        'NamespacedSo': 'using UnityEngine;\nnamespace ProbeNs { public class NamespacedSo : ScriptableObject { public string label; } }\n',
        'GenericBaseSo': 'using UnityEngine;\npublic abstract class GenericBaseSo<T> : ScriptableObject { public T item; }\n',
        'IntDerivedSo': 'public class IntDerivedSo : GenericBaseSo<int> { }\n',
        'SubSo': 'using UnityEngine;\npublic class SubSo : ScriptableObject { public int id; }\n',
        'TexRefSo': 'using UnityEngine;\npublic class TexRefSo : ScriptableObject { public Texture target; }\n',
        'ComponentScript': 'using UnityEngine;\npublic class ComponentScript : MonoBehaviour { public int count; }\n',
        'CustomPlayableSo': 'using UnityEngine.Playables;\npublic class CustomPlayableSo : PlayableAsset { public override Playable CreatePlayable(PlayableGraph graph, UnityEngine.GameObject owner) => Playable.Null; }\n',
        'CustomSignalSo': 'using UnityEngine;\npublic class CustomSignalSo : ScriptableObject { }\n',
        'CustomBrushSo': 'using UnityEngine;\npublic class CustomBrushSo : ScriptableObject { }\n',
    }
    guids = {}
    for name, src in defs.items():
        p = scripts_dir / f'{name}.cs'
        write_text(p, src)
        guids[name] = script_meta(p, name)
    return guids


def make_textures() -> dict:
    tex_dir = ASSETS / 'Textures'
    tex_dir.mkdir(parents=True, exist_ok=True)
    folder_meta(tex_dir, 'Textures')

    png16x8 = make_png(16, 8)
    png12x6 = make_png(12, 6)
    exr16x8 = make_exr(16, 8)

    cases = [
        ('Default_2D', 0, 1, 0, 0, 1, 1, 1, png16x8),
        ('Default_Cube', 0, 2, 0, 0, 1, 1, 1, png16x8),
        ('Default_2DArray', 0, 4, 0, 0, 2, 2, 1, png16x8),
        ('Default_3D', 0, 8, 0, 0, 2, 2, 1, png16x8),
        ('Normal_2D', 1, 1, 0, 0, 1, 1, 1, png16x8),
        ('Normal_Cube', 1, 2, 0, 0, 1, 1, 1, png16x8),
        ('Normal_2DArray', 1, 4, 0, 0, 2, 2, 1, png16x8),
        ('Normal_3D', 1, 8, 0, 0, 2, 2, 1, png16x8),
        ('GUI_2D', 2, 1, 0, 0, 1, 1, 1, png16x8),
        ('GUI_Cube', 2, 2, 0, 0, 1, 1, 1, png16x8),
        ('Cookie_2D_Spot', 4, 1, 0, 0, 1, 1, 1, png16x8),
        ('Cookie_Cube_Point', 4, 2, 0, 2, 1, 1, 1, png16x8),
        ('Cookie_Mismatch_SpotCube', 4, 2, 0, 0, 1, 1, 1, png16x8),
        ('Cookie_Mismatch_Point2D', 4, 1, 0, 2, 1, 1, 1, png16x8),
        ('Lightmap_2D', 6, 1, 0, 0, 1, 1, 1, png16x8),
        ('Lightmap_Cube', 6, 2, 0, 0, 1, 1, 1, png16x8),
        ('Cursor_2D', 7, 1, 0, 0, 1, 1, 1, png16x8),
        ('Cursor_Cube', 7, 2, 0, 0, 1, 1, 1, png16x8),
        ('Sprite_Single', 8, 1, 1, 0, 1, 1, 1, png16x8),
        ('Sprite_Multiple', 8, 1, 2, 0, 1, 1, 1, png16x8),
        ('Sprite_Polygon', 8, 1, 3, 0, 1, 1, 1, png16x8),
        ('Sprite_Cube', 8, 2, 1, 0, 1, 1, 1, png16x8),
        ('Single_2D', 10, 1, 0, 0, 1, 1, 1, png16x8),
        ('Single_Cube', 10, 2, 0, 0, 1, 1, 1, png16x8),
        ('Single_2DArray', 10, 4, 0, 0, 2, 2, 1, png16x8),
        ('Single_3D', 10, 8, 0, 0, 2, 2, 1, png16x8),
        ('DirLightmap_2D', 11, 1, 0, 0, 1, 1, 1, png16x8),
        ('Shadowmask_2D', 12, 1, 0, 0, 1, 1, 1, png16x8),
        ('Cube_NpotNoScale', 0, 2, 0, 0, 1, 1, 0, png12x6),
    ]
    guids = {}
    for name, ttype, tshape, smode, ltype, rows, cols, npot, img in cases:
        p = tex_dir / f'{name}.png'
        write_bytes(p, img)
        guids[name] = texture_meta(p, name, ttype, tshape, smode, ltype, rows, cols, npot)

    exr_path = tex_dir / 'Sky_Cube.exr'
    write_bytes(exr_path, exr16x8)
    guids['Sky_Cube'] = texture_meta(exr_path, 'Sky_Cube', 0, 2)

    corrupt_png = tex_dir / 'Corrupt.png'
    write_bytes(corrupt_png, b'NOTAPNG!')
    guids['CorruptPng'] = texture_meta(corrupt_png, 'CorruptPng', 0, 1)

    corrupt_dds = tex_dir / 'Corrupt.dds'
    write_bytes(corrupt_dds, b'NOTADDS!')
    guids['CorruptDds'] = ihv_meta(corrupt_dds, 'CorruptDds')

    # Tiny valid IHV files (4x4 BC1, 4x4 Cube BC1, 4x4 BC7 DX10, 4x4 ETC2 KTX, 4x4 ASTC)
    DDSD_CAPS, DDSD_HEIGHT, DDSD_WIDTH, DDSD_PIXELFORMAT, DDSD_LINEARSIZE = 0x1, 0x2, 0x4, 0x1000, 0x80000
    DDSCAPS_COMPLEX, DDSCAPS_TEXTURE = 0x8, 0x1000
    DDSCAPS2_CUBEMAP_ALL = 0x200 | 0x400 | 0x800 | 0x1000 | 0x2000 | 0x4000 | 0x8000
    DDPF_FOURCC = 0x4

    def write_dds(name: str, fourcc=None, dxgi=None, block_bytes: int = 8, cube: bool = False):
        faces = 6 if cube else 1
        flags = DDSD_CAPS | DDSD_HEIGHT | DDSD_WIDTH | DDSD_PIXELFORMAT | DDSD_LINEARSIZE
        pf = struct.pack('<II4sIIIII', 32, DDPF_FOURCC, b'DX10' if dxgi else fourcc, 0, 0, 0, 0, 0)
        caps = DDSCAPS_TEXTURE | (DDSCAPS_COMPLEX if cube else 0)
        hdr = struct.pack('<4sIIIIIII', b'DDS ', 124, flags, 4, 4, block_bytes, 0, 1)
        hdr += b'\0' * 44 + pf + struct.pack('<IIIII', caps, DDSCAPS2_CUBEMAP_ALL if cube else 0, 0, 0, 0)
        if dxgi:
            hdr += struct.pack('<IIIII', dxgi, 3, 4 if cube else 0, 1, 0)
        p = tex_dir / name
        write_bytes(p, hdr + bytes([0xAA]) * (block_bytes * faces))
        guids[name] = ihv_meta(p, name)

    write_dds('Ihv_2D_BC1.dds', fourcc=b'DXT1', block_bytes=8, cube=False)
    write_dds('Ihv_Cube_BC1.dds', fourcc=b'DXT1', block_bytes=8, cube=True)
    write_dds('Ihv_2D_BC7.dds', dxgi=98, block_bytes=16, cube=False)

    ktx_id = bytes([0xAB, 0x4B, 0x54, 0x58, 0x20, 0x31, 0x31, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A])
    ktx_hdr = ktx_id + struct.pack('<13I', 0x04030201, 0, 1, 0, 0x9278, 0x1908, 4, 4, 0, 0, 1, 1, 0)
    ktx_p = tex_dir / 'Ihv_2D_ETC2.ktx'
    write_bytes(ktx_p, ktx_hdr + struct.pack('<I', 16) + bytes([0x55]) * 16)
    guids['Ihv_2D_ETC2.ktx'] = ihv_meta(ktx_p, 'Ihv_2D_ETC2.ktx')

    astc_hdr = struct.pack('<I', 0x5CA1AB13) + bytes([4, 4, 1]) + (4).to_bytes(3, 'little') + (4).to_bytes(3, 'little') + (1).to_bytes(3, 'little')
    astc_p = tex_dir / 'Ihv_2D_ASTC.astc'
    write_bytes(astc_p, astc_hdr + bytes([0x33]) * 16)
    guids['Ihv_2D_ASTC.astc'] = ihv_meta(astc_p, 'Ihv_2D_ASTC.astc')

    return guids


def mono_doc(file_id: int, script_guid: str, name: str, script_file_id: int = 11500000, script_type: int = 3, extra: str = '') -> str:
    if script_guid:
        ref = f'{{fileID: {script_file_id}, guid: {script_guid}, type: {script_type}}}'
    else:
        ref = f'{{fileID: {script_file_id}}}'
    return f'''--- !u!114 &{file_id}
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  m_GameObject: {{fileID: 0}}
  m_Enabled: 1
  m_EditorHideFlags: 0
  m_Script: {ref}
  m_Name: {name}
  m_EditorClassIdentifier: 
{extra}'''


def make_yaml_assets(sguids: dict, tguids: dict):
    ydir = ASSETS / 'YamlAssets'
    ydir.mkdir(parents=True, exist_ok=True)
    folder_meta(ydir, 'YamlAssets')
    hdr = '%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n'

    def write_native(filename: str, body: str, main_id: int = 0):
        p = ydir / filename
        write_text(p, body)
        native_meta(p, filename, main_id=main_id)

    # CustomRenderTexture saved as .renderTexture (distinguishes class 86 vs class 84)
    write_native(
        'CustomRT.renderTexture',
        hdr + '''--- !u!86 &8600000
CustomRenderTexture:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {fileID: 0}
  m_PrefabInstance: {fileID: 0}
  m_PrefabAsset: {fileID: 0}
  m_Name: CustomRT
  serializedVersion: 6
  m_Width: 8
  m_Height: 8
  m_AntiAliasing: 1
  m_MipCount: -1
  m_DepthStencilFormat: 0
  m_ColorFormat: 4
  m_MipMap: 0
  m_GenerateMips: 0
  m_SRGB: 0
''',
        main_id=8600000,
    )

    # GUISkin (.guiskin -> class 114 with built-in script 12001)
    write_native(
        'Skin.guiskin',
        hdr + mono_doc(11400000, '0000000000000000e000000000000000', 'Skin', script_file_id=12001, script_type=0),
        main_id=11400000,
    )

    # Font (.fontsettings -> class 128)
    write_native(
        'FontFile.fontsettings',
        hdr + '''--- !u!128 &12800000
Font:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {fileID: 0}
  m_PrefabInstance: {fileID: 0}
  m_PrefabAsset: {fileID: 0}
  m_Name: FontFile
  serializedVersion: 5
  m_LineSpacing: 16
  m_DefaultMaterial: {fileID: 0}
  m_FontSize: 12
  m_Ascent: 12
  m_Descent: 0
  m_DefaultStyle: 0
  m_FontNames: []
  m_FallbackFonts: []
  m_FontRenderingMode: 0
  m_UseLegacyBoundsCalculation: 0
  m_ShouldRoundAdvanceValue: 1
''',
        main_id=12800000,
    )

    # Preset (.preset -> class 181963792)
    write_native(
        'PresetItem.preset',
        hdr + '''--- !u!181963792 &181963792
Preset:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {fileID: 0}
  m_PrefabInstance: {fileID: 0}
  m_PrefabAsset: {fileID: 0}
  m_Name: PresetItem
  m_TargetType:
    m_NativeTypeID: 4
    m_ManagedTypePPtr: {fileID: 0}
    m_ManagedTypeFallback: 
  m_Properties: []
  m_ExcludedProperties: []
''',
        main_id=181963792,
    )

    # .playable, .signal, .brush
    write_native('PlayableItem.playable', hdr + mono_doc(11400000, sguids['CustomPlayableSo'], 'PlayableItem'), main_id=11400000)
    write_native('SignalItem.signal', hdr + mono_doc(11400000, sguids['CustomSignalSo'], 'SignalItem'), main_id=11400000)
    write_native('BrushItem.brush', hdr + mono_doc(11400000, sguids['CustomBrushSo'], 'BrushItem'), main_id=11400000)

    # ScriptableObject .asset variants
    write_native('Plain.asset', hdr + mono_doc(11400000, sguids['PlainSo'], 'Plain', extra='  value: 7\n'), main_id=11400000)
    write_native('Namespaced.asset', hdr + mono_doc(11400000, sguids['NamespacedSo'], 'Namespaced', extra='  label: hi\n'), main_id=11400000)
    write_native('GenericDerived.asset', hdr + mono_doc(11400000, sguids['IntDerivedSo'], 'GenericDerived', extra='  item: 42\n'), main_id=11400000)
    write_native(
        'WithTexRef.asset',
        hdr + mono_doc(11400000, sguids['TexRefSo'], 'WithTexRef',
                       extra=f'  target: {{fileID: 8900000, guid: {tguids["Sky_Cube"]}, type: 3}}\n'),
        main_id=11400000,
    )

    # Multi-doc .asset cases
    # 1) Explicit mainObjectFileID pointing to 2nd doc
    write_native(
        'MultiExplicitMain.asset',
        hdr
        + mono_doc(101, sguids['SubSo'], 'SubFirst', extra='  id: 1\n')
        + mono_doc(202, sguids['PlainSo'], 'MultiExplicitMain', extra='  value: 2\n'),
        main_id=202,
    )
    # 2) Unset mainObjectFileID (0): Material doc 1 + MonoBehaviour doc 2 -> MonoBehaviour priority
    mat_doc = '''--- !u!21 &101
Material:
  serializedVersion: 8
  m_ObjectHideFlags: 0
  m_Name: SubMat
  m_Shader: {fileID: 46, guid: 0000000000000000f000000000000000, type: 0}
'''
    write_native(
        'MultiUnsetPriority.asset',
        hdr + mat_doc + mono_doc(202, sguids['PlainSo'], 'NotMatchingName', extra='  value: 3\n'),
        main_id=0,
    )
    # 3) Unset mainObjectFileID (0): two MonoBehaviours, 2nd matches asset name
    write_native(
        'MultiUnsetNameMatch.asset',
        hdr
        + mono_doc(101, sguids['SubSo'], 'OtherName', extra='  id: 1\n')
        + mono_doc(202, sguids['PlainSo'], 'MultiUnsetNameMatch', extra='  value: 4\n'),
        main_id=0,
    )
    # 4) Unset mainObjectFileID (0): two MonoBehaviours, neither matches name; 1st has id 101, 2nd has id 11400000
    write_native(
        'MultiUnsetOrder.asset',
        hdr
        + mono_doc(101, sguids['PlainSo'], 'Alpha', extra='  value: 5\n')
        + mono_doc(11400000, sguids['SubSo'], 'Beta', extra='  id: 6\n'),
        main_id=0,
    )
    # 5) Unset mainObjectFileID (0): AnimationClip (74) + Mesh (43) (neither in legacy priority list)
    clip_doc = '''--- !u!74 &101
AnimationClip:
  m_ObjectHideFlags: 0
  m_Name: ClipSub
  serializedVersion: 7
  m_Legacy: 0
  m_Compressed: 0
'''
    mesh_doc = '''--- !u!43 &202
Mesh:
  m_ObjectHideFlags: 0
  m_Name: MeshSub
  serializedVersion: 11
'''
    write_native('MultiUnsetFallback.asset', hdr + clip_doc + mesh_doc, main_id=0)
    write_native('MultiUnsetFallbackRev.asset', hdr + mesh_doc.replace('&202', '&101') + clip_doc.replace('&101', '&202'), main_id=0)

    # Missing / empty / component script .asset
    write_native('MissingScript.asset', hdr + mono_doc(11400000, 'deadbeefdeadbeefdeadbeefdeadbeef', 'MissingScript'), main_id=11400000)
    write_native('EmptyScript.asset', hdr + mono_doc(11400000, '', 'EmptyScript', script_file_id=0), main_id=11400000)
    write_native('ComponentScript.asset', hdr + mono_doc(11400000, sguids['ComponentScript'], 'ComponentScript'), main_id=11400000)

    # Non-MonoBehaviour .asset files
    write_native('MeshAsset.asset', hdr + mesh_doc.replace('&202', '&4300000').replace('MeshSub', 'MeshAsset'), main_id=4300000)
    write_native('ClipAsset.asset', hdr + clip_doc.replace('&101', '&7400000').replace('ClipSub', 'ClipAsset'), main_id=7400000)
    write_native('MatAsset.asset', hdr + mat_doc.replace('&101', '&2100000').replace('SubMat', 'MatAsset'), main_id=2100000)
    write_native(
        'TexAsset.asset',
        hdr + '''--- !u!28 &2800000
Texture2D:
  m_ObjectHideFlags: 0
  m_Name: TexAsset
  serializedVersion: 3
  m_Width: 2
  m_Height: 2
  m_CompleteImageSize: 16
  m_MipsStripped: 0
  m_TextureFormat: 4
  m_MipCount: 1
  m_IsReadable: 1
  m_ImageCount: 1
  m_TextureDimension: 2
  m_TextureSettings:
    serializedVersion: 2
    m_FilterMode: 1
    m_Aniso: 1
    m_MipBias: 0
    m_WrapU: 0
    m_WrapV: 0
    m_WrapW: 0
  m_ColorSpace: 0
  _typelessdata: ffffffff000000ffff0000ff00ff00ff
''',
        main_id=2800000,
    )

    # Malformed & empty .asset files
    write_native('Malformed.asset', 'not valid yaml ::: [\n  broken: {{{', main_id=0)
    write_native('EmptyFile.asset', '', main_id=0)


def main():
    editor_dir = ASSETS / 'Editor'
    editor_dir.mkdir(parents=True, exist_ok=True)
    folder_meta(editor_dir, 'Editor')
    sguids = make_scripts()
    tguids = make_textures()
    make_yaml_assets(sguids, tguids)


if __name__ == '__main__':
    main()

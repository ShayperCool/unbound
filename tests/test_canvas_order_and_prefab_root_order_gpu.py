#!/usr/bin/env python3
"""Headless GPU pixel-readback regression test for:
  1. ScreenSpaceCamera Canvas transparent draw ordering across distinct materials
     (foreground UI elements with lower signed Material instance ID must still render
     on top of earlier background/backdrop UI elements in hierarchy order, never
     occluded behind opaque panels or dimmed by semi-transparent backdrops).
  2. Legacy `serializedVersion: 2` prefab variant sibling ordering via `m_RootOrder`
     (unlisted nested PrefabInstance children appear after listed `m_Children` sorted
     stably by `m_RootOrder` ascending, so a `m_RootOrder: 1` banner renders on top of
     a `m_RootOrder: 0` backdrop even when listed earlier in YAML).

Verifies BOTH global region mean RGB and localized 16x16 tile max abs diff on real GPU
pixel readback.

Usage:
    python3 tests/test_canvas_order_and_prefab_root_order_gpu.py [--unbound /path/to/unbound]
"""

from __future__ import annotations

import argparse
import os
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

TESTS_DIR = Path(__file__).resolve().parent
REPO_ROOT = TESTS_DIR.parent

GUID_BASE = "11111111111111111111111111110001"
GUID_BANNER = "11111111111111111111111111110002"
GUID_BACKDROP = "11111111111111111111111111110003"
GUID_VARIANT = "11111111111111111111111111110004"
GUID_SCRIPT = "11111111111111111111111111110005"
GUID_MAT = "11111111111111111111111111110006"
GUID_SCENE = "11111111111111111111111111110007"


def meta_for(guid: str, importer: str = "DefaultImporter") -> str:
    return (
        "fileFormatVersion: 2\n"
        f"guid: {guid}\n"
        f"{importer}:\n"
        "  externalObjects: {}\n"
        "  userData: \n"
        "  assetBundleName: \n"
        "  assetBundleVariant: \n"
    )


PROJECT_VERSION = "m_EditorVersion: 6000.0.71f1\n"

PROJECT_SETTINGS = """%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!129 &1
PlayerSettings:
  m_ObjectHideFlags: 0
  serializedVersion: 26
  companyName: UnboundTest
  productName: CanvasOrderGpuTest
  defaultScreenWidth: 512
  defaultScreenHeight: 512
  m_ActiveColorSpace: 0
"""

TAG_MANAGER = """%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!78 &1
TagManager:
  serializedVersion: 2
  tags: []
  layers:
  - Default
  - TransparentFX
  - Ignore Raycast
  - 
  - Water
  - UI
  m_SortingLayers:
  - name: Default
    uniqueID: 0
    locked: 0
"""

BASE_PREFAB = """%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &10
GameObject:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {fileID: 0}
  m_PrefabInstance: {fileID: 0}
  m_PrefabAsset: {fileID: 0}
  serializedVersion: 6
  m_Component:
  - component: {fileID: 11}
  m_Layer: 5
  m_Name: VariantPanelRoot
  m_TagString: Untagged
  m_IsActive: 1
--- !u!224 &11
RectTransform:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {fileID: 0}
  m_PrefabInstance: {fileID: 0}
  m_PrefabAsset: {fileID: 0}
  m_GameObject: {fileID: 10}
  m_LocalRotation: {x: 0, y: 0, z: 0, w: 1}
  m_LocalPosition: {x: 0, y: 0, z: 0}
  m_LocalScale: {x: 1, y: 1, z: 1}
  m_Children:
  - {fileID: 12}
  m_Father: {fileID: 0}
  m_RootOrder: 0
  m_AnchorMin: {x: 0, y: 0}
  m_AnchorMax: {x: 1, y: 1}
  m_AnchoredPosition: {x: 0, y: 0}
  m_SizeDelta: {x: 0, y: 0}
  m_Pivot: {x: 0.5, y: 0.5}
--- !u!1 &13
GameObject:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {fileID: 0}
  m_PrefabInstance: {fileID: 0}
  m_PrefabAsset: {fileID: 0}
  serializedVersion: 6
  m_Component:
  - component: {fileID: 12}
  m_Layer: 5
  m_Name: VariantContainer
  m_TagString: Untagged
  m_IsActive: 1
--- !u!224 &12
RectTransform:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {fileID: 0}
  m_PrefabInstance: {fileID: 0}
  m_PrefabAsset: {fileID: 0}
  m_GameObject: {fileID: 13}
  m_LocalRotation: {x: 0, y: 0, z: 0, w: 1}
  m_LocalPosition: {x: 0, y: 0, z: 0}
  m_LocalScale: {x: 1, y: 1, z: 1}
  m_Children: []
  m_Father: {fileID: 11}
  m_RootOrder: 0
  m_AnchorMin: {x: 0, y: 0}
  m_AnchorMax: {x: 1, y: 1}
  m_AnchoredPosition: {x: 0, y: 0}
  m_SizeDelta: {x: 0, y: 0}
  m_Pivot: {x: 0.5, y: 0.5}
"""

BANNER_PREFAB = """%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_ObjectHideFlags: 0
  serializedVersion: 6
  m_Component:
  - component: {fileID: 101}
  m_Layer: 5
  m_Name: Banner
  m_TagString: Untagged
  m_IsActive: 1
--- !u!224 &101
RectTransform:
  m_ObjectHideFlags: 0
  m_GameObject: {fileID: 100}
  m_LocalRotation: {x: 0, y: 0, z: 0, w: 1}
  m_LocalPosition: {x: 0, y: 0, z: 0}
  m_LocalScale: {x: 1, y: 1, z: 1}
  m_Children: []
  m_Father: {fileID: 0}
  m_RootOrder: 0
  m_AnchorMin: {x: 0, y: 0}
  m_AnchorMax: {x: 1, y: 1}
  m_AnchoredPosition: {x: 0, y: 0}
  m_SizeDelta: {x: 0, y: 0}
  m_Pivot: {x: 0.5, y: 0.5}
"""

BACKDROP_PREFAB = """%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &200
GameObject:
  m_ObjectHideFlags: 0
  serializedVersion: 6
  m_Component:
  - component: {fileID: 201}
  m_Layer: 5
  m_Name: Backdrop
  m_TagString: Untagged
  m_IsActive: 1
--- !u!224 &201
RectTransform:
  m_ObjectHideFlags: 0
  m_GameObject: {fileID: 200}
  m_LocalRotation: {x: 0, y: 0, z: 0, w: 1}
  m_LocalPosition: {x: 0, y: 0, z: 0}
  m_LocalScale: {x: 1, y: 1, z: 1}
  m_Children: []
  m_Father: {fileID: 0}
  m_RootOrder: 0
  m_AnchorMin: {x: 0, y: 0}
  m_AnchorMax: {x: 1, y: 1}
  m_AnchoredPosition: {x: 0, y: 0}
  m_SizeDelta: {x: 0, y: 0}
  m_Pivot: {x: 0.5, y: 0.5}
"""

# Legacy serializedVersion: 2 Prefab Variant (no m_AddedGameObjects):
# Banner (m_RootOrder: 1) appears in YAML BEFORE Backdrop (m_RootOrder: 0).
VARIANT_PREFAB = f"""%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1001 &9000
PrefabInstance:
  m_ObjectHideFlags: 0
  serializedVersion: 2
  m_Modification:
    m_TransformParent: {{fileID: 0}}
    m_Modifications: []
    m_RemovedComponents: []
  m_SourcePrefab: {{fileID: 100100000, guid: {GUID_BASE}, type: 3}}
--- !u!224 &9012 stripped
RectTransform:
  m_CorrespondingSourceObject: {{fileID: 12, guid: {GUID_BASE}, type: 3}}
  m_PrefabInstance: {{fileID: 9000}}
--- !u!1001 &9100
PrefabInstance:
  m_ObjectHideFlags: 0
  serializedVersion: 2
  m_Modification:
    m_TransformParent: {{fileID: 9012}}
    m_Modifications:
    - target: {{fileID: 101, guid: {GUID_BANNER}, type: 3}}
      propertyPath: m_RootOrder
      value: 1
      objectReference: {{fileID: 0}}
    m_RemovedComponents: []
  m_SourcePrefab: {{fileID: 100100000, guid: {GUID_BANNER}, type: 3}}
--- !u!1001 &9200
PrefabInstance:
  m_ObjectHideFlags: 0
  serializedVersion: 2
  m_Modification:
    m_TransformParent: {{fileID: 9012}}
    m_Modifications:
    - target: {{fileID: 201, guid: {GUID_BACKDROP}, type: 3}}
      propertyPath: m_RootOrder
      value: 0
      objectReference: {{fileID: 0}}
    m_RemovedComponents: []
  m_SourcePrefab: {{fileID: 100100000, guid: {GUID_BACKDROP}, type: 3}}
"""

ASSET_MATERIAL = """%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!21 &2100000
Material:
  serializedVersion: 8
  m_ObjectHideFlags: 0
  m_Name: AssetUI
  m_Shader: {fileID: 10770, guid: 0000000000000000f000000000000000, type: 0}
  m_CustomRenderQueue: -1
  m_SavedProperties:
    serializedVersion: 3
    m_TexEnvs: []
    m_Ints: []
    m_Floats: []
    m_Colors:
    - _Color: {r: 1, g: 1, b: 1, a: 1}
"""

MAIN_SCENE = f"""%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!29 &1
OcclusionCullingSettings:
  m_ObjectHideFlags: 0
  serializedVersion: 2
--- !u!104 &2
RenderSettings:
  m_ObjectHideFlags: 0
  serializedVersion: 10
  m_AmbientMode: 3
  m_AmbientLight: {{r: 1, g: 1, b: 1, a: 1}}
--- !u!1 &1000
GameObject:
  m_ObjectHideFlags: 0
  serializedVersion: 6
  m_Component:
  - component: {{fileID: 1001}}
  - component: {{fileID: 1002}}
  m_Layer: 0
  m_Name: MainCamera
  m_TagString: MainCamera
  m_IsActive: 1
--- !u!4 &1001
Transform:
  m_GameObject: {{fileID: 1000}}
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}
  m_LocalPosition: {{x: 0, y: 0, z: -10}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_Children: []
  m_Father: {{fileID: 0}}
--- !u!20 &1002
Camera:
  m_GameObject: {{fileID: 1000}}
  m_Enabled: 1
  serializedVersion: 2
  m_ClearFlags: 2
  m_BackGroundColor: {{r: 0.2, g: 0.2, b: 0.2, a: 1}}
  orthographic: 1
  orthographic size: 5
  near clip plane: 0.3
  far clip plane: 100
  m_NormalizedViewPortRect:
    x: 0
    y: 0
    width: 1
    height: 1
  m_CullingMask:
    m_Bits: 4294967295
--- !u!1 &2000
GameObject:
  m_ObjectHideFlags: 0
  serializedVersion: 6
  m_Component:
  - component: {{fileID: 2001}}
  - component: {{fileID: 2002}}
  - component: {{fileID: 2003}}
  m_Layer: 5
  m_Name: ScreenSpaceCamCanvas
  m_TagString: Untagged
  m_IsActive: 1
--- !u!224 &2001
RectTransform:
  m_GameObject: {{fileID: 2000}}
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}
  m_LocalPosition: {{x: 0, y: 0, z: 0}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_Children: []
  m_Father: {{fileID: 0}}
  m_AnchorMin: {{x: 0, y: 0}}
  m_AnchorMax: {{x: 0, y: 0}}
  m_AnchoredPosition: {{x: 0, y: 0}}
  m_SizeDelta: {{x: 512, y: 512}}
  m_Pivot: {{x: 0.5, y: 0.5}}
--- !u!223 &2002
Canvas:
  m_GameObject: {{fileID: 2000}}
  m_Enabled: 1
  serializedVersion: 3
  m_RenderMode: 1
  m_Camera: {{fileID: 1002}}
  m_PlaneDistance: 10
  m_PixelPerfect: 0
  m_ReceivesEvents: 1
  m_OverrideSorting: 0
  m_SortingOrder: 3
  m_TargetDisplay: 0
--- !u!114 &2003
MonoBehaviour:
  m_GameObject: {{fileID: 2000}}
  m_Enabled: 1
  m_Script: {{fileID: 11500000, guid: {GUID_SCRIPT}, type: 3}}
--- !u!1001 &3000
PrefabInstance:
  m_ObjectHideFlags: 0
  serializedVersion: 2
  m_Modification:
    m_TransformParent: {{fileID: 2001}}
    m_Modifications: []
    m_RemovedComponents: []
  m_SourcePrefab: {{fileID: 100100000, guid: {GUID_VARIANT}, type: 3}}
"""

FIXTURE_SCRIPT = r"""using UnityEngine;

public class CanvasOrderFixture : MonoBehaviour
{
    static void AttachQuad(GameObject go, float x0, float y0, float x1, float y1, Color32 color, Material mat)
    {
        // Convert top-left screen coordinates (0..512, y down) to Canvas centered local coordinates (-256..256, y up).
        float lx0 = x0 - 256f;
        float lx1 = x1 - 256f;
        float ly0 = 256f - y1;
        float ly1 = 256f - y0;

        var cr = go.GetComponent<CanvasRenderer>();
        if (cr == null) cr = go.AddComponent<CanvasRenderer>();
        var mesh = new Mesh();
        mesh.vertices = new[]
        {
            new Vector3(lx0, ly0, 0f),
            new Vector3(lx0, ly1, 0f),
            new Vector3(lx1, ly1, 0f),
            new Vector3(lx1, ly0, 0f),
        };
        mesh.uv = new[]
        {
            new Vector2(0f, 0f),
            new Vector2(0f, 1f),
            new Vector2(1f, 1f),
            new Vector2(1f, 0f),
        };
        mesh.colors32 = new[] { color, color, color, color };
        mesh.triangles = new[] { 0, 1, 2, 0, 2, 3 };
        cr.SetMesh(mesh);
        cr.materialCount = 1;
        cr.SetMaterial(mat, 0);
        cr.SetTexture(Texture2D.whiteTexture);
    }

    GameObject MakeUiChild(string name)
    {
        var go = new GameObject(name, typeof(RectTransform));
        go.layer = 5;
        var rt = (RectTransform)go.transform;
        rt.SetParent(transform, false);
        rt.anchorMin = Vector2.zero;
        rt.anchorMax = Vector2.one;
        rt.offsetMin = Vector2.zero;
        rt.offsetMax = Vector2.zero;
        return go;
    }

    void Start()
    {
        var uiShader = Shader.Find("UI/Default");
        var assetMat = Resources.Load<Material>("AssetUI");
        if (assetMat == null) assetMat = new Material(uiShader) { name = "FallbackAssetUI" };
        else assetMat.shader = uiShader;
        var runtimeMat = new Material(uiShader) { name = "RuntimeUI" };

        Material lowMat = assetMat.GetInstanceID() < runtimeMat.GetInstanceID() ? assetMat : runtimeMat;
        Material highMat = ReferenceEquals(lowMat, assetMat) ? runtimeMat : assetMat;
        Debug.Log($"[CanvasOrderFixture] lowMat={lowMat.name}({lowMat.GetInstanceID()}) highMat={highMat.name}({highMat.GetInstanceID()})");

        // 1. Top-left quadrant (x=0..256, y=0..256): Legacy serializedVersion: 2 prefab variant
        //    children in loaded sibling order (Backdrop m_RootOrder:0 vs Banner m_RootOrder:1).
        var variantContainer = transform.Find("VariantPanel/VariantContainer")
            ?? transform.Find("VariantPanelRoot/VariantContainer");
        if (variantContainer == null)
        {
            Debug.LogError("[CanvasOrderFixture] VariantContainer not found!");
        }
        else
        {
            for (int i = 0; i < variantContainer.childCount; i++)
            {
                var child = variantContainer.GetChild(i).gameObject;
                Debug.Log($"[CanvasOrderFixture] variant child[{i}]={child.name}");
                if (child.name == "Backdrop")
                    AttachQuad(child, 0f, 0f, 256f, 256f, new Color32(89, 205, 254, 255), lowMat);
                else if (child.name == "Banner")
                    AttachQuad(child, 32f, 32f, 224f, 192f, new Color32(89, 197, 28, 255), lowMat);
            }
        }

        // 2. Top-right quadrant (x=256..512, y=0..256): Opaque blue panel followed by white foreground
        //    using distinct materials in BOTH signed instance-ID directions.
        AttachQuad(MakeUiChild("OpaqueBgHigh"), 264f, 16f, 384f, 240f, new Color32(20, 80, 220, 255), highMat);
        AttachQuad(MakeUiChild("OpaqueFgLow"),  288f, 48f, 360f, 208f, new Color32(255, 255, 255, 255), lowMat);

        AttachQuad(MakeUiChild("OpaqueBgLow"),  392f, 16f, 504f, 240f, new Color32(20, 80, 220, 255), lowMat);
        AttachQuad(MakeUiChild("OpaqueFgHigh"), 416f, 48f, 480f, 208f, new Color32(255, 255, 255, 255), highMat);

        // 3. Bottom half (x=0..512, y=256..512): Semi-transparent dark pill (a=108/255) followed by
        //    white foreground using distinct materials in BOTH signed instance-ID directions.
        //    If the backdrop wrongly draws on top of the foreground, white (255) dims to (147,147,147).
        AttachQuad(MakeUiChild("PillBgHigh"), 16f,  272f, 240f, 496f, new Color32(0, 0, 0, 108), highMat);
        AttachQuad(MakeUiChild("PillFgLow"),  48f,  304f, 208f, 464f, new Color32(255, 255, 255, 255), lowMat);

        AttachQuad(MakeUiChild("PillBgLow"),  272f, 272f, 496f, 496f, new Color32(0, 0, 0, 108), lowMat);
        AttachQuad(MakeUiChild("PillFgHigh"), 304f, 304f, 464f, 464f, new Color32(255, 255, 255, 255), highMat);
    }
}
"""


def decode_png_rgb(path: Path) -> tuple[int, int, bytes]:
    raw = path.read_bytes()
    if raw[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError(f"Not a PNG: {path}")
    pos = 8
    width = height = bit_depth = color_type = 0
    idat = bytearray()
    while pos < len(raw):
        length = struct.unpack(">I", raw[pos : pos + 4])[0]
        ctype = raw[pos + 4 : pos + 8]
        chunk = raw[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if ctype == b"IHDR":
            width, height, bit_depth, color_type = struct.unpack(">IIBB", chunk[:10])
        elif ctype == b"IDAT":
            idat.extend(chunk)
        elif ctype == b"IEND":
            break
    if bit_depth != 8 or color_type not in (2, 6):
        raise ValueError(f"Unsupported PNG format bit_depth={bit_depth} color_type={color_type}")
    bpp = 3 if color_type == 2 else 4
    stride = width * bpp
    decomp = zlib.decompress(bytes(idat))
    out = bytearray(width * height * 3)
    prev = bytes(stride)
    src_off = 0
    for y in range(height):
        ftype = decomp[src_off]
        src_off += 1
        row = bytearray(decomp[src_off : src_off + stride])
        src_off += stride
        if ftype == 1:
            for i in range(bpp, stride):
                row[i] = (row[i] + row[i - bpp]) & 0xFF
        elif ftype == 2:
            for i in range(stride):
                row[i] = (row[i] + prev[i]) & 0xFF
        elif ftype == 3:
            for i in range(stride):
                a = row[i - bpp] if i >= bpp else 0
                row[i] = (row[i] + ((a + prev[i]) >> 1)) & 0xFF
        elif ftype == 4:
            for i in range(stride):
                a = row[i - bpp] if i >= bpp else 0
                b = prev[i]
                c = prev[i - bpp] if i >= bpp else 0
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pr = a if (pa <= pb and pa <= pc) else (b if pb <= pc else c)
                row[i] = (row[i] + pr) & 0xFF
        elif ftype != 0:
            raise ValueError(f"Unsupported PNG filter {ftype}")
        prev = bytes(row)
        dst_row = y * width * 3
        if bpp == 3:
            out[dst_row : dst_row + width * 3] = row
        else:
            for x in range(width):
                out[dst_row + x * 3 : dst_row + x * 3 + 3] = row[x * 4 : x * 4 + 3]
    return width, height, bytes(out)


def check_region_rgb(
    width: int,
    rgb: bytes,
    x0: int,
    y0: int,
    x1: int,
    y1: int,
    expected: tuple[int, int, int],
    tol: float,
    label: str,
) -> None:
    sr = sg = sb = 0
    n = 0
    max_tile_diff = 0.0
    tile = 16
    for ty in range(y0, y1, tile):
        ty1 = min(ty + tile, y1)
        for tx in range(x0, x1, tile):
            tx1 = min(tx + tile, x1)
            ts = 0.0
            tc = 0
            for y in range(ty, ty1):
                row_off = y * width * 3
                for x in range(tx, tx1):
                    off = row_off + x * 3
                    r, g, b = rgb[off], rgb[off + 1], rgb[off + 2]
                    sr += r
                    sg += g
                    sb += b
                    n += 1
                    ts += abs(r - expected[0]) + abs(g - expected[1]) + abs(b - expected[2])
                    tc += 3
            if tc:
                max_tile_diff = max(max_tile_diff, ts / tc)
    mean = (sr / n, sg / n, sb / n)
    mean_diff = max(abs(mean[i] - expected[i]) for i in range(3))
    print(
        f"  [{label}] mean=({mean[0]:.1f},{mean[1]:.1f},{mean[2]:.1f}) "
        f"expected={expected} mean_max_ch_diff={mean_diff:.2f} tile16_max_diff={max_tile_diff:.2f}"
    )
    if mean_diff > tol or max_tile_diff > tol:
        raise AssertionError(
            f"{label}: expected {expected} within tol={tol}, got mean={mean} "
            f"(mean_max_ch_diff={mean_diff:.2f}, tile16_max_diff={max_tile_diff:.2f})"
        )


def build_project(root: Path) -> None:
    (root / "ProjectSettings").mkdir(parents=True, exist_ok=True)
    (root / "Packages").mkdir(parents=True, exist_ok=True)
    (root / "Assets/Prefabs").mkdir(parents=True, exist_ok=True)
    (root / "Assets/Resources").mkdir(parents=True, exist_ok=True)
    (root / "Assets/Scenes").mkdir(parents=True, exist_ok=True)
    (root / "Assets/Scripts").mkdir(parents=True, exist_ok=True)

    (root / "Packages/manifest.json").write_text('{"dependencies": {"com.unity.modules.ui": "1.0.0"}}\n')
    (root / "ProjectSettings/ProjectVersion.txt").write_text(PROJECT_VERSION)
    (root / "ProjectSettings/ProjectSettings.asset").write_text(PROJECT_SETTINGS)
    (root / "ProjectSettings/TagManager.asset").write_text(TAG_MANAGER)

    (root / "Assets/Prefabs/BasePanel.prefab").write_text(BASE_PREFAB)
    (root / "Assets/Prefabs/BasePanel.prefab.meta").write_text(meta_for(GUID_BASE))
    (root / "Assets/Prefabs/Banner.prefab").write_text(BANNER_PREFAB)
    (root / "Assets/Prefabs/Banner.prefab.meta").write_text(meta_for(GUID_BANNER))
    (root / "Assets/Prefabs/Backdrop.prefab").write_text(BACKDROP_PREFAB)
    (root / "Assets/Prefabs/Backdrop.prefab.meta").write_text(meta_for(GUID_BACKDROP))
    (root / "Assets/Prefabs/VariantPanel.prefab").write_text(VARIANT_PREFAB)
    (root / "Assets/Prefabs/VariantPanel.prefab.meta").write_text(meta_for(GUID_VARIANT))

    (root / "Assets/Resources/AssetUI.mat").write_text(ASSET_MATERIAL)
    (root / "Assets/Resources/AssetUI.mat.meta").write_text(meta_for(GUID_MAT, "NativeFormatImporter"))

    (root / "Assets/Scripts/CanvasOrderFixture.cs").write_text(FIXTURE_SCRIPT)
    (root / "Assets/Scripts/CanvasOrderFixture.cs.meta").write_text(meta_for(GUID_SCRIPT, "MonoImporter"))

    (root / "Assets/Scenes/Main.unity").write_text(MAIN_SCENE)
    (root / "Assets/Scenes/Main.unity.meta").write_text(meta_for(GUID_SCENE))


def resolve_unbound_bin(explicit: str | None) -> Path:
    if explicit:
        p = Path(explicit).expanduser().resolve()
        if not p.is_file():
            raise FileNotFoundError(f"--unbound binary not found: {p}")
        return p
    for key in ("UNBOUND", "UNBOUND_CLI", "UNBOUND_BIN"):
        env_bin = os.environ.get(key)
        if env_bin:
            p = Path(env_bin).expanduser().resolve()
            if p.is_file():
                return p
    candidates: list[Path] = []
    cargo_target = os.environ.get("CARGO_TARGET_DIR")
    if cargo_target:
        t = Path(cargo_target).expanduser().resolve()
        candidates.extend((t / "release" / "unbound", t / "debug" / "unbound"))
    tools_dir = REPO_ROOT / "tools"
    if (tools_dir / "build.py").is_file():
        sys.path.insert(0, str(tools_dir))
        import build as unbound_build  # type: ignore

        target = unbound_build.default_target(REPO_ROOT, unbound_build.build_root())
        candidates.extend((target / "release" / "unbound", target / "debug" / "unbound"))
    candidates.extend((REPO_ROOT / "target" / "release" / "unbound", REPO_ROOT / "target" / "debug" / "unbound"))
    for c in candidates:
        if c.is_file():
            return c
    raise FileNotFoundError("Could not locate unbound binary; pass --unbound /path/to/unbound")


def cache_work_base() -> Path:
    xdg = os.environ.get("XDG_CACHE_HOME")
    base = Path(xdg).expanduser() if xdg else (Path.home() / ".cache")
    work_root = base / "unbound" / "test-work"
    work_root.mkdir(parents=True, exist_ok=True)
    return work_root


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--unbound", default=None, help="Path to unbound binary")
    args = parser.parse_args()
    unbound_bin = resolve_unbound_bin(args.unbound)

    with tempfile.TemporaryDirectory(prefix="canvas-order-gpu-", dir=cache_work_base()) as td:
        work = Path(td)
        proj = work / "project"
        data_dir = work / "data"
        snap = work / "frame.png"
        build_project(proj)

        cmd = [
            str(unbound_bin),
            "run",
            "-p",
            str(proj),
            "--project-data",
            str(data_dir),
            "--scene",
            "Assets/Scenes/Main.unity",
            "--target",
            "Standalone",
            "--render-mode",
            "on-demand",
            "--frames",
            "6",
            "--snapshot",
            f"4:{snap}",
            "--size",
            "512x512",
            "--no-watch",
        ]
        proc = subprocess.run(cmd, text=True, capture_output=True, timeout=180)
        if proc.returncode != 0 or not snap.is_file():
            sys.stderr.write(
                f"unbound run failed (rc={proc.returncode}, snap_exists={snap.is_file()})\n"
                f"--- stdout ---\n{proc.stdout[-3000:]}\n--- stderr ---\n{proc.stderr[-3000:]}\n"
            )
            return 1

        width, height, rgb = decode_png_rgb(snap)
        if (width, height) != (512, 512):
            raise AssertionError(f"Unexpected snapshot dimensions {(width, height)}")

        print("Verifying GPU pixel readback (global mean + 16x16 tile max diff):")
        checks = [
            # 1. Legacy prefab variant: green Banner (m_RootOrder:1) on top of sky-blue Backdrop (m_RootOrder:0).
            (48, 48, 208, 176, (89, 197, 28), 3.0, "variant_green_banner_on_top"),
            (16, 208, 240, 240, (89, 205, 254), 3.0, "variant_skyblue_backdrop"),
            # 2. ScreenSpaceCamera opaque panel + white foreground across both material instance ID directions.
            (296, 56, 352, 200, (255, 255, 255), 3.0, "opaque_fg_low_over_bg_high"),
            (268, 20, 380, 42, (20, 80, 220), 3.0, "opaque_bg_high_border_control"),
            (424, 56, 472, 200, (255, 255, 255), 3.0, "opaque_fg_high_over_bg_low"),
            # 3. ScreenSpaceCamera semi-transparent dark pill (a=108/255) + white foreground across both directions.
            (56, 312, 200, 456, (255, 255, 255), 3.0, "pill_fg_low_over_bg_high"),
            (20, 276, 236, 298, (29, 29, 29), 3.0, "pill_bg_high_border_control"),
            (312, 312, 456, 456, (255, 255, 255), 3.0, "pill_fg_high_over_bg_low"),
        ]
        failures: list[str] = []
        for x0, y0, x1, y1, expected, tol, label in checks:
            try:
                check_region_rgb(width, rgb, x0, y0, x1, y1, expected, tol, label)
            except AssertionError as e:
                failures.append(str(e))
        if failures:
            raise AssertionError("GPU pixel-readback mismatches:\n  - " + "\n  - ".join(failures))

    print("PASS: all GPU pixel-readback regions matched expected values.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

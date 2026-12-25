#!/usr/bin/env python3
"""End-to-end headless GPU pixel-readback regression test for Addressables/SBP scene bundles
with baked LightingData.asset and HDR .exr cubemaps (Android DoubleLDR + Standalone RGBAFloat).

Verifies:
  1. ContentBuildInterface.CalculatePlayerDependenciesForScene omits Editor-only LightingData.asset
     and reports its runtime lightmap & reflection cubemap dependencies.
  2. ContentBuildInterface.WriteSceneSerializedFile + ArchiveAndCompress bakes LightingData.asset
     inline into the scene bundle (LightProbes class 258, RenderSettings.m_AmbientProbe,
     m_GeneratedSkyboxReflection, LightmapSettings.m_Lightmaps, per-renderer lightmap bindings,
     per-light m_BakingOutput, per-ReflectionProbe m_BakedTexture).
  3. Android target builds HDR .exr cubemaps as DoubleLDR (RGBA32, m_LightmapFormat=7, sRGB)
     while Standalone builds them as Native RGBAFloat (format 20, m_LightmapFormat=0, linear).
  4. Runtime AssetBundle.LoadFromFile + SceneManager.LoadScene restores LightmapSettings.lightProbes,
     RenderSettings.ambientProbe, ReflectionProbe.texture + HDRDecodeValues, lightmaps, and renders
     non-black indirect diffuse + specular GPU pixels matching direct-load Baked.unity (both global
     mean diff and localized 16x16 tile max diff).

Usage:
    python3 tests/test_aa_lighting_cubemap_gpu.py [--unbound /path/to/unbound]
"""

from __future__ import annotations

import argparse
import json
import math
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

TESTS_DIR = Path(__file__).resolve().parent
REPO_ROOT = TESTS_DIR.parent
sys.path.insert(0, str(TESTS_DIR))
import probe_paths  # noqa: E402


BUILD_SCRIPT_CS = r"""using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEditor.Build.Content;
using UnityEngine;

public static class BuildBakedBundleTest
{
    public static void BuildAndroid() => BuildFor(BuildTarget.Android, BuildTargetGroup.Android);
    public static void BuildStandalone() => BuildFor(BuildTarget.StandaloneLinux64, BuildTargetGroup.Standalone);

    static void BuildFor(BuildTarget target, BuildTargetGroup group)
    {
        string outBundle = Environment.GetEnvironmentVariable("AA_BUNDLE_OUT");
        if (string.IsNullOrEmpty(outBundle))
            throw new InvalidOperationException("AA_BUNDLE_OUT env var is required");

        string scenePath = "Assets/Scenes/Baked.unity";
        var settings = new BuildSettings
        {
            target = target,
            group = group,
            typeDB = null,
        };
        var usageSet = new BuildUsageTagSet();
        var depInfo = ContentBuildInterface.CalculatePlayerDependenciesForScene(
            scenePath, settings, usageSet, null, DependencyType.ValidReferences);

        string ldGuid = AssetDatabase.AssetPathToGUID("Assets/Scenes/Baked/LightingData.asset");
        string lmGuid = AssetDatabase.AssetPathToGUID("Assets/Scenes/Baked/Lightmap-0_comp_light.exr");
        string rp0Guid = AssetDatabase.AssetPathToGUID("Assets/Scenes/Baked/ReflectionProbe-0.exr");
        string rp1Guid = AssetDatabase.AssetPathToGUID("Assets/Scenes/Baked/ReflectionProbe-1.exr");

        IReadOnlyList<ObjectIdentifier> refs = depInfo.referencedObjects;
        if (refs == null) refs = Array.Empty<ObjectIdentifier>();
        if (refs.Any(r => string.Equals(r.guid.ToString(), ldGuid, StringComparison.OrdinalIgnoreCase)))
            throw new InvalidOperationException("CalculatePlayerDependenciesForScene must not report Editor-only LightingData.asset");
        foreach (var (label, g) in new[] { ("lightmap", lmGuid), ("rp0", rp0Guid), ("rp1", rp1Guid) })
        {
            if (!refs.Any(r => string.Equals(r.guid.ToString(), g, StringComparison.OrdinalIgnoreCase)))
                throw new InvalidOperationException($"CalculatePlayerDependenciesForScene missed runtime {label} ({g})");
        }

        // Pack every project asset referenced by the scene into the companion .sharedAssets file.
        string sharedFileName = "CAB-bakedscene.sharedAssets";
        string sharedInternal = "archive:/" + sharedFileName + "/" + sharedFileName;
        var writeCmd = new WriteCommand
        {
            fileName = sharedFileName,
            internalName = sharedInternal,
            serializeObjects = new List<SerializationInfo>(),
        };
        var refMap = new BuildReferenceMap();
        var preload = new List<ObjectIdentifier>();
        long nextId = 1000;
        var seen = new HashSet<ObjectIdentifier>();
        foreach (var oid in refs)
        {
            string g = oid.guid.ToString();
            // Built-in resources resolve directly via unity_builtin_extra / unity default resources.
            if (g.StartsWith("0000000000000000", StringComparison.Ordinal))
                continue;
            if (!seen.Add(oid))
                continue;
            long serIdx = nextId++;
            writeCmd.serializeObjects.Add(new SerializationInfo
            {
                serializationObject = oid,
                serializationIndex = serIdx,
            });
            refMap.AddMapping(sharedInternal, serIdx, oid);
            preload.Add(oid);
        }

        string stageDir = Path.Combine(Path.GetDirectoryName(outBundle)!, "stage_" + target);
        if (Directory.Exists(stageDir)) Directory.Delete(stageDir, true);
        Directory.CreateDirectory(stageDir);

        var sceneBundleInfo = new SceneBundleInfo
        {
            bundleName = Path.GetFileName(outBundle),
            bundleScenes = new List<SceneLoadInfo>
            {
                new SceneLoadInfo
                {
                    address = scenePath,
                    asset = new GUID(AssetDatabase.AssetPathToGUID(scenePath)),
                    internalName = "CAB-bakedscene",
                },
            },
        };
        var writeParams = new WriteSceneParameters
        {
            scenePath = scenePath,
            writeCommand = writeCmd,
            settings = settings,
            globalUsage = default,
            usageSet = usageSet,
            referenceMap = refMap,
            preloadInfo = new PreloadInfo { preloadObjects = preload },
            sceneBundleInfo = sceneBundleInfo,
        };

        var result = ContentBuildInterface.WriteSceneSerializedFile(stageDir, writeParams);
        Directory.CreateDirectory(Path.GetDirectoryName(outBundle)!);
        ContentBuildInterface.ArchiveAndCompress(
            result.resourceFiles.ToArray(),
            outBundle,
            UnityEngine.BuildCompression.LZ4,
            stripUnityVersion: false);
        Debug.Log($"BuildBakedBundleTest wrote {outBundle} ({new FileInfo(outBundle).Length} bytes)");
    }
}
"""

BUILD_SCRIPT_META = """fileFormatVersion: 2
guid: a1b2c3d4e5f64789a0b1c2d3e4f50001
MonoImporter:
  externalObjects: {}
  serializedVersion: 2
  defaultReferences: []
  executionOrder: 0
  icon: {instanceID: 0}
  userData: 
  assetBundleName: 
  assetBundleVariant: 
"""

BOOTSTRAP_SCENE = """%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!29 &1
OcclusionCullingSettings:
  m_ObjectHideFlags: 0
  serializedVersion: 2
  m_SceneGUID: 00000000000000000000000000000000
  m_OcclusionCullingData: {fileID: 0}
--- !u!104 &2
RenderSettings:
  m_ObjectHideFlags: 0
  serializedVersion: 10
  m_AmbientMode: 3
  m_AmbientSkyColor: {r: 0, g: 0, b: 0, a: 1}
  m_DefaultReflectionMode: 0
--- !u!157 &3
LightmapSettings:
  m_ObjectHideFlags: 0
  serializedVersion: 13
  m_LightingDataAsset: {fileID: 0}
--- !u!1 &100
GameObject:
  m_ObjectHideFlags: 0
  serializedVersion: 6
  m_Component:
  - component: {fileID: 101}
  - component: {fileID: 102}
  m_Layer: 0
  m_Name: BootstrapCamera
  m_TagString: MainCamera
  m_IsActive: 1
--- !u!4 &101
Transform:
  m_GameObject: {fileID: 100}
  m_LocalRotation: {x: 0, y: 0, z: 0, w: 1}
  m_LocalPosition: {x: 0, y: 0, z: -10}
  m_LocalScale: {x: 1, y: 1, z: 1}
  m_Children: []
  m_Father: {fileID: 0}
--- !u!20 &102
Camera:
  m_GameObject: {fileID: 100}
  m_Enabled: 1
"""

BOOTSTRAP_SCENE_META = """fileFormatVersion: 2
guid: a1b2c3d4e5f64789a0b1c2d3e4f50002
DefaultImporter:
  externalObjects: {}
  userData: 
  assetBundleName: 
  assetBundleVariant: 
"""

BOOTSTRAP_BUILD_SETTINGS = """%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1045 &1
EditorBuildSettings:
  m_ObjectHideFlags: 0
  serializedVersion: 2
  m_Scenes:
  - enabled: 1
    path: Assets/Scenes/Bootstrap.unity
    guid: a1b2c3d4e5f64789a0b1c2d3e4f50002
  m_configObjects: {}
"""

PROBE_SCRIPT_CS = r"""using System;
using System.IO;
using System.Linq;
using System.Text;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;

public class BakedProbe : MonoBehaviour
{
    const int Width = 320, Height = 180;
    static AssetBundle s_LoadedBundle;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Run()
    {
        var go = new GameObject("BakedProbe");
        DontDestroyOnLoad(go);
        go.AddComponent<BakedProbe>();
    }

    System.Collections.IEnumerator Start()
    {
        var bundlePath = Environment.GetEnvironmentVariable("BAKED_BUNDLE_PATH");
        if (!string.IsNullOrEmpty(bundlePath))
        {
            s_LoadedBundle = AssetBundle.LoadFromFile(bundlePath);
            if (s_LoadedBundle == null)
            {
                Debug.LogError("Failed to load AssetBundle: " + bundlePath);
                Application.Quit(1);
                yield break;
            }
            var scenes = s_LoadedBundle.GetAllScenePaths();
            if (scenes == null || scenes.Length == 0)
            {
                Debug.LogError("AssetBundle contains no scenes: " + bundlePath);
                Application.Quit(1);
                yield break;
            }
            SceneManager.LoadScene(scenes[0], LoadSceneMode.Single);
            yield return null;
        }

        for (int i = 0; i < 3; i++) yield return null;
        var output = Environment.GetEnvironmentVariable("BAKED_PROBE_OUT");
        if (!string.IsNullOrEmpty(output))
        {
            var camera = Camera.main;
            var target = new RenderTexture(Width, Height, 24, RenderTextureFormat.ARGB32);
            camera.targetTexture = target;
            camera.Render();
            var sphereMesh = GameObject.Find("Dynamic Sphere").GetComponent<MeshFilter>().sharedMesh;
            var white = new Material(Shader.Find("Standard")) { color = Color.white };
            white.SetFloat("_Glossiness", 0.2f);
            Graphics.DrawMesh(sphereMesh, Matrix4x4.TRS(new Vector3(-1.9f, 0.4f, -1.4f), Quaternion.identity, Vector3.one * 0.6f), white, 0, camera);
            Graphics.DrawMesh(sphereMesh, Matrix4x4.TRS(new Vector3(-2.6f, 0.4f, -1.6f), Quaternion.identity, Vector3.one * 0.5f), white, 0, camera);
            Graphics.DrawMesh(sphereMesh, Matrix4x4.TRS(new Vector3(2.6f, 0.4f, -1.2f), Quaternion.identity, Vector3.one * 0.6f), white, 0, camera, 0, null,
                ShadowCastingMode.On, true, null, LightProbeUsage.Off);
            camera.Render();
            RenderTexture.active = target;
            var texture = new Texture2D(Width, Height, TextureFormat.RGBA32, false);
            texture.ReadPixels(new Rect(0, 0, Width, Height), 0, 0);
            texture.Apply();
            RenderTexture.active = null;
            camera.targetTexture = null;
            File.WriteAllBytes(output, texture.EncodeToPNG());
            File.WriteAllText(Path.ChangeExtension(output, ".jsonl"), Describe());
            Debug.Log("baked probe written to " + output);
        }
        Application.Quit();
    }

    static string F(float f) => f.ToString("R", System.Globalization.CultureInfo.InvariantCulture);

    static string Describe()
    {
        var sb = new StringBuilder();
        sb.Append($"{{\"key\":\"lightmaps\",\"value\":{LightmapSettings.lightmaps.Length}}}\n");
        sb.Append($"{{\"key\":\"lightmapsMode\",\"value\":\"{LightmapSettings.lightmapsMode}\"}}\n");
        var amb = RenderSettings.ambientProbe;
        var ambCoeffs = Enumerable.Range(0, 27).Select(i => F(amb[i / 9, i % 9]));
        sb.Append($"{{\"key\":\"ambientProbe\",\"value\":[{string.Join(",", ambCoeffs)}]}}\n");
        var defTex = ReflectionProbe.defaultTexture;
        var defHdr = ReflectionProbe.defaultTextureHDRDecodeValues;
        sb.Append($"{{\"key\":\"defaultReflection\",\"value\":\"{(defTex != null ? defTex.GetType().Name + " " + defTex.width + "x" + defTex.height : "none")} {F(defHdr.x)} {F(defHdr.y)}\"}}\n");
        foreach (var r in FindObjectsByType<MeshRenderer>(FindObjectsSortMode.None).OrderBy(r => r.name).ThenBy(r => r.transform.position.x))
        {
            var st = r.lightmapScaleOffset;
            sb.Append($"{{\"key\":\"renderer {r.name}\",\"value\":[{r.lightmapIndex},{F(st.x)},{F(st.y)},{F(st.z)},{F(st.w)}]}}\n");
        }
        var sphere = GameObject.Find("Dynamic Sphere");
        LightProbes.GetInterpolatedProbe(sphere.transform.position, sphere.GetComponent<Renderer>(), out var sh);
        var coefficients = Enumerable.Range(0, 27).Select(i => F(sh[i / 9, i % 9]));
        sb.Append($"{{\"key\":\"probe at sphere\",\"value\":[{string.Join(",", coefficients)}]}}\n");
        sb.Append($"{{\"key\":\"probes\",\"value\":{LightmapSettings.lightProbes?.count ?? 0}}}\n");
        foreach (var p in FindObjectsByType<ReflectionProbe>(FindObjectsSortMode.None).OrderBy(p => p.name))
        {
            var t = p.texture;
            var hdr = p.textureHDRDecodeValues;
            sb.Append($"{{\"key\":\"reflection probe {p.name}\",\"value\":\"{p.mode} {(t != null ? t.GetType().Name + " " + t.width + "x" + t.height + " " + t.dimension : "none")} {F(hdr.x)} {F(hdr.y)}\"}}\n");
        }
        foreach (var l in FindObjectsByType<Light>(FindObjectsSortMode.None).OrderBy(l => l.name))
        {
            var o = l.bakingOutput;
            sb.Append($"{{\"key\":\"bakingOutput {l.name}\",\"value\":\"{o.probeOcclusionLightIndex} {o.occlusionMaskChannel} {o.lightmapBakeType} {o.mixedLightingMode} {o.isBaked}\"}}\n");
        }
        return sb.ToString();
    }
}
"""


def resolve_unbound_bin(explicit: str | None) -> Path:
    if explicit:
        p = Path(explicit).expanduser().resolve()
        if not p.is_file():
            raise SystemExit(f"--unbound binary not found: {p}")
        return p
    env_bin = os.environ.get("UNBOUND")
    if env_bin:
        p = Path(env_bin).expanduser().resolve()
        if p.is_file():
            return p
    sys.path.insert(0, str(REPO_ROOT / "tools"))
    import build as unbound_build  # type: ignore

    target = unbound_build.default_target(REPO_ROOT, unbound_build.build_root())
    for cand in (
        target / "release" / "unbound",
        target / "debug" / "unbound",
        REPO_ROOT / "target" / "release" / "unbound",
    ):
        if cand.is_file():
            return cand
    raise SystemExit("Could not locate `unbound` binary; pass --unbound PATH")


def decode_png_rgb(path: Path) -> tuple[int, int, bytes]:
    raw = path.read_bytes()
    if raw[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError(f"Not a PNG file: {path}")
    pos = 8
    width = height = bit_depth = color_type = 0
    idat = bytearray()
    while pos < len(raw):
        length, ctype = struct.unpack(">I4s", raw[pos : pos + 8])
        chunk = raw[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if ctype == b"IHDR":
            width, height, bit_depth, color_type, _, _, _ = struct.unpack(">IIBBBBB", chunk)
        elif ctype == b"IDAT":
            idat.extend(chunk)
        elif ctype == b"IEND":
            break
    if bit_depth != 8 or color_type not in (2, 6):
        raise ValueError(f"Unsupported PNG format (bit_depth={bit_depth}, color_type={color_type})")
    bpp = 3 if color_type == 2 else 4
    stride = width * bpp
    decompressed = zlib.decompress(bytes(idat))
    out = bytearray(width * height * 3)
    prev = bytes(stride)
    src = 0
    for y in range(height):
        flt = decompressed[src]
        src += 1
        row = bytearray(decompressed[src : src + stride])
        src += stride
        if flt == 1:
            for i in range(bpp, stride):
                row[i] = (row[i] + row[i - bpp]) & 0xFF
        elif flt == 2:
            for i in range(stride):
                row[i] = (row[i] + prev[i]) & 0xFF
        elif flt == 3:
            for i in range(stride):
                left = row[i - bpp] if i >= bpp else 0
                row[i] = (row[i] + ((left + prev[i]) >> 1)) & 0xFF
        elif flt == 4:
            for i in range(stride):
                a = row[i - bpp] if i >= bpp else 0
                b = prev[i]
                c = prev[i - bpp] if i >= bpp else 0
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pr = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
                row[i] = (row[i] + pr) & 0xFF
        elif flt != 0:
            raise ValueError(f"Unsupported PNG filter {flt}")
        prev = bytes(row)
        dst = y * width * 3
        if bpp == 3:
            out[dst : dst + width * 3] = row
        else:
            for x in range(width):
                out[dst + x * 3] = row[x * 4]
                out[dst + x * 3 + 1] = row[x * 4 + 1]
                out[dst + x * 3 + 2] = row[x * 4 + 2]
    return width, height, bytes(out)


def compare_images(ref_path: Path, cand_path: Path, tile: int = 16) -> tuple[float, float, float]:
    rw, rh, ref = decode_png_rgb(ref_path)
    cw, ch, cand = decode_png_rgb(cand_path)
    assert (rw, rh) == (cw, ch), f"size mismatch: {(rw, rh)} vs {(cw, ch)}"
    total_abs = 0
    cand_sum = 0
    for a, b in zip(ref, cand):
        total_abs += abs(a - b)
        cand_sum += b
    global_mean = total_abs / len(ref)
    cand_mean = cand_sum / len(cand)
    max_tile_mean = 0.0
    for ty in range(0, rh, tile):
        for tx in range(0, rw, tile):
            tile_abs = 0
            count = 0
            for y in range(ty, min(ty + tile, rh)):
                row_off = y * rw * 3
                for x in range(tx, min(tx + tile, rw)):
                    off = row_off + x * 3
                    tile_abs += (
                        abs(ref[off] - cand[off])
                        + abs(ref[off + 1] - cand[off + 1])
                        + abs(ref[off + 2] - cand[off + 2])
                    )
                    count += 3
            max_tile_mean = max(max_tile_mean, tile_abs / count)
    return global_mean, max_tile_mean, cand_mean


def read_jsonl(path: Path) -> dict[str, object]:
    out: dict[str, object] = {}
    for line in path.read_text().splitlines():
        if not line.strip():
            continue
        rec = json.loads(line)
        out[rec["key"]] = rec["value"]
    return out


def run_cmd(cmd: list[str], env: dict[str, str], label: str) -> subprocess.CompletedProcess[str]:
    proc = subprocess.run(cmd, env=env, text=True, capture_output=True)
    if proc.returncode != 0:
        raise RuntimeError(
            f"{label} failed (rc={proc.returncode}): {' '.join(cmd)}\n"
            f"--- stdout ---\n{proc.stdout[-4000:]}\n--- stderr ---\n{proc.stderr[-4000:]}"
        )
    return proc


def assert_close_list(a: list[float], b: list[float], tol: float, label: str) -> None:
    assert len(a) == len(b), f"{label}: length mismatch {len(a)} vs {len(b)}"
    for i, (x, y) in enumerate(zip(a, b)):
        if not math.isclose(x, y, abs_tol=tol, rel_tol=1e-4):
            raise AssertionError(f"{label}[{i}]: {x} != {y} (tol={tol})")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--unbound", default=None, help="Path to unbound binary")
    args = parser.parse_args()
    unbound_bin = resolve_unbound_bin(args.unbound)

    work_parent = Path(os.environ.get("UNBOUND_TEST_WORK") or (Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache") / "unbound"))
    work_parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="aa-lighting-gpu-", dir=work_parent) as tmp:
        work = Path(tmp)
        project = probe_paths.project_copy(REPO_ROOT / "tests/projects/baked", work / "project")
        # Install editor bundle builder and AssetBundle module inside the builder copy only.
        manifest_path = project / "Packages/manifest.json"
        manifest = json.loads(manifest_path.read_text())
        manifest.setdefault("dependencies", {})["com.unity.modules.assetbundle"] = "1.0.0"
        manifest_path.write_text(json.dumps(manifest, indent=2) + "\n")
        editor_dir = project / "Assets/Editor"
        editor_dir.mkdir(parents=True, exist_ok=True)
        (editor_dir / "BuildBakedBundleTest.cs").write_text(BUILD_SCRIPT_CS)
        (editor_dir / "BuildBakedBundleTest.cs.meta").write_text(BUILD_SCRIPT_META)
        (project / "Assets/Scripts/BakedProbe.cs").write_text(PROBE_SCRIPT_CS)

        # Create a clean isolated player project with ONLY Bootstrap.unity and BakedProbe.cs
        # (NO Baked.unity, NO LightingData.asset, NO baked lightmap/cubemap EXRs on disk!) so
        # runtime AssetBundle loading cannot possibly fall back to loose project files.
        player_project = probe_paths.project_copy(REPO_ROOT / "tests/projects/baked", work / "player")
        player_manifest_path = player_project / "Packages/manifest.json"
        player_manifest = json.loads(player_manifest_path.read_text())
        player_manifest.setdefault("dependencies", {})["com.unity.modules.assetbundle"] = "1.0.0"
        player_manifest_path.write_text(json.dumps(player_manifest, indent=2) + "\n")
        shutil.rmtree(player_project / "Assets/Editor", ignore_errors=True)
        shutil.rmtree(player_project / "Assets/Scenes", ignore_errors=True)
        (player_project / "Assets/Scenes").mkdir(parents=True, exist_ok=True)
        (player_project / "Assets/Scenes/Bootstrap.unity").write_text(BOOTSTRAP_SCENE)
        (player_project / "Assets/Scenes/Bootstrap.unity.meta").write_text(BOOTSTRAP_SCENE_META)
        (player_project / "Assets/Scripts/BakedProbe.cs").write_text(PROBE_SCRIPT_CS)
        (player_project / "ProjectSettings/EditorBuildSettings.asset").write_text(BOOTSTRAP_BUILD_SETTINGS)

        base_env = os.environ.copy()
        base_env.pop("BAKED_BUNDLE_PATH", None)
        base_env.pop("BAKED_PROBE_OUT", None)
        base_env.pop("AA_BUNDLE_OUT", None)

        # 1. Build & verify Android (DoubleLDR) and Standalone (RGBAFloat) scene bundles against
        # their matching target's direct-load baseline (so shader lightmap/cubemap decode defines
        # match the bundle's target platform, just like an Android APK vs a Desktop player).
        for label, subcmd, run_target, method, expect_hdr_x_min, expect_hdr_x_max, max_global, max_tile in [
            ("android", "android", "Android", "BuildBakedBundleTest.BuildAndroid", 4.0, 5.0, 0.5, 2.0),
            ("standalone", "linux", "Standalone", "BuildBakedBundleTest.BuildStandalone", 0.99, 1.01, 0.5, 2.0),
        ]:
            direct_png = work / f"direct_{label}.png"
            env_direct = {**base_env, "BAKED_PROBE_OUT": str(direct_png)}
            direct_proc = run_cmd(
                [
                    str(unbound_bin),
                    "run",
                    "-p",
                    str(project),
                    "--target",
                    run_target,
                    "--headless",
                    "20",
                    "--render-mode",
                    "always",
                    "--size",
                    "320x180",
                ],
                env_direct,
                f"direct {label} baseline run",
            )
            assert "Texture2D.ReadPixels has nothing to read" not in (direct_proc.stdout + direct_proc.stderr), (
                f"direct {label} baseline run did not render on GPU!"
            )
            direct_meta = read_jsonl(direct_png.with_suffix(".jsonl"))
            assert direct_meta["probes"] == 18, f"unexpected direct {label} probes count: {direct_meta['probes']}"
            assert direct_meta["ambientProbe"][0] > 0.01, f"direct {label} ambientProbe DC zero"

            bundle_path = work / f"baked_{label}.bundle"
            env_build = {**base_env, "AA_BUNDLE_OUT": str(bundle_path)}
            run_cmd(
                [
                    str(unbound_bin),
                    "build",
                    subcmd,
                    "-p",
                    str(project),
                    "--execute-method",
                    method,
                ],
                env_build,
                f"build {label} bundle",
            )
            assert bundle_path.is_file() and bundle_path.stat().st_size > 0, f"bundle missing: {bundle_path}"

            # Load bundle in clean isolated player project via headless GPU, render, read pixels back.
            out_png = work / f"bundle_{label}.png"
            env_run = {
                **base_env,
                "BAKED_BUNDLE_PATH": str(bundle_path),
                "BAKED_PROBE_OUT": str(out_png),
            }
            proc = run_cmd(
                [
                    str(unbound_bin),
                    "run",
                    "-p",
                    str(player_project),
                    "--target",
                    run_target,
                    "--scene",
                    "Assets/Scenes/Bootstrap.unity",
                    "--headless",
                    "30",
                    "--render-mode",
                    "always",
                    "--size",
                    "320x180",
                ],
                env_run,
                f"bundle {label} headless GPU run",
            )
            combined_log = proc.stdout + "\n" + proc.stderr
            assert "Texture2D.ReadPixels has nothing to read" not in combined_log, (
                f"{label} run did not render on GPU!\n{combined_log}"
            )
            assert "does not read from serialized data yet" not in combined_log, (
                f"{label} run logged unsupported serialized cubemap warning!\n{combined_log}"
            )
            meta = read_jsonl(out_png.with_suffix(".jsonl"))

            # Verify lighting metadata matches direct baseline.
            assert meta["probes"] == 18, f"{label}: LightmapSettings.lightProbes.count = {meta['probes']}"
            assert meta["lightmaps"] == direct_meta["lightmaps"], f"{label}: lightmaps mismatch"
            assert meta["lightmapsMode"] == direct_meta["lightmapsMode"], f"{label}: lightmapsMode mismatch"
            assert_close_list(meta["ambientProbe"], direct_meta["ambientProbe"], 1e-3, f"{label} ambientProbe")
            assert_close_list(meta["probe at sphere"], direct_meta["probe at sphere"], 1e-3, f"{label} probe at sphere")

            for key, val in direct_meta.items():
                if key.startswith("renderer "):
                    assert_close_list(meta[key], val, 1e-4, f"{label} {key}")
                elif key.startswith("bakingOutput "):
                    assert meta[key] == val, f"{label} {key}: {meta[key]} != {val}"
                elif key.startswith("reflection probe "):
                    rp_val = str(meta[key])
                    assert "Cubemap" in rp_val and "none" not in rp_val, f"{label} {key}: missing cubemap ({rp_val})"
                    hdr_x = float(rp_val.split()[-2])
                    assert expect_hdr_x_min <= hdr_x <= expect_hdr_x_max, (
                        f"{label} {key}: unexpected HDR decode x={hdr_x} (expected [{expect_hdr_x_min}, {expect_hdr_x_max}])"
                    )

            def_refl = str(meta["defaultReflection"])
            assert "Cubemap" in def_refl and "none" not in def_refl, f"{label}: defaultReflection missing ({def_refl})"
            def_hdr_x = float(def_refl.split()[-2])
            assert expect_hdr_x_min <= def_hdr_x <= expect_hdr_x_max, (
                f"{label}: defaultReflection unexpected HDR decode x={def_hdr_x} "
                f"(expected [{expect_hdr_x_min}, {expect_hdr_x_max}])"
            )

            # Verify GPU pixel-readback parity (both global mean and localized 16x16 tile max).
            global_mean, max_tile_mean, cand_mean = compare_images(direct_png, out_png, tile=16)
            print(
                f"[{label}] OK: probes={meta['probes']} global_mean_diff={global_mean:.3f}/255 "
                f"max_16x16_tile_diff={max_tile_mean:.3f}/255 mean_luma={cand_mean:.1f}/255"
            )
            assert cand_mean > 10.0, f"{label}: rendered frame looks black (mean_luma={cand_mean})"
            assert global_mean <= max_global, (
                f"{label}: global mean pixel diff {global_mean:.3f}/255 exceeds {max_global}/255"
            )
            assert max_tile_mean <= max_tile, (
                f"{label}: localized 16x16 tile max diff {max_tile_mean:.3f}/255 exceeds {max_tile}/255"
            )

    print("ALL AA LIGHTING & CUBEMAP GPU REGRESSION CHECKS PASSED")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

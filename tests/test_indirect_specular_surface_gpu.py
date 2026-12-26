#!/usr/bin/env python3
"""Headless GPU pixel-readback regression test for Built-in RP `unity_IndirectSpecColor`,
auto-baked skybox ambient probe in Flat ambient mode, and Gamma/Linear Standard & Surface
Shader lighting parity against Unity 6000.0.71f1.

Verifies (in BOTH Gamma and Linear color spaces on the real headless Vulkan GPU):
  1. `unity_IndirectSpecColor` across AmbientMode.Trilight / Flat / Skybox / Custom,
     DefaultReflectionMode.Skybox / Custom, reflectionIntensity scaling (1.0 / 0.5),
     script-assigned RenderSettings.ambientProbe, RenderSettings.skybox = null -> (0,0,0,1),
     restored skybox, and DynamicGI.UpdateEnvironment().
  2. Auto-bake of the skybox ambient probe in AmbientMode.Flat (m_BakeOnSceneLoad: 1,
     m_AmbientMode: 3, no LightingDataAsset) feeding `unity_IndirectSpecColor` and
     `AmbientMode.Custom` ambientProbe, plus an UnbakedManual control (no stored probe).
  3. 3D GPU pixel readback (both global mean and localized 16x16 tile max diff) for:
       - Built-in Standard (Metallic=0, Smoothness=0, glossy reflections ON)
       - Built-in Standard (_GLOSSYREFLECTIONS_OFF + _SPECULARHIGHLIGHTS_OFF)
       - #pragma surface surf Standard keepalpha addshadow fullforwardshadows
         (Metallic=0, Smoothness=0)
       - Custom Lambert + ShadeSH9 surface shader (control for Gamma/Linear unity_SH*
         under both AmbientMode.Flat and AmbientMode.Skybox)
     compared against Unity 6000.0.71f1 reference values under both AmbientMode.Flat
     (0.51, 0.51, 0.51) and AmbientMode.Skybox, with and without a directional light.

Usage:
    python3 tests/test_indirect_specular_surface_gpu.py [--unbound /path/to/unbound]
"""

from __future__ import annotations

import argparse
import json
import math
import os
import re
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


SURF_STD_SHADER = r"""Shader "Custom/SurfStdParityTest"
{
    Properties
    {
        _Color ("Color", Color) = (0.8,0.6,0.4,1)
        _Glossiness ("Smoothness", Range(0,1)) = 0.0
        _Metallic ("Metallic", Range(0,1)) = 0.0
    }
    SubShader
    {
        Tags { "RenderType"="Opaque" }
        LOD 200
        CGPROGRAM
        #pragma surface surf Standard keepalpha addshadow fullforwardshadows
        #pragma target 3.0
        struct Input { float2 uv_MainTex; };
        half _Glossiness;
        half _Metallic;
        fixed4 _Color;
        void surf (Input IN, inout SurfaceOutputStandard o)
        {
            o.Albedo = _Color.rgb;
            o.Metallic = _Metallic;
            o.Smoothness = _Glossiness;
            o.Alpha = _Color.a;
        }
        ENDCG
    }
}
"""

SURF_STD_SHADER_META = """fileFormatVersion: 2
guid: a1b2c3d4e5f64789a01234567890abcd
ShaderImporter:
  externalObjects: {}
  defaultTextures: []
  nonModifiableTextures: []
  userData: 
  assetBundleName: 
  assetBundleVariant: 
"""

CUSTOM_LAMBERT_SH_SHADER = r"""Shader "Custom/LambertSHParityTest"
{
    Properties
    {
        _Color ("Color", Color) = (0.8,0.6,0.4,1)
    }
    SubShader
    {
        Tags { "RenderType"="Opaque" }
        LOD 200
        CGPROGRAM
        #pragma surface surf CustomLambert noambient
        #pragma target 3.0
        struct Input { float3 worldNormal; INTERNAL_DATA };
        fixed4 _Color;

        half4 LightingCustomLambert(SurfaceOutput s, half3 lightDir, half atten)
        {
            half ndl = max(0, dot(s.Normal, lightDir));
            half4 c;
            c.rgb = s.Albedo * _LightColor0.rgb * (ndl * atten);
            c.a = s.Alpha;
            return c;
        }

        void surf (Input IN, inout SurfaceOutput o)
        {
            o.Albedo = _Color.rgb;
            o.Alpha = _Color.a;
            float3 wn = WorldNormalVector(IN, o.Normal);
            half3 sh = ShadeSH9(float4(wn, 1.0));
            o.Emission = _Color.rgb * sh;
        }
        ENDCG
    }
}
"""

CUSTOM_LAMBERT_SH_SHADER_META = """fileFormatVersion: 2
guid: b2c3d4e5f6a74890b1234567890abcde
ShaderImporter:
  externalObjects: {}
  defaultTextures: []
  nonModifiableTextures: []
  userData: 
  assetBundleName: 
  assetBundleVariant: 
"""

AUTO_BAKE_FLAT_SCENE = """%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!29 &1
OcclusionCullingSettings:
  m_ObjectHideFlags: 0
  serializedVersion: 2
  m_OcclusionBakeSettings:
    smallestOccluder: 5
    smallestHole: 0.25
    backfaceThreshold: 100
  m_SceneGUID: 00000000000000000000000000000000
  m_OcclusionCullingData: {fileID: 0}
--- !u!104 &2
RenderSettings:
  m_ObjectHideFlags: 0
  serializedVersion: 10
  m_Fog: 0
  m_FogColor: {r: 0.5, g: 0.5, b: 0.5, a: 1}
  m_FogMode: 3
  m_FogDensity: 0.01
  m_LinearFogStart: 0
  m_LinearFogEnd: 300
  m_AmbientSkyColor: {r: 0.51, g: 0.51, b: 0.51, a: 1}
  m_AmbientEquatorColor: {r: 0.114, g: 0.125, b: 0.133, a: 1}
  m_AmbientGroundColor: {r: 0.047, g: 0.043, b: 0.035, a: 1}
  m_AmbientIntensity: 1
  m_AmbientMode: 3
  m_SubtractiveShadowColor: {r: 0.42, g: 0.478, b: 0.627, a: 1}
  m_SkyboxMaterial: {fileID: 10304, guid: 0000000000000000f000000000000000, type: 0}
  m_HaloStrength: 0.5
  m_FlareStrength: 1
  m_FlareFadeSpeed: 3
  m_HaloTexture: {fileID: 0}
  m_SpotCookie: {fileID: 10001, guid: 0000000000000000e000000000000000, type: 0}
  m_DefaultReflectionMode: 0
  m_DefaultReflectionResolution: 128
  m_ReflectionBounces: 1
  m_ReflectionIntensity: 1
  m_CustomReflection: {fileID: 0}
  m_Sun: {fileID: 0}
  m_UseRadianceAmbientProbe: 0
--- !u!157 &3
LightmapSettings:
  m_ObjectHideFlags: 0
  serializedVersion: 13
  m_BakeOnSceneLoad: 1
  m_GISettings:
    serializedVersion: 2
    m_BounceScale: 1
    m_IndirectOutputScale: 1
    m_AlbedoBoost: 1
    m_EnvironmentLightingMode: 0
    m_EnableBakedLightmaps: 1
    m_EnableRealtimeLightmaps: 0
  m_LightmapEditorSettings:
    serializedVersion: 12
    m_Resolution: 2
    m_BakeResolution: 40
    m_AtlasSize: 1024
  m_LightingDataAsset: {fileID: 0}
  m_LightingSettings: {fileID: 0}
"""

AUTO_BAKE_FLAT_META = """fileFormatVersion: 2
guid: c3d4e5f6a7b84901c234567890abcdef
DefaultImporter:
  externalObjects: {}
  userData: 
  assetBundleName: 
  assetBundleVariant: 
"""

UNBAKED_MANUAL_SCENE = AUTO_BAKE_FLAT_SCENE.replace("m_BakeOnSceneLoad: 1", "m_BakeOnSceneLoad: 0")

UNBAKED_MANUAL_META = """fileFormatVersion: 2
guid: d4e5f6a7b8c94012d34567890abcdef0
DefaultImporter:
  externalObjects: {}
  userData: 
  assetBundleName: 
  assetBundleVariant: 
"""

BUILD_SETTINGS_ASSET = """%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1045 &1
EditorBuildSettings:
  m_ObjectHideFlags: 0
  serializedVersion: 2
  m_Scenes:
  - enabled: 1
    path: Assets/Scenes/Main.unity
    guid: d0a1bdc92d5f3052d90f5cf214a509df
  - enabled: 1
    path: Assets/Scenes/AutoBakeFlat.unity
    guid: c3d4e5f6a7b84901c234567890abcdef
  - enabled: 1
    path: Assets/Scenes/UnbakedManual.unity
    guid: d4e5f6a7b8c94012d34567890abcdef0
  m_configObjects: {}
"""

PROBE_SCRIPT_CS = r"""using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;

public class IndirectSpecWitness : MonoBehaviour
{
    static bool s_Booted;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        if (s_Booted) return;
        s_Booted = true;
        var go = new GameObject("IndirectSpecSurfaceProbe");
        DontDestroyOnLoad(go);
        go.AddComponent<IndirectSpecWitness>();
    }

    Camera m_DumpCam;
    Camera m_StripCam;
    RenderTexture m_DumpRT;
    RenderTexture m_StripRT;
    GameObject m_DumpQuad;
    readonly List<string> m_Records = new List<string>();
    string m_OutDir;

    static string F(float v) => v.ToString("R", CultureInfo.InvariantCulture);

    void Emit(string key, string jsonValue)
    {
        m_Records.Add("{\"key\":\"" + key + "\",\"value\":" + jsonValue + "}");
    }

    static string Vec4Json(Color c) => $"[{F(c.r)},{F(c.g)},{F(c.b)},{F(c.a)}]";
    static string Vec3Json(float r, float g, float b) => $"[{F(r)},{F(g)},{F(b)}]";

    void Setup()
    {
        var dumpGo = new GameObject("DumpCam");
        DontDestroyOnLoad(dumpGo);
        m_DumpCam = dumpGo.AddComponent<Camera>();
        m_DumpCam.enabled = false;
        m_DumpCam.orthographic = true;
        m_DumpCam.orthographicSize = 1f;
        m_DumpCam.nearClipPlane = 0.1f;
        m_DumpCam.farClipPlane = 10f;
        m_DumpCam.clearFlags = CameraClearFlags.SolidColor;
        m_DumpCam.backgroundColor = Color.black;
        m_DumpCam.cullingMask = 1 << 9;
        m_DumpCam.allowHDR = false;
        m_DumpCam.allowMSAA = false;
        m_DumpCam.renderingPath = RenderingPath.Forward;
        m_DumpCam.transform.position = new Vector3(200f, 100f, 100f);
        m_DumpCam.transform.rotation = Quaternion.identity;

        m_DumpRT = new RenderTexture(32, 8, 24, RenderTextureFormat.ARGBFloat, RenderTextureReadWrite.Linear);

        m_DumpQuad = GameObject.CreatePrimitive(PrimitiveType.Quad);
        DontDestroyOnLoad(m_DumpQuad);
        m_DumpQuad.layer = 9;
        m_DumpQuad.transform.position = new Vector3(200f, 100f, 103f);
        m_DumpQuad.transform.localScale = new Vector3(100f, 10f, 1f);
        var dumpMr = m_DumpQuad.GetComponent<MeshRenderer>();
        dumpMr.sharedMaterial = new Material(Resources.Load<Shader>("IndirectSpecDump"));
        dumpMr.shadowCastingMode = ShadowCastingMode.Off;
        dumpMr.receiveShadows = false;
        dumpMr.lightProbeUsage = LightProbeUsage.Off;

        // 256x64 horizontal strip of 4 side-by-side 64x64 quads on layer 10.
        var stripGo = new GameObject("StripCam");
        DontDestroyOnLoad(stripGo);
        m_StripCam = stripGo.AddComponent<Camera>();
        m_StripCam.enabled = false;
        m_StripCam.orthographic = true;
        m_StripCam.orthographicSize = 1f;
        m_StripCam.nearClipPlane = 0.1f;
        m_StripCam.farClipPlane = 10f;
        m_StripCam.clearFlags = CameraClearFlags.SolidColor;
        m_StripCam.backgroundColor = Color.black;
        m_StripCam.cullingMask = 1 << 10;
        m_StripCam.allowHDR = false;
        m_StripCam.allowMSAA = false;
        m_StripCam.renderingPath = RenderingPath.Forward;
        m_StripCam.transform.position = new Vector3(300f, 100f, 100f);
        m_StripCam.transform.rotation = Quaternion.identity;

        m_StripRT = new RenderTexture(256, 64, 24, RenderTextureFormat.ARGB32, RenderTextureReadWrite.Default);

        var albedo = new Color(0.8f, 0.6f, 0.4f, 1f);

        var stdMat = new Material(Shader.Find("Standard")) { color = albedo };
        stdMat.SetFloat("_Metallic", 0f);
        stdMat.SetFloat("_Glossiness", 0f);

        var stdNoGloss = new Material(Shader.Find("Standard")) { color = albedo };
        stdNoGloss.SetFloat("_Metallic", 0f);
        stdNoGloss.SetFloat("_Glossiness", 0f);
        stdNoGloss.SetFloat("_GlossyReflections", 0f);
        stdNoGloss.EnableKeyword("_GLOSSYREFLECTIONS_OFF");
        stdNoGloss.SetFloat("_SpecularHighlights", 0f);
        stdNoGloss.EnableKeyword("_SPECULARHIGHLIGHTS_OFF");

        var surfStd = new Material(Resources.Load<Shader>("SurfStdParityTest"));
        surfStd.SetColor("_Color", albedo);
        surfStd.SetFloat("_Metallic", 0f);
        surfStd.SetFloat("_Glossiness", 0f);

        var lambertSh = new Material(Resources.Load<Shader>("LambertSHParityTest"));
        lambertSh.SetColor("_Color", albedo);

        // Orthographic size=1, aspect=4 -> world X spans [-4, +4], 4 tiles of width 2 each.
        MakeStripQuad("Quad_Std", -3f, stdMat);
        MakeStripQuad("Quad_StdNoGloss", -1f, stdNoGloss);
        MakeStripQuad("Quad_SurfStd", 1f, surfStd);
        MakeStripQuad("Quad_LambertSH", 3f, lambertSh);
    }

    void MakeStripQuad(string name, float offsetX, Material mat)
    {
        var q = GameObject.CreatePrimitive(PrimitiveType.Quad);
        DontDestroyOnLoad(q);
        q.name = name;
        q.layer = 10;
        q.transform.position = new Vector3(300f + offsetX, 100f, 103f);
        q.transform.rotation = Quaternion.identity;
        q.transform.localScale = new Vector3(2f, 2f, 1f);
        var mr = q.GetComponent<MeshRenderer>();
        mr.sharedMaterial = mat;
        mr.shadowCastingMode = ShadowCastingMode.Off;
        mr.receiveShadows = false;
        mr.lightProbeUsage = LightProbeUsage.Off;
    }

    Color ReadIsc()
    {
        m_DumpCam.targetTexture = m_DumpRT;
        m_DumpCam.Render();
        m_DumpCam.targetTexture = null;
        RenderTexture.active = m_DumpRT;
        var tex = new Texture2D(32, 8, TextureFormat.RGBAFloat, false, true);
        tex.ReadPixels(new Rect(0, 0, 32, 8), 0, 0);
        tex.Apply();
        RenderTexture.active = null;
        var isc = tex.GetPixel(0, 4);
        Destroy(tex);
        return isc;
    }

    void RecordIsc(string tag)
    {
        var isc = ReadIsc();
        var sh = RenderSettings.ambientProbe;
        Emit("isc:" + tag, Vec4Json(isc));
        Emit("sh0:" + tag, Vec3Json(sh[0, 0], sh[1, 0], sh[2, 0]));
    }

    void CaptureStrip(string tag)
    {
        RecordIsc("strip_" + tag);
        m_StripCam.targetTexture = m_StripRT;
        m_StripCam.Render();
        m_StripCam.targetTexture = null;
        RenderTexture.active = m_StripRT;
        var tex = new Texture2D(256, 64, TextureFormat.RGBA32, false, false);
        tex.ReadPixels(new Rect(0, 0, 256, 64), 0, 0);
        tex.Apply();
        RenderTexture.active = null;
        File.WriteAllBytes(Path.Combine(m_OutDir, tag + ".png"), tex.EncodeToPNG());
        Destroy(tex);
    }

    IEnumerator Start()
    {
        m_OutDir = Environment.GetEnvironmentVariable("SURFACE_PARITY_OUT");
        string mode = Environment.GetEnvironmentVariable("SURFACE_PARITY_MODE") ?? "main";
        if (string.IsNullOrEmpty(m_OutDir)) { Application.Quit(0); yield break; }
        Directory.CreateDirectory(m_OutDir);

        Setup();
        yield return null;
        yield return null;

        Emit("colorSpace", "\"" + QualitySettings.activeColorSpace + "\"");

        if (mode == "autobake")
        {
            foreach (var l in FindObjectsByType<Light>(FindObjectsInactive.Include, FindObjectsSortMode.None))
                l.enabled = false;
            RecordIsc("AutoBakeFlat_init");
            CaptureStrip("AutoBakeFlat_NoLight");

            RenderSettings.ambientMode = AmbientMode.Custom;
            yield return null;
            RecordIsc("AutoBakeFlat_Custom");

            File.WriteAllLines(Path.Combine(m_OutDir, "records_autobake.jsonl"), m_Records, new UTF8Encoding(false));
            Debug.Log("IndirectSpecSurfaceProbe autobake complete");
            Application.Quit(0);
            yield break;
        }

        // === 1. Baked Main scene: unity_IndirectSpecColor matrix ===
        var origSky = RenderSettings.skybox;
        RenderSettings.reflectionIntensity = 1.0f;
        yield return null;
        RecordIsc("Main_Trilight_refl1");

        RenderSettings.reflectionIntensity = 0.5f;
        yield return null;
        RecordIsc("Main_Trilight_refl05");

        RenderSettings.ambientMode = AmbientMode.Flat;
        RenderSettings.ambientSkyColor = new Color(0.51f, 0.51f, 0.51f, 1f);
        yield return null;
        RecordIsc("Main_Flat_refl05");

        RenderSettings.defaultReflectionMode = DefaultReflectionMode.Custom;
        yield return null;
        RecordIsc("Main_Flat_drmCustom_refl05");

        RenderSettings.defaultReflectionMode = DefaultReflectionMode.Skybox;
        RenderSettings.ambientMode = AmbientMode.Skybox;
        yield return null;
        RecordIsc("Main_Skybox_refl05");

        RenderSettings.ambientMode = AmbientMode.Custom;
        yield return null;
        RecordIsc("Main_Custom_refl05");

        var customSh = new SphericalHarmonicsL2();
        customSh[0, 0] = 0.8f;
        customSh[1, 0] = 0.1f;
        customSh[2, 0] = 0.05f;
        RenderSettings.ambientMode = AmbientMode.Flat;
        RenderSettings.ambientProbe = customSh;
        yield return null;
        RecordIsc("Main_Flat_customProbe_refl05");

        RenderSettings.reflectionIntensity = 1.0f;
        yield return null;
        RecordIsc("Main_Flat_customProbe_refl1");

        RenderSettings.reflectionIntensity = 0.5f;
        RenderSettings.skybox = null;
        yield return null;
        RecordIsc("Main_nullSky_drmSkybox_refl05");

        RenderSettings.defaultReflectionMode = DefaultReflectionMode.Custom;
        yield return null;
        RecordIsc("Main_nullSky_drmCustom_refl05");

        RenderSettings.defaultReflectionMode = DefaultReflectionMode.Skybox;
        RenderSettings.skybox = origSky;
        yield return null;
        RecordIsc("Main_restoreSky_refl05");

        // === 2. Baked Main scene: 3D Surface Shader & Standard GPU pixel readback ===
        SceneManager.LoadScene("Main");
        yield return null;
        yield return null;
        foreach (var l in FindObjectsByType<Light>(FindObjectsInactive.Include, FindObjectsSortMode.None))
            l.enabled = false;
        RenderSettings.reflectionIntensity = 1.0f;
        RenderSettings.ambientSkyColor = new Color(0.51f, 0.51f, 0.51f, 1f);

        RenderSettings.ambientMode = AmbientMode.Flat;
        yield return null;
        CaptureStrip("Main_Flat_NoLight");

        RenderSettings.ambientMode = AmbientMode.Skybox;
        yield return null;
        CaptureStrip("Main_Skybox_NoLight");

        var dirGo = new GameObject("TestDirLight");
        var dir = dirGo.AddComponent<Light>();
        dir.type = LightType.Directional;
        dir.color = Color.white;
        dir.intensity = 1.0f;
        dirGo.transform.rotation = Quaternion.identity;

        RenderSettings.ambientMode = AmbientMode.Flat;
        yield return null;
        CaptureStrip("Main_Flat_DirLight");

        RenderSettings.ambientMode = AmbientMode.Skybox;
        yield return null;
        CaptureStrip("Main_Skybox_DirLight");

        // === 3. UnbakedManual control (m_BakeOnSceneLoad: 0, no LightingData) ===
        SceneManager.LoadScene("UnbakedManual");
        yield return null;
        yield return null;
        foreach (var l in FindObjectsByType<Light>(FindObjectsInactive.Include, FindObjectsSortMode.None))
            l.enabled = false;
        RenderSettings.reflectionIntensity = 0.5f;
        yield return null;
        RecordIsc("Unbaked_init_refl05");

        RenderSettings.skybox = null;
        yield return null;
        RecordIsc("Unbaked_nullSky_refl05");

        RenderSettings.skybox = origSky;
        RenderSettings.reflectionIntensity = 1.0f;
        RenderSettings.ambientMode = AmbientMode.Flat;
        RenderSettings.ambientSkyColor = new Color(0.51f, 0.51f, 0.51f, 1f);
        yield return null;
        CaptureStrip("Unbaked_Flat_NoLight");

        var dirGo2 = new GameObject("TestDirLight2");
        var dir2 = dirGo2.AddComponent<Light>();
        dir2.type = LightType.Directional;
        dir2.color = Color.white;
        dir2.intensity = 1.0f;
        dirGo2.transform.rotation = Quaternion.identity;
        yield return null;
        CaptureStrip("Unbaked_Flat_DirLight");

        RenderSettings.ambientMode = AmbientMode.Skybox;
        RenderSettings.reflectionIntensity = 0.5f;
        DynamicGI.UpdateEnvironment();
        yield return null;
        yield return null;
        RecordIsc("Unbaked_afterUpdateEnv_refl05");

        File.WriteAllLines(Path.Combine(m_OutDir, "records.jsonl"), m_Records, new UTF8Encoding(false));
        Debug.Log("IndirectSpecSurfaceProbe complete");
        Application.Quit(0);
    }
}
"""


# Reference values measured on Unity 6000.0.71f1 (Standalone Linux Vulkan, Gamma & Linear).
UNITY_ISC_REF: dict[str, dict[str, tuple[float, float, float, float]]] = {
    "Gamma": {
        "Main_Trilight_refl1": (0.461695, 0.512416, 0.589933, 1.0),
        "Main_Trilight_refl05": (0.332084, 0.370082, 0.428154, 0.5),
        "Main_Flat_refl05": (0.332084, 0.370082, 0.428154, 0.5),
        "Main_Flat_drmCustom_refl05": (0.332084, 0.370082, 0.428154, 0.5),
        "Main_Skybox_refl05": (0.332084, 0.370082, 0.428154, 0.5),
        "Main_Custom_refl05": (0.332084, 0.370082, 0.428154, 0.5),
        "Main_Flat_customProbe_refl05": (0.665185, 0.247801, 0.171844, 0.5),
        "Main_Flat_customProbe_refl1": (0.906332, 0.349190, 0.247801, 1.0),
        "Main_nullSky_drmSkybox_refl05": (0.0, 0.0, 0.0, 1.0),
        "Main_nullSky_drmCustom_refl05": (0.0, 0.0, 0.0, 1.0),
        "Main_restoreSky_refl05": (0.665185, 0.247801, 0.171844, 0.5),
        "AutoBakeFlat_init": (0.37312, 0.38074, 0.35873, 1.0),
        "AutoBakeFlat_Custom": (0.37312, 0.38074, 0.35873, 1.0),
        "Unbaked_init_refl05": (0.0, 0.0, 0.0, 0.5),
        "Unbaked_nullSky_refl05": (0.0, 0.0, 0.0, 1.0),
        "Unbaked_afterUpdateEnv_refl05": (0.265727, 0.271436, 0.254945, 0.5),
    },
    "Linear": {
        "Main_Trilight_refl1": (0.180284, 0.225714, 0.306923, 1.0),
        "Main_Trilight_refl05": (0.090142, 0.112857, 0.153461, 0.5),
        "Main_Flat_refl05": (0.090142, 0.112857, 0.153461, 0.5),
        "Main_Flat_drmCustom_refl05": (0.090142, 0.112857, 0.153461, 0.5),
        "Main_Skybox_refl05": (0.090142, 0.112857, 0.153461, 0.5),
        "Main_Custom_refl05": (0.090142, 0.112857, 0.153461, 0.5),
        "Main_Flat_customProbe_refl05": (0.400000, 0.050000, 0.025000, 0.5),
        "Main_Flat_customProbe_refl1": (0.800000, 0.100000, 0.050000, 1.0),
        "Main_nullSky_drmSkybox_refl05": (0.0, 0.0, 0.0, 1.0),
        "Main_nullSky_drmCustom_refl05": (0.0, 0.0, 0.0, 1.0),
        "Main_restoreSky_refl05": (0.400000, 0.050000, 0.025000, 0.5),
        "AutoBakeFlat_init": (0.12732, 0.13415, 0.12108, 1.0),
        "AutoBakeFlat_Custom": (0.12732, 0.13415, 0.12108, 1.0),
        "Unbaked_init_refl05": (0.0, 0.0, 0.0, 0.5),
        "Unbaked_nullSky_refl05": (0.0, 0.0, 0.0, 1.0),
        "Unbaked_afterUpdateEnv_refl05": (0.063659, 0.067074, 0.060539, 0.5),
    },
}

# Expected per-tile RGB (0..255) for [Tile 0: Standard, Tile 1: Standard (_GLOSSYREFLECTIONS_OFF),
# Tile 2: #pragma surface surf Standard] measured on Unity 6000.0.71f1.
UNITY_SURF_RGB_REF: dict[str, dict[str, list[tuple[int, int, int]]]] = {
    "Gamma": {
        "Main_Flat_NoLight": [(100, 82, 65), (100, 82, 64), (100, 82, 65)],
        "Main_Skybox_NoLight": [(98, 88, 76), (98, 88, 75), (98, 88, 76)],
        "Main_Flat_DirLight": [(255, 229, 173), (255, 201, 144), (255, 229, 173)],
        "Main_Skybox_DirLight": [(255, 235, 184), (255, 207, 155), (255, 235, 184)],
        "Unbaked_Flat_NoLight": [(81, 61, 40), (81, 61, 40), (81, 61, 40)],
        "Unbaked_Flat_DirLight": [(255, 208, 148), (240, 180, 120), (255, 208, 148)],
    },
    "Linear": {
        "Main_Flat_NoLight": [(102, 76, 53), (102, 76, 52), (102, 76, 53)],
        "Main_Skybox_NoLight": [(100, 84, 66), (100, 84, 66), (100, 84, 66)],
        "Main_Flat_DirLight": [(221, 168, 115), (219, 165, 112), (221, 168, 115)],
        "Main_Skybox_DirLight": [(220, 171, 121), (219, 168, 118), (220, 171, 121)],
        "Unbaked_Flat_NoLight": [(101, 74, 47), (101, 74, 47), (101, 74, 47)],
        "Unbaked_Flat_DirLight": [(220, 167, 113), (219, 165, 110), (220, 167, 113)],
    },
}


def resolve_unbound_bin(explicit: str | None) -> Path:
    if explicit:
        p = Path(explicit).expanduser().resolve()
        if not p.is_file():
            raise SystemExit(f"--unbound binary not found: {p}")
        return p
    env_bin = os.environ.get("UNBOUND") or os.environ.get("UNBOUND_CLI")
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


def region_stats_vs_rgb(
    width: int,
    rgb: bytes,
    x0: int,
    y0: int,
    x1: int,
    y1: int,
    expected: tuple[int, int, int],
    subtile: int = 16,
) -> tuple[tuple[float, float, float], float, float]:
    """Returns (mean_rgb, global_mean_abs_diff, max_16x16_tile_abs_diff) inside [x0,x1)x[y0,y1)."""
    sr = sg = sb = 0
    total_abs = 0
    n_pix = 0
    max_tile = 0.0
    er, eg, eb = expected
    for ty in range(y0, y1, subtile):
        for tx in range(x0, x1, subtile):
            t_abs = 0
            t_cnt = 0
            for y in range(ty, min(ty + subtile, y1)):
                row_off = y * width * 3
                for x in range(tx, min(tx + subtile, x1)):
                    off = row_off + x * 3
                    r, g, b = rgb[off], rgb[off + 1], rgb[off + 2]
                    sr += r
                    sg += g
                    sb += b
                    diff = abs(r - er) + abs(g - eg) + abs(b - eb)
                    total_abs += diff
                    t_abs += diff
                    n_pix += 1
                    t_cnt += 3
            if t_cnt:
                max_tile = max(max_tile, t_abs / t_cnt)
    return (sr / n_pix, sg / n_pix, sb / n_pix), total_abs / (n_pix * 3), max_tile


def region_mean_rgb(width: int, rgb: bytes, x0: int, y0: int, x1: int, y1: int) -> tuple[float, float, float]:
    sr = sg = sb = 0
    n = 0
    for y in range(y0, y1):
        row_off = y * width * 3
        for x in range(x0, x1):
            off = row_off + x * 3
            sr += rgb[off]
            sg += rgb[off + 1]
            sb += rgb[off + 2]
            n += 1
    return sr / n, sg / n, sb / n


def assert_vec_close(actual: list[float], expected: tuple[float, ...], tol: float, label: str) -> None:
    if len(actual) != len(expected):
        raise AssertionError(f"{label}: length {len(actual)} != {len(expected)}")
    for i, (a, e) in enumerate(zip(actual, expected)):
        if not math.isfinite(a) or abs(a - e) > tol:
            raise AssertionError(
                f"{label}[{i}]: got {a:.6f}, expected {e:.6f} (|diff|={abs(a - e):.6f} > tol={tol})"
            )


def prepare_project(work: Path, profile: str, active_color_space: int) -> Path:
    project = probe_paths.project_copy(REPO_ROOT / "tests/projects/indirectspec", work / f"project_{profile}")
    ps = project / "ProjectSettings/ProjectSettings.asset"
    txt = ps.read_text()
    txt, count = re.subn(r"m_ActiveColorSpace:\s*\d+", f"m_ActiveColorSpace: {active_color_space}", txt)
    if count != 1:
        raise RuntimeError(f"Expected 1 m_ActiveColorSpace in {ps}, found {count}")
    ps.write_text(txt)

    (project / "Assets/Resources/SurfStdParityTest.shader").write_text(SURF_STD_SHADER)
    (project / "Assets/Resources/SurfStdParityTest.shader.meta").write_text(SURF_STD_SHADER_META)
    (project / "Assets/Resources/LambertSHParityTest.shader").write_text(CUSTOM_LAMBERT_SH_SHADER)
    (project / "Assets/Resources/LambertSHParityTest.shader.meta").write_text(CUSTOM_LAMBERT_SH_SHADER_META)
    (project / "Assets/Scenes/AutoBakeFlat.unity").write_text(AUTO_BAKE_FLAT_SCENE)
    (project / "Assets/Scenes/AutoBakeFlat.unity.meta").write_text(AUTO_BAKE_FLAT_META)
    (project / "Assets/Scenes/UnbakedManual.unity").write_text(UNBAKED_MANUAL_SCENE)
    (project / "Assets/Scenes/UnbakedManual.unity.meta").write_text(UNBAKED_MANUAL_META)
    (project / "ProjectSettings/EditorBuildSettings.asset").write_text(BUILD_SETTINGS_ASSET)
    (project / "Assets/Scripts/IndirectSpecWitness.cs").write_text(PROBE_SCRIPT_CS)
    return project


def verify_profile(unbound_bin: Path, work: Path, profile: str, active_color_space: int) -> None:
    project = prepare_project(work, profile, active_color_space)
    out_dir = work / f"out_{profile}"
    out_dir.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    env["SURFACE_PARITY_OUT"] = str(out_dir)
    env.pop("INDIRECT_SPEC_OUT", None)

    for mode, scene, rec_name in (
        ("main", "Assets/Scenes/Main.unity", "records.jsonl"),
        ("autobake", "Assets/Scenes/AutoBakeFlat.unity", "records_autobake.jsonl"),
    ):
        run_env = {**env, "SURFACE_PARITY_MODE": mode}
        cmd = [
            str(unbound_bin),
            "run",
            "-p",
            str(project),
            "--scene",
            scene,
            "--target",
            "Standalone",
            "--headless",
            "120",
            "--render-mode",
            "always",
            "--size",
            "320x180",
            "--no-watch",
        ]
        proc = subprocess.run(cmd, env=run_env, text=True, capture_output=True, timeout=300)
        combined = proc.stdout + "\n" + proc.stderr
        if proc.returncode != 0:
            raise RuntimeError(
                f"[{profile}/{mode}] unbound run failed (rc={proc.returncode})\n"
                f"--- stdout ---\n{proc.stdout[-3000:]}\n--- stderr ---\n{proc.stderr[-3000:]}"
            )
        if "Texture2D.ReadPixels has nothing to read" in combined:
            raise AssertionError(f"[{profile}/{mode}] headless run did not render on GPU!\n{combined[-3000:]}")
        if not (out_dir / rec_name).is_file():
            raise AssertionError(f"[{profile}/{mode}] probe did not write {out_dir / rec_name}\n{combined[-3000:]}")

    records: dict[str, object] = {}
    for rec_name in ("records.jsonl", "records_autobake.jsonl"):
        for line in (out_dir / rec_name).read_text().splitlines():
            if line.strip():
                obj = json.loads(line)
                records[obj["key"]] = obj["value"]

    assert records.get("colorSpace") == profile, f"[{profile}] unexpected activeColorSpace={records.get('colorSpace')}"

    # 1. Verify raw unity_IndirectSpecColor floats against Unity 6000.0.71f1.
    for tag, expected in UNITY_ISC_REF[profile].items():
        key = f"isc:{tag}"
        if key not in records:
            raise AssertionError(f"[{profile}] missing record {key}")
        # Auto-baked skybox probes can differ slightly (~3e-3) due to skybox cubemap sampling/mip rounding;
        # deterministic LightingData/custom/null cases match to < 5e-4.
        tol = 5e-3 if ("AutoBakeFlat" in tag or "afterUpdateEnv" in tag) else 5e-4
        assert_vec_close(records[key], expected, tol, f"[{profile}] {key}")

    # Verify AutoBakeFlat_Custom exposed the auto-baked skybox probe via RenderSettings.ambientProbe.
    sh0_auto = records["sh0:AutoBakeFlat_Custom"]
    expected_sh0 = (0.11480, 0.11977, 0.10576) if profile == "Gamma" else (0.12732, 0.13415, 0.12108)
    assert_vec_close(sh0_auto, expected_sh0, 5e-3, f"[{profile}] sh0:AutoBakeFlat_Custom")

    # 2. Verify rendered 3D GPU pixels (global mean and localized 16x16 tile max diff).
    tile_names = ("Standard", "Standard_NoGloss", "Surface_Standard")
    lambert_by_case: dict[str, tuple[float, float, float]] = {}
    for case_name, expected_tiles in UNITY_SURF_RGB_REF[profile].items():
        png = out_dir / f"{case_name}.png"
        if not png.is_file():
            raise AssertionError(f"[{profile}] missing rendered PNG {png}")
        w, h, rgb = decode_png_rgb(png)
        assert (w, h) == (256, 64), f"[{profile}] {case_name}: unexpected PNG size {(w, h)}"
        summaries = []
        for idx, (tile_name, exp_rgb) in enumerate(zip(tile_names, expected_tiles)):
            # Sample inner 48x48 region of each 64x64 tile (avoiding 1-px seam borders).
            x0 = idx * 64 + 8
            x1 = (idx + 1) * 64 - 8
            mean_rgb, global_diff, max_tile_diff = region_stats_vs_rgb(w, rgb, x0, 8, x1, 56, exp_rgb, subtile=16)
            summaries.append(f"{tile_name}=({mean_rgb[0]:.1f},{mean_rgb[1]:.1f},{mean_rgb[2]:.1f})")
            if global_diff > 2.0 or max_tile_diff > 2.5:
                raise AssertionError(
                    f"[{profile}] {case_name} {tile_name}: got RGB ({mean_rgb[0]:.1f},{mean_rgb[1]:.1f},{mean_rgb[2]:.1f}), "
                    f"expected Unity 6000.0.71f1 {exp_rgb} "
                    f"(global_mean_diff={global_diff:.2f}/255, max_16x16_tile_diff={max_tile_diff:.2f}/255)"
                )

        # Control Tile 3: Custom Lambert + ShadeSH9 surface shader must be non-black and match
        # expected Flat/Skybox ambient SH brightness (and stay distinct between Flat & Skybox).
        lambert_rgb = region_mean_rgb(w, rgb, 192 + 8, 8, 256 - 8, 56)
        lambert_by_case[case_name] = lambert_rgb
        summaries.append(f"LambertSH=({lambert_rgb[0]:.1f},{lambert_rgb[1]:.1f},{lambert_rgb[2]:.1f})")
        if min(lambert_rgb) < 20.0:
            raise AssertionError(f"[{profile}] {case_name} LambertSH looks unexpectedly dark: {lambert_rgb}")
        # In Flat NoLight with ambient=(0.51,0.51,0.51) and albedo=(0.8,0.6,0.4):
        # Gamma: (0.8*0.51, 0.6*0.51, 0.4*0.51) * 255 = (104, 78, 52)
        # Linear: linearToSrgb(srgbToLinear(0.8,0.6,0.4) * srgbToLinear(0.51)) * 255 = (103, 75, 48)
        if case_name in ("Main_Flat_NoLight", "Unbaked_Flat_NoLight"):
            exp_lambert = (104, 78, 52) if profile == "Gamma" else (103, 75, 48)
            _, l_diff, l_tile = region_stats_vs_rgb(w, rgb, 192 + 8, 8, 256 - 8, 56, exp_lambert, subtile=16)
            if l_diff > 3.0 or l_tile > 3.5:
                raise AssertionError(
                    f"[{profile}] {case_name} LambertSH: got ({lambert_rgb[0]:.1f},{lambert_rgb[1]:.1f},{lambert_rgb[2]:.1f}), "
                    f"expected {exp_lambert} (diff={l_diff:.2f}, tile={l_tile:.2f})"
                )
        print(f"[{profile}] {case_name}: " + "  ".join(summaries))

    # Assert Flat vs Skybox ShadeSH9 control produces visibly distinct ambient colors.
    flat_sh = lambert_by_case["Main_Flat_NoLight"]
    sky_sh = lambert_by_case["Main_Skybox_NoLight"]
    if max(abs(a - b) for a, b in zip(flat_sh, sky_sh)) < 6.0:
        raise AssertionError(
            f"[{profile}] LambertSH Flat {flat_sh} and Skybox {sky_sh} unexpectedly indistinguishable"
        )

    # 3. Verify AutoBakeFlat_NoLight: Standard_NoGloss must match Standard both globally and per
    # 16x16 subtile (proving auto-baked skybox ambient probe populated unity_IndirectSpecColor in
    # Flat mode, not black).
    auto_png = out_dir / "AutoBakeFlat_NoLight.png"
    aw, ah, argb = decode_png_rgb(auto_png)
    assert (aw, ah) == (256, 64)
    auto_std = region_mean_rgb(aw, argb, 8, 8, 56, 56)
    auto_std_ref = tuple(round(c) for c in auto_std)
    auto_nogloss, ng_global, ng_tile = region_stats_vs_rgb(aw, argb, 72, 8, 120, 56, auto_std_ref, subtile=16)
    auto_surf, sf_global, sf_tile = region_stats_vs_rgb(aw, argb, 136, 8, 184, 56, auto_std_ref, subtile=16)
    print(
        f"[{profile}] AutoBakeFlat_NoLight: Standard=({auto_std[0]:.1f},{auto_std[1]:.1f},{auto_std[2]:.1f})  "
        f"NoGloss=({auto_nogloss[0]:.1f},{auto_nogloss[1]:.1f},{auto_nogloss[2]:.1f})[tile={ng_tile:.2f}]  "
        f"SurfStd=({auto_surf[0]:.1f},{auto_surf[1]:.1f},{auto_surf[2]:.1f})[tile={sf_tile:.2f}]"
    )
    if ng_global > 2.5 or ng_tile > 3.0:
        raise AssertionError(
            f"[{profile}] AutoBakeFlat_NoLight Standard vs NoGloss diverged "
            f"(std={auto_std}, nogloss={auto_nogloss}, global={ng_global:.2f}, max_16x16_tile={ng_tile:.2f})"
        )
    if sf_global > 2.0 or sf_tile > 2.5:
        raise AssertionError(
            f"[{profile}] AutoBakeFlat_NoLight Standard vs SurfStd diverged "
            f"(std={auto_std}, surf={auto_surf}, global={sf_global:.2f}, max_16x16_tile={sf_tile:.2f})"
        )
    # In Gamma AutoBakeFlat, NoGloss must be clearly brighter than Unbaked_Flat_NoLight (81,61,40).
    if profile == "Gamma" and auto_nogloss[0] < 92.0:
        raise AssertionError(
            f"[Gamma] AutoBakeFlat_NoLight NoGloss too dark ({auto_nogloss}); expected >= 92 from auto-baked skybox ISC"
        )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--unbound", default=None, help="Path to unbound binary")
    args = parser.parse_args()
    unbound_bin = resolve_unbound_bin(args.unbound)

    work_parent = Path(
        os.environ.get("UNBOUND_TEST_WORK")
        or (Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache") / "unbound")
    )
    work_parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="indirect-spec-surface-gpu-", dir=work_parent) as tmp:
        work = Path(tmp)
        verify_profile(unbound_bin, work, "Gamma", 0)
        verify_profile(unbound_bin, work, "Linear", 1)

    print("ALL INDIRECT SPECULAR & SURFACE SHADER GPU PARITY CHECKS PASSED")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.SceneManagement;
#if UNITY_EDITOR
using UnityEditor;
#endif

public sealed class TreeWindProbe : MonoBehaviour
{
    readonly StringBuilder m_Out = new StringBuilder();
    RenderTexture m_Rt;
    Texture2D m_Read;
    Camera m_Cam;
    Material m_Mat;
    Mesh m_Quad;
    GameObject m_Prefab;
    GameObject m_PrefabScaled;
    GameObject m_PrefabOffset;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        Time.captureFramerate = 30;
        var go = new GameObject("TreeWindProbe");
        DontDestroyOnLoad(go);
        go.AddComponent<TreeWindProbe>();
    }

    static string F(float v) => v.ToString("F4", CultureInfo.InvariantCulture);

    void RecVec4(string key, Color c)
    {
        m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":[")
            .Append(F(c.r)).Append(',').Append(F(c.g)).Append(',').Append(F(c.b)).Append(',').Append(F(c.a))
            .Append("]}\n");
    }

    void RecMat4(string key, Color r0, Color r1, Color r2, Color r3)
    {
        m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":[")
            .Append(F(r0.r)).Append(',').Append(F(r0.g)).Append(',').Append(F(r0.b)).Append(',').Append(F(r0.a)).Append(',')
            .Append(F(r1.r)).Append(',').Append(F(r1.g)).Append(',').Append(F(r1.b)).Append(',').Append(F(r1.a)).Append(',')
            .Append(F(r2.r)).Append(',').Append(F(r2.g)).Append(',').Append(F(r2.b)).Append(',').Append(F(r2.a)).Append(',')
            .Append(F(r3.r)).Append(',').Append(F(r3.g)).Append(',').Append(F(r3.b)).Append(',').Append(F(r3.a))
            .Append("]}\n");
    }

    void RecFloat(string key, float v)
    {
        m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":").Append(F(v)).Append("}\n");
    }

    Color[] Capture(Vector3 camPos, Vector3 lookAt, int layer)
    {
        m_Cam.transform.position = camPos;
        m_Cam.transform.LookAt(lookAt);
        m_Cam.cullingMask = 1 << layer;
        var prev = RenderTexture.active;
        RenderTexture.active = m_Rt;
        GL.Clear(true, true, new Color(-99f, -99f, -99f, -99f));
        RenderTexture.active = prev;
        m_Cam.Render();
        RenderTexture.active = m_Rt;
        m_Read.ReadPixels(new Rect(0, 0, 6, 1), 0, 0);
        m_Read.Apply();
        RenderTexture.active = prev;
        return m_Read.GetPixels();
    }

    GameObject MakeStandaloneTree(string name, int layer, Vector3 pos, Quaternion rot, Vector3 scale, bool addTree, MaterialPropertyBlock mpb = null)
    {
        var go = new GameObject(name);
        go.layer = layer;
        go.transform.position = pos;
        go.transform.rotation = rot;
        go.transform.localScale = scale;
        var mf = go.AddComponent<MeshFilter>();
        mf.sharedMesh = m_Quad;
        var mr = go.AddComponent<MeshRenderer>();
        mr.sharedMaterial = m_Mat;
        if (mpb != null) mr.SetPropertyBlock(mpb);
        if (addTree) go.AddComponent<Tree>();
        return go;
    }

    WindZone MakeWindZone(string name, WindZoneMode mode, Vector3 pos, Quaternion rot, float main, float turb, float pulseMag, float pulseFreq, float radius = 20f)
    {
        var go = new GameObject(name);
        go.transform.position = pos;
        go.transform.rotation = rot;
        var wz = go.AddComponent<WindZone>();
        wz.mode = mode;
        wz.windMain = main;
        wz.windTurbulence = turb;
        wz.windPulseMagnitude = pulseMag;
        wz.windPulseFrequency = pulseFreq;
        wz.radius = radius;
        return wz;
    }

    Terrain MakeTerrain(string name, int layer, Vector3 origin, Vector3 size, GameObject prefab, float bendFactor, Vector3 normTreePos, float widthScale, float heightScale, float billboardDist = 50f, float crossFade = 10f)
    {
        var td = new TerrainData();
        td.heightmapResolution = 33;
        td.size = size;
        td.treePrototypes = new[]
        {
            new TreePrototype { prefab = prefab, bendFactor = bendFactor },
        };
        td.SetTreeInstances(new[]
        {
            new TreeInstance
            {
                position = normTreePos,
                widthScale = widthScale,
                heightScale = heightScale,
                color = Color.white,
                lightmapColor = Color.white,
                prototypeIndex = 0,
            },
        }, false);
        var go = Terrain.CreateTerrainGameObject(td);
        go.name = name;
        go.layer = layer;
        go.transform.position = origin;
        var t = go.GetComponent<Terrain>();
        t.drawHeightmap = false;
        t.drawTreesAndFoliage = true;
        t.treeDistance = 200f;
        t.treeBillboardDistance = billboardDist;
        t.treeCrossFadeLength = crossFade;
        return t;
    }

    IEnumerator Start()
    {
        foreach (var c in FindObjectsByType<Camera>(FindObjectsSortMode.None))
            c.enabled = false;

        m_Rt = new RenderTexture(6, 1, 16, RenderTextureFormat.ARGBFloat);
        m_Rt.Create();
        m_Read = new Texture2D(6, 1, TextureFormat.RGBAFloat, false);

        var camGo = new GameObject("ProbeCam");
        DontDestroyOnLoad(camGo);
        m_Cam = camGo.AddComponent<Camera>();
        m_Cam.enabled = false;
        m_Cam.clearFlags = CameraClearFlags.Nothing;
        m_Cam.nearClipPlane = 0.1f;
        m_Cam.farClipPlane = 500f;
        m_Cam.targetTexture = m_Rt;

        m_Prefab = Resources.Load<GameObject>("WindTree");
        m_PrefabScaled = Resources.Load<GameObject>("WindTreeScaled");
        m_PrefabOffset = Resources.Load<GameObject>("WindTreeOffset");
        m_Mat = Resources.Load<Material>("WindTree");
        m_Quad = m_Prefab.GetComponent<MeshFilter>().sharedMesh;

        // Wait 2 frames so Time.timeSinceLevelLoad advances deterministically under captureFramerate = 30.
        yield return null;
        yield return null;
        RecFloat("time.t0", Time.timeSinceLevelLoad);

        const int LayerStandalone = 10;
        const int LayerTerrain = 11;

        // 1. Standalone Tree with no WindZone, plus zero-wind MPB observation.
        {
            var tree = MakeStandaloneTree("S_NoWind", LayerStandalone, Vector3.zero, Quaternion.identity, Vector3.one, true);
            var px = Capture(new Vector3(0f, 0f, -5f), Vector3.zero, LayerStandalone);
            RecVec4("standalone.noWind", px[0]);
            DestroyImmediate(tree);

            var mpb0 = new MaterialPropertyBlock();
            mpb0.SetVector("_UserColor", new Vector4(0.25f, 0.5f, 0.75f, 1.0f));
            var tMpb0 = MakeStandaloneTree("S_MpbNoWind", LayerStandalone, Vector3.zero, Quaternion.identity, Vector3.one, true, mpb0);
            var mr0 = tMpb0.GetComponent<MeshRenderer>();
            var pxMpb0 = Capture(new Vector3(0f, 0f, -5f), Vector3.zero, LayerStandalone);
            RecVec4("standalone.mpbNoWindUserColor", pxMpb0[5]);
            RecFloat("standalone.mpbNoWindHasBlock", mr0.HasPropertyBlock() ? 1f : 0f);
            var outMpb0 = new MaterialPropertyBlock();
            mr0.GetPropertyBlock(outMpb0);
            RecVec4("standalone.mpbNoWindGetUserColor", outMpb0.GetVector("_UserColor"));
            RecVec4("standalone.mpbNoWindGetWind", outMpb0.GetVector("_Wind"));
            DestroyImmediate(tMpb0);
        }

        // 2. Standalone Tree: directional basic (pulse = 0) + rotated tree + non-uniform scaled tree + no-Tree control + MPB check.
        {
            var wz = MakeWindZone("DirBasic", WindZoneMode.Directional, Vector3.zero, Quaternion.identity, 2.0f, 0.7f, 0f, 0f);
            var t0 = MakeStandaloneTree("S_DirBasic", LayerStandalone, Vector3.zero, Quaternion.identity, Vector3.one, true);
            RecVec4("standalone.dirBasic", Capture(new Vector3(0f, 0f, -5f), Vector3.zero, LayerStandalone)[0]);
            DestroyImmediate(t0);

            // Rotated 90 deg Y: world +Z becomes local -X.
            var tRot = MakeStandaloneTree("S_DirRot", LayerStandalone, Vector3.zero, Quaternion.Euler(0f, 90f, 0f), Vector3.one, true);
            RecVec4("standalone.dirRotatedTree", Capture(new Vector3(0f, 0f, -5f), Vector3.zero, LayerStandalone)[0]);
            DestroyImmediate(tRot);

            // Non-uniform scale (2, 3, 4) + rotated 45 deg Y: InverseTransformDirection ignores scale.
            var tScale = MakeStandaloneTree("S_DirScale", LayerStandalone, Vector3.zero, Quaternion.Euler(0f, 45f, 0f), new Vector3(2f, 3f, 4f), true);
            RecVec4("standalone.dirScaledTree", Capture(new Vector3(0f, 0f, -5f), Vector3.zero, LayerStandalone)[0]);
            DestroyImmediate(tScale);

            // Control: MeshRenderer without Tree component gets _Wind = 0.
            var noTree = MakeStandaloneTree("S_NoTreeComp", LayerStandalone, Vector3.zero, Quaternion.identity, Vector3.one, false);
            RecVec4("standalone.noTreeComponent", Capture(new Vector3(0f, 0f, -5f), Vector3.zero, LayerStandalone)[0]);
            DestroyImmediate(noTree);

            // Control: MaterialPropertyBlock custom property alongside Tree simple wind (shader + post-render API state).
            var mpb = new MaterialPropertyBlock();
            mpb.SetVector("_UserColor", new Vector4(0.25f, 0.5f, 0.75f, 1.0f));
            var tMpb = MakeStandaloneTree("S_Mpb", LayerStandalone, Vector3.zero, Quaternion.identity, Vector3.one, true, mpb);
            var mrMpb = tMpb.GetComponent<MeshRenderer>();
            var pxMpb = Capture(new Vector3(0f, 0f, -5f), Vector3.zero, LayerStandalone);
            RecVec4("standalone.mpbWind", pxMpb[0]);
            RecVec4("standalone.mpbUserColor", pxMpb[5]);
            RecFloat("standalone.mpbHasBlockAfterRender", mrMpb.HasPropertyBlock() ? 1f : 0f);
            var outMpb = new MaterialPropertyBlock();
            mrMpb.GetPropertyBlock(outMpb);
            RecVec4("standalone.mpbGetWindAfterRender", outMpb.GetVector("_Wind"));
            RecVec4("standalone.mpbGetUserColorAfterRender", outMpb.GetVector("_UserColor"));
            DestroyImmediate(tMpb);

            // Disabled WindZone GameObject contributes zero.
            wz.gameObject.SetActive(false);
            var tOff = MakeStandaloneTree("S_DisabledZone", LayerStandalone, Vector3.zero, Quaternion.identity, Vector3.one, true);
            RecVec4("standalone.disabledZone", Capture(new Vector3(0f, 0f, -5f), Vector3.zero, LayerStandalone)[0]);
            DestroyImmediate(tOff);
            DestroyImmediate(wz.gameObject);
        }

        // 3. Directional WindZone under negatively scaled parent + rotated.
        {
            var parent = new GameObject("NegParent");
            parent.transform.localScale = new Vector3(-1f, 1f, 1f);
            parent.transform.rotation = Quaternion.Euler(0f, 30f, 0f);
            var wz = MakeWindZone("DirNegParent", WindZoneMode.Directional, Vector3.zero, Quaternion.Euler(0f, 20f, 0f), 1.5f, 0.4f, 0f, 0f);
            wz.transform.SetParent(parent.transform, false);
            var t0 = MakeStandaloneTree("S_NegParent", LayerStandalone, Vector3.zero, Quaternion.identity, Vector3.one, true);
            RecVec4("standalone.dirNegParentScale", Capture(new Vector3(0f, 0f, -5f), Vector3.zero, LayerStandalone)[0]);
            DestroyImmediate(t0);
            DestroyImmediate(parent);
        }

        // 4. Directional WindZone with spatial + temporal pulse at two world positions.
        {
            var wz = MakeWindZone("DirPulse", WindZoneMode.Directional, Vector3.zero, Quaternion.Euler(0f, 37f, 0f), 1.8f, 0.9f, 0.8f, 2.5f);
            var tA = MakeStandaloneTree("S_PulseA", LayerStandalone, new Vector3(0f, 0f, 0f), Quaternion.identity, Vector3.one, true);
            RecVec4("standalone.dirPulseOrigin", Capture(new Vector3(0f, 0f, -5f), Vector3.zero, LayerStandalone)[0]);
            DestroyImmediate(tA);

            var tB = MakeStandaloneTree("S_PulseB", LayerStandalone, new Vector3(12f, 2f, 7f), Quaternion.identity, Vector3.one, true);
            RecVec4("standalone.dirPulseOffset", Capture(new Vector3(12f, 2f, 2f), new Vector3(12f, 2f, 7f), LayerStandalone)[0]);
            DestroyImmediate(tB);

            // Advance 5 frames and re-sample to verify temporal phase.
            for (int f = 0; f < 5; f++) yield return null;
            RecFloat("time.t1", Time.timeSinceLevelLoad);
            var tC = MakeStandaloneTree("S_PulseLater", LayerStandalone, new Vector3(12f, 2f, 7f), Quaternion.identity, Vector3.one, true);
            RecVec4("standalone.dirPulseLater", Capture(new Vector3(12f, 2f, 2f), new Vector3(12f, 2f, 7f), LayerStandalone)[0]);
            DestroyImmediate(tC);
            DestroyImmediate(wz.gameObject);
        }

        // 5. Spherical WindZone inside, outside, and multi-zone sum.
        {
            var wzSph = MakeWindZone("Sph", WindZoneMode.Spherical, new Vector3(1f, 0f, 2f), Quaternion.identity, 3.0f, 0.5f, 0f, 0f, radius: 10f);
            // Tall tree (scale Y = 4 -> extents.y = 2 -> target y = center.y + 0.5*2 = 1.0) so 75%-height target is visibly non-zero Y!
            var tIn = MakeStandaloneTree("S_SphIn", LayerStandalone, new Vector3(4f, 0f, 6f), Quaternion.identity, new Vector3(1f, 4f, 1f), true);
            RecVec4("standalone.sphericalInside", Capture(new Vector3(4f, 0f, 0f), new Vector3(4f, 0f, 6f), LayerStandalone)[0]);
            DestroyImmediate(tIn);

            // Pulsing spherical WindZone (non-zero pulseMagnitude and pulseFrequency).
            wzSph.windPulseMagnitude = 0.5f;
            wzSph.windPulseFrequency = 1.0f;
            var tSphPulse = MakeStandaloneTree("S_SphPulse", LayerStandalone, new Vector3(4f, 0f, 6f), Quaternion.identity, new Vector3(1f, 4f, 1f), true);
            RecVec4("standalone.sphericalPulse", Capture(new Vector3(4f, 0f, 0f), new Vector3(4f, 0f, 6f), LayerStandalone)[0]);
            DestroyImmediate(tSphPulse);
            wzSph.windPulseMagnitude = 0f;
            wzSph.windPulseFrequency = 0f;

            var tOut = MakeStandaloneTree("S_SphOut", LayerStandalone, new Vector3(25f, 0f, 6f), Quaternion.identity, Vector3.one, true);
            RecVec4("standalone.sphericalOutside", Capture(new Vector3(25f, 0f, 0f), new Vector3(25f, 0f, 6f), LayerStandalone)[0]);
            DestroyImmediate(tOut);

            // Multi-zone sum: Directional + Spherical.
            var wzDir = MakeWindZone("DirAdd", WindZoneMode.Directional, Vector3.zero, Quaternion.Euler(0f, 90f, 0f), 1.2f, 0.3f, 0f, 0f);
            var tSum = MakeStandaloneTree("S_Multi", LayerStandalone, new Vector3(4f, 0f, 6f), Quaternion.identity, new Vector3(1f, 4f, 1f), true);
            RecVec4("standalone.multiZoneSum", Capture(new Vector3(4f, 0f, 0f), new Vector3(4f, 0f, 6f), LayerStandalone)[0]);
            DestroyImmediate(tSum);
            DestroyImmediate(wzDir.gameObject);
            DestroyImmediate(wzSph.gameObject);
        }

        // 6. Terrain legacy trees: noWind, bendFactor=0, bendFactor=1, rotated wind, pulse, spherical, scaled prefab, crossFade squash.
        {
            // 6a. No wind.
            var ter0 = MakeTerrain("T_NoWind", LayerTerrain, Vector3.zero, new Vector3(100f, 10f, 100f), m_Prefab, 1.0f, new Vector3(0.5f, 0f, 0.5f), 1f, 1f);
            var px0 = Capture(new Vector3(50f, 2f, 40f), new Vector3(50f, 0f, 50f), LayerTerrain);
            RecVec4("terrain.noWind.wind", px0[0]);
            RecMat4("terrain.noWind.bend", px0[1], px0[2], px0[3], px0[4]);
            DestroyImmediate(ter0.terrainData);
            DestroyImmediate(ter0.gameObject);

            // 6b. Directional wind along +Z with bendFactor = 0 vs bendFactor = 1.
            var wzDir = MakeWindZone("T_Dir", WindZoneMode.Directional, Vector3.zero, Quaternion.identity, 2.0f, 0.6f, 0f, 0f);
            var terB0 = MakeTerrain("T_Bend0", LayerTerrain, Vector3.zero, new Vector3(100f, 10f, 100f), m_Prefab, 0.0f, new Vector3(0.5f, 0f, 0.5f), 1f, 1f);
            var pxB0 = Capture(new Vector3(50f, 2f, 40f), new Vector3(50f, 0f, 50f), LayerTerrain);
            RecVec4("terrain.dirBend0.wind", pxB0[0]);
            RecMat4("terrain.dirBend0.bend", pxB0[1], pxB0[2], pxB0[3], pxB0[4]);
            DestroyImmediate(terB0.terrainData);
            DestroyImmediate(terB0.gameObject);

            var terB1 = MakeTerrain("T_Bend1", LayerTerrain, Vector3.zero, new Vector3(100f, 10f, 100f), m_Prefab, 1.0f, new Vector3(0.5f, 0f, 0.5f), 1f, 1f);
            var pxB1 = Capture(new Vector3(50f, 2f, 40f), new Vector3(50f, 0f, 50f), LayerTerrain);
            RecVec4("terrain.dirBend1.wind", pxB1[0]);
            RecMat4("terrain.dirBend1.bend", pxB1[1], pxB1[2], pxB1[3], pxB1[4]);
            DestroyImmediate(terB1.terrainData);
            DestroyImmediate(terB1.gameObject);

            // 6c. Diagonal directional wind (36.87 deg Y -> (0.6, 0, 0.8)) with bendFactor = 0.5.
            wzDir.transform.rotation = Quaternion.LookRotation(new Vector3(0.6f, 0f, 0.8f), Vector3.up);
            var terDiag = MakeTerrain("T_Diag", LayerTerrain, Vector3.zero, new Vector3(100f, 10f, 100f), m_Prefab, 0.5f, new Vector3(0.25f, 0f, 0.35f), 1f, 1f);
            var pxDiag = Capture(new Vector3(25f, 2f, 25f), new Vector3(25f, 0f, 35f), LayerTerrain);
            RecVec4("terrain.dirDiag.wind", pxDiag[0]);
            RecMat4("terrain.dirDiag.bend", pxDiag[1], pxDiag[2], pxDiag[3], pxDiag[4]);
            DestroyImmediate(terDiag.terrainData);
            DestroyImmediate(terDiag.gameObject);

            // 6d. Cross-fade squash (start = 50, fade = 10): midpoint (d = 55 -> t = 0.5) and off-midpoint (d = 57.5 -> t = 0.25, smoothstep 0.15625 vs linear 0.25).
            var terFade = MakeTerrain("T_Fade", LayerTerrain, Vector3.zero, new Vector3(100f, 10f, 100f), m_Prefab, 1.0f, new Vector3(0.5f, 0f, 0.5f), 1f, 1f, billboardDist: 50f, crossFade: 10f);
            var pxFade = Capture(new Vector3(50f, 2f, -5f), new Vector3(50f, 0f, 50f), LayerTerrain);
            RecVec4("terrain.crossFade.wind", pxFade[0]);
            RecMat4("terrain.crossFade.bend", pxFade[1], pxFade[2], pxFade[3], pxFade[4]);
            var pxFadeQ = Capture(new Vector3(50f, 2f, -7.5f), new Vector3(50f, 0f, 50f), LayerTerrain);
            RecVec4("terrain.crossFadeQuarter.wind", pxFadeQ[0]);
            RecMat4("terrain.crossFadeQuarter.bend", pxFadeQ[1], pxFadeQ[2], pxFadeQ[3], pxFadeQ[4]);
            DestroyImmediate(terFade.terrainData);
            DestroyImmediate(terFade.gameObject);

            // 6e. Directional pulse at non-zero origin terrain.
            wzDir.windPulseMagnitude = 0.7f;
            wzDir.windPulseFrequency = 2.0f;
            var terPulse = MakeTerrain("T_Pulse", LayerTerrain, new Vector3(10f, 0f, 5f), new Vector3(100f, 10f, 100f), m_Prefab, 0.8f, new Vector3(0.15f, 0f, 0.2f), 1f, 1f);
            var pxPulse = Capture(new Vector3(25f, 2f, 15f), new Vector3(25f, 0f, 25f), LayerTerrain);
            RecVec4("terrain.dirPulse.wind", pxPulse[0]);
            RecMat4("terrain.dirPulse.bend", pxPulse[1], pxPulse[2], pxPulse[3], pxPulse[4]);
            DestroyImmediate(terPulse.terrainData);
            DestroyImmediate(terPulse.gameObject);
            DestroyImmediate(wzDir.gameObject);

            // 6f. Spherical wind on Terrain tree with scaled prefab (2, 4, 2) and instance heightScale = 2 (tests AABB extents scaling!).
            var wzSph = MakeWindZone("T_Sph", WindZoneMode.Spherical, new Vector3(47f, 0f, 46f), Quaternion.identity, 2.5f, 0.8f, 0f, 0f, radius: 12f);
            var terSph = MakeTerrain("T_SphTer", LayerTerrain, Vector3.zero, new Vector3(100f, 10f, 100f), m_PrefabScaled, 0.75f, new Vector3(0.5f, 0f, 0.5f), 1.5f, 2.0f);
            var pxSph = Capture(new Vector3(50f, 2f, 40f), new Vector3(50f, 0f, 50f), LayerTerrain);
            RecVec4("terrain.sphericalScaled.wind", pxSph[0]);
            RecMat4("terrain.sphericalScaled.bend", pxSph[1], pxSph[2], pxSph[3], pxSph[4]);
            DestroyImmediate(terSph.terrainData);
            DestroyImmediate(terSph.gameObject);
            DestroyImmediate(wzSph.gameObject);

            // 6g. Offset mesh.bounds.center (center = (0, 6, 0), extent = (1, 4, 0)) with spherical zone at y = 5:
            // distinguishes AABB center = part.Position (target.y = 2 -> downward wind) vs part.Position + bounds.center (target.y = 8 -> upward wind).
            var wzOff = MakeWindZone("T_SphOff", WindZoneMode.Spherical, new Vector3(47f, 5f, 46f), Quaternion.identity, 2.5f, 0.8f, 0f, 0f, radius: 12f);
            var terOff = MakeTerrain("T_OffTer", LayerTerrain, Vector3.zero, new Vector3(100f, 10f, 100f), m_PrefabOffset, 0.5f, new Vector3(0.5f, 0f, 0.5f), 1.0f, 1.0f);
            var pxOff = Capture(new Vector3(50f, 6f, 40f), new Vector3(50f, 6f, 50f), LayerTerrain);
            RecVec4("terrain.offsetBoundsCenter.wind", pxOff[0]);
            RecMat4("terrain.offsetBoundsCenter.bend", pxOff[1], pxOff[2], pxOff[3], pxOff[4]);
            DestroyImmediate(terOff.terrainData);
            DestroyImmediate(terOff.gameObject);
            DestroyImmediate(wzOff.gameObject);
        }

        // 7. Post-LoadScene clock control: separates Time.timeSinceLevelLoad from Time.time.
        {
            for (int f = 0; f < 15; f++) yield return null;
            SceneManager.LoadScene(0);
            yield return null;
            yield return null;
            foreach (var c in FindObjectsByType<Camera>(FindObjectsSortMode.None))
                if (c != m_Cam) c.enabled = false;
            RecFloat("time.postLoadTime", Time.time);
            RecFloat("time.postLoadSinceLevel", Time.timeSinceLevelLoad);

            var wzPost = MakeWindZone("PostLoadPulse", WindZoneMode.Directional, Vector3.zero, Quaternion.Euler(0f, 37f, 0f), 1.8f, 0.9f, 0.8f, 2.5f);
            var tPost = MakeStandaloneTree("S_PostLoad", LayerStandalone, Vector3.zero, Quaternion.identity, Vector3.one, true);
            RecVec4("standalone.postLoadScenePulse", Capture(new Vector3(0f, 0f, -5f), Vector3.zero, LayerStandalone)[0]);
            DestroyImmediate(tPost);

            var terPost = MakeTerrain("T_PostLoad", LayerTerrain, Vector3.zero, new Vector3(100f, 10f, 100f), m_Prefab, 0.8f, new Vector3(0.25f, 0f, 0.25f), 1f, 1f);
            var pxPost = Capture(new Vector3(25f, 2f, 15f), new Vector3(25f, 0f, 25f), LayerTerrain);
            RecVec4("terrain.postLoadSceneBend.wind", pxPost[0]);
            RecMat4("terrain.postLoadSceneBend.bend", pxPost[1], pxPost[2], pxPost[3], pxPost[4]);
            DestroyImmediate(terPost.terrainData);
            DestroyImmediate(terPost.gameObject);
            DestroyImmediate(wzPost.gameObject);
        }

        m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
        var outDir = Environment.GetEnvironmentVariable("TREE_WIND_OUT");
        if (!string.IsNullOrEmpty(outDir))
        {
            Directory.CreateDirectory(outDir);
            File.WriteAllText(Path.Combine(outDir, "values.jsonl"), m_Out.ToString());
        }

#if UNITY_EDITOR
        EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }
}

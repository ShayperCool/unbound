using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;

/// <summary>
/// Measures <see cref="Lightmapping.lightingDataAsset"/> setter and
/// <see cref="Lightmapping.SetLightingDataAssetForScene"/> live reload semantics in Edit mode.
/// </summary>
[InitializeOnLoad]
public static class LightingDataSetterRecord
{
    static readonly List<string> s_Lines = new List<string>();
    static readonly List<string> s_Events = new List<string>();

    static LightingDataSetterRecord()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable("LIGHTING_DATA_SETTER_OUT"))) return;
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable("LIGHTING_DATA_SETTER_AUTO"))) return;
        if (EditorApplication.isPlayingOrWillChangePlaymode) return;
        int updates = 0;
        EditorApplication.CallbackFunction wait = null;
        wait = () =>
        {
            if (++updates < 10) return;
            EditorApplication.update -= wait;
            Record();
        };
        EditorApplication.update += wait;
    }

    static void Write(string key, object value)
    {
        string text = value == null ? "null"
            : value is bool b ? (b ? "true" : "false")
            : Convert.ToString(value, CultureInfo.InvariantCulture);
        s_Lines.Add("{\"key\":\"" + key + "\",\"value\":\"" + text.Replace("\\", "\\\\").Replace("\"", "'") + "\"}");
    }

    static string FmtVec4(Vector4 v) =>
        string.Format(CultureInfo.InvariantCulture, "{0:F4},{1:F4},{2:F4},{3:F4}", v.x, v.y, v.z, v.w);

    static string FmtBaking(LightBakingOutput b) =>
        $"{b.isBaked}|{(int)b.lightmapBakeType}|{(int)b.mixedLightingMode}|{b.occlusionMaskChannel}|{b.probeOcclusionLightIndex}";

    static string TryEval(Func<string> f)
    {
        try { return f(); }
        catch (Exception e) { return "ERR:" + e.GetType().Name; }
    }

    static T FindInScene<T>(Scene scene, string goName) where T : Component
    {
        foreach (var root in scene.GetRootGameObjects())
            if (root.name == goName) return root.GetComponent<T>();
        return null;
    }

    static void SnapA(string tag, Scene sceneA)
    {
        var cubeA = FindInScene<MeshRenderer>(sceneA, "CubeA");
        var cubeAProbe = FindInScene<MeshRenderer>(sceneA, "CubeAProbe");
        var lightA = FindInScene<Light>(sceneA, "LightA");
        var reflA = FindInScene<ReflectionProbe>(sceneA, "ReflA");
        Write(tag + ".lda", Lightmapping.lightingDataAsset == null ? "null" : Lightmapping.lightingDataAsset.name);
        Write(tag + ".sceneA.lda", Lightmapping.GetLightingDataAssetForScene(sceneA) == null ? "null" : Lightmapping.GetLightingDataAssetForScene(sceneA).name);
        Write(tag + ".sceneA.dirty", sceneA.isDirty);
        Write(tag + ".lmCount", LightmapSettings.lightmaps.Length);
        Write(tag + ".lmMode", (int)LightmapSettings.lightmapsMode);
        Write(tag + ".lpCount", LightmapSettings.lightProbes == null ? -1 : LightmapSettings.lightProbes.count);
        var sharedA = LightProbes.GetSharedLightProbesForScene(sceneA);
        Write(tag + ".sharedA", sharedA == null ? -1 : sharedA.count);
        Write(tag + ".cubeA.idx", cubeA.lightmapIndex);
        Write(tag + ".cubeA.st", FmtVec4(cubeA.lightmapScaleOffset));
        Write(tag + ".cubeAProbe.idx", cubeAProbe.lightmapIndex);
        Write(tag + ".lightA.bake", FmtBaking(lightA.bakingOutput));
        Write(tag + ".reflA.hasTex", reflA.bakedTexture != null);
        Write(tag + ".ambientR", Math.Round(RenderSettings.ambientProbe[0, 0], 3));
        Write(tag + ".ambientB", Math.Round(RenderSettings.ambientProbe[2, 0], 3));
        Write(tag + ".events", string.Join(",", s_Events));
    }

    static void SnapMulti(string tag, Scene sceneA, Scene sceneB, bool includeProbes = true)
    {
        var cubeA = FindInScene<MeshRenderer>(sceneA, "CubeA");
        var cubeB = FindInScene<MeshRenderer>(sceneB, "CubeB");
        var lightA = FindInScene<Light>(sceneA, "LightA");
        var lightB = FindInScene<Light>(sceneB, "LightB");
        var reflA = FindInScene<ReflectionProbe>(sceneA, "ReflA");
        var reflB = FindInScene<ReflectionProbe>(sceneB, "ReflB");
        Write(tag + ".lmCount", LightmapSettings.lightmaps.Length);
        Write(tag + ".lmMode", (int)LightmapSettings.lightmapsMode);
        if (includeProbes)
        {
            Write(tag + ".lpCount", LightmapSettings.lightProbes == null ? -1 : LightmapSettings.lightProbes.count);
            var sharedA = LightProbes.GetSharedLightProbesForScene(sceneA);
            var sharedB = LightProbes.GetSharedLightProbesForScene(sceneB);
            Write(tag + ".sharedA", sharedA == null ? -1 : sharedA.count);
            Write(tag + ".sharedB", sharedB == null ? -1 : sharedB.count);
        }
        Write(tag + ".cubeA.idx", cubeA.lightmapIndex);
        Write(tag + ".cubeB.idx", cubeB.lightmapIndex);
        Write(tag + ".lightA.baked", lightA.bakingOutput.isBaked);
        Write(tag + ".lightB.bake", FmtBaking(lightB.bakingOutput));
        Write(tag + ".reflA.hasTex", reflA.bakedTexture != null);
        Write(tag + ".reflB.hasTex", reflB.bakedTexture != null);
        Write(tag + ".events", string.Join(",", s_Events));
    }

    public static void Record()
    {
        Action onUpdated = () => s_Events.Add("updated");
        Action onCleared = () => s_Events.Add("cleared");
        Action onAssetCleared = () => s_Events.Add("assetCleared");
        Action onProbesUpdated = () => s_Events.Add("lpUpdated");
        Action onNeedsRetet = () => s_Events.Add("needsRetet");
        Lightmapping.lightingDataUpdated += onUpdated;
        Lightmapping.lightingDataCleared += onCleared;
        Lightmapping.lightingDataAssetCleared += onAssetCleared;
        LightProbes.lightProbesUpdated += onProbesUpdated;
        LightProbes.needsRetetrahedralization += onNeedsRetet;
        try
        {
            EditorSettings.asyncShaderCompilation = false;
            var ldaA = AssetDatabase.LoadAssetAtPath<LightingDataAsset>("Assets/Scenes/SceneA/LightingData.asset");
            var ldaB = AssetDatabase.LoadAssetAtPath<LightingDataAsset>("Assets/Scenes/SceneB/LightingData.asset");
            Write("assets.loaded", (ldaA != null) + "," + (ldaB != null));

            // 0: Initial baked SceneA
            s_Events.Clear();
            var sceneA = EditorSceneManager.OpenScene("Assets/Scenes/SceneA.unity", OpenSceneMode.Single);
            SnapA("s0_init", sceneA);

            // 1: Assign null via Lightmapping.lightingDataAsset
            s_Events.Clear();
            Lightmapping.lightingDataAsset = null;
            SnapA("s1_setNull", sceneA);

            // 2: Re-assign ldaA via Lightmapping.lightingDataAsset
            s_Events.Clear();
            Lightmapping.lightingDataAsset = ldaA;
            SnapA("s2_restoreA", sceneA);

            // 3: Control - assign SceneB's LightingDataAsset onto SceneA
            s_Events.Clear();
            Lightmapping.lightingDataAsset = ldaB;
            SnapA("s3_swapToB", sceneA);

            // 4: Restore ldaA again
            s_Events.Clear();
            Lightmapping.lightingDataAsset = ldaA;
            SnapA("s4_restoreA2", sceneA);

            // 5: Multi-scene (A active, B additive)
            s_Events.Clear();
            var sceneB = EditorSceneManager.OpenScene("Assets/Scenes/SceneB.unity", OpenSceneMode.Additive);
            SnapMulti("s5_multiAB", sceneA, sceneB, includeProbes: false);

            // 6: Clear SceneA's LightingDataAsset while SceneB stays loaded
            s_Events.Clear();
            Lightmapping.SetLightingDataAssetForScene(sceneA, null);
            SnapMulti("s6_multiClearA", sceneA, sceneB);

            // 7: Restore SceneA's LightingDataAsset while SceneB is loaded
            s_Events.Clear();
            Lightmapping.SetLightingDataAssetForScene(sceneA, ldaA);
            SnapMulti("s7_multiRestoreA", sceneA, sceneB);

            // 8: Reverse load order (B single, A additive), then reassign B's LDA to trigger reload
            s_Events.Clear();
            sceneB = EditorSceneManager.OpenScene("Assets/Scenes/SceneB.unity", OpenSceneMode.Single);
            sceneA = EditorSceneManager.OpenScene("Assets/Scenes/SceneA.unity", OpenSceneMode.Additive);
            SnapMulti("s8_revBefore", sceneA, sceneB, includeProbes: false);
            s_Events.Clear();
            Lightmapping.SetLightingDataAssetForScene(sceneB, ldaB);
            SnapMulti("s8_revAfter", sceneA, sceneB);

            // 9: Built-in default LightingDataAsset assigned onto SceneA
            var empty = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
            var builtinLda = Lightmapping.GetLightingDataAssetForScene(empty);
            Write("s9_builtin.exists", builtinLda != null);
            sceneA = EditorSceneManager.OpenScene("Assets/Scenes/SceneA.unity", OpenSceneMode.Single);
            s_Events.Clear();
            Lightmapping.lightingDataAsset = builtinLda;
            SnapA("s9_builtin", sceneA);

            // 10: Invalid and unloaded scenes throw ArgumentException
            Write("s10_invalid", TryEval(() => { Lightmapping.SetLightingDataAssetForScene(default, ldaA); return "ok"; }));
            sceneA = EditorSceneManager.OpenScene("Assets/Scenes/SceneA.unity", OpenSceneMode.Single);
            var keep = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Additive);
            EditorSceneManager.CloseScene(sceneA, false);
            Write("s10_unloaded", TryEval(() => { Lightmapping.SetLightingDataAssetForScene(sceneA, ldaA); return "ok"; }));

            Write("complete", 1);
            var output = Environment.GetEnvironmentVariable("LIGHTING_DATA_SETTER_OUT");
            File.WriteAllLines(output + ".tmp", s_Lines);
            File.Move(output + ".tmp", output);
            EditorApplication.Exit(0);
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            EditorApplication.Exit(1);
        }
        finally
        {
            Lightmapping.lightingDataUpdated -= onUpdated;
            Lightmapping.lightingDataCleared -= onCleared;
            Lightmapping.lightingDataAssetCleared -= onAssetCleared;
            LightProbes.lightProbesUpdated -= onProbesUpdated;
            LightProbes.needsRetetrahedralization -= onNeedsRetet;
        }
    }
}

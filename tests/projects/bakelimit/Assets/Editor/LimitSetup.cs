using System;
using System.Collections.Generic;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

/// <summary>
/// Authoring (<c>bake_limit.py create</c>, the Editor with <c>-executeMethod LimitSetup.Create</c>
/// in a private copy): creates scenes exercising LightmapParameters Limit Lightmap Count
/// (<c>limitLightmapCount</c> / <c>maxLightmapCount</c>).
/// </summary>
public static class LimitSetup
{
    const string Folder = "Assets/Scenes";

    static LightingSettings Settings(string scene, float resolution, int maxSize, int padding)
    {
        var settings = new LightingSettings
        {
            name = scene,
            bakedGI = true,
            realtimeGI = false,
            lightmapper = LightingSettings.Lightmapper.ProgressiveCPU,
            lightmapResolution = resolution,
            lightmapMaxSize = maxSize,
            lightmapPadding = padding,
            directSampleCount = 1,
            indirectSampleCount = 1,
            environmentSampleCount = 8,
            maxBounces = 1,
            filteringMode = LightingSettings.FilterMode.None,
            lightmapCompression = LightmapCompression.None,
            directionalityMode = LightmapsMode.NonDirectional,
            ao = false,
            mixedBakeMode = MixedLightingMode.IndirectOnly,
            prioritizeView = false,
        };
        AssetDatabase.CreateAsset(settings, $"{Folder}/{scene}.lighting");
        return settings;
    }

    static Scene NewScene(string name, float resolution, int maxSize, int padding, Action<LightingSettings> extra = null)
    {
        var scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        var settings = Settings(name, resolution, maxSize, padding);
        extra?.Invoke(settings);
        Lightmapping.lightingSettings = settings;
        Lightmapping.bakeOnSceneLoad = Lightmapping.BakeOnSceneLoadMode.Never;
        return scene;
    }

    static void Save(Scene scene, string name) =>
        EditorSceneManager.SaveScene(scene, $"{Folder}/{name}.unity");

    static GameObject Cube(string name, Vector3 position, float scale = 1f)
    {
        var go = GameObject.CreatePrimitive(PrimitiveType.Cube);
        go.name = name;
        go.transform.localPosition = position;
        go.transform.localScale = Vector3.one * scale;
        GameObjectUtility.SetStaticEditorFlags(go, StaticEditorFlags.ContributeGI);
        return go;
    }

    static void SetParameters(GameObject go, LightmapParameters parameters)
    {
        var so = new SerializedObject(go.GetComponent<MeshRenderer>());
        so.FindProperty("m_LightmapParameters").objectReferenceValue = parameters;
        so.ApplyModifiedPropertiesWithoutUndo();
    }

    static LightmapParameters LimitParams(string name, int maxCount)
    {
        var p = new LightmapParameters
        {
            name = name,
            limitLightmapCount = true,
            maxLightmapCount = maxCount,
        };
        AssetDatabase.CreateAsset(p, $"{Folder}/{name}.giparams");
        return p;
    }

    static void GridOfCubes(int count, LightmapParameters parameters, string prefix = "Cube", int startX = 0, ReceiveGI receiveGI = ReceiveGI.Lightmaps)
    {
        for (int i = 0; i < count; i++)
        {
            var go = Cube(prefix + i.ToString("000"), new Vector3((startX + (i % 8)) * 3f, 0.5f, (i / 8) * 3f), 1f + (i % 4) * 0.25f);
            go.GetComponent<MeshRenderer>().receiveGI = receiveGI;
            if (parameters != null) SetParameters(go, parameters);
        }
    }

    static void LimitOne()
    {
        var scene = NewScene("LimitOne", 20f, 128, 2);
        var p = LimitParams("LimitOneParams", 1);
        GridOfCubes(16, p);
        Save(scene, "LimitOne");
    }

    static void LimitTwo()
    {
        var scene = NewScene("LimitTwo", 20f, 128, 2);
        var p = LimitParams("LimitTwoParams", 2);
        GridOfCubes(16, p);
        Save(scene, "LimitTwo");
    }

    /// <summary>Control where maxLightmapCount exceeds the natural atlas count: no downscaling.</summary>
    static void LimitExact()
    {
        var scene = NewScene("LimitExact", 20f, 128, 2);
        var p = LimitParams("LimitExactParams", 10);
        GridOfCubes(16, p);
        Save(scene, "LimitExact");
    }

    static void LimitFixed()
    {
        var scene = NewScene("LimitFixed", 20f, 128, 2, settings =>
        {
            var so = new SerializedObject(settings);
            so.FindProperty("m_LightmapSizeFixed").boolValue = true;
            so.ApplyModifiedPropertiesWithoutUndo();
        });
        var p = LimitParams("LimitFixedParams", 2);
        GridOfCubes(12, p);
        Save(scene, "LimitFixed");
    }

    static void LimitMixed()
    {
        var scene = NewScene("LimitMixed", 20f, 128, 2);
        var p1 = LimitParams("LimitMixedOne", 1);
        var p2 = LimitParams("LimitMixedTwo", 2);
        GridOfCubes(8, null, "Unlim", 0);
        GridOfCubes(10, p1, "One", 10);
        GridOfCubes(10, p2, "Two", 20);
        Save(scene, "LimitMixed");
    }

    /// <summary>Overflow control: 40 cubes with padding 6 in 32x32 cannot fit in 1 atlas even
    /// after downscaling; falls back to unscaled packing without failing.</summary>
    static void LimitOverflow()
    {
        var scene = NewScene("LimitOverflow", 10f, 32, 6);
        var p = LimitParams("LimitOverflowParams", 1);
        for (int i = 0; i < 40; i++)
        {
            var go = Cube("Over" + i.ToString("000"), new Vector3((i % 10) * 2f, 0.5f, (i / 10) * 2f), 1f);
            SetParameters(go, p);
        }
        Save(scene, "LimitOverflow");
    }

    static void LimitProbeLit()
    {
        var scene = NewScene("LimitProbeLit", 20f, 128, 2);
        var p = LimitParams("LimitProbeLitParams", 1);
        GridOfCubes(6, p, "Lit", 0, ReceiveGI.Lightmaps);
        GridOfCubes(12, p, "Probe", 10, ReceiveGI.LightProbes);
        Save(scene, "LimitProbeLit");
    }

    public static void Create()
    {
        try
        {
            if (!AssetDatabase.IsValidFolder(Folder)) AssetDatabase.CreateFolder("Assets", "Scenes");
            LimitOne();
            LimitTwo();
            LimitExact();
            LimitFixed();
            LimitMixed();
            LimitOverflow();
            LimitProbeLit();
            AssetDatabase.SaveAssets();
            EditorApplication.Exit(0);
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            EditorApplication.Exit(1);
        }
    }
}

using System;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;

/// <summary>
/// Authoring (<c>run.py create</c>): creates and bakes <c>SceneA</c> (CombinedDirectional, 8 light
/// probes, baked light) and <c>SceneB</c> (NonDirectional, Shadowmask, 4 light probes, mixed light)
/// so their committed <c>LightingData.asset</c> and textures can be swapped live by
/// <see cref="LightingDataSetterRecord"/>.
/// </summary>
public static class LightingDataSetterSetup
{
    const string Folder = "Assets/Scenes";

    static LightingSettings MakeSettings(string name, LightmapsMode dirMode, MixedLightingMode mixedMode)
    {
        var settings = new LightingSettings
        {
            name = name,
            bakedGI = true,
            realtimeGI = false,
            lightmapper = LightingSettings.Lightmapper.ProgressiveCPU,
            lightmapResolution = 4f,
            lightmapMaxSize = 32,
            lightmapPadding = 2,
            directSampleCount = 1,
            indirectSampleCount = 1,
            environmentSampleCount = 8,
            maxBounces = 1,
            filteringMode = LightingSettings.FilterMode.None,
            lightmapCompression = LightmapCompression.None,
            directionalityMode = dirMode,
            ao = false,
            mixedBakeMode = mixedMode,
            prioritizeView = false,
        };
        AssetDatabase.CreateAsset(settings, $"{Folder}/{name}.lighting");
        return settings;
    }

    static GameObject StaticCube(string name, Vector3 pos, ReceiveGI receiveGI)
    {
        var go = GameObject.CreatePrimitive(PrimitiveType.Cube);
        go.name = name;
        go.transform.position = pos;
        GameObjectUtility.SetStaticEditorFlags(go, StaticEditorFlags.ContributeGI);
        go.GetComponent<MeshRenderer>().receiveGI = receiveGI;
        return go;
    }

    static void BakeAndSave(Scene scene, string name)
    {
        EditorSceneManager.SaveScene(scene, $"{Folder}/{name}.unity");
        bool baked = false;
        for (int attempt = 0; attempt < 5 && !(baked && LightmapSettings.lightmaps.Length > 0); attempt++)
            baked = Lightmapping.Bake();
        if (!baked || LightmapSettings.lightmaps.Length == 0)
            throw new InvalidOperationException($"Failed to bake {name}");
        EditorSceneManager.SaveScene(scene, $"{Folder}/{name}.unity");
    }

    static void MakeSceneA()
    {
        var scene = EditorSceneManager.NewScene(NewSceneSetup.DefaultGameObjects, NewSceneMode.Single);
        var defaultLight = GameObject.Find("Directional Light");
        if (defaultLight != null) UnityEngine.Object.DestroyImmediate(defaultLight);
        Lightmapping.lightingSettings = MakeSettings("SceneA", LightmapsMode.CombinedDirectional, MixedLightingMode.IndirectOnly);
        Lightmapping.bakeOnSceneLoad = Lightmapping.BakeOnSceneLoadMode.Never;
        RenderSettings.ambientMode = AmbientMode.Skybox;

        StaticCube("CubeA", new Vector3(0f, 0.5f, 0f), ReceiveGI.Lightmaps);
        StaticCube("CubeAProbe", new Vector3(3f, 0.5f, 0f), ReceiveGI.LightProbes);

        var lightGo = new GameObject("LightA");
        lightGo.transform.eulerAngles = new Vector3(50f, -30f, 0f);
        var light = lightGo.AddComponent<Light>();
        light.type = LightType.Directional;
        light.lightmapBakeType = LightmapBakeType.Baked;
        light.color = new Color(1f, 0.4f, 0.2f, 1f);
        light.intensity = 2f;

        var probeGo = new GameObject("ProbesA");
        probeGo.AddComponent<LightProbeGroup>();

        var reflGo = new GameObject("ReflA");
        reflGo.transform.position = new Vector3(0f, 2f, 0f);
        var refl = reflGo.AddComponent<ReflectionProbe>();
        refl.mode = ReflectionProbeMode.Baked;
        refl.resolution = 16;

        BakeAndSave(scene, "SceneA");
    }

    static void MakeSceneB()
    {
        var scene = EditorSceneManager.NewScene(NewSceneSetup.DefaultGameObjects, NewSceneMode.Single);
        var defaultLight = GameObject.Find("Directional Light");
        if (defaultLight != null) UnityEngine.Object.DestroyImmediate(defaultLight);
        Lightmapping.lightingSettings = MakeSettings("SceneB", LightmapsMode.NonDirectional, MixedLightingMode.Shadowmask);
        Lightmapping.bakeOnSceneLoad = Lightmapping.BakeOnSceneLoadMode.Never;
        RenderSettings.ambientMode = AmbientMode.Skybox;
        RenderSettings.ambientIntensity = 0.25f;

        StaticCube("CubeB", new Vector3(6f, 0.5f, 0f), ReceiveGI.Lightmaps);

        var lightGo = new GameObject("LightB");
        lightGo.transform.eulerAngles = new Vector3(10f, 45f, 0f);
        var light = lightGo.AddComponent<Light>();
        light.type = LightType.Directional;
        light.lightmapBakeType = LightmapBakeType.Mixed;
        light.shadows = LightShadows.Hard;
        light.color = new Color(0.2f, 0.5f, 1f, 1f);
        light.intensity = 0.5f;
        RenderSettings.sun = light;

        var probeGo = new GameObject("ProbesB");
        var lpg = probeGo.AddComponent<LightProbeGroup>();
        lpg.probePositions = new[]
        {
            new Vector3(0f, 0f, 0f),
            new Vector3(4f, 0f, 0f),
            new Vector3(0f, 4f, 0f),
            new Vector3(0f, 0f, 4f),
        };

        var reflGo = new GameObject("ReflB");
        reflGo.transform.position = new Vector3(6f, 2f, 0f);
        var refl = reflGo.AddComponent<ReflectionProbe>();
        refl.mode = ReflectionProbeMode.Baked;
        refl.resolution = 16;

        BakeAndSave(scene, "SceneB");
    }

    public static void Create()
    {
        try
        {
            EditorSettings.asyncShaderCompilation = false;
            if (!AssetDatabase.IsValidFolder(Folder)) AssetDatabase.CreateFolder("Assets", "Scenes");
            MakeSceneA();
            MakeSceneB();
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

using System;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering;

/// <summary>Authors and bakes the apvmodes probe scene (see README.md):
/// two adjacent chambers separated by a thin rendering-layer divider, roofed on the left (for
/// sky occlusion contrast), with two baked lighting scenarios ("Default" and "Cool"), sky
/// occlusion + sky shading direction, rendering layers (RoomA = bit 0, RoomB = bit 1), and
/// both L1 and L2 SH bands.</summary>
public static class ApvModesSetup
{
    public const string Folder = "Assets/Scenes";
    public const string Scene = Folder + "/Modes.unity";
    public const string BakingSetPath = Folder + "/Modes Baking Set.asset";

    static Material Mat(string name, Color color)
    {
        var material = new Material(Shader.Find("Universal Render Pipeline/Lit")) { name = name };
        material.SetColor("_BaseColor", color);
        material.SetFloat("_Smoothness", 0f);
        AssetDatabase.CreateAsset(material, $"Assets/Materials/{name}.mat");
        return material;
    }

    static void Block(string name, Vector3 position, Vector3 scale, Material material, uint renderingLayerMask)
    {
        var go = GameObject.CreatePrimitive(PrimitiveType.Cube);
        go.name = name;
        go.transform.position = position;
        go.transform.localScale = scale;
        UnityEngine.Object.DestroyImmediate(go.GetComponent<Collider>());
        var renderer = go.GetComponent<MeshRenderer>();
        renderer.sharedMaterial = material;
        renderer.renderingLayerMask = renderingLayerMask;
        GameObjectUtility.SetStaticEditorFlags(go, StaticEditorFlags.ContributeGI);
        renderer.receiveGI = ReceiveGI.LightProbes;
    }

    static Light PointLight(string name, Vector3 position, Color color, float intensity, float range)
    {
        var go = new GameObject(name);
        go.transform.position = position;
        var light = go.AddComponent<Light>();
        light.type = LightType.Point;
        light.lightmapBakeType = LightmapBakeType.Baked;
        light.color = color;
        light.intensity = intensity;
        light.range = range;
        light.shadows = LightShadows.Hard;
        return light;
    }

    public static void Create()
    {
        try
        {
            AssetDatabase.CreateFolder("Assets", "Scenes");
            AssetDatabase.CreateFolder("Assets", "Materials");
            var scene = EditorSceneManager.NewScene(NewSceneSetup.DefaultGameObjects, NewSceneMode.Single);
            var settings = new LightingSettings
            {
                name = "Modes",
                lightmapper = LightingSettings.Lightmapper.ProgressiveGPU,
                bakedGI = true,
                realtimeGI = false,
                lightmapResolution = 4f,
                lightmapMaxSize = 256,
                directionalityMode = LightmapsMode.NonDirectional,
                lightmapCompression = LightmapCompression.None,
                mixedBakeMode = MixedLightingMode.IndirectOnly,
            };
            AssetDatabase.CreateAsset(settings, $"{Folder}/Modes.lighting");
            Lightmapping.lightingSettings = settings;

            foreach (var light in UnityEngine.Object.FindObjectsByType<Light>(FindObjectsSortMode.None))
            {
                light.name = "Sun";
                light.lightmapBakeType = LightmapBakeType.Baked;
                light.color = new Color(1.0f, 0.8f, 0.55f, 1f);
                light.intensity = 2.0f;
                light.bounceIntensity = 1.25f;
                light.shadows = LightShadows.Hard;
                light.transform.rotation = Quaternion.Euler(45f, 30f, 0f);
            }

            PointLight("LeftLight", new Vector3(-2.0f, 1.8f, 0.5f), new Color(1.0f, 0.25f, 0.1f, 1f), 6.0f, 6.0f);
            PointLight("RightLight", new Vector3(2.0f, 1.8f, 0.5f), new Color(0.15f, 0.5f, 1.0f, 1f), 5.0f, 6.0f);

            var grey = Mat("Grey", new Color(0.6f, 0.6f, 0.6f, 1f));
            var white = Mat("White", new Color(0.9f, 0.9f, 0.9f, 1f));
            var red = Mat("Red", new Color(0.85f, 0.1f, 0.1f, 1f));
            var green = Mat("Green", new Color(0.1f, 0.75f, 0.15f, 1f));
            var divLeft = Mat("DividerLeft", new Color(0.8f, 0.25f, 0.15f, 1f));
            var divRight = Mat("DividerRight", new Color(0.15f, 0.35f, 0.85f, 1f));

            const uint layerA = 1u << 0;
            const uint layerB = 1u << 1;

            // Left chamber (RoomA, layer bit 0): roofed (low sky visibility, open toward -Z).
            Block("FloorLeft", new Vector3(-2.0f, -0.1f, 0f), new Vector3(4.0f, 0.2f, 8.0f), grey, layerA);
            Block("RedWall", new Vector3(-4.1f, 1.5f, 0f), new Vector3(0.2f, 3.0f, 8.0f), red, layerA);
            Block("BackWallLeft", new Vector3(-2.0f, 1.5f, 4.1f), new Vector3(4.0f, 3.0f, 0.2f), white, layerA);
            Block("RoofLeft", new Vector3(-2.0f, 3.1f, 0f), new Vector3(4.2f, 0.2f, 8.0f), grey, layerA);
            Block("DividerLeft", new Vector3(-0.08f, 1.5f, 0f), new Vector3(0.12f, 3.0f, 7.6f), divLeft, layerA);

            // Right chamber (RoomB, layer bit 1): open to the sky.
            Block("FloorRight", new Vector3(2.0f, -0.1f, 0f), new Vector3(4.0f, 0.2f, 8.0f), grey, layerB);
            Block("GreenWall", new Vector3(4.1f, 1.5f, 0f), new Vector3(0.2f, 3.0f, 8.0f), green, layerB);
            Block("BackWallRight", new Vector3(2.0f, 1.5f, 4.1f), new Vector3(4.0f, 3.0f, 0.2f), white, layerB);
            Block("DividerRight", new Vector3(0.08f, 1.5f, 0f), new Vector3(0.12f, 3.0f, 7.6f), divRight, layerB);

            var volume = new GameObject("Probe Volume").AddComponent<ProbeVolume>();
            volume.mode = ProbeVolume.Mode.Global;
            EditorSceneManager.SaveScene(scene, Scene);

            var bakingSet = ScriptableObject.CreateInstance<ProbeVolumeBakingSet>();
            bakingSet.name = "Modes Baking Set";
            bakingSet.skyOcclusion = true;
            bakingSet.skyOcclusionShadingDirection = true;
            bakingSet.skyOcclusionBakingSamples = 256;
            bakingSet.skyOcclusionBakingBounces = 2;
            AssetDatabase.CreateAsset(bakingSet, BakingSetPath);
            bakingSet.TryAddScene(AssetDatabase.AssetPathToGUID(Scene));
            bakingSet.TryAddScenario("Default");
            bakingSet.TryAddScenario("Cool");

            var so = new SerializedObject(bakingSet);
            so.FindProperty("useRenderingLayers").boolValue = true;
            var masks = so.FindProperty("renderingLayerMasks");
            masks.arraySize = 2;
            masks.GetArrayElementAtIndex(0).FindPropertyRelative("mask").intValue = (int)layerA;
            masks.GetArrayElementAtIndex(0).FindPropertyRelative("name").stringValue = "RoomA";
            masks.GetArrayElementAtIndex(1).FindPropertyRelative("mask").intValue = (int)layerB;
            masks.GetArrayElementAtIndex(1).FindPropertyRelative("name").stringValue = "RoomB";
            so.ApplyModifiedPropertiesWithoutUndo();

            EditorUtility.SetDirty(bakingSet);
            EditorBuildSettings.scenes = new[] { new EditorBuildSettingsScene(Scene, true) };
            AssetDatabase.SaveAssets();
            EditorApplication.Exit(0);
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            EditorApplication.Exit(1);
        }
    }

    static void ConfigureScenarioLights(bool cool)
    {
        foreach (var light in UnityEngine.Object.FindObjectsByType<Light>(FindObjectsSortMode.None))
        {
            if (light.name == "Sun")
            {
                light.color = cool ? new Color(0.2f, 0.45f, 1.0f, 1f) : new Color(1.0f, 0.8f, 0.55f, 1f);
                light.intensity = cool ? 1.8f : 2.0f;
                light.transform.rotation = cool ? Quaternion.Euler(35f, -135f, 0f) : Quaternion.Euler(45f, 30f, 0f);
            }
            else if (light.name == "LeftLight")
            {
                light.color = cool ? new Color(0.1f, 0.9f, 0.8f, 1f) : new Color(1.0f, 0.25f, 0.1f, 1f);
                light.intensity = cool ? 5.0f : 6.0f;
            }
            else if (light.name == "RightLight")
            {
                light.color = cool ? new Color(1.0f, 0.2f, 0.9f, 1f) : new Color(0.15f, 0.5f, 1.0f, 1f);
                light.intensity = cool ? 6.0f : 5.0f;
            }
        }
    }

    static void RenderWarmupFrame()
    {
        if (Camera.main == null) return;
        var rt = new RenderTexture(16, 16, 16);
        Camera.main.targetTexture = rt;
        Camera.main.Render();
        Camera.main.targetTexture = null;
        rt.Release();
        UnityEngine.Object.DestroyImmediate(rt);
    }

    static bool BakeWithRetry(string scenario)
    {
        for (int attempt = 0; attempt < 3; attempt++)
        {
            if (Lightmapping.Bake())
                return true;
            Debug.LogWarning($"apvmodes probe: Lightmapping.Bake attempt {attempt + 1} failed for {scenario}");
        }
        Debug.LogError($"apvmodes probe: Lightmapping.Bake failed for {scenario}");
        return false;
    }

    static int s_Phase;
    static int s_Updates;
    const int SettleUpdates = 30;

    public static void Bake()
    {
        try
        {
            EditorSceneManager.OpenScene(Scene);
            // First render initializes URP and ProbeReferenceVolume. SetActiveBakingSet initializes
            // the pools; also verify SkyPrecomputedDirections is allocated before baking sky
            // occlusion shading directions.
            RenderWarmupFrame();
            var bakingSet = AssetDatabase.LoadAssetAtPath<ProbeVolumeBakingSet>(BakingSetPath);
            ProbeReferenceVolume.instance.SetActiveBakingSet(bakingSet);
            ProbeReferenceVolume.instance.PerformPendingOperations();
            RenderWarmupFrame();
            if (ProbeReferenceVolume.instance.GetRuntimeResources().SkyPrecomputedDirections == null)
            {
                Debug.LogWarning("apvmodes probe: SkyPrecomputedDirections null before first bake; forcing baking set");
                ProbeReferenceVolume.instance.SetActiveBakingSet(null);
                ProbeReferenceVolume.instance.SetActiveBakingSet(bakingSet);
                ProbeReferenceVolume.instance.PerformPendingOperations();
                RenderWarmupFrame();
            }
            ConfigureScenarioLights(cool: false);
            ProbeReferenceVolume.instance.lightingScenario = "Default";
            if (!BakeWithRetry("Default"))
            {
                EditorApplication.Exit(1);
                return;
            }
            s_Phase = 0;
            s_Updates = 0;
            EditorApplication.update += StepAfterBake;
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            EditorApplication.Exit(1);
        }
    }

    static void StepAfterBake()
    {
        if (++s_Updates < SettleUpdates) return;
        EditorApplication.update -= StepAfterBake;
        try
        {
            AssetDatabase.SaveAssets();
            EditorSceneManager.SaveOpenScenes();
            if (s_Phase == 0)
            {
                RenderWarmupFrame();
                ConfigureScenarioLights(cool: true);
                ProbeReferenceVolume.instance.lightingScenario = "Cool";
                if (!BakeWithRetry("Cool"))
                {
                    EditorApplication.Exit(1);
                    return;
                }
                s_Phase = 1;
                s_Updates = 0;
                EditorApplication.update += StepAfterBake;
                return;
            }

            // Restore Default as the active scenario and scene lighting, then verify cell references.
            ConfigureScenarioLights(cool: false);
            ProbeReferenceVolume.instance.lightingScenario = "Default";
            AssetDatabase.SaveAssets();
            EditorSceneManager.SaveOpenScenes();

            var set = System.IO.File.ReadAllText(BakingSetPath);
            // 7 cell files: shared, bricks, support, plus Default (L1 + L2) and Cool (L1 + L2).
            int guidCount = System.Text.RegularExpressions.Regex.Matches(set, "m_AssetGUID: [0-9a-f]{32}").Count;
            if (guidCount != 7)
            {
                Debug.LogError($"apvmodes probe: expected 7 cell file GUIDs in baking set, got {guidCount}");
                EditorApplication.Exit(1);
                return;
            }
            if (!set.Contains("bakedSkyOcclusionValue: 1") || !set.Contains("bakedSkyShadingDirectionValue: 1") || !set.Contains("bakedMaskCount: 4"))
            {
                Debug.LogError("apvmodes probe: baking set missing baked sky occlusion, sky shading direction, or rendering layers");
                EditorApplication.Exit(1);
                return;
            }
            EditorApplication.Exit(0);
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            EditorApplication.Exit(1);
        }
    }
}

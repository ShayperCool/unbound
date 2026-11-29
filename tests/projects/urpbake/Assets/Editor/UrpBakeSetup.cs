using System;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering;

/// <summary>Creates the URP baked GI probe scenes (batch mode, `urp_bake.py create`):
/// UrpPoint, UrpSpot, UrpArea, UrpDirectional, UrpShadowmask, UrpSubtractive,
/// UrpCompressed, UrpEnvOnly, UrpSoft.</summary>
public static class UrpBakeSetup
{
    const string Folder = "Assets/Scenes";

    static GameObject Prim(PrimitiveType type, string name, Vector3 position, Vector3 euler, Vector3 scale)
    {
        var go = GameObject.CreatePrimitive(type);
        go.name = name;
        go.transform.position = position;
        go.transform.eulerAngles = euler;
        go.transform.localScale = scale;
        GameObjectUtility.SetStaticEditorFlags(go, StaticEditorFlags.ContributeGI);
        return go;
    }

    static Light AddLight(string name, LightType type, LightmapBakeType mode, Vector3 pos, Vector3 euler,
        Color color, float intensity, float bounceIntensity, float range = 10f,
        LightShadows shadows = LightShadows.Hard)
    {
        var go = new GameObject(name);
        go.transform.position = pos;
        go.transform.eulerAngles = euler;
        var light = go.AddComponent<Light>();
        light.type = type;
        light.lightmapBakeType = mode;
        light.color = color;
        light.intensity = intensity;
        light.bounceIntensity = bounceIntensity;
        light.range = range;
        light.shadows = shadows;
        return light;
    }

    static void AddProbeGroup(params Vector3[] extra)
    {
        var go = new GameObject("Probes");
        var group = go.AddComponent<LightProbeGroup>();
        var list = new System.Collections.Generic.List<Vector3>
        {
            new Vector3(-1.5f, 0.8f, -1.5f),
            new Vector3( 1.5f, 0.8f, -1.5f),
            new Vector3(-1.5f, 0.8f,  1.5f),
            new Vector3( 1.5f, 0.8f,  1.5f),
            new Vector3( 0.0f, 2.0f,  0.0f),
            new Vector3( 0.0f, 0.4f, -0.5f),
        };
        if (extra != null) list.AddRange(extra);
        group.probePositions = list.ToArray();
    }

    static LightingSettings MakeSettings(string name, bool bakedGI = true,
        LightmapsMode directionality = LightmapsMode.NonDirectional,
        MixedLightingMode mixedMode = MixedLightingMode.IndirectOnly,
        LightmapCompression compression = LightmapCompression.None,
        int directSamples = 16, int indirectSamples = 16, int maxBounces = 2)
    {
        var settings = new LightingSettings
        {
            name = name,
            lightmapper = LightingSettings.Lightmapper.ProgressiveCPU,
            bakedGI = bakedGI,
            realtimeGI = false,
            lightmapResolution = 4f,
            lightmapMaxSize = 128,
            lightmapPadding = 2,
            directSampleCount = directSamples,
            indirectSampleCount = indirectSamples,
            environmentSampleCount = 16,
            maxBounces = maxBounces,
            minBounces = 2,
            directionalityMode = directionality,
            lightmapCompression = compression,
            filteringMode = LightingSettings.FilterMode.None,
            mixedBakeMode = mixedMode,
        };
        AssetDatabase.CreateAsset(settings, $"{Folder}/{name}.lighting");
        return settings;
    }

    static void BuildBaseScene(string name, bool keepSky, LightingSettings settings, Action populate)
    {
        var scene = EditorSceneManager.NewScene(NewSceneSetup.DefaultGameObjects, NewSceneMode.Single);
        // Remove the default directional light so each scene defines its own lights.
        foreach (var l in UnityEngine.Object.FindObjectsByType<Light>(FindObjectsSortMode.None))
            UnityEngine.Object.DestroyImmediate(l.gameObject);
        if (!keepSky)
        {
            RenderSettings.skybox = null;
            RenderSettings.ambientMode = AmbientMode.Flat;
            RenderSettings.ambientLight = Color.black;
        }
        Lightmapping.lightingSettings = settings;
        Prim(PrimitiveType.Plane, "Ground", Vector3.zero, Vector3.zero, Vector3.one);
        Prim(PrimitiveType.Cube, "Box", new Vector3(-1.2f, 0.6f, 0.5f), new Vector3(0f, 25f, 0f), new Vector3(1.0f, 1.2f, 1.0f));
        Prim(PrimitiveType.Sphere, "Ball", new Vector3(1.3f, 0.6f, -0.6f), Vector3.zero, new Vector3(1.2f, 1.2f, 1.2f));
        populate();
        EditorSceneManager.SaveScene(scene, $"{Folder}/{name}.unity");
    }

    public static void Create()
    {
        try
        {
            // 1. UrpPoint: Baked Point light with URP InverseSquared falloff + LightProbeGroup
            // (including a near-light probe at d=0.005m, u < 1/1024, measuring the k=0 LUT clamp).
            BuildBaseScene("UrpPoint", false, MakeSettings("UrpPoint"), () =>
            {
                AddLight("Point", LightType.Point, LightmapBakeType.Baked,
                    new Vector3(0.2f, 2.2f, 0.1f), Vector3.zero,
                    new Color(1.0f, 0.85f, 0.6f), 6.0f, 1.5f, range: 5.5f);
                AddProbeGroup(new Vector3(0.2f, 2.205f, 0.1f));
            });

            // 2. UrpSpot: Baked Spot light with URP InverseSquared + AnalyticAndInnerAngle + LightProbeGroup.
            BuildBaseScene("UrpSpot", false, MakeSettings("UrpSpot"), () =>
            {
                var spot = AddLight("Spot", LightType.Spot, LightmapBakeType.Baked,
                    new Vector3(0.0f, 3.2f, -0.5f), new Vector3(78f, 15f, 0f),
                    new Color(0.75f, 0.9f, 1.0f), 10.0f, 1.5f, range: 7.0f);
                spot.spotAngle = 64f;
                spot.innerSpotAngle = 24f;
                AddProbeGroup();
            });

            // 3. UrpArea: Baked Rectangle + Disc area lights through URP RequestLightsDelegate + LightProbeGroup.
            BuildBaseScene("UrpArea", false, MakeSettings("UrpArea", directSamples: 32), () =>
            {
                var rect = AddLight("Rect", LightType.Rectangle, LightmapBakeType.Baked,
                    new Vector3(-1.5f, 2.6f, -0.2f), new Vector3(90f, 0f, 0f),
                    new Color(1.0f, 0.7f, 0.5f), 4.0f, 1.2f, range: 8.0f);
                rect.areaSize = new Vector2(1.5f, 0.75f);
                var disc = AddLight("Disc", LightType.Disc, LightmapBakeType.Baked,
                    new Vector3(1.6f, 2.4f, 0.3f), new Vector3(90f, 0f, 0f),
                    new Color(0.5f, 0.8f, 1.0f), 5.0f, 1.2f, range: 8.0f);
                disc.areaSize = new Vector2(0.6f, 0.6f);
                AddProbeGroup();
            });

            // 4. UrpDirectional: CombinedDirectional + Baked Indirect + Directional/Point/Spot + LightProbeGroup.
            BuildBaseScene("UrpDirectional", false, MakeSettings("UrpDirectional",
                directionality: LightmapsMode.CombinedDirectional), () =>
            {
                AddLight("Sun", LightType.Directional, LightmapBakeType.Baked,
                    Vector3.zero, new Vector3(45f, 30f, 0f),
                    new Color(1.0f, 0.95f, 0.85f), 1.4f, 1.25f);
                AddLight("Point", LightType.Point, LightmapBakeType.Baked,
                    new Vector3(0.4f, 2.0f, 0.8f), Vector3.zero,
                    new Color(0.6f, 0.8f, 1.0f), 4.0f, 1.0f, range: 5.0f);
                var spot = AddLight("Spot", LightType.Spot, LightmapBakeType.Baked,
                    new Vector3(-1.8f, 2.8f, -1.2f), new Vector3(60f, 40f, 0f),
                    new Color(1.0f, 0.6f, 0.4f), 8.0f, 1.0f, range: 7.0f);
                spot.spotAngle = 55f;
                spot.innerSpotAngle = 20f;
                AddProbeGroup();
            });

            // 5. UrpShadowmask: CombinedDirectional + Shadowmask + 4 Mixed lights (Sun/Point/Spot/Point2)
            // + Baked Point + LightProbeGroup (including an out-of-range probe at (15, 0.8, 15)).
            BuildBaseScene("UrpShadowmask", false, MakeSettings("UrpShadowmask",
                directionality: LightmapsMode.CombinedDirectional,
                mixedMode: MixedLightingMode.Shadowmask), () =>
            {
                AddLight("MixedSun", LightType.Directional, LightmapBakeType.Mixed,
                    Vector3.zero, new Vector3(50f, -35f, 0f),
                    new Color(1.0f, 0.92f, 0.8f), 1.3f, 1.2f);
                AddLight("MixedPoint", LightType.Point, LightmapBakeType.Mixed,
                    new Vector3(0.5f, 2.2f, 0.5f), Vector3.zero,
                    new Color(0.5f, 0.9f, 0.7f), 5.0f, 1.0f, range: 6.0f);
                var spot = AddLight("MixedSpot", LightType.Spot, LightmapBakeType.Mixed,
                    new Vector3(-1.5f, 2.8f, -1.5f), new Vector3(65f, 45f, 0f),
                    new Color(0.8f, 0.6f, 1.0f), 8.0f, 1.0f, range: 7.5f);
                spot.spotAngle = 60f;
                spot.innerSpotAngle = 25f;
                AddLight("MixedPoint2", LightType.Point, LightmapBakeType.Mixed,
                    new Vector3(1.6f, 2.0f, -1.6f), Vector3.zero,
                    new Color(0.9f, 0.7f, 0.4f), 4.5f, 1.0f, range: 5.5f);
                AddLight("BakedPoint", LightType.Point, LightmapBakeType.Baked,
                    new Vector3(2.2f, 1.8f, 1.5f), Vector3.zero,
                    new Color(1.0f, 0.6f, 0.3f), 4.0f, 1.0f, range: 5.0f);
                AddProbeGroup(new Vector3(15.0f, 0.8f, 15.0f));
            });

            // 6. UrpSubtractive: NonDirectional + Subtractive + Mixed Sun/Point + Baked Spot + LightProbeGroup.
            BuildBaseScene("UrpSubtractive", false, MakeSettings("UrpSubtractive",
                directionality: LightmapsMode.NonDirectional,
                mixedMode: MixedLightingMode.Subtractive), () =>
            {
                AddLight("MixedSun", LightType.Directional, LightmapBakeType.Mixed,
                    Vector3.zero, new Vector3(48f, 25f, 0f),
                    new Color(1.0f, 0.9f, 0.75f), 1.2f, 1.25f);
                AddLight("MixedPoint", LightType.Point, LightmapBakeType.Mixed,
                    new Vector3(-0.3f, 2.0f, -0.3f), Vector3.zero,
                    new Color(0.6f, 0.85f, 1.0f), 5.0f, 1.0f, range: 6.0f);
                var spot = AddLight("BakedSpot", LightType.Spot, LightmapBakeType.Baked,
                    new Vector3(1.8f, 2.8f, 1.4f), new Vector3(65f, -135f, 0f),
                    new Color(1.0f, 0.7f, 0.4f), 8.0f, 1.0f, range: 7.0f);
                spot.spotAngle = 55f;
                spot.innerSpotAngle = 22f;
                AddProbeGroup();
            });

            // 7. UrpCompressed: NonDirectional + Baked Indirect + NormalQuality lightmap compression.
            BuildBaseScene("UrpCompressed", false, MakeSettings("UrpCompressed",
                compression: LightmapCompression.NormalQuality), () =>
            {
                AddLight("Sun", LightType.Directional, LightmapBakeType.Baked,
                    Vector3.zero, new Vector3(45f, 30f, 0f),
                    new Color(1.0f, 0.95f, 0.9f), 1.5f, 1.0f);
                AddLight("Point", LightType.Point, LightmapBakeType.Baked,
                    new Vector3(0.0f, 2.2f, 0.0f), Vector3.zero,
                    new Color(0.7f, 0.85f, 1.0f), 4.0f, 1.0f, range: 5.0f);
            });

            // 8. UrpEnvOnly: bakedGI = false, realtimeGI = false (environment lighting only under URP).
            BuildBaseScene("UrpEnvOnly", true, MakeSettings("UrpEnvOnly", bakedGI: false), () =>
            {
                AddLight("RealtimeSun", LightType.Directional, LightmapBakeType.Realtime,
                    Vector3.zero, new Vector3(50f, -30f, 0f),
                    Color.white, 1.0f, 1.0f);
            });

            // 9. UrpSoft: Soft baked shadows (Directional angle, Point/Spot radius) + color temperature with linear intensity.
            BuildBaseScene("UrpSoft", false, MakeSettings("UrpSoft", directSamples: 32), () =>
            {
                var sun = AddLight("SoftSun", LightType.Directional, LightmapBakeType.Baked,
                    Vector3.zero, new Vector3(45f, 35f, 0f),
                    new Color(1.0f, 0.95f, 0.9f), 1.2f, 1.0f, shadows: LightShadows.Soft);
                sun.shadowAngle = 5.0f;
                sun.useColorTemperature = true;
                sun.colorTemperature = 4000f;

                var point = AddLight("SoftPoint", LightType.Point, LightmapBakeType.Baked,
                    new Vector3(0.2f, 2.2f, 0.2f), Vector3.zero,
                    new Color(0.8f, 0.9f, 1.0f), 4.5f, 1.0f, range: 5.5f, shadows: LightShadows.Soft);
                point.shadowRadius = 0.25f;

                var spot = AddLight("SoftSpot", LightType.Spot, LightmapBakeType.Baked,
                    new Vector3(-1.6f, 2.8f, -1.2f), new Vector3(62f, 40f, 0f),
                    new Color(1.0f, 0.8f, 0.6f), 7.5f, 1.0f, range: 7.0f, shadows: LightShadows.Soft);
                spot.spotAngle = 60f;
                spot.innerSpotAngle = 25f;
                spot.shadowRadius = 0.15f;
                AddProbeGroup();
            });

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

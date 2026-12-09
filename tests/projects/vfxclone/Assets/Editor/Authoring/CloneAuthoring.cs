using System;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEditor.VFX;
using UnityEditor.VFX.Block;
using UnityEditor.ShaderGraph;
using UnityEditor.ShaderGraph.Internal;
using UnityEditor.Rendering.Universal.ShaderGraph;
using UnityEditor.VFX.URP;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Rendering.Universal;
using UnityEngine.VFX;

/// <summary>Authors the VFX graph, prefabs with configured VFXRenderer state, and the 2D URP scene.</summary>
public static class CloneAuthoring
{
    public const string Scene = "Assets/Scenes/Probe.unity";
    const string GraphFolder = "Assets/Graphs";
    const string PrefabFolder = "Assets/Prefabs";
    const string ObjectFolder = "Assets/Objects";
    const string SpriteLitGraph = "Packages/com.unity.render-pipelines.universal/Shaders/2D/VFXSpriteLit.shadergraph";
    public const int ObjectsSortingLayerId = 1471039481;

    public static void Author()
    {
        EnsureFolder(GraphFolder);
        EnsureFolder(PrefabFolder);
        EnsureFolder(ObjectFolder);
        CreateAssets();
        CreateGraph();
        CreatePrefabs();
        BuildScene();
        AssetDatabase.SaveAssets();
        AssetDatabase.Refresh();
    }

    static void EnsureFolder(string path)
    {
        if (AssetDatabase.IsValidFolder(path)) return;
        string full = Path.GetFullPath(path);
        Directory.CreateDirectory(full);
        AssetDatabase.Refresh();
    }

    static void CreateAssets()
    {
        var tex = new Texture2D(16, 16, TextureFormat.RGBA32, false);
        var pixels = new Color[16 * 16];
        for (int y = 0; y < 16; y++)
            for (int x = 0; x < 16; x++)
                pixels[y * 16 + x] = new Color(0.95f, 0.85f, 0.15f, 1f);
        tex.SetPixels(pixels);
        tex.Apply();
        File.WriteAllBytes(Path.GetFullPath(ObjectFolder + "/BurstTex.png"), tex.EncodeToPNG());
        UnityEngine.Object.DestroyImmediate(tex);
        AssetDatabase.Refresh();
        var importer = (TextureImporter)AssetImporter.GetAtPath(ObjectFolder + "/BurstTex.png");
        importer.textureType = TextureImporterType.Default;
        importer.alphaIsTransparency = true;
        importer.mipmapEnabled = false;
        importer.SaveAndReimport();
    }

    static void CreateGraph()
    {
        var asset = VisualEffectAssetEditorUtility.CreateNewAsset(GraphFolder + "/SpriteBurst.vfx");
        var graph = asset.GetResource().GetOrCreateGraph();

        var spawn = Make<VFXBasicSpawner>();
        var init = Make<VFXBasicInitialize>();
        var update = Make<VFXBasicUpdate>();
        var output = Make<VFXComposedParticleOutput>();
        graph.AddChild(spawn);
        graph.AddChild(init);
        graph.AddChild(update);
        graph.AddChild(output);
        spawn.LinkTo(init);
        init.LinkTo(update);
        update.LinkTo(output);

        init.GetData().SetSettingValue("capacity", 8u);
        output.SetSettingValue("m_Topology", new ParticleTopologyPlanarPrimitive(VFXPrimitiveType.Quad));
        var sg = AssetDatabase.LoadAllAssetsAtPath(SpriteLitGraph).OfType<ShaderGraphVfxAsset>().FirstOrDefault()
            ?? throw new InvalidOperationException(SpriteLitGraph + " has no ShaderGraphVfxAsset");
        output.SetSettingValue("shaderGraph", sg);
        output.SetSettingValue("blendMode", VFXAbstractRenderedOutput.BlendMode.Alpha);

        var texSlot = ((IVFXSlotContainer)output).inputSlots.FirstOrDefault(s => s.property.type == typeof(Texture2D))
            ?? throw new InvalidOperationException("SpriteBurst output has no Texture2D input");
        texSlot.value = AssetDatabase.LoadAssetAtPath<Texture2D>(ObjectFolder + "/BurstTex.png");

        var burst = Make<VFXSpawnerBurst>();
        spawn.AddChild(burst);
        burst.SetSettingValue("repeat", VFXSpawnerBurst.RepeatMode.Single);
        Input(burst, "Count").value = 4f;
        Input(burst, "Delay").value = 0f;

        Set(init, "lifetime", 2f);
        Set(init, "size", 0.9f);
        Set(init, "color", new Vector3(1f, 1f, 1f));
        Set(init, "alpha", 1f);
        var pos = Make<SetAttribute>();
        pos.SetSettingValue("attribute", "position");
        pos.SetSettingValue("Random", RandomMode.PerComponent);
        init.AddChild(pos);
        pos.inputSlots[0].value = (Position)new Vector3(-0.6f, -0.6f, 0f);
        pos.inputSlots[1].value = (Position)new Vector3(0.6f, 0.6f, 0f);

        var resource = graph.GetResource();
        resource.WriteAssetWithSubAssets();
        AssetDatabase.ImportAsset(AssetDatabase.GetAssetPath(resource), ImportAssetOptions.ForceUpdate);
    }

    static void CreatePrefabs()
    {
        var vfxAsset = AssetDatabase.LoadAssetAtPath<VisualEffectAsset>(GraphFolder + "/SpriteBurst.vfx")
            ?? throw new InvalidOperationException("Missing SpriteBurst.vfx");

        // Active pooled prefab with non-default sorting layer, high sorting order, renderer priority,
        // rendering layer mask, probe settings, and internal child probeAnchor.
        var root = new GameObject("PooledBurst");
        var anchor = new GameObject("Anchor");
        anchor.transform.SetParent(root.transform, false);
        anchor.transform.localPosition = new Vector3(0.25f, 0.5f, 0f);
        var effect = root.AddComponent<VisualEffect>();
        effect.visualEffectAsset = vfxAsset;
        effect.resetSeedOnPlay = false;
        effect.startSeed = 12345u;
        var renderer = root.GetComponent<VFXRenderer>();
        renderer.sortingLayerID = ObjectsSortingLayerId;
        renderer.sortingOrder = 95;
        renderer.renderingLayerMask = 3u;
        renderer.rendererPriority = 7;
        renderer.lightProbeUsage = LightProbeUsage.BlendProbes;
        renderer.reflectionProbeUsage = ReflectionProbeUsage.Simple;
        renderer.probeAnchor = anchor.transform;
        PrefabUtility.SaveAsPrefabAsset(root, PrefabFolder + "/PooledBurst.prefab");
        UnityEngine.Object.DestroyImmediate(root);

        // Disabled VisualEffect + VFXRenderer prefab.
        var disabled = new GameObject("DisabledBurst");
        var dEffect = disabled.AddComponent<VisualEffect>();
        dEffect.visualEffectAsset = vfxAsset;
        dEffect.resetSeedOnPlay = false;
        dEffect.startSeed = 77u;
        var dRenderer = disabled.GetComponent<VFXRenderer>();
        dRenderer.sortingLayerID = ObjectsSortingLayerId;
        dRenderer.sortingOrder = 42;
        dRenderer.rendererPriority = -5;
        dEffect.enabled = false;
        dRenderer.enabled = false;
        PrefabUtility.SaveAsPrefabAsset(disabled, PrefabFolder + "/DisabledBurst.prefab");
        UnityEngine.Object.DestroyImmediate(disabled);
    }

    static void BuildScene()
    {
        var scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        var camera = new GameObject("Main Camera") { tag = "MainCamera" };
        camera.AddComponent<Camera>();
        camera.transform.position = new Vector3(0f, 0f, -10f);

        // 2D global light lighting every sorting layer (Default and Objects).
        var lightGo = new GameObject("GlobalLight2D");
        var light = lightGo.AddComponent<Light2D>();
        light.lightType = Light2D.LightType.Global;
        light.color = Color.white;
        light.intensity = 1f;
        var so = new SerializedObject(light);
        var layers = so.FindProperty("m_ApplyToSortingLayers");
        var ids = SortingLayer.layers.Select(l => l.id).ToArray();
        layers.arraySize = ids.Length;
        for (int i = 0; i < ids.Length; i++) layers.GetArrayElementAtIndex(i).intValue = ids[i];
        so.ApplyModifiedPropertiesWithoutUndo();

        EditorSceneManager.SaveScene(scene, Scene);
    }

    static T Make<T>() where T : ScriptableObject => ScriptableObject.CreateInstance<T>();

    static VFXSlot Input(VFXModel model, string name) =>
        ((IVFXSlotContainer)model).inputSlots.First(s => s.name == name);

    static void Set(VFXContext context, string attribute, object value)
    {
        var block = Make<SetAttribute>();
        block.SetSettingValue("attribute", attribute);
        context.AddChild(block);
        block.inputSlots[0].value = value;
    }
}

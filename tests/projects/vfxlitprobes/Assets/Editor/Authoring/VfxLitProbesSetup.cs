using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text.RegularExpressions;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEditor.ShaderGraph;
using UnityEditor.ShaderGraph.Internal;
using UnityEditor.Rendering.Universal.ShaderGraph;
using UnityEditor.VFX;
using UnityEditor.VFX.Block;
using UnityEditor.VFX.URP;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.VFX;

/// <summary>Authors and bakes the vfxlitprobes probe (see README.md):
/// VFX lit outputs (quad, alpha sorted quad, mesh, strip, URP Lit Shader Graph),
/// a baked LightProbes scene (LightProbes.unity), and a baked Adaptive Probe Volume
/// scene with L1/L2 and rendering layers (ProbeVolumes.unity).</summary>
public static class VfxLitProbesSetup
{
    public const string ObjectFolder = "Assets/Objects";
    public const string GraphFolder = "Assets/Graphs";
    public const string MaterialFolder = "Assets/Materials";
    public const string SceneFolder = "Assets/Scenes";
    public const string LightProbesScene = SceneFolder + "/LightProbes.unity";
    public const string ProbeVolumesScene = SceneFolder + "/ProbeVolumes.unity";
    public const string BakingSetPath = SceneFolder + "/ProbeVolumes Baking Set.asset";
    const string LitWhiteGraph = GraphFolder + "/LitWhite.shadergraph";

    static Mesh Wedge => AssetDatabase.LoadAssetAtPath<Mesh>(ObjectFolder + "/Wedge.asset");

    static Material Mat(string name, Color color)
    {
        var material = new Material(Shader.Find("Universal Render Pipeline/Lit")) { name = name };
        material.SetColor("_BaseColor", color);
        material.SetFloat("_Smoothness", 0f);
        AssetDatabase.CreateAsset(material, $"{MaterialFolder}/{name}.mat");
        return material;
    }

    static void Block(string name, Vector3 position, Vector3 scale, Material material, uint renderingLayerMask = 1u)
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

    // ------------------------------------------------------------------------ mesh & graphs

    static void AuthorObjects()
    {
        Vector3 a = new Vector3(-0.5f, -0.5f, -0.5f), b = new Vector3(0.5f, -0.5f, -0.5f), c = new Vector3(-0.5f, 0.5f, -0.5f);
        Vector3 back = new Vector3(0f, 0f, 1f);
        var corners = new[]
        {
            new[] { a, c, b }, new[] { a + back, b + back, c + back },
            new[] { a, b, b + back, a + back }, new[] { b, c, c + back, b + back }, new[] { c, a, a + back, c + back },
        };
        var vertices = new List<Vector3>();
        var normals = new List<Vector3>();
        var uvs = new List<Vector2>();
        var first = new List<int>();
        var second = new List<int>();
        for (int face = 0; face < corners.Length; face++)
        {
            var points = corners[face];
            var normal = Vector3.Cross(points[1] - points[0], points[2] - points[0]).normalized;
            int at = vertices.Count;
            var triangles = face < 2 ? first : second;
            for (int i = 0; i < points.Length; i++)
            {
                vertices.Add(points[i]);
                normals.Add(normal);
                uvs.Add(new Vector2(i == 1 || i == 2 ? 1f : 0f, i >= 2 ? 1f : 0f));
            }
            triangles.AddRange(new[] { at, at + 1, at + 2 });
            if (points.Length == 4) triangles.AddRange(new[] { at, at + 2, at + 3 });
        }
        var mesh = new Mesh { subMeshCount = 2 };
        mesh.SetVertices(vertices);
        mesh.SetNormals(normals);
        mesh.SetUVs(0, uvs);
        mesh.SetTriangles(first, 0);
        mesh.SetTriangles(second, 1);
        mesh.RecalculateBounds();
        AssetDatabase.CreateAsset(mesh, ObjectFolder + "/Wedge.asset");
        AssetDatabase.SaveAssets();
        AssetDatabase.Refresh();
    }

    static void AuthorLitShaderGraph()
    {
        var lit = new UniversalTarget();
        lit.TrySetActiveSubTarget(typeof(UniversalLitSubTarget));
        typeof(UniversalTarget).GetField("m_SupportVFX", BindingFlags.NonPublic | BindingFlags.Instance).SetValue(lit, true);
        var blocks = new[]
        {
            BlockFields.VertexDescription.Position,
            BlockFields.VertexDescription.Normal,
            BlockFields.VertexDescription.Tangent,
            BlockFields.SurfaceDescription.BaseColor,
            BlockFields.SurfaceDescription.NormalTS,
            BlockFields.SurfaceDescription.Metallic,
            BlockFields.SurfaceDescription.Smoothness,
            BlockFields.SurfaceDescription.Emission,
            BlockFields.SurfaceDescription.Occlusion,
        };
        var graph = new GraphData();
        graph.AddContexts();
        graph.InitializeOutputs(new Target[] { lit }, blocks);
        graph.AddCategory(CategoryData.DefaultCategory());
        graph.path = "Shader Graphs";
        foreach (var blockRef in graph.fragmentContext.blocks)
        {
            var block = blockRef.value;
            if (block.descriptor == BlockFields.SurfaceDescription.BaseColor)
                block.FindInputSlot<ColorRGBMaterialSlot>(0).value = new Vector3(0.9f, 0.9f, 0.9f);
            else if (block.descriptor == BlockFields.SurfaceDescription.Smoothness)
                block.FindInputSlot<Vector1MaterialSlot>(0).value = 0f;
            else if (block.descriptor == BlockFields.SurfaceDescription.Metallic)
                block.FindInputSlot<Vector1MaterialSlot>(0).value = 0f;
            else if (block.descriptor == BlockFields.SurfaceDescription.Emission)
                block.FindInputSlot<ColorRGBMaterialSlot>(0).value = Vector3.zero;
            else if (block.descriptor == BlockFields.SurfaceDescription.Occlusion)
                block.FindInputSlot<Vector1MaterialSlot>(0).value = 1f;
        }
        FileUtilities.WriteShaderGraphToDisk(LitWhiteGraph, graph);
        AssetDatabase.ImportAsset(LitWhiteGraph, ImportAssetOptions.ForceUpdate);
    }

    static T Make<T>() where T : VFXModel => ScriptableObject.CreateInstance<T>();

    static VFXGraph NewGraph(string name)
    {
        var asset = VisualEffectAssetEditorUtility.CreateNewAsset(GraphFolder + "/" + name + ".vfx");
        return asset.GetResource().GetOrCreateGraph();
    }

    static void Save(VFXGraph graph)
    {
        var resource = graph.GetResource();
        resource.WriteAssetWithSubAssets();
        AssetDatabase.ImportAsset(AssetDatabase.GetAssetPath(resource), ImportAssetOptions.ForceUpdate);
    }

    static (VFXBasicSpawner Spawn, VFXBasicInitialize Init, VFXBasicUpdate Update, TOutput Output) System<TOutput>(VFXGraph graph, uint capacity) where TOutput : VFXContext
    {
        var spawn = Make<VFXBasicSpawner>();
        var init = Make<VFXBasicInitialize>();
        var update = Make<VFXBasicUpdate>();
        var output = Make<TOutput>();
        graph.AddChild(spawn);
        graph.AddChild(init);
        graph.AddChild(update);
        graph.AddChild(output);
        spawn.LinkTo(init);
        init.LinkTo(update);
        update.LinkTo(output);
        init.GetData().SetSettingValue("capacity", capacity);
        return (spawn, init, update, output);
    }

    static VFXSlot Input(VFXModel model, string name)
    {
        var slots = ((IVFXSlotContainer)model).inputSlots;
        var slot = slots.FirstOrDefault(s => s.name == name);
        if (slot == null) throw new InvalidOperationException(model.GetType().Name + " has no input '" + name + "': " + string.Join(", ", slots.Select(s => s.name)));
        return slot;
    }

    static void SetBounds(VFXBasicInitialize init, Vector3 center, Vector3 size)
    {
        Input(init, "bounds").value = new AABox { center = center, size = size };
    }

    static void Burst(VFXBasicSpawner spawn, float count)
    {
        var block = Make<VFXSpawnerBurst>();
        spawn.AddChild(block);
        block.SetSettingValue("repeat", VFXSpawnerBurst.RepeatMode.Single);
        Input(block, "Count").value = count;
        Input(block, "Delay").value = 0f;
    }

    static object Spaced(VFXSlot slot, Vector3 value)
    {
        var type = slot.property.type;
        if (type == typeof(Position)) return (Position)value;
        if (type == typeof(Vector)) return (Vector)value;
        if (type == typeof(DirectionType)) return (DirectionType)value;
        return value;
    }

    static SetAttribute Set(VFXContext context, string attribute, object value)
    {
        var block = Make<SetAttribute>();
        block.SetSettingValue("attribute", attribute);
        context.AddChild(block);
        block.inputSlots[0].value = value;
        return block;
    }

    static SetAttribute SetVector(VFXContext context, string attribute, Vector3 value)
    {
        var block = Make<SetAttribute>();
        block.SetSettingValue("attribute", attribute);
        context.AddChild(block);
        block.inputSlots[0].value = Spaced(block.inputSlots[0], value);
        return block;
    }

    static SetAttribute SetRandom(VFXContext context, string attribute, Vector3 from, Vector3 to)
    {
        var block = Make<SetAttribute>();
        block.SetSettingValue("attribute", attribute);
        block.SetSettingValue("Random", RandomMode.PerComponent);
        context.AddChild(block);
        block.inputSlots[0].value = Spaced(block.inputSlots[0], from);
        block.inputSlots[1].value = Spaced(block.inputSlots[1], to);
        return block;
    }

    static void AuthorGraphs()
    {
        AuthorLitShaderGraph();

        // 1. Wide lit quads (opaque): 18 matte white quads spanning x=-3.2..3.2, y=0.5..2.5.
        {
            var graph = NewGraph("LitQuadWide");
            var (spawn, init, _, output) = System<VFXURPLitPlanarPrimitiveOutput>(graph, 32);
            output.SetSettingValue("blendMode", VFXAbstractRenderedOutput.BlendMode.Opaque);
            output.SetSettingValue("useBaseColorMap", VFXAbstractParticleURPLitOutput.BaseColorMapMode.None);
            SetBounds(init, new Vector3(0f, 1.5f, 0f), new Vector3(8f, 4f, 3f));
            Burst(spawn, 18f);
            SetRandom(init, "position", new Vector3(-3.2f, 0.5f, -0.3f), new Vector3(3.2f, 2.5f, 0.3f));
            SetRandom(init, "angle", new Vector3(-45f, -45f, 0f), new Vector3(45f, 45f, 90f));
            Set(init, "size", 0.58f);
            SetVector(init, "color", new Vector3(0.9f, 0.9f, 0.9f));
            Input(output, "smoothness").value = 0f;
            Input(output, "metallic").value = 0f;
            Save(graph);
        }

        // 2. Compact lit quads (opaque): 9 matte white quads clustered around local origin.
        {
            var graph = NewGraph("LitQuadCompact");
            var (spawn, init, _, output) = System<VFXURPLitPlanarPrimitiveOutput>(graph, 16);
            output.SetSettingValue("blendMode", VFXAbstractRenderedOutput.BlendMode.Opaque);
            output.SetSettingValue("useBaseColorMap", VFXAbstractParticleURPLitOutput.BaseColorMapMode.None);
            SetBounds(init, Vector3.zero, new Vector3(2f, 2f, 1.5f));
            Burst(spawn, 9f);
            SetRandom(init, "position", new Vector3(-0.6f, -0.6f, -0.2f), new Vector3(0.6f, 0.6f, 0.2f));
            SetRandom(init, "angle", new Vector3(-40f, -40f, 0f), new Vector3(40f, 40f, 90f));
            Set(init, "size", 0.48f);
            SetVector(init, "color", new Vector3(0.9f, 0.9f, 0.9f));
            Input(output, "smoothness").value = 0f;
            Input(output, "metallic").value = 0f;
            Save(graph);
        }

        // 3. Sorted alpha-blended lit quads (indirect draw): 12 matte white quads spanning room.
        {
            var graph = NewGraph("LitQuadAlpha");
            var (spawn, init, _, output) = System<VFXURPLitPlanarPrimitiveOutput>(graph, 16);
            output.SetSettingValue("blendMode", VFXAbstractRenderedOutput.BlendMode.Alpha);
            output.SetSettingValue("useBaseColorMap", VFXAbstractParticleURPLitOutput.BaseColorMapMode.None);
            SetBounds(init, new Vector3(0f, 1.5f, 0f), new Vector3(8f, 4f, 3f));
            Burst(spawn, 12f);
            SetRandom(init, "position", new Vector3(-3.0f, 0.6f, -0.4f), new Vector3(3.0f, 2.4f, 0.4f));
            SetRandom(init, "angle", new Vector3(-35f, -35f, 0f), new Vector3(35f, 35f, 60f));
            Set(init, "size", 0.65f);
            SetVector(init, "color", new Vector3(0.9f, 0.9f, 0.9f));
            Set(init, "alpha", 0.85f);
            Input(output, "smoothness").value = 0f;
            Input(output, "metallic").value = 0f;
            Save(graph);
        }

        // 4. Wide lit meshes (opaque wedges): 15 matte white wedges spanning room.
        {
            var graph = NewGraph("LitMeshWide");
            var (spawn, init, _, output) = System<VFXURPLitMeshOutput>(graph, 32);
            output.SetSettingValue("blendMode", VFXAbstractRenderedOutput.BlendMode.Opaque);
            output.SetSettingValue("useBaseColorMap", VFXAbstractParticleURPLitOutput.BaseColorMapMode.None);
            Input(output, "mesh").value = Wedge;
            SetBounds(init, new Vector3(0f, 1.5f, 0f), new Vector3(8f, 4f, 3f));
            Burst(spawn, 15f);
            SetRandom(init, "position", new Vector3(-3.1f, 0.55f, -0.3f), new Vector3(3.1f, 2.45f, 0.3f));
            SetRandom(init, "angle", Vector3.zero, new Vector3(360f, 360f, 360f));
            Set(init, "size", 0.55f);
            SetVector(init, "color", new Vector3(0.9f, 0.9f, 0.9f));
            Input(output, "smoothness").value = 0f;
            Input(output, "metallic").value = 0f;
            Save(graph);
        }

        // 5. Compact lit meshes (opaque wedges): 6 matte white wedges clustered around origin.
        {
            var graph = NewGraph("LitMeshCompact");
            var (spawn, init, _, output) = System<VFXURPLitMeshOutput>(graph, 16);
            output.SetSettingValue("blendMode", VFXAbstractRenderedOutput.BlendMode.Opaque);
            output.SetSettingValue("useBaseColorMap", VFXAbstractParticleURPLitOutput.BaseColorMapMode.None);
            Input(output, "mesh").value = Wedge;
            SetBounds(init, Vector3.zero, new Vector3(2f, 2f, 1.5f));
            Burst(spawn, 6f);
            SetRandom(init, "position", new Vector3(-0.55f, -0.55f, -0.2f), new Vector3(0.55f, 0.55f, 0.2f));
            SetRandom(init, "angle", Vector3.zero, new Vector3(360f, 360f, 360f));
            Set(init, "size", 0.5f);
            SetVector(init, "color", new Vector3(0.9f, 0.9f, 0.9f));
            Input(output, "smoothness").value = 0f;
            Input(output, "metallic").value = 0f;
            Save(graph);
        }

        // 6. Wide lit strip (opaque): 1 strip of 16 particles spanning across the room.
        {
            var graph = NewGraph("LitStripWide");
            var spawn = Make<VFXBasicSpawner>();
            var init = Make<VFXBasicInitialize>();
            var update = Make<VFXBasicUpdate>();
            var output = Make<VFXURPLitQuadStripOutput>();
            graph.AddChild(spawn);
            graph.AddChild(init);
            graph.AddChild(update);
            graph.AddChild(output);
            spawn.LinkTo(init);
            init.LinkTo(update);
            var data = init.GetData();
            data.SetSettingValue("dataType", VFXDataParticle.DataType.ParticleStrip);
            data.SetSettingValue("stripCapacity", 1u);
            data.SetSettingValue("particlePerStripCount", 16u);
            update.LinkTo(output);
            output.SetSettingValue("blendMode", VFXAbstractRenderedOutput.BlendMode.Opaque);
            output.SetSettingValue("useBaseColorMap", VFXAbstractParticleURPLitOutput.BaseColorMapMode.None);
            var orient = Make<Orient>();
            orient.SetSettingValue("mode", Orient.Mode.FaceCameraPosition);
            output.AddChild(orient);
            SetBounds(init, new Vector3(0f, 1.5f, 0f), new Vector3(8f, 4f, 3f));
            Burst(spawn, 16f);
            SetRandom(init, "position", new Vector3(-3.2f, 0.6f, -0.25f), new Vector3(3.2f, 2.4f, 0.25f));
            Set(init, "size", 0.4f);
            SetVector(init, "color", new Vector3(0.9f, 0.9f, 0.9f));
            Input(output, "smoothness").value = 0f;
            Input(output, "metallic").value = 0f;
            Save(graph);
        }

        // 7 & 8. Composed URP Lit Shader Graph quads (wide & compact).
        var shader = AssetDatabase.LoadAssetAtPath<ShaderGraphVfxAsset>(LitWhiteGraph)
            ?? throw new InvalidOperationException("no ShaderGraphVfxAsset at " + LitWhiteGraph);
        foreach (var (name, wide) in new[] { ("LitGraphWide", true), ("LitGraphCompact", false) })
        {
            var graph = NewGraph(name);
            var (spawn, init, _, output) = System<VFXComposedParticleOutput>(graph, wide ? 32u : 16u);
            output.SetSettingValue("m_Topology", new ParticleTopologyPlanarPrimitive(VFXPrimitiveType.Quad));
            output.SetSettingValue("shaderGraph", shader);
            if (wide)
            {
                SetBounds(init, new Vector3(0f, 1.5f, 0f), new Vector3(8f, 4f, 3f));
                Burst(spawn, 18f);
                SetRandom(init, "position", new Vector3(-3.2f, 0.5f, -0.3f), new Vector3(3.2f, 2.5f, 0.3f));
                SetRandom(init, "angle", new Vector3(-45f, -45f, 0f), new Vector3(45f, 45f, 90f));
                Set(init, "size", 0.58f);
            }
            else
            {
                SetBounds(init, Vector3.zero, new Vector3(2f, 2f, 1.5f));
                Burst(spawn, 9f);
                SetRandom(init, "position", new Vector3(-0.6f, -0.6f, -0.2f), new Vector3(0.6f, 0.6f, 0.2f));
                SetRandom(init, "angle", new Vector3(-40f, -40f, 0f), new Vector3(40f, 40f, 90f));
                Set(init, "size", 0.48f);
            }
            Save(graph);
        }
    }

    // ------------------------------------------------------------------------ scenes

    static void CreateLightProbesScene(Material grey, Material white, Material red, Material blue)
    {
        var scene = EditorSceneManager.NewScene(NewSceneSetup.DefaultGameObjects, NewSceneMode.Single);
        foreach (var light in UnityEngine.Object.FindObjectsByType<Light>(FindObjectsSortMode.None))
            UnityEngine.Object.DestroyImmediate(light.gameObject);

        RenderSettings.skybox = null;
        RenderSettings.ambientMode = AmbientMode.Flat;
        RenderSettings.ambientLight = new Color(0.06f, 0.06f, 0.06f, 1f);
        RenderSettings.defaultReflectionMode = UnityEngine.Rendering.DefaultReflectionMode.Custom;
        RenderSettings.reflectionIntensity = 0f;

        var settings = new LightingSettings
        {
            name = "LightProbes",
            lightmapper = LightingSettings.Lightmapper.ProgressiveCPU,
            bakedGI = true,
            realtimeGI = false,
            lightmapResolution = 4f,
            lightmapMaxSize = 256,
            directionalityMode = LightmapsMode.NonDirectional,
            lightmapCompression = LightmapCompression.None,
            mixedBakeMode = MixedLightingMode.IndirectOnly,
        };
        AssetDatabase.CreateAsset(settings, $"{SceneFolder}/LightProbes.lighting");
        Lightmapping.lightingSettings = settings;

        PointLight("RedLeft", new Vector3(-2.8f, 1.5f, 0f), new Color(1.0f, 0.08f, 0.04f, 1f), 12f, 7f);
        PointLight("BlueRight", new Vector3(2.8f, 1.5f, 0f), new Color(0.04f, 0.22f, 1.0f, 1f), 12f, 7f);
        PointLight("GreenTop", new Vector3(0f, 2.7f, 0f), new Color(0.08f, 0.95f, 0.12f, 1f), 8f, 5f);

        Block("Floor", new Vector3(0f, -0.1f, 0f), new Vector3(9f, 0.2f, 6f), grey);
        Block("RedWall", new Vector3(-4.6f, 1.5f, 0f), new Vector3(0.2f, 3.2f, 6f), red);
        Block("BlueWall", new Vector3(4.6f, 1.5f, 0f), new Vector3(0.2f, 3.2f, 6f), blue);
        Block("BackWall", new Vector3(0f, 1.5f, 3.1f), new Vector3(9f, 3.2f, 0.2f), white);
        Block("Roof", new Vector3(0f, 3.1f, 0f), new Vector3(9.2f, 0.2f, 6f), grey);

        var group = new GameObject("Light Probe Group").AddComponent<LightProbeGroup>();
        var positions = new List<Vector3>();
        foreach (float x in new[] { -3.8f, -1.9f, 0f, 1.9f, 3.8f })
            foreach (float y in new[] { 0.3f, 1.5f, 2.7f })
                foreach (float z in new[] { -1.5f, 0f, 1.5f })
                    positions.Add(new Vector3(x, y, z));
        group.probePositions = positions.ToArray();

        EditorSceneManager.SaveScene(scene, LightProbesScene);
    }

    static void CreateProbeVolumesScene(Material grey, Material white, Material red, Material green, Material divLeft, Material divRight)
    {
        var scene = EditorSceneManager.NewScene(NewSceneSetup.DefaultGameObjects, NewSceneMode.Single);
        var settings = new LightingSettings
        {
            name = "ProbeVolumes",
            lightmapper = LightingSettings.Lightmapper.ProgressiveGPU,
            bakedGI = true,
            realtimeGI = false,
            lightmapResolution = 4f,
            lightmapMaxSize = 256,
            directionalityMode = LightmapsMode.NonDirectional,
            lightmapCompression = LightmapCompression.None,
            mixedBakeMode = MixedLightingMode.IndirectOnly,
        };
        AssetDatabase.CreateAsset(settings, $"{SceneFolder}/ProbeVolumes.lighting");
        Lightmapping.lightingSettings = settings;

        foreach (var light in UnityEngine.Object.FindObjectsByType<Light>(FindObjectsSortMode.None))
        {
            light.name = "Sun";
            light.lightmapBakeType = LightmapBakeType.Baked;
            light.color = new Color(1.0f, 0.85f, 0.6f, 1f);
            light.intensity = 1.6f;
            light.bounceIntensity = 1.25f;
            light.shadows = LightShadows.Hard;
            light.transform.rotation = Quaternion.Euler(45f, 30f, 0f);
        }

        PointLight("LeftLight", new Vector3(-2.0f, 1.8f, 0.5f), new Color(1.0f, 0.15f, 0.05f, 1f), 8.0f, 6.0f);
        PointLight("RightLight", new Vector3(2.0f, 1.8f, 0.5f), new Color(0.1f, 0.45f, 1.0f, 1f), 7.0f, 6.0f);

        const uint layerA = 1u << 0;
        const uint layerB = 1u << 1;

        // Left chamber (RoomA, bit 0): roofed, vivid red bounce + red point light.
        Block("FloorLeft", new Vector3(-2.0f, -0.1f, 0f), new Vector3(4.0f, 0.2f, 8.0f), grey, layerA);
        Block("RedWall", new Vector3(-4.1f, 1.5f, 0f), new Vector3(0.2f, 3.0f, 8.0f), red, layerA);
        Block("BackWallLeft", new Vector3(-2.0f, 1.5f, 4.1f), new Vector3(4.0f, 3.0f, 0.2f), white, layerA);
        Block("RoofLeft", new Vector3(-2.0f, 3.1f, 0f), new Vector3(4.2f, 0.2f, 8.0f), grey, layerA);
        Block("DividerLeft", new Vector3(-0.08f, 1.5f, 0f), new Vector3(0.12f, 3.0f, 7.6f), divLeft, layerA);

        // Right chamber (RoomB, bit 1): open to sky, green wall + blue point light.
        Block("FloorRight", new Vector3(2.0f, -0.1f, 0f), new Vector3(4.0f, 0.2f, 8.0f), grey, layerB);
        Block("GreenWall", new Vector3(4.1f, 1.5f, 0f), new Vector3(0.2f, 3.0f, 8.0f), green, layerB);
        Block("BackWallRight", new Vector3(2.0f, 1.5f, 4.1f), new Vector3(4.0f, 3.0f, 0.2f), white, layerB);
        Block("DividerRight", new Vector3(0.08f, 1.5f, 0f), new Vector3(0.12f, 3.0f, 7.6f), divRight, layerB);

        var volume = new GameObject("Probe Volume").AddComponent<ProbeVolume>();
        volume.mode = ProbeVolume.Mode.Global;
        EditorSceneManager.SaveScene(scene, ProbeVolumesScene);

        var bakingSet = ScriptableObject.CreateInstance<ProbeVolumeBakingSet>();
        bakingSet.name = "ProbeVolumes Baking Set";
        AssetDatabase.CreateAsset(bakingSet, BakingSetPath);
        bakingSet.TryAddScene(AssetDatabase.AssetPathToGUID(ProbeVolumesScene));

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
    }

    public static void Create()
    {
        try
        {
            Directory.CreateDirectory(ObjectFolder);
            Directory.CreateDirectory(GraphFolder);
            Directory.CreateDirectory(MaterialFolder);
            Directory.CreateDirectory(SceneFolder);
            AssetDatabase.Refresh();

            AuthorObjects();
            AuthorGraphs();

            var grey = Mat("Grey", new Color(0.6f, 0.6f, 0.6f, 1f));
            var white = Mat("White", new Color(0.9f, 0.9f, 0.9f, 1f));
            var red = Mat("Red", new Color(0.85f, 0.1f, 0.1f, 1f));
            var blue = Mat("Blue", new Color(0.1f, 0.25f, 0.85f, 1f));
            var green = Mat("Green", new Color(0.1f, 0.75f, 0.15f, 1f));
            var divLeft = Mat("DividerLeft", new Color(0.8f, 0.2f, 0.12f, 1f));
            var divRight = Mat("DividerRight", new Color(0.12f, 0.35f, 0.85f, 1f));

            CreateLightProbesScene(grey, white, red, blue);
            CreateProbeVolumesScene(grey, white, red, green, divLeft, divRight);

            EditorBuildSettings.scenes = new[]
            {
                new EditorBuildSettingsScene(LightProbesScene, true),
                new EditorBuildSettingsScene(ProbeVolumesScene, true),
            };
            AssetDatabase.SaveAssets();
            AssetDatabase.Refresh();
            EditorApplication.Exit(0);
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            EditorApplication.Exit(1);
        }
    }

    // ------------------------------------------------------------------------ bakes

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

    public static void BakeLightProbes()
    {
        try
        {
            EditorSceneManager.OpenScene(LightProbesScene);
            if (!Lightmapping.Bake())
            {
                Debug.LogError("vfxlitprobes: Lightmapping.Bake failed for LightProbes");
                EditorApplication.Exit(1);
                return;
            }
            if (LightmapSettings.lightProbes == null || LightmapSettings.lightProbes.count == 0)
            {
                Debug.LogError("vfxlitprobes: baked LightProbes are empty");
                EditorApplication.Exit(1);
                return;
            }
            AssetDatabase.SaveAssets();
            EditorSceneManager.SaveOpenScenes();
            EditorApplication.Exit(0);
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            EditorApplication.Exit(1);
        }
    }

    const int SettleUpdates = 30;
    static int s_Updates;

    public static void BakeProbeVolumes()
    {
        try
        {
            EditorSceneManager.OpenScene(ProbeVolumesScene);
            RenderWarmupFrame();
            var bakingSet = AssetDatabase.LoadAssetAtPath<ProbeVolumeBakingSet>(BakingSetPath);
            ProbeReferenceVolume.instance.SetActiveBakingSet(bakingSet);
            ProbeReferenceVolume.instance.PerformPendingOperations();
            RenderWarmupFrame();

            bool baked = false;
            for (int attempt = 0; attempt < 3 && !baked; attempt++)
            {
                baked = Lightmapping.Bake();
                if (!baked) Debug.LogWarning($"vfxlitprobes: APV bake attempt {attempt + 1} failed");
            }
            if (!baked)
            {
                Debug.LogError("vfxlitprobes: Lightmapping.Bake failed for ProbeVolumes");
                EditorApplication.Exit(1);
                return;
            }
            s_Updates = 0;
            EditorApplication.update += SaveApvOnceSettled;
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            EditorApplication.Exit(1);
        }
    }

    static void SaveApvOnceSettled()
    {
        if (++s_Updates < SettleUpdates) return;
        EditorApplication.update -= SaveApvOnceSettled;
        try
        {
            AssetDatabase.SaveAssets();
            EditorSceneManager.SaveOpenScenes();
            var setText = File.ReadAllText(BakingSetPath);
            int guidCount = Regex.Matches(setText, "m_AssetGUID: [0-9a-f]{32}").Count;
            if (guidCount < 5)
            {
                Debug.LogError($"vfxlitprobes: expected at least 5 cell file GUIDs in baking set, got {guidCount}");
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

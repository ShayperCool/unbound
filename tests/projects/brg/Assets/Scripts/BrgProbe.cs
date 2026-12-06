using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;
using Unity.Jobs;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Rendering.Universal;

/// <summary>
/// The BatchRendererGroup probe: in the shader graph probe's URP scene (its Lit sphere stays as an
/// ordinary renderer, its graph sphere is hidden) a BatchRendererGroup draws a row of URP Lit
/// cubes, each with its own matrix and colour, two URP Unlit spheres from the same batch and two
/// mirrored cubes (a negative scale), one drawn with FlipWinding and one without, as
/// the Manual's "Creating a renderer with BatchRendererGroup" builds it: a zeroed block at
/// address 0, packed float3x4 matrices and per-instance colours flagged 0x80000000. The buffer is
/// the device's <see cref="BatchRendererGroup.BufferTarget"/>: a raw buffer, or a constant
/// buffer given to AddBatch with its window. The main camera renders into a 320x180 texture;
/// the image goes to <c>$BRG_PROBE_OUT/&lt;scenario&gt;.png</c> and every OnPerformCulling call's
/// context, with the API's answers, to <c>$BRG_PROBE_OUT/values.jsonl</c>, then the Editor quits.
/// </summary>
public unsafe class BrgProbe : MonoBehaviour
{
    const int Width = 320, Height = 180;
    const int SizeOfPackedMatrix = 48, SizeOfFloat4 = 16;
    const uint PerInstance = 0x80000000;
    const int Cubes = 8, Spheres = 2, Mirrored = 2, Masked = 2, Instances = Cubes + Spheres + Mirrored + Masked, Commands = 4;
    /// <summary>The layer of the pillar the shadows and cameras scenarios draw in a second range:
    /// the sun's and the second camera's culling masks leave it out.</summary>
    const int MaskedLayer = 3;
    /// <summary>The layer of a second pillar, in a third range, that the main camera's culling
    /// mask leaves out in the shadows scenario.</summary>
    const int CameraMaskedLayer = 4;

    static readonly List<string> s_Rows = new List<string>();
    static string s_Out;

    BatchRendererGroup m_Brg;
    GraphicsBuffer m_Buffer;
    /// <summary>The instance data as uploaded, its colours' byte address and its size.</summary>
    float[] m_Data;
    int m_ColorsAt, m_Bytes, m_ObjectToWorldAt, m_WorldToObjectAt;
    Mesh m_CubeMesh;
    /// <summary>Run between a scenario's two renders (the lifetime scenario's buffer update).</summary>
    Action m_BetweenRenders;
    /// <summary>The errors scenario's extra commands: an unknown mesh, a material without DOTS instancing.</summary>
    BatchMaterialID m_NoDots;
    readonly List<string> m_Log = new List<string>();
    BatchID m_Batch;
    BatchMeshID m_Cube, m_Sphere;
    BatchMaterialID m_Lit, m_Unlit;
    int m_Calls;
    string m_Scenario = "";
    int m_Render;
    Camera m_Camera;
    /// <summary>The camera the scenario renders (the main one, else the cameras scenario's).</summary>
    Camera m_ViewCamera;
    Light m_Light;
    /// <summary>The shadows scenario: the range casts and receives shadows.</summary>
    bool m_Shadows;
    /// <summary>A second group that takes light views alone and draws nothing.</summary>
    BatchRendererGroup m_LightOnly;
    /// <summary>The forward_plus_plain scenario: the group draws nothing.</summary>
    bool m_NoCommands;
    readonly SortedDictionary<string, int> m_Views = new SortedDictionary<string, int>(StringComparer.Ordinal);

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Run() => new GameObject("BrgProbe").AddComponent<BrgProbe>();

    // Synchronous: the Editor in batch mode never reaches the end of a frame.
    void Start()
    {
        s_Out = Environment.GetEnvironmentVariable("BRG_PROBE_OUT");
        if (!string.IsNullOrEmpty(s_Out)) Directory.CreateDirectory(s_Out);
        var graph = GameObject.Find("Graph Sphere");
        if (graph != null) graph.SetActive(false);
        m_Camera = Camera.main;
        try
        {
            Setup();
            Scenario("basic");
            Shadows();
            Cameras();
            Lifetime();
            Errors();
            ForwardPlus();
            LocalShadows();
            Sorting("sorting", false, s_ApproximateDepths);
            SplitMasks("split_masks", 0.25f);
            // The same pillars with the cascades split at 1/20 of the shadow distance: their
            // shadows fall in the second cascade.
            SplitMasks("split_masks_second", 0.05f);
            // The sorting scenario through an orthographic camera framing the same quads.
            Sorting("sorting_ortho", true, s_OrthographicDepths);
            LightmapArrays();
            GpuWritten();
            Procedural("procedural", s_ProcCommands);
            ProceduralGraphics();
            Procedural("procedural_topologies", s_ProcTopologyCommands);
            Procedural("procedural_ids", s_ProcIdCommands);
            LocalShadowMatrices();
            MotionHeader();
        }
        catch (Exception e)
        {
            Row("exception", e.GetType().Name + ": " + e.Message);
        }
        Teardown();
        Row("complete", true);
        if (!string.IsNullOrEmpty(s_Out)) File.WriteAllText(Path.Combine(s_Out, "values.jsonl"), string.Join("\n", s_Rows) + "\n");
        Quit();
    }

    static void Quit()
    {
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }

    static Mesh PrimitiveMesh(PrimitiveType type)
    {
        var go = GameObject.CreatePrimitive(type);
        var mesh = go.GetComponent<MeshFilter>().sharedMesh;
        DestroyImmediate(go);
        return mesh;
    }

    void Setup()
    {
        var target = BatchRendererGroup.BufferTarget;
        Row("device", SystemInfo.graphicsDeviceType.ToString());
        Row("bufferTarget", target.ToString());
        Row("maxWindow", BatchRendererGroup.GetConstantBufferMaxWindowSize());
        m_Brg = new BatchRendererGroup(OnPerformCulling, IntPtr.Zero);
        var cube = m_CubeMesh = PrimitiveMesh(PrimitiveType.Cube);
        var sphere = PrimitiveMesh(PrimitiveType.Sphere);
        m_Cube = m_Brg.RegisterMesh(cube);
        m_Sphere = m_Brg.RegisterMesh(sphere);
        var lit = new Material(Shader.Find("Universal Render Pipeline/Lit"));
        lit.SetColor("_BaseColor", Color.white);
        var unlit = new Material(Shader.Find("Universal Render Pipeline/Unlit"));
        unlit.SetColor("_BaseColor", Color.magenta);
        m_Lit = m_Brg.RegisterMaterial(lit);
        m_Unlit = m_Brg.RegisterMaterial(unlit);
        Row("ids.cubeMesh", m_Cube.value);
        Row("ids.sphereMesh", m_Sphere.value);
        Row("ids.lit", m_Lit.value);
        Row("ids.unlit", m_Unlit.value);
        Row("ids.cubeAgain", m_Brg.RegisterMesh(cube).value);
        Row("ids.registeredMesh", m_Brg.GetRegisteredMesh(m_Cube) == cube);
        Row("ids.registeredMaterial", m_Brg.GetRegisteredMaterial(m_Unlit) == unlit);

        // 0: a zeroed matrix (loads of unset metadata read zeros); 64: padding; then the
        // properties, each an array of one value per instance.
        int objectToWorld = SizeOfPackedMatrix * 2;
        int worldToObject = objectToWorld + SizeOfPackedMatrix * Instances;
        int colors = worldToObject + SizeOfPackedMatrix * Instances;
        int bytes = colors + SizeOfFloat4 * Instances;
        var data = m_Data = new float[bytes / 4];
        m_ColorsAt = colors;
        m_Bytes = bytes;
        m_ObjectToWorldAt = objectToWorld;
        m_WorldToObjectAt = worldToObject;
        for (int i = 0; i < Instances; i++)
        {
            var m = InstanceMatrix(i);
            Pack(data, objectToWorld / 4 + i * 12, m);
            Pack(data, worldToObject / 4 + i * 12, m.inverse);
            var c = InstanceColor(i);
            int o = colors / 4 + i * 4;
            data[o] = c.r; data[o + 1] = c.g; data[o + 2] = c.b; data[o + 3] = c.a;
        }
        m_Buffer = NewBuffer(data);
        m_Batch = AddInstanceBatch(m_Buffer);
        Row("ids.batch", m_Batch.value);
    }

    /// <summary>A buffer of the device's target holding <paramref name="data"/>.</summary>
    GraphicsBuffer NewBuffer(float[] data)
    {
        var buffer = BatchRendererGroup.BufferTarget == BatchBufferTarget.ConstantBuffer
            ? new GraphicsBuffer(GraphicsBuffer.Target.Constant, m_Bytes / 16, 16)
            : new GraphicsBuffer(GraphicsBuffer.Target.Raw, m_Bytes / 4, 4);
        buffer.SetData(data);
        return buffer;
    }

    NativeArray<MetadataValue> Metadata()
    {
        var metadata = new NativeArray<MetadataValue>(3, Allocator.Temp);
        metadata[0] = new MetadataValue { NameID = Shader.PropertyToID("unity_ObjectToWorld"), Value = PerInstance | (uint)m_ObjectToWorldAt };
        metadata[1] = new MetadataValue { NameID = Shader.PropertyToID("unity_WorldToObject"), Value = PerInstance | (uint)m_WorldToObjectAt };
        metadata[2] = new MetadataValue { NameID = Shader.PropertyToID("_BaseColor"), Value = PerInstance | (uint)m_ColorsAt };
        return metadata;
    }

    /// <summary>A batch of the instances in <paramref name="buffer"/> (a constant buffer through a
    /// window of the whole data).</summary>
    BatchID AddInstanceBatch(GraphicsBuffer buffer)
    {
        var metadata = Metadata();
        var id = BatchRendererGroup.BufferTarget == BatchBufferTarget.ConstantBuffer
            ? m_Brg.AddBatch(metadata, buffer.bufferHandle, 0, (uint)m_Bytes)
            : m_Brg.AddBatch(metadata, buffer.bufferHandle);
        metadata.Dispose();
        return id;
    }

    /// <summary>The instance data with every cube's colour replaced.</summary>
    float[] Recolored(Color color)
    {
        var data = (float[])m_Data.Clone();
        for (int i = 0; i < Cubes; i++)
        {
            int o = m_ColorsAt / 4 + i * 4;
            data[o] = color.r; data[o + 1] = color.g; data[o + 2] = color.b; data[o + 3] = color.a;
        }
        return data;
    }

    /// <summary>A batch removed and added again, a mesh unregistered by every owner and registered
    /// again, then the instance data changed between the two renders (the second draws the new
    /// colours), and another buffer swapped in for the batch.</summary>
    void Lifetime()
    {
        m_Brg.RemoveBatch(m_Batch);
        m_Batch = AddInstanceBatch(m_Buffer);
        Row("lifetime.batchAgain", m_Batch.value);
        m_Brg.UnregisterMesh(m_Cube);
        Row("lifetime.meshKept", m_Brg.GetRegisteredMesh(m_Cube) == m_CubeMesh);
        m_Brg.UnregisterMesh(m_Cube);
        Row("lifetime.meshGone", m_Brg.GetRegisteredMesh(m_Cube) == null);
        m_Cube = m_Brg.RegisterMesh(m_CubeMesh);
        Row("lifetime.meshAgain", m_Cube.value);
        m_BetweenRenders = () => m_Buffer.SetData(Recolored(new Color(0.9f, 0.1f, 0.1f, 1f)));
        Scenario("lifetime");
        RecordViews();
        m_BetweenRenders = null;
        var swap = NewBuffer(Recolored(new Color(0.1f, 0.2f, 0.9f, 1f)));
        m_Brg.SetBatchBuffer(m_Batch, swap.bufferHandle);
        Scenario("swap");
        RecordViews();
        m_Brg.SetBatchBuffer(m_Batch, m_Buffer.bufferHandle);
        swap.Dispose();
    }

    /// <summary>What the API refuses on the device, with the Editor's messages: AddBatch windows
    /// against the buffer target; then commands of an unknown mesh and of a material without DOTS
    /// instancing over two renders (not drawn).</summary>
    void Errors()
    {
        Application.logMessageReceived += Capture;
        try
        {
            var metadata = Metadata();
            if (BatchRendererGroup.BufferTarget == BatchBufferTarget.ConstantBuffer)
            {
                Row("errors.add.noWindow", m_Brg.AddBatch(metadata, m_Buffer.bufferHandle).value);
                Row("errors.add.unaligned", m_Brg.AddBatch(metadata, m_Buffer.bufferHandle, 16, 256).value);
                Row("errors.add.twiceMaxWindow", m_Brg.AddBatch(metadata, m_Buffer.bufferHandle, 0, 32768).value);
                Row("errors.add.overConstantBufferSize", m_Brg.AddBatch(metadata, m_Buffer.bufferHandle, 0, 65536 + 256).value);
            }
            else
            {
                Row("errors.add.window", m_Brg.AddBatch(metadata, m_Buffer.bufferHandle, 0, 256).value);
                Row("errors.add.offsetOnly", m_Brg.AddBatch(metadata, m_Buffer.bufferHandle, 256, 0).value);
            }
            metadata.Dispose();
            RecordLog("errors.add");
            var noDots = new Material(Shader.Find("Probe/NoDots"));
            m_NoDots = m_Brg.RegisterMaterial(noDots);
            // The Editor logs an error for each such command once per run, delivered after the
            // frame that drew them: a capture closed in the same frame sees them only by chance, so
            // nothing is recorded of them.
            Scenario("errors");
            RecordViews();
            m_Log.Clear();
        }
        finally
        {
            Application.logMessageReceived -= Capture;
        }
    }

    void Capture(string message, string stackTrace, LogType type)
    {
        // Unbound's own notes are not the Editor's.
        if (message.StartsWith("Unbound:", StringComparison.Ordinal)) return;
        m_Log.Add(type + ": " + message);
    }

    /// <summary>The messages logged since the last call, each with how many times.</summary>
    void RecordLog(string key)
    {
        var counts = new SortedDictionary<string, int>(StringComparer.Ordinal);
        foreach (var line in m_Log) counts[line] = counts.TryGetValue(line, out int n) ? n + 1 : 1;
        int i = 0;
        foreach (var pair in counts) Row(key + ".log" + i++, pair.Value + "x " + pair.Key);
        Row(key + ".logs", counts.Count);
        m_Log.Clear();
    }

    static Matrix4x4 InstanceMatrix(int i)
    {
        if (i < Cubes)
        {
            float x = -2.8f + i * 0.8f;
            var rotation = Quaternion.Euler(i * 11f, i * 23f, i * 7f);
            var scale = new Vector3(0.5f, 0.35f + 0.05f * i, 0.5f);
            return Matrix4x4.TRS(new Vector3(x, 0.2f, 1.5f), rotation, scale);
        }
        if (i < Cubes + Spheres)
        {
            int s = i - Cubes;
            return Matrix4x4.TRS(new Vector3(-0.6f + 1.2f * s, 1.9f, 0.5f), Quaternion.identity, Vector3.one * (0.4f + 0.2f * s));
        }
        if (i < Cubes + Spheres + Mirrored)
        {
            // Mirrored along x: front faces wind the other way.
            int k = i - Cubes - Spheres;
            return Matrix4x4.TRS(new Vector3(-1.8f + 3.6f * k, -0.9f, 0.5f), Quaternion.Euler(20f, 35f, 0f), new Vector3(-0.7f, 0.7f, 0.7f));
        }
        int m = i - Cubes - Spheres - Mirrored;
        return Matrix4x4.TRS(new Vector3(2.2f - 4.6f * m, 0.4f, 0.2f + 0.6f * m), Quaternion.identity, new Vector3(0.3f, 1.2f, 0.3f));
    }

    static Color InstanceColor(int i)
    {
        if (i >= Cubes + Spheres + Mirrored) return new Color(0.95f, 0.95f, 0.6f, 1f);
        if (i >= Cubes + Spheres) return new Color(0.9f, 0.3f, 0.8f, 1f);
        if (i >= Cubes) return i == Cubes ? new Color(0.1f, 0.9f, 0.3f, 1f) : new Color(1f, 0.8f, 0.1f, 1f);
        float t = i / (float)(Cubes - 1);
        return new Color(t, 0.3f + 0.4f * (1 - t), 1f - t, 1f);
    }

    static void Pack(float[] data, int at, Matrix4x4 m)
    {
        data[at + 0] = m.m00; data[at + 1] = m.m10; data[at + 2] = m.m20;
        data[at + 3] = m.m01; data[at + 4] = m.m11; data[at + 5] = m.m21;
        data[at + 6] = m.m02; data[at + 7] = m.m12; data[at + 8] = m.m22;
        data[at + 9] = m.m03; data[at + 10] = m.m13; data[at + 11] = m.m23;
    }

    /// <summary>The main light casts hard shadows in two cascades onto a ground plane; the range
    /// casts and receives shadows, and a second group takes light views alone. The sun's culling
    /// mask leaves out the pillar's layer (the sun does not light it), and the camera's leaves out a
    /// second pillar's.</summary>
    void Shadows()
    {
        m_Light = FindFirstObjectByType<Light>();
        var urp = GraphicsSettings.currentRenderPipeline as UniversalRenderPipelineAsset;
        int cascades = urp.shadowCascadeCount;
        urp.shadowCascadeCount = 2;
        m_Light.shadows = LightShadows.Hard;
        int lightMask = m_Light.cullingMask;
        m_Light.cullingMask = ~(1 << MaskedLayer);
        int cameraMask = m_Camera.cullingMask;
        m_Camera.cullingMask = ~(1 << CameraMaskedLayer);
        var ground = GameObject.CreatePrimitive(PrimitiveType.Plane);
        ground.transform.position = new Vector3(0f, -0.45f, 1.5f);
        ground.transform.localScale = new Vector3(0.8f, 1f, 0.5f);
        m_LightOnly = new BatchRendererGroup(OnPerformCulling, (IntPtr)2);
        m_LightOnly.SetEnabledViewTypes(new[] { BatchCullingViewType.Light });
        m_Shadows = true;
        Scenario("shadows");
        RecordViews();
        m_Shadows = false;
        m_LightOnly.Dispose();
        m_LightOnly = null;
        DestroyImmediate(ground);
        m_Light.shadows = LightShadows.None;
        m_Light.cullingMask = lightMask;
        m_Camera.cullingMask = cameraMask;
        urp.shadowCascadeCount = cascades;
    }

    /// <summary>A second camera, elsewhere, renders the group: its own culling and callback. Its
    /// culling mask leaves out the pillar's layer.</summary>
    void Cameras()
    {
        var second = new GameObject("Second Camera").AddComponent<Camera>();
        second.CopyFrom(m_Camera);
        second.transform.SetPositionAndRotation(new Vector3(3f, 2f, -4f), Quaternion.Euler(18f, -35f, 0f));
        second.fieldOfView = 50f;
        second.cullingMask = ~(1 << MaskedLayer);
        Scenario("cameras", second);
        RecordViews();
        DestroyImmediate(second.gameObject);
    }

    /// <summary>The renderer's Forward+ path, whose clustered light data (tiles, z-bins, the
    /// additional lights and reflection probes) URP binds as constant buffers, under six point
    /// and two spot lights: the group's commands beside the scene's ordinary Lit sphere
    /// (`forward_plus`), then the group drawing nothing and ordinary Lit cubes where its cubes
    /// were (`forward_plus_plain`).</summary>
    void ForwardPlus()
    {
        var urp = GraphicsSettings.currentRenderPipeline as UniversalRenderPipelineAsset;
        var renderer = (UniversalRendererData)urp.rendererDataList[0];
        var mode = renderer.renderingMode;
        renderer.renderingMode = RenderingMode.ForwardPlus;
        var added = new List<GameObject>();
        for (int i = 0; i < 8; i++)
        {
            var go = new GameObject("Forward+ Light " + i);
            var light = go.AddComponent<Light>();
            float t = i / 7f;
            light.color = Color.HSVToRGB(t, 0.8f, 1f);
            if (i < 6)
            {
                light.type = LightType.Point;
                go.transform.position = new Vector3(-3f + 1.2f * i, 0.9f - 0.3f * (i % 2), 0.6f);
                light.range = 2.2f;
                light.intensity = 1.5f;
            }
            else
            {
                light.type = LightType.Spot;
                go.transform.SetPositionAndRotation(new Vector3(i == 6 ? -1.5f : 1.5f, 2.5f, 0.8f), Quaternion.Euler(80f, 0f, 0f));
                light.range = 5f;
                light.spotAngle = 45f;
                light.intensity = 3f;
            }
            added.Add(go);
        }
        Scenario("forward_plus");
        RecordViews();
        m_NoCommands = true;
        var lit = Shader.Find("Universal Render Pipeline/Lit");
        for (int i = 0; i < Cubes; i++)
        {
            var cube = GameObject.CreatePrimitive(PrimitiveType.Cube);
            var m = InstanceMatrix(i);
            cube.transform.SetPositionAndRotation(m.GetPosition(), m.rotation);
            cube.transform.localScale = m.lossyScale;
            var material = new Material(lit);
            material.SetColor("_BaseColor", InstanceColor(i));
            cube.GetComponent<MeshRenderer>().sharedMaterial = material;
            added.Add(cube);
        }
        Scenario("forward_plus_plain");
        RecordViews();
        m_NoCommands = false;
        foreach (var go in added) DestroyImmediate(go);
        renderer.renderingMode = mode;
    }

    void RecordViews()
    {
        foreach (var pair in m_Views) Row(pair.Key, pair.Value);
        m_Views.Clear();
    }

    void Teardown()
    {
        if (m_Brg != null)
        {
            m_Brg.RemoveBatch(m_Batch);
            m_Brg.Dispose();
            m_Brg = null;
        }
        m_Buffer?.Dispose();
    }

    /// <summary>Renders the main camera twice into a 320x180 texture (the second render is the
    /// one recorded) and writes it as the scenario's image.</summary>
    void Scenario(string name, Camera camera = null)
    {
        m_Scenario = name;
        m_ViewCamera = camera ?? m_Camera;
        var target = new RenderTexture(Width, Height, 24, RenderTextureFormat.ARGB32);
        m_ViewCamera.targetTexture = target;
        for (m_Render = 1; m_Render <= 2; m_Render++)
        {
            m_Calls = 0;
            m_ViewCamera.Render();
            Row(name + ".r" + m_Render + ".calls", m_Calls);
            if (m_Render == 1) m_BetweenRenders?.Invoke();
        }
        RenderTexture.active = target;
        var texture = new Texture2D(Width, Height, TextureFormat.RGBA32, false);
        texture.ReadPixels(new Rect(0, 0, Width, Height), 0, 0);
        texture.Apply();
        RenderTexture.active = null;
        m_ViewCamera.targetTexture = null;
        target.Release();
        m_LastImage = texture;
        if (!string.IsNullOrEmpty(s_Out)) File.WriteAllBytes(Path.Combine(s_Out, name + ".png"), texture.EncodeToPNG());
    }

    /// <summary>A spot and a point light cast hard shadows (URP's additional light shadows turned
    /// on at run time; the sun casts none) onto a ground plane; the range casts and receives
    /// shadows, and a second group takes light views alone. Each light view's context names the
    /// light it is for.</summary>
    void LocalShadows()
    {
        var urp = (UniversalRenderPipelineAsset)GraphicsSettings.currentRenderPipeline;
        var supported = typeof(UniversalRenderPipelineAsset).GetField("m_AdditionalLightShadowsSupported", BindingFlags.NonPublic | BindingFlags.Instance);
        bool wasSupported = (bool)supported.GetValue(urp);
        supported.SetValue(urp, true);
        try
        {
            var spot = new GameObject("Local Shadow Spot").AddComponent<Light>();
            spot.type = LightType.Spot;
            spot.transform.SetPositionAndRotation(new Vector3(-0.5f, 2.5f, 0.2f), Quaternion.Euler(70f, 10f, 0f));
            spot.range = 6f;
            spot.spotAngle = 70f;
            spot.intensity = 3f;
            spot.shadows = LightShadows.Hard;
            var point = new GameObject("Local Shadow Point").AddComponent<Light>();
            point.type = LightType.Point;
            point.transform.position = new Vector3(1.2f, 1.2f, 0.4f);
            point.range = 4f;
            point.intensity = 2f;
            point.shadows = LightShadows.Hard;
            m_LocalLights = new[] { spot, point };
            var ground = GameObject.CreatePrimitive(PrimitiveType.Plane);
            ground.transform.position = new Vector3(0f, -0.45f, 1.5f);
            ground.transform.localScale = new Vector3(0.8f, 1f, 0.5f);
            m_LightOnly = new BatchRendererGroup(OnPerformCulling, (IntPtr)2);
            m_LightOnly.SetEnabledViewTypes(new[] { BatchCullingViewType.Light });
            m_Shadows = true;
            Scenario("local_shadows");
            RecordViews();
            m_Shadows = false;
            m_LightOnly.Dispose();
            m_LightOnly = null;
            m_LocalLights = null;
            DestroyImmediate(ground);
            DestroyImmediate(spot.gameObject);
            DestroyImmediate(point.gameObject);
        }
        finally
        {
            supported.SetValue(urp, wasSupported);
        }
    }

    /// <summary>The local_shadows scenario's lights, which its contexts name.</summary>
    Light[] m_LocalLights;

    // ---- sorting scenario (inserted into BrgProbe) ----

    /// <summary>The sorting scenario's batch: transparent quads (thin cubes facing the camera) and
    /// the commands' sorting positions and approximate depths.</summary>
    GraphicsBuffer m_SortBuffer;
    BatchID m_SortBatch;
    BatchMaterialID m_Transparent;
    Material m_TransparentMaterial;
    /// <summary>Per sorting instance: its place, colour and the sorting position its command gives.</summary>
    readonly List<Vector3> m_SortPlaces = new List<Vector3>();
    readonly List<Color> m_SortColors = new List<Color>();
    readonly List<Vector3> m_SortPositions = new List<Vector3>();
    /// <summary>The scenario's commands: first instance, instance count, flagged, approximate depth.</summary>
    readonly List<(int First, int Count, bool Flagged, int Depth)> m_SortCommands = new List<(int, int, bool, int)>();
    Texture2D m_LastImage;
    /// <summary>The c5 rows' approximate depths, around minus the blue renderer's distance (about
    /// 6.5) and minus its square (about 43).</summary>
    static readonly float[] s_ApproximateDepths = { -50f, -20f, -10f, -5f, -2f, 0f, 3f, 1000000f, -1000000f };
    /// <summary>The orthographic camera's c5 depths, around minus the blue renderer's view depth (6),
    /// minus its square (36) and minus the square of its distance (about 42 to 44); -5 and -7 do
    /// not separate the view depth from the plain distance (6.46 to 6.59).</summary>
    static readonly float[] s_OrthographicDepths = { -50f, -44f, -40f, -37f, -35f, -10f, -7f, -5f, -2f };

    static readonly Color SortGreen = new Color(0.1f, 0.9f, 0.2f, 0.5f), SortRed = new Color(0.95f, 0.1f, 0.1f, 0.5f),
        SortBlue = new Color(0.1f, 0.2f, 0.95f, 0.5f);

    /// <summary>A place in front of the camera: <paramref name="depth"/> along its view,
    /// <paramref name="x"/> and <paramref name="y"/> along its right and up axes.</summary>
    Vector3 Place(float x, float y, float depth)
    {
        var t = m_Camera.transform;
        return t.position + t.forward * depth + t.right * x + t.up * y;
    }

    int SortInstance(Vector3 place, Color color, Vector3 sortingPosition)
    {
        m_SortPlaces.Add(place);
        m_SortColors.Add(color);
        m_SortPositions.Add(sortingPosition);
        return m_SortPlaces.Count - 1;
    }

    /// <summary>Transparent BatchRendererGroup commands of overlapping half-transparent quads at
    /// one place, whose drawing order shows in the overlap's colour, with ordinary transparent
    /// renderers beside some (URP Unlit, alpha blended). Row 1, left to right:
    /// c1: two commands, green then red, flagged HasSortingPosition, green's position near the
    ///     camera, red's far;
    /// c2: the same unflagged, sortingPosition (an approximate depth) 1 for green, 1000 for red;
    /// c2b: the same with 1000 for green, 1 for red;
    /// c3: the same, both 0;
    /// c4: one flagged command of two instances, green (near) then red (far);
    /// c4b: the same with red (far) first;
    /// c4c: one unflagged command of two instances, green then red.
    /// Rows on the right: c5, an unflagged red command over an ordinary blue renderer at the same
    /// place, at distance D from the camera, the command's approximate depths
    /// <see cref="s_ApproximateDepths"/>; c6, a flagged red command whose position is 1 nearer, 1
    /// farther than the blue renderer; c7, one flagged command of two instances, red 1 nearer and
    /// green 1 farther than a blue renderer at the same place.</summary>
    void Sorting(string name, bool orthographic, float[] depths)
    {
        m_SortPlaces.Clear();
        m_SortColors.Clear();
        m_SortPositions.Clear();
        bool wasOrthographic = m_Camera.orthographic;
        float size = m_Camera.orthographicSize;
        if (orthographic)
        {
            // The quads' framing at their depth (6) as the perspective camera shows it.
            m_Camera.orthographic = true;
            m_Camera.orthographicSize = 6f * Mathf.Tan(0.5f * m_Camera.fieldOfView * Mathf.Deg2Rad);
        }
        var unlit = Shader.Find("Universal Render Pipeline/Unlit");
        var t = m_TransparentMaterial = new Material(unlit);
        // As URP's material validation sets an alpha-blended transparent surface.
        t.SetFloat("_Surface", 1f);
        t.SetFloat("_Blend", 0f);
        t.SetFloat("_SrcBlend", (float)BlendMode.SrcAlpha);
        t.SetFloat("_DstBlend", (float)BlendMode.OneMinusSrcAlpha);
        t.SetFloat("_SrcBlendAlpha", (float)BlendMode.One);
        t.SetFloat("_DstBlendAlpha", (float)BlendMode.OneMinusSrcAlpha);
        t.SetFloat("_ZWrite", 0f);
        t.EnableKeyword("_SURFACE_TYPE_TRANSPARENT");
        t.SetOverrideTag("RenderType", "Transparent");
        t.renderQueue = (int)RenderQueue.Transparent;
        t.SetShaderPassEnabled("DepthOnly", false);
        t.SetShaderPassEnabled("ShadowCaster", false);
        t.SetColor("_BaseColor", Color.white);
        m_Transparent = m_Brg.RegisterMaterial(t);
        Row(name + ".ids.material", m_Transparent.value);

        const float Depth = 6f;
        var fwd = m_Camera.transform.forward;
        var added = new List<GameObject>();
        void Pair(float x, bool flagged, int greenDepth, int redDepth)
        {
            var p = Place(x, 1.1f, Depth);
            int g = SortInstance(p, SortGreen, p - fwd * 3f);
            SortInstance(p, SortRed, p + fwd * 10f);
            m_SortCommands.Add((g, 1, flagged, greenDepth));
            m_SortCommands.Add((g + 1, 1, flagged, redDepth));
        }
        Pair(-3.2f, true, 0, 0);
        Pair(-2.4f, false, 1, 1000);
        Pair(-1.6f, false, 1000, 1);
        Pair(-0.8f, false, 0, 0);
        void Instances(float x, bool flagged, bool redFirst)
        {
            var p = Place(x, 1.1f, Depth);
            int first = redFirst ? SortInstance(p, SortRed, p + fwd * 10f) : SortInstance(p, SortGreen, p - fwd * 3f);
            if (redFirst) SortInstance(p, SortGreen, p - fwd * 3f);
            else SortInstance(p, SortRed, p + fwd * 10f);
            m_SortCommands.Add((first, 2, flagged, 0));
        }
        Instances(0f, true, false);
        Instances(0.8f, true, true);
        Instances(1.6f, false, false);
        GameObject Blue(Vector3 place)
        {
            var go = GameObject.CreatePrimitive(PrimitiveType.Cube);
            DestroyImmediate(go.GetComponent<Collider>());
            go.transform.SetPositionAndRotation(place, m_Camera.transform.rotation);
            go.transform.localScale = new Vector3(0.5f, 0.25f, 0.02f);
            var material = new Material(t);
            material.SetColor("_BaseColor", SortBlue);
            go.GetComponent<MeshRenderer>().sharedMaterial = material;
            added.Add(go);
            return go;
        }
        float[] rows = { 1.3f, 1f, 0.65f, 0.35f, 0f, -0.35f, -0.65f, -1f, -1.3f };
        for (int r = 0; r < rows.Length; r++)
        {
            var p = Place(2.4f, rows[r], Depth);
            float d = (p - m_Camera.transform.position).magnitude;
            Blue(p);
            float depth = depths[r];
            int i = SortInstance(p, SortRed, p);
            m_SortCommands.Add((i, 1, false, (int)depth));
            Row(name + ".c5.r" + r + ".approximateDepth", (int)depth);
            Row(name + ".c5.r" + r + ".distance", Round(d));
        }
        for (int r = 0; r < 2; r++)
        {
            var p = Place(3.2f, rows[r], Depth);
            Blue(p);
            int i = SortInstance(p, SortRed, p + fwd * (r == 0 ? -1f : 1f));
            m_SortCommands.Add((i, 1, true, 0));
        }

        {
            // c7: one flagged command of two instances, red 1 nearer and green 1 farther than an
            // ordinary blue renderer at the same place.
            var p = Place(3.2f, rows[4], Depth);
            Blue(p);
            int first = SortInstance(p, SortRed, p - fwd);
            SortInstance(p, SortGreen, p + fwd);
            m_SortCommands.Add((first, 2, true, 0));
        }

        // The batch: a zeroed block, then matrices and colours per instance.
        int n = m_SortPlaces.Count;
        int objectToWorld = SizeOfPackedMatrix * 2, worldToObject = objectToWorld + SizeOfPackedMatrix * n, colors = worldToObject + SizeOfPackedMatrix * n;
        int bytes = (colors + SizeOfFloat4 * n + 255) / 256 * 256;
        var data = new float[bytes / 4];
        for (int i = 0; i < n; i++)
        {
            var m = Matrix4x4.TRS(m_SortPlaces[i], m_Camera.transform.rotation, new Vector3(0.5f, 0.25f, 0.02f));
            Pack(data, objectToWorld / 4 + i * 12, m);
            Pack(data, worldToObject / 4 + i * 12, m.inverse);
            var c = m_SortColors[i];
            int o = colors / 4 + i * 4;
            data[o] = c.r; data[o + 1] = c.g; data[o + 2] = c.b; data[o + 3] = c.a;
        }
        m_SortBuffer = BatchRendererGroup.BufferTarget == BatchBufferTarget.ConstantBuffer
            ? new GraphicsBuffer(GraphicsBuffer.Target.Constant, bytes / 16, 16)
            : new GraphicsBuffer(GraphicsBuffer.Target.Raw, bytes / 4, 4);
        m_SortBuffer.SetData(data);
        var metadata = new NativeArray<MetadataValue>(3, Allocator.Temp);
        metadata[0] = new MetadataValue { NameID = Shader.PropertyToID("unity_ObjectToWorld"), Value = PerInstance | (uint)objectToWorld };
        metadata[1] = new MetadataValue { NameID = Shader.PropertyToID("unity_WorldToObject"), Value = PerInstance | (uint)worldToObject };
        metadata[2] = new MetadataValue { NameID = Shader.PropertyToID("_BaseColor"), Value = PerInstance | (uint)colors };
        m_SortBatch = BatchRendererGroup.BufferTarget == BatchBufferTarget.ConstantBuffer
            ? m_Brg.AddBatch(metadata, m_SortBuffer.bufferHandle, 0, (uint)bytes)
            : m_Brg.AddBatch(metadata, m_SortBuffer.bufferHandle);
        metadata.Dispose();

        Scenario(name);
        RecordViews();
        // The colour at each command's first quad's centre (the overlaps show the drawing order),
        // projected as the 320x180 target renders it.
        var target = RenderTexture.GetTemporary(Width, Height, 24);
        m_Camera.targetTexture = target;
        for (int c = 0; c < m_SortCommands.Count; c++)
        {
            var place = m_SortPlaces[m_SortCommands[c].First];
            var v = m_Camera.WorldToViewportPoint(place);
            var pixel = m_LastImage.GetPixel((int)(v.x * Width), (int)(v.y * Height));
            Row(name + ".command" + c + ".pixel", new double[] { Math.Round(pixel.r, 3), Math.Round(pixel.g, 3), Math.Round(pixel.b, 3) });
        }
        m_Camera.targetTexture = null;
        RenderTexture.ReleaseTemporary(target);
        foreach (var go in added) DestroyImmediate(go);
        m_Brg.RemoveBatch(m_SortBatch);
        m_SortBuffer.Dispose();
        m_SortCommands.Clear();
        m_Camera.orthographic = wasOrthographic;
        m_Camera.orthographicSize = size;
    }

    /// <summary>The sorting scenario's commands (camera views only; one range).</summary>
    void SortingCommands(BatchCullingOutputDrawCommands* commands)
    {
        int count = m_SortCommands.Count, instances = m_SortPlaces.Count;
        int alignment = UnsafeUtility.AlignOf<long>();
        commands->drawCommands = (BatchDrawCommand*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawCommand>() * count, alignment, Allocator.TempJob);
        commands->drawRanges = (BatchDrawRange*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawRange>(), alignment, Allocator.TempJob);
        commands->visibleInstances = (int*)UnsafeUtility.Malloc(instances * sizeof(int), alignment, Allocator.TempJob);
        commands->instanceSortingPositions = (float*)UnsafeUtility.Malloc(instances * 3 * sizeof(float), alignment, Allocator.TempJob);
        commands->instanceSortingPositionFloatCount = instances * 3;
        commands->drawCommandPickingInstanceIDs = null;
        commands->drawCommandCount = count;
        commands->drawRangeCount = 1;
        commands->visibleInstanceCount = instances;
        for (int i = 0; i < instances; i++)
        {
            commands->visibleInstances[i] = i;
            var s = m_SortPositions[i];
            commands->instanceSortingPositions[3 * i] = s.x;
            commands->instanceSortingPositions[3 * i + 1] = s.y;
            commands->instanceSortingPositions[3 * i + 2] = s.z;
        }
        for (int c = 0; c < count; c++)
        {
            var (first, n, flagged, depth) = m_SortCommands[c];
            commands->drawCommands[c] = new BatchDrawCommand
            {
                visibleOffset = (uint)first, visibleCount = (uint)n, batchID = m_SortBatch, materialID = m_Transparent, meshID = m_Cube,
                submeshIndex = 0, splitVisibilityMask = 0xff,
                flags = flagged ? BatchDrawCommandFlags.HasSortingPosition : BatchDrawCommandFlags.None,
                sortingPosition = flagged ? first * 3 : depth,
            };
        }
        commands->drawRanges[0] = new BatchDrawRange
        {
            drawCommandsType = BatchDrawCommandType.Direct, drawCommandsBegin = 0, drawCommandsCount = (uint)count,
            filterSettings = new BatchFilterSettings { renderingLayerMask = 0xffffffff },
        };
    }

    // ---- split_masks scenario (inserted into BrgProbe) ----

    /// <summary>The split_masks scenario's pillars: place, scale and splitVisibilityMask.</summary>
    static readonly (Vector3 Place, Vector3 Scale, ushort Mask)[] s_MaskPillars =
    {
        (new Vector3(-2.4f, 0.3f, 1f), new Vector3(0.3f, 1.5f, 0.3f), 0x1),
        (new Vector3(-0.8f, 0.3f, 1f), new Vector3(0.3f, 1.5f, 0.3f), 0x2),
        (new Vector3(0.8f, 0.3f, 1f), new Vector3(0.3f, 1.5f, 0.3f), 0x0),
        (new Vector3(2.4f, 0.3f, 1f), new Vector3(0.3f, 1.5f, 0.3f), 0x3),
    };
    GraphicsBuffer m_MaskBuffer;
    BatchID m_MaskBatch;

    /// <summary>The sun casts hard shadows in two cascades (URP's split at a quarter of the 50
    /// unit shadow distance) onto a large ground; pillars near the camera (their shadows in the
    /// first cascade, or with the split at <paramref name="cascadeSplit"/> in the second) are drawn
    /// by commands whose splitVisibilityMask is 1, 2, 0 and 3. Records each pillar's colour and the ground's where
    /// its shadow falls.</summary>
    void SplitMasks(string name, float cascadeSplit)
    {
        m_Light = FindFirstObjectByType<Light>();
        var urp = GraphicsSettings.currentRenderPipeline as UniversalRenderPipelineAsset;
        int cascades = urp.shadowCascadeCount;
        float split = urp.cascade2Split;
        urp.shadowCascadeCount = 2;
        urp.cascade2Split = cascadeSplit;
        m_Light.shadows = LightShadows.Hard;
        var ground = GameObject.CreatePrimitive(PrimitiveType.Plane);
        ground.transform.position = new Vector3(0f, -0.45f, 15f);
        ground.transform.localScale = new Vector3(4f, 1f, 4f);

        int n = s_MaskPillars.Length;
        int objectToWorld = SizeOfPackedMatrix * 2, worldToObject = objectToWorld + SizeOfPackedMatrix * n, colors = worldToObject + SizeOfPackedMatrix * n;
        int bytes = (colors + SizeOfFloat4 * n + 255) / 256 * 256;
        var data = new float[bytes / 4];
        for (int i = 0; i < n; i++)
        {
            var m = Matrix4x4.TRS(s_MaskPillars[i].Place, Quaternion.identity, s_MaskPillars[i].Scale);
            Pack(data, objectToWorld / 4 + i * 12, m);
            Pack(data, worldToObject / 4 + i * 12, m.inverse);
            int o = colors / 4 + i * 4;
            data[o] = 0.95f; data[o + 1] = 0.85f; data[o + 2] = 0.3f; data[o + 3] = 1f;
        }
        m_MaskBuffer = BatchRendererGroup.BufferTarget == BatchBufferTarget.ConstantBuffer
            ? new GraphicsBuffer(GraphicsBuffer.Target.Constant, bytes / 16, 16)
            : new GraphicsBuffer(GraphicsBuffer.Target.Raw, bytes / 4, 4);
        m_MaskBuffer.SetData(data);
        var metadata = new NativeArray<MetadataValue>(3, Allocator.Temp);
        metadata[0] = new MetadataValue { NameID = Shader.PropertyToID("unity_ObjectToWorld"), Value = PerInstance | (uint)objectToWorld };
        metadata[1] = new MetadataValue { NameID = Shader.PropertyToID("unity_WorldToObject"), Value = PerInstance | (uint)worldToObject };
        metadata[2] = new MetadataValue { NameID = Shader.PropertyToID("_BaseColor"), Value = PerInstance | (uint)colors };
        m_MaskBatch = BatchRendererGroup.BufferTarget == BatchBufferTarget.ConstantBuffer
            ? m_Brg.AddBatch(metadata, m_MaskBuffer.bufferHandle, 0, (uint)bytes)
            : m_Brg.AddBatch(metadata, m_MaskBuffer.bufferHandle);
        metadata.Dispose();

        Scenario(name);
        RecordViews();
        // Each pillar's colour at its centre and the ground's where its centre's shadow falls,
        // projected as the 320x180 target renders it.
        var target = RenderTexture.GetTemporary(Width, Height, 24);
        m_Camera.targetTexture = target;
        var toGround = m_Light.transform.forward;
        for (int i = 0; i < n; i++)
        {
            var (place, scale, mask) = s_MaskPillars[i];
            // The shadow of a point near the pillar's top, which falls beside the pillar.
            var top = place + Vector3.up * (scale.y * 0.4f);
            var shadow = top + toGround * ((top.y + 0.45f) / -toGround.y);
            Row(name + ".p" + i + ".mask", (int)mask);
            Row(name + ".p" + i + ".body", Pixel(place));
            Row(name + ".p" + i + ".shadow", Pixel(shadow));
        }
        m_Camera.targetTexture = null;
        RenderTexture.ReleaseTemporary(target);

        m_Brg.RemoveBatch(m_MaskBatch);
        m_MaskBuffer.Dispose();
        DestroyImmediate(ground);
        m_Light.shadows = LightShadows.None;
        urp.shadowCascadeCount = cascades;
        urp.cascade2Split = split;
    }

    /// <summary>The last scenario image's colour at a world point (the camera's target set).</summary>
    double[] Pixel(Vector3 world)
    {
        var v = m_Camera.WorldToViewportPoint(world);
        var pixel = m_LastImage.GetPixel((int)(v.x * Width), (int)(v.y * Height));
        return new double[] { Math.Round(pixel.r, 3), Math.Round(pixel.g, 3), Math.Round(pixel.b, 3) };
    }

    /// <summary>The split_masks scenario's commands, in camera and light views alike: one range
    /// casting and receiving shadows, a command per pillar with its mask.</summary>
    void SplitMaskCommands(BatchCullingOutputDrawCommands* commands)
    {
        int n = s_MaskPillars.Length;
        int alignment = UnsafeUtility.AlignOf<long>();
        commands->drawCommands = (BatchDrawCommand*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawCommand>() * n, alignment, Allocator.TempJob);
        commands->drawRanges = (BatchDrawRange*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawRange>(), alignment, Allocator.TempJob);
        commands->visibleInstances = (int*)UnsafeUtility.Malloc(n * sizeof(int), alignment, Allocator.TempJob);
        commands->instanceSortingPositions = null;
        commands->instanceSortingPositionFloatCount = 0;
        commands->drawCommandPickingInstanceIDs = null;
        commands->drawCommandCount = n;
        commands->drawRangeCount = 1;
        commands->visibleInstanceCount = n;
        for (int i = 0; i < n; i++)
        {
            commands->visibleInstances[i] = i;
            commands->drawCommands[i] = new BatchDrawCommand
            {
                visibleOffset = (uint)i, visibleCount = 1, batchID = m_MaskBatch, materialID = m_Lit, meshID = m_Cube,
                submeshIndex = 0, splitVisibilityMask = s_MaskPillars[i].Mask, flags = BatchDrawCommandFlags.None,
            };
        }
        commands->drawRanges[0] = new BatchDrawRange
        {
            drawCommandsType = BatchDrawCommandType.Direct, drawCommandsBegin = 0, drawCommandsCount = (uint)n,
            filterSettings = new BatchFilterSettings { renderingLayerMask = 0xffffffff, shadowCastingMode = ShadowCastingMode.On, receiveShadows = true },
        };
    }

    /// <summary>The lightmap_arrays scenario's cubes: the command's flags, its material (0: Lit
    /// with LIGHTMAP_ON and the lightmap arrays, 1: the arrays without the keyword, 2: LIGHTMAP_ON
    /// and DIRLIGHTMAP_COMBINED with a direction array), the instance's array slice
    /// (unity_LightmapIndex.x) and unity_LightmapST (a zero scale samples the texel its offset
    /// names; the last cube's scale reads its lightmap UVs).</summary>
    static readonly (BatchDrawCommandFlags Flags, int Material, int Slice, Vector4 St)[] s_LightmapCubes =
    {
        (BatchDrawCommandFlags.IsLightMapped, 0, 0, new Vector4(0f, 0f, 0.75f, 0.75f)),
        (BatchDrawCommandFlags.IsLightMapped, 0, 1, new Vector4(0f, 0f, 0.25f, 0.25f)),
        (BatchDrawCommandFlags.IsLightMapped, 0, 2, new Vector4(0f, 0f, 0.75f, 0.75f)),
        (BatchDrawCommandFlags.None, 0, 1, new Vector4(0f, 0f, 0.75f, 0.75f)),
        (BatchDrawCommandFlags.IsLightMapped, 1, 0, new Vector4(0f, 0f, 0.75f, 0.75f)),
        (BatchDrawCommandFlags.IsLightMapped, 2, 1, new Vector4(0f, 0f, 0.75f, 0.75f)),
        (BatchDrawCommandFlags.None, 1, 2, new Vector4(0f, 0f, 0.75f, 0.75f)),
        (BatchDrawCommandFlags.IsLightMapped, 0, 2, new Vector4(0.5f, 0.5f, 0.25f, 0.25f)),
    };
    GraphicsBuffer m_LightmapBuffer;
    BatchID m_LightmapBatch;
    readonly BatchMaterialID[] m_LightmapMaterials = new BatchMaterialID[3];

    /// <summary>A 2x2 array of three slices, slice s texel (x, y) a colour of its own, each
    /// channel at most 0.6 with alpha 0.25 (non-saturated whatever the lightmap encoding).</summary>
    static Texture2DArray LightmapArray(bool directions)
    {
        var array = new Texture2DArray(2, 2, 3, TextureFormat.RGBAHalf, false, true) { filterMode = FilterMode.Bilinear, wrapMode = TextureWrapMode.Clamp };
        for (int s = 0; s < 3; s++)
        {
            var texels = new Color[4];
            for (int t = 0; t < 4; t++)
            {
                float bright = 0.2f + 0.4f * t / 3f;
                texels[t] = directions
                    ? new Color(0.5f, 0.5f, 0.1f + 0.1f * s, 0.8f)
                    : new Color(s == 0 ? bright : 0.1f, s == 1 ? bright : 0.1f, s == 2 ? bright : 0.1f, 0.25f);
            }
            array.SetPixels(texels, s);
        }
        array.Apply(false);
        return array;
    }

    /// <summary>Lightmap texture arrays as Entities Graphics draws them: a lightmapped material is
    /// a copy of Lit with LIGHTMAP_ON (and DIRLIGHTMAP_COMBINED for directional lightmaps) and
    /// unity_Lightmaps, unity_LightmapsInd and unity_ShadowMasks set, its commands flagged
    /// IsLightMapped without UseLegacyLightmapsKeyword and each instance's unity_LightmapIndex
    /// and unity_LightmapST in the batch. Controls: a command without the flag, a material
    /// without the keyword. Records each cube's colour at its centre.</summary>
    void LightmapArrays()
    {
        const string name = "lightmap_arrays";
        int n = s_LightmapCubes.Length;
        int objectToWorld = SizeOfPackedMatrix * 2, worldToObject = objectToWorld + SizeOfPackedMatrix * n, colors = worldToObject + SizeOfPackedMatrix * n;
        int st = colors + SizeOfFloat4 * n, index = st + SizeOfFloat4 * n;
        int bytes = (index + SizeOfFloat4 * n + 255) / 256 * 256;
        var data = new float[bytes / 4];
        for (int i = 0; i < n; i++)
        {
            var m = LightmapCube(i);
            Pack(data, objectToWorld / 4 + i * 12, m);
            Pack(data, worldToObject / 4 + i * 12, m.inverse);
            int o = colors / 4 + i * 4;
            data[o] = 0.8f; data[o + 1] = 0.8f; data[o + 2] = 0.8f; data[o + 3] = 1f;
            var v = s_LightmapCubes[i].St;
            o = st / 4 + i * 4;
            data[o] = v.x; data[o + 1] = v.y; data[o + 2] = v.z; data[o + 3] = v.w;
            data[index / 4 + i * 4] = s_LightmapCubes[i].Slice;
        }
        m_LightmapBuffer = BatchRendererGroup.BufferTarget == BatchBufferTarget.ConstantBuffer
            ? new GraphicsBuffer(GraphicsBuffer.Target.Constant, bytes / 16, 16)
            : new GraphicsBuffer(GraphicsBuffer.Target.Raw, bytes / 4, 4);
        m_LightmapBuffer.SetData(data);
        var metadata = new NativeArray<MetadataValue>(5, Allocator.Temp);
        metadata[0] = new MetadataValue { NameID = Shader.PropertyToID("unity_ObjectToWorld"), Value = PerInstance | (uint)objectToWorld };
        metadata[1] = new MetadataValue { NameID = Shader.PropertyToID("unity_WorldToObject"), Value = PerInstance | (uint)worldToObject };
        metadata[2] = new MetadataValue { NameID = Shader.PropertyToID("_BaseColor"), Value = PerInstance | (uint)colors };
        metadata[3] = new MetadataValue { NameID = Shader.PropertyToID("unity_LightmapST"), Value = PerInstance | (uint)st };
        metadata[4] = new MetadataValue { NameID = Shader.PropertyToID("unity_LightmapIndex"), Value = PerInstance | (uint)index };
        m_LightmapBatch = BatchRendererGroup.BufferTarget == BatchBufferTarget.ConstantBuffer
            ? m_Brg.AddBatch(metadata, m_LightmapBuffer.bufferHandle, 0, (uint)bytes)
            : m_Brg.AddBatch(metadata, m_LightmapBuffer.bufferHandle);
        metadata.Dispose();

        var lightmaps = LightmapArray(false);
        var directions = LightmapArray(true);
        var lit = Shader.Find("Universal Render Pipeline/Lit");
        var made = new Material[3];
        for (int k = 0; k < 3; k++)
        {
            var material = made[k] = new Material(lit);
            material.SetColor("_BaseColor", Color.white);
            if (k != 1) material.EnableKeyword("LIGHTMAP_ON");
            if (k == 2) material.EnableKeyword("DIRLIGHTMAP_COMBINED");
            material.SetTexture("unity_Lightmaps", lightmaps);
            material.SetTexture("unity_LightmapsInd", directions);
            material.SetTexture("unity_ShadowMasks", lightmaps);
            m_LightmapMaterials[k] = m_Brg.RegisterMaterial(material);
        }

        Scenario(name);
        RecordViews();
        // Each cube's colour at its centre, projected as the 320x180 target renders it.
        var target = RenderTexture.GetTemporary(Width, Height, 24);
        m_Camera.targetTexture = target;
        for (int i = 0; i < n; i++) Row(name + ".c" + i + ".body", Pixel(LightmapCube(i).GetPosition()));
        m_Camera.targetTexture = null;
        RenderTexture.ReleaseTemporary(target);

        m_Brg.RemoveBatch(m_LightmapBatch);
        m_LightmapBuffer.Dispose();
        for (int k = 0; k < 3; k++)
        {
            m_Brg.UnregisterMaterial(m_LightmapMaterials[k]);
            DestroyImmediate(made[k]);
        }
        DestroyImmediate(lightmaps);
        DestroyImmediate(directions);
    }

    /// <summary>The lightmap_arrays scenario's cube i: a row across the view above the scene's
    /// sphere, turned a little.</summary>
    static Matrix4x4 LightmapCube(int i) =>
        Matrix4x4.TRS(new Vector3(-2.8f + i * 0.8f, 1.1f, 1.5f), Quaternion.Euler(0f, 25f, 0f), new Vector3(0.6f, 0.6f, 0.6f));

    /// <summary>The lightmap_arrays scenario's commands, one per cube in one range.</summary>
    void LightmapCommands(BatchCullingOutputDrawCommands* commands)
    {
        int n = s_LightmapCubes.Length;
        int alignment = UnsafeUtility.AlignOf<long>();
        commands->drawCommands = (BatchDrawCommand*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawCommand>() * n, alignment, Allocator.TempJob);
        commands->drawRanges = (BatchDrawRange*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawRange>(), alignment, Allocator.TempJob);
        commands->visibleInstances = (int*)UnsafeUtility.Malloc(n * sizeof(int), alignment, Allocator.TempJob);
        commands->instanceSortingPositions = null;
        commands->instanceSortingPositionFloatCount = 0;
        commands->drawCommandPickingInstanceIDs = null;
        commands->drawCommandCount = n;
        commands->drawRangeCount = 1;
        commands->visibleInstanceCount = n;
        for (int i = 0; i < n; i++)
        {
            commands->visibleInstances[i] = i;
            commands->drawCommands[i] = new BatchDrawCommand
            {
                visibleOffset = (uint)i, visibleCount = 1, batchID = m_LightmapBatch, materialID = m_LightmapMaterials[s_LightmapCubes[i].Material], meshID = m_Cube,
                submeshIndex = 0, splitVisibilityMask = 0xff, flags = s_LightmapCubes[i].Flags,
            };
        }
        commands->drawRanges[0] = new BatchDrawRange
        {
            drawCommandsType = BatchDrawCommandType.Direct, drawCommandsBegin = 0, drawCommandsCount = (uint)n,
            filterSettings = new BatchFilterSettings { renderingLayerMask = 0xffffffff },
        };
    }

    /// <summary>The motion_header scenario's commands: a range's motion mode and the command's
    /// HasMotion flag.</summary>
    static readonly (MotionVectorGenerationMode Mode, bool HasMotion)[] s_MotionCommands =
    {
        (MotionVectorGenerationMode.Camera, false), (MotionVectorGenerationMode.Camera, true),
        (MotionVectorGenerationMode.Object, false), (MotionVectorGenerationMode.Object, true),
        (MotionVectorGenerationMode.ForceNoMotion, false), (MotionVectorGenerationMode.ForceNoMotion, true),
    };
    GraphicsBuffer m_MotionBuffer;
    BatchID m_MotionBatch;
    BatchMaterialID m_MotionMaterial;

    /// <summary>The motion_header scenario's square i: a row across the view in front of the scene.</summary>
    static Matrix4x4 MotionSquare(int i) =>
        Matrix4x4.TRS(new Vector3(-3.0f + i * 1.0f, 1.6f, -2f), Quaternion.identity, Vector3.one * 0.6f);

    /// <summary>The per-draw header's motion flags: a procedural square per command of
    /// Probe/DotsProcedural showing them (_Show 3: red 0 for zero motion, green 0 for camera
    /// motion), each in a range of its own motion mode, with and without HasMotion. Records each
    /// square's colour at its middle.</summary>
    void MotionHeader()
    {
        const string name = "motion_header";
        int n = s_MotionCommands.Length;
        int objectToWorld = SizeOfPackedMatrix * 2, worldToObject = objectToWorld + SizeOfPackedMatrix * n, colors = worldToObject + SizeOfPackedMatrix * n;
        int bytes = (colors + SizeOfFloat4 * n + 255) / 256 * 256;
        var data = new float[bytes / 4];
        for (int i = 0; i < n; i++)
        {
            var m = MotionSquare(i);
            Pack(data, objectToWorld / 4 + i * 12, m);
            Pack(data, worldToObject / 4 + i * 12, m.inverse);
            int o = colors / 4 + i * 4;
            data[o] = 1f; data[o + 1] = 1f; data[o + 2] = 1f; data[o + 3] = 1f;
        }
        bool constant = BatchRendererGroup.BufferTarget == BatchBufferTarget.ConstantBuffer;
        m_MotionBuffer = constant ? new GraphicsBuffer(GraphicsBuffer.Target.Constant, bytes / 16, 16) : new GraphicsBuffer(GraphicsBuffer.Target.Raw, bytes / 4, 4);
        m_MotionBuffer.SetData(data);
        var metadata = new NativeArray<MetadataValue>(3, Allocator.Temp);
        metadata[0] = new MetadataValue { NameID = Shader.PropertyToID("unity_ObjectToWorld"), Value = PerInstance | (uint)objectToWorld };
        metadata[1] = new MetadataValue { NameID = Shader.PropertyToID("unity_WorldToObject"), Value = PerInstance | (uint)worldToObject };
        metadata[2] = new MetadataValue { NameID = Shader.PropertyToID("_BaseColor"), Value = PerInstance | (uint)colors };
        m_MotionBatch = constant ? m_Brg.AddBatch(metadata, m_MotionBuffer.bufferHandle, 0, (uint)bytes) : m_Brg.AddBatch(metadata, m_MotionBuffer.bufferHandle);
        metadata.Dispose();
        var material = new Material(Shader.Find("Probe/DotsProcedural"));
        material.SetFloat("_Expand", 1f);
        material.SetFloat("_Show", 3f);
        m_MotionMaterial = m_Brg.RegisterMaterial(material);

        Scenario(name);
        var target = RenderTexture.GetTemporary(Width, Height, 24);
        m_Camera.targetTexture = target;
        for (int i = 0; i < n; i++) Row(name + ".c" + i + ".color", Pixel(MotionSquare(i).MultiplyPoint(new Vector3(0.5f, 0.5f, 0f))));
        m_Camera.targetTexture = null;
        RenderTexture.ReleaseTemporary(target);

        m_Brg.RemoveBatch(m_MotionBatch);
        m_MotionBuffer.Dispose();
        m_Brg.UnregisterMaterial(m_MotionMaterial);
        DestroyImmediate(material);
    }

    /// <summary>The motion_header scenario's commands: one procedural square each, in a range of
    /// its own motion mode.</summary>
    void MotionCommands(BatchCullingOutputDrawCommands* commands)
    {
        int n = s_MotionCommands.Length;
        int alignment = UnsafeUtility.AlignOf<long>();
        commands->proceduralDrawCommands = (BatchDrawCommandProcedural*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawCommandProcedural>() * n, alignment, Allocator.TempJob);
        commands->drawRanges = (BatchDrawRange*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawRange>() * n, alignment, Allocator.TempJob);
        commands->visibleInstances = (int*)UnsafeUtility.Malloc(n * sizeof(int), alignment, Allocator.TempJob);
        commands->drawCommands = null;
        commands->instanceSortingPositions = null;
        commands->instanceSortingPositionFloatCount = 0;
        commands->drawCommandPickingInstanceIDs = null;
        commands->drawCommandCount = 0;
        commands->proceduralDrawCommandCount = n;
        commands->visibleInstanceCount = n;
        commands->drawRangeCount = n;
        for (int i = 0; i < n; i++)
        {
            commands->visibleInstances[i] = i;
            commands->proceduralDrawCommands[i] = new BatchDrawCommandProcedural
            {
                flags = s_MotionCommands[i].HasMotion ? BatchDrawCommandFlags.HasMotion : BatchDrawCommandFlags.None,
                batchID = m_MotionBatch, materialID = m_MotionMaterial, splitVisibilityMask = 0xff,
                visibleOffset = (uint)i, visibleCount = 1, topology = MeshTopology.Triangles, elementCount = 6,
            };
            commands->drawRanges[i] = new BatchDrawRange
            {
                drawCommandsType = BatchDrawCommandType.Procedural, drawCommandsBegin = (uint)i, drawCommandsCount = 1,
                filterSettings = new BatchFilterSettings { renderingLayerMask = 0xffffffff, motionMode = s_MotionCommands[i].Mode },
            };
        }
    }

    /// <summary>The gpu_written scenario's instances and how many of them the kernel colours.</summary>
    const int GpuCubes = 8, GpuColored = 4;
    GraphicsBuffer m_GpuBuffer;
    BatchID m_GpuBatch;

    /// <summary>Instance data a compute shader writes, as Entities Graphics uploads it: a raw
    /// buffer (given to AddBatch with a window where the device reads constant buffers) holding
    /// the matrices and a grey colour per cube from SetData, then a kernel
    /// (Assets/Shaders/Resources/BrgWrite.compute) writes the first four cubes' colours. Records
    /// each cube's colour at its centre.</summary>
    void GpuWritten()
    {
        const string name = "gpu_written";
        int n = GpuCubes;
        int objectToWorld = SizeOfPackedMatrix * 2, worldToObject = objectToWorld + SizeOfPackedMatrix * n, colors = worldToObject + SizeOfPackedMatrix * n;
        int bytes = (colors + SizeOfFloat4 * n + 255) / 256 * 256;
        var data = new float[bytes / 4];
        for (int i = 0; i < n; i++)
        {
            var m = LightmapCube(i);
            Pack(data, objectToWorld / 4 + i * 12, m);
            Pack(data, worldToObject / 4 + i * 12, m.inverse);
            int o = colors / 4 + i * 4;
            data[o] = 0.4f; data[o + 1] = 0.45f; data[o + 2] = 0.5f; data[o + 3] = 1f;
        }
        m_GpuBuffer = new GraphicsBuffer(GraphicsBuffer.Target.Raw, bytes / 4, 4);
        m_GpuBuffer.SetData(data);
        var metadata = new NativeArray<MetadataValue>(3, Allocator.Temp);
        metadata[0] = new MetadataValue { NameID = Shader.PropertyToID("unity_ObjectToWorld"), Value = PerInstance | (uint)objectToWorld };
        metadata[1] = new MetadataValue { NameID = Shader.PropertyToID("unity_WorldToObject"), Value = PerInstance | (uint)worldToObject };
        metadata[2] = new MetadataValue { NameID = Shader.PropertyToID("_BaseColor"), Value = PerInstance | (uint)colors };
        m_GpuBatch = BatchRendererGroup.BufferTarget == BatchBufferTarget.ConstantBuffer
            ? m_Brg.AddBatch(metadata, m_GpuBuffer.bufferHandle, 0, (uint)bytes)
            : m_Brg.AddBatch(metadata, m_GpuBuffer.bufferHandle);
        metadata.Dispose();
        Row(name + ".batch", m_GpuBatch.value);

        var kernel = Resources.Load<ComputeShader>("BrgWrite");
        int write = kernel.FindKernel("Write");
        kernel.SetBuffer(write, "_Data", m_GpuBuffer);
        kernel.SetInt("_ColorsAt", colors);
        kernel.SetInt("_Count", GpuColored);
        kernel.Dispatch(write, 1, 1, 1);

        Scenario(name);
        RecordViews();
        var target = RenderTexture.GetTemporary(Width, Height, 24);
        m_Camera.targetTexture = target;
        for (int i = 0; i < n; i++) Row(name + ".c" + i + ".body", Pixel(LightmapCube(i).GetPosition()));
        m_Camera.targetTexture = null;
        RenderTexture.ReleaseTemporary(target);

        m_Brg.RemoveBatch(m_GpuBatch);
        m_GpuBuffer.Dispose();
    }

    /// <summary>The gpu_written scenario's commands: one for its cubes.</summary>
    void GpuWrittenCommands(BatchCullingOutputDrawCommands* commands)
    {
        int n = GpuCubes;
        int alignment = UnsafeUtility.AlignOf<long>();
        commands->drawCommands = (BatchDrawCommand*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawCommand>(), alignment, Allocator.TempJob);
        commands->drawRanges = (BatchDrawRange*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawRange>(), alignment, Allocator.TempJob);
        commands->visibleInstances = (int*)UnsafeUtility.Malloc(n * sizeof(int), alignment, Allocator.TempJob);
        commands->instanceSortingPositions = null;
        commands->instanceSortingPositionFloatCount = 0;
        commands->drawCommandPickingInstanceIDs = null;
        commands->drawCommandCount = 1;
        commands->drawRangeCount = 1;
        commands->visibleInstanceCount = n;
        for (int i = 0; i < n; i++) commands->visibleInstances[i] = i;
        commands->drawCommands[0] = new BatchDrawCommand
        {
            visibleOffset = 0, visibleCount = (uint)n, batchID = m_GpuBatch, materialID = m_Lit, meshID = m_Cube,
            submeshIndex = 0, splitVisibilityMask = 0xff, flags = BatchDrawCommandFlags.None,
        };
        commands->drawRanges[0] = new BatchDrawRange
        {
            drawCommandsType = BatchDrawCommandType.Direct, drawCommandsBegin = 0, drawCommandsCount = 1,
            filterSettings = new BatchFilterSettings { renderingLayerMask = 0xffffffff },
        };
    }

    // ---- procedural scenario ----

    enum ProcKind { Procedural, ProceduralIndirect, Indirect }

    /// <summary>What else a procedural scenario's command does: draw Probe/NoDots (no DOTS
    /// instancing), name a batch or material the group does not have, or draw Probe/DotsProcedural
    /// coloured by the per-draw header's mesh bounds (centre or extent, 0.5 + value / 4).</summary>
    enum ProcExtra { None, NoDots, InvalidBatch, InvalidMaterial, BoundsCenter, BoundsExtent }

    /// <summary>
    /// The procedural scenario's commands, one per cell, each drawing two instances (the cell's
    /// batch instances 2c and 2c + 1, two squares one above the other): its type, topology,
    /// whether its material expands six vertex ids into a square's two triangles
    /// (Probe/DotsProcedural's _Expand), its index buffer (0: none, else 16 or 32 bits), its
    /// first index (procedural: the index byte offset), its vertex or index count, its base vertex
    /// (or the arguments' start vertex), the mesh of an indirect command (0 the cube, 1 a square
    /// of four lines) and the byte offset of its visible instance buffer window. Probe/DotsProcedural's
    /// vertex v lies at corner v % 4 of square v / 4 (shifted along x), so the ids read show in
    /// the image.
    /// </summary>
    static readonly (ProcKind Kind, MeshTopology Topology, bool Expand, int IndexBits, uint First, uint Count, uint Base, int Mesh, uint Window, ProcExtra Extra)[] s_ProcCommands =
    {
        (ProcKind.Procedural, MeshTopology.Triangles, true, 0, 0, 6, 0, 0, 0, ProcExtra.None),
        // A non-indexed command's base vertex: the second square if it is the first vertex id.
        (ProcKind.Procedural, MeshTopology.Triangles, true, 0, 0, 6, 6, 0, 0, ProcExtra.None),
        // 16-bit indices 6-11 (the second square) by their byte offset.
        (ProcKind.Procedural, MeshTopology.Triangles, false, 16, 12, 6, 0, 0, 0, ProcExtra.None),
        // 32-bit indices of the first square with base vertex 4 (the second square).
        (ProcKind.Procedural, MeshTopology.Triangles, false, 32, 0, 6, 4, 0, 0, ProcExtra.None),
        (ProcKind.Procedural, MeshTopology.Lines, false, 0, 0, 8, 0, 0, 0, ProcExtra.None),
        // The square's outline (16-bit indices 12-19) with base vertex 4.
        (ProcKind.Procedural, MeshTopology.Lines, false, 16, 24, 8, 4, 0, 0, ProcExtra.None),
        (ProcKind.Procedural, MeshTopology.Points, false, 0, 0, 8, 0, 0, 0, ProcExtra.None),
        (ProcKind.Procedural, MeshTopology.LineStrip, false, 0, 0, 5, 0, 0, 0, ProcExtra.None),
        (ProcKind.Procedural, MeshTopology.Quads, false, 0, 0, 8, 0, 0, 0, ProcExtra.None),
        // Arguments: 6 vertices from start vertex 0, two instances.
        (ProcKind.ProceduralIndirect, MeshTopology.Triangles, true, 0, 0, 6, 0, 0, 0, ProcExtra.None),
        // Arguments: 6 indices from index 6, base vertex 0, two instances.
        (ProcKind.ProceduralIndirect, MeshTopology.Triangles, false, 16, 6, 6, 0, 0, 0, ProcExtra.None),
        (ProcKind.ProceduralIndirect, MeshTopology.Lines, false, 0, 0, 8, 0, 0, 0, ProcExtra.None),
        // Mesh commands: the cube's 36 indices as triangles, lines and points, the square's 8 as lines.
        (ProcKind.Indirect, MeshTopology.Triangles, false, 0, 0, 36, 0, 0, 0, ProcExtra.None),
        (ProcKind.Indirect, MeshTopology.Lines, false, 0, 0, 36, 0, 0, 0, ProcExtra.None),
        (ProcKind.Indirect, MeshTopology.Lines, false, 0, 0, 8, 0, 1, 0, ProcExtra.None),
        (ProcKind.Indirect, MeshTopology.Points, false, 0, 0, 36, 0, 0, 0, ProcExtra.None),
        // The visible instance buffer through a window at byte 256: visible offset 34 reads this
        // cell's instances there (uint 98), the next cell's at the buffer's start (uint 34). Where
        // the buffer is raw, the Editor refuses a window (an error per draw; not drawn).
        (ProcKind.ProceduralIndirect, MeshTopology.Triangles, true, 0, 0, 6, 0, 0, 256, ProcExtra.None),
    };

    /// <summary>The procedural_topologies scenario's commands (as <see cref="s_ProcCommands"/>):
    /// the topologies the procedural scenario leaves out.</summary>
    static readonly (ProcKind Kind, MeshTopology Topology, bool Expand, int IndexBits, uint First, uint Count, uint Base, int Mesh, uint Window, ProcExtra Extra)[] s_ProcTopologyCommands =
    {
        // Procedural: the square's outline (16-bit indices 12-19) as a line strip, and the two
        // squares' corners (indices 20-27: 0-7) as quads.
        (ProcKind.Procedural, MeshTopology.LineStrip, false, 16, 24, 8, 0, 0, 0, ProcExtra.None),
        (ProcKind.Procedural, MeshTopology.Quads, false, 16, 40, 8, 0, 0, 0, ProcExtra.None),
        // Procedural indirect: vertex ids as a line strip, points and quads; indices 20-27 as
        // quads and 12-19 as a line strip (the arguments' first index).
        (ProcKind.ProceduralIndirect, MeshTopology.LineStrip, false, 0, 0, 5, 0, 0, 0, ProcExtra.None),
        (ProcKind.ProceduralIndirect, MeshTopology.Points, false, 0, 0, 8, 0, 0, 0, ProcExtra.None),
        (ProcKind.ProceduralIndirect, MeshTopology.Quads, false, 0, 0, 8, 0, 0, 0, ProcExtra.None),
        (ProcKind.ProceduralIndirect, MeshTopology.Quads, false, 16, 20, 8, 0, 0, 0, ProcExtra.None),
        (ProcKind.ProceduralIndirect, MeshTopology.LineStrip, false, 16, 12, 8, 0, 0, 0, ProcExtra.None),
        // Mesh commands: the cube's 36 indices and the line square's 8 as a line strip and quads.
        (ProcKind.Indirect, MeshTopology.LineStrip, false, 0, 0, 36, 0, 0, 0, ProcExtra.None),
        (ProcKind.Indirect, MeshTopology.Quads, false, 0, 0, 36, 0, 0, 0, ProcExtra.None),
        (ProcKind.Indirect, MeshTopology.LineStrip, false, 0, 0, 8, 0, 1, 0, ProcExtra.None),
        (ProcKind.Indirect, MeshTopology.Quads, false, 0, 0, 8, 0, 1, 0, ProcExtra.None),
    };

    /// <summary>The procedural_ids scenario's commands (as <see cref="s_ProcCommands"/>): commands
    /// the Editor reports (a pass without DOTS instancing, an unknown batch or material), and
    /// commands that show their per-draw header's mesh bounds.</summary>
    static readonly (ProcKind Kind, MeshTopology Topology, bool Expand, int IndexBits, uint First, uint Count, uint Base, int Mesh, uint Window, ProcExtra Extra)[] s_ProcIdCommands =
    {
        (ProcKind.Procedural, MeshTopology.Triangles, true, 0, 0, 6, 0, 0, 0, ProcExtra.NoDots),
        (ProcKind.ProceduralIndirect, MeshTopology.Triangles, true, 0, 0, 6, 0, 0, 0, ProcExtra.NoDots),
        (ProcKind.Indirect, MeshTopology.Triangles, false, 0, 0, 36, 0, 0, 0, ProcExtra.NoDots),
        (ProcKind.Procedural, MeshTopology.Triangles, true, 0, 0, 6, 0, 0, 0, ProcExtra.InvalidBatch),
        (ProcKind.Procedural, MeshTopology.Triangles, true, 0, 0, 6, 0, 0, 0, ProcExtra.InvalidMaterial),
        // (An indirect command of an unknown material is left out: the Vulkan Editor crashes on
        // it, the OpenGL Core one draws it with another material.)
        (ProcKind.ProceduralIndirect, MeshTopology.Triangles, true, 0, 0, 6, 0, 0, 0, ProcExtra.InvalidBatch),
        // Header bounds: procedural commands without and with indices (16-bit 0-5, the first
        // square), procedural indirect ones, and an indirect command of a unit quad mesh's extent
        // (0.5, 0.5, 0; the Editor's centre for it is not stable: 0.5 or -1.2 by the commands
        // before it).
        (ProcKind.Procedural, MeshTopology.Triangles, true, 0, 0, 6, 0, 0, 0, ProcExtra.BoundsCenter),
        (ProcKind.Procedural, MeshTopology.Triangles, true, 0, 0, 6, 0, 0, 0, ProcExtra.BoundsExtent),
        (ProcKind.Procedural, MeshTopology.Triangles, false, 16, 0, 6, 0, 0, 0, ProcExtra.BoundsCenter),
        (ProcKind.ProceduralIndirect, MeshTopology.Triangles, true, 0, 0, 6, 0, 0, 0, ProcExtra.BoundsCenter),
        (ProcKind.ProceduralIndirect, MeshTopology.Triangles, true, 0, 0, 6, 0, 0, 0, ProcExtra.BoundsExtent),
        (ProcKind.Indirect, MeshTopology.Triangles, false, 0, 0, 6, 0, 2, 0, ProcExtra.BoundsExtent),
    };

    /// <summary>The commands of the procedural scenario being recorded (null outside one).</summary>
    (ProcKind Kind, MeshTopology Topology, bool Expand, int IndexBits, uint First, uint Count, uint Base, int Mesh, uint Window, ProcExtra Extra)[] m_ProcTable;
    /// <summary>The cells: one per command and one more, whose instances the windowed command
    /// draws if it reads its visible instances from the buffer's start.</summary>
    int ProcCells => m_ProcTable.Length + 1;
    /// <summary>The command with a visible instance buffer window (-1: none).</summary>
    int ProcWindowCommand => Array.FindIndex(m_ProcTable, command => command.Window != 0);
    const int ProcVisibleBytes = 512, ProcArgsStride = 20;
    /// <summary>A batch and a material ID the group does not have.</summary>
    const uint ProcUnknownId = 999;

    GraphicsBuffer m_ProcBuffer, m_ProcIndices16, m_ProcIndices32, m_ProcArgs, m_ProcVisible;
    BatchID m_ProcBatch;
    BatchMaterialID m_ProcSquares, m_ProcIds, m_ProcUnlit, m_ProcMeshPoints;
    /// <summary>Probe/DotsProcedural coloured by the header's bounds centre and extent, of six
    /// ids per square (expanded) and of ids as given.</summary>
    BatchMaterialID m_ProcCenterSquares, m_ProcExtentSquares, m_ProcCenterIds, m_ProcExtentIds;
    BatchMeshID m_ProcLineMesh, m_ProcQuadMesh;

    /// <summary>The procedural scenario's cell c: its centre at z -2 (in front of the scene),
    /// five per row.</summary>
    static Vector3 ProcCell(int c) => new Vector3(-3.2f + 1.6f * (c % 5), 2.4f - 1.0f * (c / 5), -2f);

    /// <summary>Instance k (0, 1) of cell c: a square of 0.35 (procedural shapes, the line and
    /// quad meshes), or a turned cube of 0.3 about its middle (the cube commands).</summary>
    Matrix4x4 ProcInstance(int c, int k)
    {
        var corner = ProcCell(c) + new Vector3(-0.6f, -0.4f + 0.45f * k, 0f);
        if (c < m_ProcTable.Length && m_ProcTable[c].Kind == ProcKind.Indirect && m_ProcTable[c].Mesh == 0)
            return Matrix4x4.TRS(corner + new Vector3(0.15f, 0.15f, 0f), Quaternion.Euler(20f, 30f, 0f), Vector3.one * 0.3f);
        return Matrix4x4.TRS(corner, Quaternion.identity, Vector3.one * 0.35f);
    }

    /// <summary>
    /// Procedural and indirect commands beside the triangles of mesh commands, one table each
    /// (<paramref name="table"/>): procedural commands (BatchDrawCommandProcedural: vertex ids
    /// without a mesh, or an index buffer's, with a base vertex) and procedural indirect ones
    /// (their counts in an arguments buffer) of Probe/DotsProcedural as triangles, lines, line
    /// strips, points and quads, and indirect commands of the cube's and a line square's indices.
    /// Each command draws in a cell of its own; <c>&lt;name&gt;.c&lt;i&gt;.pixels</c> counts the
    /// pixels of cell i that differ from the scene without the commands (procedural_background,
    /// rendered by the first table's scenario), <c>.drawn</c> whether any does, and
    /// <c>.color</c> is the first instance's colour at its middle for a bounds command.
    /// </summary>
    void Procedural(string name, (ProcKind Kind, MeshTopology Topology, bool Expand, int IndexBits, uint First, uint Count, uint Base, int Mesh, uint Window, ProcExtra Extra)[] table)
    {
        // The Vulkan Editor crashes in its draws of procedural_ids' reported commands (Probe/NoDots,
        // an unknown batch or material; the OpenGL Core one skips them) and of its indirect
        // commands of Probe/DotsProcedural over a mesh: those are left out there.
        if (SystemInfo.graphicsDeviceType == GraphicsDeviceType.Vulkan)
            table = Array.FindAll(table, command => command.Extra == ProcExtra.None
                || (command.Extra is ProcExtra.BoundsCenter or ProcExtra.BoundsExtent && command.Kind != ProcKind.Indirect));
        m_ProcTable = table;
        int n = 2 * ProcCells;
        int objectToWorld = SizeOfPackedMatrix * 2, worldToObject = objectToWorld + SizeOfPackedMatrix * n, colors = worldToObject + SizeOfPackedMatrix * n;
        int bytes = (colors + SizeOfFloat4 * n + 255) / 256 * 256;
        var data = new float[bytes / 4];
        for (int i = 0; i < n; i++)
        {
            var m = ProcInstance(i / 2, i % 2);
            Pack(data, objectToWorld / 4 + i * 12, m);
            Pack(data, worldToObject / 4 + i * 12, m.inverse);
            var color = Color.HSVToRGB((i / 2) / (float)ProcCells, 0.85f, 1f);
            int o = colors / 4 + i * 4;
            data[o] = color.r; data[o + 1] = color.g; data[o + 2] = color.b; data[o + 3] = 1f;
        }
        bool constant = BatchRendererGroup.BufferTarget == BatchBufferTarget.ConstantBuffer;
        m_ProcBuffer = constant ? new GraphicsBuffer(GraphicsBuffer.Target.Constant, bytes / 16, 16) : new GraphicsBuffer(GraphicsBuffer.Target.Raw, bytes / 4, 4);
        m_ProcBuffer.SetData(data);
        var metadata = new NativeArray<MetadataValue>(3, Allocator.Temp);
        metadata[0] = new MetadataValue { NameID = Shader.PropertyToID("unity_ObjectToWorld"), Value = PerInstance | (uint)objectToWorld };
        metadata[1] = new MetadataValue { NameID = Shader.PropertyToID("unity_WorldToObject"), Value = PerInstance | (uint)worldToObject };
        metadata[2] = new MetadataValue { NameID = Shader.PropertyToID("_BaseColor"), Value = PerInstance | (uint)colors };
        m_ProcBatch = constant ? m_Brg.AddBatch(metadata, m_ProcBuffer.bufferHandle, 0, (uint)bytes) : m_Brg.AddBatch(metadata, m_ProcBuffer.bufferHandle);
        metadata.Dispose();

        // 0-11: the two squares' triangles; 12-19: the first square's outline as lines; 20-27:
        // the two squares' corners in order.
        m_ProcIndices16 = new GraphicsBuffer(GraphicsBuffer.Target.Index, 28, 2);
        m_ProcIndices16.SetData(new ushort[] { 0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7, 0, 1, 1, 2, 2, 3, 3, 0, 0, 1, 2, 3, 4, 5, 6, 7 });
        m_ProcIndices32 = new GraphicsBuffer(GraphicsBuffer.Target.Index, 6, 4);
        m_ProcIndices32.SetData(new uint[] { 0, 1, 2, 0, 2, 3 });

        // Every command's arguments at 20 bytes each: indexed (count, instances, first index,
        // base vertex, first instance) or not (count, instances, start vertex, first instance).
        var args = new uint[table.Length * ProcArgsStride / 4];
        for (int c = 0; c < table.Length; c++)
        {
            var command = table[c];
            int at = c * ProcArgsStride / 4;
            args[at] = command.Count;
            args[at + 1] = 2;
            bool indexed = command.Kind == ProcKind.Indirect || command.IndexBits != 0;
            args[at + 2] = indexed ? command.First : command.Base;
            args[at + 3] = indexed ? command.Base : 0;
        }
        m_ProcArgs = new GraphicsBuffer(GraphicsBuffer.Target.IndirectArguments, args.Length, 4);
        m_ProcArgs.SetData(args);

        // The visible instances of indirect commands: command c's at uint 2c; a windowed
        // command's at uint 98 (its visible offset 34 in the window at byte 256), the extra
        // cell's at uint 34.
        var visible = new uint[ProcVisibleBytes / 4];
        for (int c = 0; c < table.Length; c++)
        {
            visible[2 * c] = (uint)(2 * c);
            visible[2 * c + 1] = (uint)(2 * c + 1);
        }
        int windowed = ProcWindowCommand;
        if (windowed >= 0)
        {
            uint windowAt = table[windowed].Window / 4 + ProcWindowVisibleOffset;
            visible[windowAt] = (uint)(2 * windowed);
            visible[windowAt + 1] = (uint)(2 * windowed + 1);
            visible[ProcWindowVisibleOffset] = (uint)(2 * table.Length);
            visible[ProcWindowVisibleOffset + 1] = (uint)(2 * table.Length + 1);
        }
        m_ProcVisible = constant ? new GraphicsBuffer(GraphicsBuffer.Target.Constant, ProcVisibleBytes / 16, 16) : new GraphicsBuffer(GraphicsBuffer.Target.Raw, ProcVisibleBytes / 4, 4);
        m_ProcVisible.SetData(visible);

        var shader = Shader.Find("Probe/DotsProcedural");
        var made = new List<UnityEngine.Object>();
        Material Make(Shader s, float expand, float show)
        {
            var material = new Material(s);
            material.SetFloat("_Expand", expand);
            material.SetFloat("_Show", show);
            made.Add(material);
            return material;
        }
        m_ProcSquares = m_Brg.RegisterMaterial(Make(shader, 1f, 0f));
        m_ProcIds = m_Brg.RegisterMaterial(Make(shader, 0f, 0f));
        var unlit = new Material(Shader.Find("Universal Render Pipeline/Unlit"));
        unlit.SetColor("_BaseColor", Color.white);
        made.Add(unlit);
        m_ProcUnlit = m_Brg.RegisterMaterial(unlit);
        var registered = new List<BatchMaterialID> { m_ProcSquares, m_ProcIds, m_ProcUnlit };
        // Metal leaves point size undefined (and the Editor warns) when drawing MeshTopology.Points
        // with a vertex shader that omits PSIZE, which URP/Unlit does; use a PSIZE-writing DOTS
        // mesh shader for indirect point draws on Metal only.
        if (SystemInfo.graphicsDeviceType == GraphicsDeviceType.Metal
            && Array.Exists(table, command => command.Kind == ProcKind.Indirect && command.Topology == MeshTopology.Points))
        {
            var meshPoints = new Material(Shader.Find("Probe/DotsMeshPoints"));
            meshPoints.SetColor("_BaseColor", Color.white);
            made.Add(meshPoints);
            m_ProcMeshPoints = m_Brg.RegisterMaterial(meshPoints);
            registered.Add(m_ProcMeshPoints);
        }
        else
            m_ProcMeshPoints = default;
        if (Array.Exists(table, command => command.Extra == ProcExtra.BoundsCenter || command.Extra == ProcExtra.BoundsExtent))
        {
            m_ProcCenterSquares = m_Brg.RegisterMaterial(Make(shader, 1f, 1f));
            m_ProcExtentSquares = m_Brg.RegisterMaterial(Make(shader, 1f, 2f));
            m_ProcCenterIds = m_Brg.RegisterMaterial(Make(shader, 0f, 1f));
            m_ProcExtentIds = m_Brg.RegisterMaterial(Make(shader, 0f, 2f));
            registered.AddRange(new[] { m_ProcCenterSquares, m_ProcExtentSquares, m_ProcCenterIds, m_ProcExtentIds });
        }
        var lines = new Mesh { name = "LineSquare" };
        lines.vertices = new[] { Vector3.zero, Vector3.right, new Vector3(1f, 1f, 0f), Vector3.up };
        lines.SetIndices(new[] { 0, 1, 1, 2, 2, 3, 3, 0 }, MeshTopology.Lines, 0);
        made.Add(lines);
        m_ProcLineMesh = m_Brg.RegisterMesh(lines);
        bool quad = Array.Exists(table, command => command.Kind == ProcKind.Indirect && command.Mesh == 2);
        if (quad)
        {
            // A unit quad as Probe/DotsProcedural draws ids 0-3: bounds centre and extent 0.5, 0.5, 0.
            var mesh = new Mesh { name = "UnitQuad" };
            mesh.vertices = new[] { Vector3.zero, Vector3.right, new Vector3(1f, 1f, 0f), Vector3.up };
            mesh.SetIndices(new[] { 0, 1, 2, 0, 2, 3 }, MeshTopology.Triangles, 0);
            made.Add(mesh);
            m_ProcQuadMesh = m_Brg.RegisterMesh(mesh);
        }

        // The scene without the commands (once), then with them.
        if (m_ProcBackground == null)
        {
            m_NoCommands = true;
            Scenario("procedural_background");
            m_ProcBackground = m_LastImage;
            m_NoCommands = false;
        }
        m_Views.Clear();
        m_Log.Clear();
        Application.logMessageReceived += Capture;
        try
        {
            Scenario(name);
            RecordViews();
            if (name != "procedural") RecordLog(name);
        }
        finally
        {
            Application.logMessageReceived -= Capture;
            m_Log.Clear();
        }
        // The camera's aspect as it rendered (its 320x180 target) for the cells' places.
        var target = RenderTexture.GetTemporary(Width, Height, 24);
        m_Camera.targetTexture = target;
        for (int c = 0; c < ProcCells; c++)
        {
            int pixels = ChangedPixels(m_ProcBackground, m_LastImage, ProcCell(c), 0.75f, 0.5f);
            Row(name + ".c" + c + ".pixels", pixels);
            Row(name + ".c" + c + ".drawn", pixels > 0);
            if (c < table.Length && (table[c].Extra == ProcExtra.BoundsCenter || table[c].Extra == ProcExtra.BoundsExtent))
            {
                var middle = m_Camera.WorldToViewportPoint(ProcInstance(c, 0).MultiplyPoint(new Vector3(0.5f, 0.5f, 0f)));
                Color32 pixel = m_LastImage.GetPixel((int)(middle.x * Width), (int)(middle.y * Height));
                Row(name + ".c" + c + ".color", pixel.r + "," + pixel.g + "," + pixel.b);
            }
        }
        m_Camera.targetTexture = null;
        RenderTexture.ReleaseTemporary(target);

        m_Brg.RemoveBatch(m_ProcBatch);
        foreach (var id in registered) m_Brg.UnregisterMaterial(id);
        m_Brg.UnregisterMesh(m_ProcLineMesh);
        if (quad) m_Brg.UnregisterMesh(m_ProcQuadMesh);
        foreach (var buffer in new[] { m_ProcBuffer, m_ProcIndices16, m_ProcIndices32, m_ProcArgs, m_ProcVisible }) buffer.Dispose();
        foreach (var o in made) DestroyImmediate(o);
        m_ProcTable = null;
    }

    /// <summary>
    /// CullingResults' point light faces and spot lights over positions, ranges, near planes,
    /// field of view biases and angles, as the URP probe's LocalShadowMatrixProbe (staged from
    /// tests/projects/urp) records them: their view and projection matrices, culling spheres,
    /// near planes, planes and culling matrices (<c>local_shadow_matrices.&lt;i&gt;</c>, one
    /// record each), on each device. The groups draw nothing and record nothing meanwhile.
    /// </summary>
    void LocalShadowMatrices()
    {
        m_Scenario = LocalShadowMatricesScenario;
        try
        {
            var records = LocalShadowMatrixProbe.Records().Split('\n', StringSplitOptions.RemoveEmptyEntries);
            for (int i = 0; i < records.Length; i++) Row(LocalShadowMatricesScenario + "." + i, records[i]);
        }
        finally
        {
            m_Scenario = "";
        }
    }

    const string LocalShadowMatricesScenario = "local_shadow_matrices";

    /// <summary>The scene without the procedural scenario's commands.</summary>
    Texture2D m_ProcBackground;

    /// <summary>The procedural_graphics scenario's draws, one per cell (the procedural scenario's
    /// cells 0-5): the API, topology, vertex count and whether six ids make a square.</summary>
    static readonly (string Api, MeshTopology Topology, int Count, bool Expand)[] s_ProcGraphics =
    {
        // A control: one square of two triangles.
        ("RenderPrimitives", MeshTopology.Triangles, 6, true),
        ("RenderPrimitives", MeshTopology.Quads, 8, false),
        ("DrawProcedural", MeshTopology.Quads, 8, false),
        ("RenderPrimitivesIndirect", MeshTopology.Quads, 8, false),
        ("DrawProceduralIndirect", MeshTopology.Quads, 8, false),
        // One quad's four ids.
        ("RenderPrimitives", MeshTopology.Quads, 4, false),
    };

    /// <summary>
    /// Procedural draws without a batch (Graphics.RenderPrimitives, DrawProcedural and their
    /// indirect forms, queued for the camera before each of its renders) of Probe/ProceduralIds as
    /// quads, which the devices have no primitive for, and a triangle control, each in a cell of
    /// its own over the scene without the BatchRendererGroup's commands, and what the two renders
    /// log (<c>procedural_graphics.log&lt;i&gt;</c>);
    /// <c>procedural_graphics.c&lt;i&gt;.pixels</c> counts the pixels of cell i that differ from
    /// that scene (procedural_background), <c>.drawn</c> whether any does.
    /// </summary>
    void ProceduralGraphics()
    {
        const string name = "procedural_graphics";
        var shader = Shader.Find("Probe/ProceduralIds");
        var materials = new Material[s_ProcGraphics.Length];
        var args = new GraphicsBuffer(GraphicsBuffer.Target.IndirectArguments, s_ProcGraphics.Length, GraphicsBuffer.IndirectDrawArgs.size);
        var argData = new GraphicsBuffer.IndirectDrawArgs[s_ProcGraphics.Length];
        for (int c = 0; c < s_ProcGraphics.Length; c++)
        {
            var draw = s_ProcGraphics[c];
            materials[c] = new Material(shader);
            materials[c].SetColor("_BaseColor", Color.HSVToRGB(c / (float)s_ProcGraphics.Length, 0.85f, 1f));
            materials[c].SetVector("_Offset", ProcCell(c) + new Vector3(-0.6f, -0.4f, 0f));
            materials[c].SetFloat("_Scale", 0.35f);
            materials[c].SetFloat("_Expand", draw.Expand ? 1f : 0f);
            argData[c] = new GraphicsBuffer.IndirectDrawArgs { vertexCountPerInstance = (uint)draw.Count, instanceCount = 1 };
        }
        args.SetData(argData);
        var bounds = new Bounds(new Vector3(0f, 0f, -2f), Vector3.one * 20f);
        void Queue()
        {
            for (int c = 0; c < s_ProcGraphics.Length; c++)
            {
                var draw = s_ProcGraphics[c];
                var rp = new RenderParams(materials[c]) { camera = m_Camera, worldBounds = bounds };
                switch (draw.Api)
                {
                    case "RenderPrimitives": Graphics.RenderPrimitives(rp, draw.Topology, draw.Count); break;
                    case "DrawProcedural": Graphics.DrawProcedural(materials[c], bounds, draw.Topology, draw.Count, 1, m_Camera); break;
                    case "RenderPrimitivesIndirect": Graphics.RenderPrimitivesIndirect(rp, draw.Topology, args, 1, c); break;
                    case "DrawProceduralIndirect":
                        Graphics.DrawProceduralIndirect(materials[c], bounds, draw.Topology, args, c * GraphicsBuffer.IndirectDrawArgs.size, m_Camera);
                        break;
                }
            }
        }
        m_NoCommands = true;
        m_Views.Clear();
        m_Log.Clear();
        Queue();
        m_BetweenRenders = Queue;
        Application.logMessageReceived += Capture;
        try
        {
            Scenario(name);
            RecordLog(name);
        }
        finally
        {
            Application.logMessageReceived -= Capture;
            m_BetweenRenders = null;
            m_NoCommands = false;
            m_Views.Clear();
        }
        var target = RenderTexture.GetTemporary(Width, Height, 24);
        m_Camera.targetTexture = target;
        for (int c = 0; c < s_ProcGraphics.Length; c++)
        {
            int pixels = ChangedPixels(m_ProcBackground, m_LastImage, ProcCell(c), 0.75f, 0.5f);
            Row(name + ".c" + c + ".pixels", pixels);
            Row(name + ".c" + c + ".drawn", pixels > 0);
        }
        m_Camera.targetTexture = null;
        RenderTexture.ReleaseTemporary(target);
        args.Dispose();
        foreach (var material in materials) DestroyImmediate(material);
    }

    /// <summary>The windowed command's visible offset (in uints, from its window's start).</summary>
    const uint ProcWindowVisibleOffset = 34;

    /// <summary>The pixels of the rectangle half <paramref name="halfWidth"/> wide and half
    /// <paramref name="halfHeight"/> high about a world point (facing the camera) where two images
    /// differ by more than 8 in a channel.</summary>
    int ChangedPixels(Texture2D before, Texture2D after, Vector3 centre, float halfWidth, float halfHeight)
    {
        var low = m_Camera.WorldToViewportPoint(centre - new Vector3(halfWidth, halfHeight, 0f));
        var high = m_Camera.WorldToViewportPoint(centre + new Vector3(halfWidth, halfHeight, 0f));
        int x0 = Mathf.Clamp((int)(low.x * Width), 0, Width), x1 = Mathf.Clamp((int)(high.x * Width), 0, Width);
        int y0 = Mathf.Clamp((int)(low.y * Height), 0, Height), y1 = Mathf.Clamp((int)(high.y * Height), 0, Height);
        int changed = 0;
        for (int y = y0; y < y1; y++)
            for (int x = x0; x < x1; x++)
            {
                Color32 a = before.GetPixel(x, y), b = after.GetPixel(x, y);
                if (Math.Abs(a.r - b.r) > 8 || Math.Abs(a.g - b.g) > 8 || Math.Abs(a.b - b.b) > 8) changed++;
            }
        return changed;
    }

    /// <summary>The procedural scenario's commands (camera views only): a range of each type.</summary>
    void ProceduralCommands(BatchCullingOutputDrawCommands* commands)
    {
        int procedural = 0, proceduralIndirect = 0, indirect = 0;
        foreach (var command in m_ProcTable)
        {
            if (command.Kind == ProcKind.Procedural) procedural++;
            else if (command.Kind == ProcKind.ProceduralIndirect) proceduralIndirect++;
            else indirect++;
        }
        int alignment = UnsafeUtility.AlignOf<long>();
        commands->proceduralDrawCommands = (BatchDrawCommandProcedural*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawCommandProcedural>() * procedural, alignment, Allocator.TempJob);
        commands->proceduralIndirectDrawCommands = (BatchDrawCommandProceduralIndirect*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawCommandProceduralIndirect>() * proceduralIndirect, alignment, Allocator.TempJob);
        commands->indirectDrawCommands = (BatchDrawCommandIndirect*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawCommandIndirect>() * indirect, alignment, Allocator.TempJob);
        commands->drawRanges = (BatchDrawRange*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawRange>() * 3, alignment, Allocator.TempJob);
        commands->visibleInstances = (int*)UnsafeUtility.Malloc(2 * procedural * sizeof(int), alignment, Allocator.TempJob);
        commands->drawCommands = null;
        commands->instanceSortingPositions = null;
        commands->instanceSortingPositionFloatCount = 0;
        commands->drawCommandPickingInstanceIDs = null;
        commands->drawCommandCount = 0;
        commands->proceduralDrawCommandCount = procedural;
        commands->proceduralIndirectDrawCommandCount = proceduralIndirect;
        commands->indirectDrawCommandCount = indirect;
        commands->visibleInstanceCount = 2 * procedural;
        commands->drawRangeCount = 3;
        int p = 0, pi = 0, ind = 0, windowed = ProcWindowCommand;
        for (int c = 0; c < m_ProcTable.Length; c++)
        {
            var command = m_ProcTable[c];
            var indices = command.IndexBits == 16 ? m_ProcIndices16.bufferHandle : command.IndexBits == 32 ? m_ProcIndices32.bufferHandle : default;
            var material = command.Extra switch
            {
                ProcExtra.NoDots => m_NoDots,
                ProcExtra.InvalidMaterial => new BatchMaterialID { value = ProcUnknownId },
                ProcExtra.BoundsCenter => command.Expand ? m_ProcCenterSquares : m_ProcCenterIds,
                ProcExtra.BoundsExtent => command.Expand ? m_ProcExtentSquares : m_ProcExtentIds,
                _ => command.Kind == ProcKind.Indirect
                    ? (command.Topology == MeshTopology.Points && m_ProcMeshPoints != BatchMaterialID.Null ? m_ProcMeshPoints : m_ProcUnlit)
                    : command.Expand ? m_ProcSquares : m_ProcIds,
            };
            var batch = command.Extra == ProcExtra.InvalidBatch ? new BatchID { value = ProcUnknownId } : m_ProcBatch;
            uint argsAt = (uint)(c * ProcArgsStride);
            uint visibleOffset = c == windowed ? ProcWindowVisibleOffset : (uint)(2 * c);
            // A constant buffer is read through a window (the whole buffer, or the windowed
            // command's); a raw buffer takes none, so the windowed command is refused there.
            uint windowSize = command.Window != 0 ? 256u : BatchRendererGroup.BufferTarget == BatchBufferTarget.ConstantBuffer ? ProcVisibleBytes : 0u;
            switch (command.Kind)
            {
                case ProcKind.Procedural:
                    commands->visibleInstances[2 * p] = 2 * c;
                    commands->visibleInstances[2 * p + 1] = 2 * c + 1;
                    commands->proceduralDrawCommands[p] = new BatchDrawCommandProcedural
                    {
                        flags = BatchDrawCommandFlags.None, batchID = batch, materialID = material, splitVisibilityMask = 0xff,
                        visibleOffset = (uint)(2 * p), visibleCount = 2, topology = command.Topology, indexBufferHandle = indices,
                        baseVertex = command.Base, indexOffsetBytes = command.First, elementCount = command.Count,
                    };
                    p++;
                    break;
                case ProcKind.ProceduralIndirect:
                    commands->proceduralIndirectDrawCommands[pi++] = new BatchDrawCommandProceduralIndirect
                    {
                        flags = BatchDrawCommandFlags.None, batchID = batch, materialID = material, splitVisibilityMask = 0xff,
                        visibleOffset = visibleOffset, topology = command.Topology, indexBufferHandle = indices,
                        visibleInstancesBufferHandle = m_ProcVisible.bufferHandle, visibleInstancesBufferWindowOffset = command.Window,
                        visibleInstancesBufferWindowSizeBytes = windowSize, indirectArgsBufferHandle = m_ProcArgs.bufferHandle, indirectArgsBufferOffset = argsAt,
                    };
                    break;
                default:
                    commands->indirectDrawCommands[ind++] = new BatchDrawCommandIndirect
                    {
                        flags = BatchDrawCommandFlags.None, batchID = batch, materialID = material, splitVisibilityMask = 0xff,
                        visibleOffset = visibleOffset, meshID = command.Mesh == 0 ? m_Cube : command.Mesh == 1 ? m_ProcLineMesh : m_ProcQuadMesh, topology = command.Topology,
                        visibleInstancesBufferHandle = m_ProcVisible.bufferHandle, visibleInstancesBufferWindowOffset = command.Window,
                        visibleInstancesBufferWindowSizeBytes = windowSize, indirectArgsBufferHandle = m_ProcArgs.bufferHandle, indirectArgsBufferOffset = argsAt,
                    };
                    break;
            }
        }
        var filter = new BatchFilterSettings { renderingLayerMask = 0xffffffff };
        commands->drawRanges[0] = new BatchDrawRange { drawCommandsType = BatchDrawCommandType.Procedural, drawCommandsBegin = 0, drawCommandsCount = (uint)procedural, filterSettings = filter };
        commands->drawRanges[1] = new BatchDrawRange { drawCommandsType = BatchDrawCommandType.ProceduralIndirect, drawCommandsBegin = 0, drawCommandsCount = (uint)proceduralIndirect, filterSettings = filter };
        commands->drawRanges[2] = new BatchDrawRange { drawCommandsType = BatchDrawCommandType.Indirect, drawCommandsBegin = 0, drawCommandsCount = (uint)indirect, filterSettings = filter };
    }

    JobHandle OnPerformCulling(BatchRendererGroup group, BatchCullingContext context, BatchCullingOutput output, IntPtr user)
    {
        if (m_Scenario == LocalShadowMatricesScenario) return new JobHandle();
        int call = m_Calls++;
        string key = m_Scenario + ".r" + m_Render + ".cull" + call;
        if (call < (m_Scenario == "basic" ? 4 : 8)) RecordContext(key, group, context, user);
        if (m_Scenario != "basic")
        {
            string view = m_Scenario + ".views." + (group == m_Brg ? "drawing" : "lightOnly") + "." + context.viewType;
            m_Views[view] = m_Views.TryGetValue(view, out int n) ? n + 1 : 1;
        }
        if (group != m_Brg || m_NoCommands) return new JobHandle();
        if (m_Scenario.StartsWith("split_masks", StringComparison.Ordinal))
        {
            SplitMaskCommands((BatchCullingOutputDrawCommands*)output.drawCommands.GetUnsafePtr());
            return new JobHandle();
        }
        if (m_Scenario == "gpu_written")
        {
            GpuWrittenCommands((BatchCullingOutputDrawCommands*)output.drawCommands.GetUnsafePtr());
            return new JobHandle();
        }
        if (m_ProcTable != null)
        {
            if (context.viewType == BatchCullingViewType.Camera) ProceduralCommands((BatchCullingOutputDrawCommands*)output.drawCommands.GetUnsafePtr());
            return new JobHandle();
        }
        if (m_Scenario == "motion_header")
        {
            if (context.viewType == BatchCullingViewType.Camera) MotionCommands((BatchCullingOutputDrawCommands*)output.drawCommands.GetUnsafePtr());
            return new JobHandle();
        }
        if (m_Scenario == "lightmap_arrays")
        {
            LightmapCommands((BatchCullingOutputDrawCommands*)output.drawCommands.GetUnsafePtr());
            return new JobHandle();
        }
        if (m_Scenario == "sorting" || m_Scenario == "sorting_ortho")
        {
            if (context.viewType == BatchCullingViewType.Camera) SortingCommands((BatchCullingOutputDrawCommands*)output.drawCommands.GetUnsafePtr());
            return new JobHandle();
        }
        // The pillar's range (the shadows and cameras scenarios).
        bool masked = m_Scenario != "basic";
        bool errors = m_Scenario == "errors";
        int commandCount = (masked ? Commands + Masked : Commands) + (errors ? 2 : 0);
        var commands = (BatchCullingOutputDrawCommands*)output.drawCommands.GetUnsafePtr();
        Row(key + ".outputCount", output.drawCommands.Length);
        Row(key + ".outputZeroed", commands->drawCommandCount == 0 && commands->drawCommands == null && commands->visibleInstances == null);
        int alignment = UnsafeUtility.AlignOf<long>();
        commands->drawCommands = (BatchDrawCommand*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawCommand>() * commandCount, alignment, Allocator.TempJob);
        commands->drawRanges = (BatchDrawRange*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawRange>() * (2 + Masked), alignment, Allocator.TempJob);
        commands->visibleInstances = (int*)UnsafeUtility.Malloc(Instances * sizeof(int), alignment, Allocator.TempJob);
        commands->drawCommandPickingInstanceIDs = null;
        commands->drawCommandCount = commandCount;
        commands->drawRangeCount = masked ? 1 + Masked : 1;
        commands->visibleInstanceCount = Instances;
        commands->instanceSortingPositions = null;
        commands->instanceSortingPositionFloatCount = 0;
        commands->drawCommands[0] = new BatchDrawCommand
        {
            visibleOffset = 0, visibleCount = Cubes, batchID = m_Batch, materialID = m_Lit, meshID = m_Cube,
            submeshIndex = 0, splitVisibilityMask = 0xff, flags = BatchDrawCommandFlags.None, sortingPosition = 0,
        };
        commands->drawCommands[1] = new BatchDrawCommand
        {
            visibleOffset = Cubes, visibleCount = Spheres, batchID = m_Batch, materialID = m_Unlit, meshID = m_Sphere,
            submeshIndex = 0, splitVisibilityMask = 0xff, flags = BatchDrawCommandFlags.None, sortingPosition = 0,
        };
        for (int k = 0; k < Mirrored; k++)
            commands->drawCommands[2 + k] = new BatchDrawCommand
            {
                visibleOffset = (uint)(Cubes + Spheres + k), visibleCount = 1, batchID = m_Batch, materialID = m_Lit, meshID = m_Cube,
                submeshIndex = 0, splitVisibilityMask = 0xff, flags = k == 0 ? BatchDrawCommandFlags.FlipWinding : BatchDrawCommandFlags.None, sortingPosition = 0,
            };
        commands->drawRanges[0] = new BatchDrawRange
        {
            drawCommandsType = BatchDrawCommandType.Direct, drawCommandsBegin = 0, drawCommandsCount = Commands,
            filterSettings = m_Shadows
                ? new BatchFilterSettings { renderingLayerMask = 0xffffffff, shadowCastingMode = ShadowCastingMode.On, receiveShadows = true }
                : new BatchFilterSettings { renderingLayerMask = 0xffffffff },
        };
        if (masked)
            for (int m = 0; m < Masked; m++)
            {
                commands->drawCommands[Commands + m] = new BatchDrawCommand
                {
                    visibleOffset = (uint)(Cubes + Spheres + Mirrored + m), visibleCount = 1, batchID = m_Batch, materialID = m_Lit, meshID = m_Cube,
                    submeshIndex = 0, splitVisibilityMask = 0xff, flags = BatchDrawCommandFlags.None, sortingPosition = 0,
                };
                commands->drawRanges[1 + m] = new BatchDrawRange
                {
                    drawCommandsType = BatchDrawCommandType.Direct, drawCommandsBegin = (uint)(Commands + m), drawCommandsCount = 1,
                    filterSettings = new BatchFilterSettings
                    {
                        renderingLayerMask = 0xffffffff, layer = (byte)(m == 0 ? MaskedLayer : CameraMaskedLayer),
                        shadowCastingMode = ShadowCastingMode.On, receiveShadows = true,
                    },
                };
            }
        if (errors)
        {
            // An unknown mesh, and a material without DOTS instancing, in a range of their own.
            int at = Commands + Masked;
            commands->drawCommands[at] = new BatchDrawCommand
            {
                visibleOffset = 0, visibleCount = 1, batchID = m_Batch, materialID = m_Lit, meshID = new BatchMeshID { value = 99 },
                submeshIndex = 0, splitVisibilityMask = 0xff,
            };
            commands->drawCommands[at + 1] = new BatchDrawCommand
            {
                visibleOffset = 1, visibleCount = 1, batchID = m_Batch, materialID = m_NoDots, meshID = m_Cube,
                submeshIndex = 0, splitVisibilityMask = 0xff,
            };
            commands->drawRanges[1 + Masked] = new BatchDrawRange
            {
                drawCommandsType = BatchDrawCommandType.Direct, drawCommandsBegin = (uint)at, drawCommandsCount = 2,
                filterSettings = new BatchFilterSettings { renderingLayerMask = 0xffffffff },
            };
            commands->drawRangeCount = 2 + Masked;
        }
        for (int i = 0; i < Instances; i++) commands->visibleInstances[i] = i;
        return new JobHandle();
    }

    void RecordContext(string key, BatchRendererGroup group, BatchCullingContext c, IntPtr user)
    {
        Row(key + ".group", group == m_Brg);
        Row(key + ".user", (long)user);
        Row(key + ".viewType", c.viewType.ToString());
        Row(key + ".projectionType", c.projectionType.ToString());
        Row(key + ".cullingFlags", c.cullingFlags.ToString());
        Row(key + ".cullingLayerMask", c.cullingLayerMask);
        Row(key + ".sceneCullingMask", c.sceneCullingMask.ToString(CultureInfo.InvariantCulture));
        Row(key + ".splitExclusionMask", c.splitExclusionMask);
        Row(key + ".receiverPlaneOffset", c.receiverPlaneOffset);
        Row(key + ".receiverPlaneCount", c.receiverPlaneCount);
        Row(key + ".viewIsCamera", c.viewID.GetInstanceID() == m_ViewCamera.GetInstanceID());
        if (m_Scenario != "basic") Row(key + ".viewIsLight", m_Light != null && c.viewID.GetInstanceID() == m_Light.GetInstanceID());
        if (m_LocalLights != null)
        {
            string light = "none";
            foreach (var l in m_LocalLights)
                if (c.viewID.GetInstanceID() == l.GetInstanceID()) light = l.type.ToString();
            Row(key + ".viewLight", light);
        }
        Row(key + ".viewSlice", c.viewID.GetSliceIndex());
        Row(key + ".localToWorld", Floats(c.localToWorldMatrix));
        var lod = c.lodParameters;
        Row(key + ".lod.isOrthographic", lod.isOrthographic);
        Row(key + ".lod.cameraPosition", Floats(lod.cameraPosition));
        Row(key + ".lod.fieldOfView", Round(lod.fieldOfView));
        Row(key + ".lod.orthoSize", Round(lod.orthoSize));
        Row(key + ".lod.cameraPixelHeight", lod.cameraPixelHeight);
        Row(key + ".planes", c.cullingPlanes.Length);
        for (int i = 0; i < c.cullingPlanes.Length; i++)
        {
            var p = c.cullingPlanes[i];
            Row(key + ".plane" + i, Floats(new Vector4(p.normal.x, p.normal.y, p.normal.z, p.distance)));
        }
        if (m_Scenario != "basic")
            for (int i = 0; i < c.receiverPlaneCount; i++)
            {
                var p = c.cullingPlanes[c.receiverPlaneOffset + i];
                Row(key + ".receiver" + i, Floats(new Vector4(p.normal.x, p.normal.y, p.normal.z, p.distance)));
            }
        Row(key + ".splits", c.cullingSplits.Length);
        for (int i = 0; i < c.cullingSplits.Length; i++)
        {
            var s = c.cullingSplits[i];
            string k = key + ".split" + i;
            Row(k + ".sphere", Floats(new Vector4(s.sphereCenter.x, s.sphereCenter.y, s.sphereCenter.z, s.sphereRadius)));
            Row(k + ".planeOffset", s.cullingPlaneOffset);
            Row(k + ".planeCount", s.cullingPlaneCount);
            Row(k + ".blendFactor", Round(s.cascadeBlendCullingFactor));
            Row(k + ".nearPlane", Round(s.nearPlane));
            Row(k + ".cullingMatrix", Floats(s.cullingMatrix));
        }
    }

    // Values to four decimals: both sides compute them in their own float order.
    static double Round(float f) => Math.Round(f, 4);

    static double[] Floats(Vector3 v) => new[] { Round(v.x), Round(v.y), Round(v.z) };

    static double[] Floats(Vector4 v) => new[] { Round(v.x), Round(v.y), Round(v.z), Round(v.w) };

    static double[] Floats(Matrix4x4 m)
    {
        var values = new double[16];
        for (int i = 0; i < 16; i++) values[i] = Round(m[i]);
        return values;
    }

    static void Row(string key, object value)
    {
        var line = new StringBuilder("{\"k\":\"").Append(key).Append("\",\"v\":");
        Json(line, value);
        s_Rows.Add(line.Append('}').ToString());
    }

    static void Json(StringBuilder line, object value)
    {
        switch (value)
        {
            case null: line.Append("null"); break;
            case bool b: line.Append(b ? "true" : "false"); break;
            case string s: line.Append('"').Append(s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n")).Append('"'); break;
            case double d: line.Append(d.ToString("R", CultureInfo.InvariantCulture)); break;
            case double[] a:
                line.Append('[');
                for (int i = 0; i < a.Length; i++) { if (i > 0) line.Append(','); line.Append(a[i].ToString("R", CultureInfo.InvariantCulture)); }
                line.Append(']');
                break;
            default: line.Append(Convert.ToString(value, CultureInfo.InvariantCulture)); break;
        }
    }
}

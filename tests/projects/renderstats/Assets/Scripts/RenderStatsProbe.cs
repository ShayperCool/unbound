using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Text;
using Unity.Profiling;
using Unity.Profiling.LowLevel.Unsafe;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;

/// <summary>
/// Records the render counters a script reads through ProfilerRecorder ("Draw Calls Count",
/// "Batches Count", "SetPass Calls Count", "Triangles Count", "Vertices Count", "GPU Frame Time")
/// and their ProfilerRecorderHandle metadata for frames in which a disabled camera is rendered by
/// hand into a render texture, with scenes of known content. A frame's values are read in the next
/// frame (LastValue). Writes values.jsonl into RENDER_STATS_OUT and exits.
/// </summary>
public sealed class RenderStatsProbe : MonoBehaviour
{
    static readonly string[] Counters = { "Draw Calls Count", "Batches Count", "SetPass Calls Count", "Triangles Count", "Vertices Count" };
    static readonly string[] MetaCounters = { "Draw Calls Count", "Batches Count", "SetPass Calls Count", "Triangles Count", "Vertices Count", "GPU Frame Time" };
    readonly StringBuilder m_Out = new StringBuilder();
    ProfilerRecorder[] m_Recorders;
    ProfilerRecorder m_GpuFrameTime;
    Camera m_Camera;
    RenderTexture m_Target;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable("RENDER_STATS_OUT"))) return;
        new GameObject("RenderStatsProbe").AddComponent<RenderStatsProbe>();
    }

    void Rec(string key, long value) =>
        m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":").Append(value).Append("}\n");

    void RecStr(string key, string value) =>
        m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":\"").Append(value).Append("\"}\n");

    void RecBool(string key, bool value) =>
        m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":").Append(value ? "true" : "false").Append("}\n");

    static GameObject Shape(PrimitiveType type, Material material, Vector3 position)
    {
        var go = GameObject.CreatePrimitive(type);
        go.transform.position = position;
        go.GetComponent<Renderer>().sharedMaterial = material;
        return go;
    }

    static GameObject CustomMeshObject(string name, Mesh mesh, Material material)
    {
        var go = new GameObject(name);
        go.AddComponent<MeshFilter>().sharedMesh = mesh;
        go.AddComponent<MeshRenderer>().sharedMaterial = material;
        return go;
    }

    /// <summary>Renders the camera <paramref name="renders"/> times this frame and records the
    /// frame's counters as read in the next frame.</summary>
    IEnumerator Case(string name, int renders = 1, Action beforeRender = null)
    {
        yield return null;
        beforeRender?.Invoke();
        for (int i = 0; i < renders; i++) m_Camera.Render();
        yield return null;
        for (int i = 0; i < Counters.Length; i++)
            Rec(name + "." + Counters[i], m_Recorders[i].Valid ? m_Recorders[i].LastValue : -1);
    }

    IEnumerator Start()
    {
        m_Recorders = new ProfilerRecorder[Counters.Length];
        for (int i = 0; i < Counters.Length; i++) m_Recorders[i] = ProfilerRecorder.StartNew(ProfilerCategory.Render, Counters[i]);
        m_GpuFrameTime = ProfilerRecorder.StartNew(ProfilerCategory.Render, "GPU Frame Time");

        var available = new List<ProfilerRecorderHandle>();
        ProfilerRecorderHandle.GetAvailable(available);
        foreach (var name in MetaCounters)
        {
            ProfilerRecorderHandle handle = default;
            foreach (var h in available)
            {
                var d = ProfilerRecorderHandle.GetDescription(h);
                if (d.Name == name && d.Category.Name == ProfilerCategory.Render.Name)
                {
                    handle = h;
                    break;
                }
            }
            RecBool("meta." + name + ".valid", handle.Valid);
            if (handle.Valid)
            {
                var desc = ProfilerRecorderHandle.GetDescription(handle);
                RecStr("meta." + name + ".category", desc.Category.Name);
                RecStr("meta." + name + ".dataType", desc.DataType.ToString());
                RecStr("meta." + name + ".unit", desc.UnitType.ToString());
                RecStr("meta." + name + ".flags", desc.Flags.ToString());
            }
        }

        m_Target = new RenderTexture(64, 64, 24);
        m_Camera = new GameObject("ProbeCamera").AddComponent<Camera>();
        m_Camera.enabled = false;
        m_Camera.targetTexture = m_Target;
        m_Camera.clearFlags = CameraClearFlags.SolidColor;
        m_Camera.backgroundColor = Color.black;
        m_Camera.transform.position = new Vector3(0f, 0f, -10f);
        foreach (var light in FindObjectsByType<Light>(FindObjectsSortMode.None)) light.enabled = false;

        yield return Case("empty");
        var unlitA = new Material(Shader.Find("Unlit/Color"));
        var unlitB = new Material(Shader.Find("Unlit/Texture"));
        var cubes = new[] { Shape(PrimitiveType.Cube, unlitA, new Vector3(-2f, 0f, 0f)), Shape(PrimitiveType.Cube, unlitA, new Vector3(0f, 0f, 0f)), Shape(PrimitiveType.Cube, unlitA, new Vector3(2f, 0f, 0f)) };
        yield return Case("cubesOneMaterial");
        var spheres = new[] { Shape(PrimitiveType.Sphere, unlitB, new Vector3(-1f, 2f, 0f)), Shape(PrimitiveType.Sphere, unlitB, new Vector3(1f, 2f, 0f)) };
        yield return Case("twoMaterials");
        yield return Case("twoRenders", 2);
        m_Camera.clearFlags = CameraClearFlags.Skybox;
        yield return Case("skybox");
        m_Camera.clearFlags = CameraClearFlags.SolidColor;
        // Lit: a directional light, then a point light over two shapes (forward add passes).
        var lit = new Material(Shader.Find("Standard"));
        foreach (var go in cubes) go.GetComponent<Renderer>().sharedMaterial = lit;
        foreach (var go in spheres) go.GetComponent<Renderer>().sharedMaterial = lit;
        var sun = new GameObject("Sun").AddComponent<Light>();
        sun.type = LightType.Directional;
        sun.shadows = LightShadows.None;
        sun.transform.rotation = Quaternion.Euler(50f, -30f, 0f);
        yield return Case("litDirectional");
        var point = new GameObject("Point").AddComponent<Light>();
        point.type = LightType.Point;
        point.range = 2.5f;
        point.renderMode = LightRenderMode.ForcePixel;
        point.shadows = LightShadows.None;
        point.transform.position = new Vector3(-1.5f, 1f, -1f);
        yield return Case("litPoint");
        yield return Case("nothingRendered", 0);
        // One sphere of a two-pass shader, nothing else.
        foreach (var go in cubes) Destroy(go);
        Destroy(spheres[1]);
        Destroy(sun.gameObject);
        Destroy(point.gameObject);
        spheres[0].GetComponent<Renderer>().sharedMaterial = new Material(Resources.Load<Shader>("RenderStatsTwoPass"));
        yield return Case("twoPassShader");
        Destroy(spheres[0]);

        // Controls for non-triangle topologies and vertex clamping (min(vertexCount, triangles * 3)).
        var linesMesh = new Mesh();
        linesMesh.vertices = new[]
        {
            new Vector3(-1, -1, 0), new Vector3(1, -1, 0),
            new Vector3(-1, 0, 0), new Vector3(1, 0, 0),
            new Vector3(-1, 1, 0), new Vector3(1, 1, 0),
        };
        linesMesh.SetIndices(new[] { 0, 1, 2, 3, 4, 5 }, MeshTopology.Lines, 0);
        var linesGo = CustomMeshObject("Lines", linesMesh, unlitA);
        yield return Case("linesMesh");
        Destroy(linesGo);

        var pointsMesh = new Mesh();
        pointsMesh.vertices = new[]
        {
            new Vector3(-1, 0, 0), new Vector3(-0.5f, 0, 0), new Vector3(0, 0, 0),
            new Vector3(0.5f, 0, 0), new Vector3(1, 0, 0),
        };
        pointsMesh.SetIndices(new[] { 0, 1, 2, 3, 4 }, MeshTopology.Points, 0);
        var pointsGo = CustomMeshObject("Points", pointsMesh, unlitA);
        yield return Case("pointsMesh");
        Destroy(pointsGo);

        var quadsMesh = new Mesh();
        quadsMesh.vertices = new[]
        {
            new Vector3(-2, -1, 0), new Vector3(-2, 1, 0), new Vector3(-0.5f, 1, 0), new Vector3(-0.5f, -1, 0),
            new Vector3(0.5f, -1, 0), new Vector3(0.5f, 1, 0), new Vector3(2, 1, 0), new Vector3(2, -1, 0),
        };
        quadsMesh.SetIndices(new[] { 0, 1, 2, 3, 4, 5, 6, 7 }, MeshTopology.Quads, 0);
        var quadsGo = CustomMeshObject("Quads", quadsMesh, unlitA);
        yield return Case("quadsMesh");
        Destroy(quadsGo);

        var sparseMesh = new Mesh();
        var sparseVerts = new Vector3[100];
        sparseVerts[0] = new Vector3(-1, -1, 0);
        sparseVerts[1] = new Vector3(1, -1, 0);
        sparseVerts[99] = new Vector3(0, 1, 0);
        sparseMesh.vertices = sparseVerts;
        sparseMesh.triangles = new[] { 0, 1, 99 };
        var sparseGo = CustomMeshObject("Sparse", sparseMesh, unlitA);
        yield return Case("clampedVertices");
        Destroy(sparseGo);

        // Instanced mesh draw (5 cubes) via CommandBuffer.DrawMeshInstanced (Standard supports GPU instancing).
        var instMat = new Material(Shader.Find("Standard")) { enableInstancing = true };
        var cubePrefab = GameObject.CreatePrimitive(PrimitiveType.Cube);
        var cubeMesh = cubePrefab.GetComponent<MeshFilter>().sharedMesh;
        Destroy(cubePrefab);
        var instMatrices = new[]
        {
            Matrix4x4.Translate(new Vector3(-2, 0, 0)),
            Matrix4x4.Translate(new Vector3(-1, 0, 0)),
            Matrix4x4.Translate(new Vector3(0, 0, 0)),
            Matrix4x4.Translate(new Vector3(1, 0, 0)),
            Matrix4x4.Translate(new Vector3(2, 0, 0)),
        };
        var instCmd = new CommandBuffer();
        instCmd.DrawMeshInstanced(cubeMesh, 0, instMat, 0, instMatrices, instMatrices.Length);
        m_Camera.AddCommandBuffer(CameraEvent.AfterForwardOpaque, instCmd);
        yield return Case("instancedCubes");
        m_Camera.RemoveCommandBuffer(CameraEvent.AfterForwardOpaque, instCmd);
        instCmd.Dispose();

        // Direct procedural draw via CommandBuffer.DrawProcedural (9 verts = 3 tris, 4 instances -> 12 tris, 36 verts).
        var procCmd = new CommandBuffer();
        procCmd.DrawProcedural(Matrix4x4.identity, unlitA, 0, MeshTopology.Triangles, 9, 4);
        m_Camera.AddCommandBuffer(CameraEvent.AfterForwardOpaque, procCmd);
        yield return Case("proceduralTriangles");
        m_Camera.RemoveCommandBuffer(CameraEvent.AfterForwardOpaque, procCmd);
        procCmd.Dispose();

        // Indirect procedural draw via CommandBuffer.DrawProceduralIndirect (GPU-driven counts -> 0 tris, 0 verts added).
        var indirectArgs = new GraphicsBuffer(GraphicsBuffer.Target.IndirectArguments, 4, sizeof(uint));
        indirectArgs.SetData(new uint[] { 9, 4, 0, 0 });
        var indirectCmd = new CommandBuffer();
        indirectCmd.DrawProceduralIndirect(Matrix4x4.identity, unlitA, 0, MeshTopology.Triangles, indirectArgs, 0);
        m_Camera.AddCommandBuffer(CameraEvent.AfterForwardOpaque, indirectCmd);
        yield return Case("indirectProcedural");
        m_Camera.RemoveCommandBuffer(CameraEvent.AfterForwardOpaque, indirectCmd);
        indirectCmd.Dispose();
        indirectArgs.Dispose();

        // GPU Frame Time counter after > 4 frames (positive on Metal, 0 on OpenGL Core).
        RecBool("gpuFrameTime.valid", m_GpuFrameTime.Valid);
        RecStr("gpuFrameTime.dataType", m_GpuFrameTime.DataType.ToString());
        RecStr("gpuFrameTime.unit", m_GpuFrameTime.UnitType.ToString());
        RecBool("gpuFrameTime.nonNegative", m_GpuFrameTime.LastValue >= 0 && m_GpuFrameTime.LastValueAsDouble >= 0.0);
        RecBool("gpuFrameTime.matchesDevice", SystemInfo.graphicsDeviceType == GraphicsDeviceType.Metal
            ? m_GpuFrameTime.LastValue > 0
            : m_GpuFrameTime.LastValue == 0);

        foreach (var recorder in m_Recorders) recorder.Dispose();
        m_GpuFrameTime.Dispose();
        var dir = Environment.GetEnvironmentVariable("RENDER_STATS_OUT");
        Directory.CreateDirectory(dir);
        m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
        File.WriteAllText(Path.Combine(dir, "values.jsonl"), m_Out.ToString());
        EditorApplication.Exit(0);
    }
}

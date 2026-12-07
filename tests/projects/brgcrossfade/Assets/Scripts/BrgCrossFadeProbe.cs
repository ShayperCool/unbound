using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;
using Unity.Jobs;
using UnityEngine;
using UnityEngine.Rendering;

/// <summary>
/// Measures BatchRendererGroup <see cref="BatchDrawCommandFlags.LODCrossFadeKeyword"/>
/// (<c>LOD_FADE_CROSSFADE</c> activation and <c>unity_LODFade</c> unpacking in camera and shadow
/// passes) and <see cref="BatchFilterSettings"/> / <see cref="BatchCullingOutput"/> edge cases
/// (<c>batchLayer</c> / <c>batchLayerMask</c>, <c>staticShadowCaster</c> /
/// <see cref="ShadowObjectsFilter"/>, <c>rendererPriority</c>, <c>sceneCullingMask</c>,
/// <c>motionMode</c> / <c>HasMotion</c> / <c>excludeMotionVectorObjects</c>, and indirect
/// <c>HasSortingPosition</c>).
/// </summary>
public unsafe class BrgCrossFadeProbe : MonoBehaviour
{
    const int Width = 320, Height = 180;
    const int SizeOfPackedMatrix = 48, SizeOfFloat4 = 16;
    const uint PerInstance = 0x80000000;
    const int MaxInstances = 32;

    static readonly List<string> s_Rows = new List<string>();
    static string s_Out;

    Camera m_Camera;
    Light m_Light;
    BatchRendererGroup m_Brg;
    GraphicsBuffer m_Buffer;
    BatchID m_Batch;
    BatchMeshID m_QuadMeshId, m_CubeMeshId;
    BatchMaterialID m_CrossFadeMatId, m_LitMatId, m_UnlitMatId, m_TransparentMatId;
    Mesh m_QuadMesh, m_CubeMesh;
    Material m_CrossFadeMat, m_LitMat, m_UnlitMat, m_TransparentMat;
    float[] m_Data;
    int m_ObjectToWorldAt, m_WorldToObjectAt, m_ColorsAt, m_Bytes;

    // Indirect sorting buffers
    GraphicsBuffer m_IndirectVisible, m_IndirectArgs;

    // Current scenario callback
    delegate void EmitFn(BatchCullingContext ctx, BatchCullingOutputDrawCommands* d);
    EmitFn m_Emit;

    // Custom SRP state for filter scenarios
    ProbePipelineAsset m_CustomRp;
    RenderPipelineAsset m_UrpRp;

    sealed class ProbePipelineAsset : RenderPipelineAsset<ProbePipeline>
    {
        internal Action<ScriptableRenderContext, Camera> RenderAction;
        protected override RenderPipeline CreatePipeline() => new ProbePipeline(this);
    }

    sealed class ProbePipeline : RenderPipeline
    {
        readonly ProbePipelineAsset m_Asset;
        internal ProbePipeline(ProbePipelineAsset asset) { m_Asset = asset; }

        protected override void Render(ScriptableRenderContext context, Camera[] cameras)
        {
            string prevRp = Shader.globalRenderPipeline;
            Shader.globalRenderPipeline = "UniversalPipeline";
            try
            {
                for (int i = 0; i < cameras.Length; i++)
                    m_Asset.RenderAction?.Invoke(context, cameras[i]);
                context.Submit();
            }
            finally
            {
                Shader.globalRenderPipeline = prevRp;
            }
        }

        protected override void Render(ScriptableRenderContext context, List<Camera> cameras)
        {
            string prevRp = Shader.globalRenderPipeline;
            Shader.globalRenderPipeline = "UniversalPipeline";
            try
            {
                foreach (var cam in cameras)
                    m_Asset.RenderAction?.Invoke(context, cam);
                context.Submit();
            }
            finally
            {
                Shader.globalRenderPipeline = prevRp;
            }
        }
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Run() => new GameObject("BrgCrossFadeProbe").AddComponent<BrgCrossFadeProbe>();

    void Start()
    {
        s_Out = Environment.GetEnvironmentVariable("BRG_CROSSFADE_OUT");
        if (!string.IsNullOrEmpty(s_Out)) Directory.CreateDirectory(s_Out);
        foreach (var name in new[] { "Graph Sphere", "Lit Sphere" })
        {
            var go = GameObject.Find(name);
            if (go != null) go.SetActive(false);
        }
        m_Camera = Camera.main;
        m_Light = FindFirstObjectByType<Light>();
        if (m_Light == null)
        {
            var lgo = new GameObject("ProbeSun");
            m_Light = lgo.AddComponent<Light>();
            m_Light.type = LightType.Directional;
        }
        m_Light.type = LightType.Directional;
        m_Light.shadows = LightShadows.Hard;
        m_Light.intensity = 1.5f;
        m_Light.color = Color.white;
        m_Light.transform.SetPositionAndRotation(new Vector3(0f, 5f, -3f), Quaternion.Euler(45f, 0f, 0f));

        m_Camera.transform.SetPositionAndRotation(new Vector3(0f, 0f, -6f), Quaternion.identity);
        m_Camera.orthographic = true;
        m_Camera.orthographicSize = 2.5f;
        m_Camera.nearClipPlane = 0.1f;
        m_Camera.farClipPlane = 30f;
        m_Camera.clearFlags = CameraClearFlags.SolidColor;
        m_Camera.backgroundColor = new Color(0.1f, 0.1f, 0.1f, 1f);
        m_Camera.allowMSAA = false;
        m_Camera.allowHDR = false;

        m_UrpRp = GraphicsSettings.defaultRenderPipeline;
        m_CustomRp = ScriptableObject.CreateInstance<ProbePipelineAsset>();

        try
        {
            Setup();
            RunCrossFadeShader();
            RunCrossFadeUrpLit();
            RunFilterBatchLayer();
            RunFilterPriority();
            RunFilterSceneMask();
            RunFilterMotion();
            RunFilterShadows();
            RunIndirectSorting();
        }
        catch (Exception e)
        {
            Row("exception", e.GetType().Name + ": " + e.Message);
            Debug.LogException(e);
        }
        finally
        {
            GraphicsSettings.defaultRenderPipeline = m_UrpRp;
            QualitySettings.renderPipeline = m_UrpRp;
            Teardown();
        }
        Row("complete", true);
        if (!string.IsNullOrEmpty(s_Out))
            File.WriteAllText(Path.Combine(s_Out, "values.jsonl"), string.Join("\n", s_Rows) + "\n");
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
        Row("device", SystemInfo.graphicsDeviceType.ToString());
        Row("bufferTarget", BatchRendererGroup.BufferTarget.ToString());

        m_Brg = new BatchRendererGroup(OnPerformCulling, IntPtr.Zero);
        m_QuadMesh = PrimitiveMesh(PrimitiveType.Quad);
        m_CubeMesh = PrimitiveMesh(PrimitiveType.Cube);
        m_QuadMeshId = m_Brg.RegisterMesh(m_QuadMesh);
        m_CubeMeshId = m_Brg.RegisterMesh(m_CubeMesh);

        m_CrossFadeMat = new Material(Shader.Find("Probe/DotsCrossFade"));
        m_LitMat = new Material(Shader.Find("Universal Render Pipeline/Lit"));
        m_LitMat.SetColor("_BaseColor", Color.white);
        m_UnlitMat = new Material(Shader.Find("Universal Render Pipeline/Unlit"));
        m_UnlitMat.SetColor("_BaseColor", Color.white);
        m_TransparentMat = new Material(Shader.Find("Universal Render Pipeline/Unlit"));
        m_TransparentMat.SetFloat("_Surface", 1f);
        m_TransparentMat.SetFloat("_Blend", 0f);
        m_TransparentMat.SetFloat("_SrcBlend", (float)BlendMode.SrcAlpha);
        m_TransparentMat.SetFloat("_DstBlend", (float)BlendMode.OneMinusSrcAlpha);
        m_TransparentMat.SetFloat("_SrcBlendAlpha", (float)BlendMode.One);
        m_TransparentMat.SetFloat("_DstBlendAlpha", (float)BlendMode.OneMinusSrcAlpha);
        m_TransparentMat.SetFloat("_ZWrite", 0f);
        m_TransparentMat.EnableKeyword("_SURFACE_TYPE_TRANSPARENT");
        m_TransparentMat.SetOverrideTag("RenderType", "Transparent");
        m_TransparentMat.renderQueue = (int)RenderQueue.Transparent;
        m_TransparentMat.SetColor("_BaseColor", Color.white);

        m_CrossFadeMatId = m_Brg.RegisterMaterial(m_CrossFadeMat);
        m_LitMatId = m_Brg.RegisterMaterial(m_LitMat);
        m_UnlitMatId = m_Brg.RegisterMaterial(m_UnlitMat);
        m_TransparentMatId = m_Brg.RegisterMaterial(m_TransparentMat);

        m_ObjectToWorldAt = SizeOfPackedMatrix * 2;
        m_WorldToObjectAt = m_ObjectToWorldAt + SizeOfPackedMatrix * MaxInstances;
        m_ColorsAt = m_WorldToObjectAt + SizeOfPackedMatrix * MaxInstances;
        m_Bytes = (m_ColorsAt + SizeOfFloat4 * MaxInstances + 255) / 256 * 256;
        m_Data = new float[m_Bytes / 4];

        m_Buffer = BatchRendererGroup.BufferTarget == BatchBufferTarget.ConstantBuffer
            ? new GraphicsBuffer(GraphicsBuffer.Target.Constant, m_Bytes / 16, 16)
            : new GraphicsBuffer(GraphicsBuffer.Target.Raw, m_Bytes / 4, 4);
        m_Buffer.SetData(m_Data);

        var meta = new NativeArray<MetadataValue>(3, Allocator.Temp);
        meta[0] = new MetadataValue { NameID = Shader.PropertyToID("unity_ObjectToWorld"), Value = PerInstance | (uint)m_ObjectToWorldAt };
        meta[1] = new MetadataValue { NameID = Shader.PropertyToID("unity_WorldToObject"), Value = PerInstance | (uint)m_WorldToObjectAt };
        meta[2] = new MetadataValue { NameID = Shader.PropertyToID("_BaseColor"), Value = PerInstance | (uint)m_ColorsAt };
        m_Batch = BatchRendererGroup.BufferTarget == BatchBufferTarget.ConstantBuffer
            ? m_Brg.AddBatch(meta, m_Buffer.bufferHandle, 0, (uint)m_Bytes)
            : m_Brg.AddBatch(meta, m_Buffer.bufferHandle);
        meta.Dispose();
    }

    void SetInstance(int index, Vector3 pos, Vector3 scale, Color color)
    {
        var m = Matrix4x4.TRS(pos, Quaternion.identity, scale);
        Pack(m_Data, m_ObjectToWorldAt / 4 + index * 12, m);
        Pack(m_Data, m_WorldToObjectAt / 4 + index * 12, m.inverse);
        int o = m_ColorsAt / 4 + index * 4;
        m_Data[o] = color.r; m_Data[o + 1] = color.g; m_Data[o + 2] = color.b; m_Data[o + 3] = color.a;
    }

    void UploadInstances() => m_Buffer.SetData(m_Data);

    static void Pack(float[] data, int at, Matrix4x4 m)
    {
        data[at + 0] = m.m00; data[at + 1] = m.m10; data[at + 2] = m.m20;
        data[at + 3] = m.m01; data[at + 4] = m.m11; data[at + 5] = m.m21;
        data[at + 6] = m.m02; data[at + 7] = m.m12; data[at + 8] = m.m22;
        data[at + 9] = m.m03; data[at + 10] = m.m13; data[at + 11] = m.m23;
    }

    static int PackFade(int instanceIndex, sbyte snorm8) =>
        (instanceIndex & 0x00ffffff) | (((int)(byte)snorm8) << 24);

    Texture2D RenderCapture(string pngName = null)
    {
        var rt = RenderTexture.GetTemporary(Width, Height, 24, RenderTextureFormat.ARGB32);
        m_Camera.targetTexture = rt;
        // Render twice so the Editor's async shader compiler finishes any new variant on render 1.
        m_Camera.Render();
        m_Camera.Render();
        var prev = RenderTexture.active;
        RenderTexture.active = rt;
        var tex = new Texture2D(Width, Height, TextureFormat.RGB24, false);
        tex.ReadPixels(new Rect(0, 0, Width, Height), 0, 0);
        tex.Apply();
        RenderTexture.active = prev;
        m_Camera.targetTexture = null;
        RenderTexture.ReleaseTemporary(rt);
        if (pngName != null && !string.IsNullOrEmpty(s_Out))
            File.WriteAllBytes(Path.Combine(s_Out, pngName + ".png"), tex.EncodeToPNG());
        return tex;
    }

    Color SampleWorld(Texture2D tex, Vector3 worldPos)
    {
        var rt = RenderTexture.GetTemporary(Width, Height, 24);
        m_Camera.targetTexture = rt;
        var v = m_Camera.WorldToViewportPoint(worldPos);
        m_Camera.targetTexture = null;
        RenderTexture.ReleaseTemporary(rt);
        int px = Mathf.Clamp((int)(v.x * Width), 0, Width - 1);
        int py = Mathf.Clamp((int)(v.y * Height), 0, Height - 1);
        return tex.GetPixel(px, py);
    }

    static int[] Rgb255(Color c) => new[] { Mathf.RoundToInt(c.r * 255f), Mathf.RoundToInt(c.g * 255f), Mathf.RoundToInt(c.b * 255f) };

    void UseUrp()
    {
        GraphicsSettings.defaultRenderPipeline = m_UrpRp;
        QualitySettings.renderPipeline = m_UrpRp;
    }

    void UseCustomRp(Action<ScriptableRenderContext, Camera> render)
    {
        m_CustomRp.RenderAction = render;
        GraphicsSettings.defaultRenderPipeline = m_CustomRp;
        QualitySettings.renderPipeline = m_CustomRp;
    }

    // ---- 1. CrossFade Shader (keyword ON/OFF + snorm8 unpacking + global override) ----
    void RunCrossFadeShader()
    {
        UseUrp();
        float[] xs = { -3.0f, -1.5f, 0.0f, 1.5f, 3.0f };
        for (int i = 0; i < 5; i++)
            SetInstance(i, new Vector3(xs[i], 0f, 0f), new Vector3(1.1f, 1.8f, 1f), Color.white);
        UploadInstances();

        m_Emit = (ctx, d) =>
        {
            if (ctx.viewType != BatchCullingViewType.Camera) return;
            int align = UnsafeUtility.AlignOf<long>();
            d->drawCommands = (BatchDrawCommand*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawCommand>() * 5, align, Allocator.TempJob);
            d->drawRanges = (BatchDrawRange*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawRange>(), align, Allocator.TempJob);
            d->visibleInstances = (int*)UnsafeUtility.Malloc(5 * sizeof(int), align, Allocator.TempJob);
            d->drawCommandCount = 5;
            d->drawRangeCount = 1;
            d->visibleInstanceCount = 5;

            d->visibleInstances[0] = PackFade(0, 64);
            d->visibleInstances[1] = PackFade(1, -64);
            d->visibleInstances[2] = PackFade(2, 127);
            d->visibleInstances[3] = 3;
            d->visibleInstances[4] = PackFade(4, 64);

            BatchDrawCommandFlags[] flags =
            {
                BatchDrawCommandFlags.LODCrossFadeKeyword | BatchDrawCommandFlags.LODCrossFadeValuePacked,
                BatchDrawCommandFlags.LODCrossFadeKeyword | BatchDrawCommandFlags.LODCrossFadeValuePacked,
                BatchDrawCommandFlags.LODCrossFadeKeyword | BatchDrawCommandFlags.LODCrossFadeValuePacked,
                BatchDrawCommandFlags.LODCrossFadeKeyword,
                BatchDrawCommandFlags.LODCrossFadeValuePacked,
            };
            for (int i = 0; i < 5; i++)
            {
                d->drawCommands[i] = new BatchDrawCommand
                {
                    visibleOffset = (uint)i, visibleCount = 1,
                    batchID = m_Batch, meshID = m_QuadMeshId, materialID = m_CrossFadeMatId,
                    splitVisibilityMask = 0xff, flags = flags[i],
                };
            }
            d->drawRanges[0] = new BatchDrawRange
            {
                drawCommandsType = BatchDrawCommandType.Direct, drawCommandsBegin = 0, drawCommandsCount = 5,
                filterSettings = new BatchFilterSettings { renderingLayerMask = uint.MaxValue },
            };
        };

        var tex = RenderCapture("crossfade_shader");
        for (int i = 0; i < 5; i++)
            Row($"crossfade_shader.q{i}", Rgb255(SampleWorld(tex, new Vector3(xs[i], 0f, 0f))));
        DestroyImmediate(tex);

        // Control: global LOD_FADE_CROSSFADE enabled -> q4 (without LODCrossFadeKeyword) still has G=0, and global keyword stays enabled after render.
        Shader.EnableKeyword("LOD_FADE_CROSSFADE");
        try
        {
            var texG = RenderCapture("crossfade_global_on");
            for (int i = 0; i < 5; i++)
                Row($"crossfade_global_on.q{i}", Rgb255(SampleWorld(texG, new Vector3(xs[i], 0f, 0f))));
            Row("crossfade_global_on.stillEnabled", Shader.IsKeywordEnabled("LOD_FADE_CROSSFADE"));
            DestroyImmediate(texG);
        }
        finally
        {
            Shader.DisableKeyword("LOD_FADE_CROSSFADE");
        }
    }

    // ---- 2. CrossFade URP Lit (real dithered cubes + shadows + QualitySettings.enableLODCrossFade control) ----
    void RunCrossFadeUrpLit()
    {
        UseUrp();
        var floor = GameObject.CreatePrimitive(PrimitiveType.Quad);
        floor.transform.SetPositionAndRotation(new Vector3(0f, -1.2f, 0.5f), Quaternion.Euler(90f, 0f, 0f));
        floor.transform.localScale = new Vector3(12f, 8f, 1f);
        var floorMat = new Material(Shader.Find("Universal Render Pipeline/Lit"));
        floorMat.SetColor("_BaseColor", Color.white);
        floor.GetComponent<MeshRenderer>().sharedMaterial = floorMat;

        var savedPos = m_Camera.transform.position;
        var savedRot = m_Camera.transform.rotation;
        bool savedOrtho = m_Camera.orthographic;
        m_Camera.orthographic = false;
        m_Camera.fieldOfView = 45f;
        m_Camera.transform.SetPositionAndRotation(new Vector3(0f, 1.5f, -6.5f), Quaternion.Euler(14f, 0f, 0f));

        float[] xs = { -2.4f, -0.8f, 0.8f, 2.4f };
        Color[] cols = { new Color(0.9f, 0.2f, 0.2f, 1f), new Color(0.2f, 0.85f, 0.25f, 1f), new Color(0.2f, 0.4f, 0.95f, 1f), new Color(0.95f, 0.8f, 0.15f, 1f) };
        for (int i = 0; i < 4; i++)
            SetInstance(i, new Vector3(xs[i], -0.2f, 0f), new Vector3(1.1f, 1.6f, 1.1f), cols[i]);
        UploadInstances();

        m_Emit = (ctx, d) =>
        {
            int align = UnsafeUtility.AlignOf<long>();
            d->drawCommands = (BatchDrawCommand*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawCommand>() * 4, align, Allocator.TempJob);
            d->drawRanges = (BatchDrawRange*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawRange>(), align, Allocator.TempJob);
            d->visibleInstances = (int*)UnsafeUtility.Malloc(4 * sizeof(int), align, Allocator.TempJob);
            d->drawCommandCount = 4;
            d->drawRangeCount = 1;
            d->visibleInstanceCount = 4;

            d->visibleInstances[0] = PackFade(0, 64);
            d->visibleInstances[1] = PackFade(1, -64);
            d->visibleInstances[2] = PackFade(2, 127);
            d->visibleInstances[3] = PackFade(3, 64);

            BatchDrawCommandFlags[] flags =
            {
                BatchDrawCommandFlags.LODCrossFadeKeyword | BatchDrawCommandFlags.LODCrossFadeValuePacked,
                BatchDrawCommandFlags.LODCrossFadeKeyword | BatchDrawCommandFlags.LODCrossFadeValuePacked,
                BatchDrawCommandFlags.LODCrossFadeKeyword | BatchDrawCommandFlags.LODCrossFadeValuePacked,
                BatchDrawCommandFlags.LODCrossFadeValuePacked, // Control: no LODCrossFadeKeyword
            };
            for (int i = 0; i < 4; i++)
            {
                d->drawCommands[i] = new BatchDrawCommand
                {
                    visibleOffset = (uint)i, visibleCount = 1,
                    batchID = m_Batch, meshID = m_CubeMeshId, materialID = m_LitMatId,
                    splitVisibilityMask = 0xff, flags = flags[i],
                };
            }
            d->drawRanges[0] = new BatchDrawRange
            {
                drawCommandsType = BatchDrawCommandType.Direct, drawCommandsBegin = 0, drawCommandsCount = 4,
                filterSettings = new BatchFilterSettings
                {
                    renderingLayerMask = uint.MaxValue,
                    shadowCastingMode = ShadowCastingMode.On,
                    receiveShadows = true,
                },
            };
        };

        var tex = RenderCapture("crossfade_urp_lit");
        // Check whether cubes 0 & 1 show dither holes (non-uniform pixels) vs cube 2 & 3 (solid).
        RecordDitherStats("crossfade_urp_lit", tex, xs);
        DestroyImmediate(tex);

        bool prevQuality = QualitySettings.enableLODCrossFade;
        QualitySettings.enableLODCrossFade = false;
        try
        {
            var texQ = RenderCapture("crossfade_quality_off");
            RecordDitherStats("crossfade_quality_off", texQ, xs);
            DestroyImmediate(texQ);
        }
        finally
        {
            QualitySettings.enableLODCrossFade = prevQuality;
            m_Camera.orthographic = savedOrtho;
            m_Camera.transform.SetPositionAndRotation(savedPos, savedRot);
            DestroyImmediate(floor);
            DestroyImmediate(floorMat);
        }
    }

    void RecordDitherStats(string prefix, Texture2D tex, float[] xs)
    {
        var rt = RenderTexture.GetTemporary(Width, Height, 24);
        m_Camera.targetTexture = rt;
        for (int i = 0; i < xs.Length; i++)
        {
            var v = m_Camera.WorldToViewportPoint(new Vector3(xs[i], -0.2f, -0.55f));
            int cx = Mathf.Clamp((int)(v.x * Width), 8, Width - 9);
            int cy = Mathf.Clamp((int)(v.y * Height), 8, Height - 9);
            int holePixels = 0;
            for (int dy = -6; dy <= 6; dy++)
                for (int dx = -6; dx <= 6; dx++)
                {
                    var p = tex.GetPixel(cx + dx, cy + dy);
                    float chroma = Mathf.Max(p.r, Mathf.Max(p.g, p.b)) - Mathf.Min(p.r, Mathf.Min(p.g, p.b));
                    if (chroma < 0.15f) holePixels++;
                }
            Row($"{prefix}.c{i}.dithered", holePixels > 10);
        }
        m_Camera.targetTexture = null;
        RenderTexture.ReleaseTemporary(rt);
    }

    // ---- 3. BatchFilterSettings.batchLayer vs FilteringSettings.batchLayerMask ----
    void RunFilterBatchLayer()
    {
        float[] xs = { -2.7f, -0.9f, 0.9f, 2.7f };
        Color[] cols = { Color.red, Color.green, Color.blue, Color.yellow };
        for (int i = 0; i < 4; i++)
            SetInstance(i, new Vector3(xs[i], 0f, 0f), new Vector3(1.2f, 2.0f, 1f), cols[i]);
        UploadInstances();

        m_Emit = (ctx, d) =>
        {
            if (ctx.viewType != BatchCullingViewType.Camera) return;
            int align = UnsafeUtility.AlignOf<long>();
            d->drawCommands = (BatchDrawCommand*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawCommand>() * 4, align, Allocator.TempJob);
            d->drawRanges = (BatchDrawRange*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawRange>() * 4, align, Allocator.TempJob);
            d->visibleInstances = (int*)UnsafeUtility.Malloc(4 * sizeof(int), align, Allocator.TempJob);
            d->drawCommandCount = 4;
            d->drawRangeCount = 4;
            d->visibleInstanceCount = 4;
            for (int i = 0; i < 4; i++)
            {
                d->visibleInstances[i] = i;
                d->drawCommands[i] = new BatchDrawCommand
                {
                    visibleOffset = (uint)i, visibleCount = 1,
                    batchID = m_Batch, meshID = m_QuadMeshId, materialID = m_UnlitMatId, splitVisibilityMask = 0xff,
                };
                d->drawRanges[i] = new BatchDrawRange
                {
                    drawCommandsType = BatchDrawCommandType.Direct, drawCommandsBegin = (uint)i, drawCommandsCount = 1,
                    filterSettings = new BatchFilterSettings { renderingLayerMask = uint.MaxValue, batchLayer = (byte)i },
                };
            }
        };

        UseCustomRp((ctx, cam) =>
        {
            ctx.SetupCameraProperties(cam);
            var cmd = new CommandBuffer();
            cmd.ClearRenderTarget(true, true, cam.backgroundColor);
            ctx.ExecuteCommandBuffer(cmd);
            cmd.Release();
            if (!cam.TryGetCullingParameters(out var p)) return;
            var culling = ctx.Cull(ref p);
            var draw = new DrawingSettings(new ShaderTagId("UniversalForward"), new SortingSettings(cam));
            draw.SetShaderPassName(1, new ShaderTagId("SRPDefaultUnlit"));
            var filter = new FilteringSettings(RenderQueueRange.all) { batchLayerMask = (1u << 1) | (1u << 3) };
            var rlp = new RendererListParams(culling, draw, filter);
            var list = ctx.CreateRendererList(ref rlp);
            var drawCmd = new CommandBuffer();
            drawCmd.DrawRendererList(list);
            ctx.ExecuteCommandBuffer(drawCmd);
            drawCmd.Release();
        });

        var tex = RenderCapture("filter_batch_layer");
        for (int i = 0; i < 4; i++)
            Row($"filter_batch_layer.q{i}", Rgb255(SampleWorld(tex, new Vector3(xs[i], 0f, 0f))));
        DestroyImmediate(tex);
    }

    // ---- 4. BatchFilterSettings.rendererPriority ----
    void RunFilterPriority()
    {
        var green = new Color(0.1f, 0.9f, 0.2f, 0.8f);
        var red = new Color(0.95f, 0.15f, 0.1f, 0.8f);
        var blue = new Color(0.1f, 0.2f, 0.95f, 0.8f);

        // Pair A (-2.2): green (-5) then red (+10) -> red on top
        SetInstance(0, new Vector3(-2.2f, 0f, 0f), new Vector3(1.5f, 2.0f, 1f), green);
        SetInstance(1, new Vector3(-2.2f, 0f, 0f), new Vector3(1.5f, 2.0f, 1f), red);
        // Pair B (0.0): green (+5) then red (-10) -> green on top (reverse of Pair A)
        SetInstance(2, new Vector3(0.0f, 0f, 0f), new Vector3(1.5f, 2.0f, 1f), green);
        SetInstance(3, new Vector3(0.0f, 0f, 0f), new Vector3(1.5f, 2.0f, 1f), red);
        // Pair C (+2.2): ordinary blue renderer (priority 0) + BRG green (-5) + BRG red (+5)
        SetInstance(4, new Vector3(2.2f, 0f, 0f), new Vector3(1.5f, 2.0f, 1f), green);
        SetInstance(5, new Vector3(2.2f, 0f, 0f), new Vector3(1.5f, 2.0f, 1f), red);
        UploadInstances();

        var blueGo = GameObject.CreatePrimitive(PrimitiveType.Quad);
        blueGo.transform.position = new Vector3(2.2f, 0f, 0f);
        blueGo.transform.localScale = new Vector3(1.5f, 2.0f, 1f);
        var blueMat = new Material(m_TransparentMat);
        blueMat.SetColor("_BaseColor", blue);
        var blueMr = blueGo.GetComponent<MeshRenderer>();
        blueMr.sharedMaterial = blueMat;
        blueMr.rendererPriority = 0;

        int[] priorities = { -5, 10, 5, -10, -5, 5 };
        m_Emit = (ctx, d) =>
        {
            if (ctx.viewType != BatchCullingViewType.Camera) return;
            int align = UnsafeUtility.AlignOf<long>();
            d->drawCommands = (BatchDrawCommand*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawCommand>() * 6, align, Allocator.TempJob);
            d->drawRanges = (BatchDrawRange*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawRange>() * 6, align, Allocator.TempJob);
            d->visibleInstances = (int*)UnsafeUtility.Malloc(6 * sizeof(int), align, Allocator.TempJob);
            d->drawCommandCount = 6;
            d->drawRangeCount = 6;
            d->visibleInstanceCount = 6;
            for (int i = 0; i < 6; i++)
            {
                d->visibleInstances[i] = i;
                d->drawCommands[i] = new BatchDrawCommand
                {
                    visibleOffset = (uint)i, visibleCount = 1,
                    batchID = m_Batch, meshID = m_QuadMeshId, materialID = m_TransparentMatId, splitVisibilityMask = 0xff,
                };
                d->drawRanges[i] = new BatchDrawRange
                {
                    drawCommandsType = BatchDrawCommandType.Direct, drawCommandsBegin = (uint)i, drawCommandsCount = 1,
                    filterSettings = new BatchFilterSettings { renderingLayerMask = uint.MaxValue, rendererPriority = priorities[i] },
                };
            }
        };

        UseCustomRp((ctx, cam) =>
        {
            ctx.SetupCameraProperties(cam);
            var cmd = new CommandBuffer();
            cmd.ClearRenderTarget(true, true, cam.backgroundColor);
            ctx.ExecuteCommandBuffer(cmd);
            cmd.Release();
            if (!cam.TryGetCullingParameters(out var p)) return;
            var culling = ctx.Cull(ref p);
            var sort = new SortingSettings(cam) { criteria = SortingCriteria.RendererPriority | SortingCriteria.CommonTransparent };
            var draw = new DrawingSettings(new ShaderTagId("UniversalForward"), sort);
            draw.SetShaderPassName(1, new ShaderTagId("SRPDefaultUnlit"));
            var filter = new FilteringSettings(RenderQueueRange.all);
            var rlp = new RendererListParams(culling, draw, filter);
            var list = ctx.CreateRendererList(ref rlp);
            var drawCmd = new CommandBuffer();
            drawCmd.DrawRendererList(list);
            ctx.ExecuteCommandBuffer(drawCmd);
            drawCmd.Release();
        });

        try
        {
            var tex = RenderCapture("filter_priority");
            Row("filter_priority.pairA", Rgb255(SampleWorld(tex, new Vector3(-2.2f, 0f, 0f))));
            Row("filter_priority.pairB", Rgb255(SampleWorld(tex, new Vector3(0.0f, 0f, 0f))));
            Row("filter_priority.pairC", Rgb255(SampleWorld(tex, new Vector3(2.2f, 0f, 0f))));
            DestroyImmediate(tex);
        }
        finally
        {
            DestroyImmediate(blueGo);
            DestroyImmediate(blueMat);
        }
    }

    // ---- 5. BatchFilterSettings.sceneCullingMask vs camera.overrideSceneCullingMask ----
    void RunFilterSceneMask()
    {
        float[] xs = { -2.2f, 0.0f, 2.2f };
        Color[] cols = { Color.red, Color.green, Color.blue };
        for (int i = 0; i < 3; i++)
            SetInstance(i, new Vector3(xs[i], 0f, 0f), new Vector3(1.4f, 2.0f, 1f), cols[i]);
        UploadInstances();

        ulong seenMask = 0;
        m_Emit = (ctx, d) =>
        {
            if (ctx.viewType != BatchCullingViewType.Camera) return;
            seenMask = ctx.sceneCullingMask;
            int align = UnsafeUtility.AlignOf<long>();
            d->drawCommands = (BatchDrawCommand*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawCommand>() * 3, align, Allocator.TempJob);
            d->drawRanges = (BatchDrawRange*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawRange>() * 3, align, Allocator.TempJob);
            d->visibleInstances = (int*)UnsafeUtility.Malloc(3 * sizeof(int), align, Allocator.TempJob);
            d->drawCommandCount = 3;
            d->drawRangeCount = 3;
            d->visibleInstanceCount = 3;
            for (int i = 0; i < 3; i++)
            {
                d->visibleInstances[i] = i;
                d->drawCommands[i] = new BatchDrawCommand
                {
                    visibleOffset = (uint)i, visibleCount = 1,
                    batchID = m_Batch, meshID = m_QuadMeshId, materialID = m_UnlitMatId, splitVisibilityMask = 0xff,
                };
                var fs = new BatchFilterSettings { renderingLayerMask = uint.MaxValue };
                if (i == 0) fs.sceneCullingMask = 1UL << 10;
                else if (i == 1) fs.sceneCullingMask = 1UL << 11;
                // i == 2 leaves sceneCullingMask unset (default)
                d->drawRanges[i] = new BatchDrawRange
                {
                    drawCommandsType = BatchDrawCommandType.Direct, drawCommandsBegin = (uint)i, drawCommandsCount = 1,
                    filterSettings = fs,
                };
            }
        };

        UseCustomRp((ctx, cam) =>
        {
            ctx.SetupCameraProperties(cam);
            var cmd = new CommandBuffer();
            cmd.ClearRenderTarget(true, true, cam.backgroundColor);
            ctx.ExecuteCommandBuffer(cmd);
            cmd.Release();
            if (!cam.TryGetCullingParameters(out var p)) return;
            var culling = ctx.Cull(ref p);
            var draw = new DrawingSettings(new ShaderTagId("UniversalForward"), new SortingSettings(cam));
            draw.SetShaderPassName(1, new ShaderTagId("SRPDefaultUnlit"));
            var rlp = new RendererListParams(culling, draw, new FilteringSettings(RenderQueueRange.all));
            var list = ctx.CreateRendererList(ref rlp);
            var drawCmd = new CommandBuffer();
            drawCmd.DrawRendererList(list);
            ctx.ExecuteCommandBuffer(drawCmd);
            drawCmd.Release();
        });

        ulong prevMask = m_Camera.overrideSceneCullingMask;
        try
        {
            m_Camera.overrideSceneCullingMask = 1UL << 10;
            var texCustom = RenderCapture("filter_scene_mask_custom");
            Row("filter_scene_mask_custom.ctxMask", seenMask.ToString(CultureInfo.InvariantCulture));
            for (int i = 0; i < 3; i++)
                Row($"filter_scene_mask_custom.q{i}", Rgb255(SampleWorld(texCustom, new Vector3(xs[i], 0f, 0f))));
            DestroyImmediate(texCustom);

            m_Camera.overrideSceneCullingMask = 0UL;
            var texDefault = RenderCapture("filter_scene_mask_default");
            Row("filter_scene_mask_default.ctxMask", seenMask.ToString(CultureInfo.InvariantCulture));
            for (int i = 0; i < 3; i++)
                Row($"filter_scene_mask_default.q{i}", Rgb255(SampleWorld(texDefault, new Vector3(xs[i], 0f, 0f))));
            DestroyImmediate(texDefault);
        }
        finally
        {
            m_Camera.overrideSceneCullingMask = prevMask;
        }
    }

    // ---- 6. motionMode + HasMotion + excludeMotionVectorObjects + MotionVectors pass ----
    void RunFilterMotion()
    {
        float[] xs = { -2.7f, -0.9f, 0.9f, 2.7f };
        Color[] cols = { Color.red, Color.green, Color.blue, Color.yellow };
        for (int i = 0; i < 4; i++)
            SetInstance(i, new Vector3(xs[i], 0f, 0f), new Vector3(1.2f, 2.0f, 1f), cols[i]);
        UploadInstances();

        // Q0: Object + HasMotion; Q1: Object without HasMotion; Q2: Camera + HasMotion; Q3: ForceNoMotion without HasMotion
        var modes = new[] { MotionVectorGenerationMode.Object, MotionVectorGenerationMode.Object, MotionVectorGenerationMode.Camera, MotionVectorGenerationMode.ForceNoMotion };
        var cmdFlags = new[] { BatchDrawCommandFlags.HasMotion, BatchDrawCommandFlags.None, BatchDrawCommandFlags.HasMotion, BatchDrawCommandFlags.None };

        m_Emit = (ctx, d) =>
        {
            if (ctx.viewType != BatchCullingViewType.Camera) return;
            int align = UnsafeUtility.AlignOf<long>();
            d->drawCommands = (BatchDrawCommand*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawCommand>() * 4, align, Allocator.TempJob);
            d->drawRanges = (BatchDrawRange*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawRange>() * 4, align, Allocator.TempJob);
            d->visibleInstances = (int*)UnsafeUtility.Malloc(4 * sizeof(int), align, Allocator.TempJob);
            d->drawCommandCount = 4;
            d->drawRangeCount = 4;
            d->visibleInstanceCount = 4;
            for (int i = 0; i < 4; i++)
            {
                d->visibleInstances[i] = i;
                d->drawCommands[i] = new BatchDrawCommand
                {
                    visibleOffset = (uint)i, visibleCount = 1,
                    batchID = m_Batch, meshID = m_QuadMeshId, materialID = m_CrossFadeMatId,
                    splitVisibilityMask = 0xff, flags = cmdFlags[i],
                };
                d->drawRanges[i] = new BatchDrawRange
                {
                    drawCommandsType = BatchDrawCommandType.Direct, drawCommandsBegin = (uint)i, drawCommandsCount = 1,
                    filterSettings = new BatchFilterSettings { renderingLayerMask = uint.MaxValue, motionMode = modes[i] },
                };
            }
        };

        // Control: excludeMotionVectorObjects = false (all 4 quads draw)
        UseCustomRp((ctx, cam) =>
        {
            ctx.SetupCameraProperties(cam);
            var cmd = new CommandBuffer();
            cmd.ClearRenderTarget(true, true, cam.backgroundColor);
            ctx.ExecuteCommandBuffer(cmd);
            cmd.Release();
            if (!cam.TryGetCullingParameters(out var p)) return;
            var culling = ctx.Cull(ref p);
            var draw = new DrawingSettings(new ShaderTagId("UniversalForward"), new SortingSettings(cam));
            var filter = new FilteringSettings(RenderQueueRange.all) { excludeMotionVectorObjects = false };
            var rlp = new RendererListParams(culling, draw, filter);
            var list = ctx.CreateRendererList(ref rlp);
            var drawCmd = new CommandBuffer();
            drawCmd.DrawRendererList(list);
            ctx.ExecuteCommandBuffer(drawCmd);
            drawCmd.Release();
        });
        var texNone = RenderCapture("filter_motion_none");
        for (int i = 0; i < 4; i++)
            Row($"filter_motion_none.q{i}", Rgb255(SampleWorld(texNone, new Vector3(xs[i], 0f, 0f))));
        DestroyImmediate(texNone);

        // Pass A: excludeMotionVectorObjects = true
        UseCustomRp((ctx, cam) =>
        {
            ctx.SetupCameraProperties(cam);
            var cmd = new CommandBuffer();
            cmd.ClearRenderTarget(true, true, cam.backgroundColor);
            ctx.ExecuteCommandBuffer(cmd);
            cmd.Release();
            if (!cam.TryGetCullingParameters(out var p)) return;
            var culling = ctx.Cull(ref p);
            var draw = new DrawingSettings(new ShaderTagId("UniversalForward"), new SortingSettings(cam));
            var filter = new FilteringSettings(RenderQueueRange.all) { excludeMotionVectorObjects = true };
            var rlp = new RendererListParams(culling, draw, filter);
            var list = ctx.CreateRendererList(ref rlp);
            var drawCmd = new CommandBuffer();
            drawCmd.DrawRendererList(list);
            ctx.ExecuteCommandBuffer(drawCmd);
            drawCmd.Release();
        });
        var texExcl = RenderCapture("filter_motion_exclude");
        for (int i = 0; i < 4; i++)
            Row($"filter_motion_exclude.q{i}", Rgb255(SampleWorld(texExcl, new Vector3(xs[i], 0f, 0f))));
        DestroyImmediate(texExcl);

        // Pass A2: excludeMotionVectorObjects = true with MotionVectors pass disabled on the material:
        // HasMotion commands (q0, q2) remain excluded while non-HasMotion commands (q1, q3) draw.
        m_CrossFadeMat.SetShaderPassEnabled("MotionVectors", false);
        try
        {
            var texExclDis = RenderCapture("filter_motion_exclude_disabled");
            for (int i = 0; i < 4; i++)
                Row($"filter_motion_exclude_disabled.q{i}", Rgb255(SampleWorld(texExclDis, new Vector3(xs[i], 0f, 0f))));
            DestroyImmediate(texExclDis);
        }
        finally
        {
            m_CrossFadeMat.SetShaderPassEnabled("MotionVectors", true);
        }

        // Pass B: MotionVectors pass with PerObjectData.MotionVectors
        UseCustomRp((ctx, cam) =>
        {
            ctx.SetupCameraProperties(cam);
            var cmd = new CommandBuffer();
            cmd.ClearRenderTarget(true, true, cam.backgroundColor);
            ctx.ExecuteCommandBuffer(cmd);
            cmd.Release();
            if (!cam.TryGetCullingParameters(out var p)) return;
            var culling = ctx.Cull(ref p);
            var draw = new DrawingSettings(new ShaderTagId("MotionVectors"), new SortingSettings(cam))
            {
                perObjectData = PerObjectData.MotionVectors,
            };
            var rlp = new RendererListParams(culling, draw, new FilteringSettings(RenderQueueRange.all));
            var list = ctx.CreateRendererList(ref rlp);
            var drawCmd = new CommandBuffer();
            drawCmd.DrawRendererList(list);
            ctx.ExecuteCommandBuffer(drawCmd);
            drawCmd.Release();
        });
        var texMv = RenderCapture("filter_motion_pass");
        for (int i = 0; i < 4; i++)
            Row($"filter_motion_pass.q{i}", Rgb255(SampleWorld(texMv, new Vector3(xs[i], 0f, 0f))));
        DestroyImmediate(texMv);
    }

    // ---- 7. ShadowDrawingSettings: staticShadowCaster, batchLayerMask, useRenderingLayerMaskTest, LODCrossFadeKeyword ----
    void RunFilterShadows()
    {
        float[] xs = { -2.7f, -0.9f, 0.9f, 2.7f };
        // Q0: static=true, batchLayer=0, rlm=1, LODCrossFadeKeyword=ON
        // Q1: static=false, batchLayer=0, rlm=2, LODCrossFadeKeyword=OFF
        // Q2: static=true, batchLayer=2, rlm=1, LODCrossFadeKeyword=ON
        // Q3: static=false, batchLayer=2, rlm=2, LODCrossFadeKeyword=OFF
        Color[] cols = { new Color(1f, 0f, 0.2f, 1f), new Color(1f, 0f, 0.5f, 1f), new Color(1f, 0f, 0.8f, 1f), new Color(0.5f, 0f, 1f, 1f) };
        for (int i = 0; i < 4; i++)
            SetInstance(i, new Vector3(xs[i], 0f, 0f), new Vector3(1.2f, 2.0f, 1f), cols[i]);
        UploadInstances();

        bool[] statics = { true, false, true, false };
        byte[] batchLayers = { 0, 0, 2, 2 };
        uint[] rlms = { 1u, 2u, 1u, 2u };
        BatchDrawCommandFlags[] cmdFlags =
        {
            BatchDrawCommandFlags.LODCrossFadeKeyword,
            BatchDrawCommandFlags.None,
            BatchDrawCommandFlags.LODCrossFadeKeyword,
            BatchDrawCommandFlags.None,
        };

        m_Emit = (ctx, d) =>
        {
            if (ctx.viewType != BatchCullingViewType.Light) return;
            int align = UnsafeUtility.AlignOf<long>();
            d->drawCommands = (BatchDrawCommand*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawCommand>() * 4, align, Allocator.TempJob);
            d->drawRanges = (BatchDrawRange*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawRange>() * 4, align, Allocator.TempJob);
            d->visibleInstances = (int*)UnsafeUtility.Malloc(4 * sizeof(int), align, Allocator.TempJob);
            d->drawCommandCount = 4;
            d->drawRangeCount = 4;
            d->visibleInstanceCount = 4;
            for (int i = 0; i < 4; i++)
            {
                d->visibleInstances[i] = i;
                d->drawCommands[i] = new BatchDrawCommand
                {
                    visibleOffset = (uint)i, visibleCount = 1,
                    batchID = m_Batch, meshID = m_QuadMeshId, materialID = m_CrossFadeMatId,
                    splitVisibilityMask = 0xff, flags = cmdFlags[i],
                };
                d->drawRanges[i] = new BatchDrawRange
                {
                    drawCommandsType = BatchDrawCommandType.Direct, drawCommandsBegin = (uint)i, drawCommandsCount = 1,
                    filterSettings = new BatchFilterSettings
                    {
                        renderingLayerMask = rlms[i],
                        shadowCastingMode = ShadowCastingMode.On,
                        staticShadowCaster = statics[i],
                        batchLayer = batchLayers[i],
                    },
                };
            }
        };

        void RunShadowCase(string tag, ShadowObjectsFilter filter, uint batchLayerMask, bool useRlm, int lightRlm)
        {
            int prevLightRlm = m_Light.renderingLayerMask;
            m_Light.renderingLayerMask = lightRlm;
            UseCustomRp((ctx, cam) =>
            {
                ctx.SetupCameraProperties(cam);
                var cmd = new CommandBuffer();
                cmd.ClearRenderTarget(true, true, cam.backgroundColor);
                ctx.ExecuteCommandBuffer(cmd);
                cmd.Release();
                if (!cam.TryGetCullingParameters(out var p)) return;
                var culling = ctx.Cull(ref p);
                int lightIndex = -1;
                for (int i = 0; i < culling.visibleLights.Length; i++)
                    if (culling.visibleLights[i].light == m_Light) { lightIndex = i; break; }
                if (lightIndex < 0) return;

                culling.ComputeDirectionalShadowMatricesAndCullingPrimitives(lightIndex, 0, 1, new Vector3(1f, 0f, 0f), 256, 0.1f, out _, out _, out var splitData);
                var splits = new NativeArray<ShadowSplitData>(1, Allocator.Temp);
                splits[0] = splitData;
                var infos = new NativeArray<LightShadowCasterCullingInfo>(culling.visibleLights.Length, Allocator.Temp);
                infos[lightIndex] = new LightShadowCasterCullingInfo
                {
                    splitRange = new RangeInt(0, 1),
                    projectionType = BatchCullingProjectionType.Orthographic,
                    splitExclusionMask = 0,
                };
                var cullInfos = new ShadowCastersCullingInfos { splitBuffer = splits, perLightInfos = infos };
                ctx.CullShadowCasters(culling, cullInfos);
                splits.Dispose();
                infos.Dispose();

                var sd = new ShadowDrawingSettings(culling, lightIndex)
                {
                    objectsFilter = filter,
                    batchLayerMask = batchLayerMask,
                    useRenderingLayerMaskTest = useRlm,
                    splitIndex = 0,
                };
                var shadowList = ctx.CreateShadowRendererList(ref sd);
                var drawCmd = new CommandBuffer();
                drawCmd.DrawRendererList(shadowList);
                ctx.ExecuteCommandBuffer(drawCmd);
                drawCmd.Release();
            });
            try
            {
                var tex = RenderCapture(tag);
                for (int i = 0; i < 4; i++)
                    Row($"{tag}.q{i}", Rgb255(SampleWorld(tex, new Vector3(xs[i], 0f, 0f))));
                DestroyImmediate(tex);
            }
            finally
            {
                m_Light.renderingLayerMask = prevLightRlm;
            }
        }

        RunShadowCase("shadow_all_crossfade", ShadowObjectsFilter.AllObjects, uint.MaxValue, false, -1);
        RunShadowCase("shadow_dynamic_only", ShadowObjectsFilter.DynamicOnly, uint.MaxValue, false, -1);
        RunShadowCase("shadow_static_only", ShadowObjectsFilter.StaticOnly, uint.MaxValue, false, -1);
        RunShadowCase("shadow_batch_layer2", ShadowObjectsFilter.AllObjects, 1u << 2, false, -1);
        RunShadowCase("shadow_rlm_mask2", ShadowObjectsFilter.AllObjects, uint.MaxValue, true, 2);
    }

    // ---- 8. BatchDrawCommandIndirect with HasSortingPosition ----
    void RunIndirectSorting()
    {
        UseUrp();
        var green = new Color(0.1f, 0.9f, 0.2f, 0.8f);
        var red = new Color(0.95f, 0.15f, 0.1f, 0.8f);

        // Pair A (-1.6): green (pos z=+2, far) vs red (pos z=-2, near) -> red on top
        SetInstance(0, new Vector3(-1.6f, 0f, 0f), new Vector3(1.6f, 2.0f, 1f), green);
        SetInstance(1, new Vector3(-1.6f, 0f, 0f), new Vector3(1.6f, 2.0f, 1f), red);
        // Pair B (+1.6): green (pos z=-2, near) vs red (pos z=+2, far) -> green on top
        SetInstance(2, new Vector3(1.6f, 0f, 0f), new Vector3(1.6f, 2.0f, 1f), green);
        SetInstance(3, new Vector3(1.6f, 0f, 0f), new Vector3(1.6f, 2.0f, 1f), red);
        UploadInstances();

        bool cb = BatchRendererGroup.BufferTarget == BatchBufferTarget.ConstantBuffer;
        m_IndirectVisible = new GraphicsBuffer(
            cb ? GraphicsBuffer.Target.Constant : GraphicsBuffer.Target.Raw,
            cb ? 16 : 4,
            cb ? 16 : 4);
        var visData = new int[cb ? 64 : 4];
        for (int i = 0; i < 4; i++) visData[i] = i;
        m_IndirectVisible.SetData(visData);

        uint indexCount = m_QuadMesh.GetIndexCount(0);
        m_IndirectArgs = new GraphicsBuffer(GraphicsBuffer.Target.IndirectArguments, 4, GraphicsBuffer.IndirectDrawIndexedArgs.size);
        var args = new GraphicsBuffer.IndirectDrawIndexedArgs[4];
        for (int i = 0; i < 4; i++)
            args[i] = new GraphicsBuffer.IndirectDrawIndexedArgs { indexCountPerInstance = indexCount, instanceCount = 1 };
        m_IndirectArgs.SetData(args);

        Vector3[] sortPos =
        {
            new Vector3(-1.6f, 0f, 2f),  // 0: green far
            new Vector3(-1.6f, 0f, -2f), // 1: red near
            new Vector3(1.6f, 0f, -2f),  // 2: green near
            new Vector3(1.6f, 0f, 2f),   // 3: red far
        };

        m_Emit = (ctx, d) =>
        {
            if (ctx.viewType != BatchCullingViewType.Camera) return;
            int align = UnsafeUtility.AlignOf<long>();
            d->indirectDrawCommands = (BatchDrawCommandIndirect*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawCommandIndirect>() * 4, align, Allocator.TempJob);
            d->drawRanges = (BatchDrawRange*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawRange>(), align, Allocator.TempJob);
            d->instanceSortingPositions = (float*)UnsafeUtility.Malloc(4 * 3 * sizeof(float), align, Allocator.TempJob);
            d->instanceSortingPositionFloatCount = 12;
            d->indirectDrawCommandCount = 4;
            d->drawRangeCount = 1;
            for (int i = 0; i < 4; i++)
            {
                d->instanceSortingPositions[3 * i + 0] = sortPos[i].x;
                d->instanceSortingPositions[3 * i + 1] = sortPos[i].y;
                d->instanceSortingPositions[3 * i + 2] = sortPos[i].z;
                d->indirectDrawCommands[i] = new BatchDrawCommandIndirect
                {
                    flags = BatchDrawCommandFlags.HasSortingPosition,
                    batchID = m_Batch,
                    materialID = m_TransparentMatId,
                    meshID = m_QuadMeshId,
                    splitVisibilityMask = 0xff,
                    sortingPosition = i * 3,
                    topology = MeshTopology.Triangles,
                    visibleInstancesBufferHandle = m_IndirectVisible.bufferHandle,
                    visibleOffset = (uint)i,
                    visibleInstancesBufferWindowOffset = 0,
                    visibleInstancesBufferWindowSizeBytes = cb ? 256u : 0u,
                    indirectArgsBufferHandle = m_IndirectArgs.bufferHandle,
                    indirectArgsBufferOffset = (uint)(i * GraphicsBuffer.IndirectDrawIndexedArgs.size),
                };
            }
            d->drawRanges[0] = new BatchDrawRange
            {
                drawCommandsType = BatchDrawCommandType.Indirect, drawCommandsBegin = 0, drawCommandsCount = 4,
                filterSettings = new BatchFilterSettings { renderingLayerMask = uint.MaxValue },
            };
        };

        var tex = RenderCapture("indirect_sorting");
        Row("indirect_sorting.pairA", Rgb255(SampleWorld(tex, new Vector3(-1.6f, 0f, 0f))));
        Row("indirect_sorting.pairB", Rgb255(SampleWorld(tex, new Vector3(1.6f, 0f, 0f))));
        DestroyImmediate(tex);
    }

    JobHandle OnPerformCulling(BatchRendererGroup group, BatchCullingContext context, BatchCullingOutput output, IntPtr user)
    {
        if (m_Emit != null)
            m_Emit(context, (BatchCullingOutputDrawCommands*)output.drawCommands.GetUnsafePtr());
        return default;
    }

    void Teardown()
    {
        m_Emit = null;
        m_Brg?.Dispose();
        m_Buffer?.Dispose();
        m_IndirectVisible?.Dispose();
        m_IndirectArgs?.Dispose();
        if (m_CrossFadeMat != null) DestroyImmediate(m_CrossFadeMat);
        if (m_LitMat != null) DestroyImmediate(m_LitMat);
        if (m_UnlitMat != null) DestroyImmediate(m_UnlitMat);
        if (m_TransparentMat != null) DestroyImmediate(m_TransparentMat);
        if (m_CustomRp != null) DestroyImmediate(m_CustomRp);
    }

    static void Row(string key, object value)
    {
        var sb = new StringBuilder("{\"k\":\"").Append(key).Append("\",\"v\":");
        switch (value)
        {
            case null: sb.Append("null"); break;
            case bool b: sb.Append(b ? "true" : "false"); break;
            case string s: sb.Append('"').Append(s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n")).Append('"'); break;
            case int[] arr:
                sb.Append('[');
                for (int i = 0; i < arr.Length; i++) { if (i > 0) sb.Append(','); sb.Append(arr[i]); }
                sb.Append(']');
                break;
            default: sb.Append(Convert.ToString(value, CultureInfo.InvariantCulture)); break;
        }
        s_Rows.Add(sb.Append('}').ToString());
    }
}

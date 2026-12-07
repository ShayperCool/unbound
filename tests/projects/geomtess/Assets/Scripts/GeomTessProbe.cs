using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.UIElements;
#if UNITY_EDITOR
using UnityEditor;
#endif

public class UitkProbe : MonoBehaviour
{
    public UIDocument document;
    public Texture2D picture;

    static readonly CultureInfo Inv = CultureInfo.InvariantCulture;
    readonly StringBuilder m_Out = new StringBuilder();

    const int Size = 64;
    RenderTexture m_Rt;
    Texture2D m_Read;
    Matrix4x4 m_Ortho;

    sealed class ConsOverridePipelineAsset : RenderPipelineAsset<ConsOverridePipeline>
    {
        public bool OverrideConservative;
        public Material TargetMaterial;
        protected override RenderPipeline CreatePipeline() => new ConsOverridePipeline(this);
    }

    sealed class ConsOverridePipeline : RenderPipeline
    {
        readonly ConsOverridePipelineAsset m_Asset;
        public ConsOverridePipeline(ConsOverridePipelineAsset asset) => m_Asset = asset;

        protected override void Render(ScriptableRenderContext context, Camera[] cameras)
        {
            foreach (var cam in cameras)
            {
                if (!cam.TryGetCullingParameters(out var cullParams)) continue;
                var cull = context.Cull(ref cullParams);
                context.SetupCameraProperties(cam);
                var cmd = new CommandBuffer();
                cmd.ClearRenderTarget(true, true, Color.black);
                context.ExecuteCommandBuffer(cmd);
                cmd.Release();

                var sort = new SortingSettings(cam);
                var draw = new DrawingSettings(new ShaderTagId("SRPDefaultUnlit"), sort);
                var filter = new FilteringSettings(RenderQueueRange.all);
                var block = new RenderStateBlock(RenderStateMask.Raster)
                {
                    rasterState = new RasterState(CullMode.Off, 0, 0f, true)
                    {
                        conservative = m_Asset.OverrideConservative,
                    },
                };
                context.DrawRenderers(cull, ref draw, ref filter, ref block);
                context.Submit();
            }
        }
    }

    void Start()
    {
        var outDir = Environment.GetEnvironmentVariable("GEOMTESS_OUT");
        if (string.IsNullOrEmpty(outDir)) outDir = Path.Combine(Application.temporaryCachePath, "geomtess");
        Directory.CreateDirectory(outDir);
        var outPath = Path.Combine(outDir, "values.jsonl");

        try
        {
            m_Rt = new RenderTexture(Size, Size, 16, RenderTextureFormat.ARGB32);
            m_Rt.filterMode = FilterMode.Point;
            m_Rt.Create();
            m_Read = new Texture2D(Size, Size, TextureFormat.RGBA32, false);
            m_Ortho = Matrix4x4.Ortho(0, Size, 0, Size, -10, 10);

            RecordCaps();
            RecordConservative();
            RecordGeometry();
            RecordTessellation();
            RecordSubSelection();

            m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
        }
        catch (Exception e)
        {
            Record("fatal", e.GetType().Name + ": " + e.Message);
        }
        finally
        {
            if (m_Rt != null) m_Rt.Release();
            if (m_Read != null) DestroyImmediate(m_Read);
            File.WriteAllText(outPath, m_Out.ToString());
#if UNITY_EDITOR
            if (Application.isBatchMode) EditorApplication.Exit(0);
#endif
        }
    }

    void RecordCaps()
    {
        Record("caps.supportsGeometryShaders", SystemInfo.supportsGeometryShaders ? "true" : "false");
        Record("caps.supportsTessellationShaders", SystemInfo.supportsTessellationShaders ? "true" : "false");
        Record("caps.supportsConservativeRaster", SystemInfo.supportsConservativeRaster ? "true" : "false");
    }

    Color32[] ReadRt()
    {
        var prev = RenderTexture.active;
        RenderTexture.active = m_Rt;
        m_Read.ReadPixels(new Rect(0, 0, Size, Size), 0, 0, false);
        m_Read.Apply(false, false);
        RenderTexture.active = prev;
        return m_Read.GetPixels32();
    }

    static string Px(Color32[] pixels, int x, int y)
    {
        var c = pixels[y * Size + x];
        return string.Format(Inv, "{0},{1},{2},{3}", c.r, c.g, c.b, c.a);
    }

    static int CountLit(Color32[] pixels)
    {
        int n = 0;
        for (int i = 0; i < pixels.Length; i++)
            if (pixels[i].r > 0 || pixels[i].g > 0 || pixels[i].b > 0) n++;
        return n;
    }

    Color32[] DrawCmdMesh(Mesh mesh, Material mat, int pass = 0)
    {
        var cmd = new CommandBuffer();
        cmd.SetRenderTarget(m_Rt);
        cmd.ClearRenderTarget(true, true, new Color(0, 0, 0, 1));
        cmd.SetViewProjectionMatrices(Matrix4x4.identity, m_Ortho);
        cmd.DrawMesh(mesh, Matrix4x4.identity, mat, 0, pass);
        Graphics.ExecuteCommandBuffer(cmd);
        cmd.Release();
        return ReadRt();
    }

    static Mesh MakeTriMesh(Vector3 a, Vector3 b, Vector3 c)
    {
        var m = new Mesh();
        m.vertices = new[] { a, b, c };
        m.uv = new[] { new Vector2(0.1f, 0.1f), new Vector2(0.9f, 0.1f), new Vector2(0.5f, 0.9f) };
        m.SetIndices(new[] { 0, 1, 2 }, MeshTopology.Triangles, 0);
        m.bounds = new Bounds(new Vector3(32, 32, 0), new Vector3(128, 128, 20));
        return m;
    }

    void RecordConservative()
    {
        // Tiny sub-pixel triangle strictly in the lower-left quadrant of pixel (32, 32) — misses center (32.5, 32.5)
        var subTri = MakeTriMesh(
            new Vector3(32.05f, 32.05f, 0),
            new Vector3(32.35f, 32.05f, 0),
            new Vector3(32.05f, 32.35f, 0));
        // Macro diagonal triangle
        var macroTri = MakeTriMesh(
            new Vector3(10.2f, 10.2f, 0),
            new Vector3(50.8f, 10.2f, 0),
            new Vector3(10.2f, 50.8f, 0));

        var matOff = new Material(Shader.Find("Probe/GeomTess/ConsOff"));
        var matOn = new Material(Shader.Find("Probe/GeomTess/ConsOn"));
        var matProp = new Material(Shader.Find("Probe/GeomTess/ConsProp"));

        var pOff = DrawCmdMesh(subTri, matOff);
        Record("conservative.subpixel.off.px", Px(pOff, 32, 32));
        Record("conservative.subpixel.off.lit", CountLit(pOff).ToString(Inv));

        var pOn = DrawCmdMesh(subTri, matOn);
        Record("conservative.subpixel.on.px", Px(pOn, 32, 32));
        Record("conservative.subpixel.on.lit", CountLit(pOn).ToString(Inv));

        matProp.SetFloat("_Cons", 0f);
        var pProp0 = DrawCmdMesh(subTri, matProp);
        Record("conservative.subpixel.prop0.lit", CountLit(pProp0).ToString(Inv));

        matProp.SetFloat("_Cons", 1f);
        var pProp1 = DrawCmdMesh(subTri, matProp);
        Record("conservative.subpixel.prop1.lit", CountLit(pProp1).ToString(Inv));

        var pMacroOff = DrawCmdMesh(macroTri, matOff);
        var pMacroOn = DrawCmdMesh(macroTri, matOn);
        Record("conservative.macro.off.lit", CountLit(pMacroOff).ToString(Inv));
        Record("conservative.macro.on.lit", CountLit(pMacroOn).ToString(Inv));
        Record("conservative.macro.grew", (CountLit(pMacroOn) > CountLit(pMacroOff)) ? "true" : "false");

        // SRP RenderStateBlock RasterState.conservative override
        var prevRp = GraphicsSettings.defaultRenderPipeline;
        var prevQualRp = QualitySettings.renderPipeline;
        var srpAsset = ScriptableObject.CreateInstance<ConsOverridePipelineAsset>();
        var camGo = new GameObject("ConsCam");
        var cam = camGo.AddComponent<Camera>();
        cam.orthographic = true;
        cam.orthographicSize = Size * 0.5f;
        cam.aspect = 1f;
        cam.nearClipPlane = -10f;
        cam.farClipPlane = 10f;
        cam.transform.position = new Vector3(Size * 0.5f, Size * 0.5f, -5f);
        cam.targetTexture = m_Rt;
        cam.clearFlags = CameraClearFlags.SolidColor;
        cam.backgroundColor = Color.black;

        var triGo = new GameObject("SubTriObj");
        triGo.AddComponent<MeshFilter>().sharedMesh = subTri;
        var mr = triGo.AddComponent<MeshRenderer>();

        try
        {
            QualitySettings.renderPipeline = null;
            GraphicsSettings.defaultRenderPipeline = srpAsset;

            mr.sharedMaterial = matOff;
            srpAsset.OverrideConservative = true;
            cam.Render();
            var srpOn = ReadRt();
            Record("conservative.srp.overrideOn.lit", CountLit(srpOn).ToString(Inv));

            mr.sharedMaterial = matOn;
            srpAsset.OverrideConservative = false;
            cam.Render();
            var srpOff = ReadRt();
            Record("conservative.srp.overrideOff.lit", CountLit(srpOff).ToString(Inv));
        }
        finally
        {
            GraphicsSettings.defaultRenderPipeline = prevRp;
            QualitySettings.renderPipeline = prevQualRp;
            DestroyImmediate(srpAsset);
            DestroyImmediate(camGo);
            DestroyImmediate(triGo);
        }

        DestroyImmediate(subTri);
        DestroyImmediate(macroTri);
        DestroyImmediate(matOff);
        DestroyImmediate(matOn);
        DestroyImmediate(matProp);
    }

    void RecordGeometry()
    {
        // 1) Point -> Quad expansion with uniform, texture, and StructuredBuffer
        var dataTex = new Texture2D(2, 1, TextureFormat.RGBA32, false);
        dataTex.filterMode = FilterMode.Point;
        dataTex.SetPixel(0, 0, new Color(0f, 0.5f, 0f, 1f));
        dataTex.SetPixel(1, 0, new Color(0f, 1.0f, 0f, 1f));
        dataTex.Apply(false, false);

        var colBuf = new ComputeBuffer(2, 16);
        colBuf.SetData(new[] { new Vector4(1f, 0f, 0.25f, 1f), new Vector4(0.25f, 0f, 1f, 1f) });

        var ptMesh = new Mesh();
        ptMesh.vertices = new[] { new Vector3(16f, 32f, 0f), new Vector3(48f, 32f, 0f) };
        ptMesh.uv = new[] { new Vector2(0.25f, 0.5f), new Vector2(0.75f, 0.5f) };
        ptMesh.SetIndices(new[] { 0, 1 }, MeshTopology.Points, 0);
        ptMesh.bounds = new Bounds(new Vector3(32, 32, 0), new Vector3(128, 128, 20));

        var matPt = new Material(Shader.Find("Probe/GeomTess/GeomPointQuad"));
        matPt.SetFloat("_HalfSize", 6f);
        matPt.SetTexture("_DataTex", dataTex);
        matPt.SetBuffer("_Colors", colBuf);

        // CommandBuffer.DrawMesh
        var pxCmd = DrawCmdMesh(ptMesh, matPt);
        Record("geom.pointQuad.cmd.p0", Px(pxCmd, 16, 32));
        Record("geom.pointQuad.cmd.p1", Px(pxCmd, 48, 32));
        Record("geom.pointQuad.cmd.bg", Px(pxCmd, 32, 32));
        Record("geom.pointQuad.cmd.lit", CountLit(pxCmd).ToString(Inv));

        // Material.SetPass + Graphics.DrawMeshNow
        var prevRt = RenderTexture.active;
        RenderTexture.active = m_Rt;
        GL.Clear(true, true, new Color(0, 0, 0, 1));
        GL.PushMatrix();
        GL.LoadProjectionMatrix(m_Ortho);
        GL.modelview = Matrix4x4.identity;
        bool passOk = matPt.SetPass(0);
        Graphics.DrawMeshNow(ptMesh, Matrix4x4.identity);
        GL.PopMatrix();
        RenderTexture.active = prevRt;
        var pxNow = ReadRt();
        Record("geom.pointQuad.now.setPass", passOk ? "true" : "false");
        Record("geom.pointQuad.now.p0", Px(pxNow, 16, 32));
        Record("geom.pointQuad.now.p1", Px(pxNow, 48, 32));
        Record("geom.pointQuad.now.lit", CountLit(pxNow).ToString(Inv));

        // Camera.Render with MeshRenderer
        var camGo = new GameObject("GeomCam");
        var cam = camGo.AddComponent<Camera>();
        cam.orthographic = true;
        cam.orthographicSize = Size * 0.5f;
        cam.aspect = 1f;
        cam.nearClipPlane = -10f;
        cam.farClipPlane = 10f;
        cam.transform.position = new Vector3(Size * 0.5f, Size * 0.5f, -5f);
        cam.targetTexture = m_Rt;
        cam.clearFlags = CameraClearFlags.SolidColor;
        cam.backgroundColor = new Color(0, 0, 0, 1);

        var ptGo = new GameObject("PtObj");
        ptGo.AddComponent<MeshFilter>().sharedMesh = ptMesh;
        ptGo.AddComponent<MeshRenderer>().sharedMaterial = matPt;
        cam.Render();
        var pxCam = ReadRt();
        Record("geom.pointQuad.cam.p0", Px(pxCam, 16, 32));
        Record("geom.pointQuad.cam.p1", Px(pxCam, 48, 32));
        Record("geom.pointQuad.cam.lit", CountLit(pxCam).ToString(Inv));
        DestroyImmediate(camGo);
        DestroyImmediate(ptGo);

        // CommandBuffer.DrawProcedural (Points -> GS Quads)
        var matProc = new Material(Shader.Find("Probe/GeomTess/GeomProcedural"));
        matProc.SetFloat("_HalfSize", 5f);
        var cmdProc = new CommandBuffer();
        cmdProc.SetRenderTarget(m_Rt);
        cmdProc.ClearRenderTarget(true, true, new Color(0, 0, 0, 1));
        cmdProc.SetViewProjectionMatrices(Matrix4x4.identity, m_Ortho);
        cmdProc.DrawProcedural(Matrix4x4.identity, matProc, 0, MeshTopology.Points, 2, 1);
        Graphics.ExecuteCommandBuffer(cmdProc);
        cmdProc.Release();
        var pxProc = ReadRt();
        Record("geom.procedural.p0", Px(pxProc, 16, 32));
        Record("geom.procedural.p1", Px(pxProc, 48, 32));
        Record("geom.procedural.bg", Px(pxProc, 32, 32));
        Record("geom.procedural.lit", CountLit(pxProc).ToString(Inv));

        // 2) Triangle -> SV_PrimitiveID + Discard control
        var twoTri = new Mesh();
        twoTri.vertices = new[]
        {
            new Vector3(4, 16, 0), new Vector3(28, 16, 0), new Vector3(16, 48, 0),
            new Vector3(36, 16, 0), new Vector3(60, 16, 0), new Vector3(48, 48, 0),
        };
        twoTri.SetIndices(new[] { 0, 1, 2, 3, 4, 5 }, MeshTopology.Triangles, 0);
        var matTri = new Material(Shader.Find("Probe/GeomTess/GeomTriPrimId"));
        matTri.SetFloat("_DiscardPrim0", 0f);
        var pxKeep = DrawCmdMesh(twoTri, matTri);
        Record("geom.primId.keep.left", Px(pxKeep, 16, 28));
        Record("geom.primId.keep.right", Px(pxKeep, 48, 28));

        matTri.SetFloat("_DiscardPrim0", 1f);
        var pxDisc = DrawCmdMesh(twoTri, matTri);
        Record("geom.primId.discard.left", Px(pxDisc, 16, 28));
        Record("geom.primId.discard.right", Px(pxDisc, 48, 28));

        // 3) Line -> Ribbon
        var lineMesh = new Mesh();
        lineMesh.vertices = new[] { new Vector3(12, 32, 0), new Vector3(52, 32, 0) };
        lineMesh.SetIndices(new[] { 0, 1 }, MeshTopology.Lines, 0);
        var matLine = new Material(Shader.Find("Probe/GeomTess/GeomLineRibbon"));
        matLine.SetFloat("_HalfWidth", 5f);
        var pxLine = DrawCmdMesh(lineMesh, matLine);
        Record("geom.lineRibbon.center", Px(pxLine, 32, 32));
        Record("geom.lineRibbon.offset", Px(pxLine, 32, 35));
        Record("geom.lineRibbon.outside", Px(pxLine, 32, 42));

        // 4) Preprocessor defines inside GS (CW winding so default Cull Back error shader also draws)
        var fullTri = MakeTriMesh(new Vector3(0, 0, 0), new Vector3(32, 64, 0), new Vector3(64, 0, 0));
        var matDef = new Material(Shader.Find("Probe/GeomTess/GeomDefines"));
        var pxDef = DrawCmdMesh(fullTri, matDef);
        Record("geom.defines.px", Px(pxDef, 32, 20));

        // 5) Invalid GS shader error handling
        var invalidShader = Shader.Find("Probe/GeomTess/GeomInvalid");
        Record("geom.invalid.found", invalidShader != null ? "true" : "false");
        Record("geom.invalid.isSupported", invalidShader != null && invalidShader.isSupported ? "true" : "false");
#if UNITY_EDITOR
        Record("geom.invalid.hasError", invalidShader != null && ShaderUtil.ShaderHasError(invalidShader) ? "true" : "false");
#endif
        var matInv = new Material(invalidShader);
        var pxInv = DrawCmdMesh(fullTri, matInv);
        Record("geom.invalid.px", Px(pxInv, 32, 20));

        colBuf.Release();
        DestroyImmediate(dataTex);
        DestroyImmediate(ptMesh);
        DestroyImmediate(twoTri);
        DestroyImmediate(lineMesh);
        DestroyImmediate(fullTri);
        DestroyImmediate(matPt);
        DestroyImmediate(matProc);
        DestroyImmediate(matTri);
        DestroyImmediate(matLine);
        DestroyImmediate(matDef);
        DestroyImmediate(matInv);
    }

    void RecordTessellation()
    {
        // DispTex with R=1.0, G=0.5, B=0.75
        var dispTex = new Texture2D(2, 2, TextureFormat.RGBA32, false);
        dispTex.filterMode = FilterMode.Point;
        for (int y = 0; y < 2; y++)
            for (int x = 0; x < 2; x++)
                dispTex.SetPixel(x, y, new Color(1.0f, 0.5f, 0.75f, 1.0f));
        dispTex.Apply(false, false);

        // Triangle with horizontal top edge at y=36 (between p0=(12,36) and p1=(52,36)), bottom apex p2=(32,12)
        // Note CW in screen space: (12,36) -> (52,36) -> (32,12)
        var triMesh = MakeTriMesh(
            new Vector3(12, 36, 0),
            new Vector3(52, 36, 0),
            new Vector3(32, 12, 0));

        var matTri = new Material(Shader.Find("Probe/GeomTess/TessTri"));
        matTri.SetTexture("_DispTex", dispTex);
        matTri.SetFloat("_CullMode", 0f); // Cull Off
        matTri.SetFloat("_Bulge", 16f);

        // Control: factor 1 -> flat edge at y=36, so pixel (32, 44) is NOT lit
        matTri.SetFloat("_TessFactor", 1f);
        var pxFlat = DrawCmdMesh(triMesh, matTri);
        Record("tess.tri.f1.inside", Px(pxFlat, 32, 24));
        Record("tess.tri.f1.bulge", Px(pxFlat, 32, 44));
        Record("tess.tri.f1.lit", CountLit(pxFlat).ToString(Inv));

        // Tessellated: factor 4 -> top edge arches up to y=52, so pixel (32, 44) IS lit!
        matTri.SetFloat("_TessFactor", 4f);
        var pxBulge = DrawCmdMesh(triMesh, matTri);
        Record("tess.tri.f4.inside", Px(pxBulge, 32, 24));
        Record("tess.tri.f4.bulge", Px(pxBulge, 32, 44));
        Record("tess.tri.f4.lit", CountLit(pxBulge).ToString(Inv));

        // Winding / culling controls: triangle_cw vs triangle_ccw with Cull Back (2) and Cull Front (1)
        matTri.SetFloat("_Bulge", 0f);
        matTri.SetFloat("_TessFactor", 2f);
        matTri.SetFloat("_CullMode", 2f); // Cull Back
        Record("tess.tri.cw.cullBack.lit", CountLit(DrawCmdMesh(triMesh, matTri)).ToString(Inv));
        matTri.SetFloat("_CullMode", 1f); // Cull Front
        Record("tess.tri.cw.cullFront.lit", CountLit(DrawCmdMesh(triMesh, matTri)).ToString(Inv));

        var matTriCCW = new Material(Shader.Find("Probe/GeomTess/TessTriCCW"));
        matTriCCW.SetFloat("_CullMode", 2f); // Cull Back
        Record("tess.tri.ccw.cullBack.lit", CountLit(DrawCmdMesh(triMesh, matTriCCW)).ToString(Inv));
        matTriCCW.SetFloat("_CullMode", 1f); // Cull Front
        Record("tess.tri.ccw.cullFront.lit", CountLit(DrawCmdMesh(triMesh, matTriCCW)).ToString(Inv));

        // Partitioning modes (integer, fractional_even, fractional_odd) at factor 2.5
        var matPart = new Material(Shader.Find("Probe/GeomTess/TessPartition"));
        matPart.SetFloat("_TessFactor", 2.5f);
        matPart.SetFloat("_Bulge", 14f);
        var pxInt = DrawCmdMesh(triMesh, matPart, 0);
        var pxEven = DrawCmdMesh(triMesh, matPart, 1);
        var pxOdd = DrawCmdMesh(triMesh, matPart, 2);
        Record("tess.partition.int.lit", CountLit(pxInt).ToString(Inv));
        Record("tess.partition.even.lit", CountLit(pxEven).ToString(Inv));
        Record("tess.partition.odd.lit", CountLit(pxOdd).ToString(Inv));
        Record("tess.partition.int.top", Px(pxInt, 32, 46));
        Record("tess.partition.even.top", Px(pxEven, 32, 46));
        Record("tess.partition.odd.top", Px(pxOdd, 32, 46));

        // Quad domain with MeshTopology.Quads (4 control points)
        var quadMesh = new Mesh();
        quadMesh.vertices = new[]
        {
            new Vector3(12, 12, 0),
            new Vector3(52, 12, 0),
            new Vector3(52, 36, 0),
            new Vector3(12, 36, 0),
        };
        quadMesh.SetIndices(new[] { 0, 1, 2, 3 }, MeshTopology.Quads, 0);
        var matQuad = new Material(Shader.Find("Probe/GeomTess/TessQuad"));
        matQuad.SetFloat("_Bulge", 16f);

        matQuad.SetFloat("_TessFactor", 1f);
        var pxQFlat = DrawCmdMesh(quadMesh, matQuad);
        Record("tess.quad.f1.inside", Px(pxQFlat, 32, 24));
        Record("tess.quad.f1.bulge", Px(pxQFlat, 32, 44));
        Record("tess.quad.f1.lit", CountLit(pxQFlat).ToString(Inv));

        matQuad.SetFloat("_TessFactor", 4f);
        var pxQBulge = DrawCmdMesh(quadMesh, matQuad);
        Record("tess.quad.f4.inside", Px(pxQBulge, 32, 24));
        Record("tess.quad.f4.bulge", Px(pxQBulge, 32, 44));
        Record("tess.quad.f4.lit", CountLit(pxQBulge).ToString(Inv));

        // Combined 5-stage VS -> HS -> DS -> GS -> FS
        var matTG = new Material(Shader.Find("Probe/GeomTess/TessGeom"));
        matTG.SetFloat("_TessFactor", 2f);
        var pxTG = DrawCmdMesh(triMesh, matTG);
        Record("tess.geom.sub0", Px(pxTG, 32, 20));
        Record("tess.geom.sub1", Px(pxTG, 24, 32));
        Record("tess.geom.lit", CountLit(pxTG).ToString(Inv));

        // Preprocessor defines inside HS/DS
        var matTDef = new Material(Shader.Find("Probe/GeomTess/TessDefines"));
        var pxTDef = DrawCmdMesh(triMesh, matTDef);
        Record("tess.defines.px", Px(pxTDef, 32, 24));

        DestroyImmediate(dispTex);
        DestroyImmediate(triMesh);
        DestroyImmediate(quadMesh);
        DestroyImmediate(matTri);
        DestroyImmediate(matTriCCW);
        DestroyImmediate(matPart);
        DestroyImmediate(matQuad);
        DestroyImmediate(matTG);
        DestroyImmediate(matTDef);
    }

    void RecordSubSelection()
    {
        var tri = MakeTriMesh(new Vector3(0, 0, 0), new Vector3(64, 0, 0), new Vector3(32, 64, 0));

        var shG = Shader.Find("Probe/GeomTess/SubSelGeom");
        var matG = new Material(shG);
        Record("subsel.geom.isSupported", shG.isSupported ? "true" : "false");
        Record("subsel.geom.passCount", matG.passCount.ToString(Inv));
        Record("subsel.geom.tag", matG.GetTag("SubId", false, "none"));
        Record("subsel.geom.px", Px(DrawCmdMesh(tri, matG), 32, 20));

        var shT = Shader.Find("Probe/GeomTess/SubSelTess");
        var matT = new Material(shT);
        Record("subsel.tess.isSupported", shT.isSupported ? "true" : "false");
        Record("subsel.tess.passCount", matT.passCount.ToString(Inv));
        Record("subsel.tess.tag", matT.GetTag("SubId", false, "none"));
        Record("subsel.tess.px", Px(DrawCmdMesh(tri, matT), 32, 20));

        DestroyImmediate(tri);
        DestroyImmediate(matG);
        DestroyImmediate(matT);
    }

    void Record(string key, string value)
    {
        m_Out.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":\"").Append(Escape(value)).Append("\"}\n");
    }

    static string Escape(string s) => s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r");
}

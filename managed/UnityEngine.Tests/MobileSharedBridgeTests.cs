using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using Unbound.MobileHost;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    public unsafe class MobileSharedBridgeTests
    {
        [Fact]
        public void NativeAbiStructsMatchUnboundMobileRuntimeSizes()
        {
            Assert.Equal(16, sizeof(MobileSortGroupLevel));
            Assert.Equal(64, sizeof(MobileDrawSortKey));
            Assert.Equal(80, sizeof(MobileRawSceneLight));
            Assert.Equal(128, sizeof(MobileSceneLightingInput));
        }

        [Fact]
        public void MaterialResolverClassifiesLitUnlitTmpAndCullingWithControls()
        {
            var litShader = Shader.Create("Standard", 2000);
            var litMat = new Material(litShader) { renderQueue = 2000 };
            litMat.SetColor("_Color", new Color(0.5f, 0.25f, 0.75f, 1f));

            MobileMaterialResolver.Resolve(
                litMat, null, Color.white, isOverlay: false, isCanvas: false,
                defaultQueue: 2000, allowLit3D: true, isParticleOrTrail: false, meta: null, useUberLitPacking: true,
                out var litRes);
            Assert.Equal(MobileDrawState.DrawModeLit3D, litRes.Mode);
            Assert.Equal(MobileDrawState.BlendOpaque, litRes.BlendMode);
            Assert.Equal(MobileDrawState.StateCullBack, litRes.StateFlags & (3UL << MobileDrawState.StateCullModeShift));

            // Control: canvas draw with same material becomes double-sided and non-Lit3D.
            MobileMaterialResolver.Resolve(
                litMat, null, Color.white, isOverlay: true, isCanvas: true,
                defaultQueue: 3000, allowLit3D: false, isParticleOrTrail: false, meta: null, useUberLitPacking: true,
                out var uiRes);
            Assert.NotEqual(MobileDrawState.DrawModeLit3D, uiRes.Mode);
            Assert.Equal(MobileDrawState.StateCullNone, uiRes.StateFlags & (3UL << MobileDrawState.StateCullModeShift));

            // Control: SpriteRenderer path (`allowLit3D: false`) keeps Standard opaque material on Unlit2D with noAlphaDiscard=1.
            MobileMaterialResolver.Resolve(
                litMat, null, Color.white, isOverlay: false, isCanvas: false,
                defaultQueue: 2000, allowLit3D: false, isParticleOrTrail: false, meta: null, useUberLitPacking: true,
                out var spriteRes);
            Assert.Equal(MobileDrawState.DrawModeUnlit2D, spriteRes.Mode);
            Assert.Equal(1f, spriteRes.ModeParams.z, 3);

            // Control: packed metadata fallback (`meta.ShaderKind == "lit"`) must NOT force transparent or parsed unlit shaders into Lit3D.
            var unlitShader = Shader.Create("Unlit/Texture", 2000);
            var unlitMat = new Material(unlitShader) { renderQueue = 2000 };
            unlitMat.SetFloat("_Cutoff", 0.5f);
            var litMetaTransparent = new MobilePackedMaterialMeta { ShaderKind = "lit", AlphaBlend = true };
            MobileMaterialResolver.Resolve(
                unlitMat, null, Color.white, isOverlay: false, isCanvas: false,
                defaultQueue: 3000, allowLit3D: true, isParticleOrTrail: false, meta: litMetaTransparent, useUberLitPacking: true,
                out var unlitAlphaMetaRes);
            Assert.Equal(MobileDrawState.DrawModeUnlit2D, unlitAlphaMetaRes.Mode);
            // Control: non-cutout unlit material at queue 2000 must keep cutoff == 0 even if `_Cutoff` is set.
            Assert.Equal(0f, unlitAlphaMetaRes.ModeParams.y, 3);

            // Enabling _ALPHATEST_ON activates unlit alpha cutoff.
            unlitMat.EnableKeyword("_ALPHATEST_ON");
            MobileMaterialResolver.Resolve(
                unlitMat, null, Color.white, isOverlay: false, isCanvas: false,
                defaultQueue: 2450, allowLit3D: true, isParticleOrTrail: false, meta: null, useUberLitPacking: true,
                out var unlitCutoutRes);
            Assert.Equal(MobileDrawState.DrawModeUnlit2D, unlitCutoutRes.Mode);
            Assert.Equal(0.5f, unlitCutoutRes.ModeParams.y, 3);

            // Control: TextMeshPro SDF shader resolves to TMP SDF mode, whereas TMP Sprite stays non-SDF.
            var tmpShader = Shader.Create("TextMeshPro/Mobile/Distance Field", 3000);
            var tmpMat = new Material(tmpShader) { renderQueue = 3000 };
            MobileMaterialResolver.Resolve(
                tmpMat, null, Color.white, isOverlay: true, isCanvas: true,
                defaultQueue: 3000, allowLit3D: false, isParticleOrTrail: false, meta: null, useUberLitPacking: false,
                out var tmpRes);
            Assert.Equal(MobileDrawState.DrawModeTmpSdf, tmpRes.Mode);

            var tmpSpriteShader = Shader.Create("TextMeshPro/Sprite", 3000);
            var tmpSpriteMat = new Material(tmpSpriteShader) { renderQueue = 3000 };
            MobileMaterialResolver.Resolve(
                tmpSpriteMat, null, Color.white, isOverlay: true, isCanvas: true,
                defaultQueue: 3000, allowLit3D: false, isParticleOrTrail: false, meta: null, useUberLitPacking: false,
                out var tmpSpriteRes);
            Assert.NotEqual(MobileDrawState.DrawModeTmpSdf, tmpSpriteRes.Mode);
        }

        [Fact]
        public void FramePipelineOrdersOffscreenRtBeforeDisplayCameraAndOverlayLast()
        {
            var rt = new RenderTexture(128, 128, 16);
            rt.Create();
            var goOff = new GameObject("OffscreenCam");
            var camOff = goOff.AddComponent<Camera>();
            camOff.depth = 5f;
            camOff.targetTexture = rt;
            camOff.clearFlags = CameraClearFlags.SolidColor;

            var goMain = new GameObject("MainCam");
            var camMain = goMain.AddComponent<Camera>();
            camMain.depth = 0f;
            camMain.clearFlags = CameraClearFlags.SolidColor;

            var goCanvas = new GameObject("OverlayCanvas");
            var canvas = goCanvas.AddComponent<Canvas>();
            canvas.renderMode = RenderMode.ScreenSpaceOverlay;
            var group = goCanvas.AddComponent<CanvasGroup>();
            group.alpha = 0f;
            group.enabled = false; // Disabled CanvasGroup with alpha=0 must NOT hide child UI.
            var cr = goCanvas.AddComponent<CanvasRenderer>();
            var uiMesh = new Mesh();
            uiMesh.vertices = new[] { Vector3.zero, Vector3.right, Vector3.up };
            uiMesh.SetTriangles(new[] { 0, 1, 2 }, 0);
            cr.SetMesh(uiMesh);
            cr.materialCount = 1;
            cr.SetMaterial(new Material(Shader.Create("UI/Default", 3000)), 0);

            var backend = new RecordingBackend();
            try
            {
                MobileFramePipeline.SubmitFrame(backend, 800, 600);
                Assert.True(backend.BeganFrame);
                Assert.True(backend.FinishedFrame);
                Assert.True(backend.Passes.Count >= 3);
                // Offscreen RenderTexture pass executes before display pass even with higher depth,
                // and ScreenSpaceOverlay canvas executes last.
                Assert.NotEqual(0UL, backend.Passes[0].TargetTexId);
                Assert.Equal(128u, backend.Passes[0].Width);
                Assert.Equal(0UL, backend.Passes[1].TargetTexId);
                Assert.False(backend.Passes[1].IsOverlay);
                Assert.Equal(0UL, backend.Passes[^1].TargetTexId);
                Assert.True(backend.Passes[^1].IsOverlay);
                Assert.Equal(1, backend.CanvasSubmeshDraws);

                // Control: enabling the alpha=0 CanvasGroup must now hide the child CanvasRenderer.
                group.enabled = true;
                backend.CanvasSubmeshDraws = 0;
                MobileFramePipeline.SubmitFrame(backend, 800, 600);
                Assert.Equal(0, backend.CanvasSubmeshDraws);
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(uiMesh);
                UnityEngine.Object.DestroyImmediate(goCanvas);
                UnityEngine.Object.DestroyImmediate(goOff);
                UnityEngine.Object.DestroyImmediate(goMain);
                rt.Release();
                UnityEngine.Object.DestroyImmediate(rt);
            }
        }

        [Fact]
        public void ResolveLit3DPbr_GatesEmissionOnKeyword_AndCutoutOnAlphaTest()
        {
            var shader = Shader.Create("Standard", 2000);
            var mat = new Material(shader);
            mat.SetFloat("_Metallic", 0.75f);
            mat.SetFloat("_Glossiness", 0.6f);
            mat.SetFloat("_Cutoff", 0.4f);
            mat.SetColor("_EmissionColor", new Color(1f, 0.5f, 0f, 1f));

            // Control: without _EMISSION or _ALPHATEST_ON, emission is disabled and cutoff stays 0.
            MobileMaterialResolver.ResolveLit3DPbr(mat, null, 2000, out var pbrOff);
            Assert.Equal(0.75f, pbrOff.Metallic, 3);
            Assert.Equal(0.6f, pbrOff.Smoothness, 3);
            Assert.False(pbrOff.EmissionEnabled);
            Assert.Equal(0f, pbrOff.AlphaCutoff, 3);

            // Enabling both keywords activates linear emission and alpha cutout.
            mat.EnableKeyword("_EMISSION");
            mat.EnableKeyword("_ALPHATEST_ON");
            MobileMaterialResolver.ResolveLit3DPbr(mat, null, 2450, out var pbrOn);
            Assert.True(pbrOn.EmissionEnabled);
            Assert.True(pbrOn.EmissionLinear.r > 0.9f);
            Assert.Equal(0.4f, pbrOn.AlphaCutoff, 3);
        }

        [Fact]
        public void PackMeshVertices_RebasesNonZeroSubmeshAndNormalizesColor32()
        {
            var mesh = new Mesh();
            mesh.vertices = new[]
            {
                new Vector3(0f, 0f, 0f),
                new Vector3(1f, 0f, 0f),
                new Vector3(0f, 1f, 0f),
                new Vector3(10f, 0f, 0f),
                new Vector3(11f, 0f, 0f),
                new Vector3(10f, 1f, 0f),
            };
            mesh.colors32 = new[]
            {
                new Color32(255, 0, 0, 255),
                new Color32(255, 0, 0, 255),
                new Color32(255, 0, 0, 255),
                new Color32(128, 255, 64, 255),
                new Color32(128, 255, 64, 255),
                new Color32(128, 255, 64, 255),
            };
            mesh.subMeshCount = 2;
            mesh.SetTriangles(new[] { 0, 1, 2 }, 0);
            mesh.SetTriangles(new[] { 3, 4, 5 }, 1);

            var sub1Indices = mesh.m_SubMeshes[1].Indices;
            MobileFramePipeline.PackMeshVertices(mesh, 1, sub1Indices, out uint vCount, out uint iCount);

            Assert.Equal(3u, vCount);
            Assert.Equal(3u, iCount);
            // Submesh 1 indices [3, 4, 5] must rebase to [0, 1, 2] within the sliced vertex buffer.
            Assert.Equal(0u, MobileFramePipeline.IndexScratch[0]);
            Assert.Equal(1u, MobileFramePipeline.IndexScratch[1]);
            Assert.Equal(2u, MobileFramePipeline.IndexScratch[2]);
            // Sliced vertex 0 must be original vertex 3 with normalized [0..1] Color32 channels.
            Assert.Equal(10f, MobileFramePipeline.VertexScratch[0], 3);
            Assert.InRange(MobileFramePipeline.VertexScratch[8], 0.49f, 0.51f);
            Assert.InRange(MobileFramePipeline.VertexScratch[9], 0.99f, 1.01f);
            Assert.InRange(MobileFramePipeline.VertexScratch[10], 0.24f, 0.26f);
            Assert.InRange(MobileFramePipeline.VertexScratch[11], 0.99f, 1.01f);

            UnityEngine.Object.DestroyImmediate(mesh);
        }

        sealed class RecordingBackend : IMobileRenderBackend
        {
            public bool BeganFrame;
            public bool FinishedFrame;
            public int CanvasSubmeshDraws;
            public readonly List<(ulong TargetTexId, uint Width, uint Height, bool IsOverlay)> Passes = new();

            public bool UseUberLitPacking => true;
            public bool SupportsPassLightingAndShadows => false;
            public void BeginFrame(int width, int height) => BeganFrame = true;
            public ulong EnsureRenderTarget(RenderTexture rt) => (ulong)(uint)rt.GetInstanceID() + 100UL;
            public void BeginPass(ulong targetTexId, uint targetWidth, uint targetHeight, bool isOverlay, uint clearFlags, Color clearColor, float* viewProj16, Vector3 cameraPos) =>
                Passes.Add((targetTexId, targetWidth, targetHeight, isOverlay));
            public void EndPass() { }
            public void FinishFrame(int displayCameraCount, int activeRendererCount, int opaqueCount, int transparentCount, int worldDraws, int overlayDraws) => FinishedFrame = true;
            public void SortDrawKeys(MobileDrawSortKey* keys, int count, uint* outOpaque, out int opaqueCount, uint* outTransparent, out int transparentCount)
            {
                opaqueCount = 0;
                transparentCount = 0;
                for (int i = 0; i < count; i++)
                {
                    if (keys[i].Queue <= 2500) outOpaque[opaqueCount++] = keys[i].EntryIndex;
                    else outTransparent[transparentCount++] = keys[i].EntryIndex;
                }
            }
            public void SubmitPassLighting(in MobileSceneLightingInput input, MobileRawSceneLight* lights, int lightCount) { }
            public void PrepareMeshForCpu(Mesh mesh) { }
            public bool IsPackedMesh(Mesh mesh) => false;
            public MobilePackedMaterialMeta GetPackedMaterialMeta(Material mat) => null;
            public int EmitMeshSubmesh(Mesh mesh, int subMeshIndex, Material mat, Texture overrideTexture, Color color, in Matrix4x4 model, int queue, bool isDynamic, bool castShadows, bool receiveShadows, in MobileMaterialResolution resolved) => 1;
            public int EmitSprite(SpriteRenderer sr, Material mat, in MobileMaterialResolution resolved) => 1;
            public int EmitParticleGeometry(ParticleSystemRenderer.Geometry geom, Material mat, in MobileMaterialResolution resolved) => 1;
            public int EmitLineStrip(LineStrip strip, Material mat, in MobileMaterialResolution resolved) => 1;
            public int EmitSkybox(in ShaderLab.MobileSkyboxParams sky) => 1;
            public int EmitCanvasSubmesh(CanvasRenderer cr, Mesh mesh, int subMeshIndex, int[] indices, in Matrix4x4 model, in MobileMaterialResolution resolved, bool hasClip, float clipMinX, float clipMinY, float clipMaxX, float clipMaxY)
            {
                CanvasSubmeshDraws++;
                return 1;
            }
        }
    }
}

using System;
using System.Collections.Generic;
using System.Text.Json;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    /// <summary>Mipmap streaming's texture answers, per-frame calculation, counters, memory totals,
    /// budget reduction, and StreamingController as the Unity 6000.0.71f1 Editor gives them
    /// (tests/projects/mipstreaming values.jsonl).</summary>
    public class MipmapStreamingTests
    {
        static Texture2D Streaming(int size, bool mips = true, int priority = 2)
        {
            var texture = new Texture2D(size, size, TextureFormat.RGBA32, mips);
            texture.SetStreaming(true, priority);
            return texture;
        }

        static void StepStreamingFrame()
        {
            StreamingManager.Update();
            TextureStreamingManager.Update();
        }

        static GameObject MakeQuad(Texture2D texture, Vector3 position, Vector3 scale, Vector2? tiling = null)
        {
            var go = GameObject.CreatePrimitive(PrimitiveType.Quad);
            go.transform.position = position;
            go.transform.localScale = scale;
            var mat = new Material(Shader.Create("Unlit/Texture", 2000)) { mainTexture = texture };
            if (tiling.HasValue) mat.mainTextureScale = tiling.Value;
            go.GetComponent<MeshRenderer>().sharedMaterial = mat;
            return go;
        }

        static Camera MakeCamera(Vector3 position, int size = 64, float fov = 60f)
        {
            var go = new GameObject("streaming_cam", typeof(Camera));
            go.transform.position = position;
            var cam = go.GetComponent<Camera>();
            cam.fieldOfView = fov;
            cam.targetTexture = new RenderTexture(size, size, 24);
            return cam;
        }

        static void DestroyQuad(GameObject go)
        {
            if (go == null) return;
            var mr = go.GetComponent<MeshRenderer>();
            if (mr != null && mr.sharedMaterial != null) Object.DestroyImmediate(mr.sharedMaterial);
            Object.DestroyImmediate(go);
        }

        static void DestroyCamera(Camera cam)
        {
            if (cam == null) return;
            if (cam.targetTexture != null)
            {
                var rt = cam.targetTexture;
                cam.targetTexture = null;
                Object.DestroyImmediate(rt);
            }
            Object.DestroyImmediate(cam.gameObject);
        }

        sealed class StreamingScope : IDisposable
        {
            readonly bool m_Active = QualitySettings.streamingMipmapsActive;
            readonly float m_Budget = QualitySettings.streamingMipmapsMemoryBudget;
            readonly int m_Renderers = QualitySettings.streamingMipmapsRenderersPerFrame;
            readonly int m_Reduction = QualitySettings.streamingMipmapsMaxLevelReduction;
            readonly bool m_AllCameras = QualitySettings.streamingMipmapsAddAllCameras;
            readonly int m_Requests = QualitySettings.streamingMipmapsMaxFileIORequests;
            readonly bool m_ForceLoad = Texture.streamingTextureForceLoadAll;
            readonly bool m_Discard = Texture.streamingTextureDiscardUnusedMips;
            readonly int m_MipLimit = QualitySettings.globalTextureMipmapLimit;

            internal StreamingScope()
            {
                QualitySettings.streamingMipmapsActive = false;
                QualitySettings.streamingMipmapsMemoryBudget = 512f;
                QualitySettings.streamingMipmapsRenderersPerFrame = 512;
                QualitySettings.streamingMipmapsMaxLevelReduction = 2;
                QualitySettings.streamingMipmapsAddAllCameras = true;
                QualitySettings.streamingMipmapsMaxFileIORequests = 1024;
                Texture.streamingTextureForceLoadAll = false;
                Texture.streamingTextureDiscardUnusedMips = false;
                QualitySettings.globalTextureMipmapLimit = 0;
                TextureStreamingManager.ResetForTest();
            }

            public void Dispose()
            {
                QualitySettings.streamingMipmapsActive = false;
                QualitySettings.streamingMipmapsMemoryBudget = m_Budget;
                QualitySettings.streamingMipmapsRenderersPerFrame = m_Renderers;
                QualitySettings.streamingMipmapsMaxLevelReduction = m_Reduction;
                QualitySettings.streamingMipmapsAddAllCameras = m_AllCameras;
                QualitySettings.streamingMipmapsMaxFileIORequests = m_Requests;
                Texture.streamingTextureForceLoadAll = m_ForceLoad;
                Texture.streamingTextureDiscardUnusedMips = m_Discard;
                QualitySettings.globalTextureMipmapLimit = m_MipLimit;
                QualitySettings.streamingMipmapsActive = m_Active;
                TextureStreamingManager.ResetForTest();
            }
        }

        [Fact]
        public void ATextureThatDoesNotStreamIgnoresARequestedLevel()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scope = new StreamingScope();
            var texture = new Texture2D(64, 64, TextureFormat.RGBA32, true);
            try
            {
                QualitySettings.streamingMipmapsActive = true;
                StepStreamingFrame();
                Assert.False(texture.streamingMipmaps);
                texture.requestedMipmapLevel = 3;
                texture.minimumMipmapLevel = 2;
                Assert.Equal(-1, texture.requestedMipmapLevel);
                Assert.Equal(-1, texture.minimumMipmapLevel);
                Assert.Equal(-1, texture.calculatedMipmapLevel);
                Assert.Equal(-1, texture.desiredMipmapLevel);
                Assert.Equal(0, texture.loadedMipmapLevel);
                Assert.True(texture.IsRequestedMipmapLevelLoaded());
            }
            finally
            {
                Object.DestroyImmediate(texture);
            }
        }

        [Fact]
        public void AStreamingTextureWithoutMipmapsKeepsTheLevelsOfOneThatDoesNotStream()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scope = new StreamingScope();
            var texture = Streaming(64, mips: false);
            try
            {
                Assert.True(texture.streamingMipmaps);
                Assert.Equal(-1, texture.minimumMipmapLevel);
                texture.requestedMipmapLevel = 3;
                Assert.Equal(-1, texture.requestedMipmapLevel);
                QualitySettings.streamingMipmapsActive = true;
                StepStreamingFrame();
                const string notice = "Texture2D levels of a streaming texture without mipmaps";
                Unbound.Runtime.Stubs.Forget(notice);
                Assert.Equal(-1, texture.calculatedMipmapLevel);
                Assert.Contains(Unbound.Runtime.Stubs.HitReport(), h => h.Key == notice);
            }
            finally
            {
                Object.DestroyImmediate(texture);
            }
        }

        [Fact]
        public void AStreamingTextureClampsARequestedLevelAndReportsItNotLoaded()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scope = new StreamingScope();
            var texture = Streaming(64);
            var tiny = Streaming(4);
            try
            {
                Assert.Equal(2, texture.streamingMipmapsPriority);
                Assert.Equal(8, texture.minimumMipmapLevel);
                Assert.Equal(8, tiny.minimumMipmapLevel);
                Assert.True(texture.IsRequestedMipmapLevelLoaded());
                texture.requestedMipmapLevel = 3;
                Assert.Equal(2, texture.requestedMipmapLevel);
                Assert.False(texture.IsRequestedMipmapLevelLoaded());
                QualitySettings.streamingMipmapsMaxLevelReduction = 5;
                tiny.requestedMipmapLevel = 3;
                Assert.Equal(2, tiny.requestedMipmapLevel);
                tiny.requestedMipmapLevel = -4;
                Assert.Equal(0, tiny.requestedMipmapLevel);
                Assert.True(tiny.IsRequestedMipmapLevelLoaded());
                texture.ClearRequestedMipmapLevel();
                Assert.Equal(-1, texture.requestedMipmapLevel);
            }
            finally
            {
                Object.DestroyImmediate(texture);
                Object.DestroyImmediate(tiny);
            }
        }

        [Fact]
        public void WhileActiveUndrawnTexturesCalculateToReductionAndDesiredFollowsRequestOrMinimum()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scope = new StreamingScope();
            var big = Streaming(1024);
            var tiny = Streaming(4);
            try
            {
                Assert.Equal(-1, big.calculatedMipmapLevel);
                QualitySettings.streamingMipmapsActive = true;
                // Before the first streaming update runs, results are not yet populated.
                Assert.Equal(-1, big.calculatedMipmapLevel);
                Assert.Equal(-1, big.desiredMipmapLevel);

                QualitySettings.streamingMipmapsMaxLevelReduction = 5;
                StepStreamingFrame();
                // reduction5/big, reduction5/tiny: 5 for both (not clamped to tiny's last mip).
                Assert.Equal(5, big.calculatedMipmapLevel);
                Assert.Equal(5, tiny.calculatedMipmapLevel);
                Assert.Equal(5, big.desiredMipmapLevel);
                // requested/big: a request of 0 is the desired level; calculated keeps 5.
                big.requestedMipmapLevel = 0;
                StepStreamingFrame();
                Assert.Equal(0, big.desiredMipmapLevel);
                Assert.Equal(5, big.calculatedMipmapLevel);
                // minimum0*, minimum1request0: minimum caps calculated; request overrides minimum.
                big.ClearRequestedMipmapLevel();
                QualitySettings.streamingMipmapsMaxLevelReduction = 2;
                big.minimumMipmapLevel = 0;
                StepStreamingFrame();
                Assert.Equal(0, big.desiredMipmapLevel);
                big.requestedMipmapLevel = 1;
                StepStreamingFrame();
                Assert.Equal(1, big.desiredMipmapLevel);
                big.minimumMipmapLevel = 1;
                big.requestedMipmapLevel = 0;
                StepStreamingFrame();
                Assert.Equal(0, big.desiredMipmapLevel);
                Assert.Equal(2, big.calculatedMipmapLevel);
                // minimumCleared, minimum3, minimumNegative.
                big.ClearRequestedMipmapLevel();
                big.ClearMinimumMipmapLevel();
                StepStreamingFrame();
                Assert.Equal(8, big.minimumMipmapLevel);
                Assert.Equal(2, big.desiredMipmapLevel);
                big.minimumMipmapLevel = 3;
                StepStreamingFrame();
                Assert.Equal(2, big.minimumMipmapLevel);
                Assert.Equal(2, big.desiredMipmapLevel);
                big.minimumMipmapLevel = -1;
                StepStreamingFrame();
                Assert.Equal(0, big.minimumMipmapLevel);
                Assert.Equal(0, big.desiredMipmapLevel);
            }
            finally
            {
                Object.DestroyImmediate(big);
                Object.DestroyImmediate(tiny);
            }
        }

        [Fact]
        public void ACopyCreatedWhileActiveStartsAtMaxReductionAndCalculatesNextFrame()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scope = new StreamingScope();
            var texture = Streaming(64);
            texture.Apply();
            Texture2D copy = null;
            try
            {
                QualitySettings.streamingMipmapsActive = true;
                StepStreamingFrame();
                texture.requestedMipmapLevel = 2;
                StepStreamingFrame();
                copy = Object.Instantiate(texture);
                // requested/copy/* on the frame of creation: no calculated/desired yet, loaded == maxReduction.
                Assert.True(copy.streamingMipmaps);
                Assert.Equal(2, copy.streamingMipmapsPriority);
                Assert.Equal(-1, copy.requestedMipmapLevel);
                Assert.Equal(8, copy.minimumMipmapLevel);
                Assert.Equal(-1, copy.calculatedMipmapLevel);
                Assert.Equal(-1, copy.desiredMipmapLevel);
                Assert.Equal(2, copy.loadedMipmapLevel);
                Assert.Equal(2, copy.loadingMipmapLevel);
                Assert.True(copy.IsRequestedMipmapLevelLoaded());
                // After the next frame, the copy participates in streaming calculation.
                StepStreamingFrame();
                Assert.Equal(2, copy.calculatedMipmapLevel);
                Assert.Equal(2, copy.desiredMipmapLevel);
            }
            finally
            {
                Object.DestroyImmediate(texture);
                if (copy != null) Object.DestroyImmediate(copy);
            }
        }

        [Fact]
        public void TheStreamingSettingsAreReadFromTheQualityLevel()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scope = new StreamingScope();
            var levels = QualitySettings.s_LevelSettings;
            int level = QualitySettings.GetQualityLevel();
            var names = QualitySettings.names;
            static JsonElement J(object value) => JsonSerializer.SerializeToElement(value);
            try
            {
                QualitySettings.Internal_SetNames(new[] { "Streaming" });
                QualitySettings.s_LevelSettings = new List<Dictionary<string, JsonElement>>
                {
                    new Dictionary<string, JsonElement>
                    {
                        ["streamingMipmapsActive"] = J(1), ["streamingMipmapsMemoryBudget"] = J(256f),
                        ["streamingMipmapsRenderersPerFrame"] = J(64), ["streamingMipmapsMaxLevelReduction"] = J(4),
                        ["streamingMipmapsAddAllCameras"] = J(0), ["streamingMipmapsMaxFileIORequests"] = J(32),
                    },
                };
                QualitySettings.SetQualityLevel(0);
                Assert.True(QualitySettings.streamingMipmapsActive);
                Assert.Equal(256f, QualitySettings.streamingMipmapsMemoryBudget);
                Assert.Equal(64, QualitySettings.streamingMipmapsRenderersPerFrame);
                Assert.Equal(4, QualitySettings.streamingMipmapsMaxLevelReduction);
                Assert.False(QualitySettings.streamingMipmapsAddAllCameras);
                Assert.Equal(32, QualitySettings.streamingMipmapsMaxFileIORequests);
            }
            finally
            {
                QualitySettings.s_LevelSettings = levels;
                QualitySettings.Internal_SetNames(names);
                QualitySettings.SetQualityLevel(level);
            }
        }

        [Fact]
        public void DrawnQuadCalculatedMipMatchesProbeAndRespondsToDistanceScaleTilingAndCameras()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scope = new StreamingScope();
            var tex = Streaming(64, mips: true, priority: 2);
            var quad = MakeQuad(tex, new Vector3(-1f, 0f, 0f), Vector3.one);
            var cam = MakeCamera(new Vector3(0f, 0f, -5f), size: 64, fov: 60f);
            Camera closeCam = null;
            try
            {
                QualitySettings.streamingMipmapsMaxLevelReduction = 5;
                QualitySettings.streamingMipmapsActive = true;
                StepStreamingFrame();
                // Exact probe geometry: 64x64 texture on 1x1 quad at (-1,0,0), camera at (0,0,-5),
                // fov 60, 64x64 RT -> calculatedMipmapLevel == 2.
                Assert.Equal(2, tex.calculatedMipmapLevel);
                Assert.Equal(2, tex.desiredMipmapLevel);

                // Moving camera close reduces calculated mip level to 0.
                cam.transform.position = new Vector3(-1f, 0f, -0.5f);
                StepStreamingFrame();
                Assert.Equal(0, tex.calculatedMipmapLevel);

                // Moving camera far away increases calculated mip level up to maxReduction.
                cam.transform.position = new Vector3(0f, 0f, -50f);
                StepStreamingFrame();
                Assert.Equal(5, tex.calculatedMipmapLevel);

                // Increasing renderer scale increases world UV area -> lower mip level.
                quad.transform.localScale = new Vector3(16f, 16f, 1f);
                StepStreamingFrame();
                Assert.True(tex.calculatedMipmapLevel < 5);

                // Increasing material texture tiling shrinks UV area per unit -> higher mip level.
                int beforeTiling = tex.calculatedMipmapLevel;
                quad.GetComponent<MeshRenderer>().sharedMaterial.mainTextureScale = new Vector2(8f, 8f);
                StepStreamingFrame();
                Assert.True(tex.calculatedMipmapLevel > beforeTiling);

                // A second closer camera wins the minimum mip level.
                quad.transform.localScale = Vector3.one;
                quad.GetComponent<MeshRenderer>().sharedMaterial.mainTextureScale = Vector2.one;
                closeCam = MakeCamera(new Vector3(-1f, 0f, -0.5f), size: 64, fov: 60f);
                StepStreamingFrame();
                Assert.Equal(0, tex.calculatedMipmapLevel);
            }
            finally
            {
                DestroyCamera(closeCam);
                DestroyCamera(cam);
                DestroyQuad(quad);
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void StreamingControllerBiasAddAllCamerasAndPreloadingControlStreaming()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scope = new StreamingScope();
            var tex = Streaming(64);
            var quad = MakeQuad(tex, new Vector3(-1f, 0f, 0f), Vector3.one);
            var cam = MakeCamera(new Vector3(0f, 0f, -5f), size: 64, fov: 60f);
            try
            {
                QualitySettings.streamingMipmapsMaxLevelReduction = 5;
                QualitySettings.streamingMipmapsAddAllCameras = false;
                QualitySettings.streamingMipmapsActive = true;
                StepStreamingFrame();
                // With AddAllCameras = false and no StreamingController, camera is ignored.
                Assert.Equal(5, tex.calculatedMipmapLevel);

                // Adding StreamingController includes the camera and applies its bias.
                var ctrl = cam.gameObject.AddComponent<StreamingController>();
                StepStreamingFrame();
                Assert.Equal(2, tex.calculatedMipmapLevel);

                ctrl.streamingMipmapBias = 2f;
                StepStreamingFrame();
                Assert.Equal(4, tex.calculatedMipmapLevel);

                ctrl.streamingMipmapBias = -2f;
                StepStreamingFrame();
                Assert.Equal(0, tex.calculatedMipmapLevel);

                // Preloading keeps a disabled camera streaming until canceled.
                ctrl.streamingMipmapBias = 0f;
                cam.enabled = false;
                StepStreamingFrame();
                Assert.Equal(5, tex.calculatedMipmapLevel);

                ctrl.SetPreloading(10f);
                Assert.True(ctrl.IsPreloading());
                StepStreamingFrame();
                Assert.Equal(2, tex.calculatedMipmapLevel);

                ctrl.CancelPreloading();
                Assert.False(ctrl.IsPreloading());
                StepStreamingFrame();
                Assert.Equal(5, tex.calculatedMipmapLevel);
            }
            finally
            {
                DestroyCamera(cam);
                DestroyQuad(quad);
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void CountersAndMemoryTotalsFollowLazyInitAndActiveLifecycle()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scope = new StreamingScope();
            var stream = Streaming(64);
            var plain = new Texture2D(64, 64, TextureFormat.RGBA32, true);
            GameObject q1 = null, q2 = null;
            try
            {
                // Stage "load": before first Update(), total/desired/target are 0 while
                // counts, nonStreamingTextureMemory and currentTextureMemory trigger lazy init.
                Assert.True(Texture.streamingTextureCount > 0);
                Assert.True(Texture.nonStreamingTextureCount > 0);
                Assert.Equal(0UL, Texture.streamingRendererCount);
                Assert.Equal(0UL, Texture.totalTextureMemory);
                Assert.Equal(0UL, Texture.desiredTextureMemory);
                Assert.Equal(0UL, Texture.targetTextureMemory);
                Assert.True(Texture.currentTextureMemory > 0);
                Assert.True(Texture.nonStreamingTextureMemory > 0);
                Assert.Equal(0UL, Texture.streamingTextureLoadingCount);
                Assert.Equal(0UL, Texture.streamingTexturePendingLoadCount);

                // Stage "viewed" (still inactive, after Update()): total/desired/target populated.
                q1 = MakeQuad(stream, new Vector3(-1f, 0f, 0f), Vector3.one);
                q2 = MakeQuad(plain, new Vector3(1f, 0f, 0f), Vector3.one);
                StepStreamingFrame();
                Assert.Equal(0UL, Texture.streamingRendererCount);
                Assert.True(Texture.totalTextureMemory > 0);
                Assert.Equal(Texture.totalTextureMemory, Texture.desiredTextureMemory);
                Assert.Equal(Texture.totalTextureMemory, Texture.targetTextureMemory);
                Assert.True(Texture.totalTextureMemory > Texture.nonStreamingTextureMemory);

                // Stage "active": scene renderers counted.
                QualitySettings.streamingMipmapsActive = true;
                StepStreamingFrame();
                Assert.True(Texture.streamingRendererCount >= 2UL);
                ulong activeRenderers = Texture.streamingRendererCount;

                // Disabling a renderer decrements streamingRendererCount.
                q2.GetComponent<MeshRenderer>().enabled = false;
                Assert.Equal(activeRenderers - 1UL, Texture.streamingRendererCount);
                q2.GetComponent<MeshRenderer>().enabled = true;
                Assert.Equal(activeRenderers, Texture.streamingRendererCount);

                // Stage "cleared": inactive again -> streamingRendererCount back to 0, memory > 0.
                QualitySettings.streamingMipmapsActive = false;
                StepStreamingFrame();
                Assert.Equal(0UL, Texture.streamingRendererCount);
                Assert.True(Texture.totalTextureMemory > 0);
                Assert.True(Texture.currentTextureMemory > 0);
                Assert.True(Texture.desiredTextureMemory > 0);
                Assert.True(Texture.targetTextureMemory > 0);

                // Destroying the streaming texture reduces streamingTextureCount and totalTextureMemory.
                ulong countBefore = Texture.streamingTextureCount;
                ulong totalBefore = Texture.totalTextureMemory;
                Object.DestroyImmediate(stream);
                stream = null;
                StepStreamingFrame();
                Assert.Equal(countBefore - 1UL, Texture.streamingTextureCount);
                Assert.True(Texture.totalTextureMemory < totalBefore);
            }
            finally
            {
                DestroyQuad(q1);
                DestroyQuad(q2);
                if (stream != null) Object.DestroyImmediate(stream);
                Object.DestroyImmediate(plain);
            }
        }

        [Fact]
        public void BudgetReductionRespectsPriorityDiscardUnusedMipsAndForceLoadAll()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scope = new StreamingScope();
            // Two 1024x1024 RGBA32 mipmapped textures (~5.33 MB each).
            var highPrio = Streaming(1024, mips: true, priority: 10);
            var lowPrio = Streaming(1024, mips: true, priority: -5);
            try
            {
                QualitySettings.streamingMipmapsMaxLevelReduction = 4;
                QualitySettings.streamingMipmapsActive = true;
                StepStreamingFrame();
                // Within default 512 MB budget, RetainExistingMips keeps both at mip 0.
                Assert.Equal(0, highPrio.loadedMipmapLevel);
                Assert.Equal(0, lowPrio.loadedMipmapLevel);

                // Enabling DiscardUnusedMips drops undrawn textures to desired (4).
                ulong uploadsBefore = Texture.streamingMipmapUploadCount;
                Texture.streamingTextureDiscardUnusedMips = true;
                StepStreamingFrame();
                Assert.Equal(4, highPrio.loadedMipmapLevel);
                Assert.Equal(4, lowPrio.loadedMipmapLevel);
                Assert.True(Texture.streamingMipmapUploadCount >= uploadsBefore + 2UL);

                // Request mip 0 on both with a tight budget (~6 MB, enough for one 1024x1024 + reduced second).
                Texture.streamingTextureDiscardUnusedMips = false;
                highPrio.requestedMipmapLevel = 0;
                lowPrio.requestedMipmapLevel = 0;
                ulong nonStreamMb = (Texture.nonStreamingTextureMemory / (1024UL * 1024UL)) + 1UL;
                QualitySettings.streamingMipmapsMemoryBudget = nonStreamMb + 6f;
                StepStreamingFrame();
                Assert.Equal(0, highPrio.loadedMipmapLevel);
                Assert.True(lowPrio.loadedMipmapLevel > 0);
                Assert.True(Texture.targetTextureMemory <= Texture.desiredTextureMemory);

                // ForceLoadAll restores largest mip levels on all streaming textures.
                Texture.streamingTextureForceLoadAll = true;
                StepStreamingFrame();
                Assert.Equal(0, highPrio.loadedMipmapLevel);
                Assert.Equal(0, lowPrio.loadedMipmapLevel);
            }
            finally
            {
                Object.DestroyImmediate(highPrio);
                Object.DestroyImmediate(lowPrio);
            }
        }

        [Fact]
        public void BatchingAndDegenerateGeometryDoNotBreakCalculation()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scope = new StreamingScope();
            var t1 = Streaming(64);
            var t2 = Streaming(64);
            var origin = new Vector3(10000f, 0f, 0f);
            var q1 = MakeQuad(t1, origin + new Vector3(-1f, 0f, 0f), Vector3.one);
            var q2 = MakeQuad(t2, origin + new Vector3(1f, 0f, 0f), Vector3.one);
            var cam = MakeCamera(origin + new Vector3(0f, 0f, -5f), size: 64, fov: 60f);
            // Zero-area / degenerate mesh control on a third renderer.
            var degenGo = new GameObject("degen", typeof(MeshFilter), typeof(MeshRenderer));
            degenGo.transform.position = origin;
            var degenMesh = new Mesh
            {
                vertices = new[] { Vector3.zero, Vector3.zero, Vector3.zero },
                uv = new[] { Vector2.zero, Vector2.zero, Vector2.zero },
                triangles = new[] { 0, 1, 2 },
            };
            degenGo.GetComponent<MeshFilter>().sharedMesh = degenMesh;
            var degenMat = new Material(Shader.Create("Unlit/Texture", 2000)) { mainTexture = t2, mainTextureScale = Vector2.zero };
            degenGo.GetComponent<MeshRenderer>().sharedMaterial = degenMat;
            try
            {
                QualitySettings.streamingMipmapsMaxLevelReduction = 5;
                QualitySettings.streamingMipmapsRenderersPerFrame = 1;
                QualitySettings.streamingMipmapsActive = true;
                // Step enough frames to complete a full renderer cycle with batch size 1,
                // accounting for any renderers left active by other tests in the process.
                int frames = Math.Max(3, (int)Texture.streamingRendererCount) + 1;
                for (int i = 0; i < frames; i++) StepStreamingFrame();
                Assert.Equal(2, t1.calculatedMipmapLevel);
                Assert.Equal(2, t2.calculatedMipmapLevel);
            }
            finally
            {
                DestroyCamera(cam);
                DestroyQuad(q1);
                DestroyQuad(q2);
                Object.DestroyImmediate(degenMat);
                Object.DestroyImmediate(degenMesh);
                Object.DestroyImmediate(degenGo);
                Object.DestroyImmediate(t1);
                Object.DestroyImmediate(t2);
            }
        }

        [Fact]
        public void UnmeasuredReleaseRetainsFallbackNotices()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            using var scope = new StreamingScope();
            var tex = Streaming(64);
            try
            {
                QualitySettings.streamingMipmapsActive = true;
                Unbound.Runtime.Stubs.Forget("Texture2D.calculatedMipmapLevel");
                Unbound.Runtime.Stubs.Forget("Texture.totalTextureMemory");
                Unbound.Runtime.Stubs.Forget("UnityEngine.Texture.streamingRendererCount");
                Assert.Equal(2, tex.calculatedMipmapLevel);
                Assert.Equal(0UL, Texture.totalTextureMemory);
                Assert.Equal(0UL, Texture.streamingRendererCount);
                Assert.Contains(Unbound.Runtime.Stubs.HitReport(), h => h.Key == "Texture2D.calculatedMipmapLevel");
                Assert.Contains(Unbound.Runtime.Stubs.HitReport(), h => h.Key == "Texture.totalTextureMemory");
                Assert.Contains(Unbound.Runtime.Stubs.HitReport(), h => h.Key == "UnityEngine.Texture.streamingRendererCount");
            }
            finally
            {
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void ActiveMipmapLimitIsConsistentAcrossRequestedLoadedAndRetain()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scope = new StreamingScope();
            var tex = Streaming(64, mips: true, priority: 2);
            tex.ignoreMipmapLimit = false;
            Texture2D createdWhileActive = null;
            try
            {
                QualitySettings.globalTextureMipmapLimit = 2;
                QualitySettings.streamingMipmapsMaxLevelReduction = 2;
                QualitySettings.streamingMipmapsActive = true;
                Assert.Equal(2, tex.activeMipmapLimit);

                // Creating/cloning while active initializes loadedMipmapLevel >= activeMipmapLimit (not maxRed - limit = 0).
                createdWhileActive = Streaming(64, mips: true, priority: 2);
                createdWhileActive.ignoreMipmapLimit = false;
                Assert.Equal(2, createdWhileActive.loadedMipmapLevel);

                StepStreamingFrame();
                // Requesting level 2 (at the mipmap limit) is accepted and matches loadedMipmapLevel.
                tex.requestedMipmapLevel = 2;
                StepStreamingFrame();
                Assert.Equal(2, tex.requestedMipmapLevel);
                Assert.Equal(2, tex.desiredMipmapLevel);
                Assert.Equal(2, tex.loadedMipmapLevel);
                Assert.True(tex.IsRequestedMipmapLevelLoaded());

                // Requesting level 0 (finer than activeMipmapLimit 2) clamps desired/loaded to 2 -> not loaded.
                tex.requestedMipmapLevel = 0;
                StepStreamingFrame();
                Assert.Equal(0, tex.requestedMipmapLevel);
                Assert.Equal(2, tex.desiredMipmapLevel);
                Assert.Equal(2, tex.loadedMipmapLevel);
                Assert.False(tex.IsRequestedMipmapLevelLoaded());

                // Raising globalTextureMipmapLimit while active never retains mips finer than the new limit.
                QualitySettings.globalTextureMipmapLimit = 0;
                tex.requestedMipmapLevel = 0;
                StepStreamingFrame();
                Assert.Equal(0, tex.loadedMipmapLevel);
                tex.ClearRequestedMipmapLevel();
                QualitySettings.globalTextureMipmapLimit = 2;
                StepStreamingFrame();
                Assert.Equal(2, tex.loadedMipmapLevel);
                Assert.Equal(Texture.desiredTextureMemory, Texture.targetTextureMemory);
            }
            finally
            {
                Object.DestroyImmediate(tex);
                if (createdWhileActive != null) Object.DestroyImmediate(createdWhileActive);
            }
        }

        [Fact]
        public void TotalDesiredAndTargetMemoryInitializeWithoutPriorCounterQuery()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scope = new StreamingScope();
            var tex = Streaming(64);
            try
            {
                // Reading ONLY totalTextureMemory (without touching streamingTextureCount first):
                // 0 before Update(), populated after the next Update().
                Assert.Equal(0UL, Texture.totalTextureMemory);
                StepStreamingFrame();
                Assert.True(Texture.totalTextureMemory > 0UL);
                Assert.Equal(Texture.totalTextureMemory, Texture.desiredTextureMemory);
                Assert.Equal(Texture.totalTextureMemory, Texture.targetTextureMemory);
            }
            finally
            {
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void SmallStreamingTextureMipSizeNeverUndercountsMemory()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scope = new StreamingScope();
            var tiny = Streaming(4);
            try
            {
                QualitySettings.streamingMipmapsMaxLevelReduction = 5;
                Texture.streamingTextureDiscardUnusedMips = true;
                QualitySettings.streamingMipmapsActive = true;
                StepStreamingFrame();
                Assert.Equal(5, tiny.calculatedMipmapLevel);
                Assert.Equal(5, tiny.desiredMipmapLevel);
                Assert.Equal(2, tiny.loadedMipmapLevel);
                Assert.True(Texture.desiredTextureMemory > Texture.nonStreamingTextureMemory);
                Assert.True(Texture.targetTextureMemory >= Texture.currentTextureMemory);
            }
            finally
            {
                Object.DestroyImmediate(tiny);
            }
        }

        [Fact]
        public void ReinitializeToNoMipsAndTakeImportKeepStreamingTrackingConsistent()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scope = new StreamingScope();
            var tex = Streaming(64, mips: true);
            var fresh = Streaming(32, mips: true, priority: 3);
            try
            {
                ulong initialStreaming = Texture.streamingTextureCount;
                Assert.True(initialStreaming >= 2UL);

                // Reinitialize to 1 mip moves texture to non-streaming and disables streaming levels.
                Assert.True(tex.Reinitialize(64, 64, TextureFormat.RGBA32, false));
                Assert.Equal(initialStreaming - 1UL, Texture.streamingTextureCount);
                Assert.Equal(-1, tex.minimumMipmapLevel);
                tex.requestedMipmapLevel = 1;
                Assert.Equal(-1, tex.requestedMipmapLevel);

                // In-place TakeImport with shared native handle preserves tracking for survivor after fresh is destroyed.
                tex.Reinitialize(64, 64, TextureFormat.RGBA32, true);
                Assert.Equal(initialStreaming, Texture.streamingTextureCount);
                tex.m_NativeHandle = 123456789UL;
                fresh.m_NativeHandle = 123456789UL;
                Assert.Null(tex.TakeImport(fresh));
                Object.DestroyImmediate(fresh);
                fresh = null;
                tex.m_NativeHandle = 0;

                Assert.Equal(initialStreaming - 1UL, Texture.streamingTextureCount);
                Assert.Equal(3, tex.streamingMipmapsPriority);
                QualitySettings.streamingMipmapsActive = true;
                StepStreamingFrame();
                Assert.Equal(2, tex.calculatedMipmapLevel);
            }
            finally
            {
                tex.m_NativeHandle = 0;
                Object.DestroyImmediate(tex);
                if (fresh != null)
                {
                    fresh.m_NativeHandle = 0;
                    Object.DestroyImmediate(fresh);
                }
            }
        }

        [Fact]
        public void BlockCompressedReinitializeToNoMipsEditorCompressAndStreamingControllerCloneStayConsistent()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scope = new StreamingScope();
            var dxt = new Texture2D(64, 64, TextureFormat.DXT1, true);
            dxt.SetStreaming(true, 1);
            var uncompressed = Streaming(64, mips: true, priority: 0);
            var cam = MakeCamera(new Vector3(0f, 0f, -5f));
            GameObject camClone = null;
            try
            {
                // Reinitializing a block-compressed streaming texture to 1 mip clears m_SourceMips
                // before RefreshStreamingEligibility so m_StreamsLevels becomes false.
                Assert.True(dxt.mipmapCount > 1);
                Assert.Equal(8, dxt.minimumMipmapLevel);
                Assert.True(dxt.Reinitialize(64, 64, TextureFormat.RGBA32, false));
                Assert.Equal(1, dxt.mipmapCount);
                Assert.Equal(-1, dxt.minimumMipmapLevel);
                dxt.requestedMipmapLevel = 1;
                Assert.Equal(-1, dxt.requestedMipmapLevel);

                // EditorUtility.CompressTexture updates TextureStreamingManager memory accounting.
                _ = Texture.streamingTextureCount;
                StepStreamingFrame();
                ulong totalBefore = Texture.totalTextureMemory;
                UnityEditor.EditorUtility.CompressTexture(uncompressed, TextureFormat.Alpha8, UnityEditor.TextureCompressionQuality.Normal);
                StepStreamingFrame();
                ulong totalAfter = Texture.totalTextureMemory;
                Assert.True(totalAfter < totalBefore);

                // Object.Instantiate copies StreamingController.streamingMipmapBias via CopyFrom.
                var ctrl = cam.gameObject.AddComponent<StreamingController>();
                ctrl.streamingMipmapBias = 1.75f;
                camClone = Object.Instantiate(cam.gameObject);
                var clonedCtrl = camClone.GetComponent<StreamingController>();
                Assert.NotNull(clonedCtrl);
                Assert.Equal(1.75f, clonedCtrl.streamingMipmapBias);
            }
            finally
            {
                if (camClone != null) Object.DestroyImmediate(camClone);
                DestroyCamera(cam);
                Object.DestroyImmediate(uncompressed);
                Object.DestroyImmediate(dxt);
            }
        }

        [Fact]
        public void DisconnectedAssetBackedTextureDoesNotBreakStreamingInitialization()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var scope = new StreamingScope();
            var assetGuidTex = new Texture2D(4, 4) { m_AssetGuid = "0123456789abcdef0123456789abcdef" };
            const string loadedGuid = "fedcba9876543210fedcba9876543210";
            var loadedTex = new Texture2D(4, 4) { IsPersistentAsset = true };
            var loadedFile = new Unbound.Runtime.LoadedFile { Guid = loadedGuid, Path = "Assets/StreamingControl.png", MainObject = loadedTex };
            loadedFile.Objects[2800000] = loadedTex;
            Unbound.Runtime.AssetDatabaseRuntime.AddLoaded(loadedFile);
            var streaming = Streaming(64);
            UnityEditor.AssetDatabase.Invalidate();
            try
            {
                Assert.False(Unbound.Runtime.Native.IsReady);
                Assert.False(UnityEditor.AssetDatabase.HasListing);
                QualitySettings.streamingMipmapsActive = true;
                StepStreamingFrame();
                Assert.False(assetGuidTex.streamingMipmaps);
                Assert.Equal(-1, assetGuidTex.calculatedMipmapLevel);
                Assert.False(loadedTex.streamingMipmaps);
                Assert.Equal(-1, loadedTex.calculatedMipmapLevel);
                Assert.Equal(2, streaming.calculatedMipmapLevel);
                Assert.Equal(2, streaming.desiredMipmapLevel);
                Assert.True(Texture.streamingTextureCount >= 1UL);
                Assert.True(Texture.nonStreamingTextureCount >= 2UL);

                // With a test asset listing present (still disconnected), ReadStreaming uses it without calling native.
                using (UnityEditor.AssetDatabase.ListForTests(
                    "[{\"guid\":\"0123456789abcdef0123456789abcdef\",\"path\":\"Assets/CookieUnreadable.png\",\"kind\":\"texture\"}]"))
                {
                    Assert.True(UnityEditor.AssetDatabase.HasListing);
                    Assert.False(assetGuidTex.streamingMipmaps);
                }

                // Control: unmeasured release also reads streamingMipmaps without throwing when disconnected.
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    var unmeasuredTex = new Texture2D(4, 4) { m_AssetGuid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" };
                    try
                    {
                        Assert.False(unmeasuredTex.streamingMipmaps);
                        Assert.Equal(-1, unmeasuredTex.calculatedMipmapLevel);
                    }
                    finally
                    {
                        Object.DestroyImmediate(unmeasuredTex);
                    }
                }
            }
            finally
            {
                Unbound.Runtime.AssetDatabaseRuntime.Invalidate(loadedGuid);
                Object.DestroyImmediate(streaming);
                Object.DestroyImmediate(loadedTex, true);
                Object.DestroyImmediate(assetGuidTex);
            }
        }
    }
}

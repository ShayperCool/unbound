using System;
using Unbound.Runtime;
using Unbound.Runtime.Profiling;
using Unity.Profiling;
using Unity.Profiling.LowLevel;
using Unity.Profiling.LowLevel.Unsafe;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>The render counters scripts read through ProfilerRecorder count the last frame's
    /// draw commands (tests/projects/renderstats).</summary>
    [Collection("Frames")]
    public class RenderStatsTests
    {
        [Fact]
        public void RecordersReadTheLastFramesDrawsAndMaterialChanges()
        {
            using var draws = ProfilerRecorder.StartNew(ProfilerCategory.Render, "Draw Calls Count");
            using var batches = ProfilerRecorder.StartNew(ProfilerCategory.Render, "Batches Count");
            using var setPasses = ProfilerRecorder.StartNew(ProfilerCategory.Render, "SetPass Calls Count");
            Assert.True(draws.Valid && batches.Valid && setPasses.Valid);
            ProfilerCore.EndFrame();
            // Material 7 pass 0 twice, then pass 1, then material 9: four draws, three SetPass calls.
            RenderStats.Draw(7, 0);
            RenderStats.Draw(7, 0);
            RenderStats.Draw(7, 1);
            RenderStats.Draw(9, 1);
            ProfilerCore.EndFrame();
            Assert.Equal(4, draws.LastValue);
            Assert.Equal(4, batches.LastValue);
            Assert.Equal(3, setPasses.LastValue);
            // A frame without draws reads 0, and the first draw of a frame is a SetPass call even
            // with the last frame's material.
            ProfilerCore.EndFrame();
            Assert.Equal(0, draws.LastValue);
            RenderStats.Draw(9, 1);
            ProfilerCore.EndFrame();
            Assert.Equal(1, setPasses.LastValue);
            // An instancing call of three instances through the stream (each instance a draw command
            // after its DrawSetup) is one draw call; its forward-add draws for a light, one per
            // instance likewise, another.
            GfxStream.Flush();
            uint call = RenderStats.NewInstancingCall();
            for (uint i = 0; i < 3; i++)
            {
                GfxStream.DrawSetup(new DrawSetup { Instances = 1, MeshInstance = i, MeshInstanceCount = 3, MeshInstanceCall = call });
                GfxStream.Draw(1, 0, 9, 0, Matrix4x4.identity, Color.white);
            }
            for (uint i = 0; i < 3; i++)
            {
                GfxStream.DrawSetup(new DrawSetup { Instances = 1, MeshInstance = i, MeshInstanceCount = 3, MeshInstanceCall = call });
                GfxStream.Draw(1, 0, 9, 1, Matrix4x4.identity, Color.white);
            }
            GfxStream.Flush();
            ProfilerCore.EndFrame();
            Assert.Equal(2, draws.LastValue);
            Assert.Equal(2, batches.LastValue);
            Assert.Equal(2, setPasses.LastValue);
            // A command for a two-pass shader's forward passes is two draws and two SetPass calls,
            // and the same material's next single pass is a SetPass call again.
            RenderStats.NextDrawPasses(2);
            GfxStream.Draw(1, 0, 9, GfxStream.ForwardPasses, Matrix4x4.identity, Color.white);
            GfxStream.Draw(1, 0, 9, 0, Matrix4x4.identity, Color.white);
            GfxStream.Flush();
            ProfilerCore.EndFrame();
            Assert.Equal(3, draws.LastValue);
            Assert.Equal(3, setPasses.LastValue);
            // A command for no pass (a shader without forward passes) counts nothing.
            RenderStats.NextDrawPasses(0);
            GfxStream.Draw(1, 0, 9, GfxStream.ForwardPasses, Matrix4x4.identity, Color.white);
            GfxStream.Flush();
            ProfilerCore.EndFrame();
            Assert.Equal(0, draws.LastValue);
        }

        static void Instance(uint call, uint index, int pass, Light light = null)
        {
            if (light != null) RenderStats.NextDrawLight(light);
            GfxStream.DrawSetup(new DrawSetup { Instances = 1, MeshInstance = index, MeshInstanceCount = 6, MeshInstanceCall = call });
            GfxStream.Draw(1, 0, 9, pass, Matrix4x4.identity, Color.white);
        }

        /// <summary>A run of one instancing call's instances with one material, pass and light
        /// counts once, in the order the forward renderer draws them (each instance's base draw,
        /// then its forward-add draw for each light reaching it), across other draws; a camera
        /// rendering the call again (its instances from the first) counts it again, and an
        /// instance without a call counts on its own.</summary>
        [Fact]
        public void AnInstancingCallsRunCountsOncePerPassAndLight()
        {
            var lightA = new GameObject("light a").AddComponent<Light>();
            var lightB = new GameObject("light b").AddComponent<Light>();
            try
            {
                using var draws = ProfilerRecorder.StartNew(ProfilerCategory.Render, "Draw Calls Count");
                GfxStream.Flush();
                ProfilerCore.EndFrame();
                // Six instances, light A reaching instances 2-5 and light B instances 4-5, drawn
                // instance by instance: a base run and one run per light, three draws.
                uint call = RenderStats.NewInstancingCall();
                for (uint i = 0; i < 6; i++)
                {
                    Instance(call, i, 0);
                    if (i >= 2) Instance(call, i, 1, lightA);
                    if (i >= 4) Instance(call, i, 1, lightB);
                }
                GfxStream.Flush();
                ProfilerCore.EndFrame();
                Assert.Equal(3, draws.LastValue);
                // Another draw between its instances, then a second camera's render of the call:
                // the other draw and the call's base run again, three.
                call = RenderStats.NewInstancingCall();
                Instance(call, 0, 0);
                GfxStream.Draw(1, 0, 9, 0, Matrix4x4.identity, Color.white);
                Instance(call, 1, 0);
                Instance(call, 0, 0);
                Instance(call, 1, 0);
                GfxStream.Flush();
                ProfilerCore.EndFrame();
                Assert.Equal(3, draws.LastValue);
                // Two calls one after the other, and instances without a call: two and two.
                for (int c = 0; c < 2; c++)
                {
                    call = RenderStats.NewInstancingCall();
                    for (uint i = 0; i < 2; i++) Instance(call, i, 0);
                }
                for (uint i = 0; i < 2; i++) Instance(0, i, 0);
                GfxStream.Flush();
                ProfilerCore.EndFrame();
                Assert.Equal(4, draws.LastValue);
            }
            finally
            {
                Object.DestroyImmediate(lightA.gameObject);
                Object.DestroyImmediate(lightB.gameObject);
            }
        }

        /// <summary>Every run of a frame is kept, however many lights reach a call (a table of
        /// sixteen runs counted a call lit by more than fifteen lights again and again), and a
        /// camera render starts runs of its own even where it draws only a later instance.</summary>
        [Fact]
        public void EveryLightsRunCountsOnceAndEachRenderHasItsOwnRuns()
        {
            var lights = new Light[20];
            for (int l = 0; l < lights.Length; l++) lights[l] = new GameObject("light " + l).AddComponent<Light>();
            try
            {
                using var draws = ProfilerRecorder.StartNew(ProfilerCategory.Render, "Draw Calls Count");
                GfxStream.Flush();
                ProfilerCore.EndFrame();
                // Three instances, each drawn with its base pass and a forward-add pass per light.
                uint call = RenderStats.NewInstancingCall();
                for (uint i = 0; i < 3; i++)
                {
                    Instance(call, i, 0);
                    foreach (var light in lights) Instance(call, i, 1, light);
                }
                GfxStream.Flush();
                ProfilerCore.EndFrame();
                Assert.Equal(1 + lights.Length, draws.LastValue);
                // A render of instances 0 and 1, then another render of instance 2 alone: two runs.
                call = RenderStats.NewInstancingCall();
                RenderStats.BeginRender();
                Instance(call, 0, 0);
                Instance(call, 1, 0);
                RenderStats.BeginRender();
                Instance(call, 2, 0);
                GfxStream.Flush();
                ProfilerCore.EndFrame();
                Assert.Equal(2, draws.LastValue);
                // Control: within one render the later instance continues the run.
                call = RenderStats.NewInstancingCall();
                RenderStats.BeginRender();
                Instance(call, 0, 0);
                Instance(call, 1, 0);
                Instance(call, 2, 0);
                GfxStream.Flush();
                ProfilerCore.EndFrame();
                Assert.Equal(1, draws.LastValue);
            }
            finally
            {
                foreach (var light in lights) Object.DestroyImmediate(light.gameObject);
            }
        }

        /// <summary>Through a camera's forward render: an instancing call of three instances
        /// reached by twenty pixel lights counts its base run and one run per light's forward-add
        /// pass (FrameBuilder's NextDrawLight before each light's draw).</summary>
        [Fact]
        public void ACameraCountsAnInstancingCallsRunPerForwardAddLight()
        {
            FrameBuilder.EnsureRegistered();
            var shader = UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Tests/RenderStats/Lit\" { SubShader { Pass { Tags { \"LightMode\"=\"ForwardBase\" } } Pass { Tags { \"LightMode\"=\"ForwardAdd\" } } } }");
            var material = new Material(shader) { enableInstancing = true };
            var mesh = new Mesh { vertices = new[] { new Vector3(-0.5f, -0.5f, 0f), new Vector3(0.5f, -0.5f, 0f), new Vector3(0f, 0.5f, 0f) }, triangles = new[] { 0, 1, 2 } };
            mesh.RecalculateBounds();
            var lights = new Light[20];
            for (int l = 0; l < lights.Length; l++)
            {
                lights[l] = new GameObject("point " + l).AddComponent<Light>();
                lights[l].type = LightType.Point;
                lights[l].range = 20f;
                lights[l].transform.position = new Vector3(0.1f * l - 1f, 0.5f, -1f);
            }
            var go = new GameObject("render stats camera");
            go.transform.position = new Vector3(0f, 0f, -5f);
            var camera = go.AddComponent<Camera>();
            camera.enabled = false;
            camera.clearFlags = CameraClearFlags.SolidColor;
            var target = new RenderTexture(8, 8, 16);
            camera.targetTexture = target;
            int pixelLights = QualitySettings.pixelLightCount;
            try
            {
                ShaderPassInfo.ResetForTests();
                ShaderPassInfo.s_CallForTests = name => System.Text.Json.JsonSerializer.Serialize(new
                {
                    shader = name, found = true, tags = new System.Collections.Generic.Dictionary<string, string>(),
                    passes = new[]
                    {
                        new { name = "BASE", tags = new System.Collections.Generic.Dictionary<string, string> { ["LightMode"] = "ForwardBase" } },
                        new { name = "ADD", tags = new System.Collections.Generic.Dictionary<string, string> { ["LightMode"] = "ForwardAdd" } },
                    },
                });
                QualitySettings.pixelLightCount = lights.Length;
                using var draws = ProfilerRecorder.StartNew(ProfilerCategory.Render, "Draw Calls Count");
                GfxStream.Flush();
                ProfilerCore.EndFrame();
                var matrices = new[] { Matrix4x4.Translate(new Vector3(-1f, 0f, 0f)), Matrix4x4.identity, Matrix4x4.Translate(new Vector3(1f, 0f, 0f)) };
                long Render()
                {
                    Graphics.RenderMeshInstanced(new RenderParams(material) { camera = camera }, mesh, 0, matrices);
                    camera.Render();
                    GfxStream.Flush();
                    ProfilerCore.EndFrame();
                    return draws.LastValue;
                }
                // The camera's draws without the lights, then one more run per light.
                foreach (var light in lights) light.enabled = false;
                long unlit = Render();
                foreach (var light in lights) light.enabled = true;
                Assert.Equal(unlit + lights.Length, Render());
            }
            finally
            {
                QualitySettings.pixelLightCount = pixelLights;
                ShaderPassInfo.ResetForTests();
                foreach (var light in lights) Object.DestroyImmediate(light.gameObject);
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(target);
                Object.DestroyImmediate(material);
                Object.DestroyImmediate(mesh);
                Object.DestroyImmediate(shader);
            }
        }

        sealed class Collect : ILogHandler
        {
            internal readonly System.Collections.Generic.List<string> Lines = new System.Collections.Generic.List<string>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) => Lines.Add(string.Format(format, args));
            public void LogException(System.Exception exception, Object context) => Lines.Add(exception.Message);
        }

        /// <summary>Every pass of a shader under a render pipeline: the renderer's pass list counts,
        /// read without the public passCount (whose SubShader selection under a pipeline is
        /// reported as unmeasured) and without a log line.</summary>
        [Fact]
        public void AllPassesUnderARenderPipelineCountTheRenderersPassesQuietly()
        {
            var shader = UnityEditor.ShaderUtil.CreateShaderAsset("Shader \"Tests/RenderStats/TwoPass\" { SubShader { Pass { } Pass { } } }");
            var material = new Material(shader);
            var pipeline = Shader.globalRenderPipeline;
            var handler = Debug.unityLogger.logHandler;
            var collect = new Collect();
            using var draws = ProfilerRecorder.StartNew(ProfilerCategory.Render, "Draw Calls Count");
            try
            {
                ShaderPassInfo.ResetForTests();
                ShaderPassInfo.s_CallForTests = name => System.Text.Json.JsonSerializer.Serialize(new
                {
                    shader = name, found = true, tags = new System.Collections.Generic.Dictionary<string, string>(),
                    passes = new[] { new { name = "A", tags = new System.Collections.Generic.Dictionary<string, string>() },
                        new { name = "B", tags = new System.Collections.Generic.Dictionary<string, string>() } },
                });
                Shader.globalRenderPipeline = "UniversalPipeline";
                Debug.unityLogger.logHandler = collect;
                ProfilerCore.EndFrame();
                RenderStats.NextDrawAllPasses(material);
                GfxStream.Draw(1, 0, 9, GfxStream.AllPasses, Matrix4x4.identity, Color.white);
                GfxStream.Flush();
                ProfilerCore.EndFrame();
                Assert.Equal(2, draws.LastValue);
                Assert.Empty(collect.Lines);
            }
            finally
            {
                Debug.unityLogger.logHandler = handler;
                Shader.globalRenderPipeline = pipeline;
                ShaderPassInfo.ResetForTests();
                Object.DestroyImmediate(material);
                Object.DestroyImmediate(shader);
            }
        }

        [Fact]
        public void BuiltinRenderAndGpuCounterMetadataMatchesUnity6000()
        {
            const MarkerFlags ExpectedFlags = MarkerFlags.AvailabilityNonDevelopment | MarkerFlags.Counter;
            (string Name, ProfilerMarkerDataType DataType, ProfilerMarkerDataUnit Unit)[] expected =
            {
                ("Draw Calls Count", ProfilerMarkerDataType.Int32, ProfilerMarkerDataUnit.Count),
                ("Batches Count", ProfilerMarkerDataType.Int32, ProfilerMarkerDataUnit.Count),
                ("SetPass Calls Count", ProfilerMarkerDataType.Int32, ProfilerMarkerDataUnit.Count),
                ("Triangles Count", ProfilerMarkerDataType.Int64, ProfilerMarkerDataUnit.Count),
                ("Vertices Count", ProfilerMarkerDataType.Int64, ProfilerMarkerDataUnit.Count),
                ("GPU Frame Time", ProfilerMarkerDataType.Double, ProfilerMarkerDataUnit.TimeNanoseconds),
            };
            foreach (var (name, dataType, unit) in expected)
            {
                var handle = ProfilerRecorderHandle.GetByName(ProfilerCategory.Render, name);
                Assert.True(handle.Valid, name);
                var desc = ProfilerRecorderHandle.GetDescription(handle);
                Assert.Equal(name, desc.Name);
                Assert.Equal("Render", desc.Category.Name);
                Assert.Equal(dataType, desc.DataType);
                Assert.Equal(unit, desc.UnitType);
                Assert.Equal(ExpectedFlags, desc.Flags);
            }
        }

        [Fact]
        public void TrianglesAndVerticesCountTopologiesClampingStreamedInstancingAndIndirect()
        {
            using var draws = ProfilerRecorder.StartNew(ProfilerCategory.Render, "Draw Calls Count");
            using var tris = ProfilerRecorder.StartNew(ProfilerCategory.Render, "Triangles Count");
            using var verts = ProfilerRecorder.StartNew(ProfilerCategory.Render, "Vertices Count");
            Assert.True(tris.Valid && verts.Valid);

            // Control: primitive counts and min(verts * instances, tris * 3) across every topology.
            RenderStats.MeasurePrimitives(MeshTopology.Triangles, 9, 9, 4, out long t, out long v);
            Assert.Equal((12L, 36L), (t, v));
            RenderStats.MeasurePrimitives(MeshTopology.Quads, 8, 8, 1, out t, out v);
            Assert.Equal((4L, 8L), (t, v));
            RenderStats.MeasurePrimitives(MeshTopology.Lines, 6, 6, 1, out t, out v);
            Assert.Equal((3L, 6L), (t, v));
            RenderStats.MeasurePrimitives(MeshTopology.LineStrip, 5, 5, 2, out t, out v);
            Assert.Equal((8L, 10L), (t, v));
            RenderStats.MeasurePrimitives(MeshTopology.Points, 5, 5, 1, out t, out v);
            Assert.Equal((5L, 5L), (t, v));
            // Vertex clamping control: 100 vertices but only 1 triangle -> vertices clamped to 3.
            RenderStats.MeasurePrimitives(MeshTopology.Triangles, 3, 100, 1, out t, out v);
            Assert.Equal((1L, 3L), (t, v));
            // Zero/empty counts produce zero.
            RenderStats.MeasurePrimitives(MeshTopology.Triangles, 2, 2, 1, out t, out v);
            Assert.Equal((0L, 0L), (t, v));
            RenderStats.MeasurePrimitives(MeshTopology.Triangles, 6, 4, 0, out t, out v);
            Assert.Equal((0L, 0L), (t, v));

            var sparseMesh = new Mesh();
            var streamedMesh = new Mesh();
            try
            {
                // Mesh with 100 vertices and 1 triangle: submesh vertexCount is 100, clamped to 3.
                var positions = new Vector3[100];
                positions[0] = Vector3.zero;
                positions[1] = Vector3.right;
                positions[99] = Vector3.up;
                sparseMesh.vertices = positions;
                sparseMesh.triangles = new[] { 0, 1, 99 };

                // Streamed mesh whose backing arrays hold larger capacity than the active stream counts.
                streamedMesh.AdoptVertices(new Vector3[64]);
                streamedMesh.WriteStreamedTriangles(new[] { 0, 1, 2, 0, 2, 3 }, 6, index32: false, streaming: true);
                streamedMesh.FinishStreamedWrite(vertexCount: 4, indexCount: 6, streaming: true);

                GfxStream.Flush();
                ProfilerCore.EndFrame();

                // Sparse mesh (1 tri, 3 clamped verts) + streamed quad (2 tris, 4 verts).
                RenderStats.NextDrawMesh(sparseMesh, 0);
                RenderStats.Draw(7, 0);
                RenderStats.NextDrawMesh(streamedMesh, 0);
                RenderStats.Draw(7, 0);
                ProfilerCore.EndFrame();
                Assert.Equal(2, draws.LastValue);
                Assert.Equal(3, tris.LastValue);
                Assert.Equal(7, verts.LastValue);

                // Instancing run of 5 instances: 1 draw call, 5 * geometry counts.
                uint call = RenderStats.NewInstancingCall();
                for (uint i = 0; i < 5; i++)
                {
                    GfxStream.DrawSetup(new DrawSetup { Instances = 1, MeshInstance = i, MeshInstanceCount = 5, MeshInstanceCall = call });
                    RenderStats.NextDrawMesh(streamedMesh, 0);
                    GfxStream.Draw(1, 0, 9, 0, Matrix4x4.identity, Color.white);
                }
                GfxStream.Flush();
                ProfilerCore.EndFrame();
                Assert.Equal(1, draws.LastValue);
                Assert.Equal(10, tris.LastValue);
                Assert.Equal(20, verts.LastValue);

                // Multi-pass (2 passes) doubles triangles/vertices; 0 passes adds nothing.
                RenderStats.NextDrawPasses(2);
                RenderStats.NextDrawMesh(streamedMesh, 0);
                RenderStats.Draw(9, GfxStream.ForwardPasses);
                RenderStats.NextDrawPasses(0);
                RenderStats.NextDrawMesh(streamedMesh, 0);
                RenderStats.Draw(9, GfxStream.ForwardPasses);
                ProfilerCore.EndFrame();
                Assert.Equal(2, draws.LastValue);
                Assert.Equal(4, tris.LastValue);
                Assert.Equal(8, verts.LastValue);

                // GPU-driven indirect draw (Args != 0) counts as a draw call but adds 0 tris/verts.
                RenderStats.NextDrawMesh(streamedMesh, 0, new DrawSetup { Instances = 1, Args = 42, Indexed = true });
                RenderStats.Draw(9, 0);
                ProfilerCore.EndFrame();
                Assert.Equal(1, draws.LastValue);
                Assert.Equal(0, tris.LastValue);
                Assert.Equal(0, verts.LastValue);
            }
            finally
            {
                Object.DestroyImmediate(sparseMesh);
                Object.DestroyImmediate(streamedMesh);
            }
        }

        [Fact]
        public void GpuFrameTimeAndDoubleCountersPreserveDoublePrecisionAndTruncateLongSamples()
        {
            // Verify FrameTimingRing exposes matured GPU frame time in nanoseconds and resets to 0
            // when a subsequent matured frame had no GPU timing.
            var gpuNs = new System.Collections.Generic.Dictionary<ulong, ulong>
            {
                [1] = 1_000_001UL, // tests exact ns retention without ns -> ms -> ns rounding loss
                [2] = 0UL,
                [3] = 18_750_500UL,
            };
            var ring = new FrameTimingRing(id => gpuNs.TryGetValue(id, out var ns) ? ns : 0UL);
            ulong t = 1_000_000;
            for (ulong f = 1; f <= 4; f++)
            {
                ring.BeginFrame(t);
                if (f <= 3) ring.MarkGpuFrameSubmitted(f);
                ring.Present(t + 500, 1u);
                Assert.Equal(0.0, ring.LatestGpuFrameTimeNs);
                t += 16_000_000;
            }
            ring.BeginFrame(t); // frame 1 matures
            Assert.Equal(1_000_001.0, ring.LatestGpuFrameTimeNs, 9);
            Assert.Equal(1_000_001L, (long)ring.LatestGpuFrameTimeNs);
            t += 16_000_000;
            ring.BeginFrame(t); // frame 2 matures (0 ns)
            Assert.Equal(0.0, ring.LatestGpuFrameTimeNs, 9);
            t += 16_000_000;
            ring.BeginFrame(t); // frame 3 matures
            Assert.Equal(18_750_500.0, ring.LatestGpuFrameTimeNs, 9);
            t += 16_000_000;
            ring.BeginFrame(t); // frame 4 matures (unrendered -> 0 ns)
            Assert.Equal(0.0, ring.LatestGpuFrameTimeNs, 9);

            // Built-in GPU Frame Time recorder is valid, Double, TimeNanoseconds, and non-negative.
            using var gpu = ProfilerRecorder.StartNew(ProfilerCategory.Render, "GPU Frame Time", 4);
            Assert.True(gpu.Valid);
            Assert.Equal(ProfilerMarkerDataType.Double, gpu.DataType);
            Assert.Equal(ProfilerMarkerDataUnit.TimeNanoseconds, gpu.UnitType);
            ProfilerCore.EndFrame();
            Assert.True(gpu.LastValue >= 0);
            Assert.True(gpu.LastValueAsDouble >= 0.0);

            // Double and Float script counters preserve fractional precision in CurrentValueAsDouble
            // and LastValueAsDouble while truncating integer samples toward zero (including negative
            // values), and handle ring wrap-around and Reset().
            unsafe
            {
                double* counterVal = (double*)ProfilerUnsafeUtility.CreateCounterValue(
                    out _, "Tests.RenderStats.DoubleCounter", ProfilerUnsafeUtility.CategoryScripts,
                    MarkerFlags.Default, (byte)ProfilerMarkerDataType.Double, (byte)ProfilerMarkerDataUnit.TimeNanoseconds,
                    sizeof(double), ProfilerCounterOptions.FlushOnEndOfFrame);
                using var dblRec = ProfilerRecorder.StartNew(ProfilerCategory.Scripts, "Tests.RenderStats.DoubleCounter", 2,
                    ProfilerRecorderOptions.WrapAroundWhenCapacityReached);
                *counterVal = 1234.75;
                Assert.Equal(1234L, dblRec.CurrentValue);
                Assert.Equal(1234.75, dblRec.CurrentValueAsDouble, 9);
                ProfilerCore.EndFrame();
                Assert.Equal(1234L, dblRec.LastValue);
                Assert.Equal(1234.75, dblRec.LastValueAsDouble, 9);
                Assert.Equal(1234L, dblRec.GetSample(0).Value);

                // Negative fractional truncation toward zero (-12.75 -> -12).
                *counterVal = -12.75;
                Assert.Equal(-12L, dblRec.CurrentValue);
                Assert.Equal(-12.75, dblRec.CurrentValueAsDouble, 9);
                ProfilerCore.EndFrame();
                Assert.Equal(2, dblRec.Count);
                Assert.Equal(-12L, dblRec.LastValue);
                Assert.Equal(-12.75, dblRec.LastValueAsDouble, 9);
                Assert.Equal(-12L, dblRec.GetSample(1).Value);

                // Wrap-around on 3rd sample with capacity 2.
                *counterVal = 56.25;
                ProfilerCore.EndFrame();
                Assert.True(dblRec.WrappedAround);
                Assert.Equal(2, dblRec.Count);
                Assert.Equal(56L, dblRec.LastValue);
                Assert.Equal(56.25, dblRec.LastValueAsDouble, 9);
                Assert.Equal(-12L, dblRec.GetSample(0).Value);
                Assert.Equal(56L, dblRec.GetSample(1).Value);

                // Reset clears samples and returns 0.
                dblRec.Reset();
                Assert.Equal(0, dblRec.Count);
                Assert.Equal(0L, dblRec.LastValue);
                Assert.Equal(0.0, dblRec.LastValueAsDouble, 9);

                float* fltVal = (float*)ProfilerUnsafeUtility.CreateCounterValue(
                    out _, "Tests.RenderStats.FloatCounter", ProfilerUnsafeUtility.CategoryScripts,
                    MarkerFlags.Default, (byte)ProfilerMarkerDataType.Float, (byte)ProfilerMarkerDataUnit.Percent,
                    sizeof(float), ProfilerCounterOptions.FlushOnEndOfFrame);
                using var fltRec = ProfilerRecorder.StartNew(ProfilerCategory.Scripts, "Tests.RenderStats.FloatCounter", 2);
                *fltVal = 42.5f;
                Assert.Equal(42L, fltRec.CurrentValue);
                Assert.Equal(42.5, fltRec.CurrentValueAsDouble, 6);
                ProfilerCore.EndFrame();
                Assert.Equal(42L, fltRec.LastValue);
                Assert.Equal(42.5, fltRec.LastValueAsDouble, 6);
            }
        }

        [Fact]
        public void ProfilerCoreEndFrameAllocatesZeroBytesInSteadyState()
        {
            using var draws = ProfilerRecorder.StartNew(ProfilerCategory.Render, "Draw Calls Count", 4);
            using var tris = ProfilerRecorder.StartNew(ProfilerCategory.Render, "Triangles Count", 4);
            using var verts = ProfilerRecorder.StartNew(ProfilerCategory.Render, "Vertices Count", 4);
            using var gpu = ProfilerRecorder.StartNew(ProfilerCategory.Render, "GPU Frame Time", 4);

            // Warm up scratch buffers and DoubleSamples storage.
            for (int i = 0; i < 4; i++) ProfilerCore.EndFrame();

            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 20; i++) ProfilerCore.EndFrame();
            long after = GC.GetAllocatedBytesForCurrentThread();

            Assert.Equal(0L, after - before);
        }
    }
}

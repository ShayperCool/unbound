using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.CompilerServices;
using Unbound.Runtime;
using UnityEngine.Rendering;
using Xunit;
using Xunit.Abstractions;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Parity, edge-case, release-control, native staging buffer, zero-allocation, and synthetic
    /// 100k-particle tests for the native Rust particle mesh, sort, and trail builders
    /// (<c>crates/unbound-world/src/particle_mesh.rs</c>).
    /// </summary>
    [Collection("Particle culling frames")]
    public unsafe class ParticleMeshNativeTests : IDisposable
    {
        readonly ITestOutputHelper m_Output;
        readonly List<Object> m_Objects = new List<Object>();

        public ParticleMeshNativeTests(ITestOutputHelper output) => m_Output = output;

        public void Dispose()
        {
            for (int i = m_Objects.Count - 1; i >= 0; i--)
                if (m_Objects[i] != null) Object.DestroyImmediate(m_Objects[i]);
            m_Objects.Clear();
        }

        T Track<T>(T obj) where T : Object
        {
            m_Objects.Add(obj);
            return obj;
        }

        static ParticleSystemRenderer.View PerspectiveView(Vector3 pos = default, Vector3 velocity = default)
        {
            if (pos == default) pos = new Vector3(1.5f, 2.2f, -9.5f);
            var rot = Quaternion.LookRotation((Vector3.zero - pos).normalized, Vector3.up);
            var w2c = Matrix4x4.TRS(pos, rot, new Vector3(1f, 1f, -1f)).inverse;
            var view = ParticleSystemRenderer.View.FromMatrix(w2c, pos, orthographic: false, null);
            view.TanHalfFov = Mathf.Tan(30f * Mathf.Deg2Rad);
            view.Aspect = 16f / 9f;
            view.Velocity = velocity;
            return view;
        }

        static ParticleSystemRenderer.View OrthoView()
        {
            var pos = new Vector3(0f, 3f, -12f);
            var w2c = Matrix4x4.TRS(pos, Quaternion.Euler(12f, -8f, 0f), new Vector3(1f, 1f, -1f)).inverse;
            var view = ParticleSystemRenderer.View.FromMatrix(w2c, pos, orthographic: true, null);
            view.OrthographicSize = 6f;
            view.Aspect = 4f / 3f;
            return view;
        }

        (ParticleSystem ps, ParticleSystemRenderer r) CreateSystem(string name, int emitCount = 48)
        {
            var go = Track(new GameObject(name));
            go.transform.position = new Vector3(1.25f, -0.75f, 2.5f);
            go.transform.rotation = Quaternion.Euler(18f, -27f, 11f);
            go.transform.localScale = new Vector3(1.3f, 0.85f, 1.15f);
            var ps = go.AddComponent<ParticleSystem>();
            ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            ps.useAutoRandomSeed = false;
            ps.randomSeed = 1337u;
            var main = ps.main;
            main.playOnAwake = false;
            main.maxParticles = Math.Max(emitCount + 64, 256);
            main.startLifetime = new ParticleSystem.MinMaxCurve(1.5f, 3.5f);
            main.startSpeed = new ParticleSystem.MinMaxCurve(0.5f, 4.0f);
            main.startSize3D = true;
            main.startSizeX = new ParticleSystem.MinMaxCurve(0.4f, 1.2f);
            main.startSizeY = new ParticleSystem.MinMaxCurve(0.3f, 1.0f);
            main.startSizeZ = new ParticleSystem.MinMaxCurve(0.5f, 1.1f);
            main.startRotation3D = true;
            main.startRotationX = new ParticleSystem.MinMaxCurve(-1.2f, 1.2f);
            main.startRotationY = new ParticleSystem.MinMaxCurve(-0.9f, 0.9f);
            main.startRotationZ = new ParticleSystem.MinMaxCurve(-3.1f, 3.1f);
            main.startColor = new ParticleSystem.MinMaxGradient(new Color(0.9f, 0.4f, 0.2f, 0.85f), new Color(0.2f, 0.7f, 1.0f, 1.0f));
            var emission = ps.emission;
            emission.rateOverTime = 0f;
            var r = go.GetComponent<ParticleSystemRenderer>();
            if (emitCount > 0)
            {
                ps.Emit(emitCount);
                ps.Simulate(0.35f, true, false, false);
            }
            return (ps, r);
        }

        static void AssertVec3Near(Vector3 expected, Vector3 actual, float tol, string label)
        {
            if (float.IsNaN(expected.x))
            {
                Assert.True(float.IsNaN(actual.x) && float.IsNaN(actual.y) && float.IsNaN(actual.z),
                    $"{label}: expected NaN, got {actual}");
                return;
            }
            float d = (expected - actual).magnitude;
            Assert.True(d <= tol, $"{label}: expected {expected}, actual {actual}, diff {d} > {tol}");
        }

        static void AssertVec4Near(Vector4 expected, Vector4 actual, float tol, string label)
        {
            if (float.IsNaN(expected.x))
            {
                Assert.True(float.IsNaN(actual.x), $"{label}: expected NaN, got {actual}");
                return;
            }
            float d = (expected - actual).magnitude;
            Assert.True(d <= tol, $"{label}: expected {expected}, actual {actual}, diff {d} > {tol}");
        }

        static void AssertStreamingMatchesMesh(Mesh expected, Mesh streaming, float tol = 1e-4f)
        {
            Assert.Equal(expected.vertexCount, streaming.m_StreamVertexCount);
            Assert.Equal(expected.GetIndices(0).Length, streaming.m_StreamIndexCount);
            Assert.Equal(expected.indexFormat, streaming.indexFormat);
            int n = expected.vertexCount;
            for (int i = 0; i < n; i++)
                AssertVec3Near(expected.m_Vertices[i], streaming.m_Vertices[i], tol, $"pos[{i}]");

            Assert.Equal(expected.m_Normals != null, streaming.m_Normals != null);
            if (expected.m_Normals != null)
                for (int i = 0; i < n; i++)
                    AssertVec3Near(expected.m_Normals[i], streaming.m_Normals[i], tol, $"nrm[{i}]");

            Assert.Equal(expected.m_Tangents != null, streaming.m_Tangents != null);
            if (expected.m_Tangents != null)
                for (int i = 0; i < n; i++)
                    AssertVec4Near(expected.m_Tangents[i], streaming.m_Tangents[i], tol, $"tan[{i}]");

            Assert.Equal(expected.m_Colors != null, streaming.m_Colors != null);
            if (expected.m_Colors != null)
                for (int i = 0; i < n; i++)
                {
                    var ec = expected.m_Colors[i];
                    var ac = streaming.m_Colors[i];
                    Assert.True(
                        Math.Abs(ec.r - ac.r) <= 1 && Math.Abs(ec.g - ac.g) <= 1 &&
                        Math.Abs(ec.b - ac.b) <= 1 && Math.Abs(ec.a - ac.a) <= 1,
                        $"col[{i}]: expected {ec}, actual {ac}");
                }

            for (int ch = 0; ch < 8; ch++)
            {
                Assert.Equal(expected.m_UVDimensions[ch], streaming.m_UVDimensions[ch]);
                Assert.Equal(expected.m_UVs[ch] != null, streaming.m_UVs[ch] != null);
                if (expected.m_UVs[ch] != null)
                    for (int i = 0; i < n; i++)
                        AssertVec4Near(expected.m_UVs[ch][i], streaming.m_UVs[ch][i], tol, $"uv{ch}[{i}]");
            }

            var eIdx = expected.GetIndices(0);
            var aIdx = streaming.m_SubMeshes[0].Indices;
            for (int i = 0; i < eIdx.Length; i++)
                Assert.Equal(eIdx[i], aIdx[i]);
        }

        void AssertNativeBuildAndStreamingConsistent(ParticleSystemRenderer r, ParticleSystem ps, ParticleSystemRenderer.View view, float tol = 1e-4f)
        {
            var mCpu = Track(new Mesh());
            var gCpu = new ParticleSystemRenderer.Geometry();
            var gStream = new ParticleSystemRenderer.Geometry();
            var gNative = new ParticleSystemRenderer.Geometry();

            bool builtCpu = gCpu.Build(r, ps, view);
            if (builtCpu) gCpu.WriteTo(mCpu, Matrix4x4.identity, streaming: false);

            bool builtStream = gStream.BuildAndWriteStreaming(r, ps, view, null, out var mStream);
            bool builtNative = gNative.BuildAndUploadNative(r, ps, view, null, out ulong nativeHandle);

            Assert.Equal(builtCpu, builtStream);
            Assert.Equal(builtCpu, builtNative);
            if (!builtCpu) return;

            Assert.NotEqual(0UL, nativeHandle);
            Assert.Equal(gCpu.VertexCount, gStream.VertexCount);
            Assert.Equal(gCpu.IndexCount, gStream.IndexCount);
            Assert.Equal(gCpu.VertexCount, gNative.VertexCount);
            Assert.Equal(gCpu.IndexCount, gNative.IndexCount);
            AssertVec3Near(gCpu.Center, gStream.Center, tol, "Stream Center");
            AssertVec3Near(gCpu.Center, gNative.Center, tol, "Native Center");
            AssertStreamingMatchesMesh(mCpu, mStream, tol);
        }

        [Fact]
        public void NativeParticleMeshApiIsLoadedAndSizesMatchRust()
        {
            Assert.True(ParticleNative.HasNative, "libunbound_world ParticleApi should be loaded");
            Assert.True(ParticleMeshNative.HasNative, "libunbound_world ParticleMeshApi should be loaded");
            Assert.True(ParticleMeshNative.HasNativeBuffers, "libunbound_world ParticleMeshApi v2 staging buffers should be loaded");
            Assert.Equal(72, Unsafe.SizeOf<NativeParticleGradient>());
            Assert.Equal(80, Unsafe.SizeOf<NativeParticleView>());
            Assert.Equal(32, Unsafe.SizeOf<NativeParticleMeshResult>());
            Assert.Equal(52, Unsafe.SizeOf<NativeTrailInput>());
            Assert.Equal(280, Unsafe.SizeOf<NativeTrailBuildConfig>());
        }

        [Theory]
        [InlineData(ParticleSystemRenderMode.Billboard, ParticleSystemRenderSpace.View, false)]
        [InlineData(ParticleSystemRenderMode.Billboard, ParticleSystemRenderSpace.World, false)]
        [InlineData(ParticleSystemRenderMode.Billboard, ParticleSystemRenderSpace.Local, false)]
        [InlineData(ParticleSystemRenderMode.Billboard, ParticleSystemRenderSpace.Facing, false)]
        [InlineData(ParticleSystemRenderMode.Billboard, ParticleSystemRenderSpace.Velocity, false)]
        [InlineData(ParticleSystemRenderMode.HorizontalBillboard, ParticleSystemRenderSpace.View, false)]
        [InlineData(ParticleSystemRenderMode.VerticalBillboard, ParticleSystemRenderSpace.View, false)]
        [InlineData(ParticleSystemRenderMode.Stretch, ParticleSystemRenderSpace.View, false)]
        [InlineData(ParticleSystemRenderMode.Stretch, ParticleSystemRenderSpace.View, true)]
        public void QuadRenderModesAndAlignmentsBuildAcrossCpuStreamingAndNativeBuffers(
            ParticleSystemRenderMode mode, ParticleSystemRenderSpace align, bool freeform)
        {
            var (ps, r) = CreateSystem($"quad_{mode}_{align}_{freeform}");
            r.renderMode = mode;
            r.alignment = align;
            r.freeformStretching = freeform;
            r.rotateWithStretchDirection = true;
            r.pivot = new Vector3(0.25f, -0.15f, 0.1f);
            r.flip = new Vector3(0.4f, 0.6f, 0.3f);
            r.normalDirection = 0.6f;
            r.minParticleSize = 0.01f;
            r.maxParticleSize = 0.35f;
            r.lengthScale = 2.5f;
            r.velocityScale = 0.4f;
            r.cameraVelocityScale = 0.5f;

            var col = ps.colorOverLifetime;
            col.enabled = true;
            var grad = new Gradient { mode = GradientMode.Blend };
            grad.SetKeys(
                new[] { new GradientColorKey(Color.red, 0f), new GradientColorKey(Color.cyan, 1f) },
                new[] { new GradientAlphaKey(1f, 0f), new GradientAlphaKey(0.2f, 1f) });
            col.color = new ParticleSystem.MinMaxGradient(grad);

            var sol = ps.sizeOverLifetime;
            sol.enabled = true;
            sol.separateAxes = true;
            sol.x = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.EaseInOut(0f, 0.5f, 1f, 1.5f));
            sol.y = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 1.2f, 1f, 0.6f));
            sol.z = new ParticleSystem.MinMaxCurve(0.8f, 1.4f);

            var viewP = PerspectiveView(velocity: new Vector3(1.2f, -0.5f, 0.3f));
            var viewO = OrthoView();

            using (TestRelease.Pin(TestRelease.Measured))
            {
                AssertNativeBuildAndStreamingConsistent(r, ps, viewP);
                AssertNativeBuildAndStreamingConsistent(r, ps, viewO);
            }
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                AssertNativeBuildAndStreamingConsistent(r, ps, viewP);
                AssertNativeBuildAndStreamingConsistent(r, ps, viewO);
            }
        }

        [Theory]
        [InlineData(ParticleSystemSortMode.None)]
        [InlineData(ParticleSystemSortMode.Distance)]
        [InlineData(ParticleSystemSortMode.OldestInFront)]
        [InlineData(ParticleSystemSortMode.YoungestInFront)]
        [InlineData(ParticleSystemSortMode.Depth)]
        [InlineData(ParticleSystemSortMode.DistanceReverse)]
        [InlineData(ParticleSystemSortMode.DepthReverse)]
        public void AllSortModesBuildConsistentlyAcrossNativePaths(ParticleSystemSortMode sortMode)
        {
            var (ps, r) = CreateSystem($"sort_{sortMode}", 64);
            r.sortMode = sortMode;
            AssertNativeBuildAndStreamingConsistent(r, ps, PerspectiveView());
            AssertNativeBuildAndStreamingConsistent(r, ps, OrthoView());
        }

        [Fact]
        public void MeshParticlesSingleMultiAndSingularScaleBuildConsistently()
        {
            var cubeGo = Track(GameObject.CreatePrimitive(PrimitiveType.Cube));
            var sphereGo = Track(GameObject.CreatePrimitive(PrimitiveType.Sphere));
            var cube = cubeGo.GetComponent<MeshFilter>().sharedMesh;
            var sphere = sphereGo.GetComponent<MeshFilter>().sharedMesh;

            var (ps, r) = CreateSystem("mesh_particles", 40);
            r.renderMode = ParticleSystemRenderMode.Mesh;
            r.pivot = new Vector3(0.2f, -0.1f, 0.3f);
            r.flip = new Vector3(0.5f, 0.5f, 0.5f);
            r.SetMeshes(new[] { cube });

            foreach (var align in new[] { ParticleSystemRenderSpace.View, ParticleSystemRenderSpace.World, ParticleSystemRenderSpace.Local, ParticleSystemRenderSpace.Facing, ParticleSystemRenderSpace.Velocity })
            {
                r.alignment = align;
                using (TestRelease.Pin(TestRelease.Measured))
                    AssertNativeBuildAndStreamingConsistent(r, ps, PerspectiveView());
                using (TestRelease.Pin(TestRelease.Unmeasured))
                    AssertNativeBuildAndStreamingConsistent(r, ps, PerspectiveView());
            }

            // Multi-mesh distribution + singular collapsed scale (exercises Jacobi SVD normal transform).
            r.SetMeshes(new[] { cube, sphere });
            ps.transform.localScale = new Vector3(2f, 0f, 1.5f);
            r.alignment = ParticleSystemRenderSpace.Local;
            using (TestRelease.Pin(TestRelease.Measured))
                AssertNativeBuildAndStreamingConsistent(r, ps, PerspectiveView());
        }

        [Fact]
        public void AllCustomVertexStreamsAndTextureSheetModesBuildConsistently()
        {
            var (ps, r) = CreateSystem("all_streams", 32);
            var sheet = ps.textureSheetAnimation;
            sheet.enabled = true;
            sheet.mode = ParticleSystemAnimationMode.Grid;
            sheet.numTilesX = 4;
            sheet.numTilesY = 3;
            sheet.animation = ParticleSystemAnimationType.SingleRow;
            sheet.rowMode = ParticleSystemAnimationRowMode.Random;
            sheet.timeMode = ParticleSystemAnimationTimeMode.Lifetime;
            sheet.frameOverTime = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 0f, 1f, 1f));

            var cd = ps.customData;
            cd.enabled = true;
            cd.SetMode(ParticleSystemCustomData.Custom1, ParticleSystemCustomDataMode.Vector);
            cd.SetVectorComponentCount(ParticleSystemCustomData.Custom1, 3);
            cd.SetVector(ParticleSystemCustomData.Custom1, 0, new ParticleSystem.MinMaxCurve(0.5f, 2.0f));
            cd.SetVector(ParticleSystemCustomData.Custom1, 1, new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 0f, 1f, 3f)));
            cd.SetMode(ParticleSystemCustomData.Custom2, ParticleSystemCustomDataMode.Color);
            var g2 = new Gradient { mode = GradientMode.PerceptualBlend };
            g2.SetKeys(
                new[] { new GradientColorKey(Color.magenta, 0f), new GradientColorKey(Color.yellow, 1f) },
                new[] { new GradientAlphaKey(0.4f, 0f), new GradientAlphaKey(0.9f, 1f) });
            cd.SetColor(ParticleSystemCustomData.Custom2, new ParticleSystem.MinMaxGradient(g2));

            var noise = ps.noise;
            noise.enabled = true;
            noise.sizeAmount = 0.5f;
            ps.Simulate(0.2f, true, false, false);

            r.SetActiveVertexStreams(new List<ParticleSystemVertexStream>
            {
                ParticleSystemVertexStream.Position,
                ParticleSystemVertexStream.Normal,
                ParticleSystemVertexStream.Tangent,
                ParticleSystemVertexStream.Color,
                ParticleSystemVertexStream.UV,
                ParticleSystemVertexStream.UV2,
                ParticleSystemVertexStream.AnimBlend,
                ParticleSystemVertexStream.AnimFrame,
                ParticleSystemVertexStream.Center,
                ParticleSystemVertexStream.VertexID,
                ParticleSystemVertexStream.SizeXYZ,
                ParticleSystemVertexStream.Rotation3D,
                ParticleSystemVertexStream.Velocity,
                ParticleSystemVertexStream.Speed,
                ParticleSystemVertexStream.AgePercent,
                ParticleSystemVertexStream.InvStartLifetime,
            });
            AssertNativeBuildAndStreamingConsistent(r, ps, PerspectiveView(), tol: 5e-4f);

            r.SetActiveVertexStreams(new List<ParticleSystemVertexStream>
            {
                ParticleSystemVertexStream.Position,
                ParticleSystemVertexStream.StableRandomXYZW,
                ParticleSystemVertexStream.VaryingRandomXYZW,
                ParticleSystemVertexStream.Custom1XYZ,
                ParticleSystemVertexStream.Custom2XYZW,
                ParticleSystemVertexStream.NoiseSumXYZ,
                ParticleSystemVertexStream.NoiseImpulseXYZ,
                ParticleSystemVertexStream.MeshIndex,
                ParticleSystemVertexStream.ParticleIndex,
                ParticleSystemVertexStream.ColorPackedAsTwoFloats,
                ParticleSystemVertexStream.MeshAxisOfRotation,
            });
            AssertNativeBuildAndStreamingConsistent(r, ps, PerspectiveView(), tol: 5e-4f);

            // Unsupported stream must throw NotSupportedException directly.
            r.SetActiveVertexStreams(new List<ParticleSystemVertexStream>
            {
                ParticleSystemVertexStream.Position,
                ParticleSystemVertexStream.NextTrailCenter,
            });
            Assert.Throws<NotSupportedException>(() => new ParticleSystemRenderer.Geometry().Build(r, ps, PerspectiveView()));
        }

        [Theory]
        [InlineData(ParticleSystemTrailMode.PerParticle, ParticleSystemTrailTextureMode.Stretch)]
        [InlineData(ParticleSystemTrailMode.PerParticle, ParticleSystemTrailTextureMode.Tile)]
        [InlineData(ParticleSystemTrailMode.PerParticle, ParticleSystemTrailTextureMode.DistributePerSegment)]
        [InlineData(ParticleSystemTrailMode.PerParticle, ParticleSystemTrailTextureMode.RepeatPerSegment)]
        [InlineData(ParticleSystemTrailMode.Ribbon, ParticleSystemTrailTextureMode.Stretch)]
        [InlineData(ParticleSystemTrailMode.Ribbon, ParticleSystemTrailTextureMode.Tile)]
        public void TrailAndRibbonGeometryBuildsConsistentlyAcrossCpuStreamingAndNativeBuffers(
            ParticleSystemTrailMode mode, ParticleSystemTrailTextureMode texMode)
        {
            var (ps, r) = CreateSystem($"trails_{mode}_{texMode}", 0);
            var emission = ps.emission;
            emission.rateOverTime = 20f;
            var trails = ps.trails;
            trails.enabled = true;
            trails.mode = mode;
            trails.ribbonCount = mode == ParticleSystemTrailMode.Ribbon ? 2 : 1;
            trails.textureMode = texMode;
            trails.minVertexDistance = 0.05f;
            trails.widthOverTrail = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 1f, 1f, 0.2f));
            var grad = new Gradient();
            grad.SetKeys(
                new[] { new GradientColorKey(Color.white, 0f), new GradientColorKey(Color.blue, 1f) },
                new[] { new GradientAlphaKey(1f, 0f), new GradientAlphaKey(0f, 1f) });
            trails.colorOverTrail = new ParticleSystem.MinMaxGradient(grad);

            for (int i = 0; i < 12; i++) ps.Simulate(0.05f, true, i == 0, false);

            var customStreams = new List<ParticleSystemVertexStream>
            {
                ParticleSystemVertexStream.Position,
                ParticleSystemVertexStream.Normal,
                ParticleSystemVertexStream.Tangent,
                ParticleSystemVertexStream.Color,
                ParticleSystemVertexStream.UV,
                ParticleSystemVertexStream.NextTrailCenter,
                ParticleSystemVertexStream.PreviousTrailCenter,
                ParticleSystemVertexStream.PercentageAlongTrail,
                ParticleSystemVertexStream.TrailWidth,
                ParticleSystemVertexStream.ColorPackedAsTwoFloats,
            };

            foreach (var rel in new[] { TestRelease.Measured, TestRelease.Unmeasured })
            {
                using (TestRelease.Pin(rel))
                {
                    var mCpu = Track(new Mesh());
                    var gCpu = new ParticleSystemRenderer.Geometry();
                    var gStream = new ParticleSystemRenderer.Geometry();
                    var gNative = new ParticleSystemRenderer.Geometry();
                    var view = PerspectiveView();

                    bool bCpu = gCpu.BuildTrails(ps, view, customStreams);
                    if (bCpu) gCpu.WriteTo(mCpu, Matrix4x4.identity);

                    bool bStream = gStream.BuildTrailsAndWriteStreaming(r, ps, view, customStreams, null, out var mStream);
                    bool bNative = gNative.BuildTrailsAndUploadNative(r, ps, view, customStreams, null, out ulong nativeHandle);

                    Assert.True(bCpu);
                    Assert.True(bStream);
                    Assert.True(bNative);
                    Assert.NotEqual(0UL, nativeHandle);
                    Assert.Equal(gCpu.VertexCount, gNative.VertexCount);
                    Assert.Equal(gCpu.IndexCount, gNative.IndexCount);
                    AssertStreamingMatchesMesh(mCpu, mStream, tol: 5e-4f);
                }
            }
        }

        [Fact]
        public void DegenerateZeroSizeRestParticleAndBakeMeshParity()
        {
            var (ps, r) = CreateSystem("degenerate", 0);
            r.renderMode = ParticleSystemRenderMode.Stretch;
            r.freeformStretching = true;
            var camGo = Track(new GameObject("cam"));
            camGo.transform.position = new Vector3(0f, 0f, -10f);
            var cam = camGo.AddComponent<Camera>();

            // 0 particles -> empty bake
            var emptyNat = Track(new Mesh());
            r.BakeMesh(emptyNat, cam, ParticleSystemBakeMeshOptions.Default);
            Assert.Equal(0, emptyNat.vertexCount);

            // Rest freeform particle (0 velocity -> NaN vertices in bake -> empty mesh!) + 0-size particle
            var ep = new ParticleSystem.EmitParams { position = Vector3.zero, velocity = Vector3.zero, startSize = 0f, startLifetime = 5f };
            ps.Emit(ep, 1);
            var restNat = Track(new Mesh());
            r.BakeMesh(restNat, cam, ParticleSystemBakeMeshOptions.Default);
            Assert.Equal(0, restNat.vertexCount);

            // In draw mode (not baking), rest freeform particle collapses cleanly onto particle position (finite!).
            AssertNativeBuildAndStreamingConsistent(r, ps, PerspectiveView());
        }

        [Fact]
        public void ParallelQuadAndMeshPathsBuildConsistently()
        {
            // 1,600 particles (> PARALLEL_QUAD_THRESHOLD = 512)
            var (psQ, rQ) = CreateSystem("parallel_quads", 1600);
            rQ.sortMode = ParticleSystemSortMode.Distance;
            rQ.renderMode = ParticleSystemRenderMode.Billboard;
            AssertNativeBuildAndStreamingConsistent(rQ, psQ, PerspectiveView(), tol: 2e-4f);

            // 200 cube mesh particles = 200 * 24 = 4,800 verts (> PARALLEL_MESH_VERTEX_THRESHOLD = 4096)
            var cubeGo = Track(GameObject.CreatePrimitive(PrimitiveType.Cube));
            var (psM, rM) = CreateSystem("parallel_meshes", 200);
            rM.renderMode = ParticleSystemRenderMode.Mesh;
            rM.SetMeshes(new[] { cubeGo.GetComponent<MeshFilter>().sharedMesh });
            rM.sortMode = ParticleSystemSortMode.Depth;
            AssertNativeBuildAndStreamingConsistent(rM, psM, PerspectiveView(), tol: 2e-4f);
        }

        [Fact]
        public void NativeBufferUploadPathCreatesZeroManagedMeshesAndAllocatesZeroBytes()
        {
            var (ps, r) = CreateSystem("native_upload_zero_alloc", 0);
            var trails = ps.trails;
            trails.enabled = true;
            trails.mode = ParticleSystemTrailMode.PerParticle;
            trails.minVertexDistance = 0f;
            ps.Emit(256);
            for (int i = 0; i < 6; i++) ps.Simulate(0.05f, true, false, false);

            var camGo = Track(new GameObject("native_cam"));
            var cam = camGo.AddComponent<Camera>();
            var view = PerspectiveView();
            var trailStreams = new List<ParticleSystemVertexStream>
            {
                ParticleSystemVertexStream.Position, ParticleSystemVertexStream.Color, ParticleSystemVertexStream.UV,
            };

            // Warm up both particle and trail native buffer builds with a real camera AND null camera.
            ulong firstHandle = 0, firstTrailHandle = 0;
            for (int w = 0; w < 3; w++)
            {
                Assert.True(r.m_Geometry.BuildAndUploadNative(r, ps, view, cam, out ulong ph));
                Assert.True(r.m_Geometry.BuildTrailsAndUploadNative(r, ps, view, trailStreams, cam, out ulong th));
                Assert.NotEqual(0UL, ph);
                Assert.NotEqual(0UL, th);
                if (w == 0) { firstHandle = ph; firstTrailHandle = th; }
                else
                {
                    Assert.Equal(firstHandle, ph);
                    Assert.Equal(firstTrailHandle, th);
                }
            }

            // Native buffer path must NOT allocate any per-camera managed Mesh objects.
            var camMeshesField = typeof(ParticleSystemRenderer).GetField("m_CameraMeshes",
                System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance);
            var trailMeshesField = typeof(ParticleSystemRenderer).GetField("m_TrailMeshes",
                System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance);
            Assert.Empty((Dictionary<Camera, Mesh>)camMeshesField.GetValue(r));
            Assert.Empty((Dictionary<Camera, Mesh>)trailMeshesField.GetValue(r));

            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 10; i++)
            {
                r.m_Geometry.BuildAndUploadNative(r, ps, view, cam, out _);
                r.m_Geometry.BuildTrailsAndUploadNative(r, ps, view, trailStreams, cam, out _);
            }
            long alloc = GC.GetAllocatedBytesForCurrentThread() - before;
            Assert.Equal(0L, alloc);
        }

        [Fact]
        public void DirectStreamingCollectDrawsAndTrailsAllocateZeroBytesOnceGrown()
        {
            var (ps, r) = CreateSystem("streaming_zero_alloc", 0);
            var trails = ps.trails;
            trails.enabled = true;
            trails.mode = ParticleSystemTrailMode.PerParticle;
            trails.minVertexDistance = 0f;
            ps.Emit(256);
            for (int i = 0; i < 6; i++) ps.Simulate(0.05f, true, false, false);

            var view = PerspectiveView();
            var trailStreams = new List<ParticleSystemVertexStream>
            {
                ParticleSystemVertexStream.Position, ParticleSystemVertexStream.Color, ParticleSystemVertexStream.UV,
            };

            for (int w = 0; w < 3; w++)
            {
                Assert.True(r.m_Geometry.BuildAndWriteStreaming(r, ps, view, null, out var pm));
                Assert.NotNull(pm);
                Assert.True(r.m_Geometry.BuildTrailsAndWriteStreaming(r, ps, view, trailStreams, null, out var tm));
                Assert.NotNull(tm);
            }

            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 10; i++)
            {
                r.m_Geometry.BuildAndWriteStreaming(r, ps, view, null, out _);
                r.m_Geometry.BuildTrailsAndWriteStreaming(r, ps, view, trailStreams, null, out _);
            }
            long alloc = GC.GetAllocatedBytesForCurrentThread() - before;
            Assert.Equal(0L, alloc);
        }

        [Fact]
        public void Synthetic100kParticleNativeStagingBenchmarkIsZeroAlloc()
        {
            const int systemCount = 50;
            const int particlesPerSystem = 2000;
            var systems = new (ParticleSystem ps, ParticleSystemRenderer r)[systemCount];
            var camGo = Track(new GameObject("bench_cam"));
            camGo.transform.position = new Vector3(0f, 5f, -25f);
            var cam = camGo.AddComponent<Camera>();
            var view = PerspectiveView(camGo.transform.position, new Vector3(0.5f, 0f, 0f));

            var customStreams = new List<ParticleSystemVertexStream>
            {
                ParticleSystemVertexStream.Position,
                ParticleSystemVertexStream.Normal,
                ParticleSystemVertexStream.Color,
                ParticleSystemVertexStream.UV,
                ParticleSystemVertexStream.AgePercent,
                ParticleSystemVertexStream.StableRandomXY,
            };

            for (int s = 0; s < systemCount; s++)
            {
                var (ps, r) = CreateSystem($"sys_{s}", particlesPerSystem);
                if (s % 5 == 0)
                {
                    r.renderMode = ParticleSystemRenderMode.Stretch;
                    r.sortMode = ParticleSystemSortMode.Distance;
                }
                else if (s % 5 == 1)
                {
                    r.renderMode = ParticleSystemRenderMode.Billboard;
                    r.sortMode = ParticleSystemSortMode.Distance;
                    r.SetActiveVertexStreams(customStreams);
                }
                else if (s % 5 == 2)
                {
                    r.renderMode = ParticleSystemRenderMode.HorizontalBillboard;
                    r.sortMode = ParticleSystemSortMode.OldestInFront;
                }
                else if (s % 5 == 3)
                {
                    r.renderMode = ParticleSystemRenderMode.VerticalBillboard;
                    r.sortMode = ParticleSystemSortMode.None;
                }
                else
                {
                    r.renderMode = ParticleSystemRenderMode.Billboard;
                    r.sortMode = ParticleSystemSortMode.None;
                    var tr = ps.trails;
                    tr.enabled = true;
                    tr.mode = ParticleSystemTrailMode.Ribbon;
                    tr.ribbonCount = 1;
                }
                systems[s] = (ps, r);
            }

            var trailStreams = new List<ParticleSystemVertexStream>
            {
                ParticleSystemVertexStream.Position, ParticleSystemVertexStream.Color, ParticleSystemVertexStream.UV,
            };

            void RunOneFrameNative()
            {
                for (int s = 0; s < systemCount; s++)
                {
                    var (ps, r) = systems[s];
                    r.m_Geometry.BuildAndUploadNative(r, ps, view, cam, out _);
                    if (ps.m_Trails.enabled)
                        r.m_Geometry.BuildTrailsAndUploadNative(r, ps, view, trailStreams, cam, out _);
                }
            }

            for (int w = 0; w < 2; w++) RunOneFrameNative();
            const int iters = 8;
            long alloc0 = GC.GetAllocatedBytesForCurrentThread();
            long t0 = Stopwatch.GetTimestamp();
            for (int k = 0; k < iters; k++) RunOneFrameNative();
            long t1 = Stopwatch.GetTimestamp();
            long alloc1 = GC.GetAllocatedBytesForCurrentThread();
            double nativeMs = (t1 - t0) * 1000.0 / Stopwatch.Frequency / iters;
            long nativeAllocPerFrame = (alloc1 - alloc0) / iters;

            m_Output.WriteLine($"[100k-particle native staging: 50x2,000] native={nativeMs:F3} ms/f ({nativeAllocPerFrame} B/f)");
            Assert.Equal(0L, nativeAllocPerFrame);
        }

        [Fact]
        public void StreamingDrawAndTrailBuildersHandleStreamChangesConsistently()
        {
            var (ps, r) = CreateSystem("streaming_parity", 64);
            var tr = ps.trails;
            tr.enabled = true;
            tr.mode = ParticleSystemTrailMode.PerParticle;
            tr.lifetime = 1.0f;
            tr.minVertexDistance = 0.05f;
            ps.Clear();
            ps.Emit(48);
            for (int step = 0; step < 5; step++) ps.Simulate(0.12f, true, false, false);

            var camGo = Track(new GameObject("cam_nat"));
            var camNat = camGo.AddComponent<Camera>();
            var view = PerspectiveView();

            var streamConfigs = new[]
            {
                new List<ParticleSystemVertexStream>
                {
                    ParticleSystemVertexStream.Position,
                    ParticleSystemVertexStream.Normal,
                    ParticleSystemVertexStream.Color,
                    ParticleSystemVertexStream.UV,
                },
                new List<ParticleSystemVertexStream>
                {
                    ParticleSystemVertexStream.Position,
                    ParticleSystemVertexStream.Normal,
                    ParticleSystemVertexStream.Tangent,
                    ParticleSystemVertexStream.Color,
                    ParticleSystemVertexStream.UV,
                    ParticleSystemVertexStream.Center,
                    ParticleSystemVertexStream.SizeXYZ,
                    ParticleSystemVertexStream.AgePercent,
                },
                new List<ParticleSystemVertexStream>
                {
                    ParticleSystemVertexStream.Position,
                    ParticleSystemVertexStream.UV,
                },
            };

            var gCpu = new ParticleSystemRenderer.Geometry();
            var gStream = new ParticleSystemRenderer.Geometry();
            foreach (var streams in streamConfigs)
            {
                r.SetActiveVertexStreams(streams);
                var mCpu = Track(new Mesh());
                Assert.True(gCpu.Build(r, ps, view));
                gCpu.WriteTo(mCpu, Matrix4x4.identity);
                Assert.True(gStream.BuildAndWriteStreaming(r, ps, view, camNat, out var mStream));
                AssertStreamingMatchesMesh(mCpu, mStream);
                Assert.True(gStream.BuildAndUploadNative(r, ps, view, camNat, out _));
            }

            var trailStreamConfigs = new[]
            {
                new List<ParticleSystemVertexStream>
                {
                    ParticleSystemVertexStream.Position,
                    ParticleSystemVertexStream.Color,
                    ParticleSystemVertexStream.UV,
                },
                new List<ParticleSystemVertexStream>
                {
                    ParticleSystemVertexStream.Position,
                    ParticleSystemVertexStream.Normal,
                    ParticleSystemVertexStream.Tangent,
                    ParticleSystemVertexStream.Color,
                    ParticleSystemVertexStream.UV,
                    ParticleSystemVertexStream.NextTrailCenter,
                    ParticleSystemVertexStream.PreviousTrailCenter,
                    ParticleSystemVertexStream.PercentageAlongTrail,
                    ParticleSystemVertexStream.TrailWidth,
                },
            };

            var tgCpu = new ParticleSystemRenderer.Geometry();
            var tgStream = new ParticleSystemRenderer.Geometry();
            foreach (var tStreams in trailStreamConfigs)
            {
                var mCpu = Track(new Mesh());
                Assert.True(tgCpu.BuildTrails(ps, view, tStreams));
                tgCpu.WriteTo(mCpu, Matrix4x4.identity);
                Assert.True(tgStream.BuildTrailsAndWriteStreaming(r, ps, view, tStreams, camNat, out var mStream));
                AssertStreamingMatchesMesh(mCpu, mStream);
                Assert.True(tgStream.BuildTrailsAndUploadNative(r, ps, view, tStreams, camNat, out _));
            }
        }

        [Fact]
        public void MeshParticlesMultiSubmeshBaseVertexTexCoord1AndZeroIndexBuildConsistently()
        {
            var multi = Track(new Mesh());
            multi.m_Vertices = new[]
            {
                new Vector3(0f, 0f, 0f), new Vector3(1f, 0f, 0f), new Vector3(0f, 1f, 0f),
                new Vector3(0f, 0f, 1f), new Vector3(1f, 0f, 1f), new Vector3(0f, 1f, 1f),
            };
            multi.m_Normals = new[]
            {
                Vector3.back, Vector3.back, Vector3.back,
                Vector3.forward, Vector3.forward, Vector3.forward,
            };
            multi.m_Tangents = new[]
            {
                new Vector4(1f, 0f, 0f, 1f), new Vector4(1f, 0f, 0f, 1f), new Vector4(1f, 0f, 0f, 1f),
                new Vector4(1f, 0f, 0f, -1f), new Vector4(1f, 0f, 0f, -1f), new Vector4(1f, 0f, 0f, -1f),
            };
            multi.m_UVs[0] = new[]
            {
                new Vector4(0f, 0f, 0f, 0f), new Vector4(1f, 0f, 0f, 0f), new Vector4(0f, 1f, 0f, 0f),
                new Vector4(0.2f, 0.2f, 0f, 0f), new Vector4(0.8f, 0.2f, 0f, 0f), new Vector4(0.2f, 0.8f, 0f, 0f),
            };
            multi.m_UVDimensions[0] = 2;
            multi.m_UVs[1] = new[]
            {
                new Vector4(0.1f, 0.2f, 0.3f, 0.4f), new Vector4(0.5f, 0.6f, 0.7f, 0.8f), new Vector4(0.9f, 0.1f, 0.2f, 0.3f),
                new Vector4(0.4f, 0.5f, 0.6f, 0.7f), new Vector4(0.8f, 0.9f, 0.1f, 0.2f), new Vector4(0.3f, 0.4f, 0.5f, 0.6f),
            };
            multi.m_UVDimensions[1] = 4;
            multi.m_SubMeshes.Clear();
            multi.m_SubMeshes.Add(new Mesh.SubMesh { Topology = MeshTopology.Triangles, BaseVertex = 0, Indices = new[] { 0, 1, 2 } });
            multi.m_SubMeshes.Add(new Mesh.SubMesh { Topology = MeshTopology.Triangles, BaseVertex = 3, Indices = new[] { 0, 2, 1 } });
            multi.UpdateBounds();

            var (ps, r) = CreateSystem("mesh_multi_submesh", 24);
            r.renderMode = ParticleSystemRenderMode.Mesh;
            r.mesh = multi;
            var view = PerspectiveView();
            AssertNativeBuildAndStreamingConsistent(r, ps, view);

            // Second mesh with vertices but 0 triangle indices.
            var vertOnly = Track(new Mesh());
            vertOnly.m_Vertices = new[] { new Vector3(0f, 0f, 0f), new Vector3(1f, 0f, 0f), new Vector3(0f, 1f, 0f) };
            vertOnly.m_SubMeshes.Clear();
            vertOnly.m_SubMeshes.Add(new Mesh.SubMesh { Topology = MeshTopology.Triangles, BaseVertex = 0, Indices = Array.Empty<int>() });
            vertOnly.UpdateBounds();

            var (ps2, r2) = CreateSystem("mesh_zero_idx", 8);
            r2.renderMode = ParticleSystemRenderMode.Mesh;
            r2.mesh = vertOnly;
            AssertNativeBuildAndStreamingConsistent(r2, ps2, view);
        }

        [Fact]
        public void BakeTextureAndBakeTrailsTextureSucceedAcrossModes()
        {
            var camGo = Track(new GameObject("bake_cam"));
            camGo.transform.position = new Vector3(0f, 1f, -8f);
            var cam = camGo.AddComponent<Camera>();

            var optionsList = new[]
            {
                ParticleSystemBakeTextureOptions.PerVertex,
                ParticleSystemBakeTextureOptions.PerParticle,
                ParticleSystemBakeTextureOptions.PerVertex | ParticleSystemBakeTextureOptions.IncludeParticleIndices,
                ParticleSystemBakeTextureOptions.PerParticle | ParticleSystemBakeTextureOptions.IncludeParticleIndices,
            };

            var cube = Track(GameObject.CreatePrimitive(PrimitiveType.Cube)).GetComponent<MeshFilter>().sharedMesh;
            foreach (var mode in new[] { ParticleSystemRenderMode.Billboard, ParticleSystemRenderMode.Mesh })
            {
                var (ps, r) = CreateSystem($"bake_{mode}", 32);
                r.renderMode = mode;
                if (mode == ParticleSystemRenderMode.Mesh) r.mesh = cube;

                foreach (var opt in optionsList)
                {
                    Texture2D vNat = null, iNat = null;
                    int countNat = r.BakeTexture(ref vNat, ref iNat, cam, opt);
                    if (vNat != null) Track(vNat);
                    if (iNat != null) Track(iNat);
                    Assert.True(countNat > 0);
                    Assert.True(vNat.width > 0 && vNat.height > 0);
                    Assert.True(iNat.width > 0 && iNat.height > 0);
                }
            }

            var (tps, trRenderer) = CreateSystem("bake_trails", 0);
            var tr = tps.trails;
            tr.enabled = true;
            tr.mode = ParticleSystemTrailMode.PerParticle;
            tr.lifetime = 1.0f;
            tr.minVertexDistance = 0.05f;
            tps.Emit(24);
            for (int step = 0; step < 5; step++) tps.Simulate(0.12f, true, false, false);

            Texture2D tvNat = null, tiNat = null;
            int tcNat = trRenderer.BakeTrailsTexture(ref tvNat, ref tiNat, cam, ParticleSystemBakeTextureOptions.PerVertex);
            if (tvNat != null) Track(tvNat);
            if (tiNat != null) Track(tiNat);
            Assert.True(tcNat > 0);
            Assert.True(tvNat.width > 0 && tvNat.height > 0);
        }

        [Fact]
        public void DegenerateZeroVertexMeshWithNonEmptyIndicesProducesZeroGeometry()
        {
            var deg = Track(new Mesh());
            deg.m_Vertices = Array.Empty<Vector3>();
            deg.m_SubMeshes.Clear();
            deg.m_SubMeshes.Add(new Mesh.SubMesh { Topology = MeshTopology.Triangles, BaseVertex = 0, Indices = new[] { 0, 1, 2 } });

            var (ps, r) = CreateSystem("deg_zero_vert", 12);
            r.renderMode = ParticleSystemRenderMode.Mesh;
            r.mesh = deg;
            var view = PerspectiveView();

            var gNat = new ParticleSystemRenderer.Geometry();
            Assert.False(gNat.Build(r, ps, view));
            Assert.Equal(0, gNat.VertexCount);
            Assert.Equal(0, gNat.IndexCount);
            Assert.False(gNat.BuildAndUploadNative(r, ps, view, null, out _));
        }

        [Fact]
        public void TrySortParticlesRejectsUndersizedOrderBuffer()
        {
            var (ps, _) = CreateSystem("sort_bounds", 16);
            var view = PerspectiveView();
            var tiny = new int[4];
            bool ok = ParticleMeshNative.TrySortParticles(
                ps.m_Particles, ps.m_Count, ParticleSystemSortMode.Distance, Matrix4x4.identity, in view, tiny, out int drawn);
            Assert.False(ok);
            Assert.Equal(0, drawn);
        }

        [Fact]
        public void ReusedGeometrySwitchingFromUvToZeroUvStreamAndGrowingDoesNotThrow()
        {
            var (ps, r) = CreateSystem("uv_to_zero_uv", 12);
            var view = PerspectiveView();
            var sharedGeom = new ParticleSystemRenderer.Geometry();

            r.SetActiveVertexStreams(new List<ParticleSystemVertexStream>
            {
                ParticleSystemVertexStream.Position,
                ParticleSystemVertexStream.Normal,
                ParticleSystemVertexStream.Color,
                ParticleSystemVertexStream.UV,
            });
            Assert.True(sharedGeom.Build(r, ps, view));
            Assert.Equal(48, sharedGeom.VertexCount);

            ps.Emit(20);
            ps.Simulate(0.1f, true, false, false);
            r.SetActiveVertexStreams(new List<ParticleSystemVertexStream>
            {
                ParticleSystemVertexStream.Position,
                ParticleSystemVertexStream.Color,
            });
            Assert.True(sharedGeom.Build(r, ps, view));
            Assert.True(sharedGeom.VertexCount > 64);

            var natMesh = Track(new Mesh());
            sharedGeom.WriteTo(natMesh, Matrix4x4.identity);
            Assert.Null(natMesh.m_UVs[0]);

            // Same regression check for trails on a reused Geometry.
            var (tps, trRenderer) = CreateSystem("trail_uv_to_zero_uv", 0);
            var tr = tps.trails;
            tr.enabled = true;
            tr.mode = ParticleSystemTrailMode.PerParticle;
            tr.lifetime = 2.0f;
            tr.minVertexDistance = 0.05f;
            tps.Emit(2);
            tps.Simulate(0.12f, true, false, false);

            var sharedTrailGeom = new ParticleSystemRenderer.Geometry();
            var withUv = new List<ParticleSystemVertexStream>
            {
                ParticleSystemVertexStream.Position,
                ParticleSystemVertexStream.Color,
                ParticleSystemVertexStream.UV,
            };
            var noUv = new List<ParticleSystemVertexStream>
            {
                ParticleSystemVertexStream.Position,
                ParticleSystemVertexStream.Color,
            };
            Assert.True(sharedTrailGeom.BuildTrails(tps, view, withUv));
            int initialTrailCap = sharedTrailGeom.Positions.Length;

            tps.Emit(30);
            for (int s = 0; s < 5; s++) tps.Simulate(0.12f, true, false, false);
            Assert.True(sharedTrailGeom.BuildTrails(tps, view, noUv));
            Assert.True(sharedTrailGeom.VertexCount > initialTrailCap);

            var natTrailMesh = Track(new Mesh());
            sharedTrailGeom.WriteTo(natTrailMesh, Matrix4x4.identity);
            Assert.Null(natTrailMesh.m_UVs[0]);
            Assert.True(sharedTrailGeom.BuildTrailsAndUploadNative(trRenderer, tps, view, noUv, null, out _));
        }

        [Fact]
        public void StreamingTrailShrinkFromUInt32UpperBoundToUInt16PreservesIndicesAndFormat()
        {
            const int ribbonParticles = 34000; // maxVerts = (34000 + 1) * 2 = 68002 > 65534
            var (ps, r) = CreateSystem("trail_shrink_index_format", 0);
            var main = ps.main;
            main.maxParticles = ribbonParticles + 64;
            main.startSpeed = 0f;
            var shape = ps.shape;
            shape.enabled = false;
            var tr = ps.trails;
            tr.enabled = true;
            tr.mode = ParticleSystemTrailMode.Ribbon;
            tr.ribbonCount = 1;
            ps.Emit(ribbonParticles);
            for (int i = 0; i < ps.m_Count; i++)
                ps.m_Particles[i].m_Position = new Vector3(i * 0.1f, 0f, 0f);

            var camNat = Track(new GameObject("shrink_cam_nat")).AddComponent<Camera>();
            var view = PerspectiveView();
            var trailStreams = new List<ParticleSystemVertexStream>
            {
                ParticleSystemVertexStream.Position,
                ParticleSystemVertexStream.Color,
                ParticleSystemVertexStream.UV,
            };

            var gNat = new ParticleSystemRenderer.Geometry();
            Assert.True(gNat.BuildTrailsAndWriteStreaming(r, ps, view, trailStreams, camNat, out var mLarge));
            Assert.Equal(IndexFormat.UInt32, mLarge.indexFormat);
            Assert.True(mLarge.m_StreamVertexCount > 65534);

            for (int i = 0; i < ps.m_Count; i++)
                ps.m_Particles[i].m_Position = i < 10 ? new Vector3(i * 0.5f, 0f, 0f) : Vector3.zero;

            var gCpu = new ParticleSystemRenderer.Geometry();
            var mCpu = Track(new Mesh());
            Assert.True(gCpu.BuildTrails(ps, view, trailStreams));
            gCpu.WriteTo(mCpu, Matrix4x4.identity);

            Assert.True(gNat.BuildTrailsAndWriteStreaming(r, ps, view, trailStreams, camNat, out var mNat));
            Assert.Same(mLarge, mNat);
            Assert.True(mNat.m_StreamVertexCount > 0 && mNat.m_StreamVertexCount <= 65534);
            Assert.True(mNat.m_StreamIndexCount > 0);
            Assert.Equal(IndexFormat.UInt16, mNat.indexFormat);
            Assert.True(mNat.m_SubMeshes[0].Indices.Length >= mNat.m_StreamIndexCount);
            AssertStreamingMatchesMesh(mCpu, mNat);
        }

        [Fact]
        public void FastCacheHitInvalidatesOnSimSpaceScalingOrTransformChange()
        {
            Assert.True(RenderWorldNative.HasTransformEpoch);
            var (ps, r) = CreateSystem("fast_cache_hit_control", 5);
            var cam = Track(new GameObject("fast_cache_cam")).AddComponent<Camera>();
            var view = PerspectiveView();
            long epoch = Math.Max(1L, FrameBuilder.s_CameraRenderEpoch + 1L);
            int tv = ps.transform.SyncedVersion;
            var geom = r.m_Geometry;
            geom.CommitNativeMainBatchResult(
                r, ps, in view, cam, epoch, meshHandle: 42UL, tv, 0UL,
                ps.SimulationToWorld(), ps.EmitterScale(),
                new NativeParticleMeshResult { VertexCount = 20, IndexCount = 30, ParticleCount = 5 },
                null);

            Assert.True(geom.IsNativeMainCacheHitFast(r, ps, in view, cam, epoch));

            // Control 1: changing simulationSpace invalidates fast hit.
            var main = ps.main;
            var origSpace = main.simulationSpace;
            main.simulationSpace = origSpace == ParticleSystemSimulationSpace.Local
                ? ParticleSystemSimulationSpace.World
                : ParticleSystemSimulationSpace.Local;
            Assert.False(geom.IsNativeMainCacheHitFast(r, ps, in view, cam, epoch));

            // Re-commit at current state, then Control 2: changing scalingMode invalidates fast hit.
            geom.CommitNativeMainBatchResult(
                r, ps, in view, cam, epoch, meshHandle: 42UL, ps.transform.SyncedVersion, 0UL,
                ps.SimulationToWorld(), ps.EmitterScale(),
                new NativeParticleMeshResult { VertexCount = 20, IndexCount = 30, ParticleCount = 5 },
                null);
            Assert.True(geom.IsNativeMainCacheHitFast(r, ps, in view, cam, epoch));
            var origScale = main.scalingMode;
            main.scalingMode = origScale == ParticleSystemScalingMode.Hierarchy
                ? ParticleSystemScalingMode.Shape
                : ParticleSystemScalingMode.Hierarchy;
            Assert.False(geom.IsNativeMainCacheHitFast(r, ps, in view, cam, epoch));

            // Re-commit at current state, then Control 3: moving transform bumps TransformEpoch and invalidates fast hit.
            geom.CommitNativeMainBatchResult(
                r, ps, in view, cam, epoch, meshHandle: 42UL, ps.transform.SyncedVersion, 0UL,
                ps.SimulationToWorld(), ps.EmitterScale(),
                new NativeParticleMeshResult { VertexCount = 20, IndexCount = 30, ParticleCount = 5 },
                null);
            Assert.True(geom.IsNativeMainCacheHitFast(r, ps, in view, cam, epoch));
            ps.transform.position = new Vector3(1f, 2f, 3f);
            Assert.False(geom.IsNativeMainCacheHitFast(r, ps, in view, cam, epoch));

            // Control 4: moving a parent transform also invalidates fast hit.
            var parentGo = Track(new GameObject("fast_cache_parent"));
            ps.transform.SetParent(parentGo.transform, false);
            geom.CommitNativeMainBatchResult(
                r, ps, in view, cam, epoch, meshHandle: 42UL, ps.transform.SyncedVersion, 0UL,
                ps.SimulationToWorld(), ps.EmitterScale(),
                new NativeParticleMeshResult { VertexCount = 20, IndexCount = 30, ParticleCount = 5 },
                null);
            Assert.True(geom.IsNativeMainCacheHitFast(r, ps, in view, cam, epoch));
            parentGo.transform.position = new Vector3(4f, 5f, 6f);
            Assert.False(geom.IsNativeMainCacheHitFast(r, ps, in view, cam, epoch));
        }
    }
}

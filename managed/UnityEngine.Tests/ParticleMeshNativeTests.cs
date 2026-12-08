using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using UnityEngine.Rendering;
using Xunit;
using Xunit.Abstractions;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Differential parity, edge-case, release-control, zero-allocation, and synthetic 100k-particle
    /// benchmark tests for the native Rust particle mesh, sort, and trail builders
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
            ParticleNative.ForceManagedMeshFallback = false;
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

        static void AssertMeshesMatch(Mesh expected, Mesh actual, float tol = 1e-4f)
        {
            Assert.Equal(expected.vertexCount, actual.vertexCount);
            Assert.Equal(expected.indexFormat, actual.indexFormat);
            Assert.Equal(expected.GetIndices(0), actual.GetIndices(0));
            var ev = expected.m_Vertices;
            var av = actual.m_Vertices;
            int n = expected.vertexCount;
            for (int i = 0; i < n; i++)
                AssertVec3Near(ev[i], av[i], tol, $"pos[{i}]");

            Assert.Equal(expected.m_Normals != null, actual.m_Normals != null);
            if (expected.m_Normals != null)
                for (int i = 0; i < n; i++)
                    AssertVec3Near(expected.m_Normals[i], actual.m_Normals[i], tol, $"nrm[{i}]");

            Assert.Equal(expected.m_Tangents != null, actual.m_Tangents != null);
            if (expected.m_Tangents != null)
                for (int i = 0; i < n; i++)
                    AssertVec4Near(expected.m_Tangents[i], actual.m_Tangents[i], tol, $"tan[{i}]");

            Assert.Equal(expected.m_Colors != null, actual.m_Colors != null);
            if (expected.m_Colors != null)
                for (int i = 0; i < n; i++)
                {
                    var ec = expected.m_Colors[i];
                    var ac = actual.m_Colors[i];
                    Assert.True(
                        Math.Abs(ec.r - ac.r) <= 1 && Math.Abs(ec.g - ac.g) <= 1 &&
                        Math.Abs(ec.b - ac.b) <= 1 && Math.Abs(ec.a - ac.a) <= 1,
                        $"col[{i}]: expected {ec}, actual {ac}");
                }

            for (int ch = 0; ch < 8; ch++)
            {
                Assert.Equal(expected.m_UVDimensions[ch], actual.m_UVDimensions[ch]);
                Assert.Equal(expected.m_UVs[ch] != null, actual.m_UVs[ch] != null);
                if (expected.m_UVs[ch] != null)
                    for (int i = 0; i < n; i++)
                        AssertVec4Near(expected.m_UVs[ch][i], actual.m_UVs[ch][i], tol, $"uv{ch}[{i}]");
            }
        }

        void AssertNativeMatchesManaged(ParticleSystemRenderer r, ParticleSystem ps, ParticleSystemRenderer.View view, bool streaming = false, float tol = 1e-4f)
        {
            var mRef = Track(new Mesh());
            var mNat = Track(new Mesh());
            var gRef = new ParticleSystemRenderer.Geometry();
            var gNat = new ParticleSystemRenderer.Geometry();

            ParticleNative.ForceManagedMeshFallback = true;
            bool builtRef = gRef.Build(r, ps, view);
            if (builtRef) gRef.WriteTo(mRef, Matrix4x4.identity, streaming: streaming);

            ParticleNative.ForceManagedMeshFallback = false;
            bool builtNat = gNat.Build(r, ps, view);
            if (builtNat) gNat.WriteTo(mNat, Matrix4x4.identity, streaming: streaming);

            Assert.Equal(builtRef, builtNat);
            if (!builtRef) return;
            Assert.Equal(gRef.VertexCount, gNat.VertexCount);
            Assert.Equal(gRef.IndexCount, gNat.IndexCount);
            AssertVec3Near(gRef.Center, gNat.Center, tol, "Center");
            if (!streaming)
                AssertMeshesMatch(mRef, mNat, tol);
            else
            {
                Assert.Equal(mRef.m_StreamVertexCount, mNat.m_StreamVertexCount);
                Assert.Equal(mRef.m_StreamIndexCount, mNat.m_StreamIndexCount);
                for (int i = 0; i < gRef.VertexCount; i++)
                    AssertVec3Near(mRef.m_Vertices[i], mNat.m_Vertices[i], tol, $"stream pos[{i}]");
            }
        }

        [Fact]
        public void NativeParticleMeshApiIsLoadedAndSizesMatchRust()
        {
            Assert.True(ParticleNative.HasNative, "libunbound_world ParticleApi should be loaded");
            Assert.True(ParticleMeshNative.HasNative, "libunbound_world ParticleMeshApi should be loaded");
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
        public void QuadRenderModesAndAlignmentsMatchManagedOnMeasuredAndUnmeasuredReleases(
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
                AssertNativeMatchesManaged(r, ps, viewP);
                AssertNativeMatchesManaged(r, ps, viewO);
            }
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                AssertNativeMatchesManaged(r, ps, viewP);
                AssertNativeMatchesManaged(r, ps, viewO);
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
        public void AllSortModesMatchManaged(ParticleSystemSortMode sortMode)
        {
            var (ps, r) = CreateSystem($"sort_{sortMode}", 64);
            r.sortMode = sortMode;
            AssertNativeMatchesManaged(r, ps, PerspectiveView());
            AssertNativeMatchesManaged(r, ps, OrthoView());
        }

        [Fact]
        public void MeshParticlesSingleMultiAndSingularScaleMatchManaged()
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
                    AssertNativeMatchesManaged(r, ps, PerspectiveView());
                using (TestRelease.Pin(TestRelease.Unmeasured))
                    AssertNativeMatchesManaged(r, ps, PerspectiveView());
            }

            // Multi-mesh distribution + singular collapsed scale (exercises Jacobi SVD normal transform).
            r.SetMeshes(new[] { cube, sphere });
            ps.transform.localScale = new Vector3(2f, 0f, 1.5f);
            r.alignment = ParticleSystemRenderSpace.Local;
            using (TestRelease.Pin(TestRelease.Measured))
                AssertNativeMatchesManaged(r, ps, PerspectiveView());
        }

        [Fact]
        public void AllCustomVertexStreamsAndTextureSheetModesMatchManaged()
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

            // Group 1: UV, UV2, AnimBlend, AnimFrame, Center, VertexID, SizeXYZ, Rotation3D, Velocity, Speed, AgePercent, InvStartLifetime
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
            AssertNativeMatchesManaged(r, ps, PerspectiveView(), tol: 5e-4f);

            // Group 2: StableRandomXYZW, VaryingRandomXYZW, Custom1XYZ, Custom2XYZW, NoiseSumXYZ, NoiseImpulseXYZ, MeshIndex, ParticleIndex, ColorPackedAsTwoFloats, MeshAxisOfRotation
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
            AssertNativeMatchesManaged(r, ps, PerspectiveView(), tol: 5e-4f);

            // Unsupported stream must still throw NotSupportedException via managed fallback.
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
        public void TrailAndRibbonGeometryMatchesManagedOnMeasuredAndUnmeasuredReleases(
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
                    var mRef = Track(new Mesh());
                    var mNat = Track(new Mesh());
                    var gRef = new ParticleSystemRenderer.Geometry();
                    var gNat = new ParticleSystemRenderer.Geometry();
                    var view = PerspectiveView();

                    ParticleNative.ForceManagedMeshFallback = true;
                    bool bRef = gRef.BuildTrails(ps, view, customStreams);
                    if (bRef) gRef.WriteTo(mRef, Matrix4x4.identity);

                    ParticleNative.ForceManagedMeshFallback = false;
                    bool bNat = gNat.BuildTrails(ps, view, customStreams);
                    if (bNat) gNat.WriteTo(mNat, Matrix4x4.identity);

                    Assert.Equal(bRef, bNat);
                    Assert.True(bRef);
                    AssertMeshesMatch(mRef, mNat, tol: 5e-4f);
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
            var emptyRef = Track(new Mesh());
            var emptyNat = Track(new Mesh());
            ParticleNative.ForceManagedMeshFallback = true;
            r.BakeMesh(emptyRef, cam, ParticleSystemBakeMeshOptions.Default);
            ParticleNative.ForceManagedMeshFallback = false;
            r.BakeMesh(emptyNat, cam, ParticleSystemBakeMeshOptions.Default);
            Assert.Equal(0, emptyRef.vertexCount);
            Assert.Equal(0, emptyNat.vertexCount);

            // Rest freeform particle (0 velocity -> NaN vertices in bake -> empty mesh!) + 0-size particle
            var ep = new ParticleSystem.EmitParams { position = Vector3.zero, velocity = Vector3.zero, startSize = 0f, startLifetime = 5f };
            ps.Emit(ep, 1);
            var restRef = Track(new Mesh());
            var restNat = Track(new Mesh());
            ParticleNative.ForceManagedMeshFallback = true;
            r.BakeMesh(restRef, cam, ParticleSystemBakeMeshOptions.Default);
            ParticleNative.ForceManagedMeshFallback = false;
            r.BakeMesh(restNat, cam, ParticleSystemBakeMeshOptions.Default);
            Assert.Equal(restRef.vertexCount, restNat.vertexCount);
            Assert.Equal(0, restNat.vertexCount);

            // In draw mode (not baking), rest freeform particle collapses cleanly onto particle position (finite!).
            AssertNativeMatchesManaged(r, ps, PerspectiveView());
        }

        [Fact]
        public void ParallelQuadAndMeshPathsMatchManaged()
        {
            // 1,600 particles (> PARALLEL_QUAD_THRESHOLD = 1024)
            var (psQ, rQ) = CreateSystem("parallel_quads", 1600);
            rQ.sortMode = ParticleSystemSortMode.Distance;
            rQ.renderMode = ParticleSystemRenderMode.Billboard;
            AssertNativeMatchesManaged(rQ, psQ, PerspectiveView(), tol: 2e-4f);

            // 200 cube mesh particles = 200 * 24 = 4,800 verts (> PARALLEL_MESH_VERTEX_THRESHOLD = 4096)
            var cubeGo = Track(GameObject.CreatePrimitive(PrimitiveType.Cube));
            var (psM, rM) = CreateSystem("parallel_meshes", 200);
            rM.renderMode = ParticleSystemRenderMode.Mesh;
            rM.SetMeshes(new[] { cubeGo.GetComponent<MeshFilter>().sharedMesh });
            rM.sortMode = ParticleSystemSortMode.Depth;
            AssertNativeMatchesManaged(rM, psM, PerspectiveView(), tol: 2e-4f);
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

            // Warm up both particle streaming mesh AND trail streaming mesh with camera == null (tests fallback mesh reuse!).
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
        public void Synthetic100kParticleBenchmarkNativeVsManagedAndZeroAlloc()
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

            void RunOneFrame()
            {
                for (int s = 0; s < systemCount; s++)
                {
                    var (ps, r) = systems[s];
                    r.m_Geometry.BuildAndWriteStreaming(r, ps, view, cam, out _);
                    if (ps.m_Trails.enabled)
                        r.m_Geometry.BuildTrailsAndWriteStreaming(r, ps, view, trailStreams, cam, out _);
                }
            }

            // Warmup & measure Managed baseline
            ParticleNative.ForceManagedMeshFallback = true;
            for (int w = 0; w < 2; w++) RunOneFrame();
            const int iters = 8;
            long allocM0 = GC.GetAllocatedBytesForCurrentThread();
            long tM0 = Stopwatch.GetTimestamp();
            for (int k = 0; k < iters; k++) RunOneFrame();
            long tM1 = Stopwatch.GetTimestamp();
            long allocM1 = GC.GetAllocatedBytesForCurrentThread();
            double managedMs = (tM1 - tM0) * 1000.0 / Stopwatch.Frequency / iters;
            long managedAllocPerFrame = (allocM1 - allocM0) / iters;

            // Warmup & measure Native Rust
            ParticleNative.ForceManagedMeshFallback = false;
            for (int w = 0; w < 2; w++) RunOneFrame();
            long allocN0 = GC.GetAllocatedBytesForCurrentThread();
            long tN0 = Stopwatch.GetTimestamp();
            for (int k = 0; k < iters; k++) RunOneFrame();
            long tN1 = Stopwatch.GetTimestamp();
            long allocN1 = GC.GetAllocatedBytesForCurrentThread();
            double nativeMs = (tN1 - tN0) * 1000.0 / Stopwatch.Frequency / iters;
            long nativeAllocPerFrame = (allocN1 - allocN0) / iters;

            double speedup = managedMs / Math.Max(nativeMs, 1e-6);
            m_Output.WriteLine($"[O041 100k-particle synthetic: 50x2,000] managed={managedMs:F3} ms/f ({managedAllocPerFrame} B/f), native={nativeMs:F3} ms/f ({nativeAllocPerFrame} B/f), speedup={speedup:F2}x");
            Assert.Equal(0L, nativeAllocPerFrame);
            Assert.True(nativeMs < managedMs, $"Expected native ({nativeMs:F3}ms) faster than managed ({managedMs:F3}ms)");
        }
    }
}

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
            // 1,600 particles (> PARALLEL_QUAD_THRESHOLD = 512)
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

        static void AssertStreamingMeshesMatch(Mesh expected, Mesh actual, float tol = 1e-4f)
        {
            Assert.Equal(expected.m_StreamVertexCount, actual.m_StreamVertexCount);
            Assert.Equal(expected.m_StreamIndexCount, actual.m_StreamIndexCount);
            Assert.Equal(expected.indexFormat, actual.indexFormat);
            int vCount = expected.m_StreamVertexCount;
            int iCount = expected.m_StreamIndexCount;
            for (int i = 0; i < vCount; i++)
                AssertVec3Near(expected.m_Vertices[i], actual.m_Vertices[i], tol, $"stream pos[{i}]");

            Assert.Equal(expected.m_Normals != null, actual.m_Normals != null);
            if (expected.m_Normals != null)
                for (int i = 0; i < vCount; i++)
                    AssertVec3Near(expected.m_Normals[i], actual.m_Normals[i], tol, $"stream nrm[{i}]");

            Assert.Equal(expected.m_Tangents != null, actual.m_Tangents != null);
            if (expected.m_Tangents != null)
                for (int i = 0; i < vCount; i++)
                    AssertVec4Near(expected.m_Tangents[i], actual.m_Tangents[i], tol, $"stream tan[{i}]");

            Assert.Equal(expected.m_Colors != null, actual.m_Colors != null);
            if (expected.m_Colors != null)
                for (int i = 0; i < vCount; i++)
                {
                    var ec = expected.m_Colors[i];
                    var ac = actual.m_Colors[i];
                    Assert.True(
                        Math.Abs(ec.r - ac.r) <= 1 && Math.Abs(ec.g - ac.g) <= 1 &&
                        Math.Abs(ec.b - ac.b) <= 1 && Math.Abs(ec.a - ac.a) <= 1,
                        $"stream col[{i}]: expected {ec}, actual {ac}");
                }

            for (int ch = 0; ch < 8; ch++)
            {
                Assert.Equal(expected.m_UVDimensions[ch], actual.m_UVDimensions[ch]);
                Assert.Equal(expected.m_UVs[ch] != null, actual.m_UVs[ch] != null);
                if (expected.m_UVs[ch] != null)
                    for (int i = 0; i < vCount; i++)
                        AssertVec4Near(expected.m_UVs[ch][i], actual.m_UVs[ch][i], tol, $"stream uv{ch}[{i}]");
            }

            Assert.Single(expected.m_SubMeshes);
            Assert.Single(actual.m_SubMeshes);
            var eIdx = expected.m_SubMeshes[0].Indices;
            var aIdx = actual.m_SubMeshes[0].Indices;
            for (int i = 0; i < iCount; i++)
                Assert.Equal(eIdx[i], aIdx[i]);
        }

        [Fact]
        public void StreamingDrawAndTrailBuildersMatchManagedAcrossStreamChanges()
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

            var camGoRef = Track(new GameObject("cam_ref"));
            var camRef = camGoRef.AddComponent<Camera>();
            var camGoNat = Track(new GameObject("cam_nat"));
            var camNat = camGoNat.AddComponent<Camera>();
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

            var gRef = new ParticleSystemRenderer.Geometry();
            var gNat = new ParticleSystemRenderer.Geometry();
            foreach (var streams in streamConfigs)
            {
                r.SetActiveVertexStreams(streams);

                ParticleNative.ForceManagedMeshFallback = true;
                bool okRef = gRef.BuildAndWriteStreaming(r, ps, view, camRef, out var mRef);

                ParticleNative.ForceManagedMeshFallback = false;
                bool okNat = gNat.BuildAndWriteStreaming(r, ps, view, camNat, out var mNat);

                Assert.Equal(okRef, okNat);
                Assert.True(okNat);
                AssertStreamingMeshesMatch(mRef, mNat);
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

            var tgRef = new ParticleSystemRenderer.Geometry();
            var tgNat = new ParticleSystemRenderer.Geometry();
            foreach (var tStreams in trailStreamConfigs)
            {
                ParticleNative.ForceManagedMeshFallback = true;
                bool okRef = tgRef.BuildTrailsAndWriteStreaming(r, ps, view, tStreams, camRef, out var mRef);

                ParticleNative.ForceManagedMeshFallback = false;
                bool okNat = tgNat.BuildTrailsAndWriteStreaming(r, ps, view, tStreams, camNat, out var mNat);

                Assert.Equal(okRef, okNat);
                Assert.True(okNat);
                AssertStreamingMeshesMatch(mRef, mNat);
            }
        }

        [Fact]
        public void MeshParticlesMultiSubmeshBaseVertexTexCoord1AndZeroIndexStreamingMatchManaged()
        {
            // Multi-submesh source mesh with non-zero BaseVertex, tangents, and TexCoord1 (uv2).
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
            AssertNativeMatchesManaged(r, ps, view);

            // Also verify streaming parity with a second mesh that has vertices but 0 triangle indices
            // on a brand-new streaming mesh (sub.Indices is Array.Empty<int>()).
            var vertOnly = Track(new Mesh());
            vertOnly.m_Vertices = new[] { new Vector3(0f, 0f, 0f), new Vector3(1f, 0f, 0f), new Vector3(0f, 1f, 0f) };
            vertOnly.m_SubMeshes.Clear();
            vertOnly.m_SubMeshes.Add(new Mesh.SubMesh { Topology = MeshTopology.Triangles, BaseVertex = 0, Indices = Array.Empty<int>() });
            vertOnly.UpdateBounds();

            var (ps2, r2) = CreateSystem("mesh_zero_idx", 8);
            r2.renderMode = ParticleSystemRenderMode.Mesh;
            r2.mesh = vertOnly;
            var camRef = Track(new GameObject("c_ref")).AddComponent<Camera>();
            var camNat = Track(new GameObject("c_nat")).AddComponent<Camera>();
            var gRef = new ParticleSystemRenderer.Geometry();
            var gNat = new ParticleSystemRenderer.Geometry();

            ParticleNative.ForceManagedMeshFallback = true;
            bool okRef = gRef.BuildAndWriteStreaming(r2, ps2, view, camRef, out var mRef);

            ParticleNative.ForceManagedMeshFallback = false;
            bool okNat = gNat.BuildAndWriteStreaming(r2, ps2, view, camNat, out var mNat);

            Assert.True(okRef);
            Assert.True(okNat);
            AssertStreamingMeshesMatch(mRef, mNat);
        }

        static void AssertBakeFloatNear(float a, float b, string label)
        {
            if (float.IsNaN(a) || float.IsNaN(b))
            {
                // Packed Color32 texels (e.g. alpha = 255) have all-1s exponent bits and appear as NaN floats.
                int ba = BitConverter.SingleToInt32Bits(a);
                int bb = BitConverter.SingleToInt32Bits(b);
                for (int shift = 0; shift < 32; shift += 8)
                {
                    int ca = (ba >> shift) & 0xFF;
                    int cb = (bb >> shift) & 0xFF;
                    Assert.True(Math.Abs(ca - cb) <= 1, $"{label}: packed bytes 0x{ba:X8} vs 0x{bb:X8}");
                }
                return;
            }
            Assert.True(MathF.Abs(a - b) <= 1e-3f, $"{label}: ref={a} nat={b}");
        }

        [Fact]
        public void BakeTextureAndBakeTrailsTextureMatchManaged()
        {
            var camGo = Track(new GameObject("bake_cam"));
            camGo.transform.position = new Vector3(0f, 1f, -8f);
            var cam = camGo.AddComponent<Camera>();

            // Billboard & Mesh BakeTexture across PerVertex, PerParticle, and IncludeParticleIndices.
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
                    Texture2D vRef = null, iRef = null, vNat = null, iNat = null;
                    ParticleNative.ForceManagedMeshFallback = true;
                    int countRef = r.BakeTexture(ref vRef, ref iRef, cam, opt);

                    ParticleNative.ForceManagedMeshFallback = false;
                    int countNat = r.BakeTexture(ref vNat, ref iNat, cam, opt);

                    if (vRef != null) Track(vRef);
                    if (iRef != null) Track(iRef);
                    if (vNat != null) Track(vNat);
                    if (iNat != null) Track(iNat);

                    Assert.Equal(countRef, countNat);
                    Assert.True(countNat > 0);
                    Assert.Equal(vRef.width, vNat.width);
                    Assert.Equal(vRef.height, vNat.height);
                    Assert.Equal(iRef.width, iNat.width);
                    Assert.Equal(iRef.height, iNat.height);

                    var vRefData = vRef.GetPixelData<float>(0);
                    var vNatData = vNat.GetPixelData<float>(0);
                    Assert.Equal(vRefData.Length, vNatData.Length);
                    for (int k = 0; k < vRefData.Length; k++)
                        AssertBakeFloatNear(vRefData[k], vNatData[k], $"{mode}/{opt} vert[{k}]");

                    var iRefData = iRef.GetPixelData<float>(0);
                    var iNatData = iNat.GetPixelData<float>(0);
                    Assert.Equal(iRefData.Length, iNatData.Length);
                    for (int k = 0; k < iRefData.Length; k++)
                        Assert.Equal(iRefData[k], iNatData[k]);
                }
            }

            // BakeTrailsTexture parity.
            var (tps, trRenderer) = CreateSystem("bake_trails", 0);
            var tr = tps.trails;
            tr.enabled = true;
            tr.mode = ParticleSystemTrailMode.PerParticle;
            tr.lifetime = 1.0f;
            tr.minVertexDistance = 0.05f;
            tps.Emit(24);
            for (int step = 0; step < 5; step++) tps.Simulate(0.12f, true, false, false);

            Texture2D tvRef = null, tiRef = null, tvNat = null, tiNat = null;
            ParticleNative.ForceManagedMeshFallback = true;
            int tcRef = trRenderer.BakeTrailsTexture(ref tvRef, ref tiRef, cam, ParticleSystemBakeTextureOptions.PerVertex);

            ParticleNative.ForceManagedMeshFallback = false;
            int tcNat = trRenderer.BakeTrailsTexture(ref tvNat, ref tiNat, cam, ParticleSystemBakeTextureOptions.PerVertex);

            if (tvRef != null) Track(tvRef);
            if (tiRef != null) Track(tiRef);
            if (tvNat != null) Track(tvNat);
            if (tiNat != null) Track(tiNat);

            Assert.Equal(tcRef, tcNat);
            Assert.True(tcNat > 0);
            Assert.Equal(tvRef.width, tvNat.width);
            Assert.Equal(tvRef.height, tvNat.height);
            var tvRefData = tvRef.GetPixelData<float>(0);
            var tvNatData = tvNat.GetPixelData<float>(0);
            for (int k = 0; k < tvRefData.Length; k++)
                AssertBakeFloatNear(tvRefData[k], tvNatData[k], $"trail vert[{k}]");
            var tiRefData = tiRef.GetPixelData<float>(0);
            var tiNatData = tiNat.GetPixelData<float>(0);
            for (int k = 0; k < tiRefData.Length; k++)
                Assert.Equal(tiRefData[k], tiNatData[k]);
        }

        [Fact]
        public void NativeBuildFollowedByManagedFallbackOnSameGeometryPreservesUvsAndBakeMetadata()
        {
            // Regression test for UV0 buffer aliasing (m_PackedUvs[0] vs Uvs) and
            // bake metadata resize lockstep (billboard bake -> managed mesh bake on same Geometry).
            var (ps, r) = CreateSystem("same_geom_fallback", 32);
            var view = PerspectiveView();
            var sharedGeom = new ParticleSystemRenderer.Geometry();

            // 1. Run native fast-UV build, then managed fallback build on the exact same Geometry instance.
            ParticleNative.ForceManagedMeshFallback = false;
            Assert.True(sharedGeom.Build(r, ps, view));

            var refMesh = Track(new Mesh());
            var freshGeom = new ParticleSystemRenderer.Geometry();
            ParticleNative.ForceManagedMeshFallback = true;
            Assert.True(freshGeom.Build(r, ps, view));
            freshGeom.WriteTo(refMesh, Matrix4x4.identity);

            var fallbackMesh = Track(new Mesh());
            Assert.True(sharedGeom.Build(r, ps, view));
            sharedGeom.WriteTo(fallbackMesh, Matrix4x4.identity);
            AssertMeshesMatch(refMesh, fallbackMesh);

            // 2. Run native billboard bake (>16 particles) then managed mesh bake on the exact same Geometry.
            sharedGeom.Baking = true;
            ParticleNative.ForceManagedMeshFallback = false;
            Assert.True(sharedGeom.Build(r, ps, view));

            var cube = Track(GameObject.CreatePrimitive(PrimitiveType.Cube)).GetComponent<MeshFilter>().sharedMesh;
            r.renderMode = ParticleSystemRenderMode.Mesh;
            r.mesh = cube;
            ParticleNative.ForceManagedMeshFallback = true;
            Assert.True(sharedGeom.Build(r, ps, view));
            sharedGeom.Baking = false;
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

            var gRef = new ParticleSystemRenderer.Geometry();
            var gNat = new ParticleSystemRenderer.Geometry();

            ParticleNative.ForceManagedMeshFallback = true;
            bool okRef = gRef.Build(r, ps, view);

            ParticleNative.ForceManagedMeshFallback = false;
            bool okNat = gNat.Build(r, ps, view);

            Assert.False(okRef);
            Assert.False(okNat);
            Assert.Equal(0, gNat.VertexCount);
            Assert.Equal(0, gNat.IndexCount);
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
            // Regression test: a UV-bearing build (<= 64 verts) followed by a 0-UV stream build
            // (> 64 verts) on the exact same non-streaming Geometry must not copy from a smaller
            // m_PackedUvs[0] array into Uvs.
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
            ParticleNative.ForceManagedMeshFallback = false;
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

            var refGeom = new ParticleSystemRenderer.Geometry();
            var refMesh = Track(new Mesh());
            ParticleNative.ForceManagedMeshFallback = true;
            Assert.True(refGeom.Build(r, ps, view));
            refGeom.WriteTo(refMesh, Matrix4x4.identity);
            AssertMeshesMatch(refMesh, natMesh);

            // Same regression check for trails on a reused Geometry.
            var (tps, _) = CreateSystem("trail_uv_to_zero_uv", 0);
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
            ParticleNative.ForceManagedMeshFallback = false;
            Assert.True(sharedTrailGeom.BuildTrails(tps, view, withUv));
            int initialTrailCap = sharedTrailGeom.Positions.Length;

            tps.Emit(30);
            for (int s = 0; s < 5; s++) tps.Simulate(0.12f, true, false, false);
            Assert.True(sharedTrailGeom.BuildTrails(tps, view, noUv));
            Assert.True(sharedTrailGeom.VertexCount > initialTrailCap);

            var natTrailMesh = Track(new Mesh());
            sharedTrailGeom.WriteTo(natTrailMesh, Matrix4x4.identity);
            Assert.Null(natTrailMesh.m_UVs[0]);

            var refTrailGeom = new ParticleSystemRenderer.Geometry();
            var refTrailMesh = Track(new Mesh());
            ParticleNative.ForceManagedMeshFallback = true;
            Assert.True(refTrailGeom.BuildTrails(tps, view, noUv));
            refTrailGeom.WriteTo(refTrailMesh, Matrix4x4.identity);
            AssertMeshesMatch(refTrailMesh, natTrailMesh);
        }

        [Fact]
        public void StreamingTrailShrinkFromUInt32UpperBoundToUInt16PreservesIndicesAndFormat()
        {
            // Regression test: when trail upper-bound maxVerts > 65534 shrinks via ribbon
            // point deduplication to actual VertexCount <= 65534, syncing indexFormat to UInt16
            // (including when the streaming mesh previously held UInt32) must preserve the
            // populated index buffer and match managed WriteTo.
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
            // First build with all 34,000 ribbon particles distinct so the streaming trail mesh
            // naturally transitions to UInt32 (> 65534 vertices).
            for (int i = 0; i < ps.m_Count; i++)
                ps.m_Particles[i].m_Position = new Vector3(i * 0.1f, 0f, 0f);

            var camRef = Track(new GameObject("shrink_cam_ref")).AddComponent<Camera>();
            var camNat = Track(new GameObject("shrink_cam_nat")).AddComponent<Camera>();
            var view = PerspectiveView();
            var trailStreams = new List<ParticleSystemVertexStream>
            {
                ParticleSystemVertexStream.Position,
                ParticleSystemVertexStream.Color,
                ParticleSystemVertexStream.UV,
            };

            var gRef = new ParticleSystemRenderer.Geometry();
            var gNat = new ParticleSystemRenderer.Geometry();

            ParticleNative.ForceManagedMeshFallback = false;
            Assert.True(gNat.BuildTrailsAndWriteStreaming(r, ps, view, trailStreams, camNat, out var mLarge));
            Assert.Equal(IndexFormat.UInt32, mLarge.indexFormat);
            Assert.True(mLarge.m_StreamVertexCount > 65534);

            // Now collapse most particles to the origin so maxVerts stays > 65534 while ribbon
            // deduplication shrinks actual vertices far below 65534, exercising UInt32 -> UInt16.
            for (int i = 0; i < ps.m_Count; i++)
                ps.m_Particles[i].m_Position = i < 10 ? new Vector3(i * 0.5f, 0f, 0f) : Vector3.zero;

            ParticleNative.ForceManagedMeshFallback = true;
            Assert.True(gRef.BuildTrailsAndWriteStreaming(r, ps, view, trailStreams, camRef, out var mRef));

            ParticleNative.ForceManagedMeshFallback = false;
            Assert.True(gNat.BuildTrailsAndWriteStreaming(r, ps, view, trailStreams, camNat, out var mNat));

            Assert.Same(mLarge, mNat);
            Assert.True(mNat.m_StreamVertexCount > 0 && mNat.m_StreamVertexCount <= 65534);
            Assert.True(mNat.m_StreamIndexCount > 0);
            Assert.Equal(IndexFormat.UInt16, mNat.indexFormat);
            Assert.True(mNat.m_SubMeshes[0].Indices.Length >= mNat.m_StreamIndexCount);
            AssertStreamingMeshesMatch(mRef, mNat);
        }
    }
}

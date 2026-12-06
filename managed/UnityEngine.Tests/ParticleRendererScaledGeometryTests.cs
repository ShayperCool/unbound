using System;
using Unbound.Runtime;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Particle geometry of stretched (freeform and plain) and mesh particles, as BakeMesh and
    /// BakeTexture return it. The 6000.0 Scripting API documents neither the normals and tangents
    /// of particle geometry nor how the emitter's scale combines with a particle's rotation; these
    /// are measurements of 6000.0.71f1 (tests/projects/particlerender freenorm/*, meshscale/*,
    /// meshindex/*).
    /// </summary>
    public class ParticleRendererScaledGeometryTests
    {
        static ParticleSystem Make(Action<ParticleSystem> configure = null)
        {
            var go = new GameObject("geometry");
            go.SetActive(false);
            var ps = go.AddComponent<ParticleSystem>();
            ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            var main = ps.main;
            main.playOnAwake = false;
            main.startSpeed = 0f;
            main.gravityModifier = 0f;
            var emission = ps.emission;
            emission.enabled = false;
            var shape = ps.shape;
            shape.enabled = false;
            configure?.Invoke(ps);
            go.SetActive(true);
            return ps;
        }

        /// <summary>A camera at (0, 0, -10) looking down +Z.</summary>
        static ParticleSystemRenderer.View View() =>
            ParticleSystemRenderer.View.FromMatrix(Matrix4x4.TRS(new Vector3(0f, 0f, 10f), Quaternion.identity, new Vector3(1f, 1f, -1f)),
                new Vector3(0f, 0f, -10f), false, null);

        static void Emit(ParticleSystem ps, Vector3 position, Vector3 velocity, float size, float rotation = 0f) =>
            ps.Emit(new ParticleSystem.EmitParams { position = position, velocity = velocity, startSize = size, rotation = rotation, startLifetime = 5f }, 1);

        static void AssertNear(Vector3 expected, Vector3 actual, float tolerance = 1e-4f)
        {
            Assert.InRange((expected - actual).magnitude, 0f, tolerance);
        }

        [Theory]
        [InlineData(1f, 0f)]
        [InlineData(2f, 0f)]
        [InlineData(3f, 30f)]
        public void FreeformNormalsAndTangentsComeFromTheFirstTwoCorners(float lengthScale, float rotation)
        {
            var ps = Make();
            try
            {
                var renderer = ps.GetComponent<ParticleSystemRenderer>();
                renderer.renderMode = ParticleSystemRenderMode.Stretch;
                renderer.freeformStretching = true;
                renderer.lengthScale = lengthScale;
                renderer.velocityScale = 0f;
                Emit(ps, new Vector3(0.3f, -0.2f, 0f), new Vector3(2f, 0f, 0f), 0.4f, rotation);
                var geometry = new ParticleSystemRenderer.Geometry();
                Assert.True(geometry.Build(renderer, ps, View()));
                var p = new Vector3(0.3f, -0.2f, 0f);
                var c0 = geometry.Positions[0] - p; var c1 = geometry.Positions[1] - p;
                var normal = Vector3.Cross(c0.normalized, c1.normalized);
                for (int v = 0; v < 4; v++)
                {
                    AssertNear(normal, geometry.Normals[v]);
                    var t = geometry.Tangents[v];
                    AssertNear((c1 - c0).normalized, new Vector3(t.x, t.y, t.z));
                    Assert.Equal(-1f, t.w);
                }
                // Facing the camera; a stretched quad's normal is shorter than one (2k / (1 + k²)
                // for a square stretched k times along its side).
                Assert.True(normal.z < 0f);
                if (rotation == 0f) Assert.Equal(2f * lengthScale / (1f + lengthScale * lengthScale), normal.magnitude, 3);
            }
            finally { Object.DestroyImmediate(ps.gameObject); }
        }

        [Fact]
        public void FreeformQuadsScaleWithTheEmitterAlongTheCameraAxes()
        {
            // A non-uniformly scaled emitter: the quad is scale.x times wider along the camera's
            // right (here the stretch direction) and scale.y times taller along its up; the stretch
            // length takes the x scale as well.
            var ps = Make(s => { var m = s.main; m.scalingMode = ParticleSystemScalingMode.Local; });
            try
            {
                ps.transform.localScale = new Vector3(2f, 1.5f, 1f);
                var renderer = ps.GetComponent<ParticleSystemRenderer>();
                renderer.renderMode = ParticleSystemRenderMode.Stretch;
                renderer.freeformStretching = true;
                renderer.lengthScale = 2f;
                renderer.velocityScale = 0f;
                Emit(ps, Vector3.zero, new Vector3(1f, 0f, 0f), 0.3f);
                var geometry = new ParticleSystemRenderer.Geometry();
                Assert.True(geometry.Build(renderer, ps, View(), Matrix4x4.identity));
                // Along x: 0.3 × 2 (scale) × 2 × 2 (length scale × x scale); along y: 0.3 × 1.5.
                Assert.Equal(2.4f, Mathf.Abs(geometry.Positions[0].x - geometry.Positions[1].x), 3);
                Assert.Equal(0.45f, Mathf.Abs(geometry.Positions[0].y - geometry.Positions[3].y), 3);
            }
            finally { Object.DestroyImmediate(ps.gameObject); }
        }

        [Fact]
        public void PlainStretchedQuadsTakeTheHeadToTailTangent()
        {
            var ps = Make();
            try
            {
                var renderer = ps.GetComponent<ParticleSystemRenderer>();
                renderer.renderMode = ParticleSystemRenderMode.Stretch;
                renderer.lengthScale = 2f;
                renderer.velocityScale = 0f;
                Emit(ps, new Vector3(0.3f, -0.2f, 0f), new Vector3(0.3f, 0.2f, 3f), 0.25f);
                var geometry = new ParticleSystemRenderer.Geometry();
                Assert.True(geometry.Build(renderer, ps, View()));
                var t = geometry.Tangents[0];
                AssertNear(-new Vector3(0.3f, 0.2f, 3f).normalized, new Vector3(t.x, t.y, t.z));
                Assert.Equal(-1f, t.w);
            }
            finally { Object.DestroyImmediate(ps.gameObject); }
        }

        static Mesh Tetra()
        {
            var mesh = new Mesh();
            mesh.vertices = new[] { new Vector3(1f, 0f, 0f), new Vector3(0f, 1f, 0f), new Vector3(0f, 0f, 1f), Vector3.zero };
            mesh.normals = new[] { new Vector3(1f, 1f, 0f).normalized, Vector3.up, Vector3.forward, Vector3.right };
            mesh.triangles = new[] { 0, 1, 2, 0, 3, 1 };
            return mesh;
        }

        [Theory]
        [InlineData(ParticleSystemRenderSpace.World)]
        [InlineData(ParticleSystemRenderSpace.Local)]
        public void MeshParticlesTurnBeforeTheEmitterScaleAndTakeInverseTransposeNormals(ParticleSystemRenderSpace alignment)
        {
            var mesh = Tetra();
            var ps = Make(s => { var m = s.main; m.scalingMode = ParticleSystemScalingMode.Local; m.startRotation3D = true; });
            try
            {
                ps.transform.localScale = new Vector3(2f, 1f, 1f);
                var renderer = ps.GetComponent<ParticleSystemRenderer>();
                renderer.renderMode = ParticleSystemRenderMode.Mesh;
                renderer.mesh = mesh;
                renderer.alignment = alignment;
                ps.Emit(new ParticleSystem.EmitParams { position = Vector3.zero, startSize = 1f, rotation3D = new Vector3(0f, 0f, 90f), startLifetime = 5f }, 1);
                var geometry = new ParticleSystemRenderer.Geometry();
                Assert.True(geometry.Build(renderer, ps, View(), Matrix4x4.identity));
                // The mesh's +X turns to +Y (a z rotation of 90°; meshes turn counterclockwise)
                // and is then not stretched by the emitter's x scale; its +Y turns to -X and is.
                AssertNear(new Vector3(0f, 1f, 0f), geometry.Positions[0]);
                AssertNear(new Vector3(-2f, 0f, 0f), geometry.Positions[1]);
                // Normals by the inverse transpose: (1, 1, 0) turns to (-1, 1, 0), then the x
                // scale halves its x.
                AssertNear(new Vector3(-0.5f, 1f, 0f).normalized, geometry.Normals[0]);
            }
            finally
            {
                Object.DestroyImmediate(ps.gameObject);
                Object.DestroyImmediate(mesh);
            }
        }

        [Fact]
        public void AMirroringEmitterScaleKeepsMeshNormalsOutward()
        {
            var mesh = Tetra();
            var ps = Make(s => { var m = s.main; m.scalingMode = ParticleSystemScalingMode.Local; });
            try
            {
                ps.transform.localScale = new Vector3(-1f, 1f, 1f);
                var renderer = ps.GetComponent<ParticleSystemRenderer>();
                renderer.renderMode = ParticleSystemRenderMode.Mesh;
                renderer.mesh = mesh;
                renderer.alignment = ParticleSystemRenderSpace.World;
                Emit(ps, Vector3.zero, Vector3.zero, 1f);
                var geometry = new ParticleSystemRenderer.Geometry();
                Assert.True(geometry.Build(renderer, ps, View(), Matrix4x4.identity));
                AssertNear(new Vector3(-1f, 0f, 0f), geometry.Positions[0]);
                // The vertex at the origin with a +X normal: mirrored, it faces -X.
                AssertNear(Vector3.left, geometry.Normals[3]);
            }
            finally
            {
                Object.DestroyImmediate(ps.gameObject);
                Object.DestroyImmediate(mesh);
            }
        }

        [Theory]
        [InlineData(IndexFormat.UInt16, IndexFormat.UInt16)]
        [InlineData(IndexFormat.UInt32, IndexFormat.UInt32)]
        public void BakeMeshTakesThirtyTwoBitIndicesForAThirtyTwoBitParticleMesh(IndexFormat source, IndexFormat baked)
        {
            var mesh = Tetra();
            mesh.indexFormat = source;
            mesh.triangles = new[] { 0, 1, 2, 0, 3, 1 };
            var ps = Make();
            var cameraObject = new GameObject("bake-camera");
            var bakedMesh = new Mesh();
            try
            {
                var renderer = ps.GetComponent<ParticleSystemRenderer>();
                renderer.renderMode = ParticleSystemRenderMode.Mesh;
                renderer.mesh = mesh;
                Emit(ps, new Vector3(0f, 0f, 5f), Vector3.zero, 1f);
                renderer.BakeMesh(bakedMesh, cameraObject.AddComponent<Camera>(), ParticleSystemBakeMeshOptions.Default);
                Assert.Equal(baked, bakedMesh.indexFormat);
                Assert.Equal(new[] { 0, 1, 2, 0, 3, 1 }, bakedMesh.triangles);
            }
            finally
            {
                Object.DestroyImmediate(bakedMesh);
                Object.DestroyImmediate(cameraObject);
                Object.DestroyImmediate(ps.gameObject);
                Object.DestroyImmediate(mesh);
            }
        }

        [Theory]
        [InlineData("6000.0.71f1", true)]
        [InlineData("2022.3.10f1", false)]
        public void MeshBakeTexturesOfSixteenBitBakesHoldIndexPairs(string release, bool pairs)
        {
            string version = ProjectInfo.UnityVersion;
            ProjectInfo.UnityVersion = release;
            var mesh = Tetra();
            var ps = Make();
            var cameraObject = new GameObject("bake-camera");
            Texture2D vertices = null, indices = null;
            try
            {
                var renderer = ps.GetComponent<ParticleSystemRenderer>();
                renderer.renderMode = ParticleSystemRenderMode.Mesh;
                renderer.mesh = mesh;
                Emit(ps, new Vector3(0f, 0f, 5f), Vector3.zero, 1f);
                int n = renderer.BakeTexture(ref vertices, ref indices, cameraObject.AddComponent<Camera>(), ParticleSystemBakeTextureOptions.Default);
                Assert.Equal(6, n);
                var texels = indices.GetPixels();
                float[] expected = pairs
                    ? new float[] { 0 | 1 << 16, 2 | 0 << 16, 3 | 1 << 16, 0, 0, 0 }
                    : new float[] { 0, 1, 2, 0, 3, 1 };
                for (int i = 0; i < expected.Length; i++) Assert.Equal(expected[i], texels[i].r);
            }
            finally
            {
                ProjectInfo.UnityVersion = version;
                if (vertices != null) Object.DestroyImmediate(vertices);
                if (indices != null) Object.DestroyImmediate(indices);
                Object.DestroyImmediate(cameraObject);
                Object.DestroyImmediate(ps.gameObject);
                Object.DestroyImmediate(mesh);
            }
        }

        [Fact]
        public void ObsoleteUseTransformBakesRotationAndScaleWithoutPositionOn6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var mesh = Tetra();
            var ps = Make(s => { var m = s.main; m.simulationSpace = ParticleSystemSimulationSpace.Local; });
            var camGo = new GameObject("cam");
            var bakedLegacy = new Mesh();
            var bakedRotScale = new Mesh();
            try
            {
                ps.transform.position = new Vector3(4f, -3f, 7f);
                ps.transform.rotation = Quaternion.Euler(20f, 35f, 15f);
                ps.transform.localScale = new Vector3(2f, 0.5f, 3f);
                var r = ps.GetComponent<ParticleSystemRenderer>();
                r.renderMode = ParticleSystemRenderMode.Mesh;
                r.mesh = mesh;
                r.alignment = ParticleSystemRenderSpace.Local;
                Emit(ps, new Vector3(0.2f, 0.1f, -0.3f), Vector3.zero, 1f);
                var cam = camGo.AddComponent<Camera>();
#pragma warning disable 618
                r.BakeMesh(bakedLegacy, cam, true);
#pragma warning restore 618
                r.BakeMesh(bakedRotScale, cam, ParticleSystemBakeMeshOptions.BakeRotationAndScale);
                Assert.Equal(bakedRotScale.vertexCount, bakedLegacy.vertexCount);
                for (int i = 0; i < bakedRotScale.vertexCount; i++)
                    AssertNear(bakedRotScale.vertices[i], bakedLegacy.vertices[i]);
            }
            finally
            {
                Object.DestroyImmediate(bakedLegacy);
                Object.DestroyImmediate(bakedRotScale);
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(ps.gameObject);
                Object.DestroyImmediate(mesh);
            }
        }

        [Fact]
        public void PrefilledBakeTexturePreservesTailBytesPastBakedDataOn6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var mesh = Tetra();
            var ps = Make();
            var camGo = new GameObject("cam");
            var vt = new Texture2D(32, 32, TextureFormat.RGBAFloat, false);
            var it = new Texture2D(32, 32, TextureFormat.RGBAFloat, false);
            try
            {
                var sentinel = new Color(77.25f, -33.5f, 12.75f, 99.0f);
                var fill = new Color[32 * 32];
                for (int i = 0; i < fill.Length; i++) fill[i] = sentinel;
                vt.SetPixels(fill); vt.Apply(false, false);
                it.SetPixels(fill); it.Apply(false, false);

                var r = ps.GetComponent<ParticleSystemRenderer>();
                r.renderMode = ParticleSystemRenderMode.Mesh;
                r.mesh = mesh;
                Emit(ps, Vector3.zero, Vector3.zero, 1f);
                int n = r.BakeTexture(ref vt, ref it, camGo.AddComponent<Camera>(), ParticleSystemBakeTextureOptions.PerVertex);
                Assert.Equal(6, n);
                var vPixels = vt.GetPixels();
                var iPixels = it.GetPixels();
                // 4 vertices × 13 floats = 52 floats = 13 RGBAFloat texels; 6 indices = 1.5 RGBAFloat
                // texels. Checking immediately past the packed records (still well inside the rounded
                // 65-record / 128-index bake capacity) catches regressions that zero the whole texture.
                Assert.Equal(sentinel, vPixels[13]);
                Assert.Equal(sentinel, vPixels[vPixels.Length - 1]);
                Assert.Equal(sentinel, iPixels[2]);
                Assert.Equal(sentinel, iPixels[iPixels.Length - 1]);
            }
            finally
            {
                Object.DestroyImmediate(vt);
                Object.DestroyImmediate(it);
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(ps.gameObject);
                Object.DestroyImmediate(mesh);
            }
        }

        [Fact]
        public void StretchedVelocityScaleUsesWorldSpeedOn6000AndLocalSpeedWhenUnmeasured()
        {
            foreach (var (release, expectedLength) in new[] { (TestRelease.Measured, 2f), (TestRelease.Unmeasured, 1f) })
            {
                using var _ = TestRelease.Pin(release);
                var ps = Make(s => { var m = s.main; m.simulationSpace = ParticleSystemSimulationSpace.Local; m.scalingMode = ParticleSystemScalingMode.Local; });
                try
                {
                    ps.transform.localScale = new Vector3(2f, 2f, 2f);
                    var r = ps.GetComponent<ParticleSystemRenderer>();
                    r.renderMode = ParticleSystemRenderMode.Stretch;
                    r.lengthScale = 0f;
                    r.velocityScale = 0.5f;
                    Emit(ps, Vector3.zero, new Vector3(0f, 2f, 0f), 1f);
                    var geometry = new ParticleSystemRenderer.Geometry();
                    Assert.True(geometry.Build(r, ps, View()));
                    Assert.Equal(expectedLength, (geometry.Positions[0] - geometry.Positions[1]).magnitude, 3);
                }
                finally { Object.DestroyImmediate(ps.gameObject); }
            }
        }

        [Fact]
        public void NegativeScaleFreeformUsesSignedLengthScaleOn6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var ps = Make(s => { var m = s.main; m.simulationSpace = ParticleSystemSimulationSpace.Local; m.scalingMode = ParticleSystemScalingMode.Local; });
            var camGo = new GameObject("cam");
            var baked = new Mesh();
            try
            {
                ps.transform.localScale = new Vector3(-2f, 1f, 0.5f);
                var r = ps.GetComponent<ParticleSystemRenderer>();
                r.renderMode = ParticleSystemRenderMode.Stretch;
                r.freeformStretching = true;
                r.lengthScale = 4f;
                r.velocityScale = 0.5f;
                Emit(ps, Vector3.zero, new Vector3(0f, 2f, 0f), 1f);
                var cam = camGo.AddComponent<Camera>();
                cam.transform.position = new Vector3(0f, 0.5f, -5f);
                cam.transform.LookAt(Vector3.zero);
                r.BakeMesh(baked, cam, ParticleSystemBakeMeshOptions.Default);
                // Signed length term: |1 * (-2) * 4 + 2 * 0.5| = 7 (vs 9 if Abs(scale.x) were used),
                // preserving corner order and normal orientation.
                Assert.InRange(baked.bounds.size.y, 6.8f, 7.1f);
                Assert.True(baked.normals[0].z > 0.5f);
            }
            finally
            {
                Object.DestroyImmediate(baked);
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(ps.gameObject);
            }
        }

        [Fact]
        public void FractionalFlipMatchesUnitySeededSelectionOn6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var mesh = Tetra();
            var ps = Make();
            try
            {
                var r = ps.GetComponent<ParticleSystemRenderer>();
                r.renderMode = ParticleSystemRenderMode.Mesh;
                r.mesh = mesh;
                r.alignment = ParticleSystemRenderSpace.World;
                r.flip = new Vector3(0.5f, 0.5f, 0.5f);
                ps.Emit(new ParticleSystem.EmitParams { position = Vector3.zero, startSize = 1f, startLifetime = 5f, randomSeed = 1u }, 1);
                var geom = new ParticleSystemRenderer.Geometry();
                Assert.True(geom.Build(r, ps, View()));
                // Seed 1 with flip (0.5, 0.5, 0.5) flips X and Y, keeping +Z (6000.0.71f1).
                AssertNear(new Vector3(-1f, 0f, 0f), geom.Positions[0]);
                AssertNear(new Vector3(0f, -1f, 0f), geom.Positions[1]);
                AssertNear(new Vector3(0f, 0f, 1f), geom.Positions[2]);

                ps.Clear();
                r.renderMode = ParticleSystemRenderMode.Billboard;
                ps.Emit(new ParticleSystem.EmitParams { position = Vector3.zero, startSize = 1f, startLifetime = 5f, randomSeed = 2u }, 1);
                Assert.True(geom.Build(r, ps, View()));
                // Seed 2 billboard with flip (0.5, 0.5) keeps U and flips V (6000.0.71f1).
                Assert.Equal(0f, geom.Uvs[0].x, 4);
                Assert.Equal(0f, geom.Uvs[0].y, 4);
                Assert.Equal(1f, geom.Uvs[2].y, 4);
            }
            finally
            {
                Object.DestroyImmediate(ps.gameObject);
                Object.DestroyImmediate(mesh);
            }
        }

        [Theory]
        [InlineData(ParticleSystemRenderSpace.World)]
        [InlineData(ParticleSystemRenderSpace.Local)]
        [InlineData(ParticleSystemRenderSpace.View)]
        public void SingularEmitterScalePreservesMeshNormalsAndTangentsOn6000(ParticleSystemRenderSpace alignment)
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var mesh = Tetra();
            mesh.tangents = new[]
            {
                new Vector4(0f, 1f, 0f, 1f),
                new Vector4(0f, 0f, 1f, -1f),
                new Vector4(1f, 0f, 0f, 1f),
                new Vector4(0f, 1f, 0f, -1f),
            };
            var ps = Make(s => { var m = s.main; m.scalingMode = ParticleSystemScalingMode.Local; });
            try
            {
                ps.transform.localScale = new Vector3(0f, 1f, 0.5f);
                var r = ps.GetComponent<ParticleSystemRenderer>();
                r.renderMode = ParticleSystemRenderMode.Mesh;
                r.mesh = mesh;
                r.alignment = alignment;
                Emit(ps, Vector3.zero, Vector3.zero, 1f);
                var geom = new ParticleSystemRenderer.Geometry();
                Assert.True(geom.Build(r, ps, View(), Matrix4x4.identity));
                // Vertex 0 has normal (1,1,0)/sqrt(2): zero X scale leaves (0,1,0) normalized.
                AssertNear(Vector3.up, geom.Normals[0]);
                // Vertex 1 has tangent (0,0,1,-1): inverse Z scale keeps +Z and handedness.
                AssertNear(Vector3.forward, new Vector3(geom.Tangents[1].x, geom.Tangents[1].y, geom.Tangents[1].z));
                Assert.Equal(-1f, geom.Tangents[1].w);
            }
            finally
            {
                Object.DestroyImmediate(ps.gameObject);
                Object.DestroyImmediate(mesh);
            }
        }

        [Theory]
        [InlineData(0.001f)]
        [InlineData(0.0003f)]
        [InlineData(200000f)]
        public void SmallNonzeroHierarchyScalePreservesMeshNormalsAndTangentsOn6000(float scale)
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var mesh = Tetra();
            mesh.tangents = new[]
            {
                new Vector4(0f, 1f, 0f, 1f),
                new Vector4(0f, 0f, 1f, -1f),
                new Vector4(1f, 0f, 0f, 1f),
                new Vector4(0f, 1f, 0f, -1f),
            };
            var ps = Make(s => { var m = s.main; m.simulationSpace = ParticleSystemSimulationSpace.Local; m.scalingMode = ParticleSystemScalingMode.Hierarchy; });
            var camGo = new GameObject("cam");
            var baked = new Mesh();
            try
            {
                ps.transform.localScale = new Vector3(scale, scale, scale);
                var r = ps.GetComponent<ParticleSystemRenderer>();
                r.renderMode = ParticleSystemRenderMode.Mesh;
                r.mesh = mesh;
                r.alignment = ParticleSystemRenderSpace.Local;
                Emit(ps, Vector3.zero, Vector3.zero, 1f);
                r.BakeMesh(baked, camGo.AddComponent<Camera>(), ParticleSystemBakeMeshOptions.BakeRotationAndScale);
                AssertNear(new Vector3(1f, 1f, 0f).normalized, baked.normals[0], 1e-4f);
                AssertNear(Vector3.forward, new Vector3(baked.tangents[1].x, baked.tangents[1].y, baked.tangents[1].z), 1e-4f);
                Assert.Equal(-1f, baked.tangents[1].w);
            }
            finally
            {
                Object.DestroyImmediate(baked);
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(ps.gameObject);
                Object.DestroyImmediate(mesh);
            }
        }

        [Fact]
        public void ExtremeAnisotropicHierarchyScaleMatchesUnityNormalsAndTangentsOn6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var mesh = Tetra();
            mesh.normals = new[]
            {
                new Vector3(0.9618f, -0.2278f, -0.1519f),
                new Vector3(-0.2327f, 0.9695f, -0.0776f),
                new Vector3(-0.1519f, -0.0776f, 0.9854f),
                new Vector3(-0.71f, -0.5f, -0.5f).normalized,
            };
            mesh.tangents = new[]
            {
                new Vector4(0.2738f, 0.8003f, 0.5335f, 1f),
                new Vector4(0f, 0f, 1f, -1f),
                new Vector4(1f, 0f, 0f, 1f),
                new Vector4(0f, 1f, 0f, -1f),
            };
            var ps = Make(s => { var m = s.main; m.simulationSpace = ParticleSystemSimulationSpace.Local; m.scalingMode = ParticleSystemScalingMode.Hierarchy; });
            var camGo = new GameObject("cam");
            var baked = new Mesh();
            try
            {
                var r = ps.GetComponent<ParticleSystemRenderer>();
                r.renderMode = ParticleSystemRenderMode.Mesh;
                r.mesh = mesh;
                r.alignment = ParticleSystemRenderSpace.Local;
                Emit(ps, Vector3.zero, Vector3.zero, 1f);
                var cam = camGo.AddComponent<Camera>();

                // At (1e-13, 1, 0.5) and (5e-7, 1, 0.5), X falls below the singular cutoff -> (0, -0.6, -0.8).
                ps.transform.localScale = new Vector3(1e-13f, 1f, 0.5f);
                r.BakeMesh(baked, cam, ParticleSystemBakeMeshOptions.BakeRotationAndScale);
                AssertNear(new Vector3(0f, -0.6f, -0.8f), baked.normals[0], 1e-3f);
                AssertNear(new Vector3(0f, 0.6f, 0.8f), new Vector3(baked.tangents[0].x, baked.tangents[0].y, baked.tangents[0].z), 1e-3f);

                // Direct-inverse |det(M/rms)| > 1e-6 transition on (s, 1, 0.5) at ~5.379e-7:
                ps.transform.localScale = new Vector3(5.25e-7f, 1f, 0.5f);
                r.BakeMesh(baked, cam, ParticleSystemBakeMeshOptions.BakeRotationAndScale);
                AssertNear(new Vector3(0f, -0.6f, -0.8f), baked.normals[0], 1e-3f);

                ps.transform.localScale = new Vector3(5.40e-7f, 1f, 0.5f);
                r.BakeMesh(baked, cam, ParticleSystemBakeMeshOptions.BakeRotationAndScale);
                AssertNear(Vector3.right, baked.normals[0], 1e-3f);
                AssertNear(Vector3.right, new Vector3(baked.tangents[0].x, baked.tangents[0].y, baked.tangents[0].z), 1e-3f);

                // SVD fallback sigma > rms * 1e-6 transition on (s, 1, 0.25) at ~5.951e-7:
                ps.transform.localScale = new Vector3(5.80e-7f, 1f, 0.25f);
                r.BakeMesh(baked, cam, ParticleSystemBakeMeshOptions.BakeRotationAndScale);
                AssertNear(new Vector3(0f, -0.3511f, -0.9363f), baked.normals[0], 1e-3f);

                ps.transform.localScale = new Vector3(6.10e-7f, 1f, 0.25f);
                r.BakeMesh(baked, cam, ParticleSystemBakeMeshOptions.BakeRotationAndScale);
                AssertNear(Vector3.right, baked.normals[0], 1e-3f);

                // At (1e15, 1, 0.5), Y/Z drop below the singular cutoff and X's inverse (1e-15) drops below 1e-30 sqr -> zero.
                ps.transform.localScale = new Vector3(1e15f, 1f, 0.5f);
                r.BakeMesh(baked, cam, ParticleSystemBakeMeshOptions.BakeRotationAndScale);
                AssertNear(Vector3.zero, baked.normals[0], 1e-5f);
                AssertNear(Vector3.zero, new Vector3(baked.tangents[0].x, baked.tangents[0].y, baked.tangents[0].z), 1e-5f);

                // Rotated child under collapsed or near-collapsed parent preserves pseudoinverse rotation and scale.
                var parent = new GameObject("collapsed-parent");
                try
                {
                    ps.transform.SetParent(parent.transform, false);
                    ps.transform.localRotation = Quaternion.Euler(15f, 30f, -25f);
                    ps.transform.localScale = Vector3.one;

                    foreach (float px in new[] { 0f, 1e-8f })
                    {
                        parent.transform.localScale = new Vector3(px, 1f, 0.5f);
                        r.BakeMesh(baked, cam, ParticleSystemBakeMeshOptions.BakeRotationAndScale);
                        AssertNear(new Vector3(0f, -0.3902f, -0.9207f), baked.normals[0], 1e-3f);
                        AssertNear(new Vector3(0f, 0.6139f, 0.7894f), new Vector3(baked.tangents[0].x, baked.tangents[0].y, baked.tangents[0].z), 1e-3f);
                    }

                    parent.transform.localScale = new Vector3(0f, 1f, 0.5f);
                    ps.transform.localScale = new Vector3(2f, 0.5f, 3f);
                    r.BakeMesh(baked, cam, ParticleSystemBakeMeshOptions.BakeRotationAndScale);
                    AssertNear(new Vector3(0f, -0.7810f, -0.6245f), baked.normals[0], 1e-3f);
                    AssertNear(new Vector3(0f, -0.4021f, 0.9156f), new Vector3(baked.tangents[0].x, baked.tangents[0].y, baked.tangents[0].z), 1e-3f);
                }
                finally
                {
                    ps.transform.SetParent(null, false);
                    Object.DestroyImmediate(parent);
                }
            }
            finally
            {
                Object.DestroyImmediate(baked);
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(ps.gameObject);
                Object.DestroyImmediate(mesh);
            }
        }

        [Fact]
        public void BillboardBehindPerspectiveCameraIsNotCollapsedByScreenClampOn6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var ps = Make();
            var camGo = new GameObject("cam");
            var baked = new Mesh();
            try
            {
                var r = ps.GetComponent<ParticleSystemRenderer>();
                r.renderMode = ParticleSystemRenderMode.Billboard;
                r.maxParticleSize = 0.5f;
                Emit(ps, Vector3.zero, Vector3.zero, 200f);
                var cam = camGo.AddComponent<Camera>();
                cam.transform.position = new Vector3(1f, 0f, 0f);
                cam.transform.rotation = Quaternion.LookRotation(Vector3.right, Vector3.up);
                r.BakeMesh(baked, cam, ParticleSystemBakeMeshOptions.Default);
                // Particle is behind the camera (depth < 0): Unity skips perspective clamping.
                Assert.Equal(200f, baked.bounds.size.y, 2);
                Assert.Equal(200f, baked.bounds.size.z, 2);

                // In front of a 4:3 camera, maxParticleSize clamps against viewport width (height * aspect).
                cam.aspect = 4f / 3f;
                cam.fieldOfView = 60f;
                cam.transform.position = new Vector3(0f, 0f, -10f);
                cam.transform.rotation = Quaternion.identity;
                r.BakeMesh(baked, cam, ParticleSystemBakeMeshOptions.Default);
                float expectedWidth = 0.5f * (2f * 10f * Mathf.Tan(30f * Mathf.Deg2Rad)) * (4f / 3f);
                Assert.Equal(expectedWidth, baked.bounds.size.x, 2);
            }
            finally
            {
                Object.DestroyImmediate(baked);
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(ps.gameObject);
            }
        }

        [Theory]
        [InlineData("6000.0.71f1", true)]
        [InlineData("6000.3.0f1", false)]
        public void FourVertexMeshIncludeParticleIndicesFollowsCompatGate(string release, bool keepsMeshIndices)
        {
            using var _ = TestRelease.Pin(release);
            var mesh = Tetra();
            var ps = Make();
            var camGo = new GameObject("cam");
            Texture2D vertices = null, indices = null;
            try
            {
                var r = ps.GetComponent<ParticleSystemRenderer>();
                r.renderMode = ParticleSystemRenderMode.Mesh;
                r.mesh = mesh;
                Emit(ps, new Vector3(0f, 0f, 5f), Vector3.zero, 1f);
                int n = r.BakeTexture(ref vertices, ref indices, camGo.AddComponent<Camera>(), ParticleSystemBakeTextureOptions.IncludeParticleIndices);
                Assert.Equal(6, n);
                var texels = indices.GetPixels();
                float[] expected = keepsMeshIndices
                    ? new float[] { 0, 1, 2, 0, 3, 1 }
                    : new float[] { 0, 1, 2, 2, 3, 0 };
                for (int i = 0; i < expected.Length; i++) Assert.Equal(expected[i], texels[i].r);
            }
            finally
            {
                if (vertices != null) Object.DestroyImmediate(vertices);
                if (indices != null) Object.DestroyImmediate(indices);
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(ps.gameObject);
                Object.DestroyImmediate(mesh);
            }
        }

        [Fact]
        public void ManualEmitGrowsTrailBakeTextureCapacityAcrossClearOn6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var go = new GameObject("trail-tex-clear-cap");
            var camGo = new GameObject("cam");
            Texture2D vt = null, it = null;
            try
            {
                var ps = go.AddComponent<ParticleSystem>();
                ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
                var m = ps.main; m.playOnAwake = false; m.maxParticles = 512; m.startLifetime = 2f; m.startSpeed = 3f; m.startSize = 0.5f;
                var e = ps.emission; e.enabled = false;
                var sh = ps.shape; sh.enabled = false;
                var tr = ps.trails; tr.enabled = true; tr.lifetime = 1f; tr.minVertexDistance = 0.05f;
                var cam = camGo.AddComponent<Camera>();
                cam.transform.position = new Vector3(0f, 0f, -10f);

                ps.Emit(65);
                ps.Clear();
                ps.Emit(1);
                for (int i = 0; i < 3; i++) ps.Simulate(0.05f, false, false, false);
                int idx = ps.GetComponent<ParticleSystemRenderer>().BakeTrailsTexture(ref vt, ref it, cam, ParticleSystemBakeTextureOptions.Default);
                Assert.Equal(42, idx);
                Assert.Equal(36, vt.width);
                Assert.Equal(33, vt.height);
                Assert.Equal(23, it.width);
                Assert.Equal(23, it.height);
            }
            finally
            {
                if (vt != null) Object.DestroyImmediate(vt);
                if (it != null) Object.DestroyImmediate(it);
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(go);
            }
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void VelocityAlignedBillboardUsesVelocityDepthAxisInBothProjectionsOn6000(bool orthographic)
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var ps = Make(s =>
            {
                var m = s.main;
                m.startRotation3D = true;
                m.startSize3D = true;
                var r = s.GetComponent<ParticleSystemRenderer>();
                r.renderMode = ParticleSystemRenderMode.Billboard;
                r.alignment = ParticleSystemRenderSpace.Velocity;
                r.pivot = new Vector3(0.25f, -0.5f, 0.4f);
            });
            var camGo = new GameObject("cam");
            var baked = new Mesh();
            try
            {
                ps.transform.localScale = new Vector3(2f, 1f, 0.5f);
                ps.Emit(new ParticleSystem.EmitParams
                {
                    position = Vector3.zero,
                    velocity = new Vector3(0.1f, 3f, 0.5f),
                    rotation3D = new Vector3(31f, 39f, 55f),
                    startSize3D = new Vector3(1f, 2f, 0.5f),
                    startLifetime = 5f,
                }, 1);
                var cam = camGo.AddComponent<Camera>();
                cam.transform.position = new Vector3(0f, 1f, -10f);
                cam.transform.LookAt(Vector3.zero, Vector3.up);
                cam.orthographic = orthographic;
                cam.orthographicSize = 5f;
                ps.GetComponent<ParticleSystemRenderer>().BakeMesh(baked, cam, ParticleSystemBakeMeshOptions.Default);
                // Matches Unity 6000.0.71f1 (world +Z reference up, velocity depth axis, size.x pivot depth).
                AssertNear(new Vector3(0.5208f, -0.0336f, 0.3841f), baked.vertices[0], 1e-3f);
                AssertNear(new Vector3(-0.4590f, 0.5773f, 0.6728f), baked.normals[0], 1e-3f);
            }
            finally
            {
                Object.DestroyImmediate(baked);
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(ps.gameObject);
            }
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void OrthographicAndPerspectiveLitTrailsMatchCameraSpaceSideAndTangentOn6000(bool orthographic)
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var ps = Make(s =>
            {
                var t = s.trails;
                t.enabled = true;
                t.minVertexDistance = 0f;
                t.generateLightingData = true;
            });
            var camGo = new GameObject("cam");
            var baked = new Mesh();
            try
            {
                ps.Emit(new ParticleSystem.EmitParams { position = Vector3.zero, velocity = Vector3.forward, startSize = 0.5f, startLifetime = 5f }, 1);
                ps.Simulate(0.05f, false, false, false);
                ps.Simulate(0.05f, false, false, false);
                var cam = camGo.AddComponent<Camera>();
                cam.transform.position = new Vector3(0f, 1f, -10f);
                cam.transform.LookAt(Vector3.zero, Vector3.up);
                cam.orthographic = orthographic;
                cam.orthographicSize = 5f;
                ps.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(baked, cam, ParticleSystemBakeMeshOptions.Default);
                // Both projections keep camera-space depth for the 0.01-floored side vector and tangent.
                AssertNear(new Vector3(0.25f, 0.0025f, 0.1002f), baked.vertices[0], 1e-3f);
                AssertNear(new Vector3(0f, 0.0995f, -0.9950f), baked.normals[0], 1e-3f);
                AssertNear(new Vector3(0.01f, -0.9950f, -0.0995f), new Vector3(baked.tangents[0].x, baked.tangents[0].y, baked.tangents[0].z), 1e-3f);
                Assert.Equal(1f, baked.tangents[0].w);
            }
            finally
            {
                Object.DestroyImmediate(baked);
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(ps.gameObject);
            }
        }

        [Fact]
        public void StationaryVelocityAlignedBillboardUsesWorldAxesFallbackOn6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var ps = Make(s =>
            {
                var m = s.main;
                m.startSize3D = true;
                var r = s.GetComponent<ParticleSystemRenderer>();
                r.renderMode = ParticleSystemRenderMode.Billboard;
                r.alignment = ParticleSystemRenderSpace.Velocity;
                r.pivot = new Vector3(0.3f, -0.4f, 1.2f);
            });
            var camGo = new GameObject("oblique-cam");
            var baked = new Mesh();
            try
            {
                ps.Emit(new ParticleSystem.EmitParams
                {
                    position = Vector3.zero,
                    velocity = Vector3.zero,
                    startSize3D = new Vector3(0.5f, 2f, 0.8f),
                    startLifetime = 5f,
                }, 1);
                var cam = camGo.AddComponent<Camera>();
                cam.transform.position = new Vector3(2f, 3f, -5f);
                cam.transform.LookAt(Vector3.zero, Vector3.up);
                ps.GetComponent<ParticleSystemRenderer>().BakeMesh(baked, cam, ParticleSystemBakeMeshOptions.Default);
                // Matches Unity 6000.0.71f1: world XY plane at constant z = pivot.z * size.x = 0.6.
                Assert.Equal(4, baked.vertexCount);
                for (int i = 0; i < 4; i++) Assert.Equal(0.6f, baked.vertices[i].z, 4);
                AssertNear(new Vector3(-0.1f, 0.2f, 0.6f), baked.vertices[0], 1e-4f);
                AssertNear(new Vector3(0.4f, -1.8f, 0.6f), baked.vertices[2], 1e-4f);

                // Small nonzero velocities keep XZ orientation with normal -Y; near-parallel +Z preserves cross orientation.
                var r = ps.GetComponent<ParticleSystemRenderer>();
                r.pivot = Vector3.zero;
                var main = ps.main;
                main.startSize3D = false;

                ps.Clear();
                ps.Emit(new ParticleSystem.EmitParams { position = Vector3.zero, velocity = new Vector3(0f, 1e-8f, 0f), startSize = 2f, startLifetime = 5f }, 1);
                r.BakeMesh(baked, cam, ParticleSystemBakeMeshOptions.Default);
                AssertNear(new Vector3(1f, 0f, 1f), baked.vertices[0], 1e-4f);
                AssertNear(new Vector3(0f, -1f, 0f), baked.normals[0], 1e-4f);

                ps.Clear();
                ps.Emit(new ParticleSystem.EmitParams { position = Vector3.zero, velocity = new Vector3(1e-5f, 2e-5f, 1f), startSize = 2f, startLifetime = 5f }, 1);
                r.BakeMesh(baked, cam, ParticleSystemBakeMeshOptions.Default);
                AssertNear(new Vector3(0.4472f, -1.3416f, 0f), baked.vertices[0], 1e-3f);
                AssertNear(new Vector3(0f, 0f, -1f), baked.normals[0], 1e-4f);

                // Overflowing squared velocity magnitude falls back to the world-axis XY quad.
                ps.Clear();
                ps.Emit(new ParticleSystem.EmitParams { position = Vector3.zero, velocity = new Vector3(0f, 1e20f, 0f), startSize = 2f, startLifetime = 5f }, 1);
                r.BakeMesh(baked, cam, ParticleSystemBakeMeshOptions.Default);
                AssertNear(new Vector3(-1f, 1f, 0f), baked.vertices[0], 1e-4f);
                AssertNear(new Vector3(0f, 0f, -1f), baked.normals[0], 1e-4f);
            }
            finally
            {
                Object.DestroyImmediate(baked);
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(ps.gameObject);
            }
        }

        [Fact]
        public void BillboardSphericalNormalBlendMatchesUnityAcrossAlignmentsAndPivotsOn6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var camGo = new GameObject("cam");
            var baked = new Mesh();
            try
            {
                var cam = camGo.AddComponent<Camera>();
                cam.transform.position = new Vector3(2f, 3f, -5f);
                cam.transform.LookAt(Vector3.zero, Vector3.up);

                Vector3[] BakeNormals(ParticleSystemRenderMode mode, ParticleSystemRenderSpace align, Vector3 vel, Vector3 pivot, float nd)
                {
                    var ps = Make(s =>
                    {
                        var m = s.main; m.startSize3D = true;
                        var r = s.GetComponent<ParticleSystemRenderer>();
                        r.renderMode = mode;
                        r.alignment = align;
                        r.pivot = pivot;
                        r.normalDirection = nd;
                    });
                    try
                    {
                        ps.Emit(new ParticleSystem.EmitParams
                        {
                            position = Vector3.zero,
                            velocity = vel,
                            startSize3D = new Vector3(0.5f, 2f, 0.8f),
                            startLifetime = 5f,
                        }, 1);
                        ps.GetComponent<ParticleSystemRenderer>().BakeMesh(baked, cam, ParticleSystemBakeMeshOptions.Default);
                        return baked.normals;
                    }
                    finally { Object.DestroyImmediate(ps.gameObject); }
                }

                var piv = new Vector3(0.3f, -0.4f, 1.2f);
                // World-aligned billboard: nd = 0.25 with pivot and zero pivot (matches Unity 6000.0.71f1).
                var worldPiv = BakeNormals(ParticleSystemRenderMode.Billboard, ParticleSystemRenderSpace.World, Vector3.zero, piv, 0.25f);
                AssertNear(new Vector3(-0.10203f, 0.42113f, 0.53979f), worldPiv[0], 1e-4f);
                AssertNear(new Vector3(0.10203f, 0.01303f, -0.68451f), worldPiv[2], 1e-4f);

                var worldZero = BakeNormals(ParticleSystemRenderMode.Billboard, ParticleSystemRenderSpace.World, Vector3.zero, Vector3.zero, 0.25f);
                AssertNear(new Vector3(-0.15844f, 0.63378f, -0.16316f), worldZero[0], 1e-4f);

                // Velocity-aligned billboard: nd = 0.25 with pivot and zero pivot.
                var velPiv = BakeNormals(ParticleSystemRenderMode.Billboard, ParticleSystemRenderSpace.Velocity, new Vector3(0.1f, 3f, 0.5f), piv, 0.25f);
                AssertNear(new Vector3(0.11740f, 0.45961f, 0.50410f), velPiv[0], 1e-4f);
                AssertNear(new Vector3(-0.12453f, -0.67357f, -0.09962f), velPiv[2], 1e-4f);

                var velZero = BakeNormals(ParticleSystemRenderMode.Billboard, ParticleSystemRenderSpace.Velocity, new Vector3(0.1f, 3f, 0.5f), Vector3.zero, 0.25f);
                AssertNear(new Vector3(0.14953f, -0.27021f, 0.59835f), velZero[0], 1e-4f);

                // Planar billboards (Horizontal/Vertical): pivot does not alter normals, cos(nd*pi/2) without 1/sqrt(2).
                var horizPiv = BakeNormals(ParticleSystemRenderMode.HorizontalBillboard, ParticleSystemRenderSpace.View, Vector3.zero, piv, 0.25f);
                AssertNear(new Vector3(-0.22407f, 0.03582f, 0.89629f), horizPiv[0], 1e-4f);
                var vertPiv = BakeNormals(ParticleSystemRenderMode.VerticalBillboard, ParticleSystemRenderSpace.View, Vector3.zero, piv, 0.25f);
                AssertNear(new Vector3(-0.18882f, 0.89629f, -0.12585f), vertPiv[0], 1e-4f);
            }
            finally
            {
                Object.DestroyImmediate(baked);
                Object.DestroyImmediate(camGo);
            }
        }
    }
}

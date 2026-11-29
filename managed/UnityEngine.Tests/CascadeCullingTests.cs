using System;
using System.IO;
using System.Runtime.CompilerServices;
using System.Text.Json;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>A directional cascade's conservative culling sphere and caster culling planes
    /// (tests/projects/brg shadows compares both with the Editor through BatchRendererGroup light
    /// cullings), and the single-precision inverse their corners come from.</summary>
    public sealed class CascadeCullingTests : IDisposable
    {
        readonly GameObject m_Object = new GameObject("cascade camera");
        readonly Camera m_Camera;

        public CascadeCullingTests()
        {
            m_Camera = m_Object.AddComponent<Camera>();
            m_Object.transform.SetPositionAndRotation(new Vector3(0f, 1.5f, -6f), Quaternion.Euler(10f, 0f, 0f));
            m_Camera.fieldOfView = 60f;
            m_Camera.aspect = 320f / 180f;
            m_Camera.nearClipPlane = 0.3f;
            m_Camera.farClipPlane = 1000f;
        }

        public void Dispose() => Object.DestroyImmediate(m_Object);

        /// <summary>The frustum's share a conservative cascade covers out to the distance.</summary>
        float Share(float distance) => CullingResults.ShadowSliceShare(m_Camera, distance, 0f, true, out _);

        ShadowSplitData Planes(Vector3 light, float from, float to, float cullingNear)
        {
            Assert.True(m_Camera.TryGetCullingParameters(out var parameters));
            parameters.shadowDistance = 50f;
            var sphere = CullingResults.ConservativeSliceSphere(m_Camera, from, to, Share(50f), 64);
            var split = new ShadowSplitData();
            CullingResults.CasterCullingPlanes(ref parameters, m_Camera, cullingNear, sphere, light.normalized, ref split);
            return split;
        }

        static void Near(float[] expected, Plane actual)
        {
            Assert.Equal(expected[0], actual.normal.x, 3);
            Assert.Equal(expected[1], actual.normal.y, 3);
            Assert.Equal(expected[2], actual.normal.z, 3);
            Assert.Equal(expected[3], actual.distance, 2);
        }

        [Fact]
        public void TheConservativeSphereIsTheEditors()
        {
            var first = CullingResults.ConservativeSliceSphere(m_Camera, 0f, 0.25f, Share(50f), 64);
            Assert.Equal(new Vector4(0.0085f, -0.7278f, 6.5276f, 15.003f), Round(first));
            var second = CullingResults.ConservativeSliceSphere(m_Camera, 0.25f, 1f, Share(50f), 64);
            Assert.Equal(new Vector4(0.0334f, -7.2547f, 43.2304f, 58.951f), Round(second));
        }

        /// <summary>Every slice without conservative spheres the Editor recorded in tests/projects/urp:
        /// the single-cascade grid (fields of view 30-90, aspects 0.5-1.8, near planes 0.3 and 2,
        /// pitches 0, 10 and 45, a shadow distance of 100: the culling sphere) and every cascade of
        /// one, two and four over lights, distances and resolutions (the sphere's radius and the
        /// culling near plane, which do not depend on the camera's rotation).</summary>
        [Fact]
        public void EveryRecordedSliceIsTheEditors()
        {
            int grids = 0, cascades = 0;
            float worst = 0f, worstNear = 0f;
            foreach (var line in File.ReadLines(UrpReference("shadow-matrices.jsonl")))
            {
                // Some records hold an infinite sphere, which JSON cannot read.
                bool grid = line.StartsWith("{\"grid\"", StringComparison.Ordinal);
                if (!grid && !line.Contains("\"split\":", StringComparison.Ordinal)) continue;
                using var json = JsonDocument.Parse(line);
                var root = json.RootElement;
                var expected = root.GetProperty("sphere");
                if (grid)
                {
                    var g = root.GetProperty("grid");
                    var sphere = Slice(g[0].GetSingle(), g[1].GetSingle(), g[2].GetSingle(), g[3].GetSingle());
                    for (int i = 0; i < 4; i++) worst = Math.Max(worst, Relative(sphere[i], expected[i].GetSingle()));
                    grids++;
                    continue;
                }
                if (!root.GetProperty("ok").GetBoolean()) continue;
                m_Camera.fieldOfView = 60f;
                m_Camera.aspect = 320f / 180f;
                m_Camera.nearClipPlane = 0.3f;
                var ratio = root.GetProperty("ratio");
                Assert.True(CullingResults.DirectionalShadowSlice(m_Camera, Matrix4x4.identity, root.GetProperty("split").GetInt32(), root.GetProperty("count").GetInt32(),
                    new Vector3(ratio[0].GetSingle(), ratio[1].GetSingle(), ratio[2].GetSingle()), root.GetProperty("resolution").GetInt32(),
                    root.GetProperty("distance").GetSingle(), out _, out _, out var cascade, out float cullingNear));
                worst = Math.Max(worst, Relative(cascade.w, expected[3].GetSingle()));
                worstNear = Math.Max(worstNear, Math.Abs(cullingNear - root.GetProperty("nearPlane").GetSingle()));
                cascades++;
            }
            Assert.Equal(54, grids);
            Assert.Equal(168, cascades);
            Assert.True(worst < 1e-4f, $"worst relative difference {worst}");
            Assert.True(worstNear < 2e-3f, $"worst near plane difference {worstNear}");
        }

        /// <summary>Every slice of tests/projects/urp's slice-shares records: orthographic cameras
        /// (sizes 5 and 20, far planes 1000 and 50), fields of view 20, 60 and 170, a far plane of
        /// 200, culling parameters' shadowNearPlaneOffset of 5 and -2, with and without conservative
        /// spheres, one and four cascades: the culling sphere and near plane.</summary>
        [Fact]
        public void EveryRecordedSliceShareIsTheEditors()
        {
            int records = 0;
            float worst = 0f, worstNear = 0f;
            foreach (var line in File.ReadLines(UrpReference("slice-shares.jsonl")))
            {
                using var json = JsonDocument.Parse(line);
                var root = json.RootElement;
                if (!root.GetProperty("ok").GetBoolean()) continue;
                float size = root.GetProperty("size").GetSingle();
                m_Camera.orthographic = size > 0f;
                if (size > 0f) m_Camera.orthographicSize = size;
                m_Camera.fieldOfView = root.GetProperty("fov").GetSingle();
                m_Camera.nearClipPlane = root.GetProperty("near").GetSingle();
                m_Camera.farClipPlane = root.GetProperty("far").GetSingle();
                m_Camera.aspect = 1.7777778f;
                var camera = root.GetProperty("camera");
                m_Object.transform.SetPositionAndRotation(new Vector3(camera[0].GetSingle(), camera[1].GetSingle(), camera[2].GetSingle()), Quaternion.Euler(10f, 0f, 0f));
                bool conservative = root.GetProperty("conservative").GetBoolean();
                Assert.True(CullingResults.DirectionalShadowSlice(m_Camera, Matrix4x4.identity, root.GetProperty("split").GetInt32(), root.GetProperty("count").GetInt32(),
                    new Vector3(0.067f, 0.2f, 0.467f), 2048, 100f, out _, out _, out var sphere, out float cullingNear,
                    conservative: conservative, iterations: 64, sliceNearOffset: root.GetProperty("offset").GetSingle()));
                var expected = root.GetProperty("sphere");
                for (int i = 0; i < 4; i++) worst = Math.Max(worst, Relative(sphere[i], expected[i].GetSingle()));
                worstNear = Math.Max(worstNear, Math.Abs(cullingNear - root.GetProperty("nearPlane").GetSingle()));
                records++;
            }
            Assert.Equal(120, records);
            Assert.True(worst < 2e-4f, $"worst relative difference {worst}");
            Assert.True(worstNear < 2e-3f, $"worst near plane difference {worstNear}");
        }

        static float Relative(float actual, float expected) => Math.Abs(actual - expected) / Math.Max(1f, Math.Abs(expected));

        Vector4 Slice(float fov, float aspect, float near, float pitch)
        {
            m_Camera.fieldOfView = fov;
            m_Camera.aspect = aspect;
            m_Camera.nearClipPlane = near;
            m_Object.transform.rotation = Quaternion.Euler(pitch, 0f, 0f);
            Assert.True(CullingResults.DirectionalShadowSlice(m_Camera, Matrix4x4.identity, 0, 1, new Vector3(1f, 0f, 0f), 2048, 100f,
                out _, out _, out var sphere, out _));
            return sphere;
        }

        static Vector4 Round(Vector4 v) =>
            new Vector4((float)Math.Round(v.x, 4), (float)Math.Round(v.y, 4), (float)Math.Round(v.z, 4), (float)Math.Round(v.w, 3));

        static string UrpReference(string name = "conservative-shadow-matrices.jsonl", [CallerFilePath] string here = "") =>
            Path.GetFullPath(Path.Combine(Path.GetDirectoryName(here), "..", "..", "tests", "projects", "urp", "Reference", "scenarios", name));

        /// <summary>Every conservative cascade the Editor recorded in tests/projects/urp (fields of
        /// view 30-90, aspects 0.5-1.8, near 0.3 and 2, pitches 0 and 45, distances 20-100, 64 and 8
        /// rounds, one and four cascades, a near plane offset of 3): the sphere and the
        /// projection's depth range.</summary>
        [Fact]
        public void EveryRecordedConservativeCascadeIsTheEditors()
        {
            int checkedRecords = 0;
            float worst = 0f;
            foreach (var line in File.ReadLines(UrpReference()))
            {
                using var json = JsonDocument.Parse(line);
                var root = json.RootElement;
                if (!root.TryGetProperty("grid", out var grid)) continue;
                m_Camera.fieldOfView = grid[0].GetSingle();
                m_Camera.aspect = grid[1].GetSingle();
                m_Camera.nearClipPlane = grid[2].GetSingle();
                m_Object.transform.rotation = Quaternion.Euler(grid[3].GetSingle(), 0f, 0f);
                float distance = root.GetProperty("distance").GetSingle();
                int count = root.GetProperty("count").GetInt32(), split = root.GetProperty("split").GetInt32();
                var ratios = count == 1 ? new[] { 1f } : new[] { 0.067f, 0.2f, 0.467f, 1f };
                var sphere = CullingResults.ConservativeSliceSphere(m_Camera, split > 0 ? ratios[split - 1] : 0f, ratios[split], Share(distance),
                    root.GetProperty("iterations").GetInt32());
                var expected = root.GetProperty("sphere");
                for (int i = 0; i < 4; i++)
                {
                    float e = expected[i].GetSingle(), error = Math.Abs(sphere[i] - e) / Math.Max(1f, Math.Abs(e));
                    worst = Math.Max(worst, error);
                }
                // The projection's depth range: 0.1 radii minus 30 (an offset of 3) to 2.3 radii.
                var proj = root.GetProperty("proj");
                float r = expected[3].GetSingle(), near = 0.1f * r - 30f, far = 2.3f * r;
                Assert.Equal(-2f / (far - near), proj[10].GetSingle(), 5);
                checkedRecords++;
            }
            Assert.Equal(1080, checkedRecords);
            Assert.True(worst < 2e-4f, $"worst relative difference {worst}");
        }

        [Fact]
        public void CasterPlanesKeepTheFacesAgainstTheLightThenTheSilhouette()
        {
            var light = new Vector3(-0.3214f, -0.766f, 0.5567f);
            var first = Planes(light, 0f, 0.25f, 0.3f);
            Assert.Equal(8, first.cullingPlaneCount);
            Near(new[] { 0f, 0.766f, 0.6428f, 2.7077f }, first.GetCullingPlane(0));
            Near(new[] { 0f, 0.1736f, -0.9848f, 21.5578f }, first.GetCullingPlane(1));
            Near(new[] { 0f, 0.5879f, 0.809f, 3.8882f }, first.GetCullingPlane(2));
            Near(new[] { 0.3932f, 0.4268f, 0.8144f, 4.246f }, first.GetCullingPlane(7));
            // The second cascade's near plane moves back by its near plane, behind the camera.
            var second = Planes(light, 0.25f, 1f, 12.725f);
            Near(new[] { 0f, 0.1736f, -0.9848f, 43.8307f }, second.GetCullingPlane(1));
            Near(new[] { 0f, 0.5879f, 0.809f, 7.3578f }, second.GetCullingPlane(2));
            // Every silhouette plane runs along the light.
            for (int i = 2; i < first.cullingPlaneCount; i++)
                Assert.Equal(0f, Vector3.Dot(first.GetCullingPlane(i).normal, light.normalized), 4);
        }

        /// <summary>A pipeline that lowers the plane count (no far plane culling) still gets the
        /// slice of the six planes the parameters hold.</summary>
        [Fact]
        public void APipelineWithFivePlanesGetsTheSameCasterPlanes()
        {
            var light = new Vector3(-0.3214f, -0.766f, 0.5567f).normalized;
            var six = Planes(light, 0f, 0.25f, 0.3f);
            Assert.True(m_Camera.TryGetCullingParameters(out var parameters));
            parameters.shadowDistance = 50f;
            parameters.cullingPlaneCount = 5;
            var split = new ShadowSplitData();
            CullingResults.CasterCullingPlanes(ref parameters, m_Camera, 0.3f, CullingResults.ConservativeSliceSphere(m_Camera, 0f, 0.25f, Share(50f), 64), light, ref split);
            Assert.Equal(six.cullingPlaneCount, split.cullingPlaneCount);
            for (int i = 0; i < split.cullingPlaneCount; i++) Assert.Equal(six.GetCullingPlane(i), split.GetCullingPlane(i));
        }

        [Fact]
        public void ALightAlongTheViewKeepsTheFarFaceAndItsFourEdges()
        {
            var split = Planes(m_Object.transform.forward, 0f, 0.25f, 0.3f);
            Assert.Equal(5, split.cullingPlaneCount);
            Assert.Equal(-1f, Vector3.Dot(split.GetCullingPlane(0).normal, m_Object.transform.forward), 4);
            // A point the camera sees and one before it towards the light are inside every plane.
            var seen = m_Object.transform.position + m_Object.transform.forward * 5f;
            var before = seen - m_Object.transform.forward * 100f;
            for (int i = 0; i < split.cullingPlaneCount; i++)
            {
                Assert.True(split.GetCullingPlane(i).GetDistanceToPoint(seen) > 0f);
                Assert.True(split.GetCullingPlane(i).GetDistanceToPoint(before) > 0f);
            }
        }

        [Fact]
        public void TheSinglePrecisionInverseInvertsAndRefusesSingularMatrices()
        {
            var m = Matrix4x4.TRS(new Vector3(1f, 2f, 3f), Quaternion.Euler(20f, 30f, 40f), new Vector3(2f, 3f, 4f));
            var product = Matrix4x4.Inverse(m) * m;
            for (int r = 0; r < 4; r++)
                for (int c = 0; c < 4; c++)
                    Assert.Equal(r == c ? 1f : 0f, product[r, c], 5);
            Assert.Equal(Matrix4x4.zero, Matrix4x4.Inverse(Matrix4x4.Scale(new Vector3(1f, 0f, 1f))));
            // A perspective projection's far corner comes out past the far plane, as in the Editor.
            var corner = Matrix4x4.Inverse(m_Camera.projectionMatrix) * new Vector4(1f, 1f, 1f, 1f);
            Assert.Equal(-1000.07f, corner.z / corner.w, 1);
        }

        /// <summary>Matches the Unity 6000.0.71f1 Editor's directional cascade spheres recorded in
        /// tests/projects/lighting (`shadow_globals_hard1.txt` and `shadow_globals.txt`), where
        /// single-precision inverse-projection frustum corners cancel the share's inverse-projection
        /// scale error down to 1e-6 (previously ~7e-5 with analytical far-plane spheres).</summary>
        [Fact]
        public void NonConservativeSliceSphereMatchesLightingGlobalsToSinglePrecision()
        {
            m_Object.transform.position = new Vector3(0f, 2.2f, -4.5f);
            m_Object.transform.LookAt(new Vector3(0f, 0.3f, 0.3f));
            m_Camera.fieldOfView = 45f;
            m_Camera.aspect = 200f / 150f;
            m_Camera.nearClipPlane = 0.3f;
            m_Camera.farClipPlane = 1000f;
            var lightToWorld = Matrix4x4.Rotate(Quaternion.Euler(50f, -30f, 0f));

            // Single cascade (shadow_globals_hard1.txt line 18: (0, -28.9543915, 74.2058258), r^2 = 7114.548).
            Assert.True(CullingResults.DirectionalShadowSlice(m_Camera, lightToWorld, 0, 1, new Vector3(1f, 0f, 0f),
                512, 150f, out _, out _, out var single, out _));
            Assert.InRange(Math.Abs(single.x), 0f, 1e-4f);
            Assert.InRange(Math.Abs(single.y - (-28.9543915f)), 0f, 1e-4f);
            Assert.InRange(Math.Abs(single.z - 74.2058258f), 0f, 1e-4f);
            Assert.InRange(Math.Abs(single.w * single.w - 7114.548f) / 7114.548f, 0f, 5e-6f);

            // Four cascades (shadow_globals.txt lines 18-21: r^2 = 33.18149, 254.590927, 1365.37585, 6232.15527).
            var ratios = new Vector3(1f / 15f, 0.2f, 7f / 15f);
            float[] expectedR2 = { 33.18149f, 254.590927f, 1365.37585f, 6232.15527f };
            for (int c = 0; c < 4; c++)
            {
                Assert.True(CullingResults.DirectionalShadowSlice(m_Camera, lightToWorld, c, 4, ratios,
                    256, 150f, out _, out _, out var sphere, out _));
                Assert.InRange(Math.Abs(sphere.w * sphere.w - expectedR2[c]) / expectedR2[c], 0f, 5e-6f);
            }
        }

        [Fact]
        public void DegenerateAndReversedSlicesHitEverySliceSphereBranch()
        {
            // Zero-depth slice (far-face branch).
            var zeroDepth = CullingResults.SliceSphere(m_Camera, 0.5f, 0.5f, 0.1f);
            Assert.True(float.IsFinite(zeroDepth.x) && float.IsFinite(zeroDepth.y) && float.IsFinite(zeroDepth.z) && float.IsFinite(zeroDepth.w));
            Assert.True(zeroDepth.w > 0f);

            // Reversed slice (from > to): near face is larger than far face, hitting the near-face branch
            // and producing the same enclosing sphere as the forward slice.
            var forward = CullingResults.SliceSphere(m_Camera, 0f, 1f, 0.15f);
            var reversed = CullingResults.SliceSphere(m_Camera, 1f, 0f, 0.15f);
            Assert.InRange(Math.Abs(reversed.x - forward.x), 0f, 1e-4f);
            Assert.InRange(Math.Abs(reversed.y - forward.y), 0f, 1e-4f);
            Assert.InRange(Math.Abs(reversed.z - forward.z), 0f, 1e-4f);
            Assert.InRange(Math.Abs(reversed.w - forward.w), 0f, 1e-4f);

            // Collapsed-Y orthographic slice where near/far faces are 100 units apart (so neither face
            // sphere encloses the opposite face), exercising SliceAxisSphere on a flat degenerate slice.
            m_Camera.projectionMatrix = Matrix4x4.Ortho(-1f, 1f, -1e-14f, 1e-14f, 0.3f, 100.3f);
            var degenerate = AssertEnclosesSlice(m_Camera, 0f, 1f, 1f);
            float expectedHalfDiagonal = MathF.Sqrt(1f + 50f * 50f);
            Assert.InRange(Math.Abs(degenerate.w - expectedHalfDiagonal), 0f, 1e-2f);
            var degenerateView = m_Camera.worldToCameraMatrix.MultiplyPoint(new Vector3(degenerate.x, degenerate.y, degenerate.z));
            Assert.InRange(Math.Abs(degenerateView.z - (-50.3f)), 0f, 1e-2f);
        }

        [Fact]
        public void AsymmetricObliqueAndInfiniteFarSliceSpheresRemainBoundedAndEncloseCorners()
        {
            // Horizontal and vertical lens shifts (including sub-pixel TAA jitter scales): slice-axis
            // solve stays mirror-symmetric across the unshifted axis and continuous near zero.
            m_Camera.usePhysicalProperties = true;
            m_Camera.aspect = 16f / 9f;
            m_Camera.fieldOfView = 26.99f;
            m_Camera.nearClipPlane = 0.3f;
            m_Camera.farClipPlane = 1000f;
            m_Camera.lensShift = Vector2.zero;
            var unshifted = AssertEnclosesSlice(m_Camera, 0f, 1f, 0.15f);
            foreach (float sx in new[] { 5e-5f, 5.5e-5f, 2.6e-4f, 0.1f, 0.2f, 0.35f })
            {
                m_Camera.lensShift = new Vector2(sx, 0f);
                var shifted = AssertEnclosesSlice(m_Camera, 0f, 1f, 0.15f);
                var shiftedView = m_Camera.worldToCameraMatrix.MultiplyPoint(new Vector3(shifted.x, shifted.y, shifted.z));
                Assert.InRange(Math.Abs(shiftedView.y), 0f, 1e-4f);
                if (sx <= 3e-4f)
                {
                    Assert.InRange(Math.Abs(shifted.w - unshifted.w), 0f, 0.05f);
                    Assert.InRange((new Vector3(shifted.x, shifted.y, shifted.z) - new Vector3(unshifted.x, unshifted.y, unshifted.z)).magnitude, 0f, 0.05f);
                }
            }
            foreach (float sy in new[] { 5e-5f, 2.6e-4f, 0.2f, 0.35f })
            {
                m_Camera.lensShift = new Vector2(0f, sy);
                var shifted = AssertEnclosesSlice(m_Camera, 0f, 1f, 0.15f);
                var shiftedView = m_Camera.worldToCameraMatrix.MultiplyPoint(new Vector3(shifted.x, shifted.y, shifted.z));
                Assert.InRange(Math.Abs(shiftedView.x), 0f, 1e-4f);
            }

            // Half-pixel 1080p TAA projection jitter on a 45 deg camera stays continuous in center and radius.
            m_Camera.usePhysicalProperties = false;
            m_Camera.fieldOfView = 45f;
            m_Camera.aspect = 16f / 9f;
            m_Camera.nearClipPlane = 0.3f;
            m_Camera.farClipPlane = 1000f;
            m_Camera.ResetProjectionMatrix();
            var taaBase = AssertEnclosesSlice(m_Camera, 0f, 1f / 15f, 0.15f);
            var taaProj = m_Camera.projectionMatrix;
            taaProj.m02 = 1f / 1920f;
            m_Camera.projectionMatrix = taaProj;
            var taaJittered = AssertEnclosesSlice(m_Camera, 0f, 1f / 15f, 0.15f);
            Assert.InRange(Math.Abs(taaJittered.w - taaBase.w), 0f, 0.05f);
            Assert.InRange((new Vector3(taaJittered.x, taaJittered.y, taaJittered.z) - new Vector3(taaBase.x, taaBase.y, taaBase.z)).magnitude, 0f, 0.05f);

            // Oblique reflection camera with skewed near plane: SliceAxisSphere stays bounded by the
            // eight-point centroid sphere (r <= 8.44, no circumcenter blowup).
            m_Camera.usePhysicalProperties = false;
            m_Camera.fieldOfView = 20f;
            m_Camera.aspect = 16f / 9f;
            m_Camera.nearClipPlane = 0.3f;
            m_Camera.farClipPlane = 1000f;
            m_Camera.ResetProjectionMatrix();
            m_Camera.projectionMatrix = m_Camera.CalculateObliqueMatrix(new Vector4(0.339f, 0.933f, -0.122f, -0.5f));
            var oblique = AssertEnclosesSlice(m_Camera, 0f, 0.2f, 0.05f);
            Assert.InRange(oblique.w, 1f, 10f);

            // Narrow deep slice at large near/far distances exercises SliceAxisSphere far from the origin.
            m_Camera.ResetProjectionMatrix();
            m_Camera.fieldOfView = 15f;
            m_Camera.nearClipPlane = 10000f;
            m_Camera.farClipPlane = 20000f;
            AssertEnclosesSlice(m_Camera, 0f, 1f, 1f);

            // Orthographic camera slice (near and far faces equal size: SliceAxisSphere branch).
            m_Camera.orthographic = true;
            m_Camera.orthographicSize = 5f;
            m_Camera.nearClipPlane = 0.3f;
            m_Camera.farClipPlane = 100f;
            AssertEnclosesSlice(m_Camera, 0f, 0.5f, 1f);

            // Custom infinite far-plane projection matrix (v.w == 0 at z = +1): reconstructs far
            // corners at farClipPlane instead of collapsing the cascade to the near plane.
            m_Camera.orthographic = false;
            m_Camera.ResetProjectionMatrix();
            m_Camera.fieldOfView = 60f;
            m_Camera.aspect = 16f / 9f;
            m_Camera.nearClipPlane = 0.3f;
            m_Camera.farClipPlane = 1000f;
            var finiteProj = m_Camera.projectionMatrix;
            var finiteLight = Matrix4x4.Rotate(Quaternion.Euler(50f, -30f, 0f));
            Assert.True(CullingResults.DirectionalShadowSlice(m_Camera, finiteLight, 0, 1, new Vector3(1f, 0f, 0f),
                512, 100f, out _, out _, out var finiteCons, out _, conservative: true, iterations: 4));
            var infProj = finiteProj;
            infProj.m22 = -1f;
            infProj.m23 = -2f * m_Camera.nearClipPlane;
            infProj.m32 = -1f;
            infProj.m33 = 0f;
            m_Camera.projectionMatrix = infProj;
            Assert.True(CullingResults.DirectionalShadowSlice(m_Camera, finiteLight, 0, 1, new Vector3(1f, 0f, 0f),
                512, 100f, out _, out _, out var infNonCons, out _));
            var infNonConsView = m_Camera.worldToCameraMatrix.MultiplyPoint(new Vector3(infNonCons.x, infNonCons.y, infNonCons.z));
            Assert.InRange(Math.Abs(infNonConsView.z - (-100f)), 0f, 1e-2f);
            Assert.InRange(Math.Abs(infNonCons.w - 117.76f), 0f, 0.1f);
            Assert.True(CullingResults.DirectionalShadowSlice(m_Camera, finiteLight, 0, 1, new Vector3(1f, 0f, 0f),
                512, 100f, out _, out _, out var infCons, out _, conservative: true, iterations: 4));
            Assert.InRange(Math.Abs(infCons.w - finiteCons.w), 0f, 0.05f);
            var infConsView = m_Camera.worldToCameraMatrix.MultiplyPoint(new Vector3(infCons.x, infCons.y, infCons.z));
            Assert.True(infConsView.z < -50f);
        }

        static Vector4 AssertEnclosesSlice(Camera camera, float from, float to, float share)
        {
            var sphere = CullingResults.SliceSphere(camera, from, to, share);
            Assert.True(float.IsFinite(sphere.x) && float.IsFinite(sphere.y) && float.IsFinite(sphere.z) && float.IsFinite(sphere.w));
            var center = new Vector3(sphere.x, sphere.y, sphere.z);
            var inv = Matrix4x4.Inverse(camera.projectionMatrix);
            var frustum = new Vector3[8];
            for (int i = 0; i < 8; i++)
            {
                int corner = i & 3;
                var v = inv * new Vector4(corner == 0 || corner == 3 ? -1f : 1f, corner < 2 ? -1f : 1f, i < 4 ? -1f : 1f, 1f);
                frustum[i] = new Vector3(v.x, v.y, v.z) / v.w;
            }
            float t0 = from * share, t1 = to * share;
            var worldCorners = new Vector3[8];
            var centroid = Vector3.zero;
            for (int i = 0; i < 4; i++)
            {
                worldCorners[i] = camera.cameraToWorldMatrix.MultiplyPoint(frustum[i] * (1f - t0) + frustum[i + 4] * t0);
                worldCorners[i + 4] = camera.cameraToWorldMatrix.MultiplyPoint(frustum[i] * (1f - t1) + frustum[i + 4] * t1);
                centroid += worldCorners[i] + worldCorners[i + 4];
            }
            centroid *= 0.125f;
            float centroidRadius = 0f;
            for (int i = 0; i < 8; i++)
            {
                Assert.True((worldCorners[i] - center).magnitude <= sphere.w + 1e-3f, $"corner {i} outside sphere");
                centroidRadius = Math.Max(centroidRadius, (worldCorners[i] - centroid).magnitude);
            }
            Assert.True(sphere.w <= centroidRadius + 1e-3f, $"sphere radius {sphere.w} exceeded centroid radius {centroidRadius}");
            return sphere;
        }
    }
}

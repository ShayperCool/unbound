using System;
using System.Collections.Generic;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Unit tests for Nature shaders' <c>_Wind</c> and <c>_TerrainEngineBendTree</c>
    /// matching Unity 6000.0.71f1 (<c>tests/projects/treewind</c>).</summary>
    [Collection("Frames")]
    public sealed class TreeWindTests
    {
        static void DisposeAll(List<Object> objects)
        {
            for (int i = objects.Count - 1; i >= 0; i--)
                if (objects[i] != null) Object.DestroyImmediate(objects[i]);
        }

        static void AssertClose(float expected, float actual, float tol = 1e-3f)
        {
            Assert.True(MathF.Abs(expected - actual) <= tol, $"Expected {expected} ± {tol}, got {actual}");
        }

        [Fact]
        public void DirectionalSphericalPulseAndTreeBendMatchUnity6000()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var cleanup = new List<Object>();
            try
            {
                // 1. Directional wind with negative-scale parent rotation.
                var parent = new GameObject("NegParent");
                cleanup.Add(parent);
                parent.transform.localScale = new Vector3(-1f, 1f, 1f);
                parent.transform.rotation = Quaternion.Euler(0f, 30f, 0f);
                var wzGo = new GameObject("DirZone");
                cleanup.Add(wzGo);
                wzGo.transform.rotation = Quaternion.Euler(0f, 20f, 0f);
                wzGo.transform.SetParent(parent.transform, false);
                var wz = wzGo.AddComponent<WindZone>();
                wz.mode = WindZoneMode.Directional;
                wz.windMain = 1.5f;
                wz.windTurbulence = 0.4f;
                wz.windPulseMagnitude = 0f;
                wz.windPulseFrequency = 0f;

                var fDir = WindZone.ComputeWindForce(new Bounds(Vector3.zero, Vector3.one), 0.1f);
                AssertClose(0.2605f, fDir.x);
                AssertClose(0f, fDir.y, 1e-4f);
                AssertClose(1.4772f, fDir.z);
                AssertClose(0.4f, fDir.w, 1e-4f);
                Object.DestroyImmediate(parent);

                // 2. Spherical wind with 75%-height target (center.y + 0.5 * extents.y), zero-radius & outside guards.
                var sphGo = new GameObject("SphZone");
                cleanup.Add(sphGo);
                sphGo.transform.position = new Vector3(1f, 0f, 2f);
                var sph = sphGo.AddComponent<WindZone>();
                sph.mode = WindZoneMode.Spherical;
                sph.radius = 10f;
                sph.windMain = 3f;
                sph.windTurbulence = 0.5f;
                sph.windPulseMagnitude = 0f;

                var fIn = WindZone.ComputeWindForce(new Bounds(new Vector3(4f, 0f, 6f), new Vector3(1f, 4f, 0f)), 0.1f);
                AssertClose(1.3723f, fIn.x);
                AssertClose(0.4574f, fIn.y);
                AssertClose(1.8298f, fIn.z);
                AssertClose(0.3888f, fIn.w);

                Assert.Equal(Vector4.zero, WindZone.ComputeWindForce(new Bounds(new Vector3(25f, 0f, 6f), Vector3.one), 0.1f));

                // Edge cases: zero radius and target coinciding with wind position return zero without NaN.
                sph.radius = 0f;
                Assert.Equal(Vector4.zero, WindZone.ComputeWindForce(new Bounds(new Vector3(1f, 0f, 2f), Vector3.zero), 0.1f));
                sph.radius = 10f;
                Assert.Equal(Vector4.zero, WindZone.ComputeWindForce(new Bounds(new Vector3(1f, 0f, 2f), Vector3.zero), 0.1f));
                Object.DestroyImmediate(sphGo);

                // 3. CalculateTreeBend diagonal wind + Perlin turbulence matches Reference terrain.dirDiag.bend.
                var diagGo = new GameObject("DiagZone");
                cleanup.Add(diagGo);
                diagGo.transform.rotation = Quaternion.LookRotation(new Vector3(0.6f, 0f, 0.8f), Vector3.up);
                var diag = diagGo.AddComponent<WindZone>();
                diag.mode = WindZoneMode.Directional;
                diag.windMain = 2f;
                diag.windTurbulence = 0.6f;
                diag.windPulseMagnitude = 0f;
                diag.windPulseFrequency = 0f;

                WindZone.CalculateTreeBend(new Bounds(new Vector3(25f, 0f, 35f), new Vector3(1f, 1f, 0f)), 0.5f, 8f / 30f, out var bend, out var wind);
                AssertClose(1.2f, wind.x);
                AssertClose(1.6f, wind.z);
                AssertClose(0.6f, wind.w);
                AssertClose(0.9974f, bend.m00);
                AssertClose(0.0720f, bend.m01);
                AssertClose(-0.0037f, bend.m02);
                AssertClose(-0.0720f, bend.m10);
                AssertClose(0.9924f, bend.m11);
                AssertClose(-0.0998f, bend.m12);
                AssertClose(-0.0035f, bend.m20);
                AssertClose(0.0998f, bend.m21);
                AssertClose(0.9950f, bend.m22);

                // bendFactor = 0 or NaN returns identity matrix while preserving _Wind.
                WindZone.CalculateTreeBend(new Bounds(new Vector3(25f, 0f, 35f), Vector3.one), 0f, 0.1f, out var bendZero, out var windZero);
                Assert.Equal(Matrix4x4.identity, bendZero);
                AssertClose(1.2f, windZero.x);
                WindZone.CalculateTreeBend(new Bounds(new Vector3(25f, 0f, 35f), Vector3.one), float.NaN, 0.1f, out var bendNan, out _);
                Assert.Equal(Matrix4x4.identity, bendNan);

                // 4. Standalone Tree (windAsset == null) transforms _Wind into local space without scale and clears root MPB.
                var treeGo = new GameObject("StandaloneTree");
                cleanup.Add(treeGo);
                treeGo.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
                treeGo.transform.localScale = new Vector3(2f, 3f, 4f);
                var mr = treeGo.AddComponent<MeshRenderer>();
                var mpb = new MaterialPropertyBlock();
                mpb.SetVector("_UserColor", Vector4.one);
                mr.SetPropertyBlock(mpb);
                Assert.True(mr.HasPropertyBlock());
                treeGo.AddComponent<Tree>();

                SpeedTreeWindSystem.PrepareSimpleWind(mr);
                Assert.False(mr.HasPropertyBlock());

                using (Unbound.Runtime.DrawPropertyPool.Begin())
                {
                    var applied = SpeedTreeWindSystem.Apply(mr, null);
                    Assert.NotNull(applied);
                    var w = (Vector4)applied[Shader.PropertyToID("_Wind")];
                    // World (1.2, 0, 1.6) rotated -90 deg Y -> (-1.6, 0, 1.2).
                    AssertClose(-1.6f, w.x);
                    AssertClose(0f, w.y, 1e-4f);
                    AssertClose(1.2f, w.z);
                    AssertClose(0.6f, w.w);
                }

                // 5. FadeAt smoothstep control: 1 before start, 0.5 at midpoint, 0 past end.
                AssertClose(1f, TerrainRenderer.FadeAt(40f, 50f, 10f), 1e-4f);
                AssertClose(0.5f, TerrainRenderer.FadeAt(55f, 50f, 10f), 1e-4f);
                AssertClose(0f, TerrainRenderer.FadeAt(60f, 50f, 10f), 1e-4f);
            }
            finally
            {
                DisposeAll(cleanup);
            }
        }

        [Fact]
        public void UnmeasuredReleaseLeavesStandaloneTreePropertiesAndMpbUntouched()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            var cleanup = new List<Object>();
            try
            {
                var wzGo = new GameObject("UnmeasuredZone");
                cleanup.Add(wzGo);
                var wz = wzGo.AddComponent<WindZone>();
                wz.windMain = 2f;

                var treeGo = new GameObject("UnmeasuredTree");
                cleanup.Add(treeGo);
                var mr = treeGo.AddComponent<MeshRenderer>();
                var mpb = new MaterialPropertyBlock();
                mpb.SetVector("_UserColor", Vector4.one);
                mr.SetPropertyBlock(mpb);
                treeGo.AddComponent<Tree>();

                SpeedTreeWindSystem.PrepareSimpleWind(mr);
                Assert.True(mr.HasPropertyBlock());
                Assert.Null(SpeedTreeWindSystem.Apply(mr, null));
            }
            finally
            {
                DisposeAll(cleanup);
            }
        }
    }
}

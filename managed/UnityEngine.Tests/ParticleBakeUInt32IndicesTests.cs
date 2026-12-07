using System.Linq;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    // ParticleSystemRenderer.BakeMesh into a user mesh that already uses 32-bit indices. Documented
    // basis, Unity 6000.0:
    // https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Mesh-indexFormat.html
    //   "Changing indexFormat sets Mesh.subMeshCount to one and clears the index buffer."
    // A bake that picks the index format after writing its indices clears them again, so the baked
    // particle must keep its triangles. Only their presence is asserted: the baked mesh's index
    // format and its triangle order are not documented. No test uploads a mesh.
    public class ParticleBakeUInt32IndicesTests
    {
        [Fact]
        public void BakeMeshIntoUInt32MeshKeepsTheBakedTriangles()
        {
            var go = new GameObject("baked-particles");
            go.SetActive(false);
            var ps = go.AddComponent<ParticleSystem>();
            var main = ps.main;
            main.playOnAwake = false;
            main.startLifetime = 10f;
            main.startSpeed = 0f;
            main.startSize = 1f;
            var emission = ps.emission;
            emission.rateOverTime = 0f;
            var shape = ps.shape;
            shape.enabled = false;
            go.SetActive(true);
            // A camera at the origin looking down +Z, one billboard in front of it.
            var cameraObject = new GameObject("bake-camera");
            var mesh = new Mesh { indexFormat = IndexFormat.UInt32 };
            try
            {
                var camera = cameraObject.AddComponent<Camera>();
                ps.Emit(new ParticleSystem.EmitParams { position = new Vector3(0, 0, 5) }, 1);
                Assert.Equal(IndexFormat.UInt32, mesh.indexFormat);

                ps.GetComponent<ParticleSystemRenderer>().BakeMesh(mesh, camera, ParticleSystemBakeMeshOptions.Default);

                Assert.Equal(4, mesh.vertexCount);
                Assert.Equal(1, mesh.subMeshCount);
                Assert.Equal(MeshTopology.Triangles, mesh.GetTopology(0));
                Assert.Equal(6u, mesh.GetIndexCount(0));
                var triangles = mesh.triangles;
                Assert.Equal(6, triangles.Length);
                Assert.All(triangles, index => Assert.InRange(index, 0, 3));
                Assert.Equal(new[] { 0, 1, 2, 3 }, triangles.Distinct().OrderBy(index => index).ToArray());
            }
            finally
            {
                Object.DestroyImmediate(mesh);
                Object.DestroyImmediate(cameraObject);
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void BakeTrailsMeshSwitchesToUInt32Above65534VerticesOn6000AndPreserves65535OnUnmeasured()
        {
            static (IndexFormat fmt, int verts, uint indices, int tailLast) BakeRibbon(string release, int particles)
            {
                using var _ = TestRelease.Pin(release);
                var go = new GameObject("ribbon-idx-boundary");
                var camGo = new GameObject("ribbon-cam");
                var mesh = new Mesh();
                try
                {
                    camGo.transform.position = new Vector3(0f, 1f, -10f);
                    camGo.transform.LookAt(Vector3.zero, Vector3.up);
                    var cam = camGo.AddComponent<Camera>();
                    var ps = go.AddComponent<ParticleSystem>();
                    ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
                    var m = ps.main; m.playOnAwake = false; m.maxParticles = particles + 16; m.startLifetime = 1000f;
                    var e = ps.emission; e.enabled = false;
                    var tr = ps.trails; tr.enabled = true; tr.mode = ParticleSystemTrailMode.Ribbon;
                    tr.widthOverTrail = 0.25f; tr.sizeAffectsWidth = false;
                    var arr = new ParticleSystem.Particle[particles];
                    for (int i = 0; i < particles; i++)
                    {
                        arr[i] = new ParticleSystem.Particle
                        {
                            position = new Vector3(i * 0.01f, (i & 1) * 0.05f, 0f),
                            startLifetime = 1000f,
                            remainingLifetime = 1000f - i * 0.01f,
                            startSize = 0.25f,
                            startColor = new Color32(255, 255, 255, 255),
                            randomSeed = (uint)(2000 + i),
                        };
                    }
                    ps.SetParticles(arr, particles);
                    ps.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(mesh, cam, ParticleSystemBakeMeshOptions.Default);
                    var tris = mesh.triangles;
                    return (mesh.indexFormat, mesh.vertexCount, mesh.GetIndexCount(0), tris[tris.Length - 1]);
                }
                finally
                {
                    Object.DestroyImmediate(mesh);
                    Object.DestroyImmediate(camGo);
                    Object.DestroyImmediate(go);
                }
            }

            // Unity 6000.0.71f1 selects UInt16 at 65534 vertices and UInt32 at 65536 vertices
            // (tests/projects/particletrailsbake baketrails.large.ribbon.idx16 / idx32).
            var m16 = BakeRibbon(TestRelease.Measured, 32767);
            Assert.Equal(IndexFormat.UInt16, m16.fmt);
            Assert.Equal(65534, m16.verts);
            Assert.Equal(196596u, m16.indices);
            Assert.Equal(65533, m16.tailLast);

            var m32 = BakeRibbon(TestRelease.Measured, 32768);
            Assert.Equal(IndexFormat.UInt32, m32.fmt);
            Assert.Equal(65536, m32.verts);
            Assert.Equal(196602u, m32.indices);
            Assert.Equal(65535, m32.tailLast);

            // Verify Geometry.Index32 switches at >65534 on 6000.0 vs >65535 on unmeasured releases.
            var geom = new ParticleSystemRenderer.Geometry { VertexCount = 65535 };
            using (TestRelease.Pin(TestRelease.Measured))
                Assert.True(geom.Index32);
            using (TestRelease.Pin(TestRelease.Unmeasured))
                Assert.False(geom.Index32);
        }

        [Fact]
        public void BakeTrailsTextureBeyond256IndicesSizesAndReusesExactlyOn6000AndPreservesUnmeasured()
        {
            static (int n, int vw, int vh, int iw, int ih, float lastIdx) RunBake(string release, int particles, int maxParticles, bool prealloc16)
            {
                using var _ = TestRelease.Pin(release);
                var go = new GameObject("trails-tex-large");
                var camGo = new GameObject("trails-tex-cam");
                Texture2D vt = prealloc16 ? new Texture2D(36, 36, TextureFormat.RFloat, false) : null;
                Texture2D it = prealloc16 ? new Texture2D(16, 16, TextureFormat.RFloat, false) : null;
                try
                {
                    camGo.transform.position = new Vector3(0f, 1f, -10f);
                    camGo.transform.LookAt(Vector3.zero, Vector3.up);
                    var cam = camGo.AddComponent<Camera>();
                    var ps = go.AddComponent<ParticleSystem>();
                    ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
                    var m = ps.main; m.playOnAwake = false; m.maxParticles = maxParticles; m.startLifetime = 10f;
                    var e = ps.emission; e.enabled = false;
                    var tr = ps.trails; tr.enabled = true; tr.mode = ParticleSystemTrailMode.Ribbon;
                    tr.widthOverTrail = 0.25f; tr.sizeAffectsWidth = false;
                    var arr = new ParticleSystem.Particle[particles];
                    for (int i = 0; i < particles; i++)
                    {
                        arr[i] = new ParticleSystem.Particle
                        {
                            position = new Vector3(i * 0.1f, 0f, 0f),
                            startLifetime = 10f,
                            remainingLifetime = 10f - i * 0.05f,
                            startSize = 0.4f,
                            startColor = new Color32(255, 255, 255, 255),
                            randomSeed = (uint)(1800 + i),
                        };
                    }
                    ps.SetParticles(arr, particles);
                    int n = ps.GetComponent<ParticleSystemRenderer>().BakeTrailsTexture(ref vt, ref it, cam, ParticleSystemBakeTextureOptions.PerVertex);
                    var px = it.GetPixels();
                    return (n, vt.width, vt.height, it.width, it.height, px[n - 1].r);
                }
                finally
                {
                    if (vt != null) Object.DestroyImmediate(vt);
                    if (it != null) Object.DestroyImmediate(it);
                    Object.DestroyImmediate(camGo);
                    Object.DestroyImmediate(go);
                }
            }

            // >256 indices fresh bake: 60-particle Ribbon -> 354 indices, step-256 rounded to 512 -> 23x23 RFloat.
            var r354 = RunBake(TestRelease.Measured, 60, 64, prealloc16: false);
            Assert.Equal(354, r354.n);
            Assert.Equal((23, 23), (r354.iw, r354.ih));
            Assert.Equal(119f, r354.lastIdx);

            // Pre-allocated 16x16 (256 texels) stays 16x16 for 252 indices (buffer capacity 64 -> 192 <= 256),
            // even when maxParticles is 128 without growing the live buffer (tests/projects/particletrailsbake
            // baketex.trails.reuse.fit252_cap64 / fit252_cap128), and resizes for 258 indices (aligned 260 > 256).
            var fit = RunBake(TestRelease.Measured, 43, 64, prealloc16: true);
            Assert.Equal((252, 16, 16), (fit.n, fit.iw, fit.ih));
            var growIdx = RunBake(TestRelease.Measured, 44, 64, prealloc16: true);
            Assert.Equal((258, 23, 23), (growIdx.n, growIdx.iw, growIdx.ih));
            var fitCap = RunBake(TestRelease.Measured, 43, 128, prealloc16: true);
            Assert.Equal((252, 16, 16), (fitCap.n, fitCap.iw, fitCap.ih));

            // Unmeasured release keeps the unmeasured size calculation (CeilSqrt(257) = 17, resizes 16x16 -> 17x16).
            var unmeasuredCap = RunBake(TestRelease.Unmeasured, 43, 128, prealloc16: true);
            Assert.Equal((252, 17, 16), (unmeasuredCap.n, unmeasuredCap.iw, unmeasuredCap.ih));
            Assert.Equal(85f, unmeasuredCap.lastIdx);
        }
    }
}

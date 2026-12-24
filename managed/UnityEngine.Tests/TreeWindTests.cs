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

                // 4. Standalone Tree (windAsset == null) replaces root MPB with local-space _Wind (without scale),
                // leaves HasPropertyBlock == true, clears _UserColor, reuses the box without aliasing snapshots,
                // ignores non-mesh renderers, and clears _UserColor even with zero wind.
                var treeGo = new GameObject("StandaloneTree");
                cleanup.Add(treeGo);
                treeGo.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
                treeGo.transform.localScale = new Vector3(2f, 3f, 4f);
                var mr = treeGo.AddComponent<MeshRenderer>();
                var mpb = new MaterialPropertyBlock();
                mpb.SetVector("_UserColor", Vector4.one);
                mr.SetPropertyBlock(mpb);
                Assert.True(mr.HasPropertyBlock());
                var treeComp = treeGo.AddComponent<Tree>();

                SpeedTreeWindSystem.PrepareSimpleWind(mr);
                Assert.True(mr.HasPropertyBlock());
                var snap1 = new MaterialPropertyBlock();
                mr.GetPropertyBlock(snap1);
                Assert.Equal(Vector4.zero, snap1.GetVector("_UserColor"));
                var w = snap1.GetVector("_Wind");
                // World (1.2, 0, 1.6) rotated -90 deg Y -> (-1.6, 0, 1.2).
                AssertClose(-1.6f, w.x);
                AssertClose(0f, w.y, 1e-4f);
                AssertClose(1.2f, w.z);
                AssertClose(0.6f, w.w);
                object boxRef1 = treeComp.SimpleWindBox();

                // Second call with changed wind reuses the same box without mutating snap1.
                diag.windMain = 4f;
                SpeedTreeWindSystem.PrepareSimpleWind(mr);
                Assert.Same(boxRef1, treeComp.SimpleWindBox());
                var snap2 = new MaterialPropertyBlock();
                mr.GetPropertyBlock(snap2);
                AssertClose(-3.2f, snap2.GetVector("_Wind").x);
                AssertClose(-1.6f, snap1.GetVector("_Wind").x);

                // Non-MeshRenderer renderers (LineRenderer, SkinnedMeshRenderer) on a GameObject with Tree are not modified by PrepareSimpleWind.
                var lineGo = new GameObject("LineWithTree");
                cleanup.Add(lineGo);
                var lr = lineGo.AddComponent<LineRenderer>();
                var lineMpb = new MaterialPropertyBlock();
                lineMpb.SetVector("_UserColor", Vector4.one);
                lr.SetPropertyBlock(lineMpb);
                lineGo.AddComponent<Tree>();
                SpeedTreeWindSystem.PrepareSimpleWind(lr);
                var lineSnap = new MaterialPropertyBlock();
                lr.GetPropertyBlock(lineSnap);
                Assert.Equal(Vector4.one, lineSnap.GetVector("_UserColor"));

                var skinnedGo = new GameObject("SkinnedWithTree");
                cleanup.Add(skinnedGo);
                var smr = skinnedGo.AddComponent<SkinnedMeshRenderer>();
                var smrMpb = new MaterialPropertyBlock();
                smrMpb.SetVector("_UserColor", Vector4.one);
                smr.SetPropertyBlock(smrMpb);
                skinnedGo.AddComponent<Tree>();
                SpeedTreeWindSystem.PrepareSimpleWind(smr);
                var smrSnap = new MaterialPropertyBlock();
                smr.GetPropertyBlock(smrSnap);
                Assert.Equal(Vector4.one, smrSnap.GetVector("_UserColor"));
                // Normal MPB stores Vector4 unboxed in m_Entries and copies via GetPropertyBlock with zero boxing allocations.
                int userColorId = Shader.PropertyToID("_UserColor");
                Assert.Equal(Vector4.one, smrSnap.GetVector(userColorId));
                long beforeSnapAlloc = GC.GetAllocatedBytesForCurrentThread();
                smr.GetPropertyBlock(smrSnap);
                Assert.Equal(0L, GC.GetAllocatedBytesForCurrentThread() - beforeSnapAlloc);
                Assert.Equal(smrMpb.m_Values[userColorId], smrSnap.m_Values[userColorId]);

                // Zero wind zones still clears user MPB and keeps HasPropertyBlock == true with _Wind = 0.
                Object.DestroyImmediate(diagGo);
                var mpbZero = new MaterialPropertyBlock();
                mpbZero.SetVector("_UserColor", Vector4.one);
                mr.SetPropertyBlock(mpbZero);
                SpeedTreeWindSystem.PrepareSimpleWind(mr);
                Assert.True(mr.HasPropertyBlock());
                var snapZero = new MaterialPropertyBlock();
                mr.GetPropertyBlock(snapZero);
                Assert.Equal(Vector4.zero, snapZero.GetVector("_UserColor"));
                Assert.Equal(Vector4.zero, snapZero.GetVector("_Wind"));

                // 5. FadeAt smoothstep control: 1 before start, 0.84375 at t=0.75, 0.5 at midpoint, 0.15625 at t=0.25, 0 past end.
                AssertClose(1f, TerrainRenderer.FadeAt(40f, 50f, 10f), 1e-4f);
                AssertClose(0.84375f, TerrainRenderer.FadeAt(52.5f, 50f, 10f), 1e-4f);
                AssertClose(0.5f, TerrainRenderer.FadeAt(55f, 50f, 10f), 1e-4f);
                AssertClose(0.15625f, TerrainRenderer.FadeAt(57.5f, 50f, 10f), 1e-4f);
                AssertClose(0f, TerrainRenderer.FadeAt(60f, 50f, 10f), 1e-4f);
            }
            finally
            {
                DisposeAll(cleanup);
            }
        }

        sealed class CapturingLogHandler : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Entries = new();
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
                => Entries.Add((logType, string.Format(format, args)));
            public void LogException(Exception exception, Object context)
                => Entries.Add((LogType.Exception, exception.Message));
        }

        [Fact]
        public void LegacyTerrainTreeWindWarningAndFallbackRespectReleaseFamily()
        {
            var cleanup = new List<Object>();
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            Unbound.Runtime.ShaderPassInfo.ResetForTests();
            Unbound.Runtime.ShaderPassInfo.s_CallForTests = name =>
                name == "Hidden/BlitCopy"
                    ? "{\"shader\":\"Hidden/BlitCopy\",\"found\":true,\"known\":true,\"tags\":{},\"dependencies\":{\"BillboardShader\":\"Hidden/BlitCopy\"},\"passes\":[]}"
                    : "{\"shader\":\"" + name + "\",\"found\":true,\"known\":true,\"tags\":{},\"dependencies\":{},\"passes\":[]}";
            try
            {
                var wzGo = new GameObject("TerrainWindZone");
                cleanup.Add(wzGo);
                var wz = wzGo.AddComponent<WindZone>();
                wz.mode = WindZoneMode.Directional;
                wz.windMain = 2f;
                wz.windTurbulence = 0.6f;
                wz.windPulseMagnitude = 0f;

                var prefab = new GameObject("LegacyTreePrefab");
                cleanup.Add(prefab);
                prefab.m_IsPrefabAsset = true;
                var mf = prefab.AddComponent<MeshFilter>();
                var mesh = new Mesh { name = "LegacyQuad" };
                cleanup.Add(mesh);
                mesh.vertices = new[] { new Vector3(-1f, 2f, 0f), new Vector3(1f, 2f, 0f), new Vector3(-1f, 10f, 0f), new Vector3(1f, 10f, 0f) };
                mesh.triangles = new[] { 0, 2, 1, 1, 2, 3 };
                mesh.RecalculateBounds();
                mf.sharedMesh = mesh;
                var mr = prefab.AddComponent<MeshRenderer>();
                var shader = Shader.Find("Hidden/BlitCopy");
                var mat = new Material(shader);
                cleanup.Add(mat);
                mr.sharedMaterial = mat;

                var td = new TerrainData();
                cleanup.Add(td);
                td.size = new Vector3(100f, 10f, 100f);
                td.treePrototypes = new[] { new TreePrototype { prefab = prefab, bendFactor = 1f } };
                // Include negative widthScale/heightScale to exercise Mathf.Abs extents guard.
                td.SetTreeInstances(new[]
                {
                    new TreeInstance
                    {
                        position = new Vector3(0.5f, 0f, 0.5f),
                        widthScale = -1f,
                        heightScale = -1f,
                        color = Color.white,
                        lightmapColor = Color.white,
                        prototypeIndex = 0,
                    },
                }, false);

                var camGo = new GameObject("TreeTestCam");
                cleanup.Add(camGo);
                camGo.transform.position = new Vector3(50f, 2f, 40f);
                var cam = camGo.AddComponent<Camera>();
                var camCtx = new Unbound.Runtime.FrameBuilder.CameraContext
                {
                    Camera = cam,
                    Position = camGo.transform.position,
                    Forward = Vector3.forward,
                };

                // Measured release (6000.0): no wind warning, non-identity bend matrix, non-zero _Wind, reusable boxes,
                // and negative widthScale/heightScale matches positive scale under a spherical WindZone.
                using (TestRelease.Pin(TestRelease.Measured))
                {
                    TerrainRenderer.s_Warned.Clear();
                    capture.Entries.Clear();
                    var terGo = Terrain.CreateTerrainGameObject(td);
                    cleanup.Add(terGo);
                    var ter = terGo.GetComponent<Terrain>();
                    var tr = TerrainRenderer.For(ter);
                    var draws = new List<Unbound.Runtime.FrameBuilder.DrawItem>();
                    tr.CollectTrees(ter, td, camCtx, draws);
                    Assert.DoesNotContain(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("wind", StringComparison.OrdinalIgnoreCase));
                    var item = Assert.Single(draws);
                    var bend = Assert.IsType<Matrix4x4>(item.Properties[Shader.PropertyToID("_TerrainEngineBendTree")]);
                    var wind = Assert.IsType<Vector4>(item.Properties[Shader.PropertyToID("_Wind")]);
                    Assert.NotEqual(Matrix4x4.identity, bend);
                    AssertClose(2f, wind.z);
                    AssertClose(0.6f, wind.w);

                    // Second draw reuses the same boxed Matrix4x4 and Vector4 objects (zero per-frame boxing).
                    object bendBox1 = item.Properties[Shader.PropertyToID("_TerrainEngineBendTree")];
                    object windBox1 = item.Properties[Shader.PropertyToID("_Wind")];
                    wz.windMain = 3f;
                    draws.Clear();
                    tr.CollectTrees(ter, td, camCtx, draws);
                    var item2 = Assert.Single(draws);
                    Assert.Same(bendBox1, item2.Properties[Shader.PropertyToID("_TerrainEngineBendTree")]);
                    Assert.Same(windBox1, item2.Properties[Shader.PropertyToID("_Wind")]);
                    AssertClose(3f, ((Vector4)windBox1).z);

                    // Spherical WindZone at (47, 0, 46) with radius 10 reads worldBounds.extents in
                    // SqrDistanceUnchecked and target.y; negative scale must yield the exact same _Wind as positive scale.
                    wz.mode = WindZoneMode.Spherical;
                    wz.transform.position = new Vector3(47f, 0f, 46f);
                    wz.radius = 10f;
                    wz.windMain = 3f;
                    wz.windTurbulence = 0.5f;
                    wz.windPulseMagnitude = 0f;
                    draws.Clear();
                    tr.CollectTrees(ter, td, camCtx, draws);
                    var negSphWind = Assert.IsType<Vector4>(Assert.Single(draws).Properties[Shader.PropertyToID("_Wind")]);

                    var tdPos = new TerrainData();
                    cleanup.Add(tdPos);
                    tdPos.size = new Vector3(100f, 10f, 100f);
                    tdPos.treePrototypes = new[] { new TreePrototype { prefab = prefab, bendFactor = 1f } };
                    tdPos.SetTreeInstances(new[]
                    {
                        new TreeInstance
                        {
                            position = new Vector3(0.5f, 0f, 0.5f),
                            widthScale = 1f,
                            heightScale = 1f,
                            color = Color.white,
                            lightmapColor = Color.white,
                            prototypeIndex = 0,
                        },
                    }, false);
                    var terPosGo = Terrain.CreateTerrainGameObject(tdPos);
                    cleanup.Add(terPosGo);
                    var terPos = terPosGo.GetComponent<Terrain>();
                    var trPos = TerrainRenderer.For(terPos);
                    draws.Clear();
                    trPos.CollectTrees(terPos, tdPos, camCtx, draws);
                    var posSphWind = Assert.IsType<Vector4>(Assert.Single(draws).Properties[Shader.PropertyToID("_Wind")]);
                    AssertClose(posSphWind.x, negSphWind.x);
                    AssertClose(posSphWind.y, negSphWind.y);
                    AssertClose(posSphWind.z, negSphWind.z);
                    AssertClose(posSphWind.w, negSphWind.w);
                    Assert.True(negSphWind.y > 0.2f);
                    wz.mode = WindZoneMode.Directional;
                }

                // Unmeasured release (6000.3): logs the unbent wind warning and draws with identity bend & zero wind.
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    TerrainRenderer.s_Warned.Clear();
                    capture.Entries.Clear();
                    var terGo = Terrain.CreateTerrainGameObject(td);
                    cleanup.Add(terGo);
                    var ter = terGo.GetComponent<Terrain>();
                    var tr = TerrainRenderer.For(ter);
                    var draws = new List<Unbound.Runtime.FrameBuilder.DrawItem>();
                    tr.CollectTrees(ter, td, camCtx, draws);
                    Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("not bent by wind zones", StringComparison.Ordinal));
                    var item = Assert.Single(draws);
                    Assert.Equal(Matrix4x4.identity, Assert.IsType<Matrix4x4>(item.Properties[Shader.PropertyToID("_TerrainEngineBendTree")]));
                    Assert.Equal(Vector4.zero, Assert.IsType<Vector4>(item.Properties[Shader.PropertyToID("_Wind")]));
                }
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                TerrainRenderer.s_Warned.Clear();
                Unbound.Runtime.ShaderPassInfo.ResetForTests();
                DisposeAll(cleanup);
            }
        }

        [Fact]
        public void UnmeasuredReleaseLeavesStandaloneTreePropertiesAndMpbUntouched()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            var cleanup = new List<Object>();
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            const string key = "UnityEngine.Tree._Wind";
            Unbound.Runtime.Stubs.Forget(key);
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
                Assert.Contains(capture.Entries, e => e.Message.Contains(key, StringComparison.Ordinal));
                Assert.True(mr.HasPropertyBlock());
                var snap = new MaterialPropertyBlock();
                mr.GetPropertyBlock(snap);
                Assert.Equal(Vector4.one, snap.GetVector("_UserColor"));
                Assert.Equal(Vector4.zero, snap.GetVector("_Wind"));
                Assert.Null(SpeedTreeWindSystem.Apply(mr, null));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Unbound.Runtime.Stubs.Forget(key);
                DisposeAll(cleanup);
            }
        }
    }
}

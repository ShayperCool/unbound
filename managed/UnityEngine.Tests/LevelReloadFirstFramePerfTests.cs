using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;
using Xunit;
using Object = UnityEngine.Object;

namespace Unbound.Tests
{
    /// <summary>Regression tests and controls for per-level reload first-frame optimizations:
    /// mobile single-scene unload deferral, zero-rehydration/filtered static batching + fast
    /// chunk transform parity, and stable-key / shared-face automatic skybox caching.</summary>
    [Collection("RenderSettings state")]
    public sealed class LevelReloadFirstFramePerfTests
    {
        sealed class DummyPipeline : RenderPipeline
        {
            protected override void Render(ScriptableRenderContext context, Camera[] cameras) { }
        }

        sealed class DummyPipelineAsset : RenderPipelineAsset
        {
            protected override RenderPipeline CreatePipeline() => new DummyPipeline();
        }

        static Mesh MakeTriangleMesh(string name, Vector3 offset = default)
        {
            var m = new Mesh { name = name };
            m.vertices = new[]
            {
                new Vector3(0f, 0f, 0f) + offset,
                new Vector3(1f, 0f, 0f) + offset,
                new Vector3(0f, 1f, 0f) + offset,
            };
            m.normals = new[] { Vector3.forward, Vector3.forward, Vector3.forward };
            m.tangents = new[]
            {
                new Vector4(1f, 0f, 0f, 1f),
                new Vector4(1f, 0f, 0f, -1f),
                new Vector4(1f, 0f, 0f, 1f),
            };
            m.uv = new[] { new Vector2(0f, 0f), new Vector2(1f, 0f), new Vector2(0f, 1f) };
            m.uv2 = new[] { new Vector2(0.1f, 0.2f), new Vector2(0.5f, 0.2f), new Vector2(0.1f, 0.6f) };
            m.triangles = new[] { 0, 1, 2 };
            return m;
        }

        static Mesh MakeDeferredTriangleMesh(string name, bool readable = false)
        {
            var m = new Mesh { name = name };
            m.m_DeferredModel = true;
            m.m_ModelGuid = "defe0000000000000000000000000001";
            m.m_DeferredVertexCount = 3;
            m.m_DeferredChannels = (1 << 0) | (1 << 1) | (1 << 4);
            m.m_SubMeshes.Clear();
            m.m_SubMeshes.Add(new Mesh.SubMesh
            {
                Topology = MeshTopology.Triangles,
                DeferredIndexCount = 3,
                FirstVertex = 0,
                VertexCount = 3,
            });
            m.SetReadableQuietly(readable);
            return m;
        }

        static GameObject MakeBatchingStaticObject(string name, Mesh mesh, Material mat, Vector3 pos)
        {
            var go = new GameObject(name);
            go.m_StaticEditorFlags = 4u; // BatchingStatic
            go.transform.position = pos;
            var mf = go.AddComponent<MeshFilter>();
            mf.sharedMesh = mesh;
            var mr = go.AddComponent<MeshRenderer>();
            mr.sharedMaterial = mat;
            return go;
        }

        static void PopulateHydratedTriangle(Mesh m)
        {
            m.m_Vertices = new[]
            {
                new Vector3(0f, 0f, 0f),
                new Vector3(1f, 0f, 0f),
                new Vector3(0f, 1f, 0f),
            };
            m.m_Normals = new[] { Vector3.forward, Vector3.forward, Vector3.forward };
            m.m_UVs[0] = new[] { new Vector4(0f, 0f, 0f, 0f), new Vector4(1f, 0f, 0f, 0f), new Vector4(0f, 1f, 0f, 0f) };
            m.m_UVDimensions[0] = 2;
            m.m_SubMeshes.Clear();
            m.m_SubMeshes.Add(new Mesh.SubMesh
            {
                Topology = MeshTopology.Triangles,
                Indices = new[] { 0, 1, 2 },
            });
        }

        // ------------------------------------------------------------------
        // Fix 1: SceneOperationQueue mobile single-load unload deferral
        // ------------------------------------------------------------------

        [Fact]
        public void SceneOperationQueue_MobileSingleLoadDefersUnloadUnusedToNextFrame_UnlessPressuredOrDesktop()
        {
            string prevRelease = ProjectInfo.UnityVersion;
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            var prevPressure = Resources.MobileUnloadPressureOverride;
            try
            {
                ProjectInfo.UnityVersion = "6000.0.71f1";

                // Case A: Mobile low-pressure LoadScene defers UnloadUnused from ForcedFrame (1)
                // to the following frame (2) so Start/Update/first render avoid a same-frame hitch.
                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsIosPlayer = false;
                Resources.MobileUnloadPressureOverride = () => false;
                {
                    var events = new List<string>();
                    var queue = new SceneOperationQueue(() => 0.0);
                    var load = new AsyncOperation();
                    var unload = new AsyncOperation();
                    queue.Enqueue(load, null, () => events.Add("load"), SceneOperationQueue.Kind.Load, async: false, frame: 0);
                    queue.EnqueueAfterLast(unload, () => events.Add("unload"), SceneOperationQueue.Kind.UnloadUnused, frame: 0);

                    queue.Prepare(1);
                    queue.Process(1);
                    Assert.True(load.isDone);
                    Assert.False(unload.isDone);
                    Assert.Equal(new[] { "load" }, events);

                    queue.Prepare(2);
                    queue.Process(2);
                    Assert.True(unload.isDone);
                    Assert.Equal(new[] { "load", "unload" }, events);
                }

                // Case B (Control): Mobile under memory pressure keeps UnloadUnused forced on frame 1.
                Resources.MobileUnloadPressureOverride = () => true;
                {
                    var events = new List<string>();
                    var queue = new SceneOperationQueue(() => 0.0);
                    var load = new AsyncOperation();
                    var unload = new AsyncOperation();
                    queue.Enqueue(load, null, () => events.Add("load"), SceneOperationQueue.Kind.Load, async: false, frame: 0);
                    queue.EnqueueAfterLast(unload, () => events.Add("unload"), SceneOperationQueue.Kind.UnloadUnused, frame: 0);

                    queue.Prepare(1);
                    queue.Process(1);
                    Assert.True(load.isDone);
                    Assert.True(unload.isDone);
                    Assert.Equal(new[] { "load", "unload" }, events);
                }

                // Case C (Control): Desktop/Editor keeps UnloadUnused forced on frame 1.
                ProjectInfo.IsAndroidPlayer = false;
                Resources.MobileUnloadPressureOverride = () => false;
                {
                    var events = new List<string>();
                    var queue = new SceneOperationQueue(() => 0.0);
                    var load = new AsyncOperation();
                    var unload = new AsyncOperation();
                    queue.Enqueue(load, null, () => events.Add("load"), SceneOperationQueue.Kind.Load, async: false, frame: 0);
                    queue.EnqueueAfterLast(unload, () => events.Add("unload"), SceneOperationQueue.Kind.UnloadUnused, frame: 0);

                    queue.Prepare(1);
                    queue.Process(1);
                    Assert.True(load.isDone);
                    Assert.True(unload.isDone);
                    Assert.Equal(new[] { "load", "unload" }, events);
                }

                // Case D (Ordering control): A second LoadScene queued during frame 1 forces the
                // deferred UnloadUnused to run strictly before the second load on frame 2.
                ProjectInfo.IsAndroidPlayer = true;
                Resources.MobileUnloadPressureOverride = () => false;
                {
                    var events = new List<string>();
                    var queue = new SceneOperationQueue(() => 0.0);
                    var load1 = new AsyncOperation();
                    var unload1 = new AsyncOperation();
                    queue.Enqueue(load1, null, () => events.Add("load1"), SceneOperationQueue.Kind.Load, async: false, frame: 0);
                    queue.EnqueueAfterLast(unload1, () => events.Add("unload1"), SceneOperationQueue.Kind.UnloadUnused, frame: 0);

                    queue.Prepare(1);
                    queue.Process(1);
                    Assert.True(load1.isDone);
                    Assert.False(unload1.isDone);

                    var load2 = new AsyncOperation();
                    queue.Enqueue(load2, null, () => events.Add("load2"), SceneOperationQueue.Kind.Load, async: false, frame: 1);

                    queue.Prepare(2);
                    queue.Process(2);
                    Assert.True(unload1.isDone);
                    Assert.True(load2.isDone);
                    Assert.Equal(new[] { "load1", "unload1", "load2" }, events);
                }

                // Case E (Barrier control): A same-frame high-priority async request queued behind
                // a mobile low-pressure LoadScene must NOT leapfrog the deferred UnloadUnused barrier
                // via SortEligible on frame 1; unload completes first on frame 2, then the asset.
                ProjectInfo.IsAndroidPlayer = true;
                Resources.MobileUnloadPressureOverride = () => false;
                {
                    var events = new List<string>();
                    var queue = new SceneOperationQueue(() => 0.0);
                    var load = new AsyncOperation();
                    var unload = new AsyncOperation();
                    var hiPrioAsset = new AsyncOperation();
                    queue.Enqueue(load, null, () => events.Add("load"), SceneOperationQueue.Kind.Load, async: false, frame: 0);
                    queue.EnqueueAfterLast(unload, () => events.Add("unload"), SceneOperationQueue.Kind.UnloadUnused, frame: 0);
                    queue.Enqueue(hiPrioAsset, null, () => events.Add("hiPrioAsset"), SceneOperationQueue.Kind.Asset, async: true, frame: 0);
                    hiPrioAsset.priority = 10;

                    queue.Prepare(1);
                    queue.Process(1);
                    Assert.True(load.isDone);
                    Assert.False(unload.isDone);
                    Assert.False(hiPrioAsset.isDone);
                    Assert.Equal(new[] { "load" }, events);

                    queue.Prepare(2);
                    queue.Process(2);
                    Assert.True(unload.isDone);
                    Assert.False(hiPrioAsset.isDone);
                    Assert.Equal(new[] { "load", "unload" }, events);

                    queue.Prepare(3);
                    queue.Process(3);
                    Assert.True(hiPrioAsset.isDone);
                    Assert.Equal(new[] { "load", "unload", "hiPrioAsset" }, events);
                }
            }
            finally
            {
                Resources.MobileUnloadPressureOverride = prevPressure;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
                ProjectInfo.UnityVersion = prevRelease;
            }
        }

        // ------------------------------------------------------------------
        // Fix 2: StaticBatching zero-rehydration, filtering & BuildChunk parity
        // ------------------------------------------------------------------

        [Fact]
        public void StaticBatching_MobileBuiltinRpSkipsDeferredMeshHydration_WhileCombiningNonDeferredAndExplicitCombine()
        {
            bool prevPlay = EditorSession.IsPlaying;
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            var prevRp = GraphicsSettings.defaultRenderPipeline;
            var prevHydrator = Mesh.DeferredMeshHydrator;
            var created = new List<Object>();
            try
            {
                EditorSession.IsPlaying = true;
                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsIosPlayer = false;
                ProjectInfo.IsDesktopPlayer = false;
                GraphicsSettings.defaultRenderPipeline = null;

                int hydratorCalls = 0;
                Mesh.DeferredMeshHydrator = m =>
                {
                    hydratorCalls++;
                    PopulateHydratedTriangle(m);
                    return true;
                };

                var sharedMat = new Material { name = "SharedBuiltinMat" };
                created.Add(sharedMat);
                var deferredMesh = MakeDeferredTriangleMesh("DeferredPropMesh", readable: false);
                created.Add(deferredMesh);
                var go1 = MakeBatchingStaticObject("DefA", deferredMesh, sharedMat, new Vector3(0f, 0f, 0f));
                var go2 = MakeBatchingStaticObject("DefB", deferredMesh, sharedMat, new Vector3(2f, 0f, 0f));
                created.Add(go1);
                created.Add(go2);

                StaticBatchingUtility.ResetDomainState();
                StaticBatchingUtility.CombineSceneStaticIfNeeded();
                Assert.Equal(0, hydratorCalls);
                Assert.False(go1.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.False(go2.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.Equal(0, StaticBatchingUtility.SceneCombinedMeshCount);

                // Control A: Non-deferred meshes on mobile Built-in RP still combine normally.
                var inMemMesh = MakeTriangleMesh("InMemPropMesh");
                created.Add(inMemMesh);
                var memMat = new Material { name = "InMemMat" };
                created.Add(memMat);
                var go3 = MakeBatchingStaticObject("MemA", inMemMesh, memMat, new Vector3(4f, 0f, 0f));
                var go4 = MakeBatchingStaticObject("MemB", inMemMesh, memMat, new Vector3(6f, 0f, 0f));
                created.Add(go3);
                created.Add(go4);

                StaticBatchingUtility.ResetDomainState();
                StaticBatchingUtility.CombineSceneStaticIfNeeded();
                Assert.Equal(0, hydratorCalls);
                Assert.True(go3.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.True(go4.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.False(go1.GetComponent<MeshRenderer>().isPartOfStaticBatch);

                // Control B: Desktop Built-in RP still hydrates and combines deferred meshes.
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsDesktopPlayer = true;
                var goDesktop1 = MakeBatchingStaticObject("DeskDefA", deferredMesh, sharedMat, new Vector3(12f, 0f, 0f));
                var goDesktop2 = MakeBatchingStaticObject("DeskDefB", deferredMesh, sharedMat, new Vector3(14f, 0f, 0f));
                created.Add(goDesktop1);
                created.Add(goDesktop2);
                StaticBatchingUtility.ResetDomainState();
                StaticBatchingUtility.CombineSceneStaticIfNeeded();
                Assert.Equal(1, hydratorCalls);
                Assert.True(goDesktop1.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.True(goDesktop2.GetComponent<MeshRenderer>().isPartOfStaticBatch);

                // Control C: Explicit StaticBatchingUtility.Combine on mobile Built-in RP still
                // hydrates and combines readable deferred meshes.
                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsDesktopPlayer = false;
                var explicitMesh = MakeDeferredTriangleMesh("ExplicitDeferredMesh", readable: true);
                created.Add(explicitMesh);
                var go5 = MakeBatchingStaticObject("ExpA", explicitMesh, sharedMat, new Vector3(8f, 0f, 0f));
                var go6 = MakeBatchingStaticObject("ExpB", explicitMesh, sharedMat, new Vector3(10f, 0f, 0f));
                created.Add(go5);
                created.Add(go6);
                int beforeExplicit = hydratorCalls;
                StaticBatchingUtility.Combine(new[] { go5, go6 }, staticBatchRoot: null);
                Assert.Equal(beforeExplicit + 1, hydratorCalls);
                Assert.True(go5.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.True(go6.GetComponent<MeshRenderer>().isPartOfStaticBatch);
            }
            finally
            {
                StaticBatchingUtility.ResetDomainState();
                foreach (var obj in created)
                    if (obj != null && !obj.m_Destroyed) Object.DestroyImmediate(obj);
                Mesh.DeferredMeshHydrator = prevHydrator;
                GraphicsSettings.defaultRenderPipeline = prevRp;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                EditorSession.IsPlaying = prevPlay;
            }
        }

        [Fact]
        public void StaticBatching_AutomaticSceneCombineSkipsSingletonMaterials_AndMobileSrpSkipsGpuInstancedGroups()
        {
            bool prevPlay = EditorSession.IsPlaying;
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            var prevRp = GraphicsSettings.defaultRenderPipeline;
            var prevHydrator = Mesh.DeferredMeshHydrator;
            var created = new List<Object>();
            try
            {
                EditorSession.IsPlaying = true;
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                ProjectInfo.IsDesktopPlayer = true;
                GraphicsSettings.defaultRenderPipeline = null;

                int hydratorCalls = 0;
                Mesh.DeferredMeshHydrator = m =>
                {
                    hydratorCalls++;
                    PopulateHydratedTriangle(m);
                    return true;
                };

                // 1. Singleton-material filtering: C has a unique material and deferred mesh;
                //    A & B share matShared; D is multi-submesh with unique submesh 0 and shared
                //    submesh 1 (matShared) so D MUST remain in the batch while C is dropped unhydrated.
                var matShared = new Material { name = "SharedPairMat" };
                var matUnique = new Material { name = "UniqueSingletonMat" };
                var matMultiOnly = new Material { name = "MultiSub0UniqueMat" };
                var pairMesh = MakeTriangleMesh("PairMesh");
                var singletonDeferred = MakeDeferredTriangleMesh("SingletonDeferredMesh");
                var multiSubMesh = new Mesh { name = "MultiSubMesh" };
                multiSubMesh.vertices = new[]
                {
                    new Vector3(0f, 0f, 0f), new Vector3(1f, 0f, 0f), new Vector3(0f, 1f, 0f),
                    new Vector3(0f, 0f, 1f), new Vector3(1f, 0f, 1f), new Vector3(0f, 1f, 1f),
                };
                multiSubMesh.normals = new[]
                {
                    Vector3.forward, Vector3.forward, Vector3.forward,
                    Vector3.forward, Vector3.forward, Vector3.forward,
                };
                multiSubMesh.uv = new[]
                {
                    Vector2.zero, Vector2.right, Vector2.up,
                    Vector2.zero, Vector2.right, Vector2.up,
                };
                multiSubMesh.uv2 = new[]
                {
                    Vector2.zero, Vector2.right, Vector2.up,
                    Vector2.zero, Vector2.right, Vector2.up,
                };
                multiSubMesh.tangents = new[]
                {
                    new Vector4(1f, 0f, 0f, 1f), new Vector4(1f, 0f, 0f, 1f), new Vector4(1f, 0f, 0f, 1f),
                    new Vector4(1f, 0f, 0f, 1f), new Vector4(1f, 0f, 0f, 1f), new Vector4(1f, 0f, 0f, 1f),
                };
                multiSubMesh.subMeshCount = 2;
                multiSubMesh.SetTriangles(new[] { 0, 1, 2 }, 0);
                multiSubMesh.SetTriangles(new[] { 3, 4, 5 }, 1);
                created.AddRange(new Object[] { matShared, matUnique, matMultiOnly, pairMesh, singletonDeferred, multiSubMesh });

                var goA = MakeBatchingStaticObject("PairA", pairMesh, matShared, Vector3.zero);
                var goB = MakeBatchingStaticObject("PairB", pairMesh, matShared, new Vector3(2f, 0f, 0f));
                var goC = MakeBatchingStaticObject("SingletonC", singletonDeferred, matUnique, new Vector3(4f, 0f, 0f));
                var goD = new GameObject("MultiSubD") { m_StaticEditorFlags = 4u };
                goD.transform.position = new Vector3(6f, 0f, 0f);
                goD.AddComponent<MeshFilter>().sharedMesh = multiSubMesh;
                goD.AddComponent<MeshRenderer>().sharedMaterials = new[] { matMultiOnly, matShared };
                created.AddRange(new Object[] { goA, goB, goC, goD });

                StaticBatchingUtility.ResetDomainState();
                StaticBatchingUtility.CombineSceneStaticIfNeeded();
                Assert.Equal(0, hydratorCalls);
                Assert.True(goA.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.True(goB.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.True(goD.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.False(goC.GetComponent<MeshRenderer>().isPartOfStaticBatch);

                // Clean up part 1 before part 2.
                StaticBatchingUtility.ResetDomainState();
                Object.DestroyImmediate(goA);
                Object.DestroyImmediate(goB);
                Object.DestroyImmediate(goC);
                Object.DestroyImmediate(goD);

                // 2. Mobile SRP GPU-instanced skip: identical (mesh, material) groups with
                //    enableInstancing=true AND an instancing-capable shader skip CPU combining &
                //    hydration on Android SRP, whereas enableInstancing=false OR a shader without
                //    instancing support (SupportsInstancingFast() == false) DOES combine.
                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsDesktopPlayer = false;
                var rpAsset = new DummyPipelineAsset();
                var instShader = UnityEditor.ShaderUtil.CreateShaderAsset(
                    "Shader \"Tests/SrpAutoInst\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } HLSLPROGRAM\n#pragma vertex v\n#pragma fragment f\n#pragma multi_compile_instancing\nENDHLSL } } }");
                var noInstShader = UnityEditor.ShaderUtil.CreateShaderAsset(
                    "Shader \"Tests/SrpNoAutoInst\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } HLSLPROGRAM\n#pragma vertex v\n#pragma fragment f\nENDHLSL } } }");
                created.AddRange(new Object[] { rpAsset, instShader, noInstShader });
                GraphicsSettings.defaultRenderPipeline = rpAsset;

                Assert.True(instShader.SupportsInstancingFast());
                Assert.False(noInstShader.SupportsInstancingFast());

                var instMat = new Material(instShader) { name = "InstancedSrpMat", enableInstancing = true };
                var nonInstMat = new Material(instShader) { name = "NonInstancedSrpMat", enableInstancing = false };
                var unsupportedInstMat = new Material(noInstShader) { name = "UnsupportedInstSrpMat", enableInstancing = true };
                var instDeferred = MakeDeferredTriangleMesh("InstancedDeferredMesh");
                var nonInstDeferred = MakeDeferredTriangleMesh("NonInstancedDeferredMesh");
                var unsupportedInstDeferred = MakeDeferredTriangleMesh("UnsupportedInstDeferredMesh");
                created.AddRange(new Object[] { instMat, nonInstMat, unsupportedInstMat, instDeferred, nonInstDeferred, unsupportedInstDeferred });

                var inst1 = MakeBatchingStaticObject("Inst1", instDeferred, instMat, new Vector3(0f, 0f, 0f));
                var inst2 = MakeBatchingStaticObject("Inst2", instDeferred, instMat, new Vector3(3f, 0f, 0f));
                var nonInst1 = MakeBatchingStaticObject("NonInst1", nonInstDeferred, nonInstMat, new Vector3(6f, 0f, 0f));
                var nonInst2 = MakeBatchingStaticObject("NonInst2", nonInstDeferred, nonInstMat, new Vector3(9f, 0f, 0f));
                var unsup1 = MakeBatchingStaticObject("Unsup1", unsupportedInstDeferred, unsupportedInstMat, new Vector3(12f, 0f, 0f));
                var unsup2 = MakeBatchingStaticObject("Unsup2", unsupportedInstDeferred, unsupportedInstMat, new Vector3(15f, 0f, 0f));
                created.AddRange(new Object[] { inst1, inst2, nonInst1, nonInst2, unsup1, unsup2 });

                hydratorCalls = 0;
                StaticBatchingUtility.ResetDomainState();
                StaticBatchingUtility.CombineSceneStaticIfNeeded();

                Assert.Equal(2, hydratorCalls); // nonInstDeferred + unsupportedInstDeferred hydrated; instDeferred stayed deferred.
                Assert.True(instDeferred.m_DeferredModel);
                Assert.False(inst1.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.False(inst2.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.True(nonInst1.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.True(nonInst2.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.True(unsup1.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.True(unsup2.GetComponent<MeshRenderer>().isPartOfStaticBatch);
            }
            finally
            {
                StaticBatchingUtility.ResetDomainState();
                foreach (var obj in created)
                    if (obj != null && !obj.m_Destroyed) Object.DestroyImmediate(obj);
                Mesh.DeferredMeshHydrator = prevHydrator;
                GraphicsSettings.defaultRenderPipeline = prevRp;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                EditorSession.IsPlaying = prevPlay;
            }
        }

        [Fact]
        public void StaticBatching_BuildChunkParity_IdentityNonIdentityMirroredAndBounds()
        {
            var created = new List<Object>();
            try
            {
                var mat = new Material { name = "ParityMat" };
                var srcMesh = MakeTriangleMesh("ParityTri");
                created.Add(mat);
                created.Add(srcMesh);

                // Identity transform renderer
                var goId = MakeBatchingStaticObject("IdObj", srcMesh, mat, Vector3.zero);
                // Non-uniformly scaled + rotated + translated renderer (also lightmapped so we
                // verify UV1 lightmap transform in a second lightmapped chunk alongside a pair).
                var goXform = MakeBatchingStaticObject("XformObj", srcMesh, mat, new Vector3(10f, 2f, -3f));
                goXform.transform.localScale = new Vector3(2f, 0.5f, 3f);
                goXform.transform.localRotation = Quaternion.Euler(0f, 90f, 0f);
                var mrXform = goXform.GetComponent<MeshRenderer>();
                mrXform.lightmapIndex = 0;
                mrXform.lightmapScaleOffset = new Vector4(0.5f, 0.25f, 0.1f, 0.2f);
                var goXform2 = MakeBatchingStaticObject("XformObj2", srcMesh, mat, new Vector3(20f, 0f, 0f));
                var mrXform2 = goXform2.GetComponent<MeshRenderer>();
                mrXform2.lightmapIndex = 0;
                mrXform2.lightmapScaleOffset = new Vector4(1f, 1f, 0f, 0f);
                // Mirrored (negative determinant) renderer
                var goMirror = MakeBatchingStaticObject("MirrorObj", srcMesh, mat, new Vector3(-4f, 0f, 0f));
                goMirror.transform.localScale = new Vector3(-1f, 1f, 1f);
                created.AddRange(new Object[] { goId, goXform, goXform2, goMirror });

                StaticBatchingUtility.Combine(new[] { goId, goMirror, goXform, goXform2 }, staticBatchRoot: null);

                var combinedNonLm = goId.GetComponent<MeshFilter>().sharedMesh;
                Assert.NotNull(combinedNonLm);
                Assert.Equal(6, combinedNonLm.vertexCount);

                // 1. Identity vertices & tangent handedness preserved identically.
                Assert.Equal(new Vector3(0f, 0f, 0f), combinedNonLm.m_Vertices[0]);
                Assert.Equal(new Vector3(1f, 0f, 0f), combinedNonLm.m_Vertices[1]);
                Assert.Equal(new Vector3(0f, 1f, 0f), combinedNonLm.m_Vertices[2]);
                Assert.Equal(Vector3.forward, combinedNonLm.m_Normals[0]);
                Assert.Equal(1f, combinedNonLm.m_Tangents[0].w);
                Assert.Equal(-1f, combinedNonLm.m_Tangents[1].w);

                // 2. Mirrored renderer flips triangle winding (0, 1, 2 -> v+0, v+2, v+1).
                var mrMirror = goMirror.GetComponent<MeshRenderer>();
                var mirrorIndices = combinedNonLm.m_SubMeshes[mrMirror.m_StaticBatchFirstSubMesh].Indices;
                Assert.Equal(new[] { 3, 5, 4 }, mirrorIndices);
                var mrId = goId.GetComponent<MeshRenderer>();
                var idIndices = combinedNonLm.m_SubMeshes[mrId.m_StaticBatchFirstSubMesh].Indices;
                Assert.Equal(new[] { 0, 1, 2 }, idIndices);

                // 3. Single-pass bounds match exact min/max over all combined vertices.
                var expectedBounds = new Bounds(combinedNonLm.m_Vertices[0], Vector3.zero);
                for (int i = 1; i < combinedNonLm.m_Vertices.Length; i++)
                    expectedBounds.Encapsulate(combinedNonLm.m_Vertices[i]);
                Assert.InRange(Vector3.Distance(expectedBounds.min, combinedNonLm.bounds.min), 0f, 1e-5f);
                Assert.InRange(Vector3.Distance(expectedBounds.max, combinedNonLm.bounds.max), 0f, 1e-5f);

                // 4. Non-uniform rotated/scaled lightmapped chunk: positions, unit normal, UV1, bounds.
                var combinedLm = goXform.GetComponent<MeshFilter>().sharedMesh;
                Assert.NotNull(combinedLm);
                Assert.Equal(6, combinedLm.vertexCount);
                var mX = goXform.transform.localToWorldMatrix;
                var expectedV1 = mX.MultiplyPoint3x4(srcMesh.m_Vertices[1]);
                Assert.InRange(Vector3.Distance(expectedV1, combinedLm.m_Vertices[1]), 0f, 1e-5f);
                // Rotated +90 around Y maps local +Z normal to world +X.
                Assert.InRange(Vector3.Distance(Vector3.right, combinedLm.m_Normals[0]), 0f, 1e-5f);
                // UV1 lightmap transform: (0.1*0.5 + 0.1, 0.2*0.25 + 0.2) = (0.15, 0.25)
                var uv1 = combinedLm.m_UVs[1][0];
                Assert.InRange(MathF.Abs(uv1.x - 0.15f), 0f, 1e-5f);
                Assert.InRange(MathF.Abs(uv1.y - 0.25f), 0f, 1e-5f);
                var expectedLmBounds = new Bounds(combinedLm.m_Vertices[0], Vector3.zero);
                for (int i = 1; i < combinedLm.m_Vertices.Length; i++)
                    expectedLmBounds.Encapsulate(combinedLm.m_Vertices[i]);
                Assert.InRange(Vector3.Distance(expectedLmBounds.min, combinedLm.bounds.min), 0f, 1e-5f);
                Assert.InRange(Vector3.Distance(expectedLmBounds.max, combinedLm.bounds.max), 0f, 1e-5f);
            }
            finally
            {
                StaticBatchingUtility.ResetDomainState();
                foreach (var obj in created)
                    if (obj != null && !obj.m_Destroyed) Object.DestroyImmediate(obj);
            }
        }

        // ------------------------------------------------------------------
        // Fix 3: Auto-skybox stable cache key, SceneUnloaded survival & shared 6-face math
        // ------------------------------------------------------------------

        [Fact]
        public void AutoSkyboxCache_HitsAcrossDistinctMaterialInstanceIdsAndSceneUnload_AndInvalidatesOnMaterialOrSunChange()
        {
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            var prevColorSpace = QualitySettings.s_ColorSpace;
            var prevSkybox = RenderSettings.skybox;
            var prevAmbientMode = RenderSettings.ambientMode;
            var prevReflMode = RenderSettings.defaultReflectionMode;
            var prevReflRes = RenderSettings.defaultReflectionResolution;
            var prevAmbientBaking = SupportedRenderingFeatures.active.ambientProbeBaking;
            var prevReflBaking = SupportedRenderingFeatures.active.defaultReflectionProbeBaking;
            var prevInSkyRender = DynamicGI.InSkyRender;
            var prevInDrawingFrame = FrameBuilder.InDrawingFrame;
            const string texGuidA = "a1b2c3d4e5f600000000000000001111";
            const string texGuidB = "a1b2c3d4e5f600000000000000002222";
            var created = new List<Object>();
            var createdScenes = new List<Scene>();
            try
            {
                RenderSettings.ClearDomainState();
                ProjectInfo.IsAndroidPlayer = true;
                QualitySettings.s_ColorSpace = ColorSpace.Linear;
                DynamicGI.InSkyRender = false;
                FrameBuilder.InDrawingFrame = false;
                SupportedRenderingFeatures.active.ambientProbeBaking = true;
                SupportedRenderingFeatures.active.defaultReflectionProbeBaking = true;

                Material MakeSkyMaterial(string name)
                {
                    var m = new Material { name = name };
                    created.Add(m);
                    return m;
                }

                var texA1 = new Texture2D(4, 4, TextureFormat.RGBA32, false) { name = "SkyTexA1", IsPersistentAsset = true };
                var texA2 = new Texture2D(4, 4, TextureFormat.RGBA32, false) { name = "SkyTexA2", IsPersistentAsset = true };
                var texB = new Texture2D(4, 4, TextureFormat.RGBA32, false) { name = "SkyTexB", IsPersistentAsset = true };
                created.AddRange(new Object[] { texA1, texA2, texB });

                // Register texA1 and texA2 under the SAME asset GUID+fileId (simulating reload of
                // the same skybox texture asset across level transitions with a new InstanceID).
                var fileA1 = new LoadedFile { Guid = texGuidA, Path = "Assets/Sky/SkyA.png", MainObject = texA1 };
                fileA1.Objects[2800000] = texA1;
                AssetDatabaseRuntime.AddLoaded(fileA1);

                var fileB = new LoadedFile { Guid = texGuidB, Path = "Assets/Sky/SkyB.png", MainObject = texB };
                fileB.Objects[2800000] = texB;
                AssetDatabaseRuntime.AddLoaded(fileB);

                var sky1 = MakeSkyMaterial("Level1Sky");
                sky1.SetColor("_SkyTint", new Color(0.5f, 0.6f, 0.7f, 1f));
                sky1.SetFloat("_Exposure", 1.3f);
                sky1.SetTexture("_MainTex", texA1);

                int probeBakes = 0;
                int reflBakes = 0;
                RenderSettings.s_BakeAutoSkyboxProbeForTests = () =>
                {
                    probeBakes++;
                    var sh = new SphericalHarmonicsL2();
                    sh[0, 0] = probeBakes * 0.25f;
                    return sh;
                };
                RenderSettings.s_BakeAutoSkyboxReflectionForTests = (size, _) =>
                {
                    reflBakes++;
                    return new Cubemap(size, TextureFormat.RGBAHalf, true) { name = $"AutoCube_{reflBakes}" };
                };

                SceneData ApplyAndSchedule(string sceneName, Material skyMat, Light sunLight)
                {
                    var scene = SceneManager.CreateScene(sceneName);
                    createdScenes.Add(scene);
                    var data = scene.Data;
                    data.Path = $"Assets/Scenes/{sceneName}.unity";
                    SceneManager.SetActiveScene(scene);

                    var file = new LoadedFile { Path = data.Path };
                    const long skyFileId = 1001;
                    const long lsFileId = 2001;
                    const long sunFileId = 3001;
                    file.Objects[skyFileId] = skyMat;
                    if (sunLight != null) file.Objects[sunFileId] = sunLight;
                    var ls = new LightingSettings();
                    var lsDoc = UnityYaml.Parse(
                        $"%YAML 1.1\n--- !u!850595691 &{lsFileId}\nLightingSettings:\n  serializedVersion: 4\n  m_GIWorkflowMode: 0\n")[0];
                    ls.ReadSerialized(lsDoc.Body, file);
                    file.Objects[lsFileId] = ls;

                    string sunRef = sunLight != null ? $"{{fileID: {sunFileId}}}" : "{fileID: 0}";
                    var rsDoc = UnityYaml.Parse(
                        $"%YAML 1.1\n--- !u!104 &104\nRenderSettings:\n  serializedVersion: 10\n  m_AmbientMode: 0\n  m_DefaultReflectionMode: 0\n  m_DefaultReflectionResolution: 128\n  m_SkyboxMaterial: {{fileID: {skyFileId}}}\n  m_Sun: {sunRef}\n")[0];
                    var lmDoc = UnityYaml.Parse(
                        $"%YAML 1.1\n--- !u!157 &157\nLightmapSettings:\n  serializedVersion: 12\n  m_GIWorkflowMode: 0\n  m_BakeOnSceneLoad: 0\n  m_LightingDataAsset: {{fileID: 0}}\n  m_LightingSettings: {{fileID: {lsFileId}}}\n")[0];

                    SceneSettings.Apply(rsDoc, file, data, firstOverride: true);
                    SceneSettings.Apply(lmDoc, file, data, firstOverride: true);
                    return data;
                }

                var sun1Go = new GameObject("Sun1");
                var sun1 = sun1Go.AddComponent<Light>();
                sun1.type = LightType.Directional;
                sun1.color = Color.white;
                sun1.intensity = 1f;
                sun1Go.transform.eulerAngles = new Vector3(45f, 30f, 0f);
                created.Add(sun1Go);

                // Level 1: cold cache miss -> bakes probe + reflection once.
                var scene1Data = ApplyAndSchedule("AutoSkyCache_L1", sky1, sun1);
                var sh1 = RenderSettings.ambientProbe;
                var cube1 = ReflectionProbe.defaultTexture;
                Assert.Equal(1, probeBakes);
                Assert.Equal(1, reflBakes);
                Assert.Equal(0.25f, sh1[0, 0]);
                Assert.NotNull(cube1);

                // Simulate Single level reload: unload scene 1, create a BRAND NEW Material
                // InstanceID (sky2) referencing the same skybox texture asset GUID & properties!
                RenderSettings.SceneUnloaded(scene1Data);
                AssetDatabaseRuntime.Invalidate(texGuidA);
                var fileA2 = new LoadedFile { Guid = texGuidA, Path = "Assets/Sky/SkyA.png", MainObject = texA2 };
                fileA2.Objects[2800000] = texA2;
                AssetDatabaseRuntime.AddLoaded(fileA2);

                var sky2 = MakeSkyMaterial("Level2Sky");
                sky2.SetColor("_SkyTint", new Color(0.5f, 0.6f, 0.7f, 1f));
                sky2.SetFloat("_Exposure", 1.3f);
                sky2.SetTexture("_MainTex", texA2);
                Assert.NotEqual(sky1.GetInstanceID(), sky2.GetInstanceID());

                var scene2Data = ApplyAndSchedule("AutoSkyCache_L2", sky2, sun1);
                var sh2 = RenderSettings.ambientProbe;
                var cube2 = ReflectionProbe.defaultTexture;
                // Cache HIT despite distinct Material InstanceID, distinct Texture InstanceID, and SceneUnloaded!
                Assert.Equal(1, probeBakes);
                Assert.Equal(1, reflBakes);
                Assert.Equal(sh1[0, 0], sh2[0, 0]);
                Assert.Same(cube1, cube2);
                Assert.False(cube2.m_Destroyed);

                // Control 1: Changing a skybox material property (_SkyTint) invalidates the cache.
                RenderSettings.SceneUnloaded(scene2Data);
                sky2.SetColor("_SkyTint", new Color(0.9f, 0.2f, 0.1f, 1f));
                var scene3Data = ApplyAndSchedule("AutoSkyCache_L3", sky2, sun1);
                var sh3 = RenderSettings.ambientProbe;
                var cube3 = ReflectionProbe.defaultTexture;
                Assert.Equal(2, probeBakes);
                Assert.Equal(2, reflBakes);
                Assert.Equal(0.5f, sh3[0, 0]);
                Assert.NotSame(cube2, cube3);
                Assert.False(cube1.m_Destroyed); // Still within 2-entry LRU cap (cube1 + cube3).

                // Control 2: Changing the skybox texture asset GUID invalidates the cache AND
                // evicts & destroys the oldest unreferenced LRU cubemap (cube1) on the 3rd entry!
                RenderSettings.SceneUnloaded(scene3Data);
                sky2.SetTexture("_MainTex", texB);
                ApplyAndSchedule("AutoSkyCache_L4", sky2, sun1);
                _ = RenderSettings.ambientProbe;
                _ = ReflectionProbe.defaultTexture;
                Assert.Equal(3, probeBakes);
                Assert.Equal(3, reflBakes);
                Assert.True(cube1.m_Destroyed);

                // Control 3: Changing sun direction invalidates the cache.
                sun1Go.transform.eulerAngles = new Vector3(15f, 120f, 0f);
                ApplyAndSchedule("AutoSkyCache_L5", sky2, sun1);
                _ = RenderSettings.ambientProbe;
                _ = ReflectionProbe.defaultTexture;
                Assert.Equal(4, probeBakes);
                Assert.Equal(4, reflBakes);

                // Control 4: RenderTexture, runtime readable Cubemap, and SetFloatArray materials
                // are marked non-cacheable (never served stale).
                var rt = new RenderTexture(16, 16, 0);
                var runtimeCube = new Cubemap(8, TextureFormat.RGBA32, false) { name = "RuntimeCube" };
                created.AddRange(new Object[] { rt, runtimeCube });
                var rtSky = MakeSkyMaterial("RtSky");
                rtSky.SetTexture("_MainTex", rt);
                Assert.False(RenderSettings.ComputeAutoSkyboxMaterialKey(rtSky).Cacheable);

                var cubeSky = MakeSkyMaterial("RuntimeCubeSky");
                cubeSky.SetTexture("_Tex", runtimeCube);
                Assert.False(RenderSettings.ComputeAutoSkyboxMaterialKey(cubeSky).Cacheable);

                var arraySky = MakeSkyMaterial("ArraySky");
                arraySky.SetFloatArray("_Weights", new[] { 1f, 2f });
                Assert.False(RenderSettings.ComputeAutoSkyboxMaterialKey(arraySky).Cacheable);

                ApplyAndSchedule("AutoSkyCache_L6", rtSky, sun1);
                _ = RenderSettings.ambientProbe;
                _ = ReflectionProbe.defaultTexture;
                Assert.Equal(5, probeBakes);
                Assert.Equal(5, reflBakes);

                ApplyAndSchedule("AutoSkyCache_L7", rtSky, sun1);
                _ = RenderSettings.ambientProbe;
                _ = ReflectionProbe.defaultTexture;
                Assert.Equal(6, probeBakes);
                Assert.Equal(6, reflBakes);

                // Control 5: In-place Texture2D.Apply() / IncrementUpdateCount() on the SAME
                // Material instance invalidates the cache (no stale memoization).
                var mutTex = new Texture2D(4, 4, TextureFormat.RGBA32, false) { name = "MutableSkyTex" };
                created.Add(mutTex);
                var mutSky = MakeSkyMaterial("MutableTexSky");
                mutSky.SetTexture("_MainTex", mutTex);
                int beforeMut = probeBakes;
                ApplyAndSchedule("AutoSkyCache_Mut1", mutSky, sun1);
                _ = RenderSettings.ambientProbe;
                _ = ReflectionProbe.defaultTexture;
                Assert.Equal(beforeMut + 1, probeBakes);
                mutTex.IncrementUpdateCount();
                ApplyAndSchedule("AutoSkyCache_Mut2", mutSky, sun1);
                _ = RenderSettings.ambientProbe;
                _ = ReflectionProbe.defaultTexture;
                Assert.Equal(beforeMut + 2, probeBakes);
                Assert.Equal(beforeMut + 2, reflBakes);

                // Control 6: Material Variant skybox syncs Inherit() when its parent mutates.
                var parentSky = MakeSkyMaterial("ParentSky");
                parentSky.SetFloat("_Exposure", 1.0f);
                var variantSky = new Material(parentSky) { name = "VariantSky" };
                created.Add(variantSky);
                variantSky.parent = parentSky;
                variantSky.RevertAllPropertyOverrides();
                int beforeVar = probeBakes;
                ApplyAndSchedule("AutoSkyCache_Var1", variantSky, sun1);
                _ = RenderSettings.ambientProbe;
                _ = ReflectionProbe.defaultTexture;
                Assert.Equal(beforeVar + 1, probeBakes);

                parentSky.SetFloat("_Exposure", 3.5f);
                ApplyAndSchedule("AutoSkyCache_Var2", variantSky, sun1);
                _ = RenderSettings.ambientProbe;
                _ = ReflectionProbe.defaultTexture;
                Assert.Equal(beforeVar + 2, probeBakes);
                Assert.Equal(beforeVar + 2, reflBakes);

                // Control 7: Global shader keyword toggle invalidates the cache.
                const string testGlobalKw = "UNBOUND_TEST_SKYBOX_CACHE_KW";
                var kwSky = MakeSkyMaterial("GlobalKwSky");
                kwSky.SetFloat("_Exposure", 4.25f);
                int beforeKw = probeBakes;
                ApplyAndSchedule("AutoSkyCache_Kw1", kwSky, sun1);
                _ = RenderSettings.ambientProbe;
                _ = ReflectionProbe.defaultTexture;
                Assert.Equal(beforeKw + 1, probeBakes);
                try
                {
                    Shader.EnableKeyword(testGlobalKw);
                    ApplyAndSchedule("AutoSkyCache_Kw2", kwSky, sun1);
                    _ = RenderSettings.ambientProbe;
                    _ = ReflectionProbe.defaultTexture;
                    Assert.Equal(beforeKw + 2, probeBakes);
                    Assert.Equal(beforeKw + 2, reflBakes);
                }
                finally
                {
                    Shader.DisableKeyword(testGlobalKw);
                }

                // Control 8: Application.lowMemory clears the auto-skybox cache immediately.
                var validSky = MakeSkyMaterial("LowMemSky");
                validSky.SetFloat("_Exposure", 2.0f);
                ApplyAndSchedule("AutoSkyCache_L8", validSky, sun1);
                _ = RenderSettings.ambientProbe;
                _ = ReflectionProbe.defaultTexture;
                int beforeLowMem = probeBakes;

                Application.Internal_LowMemory();
                ApplyAndSchedule("AutoSkyCache_L9", validSky, sun1);
                _ = RenderSettings.ambientProbe;
                _ = ReflectionProbe.defaultTexture;
                Assert.Equal(beforeLowMem + 1, probeBakes);
                Assert.Equal(beforeLowMem + 1, reflBakes);
            }
            finally
            {
                AssetDatabaseRuntime.Invalidate(texGuidA);
                AssetDatabaseRuntime.Invalidate(texGuidB);
                RenderSettings.s_BakeAutoSkyboxProbeForTests = null;
                RenderSettings.s_BakeAutoSkyboxReflectionForTests = null;
                LightingGlobals.s_AutoSkyboxSunOverride = null;
                DynamicGI.InSkyRender = prevInSkyRender;
                FrameBuilder.InDrawingFrame = prevInDrawingFrame;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                QualitySettings.s_ColorSpace = prevColorSpace;
                SupportedRenderingFeatures.active.ambientProbeBaking = prevAmbientBaking;
                SupportedRenderingFeatures.active.defaultReflectionProbeBaking = prevReflBaking;
                RenderSettings.skybox = prevSkybox;
                RenderSettings.ambientMode = prevAmbientMode;
                RenderSettings.defaultReflectionMode = prevReflMode;
                RenderSettings.defaultReflectionResolution = prevReflRes;
                foreach (var sc in createdScenes)
                    if (sc.IsValid()) SceneManager.UnloadSceneAsync(sc);
                RenderSettings.ClearDomainState();
                foreach (var obj in created)
                    if (obj != null && !obj.m_Destroyed) Object.DestroyImmediate(obj);
            }
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void DynamicGI_SharedSixFaceCaptureMath_MatchesReferenceSHAndTopDownLinearFaces(bool gamma)
        {
            const int size = 4;
            var faceColors = new[]
            {
                new Color(0.8f, 0.2f, 0.1f, 1f),
                new Color(0.1f, 0.7f, 0.3f, 1f),
                new Color(0.2f, 0.4f, 0.9f, 1f),
                new Color(0.5f, 0.5f, 0.2f, 1f),
                new Color(0.9f, 0.8f, 0.1f, 1f),
                new Color(0.3f, 0.2f, 0.6f, 1f),
            };
            var faceDirs = new (Vector3 forward, Vector3 up)[]
            {
                (Vector3.right, Vector3.up),
                (Vector3.left, Vector3.up),
                (Vector3.up, Vector3.back),
                (Vector3.down, Vector3.forward),
                (Vector3.forward, Vector3.up),
                (Vector3.back, Vector3.up),
            };

            var coeffs = new double[3, 9];
            var facesOut = new float[6 * size * size * 3];

            for (int face = 0; face < 6; face++)
            {
                var pixels = new Color[size * size];
                for (int y = 0; y < size; y++)
                    for (int x = 0; x < size; x++)
                    {
                        float ramp = (y + 1f) / size;
                        var c = faceColors[face];
                        pixels[y * size + x] = new Color(c.r * ramp, c.g * ramp, c.b * ramp, 1f);
                    }

                DynamicGI.AccumulateFaceToSH(coeffs, size, faceDirs[face].forward, faceDirs[face].up, pixels, gamma);

                // Inject a negative/NaN texel on face 0 bottom-left before CopyFaceToLinearTopDown
                // to verify clamping matches RealtimeGI.SkyboxFaces.
                if (face == 0)
                    pixels[0] = new Color(-0.5f, float.NaN, 0.25f, 1f);
                DynamicGI.CopyFaceToLinearTopDown(size, face, pixels, facesOut, gamma);

                // Verify top-down flip and linear/gamma scaling at corners.
                int at = face * size * size * 3;
                // dst y=0 must come from src y=size-1 (top of rendered image).
                var topSrc = pixels[(size - 1) * size + 0];
                float expectedTopR = topSrc.r > 0f
                    ? Mathf.GammaToLinearSpace(gamma ? topSrc.r : Mathf.LinearToGammaSpace(topSrc.r))
                    : 0f;
                Assert.InRange(MathF.Abs(facesOut[at + 0] - expectedTopR), 0f, 1e-6f);

                // dst y=size-1 must come from src y=0 (bottom of rendered image).
                if (face == 0)
                {
                    int bottomIdx = at + (size - 1) * size * 3;
                    Assert.Equal(0f, facesOut[bottomIdx + 0]); // negative clamped to 0
                    Assert.Equal(0f, facesOut[bottomIdx + 1]); // NaN clamped to 0
                    float expectedB = Mathf.GammaToLinearSpace(gamma ? 0.25f : Mathf.LinearToGammaSpace(0.25f));
                    Assert.InRange(MathF.Abs(facesOut[bottomIdx + 2] - expectedB), 0f, 1e-6f);
                }
            }

            // Verify SH projection for uniform white sky yields exact DC = 1.0 (zero higher bands).
            var uniformCoeffs = new double[3, 9];
            var whitePixels = new Color[size * size];
            Array.Fill(whitePixels, Color.white);
            for (int face = 0; face < 6; face++)
                DynamicGI.AccumulateFaceToSH(uniformCoeffs, size, faceDirs[face].forward, faceDirs[face].up, whitePixels, gamma);
            var uniformSh = DynamicGI.FinalizeSH(uniformCoeffs);
            var evalUp = new Color[1];
            uniformSh.Evaluate(new[] { Vector3.up }, evalUp);
            Assert.InRange(MathF.Abs(evalUp[0].r - 1f), 0f, 2e-2f);
            Assert.InRange(MathF.Abs(evalUp[0].g - 1f), 0f, 2e-2f);
            Assert.InRange(MathF.Abs(evalUp[0].b - 1f), 0f, 2e-2f);

            // Non-uniform colored faces yield strictly positive DC and non-zero directional bands.
            var coloredSh = DynamicGI.FinalizeSH(coeffs);
            Assert.True(coloredSh[0, 0] > 0f && coloredSh[1, 0] > 0f && coloredSh[2, 0] > 0f);
            Assert.True(MathF.Abs(coloredSh[0, 1]) + MathF.Abs(coloredSh[0, 2]) + MathF.Abs(coloredSh[0, 3]) > 1e-3f);
        }
    }
}

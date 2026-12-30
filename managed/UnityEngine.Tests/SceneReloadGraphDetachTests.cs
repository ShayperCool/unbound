using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.CompilerServices;
using Unbound.Runtime;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Engine")]
    public class SceneReloadGraphDetachTests : IDisposable
    {
        static event Action s_LeakedEvent;

        sealed class LeakySubscriber : MonoBehaviour
        {
            public int UserTag;
            public string UserLabel;
            public ParticleSystem DirectParticles;

            internal void Subscribe() => s_LeakedEvent += OnEvent;
            void OnEvent() { }
        }

        sealed class FakeImportedTexture : Texture
        {
            internal override string ImportedAssetGuid => "0123456789abcdef0123456789abcdef";
        }

        sealed class ContactSink : MonoBehaviour
        {
            internal int Calls;
            void OnCollisionEnter(Collision c) => Calls += c.contactCount;
        }

        public void Dispose()
        {
            s_LeakedEvent = null;
        }

        static void ForceFullGc()
        {
            for (int i = 0; i < 3; i++)
            {
                GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, blocking: true, compacting: true);
                GC.WaitForPendingFinalizers();
            }
            GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, blocking: true, compacting: true);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static (LeakySubscriber retained, WeakReference[] expectedCollected) CreateAndDestroySceneGraph(int tag)
        {
            var root = new GameObject($"SceneRoot_{tag}");
            var subscriber = root.AddComponent<LeakySubscriber>();
            subscriber.UserTag = tag;
            subscriber.UserLabel = $"label_{tag}";
            subscriber.Subscribe();

            var meshChild = new GameObject($"MeshChild_{tag}");
            meshChild.transform.SetParent(root.transform, false);
            var mf = meshChild.AddComponent<MeshFilter>();
            var mr = meshChild.AddComponent<MeshRenderer>();
            var mc = meshChild.AddComponent<MeshCollider>();
            var mesh = new Mesh
            {
                name = $"RuntimeMesh_{tag}",
                vertices = new[] { Vector3.zero, Vector3.right, Vector3.up },
                triangles = new[] { 0, 1, 2 },
            };
            var streamMesh = new Mesh
            {
                name = $"StreamMesh_{tag}",
                vertices = new[] { Vector3.zero, Vector3.right, Vector3.up },
                colors = new[] { Color.red, Color.green, Color.blue },
            };
            var mat = new Material(Shader.Create("Standard", 2000)) { name = $"RuntimeMat_{tag}" };
            mf.sharedMesh = mesh;
            mr.sharedMaterial = mat;
            mr.additionalVertexStreams = streamMesh;
            mc.sharedMesh = mesh;
            var generatedStreamedMesh = mr.RealtimeGIMesh();
            Assert.NotNull(generatedStreamedMesh);
            Assert.NotSame(mesh, generatedStreamedMesh);

            var psChild = new GameObject($"Particles_{tag}");
            psChild.transform.SetParent(root.transform, false);
            var ps = psChild.AddComponent<ParticleSystem>();
            var psr = psChild.GetComponent<ParticleSystemRenderer>();
            subscriber.DirectParticles = ps;
            object psMainData = ps.m_Main;

            var uiChild = new GameObject($"UiChild_{tag}");
            uiChild.transform.SetParent(root.transform, false);
            var canvas = uiChild.AddComponent<Canvas>();
            var cr = uiChild.AddComponent<CanvasRenderer>();

            var expectedCollected = new[]
            {
                new WeakReference(root),
                new WeakReference(root.transform),
                new WeakReference(meshChild),
                new WeakReference(meshChild.transform),
                new WeakReference(mf),
                new WeakReference(mr),
                new WeakReference(mc),
                new WeakReference(generatedStreamedMesh),
                new WeakReference(psChild),
                new WeakReference(psChild.transform),
                new WeakReference(psr),
                new WeakReference(psMainData),
                new WeakReference(uiChild),
                new WeakReference(canvas),
                new WeakReference(cr),
            };

            Object.DestroyImmediate(root);
            Assert.True(generatedStreamedMesh == null, "MeshRenderer teardown must destroy its internal HideAndDontSave m_StreamedMesh.");
            Object.DestroyImmediate(mesh);
            Object.DestroyImmediate(streamMesh);
            Object.DestroyImmediate(mat);
            return (subscriber, expectedCollected);
        }

        [Fact]
        public void DestroyedSceneGraphRetainedByExternalDelegate_DoesNotPinHierarchyOrHeavyEngineState()
        {
            var (retained, expectedCollected) = CreateAndDestroySceneGraph(42);
            Resources.UnloadUnusedAssetsInternal();
            ForceFullGc();

            // Negative control: the subscribed MonoBehaviour itself remains alive through the
            // external event delegate, compares equal to Unity null, and preserves its C# fields.
            Assert.NotNull((object)retained);
            Assert.True(retained == null);
            Assert.Equal(42, retained.UserTag);
            Assert.Equal("label_42", retained.UserLabel);
            Assert.True(retained.DirectParticles == null);

            // Destroyed ParticleSystem module handles return Unity 6000.0 fallback values on
            // measured releases and throw MissingReferenceException (never NullReferenceException)
            // on writes, unmeasured releases, and direct ParticleSystem APIs.
            var destroyedMain = retained.DirectParticles.main;
            if (Compat.ParticleModuleHandlesMeasured)
                Assert.Equal(default, destroyedMain.duration);
            else
                Assert.Throws<MissingReferenceException>(() => _ = destroyedMain.duration);
            Assert.Throws<MissingReferenceException>(() => destroyedMain.loop = true);
            Assert.Throws<MissingReferenceException>(() => _ = retained.DirectParticles.randomSeed);
            Assert.Throws<MissingReferenceException>(() => _ = retained.DirectParticles.useAutoRandomSeed);
            Assert.Throws<MissingReferenceException>(() => _ = retained.DirectParticles.proceduralSimulationSupported);
            Assert.Throws<MissingReferenceException>(() => retained.DirectParticles.Simulate(0.1f));
#pragma warning disable CS0618
            Assert.Throws<MissingReferenceException>(() => _ = retained.DirectParticles.duration);
#pragma warning restore CS0618
            Assert.Throws<MissingReferenceException>(() => _ = retained.DirectParticles.emission.GetBurst(0));

            // Every detached GameObject, Transform, sibling component, and ParticleSystem module
            // data must be collectible rather than pinned through the lingering MonoBehaviour.
            for (int i = 0; i < expectedCollected.Length; i++)
                Assert.False(expectedCollected[i].IsAlive, $"Expected destroyed graph object at index {i} to be collected.");

            GC.KeepAlive(retained);
        }

        [Fact]
        public void RepeatedSingleSceneReloadsWithLingeringDelegates_CollectPreviousSceneGraphs()
        {
            const int cycles = 50;
            var weakTargets = new List<WeakReference>(cycles * 3);
            var prevActive = SceneManager.GetActiveScene();
            var anchorScene = SceneManager.CreateScene("ReloadCycle_Anchor");
            SceneManager.SetActiveScene(anchorScene);

            try
            {
                [MethodImpl(MethodImplOptions.NoInlining)]
                void RunOneCycle(int index)
                {
                    var scene = SceneManager.CreateScene($"ReloadCycle_{index}");
                    SceneManager.SetActiveScene(scene);

                    var root = new GameObject($"Root_{index}");
                    var sub = root.AddComponent<LeakySubscriber>();
                    sub.UserTag = index;
                    sub.Subscribe();

                    var child = new GameObject($"Child_{index}");
                    child.transform.SetParent(root.transform, false);
                    var mr = child.AddComponent<MeshRenderer>();
                    var ps = child.AddComponent<ParticleSystem>();
                    sub.DirectParticles = ps;

                    weakTargets.Add(new WeakReference(root));
                    weakTargets.Add(new WeakReference(mr));
                    weakTargets.Add(new WeakReference(ps.m_Main));

                    SceneManager.SetActiveScene(anchorScene);
                    SceneOperations.Unload(scene);
                }

                for (int i = 0; i < cycles; i++)
                    RunOneCycle(i);

                Resources.UnloadUnusedAssetsInternal();
                ForceFullGc();

                int stillAlive = 0;
                for (int i = 0; i < weakTargets.Count; i++)
                    if (weakTargets[i].IsAlive) stillAlive++;
                Assert.Equal(0, stillAlive);
            }
            finally
            {
                if (prevActive.IsValid() && prevActive.isLoaded)
                    SceneManager.SetActiveScene(prevActive);
                if (anchorScene.isLoaded && SceneManager.sceneCount > 1)
                    SceneOperations.Unload(anchorScene);
            }
        }

        [Fact]
        public void RealtimeGI_SceneUnloaded_DoesNotRetainDestroyedRenderers()
        {
            var scenesField = typeof(RealtimeGI).GetField("s_Scenes", BindingFlags.Static | BindingFlags.NonPublic);
            var renderersField = typeof(RealtimeGI).GetField("s_Renderers", BindingFlags.Static | BindingFlags.NonPublic);
            var giSceneType = typeof(RealtimeGI).GetNestedType("GIScene", BindingFlags.NonPublic);
            var giSystemType = typeof(RealtimeGI).GetNestedType("GISystem", BindingFlags.NonPublic);
            Assert.NotNull(scenesField);
            Assert.NotNull(renderersField);
            Assert.NotNull(giSceneType);
            Assert.NotNull(giSystemType);

            [MethodImpl(MethodImplOptions.NoInlining)]
            WeakReference RegisterAndUnloadScene(int sceneHandle)
            {
                var go = new GameObject("GiLeakProbe");
                var mr = go.AddComponent<MeshRenderer>();
                var giScene = Activator.CreateInstance(giSceneType, nonPublic: true);
                giSceneType.GetField("Scene", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public)!
                    .SetValue(giScene, sceneHandle);
                giSceneType.GetField("Systems", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public)!
                    .SetValue(giScene, Array.CreateInstance(giSystemType, 0));
                giSceneType.GetField("Atlases", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public)!
                    .SetValue(giScene, Array.Empty<Texture2D>());
                giSceneType.GetField("Directionality", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public)!
                    .SetValue(giScene, Array.Empty<Texture2D>());
                var scenesList = (System.Collections.IList)scenesField.GetValue(null)!;
                var renderersDict = (System.Collections.IDictionary)renderersField.GetValue(null)!;
                scenesList.Add(giScene);
                var tupleType = renderersField.FieldType.GetGenericArguments()[1];
                var entry = Activator.CreateInstance(tupleType, giScene, 0, 0);
                renderersDict[mr] = entry;

                var weakMr = new WeakReference(mr);
                Object.DestroyImmediate(go);
                RealtimeGI.SceneUnloaded(sceneHandle);
                return weakMr;
            }

            var weakRenderer = RegisterAndUnloadScene(987654);
            ForceFullGc();

            Assert.False(weakRenderer.IsAlive, "RealtimeGI.s_Released must not retain destroyed Renderers after SceneUnloaded.");
        }

        [Fact]
        public void UnloadUnusedAssetsInternal_PrunesDeadTextureMipmapWeakReferences()
        {
            var importedField = typeof(Texture).GetField("s_ImportedMipmapTextures", BindingFlags.Static | BindingFlags.NonPublic);
            Assert.NotNull(importedField);
            var list = (List<WeakReference<Texture>>)importedField.GetValue(null)!;

            Resources.UnloadUnusedAssetsInternal();
            int baseline;
            lock (list) baseline = list.Count;

            [MethodImpl(MethodImplOptions.NoInlining)]
            void RegisterAndDestroyTextures()
            {
                for (int i = 0; i < 20; i++)
                {
                    var tex = new FakeImportedTexture();
                    tex.RegisterImportedMipmapLimitCandidate();
                    Object.DestroyImmediate(tex);
                }
            }

            RegisterAndDestroyTextures();
            int beforePrune;
            lock (list) beforePrune = list.Count;
            Assert.True(beforePrune >= baseline + 20);

            ForceFullGc();
            Resources.UnloadUnusedAssetsInternal();

            int afterPrune;
            lock (list) afterPrune = list.Count;
            Assert.True(afterPrune <= baseline, $"Expected dead imported mipmap weak refs to be pruned (baseline={baseline}, after={afterPrune}).");
        }

        [Fact]
        public void UnloadUnusedAssetsInternal_ClearsReusedCollisionObjectReferences()
        {
            bool prevReuse = Physics.reuseCollisionCallbacks;
            Physics.reuseCollisionCallbacks = true;
            try
            {
                [MethodImpl(MethodImplOptions.NoInlining)]
                WeakReference[] CollideAndDestroy()
                {
                    var a = new GameObject("ReusedColA");
                    a.transform.position = Vector3.zero;
                    var ca = a.AddComponent<BoxCollider>();
                    var rb = a.AddComponent<Rigidbody>();
                    rb.useGravity = false;
                    a.AddComponent<ContactSink>();

                    var b = new GameObject("ReusedColB");
                    b.transform.position = new Vector3(0.5f, 0f, 0f);
                    var cb = b.AddComponent<BoxCollider>();

                    Physics.Simulate(0.02f);

                    var refs = new[] { new WeakReference(ca), new WeakReference(cb), new WeakReference(a), new WeakReference(b) };
                    Object.DestroyImmediate(a);
                    Object.DestroyImmediate(b);
                    return refs;
                }

                var weakRefs = CollideAndDestroy();
                Resources.UnloadUnusedAssetsInternal();
                ForceFullGc();

                for (int i = 0; i < weakRefs.Length; i++)
                    Assert.False(weakRefs[i].IsAlive, $"Expected destroyed collider/GameObject {i} not to be retained by PhysicsWorld.s_ReusedCollision.");
            }
            finally
            {
                Physics.reuseCollisionCallbacks = prevReuse;
            }
        }
    }
}

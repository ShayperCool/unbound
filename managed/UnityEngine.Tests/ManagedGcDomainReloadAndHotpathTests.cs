using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Loader;
using System.Threading;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Unbound.Runtime;
using Unbound.UIElements;
using Unbound.UIElements.Layout;
using Unity.Jobs;
using UnityEditor;
using UnityEngine;
using UnityEngine.LightTransport;
using UnityEngine.Rendering;
using UnityEngine.TextCore.Text;
using UnityEngine.UIElements;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public sealed class ManagedGcDomainReloadAndHotpathTests : IDisposable
    {
        readonly List<Object> m_Owned = new List<Object>();

        T Track<T>(T obj) where T : Object
        {
            if (obj != null) m_Owned.Add(obj);
            return obj;
        }

        public void Dispose()
        {
            RadeonRaysWorld.s_TestReleaseHook = null;
            MainThreadContext.Instance.RunPending();
            for (int i = m_Owned.Count - 1; i >= 0; i--)
                if (m_Owned[i] != null) Object.DestroyImmediate(m_Owned[i]);
            m_Owned.Clear();
            FrameBuilder.ClearShadowSlotCache();
            GfxStream.Flush();
        }

        // -------------------------------------------------------------------------
        // Fix 1: Hot-reload static registries & collectible AssemblyLoadContext
        // -------------------------------------------------------------------------

        [Fact]
        public void BatchRendererGroup_ClearDomainState_DisposesLiveGroupsAndFreesHandles()
        {
            int calls = 0;
            var group = new BatchRendererGroup((_, _, _, _) => { calls++; return default; }, IntPtr.Zero);
            try
            {
                var groupsField = typeof(BatchRendererGroup).GetField("s_Groups", BindingFlags.Static | BindingFlags.NonPublic);
                var handleField = typeof(BatchRendererGroup).GetField("m_Handle", BindingFlags.Instance | BindingFlags.NonPublic);
                Assert.NotNull(groupsField);
                Assert.NotNull(handleField);

                var groups = (List<BatchRendererGroup>)groupsField.GetValue(null);
                Assert.Contains(group, groups);
                Assert.True(((GCHandle)handleField.GetValue(group)).IsAllocated);

                BatchRendererGroup.ClearDomainState();

                Assert.Empty(groups);
                Assert.False(((GCHandle)handleField.GetValue(group)).IsAllocated);
                Assert.Equal(0, calls);

                // Calling Dispose after domain clear must be safe and idempotent.
                group.Dispose();
            }
            finally
            {
                BatchRendererGroup.ClearDomainState();
            }
        }

        [Fact]
        public void CullingGroup_ClearDomainState_DisposesLiveGroupsAndPreventsStaleCallbacks()
        {
            var camGo = Track(new GameObject("CullingGroupDomainCam"));
            var cam = camGo.AddComponent<Camera>();
            cam.transform.position = Vector3.zero;

            int callbackCount = 0;
            var group = new CullingGroup();
            group.targetCamera = cam;
            group.SetBoundingSpheres(new[] { new BoundingSphere(new Vector3(0, 0, 5), 1f) });
            group.SetBoundingSphereCount(1);
            group.onStateChanged = _ => callbackCount++;

            var groupsField = typeof(CullingGroup).GetField("s_Groups", BindingFlags.Static | BindingFlags.NonPublic);
            Assert.NotNull(groupsField);
            var groups = (List<CullingGroup>)groupsField.GetValue(null);
            Assert.Contains(group, groups);

            CullingGroup.ClearDomainState();

            Assert.Empty(groups);
            CullingGroup.EvaluateForCamera(cam);
            Assert.Equal(0, callbackCount);

            // Unity throws NullReferenceException when disposing an already-disposed CullingGroup
            // (must not throw ArgumentOutOfRangeException after ClearDomainState).
            Assert.Throws<NullReferenceException>(() => group.Dispose());
        }

        public struct FakeLocalizationTableReference
        {
            public string Value;
            public static implicit operator FakeLocalizationTableReference(string s) => new FakeLocalizationTableReference { Value = s };
            public static implicit operator FakeLocalizationTableReference(long l) => new FakeLocalizationTableReference { Value = l.ToString() };
        }

        [Fact]
        public void UxmlAttributeValues_ClearDomainState_ClearsLocalizationMethodCache()
        {
            var field = typeof(UxmlAttributeValues).GetField(
                "s_LocalizationTableRefMethods", BindingFlags.Static | BindingFlags.NonPublic);
            Assert.NotNull(field);
            var dict = (System.Collections.IDictionary)field.GetValue(null);
            Assert.NotNull(dict);

            UxmlAttributeValues.ClearDomainState();
            Assert.Empty(dict);

            var parseMethod = typeof(UxmlAttributeValues).GetMethod(
                "TryReadLocalizationTableRef", BindingFlags.Static | BindingFlags.NonPublic);
            Assert.NotNull(parseMethod);

            object[] args = { "MyTable", typeof(FakeLocalizationTableReference), null, null };
            bool parsed = (bool)parseMethod.Invoke(null, args);
            Assert.True(parsed);
            Assert.IsType<FakeLocalizationTableReference>(args[2]);
            Assert.Equal("MyTable", ((FakeLocalizationTableReference)args[2]).Value);
            Assert.True(dict.Count > 0);

            UxmlAttributeValues.ClearDomainState();
            Assert.Empty(dict);

            // UxmlTypeIndex.ClearDomainCaches must also clear s_LocalizationTableRefMethods.
            parseMethod.Invoke(null, args);
            Assert.True(dict.Count > 0);
            UxmlTypeIndex.ClearDomainCaches();
            Assert.Empty(dict);
        }

        [Fact]
        public void DomainReload_CollectibleAssemblyRegistriesAreClearedAndUnloadCleanly()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var tempDir = Path.Combine(Path.GetTempPath(), "unbound-gc-domain-reload-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(tempDir);
            var prevProject = ProjectInfo.ProjectPath;
            var prevUnbound = ProjectInfo.UnboundDirectoryPath;
            var prevFilter = GameDomain.ImageFilter;
            try
            {
                ProjectInfo.ProjectPath = tempDir;
                ProjectInfo.UnboundDirectoryPath = Path.Combine(tempDir, ProjectInfo.UnboundFolder);
                Directory.CreateDirectory(Path.Combine(tempDir, "Assets"));
                GameDomain.ImageFilter = null;

                var asmName = "DomainLeakProbe_" + Guid.NewGuid().ToString("N").Substring(0, 8);
                var dllPath = CompileDomainLeakProbeAssembly(tempDir, asmName);
                var gameAsm = new GameAssembly
                {
                    Name = asmName,
                    Dll = dllPath,
                    SourcePath = "Assets/Editor/DomainLeakProbe.cs",
                    Editor = true,
                    Sources = new[] { "Assets/Editor/DomainLeakProbe.cs" },
                };

                GameDomain.Load(new List<GameAssembly> { gameAsm }, facadeDir: null, collectible: true);
                WeakReference alcWeak = RegisterCollectibleDomainObjects(asmName);

                bool collected = EditStartupDomainReload.Reload();
                Assert.True(collected, "Collectible AssemblyLoadContext must unload after EditStartupDomainReload.Reload()");

                for (int i = 0; i < 6 && alcWeak.IsAlive; i++)
                {
                    GC.Collect();
                    GC.WaitForPendingFinalizers();
                    GC.Collect();
                }
                Assert.False(alcWeak.IsAlive, "No static registry may pin the unloaded AssemblyLoadContext");
            }
            finally
            {
                BatchRendererGroup.ClearDomainState();
                CullingGroup.ClearDomainState();
                UxmlAttributeValues.ClearDomainState();
                GameDomain.ImageFilter = prevFilter;
                ProjectInfo.ProjectPath = prevProject;
                ProjectInfo.UnboundDirectoryPath = prevUnbound;
                try { Directory.Delete(tempDir, true); } catch { }
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference RegisterCollectibleDomainObjects(string asmName)
        {
            var asm = GameDomain.Find(asmName);
            Assert.NotNull(asm);
            var alc = AssemblyLoadContext.GetLoadContext(asm);
            Assert.NotNull(alc);
            var probeType = asm.GetType("DomainLeakProbeRunner", throwOnError: true);
            probeType.GetMethod("RegisterAll", BindingFlags.Public | BindingFlags.Static)!.Invoke(null, null);
            return new WeakReference(alc, trackResurrection: true);
        }

        static string CompileDomainLeakProbeAssembly(string dir, string asmName)
        {
            const string src = @"
using System;
using Unity.Jobs;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.UIElements;

public sealed class ProbeElement : VisualElement { }
public sealed class ProbeAsyncOp : AsyncOperation { }

public static class DomainLeakProbeRunner
{
    public static void RegisterAll()
    {
        var brg = new BatchRendererGroup(OnCull, IntPtr.Zero);
        var cg = new CullingGroup();
        cg.onStateChanged = OnSphere;
        _ = new ProbeElement();
        _ = new ProbeAsyncOp();
        GC.KeepAlive(brg);
        GC.KeepAlive(cg);
    }

    static JobHandle OnCull(BatchRendererGroup g, BatchCullingContext c, BatchCullingOutput o, IntPtr u) => default;
    static void OnSphere(CullingGroupEvent e) { }
}
";
            var refs = new List<MetadataReference>();
            foreach (var asm in AppDomain.CurrentDomain.GetAssemblies())
            {
                if (!asm.IsDynamic && !string.IsNullOrEmpty(asm.Location) && File.Exists(asm.Location))
                    refs.Add(MetadataReference.CreateFromFile(asm.Location));
            }
            var comp = CSharpCompilation.Create(
                asmName,
                new[] { CSharpSyntaxTree.ParseText(src) },
                refs,
                new CSharpCompilationOptions(OutputKind.DynamicallyLinkedLibrary));
            var outPath = Path.Combine(dir, asmName + ".dll");
            var emit = comp.Emit(outPath);
            Assert.True(emit.Success, string.Join("\n", emit.Diagnostics));
            return outPath;
        }

        // -------------------------------------------------------------------------
        // Fix 2: TextHandleTemporaryCache GC collectibility & ClearTemporaryCache
        // -------------------------------------------------------------------------

        [Fact]
        public void TextHandleTemporaryCache_ClearTemporaryCache_HandlesMixedLiveAndFreeHeadNodes()
        {
            var cache = new TextHandleTemporaryCache();
            var live1 = new TextHandle();
            var live2 = new TextHandle();
            var freed = new TextHandle();

            cache.AddTextInfoToCache(live1, 1);
            cache.AddTextInfoToCache(freed, 2);
            cache.AddTextInfoToCache(live2, 3);

            // Put an already-free node (removedFromCache == null) directly at the head,
            // plus remove `freed` so the pool contains mixed free and live nodes.
            cache.RemoveTextInfoFromCache(freed);
            cache.s_TextInfoPool.AddFirst(new TextInfo { lastTimeInCache = 0.0, removedFromCache = null });

            Assert.True(live1.IsCachedTemporary);
            Assert.True(live2.IsCachedTemporary);
            Assert.False(freed.IsCachedTemporary);

            // Must terminate cleanly without spinning on the free head node.
            cache.ClearTemporaryCache();

            Assert.Empty(cache.s_TextInfoPool);
            Assert.False(live1.IsCachedTemporary);
            Assert.Null(live1.TextInfoNode);
            Assert.False(live2.IsCachedTemporary);
            Assert.Null(live2.TextInfoNode);

            // Re-adding the live handles after ClearTemporaryCache must succeed cleanly.
            cache.AddTextInfoToCache(live1, 10);
            cache.AddTextInfoToCache(live2, 20);
            Assert.Equal(2, cache.s_TextInfoPool.Count);
            Assert.True(live1.IsCachedTemporary);
            Assert.True(live2.IsCachedTemporary);
            Assert.NotNull(live1.TextInfoNode);
            Assert.NotNull(live2.TextInfoNode);
        }

        [Fact]
        public void TextHandleTemporaryCache_DoesNotRetainStrongReferenceToTextHandle()
        {
            var cache = new TextHandleTemporaryCache();
            var weak = CreateAndCacheTemporaryTextHandle(cache);

            for (int i = 0; i < 6 && weak.IsAlive; i++)
            {
                GC.Collect();
                GC.WaitForPendingFinalizers();
                GC.Collect();
            }

            Assert.False(weak.IsAlive, "TextHandleTemporaryCache must not pin TextHandle via strong delegate reference");
            cache.ClearTemporaryCache();
            Assert.Empty(cache.s_TextInfoPool);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference CreateAndCacheTemporaryTextHandle(TextHandleTemporaryCache cache)
        {
            var handle = new TextHandle();
            cache.AddTextInfoToCache(handle, 123);
            Assert.True(handle.IsCachedTemporary);
            return new WeakReference(handle);
        }

        [Fact]
        public void TextHandleTemporaryCache_LateRemovalAfterRecycleDoesNotEvictNewOwner()
        {
            var cache = new TextHandleTemporaryCache();
            var handleA = new TextHandle();
            var handleB = new TextHandle();

            cache.AddTextInfoToCache(handleA, 1);
            var sharedNode = handleA.TextInfoNode;
            Assert.NotNull(sharedNode);

            // Age the cached node beyond s_MinFramesInCache so handleB recycles it.
            sharedNode.Value.lastTimeInCache = Time.frameCount - (TextHandleTemporaryCache.s_MinFramesInCache + 5);
            cache.AddTextInfoToCache(handleB, 2);

            Assert.False(handleA.IsCachedTemporary);
            Assert.Null(handleA.TextInfoNode);
            Assert.True(handleB.IsCachedTemporary);
            Assert.Same(sharedNode, handleB.TextInfoNode);

            // Simulate a late/stale removal attempt referencing the recycled node from handleA.
            handleA.IsCachedTemporary = true;
            handleA.TextInfoNode = sharedNode;
            cache.RemoveTextInfoFromCache(handleA);

            // handleB must still own the node at the front of the pool with its callback intact.
            Assert.True(handleB.IsCachedTemporary);
            Assert.Same(sharedNode, handleB.TextInfoNode);
            Assert.Same(sharedNode, cache.s_TextInfoPool.First);
            Assert.NotNull(sharedNode.Value.removedFromCache);
        }

        // -------------------------------------------------------------------------
        // Fix 3: RadeonRaysWorld finalizer defers release to MainThreadContext
        // -------------------------------------------------------------------------

        [Fact]
        public void RadeonRaysWorld_Dispose_ReleasesSynchronouslyAndSuppressesFinalizer()
        {
            int mainThreadId = Thread.CurrentThread.ManagedThreadId;
            var released = new List<(ulong Id, int ThreadId)>();
            RadeonRaysWorld.s_TestReleaseHook = id =>
            {
                lock (released) released.Add((id, Thread.CurrentThread.ManagedThreadId));
            };

            DisposeRadeonRaysWorld(42UL);

            Assert.Single(released);
            Assert.Equal((42UL, mainThreadId), released[0]);

            // GC + draining MainThreadContext must not trigger a second release.
            GC.Collect();
            GC.WaitForPendingFinalizers();
            GC.Collect();
            MainThreadContext.Instance.RunPending();
            Assert.Single(released);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void DisposeRadeonRaysWorld(ulong id)
        {
            var world = new RadeonRaysWorld();
            world.SetWorldId(id);
            world.Dispose();
            Assert.Equal(0UL, world.WorldId);
        }

        [Fact]
        public void RadeonRaysWorld_Finalizer_DefersReleaseToMainThreadContext()
        {
            int mainThreadId = Thread.CurrentThread.ManagedThreadId;
            var released = new List<(ulong Id, int ThreadId)>();
            RadeonRaysWorld.s_TestReleaseHook = id =>
            {
                lock (released) released.Add((id, Thread.CurrentThread.ManagedThreadId));
            };

            var weak = DropUndisposedRadeonRaysWorld(99UL);

            for (int i = 0; i < 6 && weak.IsAlive; i++)
            {
                GC.Collect();
                GC.WaitForPendingFinalizers();
                GC.Collect();
            }

            // Finalizer thread must NEVER execute release directly.
            lock (released)
                Assert.Empty(released);

            // Draining MainThreadContext must execute release on the main thread.
            MainThreadContext.Instance.RunPending();
            lock (released)
            {
                Assert.Single(released);
                Assert.Equal((99UL, mainThreadId), released[0]);
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference DropUndisposedRadeonRaysWorld(ulong id)
        {
            var world = new RadeonRaysWorld();
            world.SetWorldId(id);
            return new WeakReference(world);
        }

        // -------------------------------------------------------------------------
        // Fix 4: Finalizer suppression (VisualElement, AsyncOperation) & YogaNode
        // -------------------------------------------------------------------------

        sealed class DefaultFinalizerVisualElement : VisualElement { }

        sealed class CustomFinalizerVisualElement : VisualElement
        {
            internal static int FinalizedCount;
            ~CustomFinalizerVisualElement() => Interlocked.Increment(ref FinalizedCount);
        }

        [Fact]
        public void VisualElement_SuppressesDefaultFinalizerAndPreservesCustomDerivedFinalizer()
        {
            var cacheField = typeof(VisualElement).GetField("s_TypeHasCustomFinalizer", BindingFlags.Static | BindingFlags.NonPublic);
            Assert.NotNull(cacheField);
            var cache = (ConcurrentDictionary<Type, bool>)cacheField.GetValue(null);

            _ = new VisualElement();
            _ = new DefaultFinalizerVisualElement();
            Assert.True(cache.TryGetValue(typeof(DefaultFinalizerVisualElement), out bool defaultHasCustom));
            Assert.False(defaultHasCustom);

            int before = Volatile.Read(ref CustomFinalizerVisualElement.FinalizedCount);
            DropCustomFinalizerVisualElement();
            for (int i = 0; i < 6 && Volatile.Read(ref CustomFinalizerVisualElement.FinalizedCount) == before; i++)
            {
                GC.Collect();
                GC.WaitForPendingFinalizers();
                GC.Collect();
            }

            Assert.True(cache.TryGetValue(typeof(CustomFinalizerVisualElement), out bool customHasCustom));
            Assert.True(customHasCustom);
            Assert.Equal(before + 1, Volatile.Read(ref CustomFinalizerVisualElement.FinalizedCount));
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void DropCustomFinalizerVisualElement() => _ = new CustomFinalizerVisualElement();

        sealed class DefaultFinalizerAsyncOperation : AsyncOperation { }

        sealed class CustomFinalizerAsyncOperation : AsyncOperation
        {
            internal static int FinalizedCount;
            ~CustomFinalizerAsyncOperation() => Interlocked.Increment(ref FinalizedCount);
        }

        [Fact]
        public void AsyncOperation_SuppressesUnboundReregistersBoundAndRunsCustomFinalizerOnce()
        {
            var cacheField = typeof(AsyncOperation).GetField("s_TypeHasCustomFinalizer", BindingFlags.Static | BindingFlags.NonPublic);
            Assert.NotNull(cacheField);
            var cache = (ConcurrentDictionary<Type, bool>)cacheField.GetValue(null);

            // Default derived AsyncOperation without custom finalizer is cached as false.
            _ = new DefaultFinalizerAsyncOperation();
            Assert.True(cache.TryGetValue(typeof(DefaultFinalizerAsyncOperation), out bool defaultHasCustom));
            Assert.False(defaultHasCustom);

            // Bound AsyncOperation re-registers for finalization so its native handle is released on GC.
            IntPtr boundPtr = CreateAndDropBoundAsyncOperation();
            Assert.NotEqual(IntPtr.Zero, boundPtr);
            for (int i = 0; i < 6 && AsyncOperationHandles.Find(boundPtr) != null; i++)
            {
                GC.Collect();
                GC.WaitForPendingFinalizers();
                GC.Collect();
            }
            Assert.Null(AsyncOperationHandles.Find(boundPtr));

            // Custom derived finalizer runs when unbound AND runs exactly once when bound (no double-finalization).
            int before = Volatile.Read(ref CustomFinalizerAsyncOperation.FinalizedCount);
            IntPtr customPtr = CreateAndDropBoundCustomAsyncOperation();
            for (int i = 0; i < 6 && (Volatile.Read(ref CustomFinalizerAsyncOperation.FinalizedCount) < before + 2 || AsyncOperationHandles.Find(customPtr) != null); i++)
            {
                GC.Collect();
                GC.WaitForPendingFinalizers();
                GC.Collect();
            }
            Assert.Null(AsyncOperationHandles.Find(customPtr));
            Assert.Equal(before + 2, Volatile.Read(ref CustomFinalizerAsyncOperation.FinalizedCount));
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static IntPtr CreateAndDropBoundAsyncOperation()
        {
            var op = AsyncOperation.BindState(new AsyncOperation(), new AsyncOperationState());
            IntPtr ptr = op.m_Ptr;
            Assert.NotNull(AsyncOperationHandles.Find(ptr));
            return ptr;
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static IntPtr CreateAndDropBoundCustomAsyncOperation()
        {
            _ = new CustomFinalizerAsyncOperation();
            var bound = AsyncOperation.BindState(new CustomFinalizerAsyncOperation(), new AsyncOperationState());
            IntPtr ptr = bound.m_Ptr;
            Assert.NotNull(AsyncOperationHandles.Find(ptr));
            return ptr;
        }

        [Fact]
        public void YogaNode_InlineBuffersCutHeapChurnAndPreserveLayoutAndMeasurementCache()
        {
            // Warm up static initialization and JIT.
            _ = new YogaNode();
            const int count = 100;
            var nodes = new YogaNode[count];

            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < count; i++)
                nodes[i] = new YogaNode();
            long bytesPerNode = (GC.GetAllocatedBytesForCurrentThread() - before) / count;

            // Before inline arrays & lazy CachedMeasurements, each YogaNode allocated ~35 heap
            // objects (~2.2 KB). With inline buffers + shared empty children, each node is ~400-700 B.
            Assert.InRange(bytesPerNode, 1, 900);
            Assert.NotNull(nodes[0]);

            // Functional check: parent + measured leaf + CachedMeasurements + Clear.
            var root = new YogaNode
            {
                FlexDirection = YogaFlexDirection.Row,
                AlignItems = YogaAlign.FlexStart,
                Width = YogaValue.Point(200f),
                Height = YogaValue.Point(100f),
            };
            root.SetPadding(YogaEdge.All, YogaValue.Point(10f));

            int measureCalls = 0;
            var leaf = new YogaNode();
            leaf.SetMargin(YogaEdge.Left, YogaValue.Point(5f));
            leaf.MeasureFunction = (_, width, widthMode, height, heightMode) =>
            {
                measureCalls++;
                float w = widthMode == YogaMeasureMode.Exactly ? width : 40f;
                float h = heightMode == YogaMeasureMode.Exactly ? height : 20f;
                return new YogaSize(w, h);
            };
            root.Insert(0, leaf);

            root.CalculateLayout();
            Assert.Equal(15f, leaf.LayoutX);
            Assert.Equal(10f, leaf.LayoutY);
            Assert.Equal(40f, leaf.LayoutWidth);
            Assert.Equal(20f, leaf.LayoutHeight);
            Assert.True(measureCalls >= 1);

            // Second layout without changes hits measurement cache.
            int callsAfterFirst = measureCalls;
            root.CalculateLayout();
            Assert.Equal(callsAfterFirst, measureCalls);

            // Clear removes children and resets child inline layout buffers back to defaults.
            root.Clear();
            Assert.Equal(0, root.Count);
            Assert.True(float.IsNaN(leaf.LayoutWidth));
            Assert.True(float.IsNaN(leaf.LayoutHeight));
        }

        // -------------------------------------------------------------------------
        // Fix 5: FrameBuilder hot-paths & MaterialPropertyBlock zero-boxing
        // -------------------------------------------------------------------------

        [Fact]
        public void FrameBuilder_MeshBounds_CachesHandlesHandlesMidFrameUploadsAndClears()
        {
            FrameBuilder.ClearShadowSlotCache();

            var mesh1 = Track(new Mesh
            {
                vertices = new[] { Vector3.zero, Vector3.up, Vector3.right },
                triangles = new[] { 0, 1, 2 },
            });
            mesh1.RecalculateBounds();
            mesh1.m_Handle = 0x55AA0001UL;

            Assert.Equal("?", FrameBuilder.MeshBounds(0UL));
            Assert.Equal("?", FrameBuilder.MeshBounds(0x55AA9999UL));

            string desc1 = FrameBuilder.MeshBounds(mesh1.m_Handle);
            Assert.Contains("3 verts", desc1);
            Assert.Contains("3 indices", desc1);

            // Mid-frame upload of a new mesh must still resolve on cache miss.
            var mesh2 = Track(new Mesh
            {
                vertices = new[] { Vector3.zero, Vector3.forward, Vector3.right, Vector3.up },
                triangles = new[] { 0, 1, 2, 0, 2, 3 },
            });
            mesh2.RecalculateBounds();
            mesh2.m_Handle = 0x55AA0002UL;

            string desc2 = FrameBuilder.MeshBounds(mesh2.m_Handle);
            Assert.Contains("4 verts", desc2);
            Assert.Contains("6 indices", desc2);

            // ClearShadowSlotCache clears the trace mesh map so no Mesh refs are retained.
            FrameBuilder.ClearShadowSlotCache();
            var mapField = typeof(FrameBuilder).GetField("s_TraceMeshByHandle", BindingFlags.Static | BindingFlags.NonPublic);
            Assert.NotNull(mapField);
            var map = (System.Collections.IDictionary)mapField.GetValue(null);
            Assert.Empty(map);
        }

        [Fact]
        public void FrameBuilder_ShadowPassWithActiveSortingGroupAndExcludeMotionVectorObjects()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var prevMock = ShaderPassInfo.s_CallForTests;
            ShaderPassInfo.ResetForTests();
            ShaderPassInfo.s_CallForTests = name =>
            {
                if (name == "Tests/MotionShadowShader")
                {
                    return System.Text.Json.JsonSerializer.Serialize(new
                    {
                        shader = name,
                        found = true,
                        tags = new Dictionary<string, string>(),
                        passes = new object[]
                        {
                            new
                            {
                                index = 0,
                                name = "Forward",
                                light_mode = "UniversalForward",
                                grab = false,
                                vertex_lit = false,
                                queue = 2000,
                                tags = new Dictionary<string, string> { ["LightMode"] = "UniversalForward" },
                            },
                            new
                            {
                                index = 1,
                                name = "ShadowCaster",
                                light_mode = "ShadowCaster",
                                grab = false,
                                vertex_lit = false,
                                queue = 2000,
                                tags = new Dictionary<string, string> { ["LightMode"] = "ShadowCaster" },
                            },
                            new
                            {
                                index = 2,
                                name = "MotionVectors",
                                light_mode = "MotionVectors",
                                grab = false,
                                vertex_lit = false,
                                queue = 2000,
                                tags = new Dictionary<string, string> { ["LightMode"] = "MotionVectors" },
                            },
                        },
                        dependencies = new Dictionary<string, string>(),
                    });
                }
                return prevMock?.Invoke(name);
            };
            try
            {
                FrameBuilder.ClearShadowSlotCache();
                var camGo = Track(new GameObject("HotpathCam"));
                var cam = camGo.AddComponent<Camera>();
                cam.transform.position = new Vector3(0f, 0f, -10f);
                cam.transform.LookAt(Vector3.zero);
                cam.nearClipPlane = 0.1f;
                cam.farClipPlane = 100f;

                var shader = Track(ShaderUtil.CreateShaderAsset(
                    "Shader \"Tests/MotionShadowShader\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } Pass { Tags { \"LightMode\"=\"ShadowCaster\" } } Pass { Tags { \"LightMode\"=\"MotionVectors\" } } } }"));

                var mesh = Track(new Mesh
                {
                    vertices = new[] { new Vector3(-0.5f, -0.5f, 0f), new Vector3(0.5f, -0.5f, 0f), new Vector3(0f, 0.5f, 0f) },
                    triangles = new[] { 0, 1, 2 },
                });
                mesh.RecalculateBounds();

                // Active SortingGroup in scene (must NOT force shadow pass off the native draw table).
                var sgGo = Track(new GameObject("ActiveSortingGroup"));
                var sg = sgGo.AddComponent<SortingGroup>();
                sg.sortingOrder = 5;
                Assert.True(SortingGroup.HasAnyActive);

                // R1: MotionVectorGenerationMode.Object + MotionVectors enabled -> excluded when excludeMotionVectorObjects = true.
                var mat1 = Track(new Material(shader) { renderQueue = 2000 });
                var go1 = Track(new GameObject("MotionObjEnabled"));
                go1.transform.position = new Vector3(-2f, 0f, 0f);
                go1.AddComponent<MeshFilter>().sharedMesh = mesh;
                var r1 = go1.AddComponent<MeshRenderer>();
                r1.sharedMaterial = mat1;
                r1.motionVectorGenerationMode = MotionVectorGenerationMode.Object;

                // R2: MotionVectorGenerationMode.Camera + MotionVectors enabled -> included.
                var mat2 = Track(new Material(shader) { renderQueue = 2000 });
                var go2 = Track(new GameObject("MotionCamera"));
                go2.transform.position = new Vector3(0f, 0f, 0f);
                go2.AddComponent<MeshFilter>().sharedMesh = mesh;
                var r2 = go2.AddComponent<MeshRenderer>();
                r2.sharedMaterial = mat2;
                r2.motionVectorGenerationMode = MotionVectorGenerationMode.Camera;

                // R3: MotionVectorGenerationMode.Object + MotionVectors pass disabled -> included.
                var mat3 = Track(new Material(shader) { renderQueue = 2000 });
                mat3.SetShaderPassEnabled("MotionVectors", false);
                var go3 = Track(new GameObject("MotionObjDisabledPass"));
                go3.transform.position = new Vector3(2f, 0f, 0f);
                go3.AddComponent<MeshFilter>().sharedMesh = mesh;
                var r3 = go3.AddComponent<MeshRenderer>();
                r3.sharedMaterial = mat3;
                r3.motionVectorGenerationMode = MotionVectorGenerationMode.Object;

                // Active directional light for shadow pass test.
                var lightGo = Track(new GameObject("HotpathDirLight"));
                lightGo.transform.rotation = Quaternion.Euler(50f, -30f, 0f);
                var light = lightGo.AddComponent<Light>();
                light.type = LightType.Directional;
                light.shadows = LightShadows.Soft;

                Assert.True(cam.TryGetCullingParameters(out var cullParams));
                var cullData = Culling.Get(Culling.Cull(ref cullParams));

                var forwardTags = new List<ShaderTagId> { new ShaderTagId("UniversalForward") };
                var shadowTags = new List<ShaderTagId> { new ShaderTagId("ShadowCaster") };

                int RunVisible(bool excludeMotion)
                {
                    GfxStream.Flush();
                    GfxStream.BeginFrame(64, 64, ColorSpace.Linear);
                    var drawing = new DrawingSettings(new ShaderTagId("UniversalForward"), new SortingSettings(cam) { criteria = SortingCriteria.CommonOpaque });
                    var filtering = new FilteringSettings(RenderQueueRange.opaque) { excludeMotionVectorObjects = excludeMotion };
                    int beforeDraws = FrameBuilder.s_DrawCount;
                    FrameBuilder.DrawRendererList(cullData, drawing, filtering, forwardTags);
                    int draws = FrameBuilder.s_DrawCount - beforeDraws;
                    GfxStream.Flush();
                    return draws;
                }

                // Without excludeMotionVectorObjects: all 3 draw.
                Assert.Equal(3, RunVisible(excludeMotion: false));
                // With excludeMotionVectorObjects: R1 is excluded, R2 + R3 draw (2 draws).
                Assert.Equal(2, RunVisible(excludeMotion: true));
                // Second frame hits cached native draw table with identical result.
                Assert.Equal(2, RunVisible(excludeMotion: true));

                // Live invalidation: enabling MotionVectors pass on R3's material must exclude R3.
                mat3.SetShaderPassEnabled("MotionVectors", true);
                Assert.Equal(1, RunVisible(excludeMotion: true));

                // Live invalidation: switching R1 to MotionVectorGenerationMode.Camera must include R1.
                r1.motionVectorGenerationMode = MotionVectorGenerationMode.Camera;
                Assert.Equal(2, RunVisible(excludeMotion: true));

                // Shadow pass with active SortingGroup draws all 3 shadow casters cleanly via native shadow draw table.
                GfxStream.Flush();
                GfxStream.BeginFrame(64, 64, ColorSpace.Linear);
                var shadowDrawing = new DrawingSettings(new ShaderTagId("ShadowCaster"), new SortingSettings(cam) { criteria = SortingCriteria.None });
                var shadowFiltering = new FilteringSettings(RenderQueueRange.all);
                int beforeShadows = FrameBuilder.s_DrawCount;
                FrameBuilder.DrawRendererList(cullData, shadowDrawing, shadowFiltering, shadowTags, shadowLight: 0, shadowSplit: 0);
                Assert.Equal(3, FrameBuilder.s_DrawCount - beforeShadows);
                GfxStream.Flush();
            }
            finally
            {
                ShaderPassInfo.s_CallForTests = prevMock;
                ShaderPassInfo.ResetForTests();
                Culling.EndFrame();
            }
        }

        [Fact]
        public void MaterialPropertyBlock_ZeroBoxingAllocationAndInPlaceDrawnMaterialUpdate()
        {
            int idFloat = Shader.PropertyToID("_TestFloat");
            int idInt = Shader.PropertyToID("_TestInt");
            int idInteger = Shader.PropertyToID("_TestInteger");
            int idVec = Shader.PropertyToID("_TestVec");
            int idColor = Shader.PropertyToID("_TestColor");
            int idMat = Shader.PropertyToID("_TestMat");
            int idTex = Shader.PropertyToID("_TestTex");
            int idArr = Shader.PropertyToID("_TestArr");

            var shader = Track(ShaderUtil.CreateShaderAsset(
                "Shader \"Tests/MpbZeroBox\" { Properties { _TestTex (\"Tex\", 2D) = \"white\" {} } SubShader { Pass { } } }"));
            var sourceMat = Track(new Material(shader));
            sourceMat.SetFloat(idFloat, 99f);
            sourceMat.SetVector(idVec, new Vector4(9f, 8f, 7f, 6f));

            var go = Track(new GameObject("MpbRenderer"));
            var renderer = go.AddComponent<MeshRenderer>();
            renderer.sharedMaterial = sourceMat;

            var block = new MaterialPropertyBlock();
            var other = new MaterialPropertyBlock();
            var matrix = Matrix4x4.TRS(new Vector3(1f, 2f, 3f), Quaternion.identity, new Vector3(2f, 3f, 4f));
            var arr = new[] { 1f, 2f, 3f, 4f };

            // Populate & verify functional parity across types.
            block.SetFloat(idFloat, 1.5f);
            block.SetInt(idInt, 7);
            block.SetInteger(idInteger, 42);
            block.SetVector(idVec, new Vector4(1f, 2f, 3f, 4f));
            block.SetColor(idColor, new Color(0.25f, 0.5f, 0.75f, 1f));
            block.SetMatrix(idMat, matrix);
            block.SetFloatArray(idArr, arr);

            Assert.Equal(1.5f, block.GetFloat(idFloat));
            Assert.Equal(7, block.GetInt(idInt));
            Assert.Equal(new Vector4(1f, 2f, 3f, 4f), block.GetVector(idVec));
            Assert.Equal(matrix, block.GetMatrix(idMat));
            Assert.Equal(arr, block.GetFloatArray(idArr));
            Assert.True(block.TryGetBoxedValue(idInteger, out var boxedInt));
            Assert.Equal(42, boxedInt);

            // Legacy m_Values snapshot stays synchronized.
            Assert.Equal(1.5f, (float)block.m_Values[idFloat]);
            Assert.Equal(matrix, (Matrix4x4)block.m_Values[idMat]);

            // Warm up Assign, SetPropertyBlock, and DrawnMaterial in-place path.
            other.Assign(block);
            renderer.SetPropertyBlock(block);
            var drawn1 = renderer.DrawnMaterial(0, sourceMat);
            Assert.NotSame(sourceMat, drawn1);
            Assert.Equal(1.5f, drawn1.GetFloat(idFloat));
            Assert.Equal(42, drawn1.GetInteger(idInteger));
            Assert.Equal(matrix, drawn1.GetMatrix(idMat));

            // One extra warmup cycle so Dictionary/List capacities and Material tables are settled.
            block.SetFloat(idFloat, 2.5f);
            block.SetInt(idInt, 8);
            block.SetInteger(idInteger, 43);
            block.SetVector(idVec, new Vector4(2f, 3f, 4f, 5f));
            block.SetColor(idColor, new Color(0.5f, 0.25f, 0.75f, 1f));
            block.SetMatrix(idMat, Matrix4x4.Translate(new Vector3(4f, 5f, 6f)));
            other.Assign(block);
            renderer.SetPropertyBlock(block);
            var drawnWarm = renderer.DrawnMaterial(0, sourceMat);
            Assert.Same(drawn1, drawnWarm);

            // Measure steady-state allocations: setters, getters, Assign, SetPropertyBlock, DrawnMaterial must be 0 bytes!
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 64; i++)
            {
                float f = 3f + i;
                var v = new Vector4(f, f + 1f, f + 2f, f + 3f);
                var c = new Color(0.1f, 0.2f, 0.3f, 1f);
                var m = Matrix4x4.Translate(new Vector3(f, 0f, 0f));

                block.SetFloat(idFloat, f);
                block.SetInt(idInt, i);
                block.SetInteger(idInteger, i + 100);
                block.SetVector(idVec, v);
                block.SetColor(idColor, c);
                block.SetMatrix(idMat, m);

                _ = block.GetFloat(idFloat);
                _ = block.GetInt(idInt);
                _ = block.GetVector(idVec);
                _ = block.GetColor(idColor);
                _ = block.GetMatrix(idMat);

                other.Assign(block);
                renderer.SetPropertyBlock(block);
                var drawn = renderer.DrawnMaterial(0, sourceMat);
                Assert.Same(drawn1, drawn);
            }
            long allocDelta = GC.GetAllocatedBytesForCurrentThread() - allocBefore;
            Assert.Equal(0L, allocDelta);

            // Verify final in-place updated values on drawn material.
            Assert.Equal(66f, drawn1.GetFloat(idFloat));
            Assert.Equal(163, drawn1.GetInteger(idInteger));
            Assert.Equal(new Vector4(66f, 67f, 68f, 69f), drawn1.GetVector(idVec));

            // Structural change (removing _TestFloat via Clear + re-setting only _TestVec) must reset drawn from sourceMat!
            block.Clear();
            block.SetVector(idVec, new Vector4(10f, 20f, 30f, 40f));
            renderer.SetPropertyBlock(block);
            var drawnAfterStruct = renderer.DrawnMaterial(0, sourceMat);
            Assert.Same(drawn1, drawnAfterStruct);
            Assert.Equal(99f, drawnAfterStruct.GetFloat(idFloat)); // restored from sourceMat!
            Assert.Equal(new Vector4(10f, 20f, 30f, 40f), drawnAfterStruct.GetVector(idVec));

            // Texture null <-> non-null transition must trigger structural reset so sourceMat's texture is restored.
            var srcTex = Track(new Texture2D(2, 2));
            var overrideTex = Track(new Texture2D(2, 2));
            sourceMat.SetTexture(idTex, srcTex);
            block.SetTexture(idTex, overrideTex);
            renderer.SetPropertyBlock(block);
            Assert.Same(overrideTex, renderer.DrawnMaterial(0, sourceMat).GetTexture(idTex));

            block.SetTexture(idTex, null);
            renderer.SetPropertyBlock(block);
            Assert.Same(srcTex, renderer.DrawnMaterial(0, sourceMat).GetTexture(idTex));

            // ReplaceWithBoxedVector must update single-vector blocks with 0 bytes allocated.
            var windBlock = new MaterialPropertyBlock();
            windBlock.ReplaceWithBoxedVector(idVec, null, new Vector4(1f, 2f, 3f, 4f));
            long windBefore = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 64; i++)
                Assert.True(windBlock.ReplaceWithBoxedVector(idVec, null, new Vector4(i, i + 1, i + 2, i + 3)));
            Assert.Equal(0L, GC.GetAllocatedBytesForCurrentThread() - windBefore);
            Assert.Equal(new Vector4(63f, 64f, 65f, 66f), windBlock.GetVector(idVec));
        }
    }
}

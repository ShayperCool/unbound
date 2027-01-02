using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Threading;
using Unbound.Runtime;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Regression tests for streamed-scene <see cref="AssetBundle"/> background async
    /// prefetch and the strictly bounded, lifecycle-safe <see cref="BundleSceneDocumentCache"/>.</summary>
    [Collection("Frames")]
    public unsafe sealed class BundleScenePrefetchAndCacheTests : IDisposable
    {
        static readonly FieldInfo ApiField = typeof(Native).GetField("s_Api", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo ReadyField = typeof(Native).GetField("s_Ready", BindingFlags.Static | BindingFlags.NonPublic);

        static readonly object s_HookLock = new object();
        static readonly List<string> s_LoadKeys = new List<string>();
        static readonly HashSet<ulong> s_OpenBundleIds = new HashSet<ulong>();
        static ulong s_NextId;
        static string[] s_OpenFiles;
        static Func<string, byte[]> s_LoadDocuments;

        readonly object m_PrevApi;
        readonly object m_PrevReady;
        readonly Func<string, List<YDocument>> m_PrevReader;
        readonly bool m_PrevPlaying;
        readonly byte[] m_BundleMagic = { 0x55, 0x6e, 0x69, 0x74, 0x79, 0x46, 0x53, 0x00, 1, 2, 3 };

        public BundleScenePrefetchAndCacheTests()
        {
            m_PrevApi = ApiField.GetValue(null);
            m_PrevReady = ReadyField.GetValue(null);
            m_PrevReader = SceneLoader.DocumentReader;
            m_PrevPlaying = EditorSession.IsPlaying;
            try
            {
                var api = new NativeApi
                {
                    Version = NativeApi.CurrentVersion,
                    Call = &Call,
                    LoadDocuments = &LoadDocuments,
                    FreeBuffer = &Free,
                };
                Native.Initialize(&api);
                SceneLoader.DocumentReader = Native.LoadDocuments;
                EditorSession.IsPlaying = true;
                SceneManagerInternal.ResetPending();
                SceneManagerInternal.ClearLoadedForSetup();
                BundleSceneDocumentCache.Clear();
                BundleSceneDocumentCache.ResetStats();
                lock (s_HookLock)
                {
                    s_LoadKeys.Clear();
                    s_OpenBundleIds.Clear();
                    s_NextId = 19000;
                    s_OpenFiles = null;
                    s_LoadDocuments = null;
                }
            }
            catch
            {
                Dispose();
                throw;
            }
        }

        public void Dispose()
        {
            SceneManagerInternal.ResetPending();
            SceneManagerInternal.ClearLoadedForSetup();
            foreach (var bundle in AssetBundle.GetAllLoadedAssetBundles_Native())
                if (bundle.m_NativeId >= 19000) bundle.Unload(true);
            BundleSceneDocumentCache.Clear();
            lock (s_HookLock)
            {
                s_OpenFiles = null;
                s_LoadDocuments = null;
                s_OpenBundleIds.Clear();
                s_LoadKeys.Clear();
            }
            SceneLoader.DocumentReader = m_PrevReader;
            EditorSession.IsPlaying = m_PrevPlaying;
            ReadyField.SetValue(null, m_PrevReady);
            ApiField.SetValue(null, m_PrevApi);
        }

        [UnmanagedCallersOnly]
        static int Call(byte* method, int methodLength, byte* request, int requestLength, NativeBuffer* response)
        {
            string op = Encoding.UTF8.GetString(method, methodLength);
            string text = Encoding.UTF8.GetString(request, requestLength);
            string result = "{}";
            lock (s_HookLock)
            {
                if (op == "bundle-open")
                {
                    ulong id = ++s_NextId;
                    s_OpenBundleIds.Add(id);
                    var files = (s_OpenFiles ?? Array.Empty<string>())
                        .Select(p => new { path = p, serialized = true })
                        .ToArray();
                    result = JsonSerializer.Serialize(new { id, files, unityVersion = "6000.0.71f1" });
                }
                else if (op == "bundle-close")
                {
                    using var doc = JsonDocument.Parse(text);
                    s_OpenBundleIds.Remove(doc.RootElement.GetProperty("id").GetUInt64());
                }
            }
            var bytes = Encoding.UTF8.GetBytes(result);
            response->Data = (byte*)NativeMemory.Alloc((nuint)Math.Max(bytes.Length, 1));
            response->Length = bytes.Length;
            bytes.CopyTo(new Span<byte>(response->Data, bytes.Length));
            return 0;
        }

        [UnmanagedCallersOnly]
        static int LoadDocuments(byte* path, int pathLength, NativeBuffer* response)
        {
            string key = Encoding.UTF8.GetString(path, pathLength);
            Func<string, byte[]> handler;
            lock (s_HookLock)
            {
                s_LoadKeys.Add(key);
                handler = s_LoadDocuments;
            }
            byte[] data = null;
            try { data = handler?.Invoke(key); }
            catch { data = null; }
            if (data != null)
            {
                response->Data = (byte*)NativeMemory.Alloc((nuint)Math.Max(data.Length, 1));
                response->Length = data.Length;
                data.CopyTo(new Span<byte>(response->Data, data.Length));
                return 0;
            }
            var err = Encoding.UTF8.GetBytes("bundle is not loaded");
            response->Data = (byte*)NativeMemory.Alloc((nuint)err.Length);
            response->Length = err.Length;
            err.CopyTo(new Span<byte>(response->Data, err.Length));
            return 1;
        }

        [UnmanagedCallersOnly]
        static void Free(NativeBuffer buffer) => NativeMemory.Free(buffer.Data);

        static byte[] EncodeUyb1(params (int ClassId, long FileId, string TypeName, YNode Body)[] docs)
        {
            static void WriteU32(MemoryStream ms, uint v)
            {
                Span<byte> b = stackalloc byte[4];
                System.Buffers.Binary.BinaryPrimitives.WriteUInt32LittleEndian(b, v);
                ms.Write(b);
            }
            static void WriteI32(MemoryStream ms, int v)
            {
                Span<byte> b = stackalloc byte[4];
                System.Buffers.Binary.BinaryPrimitives.WriteInt32LittleEndian(b, v);
                ms.Write(b);
            }
            static void WriteI64(MemoryStream ms, long v)
            {
                Span<byte> b = stackalloc byte[8];
                System.Buffers.Binary.BinaryPrimitives.WriteInt64LittleEndian(b, v);
                ms.Write(b);
            }
            static void WriteStr(MemoryStream ms, string s)
            {
                var b = Encoding.UTF8.GetBytes(s ?? "");
                WriteU32(ms, (uint)b.Length);
                ms.Write(b);
            }
            static void WriteNode(MemoryStream ms, YNode node)
            {
                if (node == null || node.Kind == YKind.Null) { ms.WriteByte(0); return; }
                if (node.Kind == YKind.Scalar) { ms.WriteByte(1); WriteStr(ms, node.Scalar); return; }
                if (node.Kind == YKind.Seq)
                {
                    ms.WriteByte(2);
                    WriteU32(ms, (uint)node.Items.Length);
                    foreach (var item in node.Items) WriteNode(ms, item);
                    return;
                }
                ms.WriteByte(3);
                WriteU32(ms, (uint)node.Keys.Length);
                for (int i = 0; i < node.Keys.Length; i++) { WriteStr(ms, node.Keys[i]); WriteNode(ms, node.Values[i]); }
            }

            using var ms = new MemoryStream();
            ms.Write("UYB1"u8);
            WriteU32(ms, (uint)docs.Length);
            foreach (var (classId, fileId, typeName, body) in docs)
            {
                WriteI32(ms, classId);
                WriteI64(ms, fileId);
                ms.WriteByte(0);
                WriteStr(ms, typeName);
                WriteNode(ms, body);
            }
            return ms.ToArray();
        }

        static (int, long, string, YNode) StreamedSceneHeaderDoc(string bundleName, string scenePath, string sceneFile) =>
            (142, 1L, "AssetBundle", TestYaml.DocumentBody($@"AssetBundle:
  m_Name: {bundleName}
  m_PreloadTable: []
  m_Container: []
  m_IsStreamedSceneAssetBundle: 1
  m_SceneHashes:
  - first: {scenePath}
    second: {sceneFile}
"));

        static (int, long, string, YNode)[] MakeSimpleSceneDocs(string rootName, string childName, float x, float y, float z) =>
            new[]
            {
                (1, 100L, "GameObject", TestYaml.DocumentBody($@"GameObject:
  m_ObjectHideFlags: 0
  m_Component:
  - component: {{fileID: 101}}
  m_Layer: 0
  m_Name: {rootName}
  m_TagString: Untagged
  m_IsActive: 1
")),
                (4, 101L, "Transform", TestYaml.DocumentBody($@"Transform:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}
  m_LocalPosition: {{x: {x}, y: {y}, z: {z}}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_Children:
  - {{fileID: 201}}
  m_Father: {{fileID: 0}}
")),
                (1, 200L, "GameObject", TestYaml.DocumentBody($@"GameObject:
  m_ObjectHideFlags: 0
  m_Component:
  - component: {{fileID: 201}}
  m_Layer: 0
  m_Name: {childName}
  m_TagString: Untagged
  m_IsActive: 1
")),
                (4, 201L, "Transform", TestYaml.DocumentBody(@"Transform:
  m_ObjectHideFlags: 0
  m_GameObject: {fileID: 200}
  m_LocalRotation: {x: 0, y: 0, z: 0, w: 1}
  m_LocalPosition: {x: 1, y: 2, z: 3}
  m_LocalScale: {x: 1, y: 1, z: 1}
  m_Children: []
  m_Father: {fileID: 101}
")),
            };

        AssetBundle OpenSceneBundle(string bundleName, string scenePath, string sceneFile, Func<string, byte[]> sceneDocsByKey)
        {
            string sharedFile = sceneFile + ".sharedAssets";
            var headerBytes = EncodeUyb1(StreamedSceneHeaderDoc(bundleName, scenePath, sceneFile));
            Func<string, byte[]> prev;
            lock (s_HookLock)
            {
                s_OpenFiles = new[] { sceneFile, sharedFile };
                prev = s_LoadDocuments;
                s_LoadDocuments = key =>
                {
                    if (key.EndsWith("/" + sharedFile, StringComparison.Ordinal))
                        return headerBytes;
                    if (key.EndsWith("/" + sceneFile, StringComparison.Ordinal))
                        return sceneDocsByKey(key);
                    return prev?.Invoke(key);
                };
            }
            var bundle = AssetBundle.LoadFromMemory(m_BundleMagic);
            Assert.NotNull(bundle);
            Assert.True(bundle.isStreamedSceneAssetBundle);
            Assert.Contains(scenePath, bundle.GetAllScenePaths());
            return bundle;
        }

        static void StepFrames(int count)
        {
            for (int i = 0; i < count; i++)
            {
                Time.BeginFrame(1.0 / 60.0);
                SceneManagerInternal.PreparePending();
                SceneManagerInternal.ProcessPending();
            }
        }

        static int CountNativeReadsForFile(string sceneFile)
        {
            lock (s_HookLock)
                return s_LoadKeys.Count(k => k.StartsWith("bundle:", StringComparison.Ordinal)
                    && !k.StartsWith("bundle:header:", StringComparison.Ordinal)
                    && k.EndsWith("/" + sceneFile, StringComparison.Ordinal));
        }

        [Fact]
        public void ReloadingBundledScene_HitsBoundedCacheAndProducesIdenticalHierarchy()
        {
            const string scenePath = "Assets/Scenes/CacheLevel.unity";
            const string sceneFile = "CAB-cachelevel01";
            var sceneBytes = EncodeUyb1(MakeSimpleSceneDocs("LevelRoot", "ChildProp", 3f, 4f, 5f));
            var bundle = OpenSceneBundle("cache_level_pkg", scenePath, sceneFile, _ => sceneBytes);

            GameObject firstRoot = null;
            for (int reload = 0; reload < 6; reload++)
            {
                SceneManager.LoadScene("CacheLevel", LoadSceneMode.Single);
                StepFrames(3);

                var active = SceneManager.GetActiveScene();
                Assert.True(active.IsValid());
                Assert.Equal("CacheLevel", active.name);

                var roots = active.GetRootGameObjects();
                Assert.Single(roots);
                Assert.Equal("LevelRoot", roots[0].name);
                Assert.Equal(new Vector3(3f, 4f, 5f), roots[0].transform.localPosition);
                Assert.Equal(1, roots[0].transform.childCount);
                Assert.Equal("ChildProp", roots[0].transform.GetChild(0).name);
                Assert.Equal(new Vector3(1f, 2f, 3f), roots[0].transform.GetChild(0).localPosition);

                if (reload == 0)
                    firstRoot = roots[0];
                else
                {
                    Assert.NotSame(firstRoot, roots[0]);
                    Assert.True(firstRoot.m_Destroyed);
                }
            }

            Assert.Equal(1, CountNativeReadsForFile(sceneFile));
            Assert.Equal(1, BundleSceneDocumentCache.Count);
            Assert.True(BundleSceneDocumentCache.HitCount >= 5);
            Assert.True(BundleSceneDocumentCache.TotalEstimatedBytes > 0);
            Assert.True(BundleSceneDocumentCache.TotalEstimatedBytes <= BundleSceneDocumentCache.MaxTotalBytes);

            bundle.Unload(true);
        }

        [Theory]
        [InlineData(true)]
        [InlineData(false)]
        public void UnloadingAssetBundle_InvalidatesCachedSceneAndPreventsStaleReadsOnReusedId(bool unloadAllLoadedObjects)
        {
            const string scenePath = "Assets/Scenes/SwapLevel.unity";
            const string sceneFile = "CAB-swaplevel01";
            var v1Bytes = EncodeUyb1(MakeSimpleSceneDocs("VersionOneRoot", "ChildV1", 1f, 0f, 0f));
            var v2Bytes = EncodeUyb1(MakeSimpleSceneDocs("VersionTwoRoot", "ChildV2", 9f, 0f, 0f));

            var bundle1 = OpenSceneBundle("swap_v1", scenePath, sceneFile, _ => v1Bytes);
            ulong firstId = bundle1.m_NativeId;

            SceneManager.LoadScene("SwapLevel", LoadSceneMode.Single);
            StepFrames(3);
            Assert.Equal("VersionOneRoot", SceneManager.GetActiveScene().GetRootGameObjects()[0].name);
            Assert.Equal(1, BundleSceneDocumentCache.Count);
            Assert.Equal(1, CountNativeReadsForFile(sceneFile));

            // Unload bundle1: pruning immediately drops the cached scene entry and frees estimated bytes.
            bundle1.Unload(unloadAllLoadedObjects);
            BundleSceneDocumentCache.PruneUnloaded();
            Assert.Equal(0, BundleSceneDocumentCache.Count);
            Assert.Equal(0, BundleSceneDocumentCache.TotalEstimatedBytes);

            // Re-seed cache then unload and immediately open a new bundle with the EXACT SAME numeric
            // m_NativeId (worst-case handle reuse control): WeakReference<AssetBundle> instance
            // identity check must still reject the old entry and read fresh v2 documents.
            lock (s_HookLock) s_NextId = firstId - 1;
            var bundle2 = OpenSceneBundle("swap_v2", scenePath, sceneFile, _ => v2Bytes);
            Assert.Equal(firstId, bundle2.m_NativeId);

            SceneManager.LoadScene("SwapLevel", LoadSceneMode.Single);
            StepFrames(3);
            var roots = SceneManager.GetActiveScene().GetRootGameObjects();
            Assert.Single(roots);
            Assert.Equal("VersionTwoRoot", roots[0].name);
            Assert.Equal(new Vector3(9f, 0f, 0f), roots[0].transform.localPosition);
            Assert.Equal(2, CountNativeReadsForFile(sceneFile));

            // Also verify unloading without reopening prevents stale cache hits on the same handle.
            string staleKey = $"bundle:{bundle2.m_NativeId}/{sceneFile}";
            Assert.True(BundleSceneDocumentCache.TryGet(staleKey, Native.LoadDocuments, out _));
            bundle2.Unload(unloadAllLoadedObjects);
            Assert.False(BundleSceneDocumentCache.TryGet(staleKey, Native.LoadDocuments, out _));
            Assert.Equal(0, BundleSceneDocumentCache.Count);
        }

        [Fact]
        public void CacheEnforcesStrictEntryCapByteCapAndLowMemoryEviction()
        {
            var b1 = OpenSceneBundle("cap_1", "Assets/Scenes/Cap1.unity", "CAB-cap01",
                _ => EncodeUyb1(MakeSimpleSceneDocs("CapRoot1", "C1", 1, 0, 0)));
            var b2 = OpenSceneBundle("cap_2", "Assets/Scenes/Cap2.unity", "CAB-cap02",
                _ => EncodeUyb1(MakeSimpleSceneDocs("CapRoot2", "C2", 2, 0, 0)));
            var b3 = OpenSceneBundle("cap_3", "Assets/Scenes/Cap3.unity", "CAB-cap03",
                _ => EncodeUyb1(MakeSimpleSceneDocs("CapRoot3", "C3", 3, 0, 0)));
            var bBig = OpenSceneBundle("cap_big", "Assets/Scenes/CapBig.unity", "CAB-capbig",
                _ => EncodeUyb1(MakeSimpleSceneDocs("CapRootBig", "CBig", 4, 0, 0)));

            // Load Cap1 and Cap2 -> fills MaxEntries (2).
            SceneManager.LoadScene("Cap1", LoadSceneMode.Single);
            StepFrames(3);
            SceneManager.LoadScene("Cap2", LoadSceneMode.Single);
            StepFrames(3);
            Assert.Equal(BundleSceneDocumentCache.MaxEntries, BundleSceneDocumentCache.Count);

            // Touch Cap1 so Cap2 becomes LRU victim, then load Cap3 -> Cap2 must be evicted.
            SceneManager.LoadScene("Cap1", LoadSceneMode.Single);
            StepFrames(3);
            Assert.Equal(1, CountNativeReadsForFile("CAB-cap01"));

            SceneManager.LoadScene("Cap3", LoadSceneMode.Single);
            StepFrames(3);
            Assert.Equal(BundleSceneDocumentCache.MaxEntries, BundleSceneDocumentCache.Count);

            // Cap1 must still hit cache; Cap2 must miss and re-read from native.
            SceneManager.LoadScene("Cap1", LoadSceneMode.Single);
            StepFrames(3);
            Assert.Equal(1, CountNativeReadsForFile("CAB-cap01"));

            // Storing an oversized scene (> MaxTotalBytes) must be rejected without evicting smaller entries.
            var hugeDocs = new List<YDocument>
            {
                new YDocument
                {
                    ClassId = 28,
                    FileId = 999,
                    TypeName = "Texture2D",
                    Body = new YNode
                    {
                        Kind = YKind.Map,
                        Keys = new[] { "image data" },
                        Values = new[] { new YNode { Kind = YKind.Scalar, RawBytes = new byte[BundleSceneDocumentCache.MaxTotalBytes + 64] } },
                    },
                },
            };
            string bigKey = $"bundle:{bBig.m_NativeId}/CAB-capbig";
            BundleSceneDocumentCache.Store(bigKey, bBig, Native.LoadDocuments, hugeDocs);
            Assert.Equal(BundleSceneDocumentCache.MaxEntries, BundleSceneDocumentCache.Count);
            Assert.True(BundleSceneDocumentCache.TotalEstimatedBytes <= BundleSceneDocumentCache.MaxTotalBytes);
            Assert.False(BundleSceneDocumentCache.TryGet(bigKey, Native.LoadDocuments, out _));
            Assert.True(BundleSceneDocumentCache.TryGet($"bundle:{b1.m_NativeId}/CAB-cap01", Native.LoadDocuments, out _));

            // Application.Internal_LowMemory must clear the entire cache immediately.
            Application.Internal_LowMemory();
            Assert.Equal(0, BundleSceneDocumentCache.Count);
            Assert.Equal(0, BundleSceneDocumentCache.TotalEstimatedBytes);

            b1.Unload(true);
            b2.Unload(true);
            b3.Unload(true);
            bBig.Unload(true);
        }

        [Fact]
        public void LoadSceneAsyncOnBundledScene_PrefetchesOffMainThreadAndReusesCacheOnReload()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            const string scenePath = "Assets/Scenes/AsyncLevel.unity";
            const string sceneFile = "CAB-asynclevel01";
            var sceneBytes = EncodeUyb1(MakeSimpleSceneDocs("AsyncRoot", "AsyncChild", 7f, 8f, 9f));
            int mainThreadId = Environment.CurrentManagedThreadId;
            int bgThreadId = 0;

            using var enteredBg = new ManualResetEventSlim(false);
            using var releaseBg = new ManualResetEventSlim(false);

            var bundle = OpenSceneBundle("async_pkg", scenePath, sceneFile, _ =>
            {
                Volatile.Write(ref bgThreadId, Environment.CurrentManagedThreadId);
                enteredBg.Set();
                Assert.True(releaseBg.Wait(TimeSpan.FromSeconds(5)));
                return sceneBytes;
            });

            var op = SceneManager.LoadSceneAsync("AsyncLevel", LoadSceneMode.Single);
            Assert.NotNull(op);

            // Frame 1: PreparePending launches background prefetch without blocking on the gate.
            Time.BeginFrame(1.0 / 60.0);
            SceneManagerInternal.PreparePending();
            SceneManagerInternal.ProcessPending();
            Assert.True(enteredBg.Wait(TimeSpan.FromSeconds(5)), "background bundle scene prefetch did not start");
            Assert.NotEqual(mainThreadId, Volatile.Read(ref bgThreadId));
            Assert.False(op.isDone);
            Assert.True(op.progress < 0.9f, $"expected in-flight async progress < 0.9, got {op.progress}");

            // Release background decode and complete activation.
            releaseBg.Set();
            for (int step = 0; step < 10 && !op.isDone; step++)
            {
                Thread.Sleep(5);
                Time.BeginFrame(1.0 / 60.0);
                SceneManagerInternal.PreparePending();
                SceneManagerInternal.ProcessPending();
            }

            Assert.True(op.isDone);
            Assert.Equal(1, CountNativeReadsForFile(sceneFile));
            var roots = SceneManager.GetActiveScene().GetRootGameObjects();
            Assert.Single(roots);
            Assert.Equal("AsyncRoot", roots[0].name);
            Assert.Equal(new Vector3(7f, 8f, 9f), roots[0].transform.localPosition);

            // Second LoadSceneAsync of the same bundled scene hits the cache with zero native re-read.
            var reloadOp = SceneManager.LoadSceneAsync("AsyncLevel", LoadSceneMode.Single);
            Assert.NotNull(reloadOp);
            for (int step = 0; step < 6 && !reloadOp.isDone; step++)
            {
                Time.BeginFrame(1.0 / 60.0);
                SceneManagerInternal.PreparePending();
                SceneManagerInternal.ProcessPending();
            }
            Assert.True(reloadOp.isDone);
            Assert.Equal(1, CountNativeReadsForFile(sceneFile));
            Assert.Equal("AsyncRoot", SceneManager.GetActiveScene().GetRootGameObjects()[0].name);

            bundle.Unload(true);
        }

        [Fact]
        public void LoadSceneAsyncOnBundledScene_HandlesConcurrentBundleUnloadSafelyWithoutStaleData()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            const string scenePath = "Assets/Scenes/RaceLevel.unity";
            const string sceneFile = "CAB-racelevel01";
            var sceneBytes = EncodeUyb1(MakeSimpleSceneDocs("StaleRaceRoot", "StaleChild", 1f, 2f, 3f));

            using var enteredBg = new ManualResetEventSlim(false);
            using var releaseBg = new ManualResetEventSlim(false);
            int bgCalls = 0;

            var bundle = OpenSceneBundle("race_pkg", scenePath, sceneFile, key =>
            {
                int call = Interlocked.Increment(ref bgCalls);
                if (call == 1)
                {
                    // Simulate an Arc<OpenBundle>-pinned in-flight background read that returns
                    // bytes even after the main thread calls bundle.Unload(true) concurrently.
                    enteredBg.Set();
                    Assert.True(releaseBg.Wait(TimeSpan.FromSeconds(5)));
                    return sceneBytes;
                }
                // Any subsequent main-thread fallback read after unload fails cleanly as closed.
                return null;
            });

            var op = SceneManager.LoadSceneAsync("RaceLevel", LoadSceneMode.Additive);
            Assert.NotNull(op);

            Time.BeginFrame(1.0 / 60.0);
            SceneManagerInternal.PreparePending();
            SceneManagerInternal.ProcessPending();
            Assert.True(enteredBg.Wait(TimeSpan.FromSeconds(5)), "background prefetch did not start");

            // Unload the AssetBundle on the main thread while background decode is still running.
            bundle.Unload(true);
            releaseBg.Set();

            for (int step = 0; step < 10 && !op.isDone; step++)
            {
                Thread.Sleep(5);
                Time.BeginFrame(1.0 / 60.0);
                SceneManagerInternal.PreparePending();
                SceneManagerInternal.ProcessPending();
            }

            Assert.True(op.isDone);
            Assert.Equal(0, BundleSceneDocumentCache.Count);
            Assert.Null(GameObject.Find("StaleRaceRoot"));
        }

        [Fact]
        public void SyncLoadScene_BundleScenePrefetchesOffMainOnEnqueueFrameAndHandsOff()
        {
            const string scenePath = "Assets/Scenes/SyncBundle.unity";
            const string sceneFile = "CAB-syncbundle01";
            var sceneBytes = EncodeUyb1(MakeSimpleSceneDocs("SyncBundleRoot", "SyncChild", 2f, 3f, 4f));

            int mainThreadId = Environment.CurrentManagedThreadId;
            int loadThreadId = -1;
            using var decodedGate = new ManualResetEventSlim(false);

            var bundle = OpenSceneBundle("sync_bundle_pkg", scenePath, sceneFile, _ =>
            {
                Volatile.Write(ref loadThreadId, Environment.CurrentManagedThreadId);
                decodedGate.Set();
                return sceneBytes;
            });

            SceneManager.LoadScene("SyncBundle", LoadSceneMode.Single);

            // Synchronous LoadScene for a bundle: scene must kick off off-main decode on the
            // enqueue frame BEFORE StepFrames advances to the next frame!
            Assert.True(decodedGate.Wait(TimeSpan.FromSeconds(5)), "sync LoadScene for bundle: scene should prefetch documents off-main immediately");
            Assert.NotEqual(mainThreadId, Volatile.Read(ref loadThreadId));
            Assert.Equal(1, CountNativeReadsForFile(sceneFile));

            StepFrames(3);
            var root = GameObject.Find("SyncBundleRoot");
            Assert.NotNull(root);
            Assert.Equal(new Vector3(2f, 3f, 4f), root.transform.localPosition);
            // Must consume the prefetched documents with zero redundant main-thread reads.
            Assert.Equal(1, CountNativeReadsForFile(sceneFile));
            bundle.Unload(true);
        }
    }
}

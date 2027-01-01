using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Regression tests for AssetBundle memory eviction, <c>Unload(false)</c> vs
    /// <c>Unload(true)</c> semantics (Unity 6000.0 contract), <see cref="Resources.UnloadUnusedAssets"/>
    /// reclamation of open-bundle leaf assets (with <c>bundle:ids:</c> reload) and
    /// <c>Unload(false)</c>-orphaned assets, and zero-copy <see cref="MemoryStream"/> loading.</summary>
    [Collection("Frames")]
    public unsafe class AssetBundleMemoryLifecycleTests : IDisposable
    {
        static readonly FieldInfo Api = typeof(Native).GetField("s_Api", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo Ready = typeof(Native).GetField("s_Ready", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly List<string> s_Opens = new List<string>();
        static readonly List<ulong> s_Closes = new List<ulong>();
        static int s_TrimNativeCachesCalls;
        static readonly List<ulong> s_ReleasedTextures = new List<ulong>();
        static readonly List<string> s_LoadKeys = new List<string>();
        static ulong s_NextId;
        static string[] s_OpenFiles;
        static Func<string, byte[]> s_LoadDocuments;
        static bool s_FailBundleAudioPrepare;
        static int s_BundleAudioPrepareCalls;
        static int s_BundleAudioReleaseCalls;
        const string ResourceGuid = "011c6488b0444d2cb8e89e22375590f2";
        static int s_FindCalls, s_FindThread;

        readonly object previousApi, previousReady;
        readonly byte[] bundleHeader = { 0x55, 0x6e, 0x69, 0x74, 0x79, 0x46, 0x53, 0x00, 4, 5, 6 };

        public AssetBundleMemoryLifecycleTests()
        {
            previousApi = Api.GetValue(null);
            previousReady = Ready.GetValue(null);
            try
            {
                var api = new NativeApi
                {
                    Version = NativeApi.CurrentVersion,
                    Call = &Call,
                    LoadDocuments = &LoadDocuments,
                    FreeBuffer = &Free,
                    ReleaseTexture = &ReleaseTexture,
                };
                Native.Initialize(&api);
                s_Opens.Clear();
                s_Closes.Clear();
                s_TrimNativeCachesCalls = 0;
                s_ReleasedTextures.Clear();
                s_LoadKeys.Clear();
                s_NextId = 9800;
                s_OpenFiles = null;
                s_LoadDocuments = null;
                s_FailBundleAudioPrepare = false;
                s_BundleAudioPrepareCalls = 0;
                s_BundleAudioReleaseCalls = 0;
                AssetBundle.ResetAudioPrepareSupportForTests();
            }
            catch
            {
                Dispose();
                throw;
            }
        }

        static AsyncOperation UnloadUnused()
        {
            AsyncOperation operation;
            using (TestRelease.Pin(TestRelease.Unmeasured))
                operation = Resources.UnloadUnusedAssets();
            Assert.True(operation.isDone);
            return operation;
        }

        public void Dispose()
        {
            foreach (var bundle in AssetBundle.GetAllLoadedAssetBundles_Native())
                if (bundle.m_NativeId >= 9800) bundle.Unload(true);
            s_OpenFiles = null;
            s_LoadDocuments = null;
            s_FailBundleAudioPrepare = false;
            AssetBundle.ResetAudioPrepareSupportForTests();
            UnloadUnused();
            Ready.SetValue(null, previousReady);
            Api.SetValue(null, previousApi);
        }

        [UnmanagedCallersOnly]
        static int Call(byte* method, int methodLength, byte* request, int requestLength, NativeBuffer* response)
        {
            string operation = Encoding.UTF8.GetString(method, methodLength);
            string text = Encoding.UTF8.GetString(request, requestLength);
            string result = "{}";
            if (operation == "resources-find")
            {
                s_FindCalls++;
                s_FindThread = Environment.CurrentManagedThreadId;
                result = JsonSerializer.Serialize(new[] { new { guid = ResourceGuid, path = "Assets/Resources/warm.mat" } });
            }
            else if (operation == "asset-info" && text.Contains(ResourceGuid))
                result = JsonSerializer.Serialize(new { guid = ResourceGuid, path = "Assets/Resources/warm.mat", kind = "yaml", mainFileId = 42 });
            else if (operation == "bundle-open")
            {
                s_Opens.Add(text);
                var files = (s_OpenFiles ?? Array.Empty<string>())
                    .Select(p => new { path = p, serialized = true })
                    .ToArray();
                result = JsonSerializer.Serialize(new { id = ++s_NextId, files, unityVersion = "6000.0.71f1" });
            }
            else if (operation == "bundle-close")
            {
                using var json = JsonDocument.Parse(text);
                s_Closes.Add(json.RootElement.GetProperty("id").GetUInt64());
            }
            else if (operation == "bundle-trim-caches")
            {
                s_TrimNativeCachesCalls++;
                result = "{\"freedBytes\":0}";
            }
            else if (operation == "bundle-audio-prepare")
            {
                System.Threading.Interlocked.Increment(ref s_BundleAudioPrepareCalls);
                if (s_FailBundleAudioPrepare)
                {
                    var err = Encoding.UTF8.GetBytes("unknown rpc: bundle-audio-prepare");
                    response->Data = (byte*)NativeMemory.Alloc((nuint)err.Length);
                    response->Length = err.Length;
                    err.CopyTo(new Span<byte>(response->Data, err.Length));
                    return 1;
                }
            }
            else if (operation == "bundle-audio-release")
            {
                System.Threading.Interlocked.Increment(ref s_BundleAudioReleaseCalls);
                if (s_FailBundleAudioPrepare)
                {
                    var err = Encoding.UTF8.GetBytes("unknown rpc: bundle-audio-release");
                    response->Data = (byte*)NativeMemory.Alloc((nuint)err.Length);
                    response->Length = err.Length;
                    err.CopyTo(new Span<byte>(response->Data, err.Length));
                    return 1;
                }
            }
            var outBytes = Encoding.UTF8.GetBytes(result);
            response->Data = (byte*)NativeMemory.Alloc((nuint)Math.Max(outBytes.Length, 1));
            response->Length = outBytes.Length;
            outBytes.CopyTo(new Span<byte>(response->Data, outBytes.Length));
            return 0;
        }

        [UnmanagedCallersOnly]
        static int LoadDocuments(byte* path, int pathLength, NativeBuffer* response)
        {
            string key = Encoding.UTF8.GetString(path, pathLength);
            s_LoadKeys.Add(key);
            var data = s_LoadDocuments?.Invoke(key);
            if (data != null)
            {
                response->Data = (byte*)NativeMemory.Alloc((nuint)Math.Max(data.Length, 1));
                response->Length = data.Length;
                data.CopyTo(new Span<byte>(response->Data, data.Length));
                return 0;
            }
            var err = Encoding.UTF8.GetBytes("missing bundle documents");
            response->Data = (byte*)NativeMemory.Alloc((nuint)err.Length);
            response->Length = err.Length;
            err.CopyTo(new Span<byte>(response->Data, err.Length));
            return 1;
        }

        [UnmanagedCallersOnly]
        static void Free(NativeBuffer buffer) => NativeMemory.Free(buffer.Data);

        [UnmanagedCallersOnly]
        static void ReleaseTexture(ulong handle) => s_ReleasedTextures.Add(handle);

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

        static (int, long, string, YNode) TextureDoc(long fileId, string name) =>
            (28, fileId, "Texture2D", TestYaml.DocumentBody($@"Texture2D:
  m_ObjectHideFlags: 0
  m_Name: {name}
  m_Width: 2
  m_Height: 2
  m_CompleteImageSize: 16
  m_TextureFormat: 4
  m_MipCount: 1
  m_IsReadable: 1
  image data: ffffffff000000ffffffff000000ffff
"));

        static (int, long, string, YNode) TextDoc(long fileId, string name, string text) =>
            (49, fileId, "TextAsset", TestYaml.DocumentBody($@"TextAsset:
  m_Name: {name}
  m_Script: {text}
"));

        static Func<string, byte[]> MakeBundleDocProvider(
            (int, long, string, YNode) headerDoc,
            (int, long, string, YNode)[] allDocs,
            HashSet<long> closureDecoded = null)
        {
            return key =>
            {
                if (key.StartsWith("bundle:header:", StringComparison.Ordinal))
                    return EncodeUyb1(headerDoc);
                if (key.StartsWith("bundle:closure:", StringComparison.Ordinal))
                {
                    int hash = key.LastIndexOf('#');
                    var seeds = key.Substring(hash + 1).Split(',', StringSplitOptions.RemoveEmptyEntries).Select(long.Parse);
                    var selected = new List<(int, long, string, YNode)>();
                    foreach (var id in seeds)
                    {
                        // Simulate native OpenBundle::closure_decoded skipping already-decoded IDs.
                        if (closureDecoded != null && !closureDecoded.Add(id)) continue;
                        var match = allDocs.FirstOrDefault(d => d.Item2 == id);
                        if (match.Item2 != 0) selected.Add(match);
                    }
                    return EncodeUyb1(selected.ToArray());
                }
                if (key.StartsWith("bundle:ids:", StringComparison.Ordinal))
                {
                    int hash = key.LastIndexOf('#');
                    var wanted = new HashSet<long>(key.Substring(hash + 1).Split(',', StringSplitOptions.RemoveEmptyEntries).Select(long.Parse));
                    return EncodeUyb1(allDocs.Where(d => wanted.Contains(d.Item2)).ToArray());
                }
                return EncodeUyb1(allDocs);
            };
        }

        [Fact]
        public void NativeWarmBurstReusesLookupUntilResourceIndexChanges()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var saved = (EditorSession.IsPlaying, Time.s_FrameCount);
            try
            {
                SceneManagement.SceneManagerInternal.ResetPending();
                EditorSession.IsPlaying = true;
                AssetDatabaseRuntime.InvalidateMissingInfo();
                s_FindCalls = 0;
                var data = EncodeUyb1((21, 42, "Material", TestYaml.DocumentBody("Material:\n  m_Name: warm\n")));
                s_LoadDocuments = _ => data;
                var first = Resources.LoadAsync<Material>("warm");
                var value = Assert.IsType<Material>(first.asset);
                Assert.Equal(1, s_FindCalls);
                Assert.NotEqual(Environment.CurrentManagedThreadId, s_FindThread);
                int callbacks = 0;
                for (int i = 0; i < 256; i++)
                    Resources.LoadAsync<Material>("warm").completed += _ => callbacks++;
                Time.s_FrameCount++;
                SceneManagement.SceneManagerInternal.PreparePending();
                for (int i = 0; i < 256 && callbacks != 256; i++)
                {
                    SceneManagement.SceneManagerInternal.PreparePending();
                    SceneManagement.SceneManagerInternal.ProcessPending();
                }
                Assert.False(AssetPreparation.Busy);
                Assert.Equal(256, callbacks);
                Assert.Equal(1, s_FindCalls);
                Assert.Single(s_LoadKeys);
                AssetDatabaseRuntime.InvalidateInfo(ResourceGuid);
                Assert.Same(value, Resources.LoadAsync<Material>("warm").asset);
                Assert.Equal(2, s_FindCalls);
            }
            finally
            {
                SceneManagement.SceneManagerInternal.ResetPending();
                AssetDatabaseRuntime.Invalidate(ResourceGuid);
                AssetDatabaseRuntime.ForgetPersistentIds(ResourceGuid);
                (EditorSession.IsPlaying, Time.s_FrameCount) = saved;
            }
        }

        [Theory]
        [InlineData(true)]
        [InlineData(false)]
        public void UnloadReleasesIndexedNames(bool destroy)
        {
            var bundle = AssetBundle.LoadFromMemory(bundleHeader);
            var path = IndexNonInternedName(bundle);
            bundle.Unload(destroy);
            GC.Collect();
            Assert.False(path.IsAlive);
            GC.KeepAlive(bundle);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference IndexNonInternedName(AssetBundle bundle)
        {
            var path = "assets/" + new string('a', 128) + ".png";
            bundle.m_Container.Add((path, 0, 0, 1));
            Assert.True(bundle.Contains(path));
            Assert.True(bundle.Contains(Path.GetFileName(path)));
            Assert.True(bundle.Contains(Path.GetFileNameWithoutExtension(path)));
            return new WeakReference(path);
        }

        [Fact]
        public void AmbiguousNamesKeepTypeFilteringOrderAndUnloadIsolation()
        {
            // The first three paths reproduce the 6000.0.71f1 Editor control. The last
            // entry repeats an asset to check ordered deduplication independently.
            var header = (142, 1L, "AssetBundle", TestYaml.DocumentBody(@"AssetBundle:
  m_Name: duplicates
  m_PathFlags: 7
  m_Container:
  - first: assets/a/note.txt
    second:
      asset: {fileID: 10}
  - first: assets/b/note.png
    second:
      asset: {fileID: 20}
  - first: assets/z/note.txt
    second:
      asset: {fileID: 30}
  - first: assets/z/note.txt
    second:
      asset: {fileID: 10}
"));
            s_OpenFiles = new[] { "CAB-duplicates" };
            s_LoadDocuments = MakeBundleDocProvider(header, new[] { header,
                TextDoc(10, "note", "first"), TextureDoc(20, "note"), TextDoc(30, "note", "last") });
            var bundle = AssetBundle.LoadFromMemory(bundleHeader);
            Assert.NotNull(bundle);
            var first = Assert.IsType<TextAsset>(bundle.LoadAsset("NoTe"));
            Assert.Equal("first", first.text);
            var last = bundle.LoadAsset<TextAsset>(@"Assets\Z\Note.txt");
            Assert.Equal("last", last.text);
            var texture = bundle.LoadAsset<Texture2D>("NOTE");
            Assert.NotNull(texture);
            Assert.Same(texture, bundle.LoadAsset("Note.png"));
            Assert.Null(bundle.LoadAsset<Texture2D>("note.txt"));
            Assert.Equal(new[] { first, last }, bundle.LoadAssetWithSubAssets<TextAsset>("NOTE.TXT"));
            Assert.Equal(new Object[] { first, texture, last }, bundle.LoadAssetWithSubAssets("note"));
            Assert.Equal(new Object[] { first, texture, last }, bundle.LoadAllAssets());
            Assert.Null(bundle.LoadAsset("missing"));
            Assert.Empty(bundle.LoadAssetWithSubAssets("missing"));

            // A hit on an already loaded main asset has no decoding or result array to pay for.
            AllocationMeasurement.EmptyAllocationContext();
            long before = GC.GetAllocatedBytesForCurrentThread();
            var cached = bundle.LoadAsset("NoTe");
            long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
            Assert.Same(first, cached);
            Assert.Equal(0L, allocated);

            bundle.Unload(false);
            Assert.False(bundle.Contains("Note"));
            Assert.False(bundle.Contains("assets/a/note.txt"));
            Assert.Throws<NullReferenceException>(() => bundle.LoadAsset("note"));
            Assert.Throws<NullReferenceException>(() => bundle.LoadAssetWithSubAssets("note"));
            Assert.Equal("first", first.text);

            var reloaded = AssetBundle.LoadFromMemory(bundleHeader);
            Assert.NotSame(first, reloaded.LoadAsset("note"));
            Assert.Equal("first", reloaded.LoadAsset<TextAsset>("note").text);
            reloaded.Unload(true);
            Assert.False(reloaded.Contains("note.txt"));
            Object.DestroyImmediate(first, true);
            Object.DestroyImmediate(last, true);
            Object.DestroyImmediate(texture, true);
        }

        [Fact]
        public void UnloadFalseReleasesBundleMetadataWhileKeepingLoadedAssetsUsableAndUnloadTrueDestroysThem()
        {
            var headerDoc = (142, 1L, "AssetBundle", TestYaml.DocumentBody(@"AssetBundle:
  m_Name: lifecycle_pkg
  m_PreloadTable:
  - {fileID: 100}
  - {fileID: 200}
  m_Container:
  - first: assets/hero.png
    second:
      preloadIndex: 0
      preloadSize: 1
      asset: {fileID: 100}
  - first: assets/info.txt
    second:
      preloadIndex: 1
      preloadSize: 1
      asset: {fileID: 200}
"));
            var texDoc = TextureDoc(100, "hero");
            var txtDoc = TextDoc(200, "info", "bundle-payload");
            var allDocs = new[] { headerDoc, texDoc, txtDoc };

            s_OpenFiles = new[] { "CAB-unload-false" };
            s_LoadDocuments = MakeBundleDocProvider(headerDoc, allDocs);

            // Control 1: Unload(false) closes the native archive and clears bundle metadata,
            // while loaded Texture2D and TextAsset remain non-null and usable.
            var bundleFalse = AssetBundle.LoadFromMemory(bundleHeader);
            Assert.NotNull(bundleFalse);
            ulong falseId = bundleFalse.m_NativeId;
            var texFalse = bundleFalse.LoadAsset<Texture2D>("assets/hero.png");
            var txtFalse = bundleFalse.LoadAsset<TextAsset>("assets/info.txt");
            Assert.NotNull(texFalse);
            Assert.NotNull(txtFalse);
            texFalse.m_NativeHandle = 7001;
            Assert.NotEmpty(bundleFalse.m_Container);
            Assert.NotEmpty(bundleFalse.m_PreloadTable);

            bundleFalse.Unload(false);

            Assert.Contains(falseId, s_Closes);
            Assert.Equal(0UL, bundleFalse.m_NativeId);
            Assert.Empty(bundleFalse.m_Files);
            Assert.Empty(bundleFalse.m_Container);
            Assert.Empty(bundleFalse.m_PreloadTable);
            Assert.Empty(bundleFalse.m_PreloadIsLocal);
            Assert.Null(bundleFalse.m_AssetFile);
            Assert.True(bundleFalse == null);
            Assert.True(texFalse != null, "Unload(false) must keep loaded Texture2D alive");
            Assert.True(txtFalse != null, "Unload(false) must keep loaded TextAsset alive");
            Assert.Equal("bundle-payload", txtFalse.text);
            Assert.Equal(2, texFalse.width);
            Assert.DoesNotContain(7001UL, s_ReleasedTextures);

            // Clean up texFalse/txtFalse explicitly.
            Object.DestroyImmediate(texFalse, true);
            Object.DestroyImmediate(txtFalse, true);
            Assert.Contains(7001UL, s_ReleasedTextures);

            // Control 2: Unload(true) closes the native archive, clears metadata, AND destroys
            // loaded assets (releasing their native texture handles immediately).
            s_OpenFiles = new[] { "CAB-unload-true" };
            s_LoadDocuments = MakeBundleDocProvider(headerDoc, allDocs);
            var bundleTrue = AssetBundle.LoadFromMemory(bundleHeader);
            Assert.NotNull(bundleTrue);
            ulong trueId = bundleTrue.m_NativeId;
            var texTrue = bundleTrue.LoadAsset<Texture2D>("assets/hero.png");
            var txtTrue = bundleTrue.LoadAsset<TextAsset>("assets/info.txt");
            Assert.NotNull(texTrue);
            Assert.NotNull(txtTrue);
            texTrue.m_NativeHandle = 7002;

            bundleTrue.Unload(true);

            Assert.Contains(trueId, s_Closes);
            Assert.Equal(0UL, bundleTrue.m_NativeId);
            Assert.Empty(bundleTrue.m_Container);
            Assert.True(texTrue == null, "Unload(true) must destroy loaded Texture2D");
            Assert.True(txtTrue == null, "Unload(true) must destroy loaded TextAsset");
            Assert.Contains(7002UL, s_ReleasedTextures);
        }

        [Theory]
        [InlineData(true)]
        [InlineData(false)]
        public void UnloadUnusedAssetsEvictsUnreferencedOpenBundleLeafAndReloadsViaBundleIds(bool async)
        {
            var headerDoc = (142, 1L, "AssetBundle", TestYaml.DocumentBody(@"AssetBundle:
  m_Name: open_evict
  m_PreloadTable:
  - {fileID: 101}
  - {fileID: 102}
  m_Container:
  - first: assets/ephemeral.png
    second:
      preloadIndex: 0
      preloadSize: 1
      asset: {fileID: 101}
  - first: assets/pinned.png
    second:
      preloadIndex: 1
      preloadSize: 1
      asset: {fileID: 102}
"));
            var ephemeralDoc = TextureDoc(101, "ephemeral");
            var pinnedDoc = TextureDoc(102, "pinned");
            var allDocs = new[] { headerDoc, ephemeralDoc, pinnedDoc };
            var closureDecoded = new HashSet<long>();

            s_OpenFiles = new[] { "CAB-open-evict" };
            s_LoadDocuments = MakeBundleDocProvider(headerDoc, allDocs, closureDecoded);

            var bundle = AssetBundle.LoadFromMemory(bundleHeader);
            Assert.NotNull(bundle);
            try
            {
                var pinned = LoadAndPinTexture(bundle, "assets/pinned.png", 7102);
                LoadAndDropTexture(bundle, "assets/ephemeral.png", 7101);

                s_LoadKeys.Clear();
                UnloadUnused();

                Assert.Contains(7101UL, s_ReleasedTextures);
                Assert.DoesNotContain(7102UL, s_ReleasedTextures);
                Assert.True(pinned != null);
                Assert.Same(pinned, bundle.LoadAsset<Texture2D>("assets/pinned.png"));

                // Reloading the evicted texture from the still-open bundle must use bundle:ids:
                // (bypassing native closure_decoded which already saw id 101) and succeed cleanly.
                int reader = 0;
                var load = s_LoadDocuments;
                s_LoadDocuments = key =>
                {
                    if (key.StartsWith("bundle:ids:", StringComparison.Ordinal)) reader = Environment.CurrentManagedThreadId;
                    return load(key);
                };
                var reloaded = async ? (Texture2D)bundle.LoadAssetAsync<Texture2D>("assets/ephemeral.png").asset
                    : bundle.LoadAsset<Texture2D>("assets/ephemeral.png");
                Assert.NotEqual(0, reader);
                Assert.Equal(async, reader != Environment.CurrentManagedThreadId);
                Assert.NotNull(reloaded);
                Assert.Equal("ephemeral", reloaded.name);
                Assert.Contains(s_LoadKeys, k => k.StartsWith($"bundle:ids:{bundle.m_NativeId}/CAB-open-evict#101", StringComparison.Ordinal));
                GC.KeepAlive(pinned);
            }
            finally
            {
                if (async) SceneManagement.SceneManagerInternal.ResetPending();
                bundle.Unload(true);
            }
        }

        [Fact]
        public void UnloadUnusedAssetsReclaimsUnreferencedUnloadFalseOrphansWithoutDoubleFree()
        {
            var headerDoc = (142, 1L, "AssetBundle", TestYaml.DocumentBody(@"AssetBundle:
  m_Name: orphan_pkg
  m_PreloadTable:
  - {fileID: 201}
  - {fileID: 202}
  - {fileID: 203}
  m_Container:
  - first: assets/drop.png
    second:
      preloadIndex: 0
      preloadSize: 1
      asset: {fileID: 201}
  - first: assets/keep.png
    second:
      preloadIndex: 1
      preloadSize: 1
      asset: {fileID: 202}
  - first: assets/manual.png
    second:
      preloadIndex: 2
      preloadSize: 1
      asset: {fileID: 203}
"));
            var dropDoc = TextureDoc(201, "drop");
            var keepDoc = TextureDoc(202, "keep");
            var manualDoc = TextureDoc(203, "manual");
            var allDocs = new[] { headerDoc, dropDoc, keepDoc, manualDoc };

            s_OpenFiles = new[] { "CAB-orphan" };
            s_LoadDocuments = MakeBundleDocProvider(headerDoc, allDocs);

            var keeper = LoadThreeTexturesAndUnloadFalse(out var manual);
            Assert.NotNull(keeper);
            Assert.NotNull(manual);
            Assert.Empty(s_ReleasedTextures);

            // Manually destroying one orphan releases its handle once and must NOT double-free
            // when Resources.UnloadUnusedAssets runs next.
            Object.DestroyImmediate(manual, true);
            Assert.Single(s_ReleasedTextures, h => h == 7203UL);

            UnloadUnused();

            Assert.Contains(7201UL, s_ReleasedTextures);
            Assert.DoesNotContain(7202UL, s_ReleasedTextures);
            Assert.Single(s_ReleasedTextures, h => h == 7203UL);
            Assert.True(keeper != null);
            Object.DestroyImmediate(keeper, true);
            Assert.Contains(7202UL, s_ReleasedTextures);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static Texture2D LoadAndPinTexture(AssetBundle bundle, string path, ulong handle)
        {
            var tex = bundle.LoadAsset<Texture2D>(path);
            Assert.NotNull(tex);
            tex.m_NativeHandle = handle;
            return tex;
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void LoadAndDropTexture(AssetBundle bundle, string path, ulong handle)
        {
            var tex = bundle.LoadAsset<Texture2D>(path);
            Assert.NotNull(tex);
            tex.m_NativeHandle = handle;
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        Texture2D LoadThreeTexturesAndUnloadFalse(out Texture2D manual)
        {
            var bundle = AssetBundle.LoadFromMemory(bundleHeader);
            Assert.NotNull(bundle);
            var drop = bundle.LoadAsset<Texture2D>("assets/drop.png");
            var keep = bundle.LoadAsset<Texture2D>("assets/keep.png");
            manual = bundle.LoadAsset<Texture2D>("assets/manual.png");
            Assert.NotNull(drop);
            Assert.NotNull(keep);
            Assert.NotNull(manual);
            drop.m_NativeHandle = 7201;
            keep.m_NativeHandle = 7202;
            manual.m_NativeHandle = 7203;
            bundle.Unload(false);
            return keep;
        }

        [Fact]
        public void LoadFromStreamExposableMemoryStreamZeroCopyRespectsPositionAndAdvancesToEnd()
        {
            var payload = new byte[] { 9, 9, 9 }.Concat(bundleHeader).ToArray();
            using var ms = new MemoryStream(payload, 0, payload.Length, writable: false, publiclyVisible: true);
            ms.Position = 3;
            var bundle = AssetBundle.LoadFromStream(ms, 42u);
            Assert.NotNull(bundle);
            try
            {
                Assert.Equal(ms.Length, ms.Position);
                var open = JsonDocument.Parse(s_Opens[^1]).RootElement;
                Assert.Equal(Convert.ToBase64String(bundleHeader), open.GetProperty("data").GetString());
                Assert.Equal(42U, open.GetProperty("crc").GetUInt32());
            }
            finally
            {
                bundle.Unload(false);
            }
        }

        [Fact]
        public void UnloadUnusedAssetsKeepsOpenBundleLeafReferencedOnlyByIntraBundleMaterial()
        {
            var headerDoc = (142, 1L, "AssetBundle", TestYaml.DocumentBody(@"AssetBundle:
  m_Name: mat_ref_pkg
  m_PreloadTable:
  - {fileID: 301}
  - {fileID: 302}
  - {fileID: 303}
  m_Container:
  - first: assets/mat.mat
    second:
      preloadIndex: 0
      preloadSize: 2
      asset: {fileID: 301}
  - first: assets/unreferenced.png
    second:
      preloadIndex: 2
      preloadSize: 1
      asset: {fileID: 303}
"));
            var matDoc = (21, 301L, "Material", TestYaml.DocumentBody(@"Material:
  m_ObjectHideFlags: 0
  m_Name: mat
  m_SavedProperties:
    m_TexEnvs:
    - _MainTex:
        m_Texture: {fileID: 302}
"));
            var matTexDoc = TextureDoc(302, "mat_tex");
            var unusedTexDoc = TextureDoc(303, "unused_tex");
            var allDocs = new[] { headerDoc, matDoc, matTexDoc, unusedTexDoc };

            s_OpenFiles = new[] { "CAB-mat-ref" };
            s_LoadDocuments = MakeBundleDocProvider(headerDoc, allDocs);

            var bundle = AssetBundle.LoadFromMemory(bundleHeader);
            Assert.NotNull(bundle);
            try
            {
                // Load Material (which pulls in Texture2D 302 into bundle.Loaded) and an unrelated
                // Texture2D 303, then drop ALL managed stack references to both.
                LoadMaterialAndUnusedTextureAndDrop(bundle, matTexHandle: 7302, unusedTexHandle: 7303);

                UnloadUnused();

                // Texture 303 (unreferenced anywhere) is evicted and its native handle released.
                Assert.Contains(7303UL, s_ReleasedTextures);
                // Texture 302 is still referenced by the open bundle's Material 301, so the weak-ref
                // GC probe must restore it untouched without releasing its native handle.
                Assert.DoesNotContain(7302UL, s_ReleasedTextures);
                var mat = bundle.LoadAsset<Material>("assets/mat.mat");
                Assert.NotNull(mat);
                var mainTex = Assert.IsType<Texture2D>(mat.SlotTexture(Shader.PropertyToID("_MainTex")));
                Assert.Equal(7302UL, mainTex.m_NativeHandle);
            }
            finally
            {
                bundle.Unload(true);
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void LoadMaterialAndUnusedTextureAndDrop(AssetBundle bundle, ulong matTexHandle, ulong unusedTexHandle)
        {
            var mat = bundle.LoadAsset<Material>("assets/mat.mat");
            Assert.NotNull(mat);
            var matTex = Assert.IsType<Texture2D>(mat.SlotTexture(Shader.PropertyToID("_MainTex")));
            matTex.m_NativeHandle = matTexHandle;
            var unused = bundle.LoadAsset<Texture2D>("assets/unreferenced.png");
            Assert.NotNull(unused);
            unused.m_NativeHandle = unusedTexHandle;
        }

        [Fact]
        public void UnloadUnusedAssetsRetainsDontUnloadUnusedAssetForOpenBundleLeafAndUnloadedOrphan()
        {
            // Control 1: Open-bundle leaf marked HideFlags.DontUnloadUnusedAsset must survive
            // UnloadUnusedAssets while an unflagged sibling in the same bundle is evicted.
            var openHeader = (142, 1L, "AssetBundle", TestYaml.DocumentBody(@"AssetBundle:
  m_Name: dont_unload_open_pkg
  m_PreloadTable:
  - {fileID: 401}
  - {fileID: 402}
  m_Container:
  - first: assets/protected.png
    second:
      preloadIndex: 0
      preloadSize: 1
      asset: {fileID: 401}
  - first: assets/evictable.png
    second:
      preloadIndex: 1
      preloadSize: 1
      asset: {fileID: 402}
"));
            var openDocs = new[] { openHeader, TextureDoc(401, "protected"), TextureDoc(402, "evictable") };
            s_OpenFiles = new[] { "CAB-dont-unload-open" };
            s_LoadDocuments = MakeBundleDocProvider(openHeader, openDocs);

            var openBundle = AssetBundle.LoadFromMemory(bundleHeader);
            Assert.NotNull(openBundle);
            try
            {
                LoadProtectedAndEvictableLeavesAndDrop(openBundle, protectedHandle: 7401, evictableHandle: 7402);

                UnloadUnused();

                Assert.Contains(7402UL, s_ReleasedTextures);
                Assert.DoesNotContain(7401UL, s_ReleasedTextures);
                var stillAlive = openBundle.LoadAsset<Texture2D>("assets/protected.png");
                Assert.NotNull(stillAlive);
                Assert.Equal(7401UL, stillAlive.m_NativeHandle);
            }
            finally
            {
                openBundle.Unload(true);
            }

            // Control 2: Unload(false) orphan marked HideFlags.DontUnloadUnusedAsset must survive
            // UnloadUnusedAssets while an unflagged orphan from the same bundle is reclaimed.
            s_ReleasedTextures.Clear();
            var orphanHeader = (142, 1L, "AssetBundle", TestYaml.DocumentBody(@"AssetBundle:
  m_Name: dont_unload_orphan_pkg
  m_PreloadTable:
  - {fileID: 501}
  - {fileID: 502}
  m_Container:
  - first: assets/orphan_protected.png
    second:
      preloadIndex: 0
      preloadSize: 1
      asset: {fileID: 501}
  - first: assets/orphan_evictable.png
    second:
      preloadIndex: 1
      preloadSize: 1
      asset: {fileID: 502}
"));
            var orphanDocs = new[] { orphanHeader, TextureDoc(501, "orphan_protected"), TextureDoc(502, "orphan_evictable") };
            s_OpenFiles = new[] { "CAB-dont-unload-orphan" };
            s_LoadDocuments = MakeBundleDocProvider(orphanHeader, orphanDocs);

            var protectedWeak = LoadOrphansAndUnloadFalse(protectedHandle: 7501, evictableHandle: 7502);

            UnloadUnused();

            Assert.Contains(7502UL, s_ReleasedTextures);
            Assert.DoesNotContain(7501UL, s_ReleasedTextures);
            Assert.True(protectedWeak.TryGetTarget(out var protectedOrphan));
            Assert.NotNull(protectedOrphan);
            Assert.Equal(7501UL, protectedOrphan.m_NativeHandle);
            Object.DestroyImmediate(protectedOrphan, true);
            Assert.Contains(7501UL, s_ReleasedTextures);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void LoadProtectedAndEvictableLeavesAndDrop(AssetBundle bundle, ulong protectedHandle, ulong evictableHandle)
        {
            var kept = bundle.LoadAsset<Texture2D>("assets/protected.png");
            var dropped = bundle.LoadAsset<Texture2D>("assets/evictable.png");
            Assert.NotNull(kept);
            Assert.NotNull(dropped);
            kept.m_NativeHandle = protectedHandle;
            kept.hideFlags = HideFlags.DontUnloadUnusedAsset;
            dropped.m_NativeHandle = evictableHandle;
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        WeakReference<Texture2D> LoadOrphansAndUnloadFalse(ulong protectedHandle, ulong evictableHandle)
        {
            var bundle = AssetBundle.LoadFromMemory(bundleHeader);
            Assert.NotNull(bundle);
            var kept = bundle.LoadAsset<Texture2D>("assets/orphan_protected.png");
            var dropped = bundle.LoadAsset<Texture2D>("assets/orphan_evictable.png");
            Assert.NotNull(kept);
            Assert.NotNull(dropped);
            kept.m_NativeHandle = protectedHandle;
            kept.hideFlags = HideFlags.DontUnloadUnusedAsset;
            dropped.m_NativeHandle = evictableHandle;
            bundle.Unload(false);
            return new WeakReference<Texture2D>(kept);
        }

        [Fact]
        public void UnloadAfterSingleLoadAndUnloadUnusedAssetsUseSingleWalkAndSingleGcPass()
        {
            var header = (142, 1L, "AssetBundle", TestYaml.DocumentBody(@"AssetBundle:
  m_Name: unified_unload_pkg
  m_PreloadTable:
  - {fileID: 601}
  - {fileID: 602}
  m_Container:
  - first: assets/live_bundle.png
    second:
      preloadIndex: 0
      preloadSize: 1
      asset: {fileID: 601}
  - first: assets/dead_bundle.png
    second:
      preloadIndex: 1
      preloadSize: 1
      asset: {fileID: 602}
"));
            var docs = new[] { header, TextureDoc(601, "live_bundle"), TextureDoc(602, "dead_bundle") };
            s_OpenFiles = new[] { "CAB-unified-unload" };
            s_LoadDocuments = MakeBundleDocProvider(header, docs);

            const string liveDbGuid = "c0de0000000000000000000000009001";
            const string deadDbGuid = "c0de0000000000000000000000009002";
            const string deadDbGuid2 = "c0de0000000000000000000000009003";

            var holder = new GameObject("UnifiedUnloadHolder");
            var liveMat = new Material { name = "LiveDbMat", IsPersistentAsset = true };
            AddLoadedDbAsset(liveDbGuid, "Assets/Resources/LiveDbMat.mat", 2100000, liveMat);
            holder.AddComponent<MeshRenderer>().sharedMaterial = liveMat;

            var bundle = AssetBundle.LoadFromMemory(bundleHeader);
            Assert.NotNull(bundle);
            try
            {
                // Pass 1: Resources.UnloadAfterSingleLoad with BOTH AssetDatabase AND open-bundle
                // unreachable assets plus live referenced assets in both stores.
                int deadDbId1 = SeedDeadDbAssetAndDrop(deadDbGuid, "Assets/Resources/DeadDb1.mat");
                var liveBundleTex = SeedBundleAssetsAndDropDead(bundle, liveHandle: 7601, deadHandle: 7602);
                liveMat.mainTexture = liveBundleTex;

                int walksBefore = AssetDatabaseRuntime.Reachability.s_WalkCount;
                int gcBefore = Resources.s_UnloadGcCount;
                int trimsBefore = s_TrimNativeCachesCalls;

                Resources.UnloadAfterSingleLoad();

                int walksUsed = AssetDatabaseRuntime.Reachability.s_WalkCount - walksBefore;
                int gcUsed = Resources.s_UnloadGcCount - gcBefore;
                Assert.Equal(1, walksUsed);
                Assert.Equal(1, gcUsed);
                Assert.Equal(1, s_TrimNativeCachesCalls - trimsBefore);

                // Unreachable assets in BOTH AssetDatabase and open bundle were evicted.
                Assert.False(AssetDatabaseRuntime.IsLoaded(deadDbGuid));
                Assert.Null(ObjectRegistry.FindById(deadDbId1));
                Assert.Contains(7602UL, s_ReleasedTextures);

                // Live referenced assets in BOTH stores remain intact.
                Assert.True(AssetDatabaseRuntime.IsLoaded(liveDbGuid));
                Assert.False(liveMat.m_Destroyed);
                Assert.DoesNotContain(7601UL, s_ReleasedTextures);
                Assert.False(liveBundleTex.m_Destroyed);

                // Pass 2: Resources.UnloadUnusedAssets() with both stores having dead candidates
                // also performs at most 1 reachability walk and 1 GC pass.
                s_ReleasedTextures.Clear();
                int deadDbId2 = SeedDeadDbAssetAndDrop(deadDbGuid2, "Assets/Resources/DeadDb2.mat");
                ReloadDeadBundleAssetAndDrop(bundle, deadHandle: 7603);

                walksBefore = AssetDatabaseRuntime.Reachability.s_WalkCount;
                gcBefore = Resources.s_UnloadGcCount;
                trimsBefore = s_TrimNativeCachesCalls;

                UnloadUnused();

                Assert.Equal(1, AssetDatabaseRuntime.Reachability.s_WalkCount - walksBefore);
                Assert.Equal(1, Resources.s_UnloadGcCount - gcBefore);
                Assert.Equal(1, s_TrimNativeCachesCalls - trimsBefore);
                Assert.False(AssetDatabaseRuntime.IsLoaded(deadDbGuid2));
                Assert.Null(ObjectRegistry.FindById(deadDbId2));
                Assert.Contains(7603UL, s_ReleasedTextures);
                Assert.DoesNotContain(7601UL, s_ReleasedTextures);
                Assert.True(AssetDatabaseRuntime.IsLoaded(liveDbGuid));
            }
            finally
            {
                liveMat.mainTexture = null;
                Object.DestroyImmediate(holder);
                bundle.Unload(true);
                AssetDatabaseRuntime.Invalidate(liveDbGuid);
                AssetDatabaseRuntime.Invalidate(deadDbGuid);
                AssetDatabaseRuntime.Invalidate(deadDbGuid2);
                if (!liveMat.m_Destroyed) Object.DestroyImmediate(liveMat, true);
            }
        }

        static void AddLoadedDbAsset(string guid, string path, long fileId, Object asset)
        {
            var file = new LoadedFile { Guid = guid, Path = path, MainObject = asset };
            file.Objects[fileId] = asset;
            AssetDatabaseRuntime.AddLoaded(file);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static int SeedDeadDbAssetAndDrop(string guid, string path)
        {
            var dead = new Material { name = "DeadDbMat", IsPersistentAsset = true };
            AddLoadedDbAsset(guid, path, 2100000, dead);
            return dead.GetInstanceID();
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static Texture2D SeedBundleAssetsAndDropDead(AssetBundle bundle, ulong liveHandle, ulong deadHandle)
        {
            var live = bundle.LoadAsset<Texture2D>("assets/live_bundle.png");
            var dead = bundle.LoadAsset<Texture2D>("assets/dead_bundle.png");
            Assert.NotNull(live);
            Assert.NotNull(dead);
            live.m_NativeHandle = liveHandle;
            dead.m_NativeHandle = deadHandle;
            return live;
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void ReloadDeadBundleAssetAndDrop(AssetBundle bundle, ulong deadHandle)
        {
            var dead = bundle.LoadAsset<Texture2D>("assets/dead_bundle.png");
            Assert.NotNull(dead);
            dead.m_NativeHandle = deadHandle;
        }

        static (int, long, string, YNode) SpriteDoc(long fileId, string name, long texFileId)
        {
            string vertHex =
                "00000000" + "00000000" + "00000000" +
                "0000803f" + "00000000" + "00000000" +
                "00000000" + "0000803f" + "00000000" +
                "0000803f" + "0000803f" + "00000000" +
                new string('0', 64);
            string emptyChannel =
                "      - stream: 0\n" +
                "        offset: 0\n" +
                "        format: 0\n" +
                "        dimension: 0\n";
            string uv0Channel =
                "      - stream: 1\n" +
                "        offset: 0\n" +
                "        format: 0\n" +
                "        dimension: 2\n";
            string channelsYaml =
                "      - stream: 0\n" +
                "        offset: 0\n" +
                "        format: 0\n" +
                "        dimension: 3\n" +
                string.Concat(Enumerable.Repeat(emptyChannel, 3)) +
                uv0Channel +
                string.Concat(Enumerable.Repeat(emptyChannel, 9));
            return (213, fileId, "Sprite", TestYaml.DocumentBody($@"Sprite:
  m_ObjectHideFlags: 0
  m_Name: {name}
  m_Rect:
    serializedVersion: 2
    x: 0
    y: 0
    width: 2
    height: 2
  m_Pivot: {{x: 0.5, y: 0.5}}
  m_Border: {{x: 0, y: 0, z: 0, w: 0}}
  m_PixelsToUnits: 100
  m_Extrude: 0
  m_IsPolygon: 0
  m_RD:
    serializedVersion: 3
    texture: {{fileID: {texFileId}}}
    alphaTexture: {{fileID: 0}}
    textureRect:
      serializedVersion: 2
      x: 0
      y: 0
      width: 2
      height: 2
    textureRectOffset: {{x: 0, y: 0}}
    atlasRectOffset: {{x: -1, y: -1}}
    settingsRaw: 0
    uvTransform: {{x: 100, y: 1, z: 100, w: 1}}
    downscaleMultiplier: 1
    m_IndexBuffer: 000001000200020001000300
    m_SubMeshes:
    - serializedVersion: 2
      firstByte: 0
      indexCount: 6
      topology: 0
      baseVertex: 0
      firstVertex: 0
      vertexCount: 4
    m_VertexData:
      serializedVersion: 3
      m_VertexCount: 4
      m_Channels:
" + channelsYaml + "      m_DataSize: 80\n      _typelessdata: " + vertHex + "\n"));
        }

        [Fact]
        public void LoadAssetWithSubAssets_TextureContainerSurfacesLocalPreloadSprites()
        {
            var headerDoc = (142, 1L, "AssetBundle", TestYaml.DocumentBody(@"AssetBundle:
  m_Name: sprite_subassets_pkg
  m_PreloadTable:
  - {fileID: 10}
  - {fileID: 20}
  - {fileID: 21}
  - {fileID: 22}
  - {fileID: 11}
  m_Container:
  - first: assets/sheet.png
    second:
      preloadIndex: 0
      preloadSize: 4
      asset: {fileID: 10}
"));
            var mainTex = TextureDoc(10, "sheet");
            var otherTex = TextureDoc(11, "other");
            var spriteA = SpriteDoc(20, "sheet_0", 10);
            var spriteB = SpriteDoc(21, "sheet_1", 10);
            var foreignSprite = SpriteDoc(22, "other_0", 11);
            var allDocs = new[] { headerDoc, mainTex, otherTex, spriteA, spriteB, foreignSprite };

            s_OpenFiles = new[] { "CAB-sprite-subassets" };
            s_LoadDocuments = MakeBundleDocProvider(headerDoc, allDocs);

            var bundle = AssetBundle.LoadFromMemory(bundleHeader);
            Assert.NotNull(bundle);
            try
            {
                var sprites = bundle.LoadAssetWithSubAssets<Sprite>("assets/sheet.png");
                Assert.Equal(2, sprites.Length);
                Assert.Contains(sprites, s => s.name == "sheet_0");
                Assert.Contains(sprites, s => s.name == "sheet_1");
                Assert.DoesNotContain(sprites, s => s.name == "other_0");

                Assert.Equal(sprites, bundle.LoadAssetWithSubAssets<Sprite>("SHEET"));
                Assert.Equal(sprites, bundle.LoadAssetWithSubAssets<Sprite>("Sheet.png"));

                var allObjs = bundle.LoadAssetWithSubAssets("assets/sheet.png", typeof(Object));
                Assert.Equal(3, allObjs.Length);
                Assert.Contains(allObjs, o => o is Texture2D t && t.name == "sheet");
                Assert.Contains(allObjs, o => o is Sprite s && s.name == "sheet_0");
                Assert.Contains(allObjs, o => o is Sprite s && s.name == "sheet_1");

                // Control: requesting Texture2D returns only the Texture2D, not Sprite sub-assets.
                var textures = bundle.LoadAssetWithSubAssets<Texture2D>("assets/sheet.png");
                Assert.Single(textures);
                Assert.Equal("sheet", textures[0].name);
            }
            finally
            {
                bundle.Unload(true);
            }
        }

        [Fact]
        public void IncrementalClosureReferencingAlreadyLoadedTransformAvoidsFullBundleFallback()
        {
            var header = (142, 1L, "AssetBundle", TestYaml.DocumentBody(@"AssetBundle:
  m_Name: incremental_hierarchy_pkg
  m_PreloadTable:
  - {fileID: 701}
  - {fileID: 702}
  - {fileID: 703}
  - {fileID: 704}
  m_Container:
  - first: assets/parent.prefab
    second:
      preloadIndex: 0
      preloadSize: 2
      asset: {fileID: 701}
  - first: assets/child.prefab
    second:
      preloadIndex: 2
      preloadSize: 2
      asset: {fileID: 703}
"));
            var parentGo = (1, 701L, "GameObject", TestYaml.DocumentBody(@"GameObject:
  m_Name: ParentGO
  m_Component:
  - component: {fileID: 702}
  m_IsActive: 1
"));
            var parentTr = (4, 702L, "Transform", TestYaml.DocumentBody(@"Transform:
  m_GameObject: {fileID: 701}
  m_Father: {fileID: 0}
  m_Children: []
"));
            var childGo = (1, 703L, "GameObject", TestYaml.DocumentBody(@"GameObject:
  m_Name: ChildGO
  m_Component:
  - component: {fileID: 704}
  m_IsActive: 1
"));
            var childTr = (4, 704L, "Transform", TestYaml.DocumentBody(@"Transform:
  m_GameObject: {fileID: 703}
  m_Father: {fileID: 702}
  m_Children: []
"));
            var unrelated = TextureDoc(799, "unrelated_heavy_asset");
            var allDocs = new[] { header, parentGo, parentTr, childGo, childTr, unrelated };
            var closureDecoded = new HashSet<long>();

            s_OpenFiles = new[] { "CAB-inc-hier" };
            s_LoadDocuments = MakeBundleDocProvider(header, allDocs, closureDecoded);

            var bundle = AssetBundle.LoadFromMemory(bundleHeader);
            Assert.NotNull(bundle);
            try
            {
                var parent = bundle.LoadAsset<GameObject>("assets/parent.prefab");
                Assert.NotNull(parent);

                s_LoadKeys.Clear();
                var child = bundle.LoadAsset<GameObject>("assets/child.prefab");
                Assert.NotNull(child);

                // Must resolve via bundle:closure: without falling back to full-bundle decoding.
                Assert.Contains(s_LoadKeys, k => k.StartsWith($"bundle:closure:{bundle.m_NativeId}/CAB-inc-hier#", StringComparison.Ordinal));
                Assert.DoesNotContain(s_LoadKeys, k => k == $"bundle:{bundle.m_NativeId}/CAB-inc-hier");
                Assert.Same(parent.transform, child.transform.parent);
                Assert.Equal(1, parent.transform.childCount);
                Assert.Same(child.transform, parent.transform.GetChild(0));
                Assert.False(BundleFiles.IsFullyLoaded("bundle:CAB-inc-hier"));
            }
            finally
            {
                bundle.Unload(true);
            }
        }

        [Fact]
        public void IncrementalClosureSharingGameObjectComponentOrNonObjectAvoidsFullBundleFallback()
        {
            var header = (142, 1L, "AssetBundle", TestYaml.DocumentBody(@"AssetBundle:
  m_Name: incremental_comp_pkg
  m_PreloadTable:
  - {fileID: 801}
  - {fileID: 802}
  - {fileID: 803}
  - {fileID: 804}
  - {fileID: 805}
  - {fileID: 806}
  - {fileID: 807}
  m_Container:
  - first: assets/prefab_a.prefab
    second:
      preloadIndex: 0
      preloadSize: 3
      asset: {fileID: 801}
  - first: assets/prefab_b.prefab
    second:
      preloadIndex: 3
      preloadSize: 2
      asset: {fileID: 804}
  - first: assets/prefab_c.prefab
    second:
      preloadIndex: 5
      preloadSize: 2
      asset: {fileID: 806}
"));
            // Prefab A has a Transform (802) and a missing-script MonoBehaviour (803 -> NonObjectIds).
            var goA = (1, 801L, "GameObject", TestYaml.DocumentBody(@"GameObject:
  m_Name: PrefabA
  m_Component:
  - component: {fileID: 802}
  - component: {fileID: 803}
  m_IsActive: 1
"));
            var trA = (4, 802L, "Transform", TestYaml.DocumentBody(@"Transform:
  m_GameObject: {fileID: 801}
  m_Father: {fileID: 0}
  m_Children: []
"));
            var missingScriptA = (114, 803L, "MonoBehaviour", TestYaml.DocumentBody(@"MonoBehaviour:
  m_GameObject: {fileID: 801}
  m_Enabled: 1
  m_Script: {fileID: 11500000, guid: ffffffffffffffffffffffffffffffff, type: 3}
"));
            // Prefab B is a child of PrefabA's Transform (802); its closure payload also overlaps
            // with 801/802/803 (simulating a speculative prepare or overlapping closure).
            var goB = (1, 804L, "GameObject", TestYaml.DocumentBody(@"GameObject:
  m_Name: PrefabB
  m_Component:
  - component: {fileID: 805}
  m_IsActive: 1
"));
            var trB = (4, 805L, "Transform", TestYaml.DocumentBody(@"Transform:
  m_GameObject: {fileID: 804}
  m_Father: {fileID: 802}
  m_Children: []
"));
            // Prefab C references already-known NonObjectId 803 in m_Component plus its own Transform 807.
            var goC = (1, 806L, "GameObject", TestYaml.DocumentBody(@"GameObject:
  m_Name: PrefabC
  m_Component:
  - component: {fileID: 807}
  - component: {fileID: 803}
  m_IsActive: 1
"));
            var trC = (4, 807L, "Transform", TestYaml.DocumentBody(@"Transform:
  m_GameObject: {fileID: 806}
  m_Father: {fileID: 0}
  m_Children: []
"));
            var heavyUnrelated = TextureDoc(899, "unrelated_heavy_texture");
            var allDocs = new[] { header, goA, trA, missingScriptA, goB, trB, goC, trC, heavyUnrelated };

            s_OpenFiles = new[] { "CAB-inc-comp" };
            s_LoadDocuments = key =>
            {
                if (key.StartsWith("bundle:header:", StringComparison.Ordinal))
                    return EncodeUyb1(header);
                if (key.StartsWith("bundle:closure:", StringComparison.Ordinal))
                {
                    int hash = key.LastIndexOf('#');
                    var seeds = new HashSet<long>(key.Substring(hash + 1).Split(',', StringSplitOptions.RemoveEmptyEntries).Select(long.Parse));
                    var batch = new List<(int, long, string, YNode)>();
                    if (seeds.Contains(801)) { batch.Add(goA); batch.Add(trA); batch.Add(missingScriptA); }
                    if (seeds.Contains(804))
                    {
                        // Deliberately re-include already-loaded 801/802 AND missing-script 803
                        // alongside 804/805 to verify LoadClosure filters existingObjs + NonObjectIds
                        // instead of rejecting 803's owner 801 and falling back to LoadFull.
                        batch.Add(goA); batch.Add(trA); batch.Add(missingScriptA);
                        batch.Add(goB); batch.Add(trB);
                    }
                    if (seeds.Contains(806)) { batch.Add(goC); batch.Add(trC); }
                    return EncodeUyb1(batch.ToArray());
                }
                return EncodeUyb1(allDocs);
            };

            var bundle = AssetBundle.LoadFromMemory(bundleHeader);
            Assert.NotNull(bundle);
            try
            {
                var a = bundle.LoadAsset<GameObject>("assets/prefab_a.prefab");
                Assert.NotNull(a);
                Assert.Equal(1, a.m_MissingScriptCount);
                Assert.False(BundleFiles.IsFullyLoaded("bundle:CAB-inc-comp"));

                s_LoadKeys.Clear();
                var b = bundle.LoadAsset<GameObject>("assets/prefab_b.prefab");
                Assert.NotNull(b);
                Assert.Same(a.transform, b.transform.parent);
                Assert.False(BundleFiles.IsFullyLoaded("bundle:CAB-inc-comp"));
                Assert.DoesNotContain(s_LoadKeys, k => k == $"bundle:{bundle.m_NativeId}/CAB-inc-comp");

                s_LoadKeys.Clear();
                var c = bundle.LoadAsset<GameObject>("assets/prefab_c.prefab");
                Assert.NotNull(c);
                Assert.False(BundleFiles.IsFullyLoaded("bundle:CAB-inc-comp"));
                Assert.DoesNotContain(s_LoadKeys, k => k == $"bundle:{bundle.m_NativeId}/CAB-inc-comp");
                Assert.False(BundleFiles.TryGetLoaded("bundle:CAB-inc-comp", 899, out _));
            }
            finally
            {
                bundle.Unload(true);
            }

            // Negative control 1: a GameObject whose component is genuinely absent from both the
            // closure batch and NonObjectIds must still fall back to LoadFull.
            var incompleteHeader = (142, 1L, "AssetBundle", TestYaml.DocumentBody(@"AssetBundle:
  m_Name: inc_comp_missing_ctrl
  m_Container:
  - first: assets/incomplete.prefab
    second:
      asset: {fileID: 820}
"));
            var incompleteGo = (1, 820L, "GameObject", TestYaml.DocumentBody(@"GameObject:
  m_Name: IncompleteGo
  m_Component:
  - component: {fileID: 821}
  - component: {fileID: 822}
  m_IsActive: 1
"));
            var incompleteTr = (4, 821L, "Transform", TestYaml.DocumentBody(@"Transform:
  m_GameObject: {fileID: 820}
  m_Father: {fileID: 0}
  m_Children: []
"));
            var incompleteComp = (33, 822L, "MeshFilter", TestYaml.DocumentBody(@"MeshFilter:
  m_GameObject: {fileID: 820}
"));
            s_OpenFiles = new[] { "CAB-inc-missing-ctrl" };
            s_LoadDocuments = key =>
            {
                if (key.StartsWith("bundle:header:", StringComparison.Ordinal))
                    return EncodeUyb1(incompleteHeader);
                if (key.StartsWith("bundle:closure:", StringComparison.Ordinal))
                    return EncodeUyb1(incompleteGo, incompleteTr); // omits 822!
                return EncodeUyb1(incompleteHeader, incompleteGo, incompleteTr, incompleteComp);
            };
            var missingCtrlBundle = AssetBundle.LoadFromMemory(bundleHeader);
            Assert.NotNull(missingCtrlBundle);
            try
            {
                var go = missingCtrlBundle.LoadAsset<GameObject>("assets/incomplete.prefab");
                Assert.NotNull(go);
                Assert.True(BundleFiles.IsFullyLoaded("bundle:CAB-inc-missing-ctrl"));
                Assert.NotNull(go.GetComponent<MeshFilter>());
            }
            finally
            {
                missingCtrlBundle.Unload(true);
            }

            // Negative control 2: a Component doc arriving later whose owner GameObject is already
            // in entry.Loaded.Objects (not in presentIds) must NOT be silently dropped and
            // permanently recorded in NonObjectIds; LoadClosure must fall back cleanly.
            var orphanCompHeader = (142, 1L, "AssetBundle", TestYaml.DocumentBody(@"AssetBundle:
  m_Name: inc_comp_orphan_owner_ctrl
  m_Container:
  - first: assets/owner.prefab
    second:
      asset: {fileID: 830}
  - first: assets/late_comp.asset
    second:
      asset: {fileID: 832}
"));
            var ownerGo = (1, 830L, "GameObject", TestYaml.DocumentBody(@"GameObject:
  m_Name: OwnerGo
  m_Component:
  - component: {fileID: 831}
  m_IsActive: 1
"));
            var ownerTr = (4, 831L, "Transform", TestYaml.DocumentBody(@"Transform:
  m_GameObject: {fileID: 830}
  m_Father: {fileID: 0}
  m_Children: []
"));
            var lateComp = (33, 832L, "MeshFilter", TestYaml.DocumentBody(@"MeshFilter:
  m_GameObject: {fileID: 830}
"));
            s_OpenFiles = new[] { "CAB-inc-orphan-owner" };
            s_LoadDocuments = key =>
            {
                if (key.StartsWith("bundle:header:", StringComparison.Ordinal))
                    return EncodeUyb1(orphanCompHeader);
                if (key.StartsWith("bundle:closure:", StringComparison.Ordinal))
                {
                    if (key.EndsWith("#830", StringComparison.Ordinal))
                        return EncodeUyb1(ownerGo, ownerTr);
                    return EncodeUyb1(lateComp); // owner 830 already loaded -> not in presentIds!
                }
                return EncodeUyb1(orphanCompHeader, ownerGo, ownerTr, lateComp);
            };
            var orphanOwnerBundle = AssetBundle.LoadFromMemory(bundleHeader);
            Assert.NotNull(orphanOwnerBundle);
            try
            {
                Assert.NotNull(orphanOwnerBundle.LoadAsset<GameObject>("assets/owner.prefab"));
                Assert.False(BundleFiles.IsFullyLoaded("bundle:CAB-inc-orphan-owner"));

                // Requesting lateComp whose owner is only in existingObjs must trigger fallback
                // rather than silently succeeding on LoadClosure and poisoning NonObjectIds.
                orphanOwnerBundle.LoadAsset<MeshFilter>("assets/late_comp.asset");
                Assert.True(BundleFiles.IsFullyLoaded("bundle:CAB-inc-orphan-owner"));
            }
            finally
            {
                orphanOwnerBundle.Unload(true);
            }
        }

        [Fact]
        public void AsyncLoadWithAudioClipSucceedsWhenBundleAudioPrepareIsUnsupported()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var saved = (EditorSession.IsPlaying, Time.s_FrameCount);
            var header = (142, 1L, "AssetBundle", TestYaml.DocumentBody(@"AssetBundle:
  m_Name: audio_async_pkg
  m_Container:
  - first: assets/clip_a.ogg
    second:
      asset: {fileID: 901}
  - first: assets/clip_b.ogg
    second:
      asset: {fileID: 902}
"));
            static (int, long, string, YNode) AudioDoc(long id, string name, long offset) =>
                (83, id, "AudioClip", TestYaml.DocumentBody($@"AudioClip:
  m_Name: {name}
  m_LoadType: 0
  m_Channels: 1
  m_Frequency: 44100
  m_Length: 0.5
  m_PreloadAudioData: 0
  m_LoadInBackground: 0
  m_Ambisonic: 0
  m_CompressionFormat: 1
  m_SubsoundIndex: 0
  m_Resource:
    m_Source: archive:/CAB-audio-async/CAB-audio-async.resource
    m_Offset: {offset}
    m_Size: 128
"));
            var clipA = AudioDoc(901, "clip_a", 0);
            var clipB = AudioDoc(902, "clip_b", 128);
            var allDocs = new[] { header, clipA, clipB };

            s_OpenFiles = new[] { "CAB-audio-async" };
            s_LoadDocuments = key =>
            {
                if (key.StartsWith("bundle:header:", StringComparison.Ordinal))
                    return EncodeUyb1(header);
                if (key.StartsWith("bundle:prepare:", StringComparison.Ordinal)
                    || key.StartsWith("bundle:closure:", StringComparison.Ordinal))
                {
                    int hash = key.LastIndexOf('#');
                    var seeds = new HashSet<long>(key.Substring(hash + 1).Split(',', StringSplitOptions.RemoveEmptyEntries).Select(long.Parse));
                    return EncodeUyb1(allDocs.Where(d => seeds.Contains(d.Item2)).ToArray());
                }
                if (key.StartsWith("bundle:accept:", StringComparison.Ordinal))
                    return EncodeUyb1();
                return EncodeUyb1(allDocs);
            };
            s_FailBundleAudioPrepare = true;
            s_BundleAudioPrepareCalls = 0;
            AssetBundle.ResetAudioPrepareSupportForTests();

            SceneManagement.SceneManagerInternal.ResetPending();
            EditorSession.IsPlaying = true;
            var bundle = AssetBundle.LoadFromMemory(bundleHeader);
            Assert.NotNull(bundle);
            try
            {
                var reqA = bundle.LoadAssetAsync<AudioClip>("assets/clip_a.ogg");
                Assert.True(System.Threading.SpinWait.SpinUntil(() =>
                {
                    Time.s_FrameCount++;
                    SceneManagement.SceneManagerInternal.PreparePending();
                    SceneManagement.SceneManagerInternal.ProcessPending();
                    return reqA.isDone;
                }, TimeSpan.FromSeconds(10)));
                var loadedA = Assert.IsType<AudioClip>(reqA.asset);
                Assert.Equal("clip_a", loadedA.name);
                Assert.Equal(1, s_BundleAudioPrepareCalls);

                // Second async AudioClip load must NOT retry the unsupported RPC or throw.
                var reqB = bundle.LoadAssetAsync<AudioClip>("assets/clip_b.ogg");
                Assert.True(System.Threading.SpinWait.SpinUntil(() =>
                {
                    Time.s_FrameCount++;
                    SceneManagement.SceneManagerInternal.PreparePending();
                    SceneManagement.SceneManagerInternal.ProcessPending();
                    return reqB.isDone;
                }, TimeSpan.FromSeconds(10)));
                var loadedB = Assert.IsType<AudioClip>(reqB.asset);
                Assert.Equal("clip_b", loadedB.name);
                Assert.Equal(1, s_BundleAudioPrepareCalls);
            }
            finally
            {
                SceneManagement.SceneManagerInternal.ResetPending();
                bundle.Unload(true);
                s_FailBundleAudioPrepare = false;
                AssetBundle.ResetAudioPrepareSupportForTests();
                (EditorSession.IsPlaying, Time.s_FrameCount) = saved;
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static ulong CreateAbandonedTextureLease()
        {
            var tex = new Texture2D(2, 2);
            ulong handle = RenderHandles.Next();
            tex.m_NativeHandle = handle;
            return handle;
        }

        [Fact]
        public void UnloadTrueReclaimsPendingGpuReleasesAndDeadCookedMeshes()
        {
            GpuHandleLease.DrainPendingReleases();
            var drained = new List<(ulong Handle, GpuHandleKind Kind)>();
            var prevHook = GpuHandleLease.OnDrainReleaseForTest;
            GpuHandleLease.OnDrainReleaseForTest = (h, k) => drained.Add((h, k));
            var header = (142, 1L, "AssetBundle", TestYaml.DocumentBody(@"AssetBundle:
  m_Name: reclaim_pkg
  m_Container:
  - first: assets/note.txt
    second:
      asset: {fileID: 950}
"));
            s_OpenFiles = new[] { "CAB-reclaim" };
            s_LoadDocuments = MakeBundleDocProvider(header, new[] { header, TextDoc(950, "note", "ok") });
            var bundle = AssetBundle.LoadFromMemory(bundleHeader);
            Assert.NotNull(bundle);
            try
            {
                Assert.NotNull(bundle.LoadAsset<TextAsset>("assets/note.txt"));
                ulong abandonedHandle = CreateAbandonedTextureLease();
                for (int i = 0; i < 3; i++)
                {
                    GC.Collect();
                    GC.WaitForPendingFinalizers();
                    GC.Collect();
                }
                Assert.DoesNotContain((abandonedHandle, GpuHandleKind.Texture), drained);

                bundle.Unload(true);
                Assert.Contains((abandonedHandle, GpuHandleKind.Texture), drained);
            }
            finally
            {
                GpuHandleLease.OnDrainReleaseForTest = prevHook;
                GpuHandleLease.DrainPendingReleases();
                if (bundle != null && bundle.m_NativeId != 0) bundle.Unload(true);
            }
        }

        sealed class CaptureWarningHandler : ILogHandler
        {
            readonly ILogHandler m_Inner;
            public readonly List<string> Warnings = new List<string>();
            public CaptureWarningHandler(ILogHandler inner) => m_Inner = inner;
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
            {
                if (logType == LogType.Warning)
                    Warnings.Add(args == null || args.Length == 0 ? format : string.Format(System.Globalization.CultureInfo.InvariantCulture, format, args));
                m_Inner?.LogFormat(logType, context, format, args);
            }
            public void LogException(Exception exception, Object context) => m_Inner?.LogException(exception, context);
        }

        [Fact]
        public void SlowBundleLoadEmitsDiagnosticWarningOnlyAboveThreshold()
        {
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CaptureWarningHandler(prevHandler);
            Debug.unityLogger.logHandler = capture;
            var warnings = capture.Warnings;
            long prevThreshold = BundleFiles.SlowLoadWarnThresholdTicks;
            var header = (142, 1L, "AssetBundle", TestYaml.DocumentBody(@"AssetBundle:
  m_Name: slow_diag_pkg
  m_Container:
  - first: assets/a.txt
    second:
      asset: {fileID: 960}
  - first: assets/b.txt
    second:
      asset: {fileID: 961}
"));
            s_OpenFiles = new[] { "CAB-slow-diag" };
            s_LoadDocuments = MakeBundleDocProvider(header, new[] { header, TextDoc(960, "a", "fast"), TextDoc(961, "b", "slow") });
            var bundle = AssetBundle.LoadFromMemory(bundleHeader);
            Assert.NotNull(bundle);
            try
            {
                // Default 500 ms threshold: fast load must emit 0 slow-load warnings.
                BundleFiles.SlowLoadWarnThresholdTicks = BundleFiles.DefaultSlowLoadWarnTicks;
                Assert.NotNull(bundle.LoadAsset<TextAsset>("assets/a.txt"));
                Assert.DoesNotContain(warnings, w => w.Contains("slow AssetBundle load", StringComparison.Ordinal));

                // Lower threshold to 0 ticks: closure load emits 1 structured diagnostic warning.
                BundleFiles.SlowLoadWarnThresholdTicks = 0;
                Assert.NotNull(bundle.LoadAsset<TextAsset>("assets/b.txt"));
                var closureWarn = Assert.Single(warnings, w => w.Contains("slow AssetBundle load", StringComparison.Ordinal));
                Assert.Contains("slow_diag_pkg", closureWarn, StringComparison.Ordinal);
                Assert.Contains("mode=closure", closureWarn, StringComparison.Ordinal);
                Assert.Contains("docs=", closureWarn, StringComparison.Ordinal);
                Assert.Contains("nativeMs=", closureWarn, StringComparison.Ordinal);
                Assert.Contains("buildMs=", closureWarn, StringComparison.Ordinal);

                // Control: full-bundle fallback emits mode=full diagnostic warning.
                warnings.Clear();
                bundle.Unload(true);
                s_OpenFiles = new[] { "CAB-slow-diag-full" };
                s_LoadDocuments = key =>
                {
                    if (key.StartsWith("bundle:header:", StringComparison.Ordinal)) return EncodeUyb1(header);
                    if (key.StartsWith("bundle:closure:", StringComparison.Ordinal)) return null; // unsupported -> LoadFull
                    return EncodeUyb1(header, TextDoc(960, "a", "fast"));
                };
                bundle = AssetBundle.LoadFromMemory(bundleHeader);
                Assert.NotNull(bundle);
                Assert.NotNull(bundle.LoadAsset<TextAsset>("assets/a.txt"));
                var fullWarn = Assert.Single(warnings, w => w.Contains("slow AssetBundle load", StringComparison.Ordinal));
                Assert.Contains("mode=full", fullWarn, StringComparison.Ordinal);
            }
            finally
            {
                BundleFiles.SlowLoadWarnThresholdTicks = prevThreshold;
                Debug.unityLogger.logHandler = prevHandler;
                if (bundle != null && bundle.m_NativeId != 0) bundle.Unload(true);
            }
        }
    }
}

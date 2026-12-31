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
using UnityEngine.Networking;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>UnityWebRequestAssetBundle, DownloadHandlerAssetBundle and the AssetBundle cache
    /// over file:// URLs, as measured in the Unity 6000.0.71f1 Editor (tests/projects/networkcaching):
    /// the archive opens (`bundle-open`, CRC reported) when the download completes; a CRC mismatch
    /// or data that is no archive completes as a DataProcessingError with the handler's error and
    /// nothing logged; the AssetBundle object is made on first access (or with the request when
    /// autoLoadAssetBundle); cached requests keep the download (`bundle-cache-form`) and complete
    /// later ones without a transfer. The native side is a stand-in: archives are data starting
    /// with the UnityFS signature, their content CRC <see cref="Good"/>; the cache form is the
    /// archive itself, needing its own size. Native and the main-thread id are global, hence the
    /// frame collection.</summary>
    [Collection("Frames")]
    public unsafe class WebRequestAssetBundleTests : IDisposable
    {
        const uint Good = 3156288925;
        const uint Bad = Good ^ 1;
        static readonly FieldInfo Api = typeof(Native).GetField("s_Api", BindingFlags.Static | BindingFlags.NonPublic);
        static readonly FieldInfo Ready = typeof(Native).GetField("s_Ready", BindingFlags.Static | BindingFlags.NonPublic);
        readonly WebRequestTestLoop loop = new WebRequestTestLoop();
        static readonly List<string> s_Calls = new List<string>();
        static ulong s_NextId;
        static bool s_RewriteCacheForm;
        static readonly byte[] Signature = Encoding.ASCII.GetBytes("UnityFS\0");
        readonly object previousApi, previousReady;
        readonly string previousProject;
        readonly string directory;
        readonly byte[] bundleBytes = { 0x55, 0x6e, 0x69, 0x74, 0x79, 0x46, 0x53, 0x00, 7, 8, 9 };
        readonly List<(LogType Type, string Message)> logs = new List<(LogType, string)>();

        public WebRequestAssetBundleTests()
        {
            previousApi = Api.GetValue(null);
            previousReady = Ready.GetValue(null);
            previousProject = ProjectInfo.ProjectPath;
            try
            {
                var api = new NativeApi { Version = NativeApi.CurrentVersion, Call = &Call, FreeBuffer = &Free };
                Native.Initialize(&api);
                lock (s_Calls) s_Calls.Clear();
                s_NextId = 9500;
                s_RewriteCacheForm = false;
                directory = Path.Combine(Path.GetTempPath(), $"unbound-uwrab-{Guid.NewGuid():N}");
                Directory.CreateDirectory(directory);
                ProjectInfo.ProjectPath = directory;
                BundleCaches.Reset();
                Application.logMessageReceivedThreaded += Capture;
            }
            catch
            {
                Dispose();
                throw;
            }
        }

        public void Dispose()
        {
            loop.Dispose();
            Application.logMessageReceivedThreaded -= Capture;
            foreach (var bundle in AssetBundle.GetAllLoadedAssetBundles_Native())
                if (bundle.m_NativeId > 9500) bundle.Unload(false);
            s_RewriteCacheForm = false;
            BundleCaches.Reset();
            ProjectInfo.ProjectPath = previousProject;
            Ready.SetValue(null, previousReady);
            Api.SetValue(null, previousApi);
            if (directory != null && Directory.Exists(directory))
            {
                foreach (var dir in Directory.GetDirectories(directory, "*", SearchOption.AllDirectories))
                    new DirectoryInfo(dir).Attributes &= ~FileAttributes.ReadOnly;
                Directory.Delete(directory, true);
            }
        }

        void Capture(string message, string stack, LogType type)
        {
            lock (logs) logs.Add((type, message));
        }

        List<(LogType Type, string Message)> TakeLogs()
        {
            lock (logs)
            {
                var taken = logs.ToList();
                logs.Clear();
                return taken;
            }
        }

        static List<string> Calls(string method)
        {
            lock (s_Calls) return s_Calls.Where(c => c.StartsWith(method + " ", StringComparison.Ordinal)).Select(c => c.Substring(method.Length + 1)).ToList();
        }

        [UnmanagedCallersOnly]
        static int Call(byte* method, int methodLength, byte* request, int requestLength, NativeBuffer* response)
        {
            int status = 0;
            string result = "{}";
            string operation = Encoding.UTF8.GetString(method, methodLength);
            string text = Encoding.UTF8.GetString(request, requestLength);
            lock (s_Calls) s_Calls.Add(operation + " " + text);
            using var json = JsonDocument.Parse(text);
            var root = json.RootElement;
            if (operation == "bundle-open")
            {
                uint crc = root.TryGetProperty("crc", out var c) ? c.GetUInt32() : 0;
                var data = root.TryGetProperty("data", out var d) ? Convert.FromBase64String(d.GetString())
                    : File.ReadAllBytes(root.GetProperty("path").GetString());
                if (data.Length < Signature.Length || !data.AsSpan(0, Signature.Length).SequenceEqual(Signature))
                {
                    status = 1;
                    result = "not a UnityFS AssetBundle";
                }
                else if (crc != 0 && crc != ContentCrc(data))
                {
                    if (root.TryGetProperty("reportCrc", out var report) && report.GetBoolean())
                        result = JsonSerializer.Serialize(new { crcMismatch = new { expected = crc, actual = ContentCrc(data) } });
                    else
                    {
                        status = 1;
                        result = "CRC mismatch";
                    }
                }
                else result = JsonSerializer.Serialize(new { id = Interlocked.Increment(ref s_NextId), files = Array.Empty<object>(), unityVersion = "6000.0.71f1" });
            }
            else if (operation == "bundle-cache-form")
            {
                var source = root.GetProperty("source").GetString();
                File.Copy(source, root.GetProperty("dest").GetString(), true);
                result = JsonSerializer.Serialize(new { required = new FileInfo(source).Length, rewritten = s_RewriteCacheForm });
            }
            var bytes = Encoding.UTF8.GetBytes(result);
            response->Data = (byte*)NativeMemory.Alloc((nuint)Math.Max(bytes.Length, 1));
            response->Length = bytes.Length;
            bytes.CopyTo(new Span<byte>(response->Data, bytes.Length));
            return status;
        }

        [UnmanagedCallersOnly]
        static void Free(NativeBuffer buffer) => NativeMemory.Free(buffer.Data);

        /// <summary>The stand-in's content CRC: <see cref="Good"/> for <see cref="bundleBytes"/>
        /// (last byte 9), another value for other archives.</summary>
        static uint ContentCrc(byte[] data) => data[^1] == 9 ? Good : Good ^ 7;

        string Write(string name, byte[] contents)
        {
            var path = Path.Combine(directory, name);
            File.WriteAllBytes(path, contents);
            return "file://" + path;
        }

        static UnityWebRequest Send(UnityWebRequest request)
        {
            Assert.NotNull(request);
            request.SendWebRequest();
            WebRequestTestLoop.Until(() => request.isDone);
            return request;
        }

        Cache FreshCache(string name)
        {
            var path = Path.Combine(directory, name);
            Directory.CreateDirectory(path);
            var cache = Caching.AddCache(path);
            Caching.currentCacheForWriting = cache;
            return cache;
        }

        [Fact]
        public void TheArchiveOpensWithTheRequestAndTheBundleOnFirstAccess()
        {
            var url = Write("good.bundle", bundleBytes);
            using (var request = Send(UnityWebRequestAssetBundle.GetAssetBundle(url, Good)))
            {
                Assert.Equal(UnityWebRequest.Result.Success, request.result);
                var handler = Assert.IsType<DownloadHandlerAssetBundle>(request.downloadHandler);
                Assert.False(handler.autoLoadAssetBundle);
                Assert.True(handler.isDownloadComplete);
                var open = JsonDocument.Parse(Assert.Single(Calls("bundle-open"))).RootElement;
                Assert.False(open.TryGetProperty("data", out _), "local file:// AssetBundle should open by path without buffering base64 data");
                Assert.Equal(new Uri(url).LocalPath, open.GetProperty("path").GetString());
                Assert.Equal(Good, open.GetProperty("crc").GetUInt32());
                Assert.Equal(0, AssetBundle.GetAllLoadedAssetBundles_Native().Count(b => b.m_NativeId > 9500));
                var bundle = handler.assetBundle;
                Assert.NotNull(bundle);
                Assert.Same(bundle, DownloadHandlerAssetBundle.GetContent(request));
                Assert.Single(Calls("bundle-open"));
                Assert.Equal("Raw data access is not supported for asset bundles", Assert.Throws<NotSupportedException>(() => handler.data).Message);
                Assert.Equal("String access is not supported for asset bundles", Assert.Throws<NotSupportedException>(() => handler.text).Message);
                bundle.Unload(false);
            }
            var eager = new DownloadHandlerAssetBundle(url, 0) { autoLoadAssetBundle = true };
            using (var request = Send(new UnityWebRequest(url, UnityWebRequest.kHttpVerbGET, eager, null)))
            {
                Assert.Equal(1, AssetBundle.GetAllLoadedAssetBundles_Native().Count(b => b.m_NativeId > 9500));
                eager.assetBundle.Unload(false);
            }
            Assert.Empty(TakeLogs());
        }

        [Fact]
        public void ACrcMismatchOrDataThatIsNoArchiveFailsTheRequestQuietly()
        {
            var url = Write("good.bundle", bundleBytes);
            var garbage = Write("garbage.bundle", Encoding.ASCII.GetBytes("<html>not a bundle</html>"));
            foreach (var request in new[]
            {
                UnityWebRequestAssetBundle.GetAssetBundle(url, Bad),
                UnityWebRequestAssetBundle.GetAssetBundle(url, new Hash128(1, 2, 3, 4), Bad),
            })
            {
                using (Send(request))
                {
                    var handler = (DownloadHandlerAssetBundle)request.downloadHandler;
                    Assert.Equal(UnityWebRequest.Result.DataProcessingError, request.result);
                    Assert.Equal("Data Processing Error, see Download Handler error", request.error);
                    Assert.Equal($"CRC Mismatch. Provided {Bad:x}, calculated {Good:x} from data. Will not load AssetBundle '{url}'", handler.error);
                    Assert.True(handler.isDownloadComplete);
                    Assert.Null(handler.assetBundle);
                }
            }
            Assert.False(Caching.IsVersionCached(url, new Hash128(1, 2, 3, 4)));
            using (var request = Send(UnityWebRequestAssetBundle.GetAssetBundle(garbage)))
            {
                Assert.Equal(UnityWebRequest.Result.DataProcessingError, request.result);
                Assert.Equal($"Failed to decompress data for the AssetBundle '{garbage}'.", request.downloadHandler.error);
                Assert.Null(DownloadHandlerAssetBundle.GetContent(request));
            }
            Assert.Empty(TakeLogs());
        }

        [Theory]
        [InlineData(TestRelease.Measured)]
        [InlineData(TestRelease.Unmeasured)]
        public void ANetworkFailureOpensNothing(string release)
        {
            using var pinned = TestRelease.Pin(release);
            using var request = Send(UnityWebRequestAssetBundle.GetAssetBundle("file://" + Path.Combine(directory, "missing.bundle"), new Hash128(1, 0, 0, 0)));
            if (Unbound.Runtime.Compat.LocalFileRequestStatusMeasured)
            {
                // A missing file:// answers as a server's 404 (tests/projects/networkcaching missing.result).
                Assert.Equal(UnityWebRequest.Result.ProtocolError, request.result);
                Assert.Equal(404, request.responseCode);
                Assert.Equal("HTTP/1.1 404 Not Found", request.error);
            }
            else
            {
                // Releases without a measurement fail the transport.
                Assert.Equal(UnityWebRequest.Result.ConnectionError, request.result);
            }
            Assert.True(((DownloadHandlerAssetBundle)request.downloadHandler).isDownloadComplete);
            Assert.Empty(Calls("bundle-open"));
            Assert.Equal(0, Caching.currentCacheForWriting.spaceOccupied);
        }

        [Fact]
        public void CachedRequestsKeepTheDownloadAndCompleteLaterOnesWithoutATransfer()
        {
            var cache = FreshCache("cache");
            var url = Write("alpha.bundle", bundleBytes);
            var hash = Hash128.Parse("0123456789abcdef0123456789abcdef");
            AssetBundle first;
            using (var request = Send(UnityWebRequestAssetBundle.GetAssetBundle(url + "?v=1", hash, 0)))
            {
                Assert.Equal((ulong)bundleBytes.Length, request.downloadedBytes);
                first = DownloadHandlerAssetBundle.GetContent(request);
                Assert.NotNull(first);
            }
            var entry = Path.Combine(cache.path, "alpha", hash.ToString());
            Assert.Equal(bundleBytes, File.ReadAllBytes(Path.Combine(entry, "__data")));
            var info = File.ReadAllText(Path.Combine(entry, "__info"));
            Assert.Matches(@"^-1\n\d+\n1\n__data\n$", info);
            Assert.True(File.Exists(Path.Combine(entry, "__lock")), "in use while its bundle is loaded");
            Assert.Equal(bundleBytes.Length + info.Length, cache.spaceOccupied);
            Assert.True(Caching.IsVersionCached("https://elsewhere/dir/alpha.unity3d?x", hash));
            Assert.True(Caching.IsVersionCached(new CachedAssetBundle("alpha", hash)));
            Assert.False(Caching.ClearCachedVersion("alpha", hash));
            Assert.Contains((LogType.Warning, $"AssetBundle 'alpha' with hash '{hash}' is still in use. "), TakeLogs());
            Assert.False(Caching.ClearCache());
            Assert.Empty(TakeLogs());
            first.Unload(false);
            Assert.False(File.Exists(Path.Combine(entry, "__lock")));

            // The source goes: a hit reads the cache, without a transfer.
            File.Delete(new Uri(url).LocalPath);
            using (var request = Send(UnityWebRequestAssetBundle.GetAssetBundle(url + "?other", hash, Good)))
            {
                Assert.Equal(UnityWebRequest.Result.Success, request.result);
                Assert.Equal(0, request.responseCode);
                Assert.Equal(0UL, request.downloadedBytes);
                Assert.Equal(1f, request.downloadProgress);
                var bundle = DownloadHandlerAssetBundle.GetContent(request);
                Assert.NotNull(bundle);
                bundle.Unload(false);
            }
            Assert.EndsWith("__data", JsonDocument.Parse(Calls("bundle-open").Last()).RootElement.GetProperty("path").GetString());
            Assert.True(Caching.ClearCachedVersion("alpha", hash));
            Assert.Equal(0, cache.spaceOccupied);
            Assert.Empty(TakeLogs());
        }

        [Fact]
        public void ACachedVersionFailingItsCrcIsDownloadedAgain()
        {
            var cache = FreshCache("cache");
            var url = Write("beta.bundle", bundleBytes);
            var hash = new Hash128(0, 0, 0, 7);
            using (var request = Send(UnityWebRequestAssetBundle.GetAssetBundle(url, 7, 0)))
                Assert.Equal(UnityWebRequest.Result.Success, request.result);
            long occupied = cache.spaceOccupied;
            using (var request = Send(UnityWebRequestAssetBundle.GetAssetBundle(url, 7, Bad)))
            {
                // The download fails the CRC too: refused as it is written, with nothing counted.
                Assert.Equal(UnityWebRequest.Result.ConnectionError, request.result);
                Assert.Equal("Unable to write data", request.error);
                Assert.Equal(0UL, request.downloadedBytes);
                Assert.StartsWith($"CRC Mismatch. Provided {Bad:x}", request.downloadHandler.error);
            }
            Assert.False(Caching.IsVersionCached(url, hash));
            // As measured, the removed copy's room stays counted.
            Assert.Equal(occupied, cache.spaceOccupied);
            Assert.True(Caching.ClearCache());
            Assert.Equal(0, cache.spaceOccupied);
        }

        [Fact]
        public void ACachedCopyFailingItsCrcIsReplacedByAGoodDownload()
        {
            var cache = FreshCache("cache");
            var hash = new Hash128(0, 0, 0, 3);
            var other = (byte[])bundleBytes.Clone();
            other[^1] = 10;
            var url = Write("epsilon.bundle", other);
            using (Send(UnityWebRequestAssetBundle.GetAssetBundle(url, 3, 0))) { }
            Assert.True(Caching.IsVersionCached(url, hash));
            // The server now has the bundle the CRC names; the cached copy is another.
            Write("epsilon.bundle", bundleBytes);
            using (var request = Send(UnityWebRequestAssetBundle.GetAssetBundle(url, 3, Good)))
            {
                Assert.Equal(UnityWebRequest.Result.Success, request.result);
                Assert.Equal("", request.downloadHandler.error);
                Assert.Equal((ulong)bundleBytes.Length, request.downloadedBytes);
                var bundle = DownloadHandlerAssetBundle.GetContent(request);
                Assert.NotNull(bundle);
                bundle.Unload(false);
            }
            Assert.Equal(bundleBytes, File.ReadAllBytes(Path.Combine(cache.path, "epsilon", hash.ToString(), "__data")));
            // A cached copy that is no archive at all is downloaded again as well.
            File.WriteAllBytes(Path.Combine(cache.path, "epsilon", hash.ToString(), "__data"), new byte[] { 1, 2, 3 });
            using (var request = Send(UnityWebRequestAssetBundle.GetAssetBundle(url, 3, 0)))
            {
                Assert.Equal(UnityWebRequest.Result.Success, request.result);
                Assert.NotEqual(0UL, request.downloadedBytes);
            }
            Assert.Empty(TakeLogs());
        }

        [Fact]
        public void ACacheHitCompletesAfterSendWebRequestReturns()
        {
            FreshCache("cache");
            var url = Write("zeta.bundle", bundleBytes);
            using (Send(UnityWebRequestAssetBundle.GetAssetBundle(url, 9, 0))) { }
            using var request = UnityWebRequestAssetBundle.GetAssetBundle(url, 9, 0);
            var operation = request.SendWebRequest();
            bool doneInside = request.isDone, completed = false;
            operation.completed += _ => completed = true;
            Assert.False(doneInside);
            Assert.False(completed, "an operation already done calls a new completed handler at once");
            WebRequestTestLoop.Until(() => request.isDone);
            Assert.True(completed);
            Assert.Equal(0, request.responseCode);
            Assert.Equal(0UL, request.downloadedBytes);
        }

        [Fact]
        public void ADownloadWithoutRoomLoadsWithoutBeingKept()
        {
            var cache = FreshCache("cache");
            var url = Write("gamma.bundle", bundleBytes);
            cache.maximumAvailableStorageSpace = bundleBytes.Length - 1;
            using (var request = Send(UnityWebRequestAssetBundle.GetAssetBundle(url, new Hash128(5, 0, 0, 0), 0)))
            {
                Assert.Equal(UnityWebRequest.Result.Success, request.result);
                var bundle = DownloadHandlerAssetBundle.GetContent(request);
                Assert.NotNull(bundle);
                bundle.Unload(false);
            }
            Assert.False(Caching.IsVersionCached(url, new Hash128(5, 0, 0, 0)));
            Assert.Equal(0, cache.spaceOccupied);
            Assert.Empty(TakeLogs());
            cache.maximumAvailableStorageSpace = bundleBytes.Length;
            using (Send(UnityWebRequestAssetBundle.GetAssetBundle(url, new Hash128(5, 0, 0, 0), 0))) { }
            Assert.True(Caching.IsVersionCached(url, new Hash128(5, 0, 0, 0)));
            Assert.Equal(0, cache.spaceFree);
        }

        [Fact]
        public void TheLeastRecentlyUsedVersionsMakeRoom()
        {
            var cache = FreshCache("cache");
            var url = Write("delta.bundle", bundleBytes);
            for (uint i = 1; i <= 3; i++)
                using (Send(UnityWebRequestAssetBundle.GetAssetBundle(url, new Hash128(i, 0, 0, 0), 0))) { }
            var store = cache.Store;
            long now = BundleCaches.Now();
            store.Find("delta", new Hash128(1, 0, 0, 0)).LastUsed = now - 30;
            store.Find("delta", new Hash128(2, 0, 0, 0)).LastUsed = now - 50;
            store.Find("delta", new Hash128(3, 0, 0, 0)).LastUsed = now - 10;
            cache.maximumAvailableStorageSpace = cache.spaceOccupied;
            using (Send(UnityWebRequestAssetBundle.GetAssetBundle(url, new Hash128(4, 0, 0, 0), 0))) { }
            var versions = new List<Hash128>();
            Caching.GetCachedVersions("delta", versions);
            Assert.Equal(new[] { new Hash128(1, 0, 0, 0), new Hash128(3, 0, 0, 0), new Hash128(4, 0, 0, 0) }, versions);
            // ClearCache(expiration): what was unused for longer than the expiration goes.
            store.Find("delta", new Hash128(1, 0, 0, 0)).LastUsed = now - 100;
            Assert.True(cache.ClearCache(60));
            versions.Clear();
            Caching.GetCachedVersions("delta", versions);
            Assert.Equal(new[] { new Hash128(3, 0, 0, 0), new Hash128(4, 0, 0, 0) }, versions);
        }

        [Fact]
        public void RewrittenCacheFormReopensCachedDataAndClosesTempDownload()
        {
            var cache = FreshCache("cache");
            var url = Write("lzma_pkg.bundle", bundleBytes);
            var hash = Hash128.Parse("abcdef0123456789abcdef0123456789");
            s_RewriteCacheForm = true;
            AssetBundle bundle;
            using (var request = Send(UnityWebRequestAssetBundle.GetAssetBundle(url, hash, Good)))
            {
                Assert.Equal(UnityWebRequest.Result.Success, request.result);
                bundle = DownloadHandlerAssetBundle.GetContent(request);
                Assert.NotNull(bundle);
            }
            var expectedDataPath = Path.Combine(cache.path, "lzma_pkg", hash.ToString(), "__data");
            var opens = Calls("bundle-open");
            Assert.Equal(2, opens.Count);
            var firstOpen = JsonDocument.Parse(opens[0]).RootElement;
            var secondOpen = JsonDocument.Parse(opens[1]).RootElement;
            Assert.NotEqual(expectedDataPath, firstOpen.GetProperty("path").GetString());
            Assert.Equal(expectedDataPath, secondOpen.GetProperty("path").GetString());
            Assert.Equal(0U, secondOpen.GetProperty("crc").GetUInt32());

            // The temporary download archive handle must be closed before the bundle itself unloads.
            var closesBeforeUnload = Calls("bundle-close");
            Assert.Single(closesBeforeUnload);
            var closedId = JsonDocument.Parse(closesBeforeUnload[0]).RootElement.GetProperty("id").GetUInt64();
            Assert.NotEqual(bundle.m_NativeId, closedId);

            bundle.Unload(false);
            var closesAfterUnload = Calls("bundle-close");
            Assert.Equal(2, closesAfterUnload.Count);
            Assert.Empty(TakeLogs());
        }

        [Fact]
        public void DownloadHandlerAssetBundleDisposeIsIdempotent()
        {
            var url = Write("dispose_twice.bundle", bundleBytes);
            var handler = new DownloadHandlerAssetBundle(url, 0);
            handler.Accept(bundleBytes, bundleBytes.Length);
            handler.Dispose();
            // A second Dispose() (standard IDisposable contract, e.g. user + UnityWebRequest.Dispose)
            // must not throw ObjectDisposedException when shrinking m_Stream.
            handler.Dispose();
        }

        [Fact]
        public void LargeLocalFileRequestCompletesWithoutPerChunkMainThreadStalls()
        {
            // A 2 MB local file spans 32 x 64 KB chunks. Built-in handlers must read off the main
            // thread so a single WaitForCompletion-style poll or single frame completes without
            // bouncing 32 frames through MainThreadContext.
            var payload = new byte[2 * 1024 * 1024];
            Array.Copy(Signature, payload, Signature.Length);
            payload[^1] = 9;
            var url = Write("large_local.bundle", payload);

            var sw = System.Diagnostics.Stopwatch.StartNew();
            using (var req = UnityWebRequestAssetBundle.GetAssetBundle(url, Good))
            {
                var op = req.SendWebRequest();
                while (!op.isDone && sw.ElapsedMilliseconds < 2000)
                    Thread.Sleep(1);
                Assert.True(op.isDone, "local AssetBundle UWR should complete promptly under WaitForCompletion polling");
                Assert.Equal(UnityWebRequest.Result.Success, req.result);
                Assert.Equal((ulong)payload.Length, req.downloadedBytes);
                var open = JsonDocument.Parse(Assert.Single(Calls("bundle-open"))).RootElement;
                Assert.Equal(new Uri(url).LocalPath, open.GetProperty("path").GetString());
                var bundle = DownloadHandlerAssetBundle.GetContent(req);
                Assert.NotNull(bundle);
                bundle.Unload(false);
            }

            // Built-in DownloadHandlerBuffer must also transfer multi-chunk files without main-thread
            // per-chunk hops, completing while the main thread stays blocked in a tight poll loop.
            sw.Restart();
            using (var req = UnityWebRequest.Get(url))
            {
                var op = req.SendWebRequest();
                while (!op.isDone && sw.ElapsedMilliseconds < 2000)
                    Thread.Sleep(1);
                Assert.True(op.isDone, "DownloadHandlerBuffer should transfer chunks off the main thread");
                Assert.Equal(UnityWebRequest.Result.Success, req.result);
                Assert.Equal((ulong)payload.Length, req.downloadedBytes);
                Assert.Equal(payload.Length, req.downloadHandler.data.Length);
            }

            // Local cached AssetBundle uses the source path directly for bundle-cache-form
            // without creating a duplicate temporary download copy of the file.
            var cache = FreshCache("direct_local_cache");
            var hash = Hash128.Parse("11223344556677889900aabbccddeeff");
            sw.Restart();
            using (var req = UnityWebRequestAssetBundle.GetAssetBundle(url, hash, Good))
            {
                var op = req.SendWebRequest();
                while (!op.isDone && sw.ElapsedMilliseconds < 2000)
                    Thread.Sleep(1);
                Assert.True(op.isDone);
                Assert.Equal(UnityWebRequest.Result.Success, req.result);
                var cacheForm = JsonDocument.Parse(Assert.Single(Calls("bundle-cache-form"))).RootElement;
                Assert.Equal(new Uri(url).LocalPath, cacheForm.GetProperty("source").GetString());
                var bundle = DownloadHandlerAssetBundle.GetContent(req);
                Assert.NotNull(bundle);
                bundle.Unload(false);
            }
            Assert.True(Caching.IsVersionCached(url, hash));
            Assert.Empty(TakeLogs());
        }

        [Fact]
        public void ScriptedDownloadHandlerStillDeliversChunksOnMainThread()
        {
            var payload = new byte[192 * 1024];
            for (int i = 0; i < payload.Length; i++) payload[i] = (byte)(i & 0xFF);
            var url = Write("scripted.bin", payload);
            int mainThreadId = Environment.CurrentManagedThreadId;
            bool allOnMain = true;
            int chunks = 0;
            int total = 0;
            var handler = new MainThreadCheckingHandler(onChunk: len =>
            {
                chunks++;
                total += len;
                if (Environment.CurrentManagedThreadId != mainThreadId) allOnMain = false;
            });
            using var req = new UnityWebRequest(url, UnityWebRequest.kHttpVerbGET, handler, null);
            Send(req);
            Assert.Equal(UnityWebRequest.Result.Success, req.result);
            Assert.True(allOnMain, "DownloadHandlerScript.ReceiveData must always run on the main thread");
            Assert.True(chunks >= 3);
            Assert.Equal(payload.Length, total);
        }

        [Fact]
        public void CachedLocalFileFallbackNeverWritesFormIntoSourceDirectory()
        {
            var cacheA = FreshCache("cache_before_switch");
            var cacheBPath = Path.Combine(directory, "cache_after_switch");
            Directory.CreateDirectory(cacheBPath);
            var cacheB = Caching.AddCache(cacheBPath);

            var roDir = Path.Combine(directory, "readonly_src");
            Directory.CreateDirectory(roDir);
            var bundlePath = Path.Combine(roDir, "ro_fallback.bundle");
            File.WriteAllBytes(bundlePath, bundleBytes);
            var url = new Uri(bundlePath).AbsoluteUri;
            var hash = Hash128.Parse("aabbccddeeff00112233445566778899");

            // Make the source directory read-only so any write of `<localPath>.form` next to the
            // source file fails loudly.
            UnixFileMode origMode = default;
            bool changedMode = !OperatingSystem.IsWindows();
            if (changedMode)
            {
                origMode = File.GetUnixFileMode(roDir);
                File.SetUnixFileMode(roDir, UnixFileMode.UserRead | UnixFileMode.UserExecute);
            }
            try
            {
                Caching.currentCacheForWriting = cacheA;
                using var req = UnityWebRequestAssetBundle.GetAssetBundle(url, hash, Good);
                var op = req.SendWebRequest();
                // Switch the target cache mid-request so FinalizeLocalFileCache takes the
                // `sameTarget == false` -> `Keep(localPath)` fallback path.
                Caching.currentCacheForWriting = cacheB;
                WebRequestTestLoop.Until(() => op.isDone);

                Assert.Equal(UnityWebRequest.Result.Success, req.result);
                var bundle = DownloadHandlerAssetBundle.GetContent(req);
                Assert.NotNull(bundle);
                bundle.Unload(false);

                // Every bundle-cache-form dest must live inside a cache directory, never in roDir.
                foreach (var call in Calls("bundle-cache-form"))
                {
                    var dest = JsonDocument.Parse(call).RootElement.GetProperty("dest").GetString();
                    Assert.False(dest.StartsWith(roDir, StringComparison.Ordinal),
                        $"bundle-cache-form wrote temp form into source directory: {dest}");
                }
                Assert.Equal(new[] { bundlePath }, Directory.GetFiles(roDir));
                Assert.True(Caching.IsVersionCached(url, hash));
            }
            finally
            {
                if (changedMode) File.SetUnixFileMode(roDir, origMode);
            }
        }

        sealed class MainThreadCheckingHandler : DownloadHandlerScript
        {
            readonly Action<int> m_OnChunk;
            internal MainThreadCheckingHandler(Action<int> onChunk) => m_OnChunk = onChunk;
            protected override bool ReceiveData(byte[] data, int dataLength)
            {
                m_OnChunk(dataLength);
                return true;
            }
        }
    }
}

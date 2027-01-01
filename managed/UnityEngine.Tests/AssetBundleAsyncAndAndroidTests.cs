using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Text.Json;
using System.Threading;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Networking;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class AssetBundleAsyncAndAndroidTests : IDisposable
    {
        static readonly MethodInfo RunPending = typeof(AsyncOperations)
            .GetMethod("Run", BindingFlags.Static | BindingFlags.NonPublic);

        readonly string m_TempDir;
        readonly List<string> m_Errors = new List<string>();
        readonly Func<string, string, string> m_PrevCall;
        readonly Func<string, List<YDocument>> m_PrevDocLoader;
        readonly bool m_PrevAllowOffMain;
        readonly bool m_PrevAndroid;
        readonly string m_PrevUnboundDir;
        readonly Application.LogCallback m_Log;

        public AssetBundleAsyncAndAndroidTests()
        {
            m_TempDir = Path.Combine(Path.GetTempPath(), "unbound-ab-async-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(m_TempDir);
            m_PrevCall = Native.CallOverride;
            m_PrevDocLoader = Native.DocumentLoaderOverride;
            m_PrevAllowOffMain = AssetBundle.AllowOffMainFileLoadInTests;
            m_PrevAndroid = ProjectInfo.IsAndroidPlayer;
            m_PrevUnboundDir = ProjectInfo.UnboundDirectoryPath;
            m_Log = (msg, _, type) => { if (type == LogType.Error) m_Errors.Add(msg); };
            Application.logMessageReceived += m_Log;
        }

        public void Dispose()
        {
            AssetBundle.UnloadAllAssetBundles(true);
            AssetBundle.AllowOffMainFileLoadInTests = m_PrevAllowOffMain;
            ProjectInfo.IsAndroidPlayer = m_PrevAndroid;
            ProjectInfo.UnboundDirectoryPath = m_PrevUnboundDir;
            Native.CallOverride = m_PrevCall;
            Native.DocumentLoaderOverride = m_PrevDocLoader;
            Application.logMessageReceived -= m_Log;
            try { Directory.Delete(m_TempDir, true); } catch { }
        }

        static List<YDocument> MakeHeaderDocs(string bundleName) => new List<YDocument>
        {
            new YDocument
            {
                ClassId = 142,
                FileId = 1,
                TypeName = "AssetBundle",
                Body = new YNode
                {
                    Kind = YKind.Map,
                    Keys = new[] { "m_Name", "m_IsStreamedSceneAssetBundle" },
                    Values = new[]
                    {
                        new YNode { Kind = YKind.Scalar, Scalar = bundleName },
                        YNode.ScalarZero,
                    },
                },
            }
        };

        [Fact]
        public void LoadFromFileAsyncRunsOffMainThreadWithoutBlockingAndHandlesDuplicateRace()
        {
            string bundleA = Path.Combine(m_TempDir, "a.bundle");
            string bundleB = Path.Combine(m_TempDir, "b.bundle");
            File.WriteAllBytes(bundleA, "UnityFS\0dummyA"u8.ToArray());
            File.WriteAllBytes(bundleB, "UnityFS\0dummyB"u8.ToArray());

            using var enteredWorker = new ManualResetEventSlim(false);
            using var releaseWorker = new ManualResetEventSlim(false);
            int openThreadId = -1;
            int headerThreadId = -1;
            int mainThreadId = Environment.CurrentManagedThreadId;
            long nextId = 500;
            var closed = new List<ulong>();
            var lockObj = new object();

            Native.CallOverride = (method, req) =>
            {
                if (method == "bundle-open")
                {
                    var path = JsonDocument.Parse(req).RootElement.GetProperty("path").GetString();
                    bool isA = path.EndsWith("a.bundle", StringComparison.Ordinal);
                    if (isA)
                    {
                        Volatile.Write(ref openThreadId, Environment.CurrentManagedThreadId);
                        enteredWorker.Set();
                        releaseWorker.Wait(TimeSpan.FromSeconds(5));
                    }
                    ulong id = (ulong)Interlocked.Increment(ref nextId);
                    string cab = isA ? "CAB-async-a" : "CAB-async-a"; // intentionally shared for dup control
                    return $"{{\"id\":{id},\"files\":[{{\"path\":\"{cab}\",\"serialized\":true}}],\"unityVersion\":\"6000.0.71f1\"}}";
                }
                if (method == "bundle-close")
                {
                    ulong id = JsonDocument.Parse(req).RootElement.GetProperty("id").GetUInt64();
                    lock (lockObj) closed.Add(id);
                    return "{}";
                }
                return "{}";
            };
            Native.DocumentLoaderOverride = key =>
            {
                if (key.StartsWith("bundle:header:", StringComparison.Ordinal))
                {
                    Volatile.Write(ref headerThreadId, Environment.CurrentManagedThreadId);
                    return MakeHeaderDocs("async_bundle");
                }
                return null;
            };
            AssetBundle.AllowOffMainFileLoadInTests = true;

            // Start load A: must return immediately before worker finishes!
            var reqA = AssetBundle.LoadFromFileAsync(bundleA);
            Assert.True(enteredWorker.Wait(TimeSpan.FromSeconds(5)), "bundle-open should run on a background worker thread");
            Assert.NotEqual(mainThreadId, Volatile.Read(ref openThreadId));
            Assert.False(reqA.isDone);

            // Pumping UpdatePreloading while worker is still running must NOT block or complete early.
            RunPending.Invoke(null, null);
            Assert.False(reqA.isDone);

            bool completedFired = false;
            reqA.completed += _ => completedFired = true;

            // Also start concurrent duplicate load B (same CAB file); access .assetBundle early
            // to verify synchronous WaitForCompletion works cleanly.
            var reqB = AssetBundle.LoadFromFileAsync(bundleB);
            var loadedB = reqB.assetBundle;
            Assert.NotNull(loadedB);
            Assert.True(reqB.isDone);

            // Release worker A and pump UpdatePreloading until complete: duplicate CAB must be
            // detected on the main thread, closing handle A without leaking.
            releaseWorker.Set();
            for (int i = 0; i < 100 && !reqA.isDone; i++)
            {
                Thread.Sleep(10);
                RunPending.Invoke(null, null);
            }

            Assert.True(reqA.isDone);
            Assert.True(completedFired);
            Assert.Null(reqA.assetBundle);
            Assert.NotEqual(mainThreadId, Volatile.Read(ref headerThreadId));
            Assert.Contains(m_Errors, e => e.Contains("same files is already loaded", StringComparison.Ordinal));
            lock (lockObj) Assert.Single(closed);
        }

        [Fact]
        public void AndroidDirectApkPathSkipsEnsureAssetForLoadFromFileAndUnityWebRequest()
        {
            ProjectInfo.IsAndroidPlayer = true;
            ProjectInfo.UnboundDirectoryPath = m_TempDir;

            string virtualBundle = Path.Combine(m_TempDir, "assets", "Assets", "StreamingAssets", "aa", "Android", "direct.bundle");
            string missingBundle = Path.Combine(m_TempDir, "assets", "Assets", "StreamingAssets", "aa", "Android", "missing.bundle");
            Assert.False(File.Exists(virtualBundle));

            var calls = new List<string>();
            Native.CallOverride = (method, req) =>
            {
                lock (calls) calls.Add(method);
                if (method == "ensure-asset")
                    throw new InvalidOperationException("ensure-asset must NOT be called for Android direct-APK AssetBundle opens");
                if (method == "asset-stat")
                {
                    var p = JsonDocument.Parse(req).RootElement.GetProperty("path").GetString();
                    return p.EndsWith("direct.bundle", StringComparison.Ordinal)
                        ? "{\"exists\":true,\"size\":4096}"
                        : "{\"exists\":false}";
                }
                if (method == "bundle-open")
                {
                    var p = JsonDocument.Parse(req).RootElement.GetProperty("path").GetString();
                    if (p.EndsWith("missing.bundle", StringComparison.Ordinal))
                        throw new InvalidOperationException("native `bundle-open` failed: Unable to open archive file: " + p);
                    return "{\"id\":777,\"files\":[{\"path\":\"CAB-direct-apk\",\"serialized\":true}],\"unityVersion\":\"6000.0.71f1\"}";
                }
                return "{}";
            };
            Native.DocumentLoaderOverride = key =>
                key.StartsWith("bundle:header:777/", StringComparison.Ordinal) ? MakeHeaderDocs("direct_apk") : null;

            // 1. AssetBundle.LoadFromFile on non-extracted Android APK path opens via bundle-open directly.
            var loaded = AssetBundle.LoadFromFile(virtualBundle);
            Assert.NotNull(loaded);
            Assert.Equal("direct_apk", loaded.name);
            Assert.DoesNotContain("ensure-asset", calls);
            Assert.Contains("bundle-open", calls);
            loaded.Unload(true);

            // 2. Missing Android APK path logs standard Unity Unreadable errors without ensure-asset.
            m_Errors.Clear();
            Assert.Null(AssetBundle.LoadFromFile(missingBundle));
            Assert.DoesNotContain("ensure-asset", calls);
            Assert.Contains(m_Errors, e => e.Contains("Unable to open archive file:", StringComparison.Ordinal));
            Assert.Contains(m_Errors, e => e.Contains("Failed to read data for the AssetBundle 'missing.bundle'.", StringComparison.Ordinal));

            // 3. UnityWebRequestAssetBundle on missing Android APK path uses asset-stat -> 404 without ensure-asset.
            using var reqMissing = UnityWebRequestAssetBundle.GetAssetBundle(new Uri(missingBundle).AbsoluteUri);
            var op = reqMissing.SendWebRequest();
            for (int i = 0; i < 200 && !op.isDone; i++)
            {
                Thread.Sleep(5);
                reqMissing.DrainMainThread();
            }
            Assert.True(op.isDone);
            Assert.Equal(UnityWebRequest.Result.ProtocolError, reqMissing.result);
            Assert.Equal(404L, reqMissing.responseCode);
            Assert.Contains("asset-stat", calls);
            Assert.DoesNotContain("ensure-asset", calls);
        }

        [Fact]
        public void UnloadAllAssetBundlesDiscardsInFlightAsyncLoadAndClosesNativeHandle()
        {
            string bundlePath = Path.Combine(m_TempDir, "unload_race.bundle");
            File.WriteAllBytes(bundlePath, "UnityFS\0dummyRace"u8.ToArray());

            using var enteredWorker = new ManualResetEventSlim(false);
            using var releaseWorker = new ManualResetEventSlim(false);
            long nextId = 800;
            var closed = new List<ulong>();
            var lockObj = new object();

            Native.CallOverride = (method, req) =>
            {
                if (method == "bundle-open")
                {
                    ulong id = (ulong)Interlocked.Increment(ref nextId);
                    if (id == 801)
                    {
                        enteredWorker.Set();
                        releaseWorker.Wait(TimeSpan.FromSeconds(5));
                    }
                    return $"{{\"id\":{id},\"files\":[{{\"path\":\"CAB-unload-race\",\"serialized\":true}}],\"unityVersion\":\"6000.0.71f1\"}}";
                }
                if (method == "bundle-close")
                {
                    ulong id = JsonDocument.Parse(req).RootElement.GetProperty("id").GetUInt64();
                    lock (lockObj) closed.Add(id);
                    return "{}";
                }
                return "{}";
            };
            Native.DocumentLoaderOverride = key =>
                key.StartsWith("bundle:header:", StringComparison.Ordinal) ? MakeHeaderDocs("unload_race") : null;
            AssetBundle.AllowOffMainFileLoadInTests = true;

            var inFlight = AssetBundle.LoadFromFileAsync(bundlePath);
            Assert.True(enteredWorker.Wait(TimeSpan.FromSeconds(5)));

            // Unload all bundles while the first async open is still running on the ThreadPool.
            AssetBundle.UnloadAllAssetBundles(true);

            // Release the worker: its native handle (801) must be closed automatically without
            // registering a zombie bundle into GetAllLoadedAssetBundles().
            releaseWorker.Set();
            for (int i = 0; i < 100 && !inFlight.isDone; i++)
            {
                Thread.Sleep(10);
                RunPending.Invoke(null, null);
            }
            Assert.True(inFlight.isDone);
            Assert.Null(inFlight.assetBundle);
            Assert.Empty(AssetBundle.GetAllLoadedAssetBundles());
            lock (lockObj) Assert.Contains(801UL, closed);

            // Reloading the same CAB immediately afterward succeeds with zero duplicate-CAB error.
            var reloaded = AssetBundle.LoadFromFile(bundlePath);
            Assert.NotNull(reloaded);
            Assert.Empty(m_Errors);
            reloaded.Unload(true);
        }

        [Fact]
        public void SceneOperationQueueWaitsNonBlockinglyForAsyncAssetBundleAndClosesHandleOnClear()
        {
            string bundlePath = Path.Combine(m_TempDir, "queued.bundle");
            File.WriteAllBytes(bundlePath, "UnityFS\0dummyQueue"u8.ToArray());

            using var entered1 = new ManualResetEventSlim(false);
            using var release1 = new ManualResetEventSlim(false);
            using var entered2 = new ManualResetEventSlim(false);
            using var release2 = new ManualResetEventSlim(false);
            long nextId = 900;
            var closed = new List<ulong>();
            var lockObj = new object();

            Native.CallOverride = (method, req) =>
            {
                if (method == "bundle-open")
                {
                    ulong id = (ulong)Interlocked.Increment(ref nextId);
                    if (id == 901)
                    {
                        entered1.Set();
                        release1.Wait(TimeSpan.FromSeconds(5));
                    }
                    else if (id == 902)
                    {
                        entered2.Set();
                        release2.Wait(TimeSpan.FromSeconds(5));
                    }
                    return $"{{\"id\":{id},\"files\":[{{\"path\":\"CAB-queued-{id}\",\"serialized\":true}}],\"unityVersion\":\"6000.0.71f1\"}}";
                }
                if (method == "bundle-close")
                {
                    ulong id = JsonDocument.Parse(req).RootElement.GetProperty("id").GetUInt64();
                    lock (lockObj) closed.Add(id);
                    return "{}";
                }
                return "{}";
            };
            Native.DocumentLoaderOverride = key =>
                key.StartsWith("bundle:header:", StringComparison.Ordinal) ? MakeHeaderDocs("queued_bundle") : null;
            AssetBundle.AllowOffMainFileLoadInTests = true;

            // 1. SceneOperationQueue.ProcessMeasured must NOT block on an unready Kind.Asset op.
            var queue = new UnityEngine.SceneManagement.SceneOperationQueue(() => 0.0);
            var req1 = AssetBundle.LoadFromFileAsync(bundlePath);
            Assert.True(entered1.Wait(TimeSpan.FromSeconds(5)));
            queue.EnqueueAfterLast(req1, () => { }, UnityEngine.SceneManagement.SceneOperationQueue.Kind.Asset, 1);
            queue.Process(2);
            Assert.False(req1.isDone);
            Assert.True(queue.HasWork);

            release1.Set();
            for (int i = 0; i < 100 && !req1.isDone; i++)
            {
                Thread.Sleep(10);
                queue.Process(3 + i);
            }
            Assert.True(req1.isDone);
            Assert.NotNull(req1.assetBundle);
            req1.assetBundle.Unload(true);

            // 2. SceneOperationQueue.Clear() discards an in-flight Kind.Asset op and closes its native handle.
            var req2 = AssetBundle.LoadFromFileAsync(bundlePath);
            Assert.True(entered2.Wait(TimeSpan.FromSeconds(5)));
            queue.EnqueueAfterLast(req2, () => { }, UnityEngine.SceneManagement.SceneOperationQueue.Kind.Asset, 10);
            queue.Clear();
            release2.Set();
            for (int i = 0; i < 100; i++)
            {
                lock (lockObj) if (closed.Contains(902UL)) break;
                Thread.Sleep(10);
            }
            lock (lockObj) Assert.Contains(902UL, closed);
            Assert.Empty(AssetBundle.GetAllLoadedAssetBundles());
        }

        [Fact]
        public void DownloadHandlerAssetBundlePreloadsHeadersOffMainThread()
        {
            string bundlePath = Path.Combine(m_TempDir, "uwr_headers.bundle");
            File.WriteAllBytes(bundlePath, "UnityFS\0dummyUwr"u8.ToArray());

            int mainThreadId = Environment.CurrentManagedThreadId;
            int headerThreadId = -1;
            int headerCalls = 0;

            Native.CallOverride = (method, req) =>
            {
                if (method == "bundle-open")
                    return "{\"id\":951,\"files\":[{\"path\":\"CAB-uwr-hdr\",\"serialized\":true}],\"unityVersion\":\"6000.0.71f1\"}";
                return "{}";
            };
            Native.DocumentLoaderOverride = key =>
            {
                if (key == "bundle:header:951/CAB-uwr-hdr")
                {
                    Interlocked.Increment(ref headerCalls);
                    Volatile.Write(ref headerThreadId, Environment.CurrentManagedThreadId);
                    return MakeHeaderDocs("uwr_offmain_headers");
                }
                return null;
            };

            using var req = UnityWebRequestAssetBundle.GetAssetBundle(new Uri(bundlePath).AbsoluteUri);
            var op = req.SendWebRequest();
            for (int i = 0; i < 200 && !op.isDone; i++)
            {
                Thread.Sleep(5);
                req.DrainMainThread();
            }
            Assert.True(op.isDone);
            Assert.Equal(UnityWebRequest.Result.Success, req.result);

            // Header documents were already read on the worker thread before accessing assetBundle.
            Assert.Equal(1, Volatile.Read(ref headerCalls));
            Assert.NotEqual(mainThreadId, Volatile.Read(ref headerThreadId));

            // Accessing assetBundle on the main thread consumes prepared headers with zero extra reads.
            var bundle = DownloadHandlerAssetBundle.GetContent(req);
            Assert.NotNull(bundle);
            Assert.Equal("uwr_offmain_headers", bundle.name);
            Assert.Equal(1, Volatile.Read(ref headerCalls));
            bundle.Unload(true);
        }
    }
}

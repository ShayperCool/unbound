using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Threading;
using Unbound.Runtime;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    // Opt-in comparison of request cost with identical compressed input on both sides of the
    // change. The document bridge reads a file and exercises the production YBinary decoder.
    [Collection("Frames")]
    public sealed class AsyncAssetBenchmark
    {
        const string Guid = "384659d815b04443ae8a4822147b5698";
        const string FileName = "CAB-benchmark";
        const string Path = "Assets/Resources/sample.mat";

        static void Fixture(string file)
        {
            using var output = File.Create(file);
            using var stream = new GZipStream(output, System.IO.Compression.CompressionLevel.Fastest);
            using var writer = new BinaryWriter(stream);
            void Value(string s)
            {
                writer.Write(s.Length);
                writer.Write(System.Text.Encoding.ASCII.GetBytes(s));
            }
            writer.Write(0x31425955); // UYB1, one material with a large serialized scalar
            writer.Write(1);
            writer.Write(21);
            writer.Write(42L);
            writer.Write(false);
            Value("Material");
            writer.Write((byte)YKind.Map);
            writer.Write(2);
            Value("m_Name");
            writer.Write((byte)YKind.Scalar);
            Value("sample");
            Value("payload");
            writer.Write((byte)YKind.Scalar);
            var data = new byte[2 << 20];
            new System.Random(23).NextBytes(data);
            for (int i = 0; i < data.Length; i++) data[i] = (byte)('a' + data[i] % 26);
            writer.Write(data.Length);
            writer.Write(data);
        }

        [Fact]
        public unsafe void Measure()
        {
            string csv = Environment.GetEnvironmentVariable("UNBOUND_ASYNC_BENCH");
            if (string.IsNullOrEmpty(csv)) return;
            using var release = TestRelease.Pin(TestRelease.Measured);
            string file = csv + ".gz";
            Fixture(file);
            var tick = typeof(AsyncOperations).GetMethod("Run", BindingFlags.NonPublic | BindingFlags.Static).CreateDelegate<Action>();
            var prev = (Native.DocumentLoaderOverride, Resources.PackedFinder, AssetDatabaseRuntime.InfoOverride,
                EditorSession.IsPlaying, Time.s_FrameCount);
            int main = Environment.CurrentManagedThreadId;
            long prep = 0, worker = 0, workerBytes = 0, callback = 0, decodeEnd = 0;
            Action<AsyncOperation> onDone = _ => callback = Stopwatch.GetTimestamp();
            using var log = new StreamWriter(csv);
            log.WriteLine("api,cache,return_us,main_us,decode_main_us,decode_worker_us,integration_us,callback_us,return_B,completion_B,worker_decode_B");
            double Us(long ticks) => ticks * 1e6 / Stopwatch.Frequency;
            try
            {
                SceneManagerInternal.ResetPending();
                EditorSession.IsPlaying = true;
                Resources.PackedFinder = (_, _) => new() { (Guid, Path) };
                var info = new AssetDatabaseRuntime.AssetInfo { Guid = Guid, Path = Path, Kind = "yaml", MainFileId = 42 };
                AssetDatabaseRuntime.InfoOverride = _ => info;
                Native.DocumentLoaderOverride = _ =>
                {
                    long allocated = GC.GetAllocatedBytesForCurrentThread();
                    long start = Stopwatch.GetTimestamp();
                    using var input = File.OpenRead(file);
                    using var stream = new GZipStream(input, CompressionMode.Decompress);
                    var bytes = new byte[(2 << 20) + 1024];
                    int n = stream.ReadAtLeast(bytes, bytes.Length, throwOnEndOfStream: false);
                    List<YDocument> docs;
                    fixed (byte* p = bytes) docs = YBinary.DecodeDocuments(p, n);
                    if (Environment.CurrentManagedThreadId == main)
                    {
                        decodeEnd = Stopwatch.GetTimestamp();
                        prep += decodeEnd - start;
                    }
                    else
                    {
                        worker += Stopwatch.GetTimestamp() - start;
                        workerBytes += GC.GetAllocatedBytesForCurrentThread() - allocated;
                    }
                    return docs;
                };
                foreach (string api in new[] { "resources", "single", "all", "sub" })
                for (int sample = -4; sample < 24; sample++)
                {
                    AssetDatabaseRuntime.Clear();
                    var b = new AssetBundle { m_NativeId = 111, m_AssetFile = FileName };
                    b.m_Files.Add(FileName);
                    b.m_Container.Add(("assets/sample.mat", 0, 0, 42));
                    BundleFiles.Register(b, FileName);
                    foreach (string cache in new[] { "cold", "warm" })
                    {
                        prep = worker = workerBytes = callback = decodeEnd = 0;
                        long alloc = GC.GetAllocatedBytesForCurrentThread();
                        long start = Stopwatch.GetTimestamp();
                        ResourceRequest op = api switch
                        {
                            "resources" => Resources.LoadAsync<Material>("sample"),
                            "single" => b.LoadAssetAsync<Material>("sample"),
                            "all" => b.LoadAllAssetsAsync<Material>(),
                            _ => b.LoadAssetWithSubAssetsAsync<Material>("sample")
                        };
                        long returned = Stopwatch.GetTimestamp();
                        long a = GC.GetAllocatedBytesForCurrentThread();
                        op.completed += onDone;
                        long pump = 0, integration = 0;
                        while (callback == 0)
                        {
                            long frame = Stopwatch.GetTimestamp();
                            Time.s_FrameCount++;
                            SceneManagerInternal.PreparePending();
                            SceneManagerInternal.ProcessPending();
                            tick();
                            integration = Stopwatch.GetTimestamp() - frame;
                            pump += integration;
                            if (callback == 0) Thread.Sleep(1);
                            if (Stopwatch.GetElapsedTime(start).TotalSeconds > 10) throw new TimeoutException();
                        }
                        long end = GC.GetAllocatedBytesForCurrentThread();
                        if (decodeEnd != 0) integration = returned - decodeEnd;
                        Assert.IsType<Material>(op.asset);
                        if (sample >= 0)
                            log.WriteLine(FormattableString.Invariant($"{api},{cache},{Us(returned-start):F3},{Us(returned-start+pump):F3},{Us(prep):F3},{Us(worker):F3},{Us(integration):F3},{Us(callback-start):F3},{a-alloc},{end-a},{workerBytes}"));
                    }
                    BundleFiles.Unregister(FileName, true);
                }
            }
            finally
            {
                SceneManagerInternal.ResetPending();
                AssetDatabaseRuntime.Clear();
                BundleFiles.Unregister(FileName, true);
                (Native.DocumentLoaderOverride, Resources.PackedFinder, AssetDatabaseRuntime.InfoOverride,
                    EditorSession.IsPlaying, Time.s_FrameCount) = prev;
            }
        }
    }
}

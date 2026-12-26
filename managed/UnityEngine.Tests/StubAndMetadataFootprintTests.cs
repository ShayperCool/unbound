using System;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Text;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class StubAndMetadataFootprintTests
    {
        sealed class OuterStubHost<T>
        {
            internal sealed class InnerHost<U>
            {
                [MethodImpl(MethodImplOptions.NoInlining)]
                internal InnerHost() => Stubs.NotImplemented();

                [MethodImpl(MethodImplOptions.NoInlining)]
                internal void Ping() => Stubs.NotImplemented();

                internal int Count
                {
                    [MethodImpl(MethodImplOptions.NoInlining)]
                    get { Stubs.NotImplemented(); return 0; }
                }

                internal int this[int index]
                {
                    [MethodImpl(MethodImplOptions.NoInlining)]
                    get { Stubs.NotImplemented(); return 0; }
                }

                internal event Action Changed
                {
                    [MethodImpl(MethodImplOptions.NoInlining)]
                    add { Stubs.NotImplemented(); }
                    remove { }
                }
            }
        }

        [Fact]
        public void ZeroArgStubsNotImplementedResolvesExactMemberNames()
        {
            const string prefix = "UnityEngine.Tests.StubAndMetadataFootprintTests.OuterStubHost<T>.InnerHost<U>.";
            string[] expected =
            {
                prefix + "ctor",
                prefix + "Ping",
                prefix + "Count",
                prefix + "this[]",
                prefix + "Changed",
            };
            foreach (var key in expected) Stubs.Forget(key);

            var host = new OuterStubHost<int>.InnerHost<string>();
            host.Ping();
            _ = host.Count;
            _ = host[0];
            host.Changed += () => { };

            var hits = Stubs.HitReport().ToDictionary(k => k.Key, v => v.Value, StringComparer.Ordinal);
            foreach (var key in expected)
            {
                Assert.True(hits.TryGetValue(key, out int count) && count >= 1, $"Missing expected stub hit '{key}'");
                Stubs.Forget(key);
            }
        }

        [Fact]
        public void ReaderFieldsMetadataIsCompressedAndRoundTrips()
        {
            var meta = typeof(GameObject).Assembly
                .GetCustomAttributes<AssemblyMetadataAttribute>()
                .FirstOrDefault(a => a.Key == "Unbound.ReaderFields");
            Assert.NotNull(meta);
            Assert.StartsWith("br:", meta.Value, StringComparison.Ordinal);
            // Uncompressed ReaderFields JSON exceeds 1.2 MB; compressed payload stays compact.
            Assert.True(meta.Value.Length < 200_000, $"Expected compact ReaderFields payload, got {meta.Value.Length} chars");

            string decoded = ReaderFieldSchema.DecodePayload(meta.Value);
            Assert.StartsWith("{", decoded, StringComparison.Ordinal);
            Assert.Contains("UnityEngine.Transform.ReadSerialized", decoded, StringComparison.Ordinal);

            // Backward compatibility: raw JSON and deflate-prefixed payloads still decode cleanly.
            const string sample = "{\"A.B#1\":{\"reads\":[\"@0\"],\"returns\":[]}}";
            Assert.Equal(sample, ReaderFieldSchema.DecodePayload(sample));

            byte[] utf8 = Encoding.UTF8.GetBytes(sample);
            using var ms = new MemoryStream();
            using (var ds = new DeflateStream(ms, System.IO.Compression.CompressionLevel.Optimal, leaveOpen: true))
                ds.Write(utf8, 0, utf8.Length);
            string deflatePayload = "deflate:" + Convert.ToBase64String(ms.ToArray());
            Assert.Equal(sample, ReaderFieldSchema.DecodePayload(deflatePayload));

            // ReaderFieldSchema runtime lookup works end-to-end on the compressed assembly metadata.
            var fields = ReaderFieldSchema.Fields(typeof(Transform), "ReadSerialized", 2);
            Assert.Contains("km_LocalPosition", fields);
        }
    }
}

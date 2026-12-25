using System;
using System.Buffers.Binary;
using System.Collections.Generic;
using System.IO;
using System.Text;
using Unbound.Runtime;
using Unbound.StandaloneHost;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    public class StandaloneHostTests
    {
        [Fact]
        public void BootBinReaderDecodesPrimitivesAndRejectsTruncatedOrBadMagic()
        {
            using var ms = new MemoryStream();
            using (var bw = new BinaryWriter(ms, Encoding.UTF8, leaveOpen: true))
            {
                bw.Write((byte)'U');
                bw.Write((byte)'B');
                bw.Write((byte)'C');
                bw.Write((byte)'1');
                bw.Write(3u);
                bw.Write((byte)1);
                bw.Write(-42);
                bw.Write(0x123456789ABCDEF0L);
                bw.Write(1.5f);
                bw.Write(2.25d);
                byte[] utf8 = Encoding.UTF8.GetBytes("hello");
                bw.Write((uint)utf8.Length);
                bw.Write(utf8);
                bw.Write((byte)0); // null opt str
                bw.Write((byte)1); // non-null opt str
                bw.Write((uint)utf8.Length);
                bw.Write(utf8);
            }

            byte[] buf = ms.ToArray();
            var r = BootBinReader.OpenWithMagic(buf, (byte)'U', (byte)'B', (byte)'C', (byte)'1', "test UBC1", out uint ver);
            Assert.Equal(3u, ver);
            Assert.True(r.ReadBool());
            Assert.Equal(-42, r.ReadI32());
            Assert.Equal(0x123456789ABCDEF0L, r.ReadI64());
            Assert.Equal(1.5f, r.ReadF32());
            Assert.Equal(2.25d, r.ReadF64());
            Assert.Equal("hello", r.ReadStr());
            Assert.Null(r.ReadOptStr());
            Assert.Equal("hello", r.ReadOptStr());

            Assert.Throws<InvalidDataException>(() =>
            {
                var truncated = new BootBinReader(buf.AsSpan(0, 2), "test");
                truncated.ReadI32();
            });
            Assert.Throws<InvalidDataException>(() =>
            {
                BootBinReader.OpenWithMagic(new byte[] { 0, 1, 2, 3, 4, 5, 6, 7 }, (byte)'U', (byte)'B', (byte)'C', (byte)'1', "test", out _);
            });
            Assert.Throws<InvalidDataException>(() =>
            {
                // Corrupted int.MaxValue string length at non-zero offset must throw InvalidDataException, not overflow.
                byte[] badLen = { 0x01, 0xFF, 0xFF, 0xFF, 0x7F };
                var overflowReader = new BootBinReader(badLen, "test");
                Assert.Equal(1, overflowReader.ReadU8());
                overflowReader.ReadStr();
            });
        }

        [Fact]
        public void PackedShaderRegistryResolvesGuidsAppliesHeadersAndSupportsComputeFallback()
        {
            var prevLookup = BuiltinShaders.PackedSourceLookup;
            AssetDatabaseRuntime.Importers.TryGetValue("shader", out var prevShaderImporter);
            AssetDatabaseRuntime.Importers.TryGetValue("compute", out var prevComputeImporter);

            string tmpCompute = Path.Combine(Path.GetTempPath(), $"unbound_sh_test_{Guid.NewGuid():N}.compute");
            try
            {
                const string header =
                    "Shader \"Custom/PackedTest\" {\n" +
                    "Properties { _CustomScale (\"Scale\", Float) = 2.0 }\n" +
                    "SubShader { Tags { \"Queue\"=\"Transparent\" } Pass { } }\n" +
                    "}\n";
                PackedShaderRegistry.RegisterImporters(
                    new Dictionary<string, string> { ["abcd1234abcd1234abcd1234abcd1234"] = "Custom/PackedTest" },
                    new Dictionary<string, string> { ["Custom/PackedTest"] = header },
                    allowComputeFileFallback: true);

                Assert.Equal(header, BuiltinShaders.PackedSourceLookup?.Invoke("Custom/PackedTest"));

                var loaded = PackedShaderRegistry.ImportPackedShader(new AssetDatabaseRuntime.AssetInfo
                {
                    Guid = "abcd1234abcd1234abcd1234abcd1234",
                    Path = "Assets/Shaders/Ignored.shader",
                });
                var shader = Assert.IsType<Shader>(loaded.MainObject);
                Assert.Equal("Custom/PackedTest", shader.name);
                Assert.Equal(3000, shader.renderQueue);
                Assert.Same(shader, loaded.Objects[4800000]);
                Assert.Same(shader, loaded.Objects[-6465566751694194690]);
                Assert.True(new Material(shader).HasProperty("_CustomScale"));

                File.WriteAllText(tmpCompute, "#pragma kernel CSMain\n");
                var computeWithFallback = PackedShaderRegistry.ImportPackedComputeShaderWithFileFallback(
                    new AssetDatabaseRuntime.AssetInfo
                    {
                        Guid = "compute_guid_1",
                        Path = "Assets/Sim.compute",
                        File = tmpCompute,
                    });
                var csFallback = Assert.IsType<ComputeShader>(computeWithFallback.MainObject);
                Assert.True(csFallback.HasKernel("CSMain"));

                var computeNoFallback = PackedShaderRegistry.ImportPackedComputeShader(
                    new AssetDatabaseRuntime.AssetInfo
                    {
                        Guid = "compute_guid_2",
                        Path = "Assets/SimNoHeader.compute",
                        File = tmpCompute,
                    });
                var csNoFallback = Assert.IsType<ComputeShader>(computeNoFallback.MainObject);
                Assert.False(csNoFallback.HasKernel("CSMain"));
            }
            finally
            {
                if (File.Exists(tmpCompute)) File.Delete(tmpCompute);
                PackedShaderRegistry.Reset();
                BuiltinShaders.PackedSourceLookup = prevLookup;
                if (prevShaderImporter != null) AssetDatabaseRuntime.Importers["shader"] = prevShaderImporter;
                if (prevComputeImporter != null) AssetDatabaseRuntime.Importers["compute"] = prevComputeImporter;
            }
        }

        [Fact]
        public void DefaultInputAxesPreservePlatformSubmitCancelDefaults()
        {
            var androidAxes = StandaloneHostRuntime.CreateDefaultInputAxes(submitAltPositive: "space", cancelAltPositive: "");
            var iosAxes = StandaloneHostRuntime.CreateDefaultInputAxes(submitAltPositive: "joystick button 0", cancelAltPositive: "joystick button 1");

            Assert.Equal(11, androidAxes.Length);
            Assert.Equal(11, iosAxes.Length);
            Assert.Equal("space", androidAxes[9].AltPositive);
            Assert.Equal("", androidAxes[10].AltPositive);
            Assert.Equal("joystick button 0", iosAxes[9].AltPositive);
            Assert.Equal("joystick button 1", iosAxes[10].AltPositive);
        }

        [Fact]
        public void SeedBuiltinResourcesFromJsonPopulatesTables()
        {
            const long fid = 999888777L;
            const string path = "UnboundTestBuiltin.mat";
            const int cls = 21;
            try
            {
                bool seeded = StandaloneHostRuntime.SeedBuiltinResourcesFromJson(
                    "{\"extra\":{\"999888777\":{\"name\":\"TestExtraMat\",\"class\":21,\"path\":\"UnboundTestBuiltin.mat\"}}}");
                Assert.True(seeded);
                Assert.Equal("TestExtraMat", BuiltinShaders.ExtraNames[fid]);
                Assert.Equal(cls, BuiltinObjects.ExtraClasses[fid]);
                Assert.Equal(fid, BuiltinResources.ExtraPaths[(path, cls)]);
                Assert.False(StandaloneHostRuntime.SeedBuiltinResourcesFromJson(""));
            }
            finally
            {
                BuiltinShaders.ExtraNames.Remove(fid);
                BuiltinObjects.ExtraClasses.Remove(fid);
                BuiltinResources.ExtraPaths.Remove((path, cls));
            }
        }
    }
}

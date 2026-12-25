using System;
using System.IO;
using System.Reflection.PortableExecutable;
using Mono.Cecil;
using Unbound.Host;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class ReadyToRunStripperTests
    {
        [Fact]
        public void StripDirectory_StripsReadyToRunDllAndCopiesPureIlControlUnchanged()
        {
            string tempDir = Path.Combine(Path.GetTempPath(), $"unbound_r2r_strip_{Guid.NewGuid():N}");
            string srcDir = Path.Combine(tempDir, "src");
            string dstDir = Path.Combine(tempDir, "dst");
            Directory.CreateDirectory(srcDir);
            Directory.CreateDirectory(dstDir);

            try
            {
                // 1. Copy a real R2R BCL assembly (System.Text.Json.dll) from the host runtime.
                string jsonSrc = typeof(System.Text.Json.JsonSerializer).Assembly.Location;
                Assert.True(File.Exists(jsonSrc), "host System.Text.Json.dll should exist on disk");
                string jsonCopy = Path.Combine(srcDir, Path.GetFileName(jsonSrc));
                File.Copy(jsonSrc, jsonCopy, overwrite: true);

                // 2. Control: copy a pure-IL assembly (Unbound.Host.dll) that has no R2R native image.
                string hostSrc = typeof(ReadyToRunStripper).Assembly.Location;
                string hostCopy = Path.Combine(srcDir, Path.GetFileName(hostSrc));
                File.Copy(hostSrc, hostCopy, overwrite: true);
                Assert.False(ReadyToRunStripper.HasReadyToRunNativeHeader(hostCopy));

                var report = ReadyToRunStripper.StripDirectory(new StripReadyToRunRequest
                {
                    SourceDir = srcDir,
                    OutputDir = dstDir,
                });

                Assert.Equal(0, report.Failed);

                string outHost = Path.Combine(dstDir, Path.GetFileName(hostSrc));
                Assert.Equal(File.ReadAllBytes(hostCopy), File.ReadAllBytes(outHost));

                string outJson = Path.Combine(dstDir, Path.GetFileName(jsonSrc));
                Assert.True(File.Exists(outJson));
                if (ReadyToRunStripper.HasReadyToRunNativeHeader(jsonCopy))
                {
                    Assert.Equal(1, report.Stripped);
                    Assert.Equal(1, report.Copied);
                    Assert.False(ReadyToRunStripper.HasReadyToRunNativeHeader(outJson));
                    Assert.True(
                        new FileInfo(outJson).Length < new FileInfo(jsonCopy).Length,
                        "R2R-stripped BCL assembly should be smaller than its R2R input");
                    Assert.True(report.BytesAfter < report.BytesBefore);

                    // Verify IL/metadata and public types remain intact and readable.
                    using var asm = AssemblyDefinition.ReadAssembly(outJson);
                    Assert.NotNull(asm.MainModule.GetType("System.Text.Json.JsonSerializer"));
                    using var fs = File.OpenRead(outJson);
                    using var pe = new PEReader(fs);
                    Assert.NotNull(pe.PEHeaders.CorHeader);
                    Assert.Equal(0, pe.PEHeaders.CorHeader!.ManagedNativeHeaderDirectory.Size);
                }

                // 3. Control: ExcludeNames preserves R2R native image verbatim (case-insensitive).
                string dstExcluded = Path.Combine(tempDir, "dst_excl");
                var exclReport = ReadyToRunStripper.StripDirectory(new StripReadyToRunRequest
                {
                    SourceDir = srcDir,
                    OutputDir = dstExcluded,
                    ExcludeNames = new System.Collections.Generic.List<string>
                    {
                        Path.GetFileName(jsonSrc).ToUpperInvariant(),
                    },
                });
                Assert.Equal(0, exclReport.Failed);
                Assert.Equal(0, exclReport.Stripped);
                Assert.Equal(2, exclReport.Copied);
                Assert.Equal(
                    File.ReadAllBytes(jsonCopy),
                    File.ReadAllBytes(Path.Combine(dstExcluded, Path.GetFileName(jsonSrc))));
            }
            finally
            {
                try { Directory.Delete(tempDir, recursive: true); } catch { }
            }
        }
    }
}

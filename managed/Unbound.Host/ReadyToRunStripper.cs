using System;
using System.IO;
using System.Reflection.PortableExecutable;
using System.Threading;
using System.Threading.Tasks;
using Mono.Cecil;

namespace Unbound.Host;

internal sealed class StripReadyToRunRequest
{
    public string SourceDir { get; set; } = string.Empty;
    public string OutputDir { get; set; } = string.Empty;
    /// <summary>Optional case-insensitive DLL file names to copy verbatim (keeping their R2R image).</summary>
    public System.Collections.Generic.List<string>? ExcludeNames { get; set; }
    /// <summary>When true, excluded DLLs are skipped instead of copied into <see cref="OutputDir"/>.</summary>
    public bool SkipExcludedCopies { get; set; }
}

internal sealed class StripReadyToRunReport
{
    public int Stripped { get; set; }
    public int Copied { get; set; }
    public int Failed { get; set; }
    public long BytesBefore { get; set; }
    public long BytesAfter { get; set; }
}

/// <summary>
/// Rewrites ReadyToRun (R2R) .NET CoreCLR shared-framework assemblies into compact AnyCPU IL-only
/// assemblies for desktop standalone builds, preserving 100% of IL, metadata, type forwarders,
/// attributes, embedded resources, and runtime reflection compatibility while removing ~36 MB of
/// precompiled native R2R machine code.
/// </summary>
internal static class ReadyToRunStripper
{
    public static StripReadyToRunReport StripDirectory(StripReadyToRunRequest request)
    {
        if (string.IsNullOrWhiteSpace(request.SourceDir) || !Directory.Exists(request.SourceDir))
            throw new DirectoryNotFoundException($"Source directory not found: {request.SourceDir}");
        if (string.IsNullOrWhiteSpace(request.OutputDir))
            throw new ArgumentException("OutputDir must not be empty");

        Directory.CreateDirectory(request.OutputDir);
        string srcFull = Path.TrimEndingDirectorySeparator(Path.GetFullPath(request.SourceDir));
        string dstFull = Path.TrimEndingDirectorySeparator(Path.GetFullPath(request.OutputDir));
        var pathComparison = OperatingSystem.IsWindows() || OperatingSystem.IsMacOS()
            ? StringComparison.OrdinalIgnoreCase
            : StringComparison.Ordinal;
        bool inPlace = string.Equals(srcFull, dstFull, pathComparison);

        string[] files = Directory.GetFiles(srcFull, "*.dll");
        Array.Sort(files, StringComparer.OrdinalIgnoreCase);

        var excluded = request.ExcludeNames is { Count: > 0 }
            ? new System.Collections.Generic.HashSet<string>(request.ExcludeNames, StringComparer.OrdinalIgnoreCase)
            : null;

        int stripped = 0;
        int copied = 0;
        int failed = 0;
        long bytesBefore = 0;
        long bytesAfter = 0;

        Parallel.ForEach(files, file =>
        {
            string name = Path.GetFileName(file);
            string dst = Path.Combine(dstFull, name);
            long sz = new FileInfo(file).Length;
            Interlocked.Add(ref bytesBefore, sz);

            if (excluded != null && excluded.Contains(name))
            {
                if (!inPlace && !request.SkipExcludedCopies)
                    File.Copy(file, dst, overwrite: true);
                Interlocked.Add(ref bytesAfter, sz);
                Interlocked.Increment(ref copied);
                return;
            }

            if (!HasReadyToRunNativeHeader(file))
            {
                if (!inPlace)
                    File.Copy(file, dst, overwrite: true);
                Interlocked.Add(ref bytesAfter, sz);
                Interlocked.Increment(ref copied);
                return;
            }

            string tmp = dst + $".r2r.{Environment.ProcessId}.{Environment.CurrentManagedThreadId}.tmp";
            try
            {
                using var resolver = new DefaultAssemblyResolver();
                resolver.AddSearchDirectory(srcFull);
                var rp = new ReaderParameters
                {
                    AssemblyResolver = resolver,
                    InMemory = true,
                    ReadingMode = ReadingMode.Immediate,
                };
                using var asm = AssemblyDefinition.ReadAssembly(file, rp);
                asm.MainModule.Attributes = ModuleAttributes.ILOnly;
                asm.MainModule.Architecture = TargetArchitecture.I386;
                asm.Write(tmp, new WriterParameters());

                long newSz = new FileInfo(tmp).Length;
                if (newSz > 0 && newSz < sz)
                {
                    File.Move(tmp, dst, overwrite: true);
                    Interlocked.Add(ref bytesAfter, newSz);
                    Interlocked.Increment(ref stripped);
                }
                else
                {
                    File.Delete(tmp);
                    if (!inPlace)
                        File.Copy(file, dst, overwrite: true);
                    Interlocked.Add(ref bytesAfter, sz);
                    Interlocked.Increment(ref copied);
                }
            }
            catch
            {
                try { if (File.Exists(tmp)) File.Delete(tmp); } catch { }
                if (!inPlace)
                    File.Copy(file, dst, overwrite: true);
                Interlocked.Add(ref bytesAfter, sz);
                Interlocked.Increment(ref failed);
            }
        });

        return new StripReadyToRunReport
        {
            Stripped = stripped,
            Copied = copied,
            Failed = failed,
            BytesBefore = bytesBefore,
            BytesAfter = bytesAfter,
        };
    }

    internal static bool HasReadyToRunNativeHeader(string path)
    {
        try
        {
            using var fs = File.OpenRead(path);
            using var pe = new PEReader(fs);
            var cor = pe.PEHeaders.CorHeader;
            return cor != null && cor.ManagedNativeHeaderDirectory.Size > 0;
        }
        catch
        {
            return false;
        }
    }
}

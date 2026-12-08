using System;
using System.IO;
using System.Linq;
using Unbound.Compiler;
using Xunit;

namespace Unbound.ApiTools.Tests;

public class CompilerRetentionTests
{
    static CompileRequest MakeDependencyChainRequest(string root, int assemblyCount)
    {
        var request = new CompileRequest
        {
            CacheDir = Path.Combine(root, "cache"),
            LanguageVersion = "latest",
        };
        request.BclReferences.AddRange(
            ((string)AppContext.GetData("TRUSTED_PLATFORM_ASSEMBLIES")!).Split(Path.PathSeparator));

        for (int i = 0; i < assemblyCount; i++)
        {
            var src = Path.Combine(root, $"Asm{i}.cs");
            string body = i == 0
                ? "public static class C0 { public static int Value() => 1; }"
                : $"public static class C{i} {{ public static int Value() => C{i - 1}.Value() + 1; }}";
            File.WriteAllText(src, body);
            var spec = new AssemblySpec { Name = $"Asm{i}", Sources = { src } };
            if (i > 0) spec.References.Add($"Asm{i - 1}");
            request.Assemblies.Add(spec);
        }
        return request;
    }

    [Fact]
    public void CompileReleasesTransientRoslynObjectsAndSupportsIncrementalAndCurrentCompilation()
    {
        var root = TestAssemblies.TempDir();
        try
        {
            var request = MakeDependencyChainRequest(root, 8);
            var service = new CompilerService();

            // Cold compile: all 8 assemblies compile across dependency chain.
            var cold = service.Compile(request);
            Assert.Equal(8, cold.Compiled);
            Assert.Equal(0, cold.Failed);

            // All heavy Roslyn objects (CSharpCompilation, Generated, Generators, SyntaxTrees,
            // MetadataImageReference, FileReferences) must be released immediately after Compile().
            var statsAfterCold = service.GetRetentionStats();
            Assert.Equal(0, statsAfterCold.Compilations);
            Assert.Equal(0, statsAfterCold.SyntaxTrees);
            Assert.Equal(0, statsAfterCold.Interfaces);
            Assert.Equal(0, statsAfterCold.FileReferences);
            Assert.Equal(8, statsAfterCold.CachedSources);

            // ReleaseStartupCaches drops SourceFile stamp/path caches too while keeping Keys/Results.
            service.ReleaseStartupCaches();
            var statsAfterRelease = service.GetRetentionStats();
            Assert.Equal(0, statsAfterRelease.Compilations);
            Assert.Equal(0, statsAfterRelease.SyntaxTrees);
            Assert.Equal(0, statsAfterRelease.Interfaces);
            Assert.Equal(0, statsAfterRelease.FileReferences);
            Assert.Equal(0, statsAfterRelease.CachedSources);

            // Incremental recompile after ReleaseStartupCaches still reports all assemblies unchanged
            // (preserving CompilationPipeline event semantics) and retains no Roslyn objects.
            var unchanged = service.Compile(request);
            Assert.Equal(0, unchanged.Compiled);
            Assert.Equal(0, unchanged.Cached);
            Assert.Equal(0, unchanged.Failed);
            Assert.All(unchanged.Assemblies, a => Assert.Equal("unchanged", a.Status));
            Assert.Equal(0, service.GetRetentionStats().Interfaces);
            Assert.Equal(0, service.GetRetentionStats().FileReferences);

            // Editing a leaf assembly's body recompiles only that leaf (lazily loading its
            // dependency's .ref.dll from disk) and releases transient state again.
            var leafPath = request.Assemblies[^1].Sources[0];
            File.WriteAllText(leafPath, "public static class C7 { public static int Value() => C6.Value() + 42; }");
            var edited = service.Compile(request);
            Assert.Equal(1, edited.Compiled);
            Assert.Equal(0, edited.Failed);
            Assert.Equal("compiled", edited.Assemblies[^1].Status);
            for (int i = 0; i < edited.Assemblies.Count - 1; i++)
                Assert.Equal("unchanged", edited.Assemblies[i].Status);
            Assert.Equal(0, service.GetRetentionStats().Compilations);
            Assert.Equal(0, service.GetRetentionStats().Interfaces);

            // CurrentCompilation still works cleanly even immediately after ReleaseStartupCaches().
            service.ReleaseStartupCaches();
            var (compilation, refs) = service.CurrentCompilation(request.Assemblies[^1], request);
            Assert.NotNull(compilation);
            Assert.NotEmpty(refs);
            Assert.Empty(compilation!.GetDiagnostics().Where(d => d.Severity == Microsoft.CodeAnalysis.DiagnosticSeverity.Error));

            // Explicit ReleaseMemory() clears the compilation built by CurrentCompilation().
            service.ReleaseMemory();
            Assert.Equal(0, service.GetRetentionStats().Compilations);
            Assert.Equal(0, service.GetRetentionStats().Interfaces);
            Assert.Equal(0, service.GetRetentionStats().FileReferences);
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    [Fact]
    public void WarmDiskCacheHitLoadsNoMetadataReferences()
    {
        var root = TestAssemblies.TempDir();
        try
        {
            var request = MakeDependencyChainRequest(root, 4);
            var coldService = new CompilerService();
            Assert.Equal(4, coldService.Compile(request).Compiled);

            // Fresh CompilerService simulating a warm engine start with all outputs cached on disk.
            var warmService = new CompilerService();
            var warm = warmService.Compile(request);
            Assert.Equal(0, warm.Compiled);
            Assert.Equal(4, warm.Cached);
            Assert.Equal(0, warm.Failed);

            var stats = warmService.GetRetentionStats();
            Assert.Equal(0, stats.Compilations);
            Assert.Equal(0, stats.SyntaxTrees);
            Assert.Equal(0, stats.Interfaces);
            Assert.Equal(0, stats.FileReferences);
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }
}

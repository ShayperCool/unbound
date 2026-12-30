using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Runtime.CompilerServices;
using System.Runtime.Loader;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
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

    [Fact]
    public void MidChainApiEditAndPurgedRefDllRecoverCleanlyAfterReleaseStartupCaches()
    {
        var root = TestAssemblies.TempDir();
        try
        {
            var request = MakeDependencyChainRequest(root, 4);
            var service = new CompilerService();
            var initial = service.Compile(request);
            Assert.Equal(4, initial.Compiled);
            Assert.Equal(0, initial.Failed);

            service.ReleaseStartupCaches();

            // Edit Asm1's public surface: Asm0 stays unchanged, Asm1 recompiles (loading Asm0's
            // .ref.dll lazily), and Asm2+Asm3 recompile against Asm1's updated public surface.
            File.WriteAllText(request.Assemblies[1].Sources[0],
                "public static class C1 { public static int Value() => C0.Value() + 1; public static int Extra() => 99; }");
            var apiChange = service.Compile(request);
            Assert.Equal(0, apiChange.Failed);
            Assert.Equal("unchanged", apiChange.Assemblies[0].Status);
            Assert.Equal("compiled", apiChange.Assemblies[1].Status);
            Assert.Equal("compiled", apiChange.Assemblies[2].Status);
            Assert.Equal(0, service.GetRetentionStats().Compilations);
            Assert.Equal(0, service.GetRetentionStats().Interfaces);

            // Control: if Asm0's .ref.dll is manually deleted on disk, the unchanged fast path
            // detects the missing .ref.dll and rebuilds Asm0 cleanly instead of failing later.
            var asm0RefDll = Path.ChangeExtension(apiChange.Assemblies[0].Dll!, null) + ".ref.dll";
            Assert.True(File.Exists(asm0RefDll));
            File.Delete(asm0RefDll);
            var recovered = service.Compile(request);
            Assert.Equal(0, recovered.Failed);
            Assert.Equal("compiled", recovered.Assemblies[0].Status);
            Assert.True(File.Exists(asm0RefDll));
            Assert.Equal(0, service.GetRetentionStats().Compilations);
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    [Fact]
    public void PersistentFileHashCacheReusesWarmHashesAndInvalidatesOnEditOrCorruption()
    {
        var root = TestAssemblies.TempDir();
        try
        {
            var request = MakeDependencyChainRequest(root, 4);
            var cacheFile = Path.Combine(request.CacheDir, "file-hashes-v2.bin");
            Assert.False(File.Exists(cacheFile));

            // Backdate source files past the 2-second racy-mtime margin so after cold compile and
            // backdating produced .ref.dlls, warm runs hit the persisted cache cleanly.
            var aged = DateTime.UtcNow.AddSeconds(-30);
            foreach (var asm in request.Assemblies)
                foreach (var src in asm.Sources)
                    File.SetLastWriteTimeUtc(src, aged);

            // Cold compile populates the persistent file-hash cache.
            var cold = new CompilerService().Compile(request);
            Assert.Equal(4, cold.Compiled);
            Assert.Equal(0, cold.Failed);
            Assert.True(File.Exists(cacheFile));

            // Freshly produced outputs (.dll/.ref.dll) are within the 2-second racy-mtime window,
            // so a same-tick, same-length edit on a freshly written source still triggers a recompile.
            var leafPath = request.Assemblies[^1].Sources[0];
            var now = DateTime.UtcNow;
            File.WriteAllText(leafPath, "public static class C3 { public static int Value() => C2.Value() + 10; }");
            File.SetLastWriteTimeUtc(leafPath, now);
            var racyFirst = new CompilerService().Compile(request);
            Assert.Equal(1, racyFirst.Compiled);
            Assert.Equal(0, racyFirst.Failed);

            // Same-length, identical-mtime overwrite while within the racy window must NOT serve a stale hash.
            File.WriteAllText(leafPath, "public static class C3 { public static int Value() => C2.Value() + 20; }");
            File.SetLastWriteTimeUtc(leafPath, now);
            var racySecond = new CompilerService().Compile(request);
            Assert.Equal(1, racySecond.Compiled);
            Assert.Equal(0, racySecond.Failed);

            // Once all inputs/outputs are aged past the 2-second racy window and re-recorded, a
            // subsequent fresh CompilerService hits the persisted cache without rewriting it.
            foreach (var file in Directory.GetFiles(root, "*", SearchOption.AllDirectories))
                if (!string.Equals(file, cacheFile, StringComparison.Ordinal))
                    File.SetLastWriteTimeUtc(file, aged);
            var settle = new CompilerService().Compile(request);
            Assert.Equal(0, settle.Compiled);
            Assert.Equal(4, settle.Cached);
            var settledCacheWriteUtc = File.GetLastWriteTimeUtc(cacheFile);

            var warm = new CompilerService().Compile(request);
            Assert.Equal(0, warm.Compiled);
            Assert.Equal(4, warm.Cached);
            Assert.Equal(0, warm.Failed);
            Assert.Equal(settledCacheWriteUtc, File.GetLastWriteTimeUtc(cacheFile));

            // Editing a source file invalidates its stamp and recompiles only affected assemblies.
            File.WriteAllText(leafPath, "public static class C3 { public static int Value() => C2.Value() + 77; }");
            var edited = new CompilerService().Compile(request);
            Assert.Equal(1, edited.Compiled);
            Assert.Equal(3, edited.Cached);
            Assert.Equal(0, edited.Failed);

            // Corrupting the cache file with an invalid 7-bit string length (FormatException) and
            // with trailing bytes must both recover cleanly without failing compilation.
            var badVarint = new byte[29];
            BitConverter.GetBytes(0x31434855u).CopyTo(badVarint, 0); // "UHC1"
            BitConverter.GetBytes(2).CopyTo(badVarint, 4);           // FormatVersion = 2
            BitConverter.GetBytes(DateTime.UtcNow.Ticks).CopyTo(badVarint, 8);
            BitConverter.GetBytes(1).CopyTo(badVarint, 16);          // count = 1
            badVarint[20] = 0xFF; badVarint[21] = 0xFF; badVarint[22] = 0xFF;
            badVarint[23] = 0xFF; badVarint[24] = 0xFF;              // invalid 7-bit Int32
            File.WriteAllBytes(cacheFile, badVarint);
            var recoveredVarint = new CompilerService().Compile(request);
            Assert.Equal(0, recoveredVarint.Compiled);
            Assert.Equal(4, recoveredVarint.Cached);
            Assert.Equal(0, recoveredVarint.Failed);

            // Append trailing garbage bytes to a valid cache file and verify clean recovery.
            using (var append = new FileStream(cacheFile, FileMode.Append, FileAccess.Write))
                append.Write(new byte[] { 0xDE, 0xAD, 0xBE, 0xEF });
            var recoveredTrailing = new CompilerService().Compile(request);
            Assert.Equal(0, recoveredTrailing.Compiled);
            Assert.Equal(4, recoveredTrailing.Cached);
            Assert.Equal(0, recoveredTrailing.Failed);
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    [Fact]
    public void PluginMtimeRewriteWithIdenticalBytesKeepsCompileCacheHitAndRealChangeRecompiles()
    {
        var root = TestAssemblies.TempDir();
        try
        {
            var bclRefs = ((string)AppContext.GetData("TRUSTED_PLATFORM_ASSEMBLIES")!).Split(Path.PathSeparator);

            // Emit a real precompiled plugin DLL to act as an auto-referenced plugin.
            string CompilePlugin(string sourceCode, string outputPath)
            {
                var pluginReq = new CompileRequest
                {
                    CacheDir = Path.Combine(root, "plugin-build-cache"),
                    LanguageVersion = "latest",
                };
                pluginReq.BclReferences.AddRange(bclRefs);
                var pluginSrc = Path.Combine(root, "PluginSrc.cs");
                File.WriteAllText(pluginSrc, sourceCode);
                pluginReq.Assemblies.Add(new AssemblySpec { Name = "SamplePlugin", Sources = { pluginSrc } });
                var res = new CompilerService().Compile(pluginReq);
                Assert.Equal(0, res.Failed);
                File.Copy(res.Assemblies[0].Dll!, outputPath, overwrite: true);
                return outputPath;
            }

            var pluginDir = Path.Combine(root, "Plugins");
            Directory.CreateDirectory(pluginDir);
            var pluginDll = CompilePlugin(
                "public static class SamplePluginApi { public const int Version = 1; }",
                Path.Combine(pluginDir, "SamplePlugin.dll"));

            var libSrc = Path.Combine(root, "Lib.cs");
            var appSrc = Path.Combine(root, "App.cs");
            File.WriteAllText(libSrc, "public static class Lib { public static int V() => SamplePluginApi.Version; }");
            File.WriteAllText(appSrc, "#if FEATURE_X\npublic static class App { public static int V() => Lib.V() + 100; }\n#else\npublic static class App { public static int V() => Lib.V() + 1; }\n#endif\n");

            CompileRequest MakeRequest(params string[] defines)
            {
                var req = new CompileRequest
                {
                    CacheDir = Path.Combine(root, "cache"),
                    LanguageVersion = "latest",
                };
                req.BclReferences.AddRange(bclRefs);
                var libSpec = new AssemblySpec { Name = "Lib", Sources = { libSrc }, Plugins = { pluginDll } };
                var appSpec = new AssemblySpec { Name = "App", Sources = { appSrc }, References = { "Lib" }, Plugins = { pluginDll } };
                libSpec.Defines.AddRange(defines);
                appSpec.Defines.AddRange(defines);
                req.Assemblies.Add(libSpec);
                req.Assemblies.Add(appSpec);
                return req;
            }

            var cold = new CompilerService().Compile(MakeRequest());
            Assert.Equal(2, cold.Compiled);
            Assert.Equal(0, cold.Cached);
            Assert.Equal(0, cold.Failed);

            // Rewrite the plugin DLL with identical bytes and a fresh mtime (as an installer
            // script re-extracting bundled plugin DLLs during startup does): warm boot must hit
            // the cache for all dependent assemblies with zero recompiles.
            var identicalBytes = File.ReadAllBytes(pluginDll);
            File.WriteAllBytes(pluginDll, identicalBytes);
            File.SetLastWriteTimeUtc(pluginDll, DateTime.UtcNow.AddSeconds(5));
            var afterIdenticalRewrite = new CompilerService().Compile(MakeRequest());
            Assert.Equal(0, afterIdenticalRewrite.Compiled);
            Assert.Equal(2, afterIdenticalRewrite.Cached);
            Assert.Equal(0, afterIdenticalRewrite.Failed);

            // Negative control 1: modifying the plugin DLL's actual bytes (even with identical
            // mtime inside the racy window) must invalidate and recompile dependent assemblies.
            var fixedStamp = DateTime.UtcNow;
            CompilePlugin(
                "public static class SamplePluginApi { public const int Version = 2; }",
                pluginDll);
            File.SetLastWriteTimeUtc(pluginDll, fixedStamp);
            var afterPluginChange = new CompilerService().Compile(MakeRequest());
            Assert.Equal(2, afterPluginChange.Compiled);
            Assert.Equal(0, afterPluginChange.Cached);
            Assert.Equal(0, afterPluginChange.Failed);

            // Negative control 2: toggling an evaluated #if define must still recompile the
            // affected assembly while leaving the unaffected assembly cached.
            var afterDefineChange = new CompilerService().Compile(MakeRequest("FEATURE_X"));
            Assert.Equal(1, afterDefineChange.Compiled);
            Assert.Equal(1, afterDefineChange.Cached);
            Assert.Equal(0, afterDefineChange.Failed);
            Assert.Equal("compiled", afterDefineChange.Assemblies.Single(a => a.Name == "App").Status);
            Assert.Equal("cached", afterDefineChange.Assemblies.Single(a => a.Name == "Lib").Status);

            // Cold FileHashCache.HasPersistedEntries must remain false even after GetFileIdentity
            // populates in-memory hashes, and become true only after SaveIfDirty() + Load().
            var freshCacheDir = Path.Combine(root, "fresh-hash-cache");
            var coldCache = FileHashCache.Load(freshCacheDir);
            Assert.False(coldCache.HasPersistedEntries);
            var id = coldCache.GetFileIdentity(pluginDll);
            Assert.StartsWith(pluginDll + "=", id, StringComparison.Ordinal);
            Assert.False(coldCache.HasPersistedEntries);
            coldCache.SaveIfDirty();

            var warmCache = FileHashCache.Load(freshCacheDir);
            Assert.True(warmCache.HasPersistedEntries);
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    [Fact]
    public void FileHashCacheAnchorsRacyCutoffToLoadTimeAcrossSlowCompiles()
    {
        // Regression: SaveIfDirty previously stamped recordedAtTicks with DateTime.UtcNow.Ticks
        // at save time instead of when the cache was opened at compile start. If a compile took
        // > 2 seconds, a file written right as the compile started was falsely marked non-racy,
        // so a same-length, identical-mtime overwrite served a stale hash on the next load.
        var root = TestAssemblies.TempDir();
        try
        {
            var cacheDir = Path.Combine(root, "cache");
            var src = Path.Combine(root, "Leaf.cs");
            var startUtc = DateTime.UtcNow.AddSeconds(-5);
            File.WriteAllText(src, "public class C { public const int V = 10; }");
            File.SetLastWriteTimeUtc(src, startUtc);

            // Simulate a compile that opened the cache at startUtc (same instant as the edit)
            // and saved 5 seconds later (current UtcNow).
            var slowCompile = FileHashCache.Load(cacheDir, openedAtTicks: startUtc.Ticks);
            var h1 = slowCompile.GetHash(src);
            slowCompile.SaveIfDirty();

            // Same-length, identical-mtime overwrite must NOT reuse h1 on the next load.
            File.WriteAllText(src, "public class C { public const int V = 20; }");
            File.SetLastWriteTimeUtc(src, startUtc);
            var nextCompile = FileHashCache.Load(cacheDir);
            var h2 = nextCompile.GetHash(src);
            Assert.NotEqual(h1, h2);

            // Control: after the edit is saved, a fresh cache load reads the updated digest cleanly.
            nextCompile.SaveIfDirty();
            var settled = FileHashCache.Load(cacheDir);
            Assert.Equal(h2, settled.GetHash(src));
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    static List<string> TrustedPlatformAssemblies() =>
        ((string)AppContext.GetData("TRUSTED_PLATFORM_ASSEMBLIES")!)
            .Split(Path.PathSeparator)
            .ToList();

    static string EmitAssembly(string assemblyName, string source, string outputPath, IEnumerable<string>? extraRefs = null)
    {
        var refPaths = TrustedPlatformAssemblies()
            .Append(typeof(Compilation).Assembly.Location)
            .Append(typeof(CSharpCompilation).Assembly.Location);
        if (extraRefs != null)
            refPaths = refPaths.Concat(extraRefs);
        var refs = refPaths.Distinct(StringComparer.Ordinal).Select(p => MetadataReference.CreateFromFile(p));
        var compilation = CSharpCompilation.Create(
            assemblyName,
            new[] { CSharpSyntaxTree.ParseText(source) },
            refs,
            new CSharpCompilationOptions(OutputKind.DynamicallyLinkedLibrary));
        Directory.CreateDirectory(Path.GetDirectoryName(outputPath)!);
        var tmp = outputPath + "." + Guid.NewGuid().ToString("N") + ".tmp";
        var emit = compilation.Emit(tmp);
        Assert.True(emit.Success, string.Join("\n", emit.Diagnostics));
        File.Move(tmp, outputPath, overwrite: true);
        return outputPath;
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    static int InvokeIntMethod(string dllPath, string typeName, string methodName)
    {
        var alc = new AssemblyLoadContext("CompilerRetentionTestEval", isCollectible: true);
        try
        {
            using var fs = File.OpenRead(dllPath);
            var asm = alc.LoadFromStream(fs);
            var type = asm.GetType(typeName, throwOnError: true)!;
            return (int)type.GetMethod(methodName)!.Invoke(null, null)!;
        }
        finally
        {
            alc.Unload();
        }
    }

    static string ConstantGeneratorSource(int value) => $$"""
        using Microsoft.CodeAnalysis;

        [Generator]
        public sealed class ConstantValueGenerator : IIncrementalGenerator
        {
            public void Initialize(IncrementalGeneratorInitializationContext context)
            {
                context.RegisterPostInitializationOutput(ctx =>
                    ctx.AddSource("GeneratedConstant.g.cs", "public static class GeneratedConstant { public const int Value = {{value}}; }"));
            }
        }
        """;

    static CompileRequest MakeGeneratorCompileRequest(string root, string cacheDir, string sourcePath, params string[] analyzers)
    {
        var req = new CompileRequest
        {
            CacheDir = cacheDir,
            LanguageVersion = "latest",
            ProjectPath = root,
            BclReferences = TrustedPlatformAssemblies(),
        };
        var spec = new AssemblySpec
        {
            Name = "GenConsumer",
            Sources = { sourcePath },
            NoEngineReferences = true,
        };
        spec.Analyzers.AddRange(analyzers);
        req.Assemblies.Add(spec);
        return req;
    }

    [Fact]
    public void SourceGeneratorReplacementAtSamePathDoesNotPoisonCacheAndUnloadsOldContext()
    {
        var root = TestAssemblies.TempDir();
        try
        {
            var cacheDir = Path.Combine(root, "cache");
            var genDll = Path.Combine(root, "Analyzers", "SamePathGen.dll");
            var srcPath = Path.Combine(root, "Consumer.cs");
            File.WriteAllText(srcPath, "public static class Consumer { public static int Read() => GeneratedConstant.Value; }");

            [MethodImpl(MethodImplOptions.NoInlining)]
            WeakReference? RunStep1AndGetWeakContext(CompilerService svc)
            {
                EmitAssembly("SamePathGen", ConstantGeneratorSource(1), genDll);
                var snap1 = SourceGenerators.CaptureSnapshot(new[] { genDll });
                var r1 = svc.Compile(MakeGeneratorCompileRequest(root, cacheDir, srcPath, genDll));
                Assert.Equal(0, r1.Failed);
                Assert.Equal("compiled", r1.Assemblies[0].Status);
                Assert.Equal(1, InvokeIntMethod(r1.Assemblies[0].Dll!, "Consumer", "Read"));
                return SourceGenerators.TryGetContextWeakReference(snap1.SnapshotHash);
            }

            var service = new CompilerService();
            var oldContextWeak = RunStep1AndGetWeakContext(service);
            Assert.NotNull(oldContextWeak);
            Assert.True(oldContextWeak!.IsAlive);

            // Control: unchanged generator DLL with a source-only edit must NOT reload the generator ALC.
            int loadsBeforeUnchanged = SourceGenerators.TotalContextLoads;
            File.WriteAllText(srcPath, "public static class Consumer { public static int Read() => GeneratedConstant.Value + 0; }");
            var rUnchangedGen = service.Compile(MakeGeneratorCompileRequest(root, cacheDir, srcPath, genDll));
            Assert.Equal(0, rUnchangedGen.Failed);
            Assert.Equal("compiled", rUnchangedGen.Assemblies[0].Status);
            Assert.Equal(1, InvokeIntMethod(rUnchangedGen.Assemblies[0].Dll!, "Consumer", "Read"));
            Assert.Equal(loadsBeforeUnchanged, SourceGenerators.TotalContextLoads);

            // Replace the generator DLL at the exact same path to emit 2 instead of 1.
            [MethodImpl(MethodImplOptions.NoInlining)]
            void RunStep2(CompilerService svc)
            {
                EmitAssembly("SamePathGen", ConstantGeneratorSource(2), genDll);
                var r2 = svc.Compile(MakeGeneratorCompileRequest(root, cacheDir, srcPath, genDll));
                Assert.Equal(0, r2.Failed);
                Assert.Equal("compiled", r2.Assemblies[0].Status);
                Assert.Equal(2, InvokeIntMethod(r2.Assemblies[0].Dll!, "Consumer", "Read"));
            }

            RunStep2(service);

            // Fresh CompilerService simulating a second process sharing the same disk cache MUST
            // observe 2 (disk cache key was NOT poisoned by stale generator v1).
            var freshService = new CompilerService();
            var rFresh = freshService.Compile(MakeGeneratorCompileRequest(root, cacheDir, srcPath, genDll));
            Assert.Equal(0, rFresh.Failed);
            Assert.Equal("cached", rFresh.Assemblies[0].Status);
            Assert.Equal(2, InvokeIntMethod(rFresh.Assemblies[0].Dll!, "Consumer", "Read"));

            // The superseded v1 generator AssemblyLoadContext must be unloaded and reclaimed by GC.
            for (int i = 0; i < 15 && oldContextWeak.IsAlive; i++)
            {
                GC.Collect();
                GC.WaitForPendingFinalizers();
                GC.Collect();
            }
            Assert.False(oldContextWeak.IsAlive, "Superseded generator AssemblyLoadContext must be reclaimed after replacement.");
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    [Fact]
    public void SourceGeneratorDependencyReplacementInvalidatesCacheAndReloadsFreshDependency()
    {
        var root = TestAssemblies.TempDir();
        try
        {
            var cacheDir = Path.Combine(root, "cache");
            var analyzerDir = Path.Combine(root, "Analyzers");
            var depDll = Path.Combine(analyzerDir, "GenHelperDep.dll");
            var genDll = Path.Combine(analyzerDir, "DepUsingGen.dll");
            var srcPath = Path.Combine(root, "Consumer.cs");
            File.WriteAllText(srcPath, "public static class Consumer { public static int Read() => GeneratedFromDep.Value; }");

            EmitAssembly("GenHelperDep", "public static class GenHelper { public static int GetValue() => 11; }", depDll);
            var genSrc = """
                using Microsoft.CodeAnalysis;

                [Generator]
                public sealed class DepUsingGenerator : IIncrementalGenerator
                {
                    public void Initialize(IncrementalGeneratorInitializationContext context)
                    {
                        context.RegisterPostInitializationOutput(ctx =>
                        {
                            int v = GenHelper.GetValue();
                            ctx.AddSource("GeneratedFromDep.g.cs", $"public static class GeneratedFromDep {{ public const int Value = {v}; }}");
                        });
                    }
                }
                """;
            EmitAssembly("DepUsingGen", genSrc, genDll, new[] { depDll });

            // Pass ONLY genDll (not depDll) to verify transitive local dependency discovery & hashing.
            var service = new CompilerService();
            var r1 = service.Compile(MakeGeneratorCompileRequest(root, cacheDir, srcPath, genDll));
            Assert.Equal(0, r1.Failed);
            Assert.Equal("compiled", r1.Assemblies[0].Status);
            Assert.Equal(11, InvokeIntMethod(r1.Assemblies[0].Dll!, "Consumer", "Read"));

            // Replace ONLY the dependency DLL while leaving DepUsingGen.dll untouched on disk.
            EmitAssembly("GenHelperDep", "public static class GenHelper { public static int GetValue() => 22; }", depDll);

            var r2 = service.Compile(MakeGeneratorCompileRequest(root, cacheDir, srcPath, genDll));
            Assert.Equal(0, r2.Failed);
            Assert.Equal("compiled", r2.Assemblies[0].Status);
            Assert.Equal(22, InvokeIntMethod(r2.Assemblies[0].Dll!, "Consumer", "Read"));

            var fresh = new CompilerService().Compile(MakeGeneratorCompileRequest(root, cacheDir, srcPath, genDll));
            Assert.Equal(0, fresh.Failed);
            Assert.Equal("cached", fresh.Assemblies[0].Status);
            Assert.Equal(22, InvokeIntMethod(fresh.Assemblies[0].Dll!, "Consumer", "Read"));
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    [Fact]
    public void SourceGeneratorsWithSameShortNameInDifferentProjectsStayIsolated()
    {
        var root = TestAssemblies.TempDir();
        try
        {
            var projA = Path.Combine(root, "ProjA");
            var projB = Path.Combine(root, "ProjB");
            var genA = Path.Combine(projA, "SharedShortNameGen.dll");
            var genB = Path.Combine(projB, "SharedShortNameGen.dll");
            var srcA = Path.Combine(projA, "Consumer.cs");
            var srcB = Path.Combine(projB, "Consumer.cs");
            Directory.CreateDirectory(projA);
            Directory.CreateDirectory(projB);
            File.WriteAllText(srcA, "public static class Consumer { public static int Read() => GeneratedConstant.Value; }");
            File.WriteAllText(srcB, "public static class Consumer { public static int Read() => GeneratedConstant.Value; }");

            EmitAssembly("SharedShortNameGen", ConstantGeneratorSource(101), genA);
            EmitAssembly("SharedShortNameGen", ConstantGeneratorSource(202), genB);

            var svcA = new CompilerService();
            var svcB = new CompilerService();

            var resA = svcA.Compile(MakeGeneratorCompileRequest(projA, Path.Combine(projA, "cache"), srcA, genA));
            Assert.Equal(0, resA.Failed);
            Assert.Equal(101, InvokeIntMethod(resA.Assemblies[0].Dll!, "Consumer", "Read"));

            var resB = svcB.Compile(MakeGeneratorCompileRequest(projB, Path.Combine(projB, "cache"), srcB, genB));
            Assert.Equal(0, resB.Failed);
            Assert.Equal(202, InvokeIntMethod(resB.Assemblies[0].Dll!, "Consumer", "Read"));

            // Recompile Project A after a source edit: must still execute Project A's generator (101).
            File.WriteAllText(srcA, "public static class Consumer { public static int Read() => GeneratedConstant.Value + 1; }");
            var resA2 = svcA.Compile(MakeGeneratorCompileRequest(projA, Path.Combine(projA, "cache"), srcA, genA));
            Assert.Equal(0, resA2.Failed);
            Assert.Equal("compiled", resA2.Assemblies[0].Status);
            Assert.Equal(102, InvokeIntMethod(resA2.Assemblies[0].Dll!, "Consumer", "Read"));
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    [Fact]
    public void SourceEditWithPreservedAgedMtimeAndIdenticalLengthRecompilesInSameAndFreshService()
    {
        var root = TestAssemblies.TempDir();
        try
        {
            var cacheDir = Path.Combine(root, "cache");
            var src = Path.Combine(root, "ValueHolder.cs");
            var agedUtc = DateTime.UtcNow.AddMinutes(-10);

            const string v1 = "public static class ValueHolder { public static int Get() => 1; }";
            const string v2 = "public static class ValueHolder { public static int Get() => 2; }";
            const string v3 = "public static class ValueHolder { public static int Get() => 3; }";
            Assert.Equal(v1.Length, v2.Length);
            Assert.Equal(v1.Length, v3.Length);

            File.WriteAllText(src, v1);
            File.SetLastWriteTimeUtc(src, agedUtc);

            CompileRequest MakeReq() => new()
            {
                CacheDir = cacheDir,
                LanguageVersion = "latest",
                ProjectPath = root,
                BclReferences = TrustedPlatformAssemblies(),
                Assemblies =
                {
                    new AssemblySpec
                    {
                        Name = "ValueHolderAsm",
                        Sources = { src },
                        NoEngineReferences = true,
                    },
                },
            };

            // 1. Initial compile on a 10-minute-old file.
            var service = new CompilerService();
            var r1 = service.Compile(MakeReq());
            Assert.Equal(1, r1.Compiled);
            Assert.Equal(0, r1.Failed);
            Assert.Equal(1, InvokeIntMethod(r1.Assemblies[0].Dll!, "ValueHolder", "Get"));

            // Control: immutable runtime assembly vs mutable project source classification.
            Assert.True(FileHashCache.IsImmutableArtifact(typeof(object).Assembly.Location));
            Assert.False(FileHashCache.IsImmutableArtifact(src));

            // 2. Experiment A (same CompilerService): edit bytes with identical length and exact
            //    same 10-minute-old mtime -> MUST detect content change and compile new constant 2.
            File.WriteAllText(src, v2);
            File.SetLastWriteTimeUtc(src, agedUtc);
            var r2 = service.Compile(MakeReq());
            Assert.Equal(1, r2.Compiled);
            Assert.Equal(0, r2.Cached);
            Assert.Equal(0, r2.Failed);
            Assert.Equal("compiled", r2.Assemblies[0].Status);
            Assert.Equal(2, InvokeIntMethod(r2.Assemblies[0].Dll!, "ValueHolder", "Get"));

            // Control: warm fresh service with no edit hits disk cache.
            var rWarm = new CompilerService().Compile(MakeReq());
            Assert.Equal(0, rWarm.Compiled);
            Assert.Equal(1, rWarm.Cached);
            Assert.Equal(2, InvokeIntMethod(rWarm.Assemblies[0].Dll!, "ValueHolder", "Get"));

            // 3. Experiment B (fresh CompilerService sharing file-hashes-v2.bin): edit bytes with
            //    identical length and exact same 10-minute-old mtime -> MUST compile new constant 3.
            File.WriteAllText(src, v3);
            File.SetLastWriteTimeUtc(src, agedUtc);
            var r3 = new CompilerService().Compile(MakeReq());
            Assert.Equal(1, r3.Compiled);
            Assert.Equal(0, r3.Cached);
            Assert.Equal(0, r3.Failed);
            Assert.Equal("compiled", r3.Assemblies[0].Status);
            Assert.Equal(3, InvokeIntMethod(r3.Assemblies[0].Dll!, "ValueHolder", "Get"));

            // 4. Write-event invalidation clears both in-memory state and persisted hash-index entries.
            var freshCache = FileHashCache.Load(cacheDir);
            var hBefore = freshCache.GetHash(src);
            freshCache.Invalidate(src);
            freshCache.SaveIfDirty();
            service.InvalidateFiles(new[] { src });
            var rAfterInvalidate = service.Compile(MakeReq());
            Assert.Equal(0, rAfterInvalidate.Failed);
            Assert.Equal("cached", rAfterInvalidate.Assemblies[0].Status);
            Assert.Equal(3, InvokeIntMethod(rAfterInvalidate.Assemblies[0].Dll!, "ValueHolder", "Get"));
            Assert.Equal(hBefore, FileHashCache.Load(cacheDir).GetHash(src));
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    [Fact]
    public void SourceGeneratorNonCanonicalDuplicatePathsAndUnloadAllRefreshDriver()
    {
        var root = TestAssemblies.TempDir();
        try
        {
            var cacheDir = Path.Combine(root, "cache");
            var genDll = Path.Combine(root, "Analyzers", "DedupGen.dll");
            var nonCanonicalGenDll = Path.Combine(root, "Analyzers", ".", "DedupGen.dll");
            var srcPath = Path.Combine(root, "Consumer.cs");
            File.WriteAllText(srcPath, "public static class Consumer { public static int Read() => GeneratedConstant.Value; }");
            EmitAssembly("DedupGen", ConstantGeneratorSource(7), genDll);

            // Listing the same generator twice under non-canonical equivalent paths must deduplicate
            // cleanly rather than loading two instances and failing with CS8785.
            var req = MakeGeneratorCompileRequest(root, cacheDir, srcPath, genDll);
            req.Analyzers.Add(nonCanonicalGenDll);

            var service = new CompilerService();
            var r1 = service.Compile(req);
            Assert.Equal(0, r1.Failed);
            Assert.Equal(7, InvokeIntMethod(r1.Assemblies[0].Dll!, "Consumer", "Read"));

            // Populate warm state.Generators via CurrentCompilation, then unload all generator
            // contexts so the next compile/CurrentCompilation must NOT reuse a driver bound to an
            // unloaded GeneratorLoadContext.
            var (warmComp, _) = service.CurrentCompilation(req.Assemblies[0], req);
            Assert.NotNull(warmComp);
            SourceGenerators.UnloadAll();

            // Edit source to force re-running WithGenerators on the same AssemblyState with a new
            // GeneratorLoadContext for the same SnapshotHash.
            File.WriteAllText(srcPath, "public static class Consumer { public static int Read() => GeneratedConstant.Value + 1; }");
            var r2 = service.Compile(req);
            Assert.Equal(0, r2.Failed);
            Assert.Equal(8, InvokeIntMethod(r2.Assemblies[0].Dll!, "Consumer", "Read"));
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }
}

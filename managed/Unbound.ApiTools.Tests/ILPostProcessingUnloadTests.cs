using System;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.Loader;
using Unbound.Compiler;
using Unity.CompilationPipeline.Common.ILPostProcessing;
using Xunit;

namespace Unbound.ApiTools.Tests;

[Collection("ILPostProcessing")]
public class ILPostProcessingUnloadTests
{
    static CompileRequest BuildIlppRequest(string root, string processorSource, int targetCount, string cacheSubdir = "cache")
    {
        var request = new CompileRequest
        {
            CacheDir = Path.Combine(root, cacheSubdir),
            LanguageVersion = "latest",
        };
        request.BclReferences.AddRange(
            ((string)AppContext.GetData("TRUSTED_PLATFORM_ASSEMBLIES")!).Split(Path.PathSeparator));
        request.EngineReferences.Add(typeof(ILPostProcessor).Assembly.Location);

        var procSrc = Path.Combine(root, "Unity.TestIlpp.CodeGen.cs");
        File.WriteAllText(procSrc, processorSource);
        request.Assemblies.Add(new AssemblySpec
        {
            Name = "Unity.TestIlpp.CodeGen",
            Sources = { procSrc },
        });

        for (int i = 0; i < targetCount; i++)
        {
            var src = Path.Combine(root, $"Target{i}.cs");
            File.WriteAllText(src,
                $"public static class TargetType{i} {{ public static readonly int Value = {i + 1}; static TargetType{i}() {{ _ = typeof(TargetType{i}).IsAbstract; }} }}");
            request.Assemblies.Add(new AssemblySpec
            {
                Name = $"Target{i}",
                Sources = { src },
            });
        }
        return request;
    }

    static int CountIlppContextsInAppDomain() =>
        AppDomain.CurrentDomain.GetAssemblies()
            .Count(a => AssemblyLoadContext.GetLoadContext(a)?.Name?.StartsWith("ILPP context", StringComparison.Ordinal) == true);

    [MethodImpl(MethodImplOptions.NoInlining)]
    static WeakReference LoadInspectAndBeginUnloadCollectible(string[] dllPaths)
    {
        var alc = new AssemblyLoadContext("TestCollectibleGameDomain", isCollectible: true);
        var weak = new WeakReference(alc, trackResurrection: true);
        var loaded = dllPaths.Select(p =>
        {
            using var fs = File.OpenRead(p);
            return alc.LoadFromStream(fs);
        }).ToList();

        foreach (var asm in loaded)
        {
            foreach (var t in asm.GetTypes())
            {
                _ = t.IsAbstract;
                RuntimeHelpers.RunClassConstructor(t.TypeHandle);
            }
        }

        alc.Unload();
        return weak;
    }

    [Fact]
    public void IlppRunsOffThreadPoolAndReclaimsCollectibleContextBeforeSubsequentCollectibleLoads()
    {
        var root = TestAssemblies.TempDir();
        try
        {
            var markerFile = Path.Combine(root, "ilpp_thread_marker.txt");
            var processorSource = $$"""
                using System;
                using System.IO;
                using System.Runtime.Loader;
                using System.Threading;
                using Unity.CompilationPipeline.Common.ILPostProcessing;

                public sealed class ThreadCheckingPostProcessor : ILPostProcessor
                {
                    public override ILPostProcessor GetInstance() => this;
                    public override bool WillProcess(ICompiledAssembly compiledAssembly) => true;
                    public override ILPostProcessResult Process(ICompiledAssembly compiledAssembly)
                    {
                        var line = $"{compiledAssembly.Name}|tp={Thread.CurrentThread.IsThreadPoolThread}|ctx={AssemblyLoadContext.CurrentContextualReflectionContext?.Name}\n";
                        File.AppendAllText(@"{{markerFile.Replace("\"", "\"\"")}}", line);
                        return new ILPostProcessResult(null);
                    }
                }
                """;

            for (int round = 0; round < 3; round++)
            {
                if (File.Exists(markerFile)) File.Delete(markerFile);
                var service = new CompilerService();
                var request = BuildIlppRequest(root, processorSource, targetCount: 6, cacheSubdir: $"cache_{round}");
                var response = service.Compile(request);

                Assert.Equal(7, response.Compiled);
                Assert.Equal(0, response.Failed);
                Assert.True(service.LastIlppUnloadCollected, "ILPP collectible ProcessorContext must be reclaimed before Compile returns.");
                Assert.Equal(0, CountIlppContextsInAppDomain());

                var lines = File.ReadAllLines(markerFile);
                Assert.Equal(6, lines.Length);
                Assert.Equal(Enumerable.Range(0, 6).Select(i => $"Target{i}"), lines.Select(l => l.Split('|')[0]));
                Assert.All(lines, l => Assert.Contains("|tp=False|", l));
                Assert.All(lines, l => Assert.Contains("|ctx=ILPP context ", l));

                // Immediately load and exercise a second collectible ALC (simulating GameDomain)
                // after ILPP has unloaded, verifying clean type inspection, cctor execution, and unload.
                var targetDlls = response.Assemblies
                    .Where(a => a.Name.StartsWith("Target", StringComparison.Ordinal))
                    .Select(a => a.Dll!)
                    .ToArray();
                var gameWeak = LoadInspectAndBeginUnloadCollectible(targetDlls);
                for (int g = 0; g < 10 && gameWeak.IsAlive; g++)
                {
                    GC.Collect();
                    GC.WaitForPendingFinalizers();
                    GC.Collect();
                }
                Assert.False(gameWeak.IsAlive);
            }
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    [Fact]
    public void IlppReclaimsCollectibleContextEvenWhenProcessorThrows()
    {
        var root = TestAssemblies.TempDir();
        try
        {
            var processorSource = """
                using System;
                using Unity.CompilationPipeline.Common.ILPostProcessing;

                public sealed class FailingPostProcessor : ILPostProcessor
                {
                    public override ILPostProcessor GetInstance() => this;
                    public override bool WillProcess(ICompiledAssembly compiledAssembly) => true;
                    public override ILPostProcessResult Process(ICompiledAssembly compiledAssembly) =>
                        throw new InvalidOperationException("intentional ILPP test failure");
                }
                """;

            var service = new CompilerService();
            var request = BuildIlppRequest(root, processorSource, targetCount: 2, cacheSubdir: "cache_fail");
            var response = service.Compile(request);

            Assert.Equal(2, response.Failed);
            Assert.True(service.LastIlppUnloadCollected, "ILPP collectible ProcessorContext must still be reclaimed when a processor throws.");
            Assert.Equal(0, CountIlppContextsInAppDomain());
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    [Fact]
    public void IlppReclaimsCollectibleContextWhenLoadProcessorsThrowsReflectionTypeLoadException()
    {
        var root = TestAssemblies.TempDir();
        try
        {
            // Compile an external helper assembly that Roslyn references during compilation via
            // BclReferences (so ILPP does not add it to ProcessorContext hints), causing
            // assembly.GetTypes() to load LoadableType and then throw ReflectionTypeLoadException
            // on BrokenProcessorType.
            var depSrc = Path.Combine(root, "MissingIlppDep.cs");
            File.WriteAllText(depSrc, "public abstract class MissingBase { }");
            var depRequest = new CompileRequest
            {
                CacheDir = Path.Combine(root, "cache_dep"),
                LanguageVersion = "latest",
            };
            depRequest.BclReferences.AddRange(
                ((string)AppContext.GetData("TRUSTED_PLATFORM_ASSEMBLIES")!).Split(Path.PathSeparator));
            depRequest.Assemblies.Add(new AssemblySpec
            {
                Name = "MissingIlppDep",
                Sources = { depSrc },
            });
            var depService = new CompilerService();
            var depResponse = depService.Compile(depRequest);
            Assert.Equal(1, depResponse.Compiled);
            var depDll = depResponse.Assemblies.Single(a => a.Name == "MissingIlppDep").Dll!;

            var processorSource = """
                public sealed class LoadableType { }
                public sealed class BrokenProcessorType : MissingBase { }
                """;
            var request = BuildIlppRequest(root, processorSource, targetCount: 1, cacheSubdir: "cache_rtle");
            request.BclReferences.Add(depDll);

            var service = new CompilerService();
            var ex = Assert.Throws<InvalidOperationException>(() => service.Compile(request));
            Assert.Contains("loading the IL post-processors of Unity.TestIlpp.CodeGen.dll", ex.Message);
            Assert.Null(ex.InnerException);
            Assert.True(service.LastIlppUnloadCollected, "ILPP collectible ProcessorContext must be reclaimed even when LoadProcessors throws ReflectionTypeLoadException.");
            Assert.Equal(0, CountIlppContextsInAppDomain());
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }
}

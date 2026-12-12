using System;
using System.IO;
using System.Runtime.CompilerServices;
using System.Runtime.Loader;
using Unbound.Compiler;
using Xunit;

namespace Unbound.ApiTools.Tests;

public class FinalizerGuardTests
{
    [MethodImpl(MethodImplOptions.NoInlining)]
    static void AllocateAndDrop(Type type)
    {
        var obj = Activator.CreateInstance(type);
        GC.KeepAlive(obj);
    }

    [Fact]
    public void FinalizersThrowingExceptionsAreSwallowedSilentlyAndKeepLineNumbers()
    {
        var root = TestAssemblies.TempDir();
        try
        {
            var src = Path.Combine(root, "FinalizerProbe.cs");
            var source = """
using System;

public static class FinalizerProbeState
{
    public static volatile int BlockRan;
    public static volatile int ExprRan;
}

public class BlockFinalizer
{
    ~BlockFinalizer()
    {
        FinalizerProbeState.BlockRan++;
        throw new ObjectDisposedException("already-deallocated");
    }
}

public class ExprFinalizer
{
    static void ThrowAfterMark()
    {
        FinalizerProbeState.ExprRan++;
        throw new InvalidOperationException("expr-finalizer");
    }

    ~ExprFinalizer() => ThrowAfterMark();
}
""";
            File.WriteAllText(src, source);

            var request = new CompileRequest
            {
                CacheDir = Path.Combine(root, "cache"),
                LanguageVersion = "latest",
            };
            request.BclReferences.AddRange(
                ((string)AppContext.GetData("TRUSTED_PLATFORM_ASSEMBLIES")!).Split(Path.PathSeparator));
            request.Assemblies.Add(new AssemblySpec
            {
                Name = "FinalizerProbe",
                NoEngineReferences = true,
                Sources = { src },
            });

            var service = new CompilerService();
            var result = service.Compile(request);
            Assert.Equal(1, result.Compiled);
            Assert.Equal(0, result.Failed);
            var dll = result.Assemblies[0].Dll!;

            // Verify generated syntax preserves line count and does not emit Debug.LogException / Console.Error.
            var (parsed, _) = service.CurrentCompilation(request.Assemblies[0], request);
            var rewrittenText = parsed!.SyntaxTrees[0].ToString();
            Assert.Equal(source.Split('\n').Length, rewrittenText.Split('\n').Length);
            Assert.DoesNotContain("LogException", rewrittenText);
            Assert.DoesNotContain("Console.Error", rewrittenText);

            // Execute both finalizers under GC and confirm neither terminates the process nor writes to stderr.
            var alc = new AssemblyLoadContext("FinalizerProbeAlc", isCollectible: true);
            var prevErr = Console.Error;
            var errWriter = new StringWriter();
            try
            {
                Console.SetError(errWriter);
                var asm = alc.LoadFromAssemblyPath(dll);
                var stateType = asm.GetType("FinalizerProbeState")!;
                var blockType = asm.GetType("BlockFinalizer")!;
                var exprType = asm.GetType("ExprFinalizer")!;

                AllocateAndDrop(blockType);
                AllocateAndDrop(exprType);
                GC.Collect();
                GC.WaitForPendingFinalizers();
                GC.Collect();
                GC.WaitForPendingFinalizers();

                Assert.Equal(1, (int)stateType.GetField("BlockRan")!.GetValue(null)!);
                Assert.Equal(1, (int)stateType.GetField("ExprRan")!.GetValue(null)!);
                Assert.Equal("", errWriter.ToString());
            }
            finally
            {
                Console.SetError(prevErr);
                alc.Unload();
            }
        }
        finally
        {
            try { Directory.Delete(root, recursive: true); } catch { }
        }
    }
}

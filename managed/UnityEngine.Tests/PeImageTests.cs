using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Reflection.Metadata;
using System.Reflection.Metadata.Ecma335;
using System.Reflection.PortableExecutable;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Unbound.Runtime;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace Unbound.Tests
{
    /// <summary>Loads unload their contexts (see <see cref="UnityEngine.Tests.CollectibleContexts"/>).</summary>
    [Collection(UnityEngine.Tests.CollectibleContexts.Name)]
    public class PeImageTests
    {
        /// <summary>An IL-only PE32+ assembly built for one 64-bit CPU (PlatformTarget x64 or ARM64).</summary>
        static byte[] IlOnlyImage(Machine machine)
        {
            var metadata = new MetadataBuilder();
            metadata.AddModule(0, metadata.GetOrAddString("Targeted.dll"), metadata.GetOrAddGuid(Guid.NewGuid()), default, default);
            metadata.AddAssembly(metadata.GetOrAddString("Targeted" + machine), new Version(1, 0), default, default, default, default);
            metadata.AddTypeDefinition(TypeAttributes.NotPublic, default, metadata.GetOrAddString("<Module>"), default,
                MetadataTokens.FieldDefinitionHandle(1), MetadataTokens.MethodDefinitionHandle(1));
            var image = new BlobBuilder();
            new ManagedPEBuilder(new PEHeaderBuilder(machine: machine, imageCharacteristics: Characteristics.Dll),
                new MetadataRootBuilder(metadata), new BlobBuilder()).Serialize(image);
            return image.ToArray();
        }

        /// <summary>Whether the image loads in a collectible context, which is collected again.</summary>
        static bool Loads(byte[] image)
        {
            bool loaded = false;
            UnityEngine.Tests.CollectibleContexts.Use("PeImageTests",
                context => loaded = context.LoadFromStream(new MemoryStream(image)) != null);
            return loaded;
        }

        [Fact]
        public void AssembliesBuiltForAnother64BitCpuLoad()
        {
            var other = RuntimeInformation.ProcessArchitecture == Architecture.Arm64 ? Machine.Amd64 : Machine.Arm64;
            var image = IlOnlyImage(other);
            Assert.Throws<FileLoadException>(() => Loads(image));
            Assert.True(Loads(PeImage.MakePortable(image)));
        }

        [Fact]
        public void AssembliesBuiltForThisCpuStayAsTheyAre()
        {
            var own = RuntimeInformation.ProcessArchitecture == Architecture.Arm64 ? Machine.Arm64 : Machine.Amd64;
            var image = IlOnlyImage(own);
            Assert.Same(image, PeImage.MakePortable(image));
        }

        [Fact]
        public void ReferenceOnlyBclPluginsAreSkippedWhileCustomReferenceAssembliesStillReportErrors()
        {
            var tempDir = Path.Combine(Path.GetTempPath(), "unbound-refasm-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(tempDir);
            var prevProject = ProjectInfo.ProjectPath;
            var prevUnbound = ProjectInfo.UnboundDirectoryPath;
            var prevFilter = GameDomain.ImageFilter;
            var prevHandler = Debug.unityLogger.logHandler;
            var errors = new List<string>();
            WeakReference unloaded = null;
            try
            {
                ProjectInfo.ProjectPath = tempDir;
                ProjectInfo.UnboundDirectoryPath = Path.Combine(tempDir, ProjectInfo.UnboundFolder);
                GameDomain.ImageFilter = null;
                Debug.unityLogger.logHandler = new ErrorCapture(prevHandler, errors);

                unloaded = RunReferenceAssemblyProbe(tempDir, errors);
            }
            finally
            {
                unloaded ??= GameDomain.UnloadCurrent();
                if (unloaded != null) UnityEngine.Tests.CollectibleContexts.WaitForCollection(unloaded);
                Debug.unityLogger.logHandler = prevHandler;
                GameDomain.ImageFilter = prevFilter;
                ProjectInfo.ProjectPath = prevProject;
                ProjectInfo.UnboundDirectoryPath = prevUnbound;
                try { Directory.Delete(tempDir, true); } catch { }
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference RunReferenceAssemblyProbe(string tempDir, List<string> errors)
        {
            var bclRef1 = Path.Combine(tempDir, "System.IO.Compression.dll");
            var bclRef2 = Path.Combine(tempDir, "System.IO.Compression.FileSystem.dll");
            var customRef = Path.Combine(tempDir, "Unbound.CustomRefOnlyProbe.dll");
            var callerPath = Path.Combine(tempDir, "Unbound.RefCallerProbe.dll");

            CompileToFile("System.IO.Compression",
                "[assembly: System.Runtime.CompilerServices.ReferenceAssembly]", bclRef1);
            CompileToFile("System.IO.Compression.FileSystem",
                "[assembly: System.Runtime.CompilerServices.ReferenceAssembly]", bclRef2);
            CompileToFile("Unbound.CustomRefOnlyProbe",
                "[assembly: System.Runtime.CompilerServices.ReferenceAssembly]", customRef);
            CompileToFile("Unbound.RefCallerProbe",
                "public static class RefCaller { public static string Level() => System.IO.Compression.CompressionLevel.Optimal.ToString(); }",
                callerPath);

            Assert.True(PeImage.IsReferenceAssembly(bclRef1));
            Assert.True(PeImage.IsReferenceAssembly(bclRef2));
            Assert.True(PeImage.IsReferenceAssembly(customRef));
            Assert.False(PeImage.IsReferenceAssembly(callerPath));

            var assemblies = new List<GameAssembly>
            {
                new GameAssembly { Name = "System.IO.Compression", Dll = bclRef1, PluginGuid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" },
                new GameAssembly { Name = "System.IO.Compression.FileSystem", Dll = bclRef2, PluginGuid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" },
                new GameAssembly { Name = "Unbound.CustomRefOnlyProbe", Dll = customRef, PluginGuid = "cccccccccccccccccccccccccccccccc" },
                new GameAssembly { Name = "Unbound.RefCallerProbe", Dll = callerPath },
            };

            GameDomain.Load(assemblies, facadeDir: null, collectible: true);

            // Runtime-provided BCL reference assemblies are skipped silently and resolve to the runtime's real BCL.
            Assert.DoesNotContain(errors, e => e.Contains("System.IO.Compression"));
            var caller = GameDomain.Find("Unbound.RefCallerProbe");
            Assert.NotNull(caller);
            var level = caller.GetType("RefCaller").GetMethod("Level").Invoke(null, null);
            Assert.Equal("Optimal", level);

            // Negative control: a custom non-BCL reference assembly still fails loudly.
            Assert.Contains(errors, e => e.Contains("could not load assembly Unbound.CustomRefOnlyProbe"));
            return GameDomain.UnloadCurrent();
        }

        static void CompileToFile(string assemblyName, string source, string outputPath)
        {
            var refs = new List<MetadataReference>();
            var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (var a in AppDomain.CurrentDomain.GetAssemblies().Append(typeof(System.IO.Compression.CompressionLevel).Assembly))
                if (!a.IsDynamic && !string.IsNullOrEmpty(a.Location) && File.Exists(a.Location) && seen.Add(a.Location))
                    refs.Add(MetadataReference.CreateFromFile(a.Location));
            var comp = CSharpCompilation.Create(
                assemblyName,
                new[] { CSharpSyntaxTree.ParseText(source) },
                refs,
                new CSharpCompilationOptions(OutputKind.DynamicallyLinkedLibrary));
            var emit = comp.Emit(outputPath);
            Assert.True(emit.Success, string.Join("\n", emit.Diagnostics));
        }

        sealed class ErrorCapture : ILogHandler
        {
            readonly ILogHandler m_Inner;
            readonly List<string> m_Errors;
            internal ErrorCapture(ILogHandler inner, List<string> errors) { m_Inner = inner; m_Errors = errors; }
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
            {
                if (logType == LogType.Error)
                    m_Errors.Add(args == null || args.Length == 0 ? format : string.Format(format, args));
                m_Inner.LogFormat(logType, context, format, args);
            }
            public void LogException(Exception exception, Object context) => m_Inner.LogException(exception, context);
        }
    }
}

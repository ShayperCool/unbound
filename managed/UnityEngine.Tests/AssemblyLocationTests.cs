using System;
using System.IO;
using System.Reflection;
using Microsoft.CodeAnalysis;
using Unbound.Host;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Assembly.Location and CodeBase of the game's assemblies as the Editor answers them
    /// (tests/projects/compilesetup location.*): game code's calls are redirected to
    /// Unbound.AssemblyFiles, which names the file the game sees (a plugin's own, a script
    /// assembly's Library/ScriptAssemblies link) instead of the image Unbound loaded.</summary>
    [Collection(CollectibleContexts.Name)]
    public sealed class AssemblyLocationTests
    {
        const string Source = @"
using System.Reflection;
public static class Probe
{
    public static string Location() => typeof(Probe).Assembly.Location;
#pragma warning disable SYSLIB0012
    public static string CodeBase() => typeof(Probe).Assembly.CodeBase;
#pragma warning restore SYSLIB0012
    public static string NullLocation() => ((Assembly)null).Location;
}";

        static Assembly Loaded(bool redirected, string directory)
        {
            var image = WideFloatsTests.Emit(WideFloatsTests.Compilation(Source, OptimizationLevel.Release, "AssemblyLocationProbe")).Image;
            var file = Path.Combine(directory, "AssemblyLocationProbe.dll");
            File.WriteAllBytes(file, redirected ? FrameworkShims.Redirect(image) : image);
            return new System.Runtime.Loader.AssemblyLoadContext("assembly locations " + Guid.NewGuid()).LoadFromAssemblyPath(file);
        }

        static object Call(Assembly assembly, string method)
        {
            try { return assembly.GetType("Probe")!.GetMethod(method)!.Invoke(null, null)!; }
            catch (TargetInvocationException e) { throw e.InnerException!; }
        }

        static string TempDirectory()
        {
            var directory = Path.Combine(Path.GetTempPath(), "unbound-locations-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(directory);
            return directory;
        }

        [Fact]
        public void AnAssemblyShownElsewhereNamesThatFileAndOthersTheirOwn()
        {
            var directory = TempDirectory();
            try
            {
                var redirected = Loaded(redirected: true, Directory.CreateDirectory(Path.Combine(directory, "a")).FullName);
                var loadedFrom = redirected.Location;
                // Not shown elsewhere: the file it was loaded from.
                Assert.Equal(loadedFrom, Call(redirected, "Location"));
                Assert.Equal("file://" + loadedFrom, Call(redirected, "CodeBase"));
                GameDomain.Show(redirected, "/project/Assets/Plugins/AssemblyLocationProbe.dll");
                Assert.Equal("/project/Assets/Plugins/AssemblyLocationProbe.dll", Call(redirected, "Location"));
                Assert.Equal("file:///project/Assets/Plugins/AssemblyLocationProbe.dll", Call(redirected, "CodeBase"));
                // Without the redirect .NET names the loaded image.
                var plain = Loaded(redirected: false, Directory.CreateDirectory(Path.Combine(directory, "b")).FullName);
                GameDomain.Show(plain, "/project/Assets/Plugins/AssemblyLocationProbe.dll");
                Assert.Equal(plain.Location, Call(plain, "Location"));
                // A null assembly throws as the property's call does.
                Assert.Throws<NullReferenceException>(() => Call(redirected, "NullLocation"));
                Assert.Throws<NullReferenceException>(() => Call(plain, "NullLocation"));
            }
            finally { Directory.Delete(directory, true); }
        }

        /// <summary>A project root with its view in Unbound's directory, whose Library/ links to
        /// Unbound's own (as the host builds it, crates/unbound-runtime/src/view.rs).</summary>
        static (string Root, string View, string OwnLibrary) Project(string directory)
        {
            var root = Path.Combine(directory, "project");
            var view = Path.Combine(root, ProjectInfo.UnboundFolder, ProjectInfo.ViewFolder);
            var own = Path.Combine(root, ProjectInfo.UnboundFolder, "Library");
            Directory.CreateDirectory(view);
            Directory.CreateDirectory(own);
            Directory.CreateSymbolicLink(Path.Combine(view, "Library"), own);
            return (root, view, own);
        }

        [Fact]
        public void AScriptAssemblyIsLinkedUnderTheViewsLibraryAndRelinkedToANewImage()
        {
            var directory = TempDirectory();
            var before = ProjectInfo.ProjectPath;
            try
            {
                var (_, view, own) = Project(directory);
                ProjectInfo.ProjectPath = view;
                var first = Path.Combine(directory, "first.dll");
                var second = Path.Combine(directory, "second.dll");
                File.WriteAllText(first, "first");
                File.WriteAllText(second, "second");
                var shown = GameDomain.ShowScriptAssembly("Assembly-CSharp", first);
                Assert.Equal(Path.Combine(view, "Library", "ScriptAssemblies", "Assembly-CSharp.dll"), shown);
                Assert.Equal("first", File.ReadAllText(shown));
                // The link lives in Unbound's own Library/.
                Assert.True(File.Exists(Path.Combine(own, "ScriptAssemblies", "Assembly-CSharp.dll")));
                Assert.Equal(shown, GameDomain.ShowScriptAssembly("Assembly-CSharp", first));
                // A reload's new image: the link follows it.
                Assert.Equal(shown, GameDomain.ShowScriptAssembly("Assembly-CSharp", second));
                Assert.Equal("second", File.ReadAllText(shown));
                // No project (the engine's own tests): nothing is linked.
                ProjectInfo.ProjectPath = "";
                Assert.Null(GameDomain.ShowScriptAssembly("Assembly-CSharp", first));
            }
            finally
            {
                ProjectInfo.ProjectPath = before;
                Directory.Delete(directory, true);
            }
        }

        [Fact]
        public void AProjectsOwnLibraryIsNeverWritten()
        {
            var directory = TempDirectory();
            var before = ProjectInfo.ProjectPath;
            try
            {
                // A doctor run loads the game's code with the project's own root as its path.
                var (root, _, _) = Project(directory);
                var unity = Path.Combine(root, "Library", "ScriptAssemblies");
                Directory.CreateDirectory(unity);
                File.WriteAllText(Path.Combine(unity, "Assembly-CSharp.dll"), "unity-built");
                var image = Path.Combine(directory, "image.dll");
                File.WriteAllText(image, "image");
                ProjectInfo.ProjectPath = root;
                Assert.Null(GameDomain.ShowScriptAssembly("Assembly-CSharp", image));
                Assert.Null(GameDomain.ShowScriptAssembly("Other", image));
                Assert.Equal("unity-built", File.ReadAllText(Path.Combine(unity, "Assembly-CSharp.dll")));
                Assert.Equal(new[] { Path.Combine(unity, "Assembly-CSharp.dll") }, Directory.GetFiles(unity));
                // A view whose Library/ is a folder of its own (not Unbound's): nothing either.
                var other = Path.Combine(directory, "other");
                Directory.CreateDirectory(Path.Combine(other, "Library"));
                ProjectInfo.ProjectPath = other;
                Assert.Null(GameDomain.ShowScriptAssembly("Assembly-CSharp", image));
                Assert.Empty(Directory.GetFileSystemEntries(Path.Combine(other, "Library")));
            }
            finally
            {
                ProjectInfo.ProjectPath = before;
                Directory.Delete(directory, true);
            }
        }

        [Fact]
        public void APluginWithOrWithoutAMetaNamesItsOwnFileAndAScriptAssemblyItsLink()
        {
            var directory = TempDirectory();
            var before = ProjectInfo.ProjectPath;
            try
            {
                var (_, view, _) = Project(directory);
                ProjectInfo.ProjectPath = view;
                var dll = Path.Combine(view, "Assets", "Plugins", "Foo.dll");
                var adapted = Path.Combine(directory, "adapted", "Foo.dll");
                var withMeta = new GameAssembly { Name = "Foo", Dll = dll, PluginGuid = "0123456789abcdef0123456789abcdef" };
                var withoutMeta = new GameAssembly { Name = "Foo", Dll = dll };
                // Loaded from its own file: nothing to show; from an adapted image: its own file.
                Assert.Null(GameDomain.ShownFileOf(withMeta, dll));
                Assert.Equal(dll, GameDomain.ShownFileOf(withMeta, adapted));
                Assert.Null(GameDomain.ShownFileOf(withoutMeta, dll));
                Assert.Equal(dll, GameDomain.ShownFileOf(withoutMeta, adapted));
                // A compiled script assembly: Library/ScriptAssemblies of the view.
                var compiled = Path.Combine(directory, "Assembly-CSharp.dll");
                File.WriteAllText(compiled, "compiled");
                var scripts = new GameAssembly { Name = "Assembly-CSharp", Dll = compiled, Sources = new[] { "Assets/Probe.cs" } };
                Assert.Equal(Path.Combine(view, "Library", "ScriptAssemblies", "Assembly-CSharp.dll"), GameDomain.ShownFileOf(scripts, compiled));
            }
            finally
            {
                ProjectInfo.ProjectPath = before;
                Directory.Delete(directory, true);
            }
        }

        const string StreamProbeSource = @"
using System.Diagnostics;
using System.Reflection;
public static class StreamProbe
{
    public static string Location() => typeof(StreamProbe).Assembly.Location;
#pragma warning disable SYSLIB0012
    public static string CodeBase() => typeof(StreamProbe).Assembly.CodeBase;
    public static string EscapedCodeBase() => typeof(StreamProbe).Assembly.EscapedCodeBase;
    public static string NameCodeBase() => typeof(StreamProbe).Assembly.GetName().CodeBase;
    public static string NullEscapedCodeBase() => ((Assembly)null).EscapedCodeBase;
#pragma warning restore SYSLIB0012
    public static string ModulePath() => typeof(StreamProbe).Module.FullyQualifiedName;
    public static string ModuleName() => typeof(StreamProbe).Module.Name;
    public static string NullModulePath() => ((Module)null).FullyQualifiedName;
    public static string NullModuleName() => ((Module)null).Name;
    [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
    public static string FrameLocation()
#line 499 ""Assets/Scripts/StreamProbe.cs""
    {
        var frame = new StackTrace(0, true).GetFrame(0);
        return frame.GetFileName() + "":"" + frame.GetFileLineNumber();
    }
}";

        static (byte[] Image, byte[] Pdb) CompileWithPdb(string assemblyName, string pdbPath)
        {
            var compilation = WideFloatsTests.Compilation(StreamProbeSource, OptimizationLevel.Debug, assemblyName);
            using var pe = new MemoryStream();
            using var pdb = new MemoryStream();
            var options = new Microsoft.CodeAnalysis.Emit.EmitOptions(
                debugInformationFormat: Microsoft.CodeAnalysis.Emit.DebugInformationFormat.PortablePdb,
                pdbFilePath: pdbPath);
            var result = compilation.Emit(pe, pdb, options: options);
            Assert.True(result.Success, string.Join("\n", result.Diagnostics));
            return (pe.ToArray(), pdb.ToArray());
        }

        static System.Collections.Generic.HashSet<string> OpenFdTargets()
        {
            var targets = new System.Collections.Generic.HashSet<string>(StringComparer.Ordinal);
            if (!OperatingSystem.IsLinux() || !Directory.Exists("/proc/self/fd")) return targets;
            foreach (var entry in Directory.GetFileSystemEntries("/proc/self/fd"))
            {
                try
                {
                    var target = new FileInfo(entry).LinkTarget;
                    if (!string.IsNullOrEmpty(target)) targets.Add(target);
                }
                catch (IOException) { }
                catch (UnauthorizedAccessException) { }
            }
            return targets;
        }

        [Fact]
        public void StreamLoadedAssembliesHoldNoFileDescriptorsAndPreservePathsAndDebugInfo()
        {
            var directory = TempDirectory();
            try
            {
                CollectibleContexts.Use("stream-fd-probe-" + Guid.NewGuid(), context =>
                    CollectibleContexts.Use("path-fd-control-" + Guid.NewGuid(), controlContext =>
                    {
                        // Control on Linux: LoadFromAssemblyPath holds an open OS file descriptor for the DLL.
                var controlDir = Directory.CreateDirectory(Path.Combine(directory, "control")).FullName;
                var controlDll = Path.Combine(controlDir, "PathControl.dll");
                var (controlRaw, _) = CompileWithPdb("PathControl", Path.Combine(controlDir, "PathControl.pdb"));
                File.WriteAllBytes(controlDll, controlRaw);
                var controlAsm = controlContext.LoadFromAssemblyPath(controlDll);
                if (OperatingSystem.IsLinux())
                    Assert.Contains(Path.GetFullPath(controlDll), OpenFdTargets());

                // 1. Sibling Portable PDB.
                var siblingDir = Directory.CreateDirectory(Path.Combine(directory, "sibling")).FullName;
                var siblingDll = Path.Combine(siblingDir, "SiblingProbe.dll");
                var siblingPdb = Path.Combine(siblingDir, "SiblingProbe.pdb");
                var (siblingRaw, siblingPdbBytes) = CompileWithPdb("SiblingProbe", siblingPdb);
                File.WriteAllBytes(siblingDll, FrameworkShims.Redirect(siblingRaw));
                File.WriteAllBytes(siblingPdb, siblingPdbBytes);

                // 2. CodeView-named Portable PDB (filename differs from the DLL, as adapted script assemblies use).
                var renamedDir = Directory.CreateDirectory(Path.Combine(directory, "renamed")).FullName;
                var renamedDll = Path.Combine(renamedDir, "RenamedProbe.dll");
                var codeViewPdb = Path.Combine(renamedDir, "deadbeef1234.pdb");
                var (renamedRaw, renamedPdbBytes) = CompileWithPdb("RenamedProbe", codeViewPdb);
                Assert.Equal("deadbeef1234.pdb", PeImage.PdbName(renamedRaw));
                File.WriteAllBytes(renamedDll, renamedRaw);
                File.WriteAllBytes(codeViewPdb, renamedPdbBytes);

                // 3. Non-portable (Windows-style) PDB beside a plugin DLL must not prevent loading.
                var legacyDir = Directory.CreateDirectory(Path.Combine(directory, "legacy")).FullName;
                var legacyDll = Path.Combine(legacyDir, "LegacyPdbProbe.dll");
                var legacyPdb = Path.Combine(legacyDir, "LegacyPdbProbe.pdb");
                var (legacyRaw, _) = CompileWithPdb("LegacyPdbProbe", legacyPdb);
                File.WriteAllBytes(legacyDll, FrameworkShims.Redirect(legacyRaw));
                File.WriteAllBytes(legacyPdb, System.Text.Encoding.ASCII.GetBytes("Microsoft C/C++ MSF 7.00\r\n\x1aDS\0\0\0"));

                // 4. Explicit pdbPath in a separate directory (as unadapted script assemblies pass game.Pdb).
                var explicitDllDir = Directory.CreateDirectory(Path.Combine(directory, "explicit-dll")).FullName;
                var explicitPdbDir = Directory.CreateDirectory(Path.Combine(directory, "explicit-pdb")).FullName;
                var explicitDll = Path.Combine(explicitDllDir, "ExplicitPdbProbe.dll");
                var explicitPdb = Path.Combine(explicitPdbDir, "detached.pdb");
                var (explicitRaw, explicitPdbBytes) = CompileWithPdb("ExplicitPdbProbe", explicitPdb);
                File.WriteAllBytes(explicitDll, explicitRaw);
                File.WriteAllBytes(explicitPdb, explicitPdbBytes);

                var explicitControlDir = Directory.CreateDirectory(Path.Combine(directory, "explicit-control")).FullName;
                var explicitControlDll = Path.Combine(explicitControlDir, "ExplicitPdbControl.dll");
                var (explicitControlRaw, _) = CompileWithPdb("ExplicitPdbControl", Path.Combine(explicitPdbDir, "missing.pdb"));
                File.WriteAllBytes(explicitControlDll, explicitControlRaw);

                var loaded = new System.Collections.Generic.List<Assembly>();
                var streamPaths = new System.Collections.Generic.List<string>
                {
                    Path.GetFullPath(siblingDll), Path.GetFullPath(siblingPdb),
                    Path.GetFullPath(renamedDll), Path.GetFullPath(codeViewPdb),
                    Path.GetFullPath(legacyDll), Path.GetFullPath(legacyPdb),
                    Path.GetFullPath(explicitDll), Path.GetFullPath(explicitPdb),
                    Path.GetFullPath(explicitControlDll),
                };

                var siblingAsm = GameDomain.LoadFromFile(context, siblingDll);
                var renamedAsm = GameDomain.LoadFromFile(context, renamedDll);
                var legacyAsm = GameDomain.LoadFromFile(context, legacyDll);
                var explicitAsm = GameDomain.LoadFromFile(context, explicitDll, pdbPath: explicitPdb);
                var explicitControlAsm = GameDomain.LoadFromFile(context, explicitControlDll);
                loaded.Add(siblingAsm);
                loaded.Add(renamedAsm);
                loaded.Add(legacyAsm);
                loaded.Add(explicitAsm);
                loaded.Add(explicitControlAsm);

                // Load additional assemblies to confirm zero per-assembly FD growth.
                for (int i = 0; i < 8; i++)
                {
                    var d = Directory.CreateDirectory(Path.Combine(directory, $"extra-{i}")).FullName;
                    var p = Path.Combine(d, $"ExtraProbe{i}.dll");
                    var (img, _) = CompileWithPdb($"ExtraProbe{i}", Path.Combine(d, $"ExtraProbe{i}.pdb"));
                    File.WriteAllBytes(p, img);
                    streamPaths.Add(Path.GetFullPath(p));
                    loaded.Add(GameDomain.LoadFromFile(context, p));
                }

                // Core invariant on Linux: none of the stream-loaded DLLs or PDBs remain open as FDs.
                if (OperatingSystem.IsLinux())
                {
                    var open = OpenFdTargets();
                    foreach (var p in streamPaths)
                        Assert.DoesNotContain(p, open);
                }

                // Control without FrameworkShims.Redirect: raw stream-loaded assemblies lose Location/Module
                // paths and .NET falls back to System.Private.CoreLib.dll for CodeBase/EscapedCodeBase.
                Assert.Equal("", CallStream(renamedAsm, "Location"));
                Assert.Equal("<Unknown>", CallStream(renamedAsm, "ModulePath"));
                Assert.Equal("<Unknown>", CallStream(renamedAsm, "ModuleName"));
                Assert.Equal("", CallStream(renamedAsm, "NameCodeBase"));
                Assert.NotEqual("file://" + Path.GetFullPath(renamedDll), CallStream(renamedAsm, "CodeBase"));
                Assert.NotEqual(new Uri(Path.GetFullPath(renamedDll)).AbsoluteUri, CallStream(renamedAsm, "EscapedCodeBase"));

                // Backing path, redirected Assembly.Location/CodeBase/EscapedCodeBase/GetName().CodeBase, and Module path/name.
                Assert.Equal(Path.GetFullPath(siblingDll), GameDomain.LoadedFile(siblingAsm));
                Assert.Equal(Path.GetFullPath(siblingDll), CallStream(siblingAsm, "Location"));
                Assert.Equal("file://" + Path.GetFullPath(siblingDll), CallStream(siblingAsm, "CodeBase"));
                Assert.Equal(new Uri(Path.GetFullPath(siblingDll)).AbsoluteUri, CallStream(siblingAsm, "EscapedCodeBase"));
                Assert.Equal(new Uri(Path.GetFullPath(siblingDll)).AbsoluteUri, CallStream(siblingAsm, "NameCodeBase"));
                Assert.Equal(Path.GetFullPath(siblingDll), CallStream(siblingAsm, "ModulePath"));
                Assert.Equal("SiblingProbe.dll", CallStream(siblingAsm, "ModuleName"));
                Assert.Throws<NullReferenceException>(() => CallStream(siblingAsm, "NullEscapedCodeBase"));
                Assert.Throws<NullReferenceException>(() => CallStream(siblingAsm, "NullModulePath"));
                Assert.Throws<NullReferenceException>(() => CallStream(siblingAsm, "NullModuleName"));

                // ShownFile overrides the loaded path (with distinct filename, spaces, and '#' to exercise escaping).
                const string shownPath = "/project/Library/ScriptAssemblies/Shown Probe#1.dll";
                var expectedShownUri = new Uri(shownPath).AbsoluteUri;
                GameDomain.Show(siblingAsm, shownPath);
                Assert.Equal(shownPath, CallStream(siblingAsm, "Location"));
                Assert.Equal("file://" + shownPath, CallStream(siblingAsm, "CodeBase"));
                Assert.Equal(expectedShownUri, CallStream(siblingAsm, "EscapedCodeBase"));
                Assert.Equal(shownPath, new Uri((string)CallStream(siblingAsm, "EscapedCodeBase")).LocalPath);
                Assert.Equal(expectedShownUri, CallStream(siblingAsm, "NameCodeBase"));
                Assert.Equal(shownPath, CallStream(siblingAsm, "ModulePath"));
                Assert.Equal("Shown Probe#1.dll", CallStream(siblingAsm, "ModuleName"));

                // Stack trace source file and line numbers work for sibling, CodeView-named, and explicit pdbPath Portable PDBs.
                Assert.Equal("Assets/Scripts/StreamProbe.cs:500", CallStream(siblingAsm, "FrameLocation"));
                Assert.Equal("Assets/Scripts/StreamProbe.cs:500", CallStream(renamedAsm, "FrameLocation"));
                Assert.Equal("Assets/Scripts/StreamProbe.cs:500", CallStream(explicitAsm, "FrameLocation"));
                // Control: without pdbPath and with no PDB in the DLL's directory, stack frame has no source info.
                Assert.Equal(":0", CallStream(explicitControlAsm, "FrameLocation"));

                // PortablePdb.Of resolves via GameDomain.LoadedFile even though Assembly.Location is empty.
                var portablePdb = PortablePdb.Of(renamedAsm);
                Assert.NotNull(portablePdb);
                var frameMethod = renamedAsm.GetType("StreamProbe")!.GetMethod("FrameLocation")!;
                Assert.True(portablePdb!.Statement(frameMethod.MetadataToken, 0, out _, out var doc, out var line));
                Assert.Equal("Assets/Scripts/StreamProbe.cs", doc);
                Assert.Equal(499, line);

                // GameDomain.ModulePath resolves the shown/loaded path for diagnostics (e.g. ScriptedImports).
                Assert.Equal(shownPath, GameDomain.ModulePath(siblingAsm.ManifestModule));
                Assert.Equal(Path.GetFullPath(renamedDll), GameDomain.ModulePath(renamedAsm.ManifestModule));

                        // Legacy non-portable PDB loaded cleanly without throwing.
                        Assert.NotNull(legacyAsm.GetType("StreamProbe"));
                        GC.KeepAlive(loaded);
                        GC.KeepAlive(controlAsm);
                    }));
            }
            finally
            {
                Directory.Delete(directory, true);
            }
        }

        [Fact]
        public void SilentStubSymlinksFallBackCleanlyForNamedViewAndScriptAssembly()
        {
            var directory = TempDirectory();
            var before = ProjectInfo.ProjectPath;
            try
            {
                // 1. ILPostProcessing.EnsureNamedLink: a no-op symlink stub must fall back to an atomic copy.
                var srcDll = Path.Combine(directory, "compiled-hash.dll");
                var namedLink = Path.Combine(directory, "named", "Assembly-CSharp.dll");
                Directory.CreateDirectory(Path.GetDirectoryName(namedLink)!);
                File.WriteAllText(srcDll, "compiled-image");
                Unbound.Compiler.ILPostProcessing.EnsureNamedLink(srcDll, namedLink, (_, _) => { });
                Assert.True(File.Exists(namedLink));
                Assert.Equal("compiled-image", File.ReadAllText(namedLink));

                // 2. GameDomain.ShowScriptAssembly: a no-op symlink stub must never return a missing path.
                var (_, view, _) = Project(directory);
                ProjectInfo.ProjectPath = view;
                var shown = GameDomain.ShowScriptAssembly("Assembly-CSharp", srcDll, (_, _) => { });
                if (OperatingSystem.IsWindows())
                {
                    Assert.Equal(Path.Combine(view, "Library", "ScriptAssemblies", "Assembly-CSharp.dll"), shown);
                    Assert.True(File.Exists(shown));
                    Assert.Equal("compiled-image", File.ReadAllText(shown));
                }
                else
                {
                    Assert.Null(shown);
                    Assert.False(File.Exists(Path.Combine(view, "Library", "ScriptAssemblies", "Assembly-CSharp.dll")));
                }

                // 3. A mirrored (non-symlink) Library inside ProjectView (under UnboundDirectory) is also populated.
                var mirroredView = Path.Combine(directory, "mirrored", "Library", "Unbound", "ProjectView");
                Directory.CreateDirectory(Path.Combine(mirroredView, "Library"));
                ProjectInfo.ProjectPath = mirroredView;
                var mirroredShown = GameDomain.ShowScriptAssembly("Assembly-CSharp", srcDll);
                Assert.Equal(Path.Combine(mirroredView, "Library", "ScriptAssemblies", "Assembly-CSharp.dll"), mirroredShown);
                Assert.Equal("compiled-image", File.ReadAllText(mirroredShown));
            }
            finally
            {
                ProjectInfo.ProjectPath = before;
                Directory.Delete(directory, true);
            }
        }

        static object CallStream(Assembly assembly, string method)
        {
            try { return assembly.GetType("StreamProbe")!.GetMethod(method)!.Invoke(null, null)!; }
            catch (TargetInvocationException e) { throw e.InnerException!; }
        }
    }
}

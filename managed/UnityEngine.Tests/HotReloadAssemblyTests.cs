using System;
using System.IO;
using System.Linq;
using System.Reflection.Metadata;
using Unbound.Compiler;
using Unbound.Host;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests;

[Collection("Frames")]
public sealed class HotReloadAssemblyTests
{
    [Fact]
    public void AssemblySetChangesRestartBeforeApplyingEdits()
    {
        var root = Directory.CreateTempSubdirectory().FullName;
        var previous = HotReload.Loaded.ToArray();
        var descriptions = GameDomain.Descriptions.ToArray();
        var previousDirectory = ProjectInfo.UnboundDirectoryPath;
        bool loadedDomain = false;
        try
        {
            var compiler = new CompilerService();
            var request = new CompileRequest { ProjectPath = root, CacheDir = Path.Combine(root, "cache") };
            request.BclReferences.AddRange(((string)AppContext.GetData("TRUSTED_PLATFORM_ASSEMBLIES")).Split(Path.PathSeparator));
            var stable = Path.Combine(root, "Stable.cs");
            var independent = Path.Combine(root, "Independent.cs");
            File.WriteAllText(stable, "public static class Stable { public static int Value() => 1; }");
            File.WriteAllText(independent, "public class Independent {}");
            request.Assemblies.Add(new AssemblySpec { Name = "Stable", Sources = { stable } });
            var optional = new AssemblySpec { Name = "Independent", Sources = { independent } };
            request.Assemblies.Add(optional);
            var initial = compiler.Compile(request);
            Assert.Equal(2, initial.Compiled);
            HotReload.Loaded.Clear();
            foreach (var result in initial.Assemblies) HotReload.Loaded.Add(result.Name, result.Dll);
            HotReloadResponse Run() => HotReload.Run(compiler, new HotReloadRequest { Compile = request });
            if (MetadataUpdater.IsSupported) Assert.Equal("unchanged", Run().Status);

            // A formerly independent assembly disappears when its last source goes away or its
            // platform constraints no longer match. No other assembly needs recompiling.
            request.Assemblies.Remove(optional);
            var removed = Run();
            Assert.Equal("restart-required", removed.Status);
            Assert.Contains("Independent", removed.Reason);
            Assert.Empty(removed.Applied);

            request.Assemblies.Add(optional);
            optional.Name = "Renamed";
            Assert.Equal("restart-required", Run().Status);
            HotReload.Loaded.Remove("Independent");
            var added = Run();
            Assert.Equal("restart-required", added.Status);
            Assert.Contains("Renamed", added.Reason);

            if (!MetadataUpdater.IsSupported) return;
            // A method edit within the original graph still patches the loaded code in place.
            optional.Name = "Independent";
            HotReload.Loaded.Add(optional.Name, initial.Assemblies[1].Dll);
            ProjectInfo.UnboundDirectoryPath = root;
            loadedDomain = true;
            GameDomain.Load(initial.Assemblies.Select(a => new GameAssembly
            {
                Name = a.Name, Dll = a.Dll, Pdb = a.Pdb,
            }).ToArray(), facadeDir: null, collectible: true);
            File.WriteAllText(stable, "public static class Stable { public static int Value() => 2; }");
            request.Assemblies.Remove(optional);
            var mixed = Run();
            Assert.Equal("restart-required", mixed.Status);
            Assert.Empty(mixed.Changes);
            request.Assemblies.Add(optional);
            var edit = Run();
            Assert.Equal("applied", edit.Status);
            Assert.Equal(2, GameDomain.Find("Stable").GetType("Stable").GetMethod("Value").Invoke(null, null));
        }
        finally
        {
            HotReload.ResetSessions();
            HotReload.Loaded.Clear();
            foreach (var entry in previous) HotReload.Loaded.Add(entry.Key, entry.Value);
            ProjectInfo.UnboundDirectoryPath = previousDirectory;
            if (loadedDomain)
            {
                GameDomain.UnloadCurrent();
                GameDomain.Load(descriptions, facadeDir: null);
            }
            Directory.Delete(root, recursive: true);
        }
    }
}

using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using Xunit;

namespace Unbound.ApiTools.Tests;

public class StubBuildCacheTests
{
    static void Touch(string path, string content = "")
    {
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        File.WriteAllText(path, content);
    }

    static string CreateFakeLinuxInstall(string root, bool withAllApiRefPlatforms = true, bool withExtraPlatform = false)
    {
        var data = Path.Combine(root, "Editor", "Data");
        Directory.CreateDirectory(Path.Combine(data, "Managed", "UnityEngine"));
        Directory.CreateDirectory(Path.Combine(data, "Resources"));
        Touch(Path.Combine(data, "Managed", "UnityEditor.Graphs.dll"));
        Touch(Path.Combine(data, "PlaybackEngines", "LinuxStandaloneSupport", "UnityEditor.LinuxStandalone.Extensions.dll"));
        if (withAllApiRefPlatforms)
        {
            Touch(Path.Combine(data, "PlaybackEngines", "AndroidPlayer", "UnityEditor.Android.Extensions.dll"));
            Touch(Path.Combine(data, "PlaybackEngines", "AndroidPlayer", "Unity.Android.Gradle.dll"));
            Touch(Path.Combine(data, "PlaybackEngines", "iOSSupport", "UnityEditor.iOS.Extensions.dll"));
        }
        if (withExtraPlatform)
        {
            Touch(Path.Combine(data, "PlaybackEngines", "WebGLSupport", "UnityEditor.WebGL.Extensions.dll"));
        }
        return data;
    }

    static string CreateFakeMacInstall(string root)
    {
        var contents = Path.Combine(root, "Unity.app", "Contents");
        Directory.CreateDirectory(Path.Combine(contents, "Managed", "UnityEngine"));
        Directory.CreateDirectory(Path.Combine(contents, "Resources"));
        Touch(Path.Combine(contents, "Managed", "UnityEditor.Graphs.dll"));
        Touch(Path.Combine(contents, "PlaybackEngines", "MacStandaloneSupport", "UnityEditor.OSXStandalone.Extensions.dll"));
        Touch(Path.Combine(root, "PlaybackEngines", "AndroidPlayer", "UnityEditor.Android.Extensions.dll"));
        return contents;
    }

    [Fact]
    public void ExplicitUnboundUnityResolvesSupportedLayoutsAndRejectsInvalidPaths()
    {
        var temp = TestAssemblies.TempDir();
        try
        {
            var linuxRoot = Path.Combine(temp, "linux", "6000.0.71f1");
            var linuxData = CreateFakeLinuxInstall(linuxRoot, withAllApiRefPlatforms: true, withExtraPlatform: true);
            Touch(Path.Combine(linuxRoot, "Editor", "Unity"));

            foreach (var input in new[]
            {
                linuxRoot,
                Path.Combine(linuxRoot, "Editor"),
                linuxData,
                Path.Combine(linuxRoot, "Editor", "Unity"),
            })
            {
                var found = UnityInstallationLocator.Locate("6000.0", explicitUnityPath: input);
                Assert.Equal(Path.GetFullPath(linuxData), found.DataDir);
                Assert.True(found.IsApiReference);
                Assert.DoesNotContain(found.PlatformModules, p => p.Contains("WebGLSupport"));
                Assert.Contains(found.PlatformModules, p => p.EndsWith("UnityEditor.Android.Extensions.dll"));
                Assert.Contains(found.PlatformModules, p => p.EndsWith("Unity.Android.Gradle.dll"));
                Assert.Contains(found.PlatformModules, p => p.EndsWith("UnityEditor.Graphs.dll"));
            }

            var macRoot = Path.Combine(temp, "mac", "6000.0.71f1");
            var macContents = CreateFakeMacInstall(macRoot);
            var macFound = UnityInstallationLocator.Locate("6000.0", explicitUnityPath: Path.Combine(macRoot, "Unity.app"));
            Assert.Equal(Path.GetFullPath(macContents), macFound.DataDir);
            Assert.False(macFound.IsApiReference);
            Assert.Contains(macFound.PlatformModules, p => p.EndsWith("UnityEditor.OSXStandalone.Extensions.dll"));
            Assert.Contains(macFound.PlatformModules, p => p.EndsWith("UnityEditor.Android.Extensions.dll"));

            Assert.Throws<InvalidOperationException>(() =>
                UnityInstallationLocator.Locate("6000.0", explicitUnityPath: Path.Combine(macRoot, "Unity.app"), requireApiReference: true));

            var invalid = Path.Combine(temp, "not-unity");
            Directory.CreateDirectory(invalid);
            Assert.Throws<InvalidOperationException>(() =>
                UnityInstallationLocator.Locate("6000.0", explicitUnityPath: invalid));
        }
        finally
        {
            Directory.Delete(temp, recursive: true);
        }
    }

    [Fact]
    public void PrefersCachedApiReferenceOverNonApiReferenceHubInstallAndRespectsCompleteMarker()
    {
        var temp = TestAssemblies.TempDir();
        try
        {
            var home = Path.Combine(temp, "home");
            var cache = Path.Combine(temp, "cache");
            var env = new Dictionary<string, string?>
            {
                ["HOME"] = home,
                ["UNBOUND_CACHE"] = cache,
            };

            // Mac Hub install (no Linux API ref) + incomplete v4 cache + complete v3 cache.
            var macHub = Path.Combine(home, "Unity", "Hub", "Editor", "6000.0.71f1");
            var macData = CreateFakeMacInstall(macHub);

            var incompleteV4 = Path.Combine(cache, "editors", "v4", "6000.0.71f1");
            CreateFakeLinuxInstall(incompleteV4, withAllApiRefPlatforms: true);

            // Without .complete on v4 and no v3 yet, falls back to mac Hub (Tier 2).
            var foundMac = UnityInstallationLocator.Locate("6000.0", getEnv: k => env.GetValueOrDefault(k), homeDir: home, isMacOs: true);
            Assert.Equal(Path.GetFullPath(macData), foundMac.DataDir);
            Assert.False(foundMac.IsApiReference);

            // Once v3 has .complete and all API reference platforms, Tier 1 prefers it over mac Hub.
            var completeV3 = Path.Combine(cache, "editors", "v3", "6000.0.71f1");
            var v3Data = CreateFakeLinuxInstall(completeV3, withAllApiRefPlatforms: true);
            Touch(Path.Combine(completeV3, ".complete"));

            var foundApiRef = UnityInstallationLocator.Locate("6000.0", getEnv: k => env.GetValueOrDefault(k), homeDir: home, isMacOs: true);
            Assert.Equal(Path.GetFullPath(v3Data), foundApiRef.DataDir);
            Assert.True(foundApiRef.IsApiReference);
        }
        finally
        {
            Directory.Delete(temp, recursive: true);
        }
    }

    [Fact]
    public void ReadsSecondaryHubPathAndFallsBackToNewestFamilyPatch()
    {
        var temp = TestAssemblies.TempDir();
        try
        {
            var home = Path.Combine(temp, "home");
            var secondary = Path.Combine(temp, "custom-hub");
            Touch(Path.Combine(home, ".config", "UnityHub", "secondaryInstallPath.json"),
                System.Text.Json.JsonSerializer.Serialize(secondary));

            CreateFakeLinuxInstall(Path.Combine(secondary, "6000.0.9f1"), withAllApiRefPlatforms: false);
            var newer = CreateFakeLinuxInstall(Path.Combine(secondary, "6000.0.67f1"), withAllApiRefPlatforms: false);

            var env = new Dictionary<string, string?>
            {
                ["HOME"] = home,
                ["UNBOUND_CACHE"] = Path.Combine(temp, "empty-cache"),
            };

            var found = UnityInstallationLocator.Locate("6000.0", getEnv: k => env.GetValueOrDefault(k), homeDir: home, isMacOs: false);
            Assert.Equal(Path.GetFullPath(newer), found.DataDir);
        }
        finally
        {
            Directory.Delete(temp, recursive: true);
        }
    }

    [Fact]
    public void FailsLoudlyWhenNoUnityInstallationExists()
    {
        var temp = TestAssemblies.TempDir();
        try
        {
            var home = Path.Combine(temp, "empty-home");
            var env = new Dictionary<string, string?>
            {
                ["HOME"] = home,
                ["UNBOUND_CACHE"] = Path.Combine(temp, "empty-cache"),
            };
            var ex = Assert.Throws<InvalidOperationException>(() =>
                UnityInstallationLocator.Locate("6000.0", getEnv: k => env.GetValueOrDefault(k), homeDir: home, isMacOs: false));
            Assert.Contains("UNBOUND_UNITY", ex.Message);
            Assert.Contains("fetch-unity-reference", ex.Message);
        }
        finally
        {
            Directory.Delete(temp, recursive: true);
        }
    }

    [Fact]
    public void CacheHitsPreserveTimestampsAndInputOrOutputEditsInvalidate()
    {
        var temp = TestAssemblies.TempDir();
        try
        {
            var unityDir = Path.Combine(temp, "unity");
            TestAssemblies.Compile(unityDir, "UnityEngine.CoreModule", @"
namespace UnityEngine
{
    public class Widget
    {
        public int Alpha() => 1;
        public int Beta() => 2;
    }
}");
            var managedRoot = Path.Combine(temp, "managed");
            var sourceDir = Path.Combine(managedRoot, "UnityEngine");
            var readerFieldsDir = Path.Combine(managedRoot, "Unbound.ReaderFields");
            var outputDir = Path.Combine(temp, "generated", "6000.0");
            var implBinDir = Path.Combine(temp, "nostubs");

            var widgetSource = Path.Combine(sourceDir, "Widget.cs");
            Touch(widgetSource, @"
namespace UnityEngine
{
    public partial class Widget
    {
        public int Alpha() => 1;
    }
}");
            Touch(Path.Combine(readerFieldsDir, "ReaderFieldsGenerator.cs"), "// v1\n");

            int buildCalls = 0;
            string BuildImpl()
            {
                buildCalls++;
                return TestAssemblies.Compile(implBinDir, "UnityEngine.CoreModule", File.ReadAllText(widgetSource));
            }

            var options = new StubGenerationCache.EnsureOptions
            {
                ReleaseFamily = "test-family",
                UnityManagedEngineDir = unityDir,
                ImplSourceDir = sourceDir,
                OutputDir = outputDir,
                BuildNoStubsAssembly = BuildImpl,
            };

            // 1. Cold build generates stubs.
            var first = StubGenerationCache.EnsureGenerated(options);
            Assert.False(first.CacheHit);
            Assert.Equal(1, buildCalls);
            var stubFile = Path.Combine(outputDir, "UnityEngine.CoreModule.g.cs");
            Assert.True(File.Exists(stubFile));
            Assert.Contains("Beta()", File.ReadAllText(stubFile));
            var mtimeBefore = File.GetLastWriteTimeUtc(stubFile);

            // 2. Second run is an immediate cache hit without rebuilding or touching mtime.
            var second = StubGenerationCache.EnsureGenerated(options);
            Assert.True(second.CacheHit);
            Assert.Equal(1, buildCalls);
            Assert.Equal(mtimeBefore, File.GetLastWriteTimeUtc(stubFile));

            // 3. Editing hand-written source to implement Beta() invalidates cache and drops stubbed Beta().
            File.WriteAllText(widgetSource, @"
namespace UnityEngine
{
    public partial class Widget
    {
        public int Alpha() => 1;
        public int Beta() => 2;
    }
}");
            var third = StubGenerationCache.EnsureGenerated(options);
            Assert.False(third.CacheHit);
            Assert.Equal(2, buildCalls);
            Assert.False(File.Exists(stubFile));

            // 4. Editing Unbound.ReaderFields invalidates the cache key.
            var keyBeforeReaderEdit = StubGenerationCache.ComputeInputKey("test-family", unityDir, null, sourceDir);
            File.WriteAllText(Path.Combine(readerFieldsDir, "ReaderFieldsGenerator.cs"), "// v2\n");
            var keyAfterReaderEdit = StubGenerationCache.ComputeInputKey("test-family", unityDir, null, sourceDir);
            Assert.NotEqual(keyBeforeReaderEdit, keyAfterReaderEdit);

            // 5. Deleting a generated file invalidates IsUpToDate.
            var assemblyStub = Path.Combine(outputDir, "Unbound.Assembly.g.cs");
            Assert.True(File.Exists(assemblyStub));
            File.Delete(assemblyStub);
            Assert.False(StubGenerationCache.IsUpToDate(outputDir, third.InputKey, out _));

            // 6. Regenerating restores it cleanly.
            var fourth = StubGenerationCache.EnsureGenerated(options);
            Assert.False(fourth.CacheHit);
            Assert.True(File.Exists(assemblyStub));
        }
        finally
        {
            Directory.Delete(temp, recursive: true);
        }
    }

    [Fact]
    public async Task ConcurrentEnsureGeneratedSerializesAndSecondCallerHitsCache()
    {
        var temp = TestAssemblies.TempDir();
        try
        {
            var unityDir = Path.Combine(temp, "unity");
            TestAssemblies.Compile(unityDir, "UnityEngine.CoreModule", @"
namespace UnityEngine
{
    public class Thing { public int Value() => 0; }
}");
            var sourceDir = Path.Combine(temp, "managed", "UnityEngine");
            var outputDir = Path.Combine(temp, "generated", "6000.0");
            var implBinDir = Path.Combine(temp, "nostubs");
            var thingSource = Path.Combine(sourceDir, "Thing.cs");
            Touch(thingSource, "namespace UnityEngine { public partial class Thing { } }");

            int buildCalls = 0;
            using var entered = new ManualResetEventSlim(false);
            using var release = new ManualResetEventSlim(false);

            StubGenerationCache.EnsureOptions MakeOptions() => new()
            {
                ReleaseFamily = "test-family",
                UnityManagedEngineDir = unityDir,
                ImplSourceDir = sourceDir,
                OutputDir = outputDir,
                BuildNoStubsAssembly = () =>
                {
                    int call = Interlocked.Increment(ref buildCalls);
                    if (call == 1)
                    {
                        entered.Set();
                        Assert.True(release.Wait(TimeSpan.FromSeconds(10)));
                    }
                    return TestAssemblies.Compile(implBinDir, "UnityEngine.CoreModule", File.ReadAllText(thingSource));
                },
            };

            var t1 = Task.Run(() => StubGenerationCache.EnsureGenerated(MakeOptions()));
            Assert.True(entered.Wait(TimeSpan.FromSeconds(10)));
            var t2 = Task.Run(() => StubGenerationCache.EnsureGenerated(MakeOptions()));
            await Task.Delay(150);
            Assert.False(t2.IsCompleted);
            release.Set();

            var r1 = await t1;
            var r2 = await t2;
            Assert.False(r1.CacheHit);
            Assert.True(r2.CacheHit);
            Assert.Equal(1, buildCalls);
        }
        finally
        {
            Directory.Delete(temp, recursive: true);
        }
    }

    [Fact]
    public void FailedGenerationInvalidatesPreviousStampAndForcesRegeneration()
    {
        var temp = TestAssemblies.TempDir();
        try
        {
            var unityDir = Path.Combine(temp, "unity");
            TestAssemblies.Compile(unityDir, "UnityEngine.CoreModule", @"
namespace UnityEngine
{
    public class Sample { public int Value() => 0; }
}");
            var sourceDir = Path.Combine(temp, "managed", "UnityEngine");
            var outputDir = Path.Combine(temp, "generated", "6000.0");
            var implBinDir = Path.Combine(temp, "nostubs");
            var sampleSource = Path.Combine(sourceDir, "Sample.cs");
            Touch(sampleSource, "namespace UnityEngine { public partial class Sample { } }");

            bool failBuild = false;
            int buildCalls = 0;
            var options = new StubGenerationCache.EnsureOptions
            {
                ReleaseFamily = "test-family",
                UnityManagedEngineDir = unityDir,
                ImplSourceDir = sourceDir,
                OutputDir = outputDir,
                BuildNoStubsAssembly = () =>
                {
                    buildCalls++;
                    if (failBuild)
                        throw new InvalidOperationException("simulated no-stubs build failure");
                    return TestAssemblies.Compile(implBinDir, "UnityEngine.CoreModule", File.ReadAllText(sampleSource));
                },
            };

            var ok = StubGenerationCache.EnsureGenerated(options);
            Assert.False(ok.CacheHit);
            Assert.True(File.Exists(Path.Combine(outputDir, StubGenerationCache.StampFileName)));

            // Edit source and fail the next regeneration: the previous stamp must be removed.
            File.WriteAllText(sampleSource, "namespace UnityEngine { public partial class Sample { public int Extra() => 1; } }");
            failBuild = true;
            Assert.Throws<InvalidOperationException>(() => StubGenerationCache.EnsureGenerated(options));
            Assert.False(File.Exists(Path.Combine(outputDir, StubGenerationCache.StampFileName)));

            // Even if the source is reverted back to the original content, the missing stamp forces regeneration.
            File.WriteAllText(sampleSource, "namespace UnityEngine { public partial class Sample { } }");
            failBuild = false;
            var afterRecovery = StubGenerationCache.EnsureGenerated(options);
            Assert.False(afterRecovery.CacheHit);
            Assert.Equal(3, buildCalls);
            Assert.True(File.Exists(Path.Combine(outputDir, StubGenerationCache.StampFileName)));
        }
        finally
        {
            Directory.Delete(temp, recursive: true);
        }
    }

    [Fact]
    public void UnityAssemblyMvidChangeInvalidatesInputKey()
    {
        var temp = TestAssemblies.TempDir();
        try
        {
            var unityDir = Path.Combine(temp, "unity");
            var sourceDir = Path.Combine(temp, "managed", "UnityEngine");
            Touch(Path.Combine(sourceDir, "Empty.cs"), "namespace UnityEngine { }");

            TestAssemblies.Compile(unityDir, "UnityEngine.CoreModule",
                "namespace UnityEngine { public class Alpha { public int V() => 1; } }");
            var key1 = StubGenerationCache.ComputeInputKey("test-family", unityDir, null, sourceDir);

            // Recompiling produces a different module version id (MVID) even with identical length/mtime.
            var dllPath = Path.Combine(unityDir, "UnityEngine.CoreModule.dll");
            var originalMtime = File.GetLastWriteTimeUtc(dllPath);
            TestAssemblies.Compile(unityDir, "UnityEngine.CoreModule",
                "namespace UnityEngine { public class Alpha { public int V() => 2; } }");
            File.SetLastWriteTimeUtc(dllPath, originalMtime);
            var key2 = StubGenerationCache.ComputeInputKey("test-family", unityDir, null, sourceDir);

            Assert.NotEqual(key1, key2);
        }
        finally
        {
            Directory.Delete(temp, recursive: true);
        }
    }

    [Fact]
    public void AcquireLockFailsImmediatelyOnNonContentionIOError()
    {
        var temp = TestAssemblies.TempDir();
        try
        {
            var outputDir = Path.Combine(temp, "generated", "6000.0");
            var lockCollisionDir = Path.Combine(temp, "generated", ".stubgen-6000.0.lock");
            Directory.CreateDirectory(lockCollisionDir);

            var watch = System.Diagnostics.Stopwatch.StartNew();
            Assert.ThrowsAny<Exception>(() =>
                StubGenerationCache.AcquireLock(outputDir, TimeSpan.FromSeconds(30)));
            watch.Stop();
            Assert.True(watch.Elapsed < TimeSpan.FromSeconds(5),
                $"Expected immediate failure on non-contention lock error, took {watch.Elapsed}");
        }
        finally
        {
            Directory.Delete(temp, recursive: true);
        }
    }

    [Fact]
    public void WindowsCacheRootAndHubDirsHonorLocalAppDataAndProgramFiles()
    {
        var temp = TestAssemblies.TempDir();
        try
        {
            var home = Path.Combine(temp, "User");
            var local = Path.Combine(temp, "LocalAppData");
            var appData = Path.Combine(temp, "Roaming");
            var pf = Path.Combine(temp, "ProgramFiles");
            var pf86 = Path.Combine(temp, "ProgramFilesX86");
            var custom = Path.Combine(temp, "CustomHub");
            Touch(Path.Combine(appData, "UnityHub", "secondaryInstallPath.json"),
                System.Text.Json.JsonSerializer.Serialize(custom));

            string? Lookup(Dictionary<string, string?> map, string k) => map.TryGetValue(k, out var v) ? v : null;

            Assert.Equal(
                Path.Combine(local, "unbound"),
                UnityInstallationLocator.CacheRoot(home, k => Lookup(new() { ["LOCALAPPDATA"] = local }, k), isWindows: true));
            Assert.Equal(
                Path.Combine(temp, "override"),
                UnityInstallationLocator.CacheRoot(home, k => Lookup(new()
                {
                    ["UNBOUND_CACHE_DIR"] = Path.Combine(temp, "override"),
                    ["LOCALAPPDATA"] = local,
                }, k), isWindows: true));

            var dirs = UnityInstallationLocator.HubDirs(home, isMacOs: false, isWindows: true, k => Lookup(new()
            {
                ["ProgramFiles"] = pf,
                ["ProgramFiles(x86)"] = pf86,
                ["APPDATA"] = appData,
            }, k));
            Assert.Equal(new[]
            {
                custom,
                Path.Combine(pf, "Unity", "Hub", "Editor"),
                Path.Combine(pf86, "Unity", "Hub", "Editor"),
                Path.Combine(home, "Unity", "Hub", "Editor"),
            }, dirs);

            // Unity.exe resolves to Editor/Data.
            var winRoot = Path.Combine(temp, "win", "6000.0.71f1");
            var winData = CreateFakeLinuxInstall(winRoot, withAllApiRefPlatforms: true);
            var winExe = Path.Combine(winRoot, "Editor", "Unity.exe");
            Touch(winExe);
            Assert.Equal(Path.GetFullPath(winData), UnityInstallationLocator.ResolveDataDir(winExe));
        }
        finally
        {
            Directory.Delete(temp, recursive: true);
        }
    }

    [Fact]
    public void BodyCommentsAndNonConstInitializerEditsHitStubCache()
    {
        var temp = TestAssemblies.TempDir();
        try
        {
            var unityDir = Path.Combine(temp, "unity");
            TestAssemblies.Compile(unityDir, "UnityEngine.CoreModule", @"
namespace UnityEngine
{
    public class Widget
    {
        public int Compute(int x) => x;
        public int Missing() => 0;
    }
}");
            var sourceDir = Path.Combine(temp, "managed", "UnityEngine");
            var outputDir = Path.Combine(temp, "generated", "6000.0");
            var implBinDir = Path.Combine(temp, "nostubs");
            var widgetSource = Path.Combine(sourceDir, "Widget.cs");

            const string v1 = @"
using System;
namespace UnityEngine
{
    public partial class Widget
    {
        private int _cached = 1;
        public int Value { get { return _cached; } set { _cached = value; } }
        public int Expr => _cached + 1;
        public Widget() : base() { _cached = 2; }
        public int Compute(int x)
        {
            int local = x + 1;
            return Helper(local);
        }
        private int Helper(int n)
        {
            int step = n * 2;
            return step;
        }
    }
}";
            const string v2 = @"
using System;
// Top-level comment added
namespace UnityEngine
{
    /// <summary>Updated XML documentation comment.</summary>
    public partial class Widget
    {
        private int _cached = 999; // non-const initializer changed
        public int Value
        {
            get { var v = _cached * 3; return v; }
            set { _cached = Math.Max(0, value); }
        }
        public int Expr { get { return _cached + 42; } }
        public Widget() { _cached = 123; }
        public int Compute(int /* inline comment */ x)
        {
            // Changed local variable name and logic
            int renamedLocal = x + 42;
            return Helper(renamedLocal) + 7;
        }
        private int Helper(int n)
        {
            int otherLocal = n * 10 - 3;
            return otherLocal;
        }
    }
}";

            Touch(widgetSource, v1);
            int buildCalls = 0;
            var options = new StubGenerationCache.EnsureOptions
            {
                ReleaseFamily = "test-family",
                UnityManagedEngineDir = unityDir,
                ImplSourceDir = sourceDir,
                OutputDir = outputDir,
                BuildNoStubsAssembly = () =>
                {
                    buildCalls++;
                    return TestAssemblies.Compile(implBinDir, "UnityEngine.CoreModule", File.ReadAllText(widgetSource));
                },
            };

            var first = StubGenerationCache.EnsureGenerated(options);
            Assert.False(first.CacheHit);
            Assert.Equal(1, buildCalls);

            File.WriteAllText(widgetSource, v2);
            var keyAfterBodyEdit = StubGenerationCache.ComputeInputKey("test-family", unityDir, null, sourceDir);
            Assert.Equal(first.InputKey, keyAfterBodyEdit);

            var second = StubGenerationCache.EnsureGenerated(options);
            Assert.True(second.CacheHit);
            Assert.Equal(1, buildCalls);
        }
        finally
        {
            Directory.Delete(temp, recursive: true);
        }
    }

    [Fact]
    public void ApiSurfaceEditsInvalidateStubCacheInputKey()
    {
        var temp = TestAssemblies.TempDir();
        try
        {
            var unityDir = Path.Combine(temp, "unity");
            TestAssemblies.Compile(unityDir, "UnityEngine.CoreModule",
                "namespace UnityEngine { public class Base { } }");
            var sourceDir = Path.Combine(temp, "managed", "UnityEngine");
            var csproj = Path.Combine(sourceDir, "UnityEngine.csproj");
            Touch(csproj, "<Project><PropertyGroup><DefineConstants>UNITY_ASSERTIONS</DefineConstants></PropertyGroup></Project>");
            var file = Path.Combine(sourceDir, "Surface.cs");

            const string baseline = @"
using System;
[assembly: System.Runtime.CompilerServices.InternalsVisibleTo(""FriendA"")]
namespace UnityEngine
{
    public enum Mode { None = 0, Fast = 1 }
    public interface IThing { void Run(); }
    public partial class Base { }
    [Obsolete(""v1"")]
    public partial class Surface<T> : Base where T : class
    {
        public const int Version = 1;
        private const int PrivateConst = 10;
        public int Prop { get; protected set; }
        public Surface() { }
        public int Calc(int x = 1) => x;
        protected virtual void Hook(string name) { }
#if UNITY_ASSERTIONS
        public void AssertOnly() { }
#endif
    }
}";
            Touch(file, baseline);
            string baseKey = StubGenerationCache.ComputeInputKey("test-family", unityDir, null, sourceDir);

            var mutations = new (string Label, string Mutated)[]
            {
                ("using directive", baseline.Replace("using System;", "using System;\nusing System.Text;")),
                ("assembly attribute", baseline.Replace("FriendA", "FriendB")),
                ("type attribute", baseline.Replace("[Obsolete(\"v1\")]", "[Obsolete(\"v2\")]")),
                ("base type", baseline.Replace(": Base", ": Base, IThing")),
                ("generic constraint", baseline.Replace("where T : class", "where T : struct")),
                ("public const value", baseline.Replace("public const int Version = 1;", "public const int Version = 2;")),
                ("private const value", baseline.Replace("private const int PrivateConst = 10;", "private const int PrivateConst = 11;")),
                ("enum member value", baseline.Replace("Fast = 1", "Fast = 2")),
                ("default parameter value", baseline.Replace("int x = 1", "int x = 2")),
                ("public signature return type", baseline.Replace("public int Calc(int x = 1)", "public long Calc(int x = 1)")),
                ("protected modifier", baseline.Replace("protected virtual void Hook", "public virtual void Hook")),
                ("property accessor modifier", baseline.Replace("protected set;", "private set;")),
                ("remove public member", baseline.Replace("public int Calc(int x = 1) => x;", "")),
                ("add public member", baseline.Replace("protected virtual void Hook(string name) { }", "protected virtual void Hook(string name) { }\n        public void Added() { }")),
                ("add public type", baseline + "\nnamespace UnityEngine { public class AddedType { } }"),
                ("partial modifier removed", baseline.Replace("public partial class Surface<T>", "public class Surface<T>")),
                ("private constructor added", baseline.Replace("public Surface() { }", "public Surface() { }\n        private Surface(int x) { }")),
                ("active #if branch member", baseline.Replace("public void AssertOnly() { }", "public void AssertOnly(int n) { }")),
                ("syntax error falls back to raw hash", baseline + "\npublic class Broken { @@@"),
            };

            foreach (var (label, mutated) in mutations)
            {
                File.WriteAllText(file, mutated);
                string key = StubGenerationCache.ComputeInputKey("test-family", unityDir, null, sourceDir);
                Assert.NotEqual(baseKey, key);
            }

            // Editing body inside active #if branch still hits the cache.
            File.WriteAllText(file, baseline.Replace("public void AssertOnly() { }", "public void AssertOnly() { int x = 123; }"));
            Assert.Equal(baseKey, StubGenerationCache.ComputeInputKey("test-family", unityDir, null, sourceDir));
        }
        finally
        {
            Directory.Delete(temp, recursive: true);
        }
    }
}

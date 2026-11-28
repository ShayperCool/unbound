using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.Loader;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public class EditStartupDomainReloadTests
    {
        [Fact]
        public void CompatGateIsEnabledForMeasured6000_0AndDisabledForUnmeasuredFamilies()
        {
            using (TestRelease.Pin(TestRelease.Measured))
                Assert.True(Compat.StartupImportDomainReloadMeasured);
            using (TestRelease.Pin(TestRelease.Unmeasured))
                Assert.False(Compat.StartupImportDomainReloadMeasured);
        }

        [Fact]
        public void HasCallbacksForMatchesPostprocessAllAssetsDispatchRules()
        {
            var fourArg = typeof(FourArgPostprocessor).GetMethod("OnPostprocessAllAssets", BindingFlags.Static | BindingFlags.NonPublic);
            var fiveArg = typeof(FiveArgPostprocessor).GetMethod("OnPostprocessAllAssets", BindingFlags.Static | BindingFlags.NonPublic);
            var empty = new ProjectImports.Changes();
            var withImported = new ProjectImports.Changes { Imported = new[] { "Assets/A.txt" } };

            Assert.False(AssetPostprocessing.HasCallbacksFor(new List<MethodInfo>(), withImported));
            Assert.False(AssetPostprocessing.HasCallbacksFor(new List<MethodInfo> { fourArg }, empty));
            Assert.True(AssetPostprocessing.HasCallbacksFor(new List<MethodInfo> { fourArg }, withImported));
            Assert.True(AssetPostprocessing.HasCallbacksFor(new List<MethodInfo> { fiveArg }, empty));
        }

        [Fact]
        public void CollectibleDomainReloadUnloadsOldContextResetsStaticsAndDelegatesAndKeepsEngineAssetsAndDirtyScriptedYaml()
        {
            var tempDir = Path.Combine(Path.GetTempPath(), "unbound-domain-reload-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(tempDir);
            var prevProject = ProjectInfo.ProjectPath;
            var prevUnbound = ProjectInfo.UnboundDirectoryPath;
            var prevUpdate = EditorApplication.update;
            var prevFilter = GameDomain.ImageFilter;
            try
            {
                ProjectInfo.ProjectPath = tempDir;
                ProjectInfo.UnboundDirectoryPath = Path.Combine(tempDir, "LibraryUnbound");
                Directory.CreateDirectory(Path.Combine(tempDir, "Assets"));
                GameDomain.ImageFilter = null;

                var asmName = "ReloadProbe_" + Guid.NewGuid().ToString("N").Substring(0, 8);
                var dllPath = CompileProbeAssembly(tempDir, asmName);
                var scriptGuid = "11111111111111111111111111111111";
                var gameAsm = new GameAssembly
                {
                    Name = asmName,
                    Dll = dllPath,
                    SourcePath = "Assets/Editor/Probe.cs",
                    Editor = true,
                    Sources = new[] { "Assets/Editor/Probe.cs" },
                };
                gameAsm.Scripts.Add(("StartupProbeAsset", scriptGuid, "", "StartupProbeAsset"));

                GameDomain.Load(new List<GameAssembly> { gameAsm }, facadeDir: null, collectible: true);

                var engineGuid = "22222222222222222222222222222222";
                var createdGuid = "33333333333333333333333333333333";
                var createdPath = "Assets/StartupProbeAsset.asset";
                File.WriteAllText(Path.Combine(tempDir, createdPath), "");

                var scriptObj = new MonoScript(Array.Empty<byte>(), "StartupProbeAsset", scriptGuid) { IsPersistentAsset = true };
                var scriptFile = new LoadedFile { Guid = scriptGuid, Path = "Assets/Editor/StartupProbeAsset.cs", MainObject = scriptObj };
                scriptFile.Objects[11500000] = scriptObj;
                AssetDatabaseRuntime.AddLoaded(scriptFile);

                var tex = new Texture2D(4, 4) { name = "KeptTexture" };
                var engineFile = new LoadedFile { Guid = engineGuid, Path = "Assets/Kept.png", MainObject = tex };
                engineFile.Objects[2800000] = tex;
                AssetDatabaseRuntime.AddLoaded(engineFile);

                int hostUpdateRuns = 0;
                EditorApplication.CallbackFunction hostHandler = () => hostUpdateRuns++;
                EditorApplication.update = hostHandler;

                RunEditStartupInDomain1(asmName, createdGuid, createdPath);

                bool collected = EditStartupDomainReload.Reload();
                Assert.True(collected);

                // No duplicate copies of the probe assembly remain in the AppDomain.
                var loadedCopies = AppDomain.CurrentDomain.GetAssemblies()
                    .Where(a => a.GetName().Name == asmName)
                    .ToList();
                Assert.Single(loadedCopies);

                var domain2Asm = GameDomain.Find(asmName);
                Assert.NotNull(domain2Asm);
                Assert.False(AssemblyLoadContext.GetLoadContext(domain2Asm).IsCollectible);

                // Domain 1 static fields reset in Domain 2.
                var holder = domain2Asm.GetType("StartupHolder");
                // Domain 2 is non-collectible so Default-context Type.GetType resolves game types normally.
                Assert.Same(holder, Type.GetType($"StartupHolder, {asmName}", throwOnError: false));
                Assert.False((bool)holder.GetField("StaticFlag").GetValue(null));
                Assert.False((bool)holder.GetField("UpdateQueued").GetValue(null));
                Assert.Equal(0, (int)holder.GetField("UpdateRuns").GetValue(null));

                // Domain 1 EditorApplication.update delegate stripped; host delegate preserved.
                EditorApplication.update?.Invoke();
                Assert.Equal(1, hostUpdateRuns);
                Assert.Equal(0, (int)holder.GetField("UpdateRuns").GetValue(null));

                // SessionState survived the domain reload.
                Assert.Equal("kept-value", SessionState.GetString("q861.reload.test", ""));

                // Pure engine-type loaded file stayed intact in AssetDatabaseRuntime without re-import.
                Assert.Same(engineFile, AssetDatabaseRuntime.LoadedOrNull(engineGuid));

                // Dirty scripted asset round-tripped in memory with Domain 2's CLR type and dirty state.
                var restoredFile = AssetDatabaseRuntime.LoadedOrNull(createdGuid);
                Assert.NotNull(restoredFile);
                var restoredAsset = restoredFile.MainObject;
                Assert.NotNull(restoredAsset);
                Assert.Same(domain2Asm, restoredAsset.GetType().Assembly);
                Assert.Equal(42, (int)restoredAsset.GetType().GetField("Value").GetValue(restoredAsset));
                Assert.True(EditorUtility.IsDirty(restoredAsset));

                AssetDatabase.RemoveCreatedForDomainReload(createdGuid);
                AssetDatabaseRuntime.EvictForDomainReload(createdGuid);
                AssetDatabaseRuntime.EvictForDomainReload(engineGuid);
                AssetDatabaseRuntime.EvictForDomainReload(scriptGuid);
                Object.DestroyImmediate(tex);
                Object.DestroyImmediate(scriptObj);
            }
            finally
            {
                EditorApplication.update = prevUpdate;
                GameDomain.ImageFilter = prevFilter;
                ProjectInfo.ProjectPath = prevProject;
                ProjectInfo.UnboundDirectoryPath = prevUnbound;
                SessionState.EraseString("q861.reload.test");
                try { Directory.Delete(tempDir, recursive: true); } catch { }
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void RunEditStartupInDomain1(string asmName, string createdGuid, string createdPath)
        {
            var domain1Asm = GameDomain.Find(asmName);
            Assert.NotNull(domain1Asm);
            Assert.True(AssemblyLoadContext.GetLoadContext(domain1Asm).IsCollectible);
            Assert.NotNull(GameDomain.ResolveType($"StartupHolder, {asmName}"));
            Assert.Null(Type.GetType($"StartupHolder, {asmName}", throwOnError: false));

            var holder = domain1Asm.GetType("StartupHolder");
            holder.GetMethod("RunStartup").Invoke(null, null);
            Assert.True((bool)holder.GetField("StaticFlag").GetValue(null));
            Assert.True((bool)holder.GetField("UpdateQueued").GetValue(null));

            var assetType = domain1Asm.GetType("StartupProbeAsset");
            var asset = ScriptableObject.CreateInstance(assetType);
            asset.name = "StartupProbeAsset";
            assetType.GetField("Value").SetValue(asset, 42);
            AssetDatabase.TrackCreated(createdGuid, createdPath, asset);
            EditorUtility.SetDirty(asset);
        }

        static string CompileProbeAssembly(string dir, string asmName)
        {
            const string source = @"
using UnityEditor;
using UnityEngine;

public class StartupProbeAsset : ScriptableObject
{
    public int Value = 7;
}

public static class StartupHolder
{
    public static bool StaticFlag;
    public static bool UpdateQueued;
    public static int UpdateRuns;

    public static void RunStartup()
    {
        StaticFlag = true;
        UpdateQueued = true;
        SessionState.SetString(""q861.reload.test"", ""kept-value"");
        EditorApplication.update += OnUpdate;
    }

    static void OnUpdate()
    {
        UpdateQueued = false;
        UpdateRuns++;
    }
}";
            var tree = CSharpSyntaxTree.ParseText(source);
            var refs = new List<MetadataReference>
            {
                MetadataReference.CreateFromFile(typeof(object).Assembly.Location),
                MetadataReference.CreateFromFile(typeof(UnityEngine.Object).Assembly.Location),
            };
            var runtimeDir = Path.GetDirectoryName(typeof(object).Assembly.Location);
            var sysRuntime = Path.Combine(runtimeDir, "System.Runtime.dll");
            if (File.Exists(sysRuntime)) refs.Add(MetadataReference.CreateFromFile(sysRuntime));

            var compilation = CSharpCompilation.Create(
                asmName,
                new[] { tree },
                refs,
                new CSharpCompilationOptions(OutputKind.DynamicallyLinkedLibrary));
            var dllPath = Path.Combine(dir, asmName + ".dll");
            var emit = compilation.Emit(dllPath);
            Assert.True(emit.Success, string.Join("\n", emit.Diagnostics));
            return dllPath;
        }

        sealed class FourArgPostprocessor : AssetPostprocessor
        {
            static void OnPostprocessAllAssets(string[] i, string[] d, string[] m, string[] mf) { }
        }

        sealed class FiveArgPostprocessor : AssetPostprocessor
        {
            static void OnPostprocessAllAssets(string[] i, string[] d, string[] m, string[] mf, bool r) { }
        }
    }
}

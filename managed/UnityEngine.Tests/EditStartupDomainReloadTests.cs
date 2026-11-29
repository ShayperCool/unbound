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
            using var release = TestRelease.Pin(TestRelease.Measured);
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
                GameDomain.SetExecutionOrders(new Dictionary<string, int> { { scriptGuid, -25 } });

                var engineGuid = "22222222222222222222222222222222";
                var createdGuid = "33333333333333333333333333333333";
                var createdPath = "Assets/StartupProbeAsset.asset";
                File.WriteAllText(Path.Combine(tempDir, createdPath), "");
                var cleanCreatedGuid = "33333333333333333333333333333334";
                var cleanCreatedPath = "Assets/CleanStartupProbeAsset.asset";
                File.WriteAllText(Path.Combine(tempDir, cleanCreatedPath), "");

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

                RunEditStartupInDomain1(asmName, createdGuid, createdPath, cleanCreatedGuid, cleanCreatedPath);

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

                // Execution orders survive the reload and rebind to Domain 2 types.
                var domain2AssetType = domain2Asm.GetType("StartupProbeAsset");
                Assert.True(ScriptMessages.ExecutionOrders.TryGetValue(domain2AssetType, out int order));
                Assert.Equal(-25, order);

                // Domain 1 static fields reset in Domain 2.
                var holder = domain2Asm.GetType("StartupHolder");
                Assert.Same(holder, Type.GetType($"StartupHolder, {asmName}", throwOnError: false));
                Assert.Same(domain2Asm.GetType("StartupUxmlData"), UnityEngine.UIElements.UxmlUtility.ParseType($"StartupUxmlData, {asmName}"));
                Assert.False((bool)holder.GetField("StaticFlag").GetValue(null));
                Assert.False((bool)holder.GetField("UpdateQueued").GetValue(null));
                Assert.Equal(0, (int)holder.GetField("UpdateRuns").GetValue(null));

                // Domain 1 delegates, wrapped SRP subscribers, DragAndDrop handlers, PlayerLoop, InputForUI, Lightmapping, and MainThreadContext state were cleared; host delegate preserved.
                EditorApplication.update?.Invoke();
                BeforeRenderHelper.Invoke();
                EditorApplication.RunEditorCallbacksNow();
                Assert.Equal(2, hostUpdateRuns);
                Assert.Equal(0, (int)holder.GetField("UpdateRuns").GetValue(null));
                Assert.Equal(0, (int)holder.GetField("DelayedRuns").GetValue(null));
                Assert.Equal(0, (int)holder.GetField("BeforeRenderRuns").GetValue(null));
                Assert.DoesNotContain(UnityEditor.MPE.ChannelService.s_Handlers.Values, list => list.Count > 0);
                Assert.Null(PlayerLoopDriver.CurrentLoop.subSystemList?.FirstOrDefault().updateDelegate);
                Assert.False(DragAndDrop.HasHandler(DragAndDropWindowTarget.sceneView));
                Assert.NotNull(Lightmapping.GetAdditionalBakeDelegate());
                Assert.True(Lightmapping.IsDefaultAdditionalBakeDelegate);
                float bakeProgress = 0f;
                bool bakeDone = false;
                Lightmapping.AdditionalBake(ref bakeProgress, ref bakeDone);
                Assert.True(bakeDone);
                Assert.False(UnityEngine.Experimental.GlobalIllumination.Lightmapping.HasCustomDelegate);
                MainThreadContext.Instance.RunPending();
                Assert.Equal(0, (int)holder.GetField("PostedRuns").GetValue(null));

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

                // Clean CreateAsset entry also stayed tracked in s_Created with Domain 2's CLR type.
                Assert.True(AssetDatabase.IsCreated(cleanCreatedGuid));
                var restoredCleanFile = AssetDatabaseRuntime.LoadedOrNull(cleanCreatedGuid);
                Assert.NotNull(restoredCleanFile);
                Assert.NotNull(restoredCleanFile.MainObject);
                Assert.Same(domain2Asm, restoredCleanFile.MainObject.GetType().Assembly);
                Assert.False(EditorUtility.IsDirty(restoredCleanFile.MainObject));

                AssetDatabase.RemoveCreatedForDomainReload(cleanCreatedGuid);
                AssetDatabaseRuntime.EvictForDomainReload(cleanCreatedGuid);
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

        [Fact]
        public void ExistingDirtyYamlAssetRoundTripsAndNonYamlLogsWarningAcrossReload()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var tempDir = Path.Combine(Path.GetTempPath(), "unbound-yaml-reload-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(tempDir);
            var prevProject = ProjectInfo.ProjectPath;
            var prevUnbound = ProjectInfo.UnboundDirectoryPath;
            var prevFilter = GameDomain.ImageFilter;
            var prevLog = Debug.unityLogger.logHandler;
            try
            {
                ProjectInfo.ProjectPath = tempDir;
                ProjectInfo.UnboundDirectoryPath = Path.Combine(tempDir, "LibraryUnbound");
                Directory.CreateDirectory(Path.Combine(tempDir, "Assets"));
                GameDomain.ImageFilter = null;

                var asmName = "YamlReloadProbe_" + Guid.NewGuid().ToString("N").Substring(0, 8);
                var dllPath = CompileProbeAssembly(tempDir, asmName);
                var scriptGuid = "44444444444444444444444444444444";
                var yamlGuid = "55555555555555555555555555555555";
                var yamlRel = "Assets/ExistingProbe.asset";
                var yamlDisk = Path.Combine(tempDir, yamlRel);
                File.WriteAllText(yamlDisk,
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n" +
                    "--- !u!114 &11400000\nMonoBehaviour:\n" +
                    "  m_ObjectHideFlags: 0\n  m_CorrespondingSourceObject: {fileID: 0}\n" +
                    "  m_PrefabInstance: {fileID: 0}\n  m_PrefabAsset: {fileID: 0}\n" +
                    "  m_GameObject: {fileID: 0}\n  m_Enabled: 1\n  m_EditorHideFlags: 0\n" +
                    $"  m_Script: {{fileID: 11500000, guid: {scriptGuid}, type: 3}}\n" +
                    "  m_Name: ExistingProbe\n  m_EditorClassIdentifier: \n  Value: 7\n");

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

                var scriptObj = new MonoScript(Array.Empty<byte>(), "StartupProbeAsset", scriptGuid) { IsPersistentAsset = true };
                var scriptFile = new LoadedFile { Guid = scriptGuid, Path = "Assets/Editor/StartupProbeAsset.cs", MainObject = scriptObj };
                scriptFile.Objects[11500000] = scriptObj;
                AssetDatabaseRuntime.AddLoaded(scriptFile);

                var log = new CapturingLogHandler();
                Debug.unityLogger.logHandler = log;

                var captured = CaptureExistingYamlAndNonYamlInDomain1(asmName, yamlGuid, yamlDisk, yamlRel);
                Assert.NotNull(captured);
                Assert.Contains(log.Warnings, w => w.Contains("dirty binary asset 'Assets/ExistingBinary.bin'", StringComparison.Ordinal));

                bool collected = EditStartupDomainReload.Reload();
                Assert.True(collected);

                EditStartupDomainReload.RestoreCapturedAssets(new List<EditStartupDomainReload.CapturedAsset> { captured });

                var domain2Asm = GameDomain.Find(asmName);
                var restoredFile = AssetDatabaseRuntime.LoadedOrNull(yamlGuid);
                Assert.NotNull(restoredFile);
                var restoredObj = restoredFile.MainObject;
                Assert.NotNull(restoredObj);
                Assert.Same(domain2Asm, restoredObj.GetType().Assembly);
                Assert.Equal(99, (int)restoredObj.GetType().GetField("Value").GetValue(restoredObj));
                Assert.True(EditorUtility.IsDirty(restoredObj));

                AssetDatabaseRuntime.EvictForDomainReload(yamlGuid);
                AssetDatabaseRuntime.EvictForDomainReload(scriptGuid);
                Object.DestroyImmediate(scriptObj);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevLog;
                GameDomain.ImageFilter = prevFilter;
                ProjectInfo.ProjectPath = prevProject;
                ProjectInfo.UnboundDirectoryPath = prevUnbound;
                try { Directory.Delete(tempDir, recursive: true); } catch { }
            }
        }

        [Fact]
        public void IsolatedEditStartupRunsSeparateInitializersBeforePostprocessAllAssetsAndReloads()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var tempDir = Path.Combine(Path.GetTempPath(), "unbound-initorder-reload-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(tempDir);
            var prevProject = ProjectInfo.ProjectPath;
            var prevUnbound = ProjectInfo.UnboundDirectoryPath;
            var prevReadOnly = ProjectInfo.ReadOnly;
            var prevFilter = GameDomain.ImageFilter;
            try
            {
                ProjectInfo.ProjectPath = tempDir;
                ProjectInfo.UnboundDirectoryPath = Path.Combine(tempDir, "LibraryUnbound");
                ProjectInfo.ReadOnly = true;
                Directory.CreateDirectory(Path.Combine(tempDir, "Assets"));
                GameDomain.ImageFilter = null;
                SessionState.EraseString("q861.sep.seen");

                var asmName = "SepInitProbe_" + Guid.NewGuid().ToString("N").Substring(0, 8);
                var dllPath = CompileSeparateInitAssembly(tempDir, asmName);
                var gameAsm = new GameAssembly
                {
                    Name = asmName,
                    Dll = dllPath,
                    SourcePath = "Assets/Editor/SepInit.cs",
                    Editor = true,
                    Sources = new[] { "Assets/Editor/SepInit.cs" },
                };

                GameDomain.Load(new List<GameAssembly> { gameAsm }, facadeDir: null, collectible: true);
                var changes = new ProjectImports.Changes { Imported = new[] { "Assets/Startup.txt" }, First = false };
                bool quit = EditorInitialization.RunIsolatedEditStartupImportForStart(changes);
                Assert.False(quit);

                // Separate [InitializeOnLoad], [InitializeOnLoadMethod], and [DidReloadScripts] all ran in Domain 1 before OnPostprocessAllAssets.
                Assert.Equal("ctor=True,method=True,reloaded=True,after=True,playing=False", SessionState.GetString("q861.sep.seen", ""));

                // Domain 1 was unloaded and replaced with non-collectible Domain 2 with fresh statics.
                var domain2Asm = GameDomain.Find(asmName);
                Assert.NotNull(domain2Asm);
                Assert.False(AssemblyLoadContext.GetLoadContext(domain2Asm).IsCollectible);
                Assert.False((bool)domain2Asm.GetType("SeparateInit").GetField("AfterReload").GetValue(null));
                Assert.False((bool)domain2Asm.GetType("SeparateMethodInit").GetField("Ready").GetValue(null));
            }
            finally
            {
                GameDomain.ImageFilter = prevFilter;
                ProjectInfo.ProjectPath = prevProject;
                ProjectInfo.UnboundDirectoryPath = prevUnbound;
                ProjectInfo.ReadOnly = prevReadOnly;
                SessionState.EraseString("q861.sep.seen");
                try { Directory.Delete(tempDir, recursive: true); } catch { }
            }
        }

        [Fact]
        public void IsolatedEditStartupExitLeavesSessionNotPlayingWithoutReload()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var tempDir = Path.Combine(Path.GetTempPath(), "unbound-exit-startup-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(tempDir);
            var prevProject = ProjectInfo.ProjectPath;
            var prevUnbound = ProjectInfo.UnboundDirectoryPath;
            var prevReadOnly = ProjectInfo.ReadOnly;
            var prevFilter = GameDomain.ImageFilter;
            var prevPlaying = EditorSession.IsPlaying;
            try
            {
                ProjectInfo.ProjectPath = tempDir;
                ProjectInfo.UnboundDirectoryPath = Path.Combine(tempDir, "LibraryUnbound");
                ProjectInfo.ReadOnly = true;
                Directory.CreateDirectory(Path.Combine(tempDir, "Assets"));
                GameDomain.ImageFilter = null;
                EditorSession.IsPlaying = true;

                var asmName = "ExitStartupProbe_" + Guid.NewGuid().ToString("N").Substring(0, 8);
                var dllPath = EmitAssembly(tempDir, asmName, @"
using UnityEditor;
public class ExitPostprocessor : AssetPostprocessor
{
    static void OnPostprocessAllAssets(string[] i, string[] d, string[] m, string[] mf, bool r) => EditorApplication.Exit(0);
}");
                var gameAsm = new GameAssembly
                {
                    Name = asmName,
                    Dll = dllPath,
                    SourcePath = "Assets/Editor/ExitPostprocessor.cs",
                    Editor = true,
                    Sources = new[] { "Assets/Editor/ExitPostprocessor.cs" },
                };

                GameDomain.Load(new List<GameAssembly> { gameAsm }, facadeDir: null, collectible: true);
                var changes = new ProjectImports.Changes { Imported = new[] { "Assets/Startup.txt" }, First = false };
                bool quit = EditorInitialization.RunIsolatedEditStartupImportForStart(changes);
                Assert.True(quit);
                Assert.False(EditorSession.IsPlaying);
                Assert.True(AssemblyLoadContext.GetLoadContext(GameDomain.Find(asmName)).IsCollectible);
            }
            finally
            {
                typeof(PlayerLoopDriver).GetField("s_QuitRequested", BindingFlags.Static | BindingFlags.NonPublic)?.SetValue(null, false);
                typeof(PlayerLoopDriver).GetField("s_EditorExit", BindingFlags.Static | BindingFlags.NonPublic)?.SetValue(null, false);
                EditorSession.IsPlaying = prevPlaying;
                GameDomain.ImageFilter = prevFilter;
                ProjectInfo.ProjectPath = prevProject;
                ProjectInfo.UnboundDirectoryPath = prevUnbound;
                ProjectInfo.ReadOnly = prevReadOnly;
                try { Directory.Delete(tempDir, recursive: true); } catch { }
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static EditStartupDomainReload.CapturedAsset CaptureExistingYamlAndNonYamlInDomain1(string asmName, string yamlGuid, string yamlDisk, string yamlRel)
        {
            var docs = EditStartupDomainReload.ParseYamlDocuments(File.ReadAllText(yamlDisk));
            var file = AssetDatabaseRuntime.LoadYamlFromDocuments(yamlGuid, yamlRel, 11400000, docs);
            Assert.NotNull(file);
            var asset = file.MainObject;
            Assert.NotNull(asset);
            asset.GetType().GetField("Value").SetValue(asset, 99);
            EditorUtility.SetDirty(asset);

            var binCaptured = EditStartupDomainReload.CaptureExistingDirtyAsset(yamlGuid, file, "binary", yamlDisk, "Assets/ExistingBinary.bin", 11400000);
            Assert.Null(binCaptured);
            var yamlCaptured = EditStartupDomainReload.CaptureExistingDirtyAsset(yamlGuid, file, "yaml", yamlDisk, yamlRel, 11400000);
            AssetDatabaseRuntime.EvictForDomainReload(yamlGuid);
            return yamlCaptured;
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void RunEditStartupInDomain1(string asmName, string createdGuid, string createdPath, string cleanCreatedGuid, string cleanCreatedPath)
        {
            var domain1Asm = GameDomain.Find(asmName);
            Assert.NotNull(domain1Asm);
            Assert.True(AssemblyLoadContext.GetLoadContext(domain1Asm).IsCollectible);
            Assert.NotNull(GameDomain.ResolveType($"StartupHolder, {asmName}"));
            Assert.NotNull(GameDomain.ResolveType($"System.Collections.Generic.List`1[[StartupHolder, {asmName}]], System.Collections"));
            Assert.Null(Type.GetType($"StartupHolder, {asmName}", throwOnError: false));

            var holder = domain1Asm.GetType("StartupHolder");
            holder.GetMethod("RunStartup").Invoke(null, null);
            Assert.True((bool)holder.GetField("StaticFlag").GetValue(null));
            Assert.True((bool)holder.GetField("UpdateQueued").GetValue(null));

            var delayedAction = (EditorApplication.CallbackFunction)Delegate.CreateDelegate(
                typeof(EditorApplication.CallbackFunction), holder.GetMethod("OnDelayed", BindingFlags.Static | BindingFlags.NonPublic));
            EditorApplication.CallDelayed(delayedAction, 0d);

            var chanHandler = (Action<int, byte[]>)Delegate.CreateDelegate(
                typeof(Action<int, byte[]>), holder.GetMethod("OnChannel", BindingFlags.Static | BindingFlags.NonPublic));
            UnityEditor.MPE.ChannelService.GetOrCreateChannel("q861-test", chanHandler);

            var inputMethod = typeof(EditStartupDomainReloadTests)
                .GetMethod(nameof(ConsumeInputFor), BindingFlags.Static | BindingFlags.NonPublic)
                .MakeGenericMethod(holder);
            var inputHandler = (UnityEngine.InputForUI.EventConsumer)Delegate.CreateDelegate(
                typeof(UnityEngine.InputForUI.EventConsumer), inputMethod);
            UnityEngine.InputForUI.EventProvider.Subscribe(inputHandler);

            var missingCharMethod = typeof(EditStartupDomainReloadTests)
                .GetMethod(nameof(OnMissingCharFor), BindingFlags.Static | BindingFlags.NonPublic)
                .MakeGenericMethod(holder);
            var missingCharHandler = (UnityEngine.TextCore.Text.TextGenerator.MissingCharacterEventCallback)Delegate.CreateDelegate(
                typeof(UnityEngine.TextCore.Text.TextGenerator.MissingCharacterEventCallback), missingCharMethod);
            UnityEngine.TextCore.Text.TextGenerator.OnMissingCharacter += missingCharHandler;

            // Also test UxmlUtility.ParseType honoring explicit non-game assembly qualifier and generic collectible-domain types.
            Assert.Same(typeof(System.Collections.Generic.List<>).MakeGenericType(domain1Asm.GetType("StartupUxmlData")),
                UnityEngine.UIElements.UxmlUtility.ParseType($"System.Collections.Generic.List`1[[StartupUxmlData, {asmName}]], System.Collections"));
            Assert.Same(typeof(EditStartupDomainReloadTests),
                UnityEngine.UIElements.UxmlUtility.ParseType(typeof(EditStartupDomainReloadTests).AssemblyQualifiedName));

            // Post a Domain-1 continuation to MainThreadContext to verify ResetForDomainReload strips it.
            var postMethod = (System.Threading.SendOrPostCallback)Delegate.CreateDelegate(
                typeof(System.Threading.SendOrPostCallback), holder.GetMethod("OnPosted", BindingFlags.Static | BindingFlags.NonPublic));
            MainThreadContext.Instance.Post(postMethod, null);

            Assert.NotEmpty(Unity.Properties.TypeUtility.GetTypeDisplayName(holder));
            var uxmlData = Activator.CreateInstance(domain1Asm.GetType("StartupUxmlData"));
            Assert.NotNull(UnityEngine.UIElements.UxmlSerializedDataUtility.CopySerialized(uxmlData));

            var assetType = domain1Asm.GetType("StartupProbeAsset");
            var asset = ScriptableObject.CreateInstance(assetType);
            asset.name = "StartupProbeAsset";
            assetType.GetField("Value").SetValue(asset, 42);
            AssetDatabase.TrackCreated(createdGuid, createdPath, asset);
            EditorUtility.SetDirty(asset);

            var cleanAsset = ScriptableObject.CreateInstance(assetType);
            cleanAsset.name = "CleanStartupProbeAsset";
            AssetDatabase.TrackCreated(cleanCreatedGuid, cleanCreatedPath, cleanAsset);
            EditorUtility.ClearDirty(cleanAsset);
        }

        static string CompileProbeAssembly(string dir, string asmName)
        {
            const string source = @"
using System;
using Unity.Collections;
using UnityEditor;
using UnityEditor.Rendering;
using UnityEngine;
using UnityEngine.Experimental.GlobalIllumination;
using UnityEngine.LowLevel;
using UnityEngine.Rendering;

public class StartupProbeAsset : ScriptableObject
{
    public int Value = 7;
}

[Serializable]
public class StartupUxmlData
{
    public int Number = 3;
}

public static class StartupHolder
{
    public static bool StaticFlag;
    public static bool UpdateQueued;
    public static int UpdateRuns;
    public static int DelayedRuns;
    public static int BeforeRenderRuns;
    public static int PostedRuns;

    public static void RunStartup()
    {
        StaticFlag = true;
        UpdateQueued = true;
        SessionState.SetString(""q861.reload.test"", ""kept-value"");
        EditorApplication.update += OnUpdate;
        Application.onBeforeRender += OnBeforeRender;
        GraphicsSettings.Subscribe<RenderingLayersLimitSettings>(OnSrpChanged);
        GraphicsSettings.Subscribe<RenderingLayersLimitSettings>(OnSrpChanged);
        AudioSettings.Mobile.OnMuteStateChanged += OnMuteChanged;
        RemoteSettings.Completed += OnRemoteCompleted;
        CustomRenderTextureManager.textureLoaded += OnCustomTexLoaded;
        UnityEditor.Lightmapping.SetAdditionalBakeDelegate(OnAdditionalBake);
        UnityEngine.Experimental.GlobalIllumination.Lightmapping.SetDelegate(OnRequestLights);
        DragAndDrop.AddDropHandler(OnProjectDrop);
        DragAndDrop.AddDropHandler(OnSceneDrop);
        var loop = PlayerLoop.GetDefaultPlayerLoop();
        loop.subSystemList[0].updateDelegate += OnLoopTick;
        PlayerLoop.SetPlayerLoop(loop);
    }

    static void OnUpdate()
    {
        UpdateQueued = false;
        UpdateRuns++;
    }

    static void OnDelayed() => DelayedRuns++;
    static void OnBeforeRender() => BeforeRenderRuns++;
    static void OnPosted(object state) => PostedRuns++;
    static void OnChannel(int id, byte[] data) { }
    static void OnSrpChanged(RenderingLayersLimitSettings s, string p) { }
    static void OnMuteChanged(bool muted) { }
    static void OnRemoteCompleted(bool wasUpdated, bool settingsChanged, int response) { }
    static void OnCustomTexLoaded(CustomRenderTexture tex) { }
    static void OnAdditionalBake(ref float progress, ref bool done) { progress = 1f; done = true; }
    static void OnRequestLights(Light[] requests, NativeArray<LightDataGI> output) { }
    static DragAndDropVisualMode OnProjectDrop(int id, string path, bool perform) => DragAndDropVisualMode.None;
    static DragAndDropVisualMode OnSceneDrop(UnityEngine.Object dropUpon, Vector3 wp, Vector2 vp, Transform parent, bool perform) => DragAndDropVisualMode.None;
    static void OnLoopTick() { }
}";
            return EmitAssembly(dir, asmName, source);
        }

        static bool ConsumeInputFor<T>(in UnityEngine.InputForUI.Event ev) => false;
        static void OnMissingCharFor<T>(uint unicode, int stringIndex, UnityEngine.TextCore.Text.TextInfo text, UnityEngine.TextCore.Text.FontAsset fontAsset) { }

        static string CompileSeparateInitAssembly(string dir, string asmName)
        {
            const string source = @"
using UnityEditor;
using UnityEditor.Callbacks;

[InitializeOnLoad]
public static class SeparateInit
{
    public static bool Ready;
    public static bool AfterReload;

    static SeparateInit()
    {
        Ready = true;
        AssemblyReloadEvents.afterAssemblyReload += () => AfterReload = true;
    }
}

public static class SeparateMethodInit
{
    public static bool Ready;
    public static bool Reloaded;

    [InitializeOnLoadMethod]
    static void OnLoad() => Ready = true;

    [DidReloadScripts]
    static void OnReload() => Reloaded = true;
}

public class SeparatePostprocessor : AssetPostprocessor
{
    static void OnPostprocessAllAssets(string[] imported, string[] deleted, string[] moved, string[] movedFrom, bool didDomainReload)
    {
        SessionState.SetString(""q861.sep.seen"",
            $""ctor={SeparateInit.Ready},method={SeparateMethodInit.Ready},reloaded={SeparateMethodInit.Reloaded},after={SeparateInit.AfterReload},playing={EditorApplication.isPlayingOrWillChangePlaymode}"");
    }
}";
            return EmitAssembly(dir, asmName, source);
        }

        static string EmitAssembly(string dir, string asmName, string source)
        {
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

        [Fact]
        public void EventProviderClearDomainStateReinitializesWhenEngineRegistrationsRemain()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var tempDir = Path.Combine(Path.GetTempPath(), "unbound-eventprovider-reload-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(tempDir);
            var prevFilter = GameDomain.ImageFilter;
            UnityEngine.InputForUI.EventConsumer engineConsumer = (in UnityEngine.InputForUI.Event ev) => false;
            try
            {
                GameDomain.ImageFilter = null;
                var asmName = "InputProviderProbe_" + Guid.NewGuid().ToString("N").Substring(0, 8);
                var dllPath = EmitAssembly(tempDir, asmName, "public sealed class InputDomainMarker {}");
                var gameAsm = new GameAssembly { Name = asmName, Dll = dllPath, SourcePath = "Assets/Marker.cs", Editor = false, Sources = new[] { "Assets/Marker.cs" } };
                GameDomain.Load(new List<GameAssembly> { gameAsm }, facadeDir: null, collectible: true);
                var oldContext = GameDomain.CurrentContext;
                var markerType = GameDomain.Find(asmName).GetType("InputDomainMarker");

                UnityEngine.InputForUI.EventProvider.Subscribe(engineConsumer);
                var domainImpl = (UnityEngine.InputForUI.IEventProviderImpl)Activator.CreateInstance(typeof(DomainScopedProvider<>).MakeGenericType(markerType));
                var domainBackup = (UnityEngine.InputForUI.IEventProviderImpl)Activator.CreateInstance(typeof(DomainScopedProvider<>).MakeGenericType(markerType));
                UnityEngine.InputForUI.EventProvider.SetInputSystemProvider(domainBackup);
                UnityEngine.InputForUI.EventProvider.SetMockProvider(domainImpl);

                UnityEngine.InputForUI.EventProvider.ClearDomainState(oldContext);

                var implField = typeof(UnityEngine.InputForUI.EventProvider).GetField("s_impl", BindingFlags.Static | BindingFlags.NonPublic);
                var backupField = typeof(UnityEngine.InputForUI.EventProvider).GetField("s_implMockBackup", BindingFlags.Static | BindingFlags.NonPublic);
                var initField = typeof(UnityEngine.InputForUI.EventProvider).GetField("m_IsInitialized", BindingFlags.Static | BindingFlags.NonPublic);
                Assert.Null(backupField.GetValue(null));
                Assert.IsType<UnityEngine.InputForUI.InputManagerProvider>(implField.GetValue(null));
                Assert.True((bool)initField.GetValue(null));
            }
            finally
            {
                UnityEngine.InputForUI.EventProvider.Unsubscribe(engineConsumer);
                GameDomain.ImageFilter = prevFilter;
                try { Directory.Delete(tempDir, recursive: true); } catch { }
            }
        }

        [Fact]
        public void UxmlParseTypePrefersActiveDomainOverPinnedStaleCollectibleAndHonorsAssemblyQualifier()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var tempDir = Path.Combine(Path.GetTempPath(), "unbound-uxml-reload-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(tempDir);
            var prevProject = ProjectInfo.ProjectPath;
            var prevUnbound = ProjectInfo.UnboundDirectoryPath;
            var prevFilter = GameDomain.ImageFilter;
            Assembly pinnedDomain1 = null;
            try
            {
                ProjectInfo.ProjectPath = tempDir;
                ProjectInfo.UnboundDirectoryPath = Path.Combine(tempDir, "LibraryUnbound");
                Directory.CreateDirectory(Path.Combine(tempDir, "Assets"));
                GameDomain.ImageFilter = null;

                var asmName = "UxmlShadowProbe_" + Guid.NewGuid().ToString("N").Substring(0, 8);
                var dllPath = EmitAssembly(tempDir, asmName, @"
namespace UnityEngine.Tests
{
    public sealed class ShadowProbeType {}
}
public sealed class ReloadedUxmlOnlyType {}");
                var gameAsm = new GameAssembly { Name = asmName, Dll = dllPath, SourcePath = "Assets/UxmlShadow.cs", Editor = false, Sources = new[] { "Assets/UxmlShadow.cs" } };
                GameDomain.Load(new List<GameAssembly> { gameAsm }, facadeDir: null, collectible: true);
                pinnedDomain1 = GameDomain.Find(asmName);
                Assert.NotNull(pinnedDomain1);

                // Reload while keeping pinnedDomain1 alive so stale collectible Domain 1 stays in AppDomain.
                EditStartupDomainReload.Reload();
                var domain2Asm = GameDomain.Find(asmName);
                Assert.NotNull(domain2Asm);
                Assert.NotSame(pinnedDomain1, domain2Asm);

                // Unqualified type resolves to active Domain 2 rather than pinned stale collectible Domain 1.
                Assert.Same(domain2Asm.GetType("ReloadedUxmlOnlyType"),
                    UnityEngine.UIElements.UxmlUtility.ParseType("ReloadedUxmlOnlyType"));
                // Explicit non-game assembly qualifier resolves to UnityEngine.Tests' ShadowProbeType, not GameDomain's colliding type.
                var hostTypeName = $"{typeof(ShadowProbeType).FullName}, {typeof(ShadowProbeType).Assembly.GetName().Name}";
                Assert.Same(typeof(ShadowProbeType), UnityEngine.UIElements.UxmlUtility.ParseType(hostTypeName));
                // Explicit game assembly qualifier resolves to Domain 2's colliding type.
                Assert.Same(domain2Asm.GetType("UnityEngine.Tests.ShadowProbeType"),
                    UnityEngine.UIElements.UxmlUtility.ParseType($"UnityEngine.Tests.ShadowProbeType, {asmName}"));
                GC.KeepAlive(pinnedDomain1);
            }
            finally
            {
                GameDomain.ImageFilter = prevFilter;
                ProjectInfo.ProjectPath = prevProject;
                ProjectInfo.UnboundDirectoryPath = prevUnbound;
                try { Directory.Delete(tempDir, recursive: true); } catch { }
            }
        }

        sealed class DomainScopedProvider<T> : UnityEngine.InputForUI.IEventProviderImpl
        {
            public uint playerCount => 0;
            public void Initialize() { }
            public void Shutdown() { }
            public void Update() { }
            public void OnFocusChanged(bool focus) { }
            public bool RequestCurrentState(UnityEngine.InputForUI.Event.Type type) => false;
        }

        sealed class CapturingLogHandler : ILogHandler
        {
            internal readonly List<string> Warnings = new List<string>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
            {
                if (logType == LogType.Warning) Warnings.Add(args.Length == 0 ? format : string.Format(format, args));
            }
            public void LogException(Exception exception, Object context) { }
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

    public sealed class ShadowProbeType { }
}

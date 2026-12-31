using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using Unbound.Compiler;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.Build;
using UnityEditor.Build.Reporting;
using UnityEngine;

namespace Unbound.Host;

internal sealed class BuildCallbackScriptInfo
{
    public string ClassName { get; set; } = "";
    public string Guid { get; set; } = "";
    public string? Namespace { get; set; }
    public string FileName { get; set; } = "";
}

internal sealed class BuildCallbackAssemblyMeta
{
    public string? Asmdef { get; set; }
    public bool Editor { get; set; }
    public List<string> Sources { get; set; } = new();
    public List<string> Defines { get; set; } = new();
    public List<string> References { get; set; } = new();
    public string? RootNamespace { get; set; }
    public bool AllowUnsafe { get; set; }
    public string? ResponseFile { get; set; }
    public List<string>? ResponseFileDefines { get; set; }
}

internal sealed class BuildCallbacksSetup
{
    public CompileRequest Compilation { get; set; } = new();
    public string Release { get; set; } = "";
    public string FacadeDir { get; set; } = "";
    public string UnboundDir { get; set; } = "";
    public string WorkingDirectory { get; set; } = "";
    public string Platform { get; set; } = "";
    public string? IosSdk { get; set; }
    public string? ProductName { get; set; }
    public string? CompanyName { get; set; }
    public string? Identifier { get; set; }
    public string? BundleVersion { get; set; }
    public List<string>? ScriptingDefines { get; set; }
    public Dictionary<string, List<string>>? ScriptingDefinesByGroup { get; set; }
    public List<string> NativePlugins { get; set; } = new();
    public List<string> PreloadedNativePlugins { get; set; } = new();
    public List<string> ExtraPlugins { get; set; } = new();
    public string FrameworkDir { get; set; } = "";
    public bool DeferInitializeOnLoad { get; set; }
    public Dictionary<string, List<BuildCallbackScriptInfo>> Scripts { get; set; } = new();
    public Dictionary<string, BuildCallbackAssemblyMeta> AssemblyMeta { get; set; } = new();
    public List<PackageConfig> Packages { get; set; } = new();
}

internal sealed class BuildCallbacksPrepareResponse
{
    public int Failed { get; set; }
    public List<string> Errors { get; set; } = new();
    public int InitializedCount { get; set; }
    public int PreprocessCount { get; set; }
    public int PostGenerateGradleCount { get; set; }
    public int PostprocessCount { get; set; }
    public List<string> ExcludedPlugins { get; set; } = new();
}

internal sealed class RunBuildCallbacksRequest
{
    public string Phase { get; set; } = "";
    public string Platform { get; set; } = "Android";
    public string? IosSdk { get; set; }
    public string OutputPath { get; set; } = "";
    public string? GradlePath { get; set; }
    public bool Release { get; set; } = true;
    public bool Aab { get; set; }
    public ulong TotalSize { get; set; }
    public double ElapsedMs { get; set; }
    public bool Succeeded { get; set; } = true;
}

internal sealed class AdditionalStreamingAssetEntry
{
    public string SourcePath { get; set; } = "";
    public string TargetRelativePath { get; set; } = "";
}

internal sealed class PreloadedAssetEntry
{
    public string Guid { get; set; } = "";
    public long FileId { get; set; }
}

internal sealed class RunBuildCallbacksResponse
{
    public List<string> Invoked { get; set; } = new();
    public List<AdditionalStreamingAssetEntry> AdditionalStreamingAssets { get; set; } = new();
    public List<string> ExcludedPlugins { get; set; } = new();
    public List<PreloadedAssetEntry> PreloadedAssets { get; set; } = new();
}

internal sealed class ImportScriptedAssetItem
{
    public string Guid { get; set; } = "";
    public string Path { get; set; } = "";
    public string File { get; set; } = "";
    public string ImporterGuid { get; set; } = "";
    public long ImporterFileId { get; set; } = 11500000;
}

internal sealed class ImportScriptedAssetsRequest
{
    public List<ImportScriptedAssetItem> Assets { get; set; } = new();
}

internal sealed class ImportedScriptedAssetResult
{
    public string Guid { get; set; } = "";
    public long MainFileId { get; set; }
    public string Yaml { get; set; } = "";
}

internal sealed class ImportScriptedAssetsResponse
{
    public List<ImportedScriptedAssetResult> Assets { get; set; } = new();
}

internal sealed class ScanPluginTypesRequest
{
    public List<string> DllPaths { get; set; } = new();
    public List<string> PreserveScanDllPaths { get; set; } = new();
    public Dictionary<string, List<string>> LinkXmlWildcards { get; set; } = new(StringComparer.OrdinalIgnoreCase);
}

internal sealed class ScannedPluginType
{
    public string Assembly { get; set; } = "";
    public string FullName { get; set; } = "";
}

internal sealed class ScanPluginTypesResponse
{
    public List<ScannedPluginType> Types { get; set; } = new();
    public List<ScannedPluginType> SerializableTypes { get; set; } = new();
    public List<string> BinaryFormatterRdTypes { get; set; } = new();
    public List<string> OdinSerializerRdTypes { get; set; } = new();
    public List<ScannedPluginType> DynamicDependencyTypes { get; set; } = new();
    public List<string> RootAssemblies { get; set; } = new();
    public List<string> InitializerAssemblies { get; set; } = new();
    public Dictionary<string, List<string>> AssemblyReferences { get; set; } = new(StringComparer.Ordinal);
    public Dictionary<string, Dictionary<string, List<string>>> ExpandedLinkXmlTypes { get; set; } = new(StringComparer.OrdinalIgnoreCase);
}

internal sealed class BakeScriptedAssetItem
{
    public string Guid { get; set; } = "";
    public string OutputPath { get; set; } = "";
    public string SicoOutputPath { get; set; } = "";
    public string HierarchyOutputPath { get; set; } = "";
}

internal sealed class BakeScriptedAssetsRequest
{
    public List<BakeScriptedAssetItem> Assets { get; set; } = new();
    public string FallbackOutputDir { get; set; } = "";
    public List<string> CustomPipelineGuids { get; set; } = new();
}

internal sealed class BakedSicoAssetResult
{
    public string Guid { get; set; } = "";
    public string SicoPath { get; set; } = "";
    public string HierarchyPath { get; set; } = "";
    public long MainFileId { get; set; }
    public List<string> ExternalGuids { get; set; } = new();
}

internal sealed class SynthesizedRpGlobalSettingsResult
{
    public string PipelineType { get; set; } = "";
    public string Guid { get; set; } = "";
    public long FileId { get; set; }
    public string OutputPath { get; set; } = "";
}

internal sealed class BakeScriptedAssetsResponse
{
    public List<string> BakedGuids { get; set; } = new();
    public List<BakedSicoAssetResult> BakedSicoAssets { get; set; } = new();
    public List<SynthesizedRpGlobalSettingsResult> SynthesizedRpGlobals { get; set; } = new();
    public Dictionary<string, List<string>> GeneratedShadersByGuid { get; set; } = new();
}

internal sealed class RewriteMobileAssembliesRequest
{
    public string Directory { get; set; } = "";
    public List<string> SearchDirectories { get; set; } = new();
    public string FacadeDir { get; set; } = "";
    public string UnityRelease { get; set; } = "";
    public string Platform { get; set; } = "";
    public List<string> PluginDllNames { get; set; } = new();
}

internal sealed class MobilePluginScriptMetadata
{
    public long FileId { get; set; }
    public string TypeFullName { get; set; } = "";
    public bool IsScriptClass { get; set; }
    public bool IsPluginAsset { get; set; }
    public bool IsNested { get; set; }
}

internal sealed class MobileAssemblyBootMetadata
{
    public string IdentityName { get; set; } = "";
    public string IdentityVersion { get; set; } = "";
    public bool IsReferenceAssembly { get; set; }
    public List<MobilePluginScriptMetadata> PluginScripts { get; set; } = new();
}

internal sealed class MobileRuntimeInitMethodMetadata
{
    public string AssemblyFileName { get; set; } = "";
    public string TypeFullName { get; set; } = "";
    public string MethodName { get; set; } = "";
}

internal sealed class RewriteMobileAssembliesResponse
{
    public int Rewritten { get; set; }
    public List<string> PassesExecuted { get; set; } = new();
    public string? EngineMathDll { get; set; }
    public bool HasBootMetadata { get; set; }
    public Dictionary<string, MobileAssemblyBootMetadata> AssemblyMetadata { get; set; } = new(StringComparer.OrdinalIgnoreCase);
    public List<MobileRuntimeInitMethodMetadata> RuntimeInitMethods { get; set; } = new();
}

public static partial class BuildCallbacksHost
{
    static string s_WorkingDirectory = "";

    [UnmanagedCallersOnly]
    public static unsafe int InitializeNative(void* api)
    {
        if (api == null) return 1;
        Native.Initialize((NativeApi*)api);
        return 0;
    }

    internal static void ApplyPlayerSettings(BuildCallbacksSetup setup)
    {
        if (!string.IsNullOrEmpty(setup.ProductName))
            ProjectInfo.ProductName = setup.ProductName;
        if (!string.IsNullOrEmpty(setup.CompanyName))
            ProjectInfo.CompanyName = setup.CompanyName;
        if (!string.IsNullOrEmpty(setup.Identifier))
            ProjectInfo.Identifier = setup.Identifier;
        if (!string.IsNullOrEmpty(setup.BundleVersion))
            ProjectInfo.BundleVersion = setup.BundleVersion;
        if (setup.ScriptingDefines != null)
            ProjectInfo.Defines = setup.ScriptingDefines.ToArray();
        if (setup.ScriptingDefinesByGroup != null)
        {
            PlayerSettings.s_SetDefines.Clear();
            ProjectInfo.DefinesByGroup = setup.ScriptingDefinesByGroup.ToDictionary(
                p => p.Key, p => p.Value?.ToArray() ?? Array.Empty<string>(), StringComparer.Ordinal);
        }
    }

    internal static BuildCallbacksPrepareResponse Prepare(BuildCallbacksSetup setup)
    {
        UnityEditor.Build.Content.ContentBuildInterface.ClearInspectCache();
        Application.s_BatchMode = true;
        var compiled = setup.Compilation.Assemblies.Count > 0
            ? Entry.Compiler.Compile(setup.Compilation)
            : new CompileResponse();
        if (compiled.Failed > 0)
        {
            var errors = new List<string>();
            foreach (var asm in compiled.Assemblies)
            {
                if (asm.Status == "failed")
                {
                    foreach (var err in asm.Errors)
                        errors.Add($"[{asm.Name}] {err}");
                }
            }
            return new BuildCallbacksPrepareResponse { Failed = compiled.Failed, Errors = errors };
        }

        s_WorkingDirectory = !string.IsNullOrEmpty(setup.WorkingDirectory) && Directory.Exists(setup.WorkingDirectory)
            ? setup.WorkingDirectory
            : setup.Compilation.ProjectPath;
        ProjectInfo.ProjectPath = s_WorkingDirectory;
        ProjectInfo.ProjectRootPath = setup.Compilation.ProjectPath;
        ProjectInfo.AssetsPath = Path.Combine(s_WorkingDirectory, "Assets");
        if (!string.IsNullOrEmpty(setup.UnboundDir))
            ProjectInfo.UnboundDirectoryPath = setup.UnboundDir;
        ProjectInfo.UnityVersion = setup.Release;
        if (setup.Packages != null && setup.Packages.Count > 0)
        {
            UnityEditor.PackageManager.PackageInfo.Register(setup.Packages.Select(p =>
                UnityEditor.PackageManager.PackageInfo.Create(
                    p.Name,
                    p.Version,
                    (UnityEditor.PackageManager.PackageSource)p.Source,
                    p.ResolvedPath,
                    p.DisplayName,
                    p.Description,
                    p.Category,
                    p.Type,
                    p.Keywords.ToArray(),
                    p.IsDirectDependency)));
            AssetDatabase.RegisterOfflinePackages(setup.Packages.Select(p =>
                (p.Name, p.ResolvedPath, p.Source is 3 or 4)));
        }
        GameDomain.FrameworkDir = !string.IsNullOrEmpty(setup.FrameworkDir)
            ? setup.FrameworkDir
            : setup.Compilation.BclReferences.Select(Path.GetDirectoryName).FirstOrDefault();
        GameDomain.NativePlugins = setup.NativePlugins ?? new List<string>();
        GameDomain.PreloadedNativePlugins = setup.PreloadedNativePlugins ?? new List<string>();
        ApplyPlayerSettings(setup);
        ApplyTargetBuildContext(setup.Platform, setup.IosSdk);
        PlayerSettings.RefreshApplicationIdentifier();

        var assemblies = new List<GameAssembly>();
        var added = new HashSet<string>(StringComparer.Ordinal);
        foreach (var result in compiled.Assemblies)
        {
            if (result.Dll == null) continue;
            var spec = setup.Compilation.Assemblies.First(a => a.Name == result.Name);
            var assembly = new GameAssembly
            {
                Name = result.Name,
                Dll = result.Dll,
                Pdb = result.Pdb,
                SourcePath = spec.Sources.FirstOrDefault(),
            };
            if (setup.AssemblyMeta != null && setup.AssemblyMeta.TryGetValue(result.Name, out var meta))
            {
                assembly.Asmdef = meta.Asmdef ?? "";
                assembly.Editor = meta.Editor;
                assembly.Sources = meta.Sources?.ToArray() ?? Array.Empty<string>();
                assembly.Defines = meta.Defines?.ToArray() ?? Array.Empty<string>();
                assembly.References = meta.References?.ToArray() ?? Array.Empty<string>();
                assembly.RootNamespace = meta.RootNamespace ?? "";
                assembly.AllowUnsafe = meta.AllowUnsafe;
                assembly.ResponseFile = meta.ResponseFile;
                assembly.ResponseFileDefines = meta.ResponseFileDefines?.ToArray();
            }
            if (setup.Scripts.TryGetValue(result.Name, out var scriptList) && scriptList.Count > 0)
            {
                foreach (var sc in scriptList)
                    assembly.Scripts.Add((sc.ClassName, sc.Guid, sc.Namespace, sc.FileName));
            }
            else
            {
                foreach (var srcFile in spec.Sources)
                {
                    string metaPath = srcFile + ".meta";
                    if (!File.Exists(metaPath)) continue;
                    string? guid = ReadMetaGuid(metaPath);
                    if (string.IsNullOrEmpty(guid)) continue;
                    string stem = Path.GetFileNameWithoutExtension(srcFile);
                    if (!string.IsNullOrEmpty(stem))
                        assembly.Scripts.Add((stem, guid, null, stem));
                }
            }
            assemblies.Add(assembly);
            added.Add(assembly.Name);
            foreach (var plugin in spec.Plugins)
            {
                string name = Path.GetFileNameWithoutExtension(plugin);
                if (added.Add(name))
                    assemblies.Add(new GameAssembly { Name = name, Dll = plugin, SourcePath = plugin, PluginGuid = GuidOf(plugin + ".meta") });
            }
        }
        if (setup.ExtraPlugins != null)
        {
            foreach (var plugin in setup.ExtraPlugins)
            {
                if (string.IsNullOrEmpty(plugin) || !File.Exists(plugin)) continue;
                string name = Path.GetFileNameWithoutExtension(plugin);
                if (added.Add(name))
                    assemblies.Add(new GameAssembly { Name = name, Dll = plugin, SourcePath = plugin, PluginGuid = GuidOf(plugin + ".meta") });
            }
        }
        if (!string.IsNullOrEmpty(setup.FacadeDir))
            Unbound.MonoTypeNames.FacadeDir = setup.FacadeDir;
        Game.InstallImageFilter(setup.FacadeDir ?? "");
        if (GameDomain.ImageFilter != null)
        {
            // Keep CoreCLR's runtime directory as the single BCL source for Cecil resolution so
            // Unity's NetStandard shim assemblies cannot form cross-directory type-forwarding cycles
            // (e.g., System.dll <-> System.Text.RegularExpressions.dll).
            var searchDirectories = new List<string>
            {
                Path.GetDirectoryName(typeof(UnityEngine.Object).Assembly.Location)!,
                setup.FacadeDir,
            };
            foreach (var a in assemblies)
            {
                var dir = Path.GetDirectoryName(a.Dll);
                if (!string.IsNullOrEmpty(dir)) searchDirectories.Add(dir);
            }
            searchDirectories.Add(System.Runtime.InteropServices.RuntimeEnvironment.GetRuntimeDirectory());
            AccessChecks.SetSearchDirectories(
                searchDirectories.Where(d => !string.IsNullOrEmpty(d)).Distinct(),
                assemblies.GroupBy(a => a.Name).ToDictionary(g => g.Key, g => g.First().Dll));
        }

        GameDomain.Load(assemblies, setup.FacadeDir);
        AccessChecks.ReleaseResolved();
        ConfigureHeadlessAssetBridge();
        AssetImporters.EnsureRegistered();
        ScriptedImports.RegisterExtensions(rewriteStale: false);

        var loadedAssemblies = GameDomain.Assemblies();
        List<string> initialized = new();
        if (!setup.DeferInitializeOnLoad)
        {
            string prevCwd = Directory.GetCurrentDirectory();
            string workDir = !string.IsNullOrEmpty(s_WorkingDirectory) && Directory.Exists(s_WorkingDirectory)
                ? s_WorkingDirectory
                : ProjectInfo.ProjectPath;
            bool changedCwd = !string.IsNullOrEmpty(workDir) && Directory.Exists(workDir);
            if (changedCwd) Directory.SetCurrentDirectory(workDir);
            try
            {
                initialized = BuildCallbackPipeline.RunInitializeOnLoad(loadedAssemblies);
            }
            finally
            {
                if (changedCwd && Directory.Exists(prevCwd))
                    Directory.SetCurrentDirectory(prevCwd);
            }
        }

        var discovered = BuildCallbackPipeline.Discover(loadedAssemblies);
        return new BuildCallbacksPrepareResponse
        {
            Failed = 0,
            InitializedCount = initialized.Count,
            PreprocessCount = discovered.PreprocessCount,
            PostGenerateGradleCount = discovered.PostGenerateGradleCount,
            PostprocessCount = discovered.PostprocessCount,
            ExcludedPlugins = AssetImporter.CollectExcludedBuildPlugins(),
        };
    }

    internal static void ApplyTargetBuildContext(string? platform, string? iosSdk)
    {
        if (!string.IsNullOrEmpty(platform))
        {
            switch (platform.ToLowerInvariant())
            {
                case "ios":
                case "iphone":
                case "ios-sim":
                case "iossim":
                    EditorUserBuildSettingsInfo.ActiveBuildTarget = BuildTarget.iOS;
                    EditorUserBuildSettingsInfo.ActiveGroup = BuildTargetGroup.iOS;
                    break;
                case "android":
                    EditorUserBuildSettingsInfo.ActiveBuildTarget = BuildTarget.Android;
                    EditorUserBuildSettingsInfo.ActiveGroup = BuildTargetGroup.Android;
                    break;
                case "webgl":
                    EditorUserBuildSettingsInfo.ActiveBuildTarget = BuildTarget.WebGL;
                    EditorUserBuildSettingsInfo.ActiveGroup = BuildTargetGroup.WebGL;
                    break;
                case "macos":
                case "osx":
                case "standaloneosx":
                    EditorUserBuildSettingsInfo.ActiveBuildTarget = BuildTarget.StandaloneOSX;
                    EditorUserBuildSettingsInfo.ActiveGroup = BuildTargetGroup.Standalone;
                    break;
                case "linux":
                case "linux64":
                case "standalonelinux64":
                    EditorUserBuildSettingsInfo.ActiveBuildTarget = BuildTarget.StandaloneLinux64;
                    EditorUserBuildSettingsInfo.ActiveGroup = BuildTargetGroup.Standalone;
                    break;
                case "windows":
                case "win64":
                case "standalonewindows64":
                    EditorUserBuildSettingsInfo.ActiveBuildTarget = BuildTarget.StandaloneWindows64;
                    EditorUserBuildSettingsInfo.ActiveGroup = BuildTargetGroup.Standalone;
                    break;
                case "standalone":
                    EditorUserBuildSettingsInfo.ActiveBuildTarget = OperatingSystem.IsMacOS()
                        ? BuildTarget.StandaloneOSX
                        : OperatingSystem.IsWindows()
                            ? BuildTarget.StandaloneWindows64
                            : BuildTarget.StandaloneLinux64;
                    EditorUserBuildSettingsInfo.ActiveGroup = BuildTargetGroup.Standalone;
                    break;
            }
        }

        if (!string.IsNullOrWhiteSpace(iosSdk))
        {
            PlayerSettings.iOS.s_BuildSdkVersionOverride = iosSdk.Trim().ToLowerInvariant() switch
            {
                "simulatorsdk" or "iphonesimulator" or "simulator" or "ios-sim" => iOSSdkVersion.SimulatorSDK,
                "devicesdk" or "iphoneos" or "device" => iOSSdkVersion.DeviceSDK,
                _ => null,
            };
        }
        else
        {
            PlayerSettings.iOS.s_BuildSdkVersionOverride = null;
        }
    }

    static string? GuidOf(string path)
    {
        if (!File.Exists(path)) return null;
        foreach (var line in File.ReadLines(path))
            if (line.StartsWith("guid: ", StringComparison.Ordinal)) return line.Substring(6).Trim();
        return null;
    }

    internal static RunBuildCallbacksResponse Run(RunBuildCallbacksRequest request)
    {
        UnityEditor.Build.Content.ContentBuildInterface.ClearInspectCache();
        var options = request.Release ? BuildOptions.None : BuildOptions.Development;
        var result = request.Phase == "postprocess"
            ? (request.Succeeded ? BuildResult.Succeeded : BuildResult.Failed)
            : BuildResult.Unknown;
        var elapsed = TimeSpan.FromMilliseconds(Math.Max(0, request.ElapsedMs));
        var startedAt = DateTime.UtcNow - elapsed;

        var (platform, platformGroup, fileRole) = request.Platform.ToLowerInvariant() switch
        {
            "ios" or "iphone" or "ios-sim" or "iossim" => (BuildTarget.iOS, BuildTargetGroup.iOS, "XcodeProject"),
            "macos" or "osx" or "standaloneosx" => (BuildTarget.StandaloneOSX, BuildTargetGroup.Standalone, "StandalonePlayer"),
            "linux" or "linux64" or "standalonelinux64" => (BuildTarget.StandaloneLinux64, BuildTargetGroup.Standalone, "StandalonePlayer"),
            "windows" or "win64" or "standalonewindows64" => (BuildTarget.StandaloneWindows64, BuildTargetGroup.Standalone, "StandalonePlayer"),
            "standalone" => (
                OperatingSystem.IsMacOS()
                    ? BuildTarget.StandaloneOSX
                    : OperatingSystem.IsWindows()
                        ? BuildTarget.StandaloneWindows64
                        : BuildTarget.StandaloneLinux64,
                BuildTargetGroup.Standalone,
                "StandalonePlayer"
            ),
            "webgl" => (BuildTarget.WebGL, BuildTargetGroup.WebGL, "WebGLPlayer"),
            _ => (
                BuildTarget.Android,
                BuildTargetGroup.Android,
                request.Aab ? "AndroidAppBundle" : "AndroidApk"
            ),
        };
        ApplyTargetBuildContext(request.Platform, request.IosSdk);

        var summary = BuildSummary.Create(
            platform: platform,
            platformGroup: platformGroup,
            outputPath: request.OutputPath,
            options: options,
            result: result,
            totalSize: request.TotalSize,
            totalTime: elapsed,
            startedAt: startedAt);

        BuildFile[] files = Array.Empty<BuildFile>();
        if (request.Phase == "postprocess" && !string.IsNullOrEmpty(request.OutputPath))
        {
            files = new[] { new BuildFile(1, request.OutputPath, fileRole, request.TotalSize) };
        }

        var report = BuildReport.Create(summary, files);
        var loaded = GameDomain.Assemblies();

        string prevCwd = Directory.GetCurrentDirectory();
        string workDir = !string.IsNullOrEmpty(s_WorkingDirectory) && Directory.Exists(s_WorkingDirectory)
            ? s_WorkingDirectory
            : ProjectInfo.ProjectPath;
        bool changedCwd = !string.IsNullOrEmpty(workDir) && Directory.Exists(workDir);
        if (changedCwd) Directory.SetCurrentDirectory(workDir);
        try
        {
            var additionalStreamingAssets = new List<AdditionalStreamingAssetEntry>();
            var excludedPlugins = new List<string>();
            List<string> invoked;
            if (request.Phase == "preprocess")
            {
                var buildOpts = new BuildPlayerOptions
                {
                    target = platform,
                    targetGroup = platformGroup,
                    locationPathName = request.OutputPath ?? string.Empty,
                    options = options,
                    scenes = EditorBuildSettings.scenes
                        .Where(s => s != null && s.enabled && !string.IsNullOrEmpty(s.path))
                        .Select(s => s.path)
                        .ToArray(),
                };
                var procInvoked = BuildCallbackPipeline.RunBuildPlayerProcessors(
                    loaded,
                    buildOpts,
                    out var streamingPairs);
                foreach (var (src, rel) in streamingPairs)
                {
                    additionalStreamingAssets.Add(new AdditionalStreamingAssetEntry
                    {
                        SourcePath = src,
                        TargetRelativePath = rel,
                    });
                }
                var preInvoked = BuildCallbackPipeline.RunPreprocessBuild(loaded, report);
                invoked = new List<string>(procInvoked.Count + preInvoked.Count);
                invoked.AddRange(procInvoked);
                invoked.AddRange(preInvoked);
                excludedPlugins = AssetImporter.CollectExcludedBuildPlugins();
            }
            else
            {
                invoked = request.Phase switch
                {
                    "post_generate_gradle" => BuildCallbackPipeline.RunPostGenerateGradleAndroidProject(loaded, request.GradlePath ?? string.Empty),
                    "postprocess" => BuildCallbackPipeline.RunPostprocessBuild(loaded, report),
                    _ => throw new ArgumentException($"unknown build callback phase `{request.Phase}`"),
                };
            }

            var preloadedAssets = new List<PreloadedAssetEntry>();
            if (string.Equals(request.Phase, "preprocess", StringComparison.OrdinalIgnoreCase))
            {
                var preloaded = UnityEditor.PlayerSettings.GetPreloadedAssets();
                if (preloaded != null)
                {
                    foreach (var obj in preloaded)
                    {
                        if (obj == null) continue;
                        if (AssetDatabaseRuntime.TryGetLocation(obj, out var g, out var fid)
                            && !string.IsNullOrEmpty(g) && g.Length == 32 && fid != 0)
                        {
                            preloadedAssets.Add(new PreloadedAssetEntry
                            {
                                Guid = g.ToLowerInvariant(),
                                FileId = fid,
                            });
                        }
                    }
                }
            }

            return new RunBuildCallbacksResponse
            {
                Invoked = invoked,
                AdditionalStreamingAssets = additionalStreamingAssets,
                ExcludedPlugins = excludedPlugins,
                PreloadedAssets = preloadedAssets,
            };
        }
        finally
        {
            if (changedCwd && Directory.Exists(prevCwd))
                Directory.SetCurrentDirectory(prevCwd);
        }
    }

    static string? ReadMetaGuid(string metaPath)
    {
        try
        {
            foreach (string line in File.ReadLines(metaPath))
            {
                string t = line.Trim();
                if (t.StartsWith("guid:", StringComparison.Ordinal))
                {
                    string g = t.Substring(5).Trim();
                    if (g.Length == 32) return g.ToLowerInvariant();
                }
            }
        }
        catch { }
        return null;
    }
}

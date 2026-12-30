using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Text.Json;
using Unbound.Runtime;
using Unbound.StandaloneHost;
using UnityEngine;
using UnityEngine.Rendering;

namespace Unbound.PlayerHost;

internal sealed class DesktopBootConfig
{
    public string DataDir { get; set; } = "";
    public string ManagedDir { get; set; } = "";
    public string FacadeDir { get; set; } = "";
    public string AssembliesDir { get; set; } = "";
    public string PluginsDir { get; set; } = "";
    public string StreamingAssetsDir { get; set; } = "";
    public string PersistentDataPath { get; set; } = "";
    public string PlayerPrefsPath { get; set; } = "";
    public string GraphicsDevice { get; set; } = "Vulkan";
    public string RenderingThreadingMode { get; set; } = "Direct";
    public int ScreenWidth { get; set; } = 1280;
    public int ScreenHeight { get; set; } = 720;
    public bool BatchMode { get; set; }
    public List<string> CommandLine { get; set; } = new();

    public string TargetOs { get; set; } = "";
    public string ProductName { get; set; } = "UnboundPlayer";
    public string CompanyName { get; set; } = "DefaultCompany";
    public string ProductGuid { get; set; } = "";
    public string CloudProjectId { get; set; } = "";
    public string BundleId { get; set; } = "com.unbound.player";
    public string Version { get; set; } = "1.0.0";
    public string UnityVersion { get; set; } = Compat.Measured6000_0;
    public string UnityRevision { get; set; } = "";
    public bool IsDevelopmentBuild { get; set; }
    public int DefaultScreenWidth { get; set; } = 1024;
    public int DefaultScreenHeight { get; set; } = 768;
    public byte FullscreenMode { get; set; } = 1;
    public bool ResizableWindow { get; set; }
    public bool DefaultIsNativeResolution { get; set; } = true;
    public bool RunInBackground { get; set; } = true;
    public string FirstScene { get; set; } = "";
    public List<(string Path, string Guid)> BuildScenes { get; set; } = new();
    public List<string> Tags { get; set; } = new();
    public List<string> Layers { get; set; } = new();
    public List<string> RenderingLayers { get; set; } = new();
    public List<(string Name, int Id, bool Locked)> SortingLayers { get; set; } = new();
    public double FixedDeltaTime { get; set; } = 0.02;
    public bool FixedDeltaTimeTicks { get; set; }
    public float MaximumDeltaTime { get; set; } = 0.33333334f;
    public float MaximumParticleDeltaTime { get; set; } = 0.03f;
    public float TimeScale { get; set; } = 1f;
    public int ActiveInputHandler { get; set; }
    public List<Input.InputAxis> InputAxes { get; set; } = new();
    public int ColorSpace { get; set; }
    public int VSyncCount { get; set; } = 1;
    public int TransparencySortMode { get; set; }
    public float[] TransparencySortAxis { get; set; } = new[] { 0f, 0f, 1f };
    public bool[] TierUseHdr { get; set; } = new[] { true, true, true };
    public List<string> ShaderDefines { get; set; } = new();
    public List<string> ScriptingDefines { get; set; } = new();
    public List<string> Features { get; set; } = new();
    public List<string> DisabledModules { get; set; } = new();
    public List<(string Guid, long FileId)> PreloadedAssets { get; set; } = new();
    public Dictionary<string, Dictionary<long, (int Class, string Name, string Path)>> Builtins { get; set; } = new();
    public Dictionary<string, (string Replacement, string Message)> BuiltinRemovedPaths { get; set; } = new();
    public Dictionary<string, string> ShaderGuids { get; set; } = new(StringComparer.OrdinalIgnoreCase);
    public Dictionary<string, string> ShaderHeaders { get; set; } = new(StringComparer.Ordinal);
    public List<StandaloneAssemblyEntry> Assemblies { get; set; } = new();
    public bool HasRuntimeInitializerManifest { get; set; }
    public List<(string AssemblyName, string TypeFullName, string MethodName)> RuntimeInitializers { get; set; } = new();
    public List<string> NativePlugins { get; set; } = new();
    public List<string> PreloadedNativePlugins { get; set; } = new();
    public string RenderPipelineJson { get; set; } = "";
    public List<StandaloneAssetEntry> AssetIndex { get; set; } = new();
}

internal sealed class RenderPipelineDto
{
    public AssetRefDto? Default { get; set; }
    public bool LightsUseLinearIntensity { get; set; }
    public bool LightsUseColorTemperature { get; set; }
    public int TransparencySortMode { get; set; }
    public List<float> TransparencySortAxis { get; set; } = new() { 0f, 0f, 1f };
    public Dictionary<string, int> ShaderModes { get; set; } = new();
    public Dictionary<string, AssetRefDto?> ShaderRefs { get; set; } = new();
    public int DefaultRenderingPath { get; set; } = 1;
    public int LightProbeOutsideHullStrategy { get; set; } = 1;
    public List<QualityLevelDto> QualityLevels { get; set; } = new();
    public int CurrentQuality { get; set; }
    public Dictionary<string, AssetRefDto?> GlobalSettings { get; set; } = new();
    public List<string> TextureMipmapLimitGroupNames { get; set; } = new();
}

internal sealed class QualityLevelDto
{
    public string Name { get; set; } = "";
    public AssetRefDto? Pipeline { get; set; }
    public Dictionary<string, JsonElement> Settings { get; set; } = new();
}

internal sealed class AssetRefDto
{
    public string Guid { get; set; } = "";
    public long FileId { get; set; }
}

/// <summary>
/// Slim managed entry point for self-contained desktop standalone players (<c>unbound-player</c>).
/// Boots directly into gameplay from a binary <c>UBC1</c> boot configuration without loading
/// <c>UnityEditor</c>, Roslyn, or Mono.Cecil.
/// </summary>
public static unsafe class PlayerEntry
{
    const uint MinDesktopBootConfigVersion = 100;
    const uint DesktopBootConfigVersion = 102;

    static readonly JsonSerializerOptions s_Json = new() { PropertyNameCaseInsensitive = true };
    static bool s_PendingPostFirstFrameCleanup;
    static bool s_PendingPostSceneLoadCleanup;
    static bool s_SceneHookInstalled;

    [UnmanagedCallersOnly]
    public static int Start(void* api, byte* bootConfig, int bootConfigLength)
    {
        try
        {
            s_PendingPostFirstFrameCleanup = false;
            s_PendingPostSceneLoadCleanup = false;
            if (!s_SceneHookInstalled)
            {
                UnityEngine.SceneManagement.SceneManager.sceneLoaded += OnSceneLoaded;
                s_SceneHookInstalled = true;
            }
            Native.Initialize((NativeApi*)api);
            Trace.Install();
            SystemLocale.InstallCulture();

            StandaloneHostRuntime.InstallUnhandledExceptionLogging(
                "Unbound.PlayerHost",
                msg => Native.Log((int)LogType.Exception, msg));

            if (bootConfig == null || bootConfigLength < 8)
                throw new InvalidDataException("missing UBC1 binary boot config buffer");

            var cfg = ParseBootConfigBinary(new ReadOnlySpan<byte>(bootConfig, bootConfigLength));
            Configure(cfg);

            var (gameAssemblies, executionOrders) = StandaloneHostRuntime.BuildGameAssemblies(
                cfg.Assemblies,
                cfg.AssembliesDir,
                includePdbs: cfg.IsDevelopmentBuild);

            GameDomain.SetExecutionOrders(executionOrders);
            string? facadeDir = !string.IsNullOrEmpty(cfg.FacadeDir) && Directory.Exists(cfg.FacadeDir)
                ? cfg.FacadeDir
                : null;
            Unbound.MonoTypeNames.FacadeDir = facadeDir;
            GameDomain.Load(gameAssemblies, facadeDir, collectible: false);

            if (cfg.HasRuntimeInitializerManifest)
                RuntimeInitializers.SeedFromPrebakedManifest(cfg.RuntimeInitializers);

            // If RenderPipeline JSON was not baked, fall back to packed ProjectSettings/*.asset.udoc.
            if (string.IsNullOrEmpty(cfg.RenderPipelineJson))
                GraphicsSettings.LoadProjectRenderPipelinesFromSettings();

            PlayerLoopDriver.HandleTerminationSignals();
            EditorSession.IsPlaying = false;
            PlayerLoopDriver.Boot(cfg.FirstScene);

            if (!PlayerLoopDriver.QuitRequested)
            {
                StandaloneHostRuntime.CompletePostBootCleanup(trimNativeCaches: true);
                s_PendingPostFirstFrameCleanup = true;
            }
            return 0;
        }
        catch (Exception e)
        {
            Native.Log((int)LogType.Exception, $"Unbound standalone player failed to start: {e}");
            return 1;
        }
    }

    [UnmanagedCallersOnly]
    public static int Frame(void* input)
    {
        try
        {
            PlayerLoopDriver.Tick((FrameInput*)input);
            if (s_PendingPostFirstFrameCleanup || s_PendingPostSceneLoadCleanup)
            {
                s_PendingPostFirstFrameCleanup = false;
                s_PendingPostSceneLoadCleanup = false;
                if (!PlayerLoopDriver.QuitRequested)
                {
                    StandaloneHostRuntime.RunPostLoadCleanup(trimNativeCaches: true, mobileThresholds: false);
                }
            }
        }
        catch (Exception e)
        {
            Native.Log((int)LogType.Exception, $"Unbound standalone frame failed: {e}");
        }
        if (PlayerLoopDriver.QuitRequested)
            return 1 | (PlayerLoopDriver.ExitCode << 8);
        return 0;
    }

    [UnmanagedCallersOnly]
    public static void Shutdown()
    {
        try
        {
            if (s_SceneHookInstalled)
            {
                UnityEngine.SceneManagement.SceneManager.sceneLoaded -= OnSceneLoaded;
                s_SceneHookInstalled = false;
            }
            s_PendingPostFirstFrameCleanup = false;
            s_PendingPostSceneLoadCleanup = false;
            StandaloneHostRuntime.ShutdownEngine();
        }
        catch (Exception e)
        {
            Native.Log((int)LogType.Exception, $"Unbound standalone shutdown failed: {e}");
        }
    }

    static void OnSceneLoaded(
        UnityEngine.SceneManagement.Scene scene,
        UnityEngine.SceneManagement.LoadSceneMode mode)
    {
        s_PendingPostSceneLoadCleanup = true;
    }

    internal static bool ShouldCompactAfterLoad(
        bool gfxStreamTrimmed,
        long fragmentedBytes,
        long totalCommittedBytes,
        long liveBytes) =>
        StandaloneHostRuntime.ShouldCompactAfterLoad(
            gfxStreamTrimmed,
            fragmentedBytes,
            totalCommittedBytes,
            liveBytes);

    static void Configure(DesktopBootConfig c)
    {
        ProjectInfo.IsDesktopPlayer = true;
        ProjectInfo.ReadOnly = true;
        Debug.s_IsDebugBuildOverride = c.IsDevelopmentBuild;

        ProjectInfo.ProjectPath = c.DataDir;
        ProjectInfo.ProjectRootPath = c.DataDir;
        ProjectInfo.UnboundDirectoryPath = !string.IsNullOrEmpty(c.PersistentDataPath)
            ? c.PersistentDataPath
            : c.DataDir;
        ProjectInfo.AssetsPath = c.DataDir;
        ProjectInfo.StreamingAssetsPathOverride = !string.IsNullOrEmpty(c.StreamingAssetsDir)
            ? c.StreamingAssetsDir
            : Path.Combine(c.DataDir, "StreamingAssets");
        ProjectInfo.PersistentDataPath = c.PersistentDataPath;
        ProjectInfo.PlayerPrefsPath = string.IsNullOrEmpty(c.PlayerPrefsPath) ? null : c.PlayerPrefsPath;

        if (!string.IsNullOrEmpty(c.PersistentDataPath))
            Directory.CreateDirectory(c.PersistentDataPath);

        Unbound.EditorProcess.s_CommandLine = c.CommandLine.Count > 0 ? c.CommandLine.ToArray() : null;
        Application.s_BatchMode = c.BatchMode;
        Application.Internal_SyncRunInBackground(c.RunInBackground);

        ProjectInfo.UnityVersion = string.IsNullOrEmpty(c.UnityVersion) ? Compat.Measured6000_0 : c.UnityVersion;
        ProjectInfo.UnityRevision = c.UnityRevision;
        GraphicsDeviceProfile.Select(
            string.IsNullOrEmpty(c.GraphicsDevice) ? "Vulkan" : c.GraphicsDevice,
            string.IsNullOrEmpty(c.RenderingThreadingMode) ? "Direct" : c.RenderingThreadingMode);

        ProjectInfo.Features.Clear();
        foreach (var feature in c.Features)
            if (!string.IsNullOrEmpty(feature))
                ProjectInfo.Features.Add(feature);

        ApplyProjectIdentity(c);
        ProjectInfo.Defines = c.ScriptingDefines.ToArray();
        DisabledModules.Configure(c.DisabledModules);

        // Resolve native desktop plugins from `<Data>/Plugins/`.
        var nativePlugins = new List<string>(c.NativePlugins.Count);
        foreach (var rel in c.NativePlugins)
        {
            string full = Path.IsPathRooted(rel) ? rel : Path.Combine(c.PluginsDir, rel);
            if (File.Exists(full)) nativePlugins.Add(full);
        }
        var preloadedPlugins = new List<string>(c.PreloadedNativePlugins.Count);
        foreach (var rel in c.PreloadedNativePlugins)
        {
            string full = Path.IsPathRooted(rel) ? rel : Path.Combine(c.PluginsDir, rel);
            if (File.Exists(full)) preloadedPlugins.Add(full);
        }
        GameDomain.NativePlugins = nativePlugins;
        GameDomain.PreloadedNativePlugins = preloadedPlugins;

        ProjectInfo.BuildScenes.Clear();
        foreach (var s in c.BuildScenes)
            ProjectInfo.BuildScenes.Add((s.Path, s.Guid));

        StandaloneHostRuntime.SeedPreloadedAssetRefs(c.PreloadedAssets);
        StandaloneHostRuntime.ApplyTagsAndLayers(c.Tags, c.Layers, c.RenderingLayers, c.SortingLayers);
        StandaloneHostRuntime.ApplyTimeSettings(
            c.FixedDeltaTime,
            c.FixedDeltaTimeTicks,
            c.MaximumDeltaTime,
            c.MaximumParticleDeltaTime,
            c.TimeScale);

        Screen.SetInitialSize(Math.Max(c.ScreenWidth, 1), Math.Max(c.ScreenHeight, 1));
        StandaloneHostRuntime.ApplyInputHandling(c.ActiveInputHandler);
        if (c.InputAxes.Count > 0)
            Input.ConfigureAxes(c.InputAxes);

        StandaloneHostRuntime.SeedBuiltinResources(c.Builtins);
        BuiltinResources.RemovedPaths.Clear();
        foreach (var (path, removed) in c.BuiltinRemovedPaths)
        {
            if (!string.IsNullOrEmpty(removed.Replacement))
                BuiltinResources.RemovedPaths[path] = removed;
        }
        PackedShaderRegistry.RegisterImporters(
            c.ShaderGuids,
            c.ShaderHeaders,
            allowComputeFileFallback: false);
        StandaloneHostRuntime.SeedAssetIndexAndResources(
            c.DataDir,
            c.AssetIndex,
            lazyDiskExtraction: false);

        StandaloneHostRuntime.ApplyColorSpaceAndGraphicsSettings(
            c.ColorSpace,
            c.TransparencySortMode,
            c.TransparencySortAxis,
            c.TierUseHdr,
            defaultTierHdrWhenMissing: false,
            c.ShaderDefines);
        QualitySettings.vSyncCount = c.VSyncCount;
        PlayerLoopDriver.SyncPacingToNative();

        if (!string.IsNullOrEmpty(c.RenderPipelineJson))
        {
            var rp = JsonSerializer.Deserialize<RenderPipelineDto>(c.RenderPipelineJson, s_Json);
            if (rp != null) ApplyRenderPipeline(rp);
        }
    }

    static void ApplyRenderPipeline(RenderPipelineDto rp)
    {
        static (string, long)? Ref(AssetRefDto? r) => r == null || string.IsNullOrEmpty(r.Guid) ? null : (r.Guid, r.FileId);
        var project = new GraphicsSettings.ProjectRenderPipeline { Default = Ref(rp.Default) };
        foreach (var level in rp.QualityLevels)
            project.QualityLevels.Add(Ref(level.Pipeline));
        foreach (var (type, reference) in rp.GlobalSettings)
            if (Ref(reference) is { } r)
                project.GlobalSettings[type] = r;
        GraphicsSettings.Project = project;
        GraphicsSettings.lightsUseLinearIntensity = rp.LightsUseLinearIntensity;
        GraphicsSettings.lightsUseColorTemperature = rp.LightsUseColorTemperature;
        GraphicsSettings.transparencySortMode = (TransparencySortMode)rp.TransparencySortMode;
        GraphicsSettings.lightProbeOutsideHullStrategy = (LightProbeOutsideHullStrategy)rp.LightProbeOutsideHullStrategy;
        var shaderRefs = new Dictionary<string, (string, long)>();
        foreach (var (setting, reference) in rp.ShaderRefs)
            if (Ref(reference) is { } r)
                shaderRefs[setting] = r;
        GraphicsSettings.LoadShaderModes(rp.ShaderModes, shaderRefs);
        Camera.s_DefaultRenderingPath = (RenderingPath)rp.DefaultRenderingPath;
        if (rp.TransparencySortAxis.Count == 3)
            GraphicsSettings.transparencySortAxis = new Vector3(rp.TransparencySortAxis[0], rp.TransparencySortAxis[1], rp.TransparencySortAxis[2]);
        if (rp.QualityLevels.Count > 0)
        {
            QualitySettings.Internal_SetNames(rp.QualityLevels.ConvertAll(l => l.Name).ToArray());
            QualitySettings.s_LevelSettings = rp.QualityLevels.ConvertAll(l => l.Settings);
            QualitySettings.Internal_SetTextureMipmapLimitGroupNames(rp.TextureMipmapLimitGroupNames);
            QualitySettings.Internal_SetInitialQualityLevel(rp.CurrentQuality);
        }
    }

    internal static void ApplyProjectIdentity(DesktopBootConfig c)
    {
        ProjectInfo.ProductName = c.ProductName;
        ProjectInfo.CompanyName = c.CompanyName;
        ProjectInfo.Identifier = c.BundleId;
        ProjectInfo.BundleVersion = c.Version;
        ProjectInfo.CloudProjectId = c.CloudProjectId ?? "";
    }

    internal static DesktopBootConfig ParseBootConfigBinary(ReadOnlySpan<byte> data)
    {
        var r = BootBinReader.OpenWithMagic(
            data, (byte)'U', (byte)'B', (byte)'C', (byte)'1', "desktop UBC1 boot config", out uint version);
        if (version < MinDesktopBootConfigVersion || version > DesktopBootConfigVersion)
            throw new InvalidDataException($"Unsupported desktop UBC1 boot config version {version} (expected {MinDesktopBootConfigVersion}..={DesktopBootConfigVersion})");

        var cfg = new DesktopBootConfig
        {
            DataDir = r.ReadStr(),
            ManagedDir = r.ReadStr(),
            FacadeDir = r.ReadStr(),
            AssembliesDir = r.ReadStr(),
            PluginsDir = r.ReadStr(),
            StreamingAssetsDir = r.ReadStr(),
            PersistentDataPath = r.ReadStr(),
            PlayerPrefsPath = r.ReadStr(),
            GraphicsDevice = r.ReadStr(),
            RenderingThreadingMode = r.ReadStr(),
            ScreenWidth = r.ReadI32(),
            ScreenHeight = r.ReadI32(),
            BatchMode = r.ReadBool(),
            CommandLine = r.ReadStrList(),

            TargetOs = r.ReadStr(),
            ProductName = r.ReadStr(),
            CompanyName = r.ReadStr(),
            ProductGuid = r.ReadStr(),
            BundleId = r.ReadStr(),
            Version = r.ReadStr(),
            UnityVersion = r.ReadStr(),
            UnityRevision = r.ReadStr(),
            IsDevelopmentBuild = r.ReadBool(),
            DefaultScreenWidth = r.ReadI32(),
            DefaultScreenHeight = r.ReadI32(),
            FullscreenMode = r.ReadU8(),
            ResizableWindow = r.ReadBool(),
            DefaultIsNativeResolution = r.ReadBool(),
            RunInBackground = r.ReadBool(),
            FirstScene = r.ReadStr(),
        };

        int sceneCount = r.ReadLen();
        cfg.BuildScenes.Capacity = sceneCount;
        for (int i = 0; i < sceneCount; i++)
            cfg.BuildScenes.Add((r.ReadStr(), r.ReadStr()));

        cfg.Tags = r.ReadStrList();
        cfg.Layers = r.ReadStrList();
        cfg.RenderingLayers = r.ReadStrList();

        int slCount = r.ReadLen();
        cfg.SortingLayers.Capacity = slCount;
        for (int i = 0; i < slCount; i++)
            cfg.SortingLayers.Add((r.ReadStr(), r.ReadI32(), r.ReadBool()));

        cfg.FixedDeltaTime = r.ReadF64();
        cfg.FixedDeltaTimeTicks = r.ReadBool();
        cfg.MaximumDeltaTime = r.ReadF32();
        cfg.MaximumParticleDeltaTime = r.ReadF32();
        cfg.TimeScale = r.ReadF32();
        cfg.ActiveInputHandler = r.ReadI32();
        cfg.InputAxes = r.ReadInputAxes();

        cfg.ColorSpace = r.ReadI32();
        cfg.VSyncCount = r.ReadI32();
        cfg.TransparencySortMode = r.ReadI32();
        cfg.TransparencySortAxis = new[] { r.ReadF32(), r.ReadF32(), r.ReadF32() };
        cfg.TierUseHdr = new[] { r.ReadBool(), r.ReadBool(), r.ReadBool() };
        cfg.ShaderDefines = r.ReadStrList();
        cfg.ScriptingDefines = r.ReadStrList();
        cfg.Features = r.ReadStrList();
        cfg.DisabledModules = r.ReadStrList();

        int preloadCount = r.ReadLen();
        cfg.PreloadedAssets.Capacity = preloadCount;
        for (int i = 0; i < preloadCount; i++)
            cfg.PreloadedAssets.Add((r.ReadStr(), r.ReadI64()));

        r.ReadBuiltinTablesInto(cfg.Builtins);

        int removedCount = r.ReadLen();
        for (int i = 0; i < removedCount; i++)
        {
            string path = r.ReadStr();
            cfg.BuiltinRemovedPaths[path] = (r.ReadStr(), r.ReadStr());
        }

        r.ReadNonEmptyStringMapInto(cfg.ShaderGuids);
        r.ReadNonEmptyStringMapInto(cfg.ShaderHeaders);

        cfg.Assemblies = r.ReadStandaloneAssemblyEntries();
        cfg.HasRuntimeInitializerManifest = r.ReadBool();
        cfg.RuntimeInitializers = r.ReadRuntimeInitializers();

        cfg.NativePlugins = r.ReadStrList();
        cfg.PreloadedNativePlugins = r.ReadStrList();
        cfg.RenderPipelineJson = r.ReadStr();
        if (version >= 101)
            cfg.CloudProjectId = r.ReadStr();
        if (version >= 102)
            cfg.AssetIndex = r.ReadStandaloneAssetIndex();
        return cfg;
    }
}

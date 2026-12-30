#nullable enable
using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime;
using System.Text.Json;
using System.Threading.Tasks;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;

namespace Unbound.StandaloneHost;

/// <summary>
/// Assembly metadata decoded from a standalone <c>UBC1</c> boot config (shared by Desktop and Android).
/// </summary>
internal sealed class StandaloneAssemblyEntry
{
    public string Name { get; set; } = "";
    public string DllPathOrName { get; set; } = "";
    public string? PluginGuid { get; set; }
    public bool HasPrebakedIdentity { get; set; }
    public string IdentityName { get; set; } = "";
    public string IdentityVersion { get; set; } = "";
    public bool IsReferenceAssembly { get; set; }
    public List<(string FileName, string? ClassName, string Guid, string? Namespace, int ExecutionOrder)> Scripts { get; set; } = new();
    public bool HasPrebakedPluginScripts { get; set; }
    public List<(long FileId, string TypeFullName, bool IsScriptClass, bool IsPluginAsset, bool IsNested)> PluginScripts { get; set; } = new();
}

/// <summary>
/// Parsed response from the native <c>gpu-info</c> RPC (shared by Android and iOS hosts).
/// </summary>
internal readonly struct GpuIdentityInfo
{
    public string Name { get; init; }
    public string Vendor { get; init; }
    public string Version { get; init; }
    public int VendorId { get; init; }
    public int DeviceId { get; init; }
    public int MemoryMb { get; init; }
}

/// <summary>
/// Common standalone host startup, settings, resource seeding, heap management, message dispatch,
/// and shutdown helpers shared across Desktop (<c>Unbound.PlayerHost</c>), Android
/// (<c>Unbound.AndroidHost</c>), and iOS (<c>Unbound.IosHost</c>).
/// </summary>
internal static class StandaloneHostRuntime
{
    const long PostLoadCompactFragmentationThresholdBytes = 16L * 1024 * 1024;
    const long PostLoadCompactCommittedSlackThresholdBytes = 32L * 1024 * 1024;
    const long MobilePostLoadCompactFragmentationThresholdBytes = 8L * 1024 * 1024;
    const long MobilePostLoadCompactCommittedSlackThresholdBytes = 16L * 1024 * 1024;

    internal static void InstallUnhandledExceptionLogging(string hostTag, Action<string> logException)
    {
        AppDomain.CurrentDomain.UnhandledException += (_, args) =>
        {
            logException($"{hostTag}: UnhandledException (terminating={args.IsTerminating}): {args.ExceptionObject}");
        };
        TaskScheduler.UnobservedTaskException += (_, args) =>
        {
            logException($"{hostTag}: UnobservedTaskException: {args.Exception}");
            args.SetObserved();
        };
    }

    internal static bool SeedBuiltinResources(
        IReadOnlyDictionary<string, Dictionary<long, (int Class, string Name, string Path)>>? builtins)
    {
        if (builtins == null || builtins.Count == 0)
            return false;
        foreach (var (kind, table) in builtins)
        {
            var names = kind == "extra" ? BuiltinShaders.ExtraNames : BuiltinShaders.DefaultNames;
            var classes = kind == "extra" ? BuiltinObjects.ExtraClasses : BuiltinObjects.DefaultClasses;
            var paths = kind == "extra" ? BuiltinResources.ExtraPaths : BuiltinResources.DefaultPaths;
            foreach (var (fileId, entry) in table)
            {
                names[fileId] = entry.Name;
                classes[fileId] = entry.Class;
                if (!string.IsNullOrEmpty(entry.Path))
                    paths[(entry.Path, entry.Class)] = fileId;
            }
        }
        return true;
    }

    internal static bool SeedBuiltinResourcesFromJson(string? json)
    {
        if (string.IsNullOrEmpty(json))
            return false;
        bool seeded = false;
        using var doc = JsonDocument.Parse(json);
        var root = doc.RootElement;
        if (root.ValueKind != JsonValueKind.Object)
            return false;
        foreach (var kindProp in root.EnumerateObject())
        {
            if (kindProp.Value.ValueKind != JsonValueKind.Object) continue;
            bool isExtra = kindProp.Name == "extra";
            var names = isExtra ? BuiltinShaders.ExtraNames : BuiltinShaders.DefaultNames;
            var classes = isExtra ? BuiltinObjects.ExtraClasses : BuiltinObjects.DefaultClasses;
            var paths = isExtra ? BuiltinResources.ExtraPaths : BuiltinResources.DefaultPaths;
            foreach (var entryProp in kindProp.Value.EnumerateObject())
            {
                if (!long.TryParse(entryProp.Name, out long fileId)) continue;
                var v = entryProp.Value;
                string entryName = v.TryGetProperty("name", out var n) ? n.GetString() ?? "" : "";
                int entryClass = v.TryGetProperty("class", out var c) && c.TryGetInt32(out var cv) ? cv : 0;
                string entryPath = v.TryGetProperty("path", out var p) ? p.GetString() ?? "" : "";
                names[fileId] = entryName;
                classes[fileId] = entryClass;
                if (entryPath.Length > 0)
                    paths[(entryPath, entryClass)] = fileId;
                seeded = true;
            }
        }
        return seeded;
    }

    internal static void SeedPreloadedAssetRefs(IReadOnlyList<(string Guid, long FileId)> refs)
    {
        PreloadedAssets.ClearCache();
        PreloadedAssets.Refs.Clear();
        for (int i = 0; i < refs.Count; i++)
        {
            var (guid, fileId) = refs[i];
            if (!string.IsNullOrEmpty(guid) && fileId != 0)
                PreloadedAssets.Refs.Add((guid, fileId));
        }
    }

    internal static void ApplyTagsAndLayers(
        IReadOnlyList<string>? tags,
        IReadOnlyList<string>? layers,
        IReadOnlyList<string>? renderingLayers,
        IReadOnlyList<(string Name, int Id, bool Locked)>? sortingLayers)
    {
        if (tags != null && tags.Count > 0)
            TagManager.SetProjectTags(tags);
        if (layers != null && layers.Count > 0)
            TagManager.SetProjectLayers(layers);
        if (renderingLayers != null && renderingLayers.Count > 0)
        {
            var names = new string[renderingLayers.Count];
            for (int i = 0; i < renderingLayers.Count; i++)
                names[i] = renderingLayers[i];
            RenderingLayerMask.s_Names = names;
        }
        if (sortingLayers != null && sortingLayers.Count > 0)
        {
            SortingLayer.s_Layers.Clear();
            for (int i = 0; i < sortingLayers.Count; i++)
            {
                var (name, id, locked) = sortingLayers[i];
                SortingLayer.AddProjectLayer(name, id, locked);
            }
        }
    }

    internal static void ApplyTimeSettings(
        double fixedDeltaTime,
        bool fixedDeltaTimeTicks,
        float maximumDeltaTime,
        float? maximumParticleDeltaTime,
        float timeScale)
    {
        if (fixedDeltaTimeTicks)
            Time.SetFixedClock(fixedDeltaTime);
        else
            Time.SetFixedDeltaTime(fixedDeltaTime > 0 ? (float)fixedDeltaTime : 0.02f);
        Time.s_MaximumDeltaTime = maximumDeltaTime > 0f ? maximumDeltaTime : 0.33333334f;
        if (maximumParticleDeltaTime.HasValue)
            Time.s_MaximumParticleDeltaTime = maximumParticleDeltaTime.Value > 0f ? maximumParticleDeltaTime.Value : 0.03f;
        Time.s_TimeScale = timeScale >= 0f ? timeScale : 1f;
    }

    internal static void ApplyColorSpaceAndGraphicsSettings(
        int colorSpace,
        int transparencySortMode,
        float[]? transparencySortAxis,
        bool[]? tierUseHdr,
        bool defaultTierHdrWhenMissing,
        IReadOnlyList<string>? shaderDefines)
    {
        QualitySettings.s_ColorSpace = colorSpace == 1 ? ColorSpace.Linear : ColorSpace.Gamma;
        GfxStream.SetColorSpace(QualitySettings.s_ColorSpace);
        GraphicsSettings.transparencySortMode = (TransparencySortMode)transparencySortMode;
        if (transparencySortAxis != null && transparencySortAxis.Length == 3)
        {
            GraphicsSettings.transparencySortAxis = new Vector3(
                transparencySortAxis[0], transparencySortAxis[1], transparencySortAxis[2]);
        }
        if (tierUseHdr != null && tierUseHdr.Length == 3)
            GraphicsSettings.SetActivePlatformTierHDR(tierUseHdr[0], tierUseHdr[1], tierUseHdr[2]);
        else if (defaultTierHdrWhenMissing)
            GraphicsSettings.SetActivePlatformTierHDR(false, false, false);
        if (shaderDefines != null && shaderDefines.Count > 0)
            GraphicsSettings.SetPlatformShaderDefines(shaderDefines);
    }

    internal static void SyncActiveColorSpace()
    {
        GfxStream.SetColorSpace(QualitySettings.s_ColorSpace);
    }

    internal static void ApplyInputHandling(int activeInputHandler)
    {
        Input.s_InputManagerDisabled = activeInputHandler == 1;
        NativeInput.Enabled = activeInputHandler != 0;
    }

    internal static Input.InputAxis[] CreateDefaultInputAxes(
        string submitAltPositive = "space",
        string cancelAltPositive = "")
    {
        return new[]
        {
            new Input.InputAxis { Name = "Horizontal", Negative = "left", Positive = "right", AltNegative = "a", AltPositive = "d", Gravity = 3f, Dead = 0.001f, Sensitivity = 3f, Snap = true, Type = 0 },
            new Input.InputAxis { Name = "Vertical", Negative = "down", Positive = "up", AltNegative = "s", AltPositive = "w", Gravity = 3f, Dead = 0.001f, Sensitivity = 3f, Snap = true, Type = 0 },
            new Input.InputAxis { Name = "Fire1", Positive = "left ctrl", AltPositive = "mouse 0", Gravity = 1000f, Dead = 0.001f, Sensitivity = 1000f, Type = 0 },
            new Input.InputAxis { Name = "Fire2", Positive = "left alt", AltPositive = "mouse 1", Gravity = 1000f, Dead = 0.001f, Sensitivity = 1000f, Type = 0 },
            new Input.InputAxis { Name = "Fire3", Positive = "left shift", AltPositive = "mouse 2", Gravity = 1000f, Dead = 0.001f, Sensitivity = 1000f, Type = 0 },
            new Input.InputAxis { Name = "Jump", Positive = "space", Gravity = 1000f, Dead = 0.001f, Sensitivity = 1000f, Type = 0 },
            new Input.InputAxis { Name = "Mouse X", Sensitivity = 0.1f, Type = 1, Axis = 0 },
            new Input.InputAxis { Name = "Mouse Y", Sensitivity = 0.1f, Type = 1, Axis = 1 },
            new Input.InputAxis { Name = "Mouse ScrollWheel", Sensitivity = 0.1f, Type = 1, Axis = 2 },
            new Input.InputAxis { Name = "Submit", Positive = "return", AltPositive = submitAltPositive, Gravity = 1000f, Dead = 0.001f, Sensitivity = 1000f, Type = 0 },
            new Input.InputAxis { Name = "Cancel", Positive = "escape", AltPositive = cancelAltPositive, Gravity = 1000f, Dead = 0.001f, Sensitivity = 1000f, Type = 0 },
        };
    }

    internal static void SeedDefaultInputAxes(
        string submitAltPositive = "space",
        string cancelAltPositive = "")
    {
        Input.ConfigureAxes(CreateDefaultInputAxes(submitAltPositive, cancelAltPositive));
    }

    internal static (List<GameAssembly> Assemblies, Dictionary<string, int>? ExecutionOrders) BuildGameAssemblies(
        IReadOnlyList<StandaloneAssemblyEntry> entries,
        string? assembliesDir,
        bool includePdbs)
    {
        var gameAssemblies = new List<GameAssembly>(entries.Count);
        Dictionary<string, int>? executionOrders = null;
        for (int i = 0; i < entries.Count; i++)
        {
            var a = entries[i];
            if (string.IsNullOrEmpty(a.DllPathOrName))
                continue;
            string dllPath = !string.IsNullOrEmpty(assembliesDir)
                ? Path.Combine(assembliesDir, a.DllPathOrName)
                : a.DllPathOrName;
            if (!File.Exists(dllPath))
                continue;
            string? pdbPath = includePdbs ? Path.ChangeExtension(dllPath, ".pdb") : null;
            if (pdbPath != null && !File.Exists(pdbPath))
                pdbPath = null;
            var ga = new GameAssembly
            {
                Name = a.Name,
                Dll = dllPath,
                Pdb = pdbPath,
                PluginGuid = a.PluginGuid,
                Editor = false,
                HasPrebakedIdentity = a.HasPrebakedIdentity,
                IdentityName = a.IdentityName,
                IdentityVersion = a.IdentityVersion,
                PrebakedIsReferenceAssembly = a.IsReferenceAssembly,
                HasPrebakedPluginScripts = a.HasPrebakedPluginScripts,
                PrebakedPluginScripts = a.HasPrebakedPluginScripts ? a.PluginScripts : null,
            };
            for (int s = 0; s < a.Scripts.Count; s++)
            {
                var sc = a.Scripts[s];
                ga.Scripts.Add((sc.ClassName ?? sc.FileName, sc.Guid, sc.Namespace, sc.FileName));
                if (sc.ExecutionOrder != 0 && !string.IsNullOrEmpty(sc.Guid))
                {
                    executionOrders ??= new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
                    executionOrders[sc.Guid] = sc.ExecutionOrder;
                }
            }
            gameAssemblies.Add(ga);
        }
        return (gameAssemblies, executionOrders);
    }

    internal static bool TryQueryGpuIdentity(
        string defaultVendor,
        string defaultVersion,
        int defaultMemoryMb,
        out GpuIdentityInfo info)
    {
        info = default;
        try
        {
            string json = Native.Call("gpu-info", "{}");
            if (string.IsNullOrEmpty(json))
                return false;
            using var doc = JsonDocument.Parse(json);
            var root = doc.RootElement;
            if (!root.TryGetProperty("available", out var avail) || !avail.GetBoolean())
                return false;
            string name = root.TryGetProperty("name", out var n) ? n.GetString() ?? "" : "";
            string vendor = root.TryGetProperty("vendor", out var v) ? v.GetString() ?? defaultVendor : defaultVendor;
            string version = root.TryGetProperty("version", out var ver) ? ver.GetString() ?? defaultVersion : defaultVersion;
            int vendorId = root.TryGetProperty("vendorId", out var vid) && vid.TryGetInt32(out int vi)
                ? vi
                : (root.TryGetProperty("vendorId", out var vidU) && vidU.TryGetUInt32(out uint vu) ? (int)vu : 0);
            int deviceId = root.TryGetProperty("deviceId", out var did) && did.TryGetInt32(out int di)
                ? di
                : (root.TryGetProperty("deviceId", out var didU) && didU.TryGetUInt32(out uint du) ? (int)du : 0);
            int memoryMb = root.TryGetProperty("memoryMb", out var mem) && mem.TryGetUInt64(out ulong m)
                ? (int)Math.Min(m, (ulong)int.MaxValue)
                : defaultMemoryMb;
            info = new GpuIdentityInfo
            {
                Name = name,
                Vendor = vendor,
                Version = version,
                VendorId = vendorId,
                DeviceId = deviceId,
                MemoryMb = memoryMb,
            };
            return true;
        }
        catch
        {
            return false;
        }
    }

    internal static bool DispatchUnitySendMessage(string gameObjectName, string methodName, string message)
    {
        if (string.IsNullOrEmpty(gameObjectName) || string.IsNullOrEmpty(methodName))
            return false;
        var go = GameObject.Find(gameObjectName);
        if (go == null)
            return false;
        go.SendMessage(methodName, message, SendMessageOptions.DontRequireReceiver);
        return true;
    }

    internal static bool ShouldCompactAfterLoad(
        bool gfxStreamTrimmed,
        long fragmentedBytes,
        long totalCommittedBytes,
        long liveBytes) =>
        ShouldCompactAfterLoad(
            gfxStreamTrimmed,
            fragmentedBytes,
            totalCommittedBytes,
            liveBytes,
            mobileThresholds: false);

    internal static bool ShouldCompactAfterLoad(
        bool gfxStreamTrimmed,
        long fragmentedBytes,
        long totalCommittedBytes,
        long liveBytes,
        bool mobileThresholds)
    {
        if (gfxStreamTrimmed)
            return true;
        long fragThreshold = mobileThresholds
            ? MobilePostLoadCompactFragmentationThresholdBytes
            : PostLoadCompactFragmentationThresholdBytes;
        if (fragmentedBytes >= fragThreshold)
            return true;
        long slackThreshold = mobileThresholds
            ? MobilePostLoadCompactCommittedSlackThresholdBytes
            : PostLoadCompactCommittedSlackThresholdBytes;
        long committedSlack = totalCommittedBytes - liveBytes;
        return committedSlack >= slackThreshold;
    }

    internal static void CompactManagedHeap()
    {
        GCSettings.LargeObjectHeapCompactionMode = GCLargeObjectHeapCompactionMode.CompactOnce;
        GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, blocking: true, compacting: true);
    }

    internal static void DrainFinalizedGpuLeasesIfReady()
    {
        if (!Native.IsReady)
            return;
        GC.WaitForPendingFinalizers();
        GpuHandleLease.DrainPendingReleases(flushStream: true);
    }

    /// <summary>Reclaims transient boot allocations (oversized GfxStream buffers, idle temporary
    /// render targets, native decode/bundle caches, managed Gen2/LOH garbage, and finalized GPU
    /// leases) right after initial scene boot before steady-state gameplay begins.</summary>
    internal static void CompletePostBootCleanup(bool trimNativeCaches)
    {
        Lifecycle.CompactRemoved();
        Transform.CompactPendingDirty();
        RenderTexture.ReleaseIdleTemporaries();
        GfxStream.TrimOversizedBuffer();
        if (trimNativeCaches)
            BundleFiles.TrimNativeCaches(force: true);
        CompactManagedHeap();
        DrainFinalizedGpuLeasesIfReady();
    }

    /// <summary>Reclaims transient allocations after Frame 1 or a scene load completes: trims
    /// oversized GfxStream buffers, evicts transient native caches, and compacts the managed heap
    /// when fragmentation, committed slack, or buffer growth exceeds thresholds.</summary>
    internal static bool RunPostLoadCleanup(bool trimNativeCaches, bool mobileThresholds = false)
    {
        bool trimmed = GfxStream.TrimOversizedBuffer();
        if (trimNativeCaches)
            BundleFiles.TrimNativeCaches(force: true);
        var gcInfo = GC.GetGCMemoryInfo();
        long liveBytes = GC.GetTotalMemory(false);
        if (!ShouldCompactAfterLoad(
                trimmed,
                gcInfo.FragmentedBytes,
                gcInfo.TotalCommittedBytes,
                liveBytes,
                mobileThresholds))
            return false;
        CompactManagedHeap();
        DrainFinalizedGpuLeasesIfReady();
        return true;
    }

    /// <summary>Handles OS memory pressure (Android <c>onLowMemory</c>/<c>onTrimMemory</c>, iOS
    /// memory warnings): releases idle temporary render targets, trims oversized GfxStream
    /// buffers, optionally evicts native caches, compacts the managed heap, and drains finalized
    /// GPU leases.</summary>
    internal static void HandleLowMemoryPressure(bool invokeLowMemoryCallback, bool trimNativeCaches = false)
    {
        if (invokeLowMemoryCallback)
            Application.Internal_LowMemory();
        Lifecycle.CompactRemoved();
        Transform.CompactPendingDirty();
        RenderTexture.ReleaseIdleTemporaries();
        GfxStream.TrimOversizedBuffer();
        if (trimNativeCaches)
            BundleFiles.TrimNativeCaches(force: true);
        CompactManagedHeap();
        DrainFinalizedGpuLeasesIfReady();
    }

    internal static void ShutdownEngine()
    {
        PlayerLoopDriver.Quit();
        Transform.SyncJobs();
        TransformWorldNative.DrainLeakedHeaders();
    }
}

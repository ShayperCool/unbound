using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.Json;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;

namespace Unbound.Host;

internal sealed class PlayerImportRequest
{
    public GameConfig GameConfig { get; set; } = new();
    public List<string> CandidateGuids { get; set; } = new();
    public List<string> ExplicitGuids { get; set; } = new();
    public string YamlFallbackDir { get; set; } = "";
}

internal sealed class PlayerImportFileDep
{
    public string Path { get; set; } = "";
    public bool Exists { get; set; }
    public bool IncludeMeta { get; set; }
}

internal sealed class PlayerImportAssetResult
{
    public string Guid { get; set; } = "";
    public string Path { get; set; } = "";
    public string File { get; set; } = "";
    public string CachePath { get; set; } = "";
    public string FallbackYamlPath { get; set; } = "";
    public long MainFileId { get; set; }
    public bool HasCustomDeps { get; set; }
    public bool Uncacheable { get; set; }
    public List<PlayerImportFileDep> FileDeps { get; set; } = new();
    public List<string> MissingGuids { get; set; } = new();
    public List<string> GeneratedFiles { get; set; } = new();
}

internal sealed class PlayerImportResponse
{
    public string ScriptedExtensionsPayload { get; set; } = "";
    public int SicoFormatVersion { get; set; }
    public int SicoPayloadVersion { get; set; }
    public List<PlayerImportAssetResult> Assets { get; set; } = new();
}

/// <summary>
/// Isolated import-phase host executed in a short-lived child process before
/// <c>unbound run --player</c> boots the Player runtime. Loads Editor assemblies solely to run
/// project <c>ScriptedImporter</c>s and populate <c>ScriptedImporterCache</c> /
/// <c>GeneratedShaders</c>, then exits so no Editor assemblies or <c>UNITY_EDITOR</c> state ever
/// enter the Player runtime process.
/// </summary>
internal static class PlayerImportHost
{
    internal static PlayerImportResponse Import(PlayerImportRequest request)
    {
        if (request?.GameConfig == null)
            throw new ArgumentException("empty player import request");

        var settings = request.GameConfig;
        settings.PlayerMode = false;

        Trace.Install();
        SystemLocale.InstallCulture();
        Game.Configure(settings);
        Entry.Compiler.ReleaseStartupCaches();

        var assemblies = new List<GameAssembly>(settings.Assemblies.Count);
        foreach (var a in settings.Assemblies)
        {
            var ga = new GameAssembly
            {
                Name = a.Name,
                Dll = a.Dll,
                Pdb = a.Pdb,
                PluginGuid = a.PluginGuid,
                SourcePath = a.SourcePath,
                Editor = a.Editor,
                Sources = a.Sources.ToArray(),
                Defines = a.Defines.ToArray(),
                References = a.References.ToArray(),
                CompiledReferences = a.CompiledReferences.ToArray(),
                Asmdef = a.Asmdef ?? "",
                RootNamespace = a.RootNamespace ?? "",
                AllowUnsafe = a.AllowUnsafe,
                ResponseFile = a.ResponseFile,
                ResponseFileDefines = a.ResponseFileDefines?.ToArray(),
            };
            foreach (var s in a.Scripts)
                ga.Scripts.Add((s.ClassName ?? s.FileName, s.Guid, s.Namespace, s.FileName));
            assemblies.Add(ga);
        }

        var searchDirectories = new List<string>
        {
            Path.GetDirectoryName(typeof(UnityEngine.Object).Assembly.Location)!,
            settings.FacadeDir,
        };
        foreach (var a in assemblies)
        {
            var dir = Path.GetDirectoryName(a.Dll);
            if (!string.IsNullOrEmpty(dir)) searchDirectories.Add(dir);
        }
        if (!string.IsNullOrEmpty(settings.FrameworkDir))
            searchDirectories.Add(settings.FrameworkDir);
        searchDirectories.Add(System.Runtime.InteropServices.RuntimeEnvironment.GetRuntimeDirectory());
        AccessChecks.SetSearchDirectories(
            searchDirectories.Distinct(),
            assemblies.GroupBy(a => a.Name).ToDictionary(g => g.Key, g => g.First().Dll));

        GameDomain.SetExecutionOrders(settings.ExecutionOrders);
        GameDomain.Load(assemblies, settings.FacadeDir, collectible: false);
        AccessChecks.ReleaseResolved();

        AssetImporters.EnsureRegistered();
        FrameBuilder.EnsureRegistered();
        ScriptedImports.RegisterExtensions(rewriteStale: false);
        string extensionsPayload = ScriptedImports.LastRegisteredPayload ?? "";

        EditorInitialization.RunHeadlessInitializeOnLoad();
        try { RenderPipelineManager.ActivateConfiguredPipelineTag(); }
        catch (Exception e) { Debug.LogException(e); }

        var guidsToImport = ResolveGuidsToImport(request);
        var ordered = OrderGuidsForImport(guidsToImport);

        var results = new List<PlayerImportAssetResult>(ordered.Count);
        foreach (var guid in ordered)
        {
            if (string.IsNullOrEmpty(guid)) continue;
            if (!AssetDatabaseRuntime.TryInfo(guid, out var info) || info == null)
                continue;
            if (info.Kind != "scripted")
                continue;
            if (!ScriptedImports.ImportsAsset(info.Importer, info.ImporterFileId, info.Path, info.ImporterOverride))
                continue;

            var file = AssetDatabaseRuntime.LoadFile(guid);
            if (file == null || file.Objects.Count == 0)
                continue;

            string cachePath = ScriptedImporterArtifactCache.CacheFilePath(guid) ?? "";
            bool hasSico = !string.IsNullOrEmpty(cachePath) && File.Exists(cachePath);
            string fallbackYamlPath = "";
            long mainFileId = 0;
            if (file.MainObject != null)
            {
                foreach (var kv in file.Objects)
                {
                    if (ReferenceEquals(kv.Value, file.MainObject))
                    {
                        mainFileId = kv.Key;
                        break;
                    }
                }
            }

            var item = new PlayerImportAssetResult
            {
                Guid = guid.ToLowerInvariant(),
                Path = info.Path ?? "",
                File = info.File ?? "",
                MainFileId = mainFileId,
            };

            if (hasSico)
            {
                item.CachePath = cachePath;
                if (ScriptedImporterArtifactCache.TryCollectDependenciesForPlayerManifest(
                    guid, cachePath, out var fileDeps, out var missingGuids, out bool hasCustomDeps))
                {
                    item.HasCustomDeps = hasCustomDeps;
                    if (hasCustomDeps)
                        item.Uncacheable = true;
                    foreach (var (phys, exists, includeMeta) in fileDeps)
                    {
                        item.FileDeps.Add(new PlayerImportFileDep
                        {
                            Path = phys,
                            Exists = exists,
                            IncludeMeta = includeMeta,
                        });
                    }
                    item.MissingGuids.AddRange(missingGuids);
                }
                else
                {
                    // Fail closed: if dependency collection failed (e.g. unresolvable path,
                    // missing GUID dependency, or missing transitive SICO cache), never treat
                    // this entry as warm-cache-valid across runs.
                    item.Uncacheable = true;
                }
            }
            else if (!string.IsNullOrEmpty(request.YamlFallbackDir)
                && EditorYamlWriter.TryWriteScriptedObjects(file.Objects, file.MainObject, null, out long yamlMainId, out string yaml))
            {
                Directory.CreateDirectory(request.YamlFallbackDir);
                fallbackYamlPath = Path.Combine(
                    request.YamlFallbackDir,
                    $"{guid.ToLowerInvariant()}_{(int)EditorUserBuildSettingsInfo.ActiveBuildTarget}.yaml");
                string tmp = fallbackYamlPath + "." + System.Guid.NewGuid().ToString("N") + ".tmp";
                File.WriteAllText(tmp, yaml, Encoding.UTF8);
                File.Move(tmp, fallbackYamlPath, overwrite: true);
                item.FallbackYamlPath = fallbackYamlPath;
                item.MainFileId = yamlMainId;
                // YAML fallback has no SICO dependency manifest; fail closed for warm reuse.
                item.Uncacheable = true;
            }
            else
            {
                continue;
            }

            var genSet = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (var obj in file.Objects.Values)
            {
                if (obj is Shader shader)
                {
                    var genFile = GeneratedShaders.FileOf(shader);
                    if (!string.IsNullOrEmpty(genFile) && File.Exists(genFile) && genSet.Add(genFile))
                        item.GeneratedFiles.Add(genFile);
                }
                else if (obj is ComputeShader compute && !string.IsNullOrEmpty(compute.m_File)
                    && File.Exists(compute.m_File) && genSet.Add(compute.m_File))
                {
                    item.GeneratedFiles.Add(compute.m_File);
                }
            }

            results.Add(item);
        }

        return new PlayerImportResponse
        {
            ScriptedExtensionsPayload = extensionsPayload,
            SicoFormatVersion = ScriptedImporterArtifactCache.FormatVersion,
            SicoPayloadVersion = ScriptedArtifactObjectCodec.PayloadVersion,
            Assets = results,
        };
    }

    static List<string> ResolveGuidsToImport(PlayerImportRequest request)
    {
        if (request.ExplicitGuids != null && request.ExplicitGuids.Count > 0)
            return request.ExplicitGuids
                .Where(g => !string.IsNullOrWhiteSpace(g))
                .Select(g => g.Trim().ToLowerInvariant())
                .Distinct(StringComparer.OrdinalIgnoreCase)
                .ToList();

        var nativeReq = JsonSerializer.Serialize(new { guids = request.CandidateGuids ?? new List<string>() });
        var reply = Native.Call("scripted-asset-candidates", nativeReq);
        if (string.IsNullOrEmpty(reply)) return new List<string>();
        using var doc = JsonDocument.Parse(reply);
        var list = new List<string>();
        if (doc.RootElement.TryGetProperty("guids", out var arr) && arr.ValueKind == JsonValueKind.Array)
        {
            foreach (var el in arr.EnumerateArray())
            {
                var g = el.GetString();
                if (!string.IsNullOrWhiteSpace(g)) list.Add(g.ToLowerInvariant());
            }
        }
        return list;
    }

    static List<string> OrderGuidsForImport(List<string> guids)
    {
        return guids
            .OrderBy(g =>
            {
                string p = AssetDatabase.GUIDToAssetPath(g) ?? "";
                return p.EndsWith(".shadersubgraph", StringComparison.OrdinalIgnoreCase) ? 0
                    : p.EndsWith(".shadergraph", StringComparison.OrdinalIgnoreCase) ? 2
                    : p.EndsWith(".vfx", StringComparison.OrdinalIgnoreCase) ? 3 : 1;
            })
            .ThenBy(g => g, StringComparer.OrdinalIgnoreCase)
            .ToList();
    }
}

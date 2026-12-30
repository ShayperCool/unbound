using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine;

namespace Unbound.Host;

public static partial class BuildCallbacksHost
{
    private static List<string> CollectOwnedGeneratedShaders(LoadedFile file)
    {
        string genDir = Path.GetFullPath(ProjectInfo.UnboundPath("GeneratedShaders"));
        if (!genDir.EndsWith(Path.DirectorySeparatorChar))
            genDir += Path.DirectorySeparatorChar;

        var rels = new SortedSet<string>(StringComparer.Ordinal);
        foreach (var obj in file.Objects.Values)
        {
            string? genFile = obj switch
            {
                UnityEngine.Shader shader => GeneratedShaders.FileOf(shader),
                UnityEngine.ComputeShader compute => compute.m_File,
                _ => null,
            };
            if (string.IsNullOrEmpty(genFile) || !File.Exists(genFile))
                continue;
            string full = Path.GetFullPath(genFile);
            if (!full.StartsWith(genDir, StringComparison.Ordinal))
                continue;
            string rel = Path.GetRelativePath(genDir, full).Replace('\\', '/');
            if (!string.IsNullOrEmpty(rel) && !rel.StartsWith("..", StringComparison.Ordinal))
                rels.Add(rel);
        }
        return rels.ToList();
    }

    internal static BakeScriptedAssetsResponse BakeScriptedAssets(BakeScriptedAssetsRequest request)
    {
        var baked = new List<string>();
        var bakedSico = new List<BakedSicoAssetResult>();
        var generatedShadersByGuid = new Dictionary<string, List<string>>(StringComparer.OrdinalIgnoreCase);
        if (request?.Assets == null || request.Assets.Count == 0)
        {
            return new BakeScriptedAssetsResponse
            {
                BakedGuids = baked,
                BakedSicoAssets = bakedSico,
                GeneratedShadersByGuid = generatedShadersByGuid,
            };
        }

        string prevCwd = Directory.GetCurrentDirectory();
        string workDir = !string.IsNullOrEmpty(s_WorkingDirectory) && Directory.Exists(s_WorkingDirectory)
            ? s_WorkingDirectory
            : ProjectInfo.ProjectPath;
        bool changedCwd = !string.IsNullOrEmpty(workDir) && Directory.Exists(workDir);
        if (changedCwd) Directory.SetCurrentDirectory(workDir);
        try
        {
            var orderedItems = request.Assets
                .OrderBy(a =>
                {
                    string p = AssetDatabase.GUIDToAssetPath(a.Guid) ?? "";
                    return p.EndsWith(".shadersubgraph", StringComparison.OrdinalIgnoreCase) ? 0
                        : p.EndsWith(".shadergraph", StringComparison.OrdinalIgnoreCase) ? 2
                        : p.EndsWith(".vfx", StringComparison.OrdinalIgnoreCase) ? 3 : 1;
                })
                .ToList();
            foreach (var item in orderedItems)
            {
                if (string.IsNullOrEmpty(item.Guid) || string.IsNullOrEmpty(item.OutputPath)) continue;
                if (!AssetDatabaseRuntime.TryInfo(item.Guid, out var info) || info == null)
                    continue;
                bool isVfx = string.Equals(info.Kind, "vfx", StringComparison.Ordinal);
                bool isScripted = string.Equals(info.Kind, "scripted", StringComparison.Ordinal)
                    && ScriptedImports.ImportsAsset(info.Importer, info.ImporterFileId, info.Path, info.ImporterOverride);
                if (!isVfx && !isScripted)
                    continue;
                try
                {
                    var file = AssetDatabaseRuntime.LoadFile(item.Guid);
                    if (file == null || file.Objects.Count == 0) continue;

                    bool needsSico = !string.IsNullOrEmpty(item.SicoOutputPath)
                        && file.Objects.Values.Any(o =>
                            o is UnityEngine.GameObject
                            || o is UnityEngine.Sprite
                            || o is UnityEngine.Texture2D
                            || o is UnityEngine.Mesh
                            || o is UnityEngine.SpeedTreeWindAsset
                            || o is UnityEngine.VFX.VisualEffectAsset);

                    if (needsSico)
                    {
                        var serializeFile = file;
                        if (file.MainObject is UnityEngine.VFX.VisualEffectAsset vfxAsset)
                        {
                            // Exclude Editor-only VisualEffectResource/VFXGraph source models and
                            // pack only the compiled VisualEffectAsset, its imported sub-assets
                            // (Shaders/ComputeShaders/Materials), and any ScriptableObject processors.
                            var clean = new LoadedFile
                            {
                                Guid = file.Guid,
                                Path = file.Path,
                                MainObject = vfxAsset,
                            };
                            var objToId = new Dictionary<UnityEngine.Object, long>(ReferenceEqualityComparer.Instance);
                            foreach (var kv in file.Objects)
                                if (kv.Value != null) objToId[kv.Value] = kv.Key;
                            long assetFid = objToId.TryGetValue(vfxAsset, out var existingFid)
                                ? existingFid
                                : VisualEffectImports.AssetFileId;
                            clean.Objects[assetFid] = vfxAsset;
                            var usedIds = new HashSet<long> { assetFid };
                            var included = new HashSet<UnityEngine.Object>(ReferenceEqualityComparer.Instance) { vfxAsset };
                            if (vfxAsset.m_Imported != null)
                            {
                                foreach (var imp in vfxAsset.m_Imported)
                                {
                                    if (imp != null && objToId.TryGetValue(imp, out var impFid))
                                    {
                                        clean.Objects[impFid] = imp;
                                        usedIds.Add(impFid);
                                        included.Add(imp);
                                    }
                                }
                            }
                            long nextExtProcId = -500000L;
                            var processors = vfxAsset.m_Data?.Processors;
                            if (processors != null)
                            {
                                for (int s = 0; s < processors.Length; s++)
                                {
                                    var row = processors[s];
                                    if (row == null) continue;
                                    for (int t = 0; t < row.Length; t++)
                                    {
                                        var proc = row[t];
                                        if (proc == null || included.Contains(proc)) continue;
                                        if (proc is UnityEngine.ScriptableObject)
                                        {
                                            while (usedIds.Contains(nextExtProcId)) nextExtProcId--;
                                            long sid = nextExtProcId--;
                                            usedIds.Add(sid);
                                            clean.Objects[sid] = proc;
                                            included.Add(proc);
                                        }
                                    }
                                }
                            }
                            serializeFile = clean;
                        }

                        if (ScriptedArtifactObjectCodec.TrySerialize(
                            serializeFile, serializeFile.Path, item.Guid, out var payload, out var externalGuids, out var skipReason))
                        {
                            var compressed = ScriptedArtifactReader.CompressPayload(payload);
                            string? sicoParent = Path.GetDirectoryName(item.SicoOutputPath);
                            if (!string.IsNullOrEmpty(sicoParent)) Directory.CreateDirectory(sicoParent);
                            File.WriteAllBytes(item.SicoOutputPath, compressed);

                            long mainFileId = 0;
                            if (serializeFile.MainObject != null)
                            {
                                foreach (var kv in serializeFile.Objects)
                                {
                                    if (ReferenceEquals(kv.Value, serializeFile.MainObject))
                                    {
                                        mainFileId = kv.Key;
                                        break;
                                    }
                                }
                            }

                            string writtenHierarchy = "";
                            if (file.MainObject is UnityEngine.GameObject root && !string.IsNullOrEmpty(item.HierarchyOutputPath))
                            {
                                try
                                {
                                    string hierarchyYaml = ImportedPrefabDocuments.Write(file, root);
                                    string? hParent = Path.GetDirectoryName(item.HierarchyOutputPath);
                                    if (!string.IsNullOrEmpty(hParent)) Directory.CreateDirectory(hParent);
                                    File.WriteAllText(item.HierarchyOutputPath, hierarchyYaml, System.Text.Encoding.UTF8);
                                    writtenHierarchy = item.HierarchyOutputPath;
                                }
                                catch (Exception he)
                                {
                                    UnityEngine.Debug.LogWarning($"Unbound: writing hierarchy YAML for ScriptedImporter asset {item.Guid} ({file.Path}) failed: {he.Message}");
                                }
                            }

                            var sicoGenShaders = CollectOwnedGeneratedShaders(serializeFile);
                            if (sicoGenShaders.Count > 0)
                                generatedShadersByGuid[item.Guid.ToLowerInvariant()] = sicoGenShaders;

                            bakedSico.Add(new BakedSicoAssetResult
                            {
                                Guid = item.Guid.ToLowerInvariant(),
                                SicoPath = item.SicoOutputPath,
                                HierarchyPath = writtenHierarchy,
                                MainFileId = mainFileId,
                                ExternalGuids = externalGuids?.ToList() ?? new List<string>(),
                            });
                            continue;
                        }
                        UnityEngine.Debug.LogWarning($"Unbound: SICO serialization for ScriptedImporter asset {item.Guid} ({file.Path}) skipped ({skipReason}); falling back to YAML.");
                    }

                    var itemGenShaders = CollectOwnedGeneratedShaders(file);
                    if (itemGenShaders.Count > 0)
                        generatedShadersByGuid[item.Guid.ToLowerInvariant()] = itemGenShaders;

                    if (!EditorYamlWriter.TryWriteScriptedObjects(file.Objects, file.MainObject, null, out _, out string yaml))
                        continue;

                    string? parent = Path.GetDirectoryName(item.OutputPath);
                    if (!string.IsNullOrEmpty(parent)) Directory.CreateDirectory(parent);
                    File.WriteAllText(item.OutputPath, yaml, System.Text.Encoding.UTF8);
                    baked.Add(item.Guid.ToLowerInvariant());
                }
                catch (Exception e)
                {
                    UnityEngine.Debug.LogWarning($"Unbound: baking ScriptedImporter asset {item.Guid} failed: {e.Message}");
                }
            }
        }
        finally
        {
            if (changedCwd && Directory.Exists(prevCwd))
                Directory.SetCurrentDirectory(prevCwd);
        }
        return new BakeScriptedAssetsResponse
        {
            BakedGuids = baked,
            BakedSicoAssets = bakedSico,
            GeneratedShadersByGuid = generatedShadersByGuid,
        };
    }

    /// <summary>Populates missing <see cref="UnityEngine.Rendering.IRenderPipelineGraphicsSettings"/>
    /// containers (including <see cref="UnityEngine.Rendering.IRenderPipelineResources"/> such as
    /// SSAO shaders and BlueNoise textures) on each project <see cref="UnityEngine.Rendering.RenderPipelineGlobalSettings"/>
    /// asset and writes the populated Unity YAML into the standalone player staging area. Also
    /// synthesizes default global settings for any configured <see cref="UnityEngine.Rendering.RenderPipelineAsset"/>
    /// whose pipeline type has no registered global settings asset in <c>GraphicsSettings.asset</c>.</summary>
    internal static BakeScriptedAssetsResponse BakeRenderPipelineGlobalSettings(BakeScriptedAssetsRequest request)
    {
        var baked = new List<string>();
        var synthesized = new List<SynthesizedRpGlobalSettingsResult>();
        bool hasAssets = request?.Assets != null && request.Assets.Count > 0;
        bool hasFallbackDir = !string.IsNullOrEmpty(request?.FallbackOutputDir);
        if (!hasAssets && !hasFallbackDir)
            return new BakeScriptedAssetsResponse { BakedGuids = baked, SynthesizedRpGlobals = synthesized };

        string prevCwd = Directory.GetCurrentDirectory();
        string workDir = !string.IsNullOrEmpty(s_WorkingDirectory) && Directory.Exists(s_WorkingDirectory)
            ? s_WorkingDirectory
            : ProjectInfo.ProjectPath;
        bool changedCwd = !string.IsNullOrEmpty(workDir) && Directory.Exists(workDir);
        if (changedCwd) Directory.SetCurrentDirectory(workDir);
        try
        {
            var coveredPipelineTypes = new HashSet<string>(StringComparer.Ordinal);
            if (hasAssets)
            {
                foreach (var item in request!.Assets)
                {
                    if (string.IsNullOrEmpty(item.Guid) || string.IsNullOrEmpty(item.OutputPath)) continue;
                    try
                    {
                        var file = AssetDatabaseRuntime.LoadFile(item.Guid);
                        if (file == null || file.MainObject is not UnityEngine.Rendering.RenderPipelineGlobalSettings settings)
                            continue;

                        UnityEditor.Rendering.EditorGraphicsSettings.PopulateRenderPipelineGraphicsSettings(settings);
                        if (!EditorYamlWriter.TryWriteScriptedObjects(file.Objects, file.MainObject, null, out _, out string yaml))
                            continue;

                        string? parent = Path.GetDirectoryName(item.OutputPath);
                        if (!string.IsNullOrEmpty(parent)) Directory.CreateDirectory(parent);
                        File.WriteAllText(item.OutputPath, yaml, System.Text.Encoding.UTF8);
                        baked.Add(item.Guid.ToLowerInvariant());

                        var supported = settings.GetType()
                            .GetCustomAttribute<UnityEngine.Rendering.SupportedOnRenderPipelineAttribute>();
                        if (supported?.renderPipelineTypes != null)
                        {
                            foreach (var rpAssetType in supported.renderPipelineTypes)
                            {
                                var rpType = UnityEditor.Rendering.RenderPipelineEditorUtility
                                    .GetPipelineTypeFromPipelineAssetType(rpAssetType);
                                if (!string.IsNullOrEmpty(rpType?.FullName))
                                    coveredPipelineTypes.Add(rpType.FullName);
                            }
                        }
                    }
                    catch (Exception e)
                    {
                        UnityEngine.Debug.LogWarning($"Unbound: baking RenderPipelineGlobalSettings {item.Guid} failed: {e.Message}");
                    }
                }
            }

            if (hasFallbackDir)
            {
                var configuredList = new List<UnityEngine.Rendering.RenderPipelineAsset>();
                var currentConfigured = UnityEngine.Rendering.GraphicsSettings.allConfiguredRenderPipelines;
                if (currentConfigured.Length == 0)
                {
                    UnityEngine.Rendering.GraphicsSettings.LoadProjectRenderPipelinesFromSettings();
                    currentConfigured = UnityEngine.Rendering.GraphicsSettings.allConfiguredRenderPipelines;
                }
                foreach (var p in currentConfigured)
                    if (p != null && !configuredList.Contains(p)) configuredList.Add(p);
                if (request?.CustomPipelineGuids != null)
                {
                    foreach (var rpGuid in request.CustomPipelineGuids)
                    {
                        if (string.IsNullOrWhiteSpace(rpGuid)) continue;
                        var loaded = AssetDatabaseRuntime.LoadMain(rpGuid.Trim().ToLowerInvariant(), typeof(UnityEngine.Rendering.RenderPipelineAsset))
                            as UnityEngine.Rendering.RenderPipelineAsset;
                        if (loaded != null && !configuredList.Contains(loaded))
                            configuredList.Add(loaded);
                    }
                }
                foreach (var pipelineAsset in configuredList)
                {
                    if (pipelineAsset == null) continue;
                    try
                    {
                        var rpAssetType = pipelineAsset.GetType();
                        var pipelineType = UnityEditor.Rendering.RenderPipelineEditorUtility
                            .GetPipelineTypeFromPipelineAssetType(rpAssetType);
                        if (pipelineType == null || string.IsNullOrEmpty(pipelineType.FullName))
                            continue;
                        if (!coveredPipelineTypes.Add(pipelineType.FullName))
                            continue;

                        var settings = UnityEngine.Rendering.GraphicsSettings.GetSettingsForRenderPipeline(pipelineType);
                        if (settings == null)
                        {
                            foreach (var candidate in UnityEditor.TypeCache.GetTypesDerivedFrom<UnityEngine.Rendering.RenderPipelineGlobalSettings>())
                            {
                                if (candidate.IsAbstract || candidate.IsGenericType) continue;
                                if (!UnityEngine.Rendering.SupportedOnRenderPipelineAttribute
                                    .IsTypeSupportedOnRenderPipeline(candidate, rpAssetType))
                                    continue;
                                settings = UnityEngine.ScriptableObject.CreateInstance(candidate)
                                    as UnityEngine.Rendering.RenderPipelineGlobalSettings;
                                if (settings != null) break;
                            }
                        }
                        if (settings == null) continue;

                        UnityEditor.Rendering.EditorGraphicsSettings.PopulateRenderPipelineGraphicsSettings(settings);
                        const long defaultFileId = 11400000L;
                        var singleObj = new Dictionary<long, UnityEngine.Object> { [defaultFileId] = settings };
                        if (!EditorYamlWriter.TryWriteScriptedObjects(singleObj, settings, null, out long mainFileId, out string yaml))
                            continue;

                        var hash = System.Security.Cryptography.SHA256.HashData(
                            System.Text.Encoding.UTF8.GetBytes("unbound:rp-global-settings:" + pipelineType.FullName));
                        string synthGuid = Convert.ToHexString(hash.AsSpan(0, 16)).ToLowerInvariant();
                        Directory.CreateDirectory(request!.FallbackOutputDir);
                        string outPath = Path.Combine(request.FallbackOutputDir, $"{synthGuid}.asset");
                        File.WriteAllText(outPath, yaml, System.Text.Encoding.UTF8);
                        synthesized.Add(new SynthesizedRpGlobalSettingsResult
                        {
                            PipelineType = pipelineType.FullName,
                            Guid = synthGuid,
                            FileId = mainFileId != 0 ? mainFileId : defaultFileId,
                            OutputPath = outPath,
                        });
                    }
                    catch (Exception e)
                    {
                        UnityEngine.Debug.LogWarning($"Unbound: synthesizing fallback RenderPipelineGlobalSettings for {pipelineAsset.GetType().Name} failed: {e.Message}");
                    }
                }
            }
        }
        finally
        {
            if (changedCwd && Directory.Exists(prevCwd))
                Directory.SetCurrentDirectory(prevCwd);
        }
        return new BakeScriptedAssetsResponse { BakedGuids = baked, SynthesizedRpGlobals = synthesized };
    }

    internal static ImportScriptedAssetsResponse ImportScriptedAssets(ImportScriptedAssetsRequest request)
    {
        var response = new ImportScriptedAssetsResponse();
        if (request?.Assets == null || request.Assets.Count == 0)
            return response;

        string prevCwd = Environment.CurrentDirectory;
        string workDir = !string.IsNullOrEmpty(s_WorkingDirectory) && Directory.Exists(s_WorkingDirectory)
            ? s_WorkingDirectory
            : ProjectInfo.ProjectPath;
        bool changedCwd = !string.IsNullOrEmpty(workDir) && Directory.Exists(workDir);
        if (changedCwd) Environment.CurrentDirectory = workDir;
        try
        {
            var orderedItems = request.Assets
                .OrderBy(a => a.Path.EndsWith(".shadersubgraph", StringComparison.OrdinalIgnoreCase) ? 0
                    : a.Path.EndsWith(".shadergraph", StringComparison.OrdinalIgnoreCase) ? 2 : 1)
                .ToList();
            foreach (var item in orderedItems)
            {
                if (string.IsNullOrEmpty(item.Guid) || string.IsNullOrEmpty(item.File) || !File.Exists(item.File))
                    continue;
                try
                {
                    if (item.Path.EndsWith(".shadergraph", StringComparison.OrdinalIgnoreCase)
                        || item.Path.EndsWith(".shadersubgraph", StringComparison.OrdinalIgnoreCase))
                    {
                        // Shader Graph assets (including legacy metas with DefaultImporter) emit
                        // compiled `.shader` sources into `generated-shaders/` when loaded through
                        // the Editor AssetDatabase; they remain `kind = "shader"` in iOS packing.
                        AssetDatabaseRuntime.LoadFile(item.Guid);
                        continue;
                    }
                    string assetPath = !string.IsNullOrEmpty(item.Path) && File.Exists(item.Path)
                        ? item.Path
                        : item.File;
                    var info = new AssetDatabaseRuntime.AssetInfo
                    {
                        Guid = item.Guid,
                        Path = assetPath,
                        File = item.File,
                        Kind = "scripted",
                        Importer = item.ImporterGuid,
                        ImporterFileId = item.ImporterFileId != 0 ? item.ImporterFileId : 11500000,
                    };
                    var loaded = ScriptedImports.Import(info);
                    if (loaded == null || loaded.Objects.Count == 0)
                        continue;

                    if (EditorYamlWriter.TryWriteScriptedObjects(loaded.Objects, loaded.MainObject, null, out long mainFileId, out string yaml))
                    {
                        response.Assets.Add(new ImportedScriptedAssetResult
                        {
                            Guid = item.Guid,
                            MainFileId = mainFileId,
                            Yaml = yaml,
                        });
                    }
                }
                catch (Exception e)
                {
                    Debug.LogWarning($"Unbound iOS: ScriptedImporter for '{item.Path}' ({item.Guid}) skipped: {e.Message}");
                }
            }
        }
        finally
        {
            if (changedCwd) Environment.CurrentDirectory = prevCwd;
        }
        return response;
    }

    static void ConfigureHeadlessAssetBridge()
    {
        if (Native.IsReady) return;

        Resources.PackedFinder = (query, folder) =>
        {
            var found = new List<(string Guid, string Path)>();
            string q = (query ?? "").Replace('\\', '/').Trim('/');
            string prefix = string.IsNullOrEmpty(q) ? "" : q + "/";
            foreach (var assetPath in AssetDatabase.GetAllAssetPaths())
            {
                string norm = assetPath.Replace('\\', '/');
                int resIdx = norm.LastIndexOf("/Resources/", StringComparison.OrdinalIgnoreCase);
                if (resIdx < 0) continue;
                string tail = norm.Substring(resIdx + "/Resources/".Length);
                string ext = Path.GetExtension(tail);
                string resPath = string.IsNullOrEmpty(ext) ? tail : tail.Substring(0, tail.Length - ext.Length);
                bool match = !folder
                    ? string.Equals(resPath, q, StringComparison.OrdinalIgnoreCase)
                    : (string.IsNullOrEmpty(q)
                        || string.Equals(resPath, q, StringComparison.OrdinalIgnoreCase)
                        || resPath.StartsWith(prefix, StringComparison.OrdinalIgnoreCase));
                if (match)
                {
                    string guid = AssetDatabase.AssetPathToGUID(assetPath);
                    if (!string.IsNullOrEmpty(guid))
                        found.Add((guid, assetPath));
                }
            }
            return found;
        };

        AssetDatabaseRuntime.InfoOverride = guid =>
        {
            string relPath = AssetDatabase.GUIDToAssetPath(guid);
            if (string.IsNullOrEmpty(relPath))
                throw new InvalidOperationException($"headless asset '{guid}' not found");
            string fullPath = AssetDatabase.FileOf(relPath);
            string ext = Path.GetExtension(fullPath).ToLowerInvariant();
            string? importerGuid = null;
            long importerFileId = 0;
            bool isDir = Directory.Exists(fullPath);
            string kind = isDir ? "folder" : ext switch
            {
                ".prefab" => "prefab",
                ".cs" => "script",
                ".asset" or ".mat" or ".anim" or ".controller" or ".overridecontroller" or ".guiskin"
                    or ".fontsettings" or ".shadervariants" or ".physicmaterial" or ".physicsmaterial"
                    or ".physicsmaterial2d" or ".rendertexture" or ".mixer" or ".mask" or ".cubemap"
                    or ".flare" or ".lighting" or ".terrainlayer" or ".playable" or ".signal"
                    or ".spriteatlas" or ".spriteatlasv2" or ".brush" or ".giparams" => "yaml",
                ".txt" or ".json" or ".bytes" or ".xml" or ".csv" or ".yaml" or ".yml" or ".hlsl" or ".cginc" or ".template" => "text",
                ".shader" => "shader",
                ".png" or ".jpg" or ".jpeg" or ".tga" or ".psd" or ".exr" => "texture",
                ".wav" or ".mp3" or ".ogg" => "audio",
                ".ttf" or ".otf" => "font",
                _ => "other",
            };
            if (!isDir && (kind == "other" || ScriptedImports.ForExtension(relPath) != null))
            {
                var metaScript = ReadMetaScriptedImporter(fullPath + ".meta");
                if (metaScript != null)
                {
                    kind = "scripted";
                    importerGuid = metaScript.Value.Guid;
                    importerFileId = metaScript.Value.FileId;
                }
                else if (ScriptedImports.ForExtension(relPath) != null)
                {
                    kind = "scripted";
                }
            }
            return new AssetDatabaseRuntime.AssetInfo
            {
                Guid = guid,
                Path = relPath,
                File = fullPath,
                Kind = kind,
                Importer = importerGuid,
                ImporterFileId = importerFileId != 0 ? importerFileId : 11500000,
            };
        };

        Native.DocumentLoaderOverride = key =>
        {
            if (string.IsNullOrEmpty(key)) return null;
            if (key.StartsWith("meta:", StringComparison.Ordinal))
            {
                string metaGuid = key.Substring(5);
                string metaRel = AssetDatabase.GUIDToAssetPath(metaGuid);
                if (string.IsNullOrEmpty(metaRel)) return new List<YDocument>();
                string metaFull = AssetDatabase.FileOf(metaRel) + ".meta";
                return ParseMetaImporterDocumentOffline(metaFull, metaRel);
            }
            string clean = key.StartsWith("raw:", StringComparison.Ordinal) ? key.Substring(4) : key;
            string relPath = clean.Contains('/') ? clean : AssetDatabase.GUIDToAssetPath(clean);
            if (string.IsNullOrEmpty(relPath)) return null;
            string fullPath = AssetDatabase.FileOf(relPath);
            if (!File.Exists(fullPath)) return null;
            return ParseUnityYamlDocumentsOffline(fullPath);
        };

        AssetDatabaseRuntime.Importers["text"] = info =>
        {
            string name = Path.GetFileNameWithoutExtension(info.Path);
            long size = File.Exists(info.File) ? new FileInfo(info.File).Length : 0;
            var asset = File.Exists(info.File)
                ? new TextAsset(info.File, name, size)
                : new TextAsset("") { name = name };
            asset.IsPersistentAsset = true;
            var lf = new LoadedFile { MainObject = asset };
            lf.Objects[4900000] = asset;
            return lf;
        };
        AssetDatabaseRuntime.Importers["script"] = info =>
        {
            string name = Path.GetFileNameWithoutExtension(info.Path);
            var script = new MonoScript { name = name };
            script.IsPersistentAsset = true;
            var lf = new LoadedFile { MainObject = script };
            lf.Objects[11500000] = script;
            return lf;
        };
    }

    static (string Guid, long FileId)? ReadMetaScriptedImporter(string metaPath)
    {
        if (!File.Exists(metaPath)) return null;
        try
        {
            var top = UnityYamlText.ParseTopLevel(File.ReadAllText(metaPath)).ToNode();
            if (top?.Kind != YKind.Map) return null;
            var si = top["ScriptedImporter"];
            if (si?.Kind != YKind.Map) return null;
            var script = si["script"];
            if (script?.Kind == YKind.Map)
            {
                string? g = script["guid"]?.Scalar;
                if (!string.IsNullOrEmpty(g))
                {
                    long.TryParse(script["fileID"]?.Scalar, out long fid);
                    return (g.ToLowerInvariant(), fid);
                }
            }
        }
        catch { }
        return null;
    }

    static List<YDocument> ParseMetaImporterDocumentOffline(string metaPath, string assetRelPath)
    {
        var docs = new List<YDocument>();
        if (!File.Exists(metaPath)) return docs;
        try
        {
            var top = UnityYamlText.ParseTopLevel(File.ReadAllText(metaPath)).ToNode();
            if (top != null && top.Kind == YKind.Map && top.Keys != null)
            {
                for (int i = 0; i < top.Keys.Length; i++)
                {
                    string k = top.Keys[i];
                    if (k == "fileFormatVersion" || k == "guid" || k == "folderAsset" || k == "timeCreated" || k == "licenseType" || k == "labels")
                        continue;
                    if (top.Values[i] != null && top.Values[i].Kind == YKind.Map)
                    {
                        docs.Add(new YDocument
                        {
                            ClassId = 0,
                            FileId = 0,
                            TypeName = k,
                            Body = top.Values[i],
                        });
                        return docs;
                    }
                }
            }
        }
        catch { }
        string fallback = AssetDatabase.ImporterOf(assetRelPath) ?? "DefaultImporter";
        docs.Add(new YDocument
        {
            ClassId = 0,
            FileId = 0,
            TypeName = fallback,
            Body = new YNode { Kind = YKind.Map, Keys = Array.Empty<string>(), Values = Array.Empty<YNode>() },
        });
        return docs;
    }

    static List<YDocument> ParseUnityYamlDocumentsOffline(string filePath)
    {
        var docs = new List<YDocument>();
        string text;
        try { text = File.ReadAllText(filePath); }
        catch { return docs; }

        int pos = 0;
        int len = text.Length;
        while (pos < len)
        {
            int hdr = text.IndexOf("--- !u!", pos, StringComparison.Ordinal);
            if (hdr < 0) break;
            int lineEnd = text.IndexOf('\n', hdr);
            if (lineEnd < 0) lineEnd = len;
            string headerLine = text.Substring(hdr + 7, lineEnd - (hdr + 7)).Trim();
            int nextHdr = text.IndexOf("\n--- !u!", lineEnd, StringComparison.Ordinal);
            int bodyEnd = nextHdr < 0 ? len : nextHdr + 1;
            string bodyText = text.Substring(lineEnd, bodyEnd - lineEnd).TrimStart('\r', '\n');
            pos = bodyEnd;

            int amp = headerLine.IndexOf('&');
            if (amp < 0) continue;
            if (!int.TryParse(headerLine.Substring(0, amp).Trim(), out int classId)) continue;
            string fidStr = headerLine.Substring(amp + 1).Trim();
            bool stripped = fidStr.EndsWith("stripped", StringComparison.Ordinal);
            if (stripped) fidStr = fidStr.Substring(0, fidStr.Length - "stripped".Length).Trim();
            if (!long.TryParse(fidStr, out long fileId)) continue;

            try
            {
                var parsed = UnityYamlText.ParseTopLevel(bodyText);
                var node = parsed.ToNode();
                if (node != null && node.Kind == YKind.Map && node.Keys != null && node.Keys.Length > 0)
                {
                    docs.Add(new YDocument
                    {
                        ClassId = classId,
                        FileId = fileId,
                        Stripped = stripped,
                        TypeName = node.Keys[0],
                        Body = node.Values[0],
                    });
                }
            }
            catch
            {
                // Skip non-YAML or binary documents gracefully.
            }
        }
        return docs;
    }
}

using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Text.Json;
using Unbound.Runtime;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.IosHost
{
    internal sealed class PackedResourceEntry
    {
        public string ResourcePath;
        public string Guid;
        public string AssetPath;
        public string Kind;
    }

    internal sealed class PackedAssetEntry
    {
        public string Guid;
        public string Path;
        public string Kind;
        public long MainFileId;
        public string DocPath;
        public string RawPath;
    }

    internal sealed class PackedSceneEntry
    {
        public string Name;
        public string Path;
        public string Guid;
        public int BuildIndex;
        public string DocPath;
    }

    /// <summary>
    /// Offline `Resources.Load*`, `AssetDatabaseRuntime`, `YBinary` `.udoc` document, and scene
    /// loader for `Unbound.IosHost`. Serves host-packed prefabs, ScriptableObjects, TextAssets,
    /// Textures, Sprites, Fonts, AudioClips, and build scenes from `Data/unbound/` without
    /// requiring a desktop native bridge connection.
    /// </summary>
    internal static unsafe class IosResourceLoader
    {
        static string s_DataDir = "";
        static readonly List<PackedResourceEntry> s_Resources = new();
        static readonly Dictionary<string, PackedAssetEntry> s_AssetsByGuid = new(StringComparer.OrdinalIgnoreCase);
        static readonly Dictionary<string, PackedSceneEntry> s_ScenesByPath = new(StringComparer.OrdinalIgnoreCase);
        static readonly List<PackedSceneEntry> s_Scenes = new();
        static Dictionary<string, (string Assembly, string FullName, int ExecutionOrder)> s_ScriptMap = new(StringComparer.OrdinalIgnoreCase);
        static Dictionary<string, string> s_PluginDllByGuid = new(StringComparer.OrdinalIgnoreCase);
        static readonly Dictionary<string, Dictionary<long, Type>> s_PluginScriptCache = new(StringComparer.OrdinalIgnoreCase);

        internal static IReadOnlyList<PackedSceneEntry> Scenes => s_Scenes;

        internal static void Initialize(
            string dataDir,
            Dictionary<string, (string Assembly, string FullName, int ExecutionOrder)> scriptMap,
            Dictionary<string, string> pluginDllByGuid)
        {
            s_DataDir = dataDir ?? "";
            s_Resources.Clear();
            s_AssetsByGuid.Clear();
            s_ScenesByPath.Clear();
            s_Scenes.Clear();
            s_PluginScriptCache.Clear();
            s_ScriptMap = scriptMap ?? new Dictionary<string, (string, string, int)>(StringComparer.OrdinalIgnoreCase);
            s_PluginDllByGuid = pluginDllByGuid ?? new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);

            LoadResourcesIndex(s_DataDir);

            // Install offline overrides so Resources.Load*, ObjectGraphBuilder, and SceneManager
            // never attempt to invoke the desktop native bridge.
            Resources.PackedFinder = FindPackedResources;
            AssetDatabaseRuntime.InfoOverride = LookupAssetInfo;
            Native.DocumentLoaderOverride = LoadPackedDocuments;
            GameDomain.ResolveScriptOverride = ResolvePackedScript;

            AssetDatabaseRuntime.Importers["texture"] = ImportPackedTexture;
            AssetDatabaseRuntime.Importers["text"] = ImportPackedText;
            AssetDatabaseRuntime.Importers["font"] = ImportPackedFont;
            AssetDatabaseRuntime.Importers["audio"] = ImportPackedAudio;
            AssetDatabaseRuntime.Importers["model"] = ImportPackedModel;

            // Ensure ProjectInfo.Features enables legacy UnityEngine.UI GUID remapping.
            ProjectInfo.Features.Add("ImplicitUguiReferences");
        }

        static void LoadResourcesIndex(string dataDir)
        {
            string indexPath = Path.Combine(dataDir, "unbound", "resources.json");
            if (!File.Exists(indexPath))
                return;

            try
            {
                string json = File.ReadAllText(indexPath);
                using var doc = JsonDocument.Parse(json);
                var root = doc.RootElement;

                if (root.TryGetProperty("resources", out var resArr) && resArr.ValueKind == JsonValueKind.Array)
                {
                    foreach (var el in resArr.EnumerateArray())
                    {
                        string resPath = el.TryGetProperty("resource_path", out var rp) ? rp.GetString() ?? "" : "";
                        string guid = el.TryGetProperty("guid", out var g) ? g.GetString() ?? "" : "";
                        string assetPath = el.TryGetProperty("asset_path", out var ap) ? ap.GetString() ?? "" : "";
                        string kind = el.TryGetProperty("kind", out var k) ? k.GetString() ?? "" : "";
                        if (!string.IsNullOrEmpty(resPath) && !string.IsNullOrEmpty(guid))
                        {
                            s_Resources.Add(new PackedResourceEntry
                            {
                                ResourcePath = resPath.Replace('\\', '/').Trim('/'),
                                Guid = guid,
                                AssetPath = assetPath,
                                Kind = kind,
                            });
                        }
                    }
                }

                if (root.TryGetProperty("assets", out var assetsObj) && assetsObj.ValueKind == JsonValueKind.Object)
                {
                    foreach (var prop in assetsObj.EnumerateObject())
                    {
                        var v = prop.Value;
                        var entry = new PackedAssetEntry
                        {
                            Guid = prop.Name,
                            Path = v.TryGetProperty("path", out var p) ? p.GetString() ?? "" : "",
                            Kind = v.TryGetProperty("kind", out var k) ? k.GetString() ?? "" : "",
                            MainFileId = v.TryGetProperty("main_file_id", out var m) && m.TryGetInt64(out var mv) ? mv : 0,
                            DocPath = v.TryGetProperty("doc_path", out var d) ? d.GetString() ?? "" : "",
                            RawPath = v.TryGetProperty("raw_path", out var r) ? r.GetString() ?? "" : "",
                        };
                        s_AssetsByGuid[entry.Guid] = entry;
                    }
                }

                if (root.TryGetProperty("scenes", out var scenesArr) && scenesArr.ValueKind == JsonValueKind.Array)
                {
                    foreach (var el in scenesArr.EnumerateArray())
                    {
                        var scene = new PackedSceneEntry
                        {
                            Name = el.TryGetProperty("name", out var n) ? n.GetString() ?? "" : "",
                            Path = el.TryGetProperty("path", out var p) ? (p.GetString() ?? "").Replace('\\', '/') : "",
                            Guid = el.TryGetProperty("guid", out var g) ? g.GetString() ?? "" : "",
                            BuildIndex = el.TryGetProperty("build_index", out var bi) && bi.TryGetInt32(out var biv) ? biv : s_Scenes.Count,
                            DocPath = el.TryGetProperty("doc_path", out var d) ? d.GetString() ?? "" : "",
                        };
                        if (!string.IsNullOrEmpty(scene.DocPath))
                        {
                            s_Scenes.Add(scene);
                            if (!string.IsNullOrEmpty(scene.Path))
                                s_ScenesByPath[scene.Path] = scene;
                            if (!string.IsNullOrEmpty(scene.Guid))
                                s_ScenesByPath[scene.Guid] = scene;
                        }
                    }
                }
            }
            catch (Exception e)
            {
                Debug.LogWarning($"Unbound iOS: failed loading resources index: {e.Message}");
            }
        }

        static List<(string Guid, string Path)> FindPackedResources(string path, bool folder)
        {
            var results = new List<(string Guid, string Path)>();
            string query = (path ?? "").Replace('\\', '/').Trim('/');
            string prefix = string.IsNullOrEmpty(query) ? "" : query + "/";

            for (int i = 0; i < s_Resources.Count; i++)
            {
                var r = s_Resources[i];
                if (!folder)
                {
                    if (string.Equals(r.ResourcePath, query, StringComparison.OrdinalIgnoreCase))
                        results.Add((r.Guid, r.AssetPath));
                }
                else
                {
                    if (string.IsNullOrEmpty(query)
                        || string.Equals(r.ResourcePath, query, StringComparison.OrdinalIgnoreCase)
                        || r.ResourcePath.StartsWith(prefix, StringComparison.OrdinalIgnoreCase))
                    {
                        results.Add((r.Guid, r.AssetPath));
                    }
                }
            }
            return results;
        }

        static AssetDatabaseRuntime.AssetInfo LookupAssetInfo(string guid)
        {
            if (string.IsNullOrEmpty(guid))
                throw new InvalidOperationException("empty asset guid");

            if (s_AssetsByGuid.TryGetValue(guid, out var entry))
            {
                string fileOnDisk = "";
                if (!string.IsNullOrEmpty(entry.RawPath))
                    fileOnDisk = ResolveUnboundFile(entry.RawPath);
                else if (!string.IsNullOrEmpty(entry.DocPath))
                    fileOnDisk = ResolveUnboundFile(entry.DocPath);

                return new AssetDatabaseRuntime.AssetInfo
                {
                    Guid = entry.Guid,
                    Path = entry.Path,
                    File = fileOnDisk,
                    Kind = entry.Kind,
                    MainFileId = entry.MainFileId,
                };
            }

            // Fallback for textures/materials/meshes known only in assets/index.json.
            if (IosRenderBridge.HasPackedTexture(guid))
            {
                return new AssetDatabaseRuntime.AssetInfo
                {
                    Guid = guid,
                    Path = guid,
                    File = "",
                    Kind = "texture",
                };
            }
            if (IosRenderBridge.HasPackedMaterial(guid))
            {
                return new AssetDatabaseRuntime.AssetInfo
                {
                    Guid = guid,
                    Path = guid,
                    File = "",
                    Kind = "material",
                };
            }

            throw new InvalidOperationException($"packed asset '{guid}' not found");
        }

        internal static List<YDocument> LoadPackedDocuments(string pathOrGuid)
        {
            if (string.IsNullOrEmpty(pathOrGuid)) return null;
            string key = pathOrGuid;
            if (key.StartsWith("raw:", StringComparison.Ordinal))
                key = key.Substring(4);

            string docRel = null;
            if (s_AssetsByGuid.TryGetValue(key, out var asset) && !string.IsNullOrEmpty(asset.DocPath))
            {
                docRel = asset.DocPath;
            }
            else if (s_ScenesByPath.TryGetValue(key.Replace('\\', '/'), out var scene) && !string.IsNullOrEmpty(scene.DocPath))
            {
                docRel = scene.DocPath;
            }
            else if (key.EndsWith(".udoc", StringComparison.OrdinalIgnoreCase))
            {
                docRel = key;
            }

            if (string.IsNullOrEmpty(docRel))
                return null;

            string fullPath = ResolveUnboundFile(docRel);
            if (!File.Exists(fullPath))
                return null;

            byte[] bytes = File.ReadAllBytes(fullPath);
            if (bytes.Length == 0) return new List<YDocument>();
            fixed (byte* ptr = bytes)
                return YBinary.DecodeDocuments(ptr, bytes.Length);
        }

        static Type ResolvePackedScript(string guid, long fileId)
        {
            if (string.IsNullOrEmpty(guid)) return null;

            if (s_ScriptMap.TryGetValue(guid, out var meta))
            {
                var t = IosScriptRegistry.Resolve(guid, meta.FullName, meta.Assembly);
                if (t != null)
                {
                    if (meta.ExecutionOrder != 0)
                        ScriptMessages.SetExecutionOrder(t, meta.ExecutionOrder);
                    return t;
                }
            }

            var direct = IosScriptRegistry.Resolve(guid, "", "");
            if (direct != null) return direct;

            // Resolve precompiled plugin DLL script references (`{fileID: md4_hash, guid: dll_guid}`).
            if (fileId != 0 && fileId != 11500000 && s_PluginDllByGuid.TryGetValue(guid, out var pluginAsmName))
            {
                var table = GetOrBuildPluginScriptTable(pluginAsmName);
                if (table.TryGetValue(fileId, out var pluginType))
                    return pluginType;
            }

            return null;
        }

        static Dictionary<long, Type> GetOrBuildPluginScriptTable(string assemblyName)
        {
            if (s_PluginScriptCache.TryGetValue(assemblyName, out var existing))
                return existing;

            var map = new Dictionary<long, Type>();
            try
            {
                var asm = GameDomain.Find(assemblyName) ?? Assembly.Load(assemblyName);
                if (asm != null)
                {
                    GameDomain.RegisterStandaloneAssembly(asm);
                    Type[] types;
                    try { types = asm.GetTypes(); }
                    catch (ReflectionTypeLoadException e) { types = Array.FindAll(e.Types, t => t != null); }
                    foreach (var t in types)
                    {
                        if (t == null || t.IsAbstract || t.IsGenericTypeDefinition) continue;
                        if (!typeof(MonoBehaviour).IsAssignableFrom(t) && !typeof(ScriptableObject).IsAssignableFrom(t))
                            continue;
                        long fid = GameDomain.PluginScriptFileId(t);
                        map.TryAdd(fid, t);
                    }
                }
            }
            catch
            {
                // Assembly may have been trimmed if unused.
            }
            s_PluginScriptCache[assemblyName] = map;
            return map;
        }

        static LoadedFile ImportPackedTexture(AssetDatabaseRuntime.AssetInfo info)
        {
            var tex = IosRenderBridge.ResolveTexture(info.Guid);
            if (tex == null) return null;
            tex.IsPersistentAsset = true;
            var file = new LoadedFile { MainObject = tex };
            file.Objects[2800000] = tex;
            foreach (var (spriteFileId, sprite) in IosRenderBridge.ResolveAllSpritesForTexture(info.Guid))
            {
                if (sprite == null) continue;
                sprite.IsPersistentAsset = true;
                file.Objects[spriteFileId] = sprite;
            }
            return file;
        }

        static LoadedFile ImportPackedText(AssetDatabaseRuntime.AssetInfo info)
        {
            string name = Path.GetFileNameWithoutExtension(info.Path);
            if (string.IsNullOrEmpty(name)) name = info.Guid;
            long size = !string.IsNullOrEmpty(info.File) && File.Exists(info.File)
                ? new FileInfo(info.File).Length
                : 0;
            TextAsset asset;
            using (ObjectRegistry.AsAssets())
            {
                asset = !string.IsNullOrEmpty(info.File) && File.Exists(info.File)
                    ? new TextAsset(info.File, name, size)
                    : new TextAsset("") { name = name };
                asset.IsPersistentAsset = true;
                asset.hideFlags = HideFlags.NotEditable;
            }
            var file = new LoadedFile { MainObject = asset };
            file.Objects[4900000] = asset;
            return file;
        }

        static LoadedFile ImportPackedFont(AssetDatabaseRuntime.AssetInfo info)
        {
            string name = Path.GetFileNameWithoutExtension(info.Path);
            if (string.IsNullOrEmpty(name)) name = info.Guid;
            Font font;
            using (ObjectRegistry.AsAssets())
            {
                font = new Font(name);
                font.IsPersistentAsset = true;
            }
            var file = new LoadedFile { MainObject = font };
            file.Objects[12800000] = font;
            return file;
        }

        static LoadedFile ImportPackedAudio(AssetDatabaseRuntime.AssetInfo info)
        {
            string name = Path.GetFileNameWithoutExtension(info.Path);
            if (string.IsNullOrEmpty(name)) name = info.Guid;
            AudioClip clip;
            using (ObjectRegistry.AsAssets())
            {
                clip = AudioClip.Create(name, 1, 1, 44100, stream: false);
                clip.IsPersistentAsset = true;
            }
            var file = new LoadedFile { MainObject = clip };
            file.Objects[8300000] = clip;
            return file;
        }

        static LoadedFile ImportPackedModel(AssetDatabaseRuntime.AssetInfo info)
        {
            var mesh = IosRenderBridge.ResolveMesh(info.Guid, 4300000);
            if (mesh == null) return null;
            mesh.IsPersistentAsset = true;
            var file = new LoadedFile { MainObject = mesh };
            file.Objects[4300000] = mesh;
            return file;
        }

        static string ResolveUnboundFile(string relPath)
        {
            string clean = (relPath ?? "").TrimStart('/');
            string underUnbound = Path.Combine(s_DataDir, "unbound", clean);
            if (File.Exists(underUnbound)) return underUnbound;
            return Path.Combine(s_DataDir, clean);
        }
    }
}

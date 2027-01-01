using System;
using System.Collections.Generic;
using System.Text.Json;
using UnityEngine;

namespace Unbound.Runtime
{
    internal static partial class AssetDatabaseRuntime
    {
        internal sealed class AssetInfo
        {
            public string Guid { get; set; }
            public string Path { get; set; }
            /// <summary>The file on disk.</summary>
            public string File { get; set; }
            public string Kind { get; set; }
            public long MainFileId { get; set; }
            public string MainName { get; set; }
            /// <summary>The script GUID of the asset's ScriptedImporter, for kind "scripted".</summary>
            public string Importer { get; set; }
            /// <summary>The file id of that script (11500000 for a project's script; the Editor's
            /// own importers have theirs).</summary>
            public long ImporterFileId { get; set; }
            /// <summary>For a plug-in: whether it is a managed assembly.</summary>
            public bool Managed { get; set; }
            /// <summary>The asset's kind without its ScriptedImporter (for kind "scripted").</summary>
            public string ListedKind { get; set; }
            /// <summary>Whether the .meta sets an importer override (<c>importerOverride:</c>).</summary>
            public bool ImporterOverride { get; set; }

            internal AssetInfo WithKind(string kind) => new AssetInfo
            {
                Guid = Guid,
                Path = Path,
                File = File,
                Kind = kind,
                MainFileId = MainFileId,
                MainName = MainName,
                Importer = Importer,
                ImporterFileId = ImporterFileId,
                Managed = Managed,
                ListedKind = ListedKind,
                ImporterOverride = ImporterOverride,
            };
        }

        internal static long InfoCacheGeneration => System.Threading.Volatile.Read(ref s_InfoCacheGeneration);

        // The metadata cache generation only tracks full clears. Single-source reimports
        // can also invalidate an async load's path or one of its transitive dependencies.
        internal static long ResourceRevision { get; private set; }

        static void SyncInfoCacheOverride()
        {
            var current = Native.CallOverride;
            if (!ReferenceEquals(s_InfoCacheOverride, current))
            {
                ClearInfoCache();
                s_InfoCacheOverride = current;
            }
        }

        internal static void ClearInfoCache()
        {
            ResourceRevision++;
            s_InfoByGuid.Clear();
            s_InfoByPath.Clear();
            s_MissingInfoByGuid.Clear();
            s_MissingInfoByPath.Clear();
            s_AliasGuidsByCanonical.Clear();
            s_AliasPathsByCanonical.Clear();
            s_LazyListGuids.Clear();
            s_HasCompleteGuidSet = false;
            System.Threading.Interlocked.Increment(ref s_InfoCacheGeneration);
        }

        internal static void InvalidateMissingInfo()
        {
            ResourceRevision++;
            s_MissingInfoByGuid.Clear();
            s_MissingInfoByPath.Clear();
            s_HasCompleteGuidSet = false;
        }

        static string CanonicalizeGuid(string guid) =>
            !string.IsNullOrEmpty(guid)
            && s_InfoByGuid.TryGetValue(guid, out var info)
            && info != null
            && !string.IsNullOrEmpty(info.Guid)
                ? info.Guid
                : guid;

        static void TrackAliasGuid(string canonicalGuid, string aliasGuid)
        {
            if (string.IsNullOrEmpty(canonicalGuid) || string.IsNullOrEmpty(aliasGuid)
                || string.Equals(canonicalGuid, aliasGuid, StringComparison.OrdinalIgnoreCase))
                return;
            if (!s_AliasGuidsByCanonical.TryGetValue(canonicalGuid, out var list))
                s_AliasGuidsByCanonical[canonicalGuid] = list = new List<string>(1);
            for (int i = 0; i < list.Count; i++)
                if (string.Equals(list[i], aliasGuid, StringComparison.OrdinalIgnoreCase)) return;
            list.Add(aliasGuid);
        }

        static void TrackAliasPath(string canonicalGuid, string aliasPath, string canonicalPath)
        {
            if (string.IsNullOrEmpty(canonicalGuid) || string.IsNullOrEmpty(aliasPath)
                || string.Equals(canonicalPath, aliasPath, StringComparison.OrdinalIgnoreCase))
                return;
            if (!s_AliasPathsByCanonical.TryGetValue(canonicalGuid, out var list))
                s_AliasPathsByCanonical[canonicalGuid] = list = new List<string>(1);
            for (int i = 0; i < list.Count; i++)
                if (string.Equals(list[i], aliasPath, StringComparison.OrdinalIgnoreCase)) return;
            list.Add(aliasPath);
        }

        static void InvalidateCanonicalAliases(string canonicalGuid)
        {
            if (string.IsNullOrEmpty(canonicalGuid)) return;
            if (s_AliasGuidsByCanonical.Remove(canonicalGuid, out var aliasGuids))
            {
                for (int i = 0; i < aliasGuids.Count; i++)
                {
                    var ag = aliasGuids[i];
                    s_InfoByGuid.Remove(ag);
                    s_MissingInfoByGuid.Remove(ag);
                    if (s_HasCompleteGuidSet) s_LazyListGuids.Add(ag);
                }
            }
            if (s_AliasPathsByCanonical.Remove(canonicalGuid, out var aliasPaths))
            {
                for (int i = 0; i < aliasPaths.Count; i++)
                {
                    var ap = aliasPaths[i];
                    s_InfoByPath.Remove(ap);
                    s_MissingInfoByPath.Remove(ap);
                }
            }
        }

        internal static void InvalidateInfo(string guid, string path = null)
        {
            ResourceRevision++;
            string canonicalFromGuid = null;
            if (!string.IsNullOrEmpty(guid))
            {
                if (s_InfoByGuid.Remove(guid, out var removed))
                {
                    if (!string.IsNullOrEmpty(removed?.Path))
                        s_InfoByPath.Remove(removed.Path);
                    if (!string.IsNullOrEmpty(removed?.Guid))
                    {
                        canonicalFromGuid = removed.Guid;
                        if (!string.Equals(removed.Guid, guid, StringComparison.OrdinalIgnoreCase))
                        {
                            s_InfoByGuid.Remove(removed.Guid);
                            s_MissingInfoByGuid.Remove(removed.Guid);
                            if (s_HasCompleteGuidSet) s_LazyListGuids.Add(removed.Guid);
                        }
                    }
                }
                s_MissingInfoByGuid.Remove(guid);
                if (s_HasCompleteGuidSet) s_LazyListGuids.Add(guid);
                InvalidateCanonicalAliases(canonicalFromGuid ?? guid);
            }
            if (!string.IsNullOrEmpty(path))
            {
                if (s_InfoByPath.Remove(path, out var removed) && !string.IsNullOrEmpty(removed?.Guid))
                {
                    s_InfoByGuid.Remove(removed.Guid);
                    s_MissingInfoByGuid.Remove(removed.Guid);
                    if (!string.IsNullOrEmpty(removed.Path))
                        s_InfoByPath.Remove(removed.Path);
                    if (s_HasCompleteGuidSet) s_LazyListGuids.Add(removed.Guid);
                    InvalidateCanonicalAliases(removed.Guid);
                }
                s_MissingInfoByPath.Remove(path);
            }
        }

        /// <summary>Bulk-populates the <see cref="AssetInfo"/> cache from a full native
        /// <c>asset-list</c> snapshot so subsequent <see cref="Info"/>/<see cref="TryInfo"/>
        /// lookups across thousands of project assets avoid individual FFI round-trips.</summary>
        internal static void SeedFromAssetList(
            int capacity,
            Action<Action<string, AssetInfo, bool>> emit)
        {
            ResourceRevision++;
            SyncInfoCacheOverride();
            s_InfoByGuid.Clear();
            s_InfoByPath.Clear();
            s_MissingInfoByGuid.Clear();
            s_MissingInfoByPath.Clear();
            s_AliasGuidsByCanonical.Clear();
            s_AliasPathsByCanonical.Clear();
            s_LazyListGuids.Clear();
            s_InfoByGuid.EnsureCapacity(capacity);
            s_InfoByPath.EnsureCapacity(capacity);
            emit((guid, info, complete) =>
            {
                if (string.IsNullOrEmpty(guid)) return;
                if (complete && info != null)
                {
                    s_InfoByGuid[guid] = info;
                    if (!string.IsNullOrEmpty(info.Guid))
                        TrackAliasGuid(info.Guid, guid);
                    if (!string.IsNullOrEmpty(info.Path))
                        s_InfoByPath[info.Path] = info;
                }
                else
                {
                    s_LazyListGuids.Add(guid);
                }
            });
            s_HasCompleteGuidSet = true;
        }

        internal static void SeedAliasPathInfo(string aliasPath, AssetInfo info)
        {
            if (string.IsNullOrEmpty(aliasPath) || info == null) return;
            if (s_InfoByPath.TryAdd(aliasPath, info) && !string.IsNullOrEmpty(info.Guid))
                TrackAliasPath(info.Guid, aliasPath, info.Path);
        }

        static void CachePositiveInfo(string queryGuid, string queryPath, AssetInfo info)
        {
            if (info == null) return;
            if (!string.IsNullOrEmpty(queryGuid))
            {
                s_InfoByGuid[queryGuid] = info;
                s_MissingInfoByGuid.Remove(queryGuid);
                TrackAliasGuid(info.Guid, queryGuid);
            }
            if (!string.IsNullOrEmpty(info.Guid))
            {
                s_InfoByGuid[info.Guid] = info;
                s_MissingInfoByGuid.Remove(info.Guid);
            }
            if (!string.IsNullOrEmpty(queryPath))
            {
                s_InfoByPath[queryPath] = info;
                s_MissingInfoByPath.Remove(queryPath);
                TrackAliasPath(info.Guid, queryPath, info.Path);
            }
            if (!string.IsNullOrEmpty(info.Path))
            {
                s_InfoByPath[info.Path] = info;
                s_MissingInfoByPath.Remove(info.Path);
            }
        }

        // Pure metadata query. Only TryInfoCore on the main thread updates the caches.
        internal static AssetInfo ReadNativeInfo(string key)
        {
            var req = IsPlainHexGuid(key)
                ? "{\"guid\":\"" + key + "\"}"
                : "{\"guid\":\"" + JsonEncodedText.Encode(key) + "\"}";
            return ParseAssetInfo(Native.Call("asset-info", req));
        }

        static bool TryInfoCore(string guid, out AssetInfo info, out string error)
        {
            if (InfoOverride != null)
            {
                info = InfoOverride(guid);
                error = null;
                return info != null;
            }
            SyncInfoCacheOverride();
            var key = guid ?? "";
            if (s_InfoByGuid.TryGetValue(key, out info))
            {
                error = null;
                return true;
            }
            if (s_MissingInfoByGuid.TryGetValue(key, out error))
            {
                info = null;
                return false;
            }
            if (s_HasCompleteGuidSet && key.Length == 32 && !s_LazyListGuids.Contains(key))
            {
                info = null;
                error = $"native `asset-info` failed: no asset {key}";
                return false;
            }
            bool connected = Native.IsReady || Native.CallOverride != null;
            try
            {
                info = ReadNativeInfo(key);
                if (info != null)
                {
                    CachePositiveInfo(key, null, info);
                    error = null;
                    return true;
                }
                error = null;
                return false;
            }
            catch (InvalidOperationException ex)
            {
                if (connected)
                {
                    if (s_MissingInfoByGuid.Count >= MaxNegativeInfoEntries) s_MissingInfoByGuid.Clear();
                    s_MissingInfoByGuid[key] = ex.Message;
                }
                info = null;
                error = ex.Message;
                return false;
            }
        }

        static bool IsMissingAssetInfoError(string error) =>
            error.StartsWith("native `asset-info` failed: no asset ", StringComparison.Ordinal)
            || string.Equals(error, "native `asset-info` failed: no asset", StringComparison.Ordinal);

        static bool TryInfoByPathCore(string path, out AssetInfo info, out string error)
        {
            SyncInfoCacheOverride();
            var key = path ?? "";
            if (s_InfoByPath.TryGetValue(key, out info))
            {
                error = null;
                return true;
            }
            if (s_MissingInfoByPath.TryGetValue(key, out error))
            {
                info = null;
                return false;
            }
            var req = "{\"path\":\"" + JsonEncodedText.Encode(key) + "\"}";
            bool connected = Native.IsReady || Native.CallOverride != null;
            try
            {
                info = ParseAssetInfo(Native.Call("asset-info", req));
                if (info != null)
                {
                    CachePositiveInfo(null, key, info);
                    error = null;
                    return true;
                }
                error = null;
                return false;
            }
            catch (InvalidOperationException ex)
            {
                if (connected)
                {
                    if (s_MissingInfoByPath.Count >= MaxNegativeInfoEntries) s_MissingInfoByPath.Clear();
                    s_MissingInfoByPath[key] = ex.Message;
                }
                info = null;
                error = ex.Message;
                return false;
            }
        }

        internal static bool TryInfo(string guid, out AssetInfo info) => TryInfoCore(guid, out info, out _);

        internal static bool TryInfoByPath(string path, out AssetInfo info) => TryInfoByPathCore(path, out info, out _);

        internal static AssetInfo Info(string guid)
        {
            if (InfoOverride != null) return InfoOverride(guid);
            if (!TryInfoCore(guid, out var info, out var error) && error != null)
                throw new InvalidOperationException(error);
            return info;
        }

        internal static AssetInfo InfoByPath(string path)
        {
            if (!TryInfoByPathCore(path, out var info, out var error) && error != null)
                throw new InvalidOperationException(error);
            return info;
        }

        static bool IsPlainHexGuid(string s)
        {
            if (s == null || s.Length != 32) return false;
            for (int i = 0; i < 32; i++)
            {
                char c = s[i];
                if (!((uint)(c - '0') <= 9 || (uint)((c | 0x20) - 'a') <= 5)) return false;
            }
            return true;
        }

        static string InternKind(string kind) => kind switch
        {
            null => null,
            "yaml" => "yaml",
            "prefab" => "prefab",
            "model" => "model",
            "texture" => "texture",
            "text" => "text",
            "shader" => "shader",
            "script" => "script",
            "folder" => "folder",
            "scene" => "scene",
            "unknown" => "unknown",
            "plugin" => "plugin",
            "audio" => "audio",
            "font" => "font",
            "video" => "video",
            "uxml" => "uxml",
            "uss" => "uss",
            "tss" => "tss",
            "compute" => "compute",
            "raytrace" => "raytrace",
            "scripted" => "scripted",
            "sico" => "sico",
            "vfx" => "vfx",
            _ => kind,
        };

        static AssetInfo ParseAssetInfo(string text)
        {
            if (string.IsNullOrEmpty(text)) return null;
            using var doc = JsonDocument.Parse(text);
            var root = doc.RootElement;
            if (root.ValueKind != JsonValueKind.Object) return null;
            return new AssetInfo
            {
                Guid = root.TryGetProperty("guid", out var g) && g.ValueKind == JsonValueKind.String ? g.GetString() : null,
                Path = root.TryGetProperty("path", out var p) && p.ValueKind == JsonValueKind.String ? p.GetString() : null,
                File = root.TryGetProperty("file", out var f) && f.ValueKind == JsonValueKind.String ? f.GetString() : null,
                Kind = root.TryGetProperty("kind", out var k) && k.ValueKind == JsonValueKind.String ? InternKind(k.GetString()) : null,
                MainFileId = root.TryGetProperty("mainFileId", out var m) && m.TryGetInt64(out var mv) ? mv : 0,
                MainName = root.TryGetProperty("mainName", out var mn) && mn.ValueKind == JsonValueKind.String ? mn.GetString() : null,
                Importer = root.TryGetProperty("importer", out var imp) && imp.ValueKind == JsonValueKind.String ? imp.GetString() : null,
                ImporterFileId = root.TryGetProperty("importerFileId", out var ifid) && ifid.TryGetInt64(out var ifv) ? ifv : 0,
                Managed = root.TryGetProperty("managed", out var mg) && mg.ValueKind == JsonValueKind.True,
                ListedKind = root.TryGetProperty("listedKind", out var lk) && lk.ValueKind == JsonValueKind.String ? InternKind(lk.GetString()) : null,
                ImporterOverride = root.TryGetProperty("importerOverride", out var io) && io.ValueKind == JsonValueKind.True,
            };
        }

        internal static string DescribeGuid(string guid)
        {
            if (guid == null || !Native.IsReady) return "";
            return TryInfo(guid, out var info) ? ", script " + info?.Path : "";
        }
    }
}

using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using UnityEditor;
using Unbound.Runtime.Vfx;
using VisualEffectResource = UnityEditor.VFX.VisualEffectResource;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.VFX;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    /// <summary>
    /// Persistent content-addressed cache for compiled <see cref="VisualEffectAsset"/> graphs under
    /// <see cref="ProjectInfo.UnboundDirectory"/> (<c>Library/Unbound/VfxCompiledCache/</c>).
    /// Stores the compiled <see cref="VisualEffectCompiledData"/>, <see cref="VisualEffectSettings"/>,
    /// shader source indices, and generated <see cref="Shader"/>/<see cref="ComputeShader"/>/<see cref="Material"/>
    /// sub-assets, keyed by strict content hashes of the <c>.vfx</c> source, <c>.meta</c>,
    /// <c>ProjectSettings/VFXManager.asset</c>, active render pipeline, build target, graphics
    /// device, color space, scripting defines, loaded game assembly hashes, and every observed asset
    /// dependency (including transitive scripted dependencies such as <c>.shadergraph</c>).
    /// </summary>
    internal static class VisualEffectCompiledCache
    {
        internal const int FormatVersion = 3;
        const uint FileMagic = 0x43584656; // "VFXC"
        const string CacheFolderName = "VfxCompiledCache";

        static readonly bool s_DisabledByEnv = Environment.GetEnvironmentVariable("UNBOUND_DISABLE_VFX_CACHE") == "1";
        internal static bool Enabled = !s_DisabledByEnv;

        internal static int Hits;
        internal static int Misses;
        internal static int Saves;
        internal static int Skips;
        internal static int CorruptRecoveries;

        static readonly HashSet<string> s_ForcedReimportGuids = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        internal static Action<string> DeleteFileForTests;

        internal static void ResetStats()
        {
            Hits = 0;
            Misses = 0;
            Saves = 0;
            Skips = 0;
            CorruptRecoveries = 0;
            DeleteFileForTests = null;
            s_ForcedReimportGuids.Clear();
        }

        internal static string CacheFilePath(string guid)
        {
            if (string.IsNullOrEmpty(guid)) return null;
            if (string.IsNullOrEmpty(ProjectInfo.ProjectPath) && string.IsNullOrEmpty(ProjectInfo.UnboundDirectoryPath))
                return null;
            var clean = guid.ToLowerInvariant();
            var prefix = clean.Length >= 2 ? clean.Substring(0, 2) : "00";
            return ProjectInfo.UnboundPath(CacheFolderName, "v" + FormatVersion, prefix,
                $"{clean}_{(int)EditorUserBuildSettingsInfo.ActiveBuildTarget}.bin");
        }

        internal static bool Invalidate(string guid)
        {
            if (string.IsNullOrEmpty(guid)) return true;
            var path = CacheFilePath(guid);
            if (string.IsNullOrEmpty(path))
            {
                s_ForcedReimportGuids.Remove(guid);
                return true;
            }
            try
            {
                if (File.Exists(path))
                {
                    if (DeleteFileForTests != null) DeleteFileForTests(path);
                    else File.Delete(path);
                }
            }
            catch (Exception) { }
            if (!File.Exists(path))
            {
                s_ForcedReimportGuids.Remove(guid);
                return true;
            }
            s_ForcedReimportGuids.Add(guid);
            return false;
        }

        internal static void InvalidateForReimport(string guid) => Invalidate(guid);

        internal static string ComputeCompositeKey(
            AssetDatabaseRuntime.AssetInfo info,
            Dictionary<string, string> hashMemo,
            int payloadVersion = ScriptedArtifactObjectCodec.PayloadVersion)
        {
            var sb = new StringBuilder(512);
            sb.Append("v=").Append(FormatVersion)
              .Append("|rt=").Append(VisualEffectAsset.RuntimeDataVersion)
              .Append("|codec=").Append(payloadVersion).Append('\n');
            if (!ScriptedImporterArtifactCache.AppendEnvironmentKey(sb, hashMemo)) return null;
            if (!string.IsNullOrEmpty(ProjectInfo.ProjectPath))
            {
                var vfxMgr = Path.Combine(ProjectInfo.ProjectPath, "ProjectSettings", "VFXManager.asset");
                var vfxMgrHash = ScriptedImporterArtifactCache.HashFile(vfxMgr, hashMemo);
                if (ScriptedImporterArtifactCache.IsUnreadable(vfxMgrHash)) return null;
                sb.Append("vfxmgr=").Append(vfxMgrHash).Append('\n');
            }
            sb.Append("asset=").Append(info.Guid).Append('|').Append(info.Path).Append('\n');
            var srcHash = ScriptedImporterArtifactCache.HashFile(info.File, hashMemo);
            var metaHash = ScriptedImporterArtifactCache.HashFile(string.IsNullOrEmpty(info.File) ? null : info.File + ".meta", hashMemo);
            if (ScriptedImporterArtifactCache.IsUnreadable(srcHash) || ScriptedImporterArtifactCache.IsUnreadable(metaHash)) return null;
            sb.Append("src=").Append(srcHash).Append('\n');
            sb.Append("meta=").Append(metaHash).Append('\n');
            return Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(sb.ToString()))).ToLowerInvariant();
        }

        internal static bool TryLoad(AssetDatabaseRuntime.AssetInfo info, out LoadedFile file)
        {
            file = null;
            if (!Enabled || info == null
                || string.IsNullOrEmpty(info.Guid) || string.IsNullOrEmpty(info.File))
                return false;
            if (!info.Path.EndsWith(VisualEffectResource.Extension, StringComparison.OrdinalIgnoreCase))
                return false;
            if (VisualEffectResource.onCompileResource == null)
                return false;
            if (s_ForcedReimportGuids.Contains(info.Guid))
            {
                Misses++;
                return false;
            }

            var cachePath = CacheFilePath(info.Guid);
            if (string.IsNullOrEmpty(cachePath) || !File.Exists(cachePath))
            {
                Misses++;
                return false;
            }

            long perfStart = Trace.PerfOn ? System.Diagnostics.Stopwatch.GetTimestamp() : 0;
            var hashMemo = new Dictionary<string, string>(StringComparer.Ordinal);
            var validatedStamps = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            bool corrupt = false;
            LoadedFile importedFile = null;
            VisualEffectAsset main = null;
            try
            {
                using var fs = new FileStream(cachePath, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete, 65536);
                using var br = new BinaryReader(fs, Encoding.UTF8);
                if (fs.Length < 16 || br.ReadUInt32() != FileMagic || br.ReadInt32() != FormatVersion)
                {
                    corrupt = true;
                    goto Fail;
                }
                string storedKey = br.ReadString();
                string expectedKey = ComputeCompositeKey(info, hashMemo);
                if (string.IsNullOrEmpty(expectedKey) || !string.Equals(storedKey, expectedKey, StringComparison.Ordinal))
                    goto Fail;

                // Validate observed dependencies.
                int depCount = ScriptedArtifactObjectCodec.ReadCheckedCount(br, 7, 50000);
                var visited = new HashSet<string>(StringComparer.OrdinalIgnoreCase) { info.Guid };
                for (int i = 0; i < depCount; i++)
                {
                    string depGuid = br.ReadString();
                    string depPath = br.ReadString();
                    bool expectedExists = br.ReadBoolean();
                    string expectedHash = br.ReadString();
                    string expectedMetaHash = br.ReadString();
                    bool isScripted = br.ReadBoolean();
                    string depStamp = br.ReadString();

                    if (!ScriptedImporterArtifactCache.ValidateArtifactDep(
                            depGuid, depPath, expectedExists, expectedHash, expectedMetaHash,
                            isScripted, depStamp, hashMemo, validatedStamps, visited))
                        goto Fail;
                }

                // Read imported sub-objects blob (Shaders, ComputeShaders, Materials, and any externalProcessor ScriptableObjects).
                int importedBlobLen = br.ReadInt32();
                if (importedBlobLen < 0 || importedBlobLen > fs.Length - fs.Position) { corrupt = true; goto Fail; }
                var importedBlob = br.ReadBytes(importedBlobLen);
                if (!ScriptedArtifactObjectCodec.TryDeserialize(importedBlob, info.Path, info.Guid, out importedFile, out var err))
                {
                    corrupt = true;
                    if (Trace.PerfOn && Native.IsReady)
                        Native.Log(3, $"[trace] vfx-cache: deserialize imported objects failed for {info.Path}: {err}");
                    goto Fail;
                }

                int importedIdCount = ScriptedArtifactObjectCodec.ReadCheckedCount(br, 8, 50000);
                var importedObjects = new List<Object>(importedIdCount);
                for (int i = 0; i < importedIdCount; i++)
                {
                    long fid = br.ReadInt64();
                    if (!importedFile.Objects.TryGetValue(fid, out var obj) || obj == null)
                    {
                        corrupt = true;
                        goto Fail;
                    }
                    importedObjects.Add(obj);
                }

                var settings = VisualEffectBinaryCodec.ReadSettings(br);
                var data = VisualEffectBinaryCodec.ReadCompiledData(br, importedFile.Objects, out var shaderSourceIndices, out bool dataOk);
                if (!dataOk)
                {
                    corrupt = true;
                    goto Fail;
                }

                // Build final LoadedFile containing VisualEffectAsset + its imported sub-assets (Shaders/ComputeShaders/Materials).
                using (ObjectRegistry.AsAssets())
                {
                    main = VisualEffectAsset.Create();
                    main.m_Name = Path.GetFileNameWithoutExtension(info.Path);
                    main.IsPersistentAsset = true;
                }
                data.Seal();
                main.m_Settings = settings;
                main.m_Data = data;
                main.m_ShaderSourceIndices = shaderSourceIndices;
                main.m_Imported = importedObjects.ToArray();

                var result = new LoadedFile { Guid = info.Guid, Path = info.Path, MainObject = main };
                result.Objects[VisualEffectImports.AssetFileId] = main;
                var importedSet = new HashSet<Object>(importedObjects, ReferenceEqualityComparer.Instance);
                foreach (var kv in importedFile.Objects)
                {
                    if (kv.Value != null && importedSet.Contains(kv.Value))
                    {
                        result.Objects[kv.Key] = kv.Value;
                        EditorUtility.ClearDirty(kv.Value);
                    }
                }

                Hits++;
                if (perfStart != 0) Trace.Perf("vfx-cache hit", perfStart);
                file = result;
                return true;
            }
            catch (Exception e) when (e is EndOfStreamException || e is InvalidDataException || e is FormatException
                || e is ArgumentOutOfRangeException || e is OverflowException)
            {
                corrupt = true;
            }
            catch (Exception e) when (e is IOException || e is UnauthorizedAccessException)
            {
                // Non-corrupt I/O error: fall through to miss.
            }

        Fail:
            if (main != null)
            {
                try { Object.DestroyImmediate(main, true); }
                catch (Exception) { }
            }
            if (importedFile != null)
                DestroyObjects(importedFile.Objects.Values);
            if (corrupt)
            {
                CorruptRecoveries++;
                try { if (File.Exists(cachePath)) File.Delete(cachePath); }
                catch (Exception) { }
            }
            Misses++;
            if (perfStart != 0) Trace.Perf("vfx-cache miss", perfStart);
            return false;
        }

        internal static void TrySave(
            AssetDatabaseRuntime.AssetInfo info,
            VisualEffectResource resource,
            VisualEffectAsset asset,
            LoadedFile file,
            ScriptedImporterArtifactCache.DependencyRecorder recorded)
        {
            if (!Enabled || info == null || resource == null || asset == null || file == null || recorded == null)
                return;
            if (!info.Path.EndsWith(VisualEffectResource.Extension, StringComparison.OrdinalIgnoreCase))
                return;
            if (VisualEffectResource.onCompileResource == null)
                return;
            // Do not cache unsaved in-memory edits (and leave on-disk cache untouched for unsaved edits).
            if (EditorUtility.IsDirty(resource))
            {
                Skips++;
                return;
            }
            if (resource.m_Contents != null)
            {
                foreach (var c in resource.m_Contents)
                    if (c != null && EditorUtility.IsDirty(c)) { Skips++; return; }
            }

            var cachePath = CacheFilePath(info.Guid);
            if (string.IsNullOrEmpty(cachePath)) return;

            var data = asset.m_Data;
            if (data == null || data.CompiledVersion == 0)
            {
                Invalidate(info.Guid);
                Skips++;
                return;
            }

            // Collect all objects to serialize via ScriptedArtifactObjectCodec:
            // asset.m_Imported (Shaders, ComputeShaders, Materials) plus any externalProcessor ScriptableObjects.
            var subFile = new LoadedFile { Guid = info.Guid, Path = info.Path };
            var objToId = new Dictionary<Object, long>(ReferenceEqualityComparer.Instance);
            foreach (var kv in file.Objects)
                if (kv.Value != null) objToId[kv.Value] = kv.Key;

            var importedIds = new List<long>(asset.m_Imported?.Length ?? 0);
            var usedIds = new HashSet<long>();
            if (asset.m_Imported != null)
            {
                foreach (var o in asset.m_Imported)
                {
                    if (o == null || !objToId.TryGetValue(o, out long fid))
                    {
                        Invalidate(info.Guid);
                        Skips++;
                        return;
                    }
                    subFile.Objects[fid] = o;
                    importedIds.Add(fid);
                    usedIds.Add(fid);
                }
            }

            // Include any non-imported externalProcessor objects (e.g. VFXSpawnerCallbacks) under synthetic IDs.
            long nextExtProcId = -500000L;
            var procToId = new Dictionary<Object, long>(ReferenceEqualityComparer.Instance);
            foreach (var kv in subFile.Objects) procToId[kv.Value] = kv.Key;
            if (data.Processors != null)
            {
                for (int s = 0; s < data.Processors.Length; s++)
                {
                    var row = data.Processors[s];
                    if (row == null) continue;
                    for (int t = 0; t < row.Length; t++)
                    {
                        var proc = row[t];
                        if (proc == null || procToId.ContainsKey(proc)) continue;
                        if (proc is ScriptableObject)
                        {
                            while (usedIds.Contains(nextExtProcId)) nextExtProcId--;
                            long sid = nextExtProcId--;
                            usedIds.Add(sid);
                            subFile.Objects[sid] = proc;
                            procToId[proc] = sid;
                        }
                        else
                        {
                            Invalidate(info.Guid);
                            Skips++;
                            return;
                        }
                    }
                }
            }

            if (!ScriptedArtifactObjectCodec.TrySerialize(subFile, info.Path, info.Guid, out var importedBlob, out var codecExternalGuids, out var skipReason))
            {
                Invalidate(info.Guid);
                Skips++;
                if (Trace.PerfOn && Native.IsReady)
                    Native.Log(3, $"[trace] vfx-cache: skip '{info.Path}': {skipReason}");
                return;
            }

            var valueExternalGuids = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

            // Pre-serialize compiled data into memory first so any unsupported value container skips cleanly.
            byte[] compiledBytes;
            using (var cms = new MemoryStream(4096))
            using (var cw = new BinaryWriter(cms, Encoding.UTF8, leaveOpen: true))
            {
                VisualEffectBinaryCodec.WriteSettings(cw, asset.m_Settings);
                if (!VisualEffectBinaryCodec.TryWriteCompiledData(cw, data, asset.m_ShaderSourceIndices, procToId, info.Guid, valueExternalGuids, out var dataSkip))
                {
                    Invalidate(info.Guid);
                    Skips++;
                    if (Trace.PerfOn && Native.IsReady)
                        Native.Log(3, $"[trace] vfx-cache: skip data '{info.Path}': {dataSkip}");
                    return;
                }
                cw.Flush();
                compiledBytes = cms.ToArray();
            }

            // Build dependency list from all observed assets, codec external refs, and value external refs,
            // expanding any already-loaded VFX subgraphs (.vfxoperator / .vfxblock) transitively.
            var hashMemo = new Dictionary<string, string>(StringComparer.Ordinal);
            var validatedStamps = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            var seedGuids = new HashSet<string>(recorded.ArtifactGuids, StringComparer.OrdinalIgnoreCase);
            if (codecExternalGuids != null)
                foreach (var g in codecExternalGuids) seedGuids.Add(g);
            foreach (var g in valueExternalGuids) seedGuids.Add(g);
            var expanded = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            VisualEffectImports.CollectTransitiveSubgraphDeps(seedGuids, expanded);
            var depGuids = new List<string>(expanded);
            depGuids.Sort(StringComparer.OrdinalIgnoreCase);
            var deps = new List<(string Guid, string Path, bool Exists, string FileHash, string MetaHash, bool IsScripted, string DepStamp)>();
            foreach (var depGuid in depGuids)
            {
                if (string.Equals(depGuid, info.Guid, StringComparison.OrdinalIgnoreCase)) continue;
                var phys = ScriptedImporterArtifactCache.ResolvePhysicalFileByGuid(depGuid, out var depPath);
                bool exists = !string.IsNullOrEmpty(phys) && File.Exists(phys);
                string fh = exists ? ScriptedImporterArtifactCache.HashFile(phys, hashMemo) : "";
                string mh = exists ? ScriptedImporterArtifactCache.HashFile(phys + ".meta", hashMemo) : "";
                if (ScriptedImporterArtifactCache.IsUnreadable(fh) || ScriptedImporterArtifactCache.IsUnreadable(mh))
                {
                    Invalidate(info.Guid);
                    Skips++;
                    return;
                }
                bool isScripted = false;
                string depStamp = "";
                if (exists && ScriptedImporterArtifactCache.TryGetScriptedDepStamp(depGuid, hashMemo, validatedStamps, out bool depIsScr, out var st))
                {
                    isScripted = depIsScr;
                    if (isScripted)
                    {
                        if (string.IsNullOrEmpty(st))
                        {
                            Invalidate(info.Guid);
                            Skips++;
                            return;
                        }
                        depStamp = st;
                    }
                }
                deps.Add((depGuid, depPath ?? "", exists, fh, mh, isScripted, depStamp));
            }

            var compositeKey = ComputeCompositeKey(info, hashMemo);
            if (string.IsNullOrEmpty(compositeKey))
            {
                Invalidate(info.Guid);
                Skips++;
                return;
            }
            string temp = null;
            try
            {
                Directory.CreateDirectory(Path.GetDirectoryName(cachePath));
                temp = cachePath + "." + Guid.NewGuid().ToString("N") + ".tmp";
                using (var fs = new FileStream(temp, FileMode.Create, FileAccess.Write, FileShare.None, 65536))
                using (var bw = new BinaryWriter(fs, Encoding.UTF8))
                {
                    bw.Write(FileMagic);
                    bw.Write(FormatVersion);
                    bw.Write(compositeKey);
                    bw.Write(deps.Count);
                    foreach (var d in deps)
                    {
                        bw.Write(d.Guid);
                        bw.Write(d.Path);
                        bw.Write(d.Exists);
                        bw.Write(d.FileHash);
                        bw.Write(d.MetaHash);
                        bw.Write(d.IsScripted);
                        bw.Write(d.DepStamp);
                    }
                    bw.Write(importedBlob.Length);
                    bw.Write(importedBlob);
                    bw.Write(importedIds.Count);
                    foreach (var fid in importedIds) bw.Write(fid);
                    bw.Write(compiledBytes);
                }
                File.Move(temp, cachePath, overwrite: true);
                temp = null;
                s_ForcedReimportGuids.Remove(info.Guid);
                Saves++;
            }
            catch (Exception e) when (e is IOException || e is UnauthorizedAccessException)
            {
                if (temp != null)
                {
                    try { if (File.Exists(temp)) File.Delete(temp); }
                    catch (Exception) { }
                }
                if (Trace.PerfOn && Native.IsReady)
                    Native.Log(3, $"[trace] vfx-cache: write failed '{info.Path}': {e.Message}");
            }
        }

        // ------------------------------------------------------------------ Serialization helpers

        static void DestroyObjects(IEnumerable<Object> objects)
        {
            foreach (var o in objects)
                if (o != null) try { Object.DestroyImmediate(o, true); } catch (Exception) { }
        }

    }
}

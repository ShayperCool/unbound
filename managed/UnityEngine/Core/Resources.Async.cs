using System;
using System.Collections.Generic;
using System.IO;
using Unbound.Runtime;

namespace UnityEngine
{
    public sealed partial class Resources
    {
        sealed class PendingResource : AssetPreparation
        {
            // Main-thread only. Cache exact, ordered native lookup results without holding
            // decoded documents, buffers or Unity objects. Reimports invalidate the index.
            const int MaxCachedPaths = 1024;
            static readonly Dictionary<string, List<Entry>> s_Lookups = new(StringComparer.Ordinal);
            static long s_LookupRevision;
            readonly string m_Path;
            readonly Type m_Type;
            bool m_Native, m_Cached;
            List<Entry> m_Entries;
            ulong m_Prefetch;
            long m_Revision;

            internal PendingResource(string path, Type type) => (m_Path, m_Type) = (path, type);

            static bool Resident(string guid)
            {
                var file = AssetDatabaseRuntime.LoadedOrNull(guid);
                return file?.MainObject != null && !file.MainObject.IsAssetUnloaded
                    && file.DeferredPrefabRoot == null && !file.HasDeferredModelHierarchy
                    && file.UnloadedObjects is not { Count: > 0 } && file.DomainEvictedSubAssets is not { Count: > 0 }
                    && file.MainObject is not TextAsset { NeedsFileRead: true };
            }

            static bool AllResident(List<Entry> entries)
            {
                foreach (var entry in entries)
                    if (!Resident(entry.Guid)) return false;
                return true;
            }

            protected override bool NeedsWorker()
            {
                m_Revision = AssetDatabaseRuntime.ResourceRevision;
                m_Native = PackedFinder == null && Native.HasCall && Native.CallOverride == null
                    && AssetDatabaseRuntime.InfoOverride == null;
                if (m_Native)
                {
                    if (s_LookupRevision != m_Revision)
                    {
                        s_Lookups.Clear();
                        s_LookupRevision = m_Revision;
                    }
                    if (m_Path == null || !s_Lookups.TryGetValue(m_Path, out var entries)
                        || !AllResident(entries)) return true;
                    m_Cached = true;
                    m_Entries = entries;
                    return false;
                }
                m_Entries = Find(m_Path, false);
                bool prepare = false;
                foreach (var entry in m_Entries)
                {
                    if (Resident(entry.Guid)) continue;
                    if (AssetDatabaseRuntime.TryInfo(entry.Guid, out var info))
                    {
                        entry.Info = info;
                        prepare = true;
                    }
                }
                m_Revision = AssetDatabaseRuntime.ResourceRevision;
                return prepare;
            }

            protected override void Prepare()
            {
                m_Entries ??= FindNative((m_Path ?? "").Replace('\\', '/').Trim('/'), false);
                List<string> roots = null;
                foreach (var entry in m_Entries)
                {
                    if (Cancelled) return;
                    if (m_Native)
                    {
                        try { entry.Info = AssetDatabaseRuntime.ReadNativeInfo(entry.Guid); }
                        catch (InvalidOperationException) { continue; } // main loader reports missing files
                    }
                    var info = entry.Info;
                    if (info == null) continue;
                    switch (info.Kind)
                    {
                        case "text":
                        case "sico":
                            if (!string.IsNullOrEmpty(info.File))
                            {
                                try
                                {
                                    var bytes = File.ReadAllBytes(info.File);
                                    entry.Bytes = info.Kind == "sico" && ScriptedArtifactReader.TryUnwrapPayload(bytes,
                                        ScriptedArtifactReader.MaxDecompressedSiczBytes, out var raw, out _) ? raw : bytes;
                                }
                                catch (IOException) { }
                                catch (UnauthorizedAccessException) { }
                            }
                            break;
                        case "yaml":
                        case "prefab":
                        case "model": // packed .umesh, desktop models use native prefetch below
                            entry.Documents = Native.TryLoadDocumentsOffMain(entry.Guid);
                            goto case "texture";
                        case "texture":
                        case "audio":
                            if (Native.IsReady) (roots ??= new()).Add(entry.Guid);
                            break;
                    }
                }
                if (!Cancelled && roots != null) m_Prefetch = Native.PrefetchAssets(roots, wait: true);
            }

            protected override bool Integrate(AsyncOperationState state)
            {
                // A reimport can replace the source while the worker is in flight.
                if (m_Revision != AssetDatabaseRuntime.ResourceRevision || (m_Cached && !AllResident(m_Entries)))
                {
                    Release();
                    m_Cached = false;
                    m_Entries = null;
                    return false;
                }
                var entries = m_Entries;
                AssetDatabaseRuntime.EnterPrefetchScope();
                try
                {
                    var value = Resolve(entries, m_Type);
                    if (state.Generation?.Retired == true) return true;
                    ((ResourceRequestState)state).Asset = value;
                    if (m_Native && !m_Cached && m_Path != null && value != null
                        && m_Revision == AssetDatabaseRuntime.ResourceRevision)
                    {
                        if (s_Lookups.Count >= MaxCachedPaths) s_Lookups.Clear();
                        foreach (var entry in entries)
                        {
                            entry.Info = null;
                            entry.Documents = null;
                            entry.Bytes = null;
                        }
                        s_Lookups[m_Path] = entries;
                    }
                }
                finally { AssetDatabaseRuntime.ExitPrefetchScope(0); }
                return true;
            }

            protected override void Release()
            {
                if (m_Prefetch != 0) Native.ClearScenePrefetch(m_Prefetch);
                m_Prefetch = 0;
            }
        }
    }
}

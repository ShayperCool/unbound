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
            // A hint only: the worker still resolves the path against the current native index.
            // Never inspect the managed asset registry or invoke a packed finder on that thread.
            static readonly Dictionary<string, string> s_LoadedHints = new(StringComparer.OrdinalIgnoreCase);
            readonly string m_Path;
            readonly Type m_Type;
            string m_LoadedGuid;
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

            protected override bool NeedsWorker()
            {
                m_Revision = AssetDatabaseRuntime.ResourceRevision;
                if (PackedFinder == null && Native.HasCall && Native.CallOverride == null
                    && AssetDatabaseRuntime.InfoOverride == null)
                {
                    if (m_Path != null && s_LoadedHints.TryGetValue(m_Path, out var guid)
                        && Resident(guid)) m_LoadedGuid = guid;
                    return true;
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
                bool nativeLookup = m_Entries == null;
                m_Entries ??= FindNative((m_Path ?? "").Replace('\\', '/').Trim('/'), false);
                List<string> roots = null;
                foreach (var entry in m_Entries)
                {
                    if (Cancelled) return;
                    if (nativeLookup && entry.Guid != m_LoadedGuid)
                    {
                        try { entry.Info = AssetDatabaseRuntime.ReadNativeInfo(entry.Guid); }
                        catch (InvalidOperationException) { continue; } // main loader reports missing files
                    }
                    var info = entry.Info;
                    if (info == null) continue;
                    switch (info.Kind)
                    {
                        case "text":
                            if (!string.IsNullOrEmpty(info.File))
                            {
                                try { entry.Bytes = File.ReadAllBytes(info.File); }
                                catch (IOException) { }
                                catch (UnauthorizedAccessException) { }
                            }
                            break;
                        case "yaml":
                        case "prefab":
                            entry.Documents = Native.TryLoadDocumentsOffMain(entry.Guid);
                            goto case "texture";
                        case "texture":
                        case "model":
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
                if (m_Revision != AssetDatabaseRuntime.ResourceRevision)
                {
                    Release();
                    m_LoadedGuid = null;
                    m_Entries = null;
                    return false;
                }
                var entries = m_Entries;
                if (m_Path != null && entries.Count == 1)
                {
                    if (s_LoadedHints.Count >= 1024) s_LoadedHints.Clear();
                    s_LoadedHints[m_Path] = entries[0].Guid;
                }
                AssetDatabaseRuntime.EnterPrefetchScope();
                try
                {
                    var value = Resolve(entries, m_Type);
                    if (state.Generation?.Retired != true) ((ResourceRequestState)state).Asset = value;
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

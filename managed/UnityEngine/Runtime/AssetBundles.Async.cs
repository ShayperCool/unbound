using System;
using System.Collections.Generic;
using System.Threading;
using Unbound.Runtime;

namespace UnityEngine
{
    public partial class AssetBundle
    {
        enum RequestKind { Single, SubAssets, All }
        LinkedList<AssetBundleRequest> m_Requests;
        bool m_DrainingRequests;

        AssetBundleRequest AssetRequest(string name, Type type, RequestKind kind)
        {
            MainThreadCheck.Check("LoadAssetAsync");
            if (kind != RequestKind.All) CheckName(name);
            if (kind != RequestKind.SubAssets && type == null)
                throw new NullReferenceException("The input type cannot be null.");
            ThrowIfUnloaded();
            var request = new AssetBundleRequest();
            var node = (m_Requests ??= new()).AddLast(request);
            var preparation = new PendingAsset(this, name, type, kind, node);
            AsyncOperation.BindState(request, new AssetBundleRequestState
            {
                Preparation = preparation
            });
            AsyncOperations.CompleteAsAssetLoad(request);
            if (!SceneManagement.SceneManagerInternal.IsLoading)
                preparation.TryPreStart();
            return request;
        }

        void DrainRequests()
        {
            // The Editor completes pending requests with live objects before closing the
            // archive. Remove each node before invoking user code, which may unload again.
            m_DrainingRequests = true;
            try
            {
                while (m_Requests?.First is { } node)
                {
                    m_Requests.RemoveFirst();
                    node.Value.Complete();
                }
            }
            finally { m_DrainingRequests = false; }
        }

        internal static void ResetAudioPrepareSupportForTests() =>
            Volatile.Write(ref PendingAsset.s_AudioPrepareUnsupported, false);

        sealed class PendingAsset : AssetPreparation
        {
            internal static bool s_AudioPrepareUnsupported;
            // Bound retained documents and integration per pass. A local dependency
            // closure (including component ownership) must be built as one unit.
            const int RootsPerBatch = 64;
            readonly AssetBundle m_Owner;
            readonly string m_Name;
            readonly Type m_Type;
            readonly RequestKind m_Kind;
            readonly LinkedListNode<AssetBundleRequest> m_Node;
            List<long> m_Ids;
            HashSet<long> m_Seen;
            string m_Key, m_ReloadKey;
            List<YDocument> m_Documents, m_Reload;
            ulong m_NativeId;
            int m_UnloadEpoch;
            List<string> m_Audio;
            NameMatches m_Matches;
            int m_Next;

            internal PendingAsset(AssetBundle owner, string name, Type type, RequestKind kind,
                LinkedListNode<AssetBundleRequest> node) =>
                (m_Owner, m_Name, m_Type, m_Kind, m_Node) = (owner, name, type, kind, node);

            protected override object ConflictKey => m_Owner;

            protected override bool NeedsWorker()
            {
                if (m_Owner.m_AssetFile == null) return false;
                m_NativeId = m_Owner.m_NativeId;
                var guid = m_Owner.AssetGuid;
                m_UnloadEpoch = BundleFiles.UnloadEpoch(guid);
                if (m_Kind != RequestKind.All && m_Next == 0) m_Matches = m_Owner.Lookup(m_Name);
                int count = m_Kind == RequestKind.All ? m_Owner.m_Container.Count : m_Matches.Count;
                if (count == 0) return false;
                m_Ids?.Clear();
                m_Documents = m_Reload = null;
                if (m_Kind == RequestKind.Single
                    && BundleFiles.TryGetLoaded(guid, m_Matches[m_Next].Asset, out var existing)
                    && Typed(existing, m_Type) != null) return false;
                m_Ids ??= new();
                (m_Seen ??= new()).Clear();
                if (m_Kind == RequestKind.Single)
                    m_Owner.CollectSubset(m_Matches[m_Next], m_Ids, m_Seen);
                else
                {
                    int end = Math.Min(count, m_Next + RootsPerBatch);
                    while (m_Next < end)
                    {
                        if (m_Kind == RequestKind.SubAssets)
                            m_Owner.CollectSubset(m_Matches[m_Next++], m_Ids, m_Seen);
                        else
                        {
                            long id = m_Owner.m_Container[m_Next++].Asset;
                            if (id != 0 && m_Seen.Add(id)) m_Ids.Add(id);
                        }
                    }
                }
                (m_Key, m_ReloadKey) = BundleFiles.PrepareKeys(guid, m_Ids);
                return m_Key != null || m_ReloadKey != null;
            }

            protected override void Prepare()
            {
                // Only immutable native keys cross the thread boundary. A speculative
                // closure does not consume any IDs if a sync load wins or Play is stopped.
                try
                {
                    if (m_ReloadKey != null) m_Reload = Native.LoadDocuments(m_ReloadKey);
                    if (m_Key != null && !Cancelled) m_Documents = Native.LoadDocuments(m_Key);
                }
                catch (InvalidOperationException) { } // hosts without selective loading use LoadSubset's fallback
                if (Native.HasCall && Native.CallOverride == null)
                {
                    PrepareAudio(m_Reload);
                    PrepareAudio(m_Documents);
                }
            }

            void PrepareAudio(List<YDocument> documents)
            {
                if (documents == null || Volatile.Read(ref s_AudioPrepareUnsupported)) return;
                foreach (var doc in documents)
                {
                    if (Cancelled || Volatile.Read(ref s_AudioPrepareUnsupported)) return;
                    if (doc.ClassId != 83 || AudioClip.BundleStreamKey(doc.Body, m_NativeId) is not { } key) continue;
                    try
                    {
                        Native.Call("bundle-audio-prepare", key);
                        (m_Audio ??= new()).Add(key);
                    }
                    catch (InvalidOperationException)
                    {
                        Volatile.Write(ref s_AudioPrepareUnsupported, true);
                        return;
                    }
                }
            }

            protected override void Release()
            {
                if (m_Audio == null || m_Audio.Count == 0) return;
                if (Native.HasCall && Native.CallOverride == null
                    && !Volatile.Read(ref s_AudioPrepareUnsupported))
                {
                    foreach (var key in m_Audio)
                    {
                        try { Native.Call("bundle-audio-release", key); }
                        catch (InvalidOperationException)
                        {
                            Volatile.Write(ref s_AudioPrepareUnsupported, true);
                            break;
                        }
                    }
                }
                m_Audio.Clear();
            }

            protected override bool Integrate(AsyncOperationState state)
            {
                if (m_Owner.m_NativeId == 0) return true;
                if (m_Ids != null)
                {
                    bool stale = BundleFiles.UnloadEpoch(m_Owner.AssetGuid) != m_UnloadEpoch;
                    BundleFiles.LoadSubset(m_Owner.AssetGuid, m_Ids, stale ? null : m_Documents, stale ? null : m_Reload);
                }
                Release();
                if (Cancelled || state.Generation?.Retired == true) return true;
                if (m_Kind != RequestKind.Single && m_Owner.m_AssetFile != null
                    && m_Next < (m_Kind == RequestKind.All ? m_Owner.m_Container.Count : m_Matches.Count))
                    return false;
                Object[] values;
                if (m_Kind == RequestKind.Single)
                {
                    var value = m_Next < m_Matches.Count
                        ? m_Owner.MatchAsset(m_Matches[m_Next++], m_Type, m_Owner.AssetGuid, preload: false)
                        : null;
                    if (value == null && m_Next < m_Matches.Count) return false;
                    values = value == null ? Array.Empty<Object>() : new[] { value };
                }
                else values = m_Kind == RequestKind.All ? m_Owner.CollectAll(m_Type)
                    : m_Owner.CollectSubAssets(m_Matches, m_Type, preload: false);
                if (state.Generation?.Retired != true)
                {
                    var result = (AssetBundleRequestState)state;
                    result.AllAssets = values;
                    result.Asset = values.Length == 0 ? null : values[0];
                }
                return true;
            }

            protected override void Detach() => m_Node.List?.Remove(m_Node);
        }
    }
}

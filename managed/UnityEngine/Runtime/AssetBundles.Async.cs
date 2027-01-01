using System;
using System.Collections.Generic;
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
            AsyncOperation.BindState(request, new AssetBundleRequestState
            {
                Preparation = new PendingAsset(this, name, type, kind, node)
            });
            AsyncOperations.CompleteAsAssetLoad(request);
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

        sealed class PendingAsset : AssetPreparation
        {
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
            string m_Key;
            List<YDocument> m_Documents;
            int m_Next;

            internal PendingAsset(AssetBundle owner, string name, Type type, RequestKind kind,
                LinkedListNode<AssetBundleRequest> node) =>
                (m_Owner, m_Name, m_Type, m_Kind, m_Node) = (owner, name, type, kind, node);

            protected override bool NeedsWorker()
            {
                if (m_Owner.m_AssetFile == null) return false;
                var guid = m_Owner.AssetGuid;
                var matches = m_Kind == RequestKind.All ? default : m_Owner.Lookup(m_Name);
                int count = m_Kind == RequestKind.All ? m_Owner.m_Container.Count : matches.Count;
                if (count == 0) return false;
                if (m_Kind == RequestKind.Single
                    && BundleFiles.TryGetLoaded(guid, matches[0].Asset, out var existing)
                    && Typed(existing, m_Type) != null) return false;
                (m_Ids ??= new()).Clear();
                (m_Seen ??= new()).Clear();
                m_Documents = null;
                if (m_Kind == RequestKind.All)
                {
                    int end = Math.Min(count, m_Next + RootsPerBatch);
                    while (m_Next < end)
                    {
                        long id = m_Owner.m_Container[m_Next++].Asset;
                        if (id != 0 && m_Seen.Add(id)) m_Ids.Add(id);
                    }
                }
                else
                {
                    int end = m_Kind == RequestKind.Single ? 1 : matches.Count;
                    for (int i = 0; i < end; i++) m_Owner.CollectSubset(matches[i], m_Ids, m_Seen);
                }
                m_Key = BundleFiles.PrepareKey(guid, m_Ids);
                return m_Key != null;
            }

            protected override void Prepare()
            {
                // Only an immutable native key crosses the thread boundary. A speculative
                // closure does not consume any IDs if a sync load wins or Play is stopped.
                try { m_Documents = Native.LoadDocuments(m_Key); }
                catch (InvalidOperationException) { } // hosts without selective loading use LoadSubset's fallback
            }

            protected override bool Integrate(AsyncOperationState state)
            {
                if (m_Owner.m_NativeId == 0) return true;
                if (m_Ids != null) BundleFiles.LoadSubset(m_Owner.AssetGuid, m_Ids, m_Documents);
                if (Cancelled || state.Generation?.Retired == true) return true;
                if (m_Kind == RequestKind.All && m_Owner.m_AssetFile != null && m_Next < m_Owner.m_Container.Count)
                    return false;
                Object[] values;
                if (m_Kind == RequestKind.Single)
                {
                    var value = m_Owner.LoadAsset(m_Name, m_Type);
                    values = value == null ? Array.Empty<Object>() : new[] { value };
                }
                else values = m_Kind == RequestKind.All ? m_Owner.CollectAll(m_Type)
                    : m_Owner.LoadAssetWithSubAssets(m_Name, m_Type);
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

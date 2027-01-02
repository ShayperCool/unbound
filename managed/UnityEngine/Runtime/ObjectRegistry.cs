using System;
using System.Collections;
using System.Collections.Generic;
using System.Runtime.CompilerServices;
using System.Threading;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    /// <summary>
    /// Every live engine object by instance id. Loaded assets get positive IDs; the measured scene
    /// loader uses that same allocation for file objects. Newly created objects get negative IDs.
    /// ID allocation does not decide whether an object is a persistent asset.
    /// </summary>
    internal static class ObjectRegistry
    {
        // Dense slot arrays for the two monotonic even-ID sequences (assets: 2, 4, ...; runtime: -2, -4, ...)
        // with a lazy overflow dictionary for odd or sparse reassigned IDs. Implements IDictionary so
        // test fixtures that save/restore `s_Objects` via reflection keep working unchanged.
        static readonly SlotMap s_Objects = new SlotMap();
        static int s_NextRuntimeId = -2;
        static int s_NextAssetId = 2;
        static long s_GameObjectCreationOrder;
        [ThreadStatic] static bool t_RegisterAsAsset;

        sealed class SlotMap : IDictionary
        {
            const int MaxDenseSlot = 4_000_000;
            const int MaxSparseGap = 4096;
            const int PageShift = 10;
            const int PageSize = 1 << PageShift;
            const int PageMask = PageSize - 1;
            const int MaxDensePage = MaxDenseSlot >> PageShift;
            const int MaxPooledPages = 4;

            sealed class SlotPage
            {
                internal readonly WeakReference<Object>[] Slots = new WeakReference<Object>[PageSize];
                internal int LiveCount;
                // Signed space+page key: +(pageIdx + 1) for asset pages, -(pageIdx + 1) for runtime pages, 0 when pooled.
                internal int PageKey;
            }

            SlotPage[] m_AssetPages = Array.Empty<SlotPage>();
            SlotPage[] m_RuntimePages = Array.Empty<SlotPage>();
            int m_AssetMinPage = int.MaxValue;
            int m_AssetPageLimit;
            int m_AssetHighSlot;
            int m_RuntimeMinPage = int.MaxValue;
            int m_RuntimePageLimit;
            int m_RuntimeHighSlot;
            readonly SlotPage[] m_PagePool = new SlotPage[MaxPooledPages];
            int m_PagePoolCount;
            Dictionary<int, WeakReference<Object>> m_Overflow;
            int m_HasOverflow;

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal WeakReference<Object> FindFast(int id)
            {
                if (id > 0 && (id & 1) == 0)
                {
                    int slot = (id >> 1) - 1;
                    int pageIdx = slot >> PageShift;
                    var pages = Volatile.Read(ref m_AssetPages);
                    if ((uint)pageIdx < (uint)pages.Length)
                    {
                        var page = Volatile.Read(ref pages[pageIdx]);
                        if (page != null)
                        {
                            var wr = Volatile.Read(ref page.Slots[slot & PageMask]);
                            if (wr != null && Volatile.Read(ref page.PageKey) == pageIdx + 1)
                                return wr;
                        }
                    }
                }
                else if (id < 0 && id != int.MinValue && (id & 1) == 0)
                {
                    int slot = ((-id) >> 1) - 1;
                    int pageIdx = slot >> PageShift;
                    var pages = Volatile.Read(ref m_RuntimePages);
                    if ((uint)pageIdx < (uint)pages.Length)
                    {
                        var page = Volatile.Read(ref pages[pageIdx]);
                        if (page != null)
                        {
                            var wr = Volatile.Read(ref page.Slots[slot & PageMask]);
                            if (wr != null && Volatile.Read(ref page.PageKey) == -(pageIdx + 1))
                                return wr;
                        }
                    }
                }
                if (Volatile.Read(ref m_HasOverflow) == 0) return null;
                lock (this)
                    return m_Overflow != null && m_Overflow.TryGetValue(id, out var found) ? found : null;
            }

            internal void Set(int id, WeakReference<Object> value)
            {
                if (value == null)
                {
                    RemoveId(id);
                    return;
                }
                // Keep any ID already stored in overflow in place so lock-free readers in FindFast
                // never observe a transient miss during an overflow-to-dense migration.
                if (m_Overflow != null && m_Overflow.ContainsKey(id))
                {
                    m_Overflow[id] = value;
                    return;
                }
                if (id > 0 && (id & 1) == 0)
                {
                    int slot = (id >> 1) - 1;
                    int pageIdx = slot >> PageShift;
                    if (slot <= MaxDenseSlot && (pageIdx < m_AssetPages.Length || slot <= m_AssetHighSlot + MaxSparseGap || id == s_NextAssetId - 2))
                    {
                        SetPaged(ref m_AssetPages, ref m_AssetMinPage, ref m_AssetPageLimit, ref m_AssetHighSlot, slot, value, isAsset: true);
                        return;
                    }
                }
                else if (id < 0 && id != int.MinValue && (id & 1) == 0)
                {
                    int slot = ((-id) >> 1) - 1;
                    int pageIdx = slot >> PageShift;
                    if (slot <= MaxDenseSlot && (pageIdx < m_RuntimePages.Length || slot <= m_RuntimeHighSlot + MaxSparseGap || id == s_NextRuntimeId + 2))
                    {
                        SetPaged(ref m_RuntimePages, ref m_RuntimeMinPage, ref m_RuntimePageLimit, ref m_RuntimeHighSlot, slot, value, isAsset: false);
                        return;
                    }
                }
                m_Overflow ??= new Dictionary<int, WeakReference<Object>>();
                m_Overflow[id] = value;
                Volatile.Write(ref m_HasOverflow, 1);
            }

            SlotPage RentPage(int pageKey)
            {
                SlotPage page;
                if (m_PagePoolCount > 0)
                {
                    page = m_PagePool[--m_PagePoolCount];
                    m_PagePool[m_PagePoolCount] = null;
                }
                else
                {
                    page = new SlotPage();
                }
                page.LiveCount = 0;
                Volatile.Write(ref page.PageKey, pageKey);
                return page;
            }

            void ReturnPage(SlotPage page)
            {
                Volatile.Write(ref page.PageKey, 0);
                if (m_PagePoolCount < MaxPooledPages)
                    m_PagePool[m_PagePoolCount++] = page;
            }

            void SetPaged(ref SlotPage[] pages, ref int minPage, ref int pageLimit, ref int highSlot, int slot, WeakReference<Object> value, bool isAsset)
            {
                int pageIdx = slot >> PageShift;
                int offset = slot & PageMask;
                var dir = pages;
                if (pageIdx >= dir.Length)
                {
                    int nextLen = dir.Length == 0 ? 8 : dir.Length;
                    while (nextLen <= pageIdx)
                        nextLen = nextLen >= (MaxDensePage + 1) / 2 ? MaxDensePage + 1 : nextLen * 2;
                    var grown = new SlotPage[nextLen];
                    if (dir.Length > 0) Array.Copy(dir, grown, dir.Length);
                    dir = grown;
                    Volatile.Write(ref pages, grown);
                }
                var page = dir[pageIdx];
                if (page == null)
                {
                    page = RentPage(isAsset ? pageIdx + 1 : -(pageIdx + 1));
                    Volatile.Write(ref page.Slots[offset], value);
                    page.LiveCount = 1;
                    Volatile.Write(ref dir[pageIdx], page);
                    if (pageIdx < minPage) minPage = pageIdx;
                    if (pageIdx + 1 > pageLimit) pageLimit = pageIdx + 1;
                }
                else
                {
                    if (page.Slots[offset] == null) page.LiveCount++;
                    Volatile.Write(ref page.Slots[offset], value);
                }
                if (slot + 1 > highSlot) highSlot = slot + 1;
            }

            internal void RemoveId(int id)
            {
                if (id > 0 && (id & 1) == 0)
                {
                    int slot = (id >> 1) - 1;
                    RemovePaged(m_AssetPages, ref m_AssetMinPage, ref m_AssetPageLimit, slot);
                }
                else if (id < 0 && id != int.MinValue && (id & 1) == 0)
                {
                    int slot = ((-id) >> 1) - 1;
                    RemovePaged(m_RuntimePages, ref m_RuntimeMinPage, ref m_RuntimePageLimit, slot);
                }
                RemoveOverflow(id);
            }

            void RemovePaged(SlotPage[] pages, ref int minPage, ref int pageLimit, int slot)
            {
                int pageIdx = slot >> PageShift;
                if ((uint)pageIdx >= (uint)pages.Length) return;
                var page = pages[pageIdx];
                if (page == null) return;
                int offset = slot & PageMask;
                if (page.Slots[offset] == null) return;
                Volatile.Write(ref page.Slots[offset], null);
                if (--page.LiveCount == 0)
                    ReleasePage(pages, pageIdx, page, ref minPage, ref pageLimit);
            }

            void ReleasePage(SlotPage[] pages, int pageIdx, SlotPage page, ref int minPage, ref int pageLimit)
            {
                Volatile.Write(ref pages[pageIdx], null);
                ReturnPage(page);
                if (pageIdx == minPage)
                {
                    int i = minPage + 1;
                    while (i < pageLimit && pages[i] == null) i++;
                    if (i >= pageLimit)
                    {
                        minPage = int.MaxValue;
                        pageLimit = 0;
                    }
                    else
                    {
                        minPage = i;
                    }
                }
                else if (pageIdx + 1 == pageLimit)
                {
                    int i = pageLimit - 1;
                    while (i > minPage && pages[i - 1] == null) i--;
                    if (i <= minPage)
                    {
                        minPage = int.MaxValue;
                        pageLimit = 0;
                    }
                    else
                    {
                        pageLimit = i;
                    }
                }
            }

            void RemoveOverflow(int id)
            {
                if (m_Overflow != null && m_Overflow.Remove(id) && m_Overflow.Count == 0)
                    Volatile.Write(ref m_HasOverflow, 0);
            }

            internal void CollectMatching(Type type, List<Object> result)
            {
                CollectPages(m_AssetPages, m_AssetMinPage, m_AssetPageLimit, type, result);
                CollectPages(m_RuntimePages, m_RuntimeMinPage, m_RuntimePageLimit, type, result);
                if (m_Overflow != null)
                {
                    foreach (var weak in m_Overflow.Values)
                        if (weak.TryGetTarget(out var obj) && !obj.m_Destroyed && type.IsInstanceOfType(obj))
                            result.Add(obj);
                }
            }

            static void CollectPages(SlotPage[] pages, int minPage, int pageLimit, Type type, List<Object> result)
            {
                int end = Math.Min(pageLimit, pages.Length);
                for (int p = minPage; p < end; p++)
                {
                    var page = pages[p];
                    if (page == null) continue;
                    var slots = page.Slots;
                    for (int i = 0; i < PageSize; i++)
                    {
                        var weak = slots[i];
                        if (weak != null && weak.TryGetTarget(out var obj) && !obj.m_Destroyed && type.IsInstanceOfType(obj))
                            result.Add(obj);
                    }
                }
            }

            internal void CollectMatching<T>(List<T> result) where T : Object
            {
                CollectPages<T>(m_AssetPages, m_AssetMinPage, m_AssetPageLimit, result);
                CollectPages<T>(m_RuntimePages, m_RuntimeMinPage, m_RuntimePageLimit, result);
                if (m_Overflow != null)
                {
                    foreach (var weak in m_Overflow.Values)
                        if (weak.TryGetTarget(out var obj) && !obj.m_Destroyed && obj is T typed)
                            result.Add(typed);
                }
            }

            static void CollectPages<T>(SlotPage[] pages, int minPage, int pageLimit, List<T> result) where T : Object
            {
                int end = Math.Min(pageLimit, pages.Length);
                for (int p = minPage; p < end; p++)
                {
                    var page = pages[p];
                    if (page == null) continue;
                    var slots = page.Slots;
                    for (int i = 0; i < PageSize; i++)
                    {
                        var weak = slots[i];
                        if (weak != null && weak.TryGetTarget(out var obj) && !obj.m_Destroyed && obj is T typed)
                            result.Add(typed);
                    }
                }
            }

            internal void RemoveDomainObjects(System.Runtime.Loader.AssemblyLoadContext oldContext, List<Object> removed)
            {
                RemoveDomainPages(m_AssetPages, ref m_AssetMinPage, ref m_AssetPageLimit, oldContext, removed);
                RemoveDomainPages(m_RuntimePages, ref m_RuntimeMinPage, ref m_RuntimePageLimit, oldContext, removed);
                if (m_Overflow != null && m_Overflow.Count > 0)
                {
                    List<int> overflowIds = null;
                    foreach (var pair in m_Overflow)
                    {
                        if (pair.Value.TryGetTarget(out var obj) && GameDomain.BelongsTo(obj.GetType(), oldContext))
                        {
                            (overflowIds ??= new List<int>()).Add(pair.Key);
                            removed.Add(obj);
                        }
                    }
                    if (overflowIds != null)
                    {
                        foreach (var id in overflowIds) m_Overflow.Remove(id);
                        if (m_Overflow.Count == 0) Volatile.Write(ref m_HasOverflow, 0);
                    }
                }
            }

            void RemoveDomainPages(SlotPage[] pages, ref int minPage, ref int pageLimit, System.Runtime.Loader.AssemblyLoadContext oldContext, List<Object> removed)
            {
                int end = Math.Min(pageLimit, pages.Length);
                for (int p = minPage; p < end; p++)
                {
                    var page = pages[p];
                    if (page == null) continue;
                    var slots = page.Slots;
                    for (int i = 0; i < PageSize; i++)
                    {
                        var weak = slots[i];
                        if (weak != null && weak.TryGetTarget(out var obj) && GameDomain.BelongsTo(obj.GetType(), oldContext))
                        {
                            Volatile.Write(ref slots[i], null);
                            page.LiveCount--;
                            removed.Add(obj);
                        }
                    }
                    if (page.LiveCount == 0)
                        ReleasePage(pages, p, page, ref minPage, ref pageLimit);
                }
            }

            internal void CompactDead()
            {
                CompactPages(m_AssetPages, ref m_AssetMinPage, ref m_AssetPageLimit);
                CompactPages(m_RuntimePages, ref m_RuntimeMinPage, ref m_RuntimePageLimit);
                if (m_Overflow != null && m_Overflow.Count > 0)
                {
                    List<int> dead = null;
                    foreach (var pair in m_Overflow)
                        if (!pair.Value.TryGetTarget(out _)) (dead ??= new List<int>()).Add(pair.Key);
                    if (dead != null)
                    {
                        foreach (var id in dead) m_Overflow.Remove(id);
                        if (m_Overflow.Count == 0) Volatile.Write(ref m_HasOverflow, 0);
                    }
                }
            }

            void CompactPages(SlotPage[] pages, ref int minPage, ref int pageLimit)
            {
                int end = Math.Min(pageLimit, pages.Length);
                for (int p = minPage; p < end; p++)
                {
                    var page = pages[p];
                    if (page == null) continue;
                    var slots = page.Slots;
                    for (int i = 0; i < PageSize; i++)
                    {
                        var weak = slots[i];
                        if (weak != null && !weak.TryGetTarget(out _))
                        {
                            Volatile.Write(ref slots[i], null);
                            page.LiveCount--;
                        }
                    }
                    if (page.LiveCount == 0)
                        ReleasePage(pages, p, page, ref minPage, ref pageLimit);
                }
            }

            // ------------------------------------------------------------------ IDictionary (test fixture save/restore)

            public void Clear()
            {
                lock (this)
                {
                    Volatile.Write(ref m_AssetPages, Array.Empty<SlotPage>());
                    Volatile.Write(ref m_RuntimePages, Array.Empty<SlotPage>());
                    m_AssetMinPage = int.MaxValue;
                    m_AssetPageLimit = 0;
                    m_AssetHighSlot = 0;
                    m_RuntimeMinPage = int.MaxValue;
                    m_RuntimePageLimit = 0;
                    m_RuntimeHighSlot = 0;
                    Array.Clear(m_PagePool, 0, m_PagePoolCount);
                    m_PagePoolCount = 0;
                    m_Overflow?.Clear();
                    Volatile.Write(ref m_HasOverflow, 0);
                }
            }

            public object this[object key]
            {
                get
                {
                    if (!(key is int id)) return null;
                    lock (this) return FindFast(id);
                }
                set
                {
                    lock (this) Set((int)key, (WeakReference<Object>)value);
                }
            }

            public void Add(object key, object value)
            {
                lock (this) Set((int)key, (WeakReference<Object>)value);
            }

            public void Remove(object key)
            {
                if (key is int id) lock (this) RemoveId(id);
            }

            public bool Contains(object key)
            {
                if (!(key is int id)) return false;
                lock (this) return FindFast(id) != null;
            }

            List<DictionaryEntry> SnapshotEntries()
            {
                var list = new List<DictionaryEntry>();
                lock (this)
                {
                    int assetEnd = Math.Min(m_AssetPageLimit, m_AssetPages.Length);
                    for (int p = m_AssetMinPage; p < assetEnd; p++)
                    {
                        var page = m_AssetPages[p];
                        if (page == null) continue;
                        int baseSlot = p << PageShift;
                        var slots = page.Slots;
                        for (int i = 0; i < PageSize; i++)
                            if (slots[i] != null) list.Add(new DictionaryEntry((baseSlot + i + 1) * 2, slots[i]));
                    }
                    int runtimeEnd = Math.Min(m_RuntimePageLimit, m_RuntimePages.Length);
                    for (int p = m_RuntimeMinPage; p < runtimeEnd; p++)
                    {
                        var page = m_RuntimePages[p];
                        if (page == null) continue;
                        int baseSlot = p << PageShift;
                        var slots = page.Slots;
                        for (int i = 0; i < PageSize; i++)
                            if (slots[i] != null) list.Add(new DictionaryEntry(-((baseSlot + i + 1) * 2), slots[i]));
                    }
                    if (m_Overflow != null)
                        foreach (var pair in m_Overflow)
                            list.Add(new DictionaryEntry(pair.Key, pair.Value));
                }
                return list;
            }

            public int Count => SnapshotEntries().Count;

            public ICollection Keys
            {
                get
                {
                    var entries = SnapshotEntries();
                    var keys = new object[entries.Count];
                    for (int i = 0; i < entries.Count; i++) keys[i] = entries[i].Key;
                    return keys;
                }
            }

            public ICollection Values
            {
                get
                {
                    var entries = SnapshotEntries();
                    var vals = new object[entries.Count];
                    for (int i = 0; i < entries.Count; i++) vals[i] = entries[i].Value;
                    return vals;
                }
            }

            public bool IsFixedSize => false;
            public bool IsReadOnly => false;
            public bool IsSynchronized => false;
            public object SyncRoot => this;

            public void CopyTo(Array array, int index)
            {
                var entries = SnapshotEntries();
                for (int i = 0; i < entries.Count; i++) array.SetValue(entries[i], index + i);
            }

            public IDictionaryEnumerator GetEnumerator() => new EntryEnumerator(SnapshotEntries());
            IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();

            sealed class EntryEnumerator : IDictionaryEnumerator
            {
                readonly List<DictionaryEntry> m_Entries;
                int m_Index = -1;
                internal EntryEnumerator(List<DictionaryEntry> entries) { m_Entries = entries; }
                public DictionaryEntry Entry => m_Entries[m_Index];
                public object Key => m_Entries[m_Index].Key;
                public object Value => m_Entries[m_Index].Value;
                public object Current => m_Entries[m_Index];
                public bool MoveNext() => ++m_Index < m_Entries.Count;
                public void Reset() => m_Index = -1;
            }
        }

        static int s_RegisteredSinceLastCompact;

        internal static int Register(Object obj)
        {
            int id;
            var weak = new WeakReference<Object>(obj);
            lock (s_Objects)
            {
                if (obj is GameObject go) go.m_CreationOrder = ++s_GameObjectCreationOrder;
                if (t_RegisterAsAsset)
                {
                    id = s_NextAssetId;
                    s_NextAssetId += 2;
                }
                else
                {
                    id = s_NextRuntimeId;
                    s_NextRuntimeId -= 2;
                }
                s_Objects.Set(id, weak);
            }
            System.Threading.Interlocked.Increment(ref s_RegisteredSinceLastCompact);
            return id;
        }

        internal static int ReserveAssetId()
        {
            lock (s_Objects)
            {
                int id = s_NextAssetId;
                s_NextAssetId += 2;
                return id;
            }
        }

        /// <summary>Constructing loaded file objects with positive IDs; asset persistence is separate.</summary>
        internal static AssetIdScope AsAssets() => new AssetIdScope(true);

        /// <summary>Constructing objects with negative (runtime) IDs inside an <see cref="AsAssets"/> scope.</summary>
        internal static AssetIdScope AsRuntime() => new AssetIdScope(false);

        internal readonly struct AssetIdScope : IDisposable
        {
            readonly bool active;
            readonly bool previous;
            internal AssetIdScope(bool value)
            {
                active = true;
                previous = t_RegisterAsAsset;
                t_RegisterAsAsset = value;
            }
            public void Dispose()
            {
                if (active) t_RegisterAsAsset = previous;
            }
        }

        static readonly Dictionary<(string Guid, long FileId, int Type), int> s_MissingByRef = new Dictionary<(string, long, int), int>();
        static readonly Dictionary<int, ObjectRef> s_MissingRefs = new Dictionary<int, ObjectRef>();

        /// <summary>An asset id no object will ever have, the same for every reference to one
        /// missing target (a LazyLoadReference to a deleted asset is set but broken), retaining
        /// the serialized <see cref="ObjectRef"/> so saving preserves external broken references
        /// (matches the Unity 6000.0.71f1 Editor, tests/projects/lazyinstance yamlSave.*).</summary>
        internal static int MissingId(ObjectRef reference)
        {
            var key = (reference.Guid ?? "", reference.FileId, reference.Type);
            lock (s_Objects)
            {
                if (s_MissingByRef.TryGetValue(key, out var id)) return id;
                id = s_NextAssetId;
                s_NextAssetId += 2;
                s_MissingByRef[key] = id;
                s_MissingRefs[id] = reference;
                return id;
            }
        }

        internal static bool TryGetMissingReference(int id, out ObjectRef reference)
        {
            lock (s_Objects) return s_MissingRefs.TryGetValue(id, out reference);
        }

        internal static void ReplaceWrapper(Object obj)
        {
            var weak = new WeakReference<Object>(obj);
            lock (s_Objects) s_Objects.Set(obj.m_InstanceID, weak);
        }

        internal static void ReassignId(Object obj, int id)
        {
            int oldId = obj.m_InstanceID;
            if (oldId == id) return;
            var weak = new WeakReference<Object>(obj);
            lock (s_Objects)
            {
                s_Objects.RemoveId(oldId);
                obj.m_InstanceID = id;
                s_Objects.Set(id, weak);
            }
            if (obj is Transform tr) tr.SyncInstanceIdToNative(id);
            AssetDatabaseRuntime.OnObjectIdReassigned(obj, oldId, id);
            ObjectDispatch.IdReassigned(obj, oldId, id);
        }

        internal static void Unregister(Object obj)
        {
            Gizmos.Untrack(obj);
            lock (s_Objects) s_Objects.RemoveId(obj.m_InstanceID);
        }

        internal static void UnregisterDomainObjects(System.Runtime.Loader.AssemblyLoadContext oldContext)
        {
            if (oldContext == null) return;
            var removed = new List<Object>();
            lock (s_Objects) s_Objects.RemoveDomainObjects(oldContext, removed);
            for (int i = 0; i < removed.Count; i++)
            {
                var obj = removed[i];
                EditorHooks.Current.ClearDirty(obj);
                Gizmos.Untrack(obj);
            }
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static Object FindById(int id)
        {
            var weak = s_Objects.FindFast(id);
            return weak != null && weak.TryGetTarget(out var obj) && !obj.m_Destroyed && obj.m_InstanceID == id ? obj : null;
        }

        /// <summary>The objects as the array Unity's native side makes for a query by type: its
        /// elements are of that type (`(Camera[])FindObjectsOfType(typeof(Camera))` works), even
        /// when empty.</summary>
        internal static Object[] TypedArray(Type type, List<Object> objects)
        {
            if (!typeof(Object).IsAssignableFrom(type)) return objects.ToArray();
            var array = (Object[])Array.CreateInstance(type, objects.Count);
            objects.CopyTo(array);
            return array;
        }

        /// <summary>Every live object of a type, assets included (Resources.FindObjectsOfTypeAll).</summary>
        internal static List<Object> All(Type type)
        {
            var result = new List<Object>();
            lock (s_Objects) s_Objects.CollectMatching(type, result);
            result.Sort((a, b) => a.m_InstanceID.CompareTo(b.m_InstanceID));
            return result;
        }

        internal static List<T> All<T>() where T : Object
        {
            var result = new List<T>();
            lock (s_Objects) s_Objects.CollectMatching(result);
            result.Sort((a, b) => a.m_InstanceID.CompareTo(b.m_InstanceID));
            return result;
        }

        /// <summary>Objects of loaded scenes (and runtime objects that are not assets), without the
        /// ones marked DontSave (as Unity's FindObjectsByType documents).</summary>
        internal static List<Object> FindSceneObjects(Type type, bool includeInactive, bool sorted)
        {
            var result = new List<Object>();
            if (typeof(Component).IsAssignableFrom(type) || type.IsInterface)
            {
                foreach (var go in SceneRegistry.AllGameObjects(includeInactive))
                {
                    if ((go.HideFlagsNoThrow & HideFlags.DontSave) == HideFlags.DontSave) continue;
                    var comps = go.m_Components;
                    for (int i = 0; i < comps.Count; i++)
                    {
                        var c = comps[i];
                        if (!c.m_Destroyed && type.IsInstanceOfType(c))
                            result.Add(c);
                    }
                }
            }
            else if (type == typeof(GameObject) || type == typeof(Object))
            {
                bool includeComponents = type == typeof(Object);
                foreach (var go in SceneRegistry.AllGameObjects(includeInactive))
                {
                    if ((go.HideFlagsNoThrow & HideFlags.DontSave) == HideFlags.DontSave) continue;
                    result.Add(go);
                    if (includeComponents)
                    {
                        var comps = go.m_Components;
                        for (int i = 0; i < comps.Count; i++)
                            if (!comps[i].m_Destroyed) result.Add(comps[i]);
                    }
                }
            }
            else
            {
                // ScriptableObjects and other non-scene objects that are loaded.
                foreach (var obj in All(type))
                    if (!(obj is GameObject) && !(obj is Component) && !(Compat.UnloadAssetKindsMeasured && obj.IsAssetUnloaded))
                        result.Add(obj);
            }
            if (sorted) result.Sort((a, b) => a.m_InstanceID.CompareTo(b.m_InstanceID));
            return result;
        }

        /// <summary>Generic fast path for FindObjectsByType&lt;T&gt; / FindObjectsOfType&lt;T&gt;:
        /// avoids Type.IsInstanceOfType and the extra Array.CreateInstance + Cast&lt;T&gt; copy.</summary>
        internal static T[] FindSceneObjects<T>(bool includeInactive, bool sorted) where T : Object
        {
            var result = new List<T>();
            if (typeof(Component).IsAssignableFrom(typeof(T)) || typeof(T).IsInterface)
            {
                foreach (var go in SceneRegistry.AllGameObjects(includeInactive))
                {
                    if ((go.HideFlagsNoThrow & HideFlags.DontSave) == HideFlags.DontSave) continue;
                    var comps = go.m_Components;
                    for (int i = 0; i < comps.Count; i++)
                    {
                        var c = comps[i];
                        if (!c.m_Destroyed && c is T typed)
                            result.Add(typed);
                    }
                }
            }
            else if (typeof(T) == typeof(GameObject) || typeof(T) == typeof(Object))
            {
                bool includeComponents = typeof(T) == typeof(Object);
                foreach (var go in SceneRegistry.AllGameObjects(includeInactive))
                {
                    if ((go.HideFlagsNoThrow & HideFlags.DontSave) == HideFlags.DontSave) continue;
                    result.Add((T)(Object)go);
                    if (includeComponents)
                    {
                        var comps = go.m_Components;
                        for (int i = 0; i < comps.Count; i++)
                            if (!comps[i].m_Destroyed) result.Add((T)(Object)comps[i]);
                    }
                }
            }
            else
            {
                foreach (var obj in All<T>())
                    if (!(obj is GameObject) && !(obj is Component) && !(Compat.UnloadAssetKindsMeasured && obj.IsAssetUnloaded))
                        result.Add(obj);
            }
            if (result.Count == 0) return Array.Empty<T>();
            if (sorted) result.Sort((a, b) => a.m_InstanceID.CompareTo(b.m_InstanceID));
            return result.ToArray();
        }

        /// <summary>Returns the matching scene object with the lowest <see cref="Object.m_InstanceID"/>
        /// (matching <see cref="FindSceneObjects(Type, bool, bool)"/> with <c>sorted: true</c> and Unity
        /// 6000.0.71f1's <c>FindObjectOfType</c> / <c>FindFirstObjectByType</c>) without allocating.</summary>
        internal static Object FindFirstSceneObject(Type type, bool includeInactive)
        {
            if (typeof(Component).IsAssignableFrom(type) || type.IsInterface)
            {
                Object best = null;
                int bestId = int.MaxValue;
                foreach (var go in SceneRegistry.AllGameObjects(includeInactive))
                {
                    if ((go.HideFlagsNoThrow & HideFlags.DontSave) == HideFlags.DontSave) continue;
                    var comps = go.m_Components;
                    for (int i = 0; i < comps.Count; i++)
                    {
                        var c = comps[i];
                        if (!c.m_Destroyed && type.IsInstanceOfType(c) && (best == null || c.m_InstanceID < bestId))
                        {
                            best = c;
                            bestId = c.m_InstanceID;
                        }
                    }
                }
                return best;
            }
            if (type == typeof(GameObject) || type == typeof(Object))
            {
                bool includeComponents = type == typeof(Object);
                Object best = null;
                int bestId = int.MaxValue;
                foreach (var go in SceneRegistry.AllGameObjects(includeInactive))
                {
                    if ((go.HideFlagsNoThrow & HideFlags.DontSave) == HideFlags.DontSave) continue;
                    if (best == null || go.m_InstanceID < bestId)
                    {
                        best = go;
                        bestId = go.m_InstanceID;
                    }
                    if (includeComponents)
                    {
                        var comps = go.m_Components;
                        for (int i = 0; i < comps.Count; i++)
                        {
                            var c = comps[i];
                            if (!c.m_Destroyed && (best == null || c.m_InstanceID < bestId))
                            {
                                best = c;
                                bestId = c.m_InstanceID;
                            }
                        }
                    }
                }
                return best;
            }
            foreach (var obj in All(type))
                if (!(obj is GameObject) && !(obj is Component) && !(Compat.UnloadAssetKindsMeasured && obj.IsAssetUnloaded))
                    return obj;
            return null;
        }

        internal static T FindFirstSceneObject<T>(bool includeInactive) where T : Object
        {
            if (typeof(Component).IsAssignableFrom(typeof(T)) || typeof(T).IsInterface)
            {
                T best = null;
                int bestId = int.MaxValue;
                foreach (var go in SceneRegistry.AllGameObjects(includeInactive))
                {
                    if ((go.HideFlagsNoThrow & HideFlags.DontSave) == HideFlags.DontSave) continue;
                    var comps = go.m_Components;
                    for (int i = 0; i < comps.Count; i++)
                    {
                        var c = comps[i];
                        if (!c.m_Destroyed && c is T typed && (best == null || c.m_InstanceID < bestId))
                        {
                            best = typed;
                            bestId = c.m_InstanceID;
                        }
                    }
                }
                return best;
            }
            if (typeof(T) == typeof(GameObject) || typeof(T) == typeof(Object))
            {
                bool includeComponents = typeof(T) == typeof(Object);
                T best = null;
                int bestId = int.MaxValue;
                foreach (var go in SceneRegistry.AllGameObjects(includeInactive))
                {
                    if ((go.HideFlagsNoThrow & HideFlags.DontSave) == HideFlags.DontSave) continue;
                    if (best == null || go.m_InstanceID < bestId)
                    {
                        best = (T)(Object)go;
                        bestId = go.m_InstanceID;
                    }
                    if (includeComponents)
                    {
                        var comps = go.m_Components;
                        for (int i = 0; i < comps.Count; i++)
                        {
                            var c = comps[i];
                            if (!c.m_Destroyed && (best == null || c.m_InstanceID < bestId))
                            {
                                best = (T)(Object)c;
                                bestId = c.m_InstanceID;
                            }
                        }
                    }
                }
                return best;
            }
            foreach (var obj in All<T>())
                if (!(obj is GameObject) && !(obj is Component) && !(Compat.UnloadAssetKindsMeasured && obj.IsAssetUnloaded))
                    return obj;
            return null;
        }

        internal static Object FindAnySceneObject(Type type, bool includeInactive)
        {
            if (typeof(Component).IsAssignableFrom(type) || type.IsInterface)
            {
                foreach (var go in SceneRegistry.AllGameObjects(includeInactive))
                {
                    if ((go.HideFlagsNoThrow & HideFlags.DontSave) == HideFlags.DontSave) continue;
                    var comps = go.m_Components;
                    for (int i = 0; i < comps.Count; i++)
                    {
                        var c = comps[i];
                        if (!c.m_Destroyed && type.IsInstanceOfType(c))
                            return c;
                    }
                }
                return null;
            }
            if (type == typeof(GameObject) || type == typeof(Object))
            {
                foreach (var go in SceneRegistry.AllGameObjects(includeInactive))
                {
                    if ((go.HideFlagsNoThrow & HideFlags.DontSave) == HideFlags.DontSave) continue;
                    return go;
                }
                return null;
            }
            foreach (var obj in All(type))
                if (!(obj is GameObject) && !(obj is Component) && !(Compat.UnloadAssetKindsMeasured && obj.IsAssetUnloaded))
                    return obj;
            return null;
        }

        internal static T FindAnySceneObject<T>(bool includeInactive) where T : Object
        {
            if (typeof(Component).IsAssignableFrom(typeof(T)) || typeof(T).IsInterface)
            {
                foreach (var go in SceneRegistry.AllGameObjects(includeInactive))
                {
                    if ((go.HideFlagsNoThrow & HideFlags.DontSave) == HideFlags.DontSave) continue;
                    var comps = go.m_Components;
                    for (int i = 0; i < comps.Count; i++)
                    {
                        var c = comps[i];
                        if (!c.m_Destroyed && c is T typed)
                            return typed;
                    }
                }
                return null;
            }
            if (typeof(T) == typeof(GameObject) || typeof(T) == typeof(Object))
            {
                foreach (var go in SceneRegistry.AllGameObjects(includeInactive))
                {
                    if ((go.HideFlagsNoThrow & HideFlags.DontSave) == HideFlags.DontSave) continue;
                    return (T)(Object)go;
                }
                return null;
            }
            foreach (var obj in All<T>())
                if (!(obj is GameObject) && !(obj is Component) && !(Compat.UnloadAssetKindsMeasured && obj.IsAssetUnloaded))
                    return obj;
            return null;
        }

        /// <summary>Drops entries of collected objects; called on scene unloads.</summary>
        internal static void Compact()
        {
            System.Threading.Interlocked.Exchange(ref s_RegisteredSinceLastCompact, 0);
            lock (s_Objects) s_Objects.CompactDead();
        }

        /// <summary>Compacts dead weak-reference slots when object churn since the previous
        /// compaction has reached <paramref name="minRegistrations"/>, keeping single-scene games
        /// from accumulating empty slot pages across tens of thousands of frames.</summary>
        internal static bool CompactIfNeeded(int minRegistrations = 2048)
        {
            if (System.Threading.Volatile.Read(ref s_RegisteredSinceLastCompact) < minRegistrations)
                return false;
            Compact();
            return true;
        }
    }
}

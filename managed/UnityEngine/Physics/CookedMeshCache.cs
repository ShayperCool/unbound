using System;
using System.Collections.Generic;
using System.Threading;
using Unbound.Box3D;
using UnityEngine;

namespace Unbound.Runtime
{
    /// <summary>
    /// Bounded LRU cache of cooked non-convex PhysX <c>PxTriangleMesh</c> handles keyed by
    /// <c>(meshInstanceId, geometryVersion, cookingFlags, quantizedSignedScale)</c>.
    /// <para>
    /// Ownership contract: every non-zero <see cref="IntPtr"/> stored in this cache holds the
    /// caller's reference returned by <see cref="B3.ua3_mesh_create"/>. Attached
    /// <see cref="MeshCollider"/> shapes pass the handle to <see cref="B3.ua3_shape_mesh"/>
    /// (which increments PhysX's internal <c>PxRefCountable</c> refcount inside
    /// <c>PxTriangleMeshGeometry</c>) and leave <c>Collider.m_MeshData == IntPtr.Zero</c>.
    /// The cache is therefore the sole owner of its ref and invokes
    /// <see cref="B3.ua3_mesh_destroy"/> exactly once on eviction, mesh destruction, unload, or
    /// reset — never double-freeing and never stranding active shapes.
    /// </para>
    /// <para>
    /// Entries hold only a <see cref="WeakReference{T}"/> to <see cref="Mesh"/> so cached physics
    /// geometry never pins unloaded assets across <see cref="Resources.UnloadUnusedAssets"/>.
    /// </para>
    /// </summary>
    internal static class CookedMeshCache
    {
        internal const int DefaultMaxEntries = 256;
        const double ScaleQuantizeFactor = 10000.0;
        const double MaxQuantizableScale = 1e12;
        const float TranslationEpsilon = 1e-4f;
        const float OffDiagonalEpsilon = 1e-5f;

        internal readonly struct CacheKey : IEquatable<CacheKey>
        {
            internal readonly int MeshInstanceId;
            internal readonly int GeometryVersion;
            internal readonly int CookingFlags;
            internal readonly long ScaleX;
            internal readonly long ScaleY;
            internal readonly long ScaleZ;

            internal CacheKey(int meshInstanceId, int geometryVersion, int cookingFlags, long scaleX, long scaleY, long scaleZ)
            {
                MeshInstanceId = meshInstanceId;
                GeometryVersion = geometryVersion;
                CookingFlags = cookingFlags;
                ScaleX = scaleX;
                ScaleY = scaleY;
                ScaleZ = scaleZ;
            }

            public bool Equals(CacheKey other) =>
                MeshInstanceId == other.MeshInstanceId
                && GeometryVersion == other.GeometryVersion
                && CookingFlags == other.CookingFlags
                && ScaleX == other.ScaleX
                && ScaleY == other.ScaleY
                && ScaleZ == other.ScaleZ;

            public override bool Equals(object obj) => obj is CacheKey other && Equals(other);

            public override int GetHashCode() =>
                HashCode.Combine(MeshInstanceId, GeometryVersion, CookingFlags, ScaleX, ScaleY, ScaleZ);
        }

        sealed class CacheEntry
        {
            internal CacheKey Key;
            internal IntPtr Handle;
            internal WeakReference<Mesh> MeshRef;
            internal CacheEntry Prev;
            internal CacheEntry Next;
        }

        static readonly object s_Lock = new object();
        static readonly Dictionary<CacheKey, CacheEntry> s_Entries = new Dictionary<CacheKey, CacheEntry>();
        static CacheEntry s_Head; // Most recently used
        static CacheEntry s_Tail; // Least recently used

        internal static int s_MaxEntries = DefaultMaxEntries;
        internal static int s_HitCount;
        internal static int s_MissCount;
        internal static int s_CookCount;
        internal static int s_DestroyCount;

        internal static int Count
        {
            get { lock (s_Lock) return s_Entries.Count; }
        }

        /// <summary>Extracts a pure diagonal signed scale from <paramref name="toBody"/> (no
        /// translation, rotation, shear, NaN/Inf, or degenerate near-zero axis) and quantizes it
        /// so floating-point noise from <c>PoseMatrix.inverse * localToWorldMatrix</c> does not
        /// split cache keys across identical colliders or scene reloads, while preserving signed
        /// non-uniform and mirrored scales. When <paramref name="isOwnStaticBody"/> is true, the
        /// actor pose is the collider's own transform so residual <c>m03/m13/m23</c> float32
        /// cancellation at large world coordinates is ignored.</summary>
        internal static bool TryQuantizePureScale(in Matrix4x4 toBody, bool isOwnStaticBody, out long qx, out long qy, out long qz)
        {
            qx = qy = qz = 0;
            float sx = toBody.m00;
            float sy = toBody.m11;
            float sz = toBody.m22;
            if (!float.IsFinite(sx) || !float.IsFinite(sy) || !float.IsFinite(sz)) return false;
            if (Math.Abs((double)sx) > MaxQuantizableScale
                || Math.Abs((double)sy) > MaxQuantizableScale
                || Math.Abs((double)sz) > MaxQuantizableScale) return false;
            if (!isOwnStaticBody
                && (MathF.Abs(toBody.m03) > TranslationEpsilon
                    || MathF.Abs(toBody.m13) > TranslationEpsilon
                    || MathF.Abs(toBody.m23) > TranslationEpsilon)) return false;
            float maxScale = MathF.Max(1f, MathF.Max(MathF.Abs(sx), MathF.Max(MathF.Abs(sy), MathF.Abs(sz))));
            float offTol = OffDiagonalEpsilon * maxScale;
            if (MathF.Abs(toBody.m01) > offTol || MathF.Abs(toBody.m02) > offTol
                || MathF.Abs(toBody.m10) > offTol || MathF.Abs(toBody.m12) > offTol
                || MathF.Abs(toBody.m20) > offTol || MathF.Abs(toBody.m21) > offTol) return false;

            qx = (long)Math.Round((double)sx * ScaleQuantizeFactor);
            qy = (long)Math.Round((double)sy * ScaleQuantizeFactor);
            qz = (long)Math.Round((double)sz * ScaleQuantizeFactor);
            // Degenerate or sub-quantization scales bypass caching so near-zero scales never alias zero.
            if (qx == 0 || qy == 0 || qz == 0) return false;
            return true;
        }

        internal static bool TryGet(in CacheKey key, out IntPtr handle)
        {
            lock (s_Lock)
            {
                if (s_Entries.TryGetValue(key, out var entry))
                {
                    PromoteLocked(entry);
                    s_HitCount++;
                    handle = entry.Handle;
                    return true;
                }
                s_MissCount++;
            }
            handle = IntPtr.Zero;
            return false;
        }

        /// <summary>Stores a freshly cooked <paramref name="handle"/> under <paramref name="key"/>
        /// and returns <c>true</c> with the cached handle to attach (taking ownership of
        /// <paramref name="handle"/>). Returns <c>false</c> when caching is disabled
        /// (<c>s_MaxEntries &lt;= 0</c>), leaving <paramref name="handle"/> owned by the caller.
        /// Evicts stale versions of the same mesh and any LRU overflow entries outside the lock.</summary>
        internal static bool TryPut(in CacheKey key, Mesh mesh, IntPtr handle, out IntPtr cached)
        {
            cached = IntPtr.Zero;
            if (handle == IntPtr.Zero) return false;
            List<IntPtr> toDestroy = null;
            bool stored = false;
            lock (s_Lock)
            {
                if (s_Entries.TryGetValue(key, out var existing))
                {
                    PromoteLocked(existing);
                    cached = existing.Handle;
                    stored = true;
                    toDestroy = new List<IntPtr>(1) { handle };
                }
                else
                {
                    // Drop any stale-version entries for this mesh so mutations don't occupy LRU slots.
                    RemoveMatchingLocked(key.MeshInstanceId, keepVersion: key.GeometryVersion, ref toDestroy);

                    int cap = Math.Max(0, s_MaxEntries);
                    if (cap > 0)
                    {
                        var entry = new CacheEntry
                        {
                            Key = key,
                            Handle = handle,
                            MeshRef = new WeakReference<Mesh>(mesh),
                        };
                        s_Entries[key] = entry;
                        InsertHeadLocked(entry);
                        while (s_Entries.Count > cap && s_Tail != null)
                        {
                            var evicted = s_Tail;
                            RemoveEntryLocked(evicted);
                            toDestroy ??= new List<IntPtr>(2);
                            toDestroy.Add(evicted.Handle);
                        }
                        cached = handle;
                        stored = true;
                    }
                }
            }
            DestroyHandles(toDestroy);
            return stored;
        }

        internal static bool HasEntriesForMesh(int meshInstanceId)
        {
            if (meshInstanceId == 0) return false;
            lock (s_Lock)
            {
                for (var node = s_Head; node != null; node = node.Next)
                    if (node.Key.MeshInstanceId == meshInstanceId)
                        return true;
                return false;
            }
        }

        /// <summary>Evicts and releases all cooked entries belonging to
        /// <paramref name="meshInstanceId"/> (called when a <see cref="Mesh"/> is destroyed or
        /// unloaded).</summary>
        internal static int InvalidateMesh(int meshInstanceId)
        {
            if (meshInstanceId == 0) return 0;
            List<IntPtr> toDestroy = null;
            lock (s_Lock)
            {
                RemoveMatchingLocked(meshInstanceId, keepVersion: null, ref toDestroy);
            }
            DestroyHandles(toDestroy);
            return toDestroy?.Count ?? 0;
        }

        /// <summary>Evicts and releases any cached cooked entries whose owning <see cref="Mesh"/>
        /// has been collected, destroyed, or mutated to a newer geometry version.</summary>
        internal static int PurgeDeadEntries()
        {
            List<IntPtr> toDestroy = null;
            lock (s_Lock)
            {
                var node = s_Head;
                while (node != null)
                {
                    var next = node.Next;
                    bool alive = node.MeshRef.TryGetTarget(out var mesh)
                        && mesh != null
                        && !mesh.m_Destroyed
                        && mesh.m_ContentVersion == node.Key.GeometryVersion;
                    if (!alive)
                    {
                        RemoveEntryLocked(node);
                        (toDestroy ??= new List<IntPtr>()).Add(node.Handle);
                    }
                    node = next;
                }
            }
            DestroyHandles(toDestroy);
            return toDestroy?.Count ?? 0;
        }

        /// <summary>Evicts and releases all cached cooked handles (called on domain/physics reset
        /// and low-memory pressure).</summary>
        internal static int Clear()
        {
            List<IntPtr> toDestroy = null;
            lock (s_Lock)
            {
                if (s_Entries.Count == 0) return 0;
                toDestroy = new List<IntPtr>(s_Entries.Count);
                for (var node = s_Head; node != null; node = node.Next)
                    toDestroy.Add(node.Handle);
                s_Entries.Clear();
                s_Head = null;
                s_Tail = null;
            }
            DestroyHandles(toDestroy);
            return toDestroy.Count;
        }

        static void RemoveMatchingLocked(int meshInstanceId, int? keepVersion, ref List<IntPtr> toDestroy)
        {
            var node = s_Head;
            while (node != null)
            {
                var next = node.Next;
                if (node.Key.MeshInstanceId == meshInstanceId
                    && (!keepVersion.HasValue || node.Key.GeometryVersion != keepVersion.Value))
                {
                    RemoveEntryLocked(node);
                    (toDestroy ??= new List<IntPtr>()).Add(node.Handle);
                }
                node = next;
            }
        }

        static void InsertHeadLocked(CacheEntry entry)
        {
            entry.Prev = null;
            entry.Next = s_Head;
            if (s_Head != null) s_Head.Prev = entry;
            else s_Tail = entry;
            s_Head = entry;
        }

        static void PromoteLocked(CacheEntry entry)
        {
            if (ReferenceEquals(s_Head, entry)) return;
            UnlinkLocked(entry);
            InsertHeadLocked(entry);
        }

        static void RemoveEntryLocked(CacheEntry entry)
        {
            s_Entries.Remove(entry.Key);
            UnlinkLocked(entry);
        }

        static void UnlinkLocked(CacheEntry entry)
        {
            if (entry.Prev != null) entry.Prev.Next = entry.Next;
            else s_Head = entry.Next;
            if (entry.Next != null) entry.Next.Prev = entry.Prev;
            else s_Tail = entry.Prev;
            entry.Prev = null;
            entry.Next = null;
        }

        static void DestroyHandles(List<IntPtr> handles)
        {
            if (handles == null) return;
            for (int i = 0; i < handles.Count; i++)
            {
                IntPtr h = handles[i];
                if (h != IntPtr.Zero)
                {
                    B3.ua3_mesh_destroy(h);
                    Interlocked.Increment(ref s_DestroyCount);
                }
            }
        }
    }
}

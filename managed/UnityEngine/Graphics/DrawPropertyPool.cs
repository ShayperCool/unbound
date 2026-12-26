using System;
using System.Collections.Generic;

namespace Unbound.Runtime
{
    /// <summary>
    /// The dictionaries that hold a draw's merged properties (its own, its lighting, probes and
    /// per-object lights) while draws are emitted: a renderer list or a single draw opens a scope,
    /// and the dictionaries handed out in it are reused once it ends. The command
    /// stream copies a draw's properties when the draw is written, so nothing keeps them past
    /// their scope. Some owners rely on that and write the boxes of the values they pass every
    /// frame in place (a terrain's detail constants): a draw kept past the frame it was collected
    /// in would see later values.
    /// </summary>
    internal static class DrawPropertyPool
    {
        static readonly List<Dictionary<int, object>> s_Pool = new List<Dictionary<int, object>>();
        static readonly List<object> s_VectorBoxPool = new List<object>();
        static readonly List<UnityEngine.Vector4[]> s_VectorPairPool = new List<UnityEngine.Vector4[]>();
        static int s_Used, s_VectorBoxUsed, s_VectorPairUsed, s_Depth;

        internal readonly struct Scope : IDisposable
        {
            readonly int m_Start;
            readonly int m_VectorBoxStart;
            readonly int m_VectorPairStart;

            internal Scope(int start, int vectorBoxStart, int vectorPairStart)
            {
                m_Start = start;
                m_VectorBoxStart = vectorBoxStart;
                m_VectorPairStart = vectorPairStart;
            }

            /// <summary>The copies handed out in the scope go back (those of the scopes around it
            /// stay theirs).</summary>
            public void Dispose()
            {
                s_Depth--;
                bool recycled = s_Used > m_Start || s_VectorBoxUsed > m_VectorBoxStart || s_VectorPairUsed > m_VectorPairStart;
                for (int i = m_Start; i < s_Used; i++) s_Pool[i].Clear();
                s_Used = m_Start;
                s_VectorBoxUsed = m_VectorBoxStart;
                s_VectorPairUsed = m_VectorPairStart;
                // Recycled dictionaries/boxes/arrays may be overwritten on the next scope, and
                // exiting the outermost scope returns control to user/SRP code that may mutate
                // non-pooled dictionaries (such as a renderer's MaterialPropertyBlock) in place.
                if (recycled || s_Depth == 0) GfxStream.InvalidateDrawPropertyReuse();
            }
        }

        internal static Scope Begin()
        {
            s_Depth++;
            return new Scope(s_Used, s_VectorBoxUsed, s_VectorPairUsed);
        }

        /// <summary>A copy of <paramref name="properties"/> (empty for none), in their order, for
        /// the caller to change until the scope ends; a new dictionary outside any scope.</summary>
        internal static Dictionary<int, object> Copy(Dictionary<int, object> properties)
        {
            if (s_Depth == 0) return properties != null ? new Dictionary<int, object>(properties) : new Dictionary<int, object>();
            Dictionary<int, object> copy;
            if (s_Used < s_Pool.Count) copy = s_Pool[s_Used];
            else s_Pool.Add(copy = new Dictionary<int, object>());
            s_Used++;
            if (properties != null)
                foreach (var pair in properties) copy.Add(pair.Key, pair.Value);
            return copy;
        }

        /// <summary>Returns <paramref name="properties"/> directly when this draw already owns it;
        /// otherwise copies it once into a pooled dictionary and marks it owned.</summary>
        internal static Dictionary<int, object> EnsureMutable(Dictionary<int, object> properties, ref bool owned)
        {
            if (owned && properties != null) return properties;
            owned = true;
            return Copy(properties);
        }

        /// <summary>A boxed <see cref="UnityEngine.Vector4"/> whose box is reused across scopes
        /// (updated in place while inside a scope; newly boxed outside any scope).</summary>
        internal static object Vector4Box(UnityEngine.Vector4 value)
        {
            if (s_Depth == 0) return value;
            object box;
            if (s_VectorBoxUsed < s_VectorBoxPool.Count)
            {
                box = s_VectorBoxPool[s_VectorBoxUsed];
                System.Runtime.CompilerServices.Unsafe.Unbox<UnityEngine.Vector4>(box) = value;
            }
            else
            {
                box = value;
                s_VectorBoxPool.Add(box);
            }
            s_VectorBoxUsed++;
            return box;
        }

        /// <summary>A two-element <see cref="UnityEngine.Vector4"/> array reused across scopes
        /// (for per-object light index pairs; newly allocated outside any scope).</summary>
        internal static UnityEngine.Vector4[] Vector4Pair(UnityEngine.Vector4 a, UnityEngine.Vector4 b)
        {
            if (s_Depth == 0) return new[] { a, b };
            UnityEngine.Vector4[] pair;
            if (s_VectorPairUsed < s_VectorPairPool.Count) pair = s_VectorPairPool[s_VectorPairUsed];
            else s_VectorPairPool.Add(pair = new UnityEngine.Vector4[2]);
            s_VectorPairUsed++;
            pair[0] = a;
            pair[1] = b;
            return pair;
        }

        internal static void ClearDomainState()
        {
            s_Pool.Clear();
            s_VectorBoxPool.Clear();
            s_VectorPairPool.Clear();
            s_Used = s_VectorBoxUsed = s_VectorPairUsed = s_Depth = 0;
        }
    }

    /// <summary>Vectors a draw property holds as objects, boxed again only when one changes (a
    /// box is never changed, so a draw that kept one sees the value it was given): what
    /// renderers keep for the values they pass every frame.</summary>
    internal sealed class BoxedVectors
    {
        readonly UnityEngine.Vector4[] m_Values;
        readonly object[] m_Boxes;

        internal BoxedVectors(int count)
        {
            m_Values = new UnityEngine.Vector4[count];
            m_Boxes = new object[count];
        }

        /// <summary>A value as a draw property: kept boxed in <paramref name="boxes"/>, boxed
        /// anew without them.</summary>
        internal static object Of(BoxedVectors boxes, int slot, UnityEngine.Vector4 value) => boxes != null ? boxes.Box(slot, value) : value;

        internal object Box(int slot, UnityEngine.Vector4 value)
        {
            var box = m_Boxes[slot];
            if (box == null || !FloatBits.Same(m_Values[slot], value))
            {
                m_Values[slot] = value;
                m_Boxes[slot] = box = value;
            }
            return box;
        }
    }

    /// <summary>A flat, reusable typed shader property buffer holding unboxed float, int, Vector4,
    /// Matrix4x4, Texture, TextureElement, ComputeBuffer/GraphicsBuffer, and float[]/Vector4[]/Matrix4x4[]
    /// values for per-draw overrides without Dictionary or value-type boxing allocations.</summary>
    internal sealed class DrawPropertyBuffer
    {
        internal const byte TextureElementKind = 250;

        internal struct Entry
        {
            internal int PropertyId;
            internal byte Kind;
            internal float Float;
            internal int Int;
            internal UnityEngine.Vector4 Vector;
            internal UnityEngine.Matrix4x4 Matrix;
            internal UnityEngine.Texture Texture;
            internal object Buffer;
            internal float[] FloatArray;
            internal UnityEngine.Vector4[] VectorArray;
            internal UnityEngine.Matrix4x4[] MatrixArray;
        }

        Entry[] m_Entries;
        int m_Count;

        internal DrawPropertyBuffer(int initialCapacity = 16)
        {
            m_Entries = new Entry[Math.Max(initialCapacity, 4)];
        }

        internal int Count => m_Count;
        internal ReadOnlySpan<Entry> Entries => new ReadOnlySpan<Entry>(m_Entries, 0, m_Count);

        internal void Clear()
        {
            for (int i = 0; i < m_Count; i++)
            {
                m_Entries[i].Texture = null;
                m_Entries[i].Buffer = null;
                m_Entries[i].FloatArray = null;
                m_Entries[i].VectorArray = null;
                m_Entries[i].MatrixArray = null;
            }
            m_Count = 0;
        }

        int FindOrAdd(int propertyId)
        {
            for (int i = 0; i < m_Count; i++)
                if (m_Entries[i].PropertyId == propertyId) return i;
            if (m_Count == m_Entries.Length)
                Array.Resize(ref m_Entries, m_Entries.Length * 2);
            int idx = m_Count++;
            m_Entries[idx] = new Entry { PropertyId = propertyId };
            return idx;
        }

        internal void SetFloat(int propertyId, float value)
        {
            int idx = FindOrAdd(propertyId);
            ref var e = ref m_Entries[idx];
            e.Kind = GfxStream.FloatKind;
            e.Float = value;
            e.Texture = null;
            e.Buffer = null;
            e.FloatArray = null;
            e.VectorArray = null;
            e.MatrixArray = null;
        }

        internal void SetInt(int propertyId, int value)
        {
            int idx = FindOrAdd(propertyId);
            ref var e = ref m_Entries[idx];
            e.Kind = GfxStream.IntKind;
            e.Int = value;
            e.Texture = null;
            e.Buffer = null;
            e.FloatArray = null;
            e.VectorArray = null;
            e.MatrixArray = null;
        }

        internal void SetVector(int propertyId, UnityEngine.Vector4 value)
        {
            int idx = FindOrAdd(propertyId);
            ref var e = ref m_Entries[idx];
            e.Kind = GfxStream.VectorKind;
            e.Vector = value;
            e.Texture = null;
            e.Buffer = null;
            e.FloatArray = null;
            e.VectorArray = null;
            e.MatrixArray = null;
        }

        internal void SetMatrix(int propertyId, in UnityEngine.Matrix4x4 value)
        {
            int idx = FindOrAdd(propertyId);
            ref var e = ref m_Entries[idx];
            e.Kind = GfxStream.MatrixKind;
            e.Matrix = value;
            e.Texture = null;
            e.Buffer = null;
            e.FloatArray = null;
            e.VectorArray = null;
            e.MatrixArray = null;
        }

        internal void SetTexture(int propertyId, UnityEngine.Texture value)
        {
            int idx = FindOrAdd(propertyId);
            ref var e = ref m_Entries[idx];
            e.Kind = GfxStream.TextureKind;
            e.Texture = value;
            e.Buffer = null;
            e.FloatArray = null;
            e.VectorArray = null;
            e.MatrixArray = null;
        }

        internal void SetTextureElement(int propertyId, UnityEngine.RenderTexture value, UnityEngine.Rendering.RenderTextureSubElement element)
        {
            int idx = FindOrAdd(propertyId);
            ref var e = ref m_Entries[idx];
            e.Kind = TextureElementKind;
            e.Texture = value;
            e.Int = (int)element;
            e.Buffer = null;
            e.FloatArray = null;
            e.VectorArray = null;
            e.MatrixArray = null;
        }

        internal void SetBuffer(int propertyId, object buffer)
        {
            int idx = FindOrAdd(propertyId);
            ref var e = ref m_Entries[idx];
            e.Kind = GfxStream.BufferKind;
            e.Buffer = buffer;
            e.Texture = null;
            e.FloatArray = null;
            e.VectorArray = null;
            e.MatrixArray = null;
        }

        internal void SetFloatArray(int propertyId, float[] value)
        {
            int idx = FindOrAdd(propertyId);
            ref var e = ref m_Entries[idx];
            e.Kind = GfxStream.ArrayKind;
            e.FloatArray = value;
            e.VectorArray = null;
            e.MatrixArray = null;
            e.Texture = null;
            e.Buffer = null;
        }

        internal void SetVectorArray(int propertyId, UnityEngine.Vector4[] value)
        {
            int idx = FindOrAdd(propertyId);
            ref var e = ref m_Entries[idx];
            e.Kind = GfxStream.ArrayKind;
            e.VectorArray = value;
            e.FloatArray = null;
            e.MatrixArray = null;
            e.Texture = null;
            e.Buffer = null;
        }

        internal void SetMatrixArray(int propertyId, UnityEngine.Matrix4x4[] value)
        {
            int idx = FindOrAdd(propertyId);
            ref var e = ref m_Entries[idx];
            e.Kind = GfxStream.ArrayKind;
            e.MatrixArray = value;
            e.FloatArray = null;
            e.VectorArray = null;
            e.Texture = null;
            e.Buffer = null;
        }

        internal UnityEngine.Vector4 this[int propertyId]
        {
            get
            {
                for (int i = 0; i < m_Count; i++)
                {
                    if (m_Entries[i].PropertyId == propertyId)
                    {
                        if (m_Entries[i].Kind != GfxStream.VectorKind)
                            throw new InvalidOperationException($"Property ID {propertyId} in DrawPropertyBuffer has kind {m_Entries[i].Kind}, not Vector.");
                        return m_Entries[i].Vector;
                    }
                }
                throw new KeyNotFoundException($"Property ID {propertyId} not found in DrawPropertyBuffer.");
            }
        }

        internal bool TryGetFloat(int propertyId, out float value)
        {
            for (int i = 0; i < m_Count; i++)
            {
                if (m_Entries[i].PropertyId == propertyId && m_Entries[i].Kind == GfxStream.FloatKind)
                {
                    value = m_Entries[i].Float;
                    return true;
                }
            }
            value = default;
            return false;
        }

        internal bool TryGetVector(int propertyId, out UnityEngine.Vector4 value)
        {
            for (int i = 0; i < m_Count; i++)
            {
                if (m_Entries[i].PropertyId == propertyId && m_Entries[i].Kind == GfxStream.VectorKind)
                {
                    value = m_Entries[i].Vector;
                    return true;
                }
            }
            value = default;
            return false;
        }

        internal void ScaleVector(int propertyId, float scale)
        {
            for (int i = 0; i < m_Count; i++)
            {
                if (m_Entries[i].PropertyId == propertyId && m_Entries[i].Kind == GfxStream.VectorKind)
                {
                    m_Entries[i].Vector *= scale;
                    return;
                }
            }
        }

        internal void CopyFrom(DrawPropertyBuffer source)
        {
            Clear();
            if (source == null || source.m_Count == 0) return;
            if (m_Entries.Length < source.m_Count)
                m_Entries = new Entry[source.m_Count];
            Array.Copy(source.m_Entries, 0, m_Entries, 0, source.m_Count);
            m_Count = source.m_Count;
        }

        internal void CopyTo(Dictionary<int, object> into)
        {
            for (int i = 0; i < m_Count; i++)
            {
                ref readonly var e = ref m_Entries[i];
                switch (e.Kind)
                {
                    case GfxStream.FloatKind: into[e.PropertyId] = e.Float; break;
                    case GfxStream.IntKind: into[e.PropertyId] = e.Int; break;
                    case GfxStream.VectorKind: into[e.PropertyId] = e.Vector; break;
                    case GfxStream.MatrixKind: into[e.PropertyId] = e.Matrix; break;
                    case GfxStream.TextureKind: into[e.PropertyId] = e.Texture; break;
                    case TextureElementKind: into[e.PropertyId] = new TextureElement((UnityEngine.RenderTexture)e.Texture, (UnityEngine.Rendering.RenderTextureSubElement)e.Int); break;
                    case GfxStream.BufferKind: into[e.PropertyId] = e.Buffer; break;
                    case GfxStream.ArrayKind: into[e.PropertyId] = e.FloatArray != null ? (object)e.FloatArray : (e.VectorArray != null ? (object)e.VectorArray : e.MatrixArray); break;
                }
            }
        }
    }

    /// <summary>Whether values are the same bit for bit (-0 is not 0, a NaN is itself): what a
    /// cache of values passed on unchanged compares.</summary>
    internal static class FloatBits
    {
        internal static bool Same(float a, float b) => BitConverter.SingleToInt32Bits(a) == BitConverter.SingleToInt32Bits(b);

        internal static bool Same(UnityEngine.Vector2 a, UnityEngine.Vector2 b) => Same(a.x, b.x) && Same(a.y, b.y);

        internal static bool Same(UnityEngine.Vector3 a, UnityEngine.Vector3 b) => Same(a.x, b.x) && Same(a.y, b.y) && Same(a.z, b.z);

        internal static bool Same(UnityEngine.Vector4 a, UnityEngine.Vector4 b) =>
            Same(a.x, b.x) && Same(a.y, b.y) && Same(a.z, b.z) && Same(a.w, b.w);
    }
}

using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using UnityEngine.Rendering;

namespace UnityEngine
{
    [Serializable]
    public partial struct BlendShapeBufferRange
    {
        [SerializeField] uint m_StartIndex;
        [SerializeField] uint m_EndIndex;

        public uint startIndex { get => m_StartIndex; internal set => m_StartIndex = value; }
        public uint endIndex { get => m_EndIndex; internal set => m_EndIndex = value; }
    }

    public sealed partial class Mesh
    {
        sealed class BlendShapeBufferSlot
        {
            internal GpuBufferStorage Storage;
            internal uint[] Words;
            internal bool Dirty = true;

            ~BlendShapeBufferSlot()
            {
                if (Storage != null)
                    MainThreadContext.Instance.Post(static state => ((GpuBufferStorage)state).AbandonMeshOwner(), Storage);
            }

            internal void Release()
            {
                Storage?.ReleaseMeshOwner();
                Storage = null;
                GC.SuppressFinalize(this);
            }
        }

        struct PackedFrameRange
        {
            internal uint FirstVertex;
            internal uint VertexCount;
        }

        const int BlendShapeVertexWords = 10; // index (1) + deltaPos (3) + deltaNormal (3) + deltaTangent (3)
        const int BlendShapeVertexStride = BlendShapeVertexWords * sizeof(uint); // 40 bytes

        BlendShapeBufferSlot[] m_BlendShapeBuffers;
        bool m_BlendShapeCacheDirty = true;
        uint[] m_PackedPerShapeWords;
        int m_PackedPerShapeCount;
        PackedFrameRange[] m_PackedFrameRanges;

        [Unbound.ImplementedIn(Compat.BlendShapeBuffersFamily)]
        public GraphicsBuffer GetBlendShapeBuffer(BlendShapeBufferLayout layout)
        {
            if (this == null) throw new NullReferenceException();
            if (!Compat.BlendShapeBuffersMeasured)
            {
                Stubs.NotImplemented("UnityEngine.Mesh.GetBlendShapeBuffer");
                return default;
            }
            if (!SystemInfo.supportsComputeShaders)
            {
                Debug.LogError("Only possible to access Blend Shape buffer on platforms that supports compute shaders.");
                return null;
            }
            return GetBlendShapeBufferImpl((int)layout);
        }

        [Unbound.ImplementedIn(Compat.BlendShapeBuffersFamily)]
        public GraphicsBuffer GetBlendShapeBuffer()
        {
            if (this == null) throw new NullReferenceException();
            if (!Compat.BlendShapeBuffersMeasured)
            {
                Stubs.NotImplemented("UnityEngine.Mesh.GetBlendShapeBuffer");
                return default;
            }
            if (!SystemInfo.supportsComputeShaders)
            {
                Debug.LogError("Only possible to access Blend Shape buffer on platforms that supports compute shaders.");
                return null;
            }
            return GetBlendShapeBufferImpl((int)BlendShapeBufferLayout.PerShape);
        }

        [Unbound.ImplementedIn(Compat.BlendShapeBuffersFamily)]
        public BlendShapeBufferRange GetBlendShapeBufferRange(int blendShapeIndex)
        {
            if (!Compat.BlendShapeBuffersMeasured)
            {
                Stubs.NotImplemented("UnityEngine.Mesh.GetBlendShapeBufferRange");
                return default;
            }
            MainThreadCheck.Check("GetBlendShapeChannelCount");
            EnsureModelLoaded();
            ThrowIfDestroyed();
            if (blendShapeIndex < 0 || blendShapeIndex >= m_BlendShapes.Count)
            {
                Debug.LogError("Incorrect index used to get blend shape buffer range");
                return default;
            }
            EnsurePackedBlendShapes();
            var range = m_PackedFrameRanges != null && blendShapeIndex < m_PackedFrameRanges.Length
                ? m_PackedFrameRanges[blendShapeIndex]
                : default;
            return new BlendShapeBufferRange
            {
                startIndex = range.FirstVertex,
                endIndex = unchecked(range.FirstVertex + range.VertexCount - 1u),
            };
        }

        GraphicsBuffer GetBlendShapeBufferImpl(int layout)
        {
            MainThreadCheck.Check("GetBlendShapeBufferImpl");
            EnsureModelLoaded();
            ThrowIfDestroyed();
            EnsurePackedBlendShapes();
            if (m_BlendShapes.Count == 0 || m_PackedPerShapeCount == 0)
                throw new ArgumentException($"Blend shape buffer for Mesh '{name}' is null");

            int slot = layout == (int)BlendShapeBufferLayout.PerVertex ? 1 : 0;
            if (layout != (int)BlendShapeBufferLayout.PerShape && layout != (int)BlendShapeBufferLayout.PerVertex)
                Log.Engine(LogType.Error, $"Unknown BlendShapeBufferLayout ({layout}) in GetBlendShapeBuffer", this);

            m_BlendShapeBuffers ??= new BlendShapeBufferSlot[2];
            var buffer = m_BlendShapeBuffers[slot] ??= new BlendShapeBufferSlot();
            if (buffer.Dirty)
            {
                var target = GraphicsBuffer.Target.Structured | GraphicsBuffer.Target.Raw;
                if (slot == 0)
                {
                    int words = checked(m_PackedPerShapeCount * BlendShapeVertexWords);
                    if (buffer.Words == null || buffer.Words.Length != words)
                        buffer.Words = new uint[words];
                    Array.Copy(m_PackedPerShapeWords, buffer.Words, words);
                    Upload(ref buffer.Storage, m_PackedPerShapeCount, BlendShapeVertexStride, target,
                        MemoryMarshal.AsBytes(buffer.Words.AsSpan()));
                }
                else
                {
                    int vertCount = m_Vertices.Length;
                    int totalWords = checked(vertCount + 1 + m_PackedPerShapeCount * BlendShapeVertexWords);
                    if (buffer.Words == null || buffer.Words.Length != totalWords)
                        buffer.Words = new uint[totalWords];
                    BuildPerVertexWords(vertCount, buffer.Words);
                    Upload(ref buffer.Storage, totalWords, sizeof(uint), target,
                        MemoryMarshal.AsBytes(buffer.Words.AsSpan()));
                }
                buffer.Dirty = false;
            }
            return new GraphicsBuffer(buffer.Storage);
        }

        void EnsurePackedBlendShapes()
        {
            if (!m_BlendShapeCacheDirty) return;
            m_BlendShapeCacheDirty = false;

            int totalFrames = 0;
            for (int s = 0; s < m_BlendShapes.Count; s++)
                totalFrames += m_BlendShapes[s].Frames.Count;

            if (totalFrames == 0)
            {
                m_PackedPerShapeWords = Array.Empty<uint>();
                m_PackedPerShapeCount = 0;
                m_PackedFrameRanges = Array.Empty<PackedFrameRange>();
                return;
            }

            var ranges = new PackedFrameRange[totalFrames];
            int totalEntries = 0;
            int flatFrame = 0;
            int vertCount = m_Vertices.Length;

            for (int s = 0; s < m_BlendShapes.Count; s++)
            {
                var frames = m_BlendShapes[s].Frames;
                for (int f = 0; f < frames.Count; f++)
                {
                    var frame = frames[f];
                    uint start = (uint)totalEntries;
                    int count = 0;
                    int n = Math.Min(vertCount, frame.Vertices.Length);
                    var dv = frame.Vertices;
                    var dn = frame.Normals;
                    var dt = frame.Tangents;
                    for (int v = 0; v < n; v++)
                    {
                        if (HasNonZeroDelta(dv[v], dn != null ? dn[v] : Vector3.zero, dt != null ? dt[v] : Vector3.zero))
                            count++;
                    }
                    ranges[flatFrame++] = new PackedFrameRange { FirstVertex = start, VertexCount = (uint)count };
                    totalEntries += count;
                }
            }

            var words = totalEntries > 0 ? new uint[checked(totalEntries * BlendShapeVertexWords)] : Array.Empty<uint>();
            int cursor = 0;
            for (int s = 0; s < m_BlendShapes.Count; s++)
            {
                var frames = m_BlendShapes[s].Frames;
                for (int f = 0; f < frames.Count; f++)
                {
                    var frame = frames[f];
                    int n = Math.Min(vertCount, frame.Vertices.Length);
                    var dv = frame.Vertices;
                    var dn = frame.Normals;
                    var dt = frame.Tangents;
                    for (int v = 0; v < n; v++)
                    {
                        Vector3 p = dv[v];
                        Vector3 norm = dn != null ? dn[v] : Vector3.zero;
                        Vector3 tan = dt != null ? dt[v] : Vector3.zero;
                        if (!HasNonZeroDelta(p, norm, tan)) continue;
                        words[cursor++] = (uint)v;
                        words[cursor++] = BitConverter.SingleToUInt32Bits(p.x);
                        words[cursor++] = BitConverter.SingleToUInt32Bits(p.y);
                        words[cursor++] = BitConverter.SingleToUInt32Bits(p.z);
                        words[cursor++] = BitConverter.SingleToUInt32Bits(norm.x);
                        words[cursor++] = BitConverter.SingleToUInt32Bits(norm.y);
                        words[cursor++] = BitConverter.SingleToUInt32Bits(norm.z);
                        words[cursor++] = BitConverter.SingleToUInt32Bits(tan.x);
                        words[cursor++] = BitConverter.SingleToUInt32Bits(tan.y);
                        words[cursor++] = BitConverter.SingleToUInt32Bits(tan.z);
                    }
                }
            }

            m_PackedPerShapeWords = words;
            m_PackedPerShapeCount = totalEntries;
            m_PackedFrameRanges = ranges;
        }

        void BuildPerVertexWords(int vertCount, uint[] dest)
        {
            var counts = new int[vertCount];
            int frameCount = m_PackedFrameRanges.Length;
            for (int f = 0; f < frameCount; f++)
            {
                var range = m_PackedFrameRanges[f];
                for (uint i = 0; i < range.VertexCount; i++)
                {
                    int entryOffset = (int)(range.FirstVertex + i) * BlendShapeVertexWords;
                    uint v = m_PackedPerShapeWords[entryOffset];
                    if (v < (uint)vertCount) counts[v] += BlendShapeVertexWords;
                }
            }

            uint running = (uint)(vertCount + 1);
            for (int v = 0; v < vertCount; v++)
            {
                dest[v] = running;
                running += (uint)counts[v];
                counts[v] = 0;
            }
            dest[vertCount] = running;

            for (int f = 0; f < frameCount; f++)
            {
                var range = m_PackedFrameRanges[f];
                for (uint i = 0; i < range.VertexCount; i++)
                {
                    int srcOffset = (int)(range.FirstVertex + i) * BlendShapeVertexWords;
                    uint v = m_PackedPerShapeWords[srcOffset];
                    if (v >= (uint)vertCount) continue;
                    int dstOffset = (int)dest[v] + counts[v];
                    counts[v] += BlendShapeVertexWords;
                    dest[dstOffset] = (uint)f;
                    for (int w = 1; w < BlendShapeVertexWords; w++)
                        dest[dstOffset + w] = m_PackedPerShapeWords[srcOffset + w];
                }
            }
        }

        static bool HasNonZeroDelta(Vector3 dv, Vector3 dn, Vector3 dt) =>
            dv.x != 0f || dv.y != 0f || dv.z != 0f
            || dn.x != 0f || dn.y != 0f || dn.z != 0f
            || dt.x != 0f || dt.y != 0f || dt.z != 0f;

        internal void InvalidateBlendShapeBuffers()
        {
            m_BlendShapeCacheDirty = true;
            if (m_BlendShapeBuffers == null) return;
            foreach (var buffer in m_BlendShapeBuffers)
            {
                if (buffer == null) continue;
                buffer.Storage?.InvalidateMeshBuffer();
                buffer.Storage = null;
                buffer.Dirty = true;
            }
        }

        void ReleaseBlendShapeBuffers()
        {
            m_BlendShapeCacheDirty = true;
            if (m_BlendShapeBuffers != null)
                foreach (var buffer in m_BlendShapeBuffers) buffer?.Release();
            m_BlendShapeBuffers = null;
        }
    }
}

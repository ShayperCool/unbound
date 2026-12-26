using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;
using UnityEngine.Rendering;

namespace UnityEngine
{
    /// <summary>
    /// Mesh data for jobs (MeshData, MeshDataArray): a mesh's vertex streams and index buffer as raw
    /// bytes in native memory, laid out as the mesh's vertex layout says, read from meshes
    /// (AcquireReadOnlyMeshData) or written and applied to them (AllocateWritableMeshData,
    /// ApplyAndDisposeWritableMeshData). The structs hold a handle to their store, as Unity's
    /// hold a native pointer.
    /// </summary>
    public sealed partial class Mesh
    {
        internal sealed unsafe class MeshDataStore
        {
            internal VertexAttributeDescriptor[] Layout = Array.Empty<VertexAttributeDescriptor>();
            internal int VertexCount;
            internal readonly byte*[] Streams = new byte*[4];
            internal readonly int[] StreamBytes = new int[4];
            internal byte* Indices;
            internal int IndexCount;
            internal IndexFormat IndexFormat = IndexFormat.UInt16;
            internal readonly List<SubMeshDescriptor> SubMeshes = new List<SubMeshDescriptor>();
            internal readonly bool ReadOnly;
            SkinWeights? m_CopiedSkinLayout;
            MeshSkinWeightData m_CopiedPackedWeights;

            internal MeshDataStore(bool readOnly) => ReadOnly = readOnly;

            internal int Stride(int stream)
            {
                int stride = 0;
                foreach (var d in Layout) if (d.stream == stream) stride += FormatSize(d.format) * d.dimension;
                return stride;
            }

            internal int Offset(VertexAttribute attr)
            {
                foreach (var d in Layout)
                {
                    if (d.attribute != attr) continue;
                    int offset = 0;
                    foreach (var e in Layout)
                    {
                        if (e.attribute == attr) return offset;
                        if (e.stream == d.stream) offset += FormatSize(e.format) * e.dimension;
                    }
                }
                return -1;
            }

            internal bool Find(VertexAttribute attr, out VertexAttributeDescriptor d)
            {
                foreach (var e in Layout)
                    if (e.attribute == attr) { d = e; return true; }
                d = default;
                return false;
            }

            internal void SetVertexBufferParams(int vertexCount, VertexAttributeDescriptor[] attributes)
            {
                if (vertexCount < 0) throw new ArgumentException("Vertex count can not be negative", nameof(vertexCount));
                Layout = CheckLayout(attributes);
                VertexCount = vertexCount;
                for (int s = 0; s < 4; s++)
                {
                    FreeStream(s);
                    int bytes = Stride(s) * vertexCount;
                    if (bytes == 0) continue;
                    Streams[s] = (byte*)UnsafeUtility.Malloc(bytes, 16, Allocator.Persistent);
                    UnsafeUtility.MemClear(Streams[s], bytes);
                    StreamBytes[s] = bytes;
                }
            }

            internal void SetIndexBufferParams(int indexCount, IndexFormat format)
            {
                if (indexCount < 0) throw new ArgumentException("Index count can not be negative", nameof(indexCount));
                if (Indices != null) UnsafeUtility.Free(Indices, Allocator.Persistent);
                int bytes = Math.Max(1, indexCount) * (format == IndexFormat.UInt32 ? 4 : 2);
                Indices = (byte*)UnsafeUtility.Malloc(bytes, 16, Allocator.Persistent);
                UnsafeUtility.MemClear(Indices, bytes);
                IndexCount = indexCount;
                IndexFormat = format;
            }

            internal int Index(int i) => IndexFormat == IndexFormat.UInt32 ? ((int*)Indices)[i] : ((ushort*)Indices)[i];

            void FreeStream(int s)
            {
                if (Streams[s] != null) UnsafeUtility.Free(Streams[s], Allocator.Persistent);
                Streams[s] = null;
                StreamBytes[s] = 0;
            }

            internal void Free()
            {
                for (int s = 0; s < 4; s++) FreeStream(s);
                if (Indices != null) UnsafeUtility.Free(Indices, Allocator.Persistent);
                Indices = null;
                IndexCount = 0;
            }

            /// <summary>A mesh's data in its current layout.</summary>
            internal static MeshDataStore Of(Mesh mesh, bool readOnly)
            {
                var store = new MeshDataStore(readOnly);
                store.Update(mesh);
                if (!readOnly)
                {
                    store.m_CopiedSkinLayout = mesh.CurrentSkinWeightLayout;
                    if (mesh.RuntimeSkinWeights is { IsPacked: true } packed)
                        store.m_CopiedPackedWeights = packed;
                }
                return store;
            }

            /// <summary>Reuses the packed layout and native allocations when a mesh's shape is
            /// unchanged. Both mesh-data snapshots and GPU buffer uploads use this packer.</summary>
            internal void Update(Mesh mesh, bool updateVertices = true, bool updateIndices = true)
            {
                mesh.EnsureModelLoaded();
                if (mesh.m_CpuDataReleased)
                    throw new InvalidOperationException(Mesh.NotReadable("MeshData", mesh.name));
                Span<VertexAttributeDescriptor> attributes = stackalloc VertexAttributeDescriptor[MaxVertexAttributes];
                int count = mesh.FillLayout(attributes);
                bool layoutChanged = !attributes.Slice(0, count).SequenceEqual(Layout);
                if (layoutChanged) Layout = attributes.Slice(0, count).ToArray();
                int newVertexCount = mesh.vertexCount;
                bool countChanged = VertexCount != newVertexCount;
                VertexCount = newVertexCount;

                Span<int> streamStrides = stackalloc int[4];
                Span<int> attrOffsets = stackalloc int[MaxVertexAttributes];
                for (int a = 0; a < Layout.Length; a++)
                {
                    var d = Layout[a];
                    attrOffsets[a] = streamStrides[d.stream];
                    streamStrides[d.stream] += FormatSize(d.format) * d.dimension;
                }

                bool reallocatedStreams = false;
                for (int stream = 0; stream < 4; stream++)
                {
                    int bytes = streamStrides[stream] * VertexCount;
                    if (bytes == StreamBytes[stream]) continue;
                    FreeStream(stream);
                    reallocatedStreams = true;
                    if (bytes == 0) continue;
                    Streams[stream] = (byte*)UnsafeUtility.Malloc(bytes, 16, Allocator.Persistent);
                    StreamBytes[stream] = bytes;
                }

                if ((updateVertices || layoutChanged || countChanged || reallocatedStreams) && VertexCount > 0)
                {
                    for (int a = 0; a < Layout.Length; a++)
                    {
                        var d = Layout[a];
                        int stride = streamStrides[d.stream];
                        int width = FormatSize(d.format) * d.dimension;
                        byte* dstBase = Streams[d.stream] + attrOffsets[a];
                        var raw = mesh.GetPackedChannel(d.attribute);
                        if (raw != null && raw.Descriptor.format == d.format && raw.Descriptor.dimension == d.dimension && raw.Count >= VertexCount)
                        {
                            fixed (byte* srcBase = raw.Bytes)
                            {
                                if (stride == width)
                                {
                                    long totalBytes = (long)VertexCount * width;
                                    Buffer.MemoryCopy(srcBase, dstBase, totalBytes, totalBytes);
                                }
                                else
                                {
                                    byte* src = srcBase;
                                    byte* dst = dstBase;
                                    for (int v = 0; v < VertexCount; v++, src += width, dst += stride)
                                        Buffer.MemoryCopy(src, dst, width, width);
                                }
                            }
                            continue;
                        }

                        if (IsLosslessDirectAttribute(d))
                        {
                            switch (d.attribute)
                            {
                                case VertexAttribute.Position:
                                    fixed (Vector3* src = mesh.m_Vertices)
                                    {
                                        if (stride == 12)
                                            Buffer.MemoryCopy(src, dstBase, (long)VertexCount * 12, (long)VertexCount * 12);
                                        else
                                        {
                                            byte* dst = dstBase;
                                            for (int v = 0; v < VertexCount; v++, dst += stride) *(Vector3*)dst = src[v];
                                        }
                                    }
                                    continue;
                                case VertexAttribute.Normal:
                                    fixed (Vector3* src = mesh.m_Normals)
                                    {
                                        if (stride == 12)
                                            Buffer.MemoryCopy(src, dstBase, (long)VertexCount * 12, (long)VertexCount * 12);
                                        else
                                        {
                                            byte* dst = dstBase;
                                            for (int v = 0; v < VertexCount; v++, dst += stride) *(Vector3*)dst = src[v];
                                        }
                                    }
                                    continue;
                                case VertexAttribute.Tangent:
                                    fixed (Vector4* src = mesh.m_Tangents)
                                    {
                                        if (stride == 16)
                                            Buffer.MemoryCopy(src, dstBase, (long)VertexCount * 16, (long)VertexCount * 16);
                                        else
                                        {
                                            byte* dst = dstBase;
                                            for (int v = 0; v < VertexCount; v++, dst += stride) *(Vector4*)dst = src[v];
                                        }
                                    }
                                    continue;
                                case VertexAttribute.Color:
                                    fixed (Color32* src = mesh.m_Colors)
                                    {
                                        if (stride == 4)
                                            Buffer.MemoryCopy(src, dstBase, (long)VertexCount * 4, (long)VertexCount * 4);
                                        else
                                        {
                                            byte* dst = dstBase;
                                            for (int v = 0; v < VertexCount; v++, dst += stride) *(Color32*)dst = src[v];
                                        }
                                    }
                                    continue;
                                default:
                                {
                                    int uvCh = (int)d.attribute - (int)VertexAttribute.TexCoord0;
                                    fixed (Vector4* src = mesh.m_UVs[uvCh])
                                    {
                                        if (d.dimension == 4 && stride == 16)
                                        {
                                            Buffer.MemoryCopy(src, dstBase, (long)VertexCount * 16, (long)VertexCount * 16);
                                        }
                                        else
                                        {
                                            byte* dst = dstBase;
                                            switch (d.dimension)
                                            {
                                                case 2:
                                                    for (int v = 0; v < VertexCount; v++, dst += stride)
                                                    {
                                                        var u = src[v];
                                                        *(Vector2*)dst = new Vector2(u.x, u.y);
                                                    }
                                                    break;
                                                case 3:
                                                    for (int v = 0; v < VertexCount; v++, dst += stride)
                                                    {
                                                        var u = src[v];
                                                        *(Vector3*)dst = new Vector3(u.x, u.y, u.z);
                                                    }
                                                    break;
                                                case 4:
                                                    for (int v = 0; v < VertexCount; v++, dst += stride) *(Vector4*)dst = src[v];
                                                    break;
                                                default:
                                                    for (int v = 0; v < VertexCount; v++, dst += stride) *(float*)dst = src[v].x;
                                                    break;
                                            }
                                        }
                                    }
                                    continue;
                                }
                            }
                        }

                        byte* fallbackDst = dstBase;
                        for (int v = 0; v < VertexCount; v++, fallbackDst += stride)
                            mesh.PackAttribute(d, v, new Span<byte>(fallbackDst, width));
                    }
                }

                if (updateIndices || Indices == null || IndexFormat != mesh.indexFormat)
                {
                    var buffer = mesh.IndexBuffer();
                    if (Indices == null || IndexCount != buffer.Length || IndexFormat != mesh.indexFormat)
                        SetIndexBufferParams(buffer.Length, mesh.indexFormat);
                    if (buffer.Length > 0)
                    {
                        fixed (int* src = buffer)
                        {
                            if (IndexFormat == IndexFormat.UInt32)
                            {
                                long totalBytes = (long)buffer.Length * 4;
                                Buffer.MemoryCopy(src, Indices, totalBytes, totalBytes);
                            }
                            else
                            {
                                ushort* dst = (ushort*)Indices;
                                for (int i = 0; i < buffer.Length; i++) dst[i] = (ushort)src[i];
                            }
                        }
                    }
                    SubMeshes.Clear();
                    for (int submesh = 0; submesh < mesh.subMeshCount; submesh++) SubMeshes.Add(mesh.GetSubMesh(submesh));
                }
            }

            /// <summary>Writes the data into a mesh.</summary>
            internal void ApplyTo(Mesh mesh, MeshUpdateFlags flags)
            {
                // In Unity 6000.0 the destination keeps its typed query data across a mesh-data
                // replacement. The active layout still determines whether getters expose it.
                bool copiedUnlimited = m_CopiedSkinLayout == SkinWeights.Unlimited;
                // Applying mesh data leaves buffers that were already requested available.
                mesh.DropRuntimeBoneWeights(keepBuffers: true, keepQueries: Compat.RenderingMeasured);
                mesh.m_BoneWeights = null;
                mesh.SetVertexBufferParamsInternal(VertexCount, Layout, keepBoneWeightBuffers: true);
                for (int s = 0; s < 4; s++)
                    if (StreamBytes[s] > 0) mesh.WriteVertices(new ReadOnlySpan<byte>(Streams[s], StreamBytes[s]), 0, s);
                if (copiedUnlimited)
                    mesh.RestorePackedSkinWeights(m_CopiedPackedWeights, SkinWeights.Unlimited);
                mesh.SetIndexBufferParams(IndexCount, IndexFormat);
                if (IndexCount > 0)
                    mesh.WriteIndices(new ReadOnlySpan<byte>(Indices, IndexCount * (IndexFormat == IndexFormat.UInt32 ? 4 : 2)), 0, flags | MeshUpdateFlags.DontValidateIndices);
                mesh.subMeshCount = SubMeshes.Count;
                for (int i = 0; i < SubMeshes.Count; i++) mesh.SetSubMesh(i, SubMeshes[i], flags);
            }
        }

        static unsafe void Write(byte* p, VertexAttributeFormat format, float f, int n)
        {
            switch (format)
            {
                case VertexAttributeFormat.Float32: *(float*)p = f; break;
                case VertexAttributeFormat.Float16: *(Half*)p = (Half)f; break;
                case VertexAttributeFormat.UNorm8: *p = (byte)Math.Round(Mathf.Clamp01(f) * 255f); break;
                case VertexAttributeFormat.SNorm8: *(sbyte*)p = (sbyte)Math.Round(Mathf.Clamp(f, -1f, 1f) * 127f); break;
                case VertexAttributeFormat.UNorm16: *(ushort*)p = (ushort)Math.Round(Mathf.Clamp01(f) * 65535f); break;
                case VertexAttributeFormat.SNorm16: *(short*)p = (short)Math.Round(Mathf.Clamp(f, -1f, 1f) * 32767f); break;
                case VertexAttributeFormat.UInt8: *p = (byte)n; break;
                case VertexAttributeFormat.SInt8: *(sbyte*)p = (sbyte)n; break;
                case VertexAttributeFormat.UInt16: *(ushort*)p = (ushort)n; break;
                case VertexAttributeFormat.SInt16: *(short*)p = (short)n; break;
                case VertexAttributeFormat.UInt32: *(uint*)p = (uint)n; break;
                default: *(int*)p = n; break;
            }
        }

        /// <summary>A vertex's attribute as floats and integers (missing components: 0, w 1).</summary>
        void ReadChannel(VertexAttribute attr, int v, out Vector4 f, out (int, int, int, int) n4)
        {
            f = new Vector4(0f, 0f, 0f, 1f);
            n4 = default;
            switch (attr)
            {
                case VertexAttribute.Position: { var p = m_Vertices[v]; f = new Vector4(p.x, p.y, p.z, 1f); break; }
                case VertexAttribute.Normal: { var p = m_Normals[v]; f = new Vector4(p.x, p.y, p.z, 0f); break; }
                case VertexAttribute.Tangent: f = m_Tangents[v]; break;
                case VertexAttribute.Color: { Color c = m_Colors[v]; f = new Vector4(c.r, c.g, c.b, c.a); break; }
                case VertexAttribute.BlendWeight: { var b = FixedSkinningWeights[v]; f = new Vector4(b.weight0, b.weight1, b.weight2, b.weight3); break; }
                case VertexAttribute.BlendIndices: { var b = FixedSkinningWeights[v]; n4 = (b.boneIndex0, b.boneIndex1, b.boneIndex2, b.boneIndex3); f = new Vector4(n4.Item1, n4.Item2, n4.Item3, n4.Item4); return; }
                default: f = m_UVs[(int)attr - (int)VertexAttribute.TexCoord0][v]; break;
            }
            n4 = ((int)f.x, (int)f.y, (int)f.z, (int)f.w);
        }

        /// <summary>One mesh of a MeshDataArray. It and the arrays it returns share the array's
        /// safety handle, so a job's access to the array (read-only, or a parallel-for slice)
        /// governs them (matches the Unity 6000.0.71f1 Editor, tests/projects/meshdatajobs).</summary>
        public unsafe partial struct MeshData
        {
            [NativeDisableUnsafePtrRestriction] internal IntPtr m_Ptr;
            internal AtomicSafetyHandle m_Safety;

            internal MeshDataStore Store
            {
                get
                {
                    AtomicSafetyHandle.CheckReadAndThrow(m_Safety);
                    if (m_Ptr == IntPtr.Zero) throw new InvalidOperationException("The MeshData is not valid (its MeshDataArray was disposed or never made).");
                    return (MeshDataStore)GCHandle.FromIntPtr(m_Ptr).Target;
                }
            }

            MeshDataStore Writable
            {
                get
                {
                    AtomicSafetyHandle.CheckWriteAndThrow(m_Safety);
                    var store = (MeshDataStore)GCHandle.FromIntPtr(m_Ptr).Target;
                    // The read-only view refuses first; this holds without safety checks.
                    if (store.ReadOnly) throw new InvalidOperationException("Not allowed to modify MeshData from Mesh.AcquireReadOnlyMeshData");
                    return store;
                }
            }

            public int vertexCount => Store.VertexCount;

            public int vertexBufferCount
            {
                get
                {
                    var store = Store;
                    if (store.VertexCount == 0) return 0;
                    int count = 0;
                    foreach (var d in store.Layout) count = Math.Max(count, d.stream + 1);
                    return count;
                }
            }

            public int GetVertexBufferStride(int stream) => Store.Stride(stream);
            public bool HasVertexAttribute(VertexAttribute attr) => Store.Find(attr, out _);
            public int GetVertexAttributeDimension(VertexAttribute attr) => Store.Find(attr, out var d) ? d.dimension : 0;
            public VertexAttributeFormat GetVertexAttributeFormat(VertexAttribute attr) => Store.Find(attr, out var d) ? d.format : VertexAttributeFormat.Float32;
            public int GetVertexAttributeStream(VertexAttribute attr) => Store.Find(attr, out var d) ? d.stream : -1;
            public int GetVertexAttributeOffset(VertexAttribute attr) => Store.Offset(attr);

            /// <summary>An attribute of every vertex, each component read as a float.</summary>
            void Read<T>(VertexAttribute attr, NativeArray<T> output, Func<Vector4, T> make) where T : struct
            {
                var store = Store;
                if (output.Length < store.VertexCount)
                    throw new InvalidOperationException($"Not enough space in output buffer (need {store.VertexCount}, has {output.Length})");
                if (!store.Find(attr, out var d))
                {
                    var fallback = make(new Vector4(0f, 0f, 0f, attr == VertexAttribute.Color ? 1f : 0f));
                    for (int v = 0; v < store.VertexCount; v++) output[v] = fallback;
                    return;
                }
                int size = FormatSize(d.format), stride = store.Stride(d.stream), offset = store.Offset(attr);
                int dim = d.dimension;
                var fmt = d.format;
                float defaultW = attr == VertexAttribute.Color ? 1f : 0f;
                byte* streamBase = store.Streams[d.stream] + offset;
                for (int v = 0; v < store.VertexCount; v++)
                {
                    float f0 = 0f, f1 = 0f, f2 = 0f, f3 = defaultW;
                    byte* at = streamBase + (long)v * stride;
                    if (dim > 0) f0 = Mesh.Read(new ReadOnlySpan<byte>(at, size), fmt).Item1;
                    if (dim > 1) f1 = Mesh.Read(new ReadOnlySpan<byte>(at + size, size), fmt).Item1;
                    if (dim > 2) f2 = Mesh.Read(new ReadOnlySpan<byte>(at + 2 * size, size), fmt).Item1;
                    if (dim > 3) f3 = Mesh.Read(new ReadOnlySpan<byte>(at + 3 * size, size), fmt).Item1;
                    output[v] = make(new Vector4(f0, f1, f2, f3));
                }
            }

            public void GetVertices(NativeArray<Vector3> outVertices) => Read(VertexAttribute.Position, outVertices, static f => new Vector3(f.x, f.y, f.z));
            public void GetNormals(NativeArray<Vector3> outNormals) => Read(VertexAttribute.Normal, outNormals, static f => new Vector3(f.x, f.y, f.z));
            public void GetTangents(NativeArray<Vector4> outTangents) => Read(VertexAttribute.Tangent, outTangents, static f => f);
            public void GetColors(NativeArray<Color> outColors) => Read(VertexAttribute.Color, outColors, static f => new Color(f.x, f.y, f.z, f.w));
            public void GetColors(NativeArray<Color32> outColors) => Read(VertexAttribute.Color, outColors, static f => (Color32)new Color(f.x, f.y, f.z, f.w));
            public void GetUVs(int channel, NativeArray<Vector2> outUVs) => Read(UV(channel), outUVs, static f => new Vector2(f.x, f.y));
            public void GetUVs(int channel, NativeArray<Vector3> outUVs) => Read(UV(channel), outUVs, static f => new Vector3(f.x, f.y, f.z));
            public void GetUVs(int channel, NativeArray<Vector4> outUVs) => Read(UV(channel), outUVs, static f => f);

            static VertexAttribute UV(int channel)
            {
                if (channel < 0 || channel > 7) throw new ArgumentOutOfRangeException(nameof(channel), channel, "The uv index is invalid. Must be in the range 0 to 7.");
                return VertexAttribute.TexCoord0 + channel;
            }

            /// <summary>A stream's bytes as an array of <typeparamref name="T"/> (no copy).</summary>
            public NativeArray<T> GetVertexData<T>(int stream = 0) where T : struct
            {
                var store = Store;
                if (stream < 0 || stream > 3) throw new ArgumentOutOfRangeException(nameof(stream), $"Stream {stream} is out of bounds (0 to 3)");
                int size = UnsafeUtility.SizeOf<T>();
                int length = store.StreamBytes[stream] / size;
                var array = NativeArrayUnsafeUtility.ConvertExistingDataToNativeArray<T>(store.Streams[stream], length, Allocator.None);
                NativeArrayUnsafeUtility.SetAtomicSafetyHandle(ref array, m_Safety);
                return array;
            }

            public void SetVertexBufferParams(int vertexCount, params VertexAttributeDescriptor[] attributes)
            {
                if (attributes == null) throw new ArgumentNullException(nameof(attributes));
                Writable.SetVertexBufferParams(vertexCount, attributes);
            }

            public void SetVertexBufferParams(int vertexCount, NativeArray<VertexAttributeDescriptor> attributes) =>
                Writable.SetVertexBufferParams(vertexCount, attributes.ToArray());

            public void SetIndexBufferParams(int indexCount, IndexFormat format) => Writable.SetIndexBufferParams(indexCount, format);

            public IndexFormat indexFormat => Store.IndexFormat;

            public NativeArray<T> GetIndexData<T>() where T : struct
            {
                var store = Store;
                int bytes = store.IndexCount * (store.IndexFormat == IndexFormat.UInt32 ? 4 : 2);
                var array = NativeArrayUnsafeUtility.ConvertExistingDataToNativeArray<T>(store.Indices, bytes / UnsafeUtility.SizeOf<T>(), Allocator.None);
                NativeArrayUnsafeUtility.SetAtomicSafetyHandle(ref array, m_Safety);
                return array;
            }

            public void GetIndices(NativeArray<ushort> outIndices, int submesh, bool applyBaseVertex = true)
            {
                var (start, count, baseVertex) = Range(submesh, outIndices.Length, applyBaseVertex);
                for (int i = 0; i < count; i++) outIndices[i] = (ushort)(Store.Index(start + i) + baseVertex);
            }

            public void GetIndices(NativeArray<int> outIndices, int submesh, bool applyBaseVertex = true)
            {
                var (start, count, baseVertex) = Range(submesh, outIndices.Length, applyBaseVertex);
                for (int i = 0; i < count; i++) outIndices[i] = Store.Index(start + i) + baseVertex;
            }

            (int, int, int) Range(int submesh, int space, bool applyBaseVertex)
            {
                var d = GetSubMesh(submesh);
                if (space < d.indexCount) throw new InvalidOperationException($"Not enough space in output buffer (need {d.indexCount}, has {space})");
                return (d.indexStart, d.indexCount, applyBaseVertex ? d.baseVertex : 0);
            }

            public int subMeshCount
            {
                get => Store.SubMeshes.Count;
                set
                {
                    var list = Writable.SubMeshes;
                    if (value < 0) throw new ArgumentException("subMeshCount can't be set to negative value");
                    while (list.Count < value) list.Add(new SubMeshDescriptor(0, 0));
                    while (list.Count > value) list.RemoveAt(list.Count - 1);
                }
            }

            public SubMeshDescriptor GetSubMesh(int index)
            {
                var list = Store.SubMeshes;
                if (index < 0 || index >= list.Count)
                    throw new IndexOutOfRangeException($"Specified sub mesh ({index}) is out of range. Must be greater or equal to 0 and less than subMeshCount ({list.Count}).");
                return list[index];
            }

            /// <summary>A submesh: its range of the index buffer, with its bounds and vertex range
            /// computed unless <see cref="MeshUpdateFlags.DontRecalculateBounds"/> says to take them.</summary>
            public void SetSubMesh(int index, SubMeshDescriptor desc, MeshUpdateFlags flags = MeshUpdateFlags.Default)
            {
                var store = Writable;
                if (index < 0 || index >= store.SubMeshes.Count)
                    throw new IndexOutOfRangeException($"Specified sub mesh ({index}) is out of range. Must be greater or equal to 0 and less than subMeshCount ({store.SubMeshes.Count}).");
                if (desc.indexStart < 0 || desc.indexCount < 0 || desc.indexStart + desc.indexCount > store.IndexCount)
                    throw new ArgumentException($"Bad SubMesh index start/count (start:{desc.indexStart} count:{desc.indexCount} buffer:{store.IndexCount})");
                if ((flags & MeshUpdateFlags.DontRecalculateBounds) == 0 && store.Find(VertexAttribute.Position, out var position))
                {
                    int min = int.MaxValue, max = int.MinValue;
                    Vector3 lo = Vector3.positiveInfinity, hi = Vector3.negativeInfinity;
                    int size = FormatSize(position.format), stride = store.Stride(position.stream), offset = store.Offset(VertexAttribute.Position);
                    for (int i = 0; i < desc.indexCount; i++)
                    {
                        int v = store.Index(desc.indexStart + i) + desc.baseVertex;
                        if (v < 0 || v >= store.VertexCount) continue;
                        min = Math.Min(min, v);
                        max = Math.Max(max, v);
                        byte* at = store.Streams[position.stream] + v * stride + offset;
                        var p = Vector3.zero;
                        for (int c = 0; c < Math.Min(3, position.dimension); c++) p[c] = Mesh.Read(new ReadOnlySpan<byte>(at + c * size, size), position.format).Item1;
                        lo = Vector3.Min(lo, p);
                        hi = Vector3.Max(hi, p);
                    }
                    if (min <= max)
                    {
                        desc.bounds = Mesh.BoundsOf(lo, hi);
                        desc.firstVertex = min;
                        desc.vertexCount = max - min + 1;
                    }
                }
                store.SubMeshes[index] = desc;
            }
        }

        /// <summary>A native container of mesh data: a parallel-for job may only index its own
        /// element, and the array's safety handle is checked and released with it (matches the
        /// Unity 6000.0.71f1 Editor, tests/projects/meshdatajobs).</summary>
        [NativeContainer]
        [NativeContainerSupportsMinMaxWriteRestriction]
        public unsafe partial struct MeshDataArray : IDisposable
        {
            [NativeDisableUnsafePtrRestriction] internal IntPtr* m_Ptrs;
            internal int m_Length;
            internal int m_MinIndex;
            internal int m_MaxIndex;
            AtomicSafetyHandle m_Safety;

            public int Length => m_Length;

            public MeshData this[int index]
            {
                get
                {
                    if (index < m_MinIndex || index > m_MaxIndex) FailOutOfRangeError(index);
                    AtomicSafetyHandle.CheckReadAndThrow(m_Safety);
                    return new MeshData { m_Ptr = m_Ptrs[index], m_Safety = m_Safety };
                }
            }

            void FailOutOfRangeError(int index)
            {
                if (index < Length && (m_MinIndex != 0 || m_MaxIndex != Length - 1))
                    throw new IndexOutOfRangeException($"Index {index} is out of restricted IJobParallelFor range [{m_MinIndex}...{m_MaxIndex}] in MeshDataArray.\n" +
                        "You can only access the element at the job index, unless [NativeDisableParallelForRestriction] is used on the variable.");
                throw new IndexOutOfRangeException($"Index {index} is out of range of '{Length}' Length.");
            }

            /// <summary>Data acquired from meshes without a copy is read-only through its handle's
            /// secondary version.</summary>
            void Allocate(int count, bool readOnly)
            {
                m_Length = count;
                m_MinIndex = 0;
                m_MaxIndex = count - 1;
                m_Ptrs = (IntPtr*)UnsafeUtility.Malloc(Math.Max(1, count) * (long)sizeof(IntPtr), 16, Allocator.Persistent);
                AtomicSafetyHandle.CreateHandle(out m_Safety, Allocator.TempJob);
                if (readOnly)
                {
                    AtomicSafetyHandle.SetAllowSecondaryVersionWriting(m_Safety, false);
                    AtomicSafetyHandle.UseSecondaryVersion(ref m_Safety);
                }
            }

            internal MeshDataArray(int meshesCount)
            {
                if (meshesCount < 0) throw new InvalidOperationException($"Mesh count can not be negative (was {meshesCount})");
                m_Ptrs = null;
                m_Length = m_MinIndex = m_MaxIndex = 0;
                Allocate(meshesCount, false);
                for (int i = 0; i < meshesCount; i++) m_Ptrs[i] = GCHandle.ToIntPtr(GCHandle.Alloc(new MeshDataStore(false)));
            }

            internal MeshDataArray(Mesh mesh, bool checkReadWrite = true, bool createAsCopy = false)
                : this(new[] { mesh ?? throw new ArgumentNullException(nameof(mesh)) }, 1, checkReadWrite, createAsCopy) { }

            internal MeshDataArray(Mesh[] meshes, int meshesCount, bool checkReadWrite = true, bool createAsCopy = false)
            {
                if (meshes == null) throw new ArgumentNullException(nameof(meshes));
                if (meshes.Length < meshesCount) throw new InvalidOperationException($"Meshes array size ({meshes.Length}) is smaller than meshes count ({meshesCount})");
                m_Ptrs = null;
                m_Length = m_MinIndex = m_MaxIndex = 0;
                for (int i = 0; i < meshesCount; i++)
                {
                    if (meshes[i] == null) throw new ArgumentNullException(nameof(meshes), $"Mesh at index {i} is null");
                    if (checkReadWrite && !meshes[i].isReadable) throw new InvalidOperationException(Mesh.NotReadable("vertex data", meshes[i].name));
                }
                Allocate(meshesCount, !createAsCopy);
                for (int i = 0; i < meshesCount; i++)
                    m_Ptrs[i] = GCHandle.ToIntPtr(GCHandle.Alloc(MeshDataStore.Of(meshes[i], !createAsCopy)));
            }

            public void Dispose()
            {
                AtomicSafetyHandle.DisposeHandle(ref m_Safety);
                if (m_Ptrs == null) return;
                for (int i = 0; i < m_Length; i++)
                {
                    var handle = GCHandle.FromIntPtr(m_Ptrs[i]);
                    ((MeshDataStore)handle.Target).Free();
                    handle.Free();
                }
                UnsafeUtility.Free(m_Ptrs, Allocator.Persistent);
                m_Ptrs = null;
                m_Length = 0;
            }

            internal void ApplyToMeshAndDispose(Mesh mesh, MeshUpdateFlags flags) => ApplyToMeshesAndDispose(new[] { mesh }, flags);

            internal void ApplyToMeshesAndDispose(Mesh[] meshes, MeshUpdateFlags flags)
            {
                if (m_Ptrs == null) throw new ObjectDisposedException("MeshDataArray", "The MeshDataArray has been disposed.");
                if (meshes == null) throw new ArgumentNullException(nameof(meshes));
                if (meshes.Length != m_Length) throw new InvalidOperationException($"{m_Length} mesh data elements were written, but {meshes.Length} meshes are being set");
                for (int i = 0; i < m_Length; i++)
                {
                    if (meshes[i] == null) throw new ArgumentNullException(nameof(meshes), $"Mesh at index {i} is null");
                    var store = (MeshDataStore)GCHandle.FromIntPtr(m_Ptrs[i]).Target;
                    if (store.ReadOnly) throw new InvalidOperationException("MeshDataArray acquired with Mesh.AcquireReadOnlyMeshData cannot be applied to meshes");
                    store.ApplyTo(meshes[i], flags);
                }
                Dispose();
            }
        }

        public static MeshDataArray AcquireReadOnlyMeshData(Mesh mesh) => new MeshDataArray(mesh);
        public static MeshDataArray AcquireReadOnlyMeshData(Mesh[] meshes) => new MeshDataArray(meshes ?? throw new ArgumentNullException(nameof(meshes)), meshes.Length);
        public static MeshDataArray AcquireReadOnlyMeshData(List<Mesh> meshes) => AcquireReadOnlyMeshData(meshes?.ToArray());

        public static MeshDataArray AllocateWritableMeshData(int meshCount) => new MeshDataArray(meshCount);
        /// <summary>Writable data initialized with the meshes' data.</summary>
        public static MeshDataArray AllocateWritableMeshData(Mesh mesh) => new MeshDataArray(mesh, false, true);
        public static MeshDataArray AllocateWritableMeshData(Mesh[] meshes) => new MeshDataArray(meshes ?? throw new ArgumentNullException(nameof(meshes)), meshes.Length, false, true);
        public static MeshDataArray AllocateWritableMeshData(List<Mesh> meshes) => AllocateWritableMeshData(meshes?.ToArray());

        public static void ApplyAndDisposeWritableMeshData(MeshDataArray data, Mesh mesh, MeshUpdateFlags flags = MeshUpdateFlags.Default)
        {
            if (mesh == null) throw new ArgumentNullException(nameof(mesh), "Mesh is null");
            if (data.Length != 1) throw new InvalidOperationException($"{data.Length} mesh data elements were written, but 1 mesh is being set");
            data.ApplyToMeshAndDispose(mesh, flags);
        }

        public static void ApplyAndDisposeWritableMeshData(MeshDataArray data, Mesh[] meshes, MeshUpdateFlags flags = MeshUpdateFlags.Default) =>
            data.ApplyToMeshesAndDispose(meshes, flags);

        public static void ApplyAndDisposeWritableMeshData(MeshDataArray data, List<Mesh> meshes, MeshUpdateFlags flags = MeshUpdateFlags.Default) =>
            data.ApplyToMeshesAndDispose(meshes?.ToArray(), flags);
    }
}

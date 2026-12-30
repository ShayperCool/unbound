using System;
using UnityEngine.Rendering;

namespace UnityEngine
{
    public sealed partial class Mesh
    {
        // Keep exact channel bytes independently of stream placement. The renderer's decoded
        // channels cannot represent every vertex format (for example HDR colors or UInt32 UVs).
        sealed class PackedChannel
        {
            internal VertexAttributeDescriptor Descriptor;
            internal byte[] Bytes;
            internal int Count;
        }

        PackedChannel[] m_PackedChannels;
        PackedChannel m_CachedFloatColorChannel;
        byte[] m_CachedFloatColorBytes;

        internal bool HasPackedRenderChannels()
        {
            if (m_PackedChannels == null) return false;
            for (int i = 0; i <= (int)VertexAttribute.TexCoord7 && i < m_PackedChannels.Length; i++)
                if (m_PackedChannels[i]?.Bytes != null) return true;
            return false;
        }

        void StashFloatColorBytes(PackedChannel color)
        {
            if (color != null && color.Descriptor.format == VertexAttributeFormat.Float32 && color.Descriptor.dimension == 4 && color.Bytes != null && color.Bytes.Length > 0)
                m_CachedFloatColorBytes = color.Bytes;
        }

        void StashFloatColorChannel(PackedChannel color)
        {
            if (color == null) return;
            m_CachedFloatColorChannel = color;
            StashFloatColorBytes(color);
        }

        void ClearPackedChannels(bool keepLayout)
        {
            if (m_PackedChannels == null) return;
            var color = m_PackedChannels[(int)VertexAttribute.Color];
            if (!keepLayout)
            {
                StashFloatColorChannel(color);
                Array.Clear(m_PackedChannels);
                return;
            }
            // Keep the live PackedChannel instance for layout metadata, stashing only its detached bytes.
            StashFloatColorBytes(color);
            // Retain format metadata without retaining data or freezing the default layout.
            foreach (var channel in m_PackedChannels)
                if (channel != null)
                {
                    channel.Count = 0;
                    channel.Bytes = Array.Empty<byte>();
                }
        }

        void InvalidatePackedChannel(VertexAttribute attribute)
        {
            if (m_PackedChannels == null) return;
            if (attribute == VertexAttribute.Color) StashFloatColorChannel(m_PackedChannels[(int)attribute]);
            m_PackedChannels[(int)attribute] = null;
        }

        /// <summary>Remaps every populated packed vertex channel (except <paramref name="exclude"/>)
        /// by <paramref name="srcVertex"/> when vertices are split, preserving HDR colors and other
        /// custom vertex formats.</summary>
        void RemapPackedChannels(System.Collections.Generic.List<int> srcVertex, int oldCount, VertexAttribute exclude)
        {
            if (m_PackedChannels == null) return;
            int newCount = srcVertex.Count;
            for (int i = 0; i < m_PackedChannels.Length; i++)
            {
                if (i == (int)exclude) { m_PackedChannels[i] = null; continue; }
                var channel = m_PackedChannels[i];
                if (channel == null) continue;
                if (channel.Count != oldCount) { m_PackedChannels[i] = null; continue; }
                int width = FormatSize(channel.Descriptor.format) * channel.Descriptor.dimension;
                if (width <= 0 || channel.Bytes == null || channel.Bytes.Length < oldCount * width)
                {
                    m_PackedChannels[i] = null;
                    continue;
                }
                var dst = new byte[newCount * width];
                for (int v = 0; v < newCount; v++)
                    Buffer.BlockCopy(channel.Bytes, srcVertex[v] * width, dst, v * width, width);
                channel.Bytes = dst;
                channel.Count = newCount;
            }
        }

        void ResizePackedChannels(int count, VertexAttributeDescriptor[] layout = null)
        {
            if (m_PackedChannels == null) return;
            for (int i = 0; i < m_PackedChannels.Length; i++)
            {
                var channel = m_PackedChannels[i];
                if (channel == null) continue;
                if (layout != null)
                {
                    bool present = false;
                    foreach (var d in layout)
                        if ((int)d.attribute == i && d.format == channel.Descriptor.format && d.dimension == channel.Descriptor.dimension)
                            present = true;
                    if (!present) { m_PackedChannels[i] = null; continue; }
                }
                channel.Count = Math.Min(channel.Count, count);
            }
        }

        internal uint OverrideVertexChannels(Mesh source)
        {
            EnsureModelLoaded();
            source.EnsureModelLoaded();
            m_BorrowedChannels = true;
            uint mask = 0;
            int count = vertexCount;
            void Keep(VertexAttribute attribute) { mask |= 1u << (int)attribute; CopyPackedChannelFrom(source,attribute); }
            if (source.HasVertexAttribute(VertexAttribute.Position) && source.vertexCount == count) { m_Vertices = source.m_Vertices; Keep(VertexAttribute.Position); }
            if (source.m_Normals != null && source.m_Normals.Length == count) { m_Normals = source.m_Normals; Keep(VertexAttribute.Normal); }
            if (source.m_Tangents != null && source.m_Tangents.Length == count) { m_Tangents = source.m_Tangents; Keep(VertexAttribute.Tangent); }
            if (source.m_Colors != null && source.m_Colors.Length == count) { m_Colors = source.m_Colors; Keep(VertexAttribute.Color); }
            for (int channel=0;channel<8;channel++)
                if (source.m_UVs[channel] != null && source.m_UVs[channel].Length == count)
                {
                    m_UVs[channel] = source.m_UVs[channel]; m_UVDimensions[channel] = source.m_UVDimensions[channel];
                    Keep(VertexAttribute.TexCoord0 + channel);
                }
            // Missing primary UV inputs inherit the nearest lower channel of the merged layout.
            for (int channel=0;channel<4;channel++)
                for (int lower=channel;lower>=0;lower--)
                    if (m_UVs[lower] != null)
                    {
                        if ((mask & (1u << ((int)VertexAttribute.TexCoord0 + lower))) != 0) mask |= 1u << ((int)VertexAttribute.TexCoord0 + channel);
                        break;
                    }
            return mask;
        }

        /// <summary>One UV channel of <paramref name="source"/> over this mesh's (same vertex
        /// count); its attribute bit, or 0 when the source has no such channel.</summary>
        internal uint OverrideUVChannel(Mesh source, int channel)
        {
            EnsureModelLoaded();
            source.EnsureModelLoaded();
            if (source.m_UVs[channel] == null || source.m_UVs[channel].Length != vertexCount) return 0;
            m_BorrowedChannels = true;
            m_UVs[channel] = source.m_UVs[channel]; m_UVDimensions[channel] = source.m_UVDimensions[channel];
            CopyPackedChannelFrom(source, VertexAttribute.TexCoord0 + channel);
            return 1u << (int)(VertexAttribute.TexCoord0 + channel);
        }

        internal void CopyPackedChannelFrom(Mesh source, VertexAttribute attribute)
        {
            var channel = source.m_PackedChannels?[(int)attribute];
            if (channel == null) { InvalidatePackedChannel(attribute); return; }
            m_PackedChannels ??= new PackedChannel[MaxVertexAttributes];
            m_PackedChannels[(int)attribute] = new PackedChannel
            {
                Descriptor = channel.Descriptor, Count = channel.Count, Bytes = (byte[])channel.Bytes.Clone(),
            };
        }

        void CopyPackedChannels(Mesh source)
        {
            m_PackedChannels = null;
            if (source.m_PackedChannels == null) return;
            m_PackedChannels = new PackedChannel[MaxVertexAttributes];
            for (int i = 0; i < m_PackedChannels.Length; i++)
            {
                var channel = source.m_PackedChannels[i];
                if (channel != null) m_PackedChannels[i] = new PackedChannel
                {
                    Descriptor = channel.Descriptor, Count = channel.Count, Bytes = (byte[])channel.Bytes.Clone(),
                };
            }
        }

        internal unsafe void PackAttribute(VertexAttributeDescriptor d, int vertex, Span<byte> destination)
        {
            int size = FormatSize(d.format), width = size * d.dimension;
            var raw = m_PackedChannels?[(int)d.attribute];
            if (raw != null && raw.Descriptor.format == d.format && raw.Descriptor.dimension == d.dimension && vertex < raw.Count)
            {
                raw.Bytes.AsSpan(vertex * width, width).CopyTo(destination);
                return;
            }
            ReadChannel(d.attribute, vertex, out var f, out var n);
            if (d.attribute == VertexAttribute.BlendWeight && d.format == VertexAttributeFormat.UNorm16 && RuntimeSkinWeights != null)
                f = MeshSkinWeightData.QuantizedVertexWeights(f);
            fixed (byte* at = destination)
                for (int c = 0; c < d.dimension; c++)
                    Write(at + c * size, d.format, f[c], c switch {0 => n.Item1, 1 => n.Item2, 2 => n.Item3, _ => n.Item4});
        }

        void SetColorFormat(VertexAttributeFormat format)
        {
            if (m_Layout == null) return;
            for (int i=0;i<m_Layout.Length;i++)
                if (m_Layout[i].attribute == VertexAttribute.Color)
                    m_Layout[i] = new VertexAttributeDescriptor(VertexAttribute.Color,format,4,m_Layout[i].stream);
        }

        void KeepFloatColors(ReadOnlySpan<Color> colors)
        {
            if (m_Colors == null) return;
            m_PackedChannels ??= new PackedChannel[MaxVertexAttributes];
            var srcBytes = System.Runtime.InteropServices.MemoryMarshal.AsBytes(colors);
            var existing = m_PackedChannels[(int)VertexAttribute.Color];
            var descriptor = new VertexAttributeDescriptor(VertexAttribute.Color, VertexAttributeFormat.Float32, 4);
            byte[] bytes;
            if (existing != null && existing.Bytes != null && existing.Bytes.Length == srcBytes.Length)
            {
                bytes = existing.Bytes;
            }
            else if (m_CachedFloatColorBytes != null && m_CachedFloatColorBytes.Length == srcBytes.Length)
            {
                bytes = m_CachedFloatColorBytes;
                m_CachedFloatColorBytes = null;
            }
            else
            {
                bytes = new byte[srcBytes.Length];
            }
            srcBytes.CopyTo(bytes);
            if (existing == null)
            {
                existing = m_CachedFloatColorChannel ?? new PackedChannel();
                m_CachedFloatColorChannel = null;
                m_PackedChannels[(int)VertexAttribute.Color] = existing;
            }
            existing.Descriptor = descriptor;
            existing.Count = colors.Length;
            existing.Bytes = bytes;
            SetColorFormat(VertexAttributeFormat.Float32);
        }

        Vector4[] m_RenderColors;
        // What m_RenderColors were converted from: a copy of the colors and of the raw channel.
        // Colors are also written in place (mesh buffers, meshes that reuse their arrays), so the
        // conversion is redone when these bytes differ, not when an array is replaced.
        Color32[] m_RenderColorsFrom;
        int m_RenderColorsCount = -1;
        byte[] m_RenderColorsRawFrom;
        VertexAttributeDescriptor m_RenderColorsRawDescriptor;
        int m_RenderColorsRawCount = -1;

        internal long RenderColorsCacheBytes =>
            (m_RenderColors != null ? (long)m_RenderColors.Length * 16 : 0)
            + (m_RenderColorsFrom != null ? (long)m_RenderColorsFrom.Length * 4 : 0)
            + (m_RenderColorsRawFrom?.LongLength ?? 0);

        void ClearRenderColorsCache()
        {
            m_RenderColors = null;
            m_RenderColorsFrom = null;
            m_RenderColorsCount = -1;
            m_RenderColorsRawFrom = null;
            m_RenderColorsRawCount = -1;
        }

        // Keep floating-point and HDR vertex colors intact when uploading the draw layout.
        internal Vector4[] RenderColors()
        {
            if (m_Colors == null) return null;
            bool streaming = m_StreamVertexCount >= 0;
            int count = streaming ? Math.Min(m_StreamVertexCount, m_Colors.Length) : m_Colors.Length;
            var raw = m_PackedChannels?[(int)VertexAttribute.Color];
            if (m_RenderColors != null && RenderColorsCurrent(raw, count)) return m_RenderColors;
            if (m_RenderColors == null || (streaming ? m_RenderColors.Length < count : m_RenderColors.Length != count))
                m_RenderColors = new Vector4[streaming ? Math.Max(count, m_Colors.Length) : count];
            KeepRenderColorsSource(raw, count, streaming);
            if (raw == null)
            {
                var lut = CanvasRenderer.s_ByteToFloat;
                var cols = m_Colors;
                var dst = m_RenderColors;
                for (int vertex = 0; vertex < count; vertex++)
                {
                    var c = cols[vertex];
                    dst[vertex] = new Vector4(lut[c.r], lut[c.g], lut[c.b], lut[c.a]);
                }
            }
            else if (raw.Descriptor.format == VertexAttributeFormat.Float32 && raw.Descriptor.dimension == 4 && raw.Count >= count)
            {
                System.Runtime.InteropServices.MemoryMarshal.Cast<byte, Vector4>(raw.Bytes.AsSpan(0, count * 16))
                    .CopyTo(m_RenderColors);
            }
            else
            {
                int size = FormatSize(raw.Descriptor.format), width = size * raw.Descriptor.dimension;
                int dim = raw.Descriptor.dimension;
                var format = raw.Descriptor.format;
                for (int vertex = 0; vertex < count; vertex++)
                {
                    Vector4 color = (Color)m_Colors[vertex];
                    if (vertex < raw.Count)
                    {
                        color = new Vector4(0, 0, 0, 1);
                        for (int c = 0; c < dim; c++)
                            color[c] = Read(raw.Bytes.AsSpan(vertex * width + c * size, size), format).Item1;
                    }
                    m_RenderColors[vertex] = color;
                }
            }
            return m_RenderColors;
        }

        bool RenderColorsCurrent(PackedChannel raw, int count)
        {
            if (m_RenderColorsCount != count || m_RenderColorsFrom == null || m_RenderColorsFrom.Length < count) return false;
            if (!System.Runtime.InteropServices.MemoryMarshal.AsBytes(m_Colors.AsSpan(0, count))
                    .SequenceEqual(System.Runtime.InteropServices.MemoryMarshal.AsBytes(m_RenderColorsFrom.AsSpan(0, count))))
                return false;
            if (raw == null) return m_RenderColorsRawCount < 0;
            return m_RenderColorsRawCount == raw.Count && m_RenderColorsRawDescriptor.Equals(raw.Descriptor)
                && raw.Bytes.AsSpan().SequenceEqual(m_RenderColorsRawFrom);
        }

        void KeepRenderColorsSource(PackedChannel raw, int count, bool streaming)
        {
            if (m_RenderColorsFrom == null || (streaming ? m_RenderColorsFrom.Length < count : m_RenderColorsFrom.Length != count))
                m_RenderColorsFrom = new Color32[streaming ? Math.Max(count, m_Colors.Length) : count];
            m_Colors.AsSpan(0, count).CopyTo(m_RenderColorsFrom.AsSpan(0, count));
            m_RenderColorsCount = count;
            if (raw == null) { m_RenderColorsRawCount = -1; return; }
            if (m_RenderColorsRawFrom == null || m_RenderColorsRawFrom.Length != raw.Bytes.Length) m_RenderColorsRawFrom = new byte[raw.Bytes.Length];
            raw.Bytes.AsSpan().CopyTo(m_RenderColorsRawFrom);
            m_RenderColorsRawDescriptor = raw.Descriptor;
            m_RenderColorsRawCount = raw.Count;
        }

        PackedChannel WritablePackedChannel(VertexAttributeDescriptor d, bool skipInitialPack = false)
        {
            m_PackedChannels ??= new PackedChannel[MaxVertexAttributes];
            var raw = m_PackedChannels[(int)d.attribute];
            if (raw != null && raw.Count == vertexCount && raw.Descriptor.format == d.format && raw.Descriptor.dimension == d.dimension)
                return raw;
            int width = FormatSize(d.format) * d.dimension;
            int byteCount = vertexCount * width;
            byte[] bytes;
            if (d.attribute == VertexAttribute.Color && d.format == VertexAttributeFormat.Float32 && d.dimension == 4
                && m_CachedFloatColorBytes != null && m_CachedFloatColorBytes.Length == byteCount)
            {
                bytes = m_CachedFloatColorBytes;
                m_CachedFloatColorBytes = null;
            }
            else
            {
                bytes = byteCount == 0 ? Array.Empty<byte>() : new byte[byteCount];
            }
            if (!skipInitialPack)
            {
                for (int vertex = 0; vertex < vertexCount; vertex++)
                    PackAttribute(d, vertex, bytes.AsSpan(vertex * width, width));
            }
            if (raw != null)
            {
                raw.Descriptor = d;
                raw.Count = vertexCount;
                raw.Bytes = bytes;
                return raw;
            }
            return m_PackedChannels[(int)d.attribute] = new PackedChannel { Descriptor = d, Count = vertexCount, Bytes = bytes };
        }

        PackedChannel GetPackedChannel(VertexAttribute attribute) => m_PackedChannels?[(int)attribute];
    }
}

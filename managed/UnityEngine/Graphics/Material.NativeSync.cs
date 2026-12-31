using System;
using System.Collections.Generic;
using System.Text;
using Unbound.Runtime;
using UnityEngine.Rendering;

namespace UnityEngine
{
    public partial class Material
    {
        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.AggressiveInlining)]
        internal ulong SyncFast()
        {
            var s = m_State;
            if (!s.m_Dirty && s.m_Handle != 0 && s.m_Parent == null && PendingEditorValidation == PendingValidation.None
                && s.m_LodEpoch == Shader.s_LodEpoch
                && s.m_DestroyedTextureEpoch == Texture.s_DestroyedEpoch
                && (s.m_Textures.Count == 0 || s.m_TextureSyncEpoch == Texture.s_SyncEpoch)
                && (!s.m_HasDynamicScaleTexture || (s.m_DynamicScaleW == ScalableBufferManager.widthScaleFactor && s.m_DynamicScaleH == ScalableBufferManager.heightScaleFactor)))
                return s.m_Handle;
            return Sync(profileDraw: false);
        }

        /// <summary>Measured in materialcolortransfer: Color converts unless HDR; [Gamma]
        /// requests conversion for Color, Vector and Float, including HDR Color. CPU storage
        /// retains the assigned value. Packets carry working-space values just like draw overrides.</summary>
        internal bool ConvertsProperty(int id)
        {
            if (QualitySettings.activeColorSpace != ColorSpace.Linear || m_RawBindings.Contains(id)) return false;
            // Built-in Shader objects have only a minimal managed property list. Use the
            // selected source's binding flags when the renderer can supply them.
            var bindings = ShaderPassInfo.Of(m_Shader);
            if (bindings != null && bindings.Found && bindings.ColorProperties != null)
                return bindings.ColorProperties.Contains(Shader.IdToName(id) ?? "");
            var p = m_Shader?.PropertyById(id);
            return p != null && ((p.Flags & ShaderPropertyFlags.Gamma) != 0 ||
                (p.Type == ShaderPropertyType.Color && (p.Flags & ShaderPropertyFlags.HDR) == 0));
        }

        // ------------------------------------------------------------------ renderer side

        /// <summary>Sends the material to the renderer when it changed; returns its handle.</summary>
        int m_LodEpoch { get => m_State.m_LodEpoch; set => m_State.m_LodEpoch = value; }
        int m_DestroyedTextureEpoch { get => m_State.m_DestroyedTextureEpoch; set => m_State.m_DestroyedTextureEpoch = value; }
        int m_TextureSyncEpoch { get => m_State.m_TextureSyncEpoch; set => m_State.m_TextureSyncEpoch = value; }
        bool m_HasDynamicScaleTexture { get => m_State.m_HasDynamicScaleTexture; set => m_State.m_HasDynamicScaleTexture = value; }
        float m_DynamicScaleW { get => m_State.m_DynamicScaleW; set => m_State.m_DynamicScaleW = value; }
        float m_DynamicScaleH { get => m_State.m_DynamicScaleH; set => m_State.m_DynamicScaleH = value; }
        string m_SentShader { get => m_State.m_SentShader; set => m_State.m_SentShader = value; }

        /// <summary>Whether <paramref name="slot"/> already holds the exact GPU handle, pending-upload
        /// state, and HDR decode value that <see cref="Sync"/> would emit for <paramref name="value"/>
        /// and <paramref name="element"/> without triggering any upload side effects.</summary>
        static bool MatchesSentTexture(TextureSlot slot, Texture value, RenderTextureSubElement element)
        {
            if (value is null)
                return slot.SentHandle == 0 && ReferenceEquals(slot.SentHdrDecode, HdrDecode.Of(null));
            if (!value)
                return slot.SentDestroyed && slot.SentHandle != 0 && ReferenceEquals(slot.SentHdrDecode, HdrDecode.Of(value));
            if (!ReferenceEquals(slot.SentHdrDecode, HdrDecode.Of(value)))
                return false;
            if (value is RenderTexture rt)
            {
                var binding = TextureElements.Of(rt, element);
                if (binding == TextureElements.Binding.Nothing)
                    return slot.SentHandle == 0;
                if (rt.HasPendingGpuSync)
                    return false;
                ulong rtExpected = binding switch
                {
                    TextureElements.Binding.Depth => rt.m_NativeHandle | TextureElements.DepthElement,
                    TextureElements.Binding.Stencil => rt.m_NativeHandle | TextureElements.StencilElement,
                    _ => rt.m_NativeHandle,
                };
                return slot.SentHandle == rtExpected;
            }
            if (value.HasPendingGpuSync)
                return false;
            ulong expected = value is SparseTexture sparse
                ? (sparse.Tiles != null ? sparse.Tiles.m_NativeHandle : 0)
                : value.m_NativeHandle;
            return slot.SentHandle == expected;
        }

        /// <summary>Whether <paramref name="hdr"/> is a texture's `_HDR` whose texture was set after
        /// any vector of that name.</summary>
        bool IsStaleSerializedTexture(int id) =>
            !m_ScriptSet.Contains(id) && m_Shader?.PropertyById(id)?.Type is ShaderPropertyType declaredTex && declaredTex != ShaderPropertyType.Texture;

        bool TextureDecodeWins(int hdr) =>
            HdrDecode.TextureOf(hdr, out int texture) && m_Textures.ContainsKey(texture)
            && !IsStaleSerializedTexture(texture) && !m_VectorsAfterTexture.Contains(hdr);

        /// <summary>The texture handle a property holding <paramref name="texture"/> sends: a
        /// destroyed texture the material still holds samples opaque black, whatever the
        /// property's default (matches the Unity 6000.0.71f1 Editor, tests/projects/defaulttextures
        /// destroyed.*).</summary>
        internal static ulong SentTexture(Texture texture, RenderTextureSubElement element) =>
            texture is not null && !texture ? TextureHandles.Of(TextureElements.DestroyedTexture) : TextureElements.MaterialHandle(texture, element);

        sealed class SyncScratch
        {
            static readonly Stack<SyncScratch> s_Pool = new Stack<SyncScratch>();

            internal byte[] Bytes = new byte[4096];
            internal int ByteLength;
            internal float[] Floats = new float[256];
            internal int FloatLength;
            internal MaterialPropertyPacket[] Props = new MaterialPropertyPacket[64];
            internal int[] PropIds = new int[64];
            internal int[] NameOffsets = new int[64];
            internal int[] DataOffsets = new int[64];
            internal int PropCount;
            internal bool SkipNames;

            internal static SyncScratch Rent() => s_Pool.Count > 0 ? s_Pool.Pop() : new SyncScratch();

            internal static void Return(SyncScratch s)
            {
                s.ByteLength = 0;
                s.FloatLength = 0;
                s.PropCount = 0;
                s.SkipNames = false;
                s_Pool.Push(s);
            }

            internal static void ClearDomainState() => s_Pool.Clear();

            void EnsureBytes(int extra)
            {
                int need = ByteLength + extra;
                if (need <= Bytes.Length) return;
                Array.Resize(ref Bytes, Math.Max(Bytes.Length * 2, need));
            }

            void EnsureFloats(int extra)
            {
                int need = FloatLength + extra;
                if (need <= Floats.Length) return;
                Array.Resize(ref Floats, Math.Max(Floats.Length * 2, need));
            }

            void EnsureProps()
            {
                if (PropCount < Props.Length) return;
                int next = Props.Length * 2;
                Array.Resize(ref Props, next);
                Array.Resize(ref PropIds, next);
                Array.Resize(ref NameOffsets, next);
                Array.Resize(ref DataOffsets, next);
            }

            internal (int Offset, int Length) WriteUtf8(string s)
            {
                int offset = ByteLength;
                if (string.IsNullOrEmpty(s)) return (offset, 0);
                int count = Encoding.UTF8.GetByteCount(s);
                EnsureBytes(count);
                Encoding.UTF8.GetBytes(s, 0, s.Length, Bytes, offset);
                ByteLength = offset + count;
                return (offset, count);
            }

            internal (int Offset, int Length) WriteKeywords(HashSet<string> keywords)
            {
                int offset = ByteLength;
                bool first = true;
                foreach (var kw in keywords)
                {
                    if (!first)
                    {
                        EnsureBytes(1);
                        Bytes[ByteLength++] = (byte)' ';
                    }
                    first = false;
                    if (!string.IsNullOrEmpty(kw))
                    {
                        int count = Encoding.UTF8.GetByteCount(kw);
                        EnsureBytes(count);
                        Encoding.UTF8.GetBytes(kw, 0, kw.Length, Bytes, ByteLength);
                        ByteLength += count;
                    }
                }
                return (offset, ByteLength - offset);
            }

            internal (int Offset, int Length) WritePropertyName(int id)
            {
                int offset = ByteLength;
                var framed = Shader.IdToFramedUtf8(id);
                if (framed != null && framed.Length > 4)
                {
                    int len = framed.Length - 4;
                    EnsureBytes(len);
                    Buffer.BlockCopy(framed, 4, Bytes, offset, len);
                    ByteLength = offset + len;
                    return (offset, len);
                }
                return WriteUtf8(Shader.IdToName(id) ?? "");
            }

            internal int WriteMatrix(in Matrix4x4 m)
            {
                int offset = FloatLength;
                EnsureFloats(16);
                var dst = Floats;
                dst[offset] = m.m00;
                dst[offset + 1] = m.m10;
                dst[offset + 2] = m.m20;
                dst[offset + 3] = m.m30;
                dst[offset + 4] = m.m01;
                dst[offset + 5] = m.m11;
                dst[offset + 6] = m.m21;
                dst[offset + 7] = m.m31;
                dst[offset + 8] = m.m02;
                dst[offset + 9] = m.m12;
                dst[offset + 10] = m.m22;
                dst[offset + 11] = m.m32;
                dst[offset + 12] = m.m03;
                dst[offset + 13] = m.m13;
                dst[offset + 14] = m.m23;
                dst[offset + 15] = m.m33;
                FloatLength = offset + 16;
                return offset;
            }

            internal int WriteArray(object value, out int components, out int length)
            {
                switch (value)
                {
                    case float[] fs:
                    {
                        components = 1;
                        length = fs.Length;
                        int offset = FloatLength;
                        EnsureFloats(length);
                        Array.Copy(fs, 0, Floats, offset, length);
                        FloatLength = offset + length;
                        return offset;
                    }
                    case Vector4[] vs:
                    {
                        components = 4;
                        length = vs.Length * 4;
                        int offset = FloatLength;
                        EnsureFloats(length);
                        for (int i = 0; i < vs.Length; i++)
                        {
                            int j = offset + i * 4;
                            Floats[j] = vs[i].x;
                            Floats[j + 1] = vs[i].y;
                            Floats[j + 2] = vs[i].z;
                            Floats[j + 3] = vs[i].w;
                        }
                        FloatLength = offset + length;
                        return offset;
                    }
                    case Matrix4x4[] ms:
                    {
                        components = 16;
                        length = ms.Length * 16;
                        int offset = FloatLength;
                        EnsureFloats(length);
                        var dst = Floats;
                        for (int i = 0; i < ms.Length; i++)
                        {
                            ref readonly var m = ref ms[i];
                            int j = offset + i * 16;
                            dst[j] = m.m00;
                            dst[j + 1] = m.m10;
                            dst[j + 2] = m.m20;
                            dst[j + 3] = m.m30;
                            dst[j + 4] = m.m01;
                            dst[j + 5] = m.m11;
                            dst[j + 6] = m.m21;
                            dst[j + 7] = m.m31;
                            dst[j + 8] = m.m02;
                            dst[j + 9] = m.m12;
                            dst[j + 10] = m.m22;
                            dst[j + 11] = m.m32;
                            dst[j + 12] = m.m03;
                            dst[j + 13] = m.m13;
                            dst[j + 14] = m.m23;
                            dst[j + 15] = m.m33;
                        }
                        FloatLength = offset + length;
                        return offset;
                    }
                    default:
                        components = 0;
                        length = 0;
                        return -1;
                }
            }

            internal void AddProp(int id, int kind, Vector4 value, ulong texture, Vector4 st, int dataOffset = -1, int dataLength = 0, int components = 0)
            {
                int nameOffset = 0, nameLen = 0;
                if (!SkipNames)
                    (nameOffset, nameLen) = WritePropertyName(id);
                EnsureProps();
                int idx = PropCount++;
                PropIds[idx] = id;
                NameOffsets[idx] = nameOffset;
                DataOffsets[idx] = dataOffset;
                Props[idx] = new MaterialPropertyPacket
                {
                    Kind = kind,
                    Value = value,
                    Texture = texture,
                    TextureST = st,
                    NameLength = nameLen,
                    DataLength = dataLength,
                    Components = components,
                };
            }
        }

        internal static void ClearSyncPool()
        {
            SyncScratch.ClearDomainState();
            s_ScaleOffsetCache.Clear();
        }

        bool ConvertsPropertyFast(int id, bool linear, ShaderPassInfo bindings)
        {
            if (!linear || m_RawBindings.Contains(id)) return false;
            if (bindings != null && bindings.Found && bindings.ColorProperties != null)
                return bindings.ColorProperties.Count > 0 && bindings.ColorProperties.Contains(Shader.IdToName(id) ?? "");
            var p = m_Shader?.PropertyById(id);
            return p != null && ((p.Flags & ShaderPropertyFlags.Gamma) != 0 ||
                (p.Type == ShaderPropertyType.Color && (p.Flags & ShaderPropertyFlags.HDR) == 0));
        }

        internal unsafe ulong Sync(bool profileDraw = true)
        {
            if (!m_Dirty && m_Handle != 0 && m_Parent == null && PendingEditorValidation == PendingValidation.None
                && m_LodEpoch == Shader.s_LodEpoch
                && m_DestroyedTextureEpoch == Texture.s_DestroyedEpoch
                && (m_Textures.Count == 0 || m_TextureSyncEpoch == Texture.s_SyncEpoch)
                && (!m_HasDynamicScaleTexture || (m_DynamicScaleW == ScalableBufferManager.widthScaleFactor && m_DynamicScaleH == ScalableBufferManager.heightScaleFactor)))
            {
                if (profileDraw) MarkProfilerDrawEmitted();
                return m_Handle;
            }
            ValidateDeferredEditorForDraw();
            if (profileDraw) MarkProfilerDrawEmitted();
            if (m_Handle == 0) m_Handle = RenderHandles.Next();
            // A maximum LOD changed: the shader goes again when the SubShader it names changed.
            if (m_LodEpoch != Shader.s_LodEpoch)
            {
                m_LodEpoch = Shader.s_LodEpoch;
                if (m_Shader != null && m_Shader.DrawnName != m_SentShader) m_Dirty = true;
            }
            Inherit();
            // A texture was destroyed since the last send: one the material holds samples
            // differently now (see DestroyedTexture).
            if (m_DestroyedTextureEpoch != Texture.s_DestroyedEpoch)
            {
                m_DestroyedTextureEpoch = Texture.s_DestroyedEpoch;
                if (!m_Dirty)
                    foreach (var p in m_Textures)
                        if (!p.Value.SentDestroyed && p.Value.Texture is not null && !p.Value.Texture) { m_Dirty = true; break; }
            }
            // A bound texture may have pending deferred pixel uploads (e.g. dynamic font atlas),
            // a changed native handle (e.g. Apply() on a previously un-uploaded texture or a
            // released RenderTexture), or a dynamic-resolution resize. Flush pending uploads even
            // when SetTexture was not called again, and only resend the material packet if a
            // bound handle or HDR decode value actually changed.
            if (m_Textures.Count > 0 && !m_Dirty
                && (m_TextureSyncEpoch != Texture.s_SyncEpoch
                    || (m_HasDynamicScaleTexture && (m_DynamicScaleW != ScalableBufferManager.widthScaleFactor || m_DynamicScaleH != ScalableBufferManager.heightScaleFactor))))
            {
                bool hasDynamicScale = false;
                foreach (var p in m_Textures)
                {
                    var slot = p.Value;
                    var tex = slot.Texture;
                    if (tex is null || !tex) continue;
                    if (tex is RenderTexture rt && rt.useDynamicScale) hasDynamicScale = true;
                    if (MatchesSentTexture(slot, tex, slot.Element)) continue;
                    ulong texHandle = SentTexture(tex, slot.Element);
                    if (texHandle != slot.SentHandle || !ReferenceEquals(slot.SentHdrDecode, HdrDecode.Of(tex)))
                    {
                        m_Dirty = true;
                        break;
                    }
                }
                if (!m_Dirty)
                {
                    m_HasDynamicScaleTexture = hasDynamicScale;
                    m_TextureSyncEpoch = Texture.s_SyncEpoch;
                    m_DynamicScaleW = ScalableBufferManager.widthScaleFactor;
                    m_DynamicScaleH = ScalableBufferManager.heightScaleFactor;
                }
            }
            if (!m_Dirty) return m_Handle;
            m_Dirty = false;
            m_SentShader = m_Shader != null ? m_Shader.DrawnName : "Hidden/InternalErrorShader";
            bool linear = QualitySettings.activeColorSpace == ColorSpace.Linear;
            var bindings = linear ? ShaderPassInfo.Of(m_Shader) : null;
            var scratch = SyncScratch.Rent();
            try
            {
                bool inlineInStream = Native.HasUpdateMaterial && GfxStream.NeedsMaterialFlush(m_Handle);
                if (inlineInStream)
                {
                    scratch.SkipNames = true;
                    FillSyncScratch(scratch, linear, bindings);
                    GfxStream.InlineUpdateMaterial(
                        m_Handle, m_SentShader, renderQueue, m_Keywords,
                        scratch.Props, scratch.PropIds, scratch.DataOffsets, scratch.Floats, scratch.PropCount);
                }
                else
                {
                    var (shaderOffset, shaderLen) = scratch.WriteUtf8(m_SentShader);
                    var (kwOffset, kwLen) = scratch.WriteKeywords(m_Keywords);
                    FillSyncScratch(scratch, linear, bindings);
                    int count = scratch.PropCount;
                    fixed (byte* b = scratch.Bytes)
                    fixed (float* f = scratch.Floats)
                    fixed (MaterialPropertyPacket* p = scratch.Props)
                    {
                        for (int i = 0; i < count; i++)
                        {
                            p[i].Name = b + scratch.NameOffsets[i];
                            int dOff = scratch.DataOffsets[i];
                            p[i].Data = dOff >= 0 ? f + dOff : null;
                        }
                        var packet = new MaterialPacket
                        {
                            ShaderName = b + shaderOffset,
                            ShaderNameLength = shaderLen,
                            RenderQueue = renderQueue,
                            Keywords = b + kwOffset,
                            KeywordsLength = kwLen,
                            PropertyCount = count,
                            Properties = count > 0 ? p : null,
                        };
                        Native.UpdateMaterial(m_Handle, &packet);
                    }
                }
            }
            finally
            {
                SyncScratch.Return(scratch);
            }
            return m_Handle;
        }

        void FillSyncScratch(SyncScratch scratch, bool linear, ShaderPassInfo bindings)
        {
            foreach (var p in m_Floats)
            {
                if (!m_ScriptSet.Contains(p.Key) && m_Shader?.PropertyById(p.Key)?.Type is ShaderPropertyType.Color or ShaderPropertyType.Vector or ShaderPropertyType.Texture)
                    continue;
                scratch.AddProp(p.Key, 0, new Vector4(ConvertsPropertyFast(p.Key, linear, bindings) ? Mathf.GammaToLinearSpace(p.Value) : p.Value, 0, 0, 0), 0, default);
            }
            foreach (var p in m_Ints)
            {
                if (!m_ScriptSet.Contains(p.Key) && m_Shader?.PropertyById(p.Key)?.Type is ShaderPropertyType.Color or ShaderPropertyType.Vector or ShaderPropertyType.Texture)
                    continue;
                scratch.AddProp(p.Key, 3, new Vector4(p.Value, 0, 0, 0), 0, default);
            }
            // `<name>_HDR` of every texture property: the texture's decode values, which Unity sets
            // with the texture, unless a vector of that name was set after it (matches the Unity
            // 6000.0.71f1 Editor, tests/projects/lightmapencoding material/* and precedence/*).
            if (m_Textures.Count > 0 && (m_Vectors.Count > 0 || m_Shader != null))
            {
                foreach (var p in m_Textures)
                    if (!IsStaleSerializedTexture(p.Key)) HdrDecode.IdOf(p.Key);
            }
            foreach (var p in m_Vectors)
            {
                if (TextureDecodeWins(p.Key)) continue;
                if (!m_ScriptSet.Contains(p.Key) && m_Shader?.PropertyById(p.Key)?.Type is ShaderPropertyType.Float or ShaderPropertyType.Range or ShaderPropertyType.Int or ShaderPropertyType.Texture)
                    continue;
                scratch.AddProp(p.Key, 1, ConvertsPropertyFast(p.Key, linear, bindings) ? (Vector4)((Color)p.Value).linear : p.Value, 0, default);
            }
            // Shader-declared scalar/vector/color property defaults omitted from the material's
            // own maps: Unity initializes every declared material property to its ShaderLab
            // default (taking precedence over Shader.SetGlobal*, clamping negative channels to 0
            // before Linear conversion per tests/projects/materialcolortransfer; matches Unity
            // 6000.0.71f1 Editor).
            if (m_Shader != null)
            {
                foreach (var pair in m_Shader.PropertyLookup())
                {
                    int id = pair.Key;
                    var prop = pair.Value;
                    switch (prop.Type)
                    {
                        case ShaderPropertyType.Float:
                        case ShaderPropertyType.Range:
                            if (!m_Floats.ContainsKey(id) && !m_Ints.ContainsKey(id)
                                && !(m_ScriptSet.Contains(id) && m_Vectors.ContainsKey(id)))
                            {
                                float fv = prop.DefaultValue.x;
                                if (ConvertsDeclaredDefault(id, prop, linear, bindings))
                                    fv = Mathf.GammaToLinearSpace(fv < 0f ? 0f : fv);
                                scratch.AddProp(id, 0, new Vector4(fv, 0, 0, 0), 0, default);
                            }
                            break;
                        case ShaderPropertyType.Int:
                            if (!m_Ints.ContainsKey(id) && !m_Floats.ContainsKey(id)
                                && !(m_ScriptSet.Contains(id) && m_Vectors.ContainsKey(id)))
                                scratch.AddProp(id, 3, new Vector4((int)prop.DefaultValue.x, 0, 0, 0), 0, default);
                            break;
                        case ShaderPropertyType.Color:
                        case ShaderPropertyType.Vector:
                            if (!m_Vectors.ContainsKey(id) && !TextureDecodeWins(id)
                                && !(m_ScriptSet.Contains(id) && (m_Floats.ContainsKey(id) || m_Ints.ContainsKey(id))))
                            {
                                var dv = prop.DefaultValue;
                                if (ConvertsDeclaredDefault(id, prop, linear, bindings))
                                {
                                    dv = new Vector4(
                                        Mathf.GammaToLinearSpace(dv.x < 0f ? 0f : dv.x),
                                        Mathf.GammaToLinearSpace(dv.y < 0f ? 0f : dv.y),
                                        Mathf.GammaToLinearSpace(dv.z < 0f ? 0f : dv.z),
                                        dv.w);
                                }
                                scratch.AddProp(id, 1, dv, 0, default);
                            }
                            break;
                    }
                }
            }
            bool hasDynamicScale = false;
            foreach (var p in m_Textures)
            {
                var tex = p.Value.Texture;
                p.Value.SentDestroyed = tex is not null && !tex;
                ulong texHandle = SentTexture(tex, p.Value.Element);
                p.Value.SentHandle = texHandle;
                object hdrDecode = HdrDecode.Of(tex);
                p.Value.SentHdrDecode = hdrDecode;
                if (tex is RenderTexture rt && rt && rt.useDynamicScale) hasDynamicScale = true;
                if (IsStaleSerializedTexture(p.Key))
                    continue;
                scratch.AddProp(p.Key, 2, default, texHandle, new Vector4(p.Value.Scale.x, p.Value.Scale.y, p.Value.Offset.x, p.Value.Offset.y));
                int hdr = HdrDecode.IdOf(p.Key);
                if (TextureDecodeWins(hdr) || !m_Vectors.ContainsKey(hdr))
                    scratch.AddProp(hdr, 1, (Vector4)hdrDecode, 0, default);
            }
            m_HasDynamicScaleTexture = hasDynamicScale;
            m_TextureSyncEpoch = Texture.s_SyncEpoch;
            m_DynamicScaleW = ScalableBufferManager.widthScaleFactor;
            m_DynamicScaleH = ScalableBufferManager.heightScaleFactor;
            foreach (var p in m_Buffers)
                scratch.AddProp(p.Key, 5, default, BufferHandle(p.Value), default);
            if (m_State.m_ConstantBufferRanges != null)
            {
                foreach (var p in m_State.m_ConstantBufferRanges)
                {
                    if (!Shader.TryGetConstantBufferRangeIds(p.Key, out int offsetId, out int sizeId)) continue;
                    scratch.AddProp(offsetId, 3, new Vector4(p.Value.Offset, 0, 0, 0), 0, default);
                    scratch.AddProp(sizeId, 3, new Vector4(p.Value.Size, 0, 0, 0), 0, default);
                }
            }
            foreach (var p in m_Matrices)
            {
                int dataOffset = scratch.WriteMatrix(p.Value);
                scratch.AddProp(p.Key, 4, default, 0, default, dataOffset, 16, 16);
            }
            foreach (var p in m_Arrays)
            {
                int dataOffset = scratch.WriteArray(p.Value, out int components, out int length);
                if (dataOffset >= 0) scratch.AddProp(p.Key, 6, default, 0, default, dataOffset, length, components);
            }
        }

        bool ConvertsDeclaredDefault(int id, ShaderPropertyInfo prop, bool linear, ShaderPassInfo bindings)
        {
            if (!linear || m_RawBindings.Contains(id)) return false;
            if (bindings != null && bindings.Found && bindings.ColorProperties != null)
                return bindings.ColorProperties.Contains(prop.Name);
            return (prop.Flags & ShaderPropertyFlags.Gamma) != 0
                || (prop.Type == ShaderPropertyType.Color && (prop.Flags & ShaderPropertyFlags.HDR) == 0);
        }

        internal (string Name, int Kind, Vector4 Value, ulong Texture)[] CollectSyncedPropertiesForTests()
        {
            bool linear = QualitySettings.activeColorSpace == ColorSpace.Linear;
            var bindings = linear ? ShaderPassInfo.Of(m_Shader) : null;
            var scratch = SyncScratch.Rent();
            try
            {
                FillSyncScratch(scratch, linear, bindings);
                var result = new (string, int, Vector4, ulong)[scratch.PropCount];
                for (int i = 0; i < scratch.PropCount; i++)
                {
                    var prop = scratch.Props[i];
                    string name = System.Text.Encoding.UTF8.GetString(scratch.Bytes, scratch.NameOffsets[i], prop.NameLength);
                    result[i] = (name, prop.Kind, prop.Value, prop.Texture);
                }
                return result;
            }
            finally
            {
                SyncScratch.Return(scratch);
            }
        }
    }
}

using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.Rendering;

namespace UnityEngine
{
    public partial class Material
    {
        public void SetBuffer(string name, ComputeBuffer value) => SetBuffer(Shader.PropertyToID(name), value);
        public void SetBuffer(int nameID, ComputeBuffer value) => SetBufferObject(nameID, value, isConstant: false);
        public void SetBuffer(string name, GraphicsBuffer value) => SetBuffer(Shader.PropertyToID(name), value);
        public void SetBuffer(int nameID, GraphicsBuffer value) => SetBufferObject(nameID, value, isConstant: false);
        public void SetConstantBuffer(string name, ComputeBuffer value, int offset, int size) => SetConstantBuffer(Shader.PropertyToID(name), value, offset, size);
        public void SetConstantBuffer(int nameID, ComputeBuffer value, int offset, int size) => SetBufferObject(nameID, value, isConstant: true, offset, size);
        public void SetConstantBuffer(string name, GraphicsBuffer value, int offset, int size) => SetConstantBuffer(Shader.PropertyToID(name), value, offset, size);
        public void SetConstantBuffer(int nameID, GraphicsBuffer value, int offset, int size) => SetBufferObject(nameID, value, isConstant: true, offset, size);

        void SetBufferObject(int nameID, object buffer, bool isConstant, int offset = 0, int size = 0)
        {
            if (buffer == null)
            {
                m_Buffers.Remove(nameID);
                m_State.m_ConstantBufferRanges?.Remove(nameID);
            }
            else
            {
                m_Buffers[nameID] = buffer;
                int off = isConstant ? Math.Max(0, offset) : 0;
                int sz = isConstant ? Math.Max(0, size) : 0;
                if (isConstant && (off != 0 || sz != 0))
                {
                    m_State.m_ConstantBufferRanges ??= new Dictionary<int, (int, int)>();
                    m_State.m_ConstantBufferRanges[nameID] = (off, sz);
                }
                else
                {
                    m_State.m_ConstantBufferRanges?.Remove(nameID);
                }
            }
            RealizeProfilerPropertyStorage();
            RecordProfilerPropertyWrite(nameID, isConstant ? ShaderProfilerPropertyType.ConstantBuffer : ShaderProfilerPropertyType.Buffer);
            MarkDirty();
        }

        internal static ulong BufferHandle(object buffer) => buffer switch
        {
            ComputeBuffer c => c.Handle,
            GraphicsBuffer g => g.Handle,
            _ => 0,
        };

        public void SetTexture(string name, Texture value) => SetTexture(Shader.PropertyToID(name), value);

        public void SetTexture(int nameID, Texture value) => SetTextureElement(nameID, value, RenderTextureSubElement.Default, false);

        public void SetTexture(string name, RenderTexture value, RenderTextureSubElement element) => SetTexture(Shader.PropertyToID(name), value, element);
        public void SetTexture(int nameID, RenderTexture value, RenderTextureSubElement element) => SetTextureElement(nameID, value, element, true);

        /// <summary>A texture and the element of it the shader samples (Unbound.Runtime.TextureElements);
        /// GetTexture returns the texture whatever the element.</summary>
        void SetTextureElement(int nameID, Texture value, RenderTextureSubElement element, bool elementBinding, bool profileAccess = true)
        {
            TouchSheet(profileAccess, validateDeferred: false);
            bool gpuSame = false;
            int hdrId = HdrDecode.IdOf(nameID);
            if (!m_Dirty && m_Handle != 0 && PendingEditorValidation == PendingValidation.None
                && (m_Parent == null || m_Own?.Contains(nameID) == true)
                && !m_VectorsAfterTexture.Contains(hdrId)
                && m_Textures.TryGetValue(nameID, out var existing)
                && ReferenceEquals(existing.Texture, value)
                && existing.Element == element
                && existing.ElementBinding == elementBinding
                && existing.SentDestroyed == (value is not null && !value))
            {
                gpuSame = MatchesSentTexture(existing, value, element);
            }
            var slot = Slot(nameID);
            slot.Texture = value;
            slot.Unresolved = null;
            slot.Element = element;
            slot.ElementBinding = elementBinding;
            m_VectorsAfterTexture.Remove(hdrId);
            if (profileAccess)
                RecordProfilerTextureWrite(nameID);
            ScriptSetTexture(nameID);
            ValidateDeferredEditor();
            if (gpuSame) MarkUnchangedGpu(markAssetDirty: true);
            else MarkDirty();
        }

        // The immediate blit's texture binding is a draw input. Its pass decides the scope of
        // profiler accounting even when the renderer's binding uses this managed texture slot.
        internal void SetBlitSource(int nameID, Texture value) =>
            SetTextureElement(nameID, value, RenderTextureSubElement.Default, false, profileAccess: false);

        public Texture GetTexture(string name) => GetTexture(Shader.PropertyToID(name));
        public Texture GetTexture(int nameID)
        {
            TouchSheet();
            Inherit();
            if (!HasTextureSlot(nameID) || ScriptOnlyTexture(nameID)) { Missing(nameID, "a texture"); return null; }
            if (!m_Textures.TryGetValue(nameID, out var slot)) return null;
            if (slot.ElementBinding && Declared(nameID) != ShaderPropertyType.Texture) { Missing(nameID, "a texture"); return null; }
            // A non-modifiable texture of the shader is what any of its materials answers
            // (TakeNonModifiableTextures).
            if (Declared(nameID) == ShaderPropertyType.Texture && m_Shader.NonModifiableTexture(Shader.IdToName(nameID)) is Texture locked) return locked;
            // A destroyed texture reads as null itself, not as its destroyed object (matches the
            // Unity 6000.0.71f1 Editor, tests/projects/defaulttextures destroyed.*.held).
            return slot.Texture ? slot.Texture : null;
        }

        /// <summary>A texture, scale or offset set from script for a name the shader does not declare
        /// as a texture and the material's data does not list: HasTexture, GetTextureScale and
        /// GetTextureOffset answer for it, GetTexture and GetTexturePropertyNames do not (matches the
        /// Unity 6000.0.71f1 Editor, tests/projects/materialnames set.get._Zt, set.get._Of,
        /// set.texture_names, declared_float_texture).</summary>
        bool ScriptOnlyTexture(int nameID) =>
            m_ScriptSet.Contains(nameID) && !m_TextureNames.Contains(nameID) && Declared(nameID) != ShaderPropertyType.Texture
            && Compat.MaterialScriptNamesMeasured;

        /// <summary>The texture a slot holds, without the API's checks and logs: what Unbound's own
        /// readers draw with, a texture set from script for a name the shader lacks too.</summary>
        internal Texture SlotTexture(int nameID)
        {
            Inherit();
            return m_Textures.TryGetValue(nameID, out var slot) && slot.Texture ? slot.Texture : null;
        }

        /// <summary>Resolves the albedo/diffuse texture for mobile rendering without logging missing
        /// <c>_MainTex</c> errors on URP or ShaderGraph materials. Checks standard albedo slots first,
        /// then for custom/ShaderGraph shaders falls back to the first non-auxiliary 2D texture slot
        /// (cached per material version to avoid per-draw dictionary scans).</summary>
        internal Texture ResolveMobileAlbedoTexture()
        {
            Inherit();
            var s = m_State;
            if (s.m_MobileAlbedoVersion == s.m_Version
                && s.m_MobileAlbedoDestroyedEpoch == Texture.s_DestroyedEpoch)
            {
                return s.m_MobileAlbedoFound ? SlotTexture(s.m_MobileAlbedoSlotId) : null;
            }

            int foundId = 0;
            Texture found = TrySlot(s_MobileBaseMapId, out foundId)
                ?? TrySlot(s_MobileMainTexId, out foundId)
                ?? TrySlot(s_MobileMainTextureId, out foundId)
                ?? TrySlot(s_MobileAlbedoId, out foundId)
                ?? TrySlot(s_MobileAlbedoMapId, out foundId)
                ?? TrySlot(s_MobileBaseColorMapId, out foundId)
                ?? TrySlot(s_MobileDiffuseId, out foundId);

            if (found == null && !IsStandardBuiltinShaderName(s.m_Shader?.name))
            {
                foreach (var kv in m_Textures)
                {
                    var candidate = kv.Value.Texture;
                    if (candidate == null || !candidate || candidate is Cubemap) continue;
                    string name = Shader.IdToName(kv.Key);
                    if (string.IsNullOrEmpty(name) || IsNonAlbedoTextureProperty(name)) continue;
                    found = candidate;
                    foundId = kv.Key;
                    break;
                }
            }

            s.m_MobileAlbedoFound = found != null;
            s.m_MobileAlbedoSlotId = foundId;
            s.m_MobileAlbedoVersion = s.m_Version;
            s.m_MobileAlbedoDestroyedEpoch = Texture.s_DestroyedEpoch;
            return found;
        }

        Texture TrySlot(int slotId, out int matchedId)
        {
            var tex = SlotTexture(slotId);
            matchedId = tex != null ? slotId : 0;
            return tex;
        }

        static bool IsStandardBuiltinShaderName(string shaderName)
        {
            if (string.IsNullOrEmpty(shaderName)) return false;
            return shaderName.Equals("Standard", StringComparison.OrdinalIgnoreCase)
                || shaderName.Equals("Standard (Specular setup)", StringComparison.OrdinalIgnoreCase)
                || shaderName.StartsWith("Universal Render Pipeline/", StringComparison.OrdinalIgnoreCase)
                || shaderName.StartsWith("Lightweight Render Pipeline/", StringComparison.OrdinalIgnoreCase)
                || shaderName.StartsWith("HDRP/", StringComparison.OrdinalIgnoreCase)
                || shaderName.StartsWith("UI/", StringComparison.OrdinalIgnoreCase)
                || shaderName.StartsWith("Sprites/", StringComparison.OrdinalIgnoreCase)
                || shaderName.StartsWith("Unlit/", StringComparison.OrdinalIgnoreCase)
                || shaderName.StartsWith("Legacy Shaders/", StringComparison.OrdinalIgnoreCase)
                || shaderName.StartsWith("Mobile/", StringComparison.OrdinalIgnoreCase)
                || shaderName.StartsWith("Particles/", StringComparison.OrdinalIgnoreCase)
                || shaderName.StartsWith("Skybox/", StringComparison.OrdinalIgnoreCase)
                || shaderName.StartsWith("TextMeshPro/", StringComparison.OrdinalIgnoreCase)
                || shaderName.StartsWith("Hidden/", StringComparison.OrdinalIgnoreCase);
        }

        static bool IsNonAlbedoTextureProperty(string name)
        {
            return name.StartsWith("unity_", StringComparison.OrdinalIgnoreCase)
                || name.Equals("_AO", StringComparison.OrdinalIgnoreCase)
                || name.EndsWith("_AO", StringComparison.OrdinalIgnoreCase)
                || name.Contains("Normal", StringComparison.OrdinalIgnoreCase)
                || name.Contains("Bump", StringComparison.OrdinalIgnoreCase)
                || name.Contains("Metallic", StringComparison.OrdinalIgnoreCase)
                || name.Contains("Occlusion", StringComparison.OrdinalIgnoreCase)
                || name.Contains("Smooth", StringComparison.OrdinalIgnoreCase)
                || name.Contains("Roughness", StringComparison.OrdinalIgnoreCase)
                || name.Contains("SpecGloss", StringComparison.OrdinalIgnoreCase)
                || name.Contains("Specular", StringComparison.OrdinalIgnoreCase)
                || name.Contains("Gloss", StringComparison.OrdinalIgnoreCase)
                || name.Contains("ClearCoat", StringComparison.OrdinalIgnoreCase)
                || name.Contains("Detail", StringComparison.OrdinalIgnoreCase)
                || name.Contains("Emission", StringComparison.OrdinalIgnoreCase)
                || name.Contains("Emissive", StringComparison.OrdinalIgnoreCase)
                || name.Contains("Height", StringComparison.OrdinalIgnoreCase)
                || name.Contains("Parallax", StringComparison.OrdinalIgnoreCase)
                || name.Contains("Shadow", StringComparison.OrdinalIgnoreCase)
                || name.Contains("Lightmap", StringComparison.OrdinalIgnoreCase)
                || name.Contains("Mask", StringComparison.OrdinalIgnoreCase)
                || name.Equals("_Alpha", StringComparison.OrdinalIgnoreCase);
        }

        /// <summary>Every name the material has a texture slot for (a new list).</summary>
        internal List<int> SlotIds()
        {
            Inherit();
            return new List<int>(m_Textures.Keys);
        }

        TextureSlot Slot(int nameID)
        {
            if (!m_Textures.TryGetValue(nameID, out var slot)) m_Textures[nameID] = slot = NewSlot();
            return slot;
        }

        /// <summary>An empty slot: one a copy dropped, else a new one.</summary>
        TextureSlot NewSlot()
        {
            var spare = m_State.m_SpareSlots;
            if (spare == null || spare.Count == 0) return new TextureSlot();
            var slot = spare[spare.Count - 1];
            spare.RemoveAt(spare.Count - 1);
            slot.Texture = null;
            slot.Unresolved = null;
            slot.Element = default;
            slot.ElementBinding = false;
            slot.Scale = Vector2.one;
            slot.Offset = Vector2.zero;
            slot.SentDestroyed = false;
            slot.SentHandle = 0;
            slot.SentHdrDecode = null;
            return slot;
        }

        public void SetTextureOffset(string name, Vector2 value) => SetTextureOffset(Shader.PropertyToID(name), value);

        public void SetTextureOffset(int nameID, Vector2 value)
        {
            TouchSheet();
            TextureSlot existing = null;
            bool gpuSame = !m_Dirty && m_Handle != 0 && PendingEditorValidation == PendingValidation.None
                && (m_Parent == null || m_Own?.Contains(nameID) == true)
                && m_Textures.TryGetValue(nameID, out existing) && FloatBits.Same(existing.Offset, value);
            ScriptSetScaleOffset(nameID);
            (existing ?? Slot(nameID)).Offset = value;
            RecordProfilerTextureWrite(nameID);
            if (gpuSame) MarkUnchangedGpu(markAssetDirty: true);
            else MarkDirty();
        }

        public void SetTextureScale(string name, Vector2 value) => SetTextureScale(Shader.PropertyToID(name), value);

        public void SetTextureScale(int nameID, Vector2 value)
        {
            TouchSheet();
            TextureSlot existing = null;
            bool gpuSame = !m_Dirty && m_Handle != 0 && PendingEditorValidation == PendingValidation.None
                && (m_Parent == null || m_Own?.Contains(nameID) == true)
                && m_Textures.TryGetValue(nameID, out existing) && FloatBits.Same(existing.Scale, value);
            ScriptSetScaleOffset(nameID);
            (existing ?? Slot(nameID)).Scale = value;
            RecordProfilerTextureWrite(nameID);
            if (gpuSame) MarkUnchangedGpu(markAssetDirty: true);
            else MarkDirty();
        }

        /// <summary>Whether a name is a texture property's `_ST` (its scale and offset). Measured on the
        /// 6000.0 Editor: GetVector, SetVector, HasProperty and HasVector take `_MainTex_ST` as
        /// _MainTex's scale and offset; a name without such a texture is no property.</summary>
        bool ScaleOffsetOf(int nameID, out int texture)
        {
            if (!s_ScaleOffsetCache.TryGetValue(nameID, out var entry))
            {
                var name = Shader.IdToName(nameID);
                if (name == null)
                {
                    texture = 0;
                    return false;
                }
                if (name.Length > 3 && name.EndsWith("_ST", StringComparison.Ordinal))
                {
                    var baseName = name.Substring(0, name.Length - 3);
                    entry = (Shader.PropertyToID(baseName), baseName);
                }
                else
                {
                    entry = (-1, null);
                }
                s_ScaleOffsetCache[nameID] = entry;
            }
            if (entry.BaseName == null)
            {
                texture = 0;
                return false;
            }
            texture = entry.BaseId;
            if (m_Textures.ContainsKey(texture)) return true;
            return m_Shader != null && m_Shader.TryGetDefault(entry.BaseName, out var info) && info.Type == UnityEngine.Rendering.ShaderPropertyType.Texture;
        }

        public Vector2 GetTextureOffset(string name) => GetTextureOffset(Shader.PropertyToID(name));
        public Vector2 GetTextureOffset(int nameID)
        {
            TouchSheet();
            Inherit();
            if (!HasTextureSlot(nameID)) { Missing(nameID, "a texture"); return Vector2.zero; }
            return m_Textures.TryGetValue(nameID, out var slot) ? slot.Offset : Vector2.zero;
        }
        public Vector2 GetTextureScale(string name) => GetTextureScale(Shader.PropertyToID(name));
        public Vector2 GetTextureScale(int nameID)
        {
            TouchSheet();
            Inherit();
            if (!HasTextureSlot(nameID)) { Missing(nameID, "a texture"); return Vector2.one; }
            return m_Textures.TryGetValue(nameID, out var slot) ? slot.Scale : Vector2.one;
        }

        /// <summary>Every texture slot, in name id order (measured, 6000.0).</summary>
        public int[] GetTexturePropertyNameIDs()
        {
            var ids = new SortedSet<int>(m_TextureNames);
            foreach (var id in m_Textures.Keys)
                if (!ScriptOnlyTexture(id)) ids.Add(id);
            var array = new int[ids.Count];
            ids.CopyTo(array);
            return array;
        }

        public string[] GetTexturePropertyNames() => Array.ConvertAll(GetTexturePropertyNameIDs(), Shader.IdToName);

        public void GetTexturePropertyNames(List<string> outNames)
        {
            outNames.Clear();
            outNames.AddRange(GetTexturePropertyNames());
        }

        public void GetTexturePropertyNameIDs(List<int> outNames)
        {
            outNames.Clear();
            outNames.AddRange(GetTexturePropertyNameIDs());
        }

        public void SetFloatArray(string name, float[] values) => SetFloatArray(Shader.PropertyToID(name), values);
        public void SetFloatArray(int nameID, float[] values) => SetArray(nameID, values);
        public void SetFloatArray(string name, List<float> values) => SetFloatArray(Shader.PropertyToID(name), values);
        public void SetFloatArray(int nameID, List<float> values) => SetArray(nameID, values);
        // Colors are kept as given (no color space conversion, as for vectors).
        public void SetColorArray(string name, Color[] values) => SetColorArray(Shader.PropertyToID(name), values);
        public void SetColorArray(int nameID, Color[] values) => SetArray(nameID, ToVectors(values));
        public void SetColorArray(string name, List<Color> values) => SetColorArray(Shader.PropertyToID(name), values);
        public void SetColorArray(int nameID, List<Color> values) => SetArray(nameID, ToVectors(values));
        public void SetVectorArray(string name, Vector4[] values) => SetVectorArray(Shader.PropertyToID(name), values);
        public void SetVectorArray(int nameID, Vector4[] values) => SetArray(nameID, values);
        public void SetVectorArray(string name, List<Vector4> values) => SetVectorArray(Shader.PropertyToID(name), values);
        public void SetVectorArray(int nameID, List<Vector4> values) => SetArray(nameID, values);
        public void SetMatrixArray(string name, Matrix4x4[] values) => SetMatrixArray(Shader.PropertyToID(name), values);
        public void SetMatrixArray(int nameID, Matrix4x4[] values) => SetArray(nameID, values);
        public void SetMatrixArray(string name, List<Matrix4x4> values) => SetMatrixArray(Shader.PropertyToID(name), values);
        public void SetMatrixArray(int nameID, List<Matrix4x4> values) => SetArray(nameID, values);

        public float[] GetFloatArray(string name) => GetFloatArray(Shader.PropertyToID(name));
        public float[] GetFloatArray(int nameID) => GetArray<float>(nameID);
        public Vector4[] GetVectorArray(string name) => GetVectorArray(Shader.PropertyToID(name));
        public Vector4[] GetVectorArray(int nameID) => GetArray<Vector4>(nameID);
        public Color[] GetColorArray(string name) => GetColorArray(Shader.PropertyToID(name));
        public Color[] GetColorArray(int nameID) => Array.ConvertAll(GetVectorArray(nameID) ?? Array.Empty<Vector4>(), v => (Color)v) is { Length: > 0 } c ? c : null;
        public Matrix4x4[] GetMatrixArray(string name) => GetMatrixArray(Shader.PropertyToID(name));
        public Matrix4x4[] GetMatrixArray(int nameID) => GetArray<Matrix4x4>(nameID);
        public void GetFloatArray(string name, List<float> values) => GetFloatArray(Shader.PropertyToID(name), values);
        public void GetFloatArray(int nameID, List<float> values) => GetArray(nameID, values);
        public void GetVectorArray(string name, List<Vector4> values) => GetVectorArray(Shader.PropertyToID(name), values);
        public void GetVectorArray(int nameID, List<Vector4> values) => GetArray(nameID, values);
        public void GetColorArray(string name, List<Color> values) => GetColorArray(Shader.PropertyToID(name), values);
        public void GetColorArray(int nameID, List<Color> values)
        {
            if (values == null) throw new ArgumentNullException(nameof(values));
            values.Clear();
            var v = GetColorArray(nameID);
            if (v != null) values.AddRange(v);
        }
        public void GetMatrixArray(string name, List<Matrix4x4> values) => GetMatrixArray(Shader.PropertyToID(name), values);
        public void GetMatrixArray(int nameID, List<Matrix4x4> values) => GetArray(nameID, values);

        static Vector4[] ToVectors(IReadOnlyList<Color> colors)
        {
            if (colors == null) throw new ArgumentNullException("values");
            var v = new Vector4[colors.Count];
            for (int i = 0; i < v.Length; i++) v[i] = colors[i];
            return v;
        }

        T[] GetArray<T>(int nameID)
        {
            RealizeProfilerPropertyStorage();
            return PropertyArrays.Get<T>(m_Arrays, nameID);
        }

        void GetArray<T>(int nameID, List<T> values)
        {
            RealizeProfilerPropertyStorage();
            PropertyArrays.Get(m_Arrays, nameID, values);
        }

        void SetArray<T>(int nameID, IReadOnlyList<T> values)
        {
            PropertyArrays.Set(m_Arrays, nameID, values);
            // A property of the material from here on, not an override of a variant (unmeasured).
            if (Compat.MaterialScriptNamesMeasured) m_ScriptSet.Add(nameID);
            RecordProfilerArrayWrite<T>(nameID, values.Count);
            MarkDirty();
        }
    }
}

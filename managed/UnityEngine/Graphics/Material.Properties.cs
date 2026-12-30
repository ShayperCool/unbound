using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.Rendering;

namespace UnityEngine
{
    public partial class Material
    {
        // ------------------------------------------------------------------ properties

        public bool HasProperty(string name) => HasProperty(Shader.PropertyToID(name));

        // A material has the properties its shader declares and the ones set from script; values
        // saved for other names stay unseen (measured, 6000.0, tests/projects/materials).
        public bool HasProperty(int nameID)
        {
            MainThreadCheck.Check("HasProperty");
            ValidateOnAccess();
            return Declared(nameID) != null || m_ScriptSet.Contains(nameID) || ScaleOffsetOf(nameID, out _);
        }

        ShaderPropertyType? Declared(int nameID)
        {
            RealizeProfilerPropertyStorage();
            return m_Shader?.PropertyById(nameID)?.Type;
        }

        bool SetFromScript<T>(int nameID, Dictionary<int, T> values) => m_ScriptSet.Contains(nameID) && values.ContainsKey(nameID);

        bool IsFloat(int nameID)
        {
            ValidateDeferredEditor();
            return Declared(nameID) is ShaderPropertyType.Float or ShaderPropertyType.Range || SetFromScript(nameID, m_Floats)
                || ScriptSetArray(nameID) is float[];
        }
        bool IsInteger(int nameID)
        {
            ValidateDeferredEditor();
            return Declared(nameID) == ShaderPropertyType.Int || SetFromScript(nameID, m_Ints);
        }
        bool IsVector(int nameID)
        {
            ValidateDeferredEditor();
            return Declared(nameID) is ShaderPropertyType.Color or ShaderPropertyType.Vector
                || SetFromScript(nameID, m_Vectors) || ScaleOffsetOf(nameID, out _) || ScriptSetArray(nameID) is Vector4[];
        }
        bool IsTexture(int nameID)
        {
            ValidateDeferredEditor();
            return Declared(nameID) == ShaderPropertyType.Texture || SetFromScript(nameID, m_Textures);
        }
        bool IsMatrix(int nameID)
        {
            ValidateDeferredEditor();
            RealizeProfilerPropertyStorage();
            return SetFromScript(nameID, m_Matrices) || ScriptSetArray(nameID) is Matrix4x4[];
        }

        /// <summary>An array set from script is a property of its element's kind, whose getter
        /// reads its first element (matches the Unity 6000.0.71f1 Editor, tests/projects/materialnames
        /// set.has._Fa, set.get._Va).</summary>
        object ScriptSetArray(int nameID) =>
            m_Arrays.Count == 0 || !m_ScriptSet.Contains(nameID) || !Compat.MaterialScriptNamesMeasured ? null : ScriptArray(nameID);
        /// <summary>Texture getters read every slot the material has, saved for another shader too.</summary>
        bool HasTextureSlot(int nameID) => IsTexture(nameID) || m_Textures.ContainsKey(nameID) || m_TextureNames.Contains(nameID);

        /// <summary>What a getter logs for a name the material does not have (it returns the default):
        /// nothing under the error shader (tests/projects/missingshader material.*, scripted.*).</summary>
        void Missing(int nameID, string kind)
        {
            if (m_Shader != null && m_Shader == ErrorShader) return;
            Debug.LogError($"Material '{m_Name}' with Shader '{(m_Shader != null ? m_Shader.name : "")}' doesn't have {kind} property '{Shader.IdToName(nameID)}'", this);
        }

        public bool HasFloat(string name) => IsFloat(Shader.PropertyToID(name));
        public bool HasFloat(int nameID) => IsFloat(nameID);
        public bool HasInt(string name) => IsFloat(Shader.PropertyToID(name));
        public bool HasInt(int nameID) => IsFloat(nameID);
        public bool HasInteger(string name) => IsInteger(Shader.PropertyToID(name));
        public bool HasInteger(int nameID) => IsInteger(nameID);
        public bool HasColor(string name) => IsVector(Shader.PropertyToID(name));
        public bool HasColor(int nameID) => IsVector(nameID);
        public bool HasVector(string name) => IsVector(Shader.PropertyToID(name));
        public bool HasVector(int nameID) => IsVector(nameID);
        public bool HasTexture(string name) => IsTexture(Shader.PropertyToID(name));
        public bool HasTexture(int nameID) => IsTexture(nameID);
        public bool HasMatrix(string name) => IsMatrix(Shader.PropertyToID(name));
        public bool HasMatrix(int nameID) => IsMatrix(nameID);

        /// <summary>
        /// The material's properties of a kind, its shader's and the ones set from script for names
        /// the shader does not declare, by property id (the order of <see cref="Shader.PropertyToID"/>:
        /// the engine's names first, then each name as it is first given one, a shader's as it
        /// loads, a texture's _ST, _TexelSize and _HDR right after it). A texture brings those
        /// vectors; an array set from script is a property of its element's kind (matches the Unity
        /// 6000.0.71f1 Editor, tests/projects/materialnames set.*, order.*; tests/projects/materials). Where the
        /// engine's names are not measured (<see cref="Shader.EngineOrderMeasured"/>), the shader's
        /// are listed in declaration order before the others.
        /// </summary>
        public string[] GetPropertyNames(MaterialPropertyType type)
        {
            RealizeProfilerPropertyStorage();
            var names = new List<string>();
            if (m_Shader != null)
                foreach (var p in m_Shader.m_Properties)
                {
                    switch (type)
                    {
                        case MaterialPropertyType.Float when p.Type is ShaderPropertyType.Float or ShaderPropertyType.Range:
                        case MaterialPropertyType.Int when p.Type == ShaderPropertyType.Int:
                        case MaterialPropertyType.Texture when p.Type == ShaderPropertyType.Texture:
                        case MaterialPropertyType.Vector when p.Type is ShaderPropertyType.Color or ShaderPropertyType.Vector:
                            names.Add(p.Name);
                            break;
                        case MaterialPropertyType.Vector when p.Type == ShaderPropertyType.Texture:
                            foreach (var suffix in Shader.TextureCompanionSuffixes) names.Add(p.Name + suffix);
                            break;
                    }
                }
            bool byId = Shader.EngineOrderMeasured;
            List<int> scripted = null;
            if (byId)
            {
                // The shader's names among the others, by id.
                foreach (var name in names) (scripted ??= new List<int>()).Add(Shader.PropertyToID(name));
                names.Clear();
            }
            // A declared name given a texture is listed among the textures too (a declared float:
            // tests/projects/materialnames declared_float_texture); its vectors and other kinds of
            // declared names are not measured and not listed.
            foreach (var id in Compat.MaterialScriptNamesMeasured ? m_ScriptSet : s_NoIds)
            {
                if (Declared(id) is ShaderPropertyType declared)
                {
                    if (type == MaterialPropertyType.Texture && declared != ShaderPropertyType.Texture && m_Textures.ContainsKey(id))
                        (scripted ??= new List<int>()).Add(id);
                    continue;
                }
                switch (type)
                {
                    case MaterialPropertyType.Float when m_Floats.ContainsKey(id) || ScriptArray(id) is float[]:
                    case MaterialPropertyType.Int when m_Ints.ContainsKey(id):
                    case MaterialPropertyType.Texture when m_Textures.ContainsKey(id):
                    case MaterialPropertyType.Matrix when m_Matrices.ContainsKey(id) || ScriptArray(id) is Matrix4x4[]:
                        (scripted ??= new List<int>()).Add(id);
                        break;
                    case MaterialPropertyType.Vector:
                        if (m_Vectors.ContainsKey(id) || ScriptArray(id) is Vector4[]) (scripted ??= new List<int>()).Add(id);
                        if (m_Textures.ContainsKey(id)) (scripted ??= new List<int>()).AddRange(Shader.TextureCompanionIds(id));
                        break;
                }
            }
            if (scripted != null)
            {
                scripted.Sort();
                for (int i = 0; i < scripted.Count; i++)
                {
                    var name = Shader.IdToName(scripted[i]);
                    if ((i == 0 || scripted[i] != scripted[i - 1]) && !names.Contains(name)) names.Add(name);
                }
            }
            return names.ToArray();
        }

        /// <summary>The array set from script for a name, if any (null for an empty one).</summary>
        object ScriptArray(int nameID) =>
            m_Arrays.TryGetValue(nameID, out var array) && array is Array { Length: > 0 } ? array : null;

        /// <summary>
        /// A copy (<c>new Material(source)</c>, Object.Instantiate) and a save of the material asset
        /// (AssetDatabase.SaveAssetIfDirty, SaveAssets, CreateAsset): the names set from script for
        /// which the shader has no property stop being the material's, of every kind, arrays and
        /// matrices too; a value its data holds (its shader declares it or its saved property sheet
        /// lists it as that kind) stays, unseen as a loaded material's is, and the others are gone
        /// (matches the Unity 6000.0.71f1 Editor, tests/projects/materialnames copy.*,
        /// instantiate.*, save_*, create.*, kinds.*; the renderer's own material and
        /// CopyPropertiesFromMaterial keep them). Not measured, kept as they are: a material
        /// variant, buffers, a declared name's values of another kind than the declared one; also
        /// not measured: whether a copy keeps the values of the names it drops (dropped, as a save
        /// does).
        /// </summary>
        internal void ForgetScriptNamesOutsideShader()
        {
            if (m_Parent != null || m_ScriptSet.Count == 0 || !Compat.MaterialScriptNamesMeasured) return;
            // A name the shader declares keeps every value set for it (unmeasured for values of
            // another kind than the declared one).
            List<int> ids = null;
            foreach (var id in m_ScriptSet)
                if (Declared(id) == null && !m_Buffers.ContainsKey(id)) (ids ??= new List<int>()).Add(id);
            if (ids == null) return;
            foreach (var id in ids)
            {
                m_Arrays.Remove(id);
                m_Matrices.Remove(id);
                if (!Keeps(id, SheetKind.Floats))
                {
                    m_Floats.Remove(id);
                    m_State.m_ValidatedFloats?.Remove(id);
                    m_RawBindings.Remove(id);
                }
                if (!Keeps(id, SheetKind.Ints)) m_Ints.Remove(id);
                if (!Keeps(id, SheetKind.Colors))
                {
                    m_Vectors.Remove(id);
                    m_VectorsAfterTexture.Remove(id);
                }
                if (!Keeps(id, SheetKind.Textures) && !m_TextureNames.Contains(id) && m_Textures.Remove(id, out var slot))
                {
                    slot.Texture = null;
                    (m_State.m_SpareSlots ??= new List<TextureSlot>()).Add(slot);
                }
                m_ScriptSet.Remove(id);
            }
            MarkChanged();
        }

        /// <summary>Whether the material's data holds a value of a kind for a name its shader does
        /// not declare: its saved property sheet lists it so (a colour set for a name the data
        /// saves as a float is not kept: tests/projects/materialnames kinds.*).</summary>
        bool Keeps(int id, SheetKind kind) => m_Sheet != null && m_Sheet.List(kind).Contains(id);

        public void SetFloat(string name, float value) => SetFloat(Shader.PropertyToID(name), value);

        /// <summary>True when two normal, same-sign IEEE-754 floats differ by at most 4 ULPs,
        /// covering cross-runtime float32 vs double-intermediate evaluation differences (such as
        /// TextMeshPro <c>ShaderUtilities.UpdateShaderRatios</c>) without suppressing real edits.</summary>
        internal static bool IsWithinCrossRuntimeFloatDrift(float held, float value)
        {
            if (held == value) return true;
            if (!float.IsNormal(held) || !float.IsNormal(value)) return false;
            int a = BitConverter.SingleToInt32Bits(held);
            int b = BitConverter.SingleToInt32Bits(value);
            if ((a ^ b) < 0) return false;
            return Math.Abs((long)a - (long)b) <= 4;
        }

        public void SetFloat(int nameID, float value)
        {
            MainThreadCheck.Check("SetFloatImpl");
            TouchSheet(validateDeferred: false);
            // The value the material's data holds, written again, leaves an asset clean (matches the
            // Unity 6000.0.71f1 Editor, tests/projects/urpwrites same.LitCleanSame); a variant's
            // value it takes from its parent is no data of its own: the write makes it an override.
            // On persistent assets, a 1-4 ULP drift on an already-stored non-zero float (for example
            // CoreCLR strict float32 vs Mono double-intermediate evaluation in ShaderUtilities) also
            // keeps the stored value so the asset is not spuriously dirtied on open.
            bool ownHeld = m_Floats.TryGetValue(nameID, out var held) && !m_RawBindings.Contains(nameID)
                && m_State.m_ValidatedFloats?.ContainsKey(nameID) != true
                && (m_Parent == null || m_Own?.Contains(nameID) == true);
            if (ownHeld && IsPersistentAsset && held != value && IsWithinCrossRuntimeFloatDrift(held, value))
                value = held;
            bool same = ownHeld && held == value;
            bool gpuSame = same && FloatBits.Same(held, value) && PendingEditorValidation == PendingValidation.None && !m_Dirty && m_Handle != 0;
            m_RawBindings.Remove(nameID);
            m_Floats[nameID] = value;
            RecordProfilerPropertyWrite(nameID, ShaderProfilerPropertyType.Float);
            ScriptSet(nameID);
            m_State.m_ValidatedFloats?.Remove(nameID);
            if (PendingEditorValidation != PendingValidation.None)
            {
                // The editor sees the value written by the caller; the material then reads and
                // draws with the written value while its data holds the validation's (a blend
                // factor its mode's; tests/projects/modelimport BuiltinBlend,
                // tests/projects/materialvalidation LaterWrittenCutout, tests/projects/urpwrites
                // edit.LitStaleSrcBlend).
                ValidateDeferredEditor();
                if (m_Floats.TryGetValue(nameID, out var validated) && validated != value)
                    (m_State.m_ValidatedFloats ??= new Dictionary<int, (float, float)>())[nameID] = (value, validated);
                m_Floats[nameID] = value;
            }
            if (gpuSame) MarkUnchangedGpu(markAssetDirty: false);
            else if (same) MarkChanged();
            else MarkDirty();
        }

        public float GetFloat(string name) => GetFloat(Shader.PropertyToID(name));

        internal bool TryGetStoredFloat(int nameID, out float value) => m_Floats.TryGetValue(nameID, out value);

        public float GetFloat(int nameID)
        {
            MainThreadCheck.Check("GetFloatImpl");
            TouchSheet();
            Inherit();
            if (!IsFloat(nameID)) { Missing(nameID, "a float or range"); return 0f; }
            if (m_Floats.TryGetValue(nameID, out var f)) return ConvertsProperty(nameID) ? Mathf.LinearToGammaSpace(Mathf.GammaToLinearSpace(f)) : f;
            if (m_Ints.TryGetValue(nameID, out var i)) return i;
            if (ScriptSetArray(nameID) is float[] floats) return floats[0];
            return m_Shader != null && m_Shader.TryGetDefault(Shader.IdToName(nameID), out var info) ? info.DefaultValue.x : 0f;
        }

        public void SetInt(string name, int value) => SetFloat(name, value);
        public void SetInt(int nameID, int value) => SetFloat(nameID, value);
        public int GetInt(string name) => (int)GetFloat(name);
        public int GetInt(int nameID) => (int)GetFloat(nameID);

        public void SetInteger(string name, int value) => SetInteger(Shader.PropertyToID(name), value);

        public void SetInteger(int nameID, int value)
        {
            TouchSheet();
            bool gpuSame = !m_Dirty && m_Handle != 0 && PendingEditorValidation == PendingValidation.None
                && (m_Parent == null || m_Own?.Contains(nameID) == true)
                && m_Ints.TryGetValue(nameID, out var held) && held == value;
            m_Ints[nameID] = value;
            RecordProfilerPropertyWrite(nameID, ShaderProfilerPropertyType.Int);
            ScriptSet(nameID);
            if (gpuSame) MarkUnchangedGpu(markAssetDirty: true);
            else MarkDirty();
        }

        public int GetInteger(string name) => GetInteger(Shader.PropertyToID(name));
        public int GetInteger(int nameID)
        {
            TouchSheet();
            if (!IsInteger(nameID)) { Missing(nameID, "an int"); return 0; }
            if (m_Ints.TryGetValue(nameID, out var i)) return i;
            if (m_Floats.TryGetValue(nameID, out var f)) return (int)f;
            return m_Shader != null && m_Shader.PropertyById(nameID) is ShaderPropertyInfo info ? (int)info.DefaultValue.x : 0;
        }

        public void SetColor(string name, Color value) => SetVector(Shader.PropertyToID(name), value);
        public void SetColor(int nameID, Color value) => SetVector(nameID, value);
        public Color GetColor(string name) => GetVector(Shader.PropertyToID(name));
        public Color GetColor(int nameID) => GetVector(nameID);

        public void SetVector(string name, Vector4 value) => SetVector(Shader.PropertyToID(name), value);

        public void SetVector(int nameID, Vector4 value)
        {
            TouchSheet(validateDeferred: false);
            if (ScaleOffsetOf(nameID, out var texture))
            {
                var scale = new Vector2(value.x, value.y);
                var offset = new Vector2(value.z, value.w);
                TextureSlot existingSlot = null;
                bool stSame = !m_Dirty && m_Handle != 0 && PendingEditorValidation == PendingValidation.None
                    && (m_Parent == null || m_Own?.Contains(texture) == true)
                    && m_Textures.TryGetValue(texture, out existingSlot)
                    && FloatBits.Same(existingSlot.Scale, scale) && FloatBits.Same(existingSlot.Offset, offset);
                var slot = existingSlot ?? Slot(texture);
                slot.Scale = scale;
                slot.Offset = offset;
                RecordProfilerTextureWrite(texture);
                ValidateDeferredEditor();
                if (stSame) MarkUnchangedGpu(markAssetDirty: true);
                else MarkDirty();
                return;
            }
            bool gpuSame = !m_Dirty && m_Handle != 0 && PendingEditorValidation == PendingValidation.None
                && (m_Parent == null || m_Own?.Contains(nameID) == true)
                && !m_RawBindings.Contains(nameID)
                && m_VectorsAfterTexture.Contains(nameID)
                && m_Vectors.TryGetValue(nameID, out var held) && FloatBits.Same(held, value);
            m_RawBindings.Remove(nameID);
            m_Vectors[nameID] = value;
            m_VectorsAfterTexture.Add(nameID);
            RecordProfilerPropertyWrite(nameID, ShaderProfilerPropertyType.Vector);
            ScriptSet(nameID);
            ValidateDeferredEditor();
            if (gpuSame) MarkUnchangedGpu(markAssetDirty: true);
            else MarkDirty();
        }

        public Vector4 GetVector(string name) => GetVector(Shader.PropertyToID(name));

        public Vector4 GetVector(int nameID)
        {
            TouchSheet();
            Inherit();
            if (!IsVector(nameID)) { Missing(nameID, "a color"); return Vector4.zero; }
            if (m_Vectors.TryGetValue(nameID, out var v))
                return ConvertsProperty(nameID) ? (Vector4)((Color)v).linear.gamma : v;
            if (ScaleOffsetOf(nameID, out var texture))
            {
                var scale = GetTextureScale(texture);
                var offset = GetTextureOffset(texture);
                return new Vector4(scale.x, scale.y, offset.x, offset.y);
            }
            if (ScriptSetArray(nameID) is Vector4[] vectors) return vectors[0];
            var value = m_Shader != null && m_Shader.TryGetDefault(Shader.IdToName(nameID), out var info) ? info.DefaultValue : Vector4.zero;
            return ConvertsProperty(nameID) ? (Vector4)((Color)value).linear.gamma : value;
        }

        public void SetMatrix(string name, Matrix4x4 value) => SetMatrix(Shader.PropertyToID(name), value);

        public void SetMatrix(int nameID, Matrix4x4 value)
        {
            TouchSheet();
            bool gpuSame = !m_Dirty && m_Handle != 0 && PendingEditorValidation == PendingValidation.None
                && (m_Parent == null || m_Own?.Contains(nameID) == true)
                && m_Matrices.TryGetValue(nameID, out var held) && SameMatrixBits(held, value);
            m_Matrices[nameID] = value;
            RecordProfilerPropertyWrite(nameID, ShaderProfilerPropertyType.Matrix);
            ScriptSet(nameID);
            if (gpuSame) MarkUnchangedGpu(markAssetDirty: true);
            else MarkDirty();
        }

        public Matrix4x4 GetMatrix(string name) => GetMatrix(Shader.PropertyToID(name));

        public Matrix4x4 GetMatrix(int nameID)
        {
            TouchSheet();
            if (!IsMatrix(nameID)) { Missing(nameID, "a matrix"); return Matrix4x4.identity; }
            if (m_Matrices.TryGetValue(nameID, out var m)) return m;
            return ScriptSetArray(nameID) is Matrix4x4[] matrices ? matrices[0] : Matrix4x4.identity;
        }

        static bool SameMatrixBits(in Matrix4x4 a, in Matrix4x4 b) =>
            FloatBits.Same(a.m00, b.m00) && FloatBits.Same(a.m01, b.m01) && FloatBits.Same(a.m02, b.m02) && FloatBits.Same(a.m03, b.m03)
            && FloatBits.Same(a.m10, b.m10) && FloatBits.Same(a.m11, b.m11) && FloatBits.Same(a.m12, b.m12) && FloatBits.Same(a.m13, b.m13)
            && FloatBits.Same(a.m20, b.m20) && FloatBits.Same(a.m21, b.m21) && FloatBits.Same(a.m22, b.m22) && FloatBits.Same(a.m23, b.m23)
            && FloatBits.Same(a.m30, b.m30) && FloatBits.Same(a.m31, b.m31) && FloatBits.Same(a.m32, b.m32) && FloatBits.Same(a.m33, b.m33);
    }
}

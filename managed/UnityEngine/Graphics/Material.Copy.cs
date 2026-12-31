using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.Rendering;

namespace UnityEngine
{
    public partial class Material
    {
        void CopyFrom(Material source)
        {
            m_Shader = source.m_Shader;
            m_State.m_UnresolvedShader = source.m_State.m_UnresolvedShader;
            // Copies share the sheet until one of them changes it.
            m_Sheet = source.m_Sheet;
            if (m_Sheet != null) m_Sheet.Shared = true;
            m_CustomRenderQueue = source.m_CustomRenderQueue;
            m_SerializedQueue = source.m_SerializedQueue;
            m_State.m_SerializedInstancing = source.m_State.m_SerializedInstancing;
            m_State.m_SerializedDoubleSidedGI = source.m_State.m_SerializedDoubleSidedGI;
            m_State.m_SerializedGIFlags = source.m_State.m_SerializedGIFlags;
            foreach (var p in source.m_Floats) m_Floats[p.Key] = p.Value;
            foreach (var p in source.m_Ints) m_Ints[p.Key] = p.Value;
            foreach (var p in source.m_Vectors) m_Vectors[p.Key] = p.Value;
            AddAll(m_VectorsAfterTexture, source.m_VectorsAfterTexture);
            foreach (var p in source.m_Matrices) m_Matrices[p.Key] = p.Value;
            foreach (var p in source.m_Textures)
            {
                // A slot this material already has is reused (ResetToCopyOf).
                if (!m_Textures.TryGetValue(p.Key, out var slot)) m_Textures[p.Key] = slot = NewSlot();
                slot.Texture = p.Value.Texture;
                slot.Unresolved = p.Value.Unresolved;
                slot.Element = p.Value.Element;
                slot.ElementBinding = p.Value.ElementBinding;
                slot.Scale = p.Value.Scale;
                slot.Offset = p.Value.Offset;
            }
            foreach (var p in source.m_Buffers) m_Buffers[p.Key] = p.Value;
            if (source.m_State.m_ConstantBufferRanges != null && source.m_State.m_ConstantBufferRanges.Count > 0)
            {
                m_State.m_ConstantBufferRanges ??= new Dictionary<int, (int, int)>();
                foreach (var p in source.m_State.m_ConstantBufferRanges)
                    m_State.m_ConstantBufferRanges[p.Key] = p.Value;
            }
            foreach (var p in source.m_Arrays)
            {
                // An array this material already has of the same type and length is reused (ResetToCopyOf).
                var from = (Array)p.Value;
                if (m_Arrays.TryGetValue(p.Key, out var mine) && mine is Array to && to.GetType() == from.GetType() && to.Length == from.Length)
                    Array.Copy(from, to, from.Length);
                else
                    m_Arrays[p.Key] = from.Clone();
            }
            foreach (var k in source.m_Keywords) m_Keywords.Add(k);
            m_KeywordExtras.AddRange(source.m_KeywordExtras);
            if (source.m_DisabledPasses == null) m_DisabledPasses = null;
            else (m_DisabledPasses ??= new DisabledPassList()).CopyFrom(source.m_DisabledPasses);
            AddAll(m_ScriptSet, source.m_ScriptSet);
            AddAll(m_RawBindings, source.m_RawBindings);
            AddAll(m_TextureNames, source.m_TextureNames);
            foreach (var t in source.m_Tags) m_Tags[t.Key] = t.Value;
            m_EnableInstancing = source.m_EnableInstancing;
            m_GIFlags = source.m_GIFlags;
            MarkChanged();
        }

        /// <summary>Takes every setting of <paramref name="saved"/> (the material read from its file
        /// again), optionally destroying it (<see cref="Resources.UnloadAsset"/> passes true;
        /// in-place model reimport passes false so hierarchy remapping still sees it until teardown).</summary>
        internal void RevertTo(Material saved, bool destroySaved = true)
        {
            m_Tags.Clear();
            CopyProperties(saved);
            m_Shader = saved.m_Shader;
            StopMeasuringPropertyStorage();
            m_State.m_UnresolvedShader = saved.m_State.m_UnresolvedShader;
            m_DoubleSidedGI = saved.m_DoubleSidedGI;
            if (Compat.MaterialReloadWrappersMeasured)
            {
                m_Name = saved.m_Name;
                hideFlags = saved.hideFlags;
            }
            if (destroySaved) DestroyImmediate(saved, true);
        }

        /// <summary>Remaps shader and bound texture references when an asset is reimported in place
        /// so materials point at surviving kept objects instead of destroyed temporary copies.</summary>
        internal void RemapObjectReferences(Func<Object, Object> map)
        {
            if (map == null) return;
            bool changed = false;
            if (m_Shader != null && map(m_Shader) is Shader mappedShader && !ReferenceEquals(mappedShader, m_Shader))
            {
                m_Shader = mappedShader;
                changed = true;
            }
            foreach (var slot in m_Textures.Values)
            {
                if (slot != null && slot.Texture != null && map(slot.Texture) is Texture mappedTex && !ReferenceEquals(mappedTex, slot.Texture))
                {
                    slot.Texture = mappedTex;
                    changed = true;
                }
            }
            if (changed)
            {
                MarkChanged();
                m_State.m_TextureSyncEpoch = -1;
            }
        }

        /// <summary>
        /// Documented (6000.0): copies the property values, keywords, render queue and global
        /// illumination flags of <paramref name="mat"/>; the shader stays. A variant's values are
        /// read as its getters answer them. The queue is the override as stored (-1: none); whether
        /// Unity copies the source's effective queue instead is not measured. Double-sided GI is
        /// not named and is not copied. Into a variant the values are not made overrides (not
        /// measured): a later change of the parent can replace them, with a warning. A material
        /// copied onto itself is the documented result unchanged.
        /// </summary>
        public void CopyPropertiesFromMaterial(Material mat)
        {
            if (mat == null) throw new ArgumentNullException(nameof(mat));
            if (m_Parent != null && mat != this)
                Unbound.Runtime.Stubs.Ignored("Material.CopyPropertiesFromMaterial into a material variant",
                    "copies the values without making them overrides: a later change of the parent can replace them");
            CopyProperties(mat);
        }

        void CopyProperties(Material mat)
        {
            mat.Inherit();
            Inherit();
            if (mat == this) return;
            var snap = CaptureProfilerCopySnapshot(mat);
            // The material keeps its shader and the reference its data holds for it
            // (tests/projects/missingshader saved_after.copy_*).
            var shaderBefore = m_Shader;
            var referenceBefore = m_State.m_UnresolvedShader;
            ClearForCopyOf(mat);
            CopyFrom(mat);
            m_Shader = shaderBefore;
            m_State.m_UnresolvedShader = referenceBefore;
            ApplyProfilerCopyPropertiesFrom(mat, snap);
        }

        /// <summary><see cref="CopyPropertiesFromMaterial"/> for Unbound's own materials made from
        /// another (a terrain's passes from its template), without the variant warning.</summary>
        internal void CopyPropertiesKeepingShader(Material mat) => CopyProperties(mat);

        /// <summary>Empties the values before <see cref="CopyFrom"/> copies <paramref name="source"/>'s;
        /// texture slots and arrays the source also has are kept for it to fill.</summary>
        void ClearForCopyOf(Material source)
        {
            StopMeasuringPropertyStorage();
            m_Floats.Clear(); m_Ints.Clear(); m_Vectors.Clear(); m_Matrices.Clear(); m_Keywords.Clear(); m_KeywordExtras.Clear();
            m_State.m_ValidatedFloats = null;
            m_ScriptSet.Clear(); m_TextureNames.Clear(); m_RawBindings.Clear(); m_VectorsAfterTexture.Clear();
            m_Buffers.Clear();
            m_State.m_ConstantBufferRanges?.Clear();
            foreach (var id in m_Arrays.Keys)
                if (!source.m_Arrays.ContainsKey(id)) m_Arrays.Remove(id);
            foreach (var p in m_Textures)
                if (!source.m_Textures.ContainsKey(p.Key))
                {
                    p.Value.Texture = null;
                    (m_State.m_SpareSlots ??= new List<TextureSlot>()).Add(p.Value);
                    m_Textures.Remove(p.Key);
                }
        }

        /// <summary>Makes this material what <c>new Material(source) { parent = null }</c> makes,
        /// keeping its identity (a renderer's material under a property block, made again after
        /// the material or the block changed).</summary>
        internal void ResetToCopyOf(Material source)
        {
            m_State.m_ProfilerBlockSource = null;
            m_State.m_SortMaterialInstanceId = 0;
            source.Inherit();
            ClearForCopyOf(source);
            m_Tags.Clear();
            CopyFrom(source);
            m_DoubleSidedGI = source.m_DoubleSidedGI;
            m_Name = source.m_Name;
            if (source.m_Locked == null) m_Locked = null;
            else if (m_Locked == null) m_Locked = new HashSet<int>(source.m_Locked);
            else
            {
                m_Locked.Clear();
                AddAll(m_Locked, source.m_Locked);
            }
            parent = null;
        }

        internal sealed class UndoSnapshot
        {
            internal Shader Shader;
            internal ObjectRef? UnresolvedShader;
            internal Dictionary<int, (float Written, float Saved)> ValidatedFloats;
            internal int CustomRenderQueue;
            internal int SerializedQueue;
            internal bool SerializedInstancing;
            internal bool SerializedDoubleSidedGI;
            internal MaterialGlobalIlluminationFlags SerializedGIFlags;
            internal Dictionary<int, float> Floats;
            internal Dictionary<int, int> Ints;
            internal Dictionary<int, Vector4> Vectors;
            internal Dictionary<int, Matrix4x4> Matrices;
            internal Dictionary<int, (Texture Texture, ObjectRef? Unresolved, RenderTextureSubElement Element, bool ElementBinding, Vector2 Scale, Vector2 Offset)> Textures;
            internal Dictionary<int, object> Buffers;
            internal Dictionary<int, object> Arrays;
            internal HashSet<string> Keywords;
            internal List<string> KeywordExtras;
            internal Dictionary<string, string> Tags;
            internal bool EnableInstancing;
            internal MaterialGlobalIlluminationFlags GIFlags;
            internal bool DoubleSidedGI;
            internal Material Parent;
            internal HashSet<int> Own;
            internal HashSet<int> Locked;
            internal bool AllowLocking;
            internal MaterialSerializedProperty OwnSerialized;
            internal MaterialSerializedProperty LockedSerialized;
            internal DisabledPassList DisabledPasses;
            internal bool InheritQueue;
            internal bool InheritFlags;
            internal bool InheritKeywords;
            internal SavedSheet Sheet;
            internal HashSet<int> ScriptSet;
            internal HashSet<int> RawBindings;
            internal HashSet<int> VectorsAfterTexture;
            internal HashSet<int> TextureNames;
            internal Dictionary<int, (int Offset, int Size)> ConstantBufferRanges;

            internal bool SameAs(UndoSnapshot other)
            {
                if (other == null) return false;
                if (Shader != other.Shader || !Nullable.Equals(UnresolvedShader, other.UnresolvedShader)
                    || CustomRenderQueue != other.CustomRenderQueue || SerializedQueue != other.SerializedQueue
                    || SerializedInstancing != other.SerializedInstancing || SerializedDoubleSidedGI != other.SerializedDoubleSidedGI || SerializedGIFlags != other.SerializedGIFlags
                    || EnableInstancing != other.EnableInstancing || GIFlags != other.GIFlags || DoubleSidedGI != other.DoubleSidedGI
                    || Parent != other.Parent || AllowLocking != other.AllowLocking
                    || OwnSerialized != other.OwnSerialized || LockedSerialized != other.LockedSerialized
                    || InheritQueue != other.InheritQueue || InheritFlags != other.InheritFlags || InheritKeywords != other.InheritKeywords)
                    return false;
                if (!DisabledPassesEqual(DisabledPasses, other.DisabledPasses))
                    return false;
                if ((Sheet == null) != (other.Sheet == null) || (Sheet != null && !Sheet.SameAs(other.Sheet)))
                    return false;
                return DictEqual(Floats, other.Floats) && DictEqual(Ints, other.Ints) && DictEqual(Vectors, other.Vectors)
                    && DictEqual(Matrices, other.Matrices) && DictEqual(Textures, other.Textures) && DictEqual(Tags, other.Tags)
                    && DictEqual(Buffers, other.Buffers) && EmptyOrDictEqual(ConstantBufferRanges, other.ConstantBufferRanges) && ArraysEqual(Arrays, other.Arrays)
                    && EmptyOrDictEqual(ValidatedFloats, other.ValidatedFloats)
                    && SetEqual(Keywords, other.Keywords) && ListEqual(KeywordExtras, other.KeywordExtras)
                    && SetEqual(Own, other.Own) && EmptyOrSetEqual(Locked, other.Locked)
                    && SetEqual(ScriptSet, other.ScriptSet) && SetEqual(RawBindings, other.RawBindings)
                    && SetEqual(VectorsAfterTexture, other.VectorsAfterTexture) && SetEqual(TextureNames, other.TextureNames);
            }

            static bool DisabledPassesEqual(DisabledPassList a, DisabledPassList b)
            {
                bool aEmpty = a == null || a.Count == 0;
                bool bEmpty = b == null || b.Count == 0;
                if (aEmpty && bEmpty) return true;
                if (aEmpty || bEmpty) return false;
                return a.SequenceEquals(b);
            }

            static bool EmptyOrDictEqual<TK, TV>(Dictionary<TK, TV> a, Dictionary<TK, TV> b)
            {
                bool aEmpty = a == null || a.Count == 0;
                bool bEmpty = b == null || b.Count == 0;
                if (aEmpty && bEmpty) return true;
                if (aEmpty || bEmpty) return false;
                return DictEqual(a, b);
            }

            static bool EmptyOrSetEqual<T>(HashSet<T> a, HashSet<T> b)
            {
                bool aEmpty = a == null || a.Count == 0;
                bool bEmpty = b == null || b.Count == 0;
                if (aEmpty && bEmpty) return true;
                if (aEmpty || bEmpty || a.Count != b.Count) return false;
                return a.SetEquals(b);
            }

            static bool DictEqual<TK, TV>(Dictionary<TK, TV> a, Dictionary<TK, TV> b)
            {
                if (a.Count != b.Count) return false;
                foreach (var p in a)
                    if (!b.TryGetValue(p.Key, out var v) || !EqualityComparer<TV>.Default.Equals(p.Value, v)) return false;
                return true;
            }

            static bool ArraysEqual(Dictionary<int, object> a, Dictionary<int, object> b)
            {
                if (a.Count != b.Count) return false;
                foreach (var p in a)
                {
                    if (!b.TryGetValue(p.Key, out var bv)) return false;
                    if (ReferenceEquals(p.Value, bv)) continue;
                    if (p.Value is not Array arrA || bv is not Array arrB
                        || arrA.GetType() != arrB.GetType() || arrA.Length != arrB.Length)
                        return false;
                    for (int i = 0; i < arrA.Length; i++)
                        if (!Equals(arrA.GetValue(i), arrB.GetValue(i))) return false;
                }
                return true;
            }

            static bool ListEqual(List<string> a, List<string> b)
            {
                if (a.Count != b.Count) return false;
                for (int i = 0; i < a.Count; i++)
                    if (!string.Equals(a[i], b[i], StringComparison.Ordinal)) return false;
                return true;
            }

            static bool SetEqual<T>(HashSet<T> a, HashSet<T> b)
            {
                if (a == null && b == null) return true;
                if (a == null || b == null || a.Count != b.Count) return false;
                return a.SetEquals(b);
            }
        }

        internal UndoSnapshot CaptureUndoSnapshot()
        {
            var textures = new Dictionary<int, (Texture, ObjectRef?, RenderTextureSubElement, bool, Vector2, Vector2)>(m_Textures.Count);
            foreach (var p in m_Textures)
                textures[p.Key] = (p.Value.Texture, p.Value.Unresolved, p.Value.Element, p.Value.ElementBinding, p.Value.Scale, p.Value.Offset);
            var arrays = new Dictionary<int, object>(m_Arrays.Count);
            foreach (var p in m_Arrays)
                arrays[p.Key] = p.Value is Array arr ? arr.Clone() : p.Value;
            return new UndoSnapshot
            {
                Shader = m_Shader,
                UnresolvedShader = m_State.m_UnresolvedShader,
                ValidatedFloats = m_State.m_ValidatedFloats != null ? new Dictionary<int, (float, float)>(m_State.m_ValidatedFloats) : null,
                CustomRenderQueue = m_CustomRenderQueue,
                SerializedQueue = m_SerializedQueue,
                SerializedInstancing = m_State.m_SerializedInstancing,
                SerializedDoubleSidedGI = m_State.m_SerializedDoubleSidedGI,
                SerializedGIFlags = m_State.m_SerializedGIFlags,
                Floats = new Dictionary<int, float>(m_Floats),
                Ints = new Dictionary<int, int>(m_Ints),
                Vectors = new Dictionary<int, Vector4>(m_Vectors),
                Matrices = new Dictionary<int, Matrix4x4>(m_Matrices),
                Textures = textures,
                Buffers = new Dictionary<int, object>(m_Buffers),
                ConstantBufferRanges = m_State.m_ConstantBufferRanges is { Count: > 0 }
                    ? new Dictionary<int, (int Offset, int Size)>(m_State.m_ConstantBufferRanges)
                    : null,
                Arrays = arrays,
                Keywords = new HashSet<string>(m_Keywords),
                KeywordExtras = new List<string>(m_KeywordExtras),
                Tags = new Dictionary<string, string>(m_Tags),
                EnableInstancing = m_EnableInstancing,
                GIFlags = m_GIFlags,
                DoubleSidedGI = m_DoubleSidedGI,
                Parent = m_Parent,
                Own = m_Own != null ? new HashSet<int>(m_Own) : null,
                Locked = m_Locked != null ? new HashSet<int>(m_Locked) : null,
                AllowLocking = m_State.m_AllowLocking,
                OwnSerialized = m_State.m_OwnSerialized,
                LockedSerialized = m_State.m_LockedSerialized,
                DisabledPasses = m_DisabledPasses?.Clone(),
                InheritQueue = m_InheritQueue,
                InheritFlags = m_InheritFlags,
                InheritKeywords = m_InheritKeywords,
                Sheet = m_Sheet?.Clone(),
                ScriptSet = new HashSet<int>(m_ScriptSet),
                RawBindings = new HashSet<int>(m_RawBindings),
                VectorsAfterTexture = new HashSet<int>(m_VectorsAfterTexture),
                TextureNames = new HashSet<int>(m_TextureNames),
            };
        }

        internal void RestoreUndoSnapshot(UndoSnapshot s)
        {
            if (s == null) return;
            StopMeasuringPropertyStorage();
            m_Shader = s.Shader;
            m_State.m_UnresolvedShader = s.UnresolvedShader;
            m_State.m_ValidatedFloats = s.ValidatedFloats != null ? new Dictionary<int, (float, float)>(s.ValidatedFloats) : null;
            m_CustomRenderQueue = s.CustomRenderQueue;
            m_SerializedQueue = s.SerializedQueue;
            m_State.m_SerializedInstancing = s.SerializedInstancing;
            m_State.m_SerializedDoubleSidedGI = s.SerializedDoubleSidedGI;
            m_State.m_SerializedGIFlags = s.SerializedGIFlags;
            m_Floats.Clear(); foreach (var p in s.Floats) m_Floats[p.Key] = p.Value;
            m_Ints.Clear(); foreach (var p in s.Ints) m_Ints[p.Key] = p.Value;
            m_Vectors.Clear(); foreach (var p in s.Vectors) m_Vectors[p.Key] = p.Value;
            m_Matrices.Clear(); foreach (var p in s.Matrices) m_Matrices[p.Key] = p.Value;
            m_Textures.Clear();
            foreach (var p in s.Textures)
            {
                var slot = NewSlot();
                slot.Texture = p.Value.Texture;
                slot.Unresolved = p.Value.Unresolved;
                slot.Element = p.Value.Element;
                slot.ElementBinding = p.Value.ElementBinding;
                slot.Scale = p.Value.Scale;
                slot.Offset = p.Value.Offset;
                m_Textures[p.Key] = slot;
            }
            m_Buffers.Clear(); foreach (var p in s.Buffers) m_Buffers[p.Key] = p.Value;
            if (s.ConstantBufferRanges is { Count: > 0 })
            {
                m_State.m_ConstantBufferRanges ??= new Dictionary<int, (int Offset, int Size)>(s.ConstantBufferRanges.Count);
                m_State.m_ConstantBufferRanges.Clear();
                foreach (var p in s.ConstantBufferRanges) m_State.m_ConstantBufferRanges[p.Key] = p.Value;
            }
            else
            {
                m_State.m_ConstantBufferRanges?.Clear();
            }
            m_Arrays.Clear(); foreach (var p in s.Arrays) m_Arrays[p.Key] = p.Value is Array arr ? arr.Clone() : p.Value;
            m_Keywords.Clear(); foreach (var k in s.Keywords) m_Keywords.Add(k);
            m_KeywordExtras.Clear(); m_KeywordExtras.AddRange(s.KeywordExtras);
            m_Tags.Clear(); foreach (var t in s.Tags) m_Tags[t.Key] = t.Value;
            m_EnableInstancing = s.EnableInstancing;
            m_GIFlags = s.GIFlags;
            m_DoubleSidedGI = s.DoubleSidedGI;
            m_Parent = s.Parent;
            m_Own = s.Own != null ? new HashSet<int>(s.Own) : null;
            m_Locked = s.Locked != null ? new HashSet<int>(s.Locked) : null;
            m_State.m_AllowLocking = s.AllowLocking;
            m_State.m_OwnSerialized = s.OwnSerialized;
            m_State.m_LockedSerialized = s.LockedSerialized;
            m_DisabledPasses = s.DisabledPasses?.Clone();
            m_InheritQueue = s.InheritQueue;
            m_InheritFlags = s.InheritFlags;
            m_InheritKeywords = s.InheritKeywords;
            m_Sheet = s.Sheet?.Clone();
            m_ScriptSet.Clear(); foreach (var id in s.ScriptSet) m_ScriptSet.Add(id);
            m_RawBindings.Clear(); foreach (var id in s.RawBindings) m_RawBindings.Add(id);
            m_VectorsAfterTexture.Clear(); foreach (var id in s.VectorsAfterTexture) m_VectorsAfterTexture.Add(id);
            m_TextureNames.Clear(); foreach (var id in s.TextureNames) m_TextureNames.Add(id);
            m_InheritedVersion = -1;
            MarkChanged();
        }

        /// <summary>Copies the properties this material's shader declares (measured: a shader
        /// without _MainTex gets no texture slot), the states of the keywords both shaders declare,
        /// and the settings every material has: double-sided GI, instancing, render queue (the
        /// override as stored, as <see cref="CopyPropertiesFromMaterial"/>) and GI flags
        /// (documented, 6000.0). Keyword states are not copied while either keyword space is
        /// unknown (warns). Into a variant, as <see cref="CopyPropertiesFromMaterial"/>.</summary>
        public void CopyMatchingPropertiesFromMaterial(Material mat)
        {
            if (mat == null) throw new ArgumentNullException(nameof(mat));
            mat.Inherit();
            Inherit();
            if (mat == this) return;
            if (m_Parent != null)
                Unbound.Runtime.Stubs.Ignored("Material.CopyMatchingPropertiesFromMaterial into a material variant",
                    "copies the values without making them overrides: a later change of the parent can replace them");
            RecordProfilerCopyMatchingPropertiesFrom(mat);
            bool Declares(int id) => Declared(id) != null;
            foreach (var p in mat.m_Floats) if (Declares(p.Key)) m_Floats[p.Key] = p.Value;
            foreach (var p in mat.m_Ints) if (Declares(p.Key)) m_Ints[p.Key] = p.Value;
            foreach (var p in mat.m_Vectors) if (Declares(p.Key)) m_Vectors[p.Key] = p.Value;
            foreach (var p in mat.m_Matrices) if (Declares(p.Key)) m_Matrices[p.Key] = p.Value;
            foreach (var p in mat.m_Textures)
                if (Declares(p.Key)) m_Textures[p.Key] = new TextureSlot { Texture = p.Value.Texture, Unresolved = p.Value.Unresolved, Element = p.Value.Element, ElementBinding = p.Value.ElementBinding, Scale = p.Value.Scale, Offset = p.Value.Offset };
            CopyMatchingKeywords(mat);
            m_DoubleSidedGI = mat.m_DoubleSidedGI;
            m_EnableInstancing = mat.m_EnableInstancing;
            m_CustomRenderQueue = mat.m_CustomRenderQueue;
            m_GIFlags = mat.m_GIFlags;
            MarkDirty();
        }

        /// <summary>A keyword both keyword spaces declare is on here when it is on there. Names
        /// either space does not declare, and given again or empty, stay as they are.</summary>
        void CopyMatchingKeywords(Material mat)
        {
            if (m_Keywords.Count == 0 && mat.m_Keywords.Count == 0) return;
            var mine = KeywordDeclarations;
            var theirs = mat.KeywordDeclarations;
            if (mine == null || theirs == null)
            {
                Unbound.Runtime.Stubs.Ignored("Material.CopyMatchingPropertiesFromMaterial keyword states",
                    "are not copied: whether both shaders declare a keyword is not known");
                return;
            }
            bool Both(string k) => mine.IndexOf(k) >= 0 && theirs.IndexOf(k) >= 0;
            var on = new List<string>();
            var off = new List<string>();
            foreach (var k in mat.m_Keywords) if (!m_Keywords.Contains(k) && Both(k)) on.Add(k);
            foreach (var k in m_Keywords) if (!mat.m_Keywords.Contains(k) && Both(k)) off.Add(k);
            if (on.Count == 0 && off.Count == 0) return;
            OwnKeywords();
            foreach (var k in on) m_Keywords.Add(k);
            foreach (var k in off) m_Keywords.Remove(k);
        }

        /// <summary>Interpolates the colors, floats, vectors and texture scales and offsets both
        /// materials have (textures stay). In a linear project colors, and floats marked [Gamma],
        /// interpolate in linear space (measured: tests/projects/builtinfx material.lerp.*).</summary>
        public void Lerp(Material start, Material end, float t)
        {
            if (start == null) throw new ArgumentNullException(nameof(start));
            if (end == null) throw new ArgumentNullException(nameof(end));
            start.Inherit();
            end.Inherit();
            Inherit();
            StopMeasuringPropertyStorage();
            bool linear = QualitySettings.activeColorSpace == ColorSpace.Linear;
            foreach (var p in start.m_Floats)
            {
                if (!end.m_Floats.TryGetValue(p.Key, out var e)) continue;
                if (linear && IsGamma(start.m_Shader, p.Key))
                    m_Floats[p.Key] = Mathf.LinearToGammaSpace(Mathf.Lerp(Mathf.GammaToLinearSpace(p.Value), Mathf.GammaToLinearSpace(e), t));
                else m_Floats[p.Key] = Mathf.Lerp(p.Value, e, t);
            }
            foreach (var p in start.m_Vectors)
            {
                if (!end.m_Vectors.TryGetValue(p.Key, out var e)) continue;
                bool color = (start.m_Shader?.PropertyById(p.Key)?.Type ?? ShaderPropertyType.Color) == ShaderPropertyType.Color;
                if (linear && color)
                {
                    var c = Color.Lerp(((Color)p.Value).linear, ((Color)e).linear, t).gamma;
                    c.a = Mathf.Lerp(p.Value.w, e.w, t);
                    m_Vectors[p.Key] = c;
                }
                else m_Vectors[p.Key] = Vector4.Lerp(p.Value, e, t);
            }
            foreach (var p in start.m_Textures)
            {
                if (!end.m_Textures.TryGetValue(p.Key, out var e)) continue;
                var slot = Slot(p.Key);
                slot.Scale = Vector2.Lerp(p.Value.Scale, e.Scale, t);
                slot.Offset = Vector2.Lerp(p.Value.Offset, e.Offset, t);
            }
            MarkDirty();
        }

        static bool IsGamma(Shader shader, int nameID)
        {
            var info = shader?.PropertyById(nameID);
            if (info != null && (info.Flags & ShaderPropertyFlags.Gamma) != 0) return true;
            // A built-in shader's attributes come from the renderer's reading of its source.
            return shader != null && ShaderPassInfo.Of(shader) is { } passes && passes.Gamma.Contains(Shader.IdToName(nameID) ?? "");
        }

        /// <summary>A checksum of what the material draws with: its shader, queue, keywords and
        /// property values (equal settings, equal checksums; Unity's own values differ).</summary>
        public int ComputeCRC()
        {
            Inherit();
            uint crc = 0xffffffffu;
            void Add(string s) { foreach (char c in s ?? "") crc = Crc(crc, (byte)c, (byte)(c >> 8)); }
            void Bytes(float f) { int b = BitConverter.SingleToInt32Bits(f); crc = Crc(Crc(crc, (byte)b, (byte)(b >> 8)), (byte)(b >> 16), (byte)(b >> 24)); }
            Add(m_Shader?.name);
            Bytes(renderQueue);
            var keywords = new List<string>(m_Keywords);
            keywords.Sort(StringComparer.Ordinal);
            foreach (var k in keywords) Add(k);
            foreach (var p in Sorted(m_Floats)) { Bytes(p.Key); Bytes(p.Value); }
            foreach (var p in Sorted(m_Ints)) { Bytes(p.Key); Bytes(p.Value); }
            foreach (var p in Sorted(m_Vectors)) { Bytes(p.Key); Bytes(p.Value.x); Bytes(p.Value.y); Bytes(p.Value.z); Bytes(p.Value.w); }
            foreach (var p in Sorted(m_Textures))
            {
                Bytes(p.Key);
                Bytes(p.Value.Texture != null ? p.Value.Texture.GetInstanceID() : 0);
                Bytes(p.Value.Scale.x); Bytes(p.Value.Scale.y); Bytes(p.Value.Offset.x); Bytes(p.Value.Offset.y);
            }
            return (int)~crc;
        }

        static List<KeyValuePair<int, T>> Sorted<T>(Dictionary<int, T> d)
        {
            var list = new List<KeyValuePair<int, T>>(d);
            list.Sort((a, b) => a.Key.CompareTo(b.Key));
            return list;
        }

        static uint Crc(uint crc, byte a, byte b)
        {
            foreach (var x in new[] { a, b })
            {
                crc ^= x;
                for (int k = 0; k < 8; k++) crc = (crc & 1) != 0 ? (crc >> 1) ^ 0xEDB88320u : crc >> 1;
            }
            return crc;
        }
    }
}

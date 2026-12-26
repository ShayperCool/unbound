using System;
using System.Collections.Generic;
using Unbound.Runtime;

namespace UnityEngine
{
    public partial class Material
    {
        /// <summary>The names of the properties locked for variants.</summary>
        internal IEnumerable<string> LockedPropertyNames()
        {
            if (m_Locked == null) yield break;
            foreach (var id in m_Locked) yield return Shader.IdToName(id);
        }

        /// <summary>Whether the material is a variant of another (it has a parent).</summary>
        public bool isVariant => m_Parent != null;

        /// <summary>The material this one is a variant of. A variant has the parent's value for
        /// every property it does not override, also when the parent changes later (measured:
        /// tests/projects/builtinfx material.variant.*). A variant loaded from its asset overrides
        /// the properties it saves; one made a variant from script those whose values differ from
        /// the parent's then (canonical tests/projects/shaderkeywords variant.script); either
        /// overrides the properties set from script afterwards. Differing queue and flags are
        /// recorded as overrides while matching ones inherit from the parent; keywords stay the
        /// variant's own (tests/projects/gameinterop mat.variant.*, tests/projects/scenesave
        /// material-variants).</summary>
        public Material parent
        {
            get => m_Parent;
            set
            {
                if (m_Parent != null) Inherit();
                var oldParent = m_Parent;
                var nextParent = value == this ? null : value;
                if (oldParent == nextParent) return;
                if (nextParent == null)
                {
                    // Flattening keeps this variant's own overrides plus its ancestor chain's saved
                    // sheet (including non-shader entries) and all current shader properties, while
                    // dropping any stale entries from reverted overrides or earlier parents
                    // (matches the Unity 6000.0.71f1 Editor, tests/projects/scenesave material-variants).
                    bool hasAnySheet = m_Sheet != null;
                    if (!hasAnySheet)
                        foreach (var a in Ancestors())
                            if (a.m_Sheet != null) { hasAnySheet = true; break; }
                    if (hasAnySheet)
                    {
                        var flattened = new SavedSheet();
                        CollectEffectiveSheet(flattened, new HashSet<Material>(ReferenceEqualityComparer.Instance));
                        flattened.Fill(m_Shader);
                        m_Sheet = flattened;
                    }
                    m_Parent = null;
                    m_Own = null;
                    m_State.m_OwnSerialized = MaterialSerializedProperty.None;
                    m_InheritQueue = m_InheritFlags = m_InheritKeywords = false;
                    m_SerializedQueue = m_CustomRenderQueue;
                    m_State.m_SerializedInstancing = m_EnableInstancing;
                    m_State.m_SerializedDoubleSidedGI = m_DoubleSidedGI;
                    m_State.m_SerializedGIFlags = m_GIFlags;
                }
                else if (oldParent == null)
                {
                    m_Parent = nextParent;
                    ClearProfilerPropertyStorage();
                    m_Own = Differences(nextParent);
                    PruneSheetTo(m_Own);
                    m_State.m_OwnSerialized = SerializedDifferences(nextParent);
                    if ((m_State.m_OwnSerialized & MaterialSerializedProperty.CustomRenderQueue) == 0) m_SerializedQueue = -1;
                    if ((m_State.m_OwnSerialized & MaterialSerializedProperty.EnableInstancingVariants) == 0) m_State.m_SerializedInstancing = false;
                    if ((m_State.m_OwnSerialized & MaterialSerializedProperty.DoubleSidedGI) == 0) m_State.m_SerializedDoubleSidedGI = false;
                    if ((m_State.m_OwnSerialized & MaterialSerializedProperty.LightmapFlags) == 0) m_State.m_SerializedGIFlags = MaterialGlobalIlluminationFlags.EmissiveIsBlack;
                    // Differences already flagged overridden queue/flags in m_OwnSerialized; unoverridden
                    // ones inherit live from the parent (also across SerializedObject apply and reparent).
                    m_InheritQueue = (m_State.m_OwnSerialized & MaterialSerializedProperty.CustomRenderQueue) == 0;
                    m_InheritFlags = true;
                    m_InheritKeywords = false;
                }
                else
                {
                    // Reparenting an existing variant keeps its override set, m_Sheet, and m_ModifiedSerializedProperties
                    // (matches the Unity 6000.0.71f1 Editor, tests/projects/scenesave material-variants).
                    m_Parent = nextParent;
                    ClearProfilerPropertyStorage();
                }
                m_InheritedVersion = -1;
                CanvasSystem.MarkVisualDirty();
                MarkDirty();
            }
        }

        void PruneSheetTo(HashSet<int> keep)
        {
            var sheet = m_Sheet;
            if (sheet == null) return;
            if (keep == null || keep.Count == 0)
            {
                m_Sheet = null;
                return;
            }
            var pruned = new SavedSheet();
            bool any = false;
            for (int k = 1; k <= 4; k++)
            {
                var src = sheet.List((SheetKind)k);
                var dst = pruned.List((SheetKind)k);
                foreach (var id in src)
                    if (keep.Contains(id)) { dst.Add(id); any = true; }
            }
            m_Sheet = any ? pruned : null;
        }

        void RemoveFromSheet(int nameID)
        {
            var sheet = m_Sheet;
            if (sheet == null) return;
            bool found = false;
            for (int k = 1; k <= 4; k++)
                if (sheet.List((SheetKind)k).Contains(nameID)) { found = true; break; }
            if (!found) return;
            if (sheet.Shared) m_Sheet = sheet = sheet.Clone();
            for (int k = 1; k <= 4; k++) sheet.List((SheetKind)k).Remove(nameID);
            sheet.FilledFor = null;
        }

        void CollectEffectiveSheet(SavedSheet target, HashSet<Material> seen)
        {
            if (!seen.Add(this)) return;
            if (m_Parent != null && m_Own != null)
            {
                m_Parent.CollectEffectiveSheet(target, seen);
                if (m_Sheet != null)
                {
                    for (int k = 1; k <= 4; k++)
                    {
                        var dst = target.List((SheetKind)k);
                        foreach (var id in m_Sheet.List((SheetKind)k))
                            if (m_Own.Contains(id)) dst.Add(id);
                    }
                }
            }
            else if (m_Sheet != null)
            {
                for (int k = 1; k <= 4; k++)
                    AddAll(target.List((SheetKind)k), m_Sheet.List((SheetKind)k));
            }
        }

        MaterialSerializedProperty SerializedDifferences(Material other)
        {
            other.Inherit();
            var diff = MaterialSerializedProperty.None;
            if (m_CustomRenderQueue != other.m_CustomRenderQueue) diff |= MaterialSerializedProperty.CustomRenderQueue;
            if (m_GIFlags != other.m_GIFlags) diff |= MaterialSerializedProperty.LightmapFlags;
            if (m_EnableInstancing != other.m_EnableInstancing) diff |= MaterialSerializedProperty.EnableInstancingVariants;
            if (m_DoubleSidedGI != other.m_DoubleSidedGI) diff |= MaterialSerializedProperty.DoubleSidedGI;
            return diff;
        }

        /// <summary>The properties whose values differ from another material's (a value a material
        /// does not hold is its shader's default).</summary>
        HashSet<int> Differences(Material other)
        {
            other.Inherit();
            var differ = new HashSet<int>();
            void Compare<T>(Dictionary<int, T> mine, Dictionary<int, T> theirs, Func<Material, int, T> fallback)
            {
                var ids = new HashSet<int>(mine.Keys);
                ids.UnionWith(theirs.Keys);
                foreach (var id in ids)
                {
                    var a = mine.TryGetValue(id, out var x) ? x : fallback(this, id);
                    var b = theirs.TryGetValue(id, out var y) ? y : fallback(other, id);
                    if (!EqualityComparer<T>.Default.Equals(a, b)) differ.Add(id);
                }
            }
            Vector4 Default(Material m, int id) => m.m_Shader?.PropertyById(id)?.DefaultValue ?? Vector4.zero;
            Compare(m_Floats, other.m_Floats, (m, id) => Default(m, id).x);
            Compare(m_Ints, other.m_Ints, (m, id) => (int)Default(m, id).x);
            Compare(m_Vectors, other.m_Vectors, Default);
            Compare(m_Matrices, other.m_Matrices, (m, id) => Matrix4x4.zero);
            var textures = new HashSet<int>(m_Textures.Keys);
            textures.UnionWith(other.m_Textures.Keys);
            foreach (var id in textures)
            {
                m_Textures.TryGetValue(id, out var a);
                other.m_Textures.TryGetValue(id, out var b);
                if ((a?.Texture) != (b?.Texture) || (a?.Scale ?? Vector2.one) != (b?.Scale ?? Vector2.one)
                    || (a?.Offset ?? Vector2.zero) != (b?.Offset ?? Vector2.zero))
                    differ.Add(id);
            }
            return differ;
        }

        Material m_Parent { get => m_State.m_Parent; set => m_State.m_Parent = value; }
        /// <summary>The properties a variant overrides (null when it is not one).</summary>
        HashSet<int> m_Own { get => m_State.m_Own; set => m_State.m_Own = value; }
        /// <summary>The properties it locks for its variants (m_LockedProperties).</summary>
        HashSet<int> m_Locked { get => m_State.m_Locked; set => m_State.m_Locked = value; }
        bool m_InheritQueue { get => m_State.m_InheritQueue; set => m_State.m_InheritQueue = value; }
        bool m_InheritFlags { get => m_State.m_InheritFlags; set => m_State.m_InheritFlags = value; }
        bool m_InheritKeywords { get => m_State.m_InheritKeywords; set => m_State.m_InheritKeywords = value; }
        int m_InheritedVersion { get => m_State.m_InheritedVersion; set => m_State.m_InheritedVersion = value; }
        bool m_Inheriting { get => m_State.m_Inheriting; set => m_State.m_Inheriting = value; }

        /// <summary>A property set from script; a variant then overrides it.</summary>
        void ScriptSet(int nameID)
        {
            m_ScriptSet.Add(nameID);
            if (m_Parent != null) m_Own?.Add(nameID);
        }

        /// <summary>A texture, its scale or its offset set from script: a texture property of the
        /// material, whose _ST, _TexelSize and _HDR names get their ids with it (the Editor lists them
        /// in that place among the vectors: tests/projects/materialnames set.names.Vector).</summary>
        void ScriptSetTexture(int nameID)
        {
            if (!m_ScriptSet.Contains(nameID)) Shader.TextureCompanionIds(nameID);
            ScriptSet(nameID);
        }

        /// <summary>A texture's scale or offset set from script (tests/projects/materialnames
        /// set.get._Sc, set.get._Of); a variant then overrides it.</summary>
        void ScriptSetScaleOffset(int nameID)
        {
            if (Compat.MaterialScriptNamesMeasured) ScriptSetTexture(nameID);
            else m_Own?.Add(nameID);
        }

        // Cyclic variant chains are unsupported. Fail explicitly instead of hanging an API call.
        IEnumerable<Material> Ancestors()
        {
            var seen = new HashSet<Material> { this };
            for (var p = m_Parent; p != null; p = p.m_Parent)
            {
                if (!seen.Add(p)) throw new InvalidOperationException("Material parent chain contains a cycle.");
                yield return p;
            }
        }

        public bool IsChildOf(Material ancestor)
        {
            if (ancestor == null) return false;
            foreach (var p in Ancestors())
                if (p == ancestor) return true;
            return false;
        }

        /// <summary>Whether the variant overrides the property; not when an ancestor locks it
        /// (canonical variant.grand.IsPropertyOverriden(_Color), saved but locked by its parent).</summary>
        public bool IsPropertyOverriden(int nameID) =>
            m_Parent != null && m_Own != null && m_Own.Contains(nameID) && !IsPropertyLockedByAncestor(nameID);

        public bool IsPropertyOverriden(string name) => IsPropertyOverriden(Shader.PropertyToID(name));

        public bool IsPropertyLocked(int nameID) => m_Locked != null && m_Locked.Contains(nameID);

        /// <summary>Whether the material locks any of its properties for its variants.</summary>
        internal bool HasLockedProperties => m_Locked is { Count: > 0 };

        public bool IsPropertyLocked(string name) => IsPropertyLocked(Shader.PropertyToID(name));

        /// <summary>Whether a parent, or its parent, locks the property.</summary>
        public bool IsPropertyLockedByAncestor(int nameID)
        {
            foreach (var p in Ancestors())
                if (p.IsPropertyLocked(nameID)) return true;
            return false;
        }

        public bool IsPropertyLockedByAncestor(string name) => IsPropertyLockedByAncestor(Shader.PropertyToID(name));

        /// <summary>Locks or unlocks a property for its variants. A lock does not undo a value a
        /// variant has (canonical variant.revert.set: a set of a property an ancestor locks takes
        /// effect on the variant).</summary>
        public void SetPropertyLock(int nameID, bool value)
        {
            bool changed;
            if (value)
            {
                changed = (m_Locked ??= new HashSet<int>()).Add(nameID);
                if (changed) StopMeasuringPropertyStorage();
            }
            else changed = m_Locked != null && m_Locked.Remove(nameID);
            if (changed) MarkDirty();
        }

        public void SetPropertyLock(string name, bool value) => SetPropertyLock(Shader.PropertyToID(name), value);

        /// <summary>Takes the parent's value for the property again (canonical variant.revert.value:
        /// the render queue stays).</summary>
        public void RevertPropertyOverride(int nameID)
        {
            if (m_Parent == null || m_Own == null || !m_Own.Remove(nameID)) return;
            ClearProfilerPropertyStorage();
            RemoveFromSheet(nameID);
            m_ScriptSet.Remove(nameID);
            m_InheritedVersion = -1;
            Inherit();
            MarkDirty();
        }

        public void RevertPropertyOverride(string name) => RevertPropertyOverride(Shader.PropertyToID(name));

        /// <summary>Takes the parent's values, render queue and flags again (canonical
        /// variant.revert.all and tests/projects/scenesave material-variants richRevertAll.*:
        /// keywords and serialized backup fields stay as set).</summary>
        public void RevertAllPropertyOverrides()
        {
            if (m_Parent == null || m_Own == null) return;
            bool hadOverrides = m_Own.Count > 0 || m_State.m_OwnSerialized != MaterialSerializedProperty.None;
            foreach (var id in m_Own) m_ScriptSet.Remove(id);
            m_Own.Clear();
            m_Sheet = null;
            m_State.m_OwnSerialized = MaterialSerializedProperty.None;
            m_InheritQueue = m_InheritFlags = true;
            m_InheritedVersion = -1;
            if (hadOverrides) ClearProfilerPropertyStorage();
            Inherit();
            MarkDirty();
        }

        internal bool m_AllowLockingValue => m_State.m_AllowLocking;

        internal bool allowLocking
        {
            [Unbound.ImplementedIn(Compat.EditorMaterialEditorFamily)]
            get
            {
                if (!Compat.EditorMaterialEditorMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.Material.allowLocking");
                    return default;
                }
                return m_State.m_AllowLocking;
            }
            [Unbound.ImplementedIn(Compat.EditorMaterialEditorFamily)]
            set
            {
                if (!Compat.EditorMaterialEditorMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.Material.allowLocking");
                    return;
                }
                m_State.m_AllowLocking = value;
            }
        }

        [Unbound.ImplementedIn(Compat.EditorMaterialEditorFamily)]
        internal void GetPropertyState(int nameID, out bool isOverriden, out bool isLockedInChildren, out bool isLockedByAncestor)
        {
            if (!Compat.EditorMaterialEditorMeasured)
            {
                isOverriden = isLockedInChildren = isLockedByAncestor = default;
                Stubs.NotImplemented("UnityEngine.Material.GetPropertyState");
                return;
            }
            isLockedInChildren = IsPropertyLocked(nameID);
            isLockedByAncestor = IsPropertyLockedByAncestor(nameID);
            isOverriden = IsPropertyOverriden(nameID);
        }

        [Unbound.ImplementedIn(Compat.EditorMaterialEditorFamily)]
        internal void GetPropertyState(MaterialSerializedProperty propertyName, out bool isOverriden, out bool isLockedInChildren, out bool isLockedByAncestor)
        {
            if (!Compat.EditorMaterialEditorMeasured)
            {
                isOverriden = isLockedInChildren = isLockedByAncestor = default;
                Stubs.NotImplemented("UnityEngine.Material.GetPropertyState");
                return;
            }
            isLockedInChildren = (m_State.m_LockedSerialized & propertyName) != 0;
            bool ancestorLocked = false;
            foreach (var p in Ancestors())
            {
                if ((p.m_State.m_LockedSerialized & propertyName) != 0)
                {
                    ancestorLocked = true;
                    break;
                }
            }
            isLockedByAncestor = ancestorLocked;
            isOverriden = m_Parent != null && (m_State.m_OwnSerialized & propertyName) != 0 && !ancestorLocked;
        }

        /// <summary>A variant takes its parent's values for what it does not override.</summary>
        internal void Inherit()
        {
            var parent = m_Parent;
            if (parent == null || m_Own == null || m_Inheriting) return;
            m_Inheriting = true;
            try
            {
                parent.Inherit();
                if (m_InheritedVersion == parent.m_Version) return;
                m_InheritedVersion = parent.m_Version;
                bool Own(int id) => m_Own.Contains(id);
                RemoveStaleInherited(m_Floats, parent.m_Floats, m_Own);
                RemoveStaleInherited(m_Ints, parent.m_Ints, m_Own);
                RemoveStaleInherited(m_Vectors, parent.m_Vectors, m_Own);
                RemoveStaleInherited(m_Matrices, parent.m_Matrices, m_Own);
                RemoveStaleInheritedTextures(parent.m_Textures, m_Own);
                foreach (var p in parent.m_Floats) if (!Own(p.Key)) m_Floats[p.Key] = p.Value;
                foreach (var p in parent.m_Ints) if (!Own(p.Key)) m_Ints[p.Key] = p.Value;
                foreach (var p in parent.m_Vectors) if (!Own(p.Key)) m_Vectors[p.Key] = p.Value;
                foreach (var p in parent.m_Matrices) if (!Own(p.Key)) m_Matrices[p.Key] = p.Value;
                foreach (var p in parent.m_Textures)
                    if (!Own(p.Key)) m_Textures[p.Key] = new TextureSlot { Texture = p.Value.Texture, Unresolved = p.Value.Unresolved, Element = p.Value.Element, ElementBinding = p.Value.ElementBinding, Scale = p.Value.Scale, Offset = p.Value.Offset };
                m_TextureNames.UnionWith(parent.m_TextureNames);
                if (m_InheritKeywords)
                {
                    m_Keywords.Clear();
                    m_Keywords.UnionWith(parent.m_Keywords);
                    m_KeywordExtras.Clear();
                    m_KeywordExtras.AddRange(parent.m_KeywordExtras);
                }
                if (m_InheritQueue && (m_State.m_OwnSerialized & MaterialSerializedProperty.CustomRenderQueue) == 0)
                    m_CustomRenderQueue = parent.m_CustomRenderQueue;
                if (m_InheritFlags)
                {
                    if ((m_State.m_OwnSerialized & MaterialSerializedProperty.EnableInstancingVariants) == 0)
                        m_EnableInstancing = parent.m_EnableInstancing;
                    if ((m_State.m_OwnSerialized & MaterialSerializedProperty.DoubleSidedGI) == 0)
                        m_DoubleSidedGI = parent.m_DoubleSidedGI;
                    if ((m_State.m_OwnSerialized & MaterialSerializedProperty.LightmapFlags) == 0)
                        m_GIFlags = parent.m_GIFlags;
                }
                MarkChanged();
            }
            finally { m_Inheriting = false; }
        }

        static void RemoveStaleInherited<T>(Dictionary<int, T> mine, Dictionary<int, T> theirs, HashSet<int> own)
        {
            List<int> remove = null;
            foreach (var k in mine.Keys)
                if (!own.Contains(k) && !theirs.ContainsKey(k)) (remove ??= new List<int>()).Add(k);
            if (remove != null) foreach (var k in remove) mine.Remove(k);
        }

        void RemoveStaleInheritedTextures(Dictionary<int, TextureSlot> theirs, HashSet<int> own)
        {
            List<int> remove = null;
            foreach (var p in m_Textures)
                if (!own.Contains(p.Key) && !theirs.ContainsKey(p.Key)) (remove ??= new List<int>()).Add(p.Key);
            if (remove == null) return;
            foreach (var k in remove)
            {
                var slot = m_Textures[k];
                slot.Texture = null;
                (m_State.m_SpareSlots ??= new List<TextureSlot>()).Add(slot);
                m_Textures.Remove(k);
            }
        }

        Material Inherited()
        {
            Inherit();
            return this;
        }
    }
}

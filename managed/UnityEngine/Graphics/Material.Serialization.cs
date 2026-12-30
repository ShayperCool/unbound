using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.Rendering;

namespace UnityEngine
{
    public partial class Material
    {
        /// <summary>
        /// The names a material's saved property sheet (<c>m_SavedProperties</c>) lists, by kind:
        /// what a SerializedObject over it shows and writes (matches the Unity 6000.0.71f1 Editor,
        /// tests/projects/toolapis matx.*). A new material lists every property of its shader; a
        /// loaded one, or one a SerializedObject wrote, exactly the entries written, the shader's
        /// or not; a script's value for a name its shader does not declare is not listed. Reading
        /// or writing a property value through the Material API, or assigning a shader, lists every
        /// property of the shader again (the names already listed stay).
        /// </summary>
        internal sealed class SavedSheet
        {
            readonly HashSet<int>[] m_Lists = { null, new HashSet<int>(), new HashSet<int>(), new HashSet<int>(), new HashSet<int>() };
            /// <summary>The shader every property of which is listed (null: none since the sheet was written).</summary>
            internal Shader FilledFor;
            /// <summary>Held by more than one material (copies): changed only through a copy of it.</summary>
            internal bool Shared;

            /// <summary>The names listed of a kind (none for <see cref="SheetKind.None"/>).</summary>
            internal HashSet<int> List(SheetKind kind) => m_Lists[(int)kind];

            internal SavedSheet Clone()
            {
                var copy = new SavedSheet { FilledFor = FilledFor };
                for (int k = 1; k < m_Lists.Length; k++) AddAll(copy.m_Lists[k], m_Lists[k]);
                return copy;
            }

            /// <summary>Lists every property of <paramref name="shader"/>.</summary>
            internal void Fill(Shader shader)
            {
                FilledFor = shader;
                if (shader == null) return;
                foreach (var p in shader.m_Properties)
                    List(KindOf(p.Type))?.Add(Shader.PropertyToID(p.Name));
            }

            internal bool SameAs(SavedSheet other)
            {
                if (other == null) return false;
                if (FilledFor != other.FilledFor) return false;
                for (int k = 1; k < m_Lists.Length; k++)
                    if (m_Lists[k].Count != other.m_Lists[k].Count || !m_Lists[k].SetEquals(other.m_Lists[k]))
                        return false;
                return true;
            }
        }

        /// <summary>The sheet's lists: a legacy Int property is a float, an Integer an int, a
        /// Vector a colour (measured).</summary>
        internal enum SheetKind { None, Textures, Ints, Floats, Colors }

        internal static SheetKind KindOf(ShaderPropertyType type) => type switch
        {
            ShaderPropertyType.Texture => SheetKind.Textures,
            ShaderPropertyType.Int => SheetKind.Ints,
            ShaderPropertyType.Float or ShaderPropertyType.Range => SheetKind.Floats,
            ShaderPropertyType.Color or ShaderPropertyType.Vector => SheetKind.Colors,
            _ => SheetKind.None,
        };

        /// <summary>The sheet, null while it is every property of the current shader and nothing else.</summary>
        SavedSheet m_Sheet { get => m_State.m_Sheet; set => m_State.m_Sheet = value; }

        /// <summary>A property value read or written through the Material API: the sheet lists every
        /// property of the shader again (nothing to do while it does).</summary>
        void TouchSheet(bool profileAccess = true, bool validateDeferred = true)
        {
            if (profileAccess) RealizeProfilerPropertyStorage();
            ValidateOnAccess(validateDeferred);
            var sheet = m_State.m_Sheet;
            if (sheet == null || sheet.FilledFor == m_Shader) return;
            if (sheet.Shared) m_Sheet = sheet = sheet.Clone();
            sheet.Fill(m_Shader);
        }

        /// <summary>The names the sheet lists of one kind (a new list, sorted by name as the Editor
        /// writes them: ordinal); of a variant, those it overrides (matches the Unity 6000.0.71f1
        /// Editor, tests/projects/scenesave material-variants).</summary>
        internal List<int> SheetNames(SheetKind kind)
        {
            var names = new List<int>();
            if (m_Parent != null && m_Own != null)
            {
                if (m_Sheet != null)
                    foreach (var id in m_Sheet.List(kind))
                        if (m_Own.Contains(id) && !names.Contains(id)) names.Add(id);
                if (m_Shader != null)
                    foreach (var p in m_Shader.m_Properties)
                    {
                        int id = Shader.PropertyToID(p.Name);
                        if (KindOf(p.Type) == kind && m_Own.Contains(id) && !names.Contains(id)) names.Add(id);
                    }
            }
            else if (m_Sheet != null)
                names.AddRange(m_Sheet.List(kind));
            else if (m_Shader != null)
                foreach (var p in m_Shader.m_Properties)
                {
                    int id = Shader.PropertyToID(p.Name);
                    if (KindOf(p.Type) == kind && !names.Contains(id)) names.Add(id);
                }
            names.Sort((a, b) => string.CompareOrdinal(Shader.IdToName(a), Shader.IdToName(b)));
            return names;
        }

        /// <summary>The sheet's stored value of a float, int or colour entry: the material's own
        /// (for a float a write validated, the value its validation gave it), else its shader's
        /// default.</summary>
        internal float SheetFloat(int id)
        {
            if (!m_Floats.TryGetValue(id, out var f))
                return m_Shader != null && m_Shader.PropertyById(id) is ShaderPropertyInfo p ? p.DefaultValue.x : 0f;
            var validated = m_State.m_ValidatedFloats;
            if (validated == null || !validated.TryGetValue(id, out var entry)) return f;
            if (entry.Written == f) return entry.Saved;
            validated.Remove(id);
            return f;
        }

        internal int SheetInt(int id) =>
            m_Ints.TryGetValue(id, out var i) ? i : m_Shader != null && m_Shader.PropertyById(id) is ShaderPropertyInfo p ? (int)p.DefaultValue.x : 0;

        internal Vector4 SheetColor(int id) =>
            m_Vectors.TryGetValue(id, out var v) ? v : m_Shader != null && m_Shader.PropertyById(id) is ShaderPropertyInfo p ? p.DefaultValue : Vector4.zero;

        internal (Texture Texture, Vector2 Scale, Vector2 Offset) SheetTexture(int id) =>
            m_Textures.TryGetValue(id, out var slot) ? (slot.Texture ? slot.Texture : null, slot.Scale, slot.Offset) : (null, Vector2.one, Vector2.zero);

        /// <summary>The reference a texture entry of the material's data keeps for a texture that
        /// does not load (see <see cref="TextureSlot.Unresolved"/>), when it holds no texture.</summary>
        internal ObjectRef? UnresolvedTexture(int id) =>
            m_Textures.TryGetValue(id, out var slot) && !slot.Texture ? slot.Unresolved : null;

        // ------------------------------------------------------------------ serialized data

        internal void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            StopMeasuringPropertyStorage();
            var shaderRef = body.Ref("m_Shader");
            var shader = shaderRef.IsNull ? null : resolver.Resolve(shaderRef, typeof(Shader)) as Shader;
            if (shader == null && shaderRef.IsLocal && shaderRef.FileId > 0 && shaderRef.Type == 0)
            {
                // Older Unity materials serialize built-in shaders with an all-zero GUID
                // (`{fileID: <id>, guid: 00000000000000000000000000000000, type: 0}`), which
                // ObjectRef normalizes to Guid = null. Resolve those against built-in resources.
                shader = BuiltinShaders.Resolve(BuiltinShaders.ExtraGuid, shaderRef.FileId) as Shader
                    ?? BuiltinShaders.Resolve(BuiltinShaders.DefaultGuid, shaderRef.FileId) as Shader;
            }
            m_State.m_UnresolvedShader = shader == null ? shaderRef : null;
            m_Shader = shader != null ? shader : ErrorShader;
            m_CustomRenderQueue = body.Int("m_CustomRenderQueue", -1);
            m_SerializedQueue = m_CustomRenderQueue;
            var keywords = body.Str("m_ShaderKeywords");
            bool hasLegacyKeywords = !string.IsNullOrWhiteSpace(keywords);
            foreach (var k in keywords.Split(' ', StringSplitOptions.RemoveEmptyEntries)) m_Keywords.Add(k);
            // Keywords the shader does not declare are kept too (shaderKeywords lists them), as
            // often and as empty as the lists have them.
            var listed = new HashSet<string>(StringComparer.Ordinal);
            List<string> yamlValidKeywords = null;
            List<string> yamlInvalidKeywords = null;
            foreach (var list in new[] { "m_ValidKeywords", "m_InvalidKeywords" })
                foreach (var k in body.Get(list)?.Seq() ?? Array.Empty<YNode>())
                {
                    if (k.Kind != YKind.Scalar) continue;
                    if (k.Scalar.Length == 0 || !listed.Add(k.Scalar)) m_KeywordExtras.Add(k.Scalar);
                    else
                    {
                        m_Keywords.Add(k.Scalar);
                        if (list == "m_ValidKeywords") (yamlValidKeywords ??= new List<string>()).Add(k.Scalar);
                        else (yamlInvalidKeywords ??= new List<string>()).Add(k.Scalar);
                    }
                }
            foreach (var pass in body.Get("disabledShaderPasses")?.Seq() ?? Array.Empty<YNode>())
                if (pass.Kind == YKind.Scalar && pass.Scalar.Length > 0)
                    (m_DisabledPasses ??= new DisabledPassList()).AddAsRead(pass.Scalar);
            var tags = body.Get("stringTagMap");
            if (tags != null && tags.Kind == YKind.Map)
                for (int i = 0; i < tags.Keys.Length; i++) m_Tags[tags.Keys[i]] = tags.Values[i].AsString();
            var saved = body.Get("m_SavedProperties");
            // The sheet lists exactly the entries read (measured: tests/projects/toolapis matx.partial).
            var sheet = new SavedSheet();
            m_Sheet = sheet;
            if (saved != null)
            {
                foreach (var (name, value) in Entries(saved.Get("m_TexEnvs")))
                {
                    sheet.List(SheetKind.Textures).Add(Shader.PropertyToID(name));
                    var slot = Slot(Shader.PropertyToID(name));
                    var texRef = value.Ref("m_Texture");
                    slot.Texture = texRef.IsNull ? null : resolver.Resolve(texRef, typeof(Texture)) as Texture;
                    slot.Unresolved = slot.Texture == null && !texRef.IsNull ? texRef : null;
                    slot.Scale = value.Get("m_Scale") != null ? value.Vector2("m_Scale") : Vector2.one;
                    slot.Offset = value.Vector2("m_Offset");
                }
                TakeNonModifiableTextures();
                foreach (var (name, value) in Entries(saved.Get("m_Floats")))
                {
                    int id = Shader.PropertyToID(name);
                    sheet.List(SheetKind.Floats).Add(id);
                    m_Floats[id] = value.AsFloat();
                }
                foreach (var (name, value) in Entries(saved.Get("m_Ints")))
                {
                    int id = Shader.PropertyToID(name);
                    sheet.List(SheetKind.Ints).Add(id);
                    m_Ints[id] = value.AsInt();
                }
                foreach (var (name, value) in Entries(saved.Get("m_Colors")))
                {
                    int id = Shader.PropertyToID(name);
                    sheet.List(SheetKind.Colors).Add(id);
                    m_Vectors[id] = new Vector4(value.Float("r"), value.Float("g"), value.Float("b"), value.Float("a"));
                }
            }
            // Instancing and GI flags (a variant takes its parent's, its own unless overridden).
            m_EnableInstancing = body.Bool("m_EnableInstancingVariants");
            m_DoubleSidedGI = body.Bool("m_DoubleSidedGI");
            m_GIFlags = (MaterialGlobalIlluminationFlags)body.Int("m_LightmapFlags", (int)MaterialGlobalIlluminationFlags.EmissiveIsBlack);
            m_State.m_SerializedInstancing = m_EnableInstancing;
            m_State.m_SerializedDoubleSidedGI = m_DoubleSidedGI;
            m_State.m_SerializedGIFlags = m_GIFlags;
            m_State.m_AllowLocking = body.Get("m_AllowLocking") != null ? body.Bool("m_AllowLocking") : true;
            // Properties locked for variants: names separated by spaces (do not mark dirty on load).
            foreach (var name in body.Str("m_LockedProperties").Split(' ', StringSplitOptions.RemoveEmptyEntries))
                (m_Locked ??= new HashSet<int>()).Add(Shader.PropertyToID(name));
            var parentRef = body.Ref("m_Parent");
            if (!parentRef.IsNull && resolver.Resolve(parentRef, typeof(Material)) is Material parentMaterial && parentMaterial != this)
            {
                // The saved properties are the variant's overrides; the rest is the parent's
                // (6000.0 stores only those, with m_ModifiedSerializedProperties flagging the
                // overridden settings: none here takes the parent's queue, keywords and flags).
                m_Parent = parentMaterial;
                m_Own = new HashSet<int>();
                foreach (var key in new[] { "m_TexEnvs", "m_Floats", "m_Ints", "m_Colors" })
                    foreach (var (name, _) in Entries(saved?.Get(key)))
                        m_Own.Add(Shader.PropertyToID(name));
                var modified = (MaterialSerializedProperty)body.Long("m_ModifiedSerializedProperties");
                m_State.m_OwnSerialized = modified;
                m_InheritQueue = (modified & MaterialSerializedProperty.CustomRenderQueue) == 0;
                m_InheritFlags = true;
                bool ownKeywords = (body.Get("m_ValidKeywords")?.Count ?? 0) + (body.Get("m_InvalidKeywords")?.Count ?? 0) > 0;
                m_InheritKeywords = !ownKeywords;
                m_InheritedVersion = -1;
            }
            AddTextureNames();
            MarkChanged();
            // A material sub-asset of an imported model: made by its importer.
            if (body.Get("m_UnboundMaterialImport") is YNode import && import.Kind == YKind.Map)
                EditorHooks.Current.ApplyModelMaterialImport(this, import, resolver);
            else
                StartMeasuringSerializedMaterial(yamlValidKeywords, yamlInvalidKeywords, hasLegacyKeywords);
        }

        /// <summary>
        /// What a SerializedObject applied: the material becomes what its serialized data reads
        /// as, as a loaded one does (<see cref="ReadSerialized"/>): the saved properties, keywords,
        /// passes, tags, locks, queue and flags it holds replace the material's, so values a script
        /// set for names the sheet does not list are gone and a declared property the sheet leaves
        /// out reads its shader's default (measured: tests/projects/toolapis matx.edit, mat.after).
        /// Matrices and arrays set from script are gone too (tests/projects/materialnames
        /// serialized.*); buffers (unmeasured) and the parent stay.
        /// </summary>
        internal void ApplySerialized(YNode body, IReferenceResolver resolver)
        {
            Inherit();
            var parent = m_Parent;
            if (parent != null)
                Unbound.Runtime.Stubs.Ignored("SerializedObject.ApplyModifiedProperties on a material variant",
                    "is not measured: the applied sheet becomes the variant's overrides, the rest is taken from the parent again");
            m_Floats.Clear(); m_Ints.Clear(); m_Vectors.Clear(); m_RawBindings.Clear(); m_VectorsAfterTexture.Clear();
            m_State.m_ValidatedFloats = null;
            m_Keywords.Clear(); m_KeywordExtras.Clear(); m_Tags.Clear(); m_TextureNames.Clear();
            m_DisabledPasses = null;
            m_Locked = null;
            // Matrices and arrays, which the sheet never holds, go too (tests/projects/materialnames
            // serialized.after); other releases keep them (unmeasured).
            if (Compat.MaterialScriptNamesMeasured)
            {
                m_Matrices.Clear();
                m_Arrays.Clear();
            }
            m_ScriptSet.RemoveWhere(id => !m_Matrices.ContainsKey(id) && !m_Buffers.ContainsKey(id) && !m_Arrays.ContainsKey(id));
            foreach (var p in m_Textures)
            {
                p.Value.Texture = null;
                (m_State.m_SpareSlots ??= new List<TextureSlot>()).Add(p.Value);
            }
            m_Textures.Clear();
            m_Name = body.Str("m_Name");
            hideFlags = (HideFlags)body.Int("m_ObjectHideFlags");
            ReadSerialized(body, resolver);
            if (parent != null)
            {
                // The data has no parent field: the variant keeps its parent, overrides what the
                // sheet lists and takes the rest from the parent again.
                m_Own = new HashSet<int>();
                foreach (var kind in new[] { SheetKind.Textures, SheetKind.Ints, SheetKind.Floats, SheetKind.Colors })
                    AddAll(m_Own, m_Sheet.List(kind));
                m_InheritedVersion = -1;
                Inherit();
            }
        }

        /// <summary>A built-in Material's stored state from its record (the install's object as
        /// the host reads it: references as {fileID, guid} into the built-in files), read as a
        /// project material's: its shader, keywords, saved properties and flags.</summary>
        internal void ReadBuiltinRecord(System.Text.Json.JsonElement fields)
        {
            if (fields.ValueKind != System.Text.Json.JsonValueKind.Object)
                throw new FormatException($"the record of built-in Material '{m_Name}' is not an object");
            ReadSerialized(YNode.FromJson(fields), BuiltinReferences.Instance);
        }

        /// <summary>References of the install's built-in resource files, resolved to their objects.</summary>
        sealed class BuiltinReferences : IReferenceResolver
        {
            internal static readonly BuiltinReferences Instance = new BuiltinReferences();

            public Object Resolve(ObjectRef reference, Type expected) =>
                reference.Guid == null || reference.FileId == 0 ? null : BuiltinShaders.Resolve(reference.Guid, reference.FileId);
        }

        /// <summary>Saved properties are lists of one-key maps (`- _Color: {...}`), or maps in old files.</summary>
        static IEnumerable<(string, YNode)> Entries(YNode list)
        {
            if (list == null) yield break;
            if (list.Kind == YKind.Map)
            {
                for (int i = 0; i < list.Keys.Length; i++) yield return (list.Keys[i], list.Values[i]);
                yield break;
            }
            foreach (var item in list.Seq())
            {
                if (item.Kind != YKind.Map) continue;
                if (item.Keys.Length == 1) yield return (item.Keys[0], item.Values[0]);
                else if (item.Get("first") is YNode first)
                    yield return (first.Kind == YKind.Map ? first.Str("name") : first.AsString(), item.Get("second"));
            }
        }
    }
}

using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.Rendering;

namespace UnityEngine
{
    /// <summary>A shader and the values of its properties. Changes are sent to the renderer before the
    /// next frame is drawn.</summary>
    [ClassId(21)]
    public partial class Material : Object
    {
        static Material s_Error;

        /// <summary>The material a renderer draws a slot without a material with: Unity's error
        /// shader (magenta, opaque). Made on first need, and again should it be destroyed.</summary>
        internal static Material Error
        {
            get
            {
                if (s_Error == null) s_Error = new Material(Shader.Find("Hidden/InternalErrorShader")) { hideFlags = HideFlags.HideAndDontSave };
                return s_Error;
            }
        }

        internal sealed class TextureSlot
        {
            internal Texture Texture;
            /// <summary>The render texture's element the shader samples (SetTexture's element).</summary>
            internal RenderTextureSubElement Element;
            /// <summary>Set through the element overload: getters do not see it under a name the
            /// shader does not declare (measured: tests/projects/rtdepth api.material.*).</summary>
            internal bool ElementBinding;
            internal Vector2 Scale = Vector2.one;
            internal Vector2 Offset;
            /// <summary>The renderer has the destroyed-texture stand-in for it (Material.Sync).</summary>
            internal bool SentDestroyed;
            /// <summary>The last GPU handle sent for this slot by <see cref="Sync"/> (0: none/unsynced).</summary>
            internal ulong SentHandle;
            /// <summary>The last pre-boxed <see cref="HdrDecode"/> value sent for this slot.</summary>
            internal object SentHdrDecode;
            /// <summary>The reference the material's data holds when it names no texture that loads
            /// (a GUID no asset has, an object its file lacks): kept as it was until a texture is
            /// set, as the Editor saves it (matches the Unity 6000.0.71f1 Editor,
            /// tests/projects/materialsave file.MissingProps, file.NoLocked._Missing).</summary>
            internal ObjectRef? Unresolved;
        }

        // Reload wrappers share one material's values and renderer state. Ordinary copies
        // construct a separate state through the regular constructors.
        sealed class MaterialState
        {
            internal Shader m_Shader;
            /// <summary>The shader reference the material's data holds when it names no shader that
            /// loads (no shader, an asset or object that is not there): the material then has the
            /// error shader, and its data keeps the reference as it was
            /// (see <see cref="UnresolvedShaderReference"/>).</summary>
            internal ObjectRef? m_UnresolvedShader;
            internal PendingValidation m_PendingEditorValidation;
            /// <summary>Floats whose write caused the material's validation: the value written, which
            /// the material reads and draws with, and the one the validation gave it, which its data
            /// holds (what a SerializedObject reads and a save writes) until the float changes.</summary>
            internal Dictionary<int, (float Written, float Saved)> m_ValidatedFloats;
            internal int m_CustomRenderQueue = -1;
            /// <summary>A variant's own serialized queue/flags as stored while inheriting from its
            /// parent (matches the Unity 6000.0.71f1 Editor, tests/projects/scenesave material-variants).</summary>
            internal int m_SerializedQueue = -1;
            internal bool m_SerializedInstancing;
            internal bool m_SerializedDoubleSidedGI;
            internal MaterialGlobalIlluminationFlags m_SerializedGIFlags = MaterialGlobalIlluminationFlags.EmissiveIsBlack;
            internal readonly Dictionary<int, float> m_Floats = new Dictionary<int, float>();
            internal readonly Dictionary<int, int> m_Ints = new Dictionary<int, int>();
            internal readonly Dictionary<int, Vector4> m_Vectors = new Dictionary<int, Vector4>();
            internal readonly HashSet<int> m_RawBindings = new HashSet<int>();
            /// <summary>Vectors set after a texture of the same name's `_HDR` (they win over the
            /// texture's decode values until the texture is set again).</summary>
            internal readonly HashSet<int> m_VectorsAfterTexture = new HashSet<int>();
            internal readonly Dictionary<int, Matrix4x4> m_Matrices = new Dictionary<int, Matrix4x4>();
            internal readonly Dictionary<int, TextureSlot> m_Textures = new Dictionary<int, TextureSlot>();
            /// <summary>Slots a copy dropped (ClearForCopyOf), for the next slot this material needs.</summary>
            internal List<TextureSlot> m_SpareSlots;
            internal readonly Dictionary<int, object> m_Buffers = new Dictionary<int, object>();
            internal Dictionary<int, (int Offset, int Size)> m_ConstantBufferRanges;
            internal readonly Dictionary<int, object> m_Arrays = new Dictionary<int, object>();
            internal readonly HashSet<string> m_Keywords = new HashSet<string>();
            internal readonly List<string> m_KeywordExtras = new List<string>();
            internal readonly HashSet<int> m_ScriptSet = new HashSet<int>();
            internal readonly HashSet<int> m_TextureNames = new HashSet<int>();
            internal readonly Dictionary<string, string> m_Tags = new Dictionary<string, string>(
                Unbound.Runtime.Compat.ShaderSubShaderSelectionMeasured ? StringComparer.OrdinalIgnoreCase : StringComparer.Ordinal);
            internal ulong m_Handle;
            internal Unbound.Runtime.GpuHandleLease m_NativeLease;
            internal bool m_Dirty = true;
            internal bool m_EnableInstancing;
            internal MaterialGlobalIlluminationFlags m_GIFlags = MaterialGlobalIlluminationFlags.EmissiveIsBlack;
            internal int m_Version;
            internal bool m_DoubleSidedGI;
            internal Material m_Parent;
            internal HashSet<int> m_Own;
            internal HashSet<int> m_Locked;
            internal bool m_AllowLocking = true;
            internal MaterialSerializedProperty m_OwnSerialized;
            internal MaterialSerializedProperty m_LockedSerialized;
            internal int m_InheritedVersion = -1;
            internal bool m_Inheriting;
            internal DisabledPassList m_DisabledPasses;
            internal int m_LodEpoch;
            internal int m_DestroyedTextureEpoch;
            internal int m_TextureSyncEpoch;
            internal bool m_HasDynamicScaleTexture;
            internal float m_DynamicScaleW;
            internal float m_DynamicScaleH;
            internal string m_SentShader;
            internal bool m_InheritQueue;
            internal bool m_InheritFlags;
            internal bool m_InheritKeywords;
            internal SavedSheet m_Sheet;
            internal int? m_ProfilerLayoutVersion;
            internal bool m_ProfilerPersistent;
            internal ProfilerExtraState m_ProfilerState;
            internal ProfilerStorage m_ProfilerStorage;
            internal Material m_ProfilerBlockSource;
            /// <summary>Underlying source material's instance ID when this material is an internal
            /// per-draw copy (e.g., <see cref="Renderer.DrawnMaterial"/> for a
            /// <see cref="MaterialPropertyBlock"/>, canvas clip variant, or camera replacement
            /// copy). 0 means use this material's own <see cref="Object.m_InstanceID"/>.</summary>
            internal int m_SortMaterialInstanceId;
            internal int m_VariantKeyVersion = -1;
            internal int m_MobileAlbedoVersion = -1;
            internal int m_MobileAlbedoDestroyedEpoch = -1;
            internal int m_MobileAlbedoSlotId;
            internal bool m_MobileAlbedoFound;
            internal int m_VariantShaderId;
            internal ulong m_VariantKey;
            internal int m_PassKeyVersion = -1;
            internal int m_PassKeyStamp = -1;
            internal int m_PassKey0 = -1, m_PassKey1 = -1, m_PassKey2 = -1;
            internal ulong m_PassVal0, m_PassVal1, m_PassVal2;
            internal string m_FastTag;
            internal ShaderPassInfo m_FastTagPassInfo;
            internal int m_FastTagVersion = -1;
            internal int m_FastTagLodEpoch = -1;
            internal int m_FastTagPassStamp = -1;
            internal int m_FastTagQueue;
            internal int m_FastTagShaderId;
            internal int m_FastTagFirstPass;
            internal int m_FastTagPassCount;
            internal ulong m_FastTagVariantKey;
            internal bool m_FastTagHasPass;
            internal bool m_FastTagHasDisabled;
            internal Material m_CanvasClipVariant;
            internal int m_CanvasClipVariantVersion = -1;
            internal bool m_CanvasClipVariantEnabled;
            internal bool m_CanvasClipVariantSynced;
        }

        static readonly int[] s_RenderStatePropIds =
        {
            Shader.PropertyToID("_Cull"),
            Shader.PropertyToID("_ZWrite"),
            Shader.PropertyToID("_ZTest"),
            Shader.PropertyToID("_SrcBlend"),
            Shader.PropertyToID("_DstBlend"),
            Shader.PropertyToID("_SrcBlendAlpha"),
            Shader.PropertyToID("_DstBlendAlpha"),
            Shader.PropertyToID("_BlendOp"),
            Shader.PropertyToID("_ColorMask"),
            Shader.PropertyToID("_Stencil"),
            Shader.PropertyToID("_StencilComp"),
            Shader.PropertyToID("_StencilOp"),
            Shader.PropertyToID("_StencilReadMask"),
            Shader.PropertyToID("_StencilWriteMask"),
            Shader.PropertyToID("_Surface"),
            Shader.PropertyToID("_Blend"),
            Shader.PropertyToID("_AlphaClip"),
            Shader.PropertyToID("_QueueOffset"),
            Shader.PropertyToID("_RenderFace"),
        };

        readonly MaterialState m_State = new MaterialState();

        /// <summary>Signed material instance ID used for Unity-parity equal-distance transparent
        /// tie-breaking. Internal per-draw copies (e.g. MPB copies) preserve their source
        /// material's ID instead of exposing their own synthetic copy ID.</summary>
        internal int SortMaterialInstanceId
        {
            get => m_State.m_SortMaterialInstanceId != 0 ? m_State.m_SortMaterialInstanceId : m_InstanceID;
            set => m_State.m_SortMaterialInstanceId = value;
        }

        internal Material ReloadWrapper() => (Material)CreateReloadWrapper();

        Shader m_Shader
        {
            get => m_State.m_Shader;
            set => m_State.m_Shader = value;
        }
        /// <summary>The shader the Editor gives a material whose shader reference does not load.</summary>
        static Shader ErrorShader => Shader.Find("Hidden/InternalErrorShader");

        /// <summary>The reference the material's data holds in place of its shader's when that
        /// names no shader that loads; null when the data holds its shader's own. A material read
        /// with a shader reference of no shader (none, a GUID of no asset, a file id of no object
        /// in a project shader or among the built-in ones) has the error shader, and a save writes
        /// the reference as read (matches the Unity 6000.0.71f1 Editor, tests/projects/missingshader
        /// material.*, save.*, saved_after.*). Not measured: a reference to an object that is not
        /// a shader (the Editor logs a failed cast wherever the shader is read), and a shader that
        /// is imported after the material loaded (the material keeps the error shader here).</summary>
        internal ObjectRef? UnresolvedShaderReference => m_State.m_UnresolvedShader;

        internal PendingValidation PendingEditorValidation
        {
            get => m_State.m_PendingEditorValidation;
            set => m_State.m_PendingEditorValidation = value;
        }
        internal int m_CustomRenderQueue
        {
            get => m_State.m_CustomRenderQueue;
            set
            {
                if (m_State.m_CustomRenderQueue == value) return;
                m_State.m_CustomRenderQueue = value;
                CanvasSystem.MarkVisualDirty();
            }
        }
        int m_SerializedQueue { get => m_State.m_SerializedQueue; set => m_State.m_SerializedQueue = value; }

        internal MaterialSerializedProperty ModifiedSerializedProperties =>
            m_Parent != null ? m_State.m_OwnSerialized : MaterialSerializedProperty.None;

        /// <summary>The queue and flags the material's data holds: a variant that does not override a
        /// serialized property keeps its own stored value, which a SerializedObject and file save
        /// read without overwriting it with the parent's (Unity 6000.0.71f1, tests/projects/gameinterop
        /// mat.variant.* and tests/projects/scenesave material-variants).</summary>
        internal int SerializedRenderQueue =>
            m_Parent != null && (m_State.m_OwnSerialized & MaterialSerializedProperty.CustomRenderQueue) == 0 ? m_SerializedQueue : m_CustomRenderQueue;
        internal bool SerializedEnableInstancing =>
            m_Parent != null && (m_State.m_OwnSerialized & MaterialSerializedProperty.EnableInstancingVariants) == 0 ? m_State.m_SerializedInstancing : m_EnableInstancing;
        internal bool SerializedDoubleSidedGI =>
            m_Parent != null && (m_State.m_OwnSerialized & MaterialSerializedProperty.DoubleSidedGI) == 0 ? m_State.m_SerializedDoubleSidedGI : m_DoubleSidedGI;
        internal MaterialGlobalIlluminationFlags SerializedLightmapFlags =>
            m_Parent != null && (m_State.m_OwnSerialized & MaterialSerializedProperty.LightmapFlags) == 0 ? m_State.m_SerializedGIFlags : m_GIFlags;
        internal Dictionary<int, float> m_Floats { get => m_State.m_Floats; }
        internal Dictionary<int, int> m_Ints { get => m_State.m_Ints; }
        internal Dictionary<int, Vector4> m_Vectors { get => m_State.m_Vectors; }
        // Synthetic renderer copies contain property-block GPU values, already in working space.
        internal HashSet<int> m_RawBindings { get => m_State.m_RawBindings; }
        HashSet<int> m_VectorsAfterTexture { get => m_State.m_VectorsAfterTexture; }
        internal Dictionary<int, Matrix4x4> m_Matrices { get => m_State.m_Matrices; }
        internal Dictionary<int, TextureSlot> m_Textures { get => m_State.m_Textures; }
        internal bool HasReachabilityState => m_State != null;
        internal Shader ReachabilitySingleTagShader => m_SingleTagEnabledShader;
        internal Shader ReachabilityShader => m_State.m_Shader;
        internal Material ReachabilityParent => m_State.m_Parent;
        internal Shader ReachabilitySheetShader => m_State.m_Sheet?.FilledFor;
        internal List<TextureSlot> ReachabilitySpareSlots => m_State.m_SpareSlots;
        internal Material ReachabilityProfilerBlockSource => m_State.m_ProfilerBlockSource;
        internal Material ReachabilityCanvasClipVariant => m_State.m_CanvasClipVariant;
        /// <summary>Buffers by property (ComputeBuffer or GraphicsBuffer): structured buffers, and
        /// constant buffers by their cbuffer's name.</summary>
        internal Dictionary<int, object> m_Buffers { get => m_State.m_Buffers; }
        internal Dictionary<int, (int Offset, int Size)> m_ConstantBufferRanges => m_State.m_ConstantBufferRanges;
        /// <summary>Array properties: float[], Vector4[] (colors too) or Matrix4x4[].</summary>
        internal Dictionary<int, object> m_Arrays { get => m_State.m_Arrays; }
        internal HashSet<string> m_Keywords { get => m_State.m_Keywords; }
        /// <summary>Keyword names given again, and empty ones: the material keeps them as given
        /// (canonical mat.set.shaderKeywords lists an undeclared name as often as it was set). They
        /// are not drawn with: the renderer gets <see cref="m_Keywords"/> as before.</summary>
        internal List<string> m_KeywordExtras { get => m_State.m_KeywordExtras; }
        /// <summary>Names set from script: the material has them whatever its shader declares.</summary>
        internal HashSet<int> m_ScriptSet { get => m_State.m_ScriptSet; }
        /// <summary>Texture names the material has a slot for: those of the shaders it had, those
        /// saved with it (the values of other saved names are kept for a later shader, unseen).</summary>
        internal HashSet<int> m_TextureNames { get => m_State.m_TextureNames; }
        internal Dictionary<string, string> m_Tags { get => m_State.m_Tags; }
        internal ulong m_Handle
        {
            get => m_State.m_Handle;
            set
            {
                if (m_State.m_Handle != value)
                {
                    m_State.m_Handle = value;
                    m_State.m_NativeLease = Unbound.Runtime.GpuHandleLease.Update(
                        m_State.m_NativeLease, value, Unbound.Runtime.GpuHandleKind.Material);
                }
            }
        }
        internal bool m_Dirty { get => m_State.m_Dirty; set => m_State.m_Dirty = value; }
        bool m_EnableInstancing { get => m_State.m_EnableInstancing; set => m_State.m_EnableInstancing = value; }
        MaterialGlobalIlluminationFlags m_GIFlags { get => m_State.m_GIFlags; set => m_State.m_GIFlags = value; }

        static readonly int s_Color = Shader.PropertyToID("_Color");
        static readonly int s_MainTex = Shader.PropertyToID("_MainTex");

        static readonly HashSet<int> s_NoIds = new HashSet<int>();

        static readonly int s_MobileBaseMapId = Shader.PropertyToID("_BaseMap");
        static readonly int s_MobileMainTexId = Shader.PropertyToID("_MainTex");
        static readonly int s_MobileMainTextureId = Shader.PropertyToID("_MainTexture");
        static readonly int s_MobileAlbedoId = Shader.PropertyToID("_Albedo");
        static readonly int s_MobileAlbedoMapId = Shader.PropertyToID("_AlbedoMap");
        static readonly int s_MobileBaseColorMapId = Shader.PropertyToID("_BaseColorMap");
        static readonly int s_MobileDiffuseId = Shader.PropertyToID("_Diffuse");

        static readonly Dictionary<int, (int BaseId, string BaseName)> s_ScaleOffsetCache = new Dictionary<int, (int, string)>();

        internal Material() { }

        public Material(Shader shader)
        {
            MainThreadCheck.Check("CreateWithShader");
            if (shader == null) throw new ArgumentNullException(nameof(shader), "Creating a material requires a shader.");
            m_Name = shader.name;
            StartWith(shader);
            StartMeasuringPropertyStorage();
        }

        /// <summary>The shader a new material starts with: its default textures and its keyword
        /// drawers' keywords, and no earlier shader's defaults (see <see cref="KeepDefaultsOf"/>).
        /// Also how a model importer that picks the shader itself makes its material (measured:
        /// the legacy importer's URP Lit materials keep Lit's own _Parallax, tests/projects/modelimport).</summary>
        internal void StartWith(Shader shader)
        {
            m_Shader = shader;
            m_State.m_UnresolvedShader = null;
            m_TextureNames.Clear();
            AddTextureNames();
            shader.ImportedTextures();
            foreach (var pair in shader.m_DefaultTextures)
                if (pair.Value != null) Slot(Shader.PropertyToID(pair.Key)).Texture = pair.Value;
            TakeNonModifiableTextures();
            DrawerKeywords();
        }

        /// <summary>The shader's non-modifiable textures in the material's slots of the texture
        /// properties it declares: a new material starts with them and a loaded one takes them
        /// whatever its data held, which a save then writes (matches the Unity 6000.0.71f1 Editor,
        /// tests/projects/materialsave file.OtherLocked, file.NoLocked, file.New). A texture set
        /// from script afterwards is what the slot (and a save) holds, while GetTexture still
        /// answers the shader's (saved.SetLocked._Locked; what draws then is not measured).</summary>
        void TakeNonModifiableTextures()
        {
            if (m_Shader == null) return;
            m_Shader.ImportedTextures();
            if (m_Shader.m_NonModifiableTextures.Count == 0) return;
            foreach (var p in m_Shader.m_Properties)
                if (p.Type == ShaderPropertyType.Texture && m_Shader.NonModifiableTexture(p.Name) is Texture texture)
                {
                    var slot = Slot(Shader.PropertyToID(p.Name));
                    slot.Texture = texture;
                    slot.Unresolved = null;
                }
        }

        void AddTextureNames()
        {
            if (m_Shader == null) return;
            foreach (var p in m_Shader.m_Properties)
                if (p.Type == ShaderPropertyType.Texture) m_TextureNames.Add(Shader.PropertyToID(p.Name));
        }

        /// <summary>A new material's keywords from its shader's keyword drawers at their defaults:
        /// <c>[Toggle]</c>, <c>[ToggleOff]</c>, <c>[KeywordEnum]</c> (measured, 6000.0).</summary>
        void DrawerKeywords()
        {
            foreach (var p in m_Shader.m_Properties)
            {
                foreach (var attribute in p.Attributes)
                {
                    int open = attribute.IndexOf('(');
                    var drawer = (open < 0 ? attribute : attribute.Substring(0, open)).Trim();
                    var args = open < 0 ? "" : attribute.Substring(open + 1).TrimEnd(')').Trim();
                    float value = p.DefaultValue.x;
                    switch (drawer)
                    {
                        case "Toggle":
                            if (value != 0f) m_Keywords.Add(args.Length > 0 ? args : p.Name.ToUpperInvariant() + "_ON");
                            break;
                        case "ToggleOff":
                            if (value == 0f) m_Keywords.Add(args.Length > 0 ? args : p.Name.ToUpperInvariant() + "_OFF");
                            break;
                        case "KeywordEnum":
                        {
                            var options = args.Split(',');
                            int index = (int)value;
                            if (index >= 0 && index < options.Length)
                                m_Keywords.Add((p.Name + "_" + options[index].Trim()).ToUpperInvariant().Replace(' ', '_'));
                            break;
                        }
                    }
                }
            }
        }

        /// <summary>A copy; of a variant, a variant of the same parent with the same overrides
        /// (canonical variant.newFrom; <c>new Material(source)</c> does not copy property locks,
        /// whereas <c>Object.Instantiate</c> via <see cref="CloneObject"/> does: canonical
        /// variant.instance and tests/projects/scenesave material-variants copyOfA.lockBeforeParent).
        /// It has every setting of the source, its GI flags and double-sided GI too ("copying all
        /// properties", 6000.0), but not the names set from script that its shader does not declare
        /// (<see cref="ForgetScriptNamesOutsideShader"/>).</summary>
        public Material(Material source) : this(source, measureProfilerAllocation: true) => ForgetScriptNamesOutsideShader();

        internal Material(Material source, bool measureProfilerAllocation, bool copyLocks = false, bool pendingProfiler = false)
        {
            if (source == null) throw new ArgumentNullException(nameof(source));
            source.Inherit();
            CopyFrom(source);
            m_DoubleSidedGI = source.m_DoubleSidedGI;
            m_Name = source.m_Name;
            m_Parent = source.m_Parent;
            m_Own = source.m_Own != null ? new HashSet<int>(source.m_Own) : null;
            // Object.Instantiate copies property locks (tests/projects/shaderkeywords variant.instance);
            // new Material(source) does not (tests/projects/scenesave material-variants copyOfA.lockBeforeParent).
            if (copyLocks)
            {
                m_Locked = source.m_Locked != null ? new HashSet<int>(source.m_Locked) : null;
                m_State.m_LockedSerialized = source.m_State.m_LockedSerialized;
            }
            m_State.m_OwnSerialized = source.m_State.m_OwnSerialized;
            // m_AllowLocking defaults to true on copies (measured: tests/projects/materialeditor matState/ser.copy.allowLocking).
            m_InheritQueue = source.m_InheritQueue;
            m_InheritFlags = source.m_InheritFlags;
            m_InheritKeywords = source.m_InheritKeywords;
            // The copy already has what the source inherited.
            m_InheritedVersion = source.m_InheritedVersion;
            // A plain runtime copy starts with its own declared property storage. The source's
            // appended scalar reservation does not carry over (tests/projects/materialmemory).
            if (measureProfilerAllocation)
                StartMeasuringCopiedMaterial(source, pendingProfiler);
        }

        [global::System.@ObsoleteAttribute("Creating materials from shader source string is no longer supported. Use Shader assets instead.", false)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)]
        public Material(string contents) : this(Shader.Find("Unlit/Color")) { }

        /// <summary>HashSet.UnionWith without its boxed enumerator (copies made per change of a
        /// drawn material stay free of allocations).</summary>
        static void AddAll<T>(HashSet<T> into, HashSet<T> from)
        {
            foreach (var item in from) into.Add(item);
        }

        internal Object CloneObject()
        {
            var clone = new Material(this, measureProfilerAllocation: true, copyLocks: true, pendingProfiler: true);
            clone.ForgetScriptNamesOutsideShader();
            if (clone.m_State.m_ProfilerLayoutVersion.HasValue)
                clone.m_State.m_ProfilerStorage = ProfilerStorage.Pending;
            return clone;
        }

        /// <summary>A change made through the API: also an Editor change of a material asset, which
        /// the Editor then saves (AssetDatabase.SaveAssets, its exit; measured in
        /// tests/projects/scenesave: a property set by script dirties the asset in Edit and Play mode).</summary>
        internal void MarkDirty()
        {
            MarkChanged();
            if (IsPersistentAsset) EditorHooks.Current.SetDirty(this);
        }

        /// <summary>A change of the material's state that is no edit (reading it, inheriting from its parent).</summary>
        internal static int s_AnyVersion;

        internal void MarkChanged()
        {
            m_Dirty = true;
            m_Version++;
            s_AnyVersion++;
            ObjectDispatch.Changed(this);
        }

        /// <summary>Marks a write that left the synced GPU material packet bit-identical (preserves
        /// version, asset dirtying and dispatcher notifications without forcing a redundant GPU upload).</summary>
        void MarkUnchangedGpu(bool markAssetDirty)
        {
            m_Version++;
            s_AnyVersion++;
            ObjectDispatch.Changed(this);
            if (markAssetDirty && IsPersistentAsset) EditorHooks.Current.SetDirty(this);
        }

        /// <summary>Counts changes, for copies made from this material (property blocks).</summary>
        internal int m_Version { get => m_State.m_Version; set => m_State.m_Version = value; }

        public Shader shader
        {
            get { MainThreadCheck.Check("get_shader"); return m_Shader; }
            set
            { MainThreadCheck.Check("set_shader");
                // No shader gives the error shader, as a material whose data names none has, and
                // its data then holds no shader; any shader assigned, its own included, is the one
                // the data names (tests/projects/missingshader assign.null, saved_after.*).
                m_State.m_UnresolvedShader = value == null ? default(ObjectRef) : null;
                if (value == null) value = ErrorShader;
                if (value != m_Shader)
                {
                    KeepDefaultsOf(m_Shader);
                    ResetRenderQueue(value);
                    // The names set from script stop counting: the material then has the new
                    // shader's names, as it has for saved values (measured:
                    // tests/projects/materials scripted.*: a value set for a name the new shader
                    // lacks is unseen, also back under a shader without it, and seen with its
                    // value under one declaring it).
                    m_ScriptSet.Clear();
                    // The sheet keeps the properties of the shader it leaves (measured).
                    if (m_Sheet == null && m_Shader != null)
                    {
                        m_Sheet = new SavedSheet();
                        m_Sheet.Fill(m_Shader);
                    }
                }
                var previousShader = m_Shader;
                bool changed = value != previousShader;
                m_Shader = value;
                if (changed)
                {
                    CanvasSystem.MarkVisualDirty();
                    RecordProfilerShaderSwap(previousShader, value);
                }
                // A model's material owes the validation of the Editor's own editors only; a loaded
                // asset is validated by the new shader's editor as the shader is set (below).
                if (changed && PendingEditorValidation == PendingValidation.Imported && !EditorHooks.Current.MaterialUsesBuiltinEditor(value))
                    PendingEditorValidation = PendingValidation.None;
                TouchSheet();
                AddTextureNames();
                MarkDirty();
                if (changed && m_ValidateOnShaderChange) EditorHooks.Current.ValidateMaterial(this, editorsOfTheEditor: false);
            }
        }

        /// <summary>Set while a model's import makes the material: the Editor validates it with the
        /// new shader's editor as its shader is set (<see cref="Unbound.Runtime.ModelMaterialImport"/>).</summary>
        internal bool m_ValidateOnShaderChange;

        /// <summary>Set while a project's OnPostprocessMaterial has a model's material: the first
        /// access of a property value through the Material API validates the material with its
        /// shader's editor first; reading its shader, GI flags or keywords does not (matches the
        /// Unity 6000.0.71f1 Editor, tests/projects/modelimport URPHookRecord: the legacy
        /// importer's transparent URP materials end opaque). Measured for HasProperty, GetFloat
        /// and GetColor; writes, setting the shader and the typed Has* queries are not
        /// (writes and a shader change take the same path here, the Has* queries do not).</summary>
        internal bool m_ValidateOnPropertyAccess;

        void ValidateOnAccess(bool validateDeferred = true)
        {
            if (m_ValidateOnPropertyAccess)
            {
                m_ValidateOnPropertyAccess = false;
                EditorHooks.Current.ValidateMaterial(this, editorsOfTheEditor: false);
            }
            if (validateDeferred) ValidateDeferredEditor();
        }

        /// <summary>The validation the material still owes (<see cref="PendingValidation"/>), on a
        /// property value access, SetPass or a shader set.</summary>
        internal void ValidateDeferredEditor()
        {
            if (PendingEditorValidation == PendingValidation.None) return;
            PendingEditorValidation = PendingValidation.None;
            EditorHooks.Current.ValidateMaterial(this);
        }

        /// <summary>The validation a draw makes: a model's imported material's; a loaded material
        /// asset's in Edit mode only (an Edit mode render validates what it draws, a Play mode draw
        /// does not: tests/projects/graphqueue scene.*, tests/projects/urpwrites played.LitStaleDrawn,
        /// <see cref="PendingValidation.Loaded"/>).</summary>
        internal void ValidateDeferredEditorForDraw()
        {
            var pending = PendingEditorValidation;
            if (pending == PendingValidation.Imported || (pending == PendingValidation.Loaded && !Application.IsPlayingRuntime))
                ValidateDeferredEditor();
        }

        internal int QueueForDraw()
        {
            ValidateDeferredEditorForDraw();
            return renderQueue;
        }

        /// <summary>
        /// Documented (Material.renderQueue, 6000.0): "if a shader on the material is changed, the
        /// render queue resets to that of the shader itself": the override goes, the queue is then
        /// the new shader's (rawRenderQueue -1). The same page's limitation: in batch mode an SRP
        /// loads only when something first renders, which can change the selected SubShader and so
        /// the shader's queue read afterwards (Shader.renderQueue answers that; not decided here).
        /// Assigning the shader it has is no change and keeps it; a change to and from the error
        /// shader resets as well, no shader included (tests/projects/missingshader assign.unlit,
        /// assign.null_queue, assign.error_queue). Not documented, so the override stays, with a
        /// warning: a variant that takes its parent's queue (the parent's state, taken again later).
        /// </summary>
        void ResetRenderQueue(Shader next)
        {
            if (m_Parent != null && m_InheritQueue)
            {
                if (Inherited().m_CustomRenderQueue >= 0)
                    Unbound.Runtime.Stubs.Ignored("Material.shader of a variant that takes its parent's render queue",
                        "keeps the parent's queue: a shader change is not measured on variants");
                return;
            }
            if (m_CustomRenderQueue < 0) return;
            m_CustomRenderQueue = -1;
        }

        /// <summary>A material holds a value for every property of its shader from the start, so
        /// the shader it leaves keeps its defaults for names the next one declares too (measured:
        /// a model material the built-in preprocessor made Standard and URP's made Lit keeps
        /// Standard's _Parallax, tests/projects/modelimport).</summary>
        void KeepDefaultsOf(Shader shader)
        {
            if (shader == null || m_Parent != null) return;
            foreach (var p in shader.m_Properties)
            {
                int id = Shader.PropertyToID(p.Name);
                switch (p.Type)
                {
                    case ShaderPropertyType.Float:
                    case ShaderPropertyType.Range:
                        if (!m_Floats.ContainsKey(id)) m_Floats[id] = p.DefaultValue.x;
                        break;
                    case ShaderPropertyType.Int:
                        if (!m_Ints.ContainsKey(id)) m_Ints[id] = (int)p.DefaultValue.x;
                        break;
                    case ShaderPropertyType.Color:
                    case ShaderPropertyType.Vector:
                        if (!m_Vectors.ContainsKey(id)) m_Vectors[id] = p.DefaultValue;
                        break;
                }
            }
        }

        // The main colour and texture: the shader's properties marked [MainColor] and [MainTexture],
        // else _Color and _MainTex (measured, 6000.0).
        int MainColor => m_Shader != null ? m_Shader.FlaggedProperty(ShaderPropertyFlags.MainColor, s_Color) : s_Color;
        int MainTex => m_Shader != null ? m_Shader.FlaggedProperty(ShaderPropertyFlags.MainTexture, s_MainTex) : s_MainTex;

        public Color color
        {
            get { MainThreadCheck.Check("GetFirstPropertyNameIdByAttribute"); return GetColor(MainColor); }
            set { MainThreadCheck.Check("GetFirstPropertyNameIdByAttribute"); SetColor(MainColor, value); }
        }

        public Texture mainTexture
        {
            get { MainThreadCheck.Check("GetFirstPropertyNameIdByAttribute"); return GetTexture(MainTex); }
            set { MainThreadCheck.Check("GetFirstPropertyNameIdByAttribute"); SetTexture(MainTex, value); }
        }

        public Vector2 mainTextureOffset
        {
            get => GetTextureOffset(MainTex);
            set => SetTextureOffset(MainTex, value);
        }

        public Vector2 mainTextureScale
        {
            get => GetTextureScale(MainTex);
            set => SetTextureScale(MainTex, value);
        }

        public int renderQueue
        {
            get { MainThreadCheck.Check("get_renderQueue"); return Inherited().m_CustomRenderQueue >= 0 ? m_CustomRenderQueue : m_Shader != null ? m_Shader.renderQueue : 2000; }
            set
            { MainThreadCheck.Check("set_renderQueue");
                Inherit();
                if (m_CustomRenderQueue == value) return;
                m_CustomRenderQueue = value;
                m_SerializedQueue = value;
                if (m_Parent != null)
                {
                    m_State.m_OwnSerialized |= MaterialSerializedProperty.CustomRenderQueue;
                    m_InheritQueue = false;
                }
                CanvasSystem.MarkVisualDirty();
                MarkDirty();
            }
        }

        internal bool HasParent => m_Parent != null;

        internal int RenderQueueInternal()
        {
            if (m_Parent != null) Inherit();
            return m_CustomRenderQueue >= 0 ? m_CustomRenderQueue : (m_Shader != null ? m_Shader.m_RenderQueue : 2000);
        }

        public int rawRenderQueue => Inherited().m_CustomRenderQueue;

        // A changed flag is a change of the material: its variants and the copies made from it
        // (canvas clipping, property blocks, replacement shaders) take it again.
        public MaterialGlobalIlluminationFlags globalIlluminationFlags
        {
            get { Inherit(); return m_GIFlags; }
            set
            {
                Inherit();
                if (m_GIFlags == value) return;
                StopMeasuringPropertyStorage();
                m_GIFlags = value;
                m_State.m_SerializedGIFlags = value;
                if (m_Parent != null) m_State.m_OwnSerialized |= MaterialSerializedProperty.LightmapFlags;
                MarkDirty();
            }
        }

        public bool doubleSidedGI
        {
            get { Inherit(); return m_DoubleSidedGI; }
            set
            {
                Inherit();
                if (m_DoubleSidedGI == value) return;
                StopMeasuringPropertyStorage();
                m_DoubleSidedGI = value;
                m_State.m_SerializedDoubleSidedGI = value;
                if (m_Parent != null) m_State.m_OwnSerialized |= MaterialSerializedProperty.DoubleSidedGI;
                MarkDirty();
            }
        }
        bool m_DoubleSidedGI { get => m_State.m_DoubleSidedGI; set => m_State.m_DoubleSidedGI = value; }

        public bool enableInstancing
        {
            get { MainThreadCheck.Check("get_enableInstancing"); Inherit(); return m_EnableInstancing; }
            set
            { MainThreadCheck.Check("set_enableInstancing");
                Inherit();
                if (m_EnableInstancing == value) return;
                m_EnableInstancing = value;
                m_State.m_SerializedInstancing = value;
                if (m_Parent != null) m_State.m_OwnSerialized |= MaterialSerializedProperty.EnableInstancingVariants;
                MarkDirty();
            }
        }

        public int passCount { get { MainThreadCheck.Check("get_passCount"); return m_Shader != null ? m_Shader.passCount : 0; } }

        internal override void OnEngineDestroy()
        {
            var clipVariant = m_State.m_CanvasClipVariant;
            m_State.m_CanvasClipVariant = null;
            if (clipVariant != null && !clipVariant.m_Destroyed)
                DestroyImmediate(clipVariant, true);
            m_State.m_ProfilerBlockSource = null;
            CanvasSystem.MarkVisualDirty();
            Native.ReleaseMaterial(m_Handle);
            m_Handle = 0;
        }

        internal override Action CreateDetachedNativeReleaser()
        {
            ulong handle = m_Handle;
            return handle != 0 ? () => Native.ReleaseMaterial(handle) : null;
        }
    }

    public enum MaterialPropertyType
    {
        Float = 0,
        Int = 1,
        Vector = 2,
        Matrix = 3,
        Texture = 4,
        ConstantBuffer = 5,
        ComputeBuffer = 6,
    }

    [Flags]
    public enum MaterialGlobalIlluminationFlags
    {
        None = 0,
        RealtimeEmissive = 1,
        BakedEmissive = 2,
        EmissiveIsBlack = 4,
        AnyEmissive = 3,
    }

    internal enum MaterialSerializedProperty
    {
        None = 0,
        LightmapFlags = 2,
        EnableInstancingVariants = 4,
        DoubleSidedGI = 8,
        CustomRenderQueue = 16,
    }
}

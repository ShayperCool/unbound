using System;

namespace UnityEngine
{
    public sealed partial class SerializeField : Attribute
    {
    }

    [AttributeUsage(AttributeTargets.Field)]
    public sealed partial class SerializeReference : Attribute
    {
    }

    public sealed partial class HideInInspector : Attribute
    {
    }

    [AttributeUsage(AttributeTargets.Class, AllowMultiple = true)]
    public sealed partial class RequireComponent : Attribute
    {
        public Type m_Type0;
        public Type m_Type1;
        public Type m_Type2;

        public RequireComponent(Type requiredComponent) { m_Type0 = requiredComponent; }

        public RequireComponent(Type requiredComponent, Type requiredComponent2)
        {
            m_Type0 = requiredComponent;
            m_Type1 = requiredComponent2;
        }

        public RequireComponent(Type requiredComponent, Type requiredComponent2, Type requiredComponent3)
        {
            m_Type0 = requiredComponent;
            m_Type1 = requiredComponent2;
            m_Type2 = requiredComponent3;
        }
    }

    [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Class, Inherited = false)]
    public sealed partial class DisallowMultipleComponent : Attribute
    {
    }

    public sealed partial class ExecuteInEditMode : Attribute
    {
    }

    public sealed partial class ExecuteAlways : Attribute
    {
    }

    [AttributeUsage(AttributeTargets.Class)]
    public partial class DefaultExecutionOrder : Attribute
    {
        public DefaultExecutionOrder(int order) { this.order = order; }
        public int order { get; }
    }

    public sealed partial class AddComponentMenu : Attribute
    {
        public AddComponentMenu(string menuName) { componentMenu = menuName; }
        public AddComponentMenu(string menuName, int order) { componentMenu = menuName; componentOrder = order; }
        public string componentMenu { get; }
        public int componentOrder { get; }
    }

    [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Class, AllowMultiple = false, Inherited = false)]
    public sealed partial class CreateAssetMenuAttribute : Attribute
    {
        public string menuName { get; set; }
        public string fileName { get; set; }
        public int order { get; set; }
    }

    [AttributeUsage(AttributeTargets.Method, AllowMultiple = true)]
    public sealed partial class ContextMenu : Attribute
    {
        public readonly string menuItem;
        public readonly bool validate;
        public readonly int priority;
        public ContextMenu(string itemName) : this(itemName, false) { }
        public ContextMenu(string itemName, bool isValidateFunction) : this(itemName, isValidateFunction, 1000000) { }
        public ContextMenu(string itemName, bool isValidateFunction, int priority)
        {
            menuItem = itemName;
            validate = isValidateFunction;
            this.priority = priority;
        }
    }

    [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Field, Inherited = true, AllowMultiple = true)]
    public partial class ContextMenuItemAttribute : PropertyAttribute
    {
        public readonly string name;
        public readonly string function;
        public ContextMenuItemAttribute(string name, string function)
        {
            this.name = name;
            this.function = function;
        }
    }

    [AttributeUsage(AttributeTargets.Class, AllowMultiple = false)]
    public partial class HelpURLAttribute : Attribute
    {
        public HelpURLAttribute(string url)
        {
            m_Url = url;
            m_DispatchingFieldName = "";
            m_Dispatcher = false;
        }

        internal HelpURLAttribute(string defaultURL, string dispatchingFieldName)
        {
            m_Url = defaultURL;
            m_DispatchingFieldName = dispatchingFieldName;
            m_Dispatcher = !string.IsNullOrEmpty(dispatchingFieldName);
        }

        public virtual string URL => m_Url;

        internal readonly string m_Url;
        internal readonly bool m_Dispatcher;
        internal readonly string m_DispatchingFieldName;
    }

    [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Class, Inherited = true, AllowMultiple = false)]
    public partial class SelectionBaseAttribute : Attribute
    {
    }

    [AttributeUsage(AttributeTargets.Class, Inherited = false)]
    public partial class ExcludeFromPresetAttribute : Attribute
    {
    }

    namespace Scripting
    {
        [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Assembly | global::System.AttributeTargets.Class | global::System.AttributeTargets.Struct | global::System.AttributeTargets.Enum | global::System.AttributeTargets.Constructor | global::System.AttributeTargets.Method | global::System.AttributeTargets.Property | global::System.AttributeTargets.Field | global::System.AttributeTargets.Event | global::System.AttributeTargets.Interface | global::System.AttributeTargets.Delegate, Inherited = false)]
        public partial class PreserveAttribute : Attribute
        {
        }

        [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Assembly)]
        public partial class AlwaysLinkAssemblyAttribute : Attribute
        {
        }

        [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Class, AllowMultiple = false)]
        public partial class RequireDerivedAttribute : Attribute
        {
        }

        [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Interface, AllowMultiple = false)]
        public partial class RequireImplementorsAttribute : Attribute
        {
        }

        [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Constructor | global::System.AttributeTargets.Method | global::System.AttributeTargets.Property | global::System.AttributeTargets.Field | global::System.AttributeTargets.Event)]
        public partial class RequiredMemberAttribute : Attribute
        {
        }

        [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Class, AllowMultiple = false)]
        public partial class RequireAttributeUsagesAttribute : Attribute
        {
        }
    }


    [AttributeUsage(AttributeTargets.Method, AllowMultiple = false)]
    public partial class RuntimeInitializeOnLoadMethodAttribute : Scripting.PreserveAttribute
    {
        public RuntimeInitializeOnLoadMethodAttribute() { loadType = RuntimeInitializeLoadType.AfterSceneLoad; }
        public RuntimeInitializeOnLoadMethodAttribute(RuntimeInitializeLoadType loadType) { this.loadType = loadType; }
        public RuntimeInitializeLoadType loadType { get; private set; }
    }

    // ------------------------------------------------------------------ inspector attributes

    [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Property | global::System.AttributeTargets.Field, Inherited = true, AllowMultiple = false)]
    public abstract partial class PropertyAttribute : Attribute
    {
        protected PropertyAttribute() { }
        protected PropertyAttribute(bool applyToCollection) { applyToCollection_ = applyToCollection; }
        readonly bool applyToCollection_;
        public int order { get; set; }
        public bool applyToCollection => applyToCollection_;
    }

    [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Property | global::System.AttributeTargets.Field, Inherited = true, AllowMultiple = true)]
    public partial class HeaderAttribute : PropertyAttribute
    {
        public readonly string header;
        public HeaderAttribute(string header) : base(global::Unbound.Runtime.Compat.DefaultConstructorStateMeasured) { this.header = header; }
    }

    [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Field, Inherited = true, AllowMultiple = true)]
    public partial class SpaceAttribute : PropertyAttribute
    {
        public readonly float height;
        public SpaceAttribute() : base(global::Unbound.Runtime.Compat.DefaultConstructorStateMeasured) { height = 8f; }
        public SpaceAttribute(float height) : base(global::Unbound.Runtime.Compat.DefaultConstructorStateMeasured) { this.height = height; }
    }

    [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.All, Inherited = true, AllowMultiple = false)]
    public partial class TooltipAttribute : PropertyAttribute
    {
        public readonly string tooltip;
        public TooltipAttribute(string tooltip) { this.tooltip = tooltip; }
    }

    [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Property | global::System.AttributeTargets.Field, Inherited = true, AllowMultiple = false)]
    public sealed partial class RangeAttribute : PropertyAttribute
    {
        public readonly float min;
        public readonly float max;
        public RangeAttribute(float min, float max)
        {
            this.min = min;
            this.max = max;
        }
    }

    [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Property | global::System.AttributeTargets.Field, Inherited = true, AllowMultiple = false)]
    public sealed partial class MinAttribute : PropertyAttribute
    {
        public readonly float min;
        public MinAttribute(float min) { this.min = min; }
    }

    [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Property | global::System.AttributeTargets.Field, Inherited = true, AllowMultiple = false)]
    public sealed partial class MultilineAttribute : PropertyAttribute
    {
        public readonly int lines;
        public MultilineAttribute() { lines = 3; }
        public MultilineAttribute(int lines) { this.lines = lines; }
    }

    [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Property | global::System.AttributeTargets.Field, Inherited = true, AllowMultiple = false)]
    public sealed partial class TextAreaAttribute : PropertyAttribute
    {
        public readonly int minLines;
        public readonly int maxLines;
        public TextAreaAttribute() { minLines = 3; maxLines = 3; }
        public TextAreaAttribute(int minLines, int maxLines)
        {
            this.minLines = minLines;
            this.maxLines = maxLines;
        }
    }

    [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Property | global::System.AttributeTargets.Field, Inherited = true, AllowMultiple = false)]
    public sealed partial class ColorUsageAttribute : PropertyAttribute
    {
        const string k_UnusedField = "This field is no longer used for anything.";

        public readonly bool showAlpha = true;
        public readonly bool hdr;

        // The former HDR picker limits, still stored with the Unity 6000.0 defaults.
        [Obsolete(k_UnusedField)] public readonly float minBrightness = 0f;
        [Obsolete(k_UnusedField)] public readonly float maxBrightness = 8f;
        [Obsolete(k_UnusedField)] public readonly float minExposureValue = 0.125f;
        [Obsolete(k_UnusedField)] public readonly float maxExposureValue = 3f;

        public ColorUsageAttribute(bool showAlpha) { this.showAlpha = showAlpha; }
        public ColorUsageAttribute(bool showAlpha, bool hdr)
        {
            this.showAlpha = showAlpha;
            this.hdr = hdr;
        }

        [Obsolete("Brightness and exposure parameters are no longer used for anything. Use ColorUsageAttribute(bool showAlpha, bool hdr)")]
        public ColorUsageAttribute(bool showAlpha, bool hdr, float minBrightness, float maxBrightness, float minExposureValue, float maxExposureValue)
        {
            this.showAlpha = showAlpha;
            this.hdr = hdr;
            this.minBrightness = minBrightness;
            this.maxBrightness = maxBrightness;
            this.minExposureValue = minExposureValue;
            this.maxExposureValue = maxExposureValue;
        }
    }

    [AttributeUsage(AttributeTargets.Field, Inherited = true, AllowMultiple = false)]
    public sealed partial class GradientUsageAttribute : PropertyAttribute
    {
        public readonly bool hdr;
        public readonly ColorSpace colorSpace;
        public GradientUsageAttribute(bool hdr) { this.hdr = hdr; colorSpace = ColorSpace.Gamma; }
        public GradientUsageAttribute(bool hdr, ColorSpace colorSpace) { this.hdr = hdr; this.colorSpace = colorSpace; }
    }

    [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Property | global::System.AttributeTargets.Field, Inherited = true, AllowMultiple = false)]
    public sealed partial class DelayedAttribute : PropertyAttribute
    {
    }

    [AttributeUsage(AttributeTargets.Field, Inherited = true, AllowMultiple = false)]
    public partial class InspectorNameAttribute : PropertyAttribute
    {
        public readonly string displayName;
        public InspectorNameAttribute(string displayName) { this.displayName = displayName; }
    }

    [AttributeUsage(AttributeTargets.Field, Inherited = true, AllowMultiple = false)]
    public sealed partial class NonReorderableAttribute : PropertyAttribute
    {
    }

    [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Enum)]
    public sealed partial class InspectorOrderAttribute : PropertyAttribute
    {
        internal InspectorSort m_inspectorSort { get; private set; }
        internal InspectorSortDirection m_sortDirection { get; private set; }

        public InspectorOrderAttribute(InspectorSort inspectorSort = InspectorSort.ByName, InspectorSortDirection sortDirection = InspectorSortDirection.Ascending)
        {
            m_inspectorSort = inspectorSort;
            m_sortDirection = sortDirection;
        }
    }

    public enum InspectorSort
    {
        ByName = 0,
        ByValue = 1,
    }

    public enum InspectorSortDirection
    {
        Ascending = 0,
        Descending = 1,
    }

    [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Class, Inherited = true, AllowMultiple = false)]
    [global::System.Diagnostics.@ConditionalAttribute("UNITY_EDITOR")]
    public partial class IconAttribute : Attribute
    {
        public IconAttribute(string path) { this.path = path; }
        public string path { get; }
    }


    public partial interface ISerializationCallbackReceiver
    {
        void OnBeforeSerialize();
        void OnAfterDeserialize();
    }

    /// <summary>Image effect markers: Opaque runs an OnRenderImage before transparent objects.</summary>
    public sealed partial class ImageEffectOpaque : Attribute { }

    public sealed partial class ImageEffectTransformsToLDR : Attribute { }

    public sealed partial class ImageEffectAllowedInSceneView : Attribute { }

    public sealed partial class ImageEffectAfterScale : Attribute { }

    [AttributeUsage(AttributeTargets.Method)]
    public sealed partial class ImageEffectUsesCommandBuffer : Attribute { }
}

namespace UnityEngine.Serialization
{
    [AttributeUsage(AttributeTargets.Field, AllowMultiple = true, Inherited = false)]
    public partial class FormerlySerializedAsAttribute : Attribute
    {
        readonly string m_oldName;
        public FormerlySerializedAsAttribute(string oldName) { m_oldName = oldName; }
        public string oldName => m_oldName;
    }
}

namespace UnityEngine.Scripting.APIUpdating
{
    [AttributeUsage(AttributeTargets.Class | AttributeTargets.Struct | AttributeTargets.Enum | AttributeTargets.Interface | AttributeTargets.Delegate)]
    public partial class MovedFromAttribute : Attribute
    {
        public MovedFromAttribute(bool autoUpdateAPI, string sourceNamespace = null, string sourceAssembly = null, string sourceClassName = null) { }
        public MovedFromAttribute(string sourceNamespace) { }
    }
}

namespace UnityEngine.Bindings
{
    // Attributes Unity's own engine code carries; packages occasionally reference them.
    [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Class | global::System.AttributeTargets.Struct | global::System.AttributeTargets.Enum | global::System.AttributeTargets.Constructor | global::System.AttributeTargets.Method | global::System.AttributeTargets.Property | global::System.AttributeTargets.Field | global::System.AttributeTargets.Interface | global::System.AttributeTargets.Delegate, Inherited = false)]
    internal partial class VisibleToOtherModulesAttribute : Attribute
    {
        public VisibleToOtherModulesAttribute() { }
        public VisibleToOtherModulesAttribute(params string[] modules) { }
    }
}

namespace UnityEngine
{
    // Markers read by the Editor's serialization and assembly handling; at run time they only exist
    // (measured: tests/projects/runtimeapis attribute.*).
    [global::System.@AttributeUsageAttribute((global::System.AttributeTargets)4)]
    public sealed partial class PreferBinarySerialization : Attribute
    {
        public PreferBinarySerialization() { }
    }

    [global::System.@AttributeUsageAttribute((global::System.AttributeTargets)1)]
    public partial class AssemblyIsEditorAssembly : Attribute
    {
        public AssemblyIsEditorAssembly() { }
    }
}

namespace UnityEngine.Rendering
{
    [global::System.@AttributeUsageAttribute((global::System.AttributeTargets)256, AllowMultiple = false)]
    public partial class RecreatePipelineOnChangeAttribute : Attribute
    {
        public RecreatePipelineOnChangeAttribute() { }
    }

    /// <summary>An importer's failure, an exception with the message given (measured:
    /// tests/projects/runtimeapis exception.invalid_import).</summary>
    public partial class InvalidImportException : Exception
    {
        public InvalidImportException(string message) : base(message) { }
    }
}

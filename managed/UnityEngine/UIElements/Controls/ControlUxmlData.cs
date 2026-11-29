using System;
using System.Diagnostics;
using UnityEngine.Internal;
using UnityEngine.Serialization;

// UXML serialized data classes for built-in UI Toolkit controls (Button, Foldout, IMGUIContainer,
// TemplateContainer, TextInputBaseField<T>, BaseBoolField, Toggle, Label, TabView, TwoPaneSplitView).
// Documented in Unity 6000.0 Scripting API; matches the Unity 6000.0.71f1 Editor, tests/projects/uitkrest.

namespace UnityEngine.UIElements
{
    internal partial class ImageFieldValueDecoratorAttribute : PropertyAttribute { public ImageFieldValueDecoratorAttribute() { } }
    internal partial class LayerDecoratorAttribute : PropertyAttribute { public LayerDecoratorAttribute() { } }
    internal partial class TagFieldValueDecoratorAttribute : PropertyAttribute { public TagFieldValueDecoratorAttribute() { } }

    public partial class Button
    {
        [ExcludeFromDocs, Serializable]
        public new partial class UxmlSerializedData : TextElement.UxmlSerializedData
        {
#pragma warning disable 649
            [ImageFieldValueDecorator]
            [SerializeField, UxmlAttribute("icon-image"), UxmlAttributeBindingPath(nameof(iconImage))] Object iconImageReference;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags iconImageReference_UxmlAttributeFlags;
#pragma warning restore 649

            public UxmlSerializedData() { }

            [Conditional("UNITY_EDITOR")]
            public new static void Register()
            {
                UxmlDescriptionCache.RegisterType(typeof(UxmlSerializedData), new[]
                {
                    new UxmlAttributeNames(nameof(iconImageReference), "icon-image", null),
                });
            }

            public override object CreateInstance() => new Button();

            public override void Deserialize(object obj)
            {
                base.Deserialize(obj);
                if (ShouldWriteAttributeValue(iconImageReference_UxmlAttributeFlags))
                    ((Button)obj).iconImageReference = iconImageReference;
            }
        }
    }

    public partial class Foldout
    {
        internal static readonly BindingId textProperty = nameof(text);
        internal static readonly BindingId toggleOnLabelClickProperty = nameof(toggleOnLabelClick);
        internal static readonly BindingId valueProperty = nameof(value);

        [ExcludeFromDocs, Serializable]
        public new partial class UxmlSerializedData : BindableElement.UxmlSerializedData
        {
#pragma warning disable 649
            [SerializeField, MultilineTextField] string text;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags text_UxmlAttributeFlags;
            [SerializeField] bool toggleOnLabelClick;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags toggleOnLabelClick_UxmlAttributeFlags;
            [SerializeField] bool value;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags value_UxmlAttributeFlags;
#pragma warning restore 649

            public UxmlSerializedData() { }

            [Conditional("UNITY_EDITOR")]
            public new static void Register()
            {
                UxmlDescriptionCache.RegisterType(typeof(UxmlSerializedData), new[]
                {
                    new UxmlAttributeNames(nameof(text), "text", null),
                    new UxmlAttributeNames(nameof(toggleOnLabelClick), "toggle-on-label-click", null),
                    new UxmlAttributeNames(nameof(value), "value", null),
                });
            }

            public override object CreateInstance() => new Foldout();

            public override void Deserialize(object obj)
            {
                base.Deserialize(obj);
                var e = (Foldout)obj;
                if (ShouldWriteAttributeValue(text_UxmlAttributeFlags))
                    e.text = text;
                if (ShouldWriteAttributeValue(toggleOnLabelClick_UxmlAttributeFlags))
                    e.toggleOnLabelClick = toggleOnLabelClick;
                if (ShouldWriteAttributeValue(value_UxmlAttributeFlags))
                    e.SetValueWithoutNotify(value);
            }
        }
    }

    public partial class IMGUIContainer
    {
        [ExcludeFromDocs, Serializable]
        public new partial class UxmlSerializedData : VisualElement.UxmlSerializedData
        {
            public UxmlSerializedData() { }

            public override object CreateInstance() => new IMGUIContainer();
        }
    }

    public partial class TemplateContainer
    {
        internal static readonly BindingId templateIdProperty = nameof(templateId);
        internal static readonly BindingId templateSourceProperty = nameof(templateSource);

        [ExcludeFromDocs, Serializable]
        public new partial class UxmlSerializedData : BindableElement.UxmlSerializedData
        {
#pragma warning disable 649
            [SerializeField] VisualTreeAsset template;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags template_UxmlAttributeFlags;
            [SerializeField, FormerlySerializedAs("template"), UxmlAttribute("template"), UxmlAttributeBindingPath(nameof(templateId)), HideInInspector] string templateId;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags templateId_UxmlAttributeFlags;
#pragma warning restore 649

            public UxmlSerializedData() { }

            [Conditional("UNITY_EDITOR")]
            public new static void Register()
            {
                UxmlDescriptionCache.RegisterType(typeof(UxmlSerializedData), new[]
                {
                    new UxmlAttributeNames(nameof(template), "template", null),
                    new UxmlAttributeNames(nameof(templateId), "template", null, "template"),
                });
            }

            public override object CreateInstance() => new TemplateContainer();

            public override void Deserialize(object obj)
            {
                base.Deserialize(obj);
                var e = (TemplateContainer)obj;
                if (ShouldWriteAttributeValue(template_UxmlAttributeFlags))
                    e.templateSource = template;
                if (ShouldWriteAttributeValue(templateId_UxmlAttributeFlags))
                    e.SetTemplateId(templateId);
            }
        }
    }

    public abstract partial class TextInputBaseField<TValueType>
    {
        [ExcludeFromDocs, Serializable]
        public new abstract partial class UxmlSerializedData : BaseField<TValueType>.UxmlSerializedData
        {
#pragma warning disable 649
            [SerializeField] string placeholderText;
            [UxmlAttribute(obsoleteNames = new[] { "maxLength" }), Delayed]
            [SerializeField] int maxLength;
            [SerializeField] TouchScreenKeyboardType keyboardType;
            [SerializeField] private protected ScrollerVisibility verticalScrollerVisibility;
            [UxmlAttribute("password")]
            [SerializeField] bool isPasswordField;
            [UxmlAttribute("mask-character", obsoleteNames = new[] { "maskCharacter" })]
            [SerializeField] char maskChar;
            [SerializeField] bool hidePlaceholderOnFocus;
            [UxmlAttribute("readonly")]
            [SerializeField] bool isReadOnly;
            [SerializeField] bool isDelayed;
            [SerializeField] bool selectAllOnMouseUp;
            [SerializeField] bool selectAllOnFocus;
            [UxmlAttribute("select-word-by-double-click")]
            [SerializeField] bool doubleClickSelectsWord;
            [UxmlAttribute("select-line-by-triple-click")]
            [SerializeField] bool tripleClickSelectsLine;
            [SerializeField] bool emojiFallbackSupport;
            [SerializeField] bool hideMobileInput;
            [SerializeField] bool autoCorrection;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags maxLength_UxmlAttributeFlags;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags isPasswordField_UxmlAttributeFlags;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags maskChar_UxmlAttributeFlags;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags placeholderText_UxmlAttributeFlags;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags hidePlaceholderOnFocus_UxmlAttributeFlags;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags isReadOnly_UxmlAttributeFlags;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags isDelayed_UxmlAttributeFlags;
            [SerializeField, UxmlIgnore, HideInInspector] private protected UxmlAttributeFlags verticalScrollerVisibility_UxmlAttributeFlags;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags selectAllOnMouseUp_UxmlAttributeFlags;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags selectAllOnFocus_UxmlAttributeFlags;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags doubleClickSelectsWord_UxmlAttributeFlags;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags tripleClickSelectsLine_UxmlAttributeFlags;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags emojiFallbackSupport_UxmlAttributeFlags;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags hideMobileInput_UxmlAttributeFlags;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags keyboardType_UxmlAttributeFlags;
            [SerializeField, UxmlIgnore, HideInInspector] UxmlAttributeFlags autoCorrection_UxmlAttributeFlags;
#pragma warning restore 649

            protected UxmlSerializedData() { }

            public new static void Register()
            {
                BaseField<TValueType>.UxmlSerializedData.Register();
                UxmlDescriptionCache.RegisterType(typeof(UxmlSerializedData), new[]
                {
                    new UxmlAttributeNames(nameof(maxLength), "max-length", null, "maxLength"),
                    new UxmlAttributeNames(nameof(isPasswordField), "password", null),
                    new UxmlAttributeNames(nameof(maskChar), "mask-character", null, "maskCharacter"),
                    new UxmlAttributeNames(nameof(placeholderText), "placeholder-text", null),
                    new UxmlAttributeNames(nameof(hidePlaceholderOnFocus), "hide-placeholder-on-focus", null),
                    new UxmlAttributeNames(nameof(isReadOnly), "readonly", null),
                    new UxmlAttributeNames(nameof(isDelayed), "is-delayed", null),
                    new UxmlAttributeNames(nameof(verticalScrollerVisibility), "vertical-scroller-visibility", null),
                    new UxmlAttributeNames(nameof(selectAllOnMouseUp), "select-all-on-mouse-up", null),
                    new UxmlAttributeNames(nameof(selectAllOnFocus), "select-all-on-focus", null),
                    new UxmlAttributeNames(nameof(doubleClickSelectsWord), "select-word-by-double-click", null),
                    new UxmlAttributeNames(nameof(tripleClickSelectsLine), "select-line-by-triple-click", null),
                    new UxmlAttributeNames(nameof(emojiFallbackSupport), "emoji-fallback-support", null),
                    new UxmlAttributeNames(nameof(hideMobileInput), "hide-mobile-input", null),
                    new UxmlAttributeNames(nameof(keyboardType), "keyboard-type", null),
                    new UxmlAttributeNames(nameof(autoCorrection), "auto-correction", null),
                });
            }

            public override object CreateInstance() => throw new MissingMethodException();

            public override void Deserialize(object obj)
            {
                base.Deserialize(obj);
                var e = (TextInputBaseField<TValueType>)obj;
                if (ShouldWriteAttributeValue(maxLength_UxmlAttributeFlags))
                    e.maxLength = maxLength;
                if (ShouldWriteAttributeValue(isPasswordField_UxmlAttributeFlags))
                    e.isPasswordField = isPasswordField;
                if (ShouldWriteAttributeValue(maskChar_UxmlAttributeFlags))
                    e.maskChar = maskChar;
                if (ShouldWriteAttributeValue(placeholderText_UxmlAttributeFlags))
                    e.placeholderText = placeholderText;
                if (ShouldWriteAttributeValue(hidePlaceholderOnFocus_UxmlAttributeFlags))
                    e.hidePlaceholderOnFocus = hidePlaceholderOnFocus;
                if (ShouldWriteAttributeValue(isReadOnly_UxmlAttributeFlags))
                    e.isReadOnly = isReadOnly;
                if (ShouldWriteAttributeValue(isDelayed_UxmlAttributeFlags))
                    e.isDelayed = isDelayed;
                if (ShouldWriteAttributeValue(verticalScrollerVisibility_UxmlAttributeFlags))
                    e.verticalScrollerVisibility = verticalScrollerVisibility;
                if (ShouldWriteAttributeValue(selectAllOnMouseUp_UxmlAttributeFlags))
                    e.textSelection.selectAllOnMouseUp = selectAllOnMouseUp;
                if (ShouldWriteAttributeValue(selectAllOnFocus_UxmlAttributeFlags))
                    e.textSelection.selectAllOnFocus = selectAllOnFocus;
                if (ShouldWriteAttributeValue(doubleClickSelectsWord_UxmlAttributeFlags))
                    e.doubleClickSelectsWord = doubleClickSelectsWord;
                if (ShouldWriteAttributeValue(tripleClickSelectsLine_UxmlAttributeFlags))
                    e.tripleClickSelectsLine = tripleClickSelectsLine;
                if (ShouldWriteAttributeValue(emojiFallbackSupport_UxmlAttributeFlags))
                    e.emojiFallbackSupport = emojiFallbackSupport;
                if (ShouldWriteAttributeValue(hideMobileInput_UxmlAttributeFlags))
                    e.hideMobileInput = hideMobileInput;
                if (ShouldWriteAttributeValue(keyboardType_UxmlAttributeFlags))
                    e.keyboardType = keyboardType;
                if (ShouldWriteAttributeValue(autoCorrection_UxmlAttributeFlags))
                    e.autoCorrection = autoCorrection;
            }
        }
    }

    public abstract partial class BaseBoolField
    {
        [Serializable]
        public new abstract partial class UxmlSerializedData : BaseField<bool>.UxmlSerializedData
        {
            protected UxmlSerializedData() { }
        }
    }

    public partial class Toggle
    {
        [Serializable]
        public new partial class UxmlSerializedData : BaseBoolField.UxmlSerializedData
        {
            public override object CreateInstance() => new Toggle();
            public UxmlSerializedData() { }
        }
    }

    public partial class Label
    {
        [Serializable]
        public new partial class UxmlSerializedData : TextElement.UxmlSerializedData
        {
            public override object CreateInstance() => new Label();
            public UxmlSerializedData() { }
        }
    }

    public partial class TabView
    {
        [Serializable]
        public new partial class UxmlSerializedData : VisualElement.UxmlSerializedData
        {
            public override object CreateInstance() => new TabView();
            public UxmlSerializedData() { }
        }
    }

    public partial class TwoPaneSplitView
    {
        [Serializable]
        public new partial class UxmlSerializedData : VisualElement.UxmlSerializedData
        {
            public override object CreateInstance() => new TwoPaneSplitView();
            public UxmlSerializedData() { }
        }
    }
}

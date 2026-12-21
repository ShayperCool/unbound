using System;
using System.Collections.Generic;
using System.Reflection;
using Unity.Properties;
using UnityEngine;
using UnityEngine.TextCore.Text;
using UnityEngine.UIElements;

// Property bags of element styles, so bindings and property paths reach them: `style.<name>` (the
// inline style, read and written as Style* values) and `resolvedStyle.<name>` (read-only resolved
// values), each property found under its C# name and its USS name (`style.background-color`);
// `value` and `keyword` of every Style* value; the members of the values themselves, as Unity's
// property bags of those types list them (`style.translate.value.x`, `style.rotate.value.angle.value`,
// `style.textShadow.value.color`, ...: Length, Angle, TimeValue, Translate, Rotate, Scale,
// TransformOrigin, Background, BackgroundPosition, BackgroundRepeat, BackgroundSize, Cursor,
// TextShadow, FontDefinition, EasingFunction and the read-only StylePropertyName); and the items of
// the transition lists by index (`style.transitionDuration.value[0].value`). The global
// converters of Unity's style properties are registered with the bags: a style value from its plain
// value or a StyleKeyword and back, a StyleLength from a float or int, a StyleFloat from an int, a
// StyleColor from a Color32, a StyleBackground from a Texture2D, Sprite, RenderTexture or
// VectorImage, a StyleFontDefinition from a Font or FontAsset, and the reverse of each. Documented
// (Unity 6000.0 Manual "Runtime data binding": "Bind to style properties", data-source-path to
// `style.<property>`); matches the Unity 6000.0.71f1 Editor, tests/projects/uitkbindings.
namespace Unbound.UIElements
{
    internal static class StylePropertyBags
    {
        /// <summary>Registers the style bags and the style converters (once, with the built-in
        /// property bags).</summary>
        internal static void Register()
        {
            var styleTypes = new HashSet<Type>();
            PropertyBag.Register(new InlineStylePropertyBag(styleTypes));
            PropertyBag.Register(new ResolvedStylePropertyBag());
            foreach (var styleType in styleTypes)
                RegisterStyleTypeByRuntimeType(styleType);
            RegisterValueTypes();
        }

        /// <summary>Registers a style value property bag and its global converters using static
        /// generic instantiations so NativeAOT trimming never requires runtime MakeGenericMethod
        /// codegen over value types.</summary>
        internal static void RegisterStyleTypeByRuntimeType(Type styleType)
        {
            if (styleType == typeof(StyleEnum<Align>)) RegisterStyleType<StyleEnum<Align>, Align>();
            else if (styleType == typeof(StyleColor)) RegisterStyleType<StyleColor, Color>();
            else if (styleType == typeof(StyleBackground)) RegisterStyleType<StyleBackground, Background>();
            else if (styleType == typeof(StyleBackgroundPosition)) RegisterStyleType<StyleBackgroundPosition, BackgroundPosition>();
            else if (styleType == typeof(StyleBackgroundRepeat)) RegisterStyleType<StyleBackgroundRepeat, BackgroundRepeat>();
            else if (styleType == typeof(StyleBackgroundSize)) RegisterStyleType<StyleBackgroundSize, BackgroundSize>();
            else if (styleType == typeof(StyleLength)) RegisterStyleType<StyleLength, Length>();
            else if (styleType == typeof(StyleFloat)) RegisterStyleType<StyleFloat, float>();
            else if (styleType == typeof(StyleCursor)) RegisterStyleType<StyleCursor, UnityEngine.UIElements.Cursor>();
            else if (styleType == typeof(StyleEnum<DisplayStyle>)) RegisterStyleType<StyleEnum<DisplayStyle>, DisplayStyle>();
            else if (styleType == typeof(StyleEnum<FlexDirection>)) RegisterStyleType<StyleEnum<FlexDirection>, FlexDirection>();
            else if (styleType == typeof(StyleEnum<Wrap>)) RegisterStyleType<StyleEnum<Wrap>, Wrap>();
            else if (styleType == typeof(StyleEnum<Justify>)) RegisterStyleType<StyleEnum<Justify>, Justify>();
            else if (styleType == typeof(StyleEnum<Overflow>)) RegisterStyleType<StyleEnum<Overflow>, Overflow>();
            else if (styleType == typeof(StyleEnum<Position>)) RegisterStyleType<StyleEnum<Position>, Position>();
            else if (styleType == typeof(StyleRotate)) RegisterStyleType<StyleRotate, Rotate>();
            else if (styleType == typeof(StyleScale)) RegisterStyleType<StyleScale, Scale>();
            else if (styleType == typeof(StyleEnum<TextOverflow>)) RegisterStyleType<StyleEnum<TextOverflow>, TextOverflow>();
            else if (styleType == typeof(StyleTextShadow)) RegisterStyleType<StyleTextShadow, TextShadow>();
            else if (styleType == typeof(StyleTransformOrigin)) RegisterStyleType<StyleTransformOrigin, TransformOrigin>();
            else if (styleType == typeof(StyleList<TimeValue>)) RegisterStyleType<StyleList<TimeValue>, List<TimeValue>>();
            else if (styleType == typeof(StyleList<StylePropertyName>)) RegisterStyleType<StyleList<StylePropertyName>, List<StylePropertyName>>();
            else if (styleType == typeof(StyleList<EasingFunction>)) RegisterStyleType<StyleList<EasingFunction>, List<EasingFunction>>();
            else if (styleType == typeof(StyleTranslate)) RegisterStyleType<StyleTranslate, Translate>();
            else if (styleType == typeof(StyleEnum<EditorTextRenderingMode>)) RegisterStyleType<StyleEnum<EditorTextRenderingMode>, EditorTextRenderingMode>();
            else if (styleType == typeof(StyleFont)) RegisterStyleType<StyleFont, Font>();
            else if (styleType == typeof(StyleFontDefinition)) RegisterStyleType<StyleFontDefinition, FontDefinition>();
            else if (styleType == typeof(StyleEnum<FontStyle>)) RegisterStyleType<StyleEnum<FontStyle>, FontStyle>();
            else if (styleType == typeof(StyleEnum<OverflowClipBox>)) RegisterStyleType<StyleEnum<OverflowClipBox>, OverflowClipBox>();
            else if (styleType == typeof(StyleInt)) RegisterStyleType<StyleInt, int>();
            else if (styleType == typeof(StyleEnum<SliceType>)) RegisterStyleType<StyleEnum<SliceType>, SliceType>();
            else if (styleType == typeof(StyleEnum<TextAnchor>)) RegisterStyleType<StyleEnum<TextAnchor>, TextAnchor>();
            else if (styleType == typeof(StyleEnum<TextGeneratorType>)) RegisterStyleType<StyleEnum<TextGeneratorType>, TextGeneratorType>();
            else if (styleType == typeof(StyleEnum<TextOverflowPosition>)) RegisterStyleType<StyleEnum<TextOverflowPosition>, TextOverflowPosition>();
            else if (styleType == typeof(StyleEnum<Visibility>)) RegisterStyleType<StyleEnum<Visibility>, Visibility>();
            else if (styleType == typeof(StyleEnum<WhiteSpace>)) RegisterStyleType<StyleEnum<WhiteSpace>, WhiteSpace>();
            else if (styleType == typeof(StyleEnum<ScaleMode>)) RegisterStyleType<StyleEnum<ScaleMode>, ScaleMode>();
            else throw new NotSupportedException($"StylePropertyBags: unsupported IStyle property type '{styleType.FullName}' (add a static AOT registration entry)");
        }

        /// <summary>The bags of the values style properties hold, each member under the name
        /// Unity's bag of that type gives it, and the lists of transition values.</summary>
        static void RegisterValueTypes()
        {
            PropertyBag.Register(new StyleMemberBag<Length>()
                .Add("value", (ref Length c) => c.value, (ref Length c, float v) => c.value = v)
                .Add("unit", (ref Length c) => c.unit, (ref Length c, LengthUnit v) => c.unit = v));
            PropertyBag.Register(new StyleMemberBag<Angle>()
                .Add("value", (ref Angle c) => c.value, (ref Angle c, float v) => c.value = v)
                .Add("unit", (ref Angle c) => c.unit, (ref Angle c, AngleUnit v) => c.unit = v));
            PropertyBag.Register(new StyleMemberBag<TimeValue>()
                .Add("value", (ref TimeValue c) => c.value, (ref TimeValue c, float v) => c.value = v)
                .Add("unit", (ref TimeValue c) => c.unit, (ref TimeValue c, TimeUnit v) => c.unit = v));
            PropertyBag.Register(new StyleMemberBag<Translate>()
                .Add("x", (ref Translate c) => c.x, (ref Translate c, Length v) => c.x = v)
                .Add("y", (ref Translate c) => c.y, (ref Translate c, Length v) => c.y = v)
                .Add("z", (ref Translate c) => c.z, (ref Translate c, float v) => c.z = v));
            PropertyBag.Register(new StyleMemberBag<Rotate>()
                .Add("angle", (ref Rotate c) => c.angle, (ref Rotate c, Angle v) => c.angle = v)
                .Add("axis", (ref Rotate c) => c.axis, (ref Rotate c, Vector3 v) => c.axis = v));
            PropertyBag.Register(new StyleMemberBag<Scale>()
                .Add("value", (ref Scale c) => c.value, (ref Scale c, Vector3 v) => c.value = v));
            PropertyBag.Register(new StyleMemberBag<TransformOrigin>()
                .Add("x", (ref TransformOrigin c) => c.x, (ref TransformOrigin c, Length v) => c.x = v)
                .Add("y", (ref TransformOrigin c) => c.y, (ref TransformOrigin c, Length v) => c.y = v)
                .Add("z", (ref TransformOrigin c) => c.z, (ref TransformOrigin c, float v) => c.z = v));
            PropertyBag.Register(new StyleMemberBag<Background>()
                .Add("texture", (ref Background c) => c.texture, (ref Background c, Texture2D v) => c.texture = v)
                .Add("sprite", (ref Background c) => c.sprite, (ref Background c, Sprite v) => c.sprite = v)
                .Add("renderTexture", (ref Background c) => c.renderTexture, (ref Background c, RenderTexture v) => c.renderTexture = v)
                .Add("vectorImage", (ref Background c) => c.vectorImage, (ref Background c, VectorImage v) => c.vectorImage = v));
            PropertyBag.Register(new StyleMemberBag<BackgroundPosition>()
                .Add("keyword", (ref BackgroundPosition c) => c.keyword, (ref BackgroundPosition c, BackgroundPositionKeyword v) => c.keyword = v)
                .Add("offset", (ref BackgroundPosition c) => c.offset, (ref BackgroundPosition c, Length v) => c.offset = v));
            PropertyBag.Register(new StyleMemberBag<BackgroundRepeat>()
                .Add("x", (ref BackgroundRepeat c) => c.x, (ref BackgroundRepeat c, Repeat v) => c.x = v)
                .Add("y", (ref BackgroundRepeat c) => c.y, (ref BackgroundRepeat c, Repeat v) => c.y = v));
            PropertyBag.Register(new StyleMemberBag<BackgroundSize>()
                .Add("sizeType", (ref BackgroundSize c) => c.sizeType, (ref BackgroundSize c, BackgroundSizeType v) => c.sizeType = v)
                .Add("x", (ref BackgroundSize c) => c.x, (ref BackgroundSize c, Length v) => c.x = v)
                .Add("y", (ref BackgroundSize c) => c.y, (ref BackgroundSize c, Length v) => c.y = v));
            PropertyBag.Register(new StyleMemberBag<UnityEngine.UIElements.Cursor>()
                .Add("texture", (ref UnityEngine.UIElements.Cursor c) => c.texture, (ref UnityEngine.UIElements.Cursor c, Texture2D v) => c.texture = v)
                .Add("hotspot", (ref UnityEngine.UIElements.Cursor c) => c.hotspot, (ref UnityEngine.UIElements.Cursor c, Vector2 v) => c.hotspot = v)
                .Add("defaultCursorId", (ref UnityEngine.UIElements.Cursor c) => c.defaultCursorId, (ref UnityEngine.UIElements.Cursor c, int v) => c.defaultCursorId = v));
            PropertyBag.Register(new StyleMemberBag<TextShadow>()
                .Add("offset", (ref TextShadow c) => c.offset, (ref TextShadow c, Vector2 v) => c.offset = v)
                .Add("blurRadius", (ref TextShadow c) => c.blurRadius, (ref TextShadow c, float v) => c.blurRadius = v)
                .Add("color", (ref TextShadow c) => c.color, (ref TextShadow c, Color v) => c.color = v));
            PropertyBag.Register(new StyleMemberBag<FontDefinition>()
                .Add("font", (ref FontDefinition c) => c.font, (ref FontDefinition c, Font v) => c.font = v)
                .Add("fontAsset", (ref FontDefinition c) => c.fontAsset, (ref FontDefinition c, FontAsset v) => c.fontAsset = v));
            PropertyBag.Register(new StyleMemberBag<EasingFunction>()
                .Add("mode", (ref EasingFunction c) => c.mode, (ref EasingFunction c, EasingMode v) => c.mode = v));
            PropertyBag.Register(new StyleMemberBag<StylePropertyName>()
                .Add("id", (ref StylePropertyName c) => c.id, null)
                .Add("name", (ref StylePropertyName c) => c.name, null));
            PropertyBag.RegisterList<StyleList<EasingFunction>, EasingFunction>();
            PropertyBag.RegisterList<StyleList<StylePropertyName>, StylePropertyName>();
            PropertyBag.RegisterList<StyleList<TimeValue>, TimeValue>();
        }

        /// <summary>The T of a Style* type's IStyleValue&lt;T&gt;.</summary>
        internal static Type StyleValueType(Type styleType)
        {
            foreach (var i in styleType.GetInterfaces())
                if (i.IsGenericType && i.GetGenericTypeDefinition() == typeof(IStyleValue<>)) return i.GetGenericArguments()[0];
            throw new InvalidOperationException(styleType + " is not a style value");
        }

        static void RegisterStyleType<TStyle, TValue>() where TStyle : struct, IStyleValue<TValue>
        {
            PropertyBag.Register(new StyleValuePropertyBag<TStyle, TValue>());
            ConverterGroups.RegisterGlobal((ref TStyle sv) => sv.value);
            ConverterGroups.RegisterGlobal((ref TValue v) => new TStyle { value = v });
            ConverterGroups.RegisterGlobal((ref TStyle sv) => sv.keyword);
            ConverterGroups.RegisterGlobal((ref StyleKeyword kw) => new TStyle { keyword = kw });
            if (typeof(TStyle) == typeof(StyleColor))
            {
                ConverterGroups.RegisterGlobal((ref Color32 v) => new StyleColor(v));
                ConverterGroups.RegisterGlobal((ref StyleColor sv) => (Color32)sv.value);
            }
            else if (typeof(TStyle) == typeof(StyleBackground))
            {
                ConverterGroups.RegisterGlobal((ref Texture2D v) => new StyleBackground(v));
                ConverterGroups.RegisterGlobal((ref Sprite v) => new StyleBackground(v));
                ConverterGroups.RegisterGlobal((ref VectorImage v) => new StyleBackground(v));
                ConverterGroups.RegisterGlobal((ref RenderTexture v) => new StyleBackground(Background.FromRenderTexture(v)));
                ConverterGroups.RegisterGlobal((ref StyleBackground sv) => sv.value.texture);
                ConverterGroups.RegisterGlobal((ref StyleBackground sv) => sv.value.sprite);
                ConverterGroups.RegisterGlobal((ref StyleBackground sv) => sv.value.renderTexture);
                ConverterGroups.RegisterGlobal((ref StyleBackground sv) => sv.value.vectorImage);
            }
            else if (typeof(TStyle) == typeof(StyleLength))
            {
                ConverterGroups.RegisterGlobal((ref float v) => new StyleLength(v));
                ConverterGroups.RegisterGlobal((ref int v) => new StyleLength(v));
                ConverterGroups.RegisterGlobal((ref StyleLength sv) => sv.value.value);
                ConverterGroups.RegisterGlobal((ref StyleLength sv) => (int)sv.value.value);
            }
            else if (typeof(TStyle) == typeof(StyleFloat))
            {
                ConverterGroups.RegisterGlobal((ref int v) => new StyleFloat(v));
                ConverterGroups.RegisterGlobal((ref StyleFloat sv) => (int)sv.value);
            }
            else if (typeof(TStyle) == typeof(StyleFontDefinition))
            {
                ConverterGroups.RegisterGlobal((ref Font v) => new StyleFontDefinition(v));
                ConverterGroups.RegisterGlobal((ref FontAsset v) => new StyleFontDefinition(v));
                ConverterGroups.RegisterGlobal((ref StyleFontDefinition sv) => sv.value.font);
                ConverterGroups.RegisterGlobal((ref StyleFontDefinition sv) => sv.value.fontAsset);
            }
        }

        static Dictionary<string, string> s_UssNames;

        /// <summary>The USS name of a style property, by its C# name.</summary>
        internal static string UssName(string propertyName)
        {
            if (s_UssNames == null)
            {
                var names = new Dictionary<string, string>(StringComparer.Ordinal);
                foreach (var entry in StyleProperties.NameToId)
                {
                    var id = entry.Value.ToString();
                    names[char.ToLowerInvariant(id[0]) + id.Substring(1)] = entry.Key;
                }
                s_UssNames = names;
            }
            return s_UssNames.TryGetValue(propertyName, out var uss) ? uss : propertyName;
        }

        /// <summary>The non-obsolete properties of a style interface, as Unity's style bags list them.</summary>
        internal static IEnumerable<PropertyInfo> Properties(Type styleInterface)
        {
            foreach (var p in styleInterface.GetProperties())
                if (!p.IsDefined(typeof(ObsoleteAttribute), false)) yield return p;
        }
    }

    /// <summary>A bag whose properties are also found under their USS names.</summary>
    internal abstract class StyleAccessPropertyBag<TContainer> : PropertyBag<TContainer>, INamedProperties<TContainer>
    {
        readonly List<IProperty<TContainer>> m_List = new List<IProperty<TContainer>>();
        readonly Dictionary<string, IProperty<TContainer>> m_ByName = new Dictionary<string, IProperty<TContainer>>(StringComparer.Ordinal);

        protected void Add(IProperty<TContainer> property)
        {
            m_List.Add(property);
            m_ByName.Add(property.Name, property);
            var uss = StylePropertyBags.UssName(property.Name);
            if (uss != property.Name) m_ByName.Add(uss, property);
        }

        public override PropertyCollection<TContainer> GetProperties() => new PropertyCollection<TContainer>(m_List);

        public override PropertyCollection<TContainer> GetProperties(ref TContainer container) => new PropertyCollection<TContainer>(m_List);

        public bool TryGetProperty(ref TContainer container, string name, out IProperty<TContainer> property) =>
            m_ByName.TryGetValue(name, out property);
    }

    /// <summary>`style`: the inline style values, read and written through IStyle.</summary>
    internal sealed class InlineStylePropertyBag : StyleAccessPropertyBag<InlineStyle>
    {
        internal InlineStylePropertyBag(HashSet<Type> styleTypes)
        {
            foreach (var p in StylePropertyBags.Properties(typeof(IStyle)))
            {
                styleTypes.Add(p.PropertyType);
                Add(CreateProperty(p));
            }
        }

        static IProperty<InlineStyle> CreateProperty(PropertyInfo p)
        {
            var t = p.PropertyType;
            if (t == typeof(StyleEnum<Align>)) return new InlineStyleProperty<StyleEnum<Align>>(p);
            if (t == typeof(StyleColor)) return new InlineStyleProperty<StyleColor>(p);
            if (t == typeof(StyleBackground)) return new InlineStyleProperty<StyleBackground>(p);
            if (t == typeof(StyleBackgroundPosition)) return new InlineStyleProperty<StyleBackgroundPosition>(p);
            if (t == typeof(StyleBackgroundRepeat)) return new InlineStyleProperty<StyleBackgroundRepeat>(p);
            if (t == typeof(StyleBackgroundSize)) return new InlineStyleProperty<StyleBackgroundSize>(p);
            if (t == typeof(StyleLength)) return new InlineStyleProperty<StyleLength>(p);
            if (t == typeof(StyleFloat)) return new InlineStyleProperty<StyleFloat>(p);
            if (t == typeof(StyleCursor)) return new InlineStyleProperty<StyleCursor>(p);
            if (t == typeof(StyleEnum<DisplayStyle>)) return new InlineStyleProperty<StyleEnum<DisplayStyle>>(p);
            if (t == typeof(StyleEnum<FlexDirection>)) return new InlineStyleProperty<StyleEnum<FlexDirection>>(p);
            if (t == typeof(StyleEnum<Wrap>)) return new InlineStyleProperty<StyleEnum<Wrap>>(p);
            if (t == typeof(StyleEnum<Justify>)) return new InlineStyleProperty<StyleEnum<Justify>>(p);
            if (t == typeof(StyleEnum<Overflow>)) return new InlineStyleProperty<StyleEnum<Overflow>>(p);
            if (t == typeof(StyleEnum<Position>)) return new InlineStyleProperty<StyleEnum<Position>>(p);
            if (t == typeof(StyleRotate)) return new InlineStyleProperty<StyleRotate>(p);
            if (t == typeof(StyleScale)) return new InlineStyleProperty<StyleScale>(p);
            if (t == typeof(StyleEnum<TextOverflow>)) return new InlineStyleProperty<StyleEnum<TextOverflow>>(p);
            if (t == typeof(StyleTextShadow)) return new InlineStyleProperty<StyleTextShadow>(p);
            if (t == typeof(StyleTransformOrigin)) return new InlineStyleProperty<StyleTransformOrigin>(p);
            if (t == typeof(StyleList<TimeValue>)) return new InlineStyleProperty<StyleList<TimeValue>>(p);
            if (t == typeof(StyleList<StylePropertyName>)) return new InlineStyleProperty<StyleList<StylePropertyName>>(p);
            if (t == typeof(StyleList<EasingFunction>)) return new InlineStyleProperty<StyleList<EasingFunction>>(p);
            if (t == typeof(StyleTranslate)) return new InlineStyleProperty<StyleTranslate>(p);
            if (t == typeof(StyleEnum<EditorTextRenderingMode>)) return new InlineStyleProperty<StyleEnum<EditorTextRenderingMode>>(p);
            if (t == typeof(StyleFont)) return new InlineStyleProperty<StyleFont>(p);
            if (t == typeof(StyleFontDefinition)) return new InlineStyleProperty<StyleFontDefinition>(p);
            if (t == typeof(StyleEnum<FontStyle>)) return new InlineStyleProperty<StyleEnum<FontStyle>>(p);
            if (t == typeof(StyleEnum<OverflowClipBox>)) return new InlineStyleProperty<StyleEnum<OverflowClipBox>>(p);
            if (t == typeof(StyleInt)) return new InlineStyleProperty<StyleInt>(p);
            if (t == typeof(StyleEnum<SliceType>)) return new InlineStyleProperty<StyleEnum<SliceType>>(p);
            if (t == typeof(StyleEnum<TextAnchor>)) return new InlineStyleProperty<StyleEnum<TextAnchor>>(p);
            if (t == typeof(StyleEnum<TextGeneratorType>)) return new InlineStyleProperty<StyleEnum<TextGeneratorType>>(p);
            if (t == typeof(StyleEnum<TextOverflowPosition>)) return new InlineStyleProperty<StyleEnum<TextOverflowPosition>>(p);
            if (t == typeof(StyleEnum<Visibility>)) return new InlineStyleProperty<StyleEnum<Visibility>>(p);
            if (t == typeof(StyleEnum<WhiteSpace>)) return new InlineStyleProperty<StyleEnum<WhiteSpace>>(p);
            if (t == typeof(StyleEnum<ScaleMode>)) return new InlineStyleProperty<StyleEnum<ScaleMode>>(p);
            throw new NotSupportedException($"InlineStylePropertyBag: unsupported IStyle property type '{t.FullName}' for '{p.Name}'");
        }

        sealed class InlineStyleProperty<TStyle> : Property<InlineStyle, TStyle>
        {
            readonly string m_Name;
            readonly Func<IStyle, TStyle> m_Get;
            readonly Action<IStyle, TStyle> m_Set;

            public InlineStyleProperty(PropertyInfo property)
            {
                m_Name = property.Name;
                m_Get = (Func<IStyle, TStyle>)Delegate.CreateDelegate(typeof(Func<IStyle, TStyle>), property.GetGetMethod());
                m_Set = (Action<IStyle, TStyle>)Delegate.CreateDelegate(typeof(Action<IStyle, TStyle>), property.GetSetMethod());
            }

            public override string Name => m_Name;
            public override bool IsReadOnly => false;
            public override TStyle GetValue(ref InlineStyle container) => m_Get(container);
            public override void SetValue(ref InlineStyle container, TStyle value) => m_Set(container, value);
        }
    }

    /// <summary>`resolvedStyle`: the resolved values, read-only.</summary>
    internal sealed class ResolvedStylePropertyBag : StyleAccessPropertyBag<ResolvedStyle>
    {
        internal ResolvedStylePropertyBag()
        {
            foreach (var p in StylePropertyBags.Properties(typeof(IResolvedStyle)))
                Add(CreateProperty(p));
        }

        static IProperty<ResolvedStyle> CreateProperty(PropertyInfo p)
        {
            var t = p.PropertyType;
            if (t == typeof(Align)) return new ResolvedStyleProperty<Align>(p);
            if (t == typeof(Color)) return new ResolvedStyleProperty<Color>(p);
            if (t == typeof(Background)) return new ResolvedStyleProperty<Background>(p);
            if (t == typeof(BackgroundPosition)) return new ResolvedStyleProperty<BackgroundPosition>(p);
            if (t == typeof(BackgroundRepeat)) return new ResolvedStyleProperty<BackgroundRepeat>(p);
            if (t == typeof(BackgroundSize)) return new ResolvedStyleProperty<BackgroundSize>(p);
            if (t == typeof(float)) return new ResolvedStyleProperty<float>(p);
            if (t == typeof(DisplayStyle)) return new ResolvedStyleProperty<DisplayStyle>(p);
            if (t == typeof(StyleFloat)) return new ResolvedStyleProperty<StyleFloat>(p);
            if (t == typeof(FlexDirection)) return new ResolvedStyleProperty<FlexDirection>(p);
            if (t == typeof(Wrap)) return new ResolvedStyleProperty<Wrap>(p);
            if (t == typeof(Justify)) return new ResolvedStyleProperty<Justify>(p);
            if (t == typeof(Position)) return new ResolvedStyleProperty<Position>(p);
            if (t == typeof(Rotate)) return new ResolvedStyleProperty<Rotate>(p);
            if (t == typeof(Scale)) return new ResolvedStyleProperty<Scale>(p);
            if (t == typeof(TextOverflow)) return new ResolvedStyleProperty<TextOverflow>(p);
            if (t == typeof(Vector3)) return new ResolvedStyleProperty<Vector3>(p);
            if (t == typeof(IEnumerable<TimeValue>)) return new ResolvedStyleProperty<IEnumerable<TimeValue>>(p);
            if (t == typeof(IEnumerable<StylePropertyName>)) return new ResolvedStyleProperty<IEnumerable<StylePropertyName>>(p);
            if (t == typeof(IEnumerable<EasingFunction>)) return new ResolvedStyleProperty<IEnumerable<EasingFunction>>(p);
            if (t == typeof(EditorTextRenderingMode)) return new ResolvedStyleProperty<EditorTextRenderingMode>(p);
            if (t == typeof(Font)) return new ResolvedStyleProperty<Font>(p);
            if (t == typeof(FontDefinition)) return new ResolvedStyleProperty<FontDefinition>(p);
            if (t == typeof(FontStyle)) return new ResolvedStyleProperty<FontStyle>(p);
            if (t == typeof(int)) return new ResolvedStyleProperty<int>(p);
            if (t == typeof(SliceType)) return new ResolvedStyleProperty<SliceType>(p);
            if (t == typeof(TextAnchor)) return new ResolvedStyleProperty<TextAnchor>(p);
            if (t == typeof(TextGeneratorType)) return new ResolvedStyleProperty<TextGeneratorType>(p);
            if (t == typeof(TextOverflowPosition)) return new ResolvedStyleProperty<TextOverflowPosition>(p);
            if (t == typeof(Visibility)) return new ResolvedStyleProperty<Visibility>(p);
            if (t == typeof(WhiteSpace)) return new ResolvedStyleProperty<WhiteSpace>(p);
            if (t == typeof(StyleEnum<ScaleMode>)) return new ResolvedStyleProperty<StyleEnum<ScaleMode>>(p);
            throw new NotSupportedException($"ResolvedStylePropertyBag: unsupported IResolvedStyle property type '{t.FullName}' for '{p.Name}'");
        }

        sealed class ResolvedStyleProperty<TValue> : Property<ResolvedStyle, TValue>
        {
            readonly string m_Name;
            readonly Func<IResolvedStyle, TValue> m_Get;

            public ResolvedStyleProperty(PropertyInfo property)
            {
                m_Name = property.Name;
                m_Get = (Func<IResolvedStyle, TValue>)Delegate.CreateDelegate(typeof(Func<IResolvedStyle, TValue>), property.GetGetMethod());
            }

            public override string Name => m_Name;
            public override bool IsReadOnly => true;
            public override TValue GetValue(ref ResolvedStyle container) => m_Get(container);
            public override void SetValue(ref ResolvedStyle container, TValue value) => throw new InvalidOperationException();
        }
    }

    /// <summary>A Style* value: its `value` and `keyword`.</summary>
    internal sealed class StyleValuePropertyBag<TStyle, TValue> : ContainerPropertyBag<TStyle> where TStyle : IStyleValue<TValue>
    {
        public StyleValuePropertyBag()
        {
            AddProperty(new ValueProperty());
            AddProperty(new KeywordProperty());
        }

        sealed class ValueProperty : Property<TStyle, TValue>
        {
            public override string Name => "value";
            public override bool IsReadOnly => false;
            public override TValue GetValue(ref TStyle container) => container.value;
            public override void SetValue(ref TStyle container, TValue value) => container.value = value;
        }

        sealed class KeywordProperty : Property<TStyle, StyleKeyword>
        {
            public override string Name => "keyword";
            public override bool IsReadOnly => false;
            public override StyleKeyword GetValue(ref TStyle container) => container.keyword;
            public override void SetValue(ref TStyle container, StyleKeyword value) => container.keyword = value;
        }
    }

    internal delegate TValue StyleMemberGetter<TContainer, TValue>(ref TContainer container);

    internal delegate void StyleMemberSetter<TContainer, TValue>(ref TContainer container, TValue value);

    /// <summary>The bag of a value a style property holds: its members by name, each read and
    /// written on the value itself (a member without a setter is read-only).</summary>
    internal sealed class StyleMemberBag<TContainer> : ContainerPropertyBag<TContainer>
    {
        internal StyleMemberBag<TContainer> Add<TValue>(string name, StyleMemberGetter<TContainer, TValue> get, StyleMemberSetter<TContainer, TValue> set)
        {
            AddProperty(new Member<TValue>(name, get, set));
            return this;
        }

        sealed class Member<TValue> : Property<TContainer, TValue>
        {
            readonly string m_Name;
            readonly StyleMemberGetter<TContainer, TValue> m_Get;
            readonly StyleMemberSetter<TContainer, TValue> m_Set;

            public Member(string name, StyleMemberGetter<TContainer, TValue> get, StyleMemberSetter<TContainer, TValue> set)
            {
                m_Name = name;
                m_Get = get;
                m_Set = set;
            }

            public override string Name => m_Name;
            public override bool IsReadOnly => m_Set == null;
            public override TValue GetValue(ref TContainer container) => m_Get(ref container);

            public override void SetValue(ref TContainer container, TValue value)
            {
                if (m_Set == null) throw new InvalidOperationException("Property is ReadOnly.");
                m_Set(ref container, value);
            }
        }
    }
}

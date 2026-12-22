using System;
using Unity.Properties;
using Unity.Properties.Internal;
using UnityEngine;
using UnityEngine.UIElements;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("SerialEngine")]
    public sealed class PropertiesAotReflectionTests
    {
        enum CustomMode
        {
            Idle = 0,
            Active = 1,
            Complete = 2,
        }

        struct CustomBadge
        {
            public int Tier;
            public bool Highlighted;
        }

        class BaseItem
        {
            [CreateProperty]
            public string Label { get; set; } = "base";
        }

        class SampleItem : BaseItem
        {
            public float Progress = 0.25f;
            public int Count = 7;
            public bool Enabled = true;
            public Rect Bounds = new Rect(1, 2, 30, 40);
            public DisplayStyle VisibilityStyle = DisplayStyle.Flex;
            public Background Icon;

            [CreateProperty]
            public CustomMode Mode { get; set; } = CustomMode.Idle;

            [CreateProperty]
            public CustomBadge Badge { get; set; } = new CustomBadge { Tier = 2, Highlighted = false };

            [CreateProperty(ReadOnly = true)]
            public int ReadOnlyScore => Count * 10;

            [CreateProperty]
            public new int Label { get; set; } = 42;
        }

        struct MutableStats
        {
            public int Health;
            public float Stamina;
        }

        [Fact]
        public void ReflectedPropertyBagWorksWithoutDynamicCodeForBuiltInAndCustomValueTypes()
        {
            bool prev = PropertiesAot.ForceNoDynamicCodeForTests;
            PropertiesAot.ForceNoDynamicCodeForTests = true;
            try
            {
                var provider = new ReflectedPropertyBagProvider();
                var bag = provider.CreatePropertyBag<SampleItem>();
                Assert.NotNull(bag);

                var item = new SampleItem();
                var named = Assert.IsAssignableFrom<INamedProperties<SampleItem>>(bag);

                // Built-in value types hit static generic dispatch (exact ReflectedMemberProperty<,>).
                Assert.True(named.TryGetProperty(ref item, nameof(SampleItem.Progress), out var progressProp));
                Assert.IsType<ReflectedMemberProperty<SampleItem, float>>(progressProp);
                Assert.Equal(typeof(float), progressProp.DeclaredValueType());
                Assert.Equal(0.25f, progressProp.GetValue(ref item));
                progressProp.SetValue(ref item, 0.75f);
                Assert.Equal(0.75f, item.Progress);

                Assert.True(named.TryGetProperty(ref item, nameof(SampleItem.VisibilityStyle), out var displayProp));
                Assert.IsType<ReflectedMemberProperty<SampleItem, DisplayStyle>>(displayProp);
                displayProp.SetValue(ref item, DisplayStyle.None);
                Assert.Equal(DisplayStyle.None, item.VisibilityStyle);

                Assert.True(named.TryGetProperty(ref item, nameof(SampleItem.Bounds), out var rectProp));
                Assert.IsType<ReflectedMemberProperty<SampleItem, Rect>>(rectProp);
                Assert.Equal(new Rect(1, 2, 30, 40), rectProp.GetValue(ref item));

                Assert.True(named.TryGetProperty(ref item, nameof(SampleItem.Icon), out var bgProp));
                Assert.IsType<ReflectedMemberProperty<SampleItem, Background>>(bgProp);

                // Custom enum & custom struct fall back to AOT-safe untyped reflection without MakeGenericType.
                Assert.True(named.TryGetProperty(ref item, nameof(SampleItem.Mode), out var modeProp));
                Assert.Equal(typeof(CustomMode), modeProp.DeclaredValueType());
                Assert.Equal(CustomMode.Idle, modeProp.GetValue(ref item));
                modeProp.SetValue(ref item, CustomMode.Active);
                Assert.Equal(CustomMode.Active, item.Mode);
                modeProp.SetValue(ref item, 2);
                Assert.Equal(CustomMode.Complete, item.Mode);

                Assert.True(named.TryGetProperty(ref item, nameof(SampleItem.Badge), out var badgeProp));
                Assert.Equal(typeof(CustomBadge), badgeProp.DeclaredValueType());
                badgeProp.SetValue(ref item, new CustomBadge { Tier = 5, Highlighted = true });
                Assert.Equal(5, item.Badge.Tier);
                Assert.True(item.Badge.Highlighted);

                // Read-only attribute is preserved.
                Assert.True(named.TryGetProperty(ref item, nameof(SampleItem.ReadOnlyScore), out var roProp));
                Assert.True(roProp.IsReadOnly);
                Assert.Throws<InvalidOperationException>(() => roProp.SetValue(ref item, 123));

                // Derived member hides base member without MakeGenericMethod.
                Assert.True(named.TryGetProperty(ref item, nameof(SampleItem.Label), out var labelProp));
                Assert.Equal(typeof(int), labelProp.DeclaredValueType());
                Assert.Equal(42, labelProp.GetValue(ref item));
            }
            finally
            {
                PropertiesAot.ForceNoDynamicCodeForTests = prev;
            }
        }

        [Fact]
        public void StructContainerFieldAccessorsWorkWithoutDynamicMethod()
        {
            bool prev = PropertiesAot.ForceNoDynamicCodeForTests;
            PropertiesAot.ForceNoDynamicCodeForTests = true;
            try
            {
                var provider = new ReflectedPropertyBagProvider();
                var bag = provider.CreatePropertyBag<MutableStats>();
                var named = Assert.IsAssignableFrom<INamedProperties<MutableStats>>(bag);

                var stats = new MutableStats { Health = 100, Stamina = 12.5f };
                Assert.True(named.TryGetProperty(ref stats, nameof(MutableStats.Health), out var healthProp));
                Assert.True(named.TryGetProperty(ref stats, nameof(MutableStats.Stamina), out var staminaProp));

                Assert.Equal(100, healthProp.GetValue(ref stats));
                Assert.Equal(12.5f, staminaProp.GetValue(ref stats));

                healthProp.SetValue(ref stats, 65);
                staminaProp.SetValue(ref stats, 3.25f);
                Assert.Equal(65, stats.Health);
                Assert.Equal(3.25f, stats.Stamina);
            }
            finally
            {
                PropertiesAot.ForceNoDynamicCodeForTests = prev;
            }
        }

        [Fact]
        public void DataBindingUpdatesUiForDisplayStyleBoolFloatAndCustomEnumWithoutDynamicCode()
        {
            bool prev = PropertiesAot.ForceNoDynamicCodeForTests;
            PropertiesAot.ForceNoDynamicCodeForTests = true;
            try
            {
                var panel = new Panel(null, ContextType.Player, EventDispatcher.CreateDefault(), null);
                var label = new Label();
                var source = new SampleItem
                {
                    VisibilityStyle = DisplayStyle.None,
                    Enabled = false,
                    Progress = 0.5f,
                    Mode = CustomMode.Active,
                };
                label.dataSource = source;
                label.SetBinding("style.display", new DataBinding
                {
                    dataSourcePath = new PropertyPath(nameof(SampleItem.VisibilityStyle)),
                    bindingMode = BindingMode.ToTarget,
                });
                label.SetBinding("enabledSelf", new DataBinding
                {
                    dataSourcePath = new PropertyPath(nameof(SampleItem.Enabled)),
                    bindingMode = BindingMode.ToTarget,
                });
                var modeBinding = new DataBinding
                {
                    dataSourcePath = new PropertyPath(nameof(SampleItem.Mode)),
                    bindingMode = BindingMode.ToTarget,
                };
                modeBinding.sourceToUiConverters.AddConverter((ref CustomMode m) => m.ToString());
                label.SetBinding("text", modeBinding);
                var progressLabel = new Label { dataSource = source };
                progressLabel.SetBinding("text", new DataBinding
                {
                    dataSourcePath = new PropertyPath(nameof(SampleItem.Progress)),
                    bindingMode = BindingMode.ToTarget,
                });
                panel.visualTree.Add(label);
                panel.visualTree.Add(progressLabel);
                panel.uaDataBinding.Update();

                Assert.Equal(DisplayStyle.None, label.style.display.value);
                Assert.False(label.enabledSelf);
                Assert.Equal(CustomMode.Active.ToString(), label.text);
                Assert.Equal("0.5", progressLabel.text);

                source.VisibilityStyle = DisplayStyle.Flex;
                source.Enabled = true;
                source.Progress = 0.75f;
                source.Mode = CustomMode.Complete;
                panel.uaDataBinding.Update();

                Assert.Equal(DisplayStyle.Flex, label.style.display.value);
                Assert.True(label.enabledSelf);
                Assert.Equal(CustomMode.Complete.ToString(), label.text);
                Assert.Equal("0.75", progressLabel.text);
            }
            finally
            {
                PropertiesAot.ForceNoDynamicCodeForTests = prev;
            }
        }

        readonly struct BoxedConverterProbe
        {
            public readonly int Code;
            public BoxedConverterProbe(int code) => Code = code;
        }

        [Fact]
        public void BoxedConverterDispatchUsesTypedAdapterWithoutDynamicInvokeWrapping()
        {
            var group = new ConverterGroup("boxed-adapter-test");
            group.AddConverter((ref BoxedConverterProbe p) =>
            {
                if (p.Code < 0) throw new InvalidOperationException("negative-code");
                return $"code:{p.Code}";
            });

            object ok = new BoxedConverterProbe(42);
            Assert.True(group.TryConvert(ref ok, out string converted));
            Assert.Equal("code:42", converted);

            // Direct typed adapter throws InvalidOperationException directly instead of
            // wrapping it in TargetInvocationException (as Delegate.DynamicInvoke would).
            object bad = new BoxedConverterProbe(-1);
            Assert.Throws<InvalidOperationException>(() => group.TryConvert(ref bad, out string _));

            // TypeConversion.Register<TSource, TDestination> also supports boxed source lookup.
            TypeConversion.Register((ref BoxedConverterProbe p) => p.Code * 10);
            object boxedNum = new BoxedConverterProbe(7);
            Assert.True(TypeConversion.TryConvert(ref boxedNum, out int scaled));
            Assert.Equal(70, scaled);
        }
    }
}

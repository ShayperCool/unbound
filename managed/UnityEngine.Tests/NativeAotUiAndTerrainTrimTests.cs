using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Xml.Linq;
using Unbound.Runtime;
using Unbound.UIElements;
using Unity.Properties;
using UnityEngine;
using UnityEngine.UIElements;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("SerialEngine")]
    public sealed class NativeAotUiAndTerrainTrimTests
    {
        static string FindRepoRoot()
        {
            var dir = new DirectoryInfo(AppContext.BaseDirectory);
            while (dir != null)
            {
                if (File.Exists(Path.Combine(dir.FullName, "Cargo.toml"))
                    && Directory.Exists(Path.Combine(dir.FullName, "managed")))
                    return dir.FullName;
                dir = dir.Parent;
            }
            throw new DirectoryNotFoundException("Could not locate repository root from " + AppContext.BaseDirectory);
        }

        static Dictionary<string, string> LoadCoreModuleTrimRoots()
        {
            string trimRoots = Path.Combine(FindRepoRoot(), "managed", "TrimRoots.xml");
            var doc = XDocument.Load(trimRoots);
            return doc
                .Descendants("assembly")
                .Where(a => string.Equals(a.Attribute("fullname")?.Value, "UnityEngine.CoreModule", StringComparison.Ordinal))
                .Descendants("type")
                .ToDictionary(
                    t => t.Attribute("fullname")?.Value ?? "",
                    t => t.Attribute("preserve")?.Value ?? "",
                    StringComparer.Ordinal);
        }

        [Fact]
        public void TrimRootsPreservesTerrainRenderersAndAllEntriesResolve()
        {
            var roots = LoadCoreModuleTrimRoots();
            var coreAsm = typeof(GameObject).Assembly;

            foreach (var kv in roots)
            {
                if (kv.Key.Contains('*')) continue;
                string clrName = kv.Key.Replace('/', '+');
                Assert.True(
                    coreAsm.GetType(clrName) != null,
                    $"TrimRoots.xml entry '{kv.Key}' (CLR '{clrName}') did not resolve in UnityEngine.CoreModule");
            }

            foreach (var name in new[]
            {
                "UnityEngine.TerrainRenderer",
                "UnityEngine.DetailRenderer",
                "UnityEngine.TreeRenderer",
            })
            {
                Assert.True(roots.ContainsKey(name), $"Expected '{name}' in managed/TrimRoots.xml");
                var type = coreAsm.GetType(name);
                Assert.NotNull(type);
                var ctor = type.GetConstructor(
                    BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic,
                    null,
                    Type.EmptyTypes,
                    null);
                Assert.NotNull(ctor);
            }

            var go = new GameObject("TerrainTrimControl");
            try
            {
                var tr = (TerrainRenderer)ComponentFactory.Create(typeof(TerrainRenderer), go);
                var dr = (DetailRenderer)ComponentFactory.Create(typeof(DetailRenderer), go);
                Assert.NotNull(tr);
                Assert.NotNull(dr);
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void TrimRootsPreservesUiElementsControlsBindingsAndGroupBoxFactory()
        {
            var roots = LoadCoreModuleTrimRoots();
            var coreAsm = typeof(VisualElement).Assembly;

            // Every built-in UXML control that ships a nested UxmlFactory plus UXML binding/column objects
            // must be rooted in TrimRoots.xml with preserve="all" and be reflection-constructible.
            var requiredAll = new[]
            {
                "UnityEngine.UIElements.IStyle",
                "UnityEngine.UIElements.IResolvedStyle",
                "Unbound.UIElements.InlineStyle",
                "Unbound.UIElements.ResolvedStyle",
                "UnityEngine.UIElements.GroupBox",
                "UnityEngine.UIElements.GroupBox/UxmlFactory",
                "UnityEngine.UIElements.GroupBox/UxmlTraits",
                "UnityEngine.UIElements.DefaultGroupManager",
                "UnityEngine.UIElements.DataBinding",
                "UnityEngine.UIElements.DataBinding/UxmlSerializedData",
                "UnityEngine.UIElements.DropdownField",
                "UnityEngine.UIElements.RadioButton",
                "UnityEngine.UIElements.RadioButtonGroup",
                "UnityEngine.UIElements.Foldout",
                "UnityEngine.UIElements.Box",
                "UnityEngine.UIElements.RepeatButton",
                "UnityEngine.UIElements.Scroller",
                "UnityEngine.UIElements.EnumField",
                "UnityEngine.UIElements.ToggleButtonGroup",
                "UnityEngine.UIElements.MinMaxSlider",
                "UnityEngine.UIElements.HelpBox",
                "UnityEngine.UIElements.PopupWindow",
                "UnityEngine.UIElements.TwoPaneSplitView",
                "UnityEngine.UIElements.TabView",
                "UnityEngine.UIElements.Tab",
                "UnityEngine.UIElements.TreeView",
                "UnityEngine.UIElements.MultiColumnListView",
                "UnityEngine.UIElements.MultiColumnTreeView",
                "UnityEngine.UIElements.Column",
                "UnityEngine.UIElements.Columns",
                "UnityEngine.UIElements.SortColumnDescription",
                "UnityEngine.UIElements.SortColumnDescriptions",
                "UnityEngine.UIElements.IntegerField",
                "UnityEngine.UIElements.LongField",
                "UnityEngine.UIElements.UnsignedIntegerField",
                "UnityEngine.UIElements.UnsignedLongField",
                "UnityEngine.UIElements.FloatField",
                "UnityEngine.UIElements.DoubleField",
                "UnityEngine.UIElements.Vector2Field",
                "UnityEngine.UIElements.Vector3Field",
                "UnityEngine.UIElements.Vector4Field",
                "UnityEngine.UIElements.Vector2IntField",
                "UnityEngine.UIElements.Vector3IntField",
                "UnityEngine.UIElements.RectField",
                "UnityEngine.UIElements.RectIntField",
                "UnityEngine.UIElements.BoundsField",
                "UnityEngine.UIElements.BoundsIntField",
                "UnityEngine.UIElements.Hash128Field",
                "UnityEngine.UIElements.IMGUIContainer",
            };

            foreach (var name in requiredAll)
            {
                Assert.True(
                    roots.TryGetValue(name, out var mode) && string.Equals(mode, "all", StringComparison.Ordinal),
                    $"Expected '{name}' with preserve=\"all\" in managed/TrimRoots.xml");
            }

            foreach (var type in new[]
            {
                typeof(GroupBox),
                typeof(GroupBox.UxmlFactory),
                typeof(GroupBox.UxmlTraits),
                typeof(DataBinding),
                typeof(DropdownField),
                typeof(RadioButtonGroup),
                typeof(RadioButton),
                typeof(Foldout),
                typeof(EnumField),
            })
            {
                var instance = Activator.CreateInstance(type, nonPublic: true);
                Assert.NotNull(instance);
            }
        }

        [Fact]
        public void UxmlClonesGroupBoxDropdownFieldRadioButtonGroupAndDataBindingWithoutErrors()
        {
            var errors = new List<string>();
            Application.LogCallback onLog = (msg, _, type) =>
            {
                if (type == LogType.Error || type == LogType.Exception)
                    errors.Add(msg);
            };
            Application.logMessageReceived += onLog;
            try
            {
                const string uxml = @"<ui:UXML xmlns:ui=""UnityEngine.UIElements"">
    <ui:GroupBox name=""grp"" text=""Options"">
        <ui:RadioButtonGroup name=""rbg"" choices=""One,Two"" />
        <ui:DropdownField name=""dd"" choices=""A,B,C"" index=""1"" />
        <ui:Label name=""lbl"">
            <Bindings>
                <ui:DataBinding property=""text"" data-source-path=""Title"" />
            </Bindings>
        </ui:Label>
    </ui:GroupBox>
</ui:UXML>";
                var vta = ScriptableObject.CreateInstance<VisualTreeAsset>();
                UxmlImporter.Import("Assets/UI/TrimRootsControls.uxml", uxml, vta);
                var root = vta.Instantiate();

                var groupBox = root.Q<GroupBox>("grp");
                Assert.NotNull(groupBox);
                Assert.Equal("Options", groupBox.text);

                var rbg = groupBox.Q<RadioButtonGroup>("rbg");
                Assert.NotNull(rbg);

                var dd = groupBox.Q<DropdownField>("dd");
                Assert.NotNull(dd);
                Assert.Equal(1, dd.index);

                var lbl = groupBox.Q<Label>("lbl");
                Assert.NotNull(lbl);
                Assert.IsType<DataBinding>(lbl.GetBinding("text"));

                Assert.Empty(errors);
            }
            finally
            {
                Application.logMessageReceived -= onLog;
            }
        }

        [Fact]
        public void StylePropertyBagsRegisterAllIStyleAndIResolvedStylePropertiesWithoutDynamicMakeGeneric()
        {
            var styleTypes = new HashSet<Type>();
            var inlineBag = new InlineStylePropertyBag(styleTypes);
            var resolvedBag = new ResolvedStylePropertyBag();

            var expectedInlineNames = StylePropertyBags.Properties(typeof(IStyle)).Select(p => p.Name).ToHashSet(StringComparer.Ordinal);
            var expectedResolvedNames = StylePropertyBags.Properties(typeof(IResolvedStyle)).Select(p => p.Name).ToHashSet(StringComparer.Ordinal);

            var actualInlineNames = inlineBag.GetProperties().Select(p => p.Name).ToHashSet(StringComparer.Ordinal);
            var actualResolvedNames = resolvedBag.GetProperties().Select(p => p.Name).ToHashSet(StringComparer.Ordinal);

            Assert.Equal(expectedInlineNames, actualInlineNames);
            Assert.Equal(expectedResolvedNames, actualResolvedNames);

            foreach (var styleType in styleTypes)
                StylePropertyBags.RegisterStyleTypeByRuntimeType(styleType);

            // Verify reading ResolvedStyle.alignItems (Align enum) and writing InlineStyle.alignItems
            // through PropertyContainer works end-to-end.
            var ve = new VisualElement();
            ve.style.alignItems = Align.Center;
            var inline = (InlineStyle)ve.style;
            var resolved = (ResolvedStyle)ve.resolvedStyle;

            Assert.True(PropertyContainer.TryGetValue<InlineStyle, StyleEnum<Align>>(ref inline, "alignItems", out var inlineAlign));
            Assert.Equal(Align.Center, inlineAlign.value);
            Assert.True(PropertyContainer.TryGetValue<ResolvedStyle, Align>(ref resolved, "alignItems", out var resolvedAlign));
            Assert.True(Enum.IsDefined(typeof(Align), resolvedAlign));
        }

        [Fact]
        public void NativeAbiMarkerMatchesManagedConstantsAndIsEmbeddedInCoreModuleBinary()
        {
            Assert.Equal(NativeAbiMarker.Value, NativeAbiMarker.ExpectedFromConstants());

            string dllPath = typeof(GameObject).Assembly.Location;
            Assert.True(File.Exists(dllPath), $"Expected UnityEngine.CoreModule.dll at '{dllPath}'");
            byte[] dllBytes = File.ReadAllBytes(dllPath);
            byte[] markerBytes = System.Text.Encoding.ASCII.GetBytes(NativeAbiMarker.Value);
            Assert.True(
                dllBytes.AsSpan().IndexOf(markerBytes) >= 0,
                $"Expected ASCII ABI marker '{NativeAbiMarker.Value}' to be embedded verbatim in {dllPath}");
        }

        [Fact]
        public void EditorResourceRequestsSerializeWithoutAnonymousTypeReflection()
        {
            string pathJson = Unbound.UIElements.UiResources.FormatEditorResourcePathRequest("StyleSheets/Generated/Default.tss.asset");
            using (var doc = System.Text.Json.JsonDocument.Parse(pathJson))
                Assert.Equal("StyleSheets/Generated/Default.tss.asset", doc.RootElement.GetProperty("path").GetString());

            string escapedPathJson = Unbound.UIElements.UiResources.FormatEditorResourcePathRequest("Dir\\Sub\"Name\"");
            using (var doc = System.Text.Json.JsonDocument.Parse(escapedPathJson))
                Assert.Equal("Dir\\Sub\"Name\"", doc.RootElement.GetProperty("path").GetString());

            string nameJson = Unbound.UIElements.UiResources.FormatEditorResourceNameRequest("Toggle On");
            using (var doc = System.Text.Json.JsonDocument.Parse(nameJson))
                Assert.Equal("Toggle On", doc.RootElement.GetProperty("name").GetString());

            string pathIdJson = Unbound.UIElements.UiResources.FormatEditorResourcePathIdRequest(123456789L);
            using (var doc = System.Text.Json.JsonDocument.Parse(pathIdJson))
                Assert.Equal(123456789L, doc.RootElement.GetProperty("pathId").GetInt64());

            string guidJson = BuiltinSpriteData.FormatEditorResourceGuidRequest("0000000000000000d000000000000000", 10913L);
            using (var doc = System.Text.Json.JsonDocument.Parse(guidJson))
            {
                Assert.Equal("0000000000000000d000000000000000", doc.RootElement.GetProperty("guid").GetString());
                Assert.Equal(10913L, doc.RootElement.GetProperty("fileId").GetInt64());
            }

            string nullGuidJson = BuiltinSpriteData.FormatEditorResourceGuidRequest(null, 42L);
            using (var doc = System.Text.Json.JsonDocument.Parse(nullGuidJson))
            {
                Assert.Equal(System.Text.Json.JsonValueKind.Null, doc.RootElement.GetProperty("guid").ValueKind);
                Assert.Equal(42L, doc.RootElement.GetProperty("fileId").GetInt64());
            }
        }

        enum CustomNonContainerEnum { Alpha, Beta }

        [Fact]
        public void DataBindingNonContainerValuesUseAotFastPathWithoutDynamicMakeGenericMethod()
        {
            var invokerType = typeof(DataBinding).Assembly.GetType(
                "UnityEngine.UIElements.UaDataBindingSystem+UaNonContainerInvoker",
                throwOnError: true);
            var invokersField = invokerType.GetField("s_Invokers", BindingFlags.Static | BindingFlags.NonPublic);
            Assert.NotNull(invokersField);
            var invokers = (System.Collections.IDictionary)invokersField.GetValue(null);
            Assert.NotNull(invokers);

            // Clear any prior test entries for the types we assert below.
            var fastPathTypes = new[] { typeof(int), typeof(float), typeof(bool), typeof(string), typeof(StyleKeyword) };
            foreach (var t in fastPathTypes) invokers.Remove(t);
            invokers.Remove(typeof(CustomNonContainerEnum));

            var settings = ScriptableObject.CreateInstance<PanelSettings>();
            using var panel = RuntimePanel.Create(settings);
            try
            {
                var intLabel = new Label("unset") { dataSource = 42 };
                intLabel.SetBinding("text", new DataBinding { bindingMode = BindingMode.ToTarget });

                var floatSlider = new Slider(0f, 10f) { value = 0f, dataSource = 3.5f };
                floatSlider.SetBinding("value", new DataBinding { bindingMode = BindingMode.ToTarget });

                var boolToggle = new Toggle { value = false, dataSource = true };
                boolToggle.SetBinding("value", new DataBinding { bindingMode = BindingMode.ToTarget });

                var stringLabel = new Label("unset") { dataSource = "aot-bound" };
                stringLabel.SetBinding("text", new DataBinding { bindingMode = BindingMode.ToTarget });

                var styledBox = new VisualElement { dataSource = StyleKeyword.Auto };
                styledBox.style.width = new StyleLength(12f);
                styledBox.SetBinding("style.width", new DataBinding { bindingMode = BindingMode.ToTarget });

                var customBinding = new DataBinding { bindingMode = BindingMode.ToTarget };
                customBinding.sourceToUiConverters.AddConverter((ref CustomNonContainerEnum e) => e.ToString());
                var customLabel = new Label("unset") { dataSource = CustomNonContainerEnum.Beta };
                customLabel.SetBinding("text", customBinding);

                panel.visualTree.Add(intLabel);
                panel.visualTree.Add(floatSlider);
                panel.visualTree.Add(boolToggle);
                panel.visualTree.Add(stringLabel);
                panel.visualTree.Add(styledBox);
                panel.visualTree.Add(customLabel);

                panel.Update();
                panel.Repaint(null);

                Assert.Equal("42", intLabel.text);
                Assert.Equal(3.5f, floatSlider.value);
                Assert.True(boolToggle.value);
                Assert.Equal("aot-bound", stringLabel.text);
                Assert.Equal(StyleKeyword.Auto, styledBox.style.width.keyword);

                foreach (var t in fastPathTypes)
                    Assert.False(invokers.Contains(t), $"Type {t.FullName} should use the AOT static switch instead of s_Invokers MakeGenericMethod");

                // Control: a custom non-container enum outside the static switch falls back to s_Invokers and still binds.
                Assert.Equal("Beta", customLabel.text);
                Assert.True(invokers.Contains(typeof(CustomNonContainerEnum)), "Control non-container enum should populate s_Invokers fallback");
            }
            finally
            {
                invokers.Remove(typeof(CustomNonContainerEnum));
                Object.DestroyImmediate(settings);
            }
        }
    }
}

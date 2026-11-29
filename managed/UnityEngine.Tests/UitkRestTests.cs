using System;
using System.Collections.Generic;
using System.Reflection;
using UnityEditor;
using UnityEditor.UIElements;
using UnityEngine;
using UnityEngine.UIElements;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public class UitkRestTests
    {
        sealed class CaptureLogHandler : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Logs = new List<(LogType, string)>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
                => Logs.Add((logType, args != null && args.Length > 0 ? string.Format(format, args) : format));
            public void LogException(Exception exception, Object context)
                => Logs.Add((LogType.Exception, exception.ToString()));
        }

        sealed class RecordingMenu : IGenericMenu
        {
            public readonly List<(string Label, bool Checked, Action Action)> Items = new List<(string, bool, Action)>();
            public int Separators;
            public void AddItem(string itemName, bool isChecked, Action action) => Items.Add((itemName, isChecked, action));
            public void AddItem(string itemName, bool isChecked, Action<object> action, object data) => Items.Add((itemName, isChecked, () => action?.Invoke(data)));
            public void AddDisabledItem(string itemName, bool isChecked) => Items.Add((itemName, isChecked, null));
            public void AddSeparator(string path) => Separators++;
            public void DropDown(Rect position, VisualElement targetElement = null, bool anchored = false) { }
        }

        sealed class AttrBag : IUxmlAttributes
        {
            readonly Dictionary<string, string> m_Values = new Dictionary<string, string>();
            public AttrBag(params string[] pairs)
            {
                for (int i = 0; i < pairs.Length; i += 2) m_Values[pairs[i]] = pairs[i + 1];
            }
            public bool TryGetAttributeValue(string attributeName, out string value) => m_Values.TryGetValue(attributeName, out value);
        }

        [Fact]
        public void LayerFieldFiltersDefinedLayersPopulatesMenuAndWarnsOnFormatCallbacks()
        {
            var field = new LayerField("Layer", 5);
            using var panel = new Panel(null, ContextType.Editor, EventDispatcher.CreateDefault());
            panel.visualTree.Add(field);
            Assert.Equal("Layer", field.label);
            Assert.Equal(5, field.value);
            Assert.Equal("UI", field.text);
            Assert.True(field.ClassListContains(LayerField.ussClassName));

            int changed = 0;
            field.RegisterValueChangedCallback(_ => changed++);
            field.value = 30; // undefined layer ignored
            Assert.Equal(5, field.value);
            Assert.Equal(0, changed);
            field.SetValueWithoutNotify(30);
            Assert.Equal(5, field.value);

            field.value = 1;
            Assert.Equal(1, field.value);
            Assert.Equal("TransparentFX", field.text);
            Assert.Equal(1, changed);
            field.SetValueWithoutNotify(5);
            Assert.Equal(5, field.value);
            Assert.Equal(1, changed);

            Assert.Throws<ArgumentNullException>(() => field.AddMenuItems(null));
            var menu = new RecordingMenu();
            field.AddMenuItems(menu);
            Assert.Equal(1, menu.Separators);
            Assert.Contains(menu.Items, it => it.Label == "5: UI" && it.Checked);
            Assert.Contains(menu.Items, it => it.Label == "Add Layer...");
            menu.Items.Find(it => it.Label == "1: TransparentFX").Action();
            Assert.Equal(1, field.value);

            var capture = new CaptureLogHandler();
            var prev = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = capture;
            Unbound.Runtime.Stubs.Forget("UnityEditor.TagManagerInspector");
            try
            {
                menu.Items.Find(it => it.Label == "Add Layer...").Action();
                Assert.Contains(capture.Logs, l => l.Type == LogType.Warning && l.Message.Contains("TagManagerInspector"));
                capture.Logs.Clear();

                field.formatSelectedValueCallback = x => x.ToString();
                field.formatListItemCallback = x => x.ToString();
                Assert.Null(field.formatSelectedValueCallback);
                Assert.Null(field.formatListItemCallback);
                Assert.Equal(2, capture.Logs.Count);
                Assert.All(capture.Logs, l => Assert.Equal(LogType.Warning, l.Type));
            }
            finally
            {
                Debug.unityLogger.logHandler = prev;
            }

#pragma warning disable CS0618
            var factory = new LayerField.UxmlFactory();
            var validLayer = (LayerField)factory.Create(new AttrBag("value", "5"), CreationContext.Default);
            Assert.Equal(5, validLayer.value);
            var invalidLayer = (LayerField)factory.Create(new AttrBag("value", "30"), CreationContext.Default);
            Assert.Equal(0, invalidLayer.value);
            var absentLayer = (LayerField)factory.Create(new AttrBag(), CreationContext.Default);
            Assert.Equal(0, absentLayer.value);
#pragma warning restore CS0618
        }

        [Fact]
        public void TagFieldFiltersDefinedTagsPopulatesMenuAndDeserializesUxml()
        {
            var field = new TagField("Tag", "Player");
            using var panel = new Panel(null, ContextType.Editor, EventDispatcher.CreateDefault());
            panel.visualTree.Add(field);
            Assert.Equal("Tag", field.label);
            Assert.Equal("Player", field.value);
            Assert.Equal("Player", field.text);
            Assert.True(field.ClassListContains(TagField.ussClassName));

            int changed = 0;
            field.RegisterValueChangedCallback(_ => changed++);
            field.value = "DefinitelyNotATag";
            Assert.Equal("Player", field.value);
            Assert.Equal(0, changed);
            field.SetValueWithoutNotify("DefinitelyNotATag");
            Assert.Equal("Player", field.value);
            Assert.Equal(0, changed);

            field.value = "MainCamera";
            Assert.Equal("MainCamera", field.value);
            Assert.Equal(1, changed);
            field.SetValueWithoutNotify("Respawn");
            Assert.Equal("Respawn", field.value);
            Assert.Equal(1, changed);
            field.SetValueWithoutNotify("Player");

            Assert.Throws<ArgumentNullException>(() => field.AddMenuItems(null));
            var menu = new RecordingMenu();
            field.AddMenuItems(menu);
            Assert.Equal(1, menu.Separators);
            Assert.Contains(menu.Items, it => it.Label == "Player" && it.Checked);
            Assert.Contains(menu.Items, it => it.Label == "Add Tag...");
            menu.Items.Find(it => it.Label == "MainCamera").Action();
            Assert.Equal("MainCamera", field.value);

            var capture = new CaptureLogHandler();
            var prev = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = capture;
            Unbound.Runtime.Stubs.Forget("UnityEditor.TagManagerInspector");
            try
            {
                menu.Items.Find(it => it.Label == "Add Tag...").Action();
                Assert.Contains(capture.Logs, l => l.Type == LogType.Warning && l.Message.Contains("TagManagerInspector"));
                capture.Logs.Clear();

                field.formatSelectedValueCallback = x => x;
                field.formatListItemCallback = x => x;
                Assert.Null(field.formatSelectedValueCallback);
                Assert.Null(field.formatListItemCallback);
                Assert.Equal(2, capture.Logs.Count);
                Assert.All(capture.Logs, l => Assert.Equal(LogType.Warning, l.Type));
            }
            finally
            {
                Debug.unityLogger.logHandler = prev;
            }

#pragma warning disable CS0618
            var factory = new TagField.UxmlFactory();
            var validTag = (TagField)factory.Create(new AttrBag("value", "Player"), CreationContext.Default);
            Assert.Equal("Player", validTag.value);
            var invalidTag = (TagField)factory.Create(new AttrBag("value", "NoSuchTag"), CreationContext.Default);
            Assert.Null(invalidTag.value);
            var absentTag = (TagField)factory.Create(new AttrBag(), CreationContext.Default);
            Assert.Null(absentTag.value);
#pragma warning restore CS0618

            // VisualTreeAsset UXML instantiation maps <editor:TagField value="..." /> via overrideValue.
            var vta = ScriptableObject.CreateInstance<VisualTreeAsset>();
            try
            {
                Unbound.UIElements.UxmlImporter.Import("Assets/UitkRestTagLayer.uxml",
                    "<ui:UXML xmlns:ui=\"UnityEngine.UIElements\" xmlns:editor=\"UnityEditor.UIElements\">" +
                    "<editor:TagField value=\"\" /><editor:TagField value=\"Player\" /><editor:LayerField value=\"5\" />" +
                    "</ui:UXML>", vta);
                var root = new VisualElement();
                vta.CloneTree(root);
                Assert.Equal(3, root.childCount);
                Assert.Equal("", ((TagField)root[0]).value);
                Assert.Equal("Player", ((TagField)root[1]).value);
                Assert.Equal(5, ((LayerField)root[2]).value);
            }
            finally
            {
                Object.DestroyImmediate(vta);
            }

            var sd = new TagField.UxmlSerializedData();
            var inst = (TagField)sd.CreateInstance();
            SetField(sd, "overrideValue", "Respawn");
            SetField(sd, "overrideValue_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
            sd.Deserialize(inst);
            Assert.Equal("Respawn", inst.value);
            SetField(sd, "overrideValue", "");
            sd.Deserialize(inst);
            Assert.Equal("", inst.value);
        }

        sealed class TestTextUxmlData : TextInputBaseField<string>.UxmlSerializedData
        {
            public object CallBaseCreate() => base.CreateInstance();
            public override object CreateInstance() => new TextField();
        }

        static void InvokeRegister(Type type)
        {
            var m = type.GetMethod("Register", BindingFlags.Static | BindingFlags.Public | BindingFlags.DeclaredOnly);
            Assert.NotNull(m);
            m.Invoke(null, null);
        }

        [Fact]
        public void UxmlSerializedDataAndCreateEditorPanelWorkEndToEnd()
        {
            // Explicitly invoke [Conditional("UNITY_EDITOR")] Register() via reflection and verify UxmlDescriptionCache.
            InvokeRegister(typeof(LayerField.UxmlSerializedData));
            Assert.True(UxmlDescriptionCache.TryGetCachedDescription(typeof(LayerField.UxmlSerializedData), out var layerAttrs));
            Assert.Single(layerAttrs);
            Assert.Equal(("layer", "value"), (layerAttrs[0].fieldName, layerAttrs[0].uxmlName));
            Assert.True(UxmlDescriptionCache.TryGetCachedDescription(typeof(BaseField<int>.UxmlSerializedData), out var baseIntAttrs));
            Assert.Equal(2, baseIntAttrs.Length);

            InvokeRegister(typeof(TagField.UxmlSerializedData));
            Assert.True(UxmlDescriptionCache.TryGetCachedDescription(typeof(TagField.UxmlSerializedData), out var tagAttrs));
            Assert.Single(tagAttrs);
            Assert.Equal(("overrideValue", "value"), (tagAttrs[0].fieldName, tagAttrs[0].uxmlName));
            Assert.True(UxmlDescriptionCache.TryGetCachedDescription(typeof(BaseField<string>.UxmlSerializedData), out var baseStrAttrs));
            Assert.Equal(2, baseStrAttrs.Length);

            InvokeRegister(typeof(Button.UxmlSerializedData));
            Assert.True(UxmlDescriptionCache.TryGetCachedDescription(typeof(Button.UxmlSerializedData), out var btnAttrs));
            Assert.Single(btnAttrs);
            Assert.Equal(("iconImageReference", "icon-image"), (btnAttrs[0].fieldName, btnAttrs[0].uxmlName));

            InvokeRegister(typeof(Foldout.UxmlSerializedData));
            Assert.True(UxmlDescriptionCache.TryGetCachedDescription(typeof(Foldout.UxmlSerializedData), out var foldAttrs));
            Assert.Equal(3, foldAttrs.Length);
            Assert.Equal(("text", "text"), (foldAttrs[0].fieldName, foldAttrs[0].uxmlName));
            Assert.Equal(("toggleOnLabelClick", "toggle-on-label-click"), (foldAttrs[1].fieldName, foldAttrs[1].uxmlName));
            Assert.Equal(("value", "value"), (foldAttrs[2].fieldName, foldAttrs[2].uxmlName));

            InvokeRegister(typeof(TemplateContainer.UxmlSerializedData));
            Assert.True(UxmlDescriptionCache.TryGetCachedDescription(typeof(TemplateContainer.UxmlSerializedData), out var tcAttrs));
            Assert.Equal(2, tcAttrs.Length);
            Assert.Equal(("template", "template"), (tcAttrs[0].fieldName, tcAttrs[0].uxmlName));
            Assert.Equal(("templateId", "template"), (tcAttrs[1].fieldName, tcAttrs[1].uxmlName));

            InvokeRegister(typeof(TextInputBaseField<string>.UxmlSerializedData));
            Assert.True(UxmlDescriptionCache.TryGetCachedDescription(typeof(TextInputBaseField<string>.UxmlSerializedData), out var txtAttrs));
            Assert.Equal(16, txtAttrs.Length);
            Assert.Contains(txtAttrs, a => a.fieldName == "placeholderText" && a.uxmlName == "placeholder-text");
            Assert.Contains(txtAttrs, a => a.fieldName == "hidePlaceholderOnFocus" && a.uxmlName == "hide-placeholder-on-focus");
            Assert.Contains(txtAttrs, a => a.fieldName == "verticalScrollerVisibility" && a.uxmlName == "vertical-scroller-visibility");

            var foldSd = new Foldout.UxmlSerializedData();
            var fold = (Foldout)foldSd.CreateInstance();
            SetField(foldSd, "text", "Details");
            SetField(foldSd, "text_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
            SetField(foldSd, "toggleOnLabelClick", false);
            SetField(foldSd, "toggleOnLabelClick_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
            SetField(foldSd, "value", false);
            SetField(foldSd, "value_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
            foldSd.Deserialize(fold);
            Assert.Equal("Details", fold.text);
            Assert.False(fold.toggleOnLabelClick);
            Assert.False(fold.value);

            var imgui = new IMGUIContainer.UxmlSerializedData().CreateInstance();
            Assert.IsType<IMGUIContainer>(imgui);

            var tcSd = new TemplateContainer.UxmlSerializedData();
            var tc = (TemplateContainer)tcSd.CreateInstance();
            SetField(tcSd, "templateId", "Hud");
            SetField(tcSd, "templateId_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
            tcSd.Deserialize(tc);
            Assert.Equal("Hud", tc.templateId);

            var txtSd = new TestTextUxmlData();
            Assert.Throws<MissingMethodException>(() => txtSd.CallBaseCreate());
            var tf = (TextField)txtSd.CreateInstance();
            tf.multiline = true;
            SetField(txtSd, "maxLength", 8);
            SetField(txtSd, "maxLength_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
            SetField(txtSd, "isReadOnly", true);
            SetField(txtSd, "isReadOnly_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
            SetField(txtSd, "placeholderText", "Enter...");
            SetField(txtSd, "placeholderText_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
            SetField(txtSd, "hidePlaceholderOnFocus", true);
            SetField(txtSd, "hidePlaceholderOnFocus_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
            SetField(txtSd, "verticalScrollerVisibility", ScrollerVisibility.AlwaysVisible);
            SetField(txtSd, "verticalScrollerVisibility_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
            txtSd.Deserialize(tf);
            Assert.Equal(8, tf.maxLength);
            Assert.True(tf.isReadOnly);
            Assert.Equal("Enter...", tf.textEdition.placeholder);
            Assert.True(tf.textEdition.hidePlaceholderOnFocus);
            Assert.Equal(ScrollerVisibility.AlwaysVisible, tf.verticalScrollerVisibility);

            var owner = ScriptableObject.CreateInstance<VisualTreeAsset>();
            try
            {
                var firstDispatcher = EventDispatcher.editorDispatcher;
                using var p1 = Panel.CreateEditorPanel(owner);
                using var p2 = Panel.CreateEditorPanel(owner);
                Assert.Equal(ContextType.Editor, p1.contextType);
                Assert.Same(owner, p1.ownerObject);
                Assert.Same(firstDispatcher, p1.dispatcher);
                Assert.Same(p1.dispatcher, p2.dispatcher);

                EventDispatcher.ClearEditorDispatcher();
                var secondDispatcher = EventDispatcher.editorDispatcher;
                Assert.NotNull(secondDispatcher);
                Assert.NotSame(firstDispatcher, secondDispatcher);
            }
            finally
            {
                Object.DestroyImmediate(owner);
            }
        }

        static void SetField(object target, string name, object value)
        {
            for (var t = target.GetType(); t != null; t = t.BaseType)
            {
                var f = t.GetField(name, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly);
                if (f != null)
                {
                    f.SetValue(target, value);
                    return;
                }
            }
            throw new MissingFieldException(target.GetType().FullName, name);
        }
    }
}

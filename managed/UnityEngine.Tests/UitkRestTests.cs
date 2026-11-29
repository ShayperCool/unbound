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

            Assert.Throws<ArgumentNullException>(() => field.AddMenuItems(null));
            var menu = new RecordingMenu();
            field.AddMenuItems(menu);
            Assert.Equal(1, menu.Separators);
            Assert.Contains(menu.Items, it => it.Label == "1: TransparentFX" && it.Checked);
            Assert.Contains(menu.Items, it => it.Label == "Add Layer...");
            menu.Items.Find(it => it.Label == "5: UI").Action();
            Assert.Equal(5, field.value);

            var capture = new CaptureLogHandler();
            var prev = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = capture;
            try
            {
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
        }

        [Fact]
        public void TagFieldFiltersDefinedTagsPopulatesMenuAndDeserializesUxml()
        {
            var field = new TagField("Tag", "Player");
            Assert.Equal("Tag", field.label);
            Assert.Equal("Player", field.value);
            Assert.Equal("Player", field.text);
            Assert.True(field.ClassListContains(TagField.ussClassName));

            field.value = "DefinitelyNotATag";
            Assert.Equal("Player", field.value);

            Assert.Throws<ArgumentNullException>(() => field.AddMenuItems(null));
            var menu = new RecordingMenu();
            field.AddMenuItems(menu);
            Assert.Equal(1, menu.Separators);
            Assert.Contains(menu.Items, it => it.Label == "Player" && it.Checked);
            Assert.Contains(menu.Items, it => it.Label == "Add Tag...");
            menu.Items.Find(it => it.Label == "MainCamera").Action();
            Assert.Equal("MainCamera", field.value);

            var sd = new TagField.UxmlSerializedData();
            TagField.UxmlSerializedData.Register();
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

        [Fact]
        public void UxmlSerializedDataAndCreateEditorPanelWorkEndToEnd()
        {
            var foldSd = new Foldout.UxmlSerializedData();
            Foldout.UxmlSerializedData.Register();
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
            TemplateContainer.UxmlSerializedData.Register();
            var tc = (TemplateContainer)tcSd.CreateInstance();
            SetField(tcSd, "templateId", "Hud");
            SetField(tcSd, "templateId_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
            tcSd.Deserialize(tc);
            Assert.Equal("Hud", tc.templateId);

            TextInputBaseField<string>.UxmlSerializedData.Register();
            var txtSd = new TestTextUxmlData();
            Assert.Throws<MissingMethodException>(() => txtSd.CallBaseCreate());
            var tf = (TextField)txtSd.CreateInstance();
            SetField(txtSd, "maxLength", 8);
            SetField(txtSd, "maxLength_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
            SetField(txtSd, "isReadOnly", true);
            SetField(txtSd, "isReadOnly_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
            txtSd.Deserialize(tf);
            Assert.Equal(8, tf.maxLength);
            Assert.True(tf.isReadOnly);

            var owner = ScriptableObject.CreateInstance<VisualTreeAsset>();
            try
            {
                using var p1 = Panel.CreateEditorPanel(owner);
                using var p2 = Panel.CreateEditorPanel(owner);
                Assert.Equal(ContextType.Editor, p1.contextType);
                Assert.Same(owner, p1.ownerObject);
                Assert.Same(EventDispatcher.editorDispatcher, p1.dispatcher);
                Assert.Same(p1.dispatcher, p2.dispatcher);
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

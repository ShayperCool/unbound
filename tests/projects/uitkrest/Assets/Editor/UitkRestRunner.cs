using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEditor.UIElements;
using UnityEngine;
using UnityEngine.UIElements;

public static class UitkRestRunner
{
    static readonly StringBuilder s_Out = new StringBuilder();

    static void Emit(string key, object value)
    {
        string text;
        if (value == null) text = "null";
        else if (value is bool b) text = b ? "true" : "false";
        else if (value is float f) text = f.ToString("R", CultureInfo.InvariantCulture);
        else text = value.ToString();
        s_Out.Append("{\"k\":").Append(JsonStr(key)).Append(",\"v\":").Append(JsonStr(text)).Append("}\n");
    }

    static string JsonStr(string s)
    {
        var sb = new StringBuilder(s.Length + 2).Append('"');
        foreach (char c in s)
        {
            if (c == '\\') sb.Append("\\\\");
            else if (c == '"') sb.Append("\\\"");
            else if (c == '\n') sb.Append("\\n");
            else if (c == '\r') sb.Append("\\r");
            else if (c == '\t') sb.Append("\\t");
            else sb.Append(c);
        }
        return sb.Append('"').ToString();
    }

    static string TryEval(Func<object> f)
    {
        try { var r = f(); return r == null ? "null" : r.ToString(); }
        catch (TargetInvocationException tie) { var e = tie.InnerException ?? tie; return "ERR:" + e.GetType().Name; }
        catch (Exception e) { return "ERR:" + e.GetType().Name; }
    }

    public static void Record()
    {
        var dir = Environment.GetEnvironmentVariable("UITK_REST_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        Directory.CreateDirectory(dir);
        int code = 0;
        try
        {
            RecordLayerField();
            RecordTagField();
            RecordUxmlSerializedData();
            RecordPanelCreateEditorPanel();

            s_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            File.WriteAllText(Path.Combine(dir, "values.jsonl"), s_Out.ToString(), new UTF8Encoding(false));
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            code = 1;
        }
        finally
        {
            EditorApplication.Exit(code);
        }
    }

    [InitializeOnLoadMethod]
    static void RunInUnbound()
    {
        if (Type.GetType("Unbound.Runtime.Native, UnityEngine.CoreModule") == null) return;
        var dir = Environment.GetEnvironmentVariable("UITK_REST_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        Record();
    }

    static void RecordLayerField()
    {
        Emit("layer.uss", $"{LayerField.ussClassName}|{LayerField.labelUssClassName}|{LayerField.inputUssClassName}");

        var f0 = new LayerField();
        Emit("layer.def", $"label={f0.label ?? "null"}|val={f0.value}|text={f0.text}|hasUss={f0.ClassListContains(LayerField.ussClassName)}|choices={string.Join(",", f0.choices)}");

        var f1 = new LayerField("MyLayer", 5);
        Emit("layer.ctorLabelVal", $"label={f1.label}|val={f1.value}|text={f1.text}");

        var f2 = new LayerField(4);
        Emit("layer.ctorVal", $"label={f2.label ?? "null"}|val={f2.value}|text={f2.text}");

        // Invalid layer (undefined slot 30) is ignored on value & SetValueWithoutNotify
        var panelType = typeof(VisualElement).Assembly.GetType("UnityEngine.UIElements.Panel");
        var createPanel = panelType?.GetMethod("CreateEditorPanel", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
        var owner = ScriptableObject.CreateInstance<VisualTreeAsset>();
        var panel = (IPanel)createPanel.Invoke(null, new object[] { owner });
        try
        {
            panel.visualTree.Add(f1);
            int notified = 0;
            f1.RegisterValueChangedCallback(_ => notified++);
            f1.value = 30;
            Emit("layer.setInvalid", $"val={f1.value}|text={f1.text}|notified={notified}");
            f1.SetValueWithoutNotify(30);
            Emit("layer.setNoNotifyInvalid", $"val={f1.value}|text={f1.text}");
            f1.value = 1;
            Emit("layer.setValid", $"val={f1.value}|text={f1.text}|notified={notified}");
            f1.SetValueWithoutNotify(2);
            Emit("layer.setNoNotifyValid", $"val={f1.value}|text={f1.text}|notified={notified}");
        }
        finally
        {
            panel?.Dispose();
            UnityEngine.Object.DestroyImmediate(owner);
        }

        // Unsupported format callbacks warn and stay null
        var warnings = new List<string>();
        Application.LogCallback onLog = (cond, _, t) => { if (t == LogType.Warning) warnings.Add(cond); };
        Application.logMessageReceived += onLog;
        try
        {
            f1.formatSelectedValueCallback = x => "fmt:" + x;
            f1.formatListItemCallback = x => "item:" + x;
            Emit("layer.fmtCallbacks", $"sel={f1.formatSelectedValueCallback == null}|item={f1.formatListItemCallback == null}|warns={warnings.Count}|{string.Join(";", warnings)}");
        }
        finally
        {
            Application.logMessageReceived -= onLog;
        }

        // UxmlSerializedData
        var sd = new LayerField.UxmlSerializedData();
        LayerField.UxmlSerializedData.Register();
        var created = sd.CreateInstance();
        Emit("layer.uxml.create", created?.GetType().FullName);
        SetField(sd, "layer", 5);
        SetField(sd, "layer_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
        sd.Deserialize(created);
        Emit("layer.uxml.deser", $"val={((LayerField)created).value}|text={((LayerField)created).text}");
    }

    static void RecordTagField()
    {
        Emit("tag.uss", $"{TagField.ussClassName}|{TagField.labelUssClassName}|{TagField.inputUssClassName}");

        var t0 = new TagField();
        Emit("tag.def", $"label={t0.label ?? "null"}|val={t0.value ?? "null"}|text={t0.text}|hasUss={t0.ClassListContains(TagField.ussClassName)}|hasUntagged={t0.choices.Contains("Untagged")}|hasPlayer={t0.choices.Contains("Player")}");

        var t1 = new TagField("MyTag", "Player");
        Emit("tag.ctorLabelVal", $"label={t1.label}|val={t1.value}|text={t1.text}");

        var tBad = new TagField("BadTag", "NotARealTag");
        Emit("tag.ctorInvalid", $"val={tBad.value ?? "null"}|text={tBad.text}");

        int notified = 0;
        t1.RegisterValueChangedCallback(_ => notified++);
        t1.value = "NoSuchTag";
        Emit("tag.setInvalid", $"val={t1.value}|text={t1.text}|notified={notified}");
        t1.value = "MainCamera";
        Emit("tag.setValid", $"val={t1.value}|text={t1.text}|notified={notified}");
        t1.SetValueWithoutNotify("Respawn");
        Emit("tag.setNoNotifyValid", $"val={t1.value}|text={t1.text}|notified={notified}");

        var warnings = new List<string>();
        Application.LogCallback onLog = (cond, _, t) => { if (t == LogType.Warning) warnings.Add(cond); };
        Application.logMessageReceived += onLog;
        try
        {
            t1.formatSelectedValueCallback = s => "fmt:" + s;
            t1.formatListItemCallback = s => "item:" + s;
            Emit("tag.fmtCallbacks", $"sel={t1.formatSelectedValueCallback == null}|item={t1.formatListItemCallback == null}|warns={warnings.Count}|{string.Join(";", warnings)}");
        }
        finally
        {
            Application.logMessageReceived -= onLog;
        }

        // UxmlSerializedData (including empty overrideValue bypass)
        var sd = new TagField.UxmlSerializedData();
        TagField.UxmlSerializedData.Register();
        var created = sd.CreateInstance();
        Emit("tag.uxml.create", created?.GetType().FullName);
        SetField(sd, "overrideValue", "Player");
        SetField(sd, "overrideValue_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
        sd.Deserialize(created);
        Emit("tag.uxml.deserValid", $"val={((TagField)created).value}|text={((TagField)created).text}");
        SetField(sd, "overrideValue", "");
        sd.Deserialize(created);
        Emit("tag.uxml.deserEmpty", $"val={((TagField)created).value ?? "null"}|text={((TagField)created).text}");
    }

    sealed class ConcreteTextUxmlData : TextInputBaseField<string>.UxmlSerializedData
    {
        public override object CreateInstance() => new TextField();
    }

    static void RecordUxmlSerializedData()
    {
        // Button.UxmlSerializedData
        var btnSd = new Button.UxmlSerializedData();
        Button.UxmlSerializedData.Register();
        var btn = (Button)btnSd.CreateInstance();
        var tex = new Texture2D(4, 4);
        try
        {
            SetField(btnSd, "iconImageReference", tex);
            SetField(btnSd, "iconImageReference_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
            btnSd.Deserialize(btn);
            Emit("uxml.button.icon", btn.iconImage.texture == tex);
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(tex);
        }

        // Foldout.UxmlSerializedData
        var foldSd = new Foldout.UxmlSerializedData();
        Foldout.UxmlSerializedData.Register();
        var fold = (Foldout)foldSd.CreateInstance();
        SetField(foldSd, "text", "Section A");
        SetField(foldSd, "text_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
        SetField(foldSd, "toggleOnLabelClick", false);
        SetField(foldSd, "toggleOnLabelClick_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
        SetField(foldSd, "value", false);
        SetField(foldSd, "value_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
        foldSd.Deserialize(fold);
        Emit("uxml.foldout", $"text={fold.text}|click={fold.toggleOnLabelClick}|val={fold.value}");

        // IMGUIContainer.UxmlSerializedData
        var imguiSd = new IMGUIContainer.UxmlSerializedData();
        var imgui = imguiSd.CreateInstance();
        Emit("uxml.imgui.create", imgui?.GetType().FullName);

        // TemplateContainer.UxmlSerializedData
        var tcSd = new TemplateContainer.UxmlSerializedData();
        TemplateContainer.UxmlSerializedData.Register();
        var tc = (TemplateContainer)tcSd.CreateInstance();
        var vta = ScriptableObject.CreateInstance<VisualTreeAsset>();
        try
        {
            SetField(tcSd, "template", vta);
            SetField(tcSd, "template_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
            SetField(tcSd, "templateId", "MyTpl");
            SetField(tcSd, "templateId_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
            tcSd.Deserialize(tc);
            Emit("uxml.template", $"id={tc.templateId}|sameSrc={tc.templateSource == vta}");
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(vta);
        }

        // TextInputBaseField<T>.UxmlSerializedData
        TextInputBaseField<string>.UxmlSerializedData.Register();
        var txtSd = new ConcreteTextUxmlData();
        var tf = (TextField)txtSd.CreateInstance();
        SetField(txtSd, "maxLength", 12);
        SetField(txtSd, "maxLength_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
        SetField(txtSd, "isPasswordField", true);
        SetField(txtSd, "isPasswordField_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
        SetField(txtSd, "maskChar", '#');
        SetField(txtSd, "maskChar_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
        SetField(txtSd, "isReadOnly", true);
        SetField(txtSd, "isReadOnly_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
        SetField(txtSd, "isDelayed", true);
        SetField(txtSd, "isDelayed_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
        SetField(txtSd, "selectAllOnFocus", false);
        SetField(txtSd, "selectAllOnFocus_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
        SetField(txtSd, "selectAllOnMouseUp", false);
        SetField(txtSd, "selectAllOnMouseUp_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
        SetField(txtSd, "doubleClickSelectsWord", false);
        SetField(txtSd, "doubleClickSelectsWord_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
        SetField(txtSd, "tripleClickSelectsLine", false);
        SetField(txtSd, "tripleClickSelectsLine_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
        SetField(txtSd, "emojiFallbackSupport", false);
        SetField(txtSd, "emojiFallbackSupport_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
        SetField(txtSd, "hideMobileInput", true);
        SetField(txtSd, "hideMobileInput_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
        SetField(txtSd, "keyboardType", TouchScreenKeyboardType.NumberPad);
        SetField(txtSd, "keyboardType_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
        SetField(txtSd, "autoCorrection", true);
        SetField(txtSd, "autoCorrection_UxmlAttributeFlags", UxmlSerializedData.UxmlAttributeFlags.OverriddenInUxml);
        txtSd.Deserialize(tf);
        Emit("uxml.textInput",
            $"max={tf.maxLength}|pwd={tf.isPasswordField}|mask={tf.maskChar}|ro={tf.isReadOnly}|del={tf.isDelayed}|" +
            $"selF={tf.selectAllOnFocus}|selM={tf.selectAllOnMouseUp}|dc={tf.doubleClickSelectsWord}|tc={tf.tripleClickSelectsLine}|" +
            $"emoji={tf.emojiFallbackSupport}|hideMob={tf.hideMobileInput}|kb={tf.keyboardType}|ac={tf.autoCorrection}");

        // Base CreateInstance throws MissingMethodException
        var baseCreate = typeof(TextInputBaseField<string>.UxmlSerializedData).GetMethod("CreateInstance", BindingFlags.Public | BindingFlags.Instance);
        var baseInstMethod = new BaseCreateProbe();
        Emit("uxml.textInput.baseCreate", TryEval(() => baseInstMethod.CallBaseCreate()));
    }

    sealed class BaseCreateProbe : TextInputBaseField<string>.UxmlSerializedData
    {
        public object CallBaseCreate() => base.CreateInstance();
    }

    static void RecordPanelCreateEditorPanel()
    {
        var panelType = typeof(VisualElement).Assembly.GetType("UnityEngine.UIElements.Panel");
        var create = panelType?.GetMethod("CreateEditorPanel", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
        Emit("panel.createEditor.found", create != null);
        if (create != null)
        {
            var owner = ScriptableObject.CreateInstance<VisualTreeAsset>();
            try
            {
                var p1 = (IPanel)create.Invoke(null, new object[] { owner });
                var p2 = (IPanel)create.Invoke(null, new object[] { owner });
                try
                {
                    var ownerProp = panelType.GetProperty("ownerObject", BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance);
                    Emit("panel.createEditor.state",
                        $"ctx={p1.contextType}|hasTree={p1.visualTree != null}|hasDisp={p1.dispatcher != null}|" +
                        $"sameDisp={ReferenceEquals(p1.dispatcher, p2.dispatcher)}|ownerMatch={ReferenceEquals(ownerProp?.GetValue(p1), owner)}");
                }
                finally
                {
                    p1?.Dispose();
                    p2?.Dispose();
                }
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(owner);
            }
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

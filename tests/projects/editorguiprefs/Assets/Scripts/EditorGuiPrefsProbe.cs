using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEngine;

[Icon("Assets/Icons/BaseCustom.png")]
public class ProbeIconBase : MonoBehaviour { }

public class ProbeIconDerived : ProbeIconBase { }

public class ProbeNoIcon : MonoBehaviour { }

public class ProbeGizmoAsset : ScriptableObject { }

public static class EditorGuiPrefsProbe
{
    static readonly StringBuilder s_Rows = new StringBuilder();
    const BindingFlags k_AnyStatic = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Begin()
    {
        var output = Environment.GetEnvironmentVariable("EDITORGUIPREFS_PROBE_OUT");
        if (string.IsNullOrEmpty(output)) return;
        try { Record(); }
        catch (Exception e) { Row("probe.error", e.ToString()); }
        s_Rows.Append("{\"k\":\"complete\",\"v\":true}\n");
        Directory.CreateDirectory(output);
        File.WriteAllText(Path.Combine(output, "values.jsonl"), s_Rows.ToString());
        EditorApplication.Exit(0);
    }

    static void Record()
    {
        RecordEditorPrefs();
        RecordGuiUtilitySimple();
        RecordGuiUtilityContents();
        RecordGuiUtilitySkin();
        RecordGuiUtilityCallbacks();
        RecordGuiUtilityObjects();
    }

    static void RecordEditorPrefs()
    {
        var ep = typeof(EditorPrefs);
        var evt = ep.GetEvent("onValueWasUpdated", k_AnyStatic);
        var sync = ep.GetMethod("Sync", k_AnyStatic);
        var seen = new List<string>();
        Action<string> cb = k => seen.Add(k);
        var del = Delegate.CreateDelegate(evt.EventHandlerType, cb.Target, cb.Method);
        const string keyInt = "unbound_probe_s10_int";
        const string keyFloat = "unbound_probe_s10_float";
        const string keyStr = "unbound_probe_s10_str";
        const string keyBool = "unbound_probe_s10_bool";
        evt.GetAddMethod(true).Invoke(null, new object[] { del });
        try
        {
            EditorPrefs.SetInt(keyInt, 11);
            EditorPrefs.SetInt(keyInt, 11); // repeat same value
            EditorPrefs.SetFloat(keyFloat, 2.5f);
            EditorPrefs.SetString(keyStr, "abc");
            EditorPrefs.SetBool(keyBool, true);
            sync.Invoke(null, null);
            Row("ep.sync.int", EditorPrefs.GetInt(keyInt, -1));
            Row("ep.sync.str", EditorPrefs.GetString(keyStr, ""));
            Row("ep.events.afterSets", string.Join(",", seen));
            int countBeforeDelete = seen.Count;
            EditorPrefs.DeleteKey(keyInt);
            Row("ep.events.deleteDelta", seen.Count - countBeforeDelete);
        }
        finally
        {
            evt.GetRemoveMethod(true).Invoke(null, new object[] { del });
            EditorPrefs.DeleteKey(keyInt);
            EditorPrefs.DeleteKey(keyFloat);
            EditorPrefs.DeleteKey(keyStr);
            EditorPrefs.DeleteKey(keyBool);
        }
    }

    static void RecordGuiUtilitySimple()
    {
        var egu = typeof(EditorGUIUtility);

#pragma warning disable 618
        Row("egu.native", EditorGUIUtility.native);

        var rgb2hsv = egu.GetMethod("RGBToHSV", k_AnyStatic);
        var hsv2rgb3 = egu.GetMethod("HSVToRGB", k_AnyStatic, null, new[] { typeof(float), typeof(float), typeof(float) }, null);
        var hsv2rgb4 = egu.GetMethod("HSVToRGB", k_AnyStatic, null, new[] { typeof(float), typeof(float), typeof(float), typeof(bool) }, null);
        var args1 = new object[] { new Color(1f, 0f, 0f, 1f), 0f, 0f, 0f };
        rgb2hsv.Invoke(null, args1);
        Row("egu.rgb2hsv.red", Fmt3((float)args1[1], (float)args1[2], (float)args1[3]));
        var args2 = new object[] { new Color(0.25f, 0.5f, 0.75f, 1f), 0f, 0f, 0f };
        rgb2hsv.Invoke(null, args2);
        Row("egu.rgb2hsv.mid", Fmt3((float)args2[1], (float)args2[2], (float)args2[3]));
        var c1 = (Color)hsv2rgb3.Invoke(null, new object[] { 0.5f, 1f, 1f });
        Row("egu.hsv2rgb.cyan", Fmt4(c1));
        var c2 = (Color)hsv2rgb4.Invoke(null, new object[] { 0f, 1f, 2f, true });
        Row("egu.hsv2rgb.hdrTrue", Fmt4(c2));
        var c3 = (Color)hsv2rgb4.Invoke(null, new object[] { 0f, 1f, 2f, false });
        Row("egu.hsv2rgb.hdrFalse", Fmt4(c3));

        float savedLabel = EditorGUIUtility.labelWidth;
        float savedField = EditorGUIUtility.fieldWidth;
        try
        {
            EditorGUIUtility.LookLikeControls(180f, 75f);
            Row("egu.look.both", Fmt2(EditorGUIUtility.labelWidth, EditorGUIUtility.fieldWidth));
            EditorGUIUtility.LookLikeControls(210f);
            Row("egu.look.one", Fmt2(EditorGUIUtility.labelWidth, EditorGUIUtility.fieldWidth));
            EditorGUIUtility.LookLikeControls();
            Row("egu.look.zero", Fmt2(EditorGUIUtility.labelWidth, EditorGUIUtility.fieldWidth));
            EditorGUIUtility.LookLikeControls(190f, 80f);
            EditorGUIUtility.LookLikeInspector();
            Row("egu.look.inspector", Fmt2(EditorGUIUtility.labelWidth, EditorGUIUtility.fieldWidth));

            var dragZone = egu.GetMethod("DragZoneRect", k_AnyStatic);
            EditorGUIUtility.labelWidth = 175f;
            var r = new Rect(10f, 20f, 300f, 18f);
            Row("egu.dragZone.true", FmtRect((Rect)dragZone.Invoke(null, new object[] { r, true })));
            Row("egu.dragZone.false", FmtRect((Rect)dragZone.Invoke(null, new object[] { r, false })));
        }
        finally
        {
            EditorGUIUtility.labelWidth = savedLabel;
            EditorGUIUtility.fieldWidth = savedField;
        }
#pragma warning restore 618

        var centered = egu.GetMethod("GetCenteredWindowPosition", k_AnyStatic);
        Row("egu.centered.fits", FmtRect((Rect)centered.Invoke(null, new object[] { new Rect(100f, 50f, 800f, 600f), new Vector2(400f, 300f) })));
        Row("egu.centered.clamped", FmtRect((Rect)centered.Invoke(null, new object[] { new Rect(100f, 50f, 800f, 600f), new Vector2(900f, 700f) })));

        var mainPos = EditorGUIUtility.GetMainWindowPosition();
        Row("egu.mainWin.positive", (mainPos.width > 0f && mainPos.height > 0f).ToString());
        Row("egu.mainWin.rect", FmtRect(mainPos));

        // GetFlowLayoutedRects with fixed-size GUIStyle (font-independent)
        var fixedStyle = new GUIStyle { fixedWidth = 40f, fixedHeight = 16f };
        var flowEmpty = EditorGUIUtility.GetFlowLayoutedRects(new Rect(10f, 20f, 100f, 200f), fixedStyle, 5f, 4f, new List<string>());
        Row("egu.flow.empty", flowEmpty.Count);
        var flow3 = EditorGUIUtility.GetFlowLayoutedRects(new Rect(10f, 20f, 100f, 200f), fixedStyle, 5f, 4f, new List<string> { "A", "B", "C", "D" });
        Row("egu.flow.count", flow3.Count);
        for (int i = 0; i < flow3.Count; i++)
            Row("egu.flow.r" + i, FmtRect(flow3[i]));

        // ComparisonViewMode, leftMarginCoord, gesture EventTypes
        var compProp = egu.GetProperty("comparisonViewMode", k_AnyStatic);
        var compEnum = compProp.PropertyType;
        var origComp = compProp.GetValue(null);
        try
        {
            Row("egu.compMode.init", origComp.ToString());
            compProp.SetValue(null, Enum.Parse(compEnum, "Original"));
            Row("egu.compMode.orig", compProp.GetValue(null).ToString());
            compProp.SetValue(null, Enum.Parse(compEnum, "Modified"));
            Row("egu.compMode.mod", compProp.GetValue(null).ToString());
        }
        finally { compProp.SetValue(null, origComp); }

        var marginProp = egu.GetProperty("leftMarginCoord", k_AnyStatic);
        var origMargin = marginProp.GetValue(null);
        try
        {
            Row("egu.leftMargin.init", Fmt((float)origMargin));
            marginProp.SetValue(null, 42.5f);
            Row("egu.leftMargin.set", Fmt((float)marginProp.GetValue(null)));
        }
        finally { marginProp.SetValue(null, origMargin); }

        Row("egu.gesture.magnify", (int)(EventType)egu.GetProperty("magnifyGestureEventType", k_AnyStatic).GetValue(null));
        Row("egu.gesture.swipe", (int)(EventType)egu.GetProperty("swipeGestureEventType", k_AnyStatic).GetValue(null));
        Row("egu.gesture.rotate", (int)(EventType)egu.GetProperty("rotateGestureEventType", k_AnyStatic).GetValue(null));
    }

    static void RecordGuiUtilityContents()
    {
        var egu = typeof(EditorGUIUtility);
        var textContent = egu.GetMethod("TextContent", k_AnyStatic, null, new[] { typeof(string) }, null);
        var tc1 = (GUIContent)textContent.Invoke(null, new object[] { "Plain" });
        var tc2 = (GUIContent)textContent.Invoke(null, new object[] { "Plain" });
        var tcTip = (GUIContent)textContent.Invoke(null, new object[] { "  Name  |  Tip text  " });
        var tcNull = (GUIContent)textContent.Invoke(null, new object[] { null });
        Row("egu.tc.plain", tc1.text + "|" + (tc1.tooltip ?? "<null>"));
        Row("egu.tc.cached", ReferenceEquals(tc1, tc2));
        Row("egu.tc.tip", tcTip.text + "|" + (tcTip.tooltip ?? "<null>"));
        Row("egu.tc.null", tcNull.text + "|" + (tcNull.tooltip ?? "<null>"));

        var temp1 = egu.GetMethod("TempContent", k_AnyStatic, null, new[] { typeof(string) }, null);
        var temp2 = egu.GetMethod("TempContent", k_AnyStatic, null, new[] { typeof(string), typeof(string) }, null);
        var tempTex = egu.GetMethod("TempContent", k_AnyStatic, null, new[] { typeof(Texture) }, null);
        var tempStrTex = egu.GetMethod("TempContent", k_AnyStatic, null, new[] { typeof(string), typeof(Texture) }, null);
        var tempArr1 = egu.GetMethod("TempContent", k_AnyStatic, null, new[] { typeof(string[]) }, null);
        var tempArr2 = egu.GetMethod("TempContent", k_AnyStatic, null, new[] { typeof(string[]), typeof(string[]) }, null);

        var texA = new Texture2D(2, 2);
        var texB = new Texture2D(2, 2);
        try
        {
            var g1 = (GUIContent)temp1.Invoke(null, new object[] { "hello" });
            var g2 = (GUIContent)temp2.Invoke(null, new object[] { "lbl", "tip" });
            Row("egu.temp.strTip", g2.text + "|" + (g2.tooltip ?? "<null>") + "|" + (g2.image == null));
            Row("egu.temp.sharesText", ReferenceEquals(g1, g2));

            var gTex = (GUIContent)tempTex.Invoke(null, new object[] { texA });
            Row("egu.temp.tex", (gTex.text ?? "<null>") + "|" + (gTex.tooltip ?? "<null>") + "|" + ReferenceEquals(gTex.image, texA));
            Row("egu.temp.distinctImg", !ReferenceEquals(g2, gTex));

            var gStrTex = (GUIContent)tempStrTex.Invoke(null, new object[] { "cap", texB });
            Row("egu.temp.strTex", gStrTex.text + "|" + (gStrTex.tooltip ?? "<null>") + "|" + ReferenceEquals(gStrTex.image, texB));
            Row("egu.temp.distinctStrImg", !ReferenceEquals(gTex, gStrTex));

            var arr1 = (GUIContent[])tempArr1.Invoke(null, new object[] { new[] { "a", "b" } });
            Row("egu.temp.arr1", arr1.Length + ":" + arr1[0].text + "," + arr1[1].text);
            var arr2 = (GUIContent[])tempArr2.Invoke(null, new object[] { new[] { "x", "y" }, new[] { "tx", "ty" } });
            Row("egu.temp.arr2", arr2.Length + ":" + arr2[0].text + "|" + arr2[0].tooltip + "," + arr2[1].text + "|" + arr2[1].tooltip);

            var getBasic = egu.GetMethod("GetBasicTextureStyle", k_AnyStatic);
            var st1 = (GUIStyle)getBasic.Invoke(null, new object[] { texA });
            bool matchA = ReferenceEquals(st1.normal.background, texA);
            var st2 = (GUIStyle)getBasic.Invoke(null, new object[] { texB });
            Row("egu.basicTexStyle", matchA + "|" + ReferenceEquals(st2.normal.background, texB) + "|" + ReferenceEquals(st1, st2));
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(texA);
            UnityEngine.Object.DestroyImmediate(texB);
        }

        var iconPath = egu.GetMethod("GetIconPathFromAttribute", k_AnyStatic);
        Row("egu.iconAttr.base", iconPath.Invoke(null, new object[] { typeof(ProbeIconBase) }) ?? "<null>");
        Row("egu.iconAttr.derived", iconPath.Invoke(null, new object[] { typeof(ProbeIconDerived) }) ?? "<null>");
        Row("egu.iconAttr.none", iconPath.Invoke(null, new object[] { typeof(ProbeNoIcon) }) ?? "<null>");
    }

    static void RecordGuiUtilitySkin()
    {
        var egu = typeof(EditorGUIUtility);
        var ep = typeof(EditorPrefs);
        var skinProp = egu.GetProperty("skinIndex", k_AnyStatic);
        var switchSkin = egu.GetMethod("Internal_SwitchSkin", k_AnyStatic);
        var hyper = egu.GetMethod("GetHyperlinkColorForSkin", k_AnyStatic);
        var evt = ep.GetEvent("onValueWasUpdated", k_AnyStatic);

        var skinEvents = new List<string>();
        Action<string> cb = k => skinEvents.Add(k);
        var del = Delegate.CreateDelegate(evt.EventHandlerType, cb.Target, cb.Method);

        int origSkin = (int)skinProp.GetValue(null);
        bool origHadPref = EditorPrefs.HasKey("UserSkin");
        int origPrefVal = EditorPrefs.GetInt("UserSkin", -999);
        evt.GetAddMethod(true).Invoke(null, new object[] { del });
        try
        {
            skinEvents.Clear();
            skinProp.SetValue(null, 0);
            Row("egu.skin.light", (int)skinProp.GetValue(null) + "|" + EditorGUIUtility.isProSkin + "|" + hyper.Invoke(null, null) + "|" + EditorPrefs.GetInt("UserSkin", -999) + "|" + string.Join(",", skinEvents));

            skinEvents.Clear();
            switchSkin.Invoke(null, null);
            Row("egu.skin.afterSwitch1", (int)skinProp.GetValue(null) + "|" + EditorGUIUtility.isProSkin + "|" + hyper.Invoke(null, null) + "|" + EditorPrefs.GetInt("UserSkin", -999) + "|" + string.Join(",", skinEvents));

            skinEvents.Clear();
            EditorPrefs.SetInt("UserSkin", 0);
            Row("egu.skin.afterPrefSet0", (int)skinProp.GetValue(null) + "|" + EditorGUIUtility.isProSkin + "|" + EditorPrefs.GetInt("UserSkin", -999) + "|" + string.Join(",", skinEvents));

            skinEvents.Clear();
            switchSkin.Invoke(null, null);
            Row("egu.skin.afterSwitch2", (int)skinProp.GetValue(null) + "|" + EditorGUIUtility.isProSkin + "|" + hyper.Invoke(null, null) + "|" + EditorPrefs.GetInt("UserSkin", -999) + "|" + string.Join(",", skinEvents));
        }
        finally
        {
            evt.GetRemoveMethod(true).Invoke(null, new object[] { del });
            skinProp.SetValue(null, origSkin);
            if (!origHadPref) EditorPrefs.DeleteKey("UserSkin");
            else if (origPrefVal != origSkin) EditorPrefs.SetInt("UserSkin", origPrefVal);
        }
    }

    static void RecordGuiUtilityCallbacks()
    {
        var egu = typeof(EditorGUIUtility);
        var beginCb = egu.GetMethod("BeginPropertyCallback", k_AnyStatic);
        var beginEvt = egu.GetEvent("beginProperty", k_AnyStatic);
        var ctxEvt = egu.GetEvent("contextualPropertyMenu", k_AnyStatic);
        var ctxCb = egu.GetMethod("ContextualPropertyMenuCallback", k_AnyStatic);

        string beginSeen = "<none>";
        Action<Rect, SerializedProperty> beginHandler = (r, p) => beginSeen = FmtRect(r) + "|" + (p == null);
        beginEvt.GetAddMethod(true).Invoke(null, new object[] { beginHandler });
        try
        {
            beginCb.Invoke(null, new object[] { new Rect(1, 2, 3, 4), null });
            Row("egu.beginProp", beginSeen);
        }
        finally
        {
            beginEvt.GetRemoveMethod(true).Invoke(null, new object[] { beginHandler });
        }

        int ctxCount = 0;
        int itemsAtInvokeEmpty = -1;
        int itemsAtInvokeNonEmpty = -1;
        Action<GenericMenu, SerializedProperty> ctxHandler = (gm, p) =>
        {
            ctxCount++;
            if (ctxCount == 1) itemsAtInvokeEmpty = gm.GetItemCount();
            else itemsAtInvokeNonEmpty = gm.GetItemCount();
        };
        ctxEvt.GetAddMethod(true).Invoke(null, new object[] { ctxHandler });
        try
        {
            var emptyMenu = new GenericMenu();
            ctxCb.Invoke(null, new object[] { emptyMenu, null });
            var nonEmptyMenu = new GenericMenu();
            nonEmptyMenu.AddItem(new GUIContent("One"), false, () => { });
            ctxCb.Invoke(null, new object[] { nonEmptyMenu, null });
            Row("egu.ctxMenu", ctxCount + "|" + itemsAtInvokeEmpty + "|" + itemsAtInvokeNonEmpty);
        }
        finally
        {
            ctxEvt.GetRemoveMethod(true).Invoke(null, new object[] { ctxHandler });
        }
    }

    static void RecordGuiUtilityObjects()
    {
        var egu = typeof(EditorGUIUtility);
        var getNameInfo = egu.GetMethod("GetObjectNameWithInfo", k_AnyStatic);

        var go = new GameObject("ProbeObj");
        var cam = go.AddComponent<Camera>();
        var meshRenderer = go.AddComponent<MeshRenderer>();
        var noIconComp = go.AddComponent<ProbeNoIcon>();
        var so = ScriptableObject.CreateInstance<ProbeGizmoAsset>();
        so.name = "MyAsset";
        var guiSkin = ScriptableObject.CreateInstance<GUISkin>();
        guiSkin.name = "MySkin";
        var mat = new Material(Shader.Find("Hidden/InternalErrorShader")) { name = "MyMat" };
        var tex = new Texture2D(2, 2) { name = "MyTex" };
        var destroyedGo = new GameObject("GoneObj");
        UnityEngine.Object.DestroyImmediate(destroyedGo);
        try
        {
            Row("egu.nameInfo.null", Catch(() => getNameInfo.Invoke(null, new object[] { null })));
            Row("egu.nameInfo.destroyed", Catch(() => getNameInfo.Invoke(null, new object[] { destroyedGo })));
            Row("egu.nameInfo.go", Catch(() => getNameInfo.Invoke(null, new object[] { go })));
            Row("egu.nameInfo.transform", Catch(() => getNameInfo.Invoke(null, new object[] { go.transform })));
            Row("egu.nameInfo.cam", Catch(() => getNameInfo.Invoke(null, new object[] { cam })));
            Row("egu.nameInfo.meshRenderer", Catch(() => getNameInfo.Invoke(null, new object[] { meshRenderer })));
            Row("egu.nameInfo.mono", Catch(() => getNameInfo.Invoke(null, new object[] { noIconComp })));
            Row("egu.nameInfo.so", Catch(() => getNameInfo.Invoke(null, new object[] { so })));
            Row("egu.nameInfo.guiSkin", Catch(() => getNameInfo.Invoke(null, new object[] { guiSkin })));
            Row("egu.nameInfo.mat", Catch(() => getNameInfo.Invoke(null, new object[] { mat })));
            Row("egu.nameInfo.tex", Catch(() => getNameInfo.Invoke(null, new object[] { tex })));
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(go);
            UnityEngine.Object.DestroyImmediate(so);
            UnityEngine.Object.DestroyImmediate(guiSkin);
            UnityEngine.Object.DestroyImmediate(mat);
            UnityEngine.Object.DestroyImmediate(tex);
        }
    }

    static string Catch(Func<object> fn)
    {
        try { var v = fn(); return "ok:" + (v == null ? "<null>" : v.ToString()); }
        catch (TargetInvocationException tie) { return "ex:" + (tie.InnerException ?? tie).GetType().Name; }
        catch (Exception e) { return "ex:" + e.GetType().Name; }
    }

    static string Fmt(float f) => f.ToString("0.###", CultureInfo.InvariantCulture);
    static string Fmt2(float a, float b) => Fmt(a) + "," + Fmt(b);
    static string Fmt3(float a, float b, float c) => Fmt(a) + "," + Fmt(b) + "," + Fmt(c);
    static string Fmt4(Color c) => Fmt(c.r) + "," + Fmt(c.g) + "," + Fmt(c.b) + "," + Fmt(c.a);
    static string FmtRect(Rect r) => Fmt(r.x) + "," + Fmt(r.y) + "," + Fmt(r.width) + "," + Fmt(r.height);

    static void Row(string key, object value)
    {
        s_Rows.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":\"")
            .Append(Escape(value?.ToString() ?? "<null>")).Append("\"}\n");
    }

    static string Escape(string s) => s
        .Replace("\\", "\\\\")
        .Replace("\"", "\\\"")
        .Replace("\b", "\\b")
        .Replace("\f", "\\f")
        .Replace("\n", "\\n")
        .Replace("\r", "\\r")
        .Replace("\t", "\\t");
}

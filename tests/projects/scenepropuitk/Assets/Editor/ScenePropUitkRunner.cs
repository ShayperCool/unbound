using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Playables;
using UnityEngine.SceneManagement;
using UnityEngine.UIElements;
using Object = UnityEngine.Object;

public sealed class ExposedHolder : ScriptableObject
{
    public ExposedReference<GameObject> goRef;
    public ExposedReference<Transform> trRef;
    public int plainInt = 7;
    public GameObject plainObj;
}

public static class ScenePropUitkRunner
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

    static string SceneNames()
    {
        var list = new List<string>();
        for (int i = 0; i < SceneManager.sceneCount; i++)
        {
            var s = SceneManager.GetSceneAt(i);
            list.Add(s.name + (s.isLoaded ? "" : "(u)"));
        }
        return string.Join(",", list);
    }

    public static void Record()
    {
        var dir = Environment.GetEnvironmentVariable("SCENE_PROP_UITK_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        Directory.CreateDirectory(dir);
        int code = 0;
        try
        {
            RecordSceneOrdering();
            RecordExposedReference();
            RecordVisualElementHelpers();
            RecordDropdownOptionListItem();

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
        // Unbound runs in Play mode via --headless; only auto-run when not invoked by Editor -executeMethod.
        if (Application.isBatchMode) return;
        var dir = Environment.GetEnvironmentVariable("SCENE_PROP_UITK_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        Record();
    }

    static void RecordSceneOrdering()
    {
        var sA = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        EditorSceneManager.SaveScene(sA, "Assets/Scenes/OrderA.unity");
        var sB = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        EditorSceneManager.SaveScene(sB, "Assets/Scenes/OrderB.unity");
        var sC = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        EditorSceneManager.SaveScene(sC, "Assets/Scenes/OrderC.unity");
        var sD = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        EditorSceneManager.SaveScene(sD, "Assets/Scenes/OrderD.unity");

        var a = EditorSceneManager.OpenScene("Assets/Scenes/OrderA.unity", OpenSceneMode.Single);
        #pragma warning disable 618
        Emit("esm.loadedCount.1", EditorSceneManager.loadedSceneCount);
        var b = EditorSceneManager.OpenScene("Assets/Scenes/OrderB.unity", OpenSceneMode.Additive);
        var c = EditorSceneManager.OpenScene("Assets/Scenes/OrderC.unity", OpenSceneMode.Additive);
        Emit("esm.loadedCount.3", EditorSceneManager.loadedSceneCount);
        var d = EditorSceneManager.OpenScene("Assets/Scenes/OrderD.unity", OpenSceneMode.AdditiveWithoutLoading);
        Emit("esm.loadedCount.3plus1u", EditorSceneManager.loadedSceneCount);
        Emit("esm.sceneCount.3plus1u", SceneManager.sceneCount);
        #pragma warning restore 618

        SceneManager.SetActiveScene(b);
        Emit("esm.order.init", SceneNames() + "|active=" + SceneManager.GetActiveScene().name);

        EditorSceneManager.MoveSceneBefore(c, a);
        Emit("esm.order.cBeforeA", SceneNames() + "|active=" + SceneManager.GetActiveScene().name);

        EditorSceneManager.MoveSceneAfter(c, a);
        Emit("esm.order.cAfterA", SceneNames() + "|active=" + SceneManager.GetActiveScene().name);

        EditorSceneManager.MoveSceneBefore(a, c);
        Emit("esm.order.aBeforeC", SceneNames() + "|active=" + SceneManager.GetActiveScene().name);

        EditorSceneManager.MoveSceneAfter(a, d);
        Emit("esm.order.aAfterD", SceneNames() + "|active=" + SceneManager.GetActiveScene().name);

        EditorSceneManager.MoveSceneBefore(d, c);
        Emit("esm.order.dBeforeC", SceneNames() + "|active=" + SceneManager.GetActiveScene().name);

        Emit("esm.move.sameBefore", TryEval(() => { EditorSceneManager.MoveSceneBefore(a, a); return SceneNames(); }));
        Emit("esm.move.sameAfter", TryEval(() => { EditorSceneManager.MoveSceneAfter(a, a); return SceneNames(); }));
        Emit("esm.move.invalidSrcBefore", TryEval(() => { EditorSceneManager.MoveSceneBefore(default, a); return SceneNames(); }));
        Emit("esm.move.invalidDstBefore", TryEval(() => { EditorSceneManager.MoveSceneBefore(a, default); return SceneNames(); }));
        Emit("esm.move.invalidSrcAfter", TryEval(() => { EditorSceneManager.MoveSceneAfter(default, a); return SceneNames(); }));
        Emit("esm.move.invalidDstAfter", TryEval(() => { EditorSceneManager.MoveSceneAfter(a, default); return SceneNames(); }));

        // Duplicate AdditiveWithoutLoading, Additive on an unloaded scene, missing-path callbacks, and RestoreSceneManagerSetup with unloaded scene
        var cbEvents = new List<string>();
        EditorSceneManager.SceneOpeningCallback onOpening = (p, m) => cbEvents.Add("opening:" + Path.GetFileNameWithoutExtension(p) + ":" + m);
        EditorSceneManager.SceneOpenedCallback onOpened = (sc, m) => cbEvents.Add("opened:" + sc.name + ":" + m);
        EditorSceneManager.sceneOpening += onOpening;
        EditorSceneManager.sceneOpened += onOpened;
        try
        {
            cbEvents.Clear();
            var dDup = EditorSceneManager.OpenScene("Assets/Scenes/OrderD.unity", OpenSceneMode.AdditiveWithoutLoading);
            Emit("esm.unloaded.dup", $"{dDup.handle == d.handle}|loaded={dDup.isLoaded}|scenes={SceneNames()}|cb={string.Join(";", cbEvents)}");

            cbEvents.Clear();
            var missingRes = TryEval(() => EditorSceneManager.OpenScene("Assets/Scenes/DoesNotExist.unity", OpenSceneMode.AdditiveWithoutLoading));
            Emit("esm.unloaded.missing", $"{missingRes}|cb={string.Join(";", cbEvents)}");

            cbEvents.Clear();
            var nonSceneRes = TryEval(() => EditorSceneManager.OpenScene("Assets/Resources/ProbeStyles.uss", OpenSceneMode.AdditiveWithoutLoading));
            Emit("esm.unloaded.nonScene", $"{nonSceneRes}|cb={string.Join(";", cbEvents)}");

            cbEvents.Clear();
            var folderRes = TryEval(() => EditorSceneManager.OpenScene("Assets", OpenSceneMode.AdditiveWithoutLoading));
            Emit("esm.unloaded.folder", $"{folderRes}|cb={string.Join(";", cbEvents)}");

            cbEvents.Clear();
            var dLoaded = EditorSceneManager.OpenScene("Assets/Scenes/OrderD.unity", OpenSceneMode.Additive);
            Emit("esm.unloaded.loadInPlace", $"{dLoaded.handle == d.handle}|loaded={dLoaded.isLoaded}|scenes={SceneNames()}|cb={string.Join(";", cbEvents)}");
        }
        finally
        {
            EditorSceneManager.sceneOpening -= onOpening;
            EditorSceneManager.sceneOpened -= onOpened;
        }

        // Unloaded scene at index 0 + CloseScene on last loaded scene + RestoreSceneManagerSetup
        var sOnly = EditorSceneManager.OpenScene("Assets/Scenes/OrderA.unity", OpenSceneMode.Single);
        var sUnl = EditorSceneManager.OpenScene("Assets/Scenes/OrderD.unity", OpenSceneMode.AdditiveWithoutLoading);
        EditorSceneManager.MoveSceneBefore(sUnl, sOnly);
        bool markUnl = EditorSceneManager.MarkSceneDirty(sUnl);
        Emit("esm.unloaded.markDirty", $"{markUnl}|dirty={sUnl.isDirty}");
        EditorSceneManager.MarkAllScenesDirty();
        Emit("esm.unloaded.markAllDirty", $"unl={sUnl.isDirty}|loaded={sOnly.isDirty}");
        bool closedLast = EditorSceneManager.CloseScene(sOnly, true);
        Emit("esm.unloaded.closeLastLoaded", $"{closedLast}|active={SceneManager.GetActiveScene().name}|activeLoaded={SceneManager.GetActiveScene().isLoaded}|scenes={SceneNames()}");
        var setup = EditorSceneManager.GetSceneManagerSetup();
        EditorSceneManager.RestoreSceneManagerSetup(setup);
        Emit("esm.unloaded.restoreSetup", $"{SceneNames()}|active={SceneManager.GetActiveScene().name}");
    }

    static void RecordExposedReference()
    {
        var dirGo = new GameObject("Director");
        var director = dirGo.AddComponent<PlayableDirector>();
        var target1 = new GameObject("Target1");
        var target2 = new GameObject("Target2");
        var defaultGo = new GameObject("DefaultGo");
        var holder = ScriptableObject.CreateInstance<ExposedHolder>();
        holder.name = "Holder";

        // With PlayableDirector context
        var so = new SerializedObject(holder, director);
        var goProp = so.FindProperty("goRef");
        var trProp = so.FindProperty("trRef");
        Emit("sp.exp.type", goProp.propertyType.ToString());
        Emit("sp.exp.initialVal", goProp.exposedReferenceValue == null ? "null" : goProp.exposedReferenceValue.name);
        Emit("sp.exp.initialName", goProp.FindPropertyRelative("exposedName").stringValue ?? "<null>");

        goProp.exposedReferenceValue = target1;
        so.ApplyModifiedPropertiesWithoutUndo();
        so.Update();
        var name1 = goProp.FindPropertyRelative("exposedName").stringValue;
        var resolved1 = director.GetReferenceValue(new PropertyName(name1), out bool valid1);
        Emit("sp.exp.set1.val", goProp.exposedReferenceValue?.name ?? "null");
        Emit("sp.exp.set1.hasName", !string.IsNullOrEmpty(name1));
        Emit("sp.exp.set1.dirValid", valid1);
        Emit("sp.exp.set1.dirVal", resolved1?.name ?? "null");

        goProp.exposedReferenceValue = target2;
        so.ApplyModifiedPropertiesWithoutUndo();
        so.Update();
        var name2 = goProp.FindPropertyRelative("exposedName").stringValue;
        var resolved2 = director.GetReferenceValue(new PropertyName(name2), out bool valid2);
        Emit("sp.exp.set2.val", goProp.exposedReferenceValue?.name ?? "null");
        Emit("sp.exp.set2.sameName", name1 == name2);
        Emit("sp.exp.set2.dirValid", valid2);
        Emit("sp.exp.set2.dirVal", resolved2?.name ?? "null");

        goProp.exposedReferenceValue = null;
        so.ApplyModifiedPropertiesWithoutUndo();
        so.Update();
        var name3 = goProp.FindPropertyRelative("exposedName").stringValue;
        var resolved3 = director.GetReferenceValue(new PropertyName(name3), out bool valid3);
        Emit("sp.exp.setNull.val", goProp.exposedReferenceValue?.name ?? "null");
        Emit("sp.exp.setNull.sameName", name2 == name3);
        Emit("sp.exp.setNull.dirValid", valid3);
        Emit("sp.exp.setNull.dirVal", resolved3?.name ?? "null");

        // Typed Transform exposed reference
        trProp.exposedReferenceValue = target1.transform;
        so.ApplyModifiedPropertiesWithoutUndo();
        so.Update();
        Emit("sp.exp.tr.val", trProp.exposedReferenceValue?.name ?? "null");
        Emit("sp.exp.tr.type", trProp.exposedReferenceValue?.GetType().Name ?? "null");

        // Incompatible type assigned to ExposedReference<Transform> (Unity's setter does not type-check)
        Emit("sp.exp.wrongType", TryEval(() =>
        {
            trProp.exposedReferenceValue = holder;
            so.ApplyModifiedPropertiesWithoutUndo();
            so.Update();
            return (trProp.exposedReferenceValue?.name ?? "null") + ":" + (trProp.exposedReferenceValue?.GetType().Name ?? "null");
        }));

        // boxedValue on ExposedReference<T> and PropertyName
        goProp.exposedReferenceValue = target1;
        so.ApplyModifiedPropertiesWithoutUndo();
        so.Update();
        var boxedExp = goProp.boxedValue;
        Emit("sp.exp.boxedGet", (boxedExp as Object)?.name ?? "<notObj>");
        goProp.boxedValue = target2;
        so.ApplyModifiedPropertiesWithoutUndo();
        so.Update();
        Emit("sp.exp.boxedSet", goProp.exposedReferenceValue?.name ?? "null");
        goProp.boxedValue = null;
        so.ApplyModifiedPropertiesWithoutUndo();
        so.Update();
        Emit("sp.exp.boxedSetNull", goProp.exposedReferenceValue?.name ?? "null");
        var expNameProp = goProp.FindPropertyRelative("exposedName");
        Emit("sp.exp.nameBoxedType", expNameProp.boxedValue?.GetType().Name ?? "null");
        expNameProp.boxedValue = "custom-boxed-name";
        Emit("sp.exp.nameBoxedSet", expNameProp.stringValue);
        Emit("sp.exp.boxedWrongType", TryEval(() => { goProp.boxedValue = "not-an-object"; return "ok"; }));
        Emit("sp.exp.nameBoxedWrongType", TryEval(() => { expNameProp.boxedValue = 123; return "ok"; }));

        // DefaultValue fallback when context has no entry
        holder.goRef.defaultValue = defaultGo;
        holder.goRef.exposedName = new PropertyName("unregistered-key");
        so.Update();
        Emit("sp.exp.defaultFallback", goProp.exposedReferenceValue?.name ?? "null");

        // Without context (context == null): setter applies immediately in Unity
        var soNoCtx = new SerializedObject(holder);
        var noCtxProp = soNoCtx.FindProperty("goRef");
        Emit("sp.exp.noCtx.get", noCtxProp.exposedReferenceValue?.name ?? "null");
        Emit("sp.exp.noCtx.setImmediate", TryEval(() =>
        {
            noCtxProp.exposedReferenceValue = target1;
            return $"{holder.goRef.defaultValue?.name ?? "null"}|dirty={soNoCtx.hasModifiedProperties}";
        }));
        Emit("sp.exp.noCtx.set", TryEval(() =>
        {
            soNoCtx.Update();
            return noCtxProp.exposedReferenceValue?.name ?? "null";
        }));

        // Non-ExposedReference property
        var intProp = so.FindProperty("plainInt");
        Emit("sp.exp.onInt.get", TryEval(() => intProp.exposedReferenceValue));
        Emit("sp.exp.onInt.set", TryEval(() => { intProp.exposedReferenceValue = target1; return "ok"; }));

        Object.DestroyImmediate(holder);
        Object.DestroyImmediate(defaultGo);
        Object.DestroyImmediate(target2);
        Object.DestroyImmediate(target1);
        Object.DestroyImmediate(dirGo);
    }

    static void RecordVisualElementHelpers()
    {
        var bf = BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public;
        var getRoot = typeof(VisualElement).GetMethod("GetRoot", bf);
        var setSize = typeof(VisualElement).GetMethod("SetSize", bf);
        var addPath = typeof(VisualElement).GetMethod("AddStyleSheetPath", bf);
        var hasPath = typeof(VisualElement).GetMethod("HasStyleSheetPath", bf);
        var remPath = typeof(VisualElement).GetMethod("RemoveStyleSheetPath", bf);

        var root = new VisualElement { name = "Root" };
        var mid = new VisualElement { name = "Mid" };
        var leaf = new VisualElement { name = "Leaf" };
        root.Add(mid);
        mid.Add(leaf);
        Emit("ve.getRoot.self", ((VisualElement)getRoot.Invoke(root, null)).name);
        Emit("ve.getRoot.leaf", ((VisualElement)getRoot.Invoke(leaf, null)).name);

        var sv = new ScrollView { name = "SV" };
        var svChild = new VisualElement { name = "SVChild" };
        sv.Add(svChild);
        Emit("ve.getRoot.scrollView", ((VisualElement)getRoot.Invoke(svChild, null)).name);

        var sized = new VisualElement();
        setSize.Invoke(sized, new object[] { new Vector2(120f, 45f) });
        Emit("ve.setSize.w", sized.style.width.value.value);
        Emit("ve.setSize.wUnit", sized.style.width.value.unit.ToString());
        Emit("ve.setSize.h", sized.style.height.value.value);
        Emit("ve.setSize.hUnit", sized.style.height.value.unit.ToString());
        Emit("ve.setSize.layoutW", sized.layout.width);
        Emit("ve.setSize.layoutH", sized.layout.height);

        var styled = new VisualElement();
        var logs = new List<string>();
        Application.LogCallback onLog = (cond, _, type) => logs.Add(type + ":" + cond);
        Application.logMessageReceived += onLog;
        try
        {
            Emit("ve.ss.hasBefore", (bool)hasPath.Invoke(styled, new object[] { "ProbeStyles" }));
            addPath.Invoke(styled, new object[] { "ProbeStyles" });
            Emit("ve.ss.hasAfterAdd", (bool)hasPath.Invoke(styled, new object[] { "ProbeStyles" }));
            Emit("ve.ss.countAfterAdd", styled.styleSheets.count);
            addPath.Invoke(styled, new object[] { "ProbeStyles" });
            Emit("ve.ss.countAfterDup", styled.styleSheets.count);
            remPath.Invoke(styled, new object[] { "ProbeStyles" });
            Emit("ve.ss.hasAfterRem", (bool)hasPath.Invoke(styled, new object[] { "ProbeStyles" }));
            Emit("ve.ss.countAfterRem", styled.styleSheets.count);

            // Direct styleSheets.Add interop with HasStyleSheetPath / RemoveStyleSheetPath
            var directSheet = Resources.Load<StyleSheet>("ProbeStyles");
            styled.styleSheets.Add(directSheet);
            Emit("ve.ss.directHas", (bool)hasPath.Invoke(styled, new object[] { "ProbeStyles" }));
            remPath.Invoke(styled, new object[] { "ProbeStyles" });
            Emit("ve.ss.directRemCount", styled.styleSheets.count);

            logs.Clear();
            addPath.Invoke(styled, new object[] { "MissingStyleSheetPath" });
            Emit("ve.ss.hasMissing", (bool)hasPath.Invoke(styled, new object[] { "MissingStyleSheetPath" }));
            Emit("ve.ss.countMissing", styled.styleSheets.count);
            remPath.Invoke(styled, new object[] { "MissingStyleSheetPath" });
            Emit("ve.ss.remMissingOk", true);
            Emit("ve.ss.missingLogs", string.Join(";", logs));

            logs.Clear();
            addPath.Invoke(styled, new object[] { "instanceId:-12345" });
            Emit("ve.ss.instanceIdLogs", string.Join(";", logs));
        }
        finally
        {
            Application.logMessageReceived -= onLog;
        }
    }

    static void RecordDropdownOptionListItem()
    {
        var t = typeof(Editor).Assembly.GetType("UnityEditor.UIElements.DropdownOptionListItem");
        Emit("ddoli.type", t != null);
        if (t == null) return;

        var d0 = (BindableElement)Activator.CreateInstance(t);
        Emit("ddoli.def.classes", string.Join(",", d0.GetClasses()));
        Emit("ddoli.def.childCount", d0.childCount);
        Emit("ddoli.def.children", DescribeChildren(d0));

        var d1 = (BindableElement)Activator.CreateInstance(t, "myText", "myImage");
        Emit("ddoli.args.classes", string.Join(",", d1.GetClasses()));
        Emit("ddoli.args.childCount", d1.childCount);
        Emit("ddoli.args.children", DescribeChildren(d1));

        var d2 = (BindableElement)Activator.CreateInstance(t, "", null);
        Emit("ddoli.empty.childCount", d2.childCount);
        Emit("ddoli.empty.children", DescribeChildren(d2));

        var uxmlType = t.GetNestedType("UxmlSerializedData", BindingFlags.Public | BindingFlags.NonPublic);
        Emit("ddoli.uxml.found", uxmlType != null);
        if (uxmlType != null)
        {
            var uxml = Activator.CreateInstance(uxmlType);
            var created = uxmlType.GetMethod("CreateInstance").Invoke(uxml, null);
            Emit("ddoli.uxml.createdType", created?.GetType().FullName ?? "null");
        }
    }

    static string DescribeChildren(VisualElement parent)
    {
        var parts = new List<string>();
        for (int i = 0; i < parent.childCount; i++)
        {
            var c = parent[i];
            var bp = (c as IBindable)?.bindingPath ?? "<none>";
            parts.Add($"{c.GetType().Name}[name={c.name},cls={string.Join(".", c.GetClasses())},bp={bp}]");
        }
        return string.Join(";", parts);
    }
}

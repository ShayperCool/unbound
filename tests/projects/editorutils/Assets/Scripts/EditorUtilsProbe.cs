using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEngine;
using UnityEngine.AI;

public class EditorUtilsAsset : ScriptableObject
{
    public int value = 1;
}

public class EditorUtilsComponent : MonoBehaviour { }

/// <summary>
/// Records UnityEditor.ArrayUtility, UnityEditor.GameObjectUtility, and UnityEditor.ObjectNames
/// behaviour against the Unity 6000.0.71f1 Editor.
/// </summary>
public static class EditorUtilsProbe
{
    static readonly StringBuilder s_Rows = new StringBuilder();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Begin()
    {
        var output = Environment.GetEnvironmentVariable("EDITORUTILS_PROBE_OUT");
        if (string.IsNullOrEmpty(output)) return;
        try { Record(); }
        catch (Exception e) { Row("fatal", e.GetType().Name + ": " + e.Message); }
        s_Rows.Append("{\"k\":\"complete\",\"v\":true}\n");
        Directory.CreateDirectory(output);
        File.WriteAllText(Path.Combine(output, "values.jsonl"), s_Rows.ToString());
        EditorApplication.Exit(0);
    }

    static void Record()
    {
        RecordArrayUtility();
        RecordGameObjectUtility();
        RecordObjectNames();
    }

    static void RecordArrayUtility()
    {
        // Add
        int[] nums = Array.Empty<int>();
        ArrayUtility.Add(ref nums, 10);
        ArrayUtility.Add(ref nums, 20);
        Row("array.add.ints", Fmt(nums));
        string[] strs = new[] { "a" };
        ArrayUtility.Add(ref strs, null);
        Row("array.add.nullItem", Fmt(strs));
        Row("array.add.nullArr", Try(() => { int[] a = null; ArrayUtility.Add(ref a, 1); return "ok"; }));

        // AddRange
        int[] r = new[] { 1, 2 };
        ArrayUtility.AddRange(ref r, new[] { 3, 4 });
        Row("array.addRange.basic", Fmt(r));
        ArrayUtility.AddRange(ref r, Array.Empty<int>());
        Row("array.addRange.empty", Fmt(r));
        Row("array.addRange.nullArr", Try(() => { int[] a = null; ArrayUtility.AddRange(ref a, new[] { 1 }); return "ok"; }));
        Row("array.addRange.nullItems", Try(() => { int[] a = new[] { 1 }; ArrayUtility.AddRange(ref a, null); return "ok"; }));

        // Insert
        string[] ins = new[] { "a", "c" };
        ArrayUtility.Insert(ref ins, 1, "b");
        ArrayUtility.Insert(ref ins, 0, "start");
        ArrayUtility.Insert(ref ins, ins.Length, "end");
        ArrayUtility.Insert(ref ins, 2, null);
        Row("array.insert.basic", Fmt(ins));
        int[] insInt = new[] { 1, 3 };
        ArrayUtility.Insert(ref insInt, 1, 2);
        Row("array.insert.int", Fmt(insInt));
        Row("array.insert.neg", Try(() => { var a = new[] { 1 }; ArrayUtility.Insert(ref a, -1, 0); return "ok"; }));
        Row("array.insert.oob", Try(() => { var a = new[] { 1 }; ArrayUtility.Insert(ref a, 2, 0); return "ok"; }));
        Row("array.insert.nullArr", Try(() => { int[] a = null; ArrayUtility.Insert(ref a, 0, 1); return "ok"; }));

        // Remove / RemoveAt
        string[] rem = new[] { "a", "b", "a", null, "c" };
        ArrayUtility.Remove(ref rem, "a");
        Row("array.remove.firstDup", Fmt(rem));
        ArrayUtility.Remove(ref rem, null);
        Row("array.remove.nullItem", Fmt(rem));
        ArrayUtility.Remove(ref rem, "missing");
        Row("array.remove.missing", Fmt(rem));
        Row("array.remove.nullArr", Try(() => { string[] a = null; ArrayUtility.Remove(ref a, "x"); return "ok"; }));

        int[] ra = new[] { 10, 20, 30 };
        ArrayUtility.RemoveAt(ref ra, 1);
        Row("array.removeAt.mid", Fmt(ra));
        Row("array.removeAt.neg", Try(() => { var a = new[] { 1 }; ArrayUtility.RemoveAt(ref a, -1); return "ok"; }));
        Row("array.removeAt.oob", Try(() => { var a = new[] { 1 }; ArrayUtility.RemoveAt(ref a, 1); return "ok"; }));
        Row("array.removeAt.nullArr", Try(() => { int[] a = null; ArrayUtility.RemoveAt(ref a, 0); return "ok"; }));

        // Clear (verify old backing array elements are cleared too)
        string[] orig = new[] { "x", "y" };
        string[] cl = orig;
        ArrayUtility.Clear(ref cl);
        Row("array.clear.result", cl.Length + "|" + (orig[0] == null) + "|" + (orig[1] == null));
        Row("array.clear.nullArr", Try(() => { int[] a = null; ArrayUtility.Clear(ref a); return "ok"; }));

        // ArrayEquals & ArrayReferenceEquals
        string s1 = new string(new[] { 'a', 'b' });
        string s2 = new string(new[] { 'a', 'b' });
        Row("array.equals.bothNull", ArrayUtility.ArrayEquals<string>(null, null).ToString());
        Row("array.equals.oneNull", ArrayUtility.ArrayEquals(new[] { "a" }, null) + "|" + ArrayUtility.ArrayEquals(null, new[] { "a" }));
        Row("array.equals.diffLen", ArrayUtility.ArrayEquals(new[] { "a" }, new[] { "a", "b" }).ToString());
        Row("array.equals.distinctEqual", ArrayUtility.ArrayEquals(new[] { s1 }, new[] { s2 }).ToString());
        Row("array.equals.diffVal", ArrayUtility.ArrayEquals(new[] { "a" }, new[] { "b" }).ToString());
        Row("array.equals.nullElemLhs", Try(() => ArrayUtility.ArrayEquals(new string[] { null }, new string[] { null }).ToString()));
        Row("array.equals.nullElemRhs", Try(() => ArrayUtility.ArrayEquals(new[] { "a" }, new string[] { null }).ToString()));

        Row("array.refEquals.bothNull", ArrayUtility.ArrayReferenceEquals<string>(null, null).ToString());
        Row("array.refEquals.oneNull", ArrayUtility.ArrayReferenceEquals(new[] { "a" }, null) + "|" + ArrayUtility.ArrayReferenceEquals(null, new[] { "a" }));
        Row("array.refEquals.diffLen", ArrayUtility.ArrayReferenceEquals(new[] { s1 }, new[] { s1, s1 }).ToString());
        Row("array.refEquals.sameRef", ArrayUtility.ArrayReferenceEquals(new[] { s1 }, new[] { s1 }).ToString());
        Row("array.refEquals.distinctEqual", ArrayUtility.ArrayReferenceEquals(new[] { s1 }, new[] { s2 }).ToString());
        Row("array.refEquals.nullElems", ArrayUtility.ArrayReferenceEquals(new string[] { null }, new string[] { null }).ToString());
        Row("array.refEquals.boxedInts", ArrayUtility.ArrayReferenceEquals(new[] { 1 }, new[] { 1 }).ToString());

        // Find / FindAll / FindIndex / IndexOf / LastIndexOf / Contains
        int[] src = new[] { 3, 5, 3, 7 };
        Row("array.find.hit", ArrayUtility.Find(src, x => x > 4).ToString(CultureInfo.InvariantCulture));
        Row("array.find.miss", ArrayUtility.Find(src, x => x > 10).ToString(CultureInfo.InvariantCulture));
        Row("array.findAll.hit", Fmt(ArrayUtility.FindAll(src, x => x == 3).ToArray()));
        Row("array.findIndex.hit", ArrayUtility.FindIndex(src, x => x == 3) + "|" + ArrayUtility.FindIndex(src, x => x == 9));
        Row("array.indexOf", ArrayUtility.IndexOf(src, 3) + "|" + ArrayUtility.IndexOf(src, 9));
        Row("array.lastIndexOf", ArrayUtility.LastIndexOf(src, 3) + "|" + ArrayUtility.LastIndexOf(src, 9));
        Row("array.contains", ArrayUtility.Contains(src, 5) + "|" + ArrayUtility.Contains(src, 9));
        Row("array.find.nullArr", Try(() => ArrayUtility.Find<int>(null, x => true).ToString()));
        Row("array.find.nullPred", Try(() => ArrayUtility.Find(src, null).ToString()));
        Row("array.indexOf.nullArr", Try(() => ArrayUtility.IndexOf<int>(null, 1).ToString()));
        Row("array.lastIndexOf.nullArr", Try(() => ArrayUtility.LastIndexOf<int>(null, 1).ToString()));
    }

    static void RecordGameObjectUtility()
    {
        var go = new GameObject("FlagGo");
        var child = new GameObject("FlagChild");
        child.transform.SetParent(go.transform, false);
        Row("go.flags.default", ((int)GameObjectUtility.GetStaticEditorFlags(go)) + "|" + go.isStatic);
        Row("go.flags.areSet.zeroOnZero", GameObjectUtility.AreStaticEditorFlagsSet(go, 0).ToString());
        Row("go.flags.areSet.giOnZero", GameObjectUtility.AreStaticEditorFlagsSet(go, StaticEditorFlags.ContributeGI).ToString());

        GameObjectUtility.SetStaticEditorFlags(go, StaticEditorFlags.ContributeGI);
        Row("go.flags.setGI", ((int)GameObjectUtility.GetStaticEditorFlags(go)) + "|" + go.isStatic + "|child=" + ((int)GameObjectUtility.GetStaticEditorFlags(child)));
        Row("go.flags.areSet.zeroOnGI", GameObjectUtility.AreStaticEditorFlagsSet(go, 0).ToString());
        Row("go.flags.areSet.giOnGI", GameObjectUtility.AreStaticEditorFlagsSet(go, StaticEditorFlags.ContributeGI).ToString());
        Row("go.flags.areSet.multiPartial", GameObjectUtility.AreStaticEditorFlagsSet(go, StaticEditorFlags.ContributeGI | StaticEditorFlags.BatchingStatic).ToString());

        GameObjectUtility.SetStaticEditorFlags(go, StaticEditorFlags.ContributeGI | StaticEditorFlags.BatchingStatic | StaticEditorFlags.OccluderStatic);
        Row("go.flags.areSet.multiMatch", GameObjectUtility.AreStaticEditorFlagsSet(go, StaticEditorFlags.ContributeGI | StaticEditorFlags.BatchingStatic).ToString());
        Row("go.flags.areSet.multiExtra", GameObjectUtility.AreStaticEditorFlagsSet(go, StaticEditorFlags.ContributeGI | StaticEditorFlags.ReflectionProbeStatic).ToString());

        GameObjectUtility.SetStaticEditorFlags(go, (StaticEditorFlags)(-1));
        Row("go.flags.setAll", ((int)GameObjectUtility.GetStaticEditorFlags(go)) + "|" + go.isStatic);
        GameObjectUtility.SetStaticEditorFlags(go, (StaticEditorFlags)128);
        Row("go.flags.setBit128", ((int)GameObjectUtility.GetStaticEditorFlags(go)) + "|" + go.isStatic);
        go.isStatic = true;
        Row("go.flags.isStaticTrue", ((int)GameObjectUtility.GetStaticEditorFlags(go)).ToString(CultureInfo.InvariantCulture));
        GameObjectUtility.SetStaticEditorFlags(go, 0);
        Row("go.flags.clear", ((int)GameObjectUtility.GetStaticEditorFlags(go)) + "|" + go.isStatic);
        EditorUtility.ClearDirty(go);
        GameObjectUtility.SetStaticEditorFlags(go, StaticEditorFlags.ContributeGI);
        bool flagsDirtyChanged = EditorUtility.IsDirty(go);
        EditorUtility.ClearDirty(go);
        GameObjectUtility.SetStaticEditorFlags(go, StaticEditorFlags.ContributeGI);
        bool flagsDirtySame = EditorUtility.IsDirty(go);
        Row("go.flags.dirty", flagsDirtyChanged + "|" + flagsDirtySame);

        // SetParentAndAlign (Transform + RectTransform + null parent + null child)
        var parent = new GameObject("AlignParent") { layer = 5 };
        parent.transform.position = new Vector3(10f, 20f, 30f);
        parent.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
        parent.transform.localScale = new Vector3(2f, 3f, 4f);

        var tChild = new GameObject("AlignChild") { layer = 2 };
        var tGrand = new GameObject("AlignGrand") { layer = 3 };
        tGrand.transform.SetParent(tChild.transform, false);
        tChild.transform.localPosition = new Vector3(4f, 5f, 6f);
        tChild.transform.localRotation = Quaternion.Euler(15f, 25f, 35f);
        tChild.transform.localScale = new Vector3(7f, 8f, 9f);
        GameObjectUtility.SetParentAndAlign(tChild, parent);
        Row("go.align.transform",
            (tChild.transform.parent == parent.transform) + "|" +
            FmtV3(tChild.transform.localPosition) + "|" +
            (tChild.transform.localRotation == Quaternion.identity) + "|" +
            FmtV3(tChild.transform.localScale) + "|" +
            tChild.layer + "|" + tGrand.layer);

        var rtChild = new GameObject("AlignRect", typeof(RectTransform)) { layer = 4 };
        var rt = rtChild.GetComponent<RectTransform>();
        rt.anchoredPosition = new Vector2(12f, -34f);
        rt.localPosition = new Vector3(12f, -34f, 56f);
        rt.localRotation = Quaternion.Euler(10f, 20f, 30f);
        rt.localScale = new Vector3(2f, 2f, 2f);
        GameObjectUtility.SetParentAndAlign(rtChild, parent);
        Row("go.align.rect",
            (rt.parent == parent.transform) + "|" +
            FmtV2(rt.anchoredPosition) + "|" +
            rt.localPosition.z.ToString("R", CultureInfo.InvariantCulture) + "|" +
            (rt.localRotation == Quaternion.identity) + "|" +
            FmtV3(rt.localScale) + "|" +
            rtChild.layer);

        // Null parent: no-op
        tChild.transform.localPosition = new Vector3(1f, 2f, 3f);
        GameObjectUtility.SetParentAndAlign(tChild, null);
        Row("go.align.nullParent", (tChild.transform.parent == parent.transform) + "|" + FmtV3(tChild.transform.localPosition));
        Row("go.align.nullBoth", Try(() => { GameObjectUtility.SetParentAndAlign(null, null); return "ok"; }));
        Row("go.align.nullChild", Try(() => { GameObjectUtility.SetParentAndAlign(null, parent); return "ok"; }));

        // NavMeshArea / NavMeshLayer
#pragma warning disable CS0618
        var navGo = new GameObject("NavGo");
        Row("go.nav.default", GameObjectUtility.GetNavMeshArea(navGo) + "|" + GameObjectUtility.GetNavMeshLayer(navGo));
        GameObjectUtility.SetNavMeshArea(navGo, 2);
        Row("go.nav.set2", GameObjectUtility.GetNavMeshArea(navGo) + "|" + GameObjectUtility.GetNavMeshLayer(navGo));
        GameObjectUtility.SetNavMeshLayer(navGo, 31);
        Row("go.nav.set31", GameObjectUtility.GetNavMeshArea(navGo) + "|" + GameObjectUtility.GetNavMeshLayer(navGo));
        GameObjectUtility.SetNavMeshArea(navGo, -1);
        Row("go.nav.setNeg1", GameObjectUtility.GetNavMeshArea(navGo).ToString(CultureInfo.InvariantCulture));
        GameObjectUtility.SetNavMeshArea(navGo, 32);
        Row("go.nav.set32", GameObjectUtility.GetNavMeshArea(navGo).ToString(CultureInfo.InvariantCulture));
        GameObjectUtility.SetNavMeshArea(navGo, 100);
        Row("go.nav.set100", GameObjectUtility.GetNavMeshArea(navGo).ToString(CultureInfo.InvariantCulture));
        EditorUtility.ClearDirty(navGo);
        GameObjectUtility.SetNavMeshArea(navGo, 2);
        bool navDirtyChanged = EditorUtility.IsDirty(navGo);
        EditorUtility.ClearDirty(navGo);
        GameObjectUtility.SetNavMeshArea(navGo, 2);
        bool navDirtySame = EditorUtility.IsDirty(navGo);
        Row("go.nav.dirty", navDirtyChanged + "|" + navDirtySame);
        Row("go.nav.fromName",
            GameObjectUtility.GetNavMeshAreaFromName("Walkable") + "|" +
            GameObjectUtility.GetNavMeshAreaFromName("Not Walkable") + "|" +
            GameObjectUtility.GetNavMeshAreaFromName("Jump") + "|" +
            GameObjectUtility.GetNavMeshAreaFromName("Missing") + "|" +
            GameObjectUtility.GetNavMeshAreaFromName("") + "|" +
            GameObjectUtility.GetNavMeshLayerFromName("Jump"));
        Row("go.nav.fromNull", Try(() => GameObjectUtility.GetNavMeshAreaFromName(null).ToString(CultureInfo.InvariantCulture)));
        Row("go.nav.navMeshEmptyNull", NavMesh.GetAreaFromName("") + "|" + NavMesh.GetAreaFromName(null));
        Row("go.nav.names", string.Join(",", GameObjectUtility.GetNavMeshAreaNames()) + "|" + string.Join(",", GameObjectUtility.GetNavMeshLayerNames()));
#pragma warning restore CS0618

        // Internal helpers: ContainsStatic, HasChildren, ContainsMainStageGameObjects
        var containsStatic = typeof(GameObjectUtility).GetMethod("ContainsStatic", BindingFlags.Static | BindingFlags.NonPublic);
        var hasChildren = typeof(GameObjectUtility).GetMethod("HasChildren", BindingFlags.Static | BindingFlags.NonPublic);
        var containsMain = typeof(GameObjectUtility).GetMethod("ContainsMainStageGameObjects", BindingFlags.Static | BindingFlags.NonPublic);
        var staticGo = new GameObject("StaticOne");
        GameObjectUtility.SetStaticEditorFlags(staticGo, StaticEditorFlags.BatchingStatic);
        var plainGo = new GameObject("PlainOne");
        Row("go.internal.containsStatic",
            containsStatic.Invoke(null, new object[] { null }) + "|" +
            containsStatic.Invoke(null, new object[] { Array.Empty<GameObject>() }) + "|" +
            containsStatic.Invoke(null, new object[] { new GameObject[] { null, plainGo } }) + "|" +
            containsStatic.Invoke(null, new object[] { new GameObject[] { null, staticGo } }));
        Row("go.internal.hasChildren",
            hasChildren.Invoke(null, new object[] { Array.Empty<GameObject>() }) + "|" +
            hasChildren.Invoke(null, new object[] { new[] { plainGo } }) + "|" +
            hasChildren.Invoke(null, new object[] { new[] { plainGo, parent } }));
        Row("go.internal.containsMain",
            containsMain.Invoke(null, new object[] { null }) + "|" +
            containsMain.Invoke(null, new object[] { Array.Empty<GameObject>() }) + "|" +
            containsMain.Invoke(null, new object[] { new[] { plainGo } }));
        Row("go.modifyMask.normal", GameObjectUtility.ModifyMaskIfGameObjectIsHiddenForPrefabModeInContext(0xFFUL, plainGo).ToString(CultureInfo.InvariantCulture));
    }

    static void RecordObjectNames()
    {
        // GetUniqueName
        Row("names.unique.empty", ObjectNames.GetUniqueName(Array.Empty<string>(), "Foo"));
        Row("names.unique.fresh", ObjectNames.GetUniqueName(new[] { "Bar" }, "Foo"));
        Row("names.unique.dup1", ObjectNames.GetUniqueName(new[] { "Foo" }, "Foo"));
        Row("names.unique.dup2", ObjectNames.GetUniqueName(new[] { "Foo", "Foo (1)" }, "Foo"));
        Row("names.unique.gap", ObjectNames.GetUniqueName(new[] { "Foo", "Foo (1)", "Foo (3)" }, "Foo"));
        Row("names.unique.fromParen5", ObjectNames.GetUniqueName(new[] { "Foo (5)" }, "Foo (5)"));
        Row("names.unique.fromParen0", ObjectNames.GetUniqueName(new[] { "Foo (0)" }, "Foo (0)"));
        Row("names.unique.fromNum5", ObjectNames.GetUniqueName(new[] { "Foo 5" }, "Foo 5"));
        Row("names.unique.paren", ObjectNames.GetUniqueName(new[] { "Foo (1)" }, "Foo (1)"));
        Row("names.unique.case", ObjectNames.GetUniqueName(new[] { "foo" }, "Foo"));
        Row("names.unique.emptyName", ObjectNames.GetUniqueName(new[] { "" }, ""));
        Row("names.unique.trailingSpace", ObjectNames.GetUniqueName(new[] { "Foo " }, "Foo "));
        Row("names.unique.noSpaceNum", ObjectNames.GetUniqueName(new[] { "Foo1" }, "Foo1"));
        Row("names.unique.nullArr", Try(() => ObjectNames.GetUniqueName(null, "Foo") ?? "<null>"));
        Row("names.unique.nullName", Try(() => ObjectNames.GetUniqueName(new[] { "Foo" }, null) ?? "<null>"));
        Row("names.unique.nullElem",
            ObjectNames.GetUniqueName(new string[] { null }, "") + "|" +
            ObjectNames.GetUniqueName(new string[] { null }, null) + "|" +
            ObjectNames.GetUniqueName(new string[] { null, " (1)" }, ""));
        // Control: EditorSettings.gameObjectNamingScheme, gameObjectNamingDigits, existing suffix width & overflow
        var prevScheme = EditorSettings.gameObjectNamingScheme;
        var prevDigits = EditorSettings.gameObjectNamingDigits;
        try
        {
            EditorSettings.gameObjectNamingScheme = EditorSettings.NamingScheme.SpaceParenthesis;
            EditorSettings.gameObjectNamingDigits = 1;
            Row("names.unique.padKeep",
                ObjectNames.GetUniqueName(new[] { "Foo (01)" }, "Foo (01)") + "|" +
                ObjectNames.GetUniqueName(new[] { "Foo (09)" }, "Foo (09)") + "|" +
                ObjectNames.GetUniqueName(new[] { "Foo (99)" }, "Foo (99)") + "|" +
                ObjectNames.GetUniqueName(new[] { "Foo (00)" }, "Foo (00)"));
            Row("names.unique.maxInt",
                ObjectNames.GetUniqueName(new[] { "Foo (2147483647)" }, "Foo (2147483647)") + "|" +
                ObjectNames.GetUniqueName(new[] { "Foo (2147483646)", "Foo (2147483647)" }, "Foo (2147483646)") + "|" +
                ObjectNames.GetUniqueName(new[] { "Foo (9999999999)" }, "Foo (9999999999)"));
            var sibParent = new GameObject("SibParent");
            var sibChild = new GameObject("Foo (01)");
            sibChild.transform.SetParent(sibParent.transform, false);
            Row("names.unique.siblingPad", GameObjectUtility.GetUniqueNameForSibling(sibParent.transform, "Foo (01)"));
            UnityEngine.Object.DestroyImmediate(sibParent);

            EditorSettings.gameObjectNamingScheme = EditorSettings.NamingScheme.Dot;
            EditorSettings.gameObjectNamingDigits = 1;
            Row("names.unique.schemeDot",
                ObjectNames.GetUniqueName(new[] { "Foo" }, "Foo") + "|" +
                ObjectNames.GetUniqueName(new[] { "Foo.5" }, "Foo.5") + "|" +
                ObjectNames.GetUniqueName(new[] { "Foo.05" }, "Foo.05"));
            EditorSettings.gameObjectNamingDigits = 2;
            Row("names.unique.dotDigits2",
                ObjectNames.GetUniqueName(new[] { "Foo.5" }, "Foo.5") + "|" +
                ObjectNames.GetUniqueName(new[] { "Foo.5", "Foo.05" }, "Foo.5"));

            EditorSettings.gameObjectNamingScheme = EditorSettings.NamingScheme.Underscore;
            EditorSettings.gameObjectNamingDigits = 1;
            Row("names.unique.schemeUnderscore",
                ObjectNames.GetUniqueName(new[] { "Foo" }, "Foo") + "|" +
                ObjectNames.GetUniqueName(new[] { "Foo_5" }, "Foo_5"));
            EditorSettings.gameObjectNamingDigits = 2;
            Row("names.unique.underscoreDigits2", ObjectNames.GetUniqueName(new[] { "Foo_5" }, "Foo_5"));

            EditorSettings.gameObjectNamingScheme = EditorSettings.NamingScheme.SpaceParenthesis;
            EditorSettings.gameObjectNamingDigits = 3;
            Row("names.unique.digits3",
                ObjectNames.GetUniqueName(new[] { "Foo" }, "Foo") + "|" +
                ObjectNames.GetUniqueName(new[] { "Foo (5)" }, "Foo (5)") + "|" +
                ObjectNames.GetUniqueName(new[] { "Foo (5)", "Foo (005)" }, "Foo (5)") + "|" +
                ObjectNames.GetUniqueName(new[] { "Foo (0)" }, "Foo (0)"));
        }
        finally
        {
            EditorSettings.gameObjectNamingScheme = prevScheme;
            EditorSettings.gameObjectNamingDigits = prevDigits;
        }

        // SetNameSmart & SetNameSmartWithInstanceID
        var go = new GameObject("OrigGo");
        var comp = go.AddComponent<EditorUtilsComponent>();
        var box = go.AddComponent<BoxCollider>();
        ObjectNames.SetNameSmart(go, "RenamedGo");
        Row("names.smart.go", go.name + "|" + comp.name + "|" + box.name);
        ObjectNames.SetNameSmart(comp, "ViaComp");
        Row("names.smart.comp", go.name + "|" + comp.name);
        ObjectNames.SetNameSmart(go.transform, "ViaTransform");
        Row("names.smart.transform", go.name);
        var mat = new Material(Shader.Find("Hidden/InternalErrorShader")) { name = "OrigMat" };
        ObjectNames.SetNameSmart(mat, "RenamedMat");
        Row("names.smart.mat", mat.name);
        var so = ScriptableObject.CreateInstance<EditorUtilsAsset>();
        so.name = "OrigSO";
        ObjectNames.SetNameSmart(so, "RenamedSO");
        Row("names.smart.so", so.name);

        // Dirty state on SetNameSmart (changed vs same value)
        EditorUtility.ClearDirty(go);
        ObjectNames.SetNameSmart(go, "DirtyGo");
        bool goDirtyChanged = EditorUtility.IsDirty(go);
        EditorUtility.ClearDirty(go);
        ObjectNames.SetNameSmart(go, "DirtyGo");
        bool goDirtySame = EditorUtility.IsDirty(go);
        EditorUtility.ClearDirty(go);
        EditorUtility.ClearDirty(comp);
        ObjectNames.SetNameSmart(comp, "DirtyComp");
        bool compGoDirtyChanged = EditorUtility.IsDirty(go);
        bool compSelfDirtyChanged = EditorUtility.IsDirty(comp);
        EditorUtility.ClearDirty(go);
        EditorUtility.ClearDirty(comp);
        ObjectNames.SetNameSmart(comp, "DirtyComp");
        bool compGoDirtySame = EditorUtility.IsDirty(go);
        EditorUtility.ClearDirty(so);
        ObjectNames.SetNameSmart(so, "DirtySO");
        bool soDirtyChanged = EditorUtility.IsDirty(so);
        EditorUtility.ClearDirty(so);
        ObjectNames.SetNameSmart(so, "DirtySO");
        bool soDirtySame = EditorUtility.IsDirty(so);
        Row("names.smart.dirty",
            goDirtyChanged + "|" + goDirtySame + "|" +
            compGoDirtyChanged + "|" + compSelfDirtyChanged + "|" + compGoDirtySame + "|" +
            soDirtyChanged + "|" + soDirtySame);

        var setById = typeof(ObjectNames).GetMethod("SetNameSmartWithInstanceID", BindingFlags.Static | BindingFlags.NonPublic);
        setById.Invoke(null, new object[] { go.GetInstanceID(), "ByIdGo" });
        Row("names.smart.byId", go.name);
        Row("names.smart.byIdBad", Try(() => { setById.Invoke(null, new object[] { 0, "Zero" }); return "ok"; }));
        Row("names.smart.nullObj", Try(() => { ObjectNames.SetNameSmart(null, "X"); return "ok"; }));
        Row("names.smart.nullName", Try(() => { ObjectNames.SetNameSmart(go, null); return go.name; }));
        var deadGo = new GameObject("DeadSmart");
        UnityEngine.Object.DestroyImmediate(deadGo);
        Row("names.smart.dead", Try(() => { ObjectNames.SetNameSmart(deadGo, "Dead2"); return "ok"; }));

        // Persistent main asset + sub-asset rename via SetNameSmart
        var matAsset = new Material(Shader.Find("Hidden/InternalErrorShader"));
        AssetDatabase.CreateAsset(matAsset, "Assets/SmartRenameOrig.mat");
        var subAsset = new AnimationClip { name = "SubOrig" };
        AssetDatabase.AddObjectToAsset(subAsset, matAsset);
        ObjectNames.SetNameSmart(subAsset, "SubRenamed");
        Row("names.smart.subAsset", subAsset.name + "|" + AssetDatabase.GetAssetPath(matAsset));
        ObjectNames.SetNameSmart(matAsset, "SmartRenameAfter");
        var reloaded = AssetDatabase.LoadMainAssetAtPath("Assets/SmartRenameAfter.mat");
        var origStill = AssetDatabase.LoadMainAssetAtPath("Assets/SmartRenameOrig.mat");
        Row("names.smart.asset",
            "refAlive=" + (matAsset != null) +
            "|afterExists=" + (reloaded != null) +
            "|afterName=" + (reloaded != null ? reloaded.name : "<null>") +
            "|afterPath=" + AssetDatabase.GetAssetPath(matAsset) +
            "|origExists=" + (origStill != null));
        if (reloaded != null) AssetDatabase.DeleteAsset("Assets/SmartRenameAfter.mat");
        if (origStill != null) AssetDatabase.DeleteAsset("Assets/SmartRenameOrig.mat");

        // Folder (DefaultAsset) and foreign asset (.txt TextAsset) rename via SetNameSmart
        AssetDatabase.CreateFolder("Assets", "SmartFolderA");
        var folderObj = AssetDatabase.LoadMainAssetAtPath("Assets/SmartFolderA");
        ObjectNames.SetNameSmart(folderObj, "SmartFolderB");
        Row("names.smart.folder",
            "name=" + (folderObj != null ? folderObj.name : "<null>") +
            "|path=" + AssetDatabase.GetAssetPath(folderObj) +
            "|validB=" + AssetDatabase.IsValidFolder("Assets/SmartFolderB") +
            "|dirty=" + EditorUtility.IsDirty(folderObj));
        AssetDatabase.DeleteAsset("Assets/SmartFolderB");
        AssetDatabase.DeleteAsset("Assets/SmartFolderA");

        System.IO.File.WriteAllText("Assets/SmartTextA.txt", "hello");
        AssetDatabase.ImportAsset("Assets/SmartTextA.txt");
        var txtObj = AssetDatabase.LoadMainAssetAtPath("Assets/SmartTextA.txt");
        ObjectNames.SetNameSmart(txtObj, "SmartTextB");
        Row("names.smart.textAsset",
            "name=" + (txtObj != null ? txtObj.name : "<null>") +
            "|path=" + AssetDatabase.GetAssetPath(txtObj) +
            "|dirty=" + EditorUtility.IsDirty(txtObj));
        AssetDatabase.DeleteAsset("Assets/SmartTextB.txt");
        AssetDatabase.DeleteAsset("Assets/SmartTextA.txt");

        // GetDragAndDropTitle
        var dgo = new GameObject("DragGo");
        var dcomp = dgo.AddComponent<EditorUtilsComponent>();
        var dbox = dgo.AddComponent<BoxCollider>();
        var dmat = new Material(Shader.Find("Hidden/InternalErrorShader")) { name = "DragMat" };
        var dmatEmpty = new Material(Shader.Find("Hidden/InternalErrorShader")) { name = "" };
        var dso = ScriptableObject.CreateInstance<EditorUtilsAsset>();
        dso.name = "DragSO";
        var dsoEmpty = ScriptableObject.CreateInstance<EditorUtilsAsset>();
        dsoEmpty.name = "";
        Row("names.dnd.null", ObjectNames.GetDragAndDropTitle(null) ?? "<null>");
        Row("names.dnd.dead", ObjectNames.GetDragAndDropTitle(deadGo) ?? "<null>");
        Row("names.dnd.go", ObjectNames.GetDragAndDropTitle(dgo));
        Row("names.dnd.transform", ObjectNames.GetDragAndDropTitle(dgo.transform));
        Row("names.dnd.box", ObjectNames.GetDragAndDropTitle(dbox));
        Row("names.dnd.mb", ObjectNames.GetDragAndDropTitle(dcomp));
        Row("names.dnd.mat", ObjectNames.GetDragAndDropTitle(dmat));
        Row("names.dnd.matEmpty", ObjectNames.GetDragAndDropTitle(dmatEmpty));
        Row("names.dnd.so", ObjectNames.GetDragAndDropTitle(dso));
        Row("names.dnd.soEmpty", ObjectNames.GetDragAndDropTitle(dsoEmpty));
        var dAsset = new Material(Shader.Find("Hidden/InternalErrorShader"));
        AssetDatabase.CreateAsset(dAsset, "Assets/DragAssetFile.mat");
        Row("names.dnd.asset", ObjectNames.GetDragAndDropTitle(dAsset));
        var folder = AssetDatabase.LoadMainAssetAtPath("Assets/Scripts");
        Row("names.dnd.folder", ObjectNames.GetDragAndDropTitle(folder));
        AssetDatabase.DeleteAsset("Assets/DragAssetFile.mat");
    }

    static string Fmt<T>(T[] arr) => "[" + string.Join(",", arr.Select(x => x == null ? "<null>" : Convert.ToString(x, CultureInfo.InvariantCulture))) + "]";
    static string FmtV2(Vector2 v) => $"{v.x.ToString("R", CultureInfo.InvariantCulture)},{v.y.ToString("R", CultureInfo.InvariantCulture)}";
    static string FmtV3(Vector3 v) => $"{v.x.ToString("R", CultureInfo.InvariantCulture)},{v.y.ToString("R", CultureInfo.InvariantCulture)},{v.z.ToString("R", CultureInfo.InvariantCulture)}";

    static string Try(Func<string> call)
    {
        try { return call(); }
        catch (TargetInvocationException e) when (e.InnerException != null) { return "throws:" + e.InnerException.GetType().Name; }
        catch (Exception e) { return "throws:" + e.GetType().Name; }
    }

    static void Row(string key, string value) =>
        s_Rows.Append("{\"k\":").Append(Json(key)).Append(",\"v\":").Append(Json(value)).Append("}\n");

    static string Json(string s)
    {
        if (s == null) return "null";
        var sb = new StringBuilder(s.Length + 2).Append('"');
        foreach (char c in s)
        {
            if (c == '\\' || c == '"') sb.Append('\\').Append(c);
            else if (c == '\n') sb.Append("\\n");
            else if (c == '\r') sb.Append("\\r");
            else if (c == '\t') sb.Append("\\t");
            else sb.Append(c);
        }
        return sb.Append('"').ToString();
    }
}

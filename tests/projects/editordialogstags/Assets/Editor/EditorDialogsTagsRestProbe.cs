using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Threading.Tasks;
using UnityEditor;
using UnityEditorInternal;
using UnityEngine;
using Object = UnityEngine.Object;

public static class EditorDialogsTagsRestProbe
{
    const string OutVar = "EDITOR_DIALOGS_TAGS_REST_OUT";
    const string KeyNullVal = "UnboundProbe_EP_NullVal_6000";
    const string KeySessionNullArr = "UnboundProbe_SS_NullArr_6000";
    const string KeySessionCross = "UnboundProbe_SS_Cross_6000";

    static readonly List<string> s_EpEvents = new List<string>();
    static void OnEpUpdated(string key) => s_EpEvents.Add(key == null ? "<null>" : "\"" + key + "\"");

    public static void RecordAndExit()
    {
        try { Record(); }
        finally { EditorApplication.Exit(0); }
    }

    public static void Record()
    {
        var outDir = Environment.GetEnvironmentVariable(OutVar);
        if (string.IsNullOrEmpty(outDir)) throw new InvalidOperationException(OutVar + " not set");
        Directory.CreateDirectory(outDir);
        var rows = new List<string>();
        var logs = new List<string>();
        Application.LogCallback onLog = (condition, _, type) =>
            logs.Add(type + ":" + (condition ?? "").Replace("\r", "\\r").Replace("\n", "\\n"));
        Application.logMessageReceived += onLog;

        void Add(string key, object value)
        {
            string v = value switch
            {
                bool b => b ? "true" : "false",
                int i => i.ToString(CultureInfo.InvariantCulture),
                string s => Quote(s),
                null => "null",
                _ => Quote(value.ToString()),
            };
            rows.Add("{\"k\":" + Quote(key) + ",\"v\":" + v + "}");
        }

        string TryCall(Func<object> fn)
        {
            logs.Clear();
            string res;
            try
            {
                var r = fn();
                res = r == null ? "<null>" : r.ToString();
            }
            catch (Exception e)
            {
                res = "throws " + e.GetType().Name + ":" + (e.Message ?? "").Replace("\r", "\\r").Replace("\n", "\\n");
            }
            return "result=" + res + "|logs=" + (logs.Count == 0 ? "<none>" : string.Join("||", logs));
        }

        var evInfo = typeof(EditorPrefs).GetEvent("onValueWasUpdated", BindingFlags.Static | BindingFlags.NonPublic);
        Delegate evDel = null;

        try
        {
            // ------------------------------------------------------------------ 1. TagHandle & RemoveTag & re-adding tags
            string[] seed = { "Alpha", "Beta", "Gamma", "Delta" };
            foreach (var t in seed) InternalEditorUtility.AddTag(t);
            AssetDatabase.SaveAssets();

            var goU = new GameObject("RestGoU");
            var goP = new GameObject("RestGoP") { tag = "Player" };
            var goA = new GameObject("RestGoA") { tag = "Alpha" };
            var goB = new GameObject("RestGoB") { tag = "Beta" };
            var goC = new GameObject("RestGoC") { tag = "Gamma" };
            var goD = new GameObject("RestGoD") { tag = "Delta" };

            TagHandle defH = default;
            var hU = TagHandle.GetExistingTag("Untagged");
            var hP = TagHandle.GetExistingTag("Player");
            var hA = TagHandle.GetExistingTag("Alpha");
            var hB = TagHandle.GetExistingTag("Beta");
            var hC = TagHandle.GetExistingTag("Gamma");
            var hD = TagHandle.GetExistingTag("Delta");

            Add("taghandle.default",
                "str=" + defH.ToString()
                + "|eqU=" + defH.Equals(hU)
                + "|cmpU=" + goU.CompareTag(defH)
                + "|cmpA=" + goA.CompareTag(defH));

            string[] builtins = { "Untagged", "Respawn", "Finish", "EditorOnly", "MainCamera", "Player", "GameController" };
            Add("taghandle.builtins", string.Join("|", builtins.Select(b => TagHandle.GetExistingTag(b).ToString())));

            Add("taghandle.get.missing", TryCall(() => TagHandle.GetExistingTag("NoSuchTag")));
            Add("taghandle.get.empty", TryCall(() => TagHandle.GetExistingTag("")));
            Add("taghandle.get.null", TryCall(() => TagHandle.GetExistingTag(null)));

            var worker = Task.Run(() => new[]
            {
                TryCall(() => TagHandle.GetExistingTag("Alpha")),
                TryCall(() => hA.ToString()),
                TryCall(() => goA.CompareTag(hA)),
            });
            if (!worker.Wait(TimeSpan.FromSeconds(10))) throw new TimeoutException("TagHandle worker timeout");
            Add("taghandle.worker.get", worker.Result[0]);
            Add("taghandle.worker.toString", worker.Result[1]);
            Add("taghandle.worker.compare", worker.Result[2]);

            var goDead = new GameObject("RestGoDead") { tag = "Alpha" };
            Object.DestroyImmediate(goDead);
            Add("taghandle.destroyed.cmpA", TryCall(() => goDead.CompareTag(hA)));
            Add("taghandle.destroyed.cmpDef", TryCall(() => goDead.CompareTag(defH)));

            // Remove middle tag "Beta"
            InternalEditorUtility.RemoveTag("Beta");
            Add("taghandle.afterRemoveBeta.strings", hU + "|" + hA + "|" + hB + "|" + hC + "|" + hD);
            Add("taghandle.afterRemoveBeta.goTags", goA.tag + "|" + goB.tag + "|" + goC.tag + "|" + goD.tag);
            Add("taghandle.afterRemoveBeta.goB.cmpHB", TryCall(() => goB.CompareTag(hB)));
            Add("taghandle.afterRemoveBeta.goB.trCmpHB", TryCall(() => goB.transform.CompareTag(hB)));
            Add("taghandle.afterRemoveBeta.goB.cmpOthers",
                "hA=" + goB.CompareTag(hA)
                + "|hC=" + goB.CompareTag(hC)
                + "|hU=" + goB.CompareTag(hU)
                + "|def=" + goB.CompareTag(defH));
            Add("taghandle.afterRemoveBeta.neighbors",
                "A_hA=" + goA.CompareTag(hA)
                + "|A_hB=" + goA.CompareTag(hB)
                + "|C_hC=" + goC.CompareTag(hC)
                + "|C_hB=" + goC.CompareTag(hB)
                + "|U_hB=" + goU.CompareTag(hB));
            Add("taghandle.afterRemoveBeta.getBeta", TryCall(() => TagHandle.GetExistingTag("Beta")));
            var hCAfter = TagHandle.GetExistingTag("Gamma");
            Add("taghandle.afterRemoveBeta.getGamma", "eq=" + hC.Equals(hCAfter) + "|cmp=" + goC.CompareTag(hCAfter));

            // Add a different tag "Epsilon" while "Beta" is removed
            InternalEditorUtility.AddTag("Epsilon");
            var hE = TagHandle.GetExistingTag("Epsilon");
            Add("readd.diffTag",
                "tags=" + string.Join("|", InternalEditorUtility.tags)
                + "|hB=" + hB.ToString()
                + "|hE=" + hE.ToString()
                + "|hBEqE=" + hB.Equals(hE)
                + "|goB=" + goB.tag
                + "|cmpStrE=" + goB.CompareTag("Epsilon")
                + "|cmpHE=" + goB.CompareTag(hE)
                + "|cmpHB=" + goB.CompareTag(hB)
                + "|findE=" + (GameObject.FindWithTag("Epsilon")?.name ?? "<null>"));

            // Re-add "Beta" after "Epsilon"
            InternalEditorUtility.AddTag("Beta");
            var hB2 = TagHandle.GetExistingTag("Beta");
            Add("readd.betaAfterDiff",
                "tags=" + string.Join("|", InternalEditorUtility.tags)
                + "|hB=" + hB.ToString()
                + "|hB2=" + hB2.ToString()
                + "|hBEqB2=" + hB.Equals(hB2)
                + "|goB=" + goB.tag
                + "|cmpStrB=" + goB.CompareTag("Beta")
                + "|cmpHB=" + goB.CompareTag(hB)
                + "|cmpHB2=" + goB.CompareTag(hB2)
                + "|findB=" + (GameObject.FindWithTag("Beta")?.name ?? "<null>"));

            // Remove "Gamma" and immediately re-add "Gamma"
            var goG2 = new GameObject("RestGoG2") { tag = "Gamma" };
            var hG1 = TagHandle.GetExistingTag("Gamma");
            InternalEditorUtility.RemoveTag("Gamma");
            Add("readd.same.removed",
                "goC=" + goC.tag + "|goG2=" + goG2.tag + "|hG1=" + hG1.ToString() + "|cmpH1=" + goC.CompareTag(hG1));
            InternalEditorUtility.AddTag("Gamma");
            var hG2 = TagHandle.GetExistingTag("Gamma");
            Add("readd.same.afterAdd",
                "goC=" + goC.tag
                + "|goG2=" + goG2.tag
                + "|hG1=" + hG1.ToString()
                + "|hG2=" + hG2.ToString()
                + "|eq=" + hG1.Equals(hG2)
                + "|cmpStr=" + goC.CompareTag("Gamma")
                + "|cmpH1=" + goC.CompareTag(hG1)
                + "|cmpH2=" + goC.CompareTag(hG2)
                + "|find=" + (GameObject.FindWithTag("Gamma")?.name ?? "<null>"));

            // Re-assign "Gamma" explicitly to goC (while leaving goG2 unassigned)
            goC.tag = "Gamma";
            Add("readd.same.afterAssign",
                "goC=" + goC.tag
                + "|goG2=" + goG2.tag
                + "|cmpStr=" + goC.CompareTag("Gamma")
                + "|cmpH1=" + goC.CompareTag(hG1)
                + "|cmpH2=" + goC.CompareTag(hG2)
                + "|find=" + (GameObject.FindWithTag("Gamma")?.name ?? "<null>"));

            // Built-in tag removal & restore on SaveAssets
            InternalEditorUtility.RemoveTag("Player");
            Add("readd.builtin.removed",
                "goP=" + goP.tag + "|hP=" + hP.ToString() + "|cmpHP=" + goP.CompareTag(hP) + "|getP=" + TryCall(() => TagHandle.GetExistingTag("Player")));
            AssetDatabase.SaveAssets();
            var hP2 = TagHandle.GetExistingTag("Player");
            Add("readd.builtin.afterSave",
                "goP=" + goP.tag + "|hP=" + hP.ToString() + "|hP2=" + hP2.ToString() + "|eq=" + hP.Equals(hP2)
                + "|cmpHP=" + goP.CompareTag(hP) + "|cmpStr=" + goP.CompareTag("Player"));

            // Destroy earlier probe objects before the clean SaveAssets compaction test so
            // FindWithTag matches a single live GameObject per tag index.
            Object.DestroyImmediate(goU);
            Object.DestroyImmediate(goP);
            Object.DestroyImmediate(goA);
            Object.DestroyImmediate(goB);
            Object.DestroyImmediate(goC);
            Object.DestroyImmediate(goD);
            Object.DestroyImmediate(goG2);

            // Clean SaveAssets compaction & tail/all-removal reuse
            foreach (var t in InternalEditorUtility.tags.Skip(7).ToArray()) InternalEditorUtility.RemoveTag(t);
            AssetDatabase.SaveAssets();
            InternalEditorUtility.AddTag("T0");
            InternalEditorUtility.AddTag("T1");
            InternalEditorUtility.AddTag("T2");
            AssetDatabase.SaveAssets();

            var go0 = new GameObject("RestGo0") { tag = "T0" };
            var go1 = new GameObject("RestGo1") { tag = "T1" };
            var go2 = new GameObject("RestGo2") { tag = "T2" };
            var h0 = TagHandle.GetExistingTag("T0");
            var h1 = TagHandle.GetExistingTag("T1");
            var h2 = TagHandle.GetExistingTag("T2");

            InternalEditorUtility.RemoveTag("T1");
            AssetDatabase.SaveAssets();
            var h0a = TagHandle.GetExistingTag("T0");
            var h2a = TagHandle.GetExistingTag("T2");
            Add("readd.saveCompact",
                "go=" + go0.tag + "," + go1.tag + "," + go2.tag
                + "|h=" + h0.ToString() + "," + h1.ToString() + "," + h2.ToString()
                + "|h0Eq=" + h0.Equals(h0a)
                + "|h1Eq2a=" + h1.Equals(h2a)
                + "|cmp2old=" + go2.CompareTag(h2)
                + "|cmp2new=" + go2.CompareTag(h2a)
                + "|findT2=" + (GameObject.FindWithTag("T2")?.name ?? "<null>"));

            InternalEditorUtility.AddTag("T3");
            var h3 = TagHandle.GetExistingTag("T3");
            Add("readd.afterSaveAddT3",
                "go2=" + go2.tag + "|h2=" + h2.ToString() + "|h2Eq3=" + h2.Equals(h3)
                + "|cmpStr=" + go2.CompareTag("T3") + "|findT3=" + (GameObject.FindWithTag("T3")?.name ?? "<null>"));

            // Removing last tag and adding without SaveAssets reuses that tail slot
            InternalEditorUtility.RemoveTag("T3");
            InternalEditorUtility.AddTag("T4");
            var h4 = TagHandle.GetExistingTag("T4");
            Add("readd.removeLastThenAdd",
                "go2=" + go2.tag + "|h3=" + h3.ToString() + "|h3Eq4=" + h3.Equals(h4) + "|cmp4=" + go2.CompareTag(h4));

            // Removing all custom tags and adding without SaveAssets starts again at first custom slot
            InternalEditorUtility.RemoveTag("T0");
            InternalEditorUtility.RemoveTag("T2");
            InternalEditorUtility.RemoveTag("T4");
            InternalEditorUtility.AddTag("T5");
            var h5 = TagHandle.GetExistingTag("T5");
            Add("readd.removeAllThenAdd",
                "go0=" + go0.tag + "|h0=" + h0.ToString() + "|h0Eq5=" + h0.Equals(h5) + "|cmp5=" + go0.CompareTag(h5));

            Object.DestroyImmediate(go0);
            Object.DestroyImmediate(go1);
            Object.DestroyImmediate(go2);

            // ------------------------------------------------------------------ 2. Direct EditorPrefs null keys
            if (evInfo != null)
            {
                var mi = typeof(EditorDialogsTagsRestProbe).GetMethod(nameof(OnEpUpdated), BindingFlags.Static | BindingFlags.NonPublic);
                evDel = Delegate.CreateDelegate(evInfo.EventHandlerType, mi);
                evInfo.GetAddMethod(true).Invoke(null, new object[] { evDel });
            }
            string DrainEpEvents()
            {
                var s = s_EpEvents.Count == 0 ? "<none>" : string.Join(",", s_EpEvents);
                s_EpEvents.Clear();
                return s;
            }

            EditorPrefs.DeleteKey("");
            EditorPrefs.DeleteKey(KeyNullVal);
            DrainEpEvents();

            Add("editorprefs.clean.hasNull", TryCall(() => EditorPrefs.HasKey(null)));
            Add("editorprefs.clean.getInt1", TryCall(() => EditorPrefs.GetInt(null)));
            Add("editorprefs.clean.getInt2", TryCall(() => EditorPrefs.GetInt(null, 42)));
            Add("editorprefs.clean.getFloat1", TryCall(() => EditorPrefs.GetFloat(null).ToString(CultureInfo.InvariantCulture)));
            Add("editorprefs.clean.getFloat2", TryCall(() => EditorPrefs.GetFloat(null, 3.5f).ToString(CultureInfo.InvariantCulture)));
            Add("editorprefs.clean.getBool1", TryCall(() => EditorPrefs.GetBool(null)));
            Add("editorprefs.clean.getBool2", TryCall(() => EditorPrefs.GetBool(null, true)));
            Add("editorprefs.clean.getStr1", TryCall(() => EditorPrefs.GetString(null)));
            Add("editorprefs.clean.getStr2", TryCall(() => EditorPrefs.GetString(null, "def")));
            Add("editorprefs.clean.getStrNullDef", TryCall(() => EditorPrefs.GetString(null, null)));
            Add("editorprefs.clean.deleteNull", TryCall(() => { EditorPrefs.DeleteKey(null); return "ok"; }));

            DrainEpEvents();
            Add("editorprefs.setInt.null",
                TryCall(() =>
                {
                    EditorPrefs.SetInt(null, 123);
                    string s = "hasNull=" + EditorPrefs.HasKey(null)
                        + "|hasEmpty=" + EditorPrefs.HasKey("")
                        + "|gNull=" + EditorPrefs.GetInt(null, -1)
                        + "|gEmpty=" + EditorPrefs.GetInt("", -1);
                    EditorPrefs.DeleteKey(null);
                    return s + "|afterNull=" + EditorPrefs.HasKey(null) + "|afterEmpty=" + EditorPrefs.HasKey("");
                }) + "|ev=" + DrainEpEvents());

            Add("editorprefs.setFloat.null",
                TryCall(() =>
                {
                    EditorPrefs.SetFloat(null, 2.5f);
                    string s = "hasNull=" + EditorPrefs.HasKey(null)
                        + "|hasEmpty=" + EditorPrefs.HasKey("")
                        + "|gNull=" + EditorPrefs.GetFloat(null, -1f).ToString(CultureInfo.InvariantCulture)
                        + "|gEmpty=" + EditorPrefs.GetFloat("", -1f).ToString(CultureInfo.InvariantCulture);
                    EditorPrefs.DeleteKey(null);
                    return s;
                }) + "|ev=" + DrainEpEvents());

            Add("editorprefs.setBool.null",
                TryCall(() =>
                {
                    EditorPrefs.SetBool(null, true);
                    string s = "hasNull=" + EditorPrefs.HasKey(null)
                        + "|hasEmpty=" + EditorPrefs.HasKey("")
                        + "|gNull=" + EditorPrefs.GetBool(null, false)
                        + "|gEmpty=" + EditorPrefs.GetBool("", false);
                    EditorPrefs.DeleteKey(null);
                    return s;
                }) + "|ev=" + DrainEpEvents());

            Add("editorprefs.setString.null",
                TryCall(() =>
                {
                    EditorPrefs.SetString(null, "hello");
                    string s = "hasNull=" + EditorPrefs.HasKey(null)
                        + "|hasEmpty=" + EditorPrefs.HasKey("")
                        + "|gNull=" + (EditorPrefs.GetString(null, "x") ?? "<null>")
                        + "|gEmpty=" + (EditorPrefs.GetString("", "x") ?? "<null>");
                    EditorPrefs.DeleteKey(null);
                    return s;
                }) + "|ev=" + DrainEpEvents());

            Add("editorprefs.setString.nullNull",
                TryCall(() =>
                {
                    EditorPrefs.SetString(null, null);
                    string v = EditorPrefs.GetString(null, "x");
                    bool has = EditorPrefs.HasKey(null);
                    EditorPrefs.DeleteKey(null);
                    return "has=" + has + "|v=" + (v ?? "<null>") + "|len=" + (v?.Length ?? -1);
                }) + "|ev=" + DrainEpEvents());

            Add("editorprefs.setString.keyNullVal",
                TryCall(() =>
                {
                    EditorPrefs.SetString(KeyNullVal, null);
                    string v = EditorPrefs.GetString(KeyNullVal, "def");
                    bool has = EditorPrefs.HasKey(KeyNullVal);
                    EditorPrefs.DeleteKey(KeyNullVal);
                    string miss = EditorPrefs.GetString(KeyNullVal, null);
                    return "has=" + has + "|v=" + (v ?? "<null>") + "|len=" + (v?.Length ?? -1) + "|miss=" + (miss ?? "<null>") + "|missLen=" + (miss?.Length ?? -1);
                }));

            Add("editorprefs.setEmpty.readNull",
                TryCall(() =>
                {
                    EditorPrefs.SetInt("", 77);
                    string s = "hasNull=" + EditorPrefs.HasKey(null) + "|gNull=" + EditorPrefs.GetInt(null, -1);
                    EditorPrefs.DeleteKey("");
                    return s;
                }));

            // ------------------------------------------------------------------ 3. Direct SessionState null keys
            SessionState.EraseBool("");
            SessionState.EraseInt("");
            SessionState.EraseFloat("");
            SessionState.EraseString("");
            SessionState.EraseVector3("");
            SessionState.EraseIntArray("");
            SessionState.EraseIntArray(KeySessionNullArr);
            SessionState.EraseInt(KeySessionCross);
            SessionState.EraseString(KeySessionCross);

            Add("sessionstate.clean.getBoolT", TryCall(() => SessionState.GetBool(null, true)));
            Add("sessionstate.clean.getBoolF", TryCall(() => SessionState.GetBool(null, false)));
            Add("sessionstate.clean.getInt", TryCall(() => SessionState.GetInt(null, 42)));
            Add("sessionstate.clean.getFloat", TryCall(() => SessionState.GetFloat(null, 3.5f).ToString(CultureInfo.InvariantCulture)));
            Add("sessionstate.clean.getStr", TryCall(() => SessionState.GetString(null, "def")));
            Add("sessionstate.clean.getStrNullDef", TryCall(() => SessionState.GetString(null, null)));
            Add("sessionstate.clean.getVec3", TryCall(() => SessionState.GetVector3(null, new Vector3(1, 2, 3))));
            Add("sessionstate.clean.getIntArr", TryCall(() =>
            {
                var a = SessionState.GetIntArray(null, new[] { 7, 8 });
                return a == null ? "<null>" : string.Join(",", a);
            }));
            Add("sessionstate.clean.getIntArrNull", TryCall(() =>
            {
                var a = SessionState.GetIntArray(null, null);
                return a == null ? "<null>" : string.Join(",", a);
            }));
            Add("sessionstate.clean.eraseAll", TryCall(() =>
            {
                SessionState.EraseBool(null);
                SessionState.EraseInt(null);
                SessionState.EraseFloat(null);
                SessionState.EraseString(null);
                SessionState.EraseVector3(null);
                SessionState.EraseIntArray(null);
                return "ok";
            }));

            Add("sessionstate.roundtrip.bool", TryCall(() =>
            {
                SessionState.SetBool(null, true);
                bool gn = SessionState.GetBool(null, false);
                bool ge = SessionState.GetBool("", false);
                SessionState.EraseBool(null);
                bool after = SessionState.GetBool("", false);
                return $"gn={gn}|ge={ge}|after={after}";
            }));
            Add("sessionstate.roundtrip.int", TryCall(() =>
            {
                SessionState.SetInt(null, 123);
                int gn = SessionState.GetInt(null, -1);
                int ge = SessionState.GetInt("", -1);
                SessionState.EraseInt(null);
                int after = SessionState.GetInt("", -1);
                return $"gn={gn}|ge={ge}|after={after}";
            }));
            Add("sessionstate.roundtrip.float", TryCall(() =>
            {
                SessionState.SetFloat(null, 2.5f);
                float gn = SessionState.GetFloat(null, -1f);
                float ge = SessionState.GetFloat("", -1f);
                SessionState.EraseFloat(null);
                float after = SessionState.GetFloat("", -1f);
                return $"gn={gn.ToString(CultureInfo.InvariantCulture)}|ge={ge.ToString(CultureInfo.InvariantCulture)}|after={after.ToString(CultureInfo.InvariantCulture)}";
            }));
            Add("sessionstate.roundtrip.string", TryCall(() =>
            {
                SessionState.SetString(null, "hello");
                string gn = SessionState.GetString(null, "x");
                string ge = SessionState.GetString("", "x");
                SessionState.EraseString(null);
                string after = SessionState.GetString("", "x");
                return $"gn={gn ?? "<null>"}|ge={ge ?? "<null>"}|after={after ?? "<null>"}";
            }));
            Add("sessionstate.roundtrip.stringNullVal", TryCall(() =>
            {
                SessionState.SetString(null, null);
                string gn = SessionState.GetString(null, "x");
                SessionState.EraseString(null);
                return "gn=" + (gn ?? "<null>") + "|len=" + (gn?.Length ?? -1);
            }));
            Add("sessionstate.roundtrip.vec3", TryCall(() =>
            {
                SessionState.SetVector3(null, new Vector3(4, 5, 6));
                var gn = SessionState.GetVector3(null, Vector3.zero);
                var ge = SessionState.GetVector3("", Vector3.zero);
                SessionState.EraseVector3(null);
                var after = SessionState.GetVector3("", Vector3.zero);
                return $"gn={gn}|ge={ge}|after={after}";
            }));
            Add("sessionstate.roundtrip.intArr", TryCall(() =>
            {
                SessionState.SetIntArray(null, new[] { 10, 20 });
                var gn = SessionState.GetIntArray(null, null);
                var ge = SessionState.GetIntArray("", null);
                SessionState.EraseIntArray(null);
                var after = SessionState.GetIntArray("", new[] { 9 });
                return $"gn={(gn == null ? "<null>" : string.Join(",", gn))}|ge={(ge == null ? "<null>" : string.Join(",", ge))}|after={(after == null ? "<null>" : string.Join(",", after))}";
            }));
            Add("sessionstate.roundtrip.intArrNullVal", TryCall(() =>
            {
                SessionState.SetIntArray(KeySessionNullArr, null);
                var g = SessionState.GetIntArray(KeySessionNullArr, new[] { 9 });
                SessionState.EraseIntArray(KeySessionNullArr);
                return g == null ? "<null>" : "[" + string.Join(",", g) + "]";
            }));
            Add("sessionstate.crossType", TryCall(() =>
            {
                SessionState.SetInt(KeySessionCross, 99);
                SessionState.SetString(KeySessionCross, "str");
                int i = SessionState.GetInt(KeySessionCross, -1);
                string s = SessionState.GetString(KeySessionCross, "def");
                SessionState.EraseInt(KeySessionCross);
                int i2 = SessionState.GetInt(KeySessionCross, -1);
                string s2 = SessionState.GetString(KeySessionCross, "def");
                SessionState.EraseString(KeySessionCross);
                return $"i={i}|s={s}|i2={i2}|s2={s2}";
            }));

            rows.Add("{\"k\":\"complete\",\"v\":true}");
            File.WriteAllLines(Path.Combine(outDir, "values.jsonl"), rows, new UTF8Encoding(false));
        }
        finally
        {
            if (evInfo != null && evDel != null) evInfo.GetRemoveMethod(true).Invoke(null, new object[] { evDel });
            Application.logMessageReceived -= onLog;
            EditorPrefs.DeleteKey("");
            EditorPrefs.DeleteKey(KeyNullVal);
            SessionState.EraseBool("");
            SessionState.EraseInt("");
            SessionState.EraseFloat("");
            SessionState.EraseString("");
            SessionState.EraseVector3("");
            SessionState.EraseIntArray("");
            SessionState.EraseIntArray(KeySessionNullArr);
            SessionState.EraseInt(KeySessionCross);
            SessionState.EraseString(KeySessionCross);
        }
    }

    static string Quote(string s)
    {
        var sb = new StringBuilder(s.Length + 2).Append('"');
        foreach (char c in s)
        {
            switch (c)
            {
                case '\\': sb.Append("\\\\"); break;
                case '"': sb.Append("\\\""); break;
                case '\n': sb.Append("\\n"); break;
                case '\r': sb.Append("\\r"); break;
                case '\t': sb.Append("\\t"); break;
                default:
                    if (c < 0x20) sb.Append("\\u").Append(((int)c).ToString("x4"));
                    else sb.Append(c);
                    break;
            }
        }
        return sb.Append('"').ToString();
    }
}

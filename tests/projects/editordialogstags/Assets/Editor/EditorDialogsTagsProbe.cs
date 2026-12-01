using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using System.Threading.Tasks;
using UnityEditor;
using UnityEditorInternal;
using UnityEngine;
using Object = UnityEngine.Object;

public static class EditorDialogsTagsProbe
{
    const string OutVar = "EDITOR_DIALOGS_TAGS_OUT";
    const string SettingsPath = "ProjectSettings/TagManager.asset";
    const string KeyMachine = "UnboundProbe_DialogOptOut_Machine_6000";
    const string KeySession = "UnboundProbe_DialogOptOut_Session_6000";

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

        try
        {
            // ------------------------------------------------------------------ 1. Dialog opt-out & DisplayDialogComplex
            EditorPrefs.DeleteKey(KeyMachine);
            EditorPrefs.DeleteKey(KeySession);
            EditorPrefs.DeleteKey("");
            SessionState.EraseBool(KeyMachine);
            SessionState.EraseBool(KeySession);
            SessionState.EraseBool("");

            Add("dialog.default.machine",
                EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, KeyMachine) + "|hasKey=" + EditorPrefs.HasKey(KeyMachine));
            Add("dialog.default.session",
                EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, KeySession).ToString());

            EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, KeyMachine, true);
            Add("dialog.setTrue.machine",
                EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, KeyMachine)
                + "|prefsHas=" + EditorPrefs.HasKey(KeyMachine)
                + "|prefsBool=" + EditorPrefs.GetBool(KeyMachine, false)
                + "|prefsInt=" + EditorPrefs.GetInt(KeyMachine, -1)
                + "|sessionSameKey=" + EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, KeyMachine));

            EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, KeyMachine, false);
            Add("dialog.setFalse.machine",
                EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, KeyMachine)
                + "|prefsHas=" + EditorPrefs.HasKey(KeyMachine)
                + "|prefsBool=" + EditorPrefs.GetBool(KeyMachine, true));

            EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, KeySession, true);
            Add("dialog.setTrue.session",
                EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, KeySession)
                + "|sessionBool=" + SessionState.GetBool(KeySession, false)
                + "|machineSameKey=" + EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, KeySession));

            EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, KeySession, false);
            Add("dialog.setFalse.session",
                EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, KeySession)
                + "|sessionBool=" + SessionState.GetBool(KeySession, true));

            Add("dialog.invalidEnum.get", TryCall(() => EditorUtility.GetDialogOptOutDecision((DialogOptOutDecisionType)99, KeySession)));
            Add("dialog.invalidEnum.set", TryCall(() => { EditorUtility.SetDialogOptOutDecision((DialogOptOutDecisionType)(-1), KeySession, true); return "ok"; }));

            Add("dialog.nullKey.machine.get", TryCall(() => EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, null)));
            Add("dialog.nullKey.machine.set", TryCall(() =>
            {
                EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, null, true);
                bool gNull = EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, null);
                bool gEmpty = EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, "");
                EditorPrefs.DeleteKey("");
                return "ok|getNull=" + gNull + "|getEmpty=" + gEmpty;
            }));
            Add("dialog.nullKey.session.get", TryCall(() => EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, null)));
            Add("dialog.nullKey.session.set", TryCall(() =>
            {
                EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, null, true);
                bool gNull = EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, null);
                bool gEmpty = EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, "");
                SessionState.EraseBool("");
                return "ok|getNull=" + gNull + "|getEmpty=" + gEmpty;
            }));
            Add("dialog.emptyKey.machine.setGet", TryCall(() =>
            {
                EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, "", true);
                bool v = EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, "");
                EditorPrefs.DeleteKey("");
                return v;
            }));
            Add("dialog.emptyKey.session.setGet", TryCall(() =>
            {
                EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, "", true);
                bool v = EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, "");
                SessionState.EraseBool("");
                return v;
            }));

            // DisplayDialog opt-out overloads when NOT opted out (false) vs opted out (true)
            EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, KeySession, false);
            Add("dialog.display.optIn.3arg", TryCall(() => EditorUtility.DisplayDialog("Title", "Message", "OK", DialogOptOutDecisionType.ForThisSession, KeySession))
                + "|afterOpt=" + EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, KeySession));
            Add("dialog.display.optIn.4arg", TryCall(() => EditorUtility.DisplayDialog("Title", "Message", "OK", "Cancel", DialogOptOutDecisionType.ForThisSession, KeySession))
                + "|afterOpt=" + EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, KeySession));
            Add("dialog.display.optIn.emptyText", TryCall(() => EditorUtility.DisplayDialog("", null, "OK", "Cancel", DialogOptOutDecisionType.ForThisSession, KeySession)));
            Add("dialog.display.optIn.emptyButtons", TryCall(() => EditorUtility.DisplayDialog("Title", "Message", "", "", DialogOptOutDecisionType.ForThisSession, KeySession)));
            Add("dialog.display.invalidEnum", TryCall(() => EditorUtility.DisplayDialog("Title", "Message", "OK", (DialogOptOutDecisionType)7, KeySession)));

            EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, KeySession, true);
            Add("dialog.display.optOut.session.3arg", TryCall(() => EditorUtility.DisplayDialog("Title", "Message", "OK", DialogOptOutDecisionType.ForThisSession, KeySession)));
            Add("dialog.display.optOut.session.4arg", TryCall(() => EditorUtility.DisplayDialog("Title", "Message", "OK", "Cancel", DialogOptOutDecisionType.ForThisSession, KeySession)));
            Add("dialog.display.optOut.emptyArgs", TryCall(() => EditorUtility.DisplayDialog("", "", "", "", DialogOptOutDecisionType.ForThisSession, KeySession)));

            EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, KeyMachine, true);
            Add("dialog.display.optOut.machine.4arg", TryCall(() => EditorUtility.DisplayDialog("Title", "Message", "OK", "Cancel", DialogOptOutDecisionType.ForThisMachine, KeyMachine)));

            // DisplayDialogComplex validation and batch behavior
            Add("dialog.complex.normal", TryCall(() => EditorUtility.DisplayDialogComplex("Title", "Message", "OK", "Cancel", "Alt")));
            Add("dialog.complex.emptyButtons", TryCall(() => EditorUtility.DisplayDialogComplex("Title", "Message", "", null, "")));
            Add("dialog.complex.emptyText", TryCall(() => EditorUtility.DisplayDialogComplex("", null, "OK", "Cancel", "Alt")));
            Add("dialog.complex.onlyAlt", TryCall(() => EditorUtility.DisplayDialogComplex("Title", null, null, "", "Alt")));
            Add("dialog.complex.onlyCancel", TryCall(() => EditorUtility.DisplayDialogComplex(null, "Message", "", "Cancel", null)));

            // ------------------------------------------------------------------ 2. InternalEditorUtility.IsMobilePlatform
            var mobilePairs = new List<string>();
            var seenInts = new HashSet<int>();
            foreach (BuildTarget bt in Enum.GetValues(typeof(BuildTarget)))
            {
                int iv = (int)bt;
                if (!seenInts.Add(iv)) continue;
                mobilePairs.Add(iv + ":" + bt + "=" + (InternalEditorUtility.IsMobilePlatform(bt) ? "1" : "0"));
            }
            mobilePairs.Sort((a, b) => int.Parse(a.Split(':')[0]).CompareTo(int.Parse(b.Split(':')[0])));
            Add("mobile.enumValues", string.Join("|", mobilePairs));
            int[] extras = { -99, -2, -1, 0, 1, 50, 9999 };
            Add("mobile.extraInts", string.Join("|", extras.Select(i => i + "=" + (InternalEditorUtility.IsMobilePlatform((BuildTarget)i) ? "1" : "0"))));

            // ------------------------------------------------------------------ 3. InternalEditorUtility.RemoveTag (Edit mode)
            string FileBytes() => Convert.ToBase64String(File.ReadAllBytes(SettingsPath));
            string Contents() => string.Join("|", InternalEditorUtility.tags);
            string beforeCold = FileBytes();

            // Cold RemoveTag of non-existent tag before loading TagManager
            InternalEditorUtility.RemoveTag("ColdMissingTag");
            var manager = AssetDatabase.LoadAllAssetsAtPath(SettingsPath)[0];
            var serialized = new SerializedObject(manager);
            var tagsProp = serialized.FindProperty("tags");
            Add("removetag.coldMissing", "dirty=" + EditorUtility.IsDirty(manager) + "|sameFile=" + (beforeCold == FileBytes()) + "|count=" + tagsProp.arraySize);

            // Worker thread checks
            int dirtyBeforeThread = EditorUtility.GetDirtyCount(manager);
            string WorkerRemove(string t)
            {
                try { InternalEditorUtility.RemoveTag(t); return "ok"; }
                catch (Exception e) { return e.GetType().Name + "|" + e.Message; }
            }
            var worker = Task.Run(() => new[] { WorkerRemove("WorkerTag"), WorkerRemove(null) });
            if (!worker.Wait(TimeSpan.FromSeconds(10))) throw new TimeoutException("RemoveTag worker timeout");
            Add("removetag.thread.value", worker.Result[0]);
            Add("removetag.thread.null", worker.Result[1]);
            Add("removetag.thread.dirtyDelta", EditorUtility.GetDirtyCount(manager) - dirtyBeforeThread);

            // Populate tags
            string[] seed = { "Alpha", "Beta", "Gamma", "Delta", "Fancy: Cat", "Hash\n#Tail", "null", "~", "Tag\U0001F48E", "Tag\u00a0" };
            foreach (var t in seed) InternalEditorUtility.AddTag(t);
            AssetDatabase.SaveAssets();
            string afterSeedFile = FileBytes();
            serialized.Update();
            int baseDirty = EditorUtility.GetDirtyCount(manager);
            Add("removetag.seeded", "tags=" + Contents() + "|serCount=" + tagsProp.arraySize + "|dirty=" + EditorUtility.IsDirty(manager));

            var goA = new GameObject("RemoveTagGoA");
            var go = new GameObject("RemoveTagGo");
            var goC = new GameObject("RemoveTagGoC");
            var go2 = new GameObject("RemoveTagGo2");
            goA.tag = "Alpha";
            go.tag = "Beta";
            goC.tag = "Gamma";

            // Remove middle tag that is currently assigned to a GameObject
            InternalEditorUtility.RemoveTag("Beta");
            int serBefore = tagsProp.arraySize;
            serialized.Update();
            int serAfter = tagsProp.arraySize;
            Add("removetag.middle",
                "tags=" + Contents()
                + "|serBefore=" + serBefore
                + "|serAfter=" + serAfter
                + "|dirty=" + EditorUtility.IsDirty(manager)
                + "|dirtyDelta=" + (EditorUtility.GetDirtyCount(manager) - baseDirty)
                + "|sameFile=" + (afterSeedFile == FileBytes()));

            Add("removetag.neighbors.tags", "A=" + goA.tag + "|B=" + go.tag + "|C=" + goC.tag);
            Add("removetag.removedGo.compare", TryCall(() => go.CompareTag("Beta")));
            Add("removetag.removedGo.find", TryCall(() => GameObject.FindWithTag("Beta")));
            Add("removetag.removedGo.assignOther", TryCall(() => { go2.tag = "Beta"; return go2.tag; }));

            void RemoveStep(string key, string tag)
            {
                int d0 = EditorUtility.GetDirtyCount(manager);
                string call = TryCall(() => { InternalEditorUtility.RemoveTag(tag); return "ok"; });
                serialized.Update();
                Add("removetag." + key,
                    call
                    + "|dirtyDelta=" + (EditorUtility.GetDirtyCount(manager) - d0)
                    + "|dirty=" + EditorUtility.IsDirty(manager)
                    + "|serCount=" + tagsProp.arraySize
                    + "|sameFile=" + (afterSeedFile == FileBytes())
                    + "|tags=" + Contents());
            }

            RemoveStep("missingAgain", "Beta");
            RemoveStep("builtin.player", "Player");
            RemoveStep("builtin.untagged", "Untagged");
            RemoveStep("null", null);
            RemoveStep("empty", "");
            RemoveStep("caseMismatch", "alpha");

            // Remove special-char tags & save
            foreach (var t in new[] { "Fancy: Cat", "Hash\n#Tail", "null", "~", "Tag\U0001F48E", "Tag\u00a0" })
                InternalEditorUtility.RemoveTag(t);
            Add("removetag.beforeSpecialSave", "tags=" + Contents());
            AssetDatabase.SaveAssets();
            serialized.Update();
            Add("removetag.afterSpecialSave", "tags=" + Contents() + "|serCount=" + tagsProp.arraySize + "|dirty=" + EditorUtility.IsDirty(manager) + "|file=" + FileBytes());

            // Remove ALL remaining custom tags -> empty tags list on disk
            InternalEditorUtility.RemoveTag("Alpha");
            InternalEditorUtility.RemoveTag("Gamma");
            InternalEditorUtility.RemoveTag("Delta");
            serialized.Update();
            Add("removetag.allRemovedBeforeSave", "tags=" + Contents() + "|serCount=" + tagsProp.arraySize + "|dirty=" + EditorUtility.IsDirty(manager));
            AssetDatabase.SaveAssets();
            Add("removetag.allRemovedAfterSave", "tags=" + Contents() + "|dirty=" + EditorUtility.IsDirty(manager) + "|file=" + FileBytes());

            // Add a tag back after empty
            InternalEditorUtility.AddTag("AfterEmpty");
            AssetDatabase.SaveAssets();
            Add("removetag.afterReAddSave", "tags=" + Contents() + "|file=" + FileBytes());

            Object.DestroyImmediate(goA);
            Object.DestroyImmediate(go);
            Object.DestroyImmediate(goC);
            Object.DestroyImmediate(go2);

            rows.Add("{\"k\":\"complete\",\"v\":true}");
            File.WriteAllLines(Path.Combine(outDir, "values.jsonl"), rows, new UTF8Encoding(false));
        }
        finally
        {
            Application.logMessageReceived -= onLog;
            EditorPrefs.DeleteKey(KeyMachine);
            EditorPrefs.DeleteKey(KeySession);
            EditorPrefs.DeleteKey("");
            SessionState.EraseBool(KeyMachine);
            SessionState.EraseBool(KeySession);
            SessionState.EraseBool("");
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

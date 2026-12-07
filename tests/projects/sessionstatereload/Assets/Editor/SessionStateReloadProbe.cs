using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using UnityEditor;
using UnityEditor.Compilation;
using UnityEditor.SceneManagement;
using UnityEngine;

/// <summary>
/// UnityEditor.SessionState persistence across EditorUtility.RequestScriptReload() and
/// CompilationPipeline.RequestScriptCompilation() domain reloads in Play mode:
/// - Fresh-session initial empty state and reload-guard pattern checked in [InitializeOnLoad]
/// - All 6 value types (Bool, Int, Float, String, Vector3, IntArray), including NaN/Inf/-0.0f/subnormal
///   bit preservation, empty/null strings and int arrays, Unicode/control chars, defensive array cloning
/// - Null key aliasing empty string ("") across reloads
/// - Cross-type store independence and Bool/Int shared integer store before and after reload
/// - Values written inside AssemblyReloadEvents.beforeAssemblyReload visible in reloaded [InitializeOnLoad]
/// - Mutations and Erase* surviving a second consecutive reload (RequestScriptCompilation)
/// </summary>
[InitializeOnLoad]
public static class SessionStateReloadProbe
{
    const string Variable = "SESSION_STATE_RELOAD_OUT";
    const int Settle = 15;
    const double WaitSeconds = 15.0;

    static string Out => Environment.GetEnvironmentVariable(Variable);
    static string EventLog => Path.Combine(Out, "events.log");
    static string StateFile => Path.Combine(Out, "state.txt");
    static string FactsFile => Path.Combine(Out, "facts.log");

    static int s_Wait;
    static double s_PhaseStart;

    static SessionStateReloadProbe()
    {
        if (string.IsNullOrEmpty(Out)) return;
        Directory.CreateDirectory(Out);

        int step = Step;
        if (step == 1 && !HasLogged("iol.round1"))
        {
            LogEvent("iol.round1");
            PutFact("round1.iol.guard", SessionState.GetBool("probe.guard", false).ToString());
            PutFact("round1.iol.beforeReload", SessionState.GetString("probe.beforeReload", "<missing>"));
            PutFact("round1.iol.beforeCount", SessionState.GetInt("probe.beforeCount", -1).ToString(CultureInfo.InvariantCulture));
        }
        else if (step == 2 && !HasLogged("iol.round2"))
        {
            LogEvent("iol.round2");
            PutFact("round2.iol.guard", SessionState.GetBool("probe.guard", false).ToString());
            PutFact("round2.iol.beforeCount", SessionState.GetInt("probe.beforeCount", -1).ToString(CultureInfo.InvariantCulture));
            PutFact("round2.iol.added", SessionState.GetString("probe.round2.added", "<missing>"));
        }

        AssemblyReloadEvents.beforeAssemblyReload += () =>
        {
            int curStep = Step;
            if (curStep == 1 || curStep == 2)
            {
                SessionState.SetString("probe.beforeReload", "written-in-before-" + curStep);
                SessionState.SetInt("probe.beforeCount", SessionState.GetInt("probe.beforeCount", 0) + 1);
            }
            LogEvent("beforeAssemblyReload");
        };
        AssemblyReloadEvents.afterAssemblyReload += () => LogEvent("afterAssemblyReload");
        EditorApplication.update += Tick;
    }

    public static void Record()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        EditorApplication.EnterPlaymode();
    }

    static int Step
    {
        get => File.Exists(StateFile) ? int.Parse(File.ReadAllText(StateFile), CultureInfo.InvariantCulture) : 0;
        set => File.WriteAllText(StateFile, value.ToString(CultureInfo.InvariantCulture));
    }

    static void LogEvent(string line) => File.AppendAllText(EventLog, line + "\n");

    static bool HasLogged(string line) =>
        File.Exists(EventLog) && File.ReadAllLines(EventLog).Any(l => l == line);

    static bool HasReloadFinishedInRound(int round)
    {
        if (!File.Exists(EventLog)) return false;
        var lines = File.ReadAllLines(EventLog);
        int begin = Array.LastIndexOf(lines, "round " + round);
        if (begin < 0) return false;
        return lines.Skip(begin + 1).Any(l => l == "afterAssemblyReload");
    }

    static void PutFact(string key, string value) =>
        File.AppendAllText(FactsFile, key + "\t" + EscapeTabLine(value) + "\n", new UTF8Encoding(false));

    static string EscapeTabLine(string s)
    {
        if (s == null) return "<null>";
        var sb = new StringBuilder(s.Length);
        foreach (char c in s)
        {
            switch (c)
            {
                case '\\': sb.Append("\\\\"); break;
                case '\n': sb.Append("\\n"); break;
                case '\r': sb.Append("\\r"); break;
                case '\t': sb.Append("\\t"); break;
                case '\0': sb.Append("\\0"); break;
                default: sb.Append(c); break;
            }
        }
        return sb.ToString();
    }

    static string FloatBits(float v) => BitConverter.SingleToInt32Bits(v).ToString("X8", CultureInfo.InvariantCulture);

    static string Vec3Bits(Vector3 v) =>
        FloatBits(v.x) + "," + FloatBits(v.y) + "," + FloatBits(v.z);

    static string IntArrText(int[] arr) =>
        arr == null ? "<null>" : "[" + string.Join(",", arr.Select(x => x.ToString(CultureInfo.InvariantCulture))) + "]";

    static void RecordBoolIntSharing(string prefix)
    {
        PutFact(prefix + ".boolint.a.bool", SessionState.GetBool("probe.boolint.a", false).ToString());
        PutFact(prefix + ".boolint.a.int", SessionState.GetInt("probe.boolint.a", -1).ToString(CultureInfo.InvariantCulture));
        PutFact(prefix + ".boolint.b.bool", SessionState.GetBool("probe.boolint.b", false).ToString());
        PutFact(prefix + ".boolint.b.int", SessionState.GetInt("probe.boolint.b", -1).ToString(CultureInfo.InvariantCulture));
        PutFact(prefix + ".boolint.c.bool", SessionState.GetBool("probe.boolint.c", true).ToString());
        PutFact(prefix + ".boolint.c.int", SessionState.GetInt("probe.boolint.c", -1).ToString(CultureInfo.InvariantCulture));
        PutFact(prefix + ".boolint.d.bool", SessionState.GetBool("probe.boolint.d", true).ToString());
        PutFact(prefix + ".boolint.d.int", SessionState.GetInt("probe.boolint.d", -9).ToString(CultureInfo.InvariantCulture));
    }

    static void Tick()
    {
        if (!EditorApplication.isPlaying) return;
        int step = Step;
        if (step >= 99) return;

        // Step 0: record clean initial state, populate all SessionState types & controls, then RequestScriptReload.
        if (step == 0)
        {
            if (++s_Wait < Settle) return;
            s_Wait = 0;

            PutFact("initial.guard", SessionState.GetBool("probe.guard", false).ToString());
            PutFact("initial.int", SessionState.GetInt("probe.int.pos", -7).ToString(CultureInfo.InvariantCulture));
            PutFact("initial.float", FloatBits(SessionState.GetFloat("probe.float.val", -3.25f)));
            PutFact("initial.str", SessionState.GetString("probe.str.ascii", "default"));
            PutFact("initial.vec3", Vec3Bits(SessionState.GetVector3("probe.vec3.val", new Vector3(1, 2, 3))));
            PutFact("initial.arr", IntArrText(SessionState.GetIntArray("probe.arr.vals", new[] { 99 })));

            // Reload-guard pattern (sets bool guard before RequestScriptReload).
            SessionState.SetBool("probe.guard", true);
            SessionState.SetBool("probe.bool.true", true);
            SessionState.SetBool("probe.bool.false", false);
            SessionState.SetBool("probe.bool.erased", true);
            SessionState.EraseBool("probe.bool.erased");

            // Ints.
            SessionState.SetInt("probe.int.pos", 42);
            SessionState.SetInt("probe.int.neg", -123456);
            SessionState.SetInt("probe.int.min", int.MinValue);
            SessionState.SetInt("probe.int.max", int.MaxValue);
            SessionState.SetInt("probe.int.zero", 0);
            SessionState.SetInt("probe.int.erased", 77);
            SessionState.EraseInt("probe.int.erased");

            // Floats (exact IEEE-754 bit patterns).
            SessionState.SetFloat("probe.float.val", 2.5f);
            SessionState.SetFloat("probe.float.negZero", -0.0f);
            SessionState.SetFloat("probe.float.nan", float.NaN);
            SessionState.SetFloat("probe.float.posInf", float.PositiveInfinity);
            SessionState.SetFloat("probe.float.negInf", float.NegativeInfinity);
            SessionState.SetFloat("probe.float.subnormal", float.Epsilon);
            SessionState.SetFloat("probe.float.erased", 9.5f);
            SessionState.EraseFloat("probe.float.erased");

            // Strings.
            SessionState.SetString("probe.str.ascii", "hello world");
            SessionState.SetString("probe.str.empty", "");
            SessionState.SetString("probe.str.null", null);
            SessionState.SetString("probe.str.special", "line1\nline2\r\n\t\"quoted\"\\slash");
            SessionState.SetString("probe.str.unicode", "\u03B1\u03B2\u03B3 \u65E5\u672C\u8A9E \U0001F680");
            SessionState.SetString("probe.str.erased", "bye");
            SessionState.EraseString("probe.str.erased");

            // Vector3s.
            SessionState.SetVector3("probe.vec3.val", new Vector3(1.5f, -2.25f, 3.75f));
            SessionState.SetVector3("probe.vec3.special", new Vector3(-0.0f, float.NaN, float.NegativeInfinity));
            SessionState.SetVector3("probe.vec3.erased", new Vector3(9, 8, 7));
            SessionState.EraseVector3("probe.vec3.erased");

            // IntArrays.
            var srcArr = new[] { int.MinValue, -1, 0, 1, int.MaxValue };
            SessionState.SetIntArray("probe.arr.vals", srcArr);
            srcArr[0] = 999; // Mutating caller array after SetIntArray must not affect stored array.
            SessionState.SetIntArray("probe.arr.empty", Array.Empty<int>());
            SessionState.SetIntArray("probe.arr.null", null);
            SessionState.SetIntArray("probe.arr.erased", new[] { 1, 2 });
            SessionState.EraseIntArray("probe.arr.erased");

            // Null keys alias "".
            SessionState.SetInt(null, 555);
            SessionState.SetFloat(null, 1.25f);
            SessionState.SetString(null, "null-key-str");
            SessionState.SetVector3(null, new Vector3(7, 8, 9));
            SessionState.SetIntArray(null, new[] { 3, 4 });

            // Cross-type independence on one key.
            SessionState.SetInt("probe.cross", 99);
            SessionState.SetFloat("probe.cross", 3.5f);
            SessionState.SetString("probe.cross", "cross-str");
            SessionState.SetVector3("probe.cross", new Vector3(1, 2, 3));
            SessionState.SetIntArray("probe.cross", new[] { 5, 6 });

            // Bool/Int shared store.
            SessionState.SetBool("probe.boolint.a", true);
            SessionState.SetInt("probe.boolint.b", 42);
            SessionState.SetInt("probe.boolint.c", 0);
            SessionState.SetInt("probe.boolint.d", 7);
            SessionState.EraseBool("probe.boolint.d");
            RecordBoolIntSharing("before");

            Step = 1;
            LogEvent("round 1");
            s_PhaseStart = EditorApplication.timeSinceStartup;
            EditorUtility.RequestScriptReload();
            return;
        }

        // Step 1: verify everything survived RequestScriptReload(), mutate/erase, then RequestScriptCompilation().
        if (step == 1)
        {
            if (!HasReloadFinishedInRound(1) && EditorApplication.timeSinceStartup - s_PhaseStart < WaitSeconds) return;
            if (++s_Wait < Settle) return;
            s_Wait = 0;

            PutFact("round1.guard", SessionState.GetBool("probe.guard", false).ToString());
            PutFact("round1.bool.true", SessionState.GetBool("probe.bool.true", false).ToString());
            PutFact("round1.bool.false", SessionState.GetBool("probe.bool.false", true).ToString());
            PutFact("round1.bool.erased", SessionState.GetBool("probe.bool.erased", true).ToString());

            PutFact("round1.int.pos", SessionState.GetInt("probe.int.pos", -1).ToString(CultureInfo.InvariantCulture));
            PutFact("round1.int.neg", SessionState.GetInt("probe.int.neg", 0).ToString(CultureInfo.InvariantCulture));
            PutFact("round1.int.min", SessionState.GetInt("probe.int.min", 0).ToString(CultureInfo.InvariantCulture));
            PutFact("round1.int.max", SessionState.GetInt("probe.int.max", 0).ToString(CultureInfo.InvariantCulture));
            PutFact("round1.int.zero", SessionState.GetInt("probe.int.zero", -1).ToString(CultureInfo.InvariantCulture));
            PutFact("round1.int.erased", SessionState.GetInt("probe.int.erased", -9).ToString(CultureInfo.InvariantCulture));

            PutFact("round1.float.val", FloatBits(SessionState.GetFloat("probe.float.val", -1f)));
            PutFact("round1.float.negZero", FloatBits(SessionState.GetFloat("probe.float.negZero", 1f)));
            PutFact("round1.float.nan", float.IsNaN(SessionState.GetFloat("probe.float.nan", 1f)).ToString());
            PutFact("round1.float.posInf", FloatBits(SessionState.GetFloat("probe.float.posInf", 1f)));
            PutFact("round1.float.negInf", FloatBits(SessionState.GetFloat("probe.float.negInf", 1f)));
            PutFact("round1.float.subnormal", FloatBits(SessionState.GetFloat("probe.float.subnormal", 1f)));
            PutFact("round1.float.erased", FloatBits(SessionState.GetFloat("probe.float.erased", -4.5f)));

            PutFact("round1.str.ascii", SessionState.GetString("probe.str.ascii", "<def>"));
            PutFact("round1.str.empty", "len=" + SessionState.GetString("probe.str.empty", "<def>").Length);
            PutFact("round1.str.null", "len=" + SessionState.GetString("probe.str.null", "<def>").Length);
            PutFact("round1.str.special", SessionState.GetString("probe.str.special", "<def>"));
            PutFact("round1.str.unicode", SessionState.GetString("probe.str.unicode", "<def>"));
            PutFact("round1.str.erased", SessionState.GetString("probe.str.erased", "<def>"));

            PutFact("round1.vec3.val", Vec3Bits(SessionState.GetVector3("probe.vec3.val", Vector3.zero)));
            var vSpecial = SessionState.GetVector3("probe.vec3.special", Vector3.one);
            PutFact("round1.vec3.special", FloatBits(vSpecial.x) + ",nan=" + float.IsNaN(vSpecial.y) + "," + FloatBits(vSpecial.z));
            PutFact("round1.vec3.erased", Vec3Bits(SessionState.GetVector3("probe.vec3.erased", new Vector3(4, 5, 6))));

            var arr = SessionState.GetIntArray("probe.arr.vals", null);
            PutFact("round1.arr.vals", IntArrText(arr));
            if (arr != null && arr.Length > 0) arr[0] = 12345;
            PutFact("round1.arr.vals.copy", IntArrText(SessionState.GetIntArray("probe.arr.vals", null)));
            PutFact("round1.arr.empty", IntArrText(SessionState.GetIntArray("probe.arr.empty", new[] { 9 })));
            PutFact("round1.arr.null", IntArrText(SessionState.GetIntArray("probe.arr.null", new[] { 9 })));
            PutFact("round1.arr.erased", IntArrText(SessionState.GetIntArray("probe.arr.erased", new[] { 8, 9 })));

            // Null keys alias "".
            PutFact("round1.nullkey.int.null", SessionState.GetInt(null, -1).ToString(CultureInfo.InvariantCulture));
            PutFact("round1.nullkey.int.empty", SessionState.GetInt("", -1).ToString(CultureInfo.InvariantCulture));
            PutFact("round1.nullkey.float.null", FloatBits(SessionState.GetFloat(null, -1f)));
            PutFact("round1.nullkey.float.empty", FloatBits(SessionState.GetFloat("", -1f)));
            PutFact("round1.nullkey.str.null", SessionState.GetString(null, "<def>"));
            PutFact("round1.nullkey.str.empty", SessionState.GetString("", "<def>"));
            PutFact("round1.nullkey.vec3.null", Vec3Bits(SessionState.GetVector3(null, Vector3.zero)));
            PutFact("round1.nullkey.vec3.empty", Vec3Bits(SessionState.GetVector3("", Vector3.zero)));
            PutFact("round1.nullkey.arr.null", IntArrText(SessionState.GetIntArray(null, null)));
            PutFact("round1.nullkey.arr.empty", IntArrText(SessionState.GetIntArray("", null)));

            // Cross-type independence.
            PutFact("round1.cross.int", SessionState.GetInt("probe.cross", -1).ToString(CultureInfo.InvariantCulture));
            PutFact("round1.cross.float", FloatBits(SessionState.GetFloat("probe.cross", -1f)));
            PutFact("round1.cross.str", SessionState.GetString("probe.cross", "<def>"));
            PutFact("round1.cross.vec3", Vec3Bits(SessionState.GetVector3("probe.cross", Vector3.zero)));
            PutFact("round1.cross.arr", IntArrText(SessionState.GetIntArray("probe.cross", null)));

            RecordBoolIntSharing("round1");

            PutFact("round1.beforeReload", SessionState.GetString("probe.beforeReload", "<missing>"));
            PutFact("round1.beforeCount", SessionState.GetInt("probe.beforeCount", -1).ToString(CultureInfo.InvariantCulture));

            // Round 2: overwrite, erase, add, then trigger RequestScriptCompilation.
            SessionState.SetInt("probe.int.pos", 100);
            SessionState.SetString("probe.str.ascii", "updated");
            SessionState.SetIntArray("probe.arr.vals", new[] { 9, 8, 7 });
            SessionState.EraseBool("probe.bool.true");
            SessionState.EraseFloat("probe.float.val");
            SessionState.EraseString("probe.str.unicode");
            SessionState.EraseVector3("probe.vec3.val");
            SessionState.EraseIntArray("probe.arr.empty");
            SessionState.EraseString(null);
            SessionState.SetString("probe.round2.added", "r2-ok");

            Step = 2;
            LogEvent("round 2");
            s_PhaseStart = EditorApplication.timeSinceStartup;
            CompilationPipeline.RequestScriptCompilation();
            return;
        }

        // Step 2: verify Round 2 updates, erasures, and Round 1 untouched keys all persisted.
        if (step == 2)
        {
            if (!HasReloadFinishedInRound(2) && EditorApplication.timeSinceStartup - s_PhaseStart < WaitSeconds) return;
            if (++s_Wait < Settle) return;
            s_Wait = 0;

            PutFact("round2.guard", SessionState.GetBool("probe.guard", false).ToString());
            PutFact("round2.int.pos", SessionState.GetInt("probe.int.pos", -1).ToString(CultureInfo.InvariantCulture));
            PutFact("round2.int.min", SessionState.GetInt("probe.int.min", 0).ToString(CultureInfo.InvariantCulture));
            PutFact("round2.str.ascii", SessionState.GetString("probe.str.ascii", "<def>"));
            PutFact("round2.str.special", SessionState.GetString("probe.str.special", "<def>"));
            PutFact("round2.arr.vals", IntArrText(SessionState.GetIntArray("probe.arr.vals", null)));
            PutFact("round2.bool.true.erased", SessionState.GetBool("probe.bool.true", false).ToString());
            PutFact("round2.float.val.erased", FloatBits(SessionState.GetFloat("probe.float.val", -2.5f)));
            PutFact("round2.str.unicode.erased", SessionState.GetString("probe.str.unicode", "<gone>"));
            PutFact("round2.vec3.val.erased", Vec3Bits(SessionState.GetVector3("probe.vec3.val", new Vector3(1, 1, 1))));
            PutFact("round2.arr.empty.erased", IntArrText(SessionState.GetIntArray("probe.arr.empty", new[] { 42 })));
            PutFact("round2.nullkey.str.erased", SessionState.GetString("", "<gone>"));
            PutFact("round2.nullkey.int.kept", SessionState.GetInt("", -1).ToString(CultureInfo.InvariantCulture));
            PutFact("round2.added", SessionState.GetString("probe.round2.added", "<missing>"));
            PutFact("round2.beforeReload", SessionState.GetString("probe.beforeReload", "<missing>"));
            PutFact("round2.beforeCount", SessionState.GetInt("probe.beforeCount", -1).ToString(CultureInfo.InvariantCulture));

            Step = 99;
            Finish();
        }
    }

    static void Finish()
    {
        var rows = new StringBuilder();
        void Put(string key, string value) =>
            rows.Append("{\"k\":\"").Append(key).Append("\",\"v\":\"")
                .Append(value.Replace("\\", "\\\\").Replace("\"", "\\\"")).Append("\"}\n");

        if (File.Exists(FactsFile))
        {
            foreach (var line in File.ReadAllLines(FactsFile, Encoding.UTF8))
            {
                int tab = line.IndexOf('\t');
                if (tab > 0) Put(line.Substring(0, tab), line.Substring(tab + 1));
            }
        }
        rows.Append("{\"k\":\"complete\",\"v\":true}\n");
        File.WriteAllText(Path.Combine(Out, "values.jsonl"), rows.ToString(), new UTF8Encoding(false));
        EditorApplication.Exit(0);
    }
}

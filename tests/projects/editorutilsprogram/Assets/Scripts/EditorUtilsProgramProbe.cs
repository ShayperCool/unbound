#pragma warning disable 0618
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Threading;
using UnityEditor;
using UnityEngine;
using UnityEngine.SceneManagement;
using Debug = UnityEngine.Debug;
using Object = UnityEngine.Object;

public static class EditorUtilsProgramProbe
{
    static readonly StringBuilder s_Rows = new StringBuilder();
    const BindingFlags k_AnyStatic = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
    const BindingFlags k_AnyInstance = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;

    static readonly Assembly s_EditorAsm = typeof(EditorUtility).Assembly;

    sealed class AwakeFlagsRecorder : MonoBehaviour
    {
        public static HideFlags LastAwakeGoFlags;
        public static HideFlags LastAwakeTransformFlags;
        public static HideFlags LastAwakeCompFlags;
        public static bool LastAwakeSceneValid;
        public static string LastAwakeSceneName;
        void Awake()
        {
            LastAwakeGoFlags = gameObject.hideFlags;
            LastAwakeTransformFlags = transform.hideFlags;
            LastAwakeCompFlags = hideFlags;
            LastAwakeSceneValid = gameObject.scene.IsValid();
            LastAwakeSceneName = gameObject.scene.name;
        }
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Begin()
    {
        var output = Environment.GetEnvironmentVariable("EDITORUTILSPROGRAM_PROBE_OUT");
        if (string.IsNullOrEmpty(output)) return;
        try { Record(); }
        catch (Exception e) { Row("probe.error", e.ToString()); }
        finally { Finish(output); }
    }

    static void Finish(string output)
    {
        s_Rows.Append("{\"k\":\"complete\",\"v\":true}\n");
        Directory.CreateDirectory(output);
        File.WriteAllText(Path.Combine(output, "values.jsonl"), s_Rows.ToString());
        EditorApplication.Exit(0);
    }

    static void Record()
    {
        RecordProcessOutputStreamReader();
        RecordProgram();
        RecordPaths();
        RecordEditorUtilityDialogs();
        RecordEditorUtilityMisc();
        RecordEditorUtilityPrefabs();
        RecordEditorUtilityInspectorAndCustomMenus();
        RecordGameObjectUtility();
    }

    sealed class CapturingLogHandler : ILogHandler
    {
        public readonly List<string> Entries = new List<string>();
        public void LogFormat(LogType logType, Object context, string format, params object[] args)
        {
            string msg = (args == null || args.Length == 0) ? format : string.Format(CultureInfo.InvariantCulture, format, args);
            Entries.Add(logType + ":" + msg);
        }
        public void LogException(Exception exception, Object context) => Entries.Add("Exception:" + exception.GetType().Name + ":" + exception.Message);
    }

    static string CaptureLogs(Action action)
    {
        var prev = Debug.unityLogger.logHandler;
        var cap = new CapturingLogHandler();
        Debug.unityLogger.logHandler = cap;
        try { action(); }
        finally { Debug.unityLogger.logHandler = prev; }
        return string.Join("|", cap.Entries);
    }

    static string CatchTypeAndMessage(Action action)
    {
        try
        {
            action();
            return "none";
        }
        catch (TargetInvocationException tie) when (tie.InnerException != null)
        {
            return tie.InnerException.GetType().Name + ":" + tie.InnerException.Message;
        }
        catch (Exception e)
        {
            return e.GetType().Name + ":" + e.Message;
        }
    }

    static int Sign(int n) => n < 0 ? -1 : (n > 0 ? 1 : 0);

    static void RecordProcessOutputStreamReader()
    {
        var readerType = s_EditorAsm.GetType("UnityEditor.Utils.ProcessOutputStreamReader");
        Row("reader.type", readerType != null);
        if (readerType == null) return;

        var ctorFunc = readerType.GetConstructor(k_AnyInstance, null, new[] { typeof(Func<bool>), typeof(StreamReader) }, null);
        var getOutput = readerType.GetMethod("GetOutput", k_AnyInstance);
        var linesField = readerType.GetField("lines", k_AnyInstance);

        bool exited = false;
        using var ms = new MemoryStream(Encoding.UTF8.GetBytes("alpha\nbeta\r\ngamma\n"));
        using var sr = new StreamReader(ms, Encoding.UTF8);
        object reader = ctorFunc.Invoke(new object[] { (Func<bool>)(() => exited), sr });
        try
        {
            exited = true;
            var outLines = (string[])getOutput.Invoke(reader, null);
            Row("reader.func.output", string.Join("|", outLines));
            var list = (List<string>)linesField.GetValue(reader);
            Row("reader.func.linesCount", list.Count);
        }
        finally
        {
            ((IDisposable)reader).Dispose();
        }
    }

    static void RecordProgram()
    {
        var progType = s_EditorAsm.GetType("UnityEditor.Utils.Program");
        Row("prog.type", progType != null);
        if (progType == null) return;

        var ctorSi = progType.GetConstructor(k_AnyInstance, null, new[] { typeof(ProcessStartInfo) }, null);
        var ctorProt = progType.GetConstructor(k_AnyInstance, null, Type.EmptyTypes, null);
        var start0 = progType.GetMethod("Start", k_AnyInstance, null, Type.EmptyTypes, null);
        var startCb = progType.GetMethod("Start", k_AnyInstance, null, new[] { typeof(EventHandler) }, null);
        var getSi = progType.GetMethod("GetProcessStartInfo", k_AnyInstance);
        var logSi = progType.GetMethod("LogProcessStartInfo", k_AnyInstance);
        var retrieveSi = progType.GetMethod("RetrieveProcessStartInfo", k_AnyInstance);
        var getAll = progType.GetMethod("GetAllOutput", k_AnyInstance);
        var kill = progType.GetMethod("Kill", k_AnyInstance);
        var getStdin = progType.GetMethod("GetStandardInput", k_AnyInstance);
        var getStdout = progType.GetMethod("GetStandardOutput", k_AnyInstance);
        var getStdoutStr = progType.GetMethod("GetStandardOutputAsString", k_AnyInstance);
        var getStderr = progType.GetMethod("GetErrorOutput", k_AnyInstance);
        var getStderrStr = progType.GetMethod("GetErrorOutputAsString", k_AnyInstance);
        var wait0 = progType.GetMethod("WaitForExit", k_AnyInstance, null, Type.EmptyTypes, null);
        var waitMs = progType.GetMethod("WaitForExit", k_AnyInstance, null, new[] { typeof(int) }, null);
        var hasExitedProp = progType.GetProperty("HasExited", k_AnyInstance);
        var exitCodeProp = progType.GetProperty("ExitCode", k_AnyInstance);
        var idProp = progType.GetProperty("Id", k_AnyInstance);
        var procField = progType.GetField("_process", k_AnyInstance);

        // Protected default ctor + HasExited before Start + null _process
        var defProg = ctorProt.Invoke(null);
        try
        {
            Row("prog.default.hasProcess", procField.GetValue(defProg) != null);
            Row("prog.default.hasExitedBeforeStart", (bool)hasExitedProp.GetValue(defProg));
            var savedProc = (Process)procField.GetValue(defProg);
            procField.SetValue(defProg, null);
            Row("prog.nullProc.hasExited", CatchTypeAndMessage(() => _ = hasExitedProp.GetValue(defProg)));
            var nullInfo = (List<string>)retrieveSi.Invoke(defProg, null);
            Row("prog.nullProc.retrieve", string.Join("|", nullInfo));
            procField.SetValue(defProg, savedProc);
        }
        finally
        {
            ((IDisposable)defProg).Dispose();
        }

        // Echo stdout + stderr + exit code + callback + GetAllOutput + GetProcessStartInfo
        var si = new ProcessStartInfo("/bin/sh", "-c \"printf 'out1\\nout2\\n'; printf 'err1\\n' >&2; exit 7\"");
        si.EnvironmentVariables["MONO_PROBE_VAR"] = "hello_mono";
        using (var prog = (IDisposable)ctorSi.Invoke(new object[] { si }))
        {
            Row("prog.getSi.same", ReferenceEquals(getSi.Invoke(prog, null), si));
            var info = (List<string>)retrieveSi.Invoke(prog, null);
            Row("prog.retrieve.0", info[0]);
            Row("prog.retrieve.1", info[1]);
            Row("prog.retrieve.hasMonoVar", info.Contains("MONO_PROBE_VAR: hello_mono"));

            var prevOut = Console.Out;
            var sw = new StringWriter();
            Console.SetOut(sw);
            try { logSi.Invoke(prog, null); }
            finally { Console.SetOut(prevOut); }
            var loggedLines = sw.ToString().Replace("\r\n", "\n").Split('\n', StringSplitOptions.RemoveEmptyEntries);
            Row("prog.logSi.matchesRetrieve", loggedLines.SequenceEqual(info));

            var exitedSignal = new ManualResetEventSlim(false);
            EventHandler cb = (s, e) => exitedSignal.Set();
            startCb.Invoke(prog, new object[] { cb });
            wait0.Invoke(prog, null);
            bool cbFired = exitedSignal.Wait(5000);
            Row("prog.run.hasExited", (bool)hasExitedProp.GetValue(prog));
            Row("prog.run.exitCode", (int)exitCodeProp.GetValue(prog));
            Row("prog.run.idPositive", (int)idProp.GetValue(prog) > 0);
            Row("prog.run.cbFired", cbFired);
            Row("prog.run.stdout", string.Join("|", (string[])getStdout.Invoke(prog, null)));
            Row("prog.run.stdoutStr", ((string)getStdoutStr.Invoke(prog, null)).Replace("\r\n", "\n"));
            Row("prog.run.stderr", string.Join("|", (string[])getStderr.Invoke(prog, null)));
            Row("prog.run.stderrStr", ((string)getStderrStr.Invoke(prog, null)).Replace("\r\n", "\n"));
            Row("prog.run.allOutput", ((string)getAll.Invoke(prog, null)).Replace("\r\n", "\n"));
        }

        // StandardInput round-trip via cat
        var catSi = new ProcessStartInfo("/bin/sh", "-c \"cat\"");
        using (var prog = (IDisposable)ctorSi.Invoke(new object[] { catSi }))
        {
            start0.Invoke(prog, null);
            var stdin = (Stream)getStdin.Invoke(prog, null);
            byte[] payload = Encoding.UTF8.GetBytes("stdin_line1\nstdin_line2\n");
            stdin.Write(payload, 0, payload.Length);
            stdin.Flush();
            stdin.Close();
            bool waitedTrue = (bool)waitMs.Invoke(prog, new object[] { 5000 });
            Row("prog.stdin.waitMsTrue", waitedTrue);
            Row("prog.stdin.stdout", string.Join("|", (string[])getStdout.Invoke(prog, null)));
            Row("prog.stdin.exitCode", (int)exitCodeProp.GetValue(prog));
        }

        // WaitForExit(timeout) false + Kill
        var sleepSi = new ProcessStartInfo("/bin/sh", "-c \"sleep 30\"");
        using (var prog = (IDisposable)ctorSi.Invoke(new object[] { sleepSi }))
        {
            start0.Invoke(prog, null);
            bool waited = (bool)waitMs.Invoke(prog, new object[] { 30 });
            bool exitedBeforeKill = (bool)hasExitedProp.GetValue(prog);
            kill.Invoke(prog, null);
            bool exitedAfterKill = (bool)hasExitedProp.GetValue(prog);
            Row("prog.kill.waitTimeoutFalse", waited);
            Row("prog.kill.before", exitedBeforeKill);
            Row("prog.kill.after", exitedAfterKill);
        }

        // Responsefile in RetrieveProcessStartInfo
        Directory.CreateDirectory("Temp");
        string rspPath = "Temp/UnityTempFileProbeRsp";
        File.WriteAllText(rspPath, "rsp-content-123");
        try
        {
            var rspSi = new ProcessStartInfo("/bin/sh", "@" + rspPath);
            using var prog = (IDisposable)ctorSi.Invoke(new object[] { rspSi });
            var info = (List<string>)retrieveSi.Invoke(prog, null);
            int idx = info.FindIndex(l => l.StartsWith("Responsefile:", StringComparison.Ordinal));
            Row("prog.rsp.header", idx >= 0 ? info[idx] : "missing");
            Row("prog.rsp.body", idx >= 0 && idx + 1 < info.Count ? info[idx + 1] : "missing");
        }
        finally
        {
            if (File.Exists(rspPath)) File.Delete(rspPath);
        }
    }

    static void RecordPaths()
    {
        var pathsType = s_EditorAsm.GetType("UnityEditor.Utils.Paths");
        Row("paths.type", pathsType != null);
        if (pathsType == null) return;

        var invalidField = pathsType.GetField("invalidFilenameChars", k_AnyStatic);
        var invalidChars = (char[])invalidField.GetValue(null);
        Row("paths.invalidChars", string.Join(",", invalidChars.OrderBy(c => (int)c).Select(c => ((int)c).ToString("X2", CultureInfo.InvariantCulture))));

        var getFileOrFolder = pathsType.GetMethod("GetFileOrFolderName", k_AnyStatic);
        var createTempDir = pathsType.GetMethod("CreateTempDirectory", k_AnyStatic);
        var areEqual = pathsType.GetMethod("AreEqual", k_AnyStatic);
        var checkDir = pathsType.GetMethod("CheckValidAssetPathAndThatDirectoryExists", k_AnyStatic);
        var validLog = pathsType.GetMethod("IsValidAssetPathWithErrorLogging", k_AnyStatic);
        var validAsset1 = pathsType.GetMethod("IsValidAssetPath", k_AnyStatic, null, new[] { typeof(string) }, null);
        var validAsset2 = pathsType.GetMethod("IsValidAssetPath", k_AnyStatic, null, new[] { typeof(string), typeof(string) }, null);
        var validAsset3 = pathsType.GetMethod("IsValidAssetPath", k_AnyStatic, null, new[] { typeof(string), typeof(string), typeof(string).MakeByRefType() }, null);
        var validFile1 = pathsType.GetMethod("IsValidFilename", k_AnyStatic, null, new[] { typeof(string) }, null);
        var validFile2 = pathsType.GetMethod("IsValidFilename", k_AnyStatic, null, new[] { typeof(string), typeof(string) }, null);
        var validFile3 = pathsType.GetMethod("IsValidFilename", k_AnyStatic, null, new[] { typeof(string), typeof(string), typeof(string).MakeByRefType() }, null);
        var makeValid = pathsType.GetMethod("MakeValidFileName", k_AnyStatic);
        var makeRel = pathsType.GetMethod("MakeRelativePath", k_AnyStatic);

        // CreateTempDirectory + GetFileOrFolderName
        string tmp1 = (string)createTempDir.Invoke(null, null);
        string tmp2 = (string)createTempDir.Invoke(null, null);
        try
        {
            Row("paths.createTemp.exists", Directory.Exists(tmp1) && Directory.Exists(tmp2));
            Row("paths.createTemp.distinct", tmp1 != tmp2);
            Row("paths.createTemp.inTemp", Path.GetFullPath(tmp1).StartsWith(Path.GetFullPath(Path.GetTempPath()), StringComparison.Ordinal));

            string subDir = Path.Combine(tmp1, "MyFolder");
            Directory.CreateDirectory(subDir);
            string file = Path.Combine(subDir, "item.txt");
            File.WriteAllText(file, "x");
            Row("paths.name.file", (string)getFileOrFolder.Invoke(null, new object[] { file }));
            Row("paths.name.dir", (string)getFileOrFolder.Invoke(null, new object[] { subDir }));
            Row("paths.name.dirSlash", (string)getFileOrFolder.Invoke(null, new object[] { subDir + "/" }));
            Row("paths.name.missing", CatchTypeAndMessage(() => getFileOrFolder.Invoke(null, new object[] { Path.Combine(tmp1, "nope") })).StartsWith("ArgumentException:Target '", StringComparison.Ordinal));
        }
        finally
        {
            if (Directory.Exists(tmp1)) Directory.Delete(tmp1, true);
            if (Directory.Exists(tmp2)) Directory.Delete(tmp2, true);
        }

        // AreEqual
        Row("paths.eq.nullNull", (bool)areEqual.Invoke(null, new object[] { null, null, false }));
        Row("paths.eq.emptyEmpty", (bool)areEqual.Invoke(null, new object[] { "", "", false }));
        Row("paths.eq.nullEmpty", (bool)areEqual.Invoke(null, new object[] { null, "", false }));
        Row("paths.eq.emptyNull", (bool)areEqual.Invoke(null, new object[] { "", null, false }));
        Row("paths.eq.dotNorm", (bool)areEqual.Invoke(null, new object[] { "Assets/./Scripts", "Assets/Scripts", false }));
        Row("paths.eq.caseSensitive", (bool)areEqual.Invoke(null, new object[] { "Assets/Foo", "Assets/foo", false }));
        Row("paths.eq.caseIgnore", (bool)areEqual.Invoke(null, new object[] { "Assets/Foo", "Assets/foo", true }));

        // IsValidAssetPath & IsValidFilename
        string InvokeValid3(MethodInfo mi, string path, string ext)
        {
            object[] args = { path, ext, null };
            bool ok = (bool)mi.Invoke(null, args);
            return ok + "|" + (args[2] ?? "<null>");
        }

        Row("paths.asset1.ok", (bool)validAsset1.Invoke(null, new object[] { "Assets/Foo/Bar.mat" }));
        Row("paths.asset1.empty", (bool)validAsset1.Invoke(null, new object[] { "" }));
        Row("paths.asset2.extOk", (bool)validAsset2.Invoke(null, new object[] { "Assets/Foo/Bar.MAT", ".mat" }));
        Row("paths.asset2.extBad", (bool)validAsset2.Invoke(null, new object[] { "Assets/Foo/Bar.txt", ".mat" }));
        Row("paths.asset3.ok", InvokeValid3(validAsset3, "Assets/Foo/Bar.mat", ".mat"));
        Row("paths.asset3.null", InvokeValid3(validAsset3, null, null));
        Row("paths.asset3.empty", InvokeValid3(validAsset3, "", null));
        Row("paths.asset3.trailingSlash", InvokeValid3(validAsset3, "Assets/Foo/", null));
        Row("paths.asset3.dotPrefix", InvokeValid3(validAsset3, "Assets/.hidden", null));
        Row("paths.asset3.spacePrefix", InvokeValid3(validAsset3, "Assets/ lead.txt", null));
        Row("paths.asset3.badExt", InvokeValid3(validAsset3, "Assets/Bar.txt", ".mat"));
        Row("paths.asset3.nulChar", InvokeValid3(validAsset3, "Assets/a\0b.txt", null));
        Row("paths.asset3.literalEscapes", InvokeValid3(validAsset3, "Assets/.a'\"\\\n\r\t\u00e9", null));

        Row("paths.file1.ok", (bool)validFile1.Invoke(null, new object[] { "Bar.mat" }));
        Row("paths.file2.extOk", (bool)validFile2.Invoke(null, new object[] { "Bar.MAT", ".mat" }));
        Row("paths.file3.ok", InvokeValid3(validFile3, "Bar.mat", ".mat"));
        Row("paths.file3.empty", InvokeValid3(validFile3, "", null));
        Row("paths.file3.slash", InvokeValid3(validFile3, "Sub/Bar.mat", null));
        Row("paths.file3.dotPrefix", InvokeValid3(validFile3, ".hidden", null));
        Row("paths.file3.spacePrefix", InvokeValid3(validFile3, " lead", null));
        Row("paths.file3.badExt", InvokeValid3(validFile3, "Bar.txt", ".mat"));

        // IsValidAssetPathWithErrorLogging & CheckValidAssetPathAndThatDirectoryExists
        bool resValidLogOk = false;
        string logsValidLogOk = CaptureLogs(() => resValidLogOk = (bool)validLog.Invoke(null, new object[] { "Assets/Scripts/Good.mat", ".mat" }));
        Row("paths.validLog.ok", resValidLogOk + "|" + logsValidLogOk);

        bool resValidLogBad = false;
        string logsValidLogBad = CaptureLogs(() => resValidLogBad = (bool)validLog.Invoke(null, new object[] { "Assets/.bad", null }));
        Row("paths.validLog.bad", resValidLogBad + "|" + logsValidLogBad);

        bool resCheckOk = false;
        string logsCheckOk = CaptureLogs(() => resCheckOk = (bool)checkDir.Invoke(null, new object[] { "Assets/Scripts/New.asset", ".asset" }));
        Row("paths.checkDir.ok", resCheckOk + "|" + logsCheckOk);

        bool resCheckMissing = false;
        string logsCheckMissing = CaptureLogs(() => resCheckMissing = (bool)checkDir.Invoke(null, new object[] { "Assets/NoSuchFolder999/New.asset", ".asset" }));
        Row("paths.checkDir.missing", resCheckMissing + "|" + logsCheckMissing);

        bool resCheckBadPath = false;
        string logsCheckBadPath = CaptureLogs(() => resCheckBadPath = (bool)checkDir.Invoke(null, new object[] { "Assets/NoSuchFolder999/.bad", null }));
        Row("paths.checkDir.badPath", resCheckBadPath + "|" + logsCheckBadPath);

        // MakeValidFileName
        Row("paths.makeValid.basic", (string)makeValid.Invoke(null, new object[] { "  hello/world\0  " }));
        Row("paths.makeValid.diacritic", (string)makeValid.Invoke(null, new object[] { "caf\u00e9" }));
        Row("paths.makeValid.combining", (string)makeValid.Invoke(null, new object[] { "re\u0301sume\u0301" }));
        Row("paths.makeValid.standaloneMark", (string)makeValid.Invoke(null, new object[] { "\u0301abc" }));
        Row("paths.makeValid.surrogate", (string)makeValid.Invoke(null, new object[] { "hi\uD83D\uDE00/ok" }));

        // MakeRelativePath
        Row("paths.rel.sibling", (string)makeRel.Invoke(null, new object[] { "/a/b/c", "/a/b/d/e.txt" }));
        Row("paths.rel.caseInsensitive", (string)makeRel.Invoke(null, new object[] { "/A/B", "/a/b/c" }));
        Row("paths.rel.same", (string)makeRel.Invoke(null, new object[] { "/a/b/c", "/a/b/c" }));
        Row("paths.rel.deep", (string)makeRel.Invoke(null, new object[] { "/a/b/c/d", "/a/x" }));
        Row("paths.rel.winSep", (string)makeRel.Invoke(null, new object[] { "C:\\Foo\\Bar", "C:\\foo\\baz\\qux.cs" }));
    }

    static void RecordEditorUtilityDialogs()
    {
        string machineKey = "UnboundProbe_OptOut_Machine_14";
        string sessionKey = "UnboundProbe_OptOut_Session_14";
        EditorPrefs.DeleteKey(machineKey);
        SessionState.EraseBool(sessionKey);
        try
        {
            Row("dialog.optOut.machineDefault", EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, machineKey));
            Row("dialog.optOut.sessionDefault", EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, sessionKey));

            EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, machineKey, true);
            Row("dialog.optOut.machineSet", EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, machineKey) + "|" + EditorPrefs.GetBool(machineKey, false));

            EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, sessionKey, true);
            Row("dialog.optOut.sessionSet", EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, sessionKey) + "|" + SessionState.GetBool(sessionKey, false));

            Row("dialog.optOut.invalidGet", CatchTypeAndMessage(() => EditorUtility.GetDialogOptOutDecision((DialogOptOutDecisionType)99, machineKey)));
            Row("dialog.optOut.invalidSet", CatchTypeAndMessage(() => EditorUtility.SetDialogOptOutDecision((DialogOptOutDecisionType)99, machineKey, true)));

            // DisplayDialog with opt-out true -> skips dialog, returns true, zero logs
            bool rOptTrue5 = false;
            string lOptTrue5 = CaptureLogs(() => rOptTrue5 = EditorUtility.DisplayDialog("T", "M", "OK", DialogOptOutDecisionType.ForThisMachine, machineKey));
            Row("dialog.optOut.true5", rOptTrue5 + "|" + lOptTrue5);

            bool rOptTrue6Empty = false;
            string lOptTrue6Empty = CaptureLogs(() => rOptTrue6Empty = EditorUtility.DisplayDialog("", "", "", "", DialogOptOutDecisionType.ForThisSession, sessionKey));
            Row("dialog.optOut.true6Empty", rOptTrue6Empty + "|" + lOptTrue6Empty);

            // DisplayDialog with opt-out false -> delegates to DisplayDialogComplex -> returns false in batch mode, doesn't persist opt-out
            EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, sessionKey, false);
            bool rOptFalse5 = false;
            string lOptFalse5 = CaptureLogs(() => rOptFalse5 = EditorUtility.DisplayDialog("T", "M", "OK", DialogOptOutDecisionType.ForThisSession, sessionKey));
            Row("dialog.optOut.false5", rOptFalse5 + "|" + EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, sessionKey) + "|" + lOptFalse5);

            bool rOptFalse6 = false;
            string lOptFalse6 = CaptureLogs(() => rOptFalse6 = EditorUtility.DisplayDialog("T", "M", "OK", "Cancel", DialogOptOutDecisionType.ForThisSession, sessionKey));
            Row("dialog.optOut.false6", rOptFalse6 + "|" + lOptFalse6);

            Row("dialog.optOut.falseNoText", CatchTypeAndMessage(() => EditorUtility.DisplayDialog("", "", "OK", "Cancel", DialogOptOutDecisionType.ForThisSession, sessionKey)));

            // DisplayDialogComplex validation & batch-mode button selection
            Row("dialog.complex.noButtons", CatchTypeAndMessage(() => EditorUtility.DisplayDialogComplex("T", "M", "", null, "")));
            Row("dialog.complex.noText", CatchTypeAndMessage(() => EditorUtility.DisplayDialogComplex("", null, "OK", "C", "A")));
            int rComplex = -1;
            string lComplex = CaptureLogs(() => rComplex = EditorUtility.DisplayDialogComplex("T", "M", "OK", "C", "A"));
            Row("dialog.complex.valid", rComplex + "|" + lComplex);
            Row("dialog.complex.altCancel", EditorUtility.DisplayDialogComplex("T", "M", "Yes, change children", "No, this object only", "Cancel"));
            Row("dialog.complex.cancelMid", EditorUtility.DisplayDialogComplex("T", "M", "OK", "Cancel", "Alt"));
            Row("dialog.complex.bothCancel", EditorUtility.DisplayDialogComplex("T", "M", "OK", "Cancel", "Cancel"));
            Row("dialog.complex.altLowerCancel", EditorUtility.DisplayDialogComplex("T", "M", "OK", "No", "cancel"));
            Row("dialog.complex.okCancel", EditorUtility.DisplayDialogComplex("T", "M", "Cancel", "No", "Alt"));
            Row("dialog.complex.emptyMid", EditorUtility.DisplayDialogComplex("T", "M", "OK", "", "Alt"));
            Row("dialog.complex.okOnly", EditorUtility.DisplayDialogComplex("T", "M", "OK", "", ""));
            Row("dialog.complex.cancelOnly", EditorUtility.DisplayDialogComplex("T", "M", "", "C", ""));
            Row("dialog.complex.altOnly", EditorUtility.DisplayDialogComplex("T", "M", "", "", "A"));
        }
        finally
        {
            EditorPrefs.DeleteKey(machineKey);
            SessionState.EraseBool(sessionKey);
        }
    }

    static void RecordEditorUtilityMisc()
    {
        // GetAssetPath
        var go = new GameObject("ProbeSceneGO");
        try
        {
            Row("util.getAssetPath.null", EditorUtility.GetAssetPath(null));
            Row("util.getAssetPath.sceneGo", EditorUtility.GetAssetPath(go));
            var scriptObj = AssetDatabase.LoadAssetAtPath<Object>("Assets/Scripts/EditorUtilsProgramProbe.cs");
            Row("util.getAssetPath.script", EditorUtility.GetAssetPath(scriptObj));
        }
        finally
        {
            Object.DestroyImmediate(go);
        }

        // BuildResourceFile & ReconnectToLastPrefab
        Row("util.buildResourceFile", EditorUtility.BuildResourceFile(null, "Assets/fake.unity3d"));
        Row("util.reconnectNull", EditorUtility.ReconnectToLastPrefab(null));

        // CompileCSharp (via reflection because Obsolete(error:true))
        var compileMi = typeof(EditorUtility).GetMethod("CompileCSharp", k_AnyStatic);
        var obsAttr = (ObsoleteAttribute)compileMi.GetCustomAttribute(typeof(ObsoleteAttribute));
        Row("util.compileCSharp.obsolete", obsAttr != null ? (obsAttr.IsError + "|" + obsAttr.Message) : "none");
        Row("util.compileCSharp.call", CatchTypeAndMessage(() => compileMi.Invoke(null, new object[] { null, null, null, null })));

        // UnloadUnusedAssets & UnloadUnusedAssetsIgnoreManagedReferences
        Row("util.unloadUnused", CaptureLogs(() => EditorUtility.UnloadUnusedAssets()));
        Row("util.unloadUnusedIgnore", CaptureLogs(() => EditorUtility.UnloadUnusedAssetsIgnoreManagedReferences()));

        // Internal_CreateGameObjectWithHideFlags (bare GO lifecycle, root membership, Find, DestroyImmediate without Transform)
        var internalCreate = typeof(EditorUtility).GetMethod("Internal_CreateGameObjectWithHideFlags", k_AnyStatic);
        var activeScene = SceneManager.GetActiveScene();
        int rootsBeforeBare = activeScene.rootCount;
        var rawGo = (GameObject)internalCreate.Invoke(null, new object[] { "RawHideGo", HideFlags.DontSaveInEditor });
        try
        {
            Row("util.internalCreateGo.name", rawGo.name);
            Row("util.internalCreateGo.flags", rawGo.hideFlags.ToString());
            Row("util.internalCreateGo.compCount", rawGo.GetComponents<Component>().Length);
            Row("util.internalCreateGo.hasTransformBefore", rawGo.GetComponent<Transform>() != null);
            Row("util.internalCreateGo.sceneValidBefore", rawGo.scene.IsValid());
            Row("util.internalCreateGo.inRootsBefore", activeScene.GetRootGameObjects().Contains(rawGo));
            Row("util.internalCreateGo.rootDeltaBefore", activeScene.rootCount - rootsBeforeBare);
            Row("util.internalCreateGo.findBefore", GameObject.Find("RawHideGo") != null);
            rawGo.AddComponent<Transform>();
            Row("util.internalCreateGo.hasTransformAfter", rawGo.GetComponent<Transform>() != null);
            Row("util.internalCreateGo.transformFlagsAfter", rawGo.transform.hideFlags.ToString());
            Row("util.internalCreateGo.sceneValidAfter", rawGo.scene.IsValid());
            Row("util.internalCreateGo.inRootsAfter", activeScene.GetRootGameObjects().Contains(rawGo));
            Row("util.internalCreateGo.findAfter", GameObject.Find("RawHideGo") == rawGo);
        }
        finally
        {
            Object.DestroyImmediate(rawGo);
        }

        // DestroyImmediate on a bare GO without ever adding Transform
        var rawDestroyGo = (GameObject)internalCreate.Invoke(null, new object[] { "RawDestroyGo", HideFlags.None });
        Object.DestroyImmediate(rawDestroyGo);
        Row("util.internalCreateGo.destroyWithoutTransform", rawDestroyGo == null);

        // CreateGameObjectWithHideFlags: HideAndDontSave + HideInInspector propagation, scene detachment, and Awake visibility
        AwakeFlagsRecorder.LastAwakeGoFlags = HideFlags.None;
        AwakeFlagsRecorder.LastAwakeTransformFlags = HideFlags.None;
        AwakeFlagsRecorder.LastAwakeCompFlags = HideFlags.None;
        AwakeFlagsRecorder.LastAwakeSceneValid = true;
        AwakeFlagsRecorder.LastAwakeSceneName = "unset";
        var hdsGo = EditorUtility.CreateGameObjectWithHideFlags("AwakeHdsGo", HideFlags.HideAndDontSave, typeof(MeshFilter), typeof(AwakeFlagsRecorder));
        try
        {
            var hdsComp = hdsGo.GetComponent<MeshFilter>();
            Row("util.createGoHideFlags.hds.awakeGo", AwakeFlagsRecorder.LastAwakeGoFlags.ToString());
            Row("util.createGoHideFlags.hds.awakeTransform", AwakeFlagsRecorder.LastAwakeTransformFlags.ToString());
            Row("util.createGoHideFlags.hds.awakeComp", AwakeFlagsRecorder.LastAwakeCompFlags.ToString());
            Row("util.createGoHideFlags.hds.awakeSceneValid", AwakeFlagsRecorder.LastAwakeSceneValid);
            Row("util.createGoHideFlags.hds.awakeSceneName", AwakeFlagsRecorder.LastAwakeSceneName);
            Row("util.createGoHideFlags.hds.transformFlags", hdsGo.transform.hideFlags.ToString());
            Row("util.createGoHideFlags.hds.compFlags", hdsComp.hideFlags.ToString());
            Row("util.createGoHideFlags.hds.sceneValid", hdsGo.scene.IsValid());
            Row("util.createGoHideFlags.hds.sceneName", hdsGo.scene.name);
            Row("util.createGoHideFlags.hds.inActiveRoots", activeScene.GetRootGameObjects().Contains(hdsGo));
        }
        finally
        {
            Object.DestroyImmediate(hdsGo);
        }

        var hiGo = EditorUtility.CreateGameObjectWithHideFlags("AwakeHiGo", HideFlags.HideInInspector, typeof(MeshFilter));
        try
        {
            var hiComp = hiGo.GetComponent<MeshFilter>();
            var isHiddenObjMiLocal = typeof(EditorUtility).GetMethod("IsHiddenInInspector", k_AnyStatic, null, new[] { typeof(Object) }, null);
            Row("util.createGoHideFlags.hi.transformFlags", hiGo.transform.hideFlags.ToString());
            Row("util.createGoHideFlags.hi.compFlags", hiComp.hideFlags.ToString());
            Row("util.createGoHideFlags.hi.compHidden", (bool)isHiddenObjMiLocal.Invoke(null, new object[] { hiComp }));
            Row("util.createGoHideFlags.hi.sceneValid", hiGo.scene.IsValid());
        }
        finally
        {
            Object.DestroyImmediate(hiGo);
        }

        // NaturalCompareObjectNames (Unity dereferences both Object pointers natively without null check)
        var natObjMi = typeof(EditorUtility).GetMethod("NaturalCompareObjectNames", k_AnyStatic);
        var g2 = new GameObject("Item2");
        var g10 = new GameObject("Item10");
        var ga = new GameObject("item2");
        var gEmpty = new GameObject("");
        try
        {
            Row("util.natObj.same", Sign((int)natObjMi.Invoke(null, new object[] { g2, g2 })));
            Row("util.natObj.2vs10", Sign((int)natObjMi.Invoke(null, new object[] { g2, g10 })));
            Row("util.natObj.10vs2", Sign((int)natObjMi.Invoke(null, new object[] { g10, g2 })));
            Row("util.natObj.caseEq", Sign((int)natObjMi.Invoke(null, new object[] { g2, ga })));
            Row("util.natObj.emptyVsNonEmpty", Sign((int)natObjMi.Invoke(null, new object[] { gEmpty, g2 })));
        }
        finally
        {
            Object.DestroyImmediate(g2);
            Object.DestroyImmediate(g10);
            Object.DestroyImmediate(ga);
            Object.DestroyImmediate(gEmpty);
        }

        // IsAutoRefreshEnabled
        var autoRefreshMi = typeof(EditorUtility).GetMethod("IsAutoRefreshEnabled", k_AnyStatic);
        bool hadKey = EditorPrefs.HasKey("kAutoRefresh");
        bool oldVal = EditorPrefs.GetBool("kAutoRefresh", true);
        bool hadModeKey = EditorPrefs.HasKey("kAutoRefreshMode");
        int oldModeVal = EditorPrefs.GetInt("kAutoRefreshMode", 1);
        try
        {
            EditorPrefs.DeleteKey("kAutoRefresh");
            EditorPrefs.DeleteKey("kAutoRefreshMode");
            Row("util.autoRefresh.default", (bool)autoRefreshMi.Invoke(null, null));
            EditorPrefs.SetInt("kAutoRefreshMode", 0);
            Row("util.autoRefresh.mode0", (bool)autoRefreshMi.Invoke(null, null));
            EditorPrefs.SetInt("kAutoRefreshMode", 1);
            Row("util.autoRefresh.mode1", (bool)autoRefreshMi.Invoke(null, null));
            EditorPrefs.SetInt("kAutoRefreshMode", 2);
            Row("util.autoRefresh.mode2", (bool)autoRefreshMi.Invoke(null, null));
        }
        finally
        {
            if (hadKey) EditorPrefs.SetBool("kAutoRefresh", oldVal); else EditorPrefs.DeleteKey("kAutoRefresh");
            if (hadModeKey) EditorPrefs.SetInt("kAutoRefreshMode", oldModeVal); else EditorPrefs.DeleteKey("kAutoRefreshMode");
        }

        // activePlayModeTint & PlayModeTintResolver.activePlayModeTint (Play mode; Edit mode is Color.white, unit-tested separately)
        Color tint = EditorUtility.activePlayModeTint;
        Row("util.playModeTint.playMode", string.Format(CultureInfo.InvariantCulture, "{0:0.###},{1:0.###},{2:0.###},{3:0.###}", tint.r, tint.g, tint.b, tint.a));
        var resolverType = s_EditorAsm.GetType("UnityEditor.PlayModeTintResolver");
        var resolverProp = resolverType?.GetProperty("activePlayModeTint", k_AnyStatic);
        Color resolverTint = resolverProp != null ? (Color)resolverProp.GetValue(null) : Color.clear;
        Row("util.playModeTint.resolverMatch", resolverTint == tint);

        // SceneView.GetDefaultParentObjectIfSet (returns null when no default parent is set in batch mode)
        var getDefParentMi = typeof(SceneView).GetMethod("GetDefaultParentObjectIfSet", k_AnyStatic);
        Row("util.defParent.initial", getDefParentMi.Invoke(null, null) == null);
    }

    static void RecordEditorUtilityPrefabs()
    {
        var sceneGo = new GameObject("PlainSceneGo");
        var srcGo = new GameObject("PrefabSrcGo");
        var child = new GameObject("Child");
        child.transform.SetParent(srcGo.transform, false);
        string prefabPath = "Assets/ProbeSlice14Temp.prefab";
        GameObject prefabAsset = null;
        Object inst = null;
        try
        {
            string typeNullErr = "none";
            try { EditorUtility.GetPrefabType(null); }
            catch (ArgumentNullException ane) { typeNullErr = ane.GetType().Name + ":" + ane.ParamName; }
            catch (Exception e) { typeNullErr = e.GetType().Name + ":" + e.Message; }
            Row("util.prefab.typeNull", typeNullErr);
            Row("util.prefab.typeScene", EditorUtility.GetPrefabType(sceneGo).ToString());
            Row("util.prefab.parentScene", EditorUtility.GetPrefabParent(sceneGo) == null);
            Row("util.prefab.findRootScene", EditorUtility.FindPrefabRoot(sceneGo) == sceneGo);
            Row("util.prefab.reconnectScene", EditorUtility.ReconnectToLastPrefab(sceneGo));

            prefabAsset = PrefabUtility.SaveAsPrefabAsset(srcGo, prefabPath);
            Row("util.prefab.typeAsset", EditorUtility.GetPrefabType(prefabAsset).ToString());
            Row("util.prefab.getAssetPathPrefab", EditorUtility.GetAssetPath(prefabAsset));

            inst = EditorUtility.InstantiatePrefab(prefabAsset);
            var instGo = inst as GameObject;
            Row("util.prefab.instNonNull", instGo != null);
            Row("util.prefab.typeInst", EditorUtility.GetPrefabType(instGo).ToString());
            Row("util.prefab.parentInstMatch", EditorUtility.GetPrefabParent(instGo) == prefabAsset);
            var instChild = instGo.transform.GetChild(0).gameObject;
            Row("util.prefab.findRootChild", EditorUtility.FindPrefabRoot(instChild) == instGo);

            // ReplacePrefab (2-arg and 3-arg Default)
            var replSrc = new GameObject("ReplacedGo");
            try
            {
                var replaced = EditorUtility.ReplacePrefab(replSrc, prefabAsset);
                Row("util.prefab.replace2", replaced == prefabAsset && replaced.transform.childCount == 0);
                var replChild = new GameObject("NewChild");
                replChild.transform.SetParent(replSrc.transform, false);
                var replaced3 = EditorUtility.ReplacePrefab(replSrc, prefabAsset, ReplacePrefabOptions.Default);
                Row("util.prefab.replace3", replaced3 == prefabAsset && replaced3.transform.childCount == 1);
            }
            finally
            {
                Object.DestroyImmediate(replSrc);
            }
        }
        finally
        {
            if (inst != null) Object.DestroyImmediate(inst);
            Object.DestroyImmediate(sceneGo);
            Object.DestroyImmediate(srcGo);
            if (File.Exists(prefabPath)) AssetDatabase.DeleteAsset(prefabPath);
        }
    }

    static void RecordEditorUtilityInspectorAndCustomMenus()
    {
        var isHiddenObjMi = typeof(EditorUtility).GetMethod("IsHiddenInInspector", k_AnyStatic, null, new[] { typeof(Object) }, null);
        var isHiddenEdMi = typeof(EditorUtility).GetMethod("IsHiddenInInspector", k_AnyStatic, null, new[] { typeof(Editor) }, null);
        var hideInspField = typeof(Editor).GetField("hideInspector", k_AnyInstance);
        var inspModeProp = typeof(Editor).GetProperty("inspectorMode", k_AnyInstance);

        var normalGo = new GameObject("VisNormal");
        var hiddenGo = new GameObject("VisHidden") { hideFlags = HideFlags.HideInInspector };
        var hideAndDontSaveGo = new GameObject("VisHideAndDontSave") { hideFlags = HideFlags.HideAndDontSave };
        Editor normalEd = null;
        Editor hiddenEd = null;
        try
        {
            Row("util.hiddenObj.null", (bool)isHiddenObjMi.Invoke(null, new object[] { null }));
            Row("util.hiddenObj.normal", (bool)isHiddenObjMi.Invoke(null, new object[] { normalGo }));
            Row("util.hiddenObj.hidden", (bool)isHiddenObjMi.Invoke(null, new object[] { hiddenGo }));
            Row("util.hiddenObj.hideAndDontSave", (bool)isHiddenObjMi.Invoke(null, new object[] { hideAndDontSaveGo }));

            Row("util.hiddenEd.null", (bool)isHiddenEdMi.Invoke(null, new object[] { null }));
            normalEd = Editor.CreateEditor(normalGo);
            hiddenEd = Editor.CreateEditor(hiddenGo);
            Row("util.hiddenEd.normal", (bool)isHiddenEdMi.Invoke(null, new object[] { normalEd }));
            Row("util.hiddenEd.hidden", (bool)isHiddenEdMi.Invoke(null, new object[] { hiddenEd }));
            if (hideInspField != null)
            {
                hideInspField.SetValue(normalEd, true);
                Row("util.hiddenEd.hideInspectorField", (bool)isHiddenEdMi.Invoke(null, new object[] { normalEd }));
                hideInspField.SetValue(normalEd, false);
            }
            if (inspModeProp != null && inspModeProp.CanWrite)
            {
                var normalVal = Enum.ToObject(inspModeProp.PropertyType, 0); // InspectorMode.Normal
                var debugVal = Enum.ToObject(inspModeProp.PropertyType, 1); // InspectorMode.Debug
                var so1 = hiddenEd.serializedObject;
                inspModeProp.SetValue(hiddenEd, normalVal);
                var soSame = hiddenEd.serializedObject;
                Row("util.hiddenEd.modeSameKeepsSo", ReferenceEquals(so1, soSame));
                inspModeProp.SetValue(hiddenEd, debugVal);
                var soDiff = hiddenEd.serializedObject;
                Row("util.hiddenEd.modeChangeInvalidatesSo", !ReferenceEquals(so1, soDiff));
                Row("util.hiddenEd.debugMode", (bool)isHiddenEdMi.Invoke(null, new object[] { hiddenEd }));
            }
        }
        finally
        {
            if (normalEd != null) Object.DestroyImmediate(normalEd);
            if (hiddenEd != null) Object.DestroyImmediate(hiddenEd);
            Object.DestroyImmediate(normalGo);
            Object.DestroyImmediate(hiddenGo);
            Object.DestroyImmediate(hideAndDontSaveGo);
        }

        // Internal DisplayCustomMenu / DisplayCustomMenuWithSeparators overloads
        var btnField = typeof(Tools).GetField("s_ButtonDown", k_AnyStatic);
        int origBtn = (int)btnField.GetValue(null);
        int origHot = GUIUtility.hotControl;
        try
        {
            var m5 = typeof(EditorUtility).GetMethod("DisplayCustomMenu", k_AnyStatic, null,
                new[] { typeof(Rect), typeof(string[]), typeof(int[]), typeof(EditorUtility.SelectMenuItemFunction), typeof(object) }, null);
            btnField.SetValue(null, 2);
            GUIUtility.hotControl = 77;
            m5.Invoke(null, new object[] { new Rect(0, 0, 10, 10), new[] { "A" }, new[] { 0 }, null, null });
            Row("util.customMenu.int5Reset", (int)btnField.GetValue(null) + "|" + GUIUtility.hotControl);

            var mSep6 = typeof(EditorUtility).GetMethod("DisplayCustomMenuWithSeparators", k_AnyStatic, null,
                new[] { typeof(Rect), typeof(string[]), typeof(bool[]), typeof(int[]), typeof(EditorUtility.SelectMenuItemFunction), typeof(object) }, null);
            btnField.SetValue(null, 3);
            GUIUtility.hotControl = 88;
            mSep6.Invoke(null, new object[] { new Rect(0, 0, 10, 10), new[] { "A" }, new[] { false }, new[] { 0 }, null, null });
            Row("util.customMenu.sep6Reset", (int)btnField.GetValue(null) + "|" + GUIUtility.hotControl);

            var mScreen = typeof(EditorUtility).GetMethod("DisplayCustomMenuWithSeparatorsWithScreenSpacePosition", k_AnyStatic);
            btnField.SetValue(null, 4);
            GUIUtility.hotControl = 99;
            mScreen.Invoke(null, new object[] { new Rect(0, 0, 10, 10), new[] { "A" }, new[] { true }, new[] { false }, new[] { 0 }, null, null, false, false, false });
            Row("util.customMenu.screenReset", (int)btnField.GetValue(null) + "|" + GUIUtility.hotControl);
        }
        finally
        {
            btnField.SetValue(null, origBtn);
            GUIUtility.hotControl = origHot;
        }
    }

    static void RecordGameObjectUtility()
    {
        var dispChildrenMi = typeof(GameObjectUtility).GetMethod("DisplayUpdateChildrenDialogIfNeeded", k_AnyStatic);
        var setDefParentMi = typeof(GameObjectUtility).GetMethod("SetDefaultParentForNewObject", k_AnyStatic);

        var leaf = new GameObject("Leaf");
        var parent = new GameObject("Parent");
        parent.layer = 5;
        parent.transform.position = new Vector3(10, 20, 30);
        var child = new GameObject("Child");
        child.transform.SetParent(parent.transform, false);

        var newNoAlign = new GameObject("NewNoAlign");
        newNoAlign.transform.position = new Vector3(1, 2, 3);
        var newAlign = new GameObject("NewAlign");
        newAlign.transform.position = new Vector3(1, 2, 3);
        var newNoParent = new GameObject("NewNoParent");
        try
        {
            Row("goUtil.updateChildren.empty", Convert.ToInt32(dispChildrenMi.Invoke(null, new object[] { Array.Empty<GameObject>(), "T", "M" })));
            Row("goUtil.updateChildren.leaf", Convert.ToInt32(dispChildrenMi.Invoke(null, new object[] { new[] { leaf }, "T", "M" })));
            int resWithChild = -99;
            string logsWithChild = CaptureLogs(() => resWithChild = Convert.ToInt32(dispChildrenMi.Invoke(null, new object[] { new[] { parent }, "T", "M" })));
            Row("goUtil.updateChildren.withChild", resWithChild + "|" + logsWithChild);

            setDefParentMi.Invoke(null, new object[] { newNoAlign, parent.transform, false });
            Row("goUtil.setDefParent.noAlign", (newNoAlign.transform.parent == parent.transform) + "|" +
                string.Format(CultureInfo.InvariantCulture, "{0:0.###},{1:0.###},{2:0.###}", newNoAlign.transform.position.x, newNoAlign.transform.position.y, newNoAlign.transform.position.z) + "|" +
                newNoAlign.layer);

            setDefParentMi.Invoke(null, new object[] { newAlign, parent.transform, true });
            Row("goUtil.setDefParent.align", (newAlign.transform.parent == parent.transform) + "|" +
                string.Format(CultureInfo.InvariantCulture, "{0:0.###},{1:0.###},{2:0.###}", newAlign.transform.localPosition.x, newAlign.transform.localPosition.y, newAlign.transform.localPosition.z) + "|" +
                newAlign.layer);

            setDefParentMi.Invoke(null, new object[] { newNoParent, null, false });
            Row("goUtil.setDefParent.nullNone", newNoParent.transform.parent == null);
        }
        finally
        {
            Object.DestroyImmediate(newNoParent);
            Object.DestroyImmediate(newAlign);
            Object.DestroyImmediate(newNoAlign);
            Object.DestroyImmediate(leaf);
            Object.DestroyImmediate(parent);
        }
    }

    static void Row(string key, bool value) =>
        s_Rows.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":").Append(value ? "true" : "false").Append("}\n");

    static void Row(string key, int value) =>
        s_Rows.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":").Append(value.ToString(CultureInfo.InvariantCulture)).Append("}\n");

    static void Row(string key, string value)
    {
        s_Rows.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":");
        if (value == null) s_Rows.Append("null");
        else s_Rows.Append('"').Append(Escape(value)).Append('"');
        s_Rows.Append("}\n");
    }

    static string Escape(string s)
    {
        var sb = new StringBuilder(s.Length);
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
                    if (c < 0x20) sb.Append("\\u").Append(((int)c).ToString("x4", CultureInfo.InvariantCulture));
                    else sb.Append(c);
                    break;
            }
        }
        return sb.ToString();
    }
}

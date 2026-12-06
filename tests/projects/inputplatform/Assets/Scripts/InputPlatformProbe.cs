using System;
using System.Collections;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using UnityEngine;
using UnityEngine.InputSystem;
using UnityEditor;

public class InputPlatformProbe : MonoBehaviour
{
    const string MacObjC = "/usr/lib/libobjc.A.dylib";
    [DllImport(MacObjC)] static extern IntPtr objc_getClass(string name);
    [DllImport(MacObjC)] static extern IntPtr sel_registerName(string name);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern IntPtr ObjcSendPtr(IntPtr obj, IntPtr sel);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern long ObjcSendLong(IntPtr obj, IntPtr sel);

    static void RecordMacChangeCount()
    {
        string path = Environment.GetEnvironmentVariable("INPUTPLATFORM_CHANGE_COUNT_FILE");
        if (string.IsNullOrEmpty(path)) return;
        IntPtr pbClass = objc_getClass("NSPasteboard");
        if (pbClass == IntPtr.Zero) return;
        IntPtr pb = ObjcSendPtr(pbClass, sel_registerName("generalPasteboard"));
        if (pb == IntPtr.Zero) return;
        long count = ObjcSendLong(pb, sel_registerName("changeCount"));
        File.WriteAllText(path, count.ToString(CultureInfo.InvariantCulture) + "\n");
    }
    public static Action<int> finished;
    readonly StringBuilder output = new StringBuilder();
    string directory;
    static string Q(string s) => s == null ? "null" : "\"" + Escape(s) + "\"";
    static string Escape(string s)
    {
        var b = new StringBuilder();
        foreach (char c in s)
            if (c == '"' || c == '\\') b.Append('\\').Append(c);
            else if (c < 32 || c > 126) b.Append("\\u").Append(((int)c).ToString("x4"));
            else b.Append(c);
        return b.ToString();
    }
    static string F(float f) => f.ToString("R", CultureInfo.InvariantCulture);
    static string V(Vector2 v) => "[" + F(v.x) + "," + F(v.y) + "]";
    static string R(Resolution r) => "[" + r.width + "," + r.height + "," + r.refreshRateRatio.numerator + "," + r.refreshRateRatio.denominator + "]";
    static string D(DisplayInfo d) => "[" + d.width + "," + d.height + "," + Q(d.name) + "," + d.refreshRate.numerator + "," + d.refreshRate.denominator + "," + d.workArea.x + "," + d.workArea.y + "," + d.workArea.width + "," + d.workArea.height + "]";
    void Add(string key, string value)
    {
        output.Append("{\"k\":").Append(Q(key)).Append(",\"v\":").Append(value).Append("}\n");
        File.WriteAllText(Path.Combine(directory, "values.jsonl"), output.ToString());
    }
    static string Try(Func<string> f)
    {
        try { return f(); }
        catch (Exception e) { return Q(e.GetType().Name + ": " + e.Message); }
    }
    void Worker(string key, Func<string> f)
    {
        string result = null;
        var t = new Thread(() => result = Try(f));
        t.Start();
        if (!t.Join(3000)) throw new Exception("worker call blocked: " + key);
        Add(key, result);
    }
    Process BeginClipboard(string mode, string text = "")
    {
        var start = new ProcessStartInfo("python3") { UseShellExecute = false, RedirectStandardOutput = true, RedirectStandardInput = true };
        start.Arguments = "\"" + Environment.GetEnvironmentVariable("INPUTPLATFORM_CONTROL") + "\" " + mode;
        var process = Process.Start(start);
        process.StandardInput.Write(text);
        process.StandardInput.Close();
        return process;
    }
    string Clipboard(string mode, string text = "")
    {
        using (var process = BeginClipboard(mode, text))
        {
            if (!process.WaitForExit(5000) || process.ExitCode != 0) throw new Exception("clipboard helper failed: " + mode);
            return process.StandardOutput.ReadToEnd();
        }
    }
    IEnumerator SetWorkArea(string command, RectInt expected)
    {
        // The optional delay exercises notifications arriving after the old ten-frame sample.
        int delay = int.Parse(Environment.GetEnvironmentVariable("INPUTPLATFORM_WORK_AREA_DELAY_FRAMES") ?? "0");
        if (delay < 0) throw new ArgumentOutOfRangeException("INPUTPLATFORM_WORK_AREA_DELAY_FRAMES");
        StartCoroutine(ChangeWorkArea(command, delay));
        double deadline = Time.realtimeSinceStartupAsDouble + 10;
        while (Screen.mainWindowDisplayInfo.workArea != expected)
        {
            if (Time.realtimeSinceStartupAsDouble >= deadline)
                throw new TimeoutException("work area did not reach " + expected + " after " + command);
            yield return null;
        }
    }
    IEnumerator ChangeWorkArea(string command, int delay)
    {
        for (int i = 0; i < delay; i++) yield return null;
        Clipboard(command);
    }
    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        if (Environment.GetEnvironmentVariable("INPUTPLATFORM_OUT") != null)
            new GameObject("InputPlatformProbe").AddComponent<InputPlatformProbe>();
    }
    void OnEnable() => Application.logMessageReceived += Failed;
    void OnDisable() => Application.logMessageReceived -= Failed;
    void Failed(string message, string stack, LogType type)
    {
        if (type != LogType.Exception || directory == null) return;
        Add("fatal", Q(message));
        if (finished != null) finished(1); else EditorApplication.Exit(1);
    }
    static Process BeginClipboardUtf8(string mode, string text = "")
    {
        var utf8 = new UTF8Encoding(false);
        var start = new ProcessStartInfo("python3")
        {
            UseShellExecute = false,
            RedirectStandardOutput = true,
            RedirectStandardInput = true,
            StandardOutputEncoding = utf8,
            StandardInputEncoding = utf8,
            Arguments = "\"" + Environment.GetEnvironmentVariable("INPUTPLATFORM_CONTROL") + "\" " + mode,
        };
        var process = Process.Start(start);
        process.StandardInput.Write(text);
        process.StandardInput.Close();
        return process;
    }

    static string ClipboardUtf8(string mode, string text = "")
    {
        using (var process = BeginClipboardUtf8(mode, text))
        {
            string result = process.StandardOutput.ReadToEnd();
            if (!process.WaitForExit(10000) || process.ExitCode != 0) throw new Exception("clipboard helper failed: " + mode);
            return result;
        }
    }

    static string[] ClipboardOnlySamples() => new[] { "", "ascii\nline\r\nend\t", "cr\ronly\r\n", "héllo 世界 😀", new string('x', 1048576), null };

    public static void RunClipboardBatch(string outDir)
    {
        var buf = new StringBuilder();
        var logs = new List<string>();
        Application.LogCallback onLog = (cond, _, type) =>
        {
            if (type != LogType.Log) logs.Add(type + ":" + cond);
        };
        void WriteRow(string key, string value)
        {
            buf.Append("{\"k\":").Append(Q(key)).Append(",\"v\":").Append(value).Append("}\n");
            File.WriteAllText(Path.Combine(outDir, "values.jsonl"), buf.ToString());
        }
        void RunWorker(string key, Func<string> f)
        {
            string result = null;
            var t = new Thread(() => result = Try(f));
            t.Start();
            if (!t.Join(3000)) throw new Exception("worker call blocked: " + key);
            WriteRow(key, result);
        }
        Application.logMessageReceived += onLog;
        try
        {
            var samples = ClipboardOnlySamples();
            for (int i = 0; i < samples.Length; i++)
            {
                string text = samples[i];
                WriteRow("clipboard.set." + i, Try(() => { try { GUIUtility.systemCopyBuffer = text; return "true"; } finally { RecordMacChangeCount(); } }));
                string got = GUIUtility.systemCopyBuffer;
                WriteRow("clipboard." + i, "[" + (got == text ? "true" : "false") + "," + got.Length + "," + (EditorGUIUtility.systemCopyBuffer == got ? "true" : "false") + "]");
                string ext = ClipboardUtf8("get");
                WriteRow("clipboard.externalRead." + i, ext == got ? "true" : "false");
            }
            try { EditorGUIUtility.systemCopyBuffer = "editor setter"; } finally { RecordMacChangeCount(); }
            WriteRow("clipboard.editorSetter", Q(GUIUtility.systemCopyBuffer));
            WriteRow("clipboard.editorSetter.externalRead", ClipboardUtf8("get") == "editor setter" ? "true" : "false");
            ClipboardUtf8("set", "external 世界 😀\r\nline2");
            WriteRow("clipboard.external", Q(GUIUtility.systemCopyBuffer));
            WriteRow("clipboard.external.editorGetter", Q(EditorGUIUtility.systemCopyBuffer));
            ClipboardUtf8("nontext");
            WriteRow("clipboard.nontext", Q(GUIUtility.systemCopyBuffer));
            ClipboardUtf8("clear");
            WriteRow("clipboard.clear", Q(GUIUtility.systemCopyBuffer));
            ClipboardUtf8("set", "");
            WriteRow("clipboard.empty", Q(GUIUtility.systemCopyBuffer));
            RunWorker("thread.clipboard.get", () => Q(GUIUtility.systemCopyBuffer));
            RunWorker("thread.clipboard.set", () => { GUIUtility.systemCopyBuffer = "worker"; return "true"; });
            RunWorker("thread.editorClipboard.get", () => Q(EditorGUIUtility.systemCopyBuffer));
            RunWorker("thread.editorClipboard.set", () => { EditorGUIUtility.systemCopyBuffer = "worker"; return "true"; });
        }
        finally
        {
            Application.logMessageReceived -= onLog;
        }
        var escapedLogs = new List<string>(logs.Count);
        foreach (var l in logs) escapedLogs.Add(Q(l));
        WriteRow("clipboard.logs", "[" + string.Join(",", escapedLogs) + "]");
        WriteRow("complete", "true");
    }

    IEnumerator RunClipboardOnly()
    {
        var logs = new List<string>();
        Application.LogCallback onLog = (cond, _, type) =>
        {
            if (type != LogType.Log) logs.Add(type + ":" + cond);
        };
        Application.logMessageReceived += onLog;
        try
        {
            var samples = ClipboardOnlySamples();
            for (int i = 0; i < samples.Length; i++)
            {
                string text = samples[i];
                Add("clipboard.set." + i, Try(() => { try { GUIUtility.systemCopyBuffer = text; return "true"; } finally { RecordMacChangeCount(); } }));
                string got = GUIUtility.systemCopyBuffer;
                Add("clipboard." + i, "[" + (got == text ? "true" : "false") + "," + got.Length + "," + (EditorGUIUtility.systemCopyBuffer == got ? "true" : "false") + "]");
                using (var reader = BeginClipboardUtf8("get"))
                {
                    var read = reader.StandardOutput.ReadToEndAsync();
                    var sw = Stopwatch.StartNew();
                    while (!read.IsCompleted && sw.Elapsed.TotalSeconds < 10) yield return null;
                    if (!read.IsCompleted || !reader.WaitForExit(1000) || reader.ExitCode != 0) throw new Exception("external clipboard reader failed");
                    Add("clipboard.externalRead." + i, read.Result == got ? "true" : "false");
                }
            }
            try { EditorGUIUtility.systemCopyBuffer = "editor setter"; } finally { RecordMacChangeCount(); }
            Add("clipboard.editorSetter", Q(GUIUtility.systemCopyBuffer));
            Add("clipboard.editorSetter.externalRead", ClipboardUtf8("get") == "editor setter" ? "true" : "false");
            ClipboardUtf8("set", "external 世界 😀\r\nline2");
            for (int i = 0; i < 5; i++) yield return null;
            Add("clipboard.external", Q(GUIUtility.systemCopyBuffer));
            Add("clipboard.external.editorGetter", Q(EditorGUIUtility.systemCopyBuffer));
            ClipboardUtf8("nontext");
            for (int i = 0; i < 5; i++) yield return null;
            Add("clipboard.nontext", Q(GUIUtility.systemCopyBuffer));
            ClipboardUtf8("clear");
            for (int i = 0; i < 5; i++) yield return null;
            Add("clipboard.clear", Q(GUIUtility.systemCopyBuffer));
            ClipboardUtf8("set", "");
            for (int i = 0; i < 5; i++) yield return null;
            Add("clipboard.empty", Q(GUIUtility.systemCopyBuffer));
            Worker("thread.clipboard.get", () => Q(GUIUtility.systemCopyBuffer));
            Worker("thread.clipboard.set", () => { GUIUtility.systemCopyBuffer = "worker"; return "true"; });
            Worker("thread.editorClipboard.get", () => Q(EditorGUIUtility.systemCopyBuffer));
            Worker("thread.editorClipboard.set", () => { EditorGUIUtility.systemCopyBuffer = "worker"; return "true"; });
        }
        finally
        {
            Application.logMessageReceived -= onLog;
        }
        var escapedLogs = new List<string>(logs.Count);
        foreach (var l in logs) escapedLogs.Add(Q(l));
        Add("clipboard.logs", "[" + string.Join(",", escapedLogs) + "]");
        Add("complete", "true");
        if (finished != null) finished(0); else EditorApplication.Exit(0);
    }

    IEnumerator WarpStep(string name, Vector2 target)
    {
        Vector2 beforeLegacy = Input.mousePosition;
        Vector2 beforeMouse = Mouse.current.position.ReadValue();
        Mouse.current.WarpCursorPosition(target);
        Add("warp." + name + ".immediate.legacySame", ((Vector2)Input.mousePosition == beforeLegacy) ? "true" : "false");
        Add("warp." + name + ".immediate.mouseSame", (Mouse.current.position.ReadValue() == beforeMouse) ? "true" : "false");
        Add("warp." + name + ".immediate.delta", V(Mouse.current.delta.ReadValue()));
        Add("warp." + name + ".immediate.legacyDelta", V(Input.mousePositionDelta));
        yield return null;
        Add("warp." + name + ".next.legacy", V(Input.mousePosition));
        Add("warp." + name + ".next.mouse", V(Mouse.current.position.ReadValue()));
        Add("warp." + name + ".next.delta", V(Mouse.current.delta.ReadValue()));
        Add("warp." + name + ".next.legacyDelta", V(Input.mousePositionDelta));
        Add("warp." + name + ".next.lock", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
        yield return null;
        yield return null;
        Add("warp." + name + ".settled.legacy", V(Input.mousePosition));
        Add("warp." + name + ".settled.mouse", V(Mouse.current.position.ReadValue()));
        Add("warp." + name + ".settled.delta", V(Mouse.current.delta.ReadValue()));
        Add("warp." + name + ".settled.legacyDelta", V(Input.mousePositionDelta));
        Add("warp." + name + ".settled.lock", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
    }

    IEnumerator RunMacWarp()
    {
        var logs = new List<string>();
        Application.LogCallback onLog = (cond, _, type) =>
        {
            if (type != LogType.Log) logs.Add(type + ":" + cond);
        };
        var prevBackground = InputSystem.settings.backgroundBehavior;
        var prevEditorBehavior = InputSystem.settings.editorInputBehaviorInPlayMode;
        Application.logMessageReceived += onLog;
        try
        {
            InputSystem.settings.backgroundBehavior = InputSettings.BackgroundBehavior.IgnoreFocus;
            InputSystem.settings.editorInputBehaviorInPlayMode = InputSettings.EditorInputBehaviorInPlayMode.AllDeviceInputAlwaysGoesToGameView;
            if (Mouse.current != null && !Mouse.current.enabled)
                InputSystem.EnableDevice(Mouse.current);
            yield return null;
            Add("screen", "[" + Screen.width + "," + Screen.height + "]");
            Add("mousePresent", Mouse.current != null ? "true" : "false");
            Add("legacyWarp", "[" + (typeof(Cursor).GetMethod("WarpCursorPosition") != null ? "true" : "false") + "," + (typeof(Input).GetMethod("WarpMousePosition") != null ? "true" : "false") + "]");
            Add("lock.initial", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
            if (Mouse.current != null)
            {
                yield return WarpStep("in1", new Vector2(120, 80));
                yield return WarpStep("in2", new Vector2(240, 140));
                yield return WarpStep("frac", new Vector2(180.4f, 110.6f));
                yield return WarpStep("outNegX", new Vector2(-40, 80));
                yield return WarpStep("outNegY", new Vector2(120, -30));
                yield return WarpStep("outPosX", new Vector2(680, 140));
                yield return WarpStep("outPosY", new Vector2(240, 400));
                yield return WarpStep("backIn", new Vector2(160, 100));
                yield return WarpStep("samePos", new Vector2(160, 100));

                Cursor.lockState = CursorLockMode.Confined;
                yield return null;
                yield return null;
                Add("confined.lock", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
                yield return WarpStep("confinedIn", new Vector2(200, 120));
                yield return WarpStep("confinedOut", new Vector2(680, 120));

                Cursor.lockState = CursorLockMode.Locked;
                yield return null;
                yield return null;
                Add("locked.lock", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
                Add("locked.before.legacy", V(Input.mousePosition));
                Add("locked.before.mouse", V(Mouse.current.position.ReadValue()));
                Add("locked.before.delta", V(Mouse.current.delta.ReadValue()));
                yield return WarpStep("lockedIn1", new Vector2(180, 90));
                yield return WarpStep("lockedIn2", new Vector2(300, 170));
                yield return WarpStep("lockedOut", new Vector2(-30, 90));

                Cursor.lockState = CursorLockMode.None;
                yield return null;
                yield return null;
                Add("unlocked.lock", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
                yield return WarpStep("afterUnlock", new Vector2(150, 110));
            }
        }
        finally
        {
            Cursor.lockState = CursorLockMode.None;
            InputSystem.settings.backgroundBehavior = prevBackground;
            InputSystem.settings.editorInputBehaviorInPlayMode = prevEditorBehavior;
            Application.logMessageReceived -= onLog;
        }
        var escapedLogs = new List<string>(logs.Count);
        foreach (var l in logs) escapedLogs.Add(Q(l));
        Add("warp.logs", "[" + string.Join(",", escapedLogs) + "]");
        Add("complete", "true");
        if (finished != null) finished(0); else EditorApplication.Exit(0);
    }

    IEnumerator Start()
    {
        directory = Environment.GetEnvironmentVariable("INPUTPLATFORM_OUT");
        yield return null;
        yield return null;
        if (Environment.GetEnvironmentVariable("INPUTPLATFORM_CLIPBOARD_ONLY") == "1")
        {
            yield return RunClipboardOnly();
            yield break;
        }
        if (Environment.GetEnvironmentVariable("INPUTPLATFORM_MAC_WARP") == "1")
        {
            yield return RunMacWarp();
            yield break;
        }
        if (Environment.GetEnvironmentVariable("INPUTPLATFORM_ENGINE") == "1")
        {
            Clipboard("focus", Process.GetCurrentProcess().Id.ToString());
            for (int i = 0; i < 5; i++) yield return null;
            UnityEngine.Debug.Log("inputplatform focus=" + Application.isFocused + " mouseEnabled=" + Mouse.current.enabled);
        }
        File.WriteAllText(Path.Combine(directory, "host-display.txt"), Clipboard("display"));
        Add("currentResolution", R(Screen.currentResolution));
        var modes = new List<string>();
        foreach (var r in Screen.resolutions) modes.Add(R(r));
        Add("resolutions", "[" + string.Join(",", modes) + "]");
        Add("dpi", F(Screen.dpi));
        Add("mainWindowDisplayInfo", D(Screen.mainWindowDisplayInfo));
        var layout = new List<DisplayInfo> { Screen.mainWindowDisplayInfo };
        Screen.GetDisplayLayout(layout);
        modes.Clear(); foreach (var d in layout) modes.Add(D(d));
        Add("displayLayout", "[" + string.Join(",", modes) + "]");
        Add("nullDisplayLayout", Try(() => { Screen.GetDisplayLayout(null); return "true"; }));
        modes.Clear(); foreach (var d in Display.displays) modes.Add("[" + d.systemWidth + "," + d.systemHeight + "," + d.renderingWidth + "," + d.renderingHeight + "," + (d.active ? "true" : "false") + "]");
        Add("displays", "[" + string.Join(",", modes) + "]");
        Add("screen", "[" + Screen.width + "," + Screen.height + "]");
        if (Environment.GetEnvironmentVariable("INPUTPLATFORM_WORK_AREA") == "1")
        {
            var originalWorkArea = Screen.mainWindowDisplayInfo.workArea;
            // clipboard_control.py sets this rectangle on the private 1280x720 display.
            yield return SetWorkArea("workarea", new RectInt(0, 40, 1280, 640));
            Add("workArea.changed", D(Screen.mainWindowDisplayInfo));
            yield return SetWorkArea("workarea-clear", originalWorkArea);
            Add("workArea.restored", D(Screen.mainWindowDisplayInfo));
        }
        if (Environment.GetEnvironmentVariable("INPUTPLATFORM_DISPLAY_ONLY") == "1")
        {
            Add("complete", "true");
            if (finished != null) finished(0); else EditorApplication.Exit(0);
            yield break;
        }
        string[] samples = { "", "ascii\nline\r\nend\t", "héllo 世界 😀", new string('x', 1048576), null };
        for (int i = 0; i < samples.Length; i++)
        {
            string text = samples[i];
            Add("clipboard.set." + i, Try(() => { GUIUtility.systemCopyBuffer = text; return "true"; }));
            string got = GUIUtility.systemCopyBuffer;
            Add("clipboard." + i, "[" + (got == text ? "true" : "false") + "," + got.Length + "," + (EditorGUIUtility.systemCopyBuffer == got ? "true" : "false") + "]");
            using (var reader = BeginClipboard("get"))
            {
                var read = reader.StandardOutput.ReadToEndAsync();
                double deadline = Time.realtimeSinceStartupAsDouble + 10;
                while (!read.IsCompleted && Time.realtimeSinceStartupAsDouble < deadline) yield return null;
                if (!read.IsCompleted || !reader.WaitForExit(1000) || reader.ExitCode != 0) throw new Exception("external clipboard reader failed");
                Add("clipboard.externalRead." + i, read.Result == got ? "true" : "false");
            }
        }
        EditorGUIUtility.systemCopyBuffer = "editor setter";
        Add("clipboard.editorSetter", Q(GUIUtility.systemCopyBuffer));
        Clipboard("set", "external 世界 😀");
        for (int i = 0; i < 5; i++) yield return null;
        Add("clipboard.external", Q(GUIUtility.systemCopyBuffer));
        Clipboard("nontext");
        for (int i = 0; i < 5; i++) yield return null;
        Add("clipboard.nontext", Q(GUIUtility.systemCopyBuffer));
        Clipboard("clear");
        for (int i = 0; i < 5; i++) yield return null;
        Add("clipboard.empty", Q(GUIUtility.systemCopyBuffer));
        Worker("thread.clipboard.get", () => Q(GUIUtility.systemCopyBuffer));
        Worker("thread.clipboard.set", () => { GUIUtility.systemCopyBuffer = "worker"; return "true"; });
        Worker("thread.editorClipboard.get", () => Q(EditorGUIUtility.systemCopyBuffer));
        Worker("thread.editorClipboard.set", () => { EditorGUIUtility.systemCopyBuffer = "worker"; return "true"; });
        Add("ime.defaults", "[" + (int)Input.imeCompositionMode + "," + Q(Input.compositionString) + "," + V(Input.compositionCursorPos) + "," + (Input.imeIsSelected ? "true" : "false") + "]");
        foreach (var mode in new[] { IMECompositionMode.On, IMECompositionMode.Off, IMECompositionMode.Auto })
        {
            Input.imeCompositionMode = mode;
            Input.compositionCursorPos = new Vector2(21, 35);
            yield return null;
            Add("ime." + mode, "[" + (int)Input.imeCompositionMode + "," + Q(Input.compositionString) + "," + V(Input.compositionCursorPos) + "," + (Input.imeIsSelected ? "true" : "false") + "]");
        }
        Add("cursor.legacyWarp", "[" + (typeof(Cursor).GetMethod("WarpCursorPosition") != null ? "true" : "false") + "," + (typeof(Input).GetMethod("WarpMousePosition") != null ? "true" : "false") + "]");
        foreach (var target in new[] { new Vector2(120, 80), new Vector2(240, 140) })
        {
            Mouse.current.WarpCursorPosition(target);
            Add("warp." + target.x + ".immediate", V(Input.mousePosition));
            for (int i = 0; i < 10; i++) yield return null;
            Add("warp." + target.x + ".legacy", V(Input.mousePosition));
            Add("warp." + target.x + ".mouse", V(Mouse.current.position.ReadValue()));
        }
        Add("complete", "true");
        if (finished != null) finished(0); else EditorApplication.Exit(0);
    }
}

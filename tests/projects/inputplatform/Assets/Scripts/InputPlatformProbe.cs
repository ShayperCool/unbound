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
    const string MacCG = "/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics";
    const string MacCF = "/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation";
    [StructLayout(LayoutKind.Sequential)] struct CGPoint { public double x, y; }
    [StructLayout(LayoutKind.Sequential)] struct CGSize { public double width, height; }
    [StructLayout(LayoutKind.Sequential)] struct CGRect { public CGPoint origin; public CGSize size; }
    [DllImport(MacObjC)] static extern IntPtr objc_getClass(string name);
    [DllImport(MacObjC)] static extern IntPtr sel_registerName(string name);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern IntPtr ObjcSendPtr(IntPtr obj, IntPtr sel);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern IntPtr ObjcSendPtrUlong(IntPtr obj, IntPtr sel, ulong arg);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern long ObjcSendLong(IntPtr obj, IntPtr sel);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern ulong ObjcSendUlong(IntPtr obj, IntPtr sel);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern double ObjcSendDouble(IntPtr obj, IntPtr sel);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern byte ObjcSendBool(IntPtr obj, IntPtr sel);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern CGPoint ObjcSendPoint(IntPtr obj, IntPtr sel);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern CGRect ObjcSendRect(IntPtr obj, IntPtr sel);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern void ObjcSendVoidPoint(IntPtr obj, IntPtr sel, CGPoint pt);
    [DllImport(MacCG)] static extern IntPtr CGEventCreate(IntPtr source);
    [DllImport(MacCG)] static extern CGPoint CGEventGetLocation(IntPtr ev);
    [DllImport(MacCG)] static extern IntPtr CGEventCreateMouseEvent(IntPtr source, uint mouseType, CGPoint mouseCursorPosition, uint mouseButton);
    [DllImport(MacCG)] static extern void CGEventSetIntegerValueField(IntPtr ev, uint field, long value);
    [DllImport(MacCG)] static extern void CGEventPost(uint tap, IntPtr ev);
    [DllImport(MacCG)] static extern void CGEventPostToPid(int pid, IntPtr ev);
    [DllImport(MacCF)] static extern void CFRelease(IntPtr cf);

    static Vector2 ReadMacHostMousePoints()
    {
        IntPtr cls = objc_getClass("NSEvent");
        if (cls == IntPtr.Zero) return Vector2.zero;
        CGPoint pt = ObjcSendPoint(cls, sel_registerName("mouseLocation"));
        return new Vector2((float)pt.x, (float)pt.y);
    }

    static IntPtr FindMacAppWindow()
    {
        IntPtr appCls = objc_getClass("NSApplication");
        if (appCls == IntPtr.Zero) return IntPtr.Zero;
        IntPtr app = ObjcSendPtr(appCls, sel_registerName("sharedApplication"));
        if (app == IntPtr.Zero) return IntPtr.Zero;
        IntPtr windows = ObjcSendPtr(app, sel_registerName("windows"));
        if (windows == IntPtr.Zero) return IntPtr.Zero;
        ulong count = ObjcSendUlong(windows, sel_registerName("count"));
        IntPtr selObj = sel_registerName("objectAtIndex:");
        IntPtr selVis = sel_registerName("isVisible");
        for (ulong i = 0; i < count; i++)
        {
            IntPtr win = ObjcSendPtrUlong(windows, selObj, i);
            if (win != IntPtr.Zero && ObjcSendBool(win, selVis) != 0)
                return win;
        }
        return count > 0 ? ObjcSendPtrUlong(windows, selObj, 0) : IntPtr.Zero;
    }

    static bool TryMoveWindowToHiDpiScreen(IntPtr window)
    {
        if (window == IntPtr.Zero) return false;
        IntPtr screenCls = objc_getClass("NSScreen");
        if (screenCls == IntPtr.Zero) return false;
        IntPtr screens = ObjcSendPtr(screenCls, sel_registerName("screens"));
        if (screens == IntPtr.Zero) return false;
        ulong count = ObjcSendUlong(screens, sel_registerName("count"));
        IntPtr selObj = sel_registerName("objectAtIndex:");
        IntPtr selScale = sel_registerName("backingScaleFactor");
        IntPtr selVisFrame = sel_registerName("visibleFrame");
        for (ulong i = 0; i < count; i++)
        {
            IntPtr scr = ObjcSendPtrUlong(screens, selObj, i);
            if (scr == IntPtr.Zero) continue;
            double scale = ObjcSendDouble(scr, selScale);
            if (scale > 1.0)
            {
                CGRect vis = ObjcSendRect(scr, selVisFrame);
                var origin = new CGPoint { x = vis.origin.x + 80.0, y = vis.origin.y + 80.0 };
                ObjcSendVoidPoint(window, sel_registerName("setFrameOrigin:"), origin);
                return true;
            }
        }
        return false;
    }

    static void PostMacUnlockedHostMove(double dxPoints, double dyPoints)
    {
        IntPtr probeEv = CGEventCreate(IntPtr.Zero);
        if (probeEv == IntPtr.Zero) return;
        CGPoint loc = CGEventGetLocation(probeEv);
        CFRelease(probeEv);
        // kCGEventMouseMoved = 5; kCGHIDEventTap = 0.
        var target = new CGPoint { x = loc.x + dxPoints, y = loc.y + dyPoints };
        IntPtr ev = CGEventCreateMouseEvent(IntPtr.Zero, 5u, target, 0u);
        if (ev == IntPtr.Zero) return;
        CGEventPost(0u, ev);
        CFRelease(ev);
    }

    static void AppendCgTraceMarker(string label)
    {
        string path = Environment.GetEnvironmentVariable("INPUTPLATFORM_CG_TRACE_LOG");
        if (string.IsNullOrEmpty(path)) return;
        File.AppendAllText(path, "marker " + label + "\n");
    }

    static void PostMacLockedMouseDelta(int dx, int dy)
    {
        IntPtr probeEv = CGEventCreate(IntPtr.Zero);
        if (probeEv == IntPtr.Zero) return;
        CGPoint loc = CGEventGetLocation(probeEv);
        CFRelease(probeEv);
        // kCGEventMouseMoved = 5; kCGMouseEventDeltaX = 4; kCGMouseEventDeltaY = 5.
        IntPtr ev = CGEventCreateMouseEvent(IntPtr.Zero, 5u, loc, 0u);
        if (ev == IntPtr.Zero) return;
        CGEventSetIntegerValueField(ev, 4u, dx);
        CGEventSetIntegerValueField(ev, 5u, dy);
        CGEventPostToPid(Process.GetCurrentProcess().Id, ev);
        CFRelease(ev);
    }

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

    IEnumerator RunMacWarpHostVerify()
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

            IntPtr win = FindMacAppWindow();
            bool movedToHiDpi = TryMoveWindowToHiDpiScreen(win);
            double scale = 1.0;
            IntPtr selScale = sel_registerName("backingScaleFactor");
            if (win != IntPtr.Zero)
            {
                for (int i = 0; i < 30; i++)
                {
                    scale = ObjcSendDouble(win, selScale);
                    if (!movedToHiDpi || scale > 1.0) break;
                    yield return null;
                }
                yield return null;
                yield return null;
            }
            Add("hidpi.available", movedToHiDpi ? "true" : "false");
            Add("hidpi.scale", F((float)scale));
            Add("hidpi.screen", "[" + Screen.width + "," + Screen.height + "]");

            foreach (var (name, target) in new[] {
                ("in1", new Vector2(120, 80)),
                ("in2", new Vector2(240, 140)),
                ("outNegX", new Vector2(-40, 80)),
            })
            {
                Mouse.current.WarpCursorPosition(target);
                yield return null;
                Add("hidpi." + name + ".next.legacy", V(Input.mousePosition));
                Add("hidpi." + name + ".next.mouse", V(Mouse.current.position.ReadValue()));
                Add("hidpi." + name + ".next.delta", V(Mouse.current.delta.ReadValue()));
                Add("hidpi." + name + ".next.legacyDelta", V(Input.mousePositionDelta));
                Add("hidpi." + name + ".hostPoints", V(ReadMacHostMousePoints()));
                if (name == "in2")
                {
                    // Immediately after an unlocked warp (well inside Quartz's 250ms default
                    // suppression window), move through the system HID event tap by (+10, -6)
                    // Quartz points (+10*scale, +6*scale in Unity pixels) and verify immediate
                    // unlocked motion reaches both backends.
                    PostMacUnlockedHostMove(10.0, -6.0);
                    Vector2 uDelta = Vector2.zero;
                    Vector2 uLegacyDelta = Vector2.zero;
                    for (int i = 0; i < 15; i++)
                    {
                        yield return null;
                        uDelta += Mouse.current.delta.ReadValue();
                        uLegacyDelta += (Vector2)Input.mousePositionDelta;
                        if (uDelta != Vector2.zero && uLegacyDelta != Vector2.zero) break;
                    }
                    Add("unlockedMotion.after.legacy", V(Input.mousePosition));
                    Add("unlockedMotion.after.mouse", V(Mouse.current.position.ReadValue()));
                    Add("unlockedMotion.after.delta", V(uDelta));
                    Add("unlockedMotion.after.legacyDelta", V(uLegacyDelta));
                }
                yield return null;
            }

            // Confined + warp in the same frame: macOS does not support confinement, so cursor stays
            // associated (`assoc 1` after warp) while Cursor.lockState reports Confined (2).
            Cursor.lockState = CursorLockMode.Confined;
            Mouse.current.WarpCursorPosition(new Vector2(180, 100));
            yield return null;
            Add("confinedWarp.lock", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
            Add("confinedWarp.legacy", V(Input.mousePosition));
            Add("confinedWarp.mouse", V(Mouse.current.position.ReadValue()));

            // Same-frame Locked + warp: must disassociate BEFORE warping (never calling assoc 1),
            // then a settled locked warp, then locked motion checks. Recording beforeLockPoints
            // before the first locked warp verifies cumulative multi-warp jump subtraction too.
            Vector2 beforeLockPoints = ReadMacHostMousePoints();
            Cursor.lockState = CursorLockMode.Locked;
            Mouse.current.WarpCursorPosition(new Vector2(160, 96));
            yield return null;
            Add("sameFrameLocked.lock", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
            Add("sameFrameLocked.legacy", V(Input.mousePosition));
            Add("sameFrameLocked.mouse", V(Mouse.current.position.ReadValue()));

            Mouse.current.WarpCursorPosition(new Vector2(200, 110));
            yield return null;
            Vector2 afterLockPoints = ReadMacHostMousePoints();
            Add("lockedMotion.warped.legacy", V(Input.mousePosition));
            Add("lockedMotion.warped.mouse", V(Mouse.current.position.ReadValue()));
            Add("lockedMotion.warped.delta", V(Mouse.current.delta.ReadValue()));
            Add("lockedMotion.warped.legacyDelta", V(Input.mousePositionDelta));
            Add("lockedMotion.warped.lock", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
            int quartzJumpX = Mathf.RoundToInt(afterLockPoints.x - beforeLockPoints.x);
            int quartzJumpY = Mathf.RoundToInt(beforeLockPoints.y - afterLockPoints.y);
            Vector2 motionDelta = Vector2.zero;
            Vector2 legacyMotionDelta = Vector2.zero;
            PostMacLockedMouseDelta(quartzJumpX + 12, quartzJumpY - 7);
            for (int i = 0; i < 15; i++)
            {
                yield return null;
                motionDelta += Mouse.current.delta.ReadValue();
                legacyMotionDelta += (Vector2)Input.mousePositionDelta;
                if (motionDelta != Vector2.zero && legacyMotionDelta != Vector2.zero) break;
            }
            Add("lockedMotion.after.lock", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
            Add("lockedMotion.after.legacy", V(Input.mousePosition));
            Add("lockedMotion.after.mouse", V(Mouse.current.position.ReadValue()));
            Add("lockedMotion.after.delta", V(motionDelta));
            Add("lockedMotion.after.legacyDelta", V(legacyMotionDelta));

            Vector2 secondDelta = Vector2.zero;
            Vector2 secondLegacyDelta = Vector2.zero;
            PostMacLockedMouseDelta(5, -3);
            for (int i = 0; i < 15; i++)
            {
                yield return null;
                secondDelta += Mouse.current.delta.ReadValue();
                secondLegacyDelta += (Vector2)Input.mousePositionDelta;
                if (secondDelta != Vector2.zero && secondLegacyDelta != Vector2.zero) break;
            }
            Add("lockedMotion.second.delta", V(secondDelta));
            Add("lockedMotion.second.legacyDelta", V(secondLegacyDelta));

            // Single zero-delta native NSEvent after a locked warp (simulating physical motion
            // that exactly cancels the warp jump inside one event, which winit drops): must still
            // consume the pending warp correction and report -quartzJump, leaving the next event
            // untouched.
            Mouse.current.WarpCursorPosition(new Vector2(140, 80));
            yield return null;
            Vector2 zeroEventDelta = Vector2.zero;
            Vector2 zeroEventLegacyDelta = Vector2.zero;
            PostMacLockedMouseDelta(0, 0);
            for (int i = 0; i < 15; i++)
            {
                yield return null;
                zeroEventDelta += Mouse.current.delta.ReadValue();
                zeroEventLegacyDelta += (Vector2)Input.mousePositionDelta;
                if (zeroEventDelta != Vector2.zero && zeroEventLegacyDelta != Vector2.zero) break;
            }
            Add("lockedMotion.zeroEvent.delta", V(zeroEventDelta));
            Add("lockedMotion.zeroEvent.legacyDelta", V(zeroEventLegacyDelta));

            Vector2 afterZeroDelta = Vector2.zero;
            Vector2 afterZeroLegacyDelta = Vector2.zero;
            PostMacLockedMouseDelta(7, -4);
            for (int i = 0; i < 15; i++)
            {
                yield return null;
                afterZeroDelta += Mouse.current.delta.ReadValue();
                afterZeroLegacyDelta += (Vector2)Input.mousePositionDelta;
                if (afterZeroDelta != Vector2.zero && afterZeroLegacyDelta != Vector2.zero) break;
            }
            Add("lockedMotion.afterZero.delta", V(afterZeroDelta));
            Add("lockedMotion.afterZero.legacyDelta", V(afterZeroLegacyDelta));

            AppendCgTraceMarker("before_unlock");
            Cursor.lockState = CursorLockMode.None;
            yield return null;
            yield return null;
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
        Add("hostVerify.logs", "[" + string.Join(",", escapedLogs) + "]");
        Add("complete", "true");
        if (finished != null) finished(0); else EditorApplication.Exit(0);
    }

    static void Xdotool(string args)
    {
        using (var p = Process.Start(new ProcessStartInfo("xdotool", args) { UseShellExecute = false }))
        {
            if (p == null || !p.WaitForExit(10000) || p.ExitCode != 0)
                throw new Exception("xdotool failed: " + args);
        }
    }

    static string XdotoolOutput(string args)
    {
        using (var p = Process.Start(new ProcessStartInfo("xdotool", args) { UseShellExecute = false, RedirectStandardOutput = true }))
        {
            string s = p.StandardOutput.ReadToEnd();
            if (!p.WaitForExit(10000) || p.ExitCode != 0)
                throw new Exception("xdotool failed: " + args);
            return s.Trim();
        }
    }

    static Vector2 ReadX11Mouse()
    {
        var s = XdotoolOutput("getmouselocation");
        int x = 0, y = 0;
        foreach (var tok in s.Split(' '))
        {
            if (tok.StartsWith("x:")) int.TryParse(tok.Substring(2), out x);
            else if (tok.StartsWith("y:")) int.TryParse(tok.Substring(2), out y);
        }
        return new Vector2(x, y);
    }

    static Vector2 AxisRawMouse() => new Vector2(Input.GetAxisRaw("Mouse X"), Input.GetAxisRaw("Mouse Y"));

    IEnumerator LinuxWarpStep(string name, Vector2 target)
    {
        Vector2 beforeLegacy = Input.mousePosition;
        Vector2 beforeMouse = Mouse.current.position.ReadValue();
        Vector2 beforeX11 = ReadX11Mouse();
        Mouse.current.WarpCursorPosition(target);
        Add("warp." + name + ".immediate.legacySame", ((Vector2)Input.mousePosition == beforeLegacy) ? "true" : "false");
        Add("warp." + name + ".immediate.mouseSame", (Mouse.current.position.ReadValue() == beforeMouse) ? "true" : "false");
        Add("warp." + name + ".immediate.x11Same", (ReadX11Mouse() == beforeX11) ? "true" : "false");
        Add("warp." + name + ".immediate.delta", V(Mouse.current.delta.ReadValue()));
        Add("warp." + name + ".immediate.legacyDelta", V(Input.mousePositionDelta));
        Add("warp." + name + ".immediate.axis", V(AxisRawMouse()));
        yield return null;
        Vector2 nextLegacy = Input.mousePosition;
        Vector2 nextMouse = Mouse.current.position.ReadValue();
        Vector2 nextX11 = ReadX11Mouse();
        Add("warp." + name + ".next.legacy", V(nextLegacy));
        Add("warp." + name + ".next.mouse", V(nextMouse));
        Add("warp." + name + ".next.delta", V(Mouse.current.delta.ReadValue()));
        Add("warp." + name + ".next.legacyDelta", V(Input.mousePositionDelta));
        Add("warp." + name + ".next.axis", V(AxisRawMouse()));
        Add("warp." + name + ".next.x11", V(nextX11));
        Add("warp." + name + ".next.x11Delta", V(nextX11 - beforeX11));
        Add("warp." + name + ".next.lock", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
        yield return null;
        yield return null;
        Vector2 settledLegacy = Input.mousePosition;
        Vector2 settledMouse = Mouse.current.position.ReadValue();
        Vector2 settledX11 = ReadX11Mouse();
        Add("warp." + name + ".settled.legacy", V(settledLegacy));
        Add("warp." + name + ".settled.mouse", V(settledMouse));
        Add("warp." + name + ".settled.delta", V(Mouse.current.delta.ReadValue()));
        Add("warp." + name + ".settled.legacyDelta", V(Input.mousePositionDelta));
        Add("warp." + name + ".settled.axis", V(AxisRawMouse()));
        Add("warp." + name + ".settled.x11", V(settledX11));
        Add("warp." + name + ".settled.lock", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
    }

    IEnumerator RunLinuxWarp()
    {
        var logs = new List<string>();
        Application.LogCallback onLog = (cond, _, type) =>
        {
            if (type != LogType.Log) logs.Add(type + ":" + cond);
        };
        Application.logMessageReceived += onLog;
        try
        {
            if (Environment.GetEnvironmentVariable("INPUTPLATFORM_ENGINE") == "1")
            {
                string pid = Process.GetCurrentProcess().Id.ToString(CultureInfo.InvariantCulture);
                var wins = XdotoolOutput($"search --onlyvisible --pid {pid}").Split(new[] { '\n', '\r', ' ' }, StringSplitOptions.RemoveEmptyEntries);
                string win = wins[wins.Length - 1];
                Xdotool($"windowmove --sync {win} 0 0 windowfocus --sync {win}");
                PlayModeWindow.SetCustomRenderingResolution(640, 360, "LinuxWarp");
                for (int i = 0; i < 4; i++) yield return null;
            }
            else
            {
                var gvType = typeof(EditorWindow).Assembly.GetType("UnityEditor.GameView");
                var gvs = Resources.FindObjectsOfTypeAll(gvType);
                if (gvs.Length > 0)
                {
                    var snapZoom = gvType.GetMethod("SnapZoom", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Public);
                    snapZoom?.Invoke(gvs[0], new object[] { 1.0f });
                }
                yield return null;
            }
            Add("screen", "[" + Screen.width + "," + Screen.height + "]");
            Add("mousePresent", Mouse.current != null ? "true" : "false");
            Add("legacyWarp", "[" + (typeof(Cursor).GetMethod("WarpCursorPosition") != null ? "true" : "false") + "," + (typeof(Input).GetMethod("WarpMousePosition") != null ? "true" : "false") + "]");
            Add("lock.initial", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));

            // Warp to Game View center and click so Play mode focus & CursorLockMode.Locked engage.
            Mouse.current.WarpCursorPosition(new Vector2(320, 180));
            yield return null;
            yield return null;
            Xdotool("click 1");
            yield return null;
            yield return null;

            // 1. In-window warps
            yield return LinuxWarpStep("in1", new Vector2(120, 80));
            yield return LinuxWarpStep("in2", new Vector2(240, 140));

            // 2. Fractional warps (floor in X11 top-left pixel coordinates)
            yield return LinuxWarpStep("fracPosLow", new Vector2(180.1f, 110.1f));
            yield return LinuxWarpStep("fracPosHigh", new Vector2(180.9f, 110.9f));
            yield return LinuxWarpStep("fracNegLow", new Vector2(-40.1f, -30.1f));
            yield return LinuxWarpStep("fracNegHigh", new Vector2(-40.9f, -30.9f));

            // 3. Outside Game View (all four sides, inside the surrounding X11 window)
            yield return LinuxWarpStep("outNegX", new Vector2(-40, 80));
            yield return LinuxWarpStep("outNegY", new Vector2(120, -30));
            yield return LinuxWarpStep("outPosX", new Vector2(680, 140));
            yield return LinuxWarpStep("outPosY", new Vector2(240, 400));
            yield return LinuxWarpStep("backIn", new Vector2(160, 100));
            yield return LinuxWarpStep("samePos", new Vector2(160, 100));

            // 4. Unlocked X11 pointer motion: inside, outside Game View, outside entire X11 window, re-entry, drag outside
            Xdotool("mousemove_relative -- 20 -10");
            yield return null;
            Add("motion.in.delta", V(Mouse.current.delta.ReadValue()));
            Add("motion.in.legacyDelta", V(Input.mousePositionDelta));
            Add("motion.in.axis", V(AxisRawMouse()));
            Add("motion.in.match", ((Vector2)Input.mousePosition == Mouse.current.position.ReadValue()) ? "true" : "false");
            yield return null;

            Xdotool("mousemove_relative -- -210 0");
            yield return null;
            Add("motion.outGV1.delta", V(Mouse.current.delta.ReadValue()));
            Add("motion.outGV1.legacyDelta", V(Input.mousePositionDelta));
            Add("motion.outGV1.axis", V(AxisRawMouse()));
            Add("motion.outGV1.match", ((Vector2)Input.mousePosition == Mouse.current.position.ReadValue()) ? "true" : "false");
            yield return null;

            Xdotool("mousemove_relative -- -15 -10");
            yield return null;
            Add("motion.outGV2.delta", V(Mouse.current.delta.ReadValue()));
            Add("motion.outGV2.legacyDelta", V(Input.mousePositionDelta));
            Add("motion.outGV2.axis", V(AxisRawMouse()));
            Add("motion.outGV2.match", ((Vector2)Input.mousePosition == Mouse.current.position.ReadValue()) ? "true" : "false");
            Vector2 frozenLegacy = Input.mousePosition;
            Vector2 frozenMouse = Mouse.current.position.ReadValue();
            yield return null;

            // Warp outside the entire X11 window (still inside 1920x1080 root screen)
            yield return LinuxWarpStep("outWindow", new Vector2(1200, 100));
            Add("outWindow.frozenLegacy", ((Vector2)Input.mousePosition == frozenLegacy) ? "true" : "false");
            Add("outWindow.frozenMouse", (Mouse.current.position.ReadValue() == frozenMouse) ? "true" : "false");
            Vector2 x11OutBefore = ReadX11Mouse();
            Add("outWindow.x11BeyondWindow", (x11OutBefore.x >= 1400f) ? "true" : "false");

            // Move while still outside the entire X11 window
            Xdotool("mousemove_relative -- 20 -10");
            yield return null;
            Add("motion.outWindow.x11Delta", V(ReadX11Mouse() - x11OutBefore));
            Add("motion.outWindow.frozenLegacy", ((Vector2)Input.mousePosition == frozenLegacy) ? "true" : "false");
            Add("motion.outWindow.frozenMouse", (Mouse.current.position.ReadValue() == frozenMouse) ? "true" : "false");
            Add("motion.outWindow.delta", V(Mouse.current.delta.ReadValue()));
            Add("motion.outWindow.legacyDelta", V(Input.mousePositionDelta));
            Add("motion.outWindow.axis", V(AxisRawMouse()));
            yield return null;

            // Re-enter via warp
            yield return LinuxWarpStep("reenter", new Vector2(200, 180));

            // Drag outside the entire X11 window with left mouse button held (implicit X11 pointer grab)
            Xdotool("mousedown 1");
            yield return null;
            Xdotool("mousemove 1550 400");
            yield return null;
            Vector2 dragOut1Legacy = Input.mousePosition;
            Vector2 dragOut1Mouse = Mouse.current.position.ReadValue();
            Add("drag.out1.match", (dragOut1Legacy == dragOut1Mouse) ? "true" : "false");
            Add("drag.out1.beyondRight", (dragOut1Mouse.x > 640f) ? "true" : "false");
            Xdotool("mousemove_relative -- 20 -10");
            yield return null;
            Add("drag.out2.match", ((Vector2)Input.mousePosition == Mouse.current.position.ReadValue()) ? "true" : "false");
            Add("drag.out2.posDelta", V(Mouse.current.position.ReadValue() - dragOut1Mouse));
            Add("drag.out2.delta", V(Mouse.current.delta.ReadValue()));
            Add("drag.out2.legacyDelta", V(Input.mousePositionDelta));
            Add("drag.out2.axis", V(AxisRawMouse()));
            Xdotool("mouseup 1");
            yield return null;
            yield return null;

            // 5. CursorLockMode.Confined (unconfined in Linux Editor Play mode)
            yield return LinuxWarpStep("preConfined", new Vector2(120, 80));
            Cursor.lockState = CursorLockMode.Confined;
            yield return null;
            yield return null;
            Add("confined.lock", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
            yield return LinuxWarpStep("confinedIn", new Vector2(200, 120));
            yield return LinuxWarpStep("confinedOutGV", new Vector2(680, 120));
            yield return LinuxWarpStep("confinedOutWindow", new Vector2(1200, 120));
            Add("confinedOutWindow.x11BeyondWindow", (ReadX11Mouse().x >= 1400f) ? "true" : "false");

            // 6. CursorLockMode.Locked: same-frame lock + warp, settled locked warps, post-warp motion, unlock
            Cursor.lockState = CursorLockMode.None;
            yield return null;
            yield return null;
            yield return LinuxWarpStep("preLock", new Vector2(120, 80));

            Vector2 preLockMouse = Mouse.current.position.ReadValue();
            Cursor.lockState = CursorLockMode.Locked;
            Mouse.current.WarpCursorPosition(new Vector2(220, 140));
            Add("sameFrameLock.immediate.lock", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
            Add("sameFrameLock.immediate.mouseSame", (Mouse.current.position.ReadValue() == preLockMouse) ? "true" : "false");
            Add("sameFrameLock.immediate.delta", V(Mouse.current.delta.ReadValue()));
            Add("sameFrameLock.immediate.legacyDelta", V(Input.mousePositionDelta));
            yield return null;
            Vector2 lockCenterMouse = Mouse.current.position.ReadValue();
            Vector2 lockCenterX11 = ReadX11Mouse();
            Add("sameFrameLock.next.lock", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
            Add("sameFrameLock.next.delta", V(Mouse.current.delta.ReadValue()));
            Add("sameFrameLock.next.mouse", V(lockCenterMouse));
            Add("sameFrameLock.next.x11", V(lockCenterX11));
            yield return null;
            yield return null;
            Add("sameFrameLock.settled.lock", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
            Add("sameFrameLock.settled.delta", V(Mouse.current.delta.ReadValue()));
            Add("sameFrameLock.settled.legacyDelta", V(Input.mousePositionDelta));
            Add("sameFrameLock.settled.axis", V(AxisRawMouse()));
            Add("sameFrameLock.settled.mousePinned", (Mouse.current.position.ReadValue() == lockCenterMouse) ? "true" : "false");
            Add("sameFrameLock.settled.x11Pinned", (ReadX11Mouse() == lockCenterX11) ? "true" : "false");

            yield return LinuxWarpStep("lockedIn1", new Vector2(180, 90));
            yield return LinuxWarpStep("lockedIn2", new Vector2(300, 170));
            yield return LinuxWarpStep("lockedOut", new Vector2(-30, 90));
            yield return LinuxWarpStep("lockedOutRoot", new Vector2(-2000, 90));
            // Verify root clamping: target x clamped to root screen x=0 gives delta.x == -lockCenterX11.x
            // (recorded on next frame above; also record lockCenterX11 for exact root-clamp verification).
            Add("locked.centerX11", V(lockCenterX11));

            // Post-warp X11 relative motion while locked
            Xdotool("mousemove_relative -- 15 -8");
            yield return null;
            Add("lockedMotion1.next.lock", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
            Add("lockedMotion1.next.delta", V(Mouse.current.delta.ReadValue()));
            Add("lockedMotion1.next.legacyDelta", V(Input.mousePositionDelta));
            Add("lockedMotion1.next.axis", V(AxisRawMouse()));
            Add("lockedMotion1.next.mousePinned", (Mouse.current.position.ReadValue() == lockCenterMouse) ? "true" : "false");
            Add("lockedMotion1.next.x11Pinned", (ReadX11Mouse() == lockCenterX11) ? "true" : "false");
            yield return null;
            Add("lockedMotion1.settled.delta", V(Mouse.current.delta.ReadValue()));
            Add("lockedMotion1.settled.legacyDelta", V(Input.mousePositionDelta));
            Add("lockedMotion1.settled.axis", V(AxisRawMouse()));

            Xdotool("mousemove_relative -- 7 4");
            yield return null;
            Add("lockedMotion2.next.lock", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
            Add("lockedMotion2.next.delta", V(Mouse.current.delta.ReadValue()));
            Add("lockedMotion2.next.legacyDelta", V(Input.mousePositionDelta));
            Add("lockedMotion2.next.axis", V(AxisRawMouse()));
            Add("lockedMotion2.next.mousePinned", (Mouse.current.position.ReadValue() == lockCenterMouse) ? "true" : "false");
            Add("lockedMotion2.next.x11Pinned", (ReadX11Mouse() == lockCenterX11) ? "true" : "false");
            yield return null;
            Add("lockedMotion2.settled.delta", V(Mouse.current.delta.ReadValue()));
            Add("lockedMotion2.settled.legacyDelta", V(Input.mousePositionDelta));
            Add("lockedMotion2.settled.axis", V(AxisRawMouse()));

            // Unlock after locked warp & motion
            Cursor.lockState = CursorLockMode.None;
            yield return null;
            yield return null;
            Add("unlocked.lock", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
            Add("unlocked.delta", V(Mouse.current.delta.ReadValue()));
            Add("unlocked.legacyDelta", V(Input.mousePositionDelta));
            Add("unlocked.axis", V(AxisRawMouse()));

            yield return LinuxWarpStep("afterUnlock", new Vector2(150, 110));
            Xdotool("mousemove_relative -- 10 -6");
            yield return null;
            Add("afterUnlockMotion.next.match", ((Vector2)Input.mousePosition == Mouse.current.position.ReadValue()) ? "true" : "false");
            Add("afterUnlockMotion.next.delta", V(Mouse.current.delta.ReadValue()));
            Add("afterUnlockMotion.next.legacyDelta", V(Input.mousePositionDelta));
            Add("afterUnlockMotion.next.axis", V(AxisRawMouse()));
            yield return null;
            Add("afterUnlockMotion.settled.delta", V(Mouse.current.delta.ReadValue()));
            Add("afterUnlockMotion.settled.legacyDelta", V(Input.mousePositionDelta));
        }
        finally
        {
            Cursor.lockState = CursorLockMode.None;
            Application.logMessageReceived -= onLog;
        }
        var escapedLogs = new List<string>(logs.Count);
        foreach (var l in logs) escapedLogs.Add(Q(l));
        Add("warp.logs", "[" + string.Join(",", escapedLogs) + "]");
        Add("complete", "true");
        if (finished != null) finished(0); else EditorApplication.Exit(0);
    }

    IEnumerator RunLinuxWarpStandalone()
    {
        var logs = new List<string>();
        Application.LogCallback onLog = (cond, _, type) =>
        {
            if (type != LogType.Log) logs.Add(type + ":" + cond);
        };
        Application.logMessageReceived += onLog;
        try
        {
            // Place bare 640x360 window at (400, 200) inside 1920x1080 private Xvfb so there is
            // desktop room outside the window on all four sides.
            string pid = Process.GetCurrentProcess().Id.ToString(CultureInfo.InvariantCulture);
            var wins = XdotoolOutput($"search --onlyvisible --pid {pid}").Split(new[] { '\n', '\r', ' ' }, StringSplitOptions.RemoveEmptyEntries);
            string win = wins[wins.Length - 1];
            Xdotool($"windowmove --sync {win} 400 200 windowfocus --sync {win}");
            for (int i = 0; i < 4; i++) yield return null;

            Add("standalone.screen", "[" + Screen.width + "," + Screen.height + "]");
            Add("standalone.visible.initial", Cursor.visible ? "true" : "false");
            Mouse.current.WarpCursorPosition(new Vector2(120, 80));
            yield return null;
            Add("standalone.in1.legacy", V(Input.mousePosition));
            Add("standalone.in1.mouse", V(Mouse.current.position.ReadValue()));
            Add("standalone.in1.x11", V(ReadX11Mouse()));

            Mouse.current.WarpCursorPosition(new Vector2(240, 140));
            yield return null;
            Add("standalone.in2.legacy", V(Input.mousePosition));
            Add("standalone.in2.mouse", V(Mouse.current.position.ReadValue()));
            Add("standalone.in2.delta", V(Mouse.current.delta.ReadValue()));
            Add("standalone.in2.legacyDelta", V(Input.mousePositionDelta));
            Add("standalone.in2.axis", V(AxisRawMouse()));
            Add("standalone.in2.x11", V(ReadX11Mouse()));

            // Fractional floor rounding
            Mouse.current.WarpCursorPosition(new Vector2(180.9f, 110.1f));
            yield return null;
            Add("standalone.frac.legacy", V(Input.mousePosition));
            Add("standalone.frac.mouse", V(Mouse.current.position.ReadValue()));

            // Outside-window warps on all four sides move the OS X11 cursor without warning while
            // keeping legacy/mouse frozen at the last in-window coordinate.
            Vector2 lastIn = new Vector2(180, 111);
            foreach (var (label, target) in new[] {
                ("outNegX", new Vector2(-40, 80)),
                ("outNegY", new Vector2(120, -30)),
                ("outPosX", new Vector2(680, 140)),
                ("outPosY", new Vector2(240, 400)),
            })
            {
                Mouse.current.WarpCursorPosition(target);
                yield return null;
                Add("standalone." + label + ".x11", V(ReadX11Mouse()));
                Add("standalone." + label + ".frozen", ((Vector2)Input.mousePosition == lastIn && Mouse.current.position.ReadValue() == lastIn) ? "true" : "false");
                Add("standalone." + label + ".delta", V(Mouse.current.delta.ReadValue()));
                Add("standalone." + label + ".legacyDelta", V(Input.mousePositionDelta));
            }

            // Re-enter via warp
            Mouse.current.WarpCursorPosition(new Vector2(200, 120));
            yield return null;
            Add("standalone.reenter.legacy", V(Input.mousePosition));
            Add("standalone.reenter.mouse", V(Mouse.current.position.ReadValue()));
            Add("standalone.reenter.delta", V(Mouse.current.delta.ReadValue()));
            Add("standalone.reenter.legacyDelta", V(Input.mousePositionDelta));

            // Locked mode: center at (320, 180), locked outside-window warp, locked motion, and
            // same-frame unlock + outside-window warp (deferred past Last ungrab).
            Cursor.lockState = CursorLockMode.Locked;
            Mouse.current.WarpCursorPosition(new Vector2(260, 150));
            yield return null;
            Add("standalone.sameFrameLock.legacy", V(Input.mousePosition));
            Add("standalone.sameFrameLock.mouse", V(Mouse.current.position.ReadValue()));
            Add("standalone.sameFrameLock.delta", V(Mouse.current.delta.ReadValue()));
            Add("standalone.sameFrameLock.legacyDelta", V(Input.mousePositionDelta));
            Add("standalone.sameFrameLock.x11", V(ReadX11Mouse()));

            Mouse.current.WarpCursorPosition(new Vector2(-30, 90));
            yield return null;
            Add("standalone.lockedOut.legacy", V(Input.mousePosition));
            Add("standalone.lockedOut.mouse", V(Mouse.current.position.ReadValue()));
            Add("standalone.lockedOut.delta", V(Mouse.current.delta.ReadValue()));
            Add("standalone.lockedOut.legacyDelta", V(Input.mousePositionDelta));
            Add("standalone.lockedOut.x11", V(ReadX11Mouse()));

            Xdotool("mousemove_relative -- 16 -8");
            yield return null;
            Add("standalone.lockedMotion.delta", V(Mouse.current.delta.ReadValue()));
            Add("standalone.lockedMotion.legacyDelta", V(Input.mousePositionDelta));
            Add("standalone.lockedMotion.axis", V(AxisRawMouse()));
            Add("standalone.lockedMotion.x11", V(ReadX11Mouse()));

            // Same-frame unlock + outside-window warp must NOT be clamped to window edge by X11 grab!
            // Also verify Cursor.visible property stays true while locked and setting false persists on unlock.
            Add("standalone.visible.whileLocked", Cursor.visible ? "true" : "false");
            Cursor.visible = false;
            Cursor.lockState = CursorLockMode.None;
            Mouse.current.WarpCursorPosition(new Vector2(-40, 80));
            yield return null;
            Add("standalone.sameFrameUnlockOut.lock", ((int)Cursor.lockState).ToString(CultureInfo.InvariantCulture));
            Add("standalone.sameFrameUnlockOut.x11", V(ReadX11Mouse()));
            Add("standalone.visible.afterUnlockFalse", Cursor.visible ? "true" : "false");
        }
        finally
        {
            Cursor.visible = true;
            Cursor.lockState = CursorLockMode.None;
            Application.logMessageReceived -= onLog;
        }
        var escapedLogs = new List<string>(logs.Count);
        foreach (var l in logs) escapedLogs.Add(Q(l));
        Add("standalone.logs", "[" + string.Join(",", escapedLogs) + "]");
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
        if (Environment.GetEnvironmentVariable("INPUTPLATFORM_MAC_WARP_HOST_VERIFY") == "1")
        {
            yield return RunMacWarpHostVerify();
            yield break;
        }
        if (Environment.GetEnvironmentVariable("INPUTPLATFORM_LINUX_WARP") == "1")
        {
            yield return RunLinuxWarp();
            yield break;
        }
        if (Environment.GetEnvironmentVariable("INPUTPLATFORM_LINUX_WARP_STANDALONE") == "1")
        {
            yield return RunLinuxWarpStandalone();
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

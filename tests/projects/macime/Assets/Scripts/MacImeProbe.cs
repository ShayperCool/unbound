using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using UnityEditor;
using UnityEngine;
using UnityEngine.InputSystem;
using UnityEngine.InputSystem.LowLevel;
using UnityEngine.UIElements;
using Debug = UnityEngine.Debug;

/// <summary>
/// Measures macOS IME parity across legacy Input Manager, GUIUtility, IMGUI TextField,
/// UI Toolkit TextField, and Input System Keyboard (windowed Play mode and batch/headless).
/// </summary>
public class MacImeProbe : MonoBehaviour
{
    const string AbcInputSource = "com.apple.keylayout.ABC";
    const string JpInputSource = "com.apple.inputmethod.Kotoeri.RomajiTyping.Japanese";

    static readonly PropertyInfo s_GuiImeMode = typeof(GUIUtility).GetProperty("imeCompositionMode", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
    static readonly PropertyInfo s_GuiCompStr = typeof(GUIUtility).GetProperty("compositionString", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
    static readonly PropertyInfo s_GuiCompPos = typeof(GUIUtility).GetProperty("compositionCursorPos", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
    static readonly PropertyInfo s_GuiTextFieldInput = typeof(GUIUtility).GetProperty("textFieldInput", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);

    static readonly List<string> s_Logs = new List<string>();
    static void OnLog(string cond, string stack, LogType type)
    {
        if (type == LogType.Warning || type == LogType.Error || type == LogType.Exception || type == LogType.Assert)
            s_Logs.Add(type + ":" + cond);
    }

    static string Q(string s)
    {
        if (s == null) return "null";
        var sb = new StringBuilder(s.Length + 2);
        sb.Append('"');
        foreach (char c in s)
        {
            if (c == '\\') sb.Append("\\\\");
            else if (c == '"') sb.Append("\\\"");
            else if (c == '\n') sb.Append("\\n");
            else if (c == '\r') sb.Append("\\r");
            else if (c == '\t') sb.Append("\\t");
            else if (c < 0x20) sb.Append("\\u").Append(((int)c).ToString("x4", CultureInfo.InvariantCulture));
            else sb.Append(c);
        }
        sb.Append('"');
        return sb.ToString();
    }

    static string F(float v) => v.ToString("0.###", CultureInfo.InvariantCulture);
    static string V(Vector2 v) => "[" + F(v.x) + "," + F(v.y) + "]";
    static string B(bool v) => v ? "true" : "false";

    static void WriteRow(StreamWriter w, string key, string valueJson)
    {
        w.WriteLine("{\"k\":" + Q(key) + ",\"v\":" + valueJson + "}");
        w.Flush();
    }

    [DllImport("/System/Library/Frameworks/Carbon.framework/Carbon")]
    static extern IntPtr TISCreateInputSourceList(IntPtr properties, bool includeAllInstalled);
    [DllImport("/System/Library/Frameworks/Carbon.framework/Carbon")]
    static extern IntPtr TISGetInputSourceProperty(IntPtr source, IntPtr propertyKey);
    [DllImport("/System/Library/Frameworks/Carbon.framework/Carbon")]
    static extern int TISEnableInputSource(IntPtr source);
    [DllImport("/System/Library/Frameworks/Carbon.framework/Carbon")]
    static extern int TISSelectInputSource(IntPtr source);
    [DllImport("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation")]
    static extern long CFArrayGetCount(IntPtr array);
    [DllImport("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation")]
    static extern IntPtr CFArrayGetValueAtIndex(IntPtr array, long idx);
    [DllImport("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation")]
    static extern bool CFStringGetCString(IntPtr str, byte[] buffer, long bufferSize, uint encoding);
    [DllImport("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation")]
    static extern void CFRelease(IntPtr obj);

    static IntPtr s_CarbonHandle;
    static IntPtr s_KTisInputSourceId;

    static string ReadCfString(IntPtr cfStr)
    {
        if (cfStr == IntPtr.Zero) return null;
        var buf = new byte[512];
        if (!CFStringGetCString(cfStr, buf, buf.Length, 0x08000100u)) return null;
        int len = Array.IndexOf<byte>(buf, 0);
        if (len < 0) len = buf.Length;
        return Encoding.UTF8.GetString(buf, 0, len);
    }

    static void EnableAndSelect(string sourceId, bool select)
    {
        if (s_CarbonHandle == IntPtr.Zero)
        {
            s_CarbonHandle = dlopen("/System/Library/Frameworks/Carbon.framework/Carbon", 1);
            IntPtr keyPtr = dlsym(s_CarbonHandle, "kTISPropertyInputSourceID");
            if (keyPtr != IntPtr.Zero) s_KTisInputSourceId = Marshal.ReadIntPtr(keyPtr);
        }
        IntPtr list = TISCreateInputSourceList(IntPtr.Zero, true);
        if (list == IntPtr.Zero) throw new InvalidOperationException("TISCreateInputSourceList returned null");
        try
        {
            long count = CFArrayGetCount(list);
            for (long i = 0; i < count; i++)
            {
                IntPtr src = CFArrayGetValueAtIndex(list, i);
                if (ReadCfString(TISGetInputSourceProperty(src, s_KTisInputSourceId)) != sourceId) continue;
                TISEnableInputSource(src);
                if (select)
                {
                    int err = TISSelectInputSource(src);
                    if (err != 0) throw new InvalidOperationException("TISSelectInputSource failed (" + err + ") for " + sourceId);
                }
                return;
            }
        }
        finally
        {
            CFRelease(list);
        }
        throw new InvalidOperationException("macOS input source not found: " + sourceId);
    }

    static void SelectInputSource(string sourceId)
    {
        const string parentJp = "com.apple.inputmethod.Kotoeri.RomajiTyping";
        if (sourceId.StartsWith(parentJp + ".", StringComparison.Ordinal))
            EnableAndSelect(parentJp, select: false);
        EnableAndSelect(sourceId, select: true);
    }

    static string WorkerException(Action action)
    {
        string result = "none";
        var thread = new Thread(() =>
        {
            try { action(); }
            catch (Exception e) { result = e.GetType().Name; }
        });
        thread.Start();
        thread.Join();
        return result;
    }

    static bool GetGuiTextFieldInput() => s_GuiTextFieldInput != null && (bool)s_GuiTextFieldInput.GetValue(null);
    static int GetGuiImeMode() => s_GuiImeMode != null ? (int)s_GuiImeMode.GetValue(null) : -1;
    static string GetGuiCompStr() => s_GuiCompStr != null ? (string)s_GuiCompStr.GetValue(null) : "";
    static Vector2 GetGuiCompPos() => s_GuiCompPos != null ? (Vector2)s_GuiCompPos.GetValue(null) : Vector2.zero;

    static void RecordCommon(StreamWriter w, bool includeTisCheck)
    {
        SelectInputSource(AbcInputSource);
        Thread.Sleep(150);

        WriteRow(w, "defaults.input",
            "[" + (int)Input.imeCompositionMode + "," + Q(Input.compositionString) + "," + V(Input.compositionCursorPos) + "," + B(Input.imeIsSelected) + "]");
        WriteRow(w, "defaults.gui",
            "[" + GetGuiImeMode() + "," + Q(GetGuiCompStr()) + "," + V(GetGuiCompPos()) + "," + B(GetGuiTextFieldInput()) + "]");

        // Mode & cursor position round-trips and cross-property agreement.
        Input.imeCompositionMode = IMECompositionMode.On;
        Input.compositionCursorPos = new Vector2(21.5f, 35.25f);
        WriteRow(w, "roundtrip.on",
            "[" + (int)Input.imeCompositionMode + "," + GetGuiImeMode() + "," + V(Input.compositionCursorPos) + "," + V(GetGuiCompPos()) + "]");

        Input.imeCompositionMode = IMECompositionMode.Off;
        Input.compositionCursorPos = new Vector2(-10f, -20f);
        WriteRow(w, "roundtrip.off",
            "[" + (int)Input.imeCompositionMode + "," + GetGuiImeMode() + "," + V(Input.compositionCursorPos) + "," + V(GetGuiCompPos()) + "]");

        s_GuiImeMode?.SetValue(null, IMECompositionMode.Auto);
        s_GuiCompPos?.SetValue(null, Vector2.zero);
        WriteRow(w, "roundtrip.auto",
            "[" + (int)Input.imeCompositionMode + "," + GetGuiImeMode() + "," + V(Input.compositionCursorPos) + "," + V(GetGuiCompPos()) + "]");

        // Off-main-thread main-thread checks.
        WriteRow(w, "thread.mode.get", Q(WorkerException(() => { _ = Input.imeCompositionMode; })));
        WriteRow(w, "thread.mode.set", Q(WorkerException(() => { Input.imeCompositionMode = IMECompositionMode.Auto; })));
        WriteRow(w, "thread.composition.get", Q(WorkerException(() => { _ = Input.compositionString; })));
        WriteRow(w, "thread.selected.get", Q(WorkerException(() => { _ = Input.imeIsSelected; })));
        WriteRow(w, "thread.cursorPos.get", Q(WorkerException(() => { _ = Input.compositionCursorPos; })));
        WriteRow(w, "thread.cursorPos.set", Q(WorkerException(() => { Input.compositionCursorPos = Vector2.zero; })));

        if (includeTisCheck)
        {
            SelectInputSource(JpInputSource);
            Thread.Sleep(200);
            WriteRow(w, "tis.jp.selected", B(Input.imeIsSelected));
            SelectInputSource(AbcInputSource);
            Thread.Sleep(150);
            WriteRow(w, "tis.abc.selected", B(Input.imeIsSelected));
        }
    }

    public static void RunBatch(string outputDir)
    {
        s_Logs.Clear();
        Application.logMessageReceived += OnLog;
        try
        {
            using (var w = new StreamWriter(Path.Combine(outputDir, "values.jsonl"), false, new UTF8Encoding(false)))
            {
                RecordCommon(w, includeTisCheck: true);
                WriteRow(w, "logs.count", s_Logs.Count.ToString(CultureInfo.InvariantCulture));
                WriteRow(w, "complete", "true");
            }
        }
        finally
        {
            Application.logMessageReceived -= OnLog;
        }
    }

    [RuntimeInitializeOnLoadMethod]
    static void Install()
    {
        string outDir = Environment.GetEnvironmentVariable("MAC_IME_OUT");
        if (string.IsNullOrEmpty(outDir)) return;
        new GameObject("MacImeProbe").AddComponent<MacImeProbe>();
    }

    // --- Windowed Play mode state ---
    bool m_ShowImgui;
    string m_ImguiText = "hello";
    bool m_FocusImgui;
    bool m_SelectImgui;
    bool m_BlurImgui;
    bool m_SawTextFieldInputFocused;
    bool m_SawTextFieldInputBlurred;
    Vector2 m_LastImguiCursorPos;
    readonly List<string> m_ImguiKeyEvents = new List<string>();
    string m_LegacyInput = "";
    string m_InputSystemText = "";
    readonly List<string> m_InputSystemIme = new List<string>();

    void OnGUI()
    {
        var e = Event.current;
        if (e.type == EventType.KeyDown || e.type == EventType.KeyUp)
            m_ImguiKeyEvents.Add(e.type + ":" + e.keyCode + ":" + (int)e.character);
        if (!m_ShowImgui) return;
        GUI.SetNextControlName("MacImeTF");
        m_ImguiText = GUI.TextField(new Rect(40, 60, 240, 30), m_ImguiText);
        if (m_FocusImgui)
        {
            GUI.FocusControl("MacImeTF");
            m_FocusImgui = false;
        }
        if (m_SelectImgui && e.type == EventType.Repaint)
        {
            var te = (TextEditor)GUIUtility.GetStateObject(typeof(TextEditor), GUIUtility.keyboardControl);
            if (te != null)
            {
                te.cursorIndex = 1;
                te.selectIndex = 4;
            }
            m_SelectImgui = false;
        }
        if (m_BlurImgui)
        {
            GUIUtility.keyboardControl = 0;
            m_BlurImgui = false;
        }
        if (e.type == EventType.Repaint)
        {
            bool tfi = GetGuiTextFieldInput();
            if (GUIUtility.keyboardControl != 0) m_SawTextFieldInputFocused = tfi;
            else m_SawTextFieldInputBlurred = tfi;
            m_LastImguiCursorPos = Input.compositionCursorPos;
        }
    }

    void Update()
    {
        if (!string.IsNullOrEmpty(Input.inputString))
            m_LegacyInput += Input.inputString;
    }

    // --- AppKit NSTextInputClient bridge (main queue async dispatch between frames) ---
    [DllImport("/usr/lib/libobjc.A.dylib", EntryPoint = "objc_getClass")]
    static extern IntPtr objc_getClass(string name);
    [DllImport("/usr/lib/libobjc.A.dylib", EntryPoint = "sel_registerName")]
    static extern IntPtr sel_registerName(string name);
    [DllImport("/usr/lib/libobjc.A.dylib", EntryPoint = "objc_msgSend")]
    static extern IntPtr objc_msgSend_ptr(IntPtr receiver, IntPtr sel);
    [DllImport("/usr/lib/libobjc.A.dylib", EntryPoint = "objc_msgSend")]
    static extern ulong objc_msgSend_ulong(IntPtr receiver, IntPtr sel);
    [DllImport("/usr/lib/libobjc.A.dylib", EntryPoint = "objc_msgSend")]
    static extern IntPtr objc_msgSend_ptr_ulong(IntPtr receiver, IntPtr sel, ulong arg);
    [DllImport("/usr/lib/libobjc.A.dylib", EntryPoint = "objc_msgSend")]
    static extern bool objc_msgSend_retbool_ptr(IntPtr receiver, IntPtr sel, IntPtr arg);
    [DllImport("/usr/lib/libobjc.A.dylib", EntryPoint = "objc_msgSend")]
    static extern bool objc_msgSend_retbool(IntPtr receiver, IntPtr sel);
    [DllImport("/usr/lib/libobjc.A.dylib", EntryPoint = "objc_msgSend")]
    static extern void objc_msgSend_setMarked(IntPtr receiver, IntPtr sel, IntPtr str, NSRange selRange, NSRange replRange);
    [DllImport("/usr/lib/libobjc.A.dylib", EntryPoint = "objc_msgSend")]
    static extern void objc_msgSend_insertText(IntPtr receiver, IntPtr sel, IntPtr str, NSRange replRange);
    [DllImport("/usr/lib/libobjc.A.dylib", EntryPoint = "objc_msgSend")]
    static extern void objc_msgSend_void(IntPtr receiver, IntPtr sel);
    [DllImport("/usr/lib/libobjc.A.dylib", EntryPoint = "objc_msgSend")]
    static extern IntPtr objc_msgSend_nsstr_utf8(IntPtr cls, IntPtr sel, [MarshalAs(UnmanagedType.LPUTF8Str)] string s);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    delegate void DispatchFn(IntPtr ctx);
    [DllImport("/usr/lib/libSystem.B.dylib")]
    static extern void dispatch_async_f(IntPtr queue, IntPtr ctx, DispatchFn fn);
    [DllImport("/usr/lib/libSystem.B.dylib")]
    static extern IntPtr dlopen(string path, int mode);
    [DllImport("/usr/lib/libSystem.B.dylib")]
    static extern IntPtr dlsym(IntPtr handle, string name);

    [StructLayout(LayoutKind.Sequential)] struct NSRange { public ulong loc, len; }

    static IntPtr MainQueue() => dlsym(dlopen(null, 0), "_dispatch_main_q");
    static IntPtr NSStr(string s) => objc_msgSend_nsstr_utf8(objc_getClass("NSString"), sel_registerName("stringWithUTF8String:"), s);

    static IntPtr s_PendingView;
    static string s_PendingStr;
    static void DoMarked(IntPtr _) => objc_msgSend_setMarked(
        s_PendingView,
        sel_registerName("setMarkedText:selectedRange:replacementRange:"),
        NSStr(s_PendingStr),
        new NSRange { loc = (ulong)s_PendingStr.Length, len = 0 },
        new NSRange { loc = ulong.MaxValue, len = 0 });
    static void DoInsert(IntPtr _) => objc_msgSend_insertText(
        s_PendingView,
        sel_registerName("insertText:replacementRange:"),
        NSStr(s_PendingStr),
        new NSRange { loc = ulong.MaxValue, len = 0 });
    static void DoUnmark(IntPtr _) => objc_msgSend_void(s_PendingView, sel_registerName("unmarkText"));
    static readonly DispatchFn s_DoMarked = DoMarked;
    static readonly DispatchFn s_DoInsert = DoInsert;
    static readonly DispatchFn s_DoUnmark = DoUnmark;

    static void AsyncMarked(IntPtr view, string text) { s_PendingView = view; s_PendingStr = text; dispatch_async_f(MainQueue(), IntPtr.Zero, s_DoMarked); }
    static void AsyncInsert(IntPtr view, string text) { s_PendingView = view; s_PendingStr = text; dispatch_async_f(MainQueue(), IntPtr.Zero, s_DoInsert); }
    static void AsyncUnmark(IntPtr view) { s_PendingView = view; dispatch_async_f(MainQueue(), IntPtr.Zero, s_DoUnmark); }

    static IntPtr FindTextInputView()
    {
        IntPtr app = objc_msgSend_ptr(objc_getClass("NSApplication"), sel_registerName("sharedApplication"));
        IntPtr wins = objc_msgSend_ptr(app, sel_registerName("windows"));
        ulong count = objc_msgSend_ulong(wins, sel_registerName("count"));
        IntPtr selSetMarked = sel_registerName("setMarkedText:selectedRange:replacementRange:");
        for (ulong i = 0; i < count; i++)
        {
            IntPtr win = objc_msgSend_ptr_ulong(wins, sel_registerName("objectAtIndex:"), i);
            if (!objc_msgSend_retbool(win, sel_registerName("isVisible"))) continue;
            IntPtr fr = objc_msgSend_ptr(win, sel_registerName("firstResponder"));
            if (fr != IntPtr.Zero && objc_msgSend_retbool_ptr(fr, sel_registerName("respondsToSelector:"), selSetMarked))
                return fr;
            IntPtr cv = objc_msgSend_ptr(win, sel_registerName("contentView"));
            if (cv != IntPtr.Zero && objc_msgSend_retbool_ptr(cv, sel_registerName("respondsToSelector:"), selSetMarked))
                return cv;
        }
        return IntPtr.Zero;
    }

    static IEnumerator DispatchMarked(IntPtr view, string text)
    {
        yield return new WaitForEndOfFrame();
        AsyncMarked(view, text);
        yield return WaitFrames(4);
    }

    static IEnumerator DispatchInsert(IntPtr view, string text)
    {
        yield return new WaitForEndOfFrame();
        AsyncInsert(view, text);
        yield return WaitFrames(4);
    }

    static IEnumerator DispatchUnmark(IntPtr view)
    {
        yield return new WaitForEndOfFrame();
        AsyncUnmark(view);
        yield return WaitFrames(4);
    }

    static IEnumerator WaitFrames(int count)
    {
        for (int i = 0; i < count; i++) yield return null;
    }

    static IEnumerator SelectInputSourceAndWait(string sourceId, bool expectedSelected)
    {
        SelectInputSource(sourceId);
        float deadline = Time.realtimeSinceStartup + 2.0f;
        while (Time.realtimeSinceStartup < deadline)
        {
            yield return null;
            bool kbOk = Keyboard.current == null || Keyboard.current.imeSelected.isPressed == expectedSelected;
            if (Input.imeIsSelected == expectedSelected && kbOk) break;
        }
        yield return WaitFrames(4);
    }

    static string JsonArray(List<string> items)
    {
        var sb = new StringBuilder("[");
        for (int i = 0; i < items.Count; i++)
        {
            if (i > 0) sb.Append(',');
            sb.Append(Q(items[i]));
        }
        sb.Append(']');
        return sb.ToString();
    }

    void ClearAccumulators()
    {
        m_LegacyInput = "";
        m_InputSystemText = "";
        m_InputSystemIme.Clear();
        m_ImguiKeyEvents.Clear();
    }

    IEnumerator Start()
    {
        string outDir = Environment.GetEnvironmentVariable("MAC_IME_OUT");
        if (string.IsNullOrEmpty(outDir)) yield break;

        bool headlessMode = Environment.GetEnvironmentVariable("MAC_IME_HEADLESS") == "1";
        if (headlessMode)
        {
            RunBatch(outDir);
            EditorApplication.Exit(0);
            yield break;
        }

        s_Logs.Clear();
        Application.logMessageReceived += OnLog;
        if (Keyboard.current != null)
        {
            Keyboard.current.onTextInput += c => m_InputSystemText += c;
            Keyboard.current.onIMECompositionChange += s => m_InputSystemIme.Add(s.ToString());
        }

        int exitCode = 0;
        using (var w = new StreamWriter(Path.Combine(outDir, "values.jsonl"), false, new UTF8Encoding(false)))
        {
            yield return WaitFrames(8);
            IntPtr view = FindTextInputView();
            yield return WaitFrames(4);

            // 1. Common defaults, round-trips, and main-thread checks.
            RecordCommon(w, includeTisCheck: false);

            // 2. Configured macOS input source switching (ABC <-> Japanese Romaji IME) across Auto/On/Off.
            yield return SelectInputSourceAndWait(AbcInputSource, expectedSelected: false);
            foreach (var mode in new[] { IMECompositionMode.Auto, IMECompositionMode.On, IMECompositionMode.Off })
            {
                Input.imeCompositionMode = mode;
                yield return WaitFrames(2);
                bool kbSel = Keyboard.current != null && Keyboard.current.imeSelected.isPressed;
                WriteRow(w, "tis.abc." + mode, "[" + B(Input.imeIsSelected) + "," + B(kbSel) + "]");
            }

            yield return SelectInputSourceAndWait(JpInputSource, expectedSelected: true);
            foreach (var mode in new[] { IMECompositionMode.Auto, IMECompositionMode.On, IMECompositionMode.Off })
            {
                Input.imeCompositionMode = mode;
                yield return WaitFrames(2);
                bool kbSel = Keyboard.current != null && Keyboard.current.imeSelected.isPressed;
                WriteRow(w, "tis.jp." + mode, "[" + B(Input.imeIsSelected) + "," + B(kbSel) + "]");
            }

            Input.imeCompositionMode = IMECompositionMode.Auto;
            yield return SelectInputSourceAndWait(AbcInputSource, expectedSelected: false);
            WriteRow(w, "tis.abc.restored",
                "[" + B(Input.imeIsSelected) + "," + B(Keyboard.current != null && Keyboard.current.imeSelected.isPressed) + "]");

            // 3. Input System Keyboard IME commands (return codes, mode, and textFieldInput).
            Input.imeCompositionMode = IMECompositionMode.Auto;
            yield return WaitFrames(2);
            long rOn = -99, rOff = -99, rPos = -99;
            bool tfiAfterOn = false;
            if (Keyboard.current != null)
            {
                var cmdOn = EnableIMECompositionCommand.Create(true);
                rOn = Keyboard.current.ExecuteCommand(ref cmdOn);
                tfiAfterOn = GetGuiTextFieldInput();
            }
            yield return WaitFrames(2);
            WriteRow(w, "kb.setImeEnabled.true",
                "[" + rOn + "," + (int)Input.imeCompositionMode + "," + B(tfiAfterOn) + "]");
            if (Keyboard.current != null)
            {
                var cmdOff = EnableIMECompositionCommand.Create(false);
                rOff = Keyboard.current.ExecuteCommand(ref cmdOff);
            }
            yield return WaitFrames(2);
            WriteRow(w, "kb.setImeEnabled.false",
                "[" + rOff + "," + (int)Input.imeCompositionMode + "," + B(GetGuiTextFieldInput()) + "]");
            if (Keyboard.current != null)
            {
                var cmdPos = SetIMECursorPositionCommand.Create(new Vector2(77.5f, 88.25f));
                rPos = Keyboard.current.ExecuteCommand(ref cmdPos);
            }
            yield return WaitFrames(2);
            WriteRow(w, "kb.setImeCursorPos", "[" + rPos + "," + V(Input.compositionCursorPos) + "]");

            // 4. AppKit NSTextInputClient composition, update, commit, and cancel.
            if (view == IntPtr.Zero) view = FindTextInputView();
            WriteRow(w, "nstext.viewFound", B(view != IntPtr.Zero));
            if (view == IntPtr.Zero)
            {
                exitCode = 2;
            }
            else
            {
                Input.imeCompositionMode = IMECompositionMode.On;
                yield return WaitFrames(3);

                ClearAccumulators();
                yield return DispatchMarked(view, "か");
                WriteRow(w, "nstext.marked1",
                    "[" + Q(Input.compositionString) + "," + Q(m_LegacyInput) + "," + Q(m_InputSystemText)
                    + "," + JsonArray(m_InputSystemIme) + "," + JsonArray(m_ImguiKeyEvents) + "]");

                ClearAccumulators();
                yield return DispatchMarked(view, "かんじ");
                WriteRow(w, "nstext.marked2",
                    "[" + Q(Input.compositionString) + "," + Q(m_LegacyInput) + "," + Q(m_InputSystemText)
                    + "," + JsonArray(m_InputSystemIme) + "," + JsonArray(m_ImguiKeyEvents) + "]");

                ClearAccumulators();
                yield return DispatchInsert(view, "漢字");
                WriteRow(w, "nstext.commit",
                    "[" + Q(Input.compositionString) + "," + Q(m_LegacyInput) + "," + Q(m_InputSystemText)
                    + "," + JsonArray(m_InputSystemIme) + "," + JsonArray(m_ImguiKeyEvents) + "]");

                // Commit under an active IME input source (Japanese Romaji) populates Input.inputString.
                yield return SelectInputSourceAndWait(JpInputSource, expectedSelected: true);
                yield return DispatchMarked(view, "かんじ");
                ClearAccumulators();
                yield return DispatchInsert(view, "漢字");
                WriteRow(w, "nstext.commit.jp",
                    "[" + Q(Input.compositionString) + "," + Q(m_LegacyInput) + "," + Q(m_InputSystemText)
                    + "," + JsonArray(m_InputSystemIme) + "," + JsonArray(m_ImguiKeyEvents) + "]");
                yield return SelectInputSourceAndWait(AbcInputSource, expectedSelected: false);

                ClearAccumulators();
                yield return DispatchMarked(view, "てすと");
                WriteRow(w, "nstext.cancel.marked", Q(Input.compositionString));

                ClearAccumulators();
                yield return DispatchMarked(view, "");
                WriteRow(w, "nstext.cancel.clear",
                    "[" + Q(Input.compositionString) + "," + Q(m_LegacyInput) + "," + Q(m_InputSystemText) + "," + JsonArray(m_InputSystemIme) + "]");

                ClearAccumulators();
                yield return DispatchMarked(view, "に");
                yield return DispatchUnmark(view);
                WriteRow(w, "nstext.unmark",
                    "[" + Q(Input.compositionString) + "," + Q(m_LegacyInput) + "," + Q(m_InputSystemText) + "]");

                // 5. IMGUI TextField integration under Auto mode.
                Input.imeCompositionMode = IMECompositionMode.Auto;
                Input.compositionCursorPos = Vector2.zero;
                m_ImguiText = "hello";
                m_ShowImgui = true;
                m_FocusImgui = true;
                m_SelectImgui = true;
                yield return WaitFrames(6);
                bool imguiPosValid = m_LastImguiCursorPos.x >= 40f && m_LastImguiCursorPos.x <= 280f
                    && m_LastImguiCursorPos.y >= 60f && m_LastImguiCursorPos.y <= 120f;
                WriteRow(w, "imgui.focused",
                    "[" + (int)Input.imeCompositionMode + "," + B(m_SawTextFieldInputFocused) + "," + B(imguiPosValid) + "]");

                ClearAccumulators();
                yield return DispatchMarked(view, "か");
                WriteRow(w, "imgui.marked", "[" + Q(Input.compositionString) + "," + Q(m_ImguiText) + "]");

                ClearAccumulators();
                yield return DispatchInsert(view, "か");
                WriteRow(w, "imgui.commit", "[" + Q(Input.compositionString) + "," + Q(m_ImguiText) + "]");

                m_BlurImgui = true;
                yield return WaitFrames(4);
                WriteRow(w, "imgui.blurred", B(m_SawTextFieldInputBlurred));
                m_ShowImgui = false;
                yield return WaitFrames(3);

                // 6. UI Toolkit TextField integration.
                var ps = ScriptableObject.CreateInstance<PanelSettings>();
                ps.themeStyleSheet = ScriptableObject.CreateInstance<ThemeStyleSheet>();
                var docGo = new GameObject("Doc");
                docGo.SetActive(false);
                var doc = docGo.AddComponent<UIDocument>();
                doc.panelSettings = ps;
                docGo.SetActive(true);
                var root = doc.rootVisualElement;
                root.style.unityFontDefinition = FontDefinition.FromFont(Resources.GetBuiltinResource<Font>("LegacyRuntime.ttf"));
                root.style.fontSize = 14;
                var tf = new TextField("TF") { value = "hello" };
                tf.style.position = Position.Absolute;
                tf.style.left = 40;
                tf.style.top = 120;
                tf.style.width = 240;
                root.Add(tf);
                yield return WaitFrames(6);
                tf.Focus();
                yield return WaitFrames(4);
                for (int attempt = 0; attempt < 20; attempt++)
                {
                    tf.SelectRange(1, 4);
                    yield return WaitFrames(2);
                    if (tf.cursorIndex == 1 && tf.selectIndex == 4) break;
                }
                WriteRow(w, "uitk.focused",
                    "[" + (int)Input.imeCompositionMode + "," + tf.cursorIndex + "," + tf.selectIndex + "]");

                Input.compositionCursorPos = Vector2.zero;
                yield return DispatchMarked(view, "か");
                bool uitkPosValid = Input.compositionCursorPos.x >= 40f && Input.compositionCursorPos.x <= 280f
                    && Input.compositionCursorPos.y >= 120f && Input.compositionCursorPos.y <= 200f;
                WriteRow(w, "uitk.marked1",
                    "[" + Q(Input.compositionString) + "," + Q(tf.text) + "," + Q(tf.value)
                    + "," + tf.cursorIndex + "," + tf.selectIndex + "," + B(uitkPosValid) + "]");

                yield return DispatchMarked(view, "かな");
                WriteRow(w, "uitk.marked2",
                    "[" + Q(Input.compositionString) + "," + Q(tf.text) + "," + Q(tf.value)
                    + "," + tf.cursorIndex + "," + tf.selectIndex + "]");

                yield return DispatchInsert(view, "仮名");
                WriteRow(w, "uitk.commit",
                    "[" + Q(Input.compositionString) + "," + Q(tf.text) + "," + Q(tf.value)
                    + "," + tf.cursorIndex + "," + tf.selectIndex + "]");

                yield return DispatchMarked(view, "に");
                string duringCancel = tf.text;
                yield return DispatchMarked(view, "");
                WriteRow(w, "uitk.cancel",
                    "[" + Q(duringCancel) + "," + Q(Input.compositionString) + "," + Q(tf.text) + "," + Q(tf.value)
                    + "," + tf.cursorIndex + "," + tf.selectIndex + "]");

                tf.Blur();
                yield return WaitFrames(4);
                WriteRow(w, "uitk.blurred", "[" + (int)Input.imeCompositionMode + "]");
            }

            WriteRow(w, "logs.count", s_Logs.Count.ToString(CultureInfo.InvariantCulture));
            if (s_Logs.Count > 0)
                WriteRow(w, "logs.entries", JsonArray(s_Logs));
            WriteRow(w, "complete", "true");
        }

        Application.logMessageReceived -= OnLog;
        EditorApplication.Exit(exitCode);
    }
}

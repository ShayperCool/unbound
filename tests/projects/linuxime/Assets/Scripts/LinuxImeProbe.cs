using System;
using System.Collections;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using System.Threading;
using UnityEditor;
using UnityEngine;
using UnityEngine.InputSystem;
using UnityEngine.InputSystem.LowLevel;
using UnityEngine.UIElements;
using Debug = UnityEngine.Debug;

/// <summary>
/// Measures Linux X11 IME parity across legacy Input Manager, GUIUtility, IMGUI TextField/TextArea,
/// UI Toolkit TextField, and Input System Keyboard (windowed Play mode and batch/headless).
/// </summary>
public class LinuxImeProbe : MonoBehaviour
{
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

    static string WorkerException(Action action)
    {
        string result = "none";
        var thread = new Thread(() =>
        {
            try { action(); }
            catch (TargetInvocationException e) { result = (e.InnerException ?? e).GetType().Name; }
            catch (Exception e) { result = e.GetType().Name; }
        });
        thread.Start();
        thread.Join();
        return result;
    }

    static bool GetGuiTextFieldInput() => s_GuiTextFieldInput != null && (bool)s_GuiTextFieldInput.GetValue(null);
    static void SetGuiTextFieldInput(bool value) => s_GuiTextFieldInput?.SetValue(null, value);
    static int GetGuiImeMode() => s_GuiImeMode != null ? (int)s_GuiImeMode.GetValue(null) : -1;
    static string GetGuiCompStr() => s_GuiCompStr != null ? (string)s_GuiCompStr.GetValue(null) : "";
    static Vector2 GetGuiCompPos() => s_GuiCompPos != null ? (Vector2)s_GuiCompPos.GetValue(null) : Vector2.zero;

    static void RunCmd(string file, string args)
    {
        using (var p = Process.Start(new ProcessStartInfo(file, args) { UseShellExecute = false }))
        {
            if (p == null || !p.WaitForExit(10000) || p.ExitCode != 0)
                throw new Exception(file + " failed: " + args);
        }
    }

    static void Xdotool(string args) => RunCmd("xdotool", args);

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

    static void RecordCommon(StreamWriter w)
    {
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

        SetGuiTextFieldInput(true);
        bool tfiTrue = GetGuiTextFieldInput();
        SetGuiTextFieldInput(false);
        bool tfiFalse = GetGuiTextFieldInput();
        WriteRow(w, "roundtrip.textFieldInput", "[" + B(tfiTrue) + "," + B(tfiFalse) + "]");

        // Off-main-thread checks across Input and GUIUtility IME accessors.
        WriteRow(w, "thread.mode.get", Q(WorkerException(() => { _ = Input.imeCompositionMode; })));
        WriteRow(w, "thread.mode.set", Q(WorkerException(() => { Input.imeCompositionMode = IMECompositionMode.Auto; })));
        WriteRow(w, "thread.composition.get", Q(WorkerException(() => { _ = Input.compositionString; })));
        WriteRow(w, "thread.selected.get", Q(WorkerException(() => { _ = Input.imeIsSelected; })));
        WriteRow(w, "thread.cursorPos.get", Q(WorkerException(() => { _ = Input.compositionCursorPos; })));
        WriteRow(w, "thread.cursorPos.set", Q(WorkerException(() => { Input.compositionCursorPos = Vector2.zero; })));

        WriteRow(w, "thread.gui.mode.get", Q(WorkerException(() => { GetGuiImeMode(); })));
        WriteRow(w, "thread.gui.mode.set", Q(WorkerException(() => { s_GuiImeMode?.SetValue(null, IMECompositionMode.Auto); })));
        WriteRow(w, "thread.gui.composition.get", Q(WorkerException(() => { GetGuiCompStr(); })));
        WriteRow(w, "thread.gui.cursorPos.get", Q(WorkerException(() => { GetGuiCompPos(); })));
        WriteRow(w, "thread.gui.cursorPos.set", Q(WorkerException(() => { s_GuiCompPos?.SetValue(null, Vector2.zero); })));
        WriteRow(w, "thread.gui.textFieldInput.get", Q(WorkerException(() => { GetGuiTextFieldInput(); })));
        WriteRow(w, "thread.gui.textFieldInput.set", Q(WorkerException(() => { SetGuiTextFieldInput(false); })));
    }

    public static void RunBatch(string outputDir)
    {
        s_Logs.Clear();
        Application.logMessageReceived += OnLog;
        try
        {
            using (var w = new StreamWriter(Path.Combine(outputDir, "values.jsonl"), false, new UTF8Encoding(false)))
            {
                RecordCommon(w);
                WriteRow(w, "logs.count", s_Logs.Count.ToString(CultureInfo.InvariantCulture));
                if (s_Logs.Count > 0)
                    WriteRow(w, "logs.entries", JsonArray(s_Logs));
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
        string outDir = Environment.GetEnvironmentVariable("LINUX_IME_OUT");
        if (string.IsNullOrEmpty(outDir)) return;
        new GameObject("LinuxImeProbe").AddComponent<LinuxImeProbe>();
    }

    // --- Windowed Play mode state ---
    bool m_ShowImgui;
    bool m_ShowTextArea;
    bool m_ShowPassword;
    string m_ImguiText = "hello";
    string m_ImguiAreaText = "line1\nline2";
    string m_ImguiPassText = "secret";
    bool m_FocusImgui;
    bool m_SelectImgui;
    bool m_BlurImgui;
    bool m_FocusTextArea;
    bool m_FocusPassword;
    bool m_SawTextFieldInputFocused;
    bool m_SawTextFieldInputBlurred;
    bool m_SawTextFieldInputHidden;
    bool m_SawTextAreaInputFocused;
    bool m_SawPasswordInputFocused;
    Vector2 m_LastImguiCursorPos;
    Vector2 m_LastTextAreaCursorPos;
    readonly List<string> m_ImguiKeyEvents = new List<string>();
    string m_LegacyInput = "";
    string m_InputSystemText = "";
    readonly List<string> m_InputSystemIme = new List<string>();

    void OnGUI()
    {
        var e = Event.current;
        if (e.type == EventType.KeyDown || e.type == EventType.KeyUp)
            m_ImguiKeyEvents.Add(e.type + ":" + e.keyCode + ":" + (int)e.character);

        if (m_ShowImgui)
        {
            GUI.SetNextControlName("LinuxImeTF");
            m_ImguiText = GUI.TextField(new Rect(40, 60, 240, 30), m_ImguiText);
            if (m_FocusImgui)
            {
                GUI.FocusControl("LinuxImeTF");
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
        }

        if (m_ShowTextArea)
        {
            GUI.SetNextControlName("LinuxImeTA");
            m_ImguiAreaText = GUI.TextArea(new Rect(40, 110, 240, 60), m_ImguiAreaText);
            if (m_FocusTextArea)
            {
                GUI.FocusControl("LinuxImeTA");
                m_FocusTextArea = false;
            }
        }

        if (m_ShowPassword)
        {
            GUI.SetNextControlName("LinuxImePW");
            m_ImguiPassText = GUI.PasswordField(new Rect(40, 180, 240, 30), m_ImguiPassText, '*');
            if (m_FocusPassword)
            {
                GUI.FocusControl("LinuxImePW");
                m_FocusPassword = false;
            }
        }

        if (m_BlurImgui)
        {
            GUIUtility.keyboardControl = 0;
            m_BlurImgui = false;
        }

        if (e.type == EventType.Repaint)
        {
            bool tfi = GetGuiTextFieldInput();
            if (m_ShowImgui)
            {
                if (GUIUtility.keyboardControl != 0) m_SawTextFieldInputFocused = tfi;
                else m_SawTextFieldInputBlurred = tfi;
                m_LastImguiCursorPos = Input.compositionCursorPos;
            }
            else if (m_ShowTextArea)
            {
                if (GUIUtility.keyboardControl != 0) m_SawTextAreaInputFocused = tfi;
                m_LastTextAreaCursorPos = Input.compositionCursorPos;
            }
            else if (m_ShowPassword)
            {
                if (GUIUtility.keyboardControl != 0) m_SawPasswordInputFocused = tfi;
            }
            else
            {
                m_SawTextFieldInputHidden = tfi;
            }
        }
    }

    void Update()
    {
        if (!string.IsNullOrEmpty(Input.inputString))
            m_LegacyInput += Input.inputString;
    }

    static IEnumerator WaitFrames(int count)
    {
        for (int i = 0; i < count; i++) yield return null;
    }

    void ClearAccumulators()
    {
        m_LegacyInput = "";
        m_InputSystemText = "";
        m_InputSystemIme.Clear();
        m_ImguiKeyEvents.Clear();
    }

    IEnumerator FocusWindow()
    {
        if (Environment.GetEnvironmentVariable("LINUX_IME_ENGINE") == "1")
        {
            string pid = Process.GetCurrentProcess().Id.ToString(CultureInfo.InvariantCulture);
            var wins = XdotoolOutput($"search --onlyvisible --pid {pid}").Split(new[] { '\n', '\r', ' ' }, StringSplitOptions.RemoveEmptyEntries);
            string win = wins[wins.Length - 1];
            Xdotool($"windowfocus --sync {win}");
            yield return WaitFrames(4);
        }
        if (Mouse.current != null)
        {
            Mouse.current.WarpCursorPosition(new Vector2(320, 180));
            yield return WaitFrames(3);
            Xdotool("click 1");
            yield return WaitFrames(4);
        }
    }

    IEnumerator Start()
    {
        string outDir = Environment.GetEnvironmentVariable("LINUX_IME_OUT");
        if (string.IsNullOrEmpty(outDir)) yield break;

        bool headlessMode = Environment.GetEnvironmentVariable("LINUX_IME_HEADLESS") == "1";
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

        using (var w = new StreamWriter(Path.Combine(outDir, "values.jsonl"), false, new UTF8Encoding(false)))
        {
            yield return WaitFrames(6);
            yield return FocusWindow();

            // 1. Common defaults, round-trips, and main-thread checks.
            RecordCommon(w);

            // 2. IME mode sweep across Auto / On / Off.
            foreach (var mode in new[] { IMECompositionMode.Auto, IMECompositionMode.On, IMECompositionMode.Off })
            {
                Input.imeCompositionMode = mode;
                yield return WaitFrames(2);
                bool kbSel = Keyboard.current != null && Keyboard.current.imeSelected.isPressed;
                WriteRow(w, "mode." + mode, "[" + B(Input.imeIsSelected) + "," + B(kbSel) + "," + Q(Input.compositionString) + "]");
            }
            Input.imeCompositionMode = IMECompositionMode.Auto;
            yield return WaitFrames(2);

            // 3. Input System Keyboard IME commands (IMEM / IMEP).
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

            // 4. Live X11 keyboard and dead-key input under IMECompositionMode.On.
            Input.imeCompositionMode = IMECompositionMode.On;
            yield return WaitFrames(3);

            ClearAccumulators();
            Xdotool("key --delay 20 a");
            yield return WaitFrames(5);
            WriteRow(w, "x11.ascii",
                "[" + Q(Input.compositionString) + "," + B(Input.imeIsSelected)
                + "," + Q(m_LegacyInput) + "," + Q(m_InputSystemText) + "," + JsonArray(m_InputSystemIme) + "]");

            // Switch XKB to US International so keycode 48 (apostrophe) is native dead_acute.
            RunCmd("setxkbmap", "-layout us -variant intl");
            yield return WaitFrames(6);

            ClearAccumulators();
            Xdotool("key --delay 20 dead_acute");
            yield return WaitFrames(5);
            WriteRow(w, "x11.deadkey.pending",
                "[" + Q(Input.compositionString) + "," + B(Input.imeIsSelected)
                + "," + Q(m_LegacyInput) + "," + Q(m_InputSystemText) + "," + JsonArray(m_InputSystemIme) + "]");

            ClearAccumulators();
            Xdotool("key --delay 20 e");
            yield return WaitFrames(5);
            WriteRow(w, "x11.deadkey.commit",
                "[" + Q(Input.compositionString) + "," + B(Input.imeIsSelected)
                + "," + Q(m_LegacyInput) + "," + Q(m_InputSystemText) + "," + JsonArray(m_InputSystemIme) + "]");

            // 5. IMGUI TextField, TextArea, and PasswordField integration under Auto mode.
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
            Xdotool("key --delay 20 a");
            yield return WaitFrames(5);
            WriteRow(w, "imgui.ascii", "[" + Q(Input.compositionString) + "," + Q(m_ImguiText) + "]");

            ClearAccumulators();
            Xdotool("key --delay 20 dead_acute e");
            yield return WaitFrames(5);
            WriteRow(w, "imgui.deadkey", "[" + Q(Input.compositionString) + "," + Q(m_ImguiText) + "]");

            m_BlurImgui = true;
            yield return WaitFrames(4);
            WriteRow(w, "imgui.blurred", B(m_SawTextFieldInputBlurred));

            // Control: focus again, then hide TextField without changing keyboardControl.
            m_FocusImgui = true;
            yield return WaitFrames(4);
            bool tfiBeforeHide = m_SawTextFieldInputFocused;
            m_ShowImgui = false;
            yield return WaitFrames(4);
            WriteRow(w, "imgui.hiddenWithoutBlur", "[" + B(tfiBeforeHide) + "," + B(m_SawTextFieldInputHidden) + "]");
            GUIUtility.keyboardControl = 0;
            yield return WaitFrames(2);

            // Control: IMGUI TextArea under Auto mode.
            Input.compositionCursorPos = Vector2.zero;
            m_ShowTextArea = true;
            m_FocusTextArea = true;
            yield return WaitFrames(5);
            bool taPosValid = m_LastTextAreaCursorPos.x >= 40f && m_LastTextAreaCursorPos.x <= 280f
                && m_LastTextAreaCursorPos.y >= 110f && m_LastTextAreaCursorPos.y <= 190f;
            WriteRow(w, "imgui.textarea.focused",
                "[" + (int)Input.imeCompositionMode + "," + B(m_SawTextAreaInputFocused) + "," + B(taPosValid) + "]");
            m_BlurImgui = true;
            yield return WaitFrames(3);
            m_ShowTextArea = false;
            yield return WaitFrames(3);

            // Control: IMGUI PasswordField under Auto mode.
            m_ShowPassword = true;
            m_FocusPassword = true;
            yield return WaitFrames(5);
            WriteRow(w, "imgui.password.focused",
                "[" + (int)Input.imeCompositionMode + "," + B(m_SawPasswordInputFocused) + "]");
            m_BlurImgui = true;
            yield return WaitFrames(3);
            m_ShowPassword = false;
            yield return WaitFrames(3);

            // 6. UI Toolkit TextField integration (editable, read-only, and multiline controls).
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
            var ro = new TextField("RO") { value = "locked", isReadOnly = true };
            ro.style.position = Position.Absolute;
            ro.style.left = 40;
            ro.style.top = 170;
            ro.style.width = 240;
            root.Add(ro);
            var ml = new TextField("ML") { value = "multi", multiline = true };
            ml.style.position = Position.Absolute;
            ml.style.left = 40;
            ml.style.top = 220;
            ml.style.width = 240;
            root.Add(ml);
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

            ClearAccumulators();
            Xdotool("key --delay 20 a");
            yield return WaitFrames(5);
            WriteRow(w, "uitk.ascii",
                "[" + Q(Input.compositionString) + "," + Q(tf.text) + "," + Q(tf.value)
                + "," + tf.cursorIndex + "," + tf.selectIndex + "]");

            ClearAccumulators();
            Xdotool("key --delay 20 dead_acute e");
            yield return WaitFrames(5);
            WriteRow(w, "uitk.deadkey",
                "[" + Q(Input.compositionString) + "," + Q(tf.text) + "," + Q(tf.value)
                + "," + tf.cursorIndex + "," + tf.selectIndex + "]");

            tf.Blur();
            yield return WaitFrames(4);
            WriteRow(w, "uitk.blurred", "[" + (int)Input.imeCompositionMode + "]");

            // Control: read-only TextField leaves prior IMECompositionMode unchanged.
            Input.imeCompositionMode = IMECompositionMode.Off;
            yield return WaitFrames(2);
            ro.Focus();
            yield return WaitFrames(4);
            int modeRoFocused = (int)Input.imeCompositionMode;
            ro.Blur();
            yield return WaitFrames(4);
            int modeRoBlurred = (int)Input.imeCompositionMode;
            WriteRow(w, "uitk.readonly", "[" + modeRoFocused + "," + modeRoBlurred + "]");

            // Control: multiline TextField toggles IMECompositionMode On on focus and Auto on blur.
            ml.Focus();
            yield return WaitFrames(4);
            int modeMlFocused = (int)Input.imeCompositionMode;
            ml.Blur();
            yield return WaitFrames(4);
            int modeMlBlurred = (int)Input.imeCompositionMode;
            WriteRow(w, "uitk.multiline", "[" + modeMlFocused + "," + modeMlBlurred + "]");

            RunCmd("setxkbmap", "-layout us");
            Input.imeCompositionMode = IMECompositionMode.Auto;

            WriteRow(w, "logs.count", s_Logs.Count.ToString(CultureInfo.InvariantCulture));
            if (s_Logs.Count > 0)
                WriteRow(w, "logs.entries", JsonArray(s_Logs));
            WriteRow(w, "complete", "true");
        }

        Application.logMessageReceived -= OnLog;
        EditorApplication.Exit(0);
    }
}

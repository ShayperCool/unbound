using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using UnityEngine;

/// <summary>Measures Event.type, Event.GetTypeForControl, Event.isMouse/isKey/isScrollWheel,
/// and Event copy constructor across inside-OnGUI root, inside-OnGUI containing group,
/// inside-OnGUI clipped-out group (with keyboardControl 0 and 5), and between-OnGUI Update,
/// with GUI.enabled true/false and hotControl 0/5/7.</summary>
public class EventTypeFilterProbe : MonoBehaviour
{
    readonly List<string> m_Lines = new List<string>();
    bool m_RecordedOnGui;
    int m_Frame;

    static readonly EventType[] s_Types =
    {
        EventType.MouseDown,
        EventType.MouseUp,
        EventType.MouseMove,
        EventType.MouseDrag,
        EventType.KeyDown,
        EventType.KeyUp,
        EventType.ScrollWheel,
        EventType.Repaint,
        EventType.Layout,
        EventType.DragUpdated,
        EventType.DragPerform,
        EventType.DragExited,
        EventType.Ignore,
        EventType.Used,
        EventType.ValidateCommand,
        EventType.ExecuteCommand,
        EventType.ContextClick,
        EventType.MouseEnterWindow,
        EventType.MouseLeaveWindow,
        EventType.TouchDown,
        EventType.TouchUp,
        EventType.TouchMove,
        EventType.TouchEnter,
        EventType.TouchLeave,
        EventType.TouchStationary,
    };

    void Add(string key, string value) =>
        m_Lines.Add("{\"k\": \"" + key + "\", \"v\": \"" + value.Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"}");

    void RecordMatrix(string prefix, int keyboardControl = 0)
    {
        bool prevEnabled = GUI.enabled;
        int prevHot = GUIUtility.hotControl;
        int prevKb = GUIUtility.keyboardControl;
        try
        {
            GUIUtility.keyboardControl = keyboardControl;
            foreach (bool guiEnabled in new[] { true, false })
            {
                GUI.enabled = guiEnabled;
                string tag = prefix + (guiEnabled ? ".en" : ".dis");
                foreach (var t in s_Types)
                {
                    var e = new Event { type = t };
                    GUIUtility.hotControl = 0;
                    var t0 = e.type;
                    var raw = e.rawType;
                    var isM = e.isMouse;
                    var isK = e.isKey;
                    var isW = e.isScrollWheel;
                    var copy = new Event(e);
                    var c0 = e.GetTypeForControl(5);
                    GUIUtility.hotControl = 5;
                    var cMatch = e.GetTypeForControl(5);
                    GUIUtility.hotControl = 7;
                    var cOther = e.GetTypeForControl(5);
                    var tHot = e.type;
                    GUIUtility.hotControl = 0;

                    Add(tag + "." + t, string.Format(
                        CultureInfo.InvariantCulture,
                        "t={0}|raw={1}|m={2}|k={3}|w={4}|cp={5}/{6}|c0={7}|c5={8}|c7={9}|tHot={10}",
                        (int)t0, (int)raw, isM ? 1 : 0, isK ? 1 : 0, isW ? 1 : 0,
                        (int)copy.type, (int)copy.rawType,
                        (int)c0, (int)cMatch, (int)cOther, (int)tHot));
                }
                if (keyboardControl == 0)
                {
                    var md = new Event { type = EventType.MouseDown };
                    var ig = new Event { type = EventType.Ignore };
                    Add(tag + ".str.MouseDown", md.ToString());
                    Add(tag + ".str.KeyDown", new Event { type = EventType.KeyDown }.ToString());
                    Add(tag + ".str.ExecuteCommand", new Event { type = EventType.ExecuteCommand, commandName = "Cmd" }.ToString());
                    Add(tag + ".str.Repaint", new Event { type = EventType.Repaint }.ToString());
                    Add(tag + ".eq.downVsIgnore", md.Equals(ig) ? "1" : "0");
                    Add(tag + ".eq.downVsDown", md.Equals(new Event { type = EventType.MouseDown }) ? "1" : "0");
                }
            }
        }
        finally
        {
            GUIUtility.keyboardControl = prevKb;
            GUIUtility.hotControl = prevHot;
            GUI.enabled = prevEnabled;
        }
    }

    void OnGUI()
    {
        if (m_RecordedOnGui) return;
        m_RecordedOnGui = true;
        RecordMatrix("inside.root");

        // Nested group covering the full root clip so the mouse stays inside the group clip.
        GUI.BeginGroup(new Rect(-10000f, -10000f, 40000f, 40000f));
        try
        {
            RecordMatrix("inside.inGroup");
        }
        finally
        {
            GUI.EndGroup();
        }

        // Push a group far away from any cursor position so the mouse is outside the group clip.
        GUI.BeginGroup(new Rect(5000f, 5000f, 10f, 10f));
        try
        {
            RecordMatrix("inside.clippedOut", keyboardControl: 0);
            RecordMatrix("inside.clippedOut.kb5", keyboardControl: 5);
        }
        finally
        {
            GUI.EndGroup();
        }
    }

    void Update()
    {
        if (++m_Frame != 5) return;
        Add("recordedOnGui", m_RecordedOnGui ? "1" : "0");
        RecordMatrix("between");
        m_Lines.Add("{\"k\": \"complete\", \"v\": true}");
        string dir = Environment.GetEnvironmentVariable("EVENT_TYPE_FILTER_OUT");
        if (!string.IsNullOrEmpty(dir))
        {
            Directory.CreateDirectory(dir);
            File.WriteAllLines(Path.Combine(dir, "values.jsonl"), m_Lines);
        }
#if UNITY_EDITOR
        UnityEditor.EditorApplication.ExitPlaymode();
        UnityEditor.EditorApplication.delayCall += () => UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }
}

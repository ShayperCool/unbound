using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEditorInternal;
using UnityEngine;
using UnityEngine.UIElements;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection("EditorState")]
    public sealed class EditorHeaderDropdownsTests
    {
        sealed class TestTarget : ScriptableObject
        {
            public int count = 5;
        }

        sealed class TrackingEditor : Editor
        {
            public int InspectorCalls;
            public int HeaderCalls;
            public int ControlsCalls;
            public int IconCalls;
            public int TitleCalls;
            public int HelpCalls;
            public Rect LastIconRect;
            public Rect LastTitleRect;
            public string LastTitleText;
            public bool AllowMultiOpen = true;

            public void SetDirtyFlag(bool dirty) => hasUnsavedChanges = dirty;

            public void CallBaseOnHeaderGui() => base.OnHeaderGUI();

            public override void OnInspectorGUI() => InspectorCalls++;

            protected override void OnHeaderGUI()
            {
                HeaderCalls++;
                base.OnHeaderGUI();
            }

            internal override void OnHeaderControlsGUI()
            {
                ControlsCalls++;
                base.OnHeaderControlsGUI();
            }

            internal override void OnHeaderIconGUI(Rect iconRect)
            {
                IconCalls++;
                LastIconRect = iconRect;
                base.OnHeaderIconGUI(iconRect);
            }

            internal override void OnHeaderTitleGUI(Rect titleRect, string header)
            {
                TitleCalls++;
                LastTitleRect = titleRect;
                LastTitleText = header;
                base.OnHeaderTitleGUI(titleRect, header);
            }

            internal override Rect DrawHeaderHelpAndSettingsGUI(Rect r)
            {
                HelpCalls++;
                return base.DrawHeaderHelpAndSettingsGUI(r);
            }

            internal override bool CanOpenMultipleObjects() => AllowMultiOpen;
        }

        sealed class RefuseMakeEditableProcessor : AssetModificationProcessor
        {
            public static readonly List<string> Prompts = new List<string>();
            public static readonly List<string> Paths = new List<string>();

            static bool MakeEditable(string[] paths, string prompt, List<string> outNotEditablePaths)
            {
                Prompts.Add(prompt ?? "");
                if (paths != null) Paths.AddRange(paths);
                return false;
            }
        }

        sealed class TestDropWindow : EditorWindow { }

        sealed class TestPopupContent : PopupWindowContent
        {
            public readonly List<string> Calls = new List<string>();
            public Rect LastGuiRect;
            public Vector2 Size = new Vector2(140f, 80f);

            public override void OnOpen() => Calls.Add("open");
            public override void OnClose() => Calls.Add("close");
            public override VisualElement CreateGUI() { Calls.Add("create"); return null; }
            public override Vector2 GetWindowSize() { Calls.Add("size"); return Size; }
            public override void OnGUI(Rect rect) { Calls.Add("gui"); LastGuiRect = rect; }
        }

        sealed class LogCapture : ILogHandler
        {
            public readonly List<string> Messages = new List<string>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Messages.Add(args == null || args.Length == 0 ? format : string.Format(format, args));
            public void LogException(Exception exception, Object context) =>
                Messages.Add(exception.ToString());
        }

        static void RunGuiPass(EventType type, Vector2 mousePos, Action draw, int button = 0)
        {
            var prevEv = Event.current;
            try
            {
                Event.current = new Event { type = EventType.Layout, mousePosition = mousePos, button = button };
                GUIUtility.BeginGUI(1, 4242, 1);
                draw();
                GUIUtility.EndGUI(1);

                Event.current = new Event { type = type, mousePosition = mousePos, button = button };
                GUIUtility.BeginGUI(1, 4242, 1);
                draw();
                GUIUtility.EndGUI(1);
            }
            finally
            {
                GUI.ResetScrollViews();
                Event.current = prevEv;
            }
        }

        [Fact]
        public void EditorHeaderAndInspectorHelpersMatch6000_0()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            using var assetList = AssetDatabase.ListForTests("[]");
            var logs = new LogCapture();
            var prevLog = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = logs;

            var darkPopupField = typeof(EditorStyles).GetField("s_DarkPopup", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
            var lightPopupField = typeof(EditorStyles).GetField("s_LightPopup", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
            var prevDarkPopup = darkPopupField?.GetValue(null);
            var prevLightPopup = lightPopupField?.GetValue(null);
            bool prevWideMode = EditorGUIUtility.wideMode;
            bool prevHierMode = EditorGUIUtility.hierarchyMode;
            float prevLabelW = EditorGUIUtility.labelWidth;
            float prevFieldW = EditorGUIUtility.fieldWidth;
            var stubStyle = new GUIStyle();
            darkPopupField?.SetValue(null, stubStyle);
            lightPopupField?.SetValue(null, stubStyle);
            EditorStyles.SetHelpBoxForTests(stubStyle);
            var editorSkin = EditorGuiSkins.Current;
            var prevEditorCustomStyles = editorSkin.customStyles;
            editorSkin.customStyles = new[]
            {
                new GUIStyle { name = "IN BigTitle Post", padding = new RectOffset(0, 4, 5, 8) },
            };

            var targetA = ScriptableObject.CreateInstance<TestTarget>();
            targetA.name = "TargetA";
            var targetB = ScriptableObject.CreateInstance<TestTarget>();
            targetB.name = "TargetB";
            var editor = (TrackingEditor)Editor.CreateEditor(targetA, typeof(TrackingEditor));
            using var so = new SerializedObject(targetA);
            Editor foldEditor = null;

            try
            {
                Assert.Throws<NullReferenceException>(() => Editor.DoDrawDefaultInspector(so));
                Assert.Throws<NullReferenceException>(() => Editor.DoDrawDefaultInspector(null));
                Assert.Throws<NullReferenceException>(() => editor.DoDrawDefaultInspector());
                Assert.Throws<NullReferenceException>(() => editor.DrawHeader());
                Assert.Throws<NullReferenceException>(() => Editor.DrawHeaderGUI(editor, "Out"));
                Assert.Throws<NullReferenceException>(() => Editor.DrawNotification(null, "Out", "Btn", null));
                editor.DrawPostIconContent(new Rect(0, 0, 32, 32)); // no callback -> ok outside OnGUI
                Editor.DrawFoldoutInspector(null, ref foldEditor);
                Assert.Null(foldEditor);

                int finCalls = 0;
                bool finHier = false;
                float finLabelW = -1f;
                float finFieldW = -1f;
                bool finWide = false;
                GUIStyle finPostStyle = null;
                Action<Editor> finCb = e =>
                {
                    finCalls++;
                    finHier = EditorGUIUtility.hierarchyMode;
                    finLabelW = EditorGUIUtility.labelWidth;
                    finFieldW = EditorGUIUtility.fieldWidth;
                    finWide = EditorGUIUtility.wideMode;
                    finPostStyle = GUILayoutUtility.topLevel.style;
                };
                Editor.finishedDefaultHeaderGUI += finCb;

                int postIconCalls = 0;
                Rect postIconRect = default;
                Editor.OnEditorGUIDelegate postCb = (e, r) => { postIconCalls++; postIconRect = r; };
                Editor.OnPostIconGUI += postCb;

                try
                {
                    RunGuiPass(EventType.Repaint, Vector2.zero, () =>
                    {
                        Assert.False(Editor.DoDrawDefaultInspector(so));
                        Assert.False(editor.DoDrawDefaultInspector());

                        editor.SetDirtyFlag(true);
                        Rect hdr = Editor.DrawHeaderGUI(editor, "MyAsset", 10f);
                        Assert.True(hdr.width > 0f && hdr.height > 0f);
                        Assert.Equal("MyAsset *", editor.LastTitleText);
                        Assert.Equal(hdr.x + 16f, editor.LastIconRect.x);
                        Assert.Equal(hdr.y + 6f, editor.LastIconRect.y);
                        Assert.Equal(32f, editor.LastIconRect.width);
                        Assert.Equal(32f, editor.LastIconRect.height);

                        // Null editor path
                        Rect hdrNull = Editor.DrawHeaderGUI(null, "Fallback");
                        Assert.True(hdrNull.width > 0f);

                        // PostIconContent fires only on Repaint (not Layout)
                        int beforePost = postIconCalls;
                        editor.DrawPostIconContent(new Rect(10, 20, 32, 32));
                        if (Event.current.type == EventType.Layout)
                            Assert.Equal(beforePost, postIconCalls);
                        else
                        {
                            Assert.Equal(beforePost + 1, postIconCalls);
                            Assert.Equal(new Rect(30f, 37f, 16f, 16f), postIconRect);
                        }

                        // DrawHeader with hierarchyMode false then true
                        bool prevHier = EditorGUIUtility.hierarchyMode;
                        EditorGUIUtility.hierarchyMode = false;
                        EditorGUIUtility.labelWidth = 99f;
                        EditorGUIUtility.fieldWidth = 55f;
                        editor.DrawHeader();
                        Assert.False(EditorGUIUtility.hierarchyMode);

                        EditorGUIUtility.hierarchyMode = true;
                        EditorGUILayout.BeginVertical(EditorStyles.inspectorDefaultMargins);
                        editor.DrawHeader();
                        EditorGUILayout.EndVertical();
                        Assert.True(EditorGUIUtility.hierarchyMode);
                        EditorGUIUtility.hierarchyMode = prevHier;

                        // ShowOpenButton preserves GUI.enabled
                        bool prevEn = GUI.enabled;
                        GUI.enabled = true;
                        editor.AllowMultiOpen = false;
                        editor.ShowOpenButton(new Object[] { targetA, targetB }, true);
                        Assert.True(GUI.enabled);
                        GUI.enabled = prevEn;

                        // CheckForMainObjectNameMismatch no-op on memory objects
                        Editor.CheckForMainObjectNameMismatch(null);
                        Editor.CheckForMainObjectNameMismatch(editor);

                        // DrawNotification with and without button
                        Editor.DrawNotification(null, "Info", "Ignored", null);
                        Editor.DrawNotification(null, "Warn", "Fix", () => { });

                        // DrawFoldoutInspector lifecycle
                        InternalEditorUtility.SetIsInspectorExpanded(targetA, true);
                        Editor.DrawFoldoutInspector(targetA, ref foldEditor);
                        Assert.NotNull(foldEditor);
                        Assert.Equal(targetA, foldEditor.target);
                        var first = foldEditor;

                        InternalEditorUtility.SetIsInspectorExpanded(targetA, false);
                        Editor.DrawFoldoutInspector(targetA, ref foldEditor);
                        Assert.Same(first, foldEditor);

                        Editor.DrawFoldoutInspector(targetB, ref foldEditor);
                        Assert.NotNull(foldEditor);
                        Assert.Equal(targetB, foldEditor.target);
                        Assert.True(first == null);

                        Editor.DrawFoldoutInspector(null, ref foldEditor);
                        Assert.Null(foldEditor);
                    });
                }
                finally
                {
                    Editor.finishedDefaultHeaderGUI -= finCb;
                    Editor.OnPostIconGUI -= postCb;
                }

                Assert.True(finCalls >= 2);
                Assert.True(finHier);
                Assert.NotEqual(99f, finLabelW);
                Assert.NotEqual(55f, finFieldW);
                Assert.NotNull(finPostStyle);
                Assert.Equal("IN BigTitle Post", finPostStyle.name);
                Assert.Equal(5, finPostStyle.padding.top);
                Assert.Equal(8, finPostStyle.padding.bottom);
                Assert.True(editor.HeaderCalls >= 2);
                Assert.True(editor.ControlsCalls >= 2);
                Assert.True(editor.IconCalls >= 2);
                Assert.True(editor.TitleCalls >= 2);
                Assert.True(editor.HelpCalls >= 2);
                Assert.DoesNotContain(logs.Messages, m => m.Contains("NotImplemented"));
            }
            finally
            {
                EditorGUIUtility.wideMode = prevWideMode;
                EditorGUIUtility.hierarchyMode = prevHierMode;
                EditorGUIUtility.labelWidth = prevLabelW;
                EditorGUIUtility.fieldWidth = prevFieldW;
                editorSkin.customStyles = prevEditorCustomStyles;
                EditorStyles.SetHelpBoxForTests(null);
                darkPopupField?.SetValue(null, prevDarkPopup);
                lightPopupField?.SetValue(null, prevLightPopup);
                if (foldEditor != null) Object.DestroyImmediate(foldEditor);
                if (editor != null) Object.DestroyImmediate(editor);
                Object.DestroyImmediate(targetA);
                Object.DestroyImmediate(targetB);
                Debug.unityLogger.logHandler = prevLog;
            }
        }

        [Fact]
        public void EditorWindowAndPopupWindowDropDownOverloadsMatch6000_0()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var logs = new LogCapture();
            var prevLog = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = logs;

            var baseWin = ScriptableObject.CreateInstance<TestDropWindow>();
            var dropWin = ScriptableObject.CreateInstance<TestDropWindow>();
            var aboveWin = ScriptableObject.CreateInstance<TestDropWindow>();
            var popWin = ScriptableObject.CreateInstance<UnityEditor.PopupWindow>();
            try
            {
                // Unshown FitToScreen
                var fitUnshown = dropWin.ShowAsDropDownFitToScreen(new Rect(100, 120, 80, 20), new Vector2(150, 90), null);
                Assert.Equal(new Rect(100, 140, 150, 90), fitUnshown);

                // Focus baseline window, then ShowAsDropDown with giveFocus = false
                baseWin.Show();
                baseWin.Focus();
                Assert.Same(baseWin, EditorWindow.focusedWindow);

                dropWin.ShowAsDropDown(new Rect(100, 100, 80, 20), new Vector2(130, 70), new[] { PopupLocation.Below }, ShowMode.PopupMenu, false);
                Assert.Equal(new Vector2(130, 70), dropWin.position.size);
                Assert.Equal(dropWin.position.size, dropWin.minSize);
                Assert.Equal(dropWin.position.size, dropWin.maxSize);
                Assert.Same(baseWin, EditorWindow.focusedWindow);
                Assert.DoesNotContain(logs.Messages, m => m.Contains("NotImplemented") || m.Contains("ShowAsDropDownFitToScreen"));

                // Non-Below PopupLocation on shown window logs loud Ignored notice
                Stubs.Forget("UnityEditor.EditorWindow.ShowAsDropDownFitToScreen");
                aboveWin.ShowAsDropDown(new Rect(100, 100, 80, 20), new Vector2(120, 60), new[] { PopupLocation.Above });
                Assert.Contains(logs.Messages, m => m.Contains("ShowAsDropDownFitToScreen"));

                // Non-PopupMenu ShowModes (Tooltip, NoShadow) with giveFocus=false route via ShowWithMode (matching ContainerWindow.IsPopup)
                var tipWin = ScriptableObject.CreateInstance<TestDropWindow>();
                var nsWin = ScriptableObject.CreateInstance<TestDropWindow>();
                try
                {
                    baseWin.Focus();
                    Stubs.Forget("UnityEditor.EditorWindow.ShowWithMode (unmeasured ShowMode)");
                    logs.Messages.Clear();
                    tipWin.ShowAsDropDown(new Rect(100, 100, 80, 20), new Vector2(130, 70), new[] { PopupLocation.Below }, ShowMode.Tooltip, false);
                    Assert.Same(tipWin, EditorWindow.focusedWindow);
                    Assert.Contains(logs.Messages, m => m.Contains("ShowWithMode (unmeasured ShowMode)"));

                    baseWin.Focus();
                    Stubs.Forget("UnityEditor.EditorWindow.ShowWithMode (unmeasured ShowMode)");
                    logs.Messages.Clear();
                    nsWin.ShowAsDropDown(new Rect(100, 100, 80, 20), new Vector2(130, 70), new[] { PopupLocation.Below }, ShowMode.NoShadow, false);
                    Assert.Same(nsWin, EditorWindow.focusedWindow);
                    Assert.Contains(logs.Messages, m => m.Contains("ShowWithMode (unmeasured ShowMode)"));
                }
                finally
                {
                    if (tipWin != null) tipWin.Close();
                    if (nsWin != null) nsWin.Close();
                }

                // PopupWindow.Init with giveFocus = false and OnGUI (also checks FitWindowToContent passes m_LocationPriorityOrder)
                var content = new TestPopupContent { Size = new Vector2(144, 72) };
                popWin.Init(new Rect(50, 50, 40, 20), content, new[] { PopupLocation.Above }, ShowMode.PopupMenu, false);
                Assert.Equal(HideFlags.DontSave, popWin.hideFlags);
                Assert.True(popWin.wantsMouseMove);
                Assert.Equal(new Vector2(144, 72), popWin.position.size);
                Assert.Equal(new[] { "open", "create", "size" }, content.Calls);

                Stubs.Forget("UnityEditor.EditorWindow.ShowAsDropDownFitToScreen");
                logs.Messages.Clear();
                content.Size = new Vector2(160, 88);
                RunGuiPass(EventType.Repaint, Vector2.zero, () => popWin.OnGUI());
                Assert.Contains("gui", content.Calls);
                Assert.Equal(new Rect(0, 0, 160, 88), content.LastGuiRect);
                Assert.Contains(logs.Messages, m => m.Contains("ShowAsDropDownFitToScreen"));

                // Toggle-close when Show is called with same content type while popWin is open
                var dup = new TestPopupContent();
                UnityEditor.PopupWindow.Show(new Rect(200, 120, 30, 18), dup, new[] { PopupLocation.Below });
                Assert.Null(dup.editorWindow);
                Assert.True(popWin == null);
                Assert.Contains("close", content.Calls);

                // Public 2-arg PopupWindow.Show delegates to Init
                var c2 = new TestPopupContent { Size = new Vector2(120, 60) };
                UnityEditor.PopupWindow.Show(new Rect(210, 120, 30, 18), c2);
                Assert.NotNull(c2.editorWindow);
                Assert.Equal(HideFlags.DontSave, c2.editorWindow.hideFlags);
                Assert.True(c2.editorWindow.wantsMouseMove);
                Assert.Equal(new Vector2(120, 60), c2.editorWindow.position.size);
                c2.editorWindow.Close();

                // PopupWindow.Show 3-arg and 4-arg overloads (distinct activator rects to avoid same-activator debounce)
                var c3 = new TestPopupContent { Size = new Vector2(132, 66) };
                UnityEditor.PopupWindow.Show(new Rect(220, 120, 30, 18), c3, new[] { PopupLocation.Below });
                Assert.NotNull(c3.editorWindow);
                Assert.Equal(new Vector2(132, 66), c3.editorWindow.position.size);
                c3.editorWindow.Close();
                Assert.Contains("close", c3.Calls);

                var c4 = new TestPopupContent { Size = new Vector2(128, 64) };
                UnityEditor.PopupWindow.Show(new Rect(260, 120, 30, 18), c4, new[] { PopupLocation.Below }, ShowMode.PopupMenu);
                Assert.NotNull(c4.editorWindow);
                Assert.Equal(new Vector2(128, 64), c4.editorWindow.position.size);
                c4.editorWindow.Close();

                // Zero-sized PopupWindowContent keeps Unity's k_DefaultWindowSize (10, 10)
                var zeroContent = new TestPopupContent { Size = Vector2.zero };
                var zeroWin = ScriptableObject.CreateInstance<UnityEditor.PopupWindow>();
                try
                {
                    zeroWin.Init(new Rect(280, 120, 30, 18), zeroContent, new[] { PopupLocation.Below }, ShowMode.PopupMenu, false);
                    Assert.Equal(new Vector2(10f, 10f), zeroWin.position.size);
                }
                finally
                {
                    if (zeroWin != null) zeroWin.Close();
                }

                Assert.DoesNotContain(logs.Messages, m => m.Contains("NotImplemented"));
            }
            finally
            {
                if (popWin != null) popWin.Close();
                if (aboveWin != null) aboveWin.Close();
                if (dropWin != null) dropWin.Close();
                if (baseWin != null) baseWin.Close();
                Debug.unityLogger.logHandler = prevLog;
            }
        }

        [Fact]
        public void GenericMenuInternalsAndEditorGuiDropdownsAndScrollViewStatesMatch6000_0()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var logs = new LogCapture();
            var prevLog = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = logs;

            var camGo = new GameObject("HelpCam");
            var cam = camGo.AddComponent<Camera>();
            try
            {
                // GenericMenu internals
                var menu = new GenericMenu();
                menu.AddItem(new GUIContent("One"), true, () => { });
                menu.AddItem(new GUIContent("Two"), false, _ => { }, 99);
                menu.AddDisabledItem(new GUIContent("Dis"), true);
                menu.AddSeparator("Path/");
                Assert.Equal(4, menu.menuItems.Count);
                Assert.Equal("One", menu.menuItems[0].ToString());
                Assert.Equal(99, menu.menuItems[1].userData);
                Assert.True(menu.menuItems[2].on);
                Assert.Null(menu.menuItems[2].func);
                Assert.Equal("Path/[separator]", menu.menuItems[3].ToString());

                var nullItem = new GenericMenu.MenuItem(null, false, false, (GenericMenu.MenuFunction)null);
                var nullSep = new GenericMenu.MenuItem(null, true, false, null, "x");
                Assert.Null(nullItem.ToString());
                Assert.Equal("[separator]", nullSep.ToString());

                // DropDown/DropDownScreenSpace/Popup clear Tools.s_ButtonDown (-1) and GUIUtility.hotControl (0) without warning logs (matching editorui logs:[]),
                // while ObjectContextDropDown preserves them and logs Stubs.Ignored (measured in editorheaderdropdowns).
                void AssertClearsMouseStateSilently(Action call)
                {
                    int prevHot = GUIUtility.hotControl;
                    int prevBtn = Tools.s_ButtonDown;
                    try
                    {
                        logs.Messages.Clear();
                        GUIUtility.hotControl = 99;
                        Tools.s_ButtonDown = 4;
                        call();
                        Assert.Equal(0, GUIUtility.hotControl);
                        Assert.Equal(-1, Tools.s_ButtonDown);
                        Assert.Empty(logs.Messages);
                    }
                    finally
                    {
                        GUIUtility.hotControl = prevHot;
                        Tools.s_ButtonDown = prevBtn;
                    }
                }

                AssertClearsMouseStateSilently(() => menu.DropDown(new Rect(0, 0, 20, 20)));
                AssertClearsMouseStateSilently(() => menu.DropDown(new Rect(0, 0, 20, 20), true));
                AssertClearsMouseStateSilently(() => menu.DropDownScreenSpace(new Rect(0, 0, 20, 20), true));
                AssertClearsMouseStateSilently(() => menu.Popup(new Rect(0, 0, 20, 20), 0));

                int prevHotCtx = GUIUtility.hotControl;
                int prevBtnCtx = Tools.s_ButtonDown;
                try
                {
                    Stubs.Forget("UnityEditor.GenericMenu.ObjectContextDropDown");
                    logs.Messages.Clear();
                    GUIUtility.hotControl = 99;
                    Tools.s_ButtonDown = 4;
                    menu.ObjectContextDropDown(new Rect(0, 0, 20, 20), new Object[] { cam }, 0);
                    Assert.Equal(99, GUIUtility.hotControl);
                    Assert.Equal(4, Tools.s_ButtonDown);
                    Assert.Contains(logs.Messages, m => m.Contains("UnityEditor.GenericMenu.ObjectContextDropDown"));
                }
                finally
                {
                    GUIUtility.hotControl = prevHotCtx;
                    Tools.s_ButtonDown = prevBtnCtx;
                }

                // Null content item throws NullReferenceException on DropDownScreenSpace BEFORE resetting mouse state
                var badMenu = new GenericMenu();
                badMenu.AddItem(null, false, () => { });
                int prevHotBad = GUIUtility.hotControl;
                int prevBtnBad = Tools.s_ButtonDown;
                try
                {
                    GUIUtility.hotControl = 77;
                    Tools.s_ButtonDown = 3;
                    Assert.Throws<NullReferenceException>(() => badMenu.DropDownScreenSpace(new Rect(0, 0, 10, 10), false));
                    Assert.Equal(77, GUIUtility.hotControl);
                    Assert.Equal(3, Tools.s_ButtonDown);
                }
                finally
                {
                    GUIUtility.hotControl = prevHotBad;
                    Tools.s_ButtonDown = prevBtnBad;
                }

                // EditorGUI.GUIContents & EditorHeaderItemAttribute
                var gcInst = new EditorGUI.GUIContents();
                Assert.NotNull(gcInst);
                Assert.NotNull(EditorGUI.GUIContents.titleSettingsIcon);
                Assert.NotNull(EditorGUI.GUIContents.helpIcon);

                var headerAttr = new EditorHeaderItemAttribute(typeof(Object), -1000);
                Assert.Equal(typeof(Object), headerAttr.TargetType);
                Assert.Equal(-1000, headerAttr.callbackOrder);
                var helpMethod = typeof(EditorGUI).GetMethod("HelpIconButton", BindingFlags.Static | BindingFlags.NonPublic);
                var helpAttr = helpMethod?.GetCustomAttribute<EditorHeaderItemAttribute>();
                Assert.NotNull(helpAttr);
                Assert.Equal(typeof(Object), helpAttr.TargetType);
                Assert.Equal(-1000, helpAttr.callbackOrder);

                // Outside OnGUI exceptions
                Assert.Throws<NullReferenceException>(() => EditorGUI.LargeSplitButtonWithDropdownList(new GUIContent("Out"), new[] { "A" }, _ => { }));
                Assert.Throws<ArgumentException>(() => EditorGUI.ButtonWithDropdownList("Out", new[] { "A" }, _ => { }));
                Assert.Throws<NullReferenceException>(() => EditorGUI.DrawDelimiterLine(new Rect(0, 0, 10, 1)));

                // Inside OnGUI: HelpIconButton, DrawDelimiterLine, LargeSplitButtonWithDropdownList, ButtonWithDropdownList, GUI.scrollViewStates
                RunGuiPass(EventType.Repaint, Vector2.zero, () =>
                {
                    bool prevEn = GUI.enabled;
                    GUI.enabled = false;
                    Assert.True(EditorGUI.HelpIconButton(new Rect(0, 0, 16, 16), new Object[] { cam }));
                    Assert.False(GUI.enabled);
                    var prevMouseHelp = Event.current.mousePosition;
                    Event.current.mousePosition = new Vector2(8f, 8f);
                    Assert.True(EditorGUI.HelpIconButton(new Rect(0, 0, 16, 16), new Object[] { cam }));
                    if (Event.current.type == EventType.Repaint)
                        Assert.Equal("Open Reference for Camera.", GUI.tooltip);
                    Event.current.mousePosition = prevMouseHelp;
                    Assert.False(EditorGUI.HelpIconButton(new Rect(0, 0, 16, 16), new Object[] { null }));
                    Assert.Throws<IndexOutOfRangeException>(() => EditorGUI.HelpIconButton(new Rect(0, 0, 16, 16), Array.Empty<Object>()));
                    Assert.Throws<NullReferenceException>(() => EditorGUI.HelpIconButton(new Rect(0, 0, 16, 16), null));
                    GUI.enabled = prevEn;

                    var prevCol = GUI.color;
                    GUI.color = Color.cyan;
                    EditorGUI.DrawDelimiterLine(new Rect(0, 0, 100, 1));
                    Assert.Equal(Color.cyan, GUI.color);
                    GUI.color = prevCol;

                    Assert.False(EditorGUI.LargeSplitButtonWithDropdownList(new GUIContent("Main", "Tip"), new[] { "A", "B" }, _ => { }));
                    Assert.False(EditorGUI.LargeSplitButtonWithDropdownList(new GUIContent("Dis"), new[] { "A" }, _ => { }, true));
                    Assert.False(EditorGUI.ButtonWithDropdownList("Drop", new[] { "A" }, _ => { }, GUILayout.Width(120f)));
                    Assert.False(EditorGUI.ButtonWithDropdownList(new GUIContent("DropC"), new[] { "A" }, _ => { }, GUILayout.Width(120f)));

                    // Nested scrollViewStates
                    Assert.NotNull(GUI.scrollViewStates);
                    Assert.Empty(GUI.scrollViewStates);
                    GUI.BeginScrollView(new Rect(0, 0, 100, 100), Vector2.zero, new Rect(0, 0, 200, 200));
                    Assert.Single(GUI.scrollViewStates);
                    Assert.Same(GUI.GetTopScrollView(), GUI.scrollViewStates.Peek());
                    GUI.BeginScrollView(new Rect(0, 0, 50, 50), Vector2.zero, new Rect(0, 0, 100, 100));
                    Assert.Equal(2, GUI.scrollViewStates.Count);
                    Assert.Same(GUI.GetTopScrollView(), GUI.scrollViewStates.Peek());
                    GUI.EndScrollView();
                    Assert.Single(GUI.scrollViewStates);
                    GUI.EndScrollView();
                    Assert.Empty(GUI.scrollViewStates);
                });

                // ButtonWithDropdownList right 20px strip consumes MouseDown without setting hotControl
                Rect dropRect = default;
                var dropOpts = new[] { GUILayout.Width(120f), GUILayout.Height(20f) };
                RunGuiPass(EventType.Repaint, Vector2.zero, () =>
                {
                    EditorGUI.ButtonWithDropdownList("Drop", new[] { "A" }, _ => { }, dropOpts);
                    if (Event.current.type == EventType.Repaint) dropRect = GUILayoutUtility.GetLastRect();
                });
                EventType evAfterRightDown = EventType.Ignore;
                int hotAfterRightDown = -1;
                bool rightRet = true;
                RunGuiPass(EventType.MouseDown, new Vector2(dropRect.xMax - 8f, dropRect.center.y), () =>
                {
                    if (Event.current.type == EventType.MouseDown)
                    {
                        GUIUtility.hotControl = 0;
                        rightRet = EditorGUI.ButtonWithDropdownList("Drop", new[] { "A" }, _ => { }, dropOpts);
                        evAfterRightDown = Event.current.type;
                        hotAfterRightDown = GUIUtility.hotControl;
                    }
                    else
                    {
                        EditorGUI.ButtonWithDropdownList("Drop", new[] { "A" }, _ => { }, dropOpts);
                    }
                });
                Assert.False(rightRet);
                Assert.Equal(EventType.Used, evAfterRightDown);
                Assert.Equal(0, hotAfterRightDown);

                // LargeSplitButtonWithDropdownList right 18px dropdown click resolves non-dummy rect via GUILayoutUtility.topLevel.GetLast()
                Rect splitRowRect = default;
                RunGuiPass(EventType.Repaint, Vector2.zero, () =>
                {
                    EditorGUI.LargeSplitButtonWithDropdownList(new GUIContent("Main"), new[] { "A" }, _ => { });
                    if (Event.current.type == EventType.Repaint) splitRowRect = GUILayoutUtility.GetLastRect();
                });
                var splitDropPt = new Vector2(splitRowRect.xMax - 6f, splitRowRect.center.y);
                RunGuiPass(EventType.MouseDown, splitDropPt, () =>
                    EditorGUI.LargeSplitButtonWithDropdownList(new GUIContent("Main"), new[] { "A" }, _ => { }));
                bool splitDropClickedMain = true;
                Rect topLevelLastAfterDrop = default;
                RunGuiPass(EventType.MouseUp, splitDropPt, () =>
                {
                    splitDropClickedMain = EditorGUI.LargeSplitButtonWithDropdownList(new GUIContent("Main"), new[] { "A" }, _ => { });
                    if (Event.current.type == EventType.Used)
                        topLevelLastAfterDrop = GUILayoutUtility.topLevel.GetLast();
                });
                Assert.False(splitDropClickedMain);
                Assert.True(topLevelLastAfterDrop.width > 1f && topLevelLastAfterDrop.height == EditorGUI.kLargeButtonHeight);

                // scrollViewStates setter
                var origStack = GUI.scrollViewStates;
                var customStack = new UnityEngineInternal.GenericStack();
                GUI.scrollViewStates = customStack;
                Assert.Same(customStack, GUI.scrollViewStates);
                GUI.scrollViewStates = origStack;

                Assert.DoesNotContain(logs.Messages, m => m.Contains("NotImplemented"));
            }
            finally
            {
                Object.DestroyImmediate(camGo);
                Debug.unityLogger.logHandler = prevLog;
            }
        }

        [Fact]
        public void UnmeasuredFamilyReportsNotImplementedOnAllBatch8Members()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);
            var logs = new LogCapture();
            var prevLog = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = logs;

            var target = ScriptableObject.CreateInstance<TestTarget>();
            var editor = (TrackingEditor)Editor.CreateEditor(target, typeof(TrackingEditor));
            using var so = new SerializedObject(target);
            var win = ScriptableObject.CreateInstance<TestDropWindow>();
            var pop = ScriptableObject.CreateInstance<UnityEditor.PopupWindow>();
            try
            {
                void ExpectStub(Action act, string expectedMember)
                {
                    Stubs.Forget(expectedMember);
                    logs.Messages.Clear();
                    act();
                    Assert.Contains(logs.Messages, m => m.Contains(expectedMember));
                }

                ExpectStub(() => Editor.DoDrawDefaultInspector(so), "UnityEditor.Editor.DoDrawDefaultInspector");
                ExpectStub(() => editor.DoDrawDefaultInspector(), "UnityEditor.Editor.DoDrawDefaultInspector");
                ExpectStub(() => editor.DrawHeader(), "UnityEditor.Editor.DrawHeader");
                ExpectStub(() => editor.CallBaseOnHeaderGui(), "UnityEditor.Editor.OnHeaderGUI");
                ExpectStub(() => editor.OnHeaderControlsGUI(), "UnityEditor.Editor.OnHeaderControlsGUI");
                ExpectStub(() => editor.ShowOpenButton(new Object[] { target }), "UnityEditor.Editor.ShowOpenButton");
                ExpectStub(() => editor.OnHeaderIconGUI(Rect.zero), "UnityEditor.Editor.OnHeaderIconGUI");
                ExpectStub(() => editor.OnHeaderTitleGUI(Rect.zero, "T"), "UnityEditor.Editor.OnHeaderTitleGUI");
                ExpectStub(() => editor.DrawHeaderHelpAndSettingsGUI(Rect.zero), "UnityEditor.Editor.DrawHeaderHelpAndSettingsGUI");
                ExpectStub(() => Editor.DrawHeaderGUI(editor, "T"), "UnityEditor.Editor.DrawHeaderGUI");
                ExpectStub(() => Editor.DrawHeaderGUI(editor, "T", 0f), "UnityEditor.Editor.DrawHeaderGUI");
                ExpectStub(() => Editor.CheckForMainObjectNameMismatch(editor), "UnityEditor.Editor.CheckForMainObjectNameMismatch");
                ExpectStub(() => Editor.DrawNotification(null, "T", "B", null), "UnityEditor.Editor.DrawNotification");
                ExpectStub(() => editor.DrawPostIconContent(Rect.zero), "UnityEditor.Editor.DrawPostIconContent");
                Editor foldEd = null;
                ExpectStub(() => Editor.DrawFoldoutInspector(target, ref foldEd), "UnityEditor.Editor.DrawFoldoutInspector");

                ExpectStub(() => win.ShowAsDropDown(Rect.zero, Vector2.one, null), "UnityEditor.EditorWindow.ShowAsDropDown");
                ExpectStub(() => win.ShowAsDropDown(Rect.zero, Vector2.one, null, ShowMode.PopupMenu), "UnityEditor.EditorWindow.ShowAsDropDown");
                ExpectStub(() => win.ShowAsDropDown(Rect.zero, Vector2.one, null, ShowMode.PopupMenu, true), "UnityEditor.EditorWindow.ShowAsDropDown");
                ExpectStub(() => win.ShowAsDropDownFitToScreen(Rect.zero, Vector2.one, null), "UnityEditor.EditorWindow.ShowAsDropDownFitToScreen");

                var content = new TestPopupContent();
                ExpectStub(() => UnityEditor.PopupWindow.Show(Rect.zero, content, null), "UnityEditor.PopupWindow.Show");
                ExpectStub(() => UnityEditor.PopupWindow.Show(Rect.zero, content, null, ShowMode.PopupMenu), "UnityEditor.PopupWindow.Show");
                ExpectStub(() => pop.Init(Rect.zero, content, null, ShowMode.PopupMenu, true), "UnityEditor.PopupWindow.Init");
                ExpectStub(() => pop.OnGUI(), "UnityEditor.PopupWindow.OnGUI");

                var menu = new GenericMenu();
                ExpectStub(() => _ = menu.menuItems, "UnityEditor.GenericMenu.menuItems");
                ExpectStub(() => _ = new GenericMenu.MenuItem(null, false, false, (GenericMenu.MenuFunction)null), "UnityEditor.GenericMenu.MenuItem.ctor");
                ExpectStub(() => _ = new GenericMenu.MenuItem(null, false, false, null, null), "UnityEditor.GenericMenu.MenuItem.ctor");
                var mi = new GenericMenu.MenuItem(null, false, false, null, null, null);
                ExpectStub(() => _ = mi.ToString(), "UnityEditor.GenericMenu.MenuItem.ToString");
                ExpectStub(() => menu.DropDown(Rect.zero, false), "UnityEditor.GenericMenu.DropDown");
                ExpectStub(() => menu.DropDownScreenSpace(Rect.zero, false), "UnityEditor.GenericMenu.DropDownScreenSpace");
                ExpectStub(() => menu.Popup(Rect.zero, 0), "UnityEditor.GenericMenu.Popup");
                ExpectStub(() => menu.ObjectContextDropDown(Rect.zero, Array.Empty<Object>(), 0), "UnityEditor.GenericMenu.ObjectContextDropDown");

                ExpectStub(() => _ = new EditorGUI.GUIContents(), "UnityEditor.EditorGUI.GUIContents.ctor");
                ExpectStub(() => _ = EditorGUI.GUIContents.titleSettingsIcon, "UnityEditor.EditorGUI.GUIContents.titleSettingsIcon");
                ExpectStub(() => _ = EditorGUI.GUIContents.helpIcon, "UnityEditor.EditorGUI.GUIContents.helpIcon");
                ExpectStub(() => EditorGUI.HelpIconButton(Rect.zero, Array.Empty<Object>()), "UnityEditor.EditorGUI.HelpIconButton");
                ExpectStub(() => EditorGUI.LargeSplitButtonWithDropdownList(GUIContent.none, Array.Empty<string>(), null), "UnityEditor.EditorGUI.LargeSplitButtonWithDropdownList");
                ExpectStub(() => EditorGUI.LargeSplitButtonWithDropdownList(GUIContent.none, Array.Empty<string>(), null, true), "UnityEditor.EditorGUI.LargeSplitButtonWithDropdownList");
                ExpectStub(() => EditorGUI.ButtonWithDropdownList("B", Array.Empty<string>(), null), "UnityEditor.EditorGUI.ButtonWithDropdownList");
                ExpectStub(() => EditorGUI.ButtonWithDropdownList(GUIContent.none, Array.Empty<string>(), null), "UnityEditor.EditorGUI.ButtonWithDropdownList");
                ExpectStub(() => EditorGUI.DrawDelimiterLine(Rect.zero), "UnityEditor.EditorGUI.DrawDelimiterLine");

                ExpectStub(() => _ = GUI.scrollViewStates, "UnityEngine.GUI.scrollViewStates");
                ExpectStub(() => GUI.scrollViewStates = new UnityEngineInternal.GenericStack(), "UnityEngine.GUI.scrollViewStates");
            }
            finally
            {
                if (pop != null) pop.Close();
                if (win != null) win.Close();
                if (editor != null) Object.DestroyImmediate(editor);
                Object.DestroyImmediate(target);
                Debug.unityLogger.logHandler = prevLog;
            }
        }

        [Fact]
        public void EditorHeaderPersistentAssetLineHeightOpenButtonAndScriptRowMatch6000_0()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var logs = new LogCapture();
            var prevLog = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = logs;

            string tempRoot = Path.Combine(Path.GetTempPath(), "unbound-hdr-test-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(Path.Combine(tempRoot, "Assets"));
            Directory.CreateDirectory(Path.Combine(tempRoot, "ProjectSettings"));
            File.WriteAllText(Path.Combine(tempRoot, "ProjectSettings", "ProjectSettings.asset"),
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  m_ObjectHideFlags: 0\n  productName: Test\n");
            string prevProject = ProjectInfo.ProjectPath;
            bool prevWideMode = EditorGUIUtility.wideMode;
            bool prevHierMode = EditorGUIUtility.hierarchyMode;
            float prevLabelW = EditorGUIUtility.labelWidth;
            float prevFieldW = EditorGUIUtility.fieldWidth;
            float prevLineHeight = EditorGUI.lineHeight;
            var darkPopupField = typeof(EditorStyles).GetField("s_DarkPopup", BindingFlags.Static | BindingFlags.NonPublic);
            var lightPopupField = typeof(EditorStyles).GetField("s_LightPopup", BindingFlags.Static | BindingFlags.NonPublic);
            var prevDarkPopup = darkPopupField?.GetValue(null);
            var prevLightPopup = lightPopupField?.GetValue(null);
            var darkHelpIcons = typeof(EditorGUIUtility).GetField("s_DarkHelpIcons", BindingFlags.Static | BindingFlags.NonPublic)?.GetValue(null) as Texture2D[];
            var lightHelpIcons = typeof(EditorGUIUtility).GetField("s_LightHelpIcons", BindingFlags.Static | BindingFlags.NonPublic)?.GetValue(null) as Texture2D[];
            var prevDarkWarn = darkHelpIcons?[1];
            var prevLightWarn = lightHelpIcons?[1];
            var stubStyle = new GUIStyle();
            darkPopupField?.SetValue(null, stubStyle);
            lightPopupField?.SetValue(null, stubStyle);
            if (darkHelpIcons != null) darkHelpIcons[1] = Texture2D.whiteTexture;
            if (lightHelpIcons != null) lightHelpIcons[1] = Texture2D.whiteTexture;
            EditorStyles.SetHelpBoxForTests(stubStyle);

            TestTarget assetA = null;
            TestTarget assetB = null;
            TrackingEditor editorA = null;
            Editor psEditor = null;

            try
            {
                ProjectInfo.ProjectPath = tempRoot;
                SettingsAssets.Reset();
                using var listing = AssetDatabase.ListForTests("""
                    [
                      {"guid":"00000000000000001000000000000000","path":"Assets","kind":"folder","importer":"DefaultImporter","labels":[]},
                      {"guid":"11111111111111111111111111111111","path":"Assets/MismatchAsset.asset","kind":"yaml","importer":"NativeFormatImporter","labels":[]},
                      {"guid":"22222222222222222222222222222222","path":"Assets/SecondAsset.asset","kind":"yaml","importer":"NativeFormatImporter","labels":[]}
                    ]
                    """);

                const string guidA = "11111111111111111111111111111111";
                const string guidB = "22222222222222222222222222222222";
                const string pathA = "Assets/MismatchAsset.asset";
                const string pathB = "Assets/SecondAsset.asset";
                File.WriteAllText(Path.Combine(tempRoot, pathA), "");
                File.WriteAllText(Path.Combine(tempRoot, pathB), "");
                assetA = ScriptableObject.CreateInstance<TestTarget>();
                AssetDatabase.TrackCreated(guidA, pathA, assetA);
                assetA.name = "WrongName";
                assetB = ScriptableObject.CreateInstance<TestTarget>();
                AssetDatabase.TrackCreated(guidB, pathB, assetB);
                editorA = (TrackingEditor)Editor.CreateEditor(assetA, typeof(TrackingEditor));

                // 1. CheckForMainObjectNameMismatch skips ProjectSettings singleton (PlayerSettings) and flags real mismatched native asset
                var playerSettings = Unsupported.GetSerializedAssetInterfaceSingleton("PlayerSettings");
                Assert.NotNull(playerSettings);
                Assert.True(AssetDatabase.IsNativeAsset(playerSettings));
                Assert.True(AssetDatabase.IsMainAsset(playerSettings));
                psEditor = Editor.CreateEditor(playerSettings);

                Rect psBox = default;
                Rect wrongBox = default;
                Rect matchedBox = default;
                RunGuiPass(EventType.Repaint, Vector2.zero, () =>
                {
                    GUILayout.BeginVertical();
                    Editor.CheckForMainObjectNameMismatch(psEditor);
                    GUILayout.EndVertical();
                    if (Event.current.type == EventType.Repaint) psBox = GUILayoutUtility.GetLastRect();

                    assetA.name = "WrongName";
                    GUILayout.BeginVertical();
                    Editor.CheckForMainObjectNameMismatch(editorA);
                    GUILayout.EndVertical();
                    if (Event.current.type == EventType.Repaint) wrongBox = GUILayoutUtility.GetLastRect();

                    assetA.name = "MismatchAsset";
                    GUILayout.BeginVertical();
                    Editor.CheckForMainObjectNameMismatch(editorA);
                    GUILayout.EndVertical();
                    if (Event.current.type == EventType.Repaint) matchedBox = GUILayoutUtility.GetLastRect();
                    assetA.name = "WrongName";
                });
                Assert.Equal(0f, psBox.height);
                Assert.True(wrongBox.height > 0f);
                Assert.Equal(0f, matchedBox.height);

                // 2. Editor.DrawHeaderGUI respects EditorGUI.lineHeight (not hardcoded kSingleLineHeight)
                EditorGUI.lineHeight = 24f;
                RunGuiPass(EventType.Repaint, Vector2.zero, () =>
                {
                    Editor.DrawHeaderGUI(editorA, "TallHeader");
                });
                Assert.Equal(24f, editorA.LastTitleRect.height);
                EditorGUI.lineHeight = prevLineHeight;

                // 3. OnHeaderControlsGUI draws Open button for persistent main asset (extra control ID vs in-memory target),
                //    and ShowOpenButton calls MakeEditable + multi-asset DisplayDialog on click
                var memTarget = ScriptableObject.CreateInstance<TestTarget>();
                var memEditor = (TrackingEditor)Editor.CreateEditor(memTarget, typeof(TrackingEditor));
                float prevMiniW = EditorStyles.miniButton.fixedWidth;
                float prevMiniH = EditorStyles.miniButton.fixedHeight;
                try
                {
                    EditorStyles.miniButton.fixedWidth = 60f;
                    EditorStyles.miniButton.fixedHeight = 20f;

                    int idsAsset = 0, idsMem = 0;
                    Rect openBtnRect = default;
                    RunGuiPass(EventType.Repaint, Vector2.zero, () =>
                    {
                        GUILayout.BeginHorizontal();
                        int b1 = GUIUtility.GetControlID(FocusType.Passive);
                        editorA.OnHeaderControlsGUI();
                        int a1 = GUIUtility.GetControlID(FocusType.Passive);
                        if (Event.current.type == EventType.Repaint)
                        {
                            idsAsset = a1 - b1 - 1;
                            openBtnRect = GUILayoutUtility.GetLastRect();
                        }
                        GUILayout.EndHorizontal();

                        GUILayout.BeginHorizontal();
                        int b2 = GUIUtility.GetControlID(FocusType.Passive);
                        memEditor.OnHeaderControlsGUI();
                        int a2 = GUIUtility.GetControlID(FocusType.Passive);
                        if (Event.current.type == EventType.Repaint)
                            idsMem = a2 - b2 - 1;
                        GUILayout.EndHorizontal();
                    });
                    Assert.True(idsAsset > idsMem, $"Expected persistent asset OnHeaderControlsGUI to draw Open button (idsAsset={idsAsset}, idsMem={idsMem})");
                    Assert.True(openBtnRect.width > 0f && openBtnRect.height > 0f);

                    // Click ShowOpenButton with 2 assets -> MakeEditable passes, DisplayDialog("Open Selected Assets?", ...) cancels headless -> no ExitGUI
                    Rect multiOpenRect = default;
                    var twoAssets = new Object[] { assetA, assetB };
                    editorA.AllowMultiOpen = true;
                    RunGuiPass(EventType.Repaint, Vector2.zero, () =>
                    {
                        editorA.ShowOpenButton(twoAssets, true);
                        if (Event.current.type == EventType.Repaint) multiOpenRect = GUILayoutUtility.GetLastRect();
                    });
                    logs.Messages.Clear();
                    RunGuiPass(EventType.MouseDown, multiOpenRect.center, () => editorA.ShowOpenButton(twoAssets, true));
                    RunGuiPass(EventType.MouseUp, multiOpenRect.center, () => editorA.ShowOpenButton(twoAssets, true));
                    Assert.Contains(logs.Messages, m => m.Contains("Open Selected Assets?"));

                    // Click ShowOpenButton with 1 asset while MakeEditable refuses -> prompt received, no OpenAsset / no ExitGUI
                    RefuseMakeEditableProcessor.Prompts.Clear();
                    RefuseMakeEditableProcessor.Paths.Clear();
                    AssetModificationProcessorInternal.ProcessorsForTests = new[] { typeof(RefuseMakeEditableProcessor) };
                    try
                    {
                        Rect singleOpenRect = default;
                        var oneAsset = new Object[] { assetA };
                        RunGuiPass(EventType.Repaint, Vector2.zero, () =>
                        {
                            editorA.ShowOpenButton(oneAsset, true);
                            if (Event.current.type == EventType.Repaint) singleOpenRect = GUILayoutUtility.GetLastRect();
                        });
                        RunGuiPass(EventType.MouseDown, singleOpenRect.center, () => editorA.ShowOpenButton(oneAsset, true));
                        RunGuiPass(EventType.MouseUp, singleOpenRect.center, () => editorA.ShowOpenButton(oneAsset, true));
                        Assert.Contains("Do you want to check out this file?", RefuseMakeEditableProcessor.Prompts);
                        Assert.Contains("Assets/MismatchAsset.asset", RefuseMakeEditableProcessor.Paths);
                    }
                    finally
                    {
                        AssetModificationProcessorInternal.ProcessorsForTests = null;
                    }
                }
                finally
                {
                    EditorStyles.miniButton.fixedWidth = prevMiniW;
                    EditorStyles.miniButton.fixedHeight = prevMiniH;
                    Object.DestroyImmediate(memEditor);
                    Object.DestroyImmediate(memTarget);
                }

                // 4. DrawDefaultInspector draws m_Script disabled on 6000.0 (extra row vs unmeasured 6000.3 which skips m_Script)
                float measuredHeight = 0f;
                bool enabledAfterMeasured = false;
                RunGuiPass(EventType.Repaint, Vector2.zero, () =>
                {
                    GUI.enabled = true;
                    GUILayout.BeginVertical();
                    editorA.DrawDefaultInspector();
                    GUILayout.EndVertical();
                    if (Event.current.type == EventType.Repaint)
                    {
                        measuredHeight = GUILayoutUtility.GetLastRect().height;
                        enabledAfterMeasured = GUI.enabled;
                    }
                });
                Assert.True(enabledAfterMeasured);

                float unmeasuredHeight = 0f;
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    RunGuiPass(EventType.Repaint, Vector2.zero, () =>
                    {
                        GUILayout.BeginVertical();
                        editorA.DrawDefaultInspector();
                        GUILayout.EndVertical();
                        if (Event.current.type == EventType.Repaint)
                            unmeasuredHeight = GUILayoutUtility.GetLastRect().height;
                    });
                }
                Assert.True(measuredHeight > unmeasuredHeight,
                    $"Expected 6000.0 DrawDefaultInspector height ({measuredHeight}) > unmeasured height ({unmeasuredHeight}) due to m_Script row");
            }
            finally
            {
                EditorGUI.lineHeight = prevLineHeight;
                EditorGUIUtility.wideMode = prevWideMode;
                EditorGUIUtility.hierarchyMode = prevHierMode;
                EditorGUIUtility.labelWidth = prevLabelW;
                EditorGUIUtility.fieldWidth = prevFieldW;
                EditorStyles.SetHelpBoxForTests(null);
                if (darkHelpIcons != null) darkHelpIcons[1] = prevDarkWarn;
                if (lightHelpIcons != null) lightHelpIcons[1] = prevLightWarn;
                darkPopupField?.SetValue(null, prevDarkPopup);
                lightPopupField?.SetValue(null, prevLightPopup);
                if (psEditor != null) Object.DestroyImmediate(psEditor);
                if (editorA != null) Object.DestroyImmediate(editorA);
                if (assetA != null) Object.DestroyImmediate(assetA, true);
                if (assetB != null) Object.DestroyImmediate(assetB, true);
                AssetDatabase.SaveCreated();
                AssetDatabaseRuntime.Invalidate("11111111111111111111111111111111");
                AssetDatabaseRuntime.Invalidate("22222222222222222222222222222222");
                AssetDatabase.Invalidate();
                SettingsAssets.Reset();
                ProjectInfo.ProjectPath = prevProject;
                Debug.unityLogger.logHandler = prevLog;
                try { if (Directory.Exists(tempRoot)) Directory.Delete(tempRoot, true); } catch { }
            }
        }
    }
}

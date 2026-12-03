using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>The parts of UnityGUI that need no font: layout groups, events and text editing.
    /// Drawing and dispatch are checked by the `hello` fixture project.</summary>
    public class IMGUITests
    {
        static GUIStyle Margins(int m) => new GUIStyle { margin = new RectOffset(m, m, m, m) };

        static GUILayoutEntry Entry(float width, float height, GUIStyle style, params GUILayoutOption[] options) =>
            new GUILayoutEntry(width, width, height, height, style, options);

        [Fact]
        public void ARowCollapsesMarginsAndGivesExtraSpaceToStretchingEntries()
        {
            var row = new GUILayoutGroup { isVertical = false };
            var a = Entry(30, 20, Margins(4), GUILayout.ExpandWidth(false));
            var flexible = Entry(0, 0, new GUIStyle { stretchWidth = false }, GUILayout.ExpandWidth(true));
            flexible.consideredForMargin = false;
            var b = Entry(50, 20, Margins(6), GUILayout.Width(50));
            row.Add(a);
            row.Add(flexible);
            row.Add(b);
            row.CalcWidth();
            // The row's own margins are its outer children's.
            Assert.Equal(4, row.marginLeft);
            Assert.Equal(6, row.marginRight);
            Assert.Equal(30 + 6 + 50, row.minWidth);
            row.SetHorizontal(0, 200);
            Assert.Equal(0, a.rect.x);
            Assert.Equal(30, a.rect.width);
            Assert.Equal(200, b.rect.xMax);
            Assert.Equal(50, b.rect.width);
            Assert.Equal(200 - 30 - 6 - 50, flexible.rect.width);
        }

        [Fact]
        public void AColumnStacksEntriesWithTheLargerMarginBetween()
        {
            var column = new GUILayoutGroup { isVertical = true };
            var a = Entry(40, 10, Margins(4));
            var b = Entry(60, 15, Margins(8));
            column.Add(a);
            column.Add(b);
            column.CalcWidth();
            column.SetHorizontal(0, 100);
            column.CalcHeight();
            column.SetVertical(0, 100);
            Assert.Equal(0, a.rect.y);
            Assert.Equal(10 + 8, b.rect.y);
            Assert.Equal(10 + 8 + 15, column.minHeight);
            // Stretching entries span the column (less the margin beyond the column's own).
            Assert.Equal(0, a.rect.x);
            Assert.Equal(100, a.rect.width);
            Assert.Equal(4, b.rect.x);
            Assert.Equal(100 - 8, b.rect.width);
        }

        [Fact]
        public void AStyledGroupPadsItsChildren()
        {
            var box = new GUIStyle { padding = new RectOffset(10, 10, 6, 6), margin = new RectOffset(2, 2, 2, 2) };
            var group = new GUILayoutGroup(box, null) { isVertical = true };
            var a = Entry(40, 10, Margins(4), GUILayout.ExpandWidth(false));
            group.Add(a);
            group.CalcWidth();
            group.SetHorizontal(100, 80);
            group.CalcHeight();
            group.SetVertical(50, 40);
            Assert.Equal(2, group.marginLeft);
            Assert.Equal(40 + 20, group.minWidth);
            Assert.Equal(110, a.rect.x);
            Assert.Equal(56, a.rect.y);
        }

        [Fact]
        public void KeyboardEventsParseModifiersAndKeys()
        {
            var e = Event.KeyboardEvent("^#a");
            Assert.Equal(EventType.KeyDown, e.type);
            Assert.True(e.control && e.shift && !e.alt);
            Assert.Equal(KeyCode.A, e.keyCode);
            // As in Unity, a character key with modifiers carries no character.
            Assert.Equal('\0', e.character);
            Assert.Equal('a', Event.KeyboardEvent("a").character);
            var f = Event.KeyboardEvent("&F5");
            Assert.True(f.alt && f.functionKey);
            Assert.Equal(KeyCode.F5, f.keyCode);
            Assert.Equal(KeyCode.Return, Event.KeyboardEvent("return").keyCode);
            // Editing keys carry the function key modifier (text fields match them with it).
            Assert.True(Event.KeyboardEvent("backspace").functionKey);
            Assert.False(Event.KeyboardEvent("tab").functionKey);
            Assert.Equal(KeyCode.PageDown, Event.KeyboardEvent("pgup").keyCode);
        }

        [Fact]
        public void MouseEventsBelongToTheHotControl()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var savedClip = GUIClip.Save();
            bool prevGuiEnabled = GUI.enabled;
            int prevHot = GUIUtility.hotControl;
            int prevKb = GUIUtility.keyboardControl;
            var prevCurrent = Event.current;
            try
            {
                GUI.enabled = true;
                GUIUtility.hotControl = 0;
                GUIUtility.keyboardControl = 0;

                // Before any GUI pass, GUIClip.enabled is false: MouseDown/Up/DragUpdated/DragPerform/ContextClick filter to Ignore.
                GUIClip.ClearForTests();
                var down = new Event { type = EventType.MouseDown };
                var move = new Event { type = EventType.MouseMove };
                var key = new Event { type = EventType.KeyDown };
                var dragUpd = new Event { type = EventType.DragUpdated };
                Assert.False(GUIClip.enabled);
                Assert.Equal(EventType.Ignore, down.type);
                Assert.False(down.isMouse);
                Assert.Equal(EventType.MouseDown, down.rawType);
                Assert.Equal(EventType.MouseMove, move.type);
                Assert.True(move.isMouse);
                Assert.Equal(EventType.KeyDown, key.type);
                Assert.Equal(EventType.Ignore, dragUpd.type);
                Assert.Equal(EventType.Ignore, down.GetTypeForControl(5));

                // With GUIClip.enabled == false and hotControl == 7, only owner 7 sees Mouse/Key/Scroll (or keyboardControl for Key/Scroll).
                GUIUtility.hotControl = 7;
                Assert.Equal(EventType.Ignore, down.GetTypeForControl(5));
                Assert.Equal(EventType.MouseDown, down.GetTypeForControl(7));
                Assert.Equal(EventType.Ignore, key.GetTypeForControl(5));
                Assert.Equal(EventType.KeyDown, key.GetTypeForControl(7));
                GUIUtility.keyboardControl = 5;
                Assert.Equal(EventType.KeyDown, key.GetTypeForControl(5));
                Assert.Equal(EventType.Ignore, down.GetTypeForControl(5));
                Assert.Equal(EventType.DragUpdated, dragUpd.GetTypeForControl(5));

                // Inside OnGUI root clip (mouse inside root): GUIClip.enabled becomes true.
                GUIUtility.hotControl = 0;
                GUIUtility.keyboardControl = 0;
                Event.current = new Event { type = EventType.MouseDown, mousePosition = new Vector2(10f, 10f) };
                GUIClip.Begin(new Rect(0f, 0f, 200f, 200f));
                Assert.True(GUIClip.enabled);
                Assert.Equal(EventType.MouseDown, down.type);
                Assert.True(down.isMouse);
                GUIUtility.hotControl = 7;
                Assert.Equal(EventType.MouseDown, down.GetTypeForControl(5));
                Assert.Equal(EventType.MouseDown, down.GetTypeForControl(7));

                // Inside a clipped-out group: GUIClip.enabled becomes false again; Pop restores true; End preserves true.
                GUIClip.Push(new Rect(5000f, 5000f, 10f, 10f), Vector2.zero, Vector2.zero, false);
                Assert.False(GUIClip.enabled);
                Assert.Equal(EventType.Ignore, down.type);
                Assert.Equal(EventType.Ignore, down.GetTypeForControl(5));
                Assert.Equal(EventType.MouseDown, down.GetTypeForControl(7));
                GUIClip.Pop();
                Assert.True(GUIClip.enabled);
                Assert.Equal(EventType.MouseDown, down.type);
                GUIClip.End();
                Assert.True(GUIClip.enabled);
                Assert.Equal(EventType.MouseDown, down.type);

                // Unbalanced End() from inside a clipped-out nested group unwinds back to root (s_Enabled == true).
                Event.current = new Event { type = EventType.MouseDown, mousePosition = new Vector2(10f, 10f) };
                GUIClip.Begin(new Rect(0f, 0f, 200f, 200f));
                GUIClip.Push(new Rect(5000f, 5000f, 10f, 10f), Vector2.zero, Vector2.zero, false);
                Assert.False(GUIClip.enabled);
                GUIClip.End();
                Assert.True(GUIClip.enabled);
                Assert.Equal(EventType.MouseDown, down.type);

                // GUI.enabled == false filters Event.type except Repaint/Layout/Used, while hotControl != 0 still passes non-mouse/non-key events in GetTypeForControl.
                GUI.enabled = false;
                Assert.Equal(EventType.Ignore, down.type);
                Assert.Equal(EventType.Ignore, key.type);
                Assert.Equal(EventType.Repaint, new Event { type = EventType.Repaint }.type);
                Assert.Equal(EventType.Ignore, down.GetTypeForControl(7));
                Assert.Equal(EventType.DragUpdated, dragUpd.GetTypeForControl(5));

                GUI.enabled = true;
                GUIUtility.hotControl = 0;
                down.Use();
                Assert.Equal(EventType.Used, down.type);
            }
            finally
            {
                Event.current = prevCurrent;
                GUIUtility.keyboardControl = prevKb;
                GUIUtility.hotControl = prevHot;
                GUI.enabled = prevGuiEnabled;
                GUIClip.Restore(savedClip);
            }
        }

        sealed class MouseDownProbeBehaviour : MonoBehaviour
        {
            public bool ConsumeMouseDown;
            public bool LeaveDisabled;
            public int SawMouseDown;

            void OnGUI()
            {
                var e = Event.current;
                if (e != null && e.type == EventType.MouseDown)
                {
                    SawMouseDown++;
                    if (ConsumeMouseDown) e.Use();
                }
                if (LeaveDisabled) GUI.enabled = false;
            }
        }

        [Fact]
        public void SendQueuedEventsClearsKeyboardFocusOnUnusedMouseDown()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var savedClip = GUIClip.Save();
            bool prevGuiEnabled = GUI.enabled;
            int prevHot = GUIUtility.hotControl;
            int prevKb = GUIUtility.keyboardControl;
            var prevCurrent = Event.current;
            var go = new GameObject("GuiDispatchFocusTest");
            try
            {
                var mb = go.AddComponent<MouseDownProbeBehaviour>();

                // Case A: GUIClip.enabled == false before the first OnGUI pass; unused MouseDown must still clear keyboardControl.
                GUIClip.ClearForTests();
                GUI.enabled = true;
                GUIUtility.hotControl = 0;
                GUIUtility.keyboardControl = 42;
                Event.ClearEvents();
                Event.QueueEvent(new Event { type = EventType.MouseDown, mousePosition = new Vector2(10f, 10f) });
                Unbound.Runtime.GuiDispatch.SendQueuedEvents();
                Assert.Equal(1, mb.SawMouseDown);
                Assert.Equal(0, GUIUtility.keyboardControl);

                // Case B: previous OnGUI left GUI.enabled == false; unused MouseDown on next frame must still clear keyboardControl.
                mb.LeaveDisabled = true;
                GUI.enabled = false;
                GUIUtility.keyboardControl = 42;
                Event.ClearEvents();
                Event.QueueEvent(new Event { type = EventType.MouseDown, mousePosition = new Vector2(10f, 10f) });
                Unbound.Runtime.GuiDispatch.SendQueuedEvents();
                Assert.Equal(2, mb.SawMouseDown);
                Assert.Equal(0, GUIUtility.keyboardControl);

                // Control C: MouseDown consumed by OnGUI preserves keyboardControl.
                mb.LeaveDisabled = false;
                mb.ConsumeMouseDown = true;
                GUI.enabled = false;
                GUIUtility.keyboardControl = 42;
                Event.ClearEvents();
                Event.QueueEvent(new Event { type = EventType.MouseDown, mousePosition = new Vector2(10f, 10f) });
                Unbound.Runtime.GuiDispatch.SendQueuedEvents();
                Assert.Equal(3, mb.SawMouseDown);
                Assert.Equal(42, GUIUtility.keyboardControl);
            }
            finally
            {
                Event.ClearEvents();
                Object.DestroyImmediate(go);
                Event.current = prevCurrent;
                GUIUtility.keyboardControl = prevKb;
                GUIUtility.hotControl = prevHot;
                GUI.enabled = prevGuiEnabled;
                GUIClip.Restore(savedClip);
            }
        }

        [Fact]
        public void SetMatrixOutsideGuiAndNonNestedIMGUIContainerPreserveClipEnabled()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var savedClip = GUIClip.Save();
            bool prevGuiEnabled = GUI.enabled;
            Matrix4x4 prevMatrix = GUI.matrix;
            try
            {
                GUI.enabled = true;
                // Complete a root GUI pass so s_Stack is empty and GUIClip.enabled is preserved as true.
                GUIClip.Begin(new Rect(0f, 0f, 100f, 100f));
                GUIClip.End();
                Assert.True(GUIClip.enabled);
                Assert.Equal(EventType.MouseDown, new Event { type = EventType.MouseDown }.type);

                // Setting GUI.matrix outside OnGUI must not clear GUIClip.enabled.
                GUI.matrix = Matrix4x4.identity;
                Assert.True(GUIClip.enabled);
                Assert.Equal(EventType.MouseDown, new Event { type = EventType.MouseDown }.type);

                // A non-nested IMGUIContainer pass runs RestoreGlobals (GUI.matrix = ...) after EndContainerGUI.
                using (var f = new IMGUIContainerTests.Fixture())
                {
                    f.Add(() => GUILayout.Label("after-container", GUILayout.Height(20f)));
                    f.Tick();
                }
                Assert.True(GUIClip.enabled);
                Assert.Equal(EventType.MouseDown, new Event { type = EventType.MouseDown }.type);
            }
            finally
            {
                GUI.matrix = prevMatrix;
                GUI.enabled = prevGuiEnabled;
                GUIClip.Restore(savedClip);
            }
        }

        [Fact]
        public void UnmeasuredFamilyKeepsLegacyEventControlFilter()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);
            var savedClip = GUIClip.Save();
            bool prevGuiEnabled = GUI.enabled;
            int prevHot = GUIUtility.hotControl;
            try
            {
                GUI.enabled = true;
                GUIClip.ClearForTests();
                var e = new Event { type = EventType.MouseDown };
                GUIUtility.hotControl = 0;
                Assert.Equal(EventType.MouseDown, e.type);
                Assert.Equal(EventType.MouseDown, e.GetTypeForControl(5));
                GUIUtility.hotControl = 7;
                Assert.Equal(EventType.Ignore, e.GetTypeForControl(5));
                Assert.Equal(EventType.MouseDown, e.GetTypeForControl(7));
                var key = new Event { type = EventType.KeyDown };
                Assert.Equal(EventType.KeyDown, key.GetTypeForControl(5));
            }
            finally
            {
                GUIUtility.hotControl = prevHot;
                GUI.enabled = prevGuiEnabled;
                GUIClip.Restore(savedClip);
            }
        }

        [Fact]
        public void TheTextEditorEditsWordsAndUsesTheCopyBuffer()
        {
            var editor = new TextEditor { text = "hello big world" };
            editor.MoveTextEnd();
            editor.DeleteWordBack();
            Assert.Equal("hello big ", editor.text);
            editor.MoveWordLeft();
            Assert.Equal(6, editor.cursorIndex);
            editor.SelectAll();
            editor.Copy();
            Assert.Equal("hello big ", GUIUtility.systemCopyBuffer);
            GUIUtility.systemCopyBuffer = "a\nb";
            editor.MoveTextEnd();
            editor.Paste();
            // A single-line editor pastes newlines as spaces.
            Assert.Equal("hello big a b", editor.text);
            editor.SaveBackup();
            editor.Backspace();
            Assert.Equal("hello big a ", editor.text);
            editor.Undo();
            Assert.Equal("hello big a b", editor.text);
            Assert.True(editor.HandleKeyEvent(Event.KeyboardEvent("home")));
            Assert.Equal(0, editor.cursorIndex);
        }
    }
}

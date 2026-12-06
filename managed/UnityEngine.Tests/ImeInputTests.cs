using System;
using System.Collections.Generic;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>
    /// The legacy Input Manager's IME members against the host's IME state, through the
    /// <see cref="Input.ImeHost"/> seam (no window). Unity 6000.0 Scripting API: compositionString is
    /// "the current IME composition string being typed by the user"; imeIsSelected tells whether
    /// "the users keyboard is currently configured for IME input"; imeCompositionMode Auto enables
    /// IME input "only when a text field is selected (default)", On enables it, Off disables it;
    /// compositionCursorPos is "the current text input position used by IMEs to open windows".
    /// The tests check that the answers follow the host's state, polled once per frame; that the
    /// mode and position become the window's request; and that without a window the answers
    /// stay "" and false with one warning. The frame counter, the log handler and the IME state
    /// are restored in <see cref="Dispose"/>.
    /// </summary>
    [Collection("Frames")]
    public sealed class ImeInputTests : IDisposable
    {
        readonly int m_Frame = Time.s_FrameCount;
        readonly List<string> m_Reports = new List<string>();
        readonly List<(string Method, string Request)> m_Calls = new List<(string, string)>();
        readonly ILogger m_Logger = Debug.unityLogger;
        readonly ILogHandler m_PreviousHandler;
        readonly bool m_PreviousLogEnabled;
        readonly LogType m_PreviousFilter;
        string m_State = Available("", false);

        public ImeInputTests()
        {
            m_PreviousHandler = m_Logger.logHandler;
            m_PreviousLogEnabled = m_Logger.logEnabled;
            m_PreviousFilter = m_Logger.filterLogType;
            m_Logger.logHandler = new CaptureHandler(m_PreviousHandler, m_Reports);
            m_Logger.logEnabled = true;
            m_Logger.filterLogType = LogType.Log;
            Input.ResetIme();
            Input.ImeHost = Host;
        }

        public void Dispose()
        {
            Input.ResetIme();
            Time.s_FrameCount = m_Frame;
            m_Logger.logHandler = m_PreviousHandler;
            m_Logger.logEnabled = m_PreviousLogEnabled;
            m_Logger.filterLogType = m_PreviousFilter;
        }

        static string Available(string composition, bool selected) =>
            "{\"available\":true,\"composition\":" + System.Text.Json.JsonSerializer.Serialize(composition)
            + ",\"cursor\":null,\"selected\":" + (selected ? "true" : "false") + "}";

        const string Unavailable = "{\"available\":false,\"composition\":\"\",\"cursor\":null,\"selected\":false}";

        string Host(string method, string request)
        {
            m_Calls.Add((method, request));
            return method == "ime-state" ? m_State : "{}";
        }

        int Calls(string method) => m_Calls.FindAll(c => c.Method == method).Count;

        List<string> Requests() => m_Calls.FindAll(c => c.Method == "ime-request").ConvertAll(c => c.Request);

        List<string> ImeWarnings() => m_Reports.FindAll(r => r.Contains("IME"));

        static void NextFrame() => Time.s_FrameCount++;

        [Fact]
        public void CompositionStringAndImeIsSelectedFollowTheHostState()
        {
            NextFrame();
            m_State = Available("かな", true);
            Assert.Equal("かな", Input.compositionString);
            Assert.True(Input.imeIsSelected);

            NextFrame();
            m_State = Available("", false);
            Assert.Equal("", Input.compositionString);
            Assert.False(Input.imeIsSelected);
            Assert.Empty(ImeWarnings());
        }

        [Fact]
        public void TheHostIsPolledOncePerFrame()
        {
            NextFrame();
            m_State = Available("ㅎ", true);
            _ = Input.compositionString;
            _ = Input.imeIsSelected;
            _ = Input.CompositionString;
            _ = Input.compositionString;
            Assert.Equal(1, Calls("ime-state"));

            // A change within the frame shows on the next frame.
            m_State = Available("하", true);
            Assert.Equal("ㅎ", Input.compositionString);
            NextFrame();
            Assert.Equal("하", Input.compositionString);
            Assert.Equal(2, Calls("ime-state"));
        }

        [Fact]
        public void TheEnginesOwnCompositionFollowsTheHostWithoutWarning()
        {
            NextFrame();
            m_State = Available("zhong", true);
            Assert.Equal("zhong", Input.CompositionString);
            m_State = Unavailable;
            NextFrame();
            Assert.Equal("", Input.CompositionString);
            Assert.Empty(ImeWarnings());
        }

        [Fact]
        public void ImeCompositionModeBecomesTheWindowsRequest()
        {
            NextFrame();
            Assert.Equal(IMECompositionMode.Auto, Input.imeCompositionMode);
            Input.imeCompositionMode = IMECompositionMode.On;
            Input.imeCompositionMode = IMECompositionMode.On;
            Input.imeCompositionMode = IMECompositionMode.Off;
            Input.imeCompositionMode = IMECompositionMode.On;
            // Auto: no text field selection is seen, so the input method goes off (Unbound's
            // choice, unmeasured).
            Input.imeCompositionMode = IMECompositionMode.Auto;
            Assert.Equal(IMECompositionMode.Auto, Input.imeCompositionMode);
            Assert.Equal(new List<string>
            {
                "{\"enabled\":true,\"position\":[0,0]}",
                "{\"enabled\":false,\"position\":[0,0]}",
                "{\"enabled\":true,\"position\":[0,0]}",
                "{\"enabled\":false,\"position\":[0,0]}",
            }, Requests());
            Assert.Empty(ImeWarnings());
        }

        [Fact]
        public void CompositionCursorPosBecomesTheImePosition()
        {
            NextFrame();
            Input.imeCompositionMode = IMECompositionMode.On;
            Input.compositionCursorPos = new Vector2(12.5f, 40f);
            Input.compositionCursorPos = new Vector2(12.5f, 40f);
            Assert.Equal(new Vector2(12.5f, 40f), Input.compositionCursorPos);
            // No flip: the value goes as given (the coordinate space is undocumented).
            Input.compositionCursorPos = new Vector2(-3f, 2048f);
            Assert.Equal(new List<string>
            {
                "{\"enabled\":true,\"position\":[0,0]}",
                "{\"enabled\":true,\"position\":[12.5,40]}",
                "{\"enabled\":true,\"position\":[-3,2048]}",
            }, Requests());
        }

        [Fact]
        public void WithoutAWindowTheAnswersStayEmptyWithOneWarning()
        {
            m_State = Unavailable;
            for (int frame = 0; frame < 3; frame++)
            {
                NextFrame();
                Assert.Equal("", Input.compositionString);
                Assert.False(Input.imeIsSelected);
                Input.imeCompositionMode = frame % 2 == 0 ? IMECompositionMode.On : IMECompositionMode.Off;
                Input.compositionCursorPos = new Vector2(frame, frame);
            }
            var warnings = ImeWarnings();
            Assert.Single(warnings);
            Assert.Contains("IME input is not available", warnings[0]);
        }

        [Fact]
        public void AFailingHostFallsBackWithOneWarningAndIsNotAskedAgain()
        {
            Input.ImeHost = (method, request) =>
            {
                m_Calls.Add((method, request));
                throw new InvalidOperationException("the native side is not connected");
            };
            NextFrame();
            Assert.Equal("", Input.compositionString);
            Assert.False(Input.imeIsSelected);
            NextFrame();
            Assert.Equal("", Input.compositionString);
            Input.imeCompositionMode = IMECompositionMode.On;
            Assert.Single(m_Calls);
            var warnings = ImeWarnings();
            Assert.Single(warnings);
            Assert.Contains("not connected", warnings[0]);
        }

        [Fact]
        public void AutoModeFollowsTextFieldInputWhileOnAndOffOverrideIt()
        {
            NextFrame();
            Assert.Equal(IMECompositionMode.Auto, Input.imeCompositionMode);
            Assert.False(GUIUtility.textFieldInput);

            GUIUtility.textFieldInput = true;
            Assert.True(GUIUtility.textFieldInput);
            GUIUtility.textFieldInput = false;
            Assert.False(GUIUtility.textFieldInput);

            // On keeps IME enabled even when textFieldInput clears.
            Input.imeCompositionMode = IMECompositionMode.On;
            GUIUtility.textFieldInput = true;
            GUIUtility.textFieldInput = false;

            // Off keeps IME disabled even when textFieldInput is set.
            Input.imeCompositionMode = IMECompositionMode.Off;
            GUIUtility.textFieldInput = true;

            // Returning to Auto while textFieldInput is true enables IME immediately.
            Input.imeCompositionMode = IMECompositionMode.Auto;
            Assert.Equal(new List<string>
            {
                "{\"enabled\":true,\"position\":[0,0]}",
                "{\"enabled\":false,\"position\":[0,0]}",
                "{\"enabled\":true,\"position\":[0,0]}",
                "{\"enabled\":false,\"position\":[0,0]}",
                "{\"enabled\":true,\"position\":[0,0]}",
            }, Requests());
            Assert.Empty(ImeWarnings());
        }

        [Fact]
        public void FocusedImguiTextFieldDoesNotChurnImeRequestsAcrossFrames()
        {
            NextFrame();
            m_State = Available("", true);
            var rect = new Rect(40, 60, 240, 30);
            int id = 4243;
            var content = new GUIContent("hello");
            var style = new GUIStyle();

            GUIClip.Begin(new Rect(0, 0, 640, 360));
            try
            {
                GUIUtility.keyboardControl = id;
                Event.current = new Event { type = EventType.Repaint };
                GUI.DoTextField(rect, id, content, false, -1, style);
                int countAfterFirstFrame = Requests().Count;
                Assert.True(GUIUtility.textFieldInput);

                // Subsequent Repaint frames while still focused must send zero additional requests.
                for (int i = 0; i < 3; i++)
                {
                    NextFrame();
                    Event.current = new Event { type = EventType.Repaint };
                    GUI.DoTextField(rect, id, content, false, -1, style);
                }
                Assert.Equal(countAfterFirstFrame, Requests().Count);

                // Blurring clears textFieldInput and sends one disable request.
                GUIUtility.keyboardControl = 0;
                Assert.False(GUIUtility.textFieldInput);
                Assert.Equal(countAfterFirstFrame + 1, Requests().Count);
                Assert.Contains("\"enabled\":false", Requests()[^1]);
            }
            finally
            {
                GUIUtility.keyboardControl = 0;
                Event.current = null;
                GUIClip.End();
            }
        }

        [Fact]
        public void ImguiTextFieldIntegratesWithImeUnderAutoMode()
        {
            NextFrame();
            m_State = Available("", true);
            var rect = new Rect(40, 60, 240, 30);
            int id = 4242;
            var content = new GUIContent("hello");
            var font = new Font();
            font.characterInfo = new[] { new CharacterInfo { index = 'か', advance = 12 } };
            var style = new GUIStyle { font = font };

            GUIClip.Begin(new Rect(0, 0, 640, 360));
            try
            {
                GUIUtility.keyboardControl = id;
                Event.current = new Event { type = EventType.Repaint };
                GUI.DoTextField(rect, id, content, false, -1, style);
                Assert.True(GUIUtility.textFieldInput);
                Assert.Equal(IMECompositionMode.Auto, Input.imeCompositionMode);
                Assert.True(Input.compositionCursorPos.x >= rect.x && Input.compositionCursorPos.y >= rect.y);

                var editor = (TextEditor)GUIUtility.GetStateObject(typeof(TextEditor), id);
                editor.cursorIndex = 1;
                editor.selectIndex = 4;

                // Composition start arrives with a zero-character KeyDown and replaces the selection.
                NextFrame();
                m_State = Available("か", true);
                Event.current = new Event { type = EventType.KeyDown, keyCode = KeyCode.None, character = '\0' };
                GUI.DoTextField(rect, id, content, false, -1, style);
                Assert.Equal("ho", content.text);
                Assert.Equal(EventType.Used, Event.current.type);

                // Committed character inserts at the cursor once composition clears.
                NextFrame();
                m_State = Available("", true);
                Event.current = new Event { type = EventType.KeyDown, keyCode = KeyCode.None, character = 'か' };
                GUI.DoTextField(rect, id, content, false, -1, style);
                Assert.Equal("hかo", content.text);
            }
            finally
            {
                GUIUtility.keyboardControl = 0;
                Event.current = null;
                GUIClip.End();
            }
        }

        [Fact]
        public void MainThreadCheckAppliesToInputAndGuiUtilityImePropertiesOnMeasuredRelease()
        {
            if (!OperatingSystem.IsMacOS() && !OperatingSystem.IsLinux()) return;
            var field = typeof(Unbound.Runtime.PlayerLoopDriver).GetField(
                "s_MainThreadId", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
            var previous = field.GetValue(null);
            field.SetValue(null, Environment.CurrentManagedThreadId);
            static Exception OffThread(Action action)
            {
                Exception caught = null;
                var t = new System.Threading.Thread(() => { try { action(); } catch (Exception e) { caught = e; } });
                t.Start();
                t.Join();
                return caught;
            }

            try
            {
                using (TestRelease.Pin(TestRelease.Measured))
                {
                    Assert.IsType<UnityException>(OffThread(() => _ = Input.imeCompositionMode));
                    Assert.IsType<UnityException>(OffThread(() => Input.imeCompositionMode = IMECompositionMode.Auto));
                    Assert.IsType<UnityException>(OffThread(() => _ = Input.compositionString));
                    Assert.IsType<UnityException>(OffThread(() => _ = Input.imeIsSelected));
                    Assert.IsType<UnityException>(OffThread(() => _ = Input.compositionCursorPos));
                    Assert.IsType<UnityException>(OffThread(() => Input.compositionCursorPos = Vector2.zero));
                    Assert.IsType<UnityException>(OffThread(() => _ = GUIUtility.imeCompositionMode));
                    Assert.IsType<UnityException>(OffThread(() => GUIUtility.imeCompositionMode = IMECompositionMode.Auto));
                    Assert.IsType<UnityException>(OffThread(() => _ = GUIUtility.compositionString));
                    Assert.IsType<UnityException>(OffThread(() => _ = GUIUtility.compositionCursorPos));
                    Assert.IsType<UnityException>(OffThread(() => GUIUtility.compositionCursorPos = Vector2.zero));
                    Assert.IsType<UnityException>(OffThread(() => _ = GUIUtility.textFieldInput));
                    Assert.IsType<UnityException>(OffThread(() => GUIUtility.textFieldInput = false));
                }
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    Assert.Null(OffThread(() => _ = Input.imeCompositionMode));
                    Assert.Null(OffThread(() => _ = Input.compositionCursorPos));
                    Assert.Null(OffThread(() => _ = GUIUtility.textFieldInput));
                }
            }
            finally
            {
                field.SetValue(null, previous);
            }
        }

        [Fact]
        public unsafe void NativeInputRejectsImeCommandsOnMeasuredLinuxRelease()
        {
            if (!OperatingSystem.IsLinux()) return;
            using (TestRelease.Pin(TestRelease.Measured))
            {
                bool prevEnabled = Unbound.Runtime.NativeInput.Enabled;
                Unbound.Runtime.NativeInput.Enabled = true;
                try
                {
                    NextFrame();
                    m_State = Available("", false);
                    byte enableFlag = 1;
                    Assert.Equal(-1L, Unbound.Runtime.NativeInput.DeviceCommand(
                        Unbound.Runtime.NativeInput.KeyboardId, 0x494D454D, (IntPtr)(&enableFlag), 1));
                    Assert.False(GUIUtility.textFieldInput);
                    Assert.Equal(IMECompositionMode.Auto, Input.imeCompositionMode);

                    Vector2 pos = new Vector2(77.5f, 88.25f);
                    Assert.Equal(-1L, Unbound.Runtime.NativeInput.DeviceCommand(
                        Unbound.Runtime.NativeInput.KeyboardId, 0x494D4550, (IntPtr)(&pos), sizeof(Vector2)));
                    Assert.Equal(Vector2.zero, Input.compositionCursorPos);
                    Assert.Empty(ImeWarnings());
                }
                finally
                {
                    Unbound.Runtime.NativeInput.Enabled = prevEnabled;
                }
            }
        }

        [Fact]
        public void ImguiRepaintClearsTextFieldInputWhenHiddenWithoutChurningRequests()
        {
            NextFrame();
            m_State = Available("", false);
            var rect = new Rect(40, 60, 240, 30);
            int id = 4244;
            var content = new GUIContent("hello");
            var style = new GUIStyle();

            GUIClip.Begin(new Rect(0, 0, 640, 360));
            try
            {
                // Unmeasured release families (and macOS, which preserves Keyboard.SetIMEEnabled
                // across frames) must leave GUIUtility.textFieldInput untouched across Repaint.
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    GUIUtility.textFieldInput = true;
                    Input.BeginImguiRepaint();
                    Input.EndImguiRepaint();
                    Assert.True(GUIUtility.textFieldInput);
                    GUIUtility.textFieldInput = false;
                }

                if (!OperatingSystem.IsLinux())
                {
                    using (TestRelease.Pin(TestRelease.Measured))
                    {
                        GUIUtility.textFieldInput = true;
                        Input.BeginImguiRepaint();
                        Input.EndImguiRepaint();
                        Assert.True(GUIUtility.textFieldInput);
                        GUIUtility.textFieldInput = false;
                    }
                    return;
                }

                using (TestRelease.Pin(TestRelease.Measured))
                {
                    // Empty Repaint while textFieldInput is already false sends zero requests.
                    int beforeEmpty = Requests().Count;
                    Input.BeginImguiRepaint();
                    Input.EndImguiRepaint();
                    Assert.False(GUIUtility.textFieldInput);
                    Assert.Equal(beforeEmpty, Requests().Count);

                    GUIUtility.keyboardControl = id;
                    // First Repaint with focused TextField: sends one enable request.
                    Input.BeginImguiRepaint();
                    Event.current = new Event { type = EventType.Repaint };
                    GUI.DoTextField(rect, id, content, false, -1, style);
                    Input.EndImguiRepaint();
                    Assert.True(GUIUtility.textFieldInput);
                    int afterFirst = Requests().Count;
                    Assert.Contains("\"enabled\":true", Requests()[^1]);

                    // Steady-state Repaint frames while focused: zero additional requests.
                    for (int i = 0; i < 3; i++)
                    {
                        NextFrame();
                        Input.BeginImguiRepaint();
                        Event.current = new Event { type = EventType.Repaint };
                        GUI.DoTextField(rect, id, content, false, -1, style);
                        Input.EndImguiRepaint();
                        Assert.True(GUIUtility.textFieldInput);
                    }
                    Assert.Equal(afterFirst, Requests().Count);

                    // Repaint where TextField is hidden without changing keyboardControl:
                    // textFieldInput clears to false and sends one disable request.
                    NextFrame();
                    Input.BeginImguiRepaint();
                    Input.EndImguiRepaint();
                    Assert.False(GUIUtility.textFieldInput);
                    Assert.Equal(afterFirst + 1, Requests().Count);
                    Assert.Contains("\"enabled\":false", Requests()[^1]);
                }
            }
            finally
            {
                GUIUtility.keyboardControl = 0;
                Event.current = null;
                GUIClip.End();
            }
        }

        [Fact]
        public unsafe void NativeInputHandlesImeCommandsOnMeasuredMacOsRelease()
        {
            if (!OperatingSystem.IsMacOS()) return;
            using (TestRelease.Pin("6000.0.71f1"))
            {
                bool prevEnabled = Unbound.Runtime.NativeInput.Enabled;
                Unbound.Runtime.NativeInput.Enabled = true;
                try
                {
                    // Without an attached windowed IME backend (headless/batchmode), IMEM/IMEP fail.
                    NextFrame();
                    m_State = "{\"available\":false,\"silent\":true,\"composition\":\"\",\"cursor\":null,\"selected\":false}";
                    byte enableFlag = 1;
                    Assert.Equal(-1L, Unbound.Runtime.NativeInput.DeviceCommand(
                        Unbound.Runtime.NativeInput.KeyboardId, 0x494D454D, (IntPtr)(&enableFlag), 1));
                    Vector2 pos = new Vector2(77.5f, 88.25f);
                    Assert.Equal(-1L, Unbound.Runtime.NativeInput.DeviceCommand(
                        Unbound.Runtime.NativeInput.KeyboardId, 0x494D4550, (IntPtr)(&pos), sizeof(Vector2)));
                    Assert.Equal("", Input.compositionString);
                    Assert.False(Input.imeIsSelected);
                    Assert.Empty(ImeWarnings());

                    // With an attached macOS windowed IME backend, IMEM/IMEP succeed and return 1.
                    NextFrame();
                    m_State = Available("", false);
                    long r1 = Unbound.Runtime.NativeInput.DeviceCommand(
                        Unbound.Runtime.NativeInput.KeyboardId, 0x494D454D, (IntPtr)(&enableFlag), 1);
                    Assert.Equal(1L, r1);
                    Assert.True(GUIUtility.textFieldInput);
                    Assert.Equal(IMECompositionMode.Auto, Input.imeCompositionMode);

                    enableFlag = 0;
                    long r2 = Unbound.Runtime.NativeInput.DeviceCommand(
                        Unbound.Runtime.NativeInput.KeyboardId, 0x494D454D, (IntPtr)(&enableFlag), 1);
                    Assert.Equal(1L, r2);
                    Assert.False(GUIUtility.textFieldInput);

                    long r3 = Unbound.Runtime.NativeInput.DeviceCommand(
                        Unbound.Runtime.NativeInput.KeyboardId, 0x494D4550, (IntPtr)(&pos), sizeof(Vector2));
                    Assert.Equal(1L, r3);
                    Assert.Equal(pos, Input.compositionCursorPos);
                }
                finally
                {
                    Unbound.Runtime.NativeInput.Enabled = prevEnabled;
                }
            }
        }

        [Fact]
        public unsafe void UnmappedPhysicalKeyDoesNotEmitSpuriousImguiKeyDownWhileImeCompositionSentinelDoes()
        {
            var unmapped = new[]
            {
                new Unbound.Runtime.KeyEvent { Key = 0, Pressed = 1, TextStart = 0, TextLength = 0 },
            };
            var composition = new[]
            {
                new Unbound.Runtime.KeyEvent { Key = -3, Pressed = 1, TextStart = 0, TextLength = 0 },
            };
            fixed (Unbound.Runtime.KeyEvent* unmappedPtr = unmapped)
            fixed (Unbound.Runtime.KeyEvent* compPtr = composition)
            {
                var unmappedFrame = new Unbound.Runtime.FrameInput
                {
                    ScreenWidth = 640,
                    ScreenHeight = 360,
                    KeyEvents = unmappedPtr,
                    KeyEventCount = 1,
                };
                var compFrame = new Unbound.Runtime.FrameInput
                {
                    ScreenWidth = 640,
                    ScreenHeight = 360,
                    KeyEvents = compPtr,
                    KeyEventCount = 1,
                };
                using (TestRelease.Pin(TestRelease.Measured))
                {
                    Input.BeginFrame(&unmappedFrame);
                    Assert.DoesNotContain(Unbound.Runtime.GuiEvents.Frame, e => e.type == EventType.KeyDown);

                    Input.BeginFrame(&compFrame);
                    if (OperatingSystem.IsMacOS())
                    {
                        var kd = Assert.Single(Unbound.Runtime.GuiEvents.Frame, e => e.type == EventType.KeyDown);
                        Assert.Equal(KeyCode.None, kd.keyCode);
                        Assert.Equal('\0', kd.character);
                    }
                    else
                    {
                        Assert.DoesNotContain(Unbound.Runtime.GuiEvents.Frame, e => e.type == EventType.KeyDown);
                    }
                }
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    Input.BeginFrame(&compFrame);
                    Assert.DoesNotContain(Unbound.Runtime.GuiEvents.Frame, e => e.type == EventType.KeyDown);
                }
            }
        }

        [Fact]
        public unsafe void MacImeCommitExcludesLegacyInputStringWhileKeepingImguiEvents()
        {
            if (!OperatingSystem.IsMacOS()) return;
            byte[] utf8 = System.Text.Encoding.UTF8.GetBytes("a漢字b");
            int cjkStart = 1;
            int cjkLen = System.Text.Encoding.UTF8.GetByteCount("漢字");
            int bStart = cjkStart + cjkLen;
            var events = new[]
            {
                new Unbound.Runtime.KeyEvent { Key = (int)KeyCode.A, Pressed = 1, TextStart = 0, TextLength = 1 },
                new Unbound.Runtime.KeyEvent { Key = -2, Pressed = 1, TextStart = cjkStart, TextLength = cjkLen },
                new Unbound.Runtime.KeyEvent { Key = (int)KeyCode.B, Pressed = 1, TextStart = bStart, TextLength = 1 },
            };
            using (TestRelease.Pin(TestRelease.Measured))
            {
                fixed (byte* textPtr = utf8)
                fixed (Unbound.Runtime.KeyEvent* eventPtr = events)
                {
                    var frame = new Unbound.Runtime.FrameInput
                    {
                        ScreenWidth = 640,
                        ScreenHeight = 360,
                        Text = textPtr,
                        TextLength = utf8.Length,
                        KeyEvents = eventPtr,
                        KeyEventCount = events.Length,
                    };
                    // Under a plain keyboard layout (selected=false), IME insertText commits stay out of inputString.
                    NextFrame();
                    m_State = Available("", false);
                    Input.BeginFrame(&frame);
                    Assert.Equal("ab", Input.inputString);
                    var chars = new List<char>();
                    foreach (var e in Unbound.Runtime.GuiEvents.Frame)
                        if (e.type == EventType.KeyDown && e.character != '\0') chars.Add(e.character);
                    Assert.Equal(new[] { 'a', '漢', '字', 'b' }, chars);

                    // Under an active IME input source (selected=true), IME insertText commits populate inputString.
                    NextFrame();
                    m_State = Available("", true);
                    Input.BeginFrame(&frame);
                    Assert.Equal("a漢字b", Input.inputString);
                }
            }
        }

        [Fact]
        public unsafe void LinuxDeadKeyOverrideReplacesLegacyInputStringWhileKeepingImguiComposed()
        {
            if (!OperatingSystem.IsLinux()) return;
            byte[] utf8 = System.Text.Encoding.UTF8.GetBytes("aéez");
            int composedStart = 1;
            int composedLen = System.Text.Encoding.UTF8.GetByteCount("é");
            int rawStart = composedStart + composedLen;
            int rawLen = 1;
            int zStart = rawStart + rawLen;
            var events = new[]
            {
                new Unbound.Runtime.KeyEvent { Key = (int)KeyCode.A, Pressed = 1, TextStart = 0, TextLength = 1 },
                new Unbound.Runtime.KeyEvent { Key = (int)KeyCode.E, Pressed = 1, TextStart = composedStart, TextLength = composedLen },
                new Unbound.Runtime.KeyEvent { Key = -4, Pressed = 1, TextStart = rawStart, TextLength = rawLen },
                new Unbound.Runtime.KeyEvent { Key = (int)KeyCode.Z, Pressed = 1, TextStart = zStart, TextLength = 1 },
            };
            fixed (byte* textPtr = utf8)
            fixed (Unbound.Runtime.KeyEvent* eventPtr = events)
            {
                var frame = new Unbound.Runtime.FrameInput
                {
                    ScreenWidth = 640,
                    ScreenHeight = 360,
                    Text = textPtr,
                    TextLength = utf8.Length,
                    KeyEvents = eventPtr,
                    KeyEventCount = events.Length,
                };
                using (TestRelease.Pin(TestRelease.Measured))
                {
                    NextFrame();
                    Input.BeginFrame(&frame);
                    Assert.Equal("aez", Input.inputString);
                    var chars = new List<char>();
                    foreach (var e in Unbound.Runtime.GuiEvents.Frame)
                        if (e.type == EventType.KeyDown && e.character != '\0') chars.Add(e.character);
                    Assert.Equal(new[] { 'a', 'é', 'z' }, chars);
                }
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    NextFrame();
                    Input.BeginFrame(&frame);
                    Assert.Equal("aéz", Input.inputString);
                }
            }
        }

        /// <summary>Records every report other than a plain log and forwards each call unchanged.</summary>
        sealed class CaptureHandler : ILogHandler
        {
            readonly ILogHandler m_Inner;
            readonly List<string> m_Reports;

            internal CaptureHandler(ILogHandler inner, List<string> reports)
            {
                m_Inner = inner;
                m_Reports = reports;
            }

            public void LogFormat(LogType type, Object context, string format, params object[] args)
            {
                if (type != LogType.Log)
                {
                    string message = args == null || args.Length == 0 ? format
                        : string.Format(System.Globalization.CultureInfo.InvariantCulture, format, args);
                    m_Reports.Add($"{type}: {message}");
                }
                m_Inner.LogFormat(type, context, format, args);
            }

            public void LogException(Exception exception, Object context)
            {
                if (exception != null) m_Reports.Add($"Exception: {exception}");
                m_Inner.LogException(exception, context);
            }
        }
    }
}

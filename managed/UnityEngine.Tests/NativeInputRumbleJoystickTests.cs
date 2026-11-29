using System;
using System.Buffers.Binary;
using System.Collections.Generic;
using System.Text.Json;
using Unbound.Runtime;
using UnityEngineInternal.Input;
using Xunit;

namespace UnityEngine.Tests
{
    public unsafe class NativeInputRumbleJoystickTests
    {
        const int DualMotorRumble = 0x524D424C; // 'RMBL'
        const int LinuxJoystickFormat = 0x4C4A4F59; // 'LJOY'
        const int StateEventType = 0x53544154; // 'STAT'
        const int DeviceRemoveEventType = 0x4452454D; // 'DREM'

        static long SendRumble(int deviceId, float low, float high, int code = DualMotorRumble, int size = 8)
        {
            var payload = stackalloc float[4];
            payload[0] = low;
            payload[1] = high;
            return NativeInputSystem.IOCTL(deviceId, code, (IntPtr)payload, size);
        }

        static Gamepads.Device MakePad(int sdlId) => new Gamepads.Device
        {
            Id = sdlId,
            Name = "X360 Controller",
            Manufacturer = "Microsoft Corp.",
            Version = 272,
            IsGamepad = true,
            Axes = new short[6],
            Buttons = new bool[11],
            Hats = new byte[1],
            PadAxes = new short[6],
        };

        static Gamepads.Device MakeStick(int sdlId) => new Gamepads.Device
        {
            Id = sdlId,
            Name = "Probe Flight Stick",
            Manufacturer = "Brain Actuated Technologies",
            Version = 272,
            IsGamepad = false,
            Buttons = new bool[10],
            Axes = new short[7],
            Hats = new byte[2],
            ButtonUsages = new[] { 1, 2, 3, 4, 5, 6, 7, 8, 17, 19 },
            AxisUsages = new[] { 1, 2, 3, 4, 5, 6, 7 },
        };

        static void WithCleanPads(Action body)
        {
            var prevEnabled = NativeInput.Enabled;
            var prevDiscovery = NativeInput.HasDiscoveryCallback;
            var prevRumble = NativeInput.RequestRumble;
            var prevOnDiscovered = NativeInputSystem.onDeviceDiscovered;
            var prevOnUpdate = NativeInputSystem.onUpdate;
            static void DrainPending()
            {
                NativeInputSystem.onUpdate = (_, bufferPtr) => *(NativeInputEventBuffer*)bufferPtr = default;
                NativeInput.Update(NativeInputUpdateType.Dynamic);
            }

            Gamepads.Attached.Clear();
            Gamepads.Added.Clear();
            Gamepads.Removed.Clear();
            NativeInput.ResetPads();
            NativeInput.ResetForDomainReload();
            DrainPending();
            try
            {
                body();
            }
            finally
            {
                NativeInput.ResetPads();
                NativeInput.ResetForDomainReload();
                Gamepads.Attached.Clear();
                Gamepads.Added.Clear();
                Gamepads.Removed.Clear();
                DrainPending();
                NativeInputSystem.onDeviceDiscovered = prevOnDiscovered;
                NativeInputSystem.onUpdate = prevOnUpdate;
                NativeInput.RequestRumble = prevRumble;
                NativeInput.HasDiscoveryCallback = prevDiscovery;
                NativeInput.Enabled = prevEnabled;
            }
        }

        [Fact]
        public void DualMotorRumbleForwardsToMappedGamepadAndRejectsInvalidCalls()
        {
            if (!OperatingSystem.IsLinux()) return;

            WithCleanPads(() =>
            {
                using var measured = TestRelease.Pin("6000.0.71f1");
                var calls = new List<(int SdlId, float Low, float High)>();
                bool accept = true;
                int padDeviceId = -1;
                NativeInput.Enabled = true;
                NativeInput.HasDiscoveryCallback = true;
                NativeInput.RequestRumble = (id, low, high) =>
                {
                    calls.Add((id, low, high));
                    return accept;
                };
                NativeInputSystem.onDeviceDiscovered = (deviceId, json) =>
                {
                    if (json.Contains("\"Gamepad\"")) padDeviceId = deviceId;
                };
                NativeInputSystem.onUpdate = (_, _) => { };

                var pad = MakePad(42);
                Gamepads.Attached.Add(pad);
                Gamepads.Added.Add(pad);
                NativeInput.GamepadEvents(0.1);
                Gamepads.Added.Clear();
                NativeInput.Update(NativeInputUpdateType.Dynamic);

                Assert.True(padDeviceId > NativeInput.KeyboardId);
                Assert.Equal(1, SendRumble(padDeviceId, 0.1f, 0.3f));
                Assert.Single(calls);
                Assert.Equal((42, 0.1f, 0.3f), calls[0]);

                // Short payload, unknown command, and non-gamepad devices fail without calling native rumble.
                Assert.Equal(-1, SendRumble(padDeviceId, 0.5f, 0.5f, size: 4));
                Assert.Equal(-1, SendRumble(padDeviceId, 0.5f, 0.5f, code: 0x51454E42));
                Assert.Equal(-1, SendRumble(NativeInput.MouseId, 0.5f, 0.5f));
                Assert.Equal(-1, SendRumble(NativeInput.KeyboardId, 0.5f, 0.5f));
                Assert.Equal(-1, SendRumble(padDeviceId + 99, 0.5f, 0.5f));
                Assert.Single(calls);

                // Native failure (e.g. pad without haptic support) returns GenericFailure (-1).
                accept = false;
                Assert.Equal(-1, SendRumble(padDeviceId, 0.5f, 0.5f));
                Assert.Equal(2, calls.Count);

                // On an unmeasured release family, RMBL stays gated and fails without calling native rumble,
                // emitting the ignored diagnostic only when a reported SDL gamepad matches deviceId.
                accept = true;
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    Stubs.Forget("NativeInput.DualMotorRumble");
                    var unknownLogs = CaptureLogs(() => Assert.Equal(-1, SendRumble(9999, 0.5f, 0.5f)));
                    Assert.DoesNotContain(unknownLogs, l => l.Contains("NativeInput.DualMotorRumble"));

                    var padLogs = CaptureLogs(() => Assert.Equal(-1, SendRumble(padDeviceId, 0.5f, 0.5f)));
                    Assert.Contains(padLogs, l => l.Contains("NativeInput.DualMotorRumble"));
                    Assert.Equal(2, calls.Count);
                }

                // After unplug, commands against the old device id fail without calling native rumble.
                Gamepads.Attached.Clear();
                Gamepads.Removed.Add(42);
                NativeInput.GamepadEvents(0.2);
                Gamepads.Removed.Clear();
                Assert.Equal(-1, SendRumble(padDeviceId, 0.5f, 0.5f));
                Assert.Equal(2, calls.Count);
            });
        }

        [Fact]
        public void LinuxJoystickDescriptionAndLjoyStateMatchMeasuredLayout()
        {
            var stick = MakeStick(7);
            var json = NativeInput.JoystickDescription(stick);
            using var doc = JsonDocument.Parse(json);
            var root = doc.RootElement;
            Assert.Equal("Linux", root.GetProperty("interface").GetString());
            Assert.Equal("Joystick", root.GetProperty("type").GetString());
            Assert.Equal("Probe Flight Stick", root.GetProperty("product").GetString());
            Assert.Equal("Brain Actuated Technologies", root.GetProperty("manufacturer").GetString());
            Assert.Equal("272", root.GetProperty("version").GetString());

            using var caps = JsonDocument.Parse(root.GetProperty("capabilities").GetString());
            var controls = caps.RootElement.GetProperty("controls");
            Assert.Equal(10 + 7 + 4, controls.GetArrayLength());
            // First button (offset 0, bit 0, usageHint 1) and 10th button (offset 1, bit 1, usageHint 19).
            Assert.Equal(0, controls[0].GetProperty("offset").GetInt32());
            Assert.Equal(0, controls[0].GetProperty("bit").GetInt32());
            Assert.Equal(1, controls[0].GetProperty("usageHint").GetInt32());
            Assert.Equal(1, controls[9].GetProperty("offset").GetInt32());
            Assert.Equal(1, controls[9].GetProperty("bit").GetInt32());
            Assert.Equal(19, controls[9].GetProperty("usageHint").GetInt32());
            // First axis starts 4-byte aligned at offset 4.
            Assert.Equal(4, controls[10].GetProperty("offset").GetInt32());
            Assert.Equal(1, controls[10].GetProperty("featureType").GetInt32());
            Assert.Equal(1, controls[10].GetProperty("usageHint").GetInt32());
            // Hats follow axes at offsets 32, 36, 40, 44 with measured 12+h / 13+h hints.
            Assert.Equal(32, controls[17].GetProperty("offset").GetInt32());
            Assert.Equal(12, controls[17].GetProperty("usageHint").GetInt32());
            Assert.Equal(36, controls[18].GetProperty("offset").GetInt32());
            Assert.Equal(13, controls[18].GetProperty("usageHint").GetInt32());
            Assert.Equal(40, controls[19].GetProperty("offset").GetInt32());
            Assert.Equal(13, controls[19].GetProperty("usageHint").GetInt32());
            Assert.Equal(44, controls[20].GetProperty("offset").GetInt32());
            Assert.Equal(14, controls[20].GetProperty("usageHint").GetInt32());

            Assert.Equal(48, NativeInput.LinuxJoystickStateSize(stick));
            stick.Buttons[0] = true;
            stick.Buttons[7] = true;
            stick.Buttons[8] = true;
            stick.Buttons[9] = true;
            stick.Axes[0] = 32767;
            stick.Axes[1] = -32768;
            stick.Axes[6] = 32767;
            stick.Hats[0] = 1 | 2; // UP | RIGHT -> x=+1, y=-1
            stick.Hats[1] = 4 | 8; // DOWN | LEFT -> x=-1, y=+1
            var state = new byte[48];
            NativeInput.WriteLinuxJoystickState(stick, state);
            Assert.Equal(897, BinaryPrimitives.ReadInt32LittleEndian(state.AsSpan(0, 4)));
            Assert.Equal(32767, BinaryPrimitives.ReadInt32LittleEndian(state.AsSpan(4, 4)));
            Assert.Equal(-32768, BinaryPrimitives.ReadInt32LittleEndian(state.AsSpan(8, 4)));
            Assert.Equal(32767, BinaryPrimitives.ReadInt32LittleEndian(state.AsSpan(28, 4)));
            Assert.Equal(1, BinaryPrimitives.ReadInt32LittleEndian(state.AsSpan(32, 4)));
            Assert.Equal(-1, BinaryPrimitives.ReadInt32LittleEndian(state.AsSpan(36, 4)));
            Assert.Equal(-1, BinaryPrimitives.ReadInt32LittleEndian(state.AsSpan(40, 4)));
            Assert.Equal(1, BinaryPrimitives.ReadInt32LittleEndian(state.AsSpan(44, 4)));
        }

        [Fact]
        public void UnmappedJoystickReportsOnlyOnMeasuredLinuxFamilyAndEmitsLjoyEvents()
        {
            if (!OperatingSystem.IsLinux()) return;

            WithCleanPads(() =>
            {
                using var measured = TestRelease.Pin("6000.0.71f1");
                int stickDeviceId = -1;
                var events = new List<(int Type, int DeviceId, int Format, int FirstWord)>();
                NativeInput.Enabled = true;
                NativeInput.HasDiscoveryCallback = true;
                NativeInputSystem.onDeviceDiscovered = (deviceId, json) =>
                {
                    if (json.Contains("\"Joystick\"")) stickDeviceId = deviceId;
                };
                NativeInputSystem.onUpdate = (_, bufferPtr) =>
                {
                    var buffer = *(NativeInputEventBuffer*)bufferPtr;
                    byte* p = (byte*)buffer.eventBuffer;
                    for (int i = 0; i < buffer.eventCount; i++)
                    {
                        var hdr = (NativeInputEvent*)p;
                        int fmt = hdr->sizeInBytes >= 24 ? *(int*)(p + 20) : 0;
                        int w0 = hdr->sizeInBytes >= 28 ? *(int*)(p + 24) : 0;
                        events.Add(((int)hdr->type, hdr->deviceId, fmt, w0));
                        p += (hdr->sizeInBytes + 3) & ~3;
                    }
                    *(NativeInputEventBuffer*)bufferPtr = default;
                };

                var stick = MakeStick(9);
                Gamepads.Attached.Add(stick);
                Gamepads.Added.Add(stick);
                NativeInput.GamepadEvents(0.1);
                Gamepads.Added.Clear();
                NativeInput.Update(NativeInputUpdateType.Dynamic);

                Assert.True(stickDeviceId > NativeInput.KeyboardId);
                Assert.Empty(events); // At rest, no spurious state event.
                // Unmapped joysticks do not answer gamepad rumble commands.
                Assert.Equal(-1, SendRumble(stickDeviceId, 0.5f, 0.5f));

                stick.Buttons[0] = true;
                NativeInput.GamepadEvents(0.2);
                NativeInput.Update(NativeInputUpdateType.Dynamic);
                Assert.Single(events);
                Assert.Equal((StateEventType, stickDeviceId, LinuxJoystickFormat, 1), events[0]);

                // Unchanged state does not emit duplicate events.
                events.Clear();
                NativeInput.GamepadEvents(0.3);
                NativeInput.Update(NativeInputUpdateType.Dynamic);
                Assert.Empty(events);

                // Unplug queues DREM.
                Gamepads.Attached.Clear();
                Gamepads.Removed.Add(9);
                NativeInput.GamepadEvents(0.4);
                Gamepads.Removed.Clear();
                NativeInput.Update(NativeInputUpdateType.Dynamic);
                Assert.Single(events);
                Assert.Equal((DeviceRemoveEventType, stickDeviceId, 0, 0), events[0]);
            });

            // On an unmeasured release family, unmapped joysticks stay unreported.
            WithCleanPads(() =>
            {
                using var unmeasured = TestRelease.Pin(TestRelease.Unmeasured);
                int stickDeviceId = -1;
                NativeInput.Enabled = true;
                NativeInput.HasDiscoveryCallback = true;
                NativeInputSystem.onDeviceDiscovered = (deviceId, json) =>
                {
                    if (json.Contains("\"Joystick\"")) stickDeviceId = deviceId;
                };
                NativeInputSystem.onUpdate = (_, _) => { };

                var stick = MakeStick(10);
                Gamepads.Attached.Add(stick);
                Gamepads.Added.Add(stick);
                var logs = CaptureLogs(() =>
                {
                    NativeInput.GamepadEvents(0.1);
                    Gamepads.Added.Clear();
                    NativeInput.Update(NativeInputUpdateType.Dynamic);
                });

                Assert.Equal(-1, stickDeviceId);
                Assert.Contains(logs, l => l.Contains("joystick") && l.Contains("not reported"));
            });
        }

        sealed class ListLogHandler : ILogHandler
        {
            public readonly List<string> Lines = new List<string>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Lines.Add(args == null || args.Length == 0 ? format : string.Format(format, args));
            public void LogException(Exception exception, Object context) => Lines.Add(exception.ToString());
        }

        static List<string> CaptureLogs(Action action)
        {
            var prev = Debug.unityLogger.logHandler;
            var capture = new ListLogHandler();
            Debug.unityLogger.logHandler = capture;
            try { action(); }
            finally { Debug.unityLogger.logHandler = prev; }
            return capture.Lines;
        }

        [Fact]
        public void ResetForDomainReloadReReportsWindowAndAttachedSdlDevices()
        {
            WithCleanPads(() =>
            {
                using var measured = TestRelease.Pin("6000.0.71f1");
                var discovered = new List<(int DeviceId, string Json)>();
                int eventCount = 0;
                NativeInput.Enabled = true;
                NativeInputSystem.onDeviceDiscovered = (id, json) => discovered.Add((id, json));
                NativeInputSystem.onUpdate = (_, bufferPtr) =>
                {
                    eventCount += ((NativeInputEventBuffer*)bufferPtr)->eventCount;
                    *(NativeInputEventBuffer*)bufferPtr = default;
                };

                var pad = MakePad(55);
                var stick = MakeStick(56);
                Gamepads.Attached.Add(pad);
                Gamepads.Added.Add(pad);
                if (OperatingSystem.IsLinux())
                {
                    Gamepads.Attached.Add(stick);
                    Gamepads.Added.Add(stick);
                }
                NativeInput.GamepadEvents(0.1);
                Gamepads.Added.Clear();
                NativeInput.Update(NativeInputUpdateType.Dynamic);
                Assert.Contains(discovered, d => d.DeviceId == NativeInput.MouseId);
                Assert.Contains(discovered, d => d.DeviceId == NativeInput.KeyboardId);
                Assert.Contains(discovered, d => d.Json.Contains("\"Gamepad\""));
                if (OperatingSystem.IsLinux())
                    Assert.Contains(discovered, d => d.Json.Contains("\"Joystick\""));

                // Queue an event in the old domain that must not leak across domain reload.
                pad.PadButtons = 1u;
                NativeInput.GamepadEvents(0.2);

                // Simulate EditStartupDomainReload.StripAllDomainDelegates clearing the private
                // backing field directly (leaving NativeInput.HasDiscoveryCallback stale).
                var field = typeof(NativeInputSystem).GetField("s_OnDeviceDiscoveredCallback",
                    System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static);
                Assert.NotNull(field);
                field.SetValue(null, null);
                Assert.True(NativeInput.HasDiscoveryCallback);

                NativeInput.ResetForDomainReload();
                Assert.False(NativeInput.HasDiscoveryCallback);

                discovered.Clear();
                eventCount = 0;
                NativeInputSystem.onDeviceDiscovered = (id, json) => discovered.Add((id, json));
                NativeInput.Update(NativeInputUpdateType.Dynamic);
                Assert.Equal(0, eventCount);
                Assert.Contains(discovered, d => d.DeviceId == NativeInput.MouseId);
                Assert.Contains(discovered, d => d.DeviceId == NativeInput.KeyboardId);
                Assert.Contains(discovered, d => d.Json.Contains("\"Gamepad\""));
                if (OperatingSystem.IsLinux())
                    Assert.Contains(discovered, d => d.Json.Contains("\"Joystick\""));
            });
        }
    }
}

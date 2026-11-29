using System;
using System.Collections.Generic;
using System.Text.Json;
using UnityEngine;

namespace Unbound.Runtime
{
    /// <summary>
    /// The gamepads and joysticks attached, as the Linux Editor reads them: through SDL, with
    /// Unity's controller database (the native side, <c>gamepads-poll</c>). Polled once per frame,
    /// before the frame's input: the legacy Input Manager reads the raw joystick (its buttons and
    /// axes in SDL's order), the Input System gets the pads SDL maps as <c>Gamepad</c>s
    /// (<see cref="NativeInput"/>). Recorded against the Editor in tests/projects/gamepad.
    /// </summary>
    internal static class Gamepads
    {
        internal sealed class Device
        {
            internal int Id;
            internal string Name, Manufacturer, Serial = "";
            internal int Vendor, Product, Version;
            internal short[] Axes = Array.Empty<short>();
            internal bool[] Buttons = Array.Empty<bool>();
            internal byte[] Hats = Array.Empty<byte>();
            /// <summary>Linux evdev usage hints for unmapped SDL joysticks (aligned with Axes and Buttons).</summary>
            internal int[] AxisUsages = Array.Empty<int>();
            internal int[] ButtonUsages = Array.Empty<int>();
            /// <summary>Whether SDL maps the device as a game controller.</summary>
            internal bool IsGamepad;
            /// <summary>The controller's buttons (SDL_GameControllerButton bits) and axes
            /// (left x, left y, right x, right y, left trigger, right trigger).</summary>
            internal uint PadButtons;
            internal short[] PadAxes = new short[6];
            internal sbyte LegacyDpadX, LegacyDpadY;
        }

        /// <summary>The attached devices, in the order SDL found them (legacy joystick numbers).</summary>
        internal static readonly List<Device> Attached = new List<Device>();
        internal static readonly List<Device> Added = new List<Device>();
        internal static readonly List<int> Removed = new List<int>();

        static bool s_Unavailable;
        /// <summary>The Unity family (<c>6000.0</c>), UTF-8: SDL gets that release's controller database.</summary>
        static byte[] s_Family;
        static byte[] s_State = new byte[1024];
        /// <summary>The attached set's generation the last description was read at; the devices are
        /// described (names, ids: <c>gamepads-poll</c>) only when it moves.</summary>
        static uint s_Generation;
        static bool s_Described;

        static byte[] EnsureFamily()
        {
            if (s_Family == null)
            {
                var family = Application.unityVersion;
                int second = family.IndexOf('.', family.IndexOf('.') + 1);
                if (second > 0) family = family.Substring(0, second);
                s_Family = System.Text.Encoding.UTF8.GetBytes(family);
            }
            return s_Family;
        }

        internal static bool Rumble(int sdlInstanceId, float low, float high)
        {
            if (s_Unavailable || !Native.IsReady) return false;
            float clampedLow = low > 0f ? MathF.Min(low, 1f) : 0f;
            float clampedHigh = high > 0f ? MathF.Min(high, 1f) : 0f;
            try
            {
                var family = System.Text.Encoding.UTF8.GetString(EnsureFamily());
                var payload = JsonSerializer.Serialize(new { family, id = sdlInstanceId, low = clampedLow, high = clampedHigh });
                using var doc = JsonDocument.Parse(Native.Call("gamepads-rumble", payload));
                return doc.RootElement.TryGetProperty("ok", out var ok) && ok.GetBoolean();
            }
            catch (Exception e)
            {
                Debug.LogWarning($"Unbound: gamepad rumble failed: {e.Message}");
                return false;
            }
        }

        internal static void Poll()
        {
            Added.Clear();
            Removed.Clear();
            if (s_Unavailable) return;
            int size;
            try
            {
                var family = EnsureFamily();
                size = Native.GamepadsState(family, s_State);
                if (size > s_State.Length)
                {
                    s_State = new byte[size * 2];
                    size = Native.GamepadsState(family, s_State);
                }
            }
            catch (Exception e)
            {
                s_Unavailable = true;
                Debug.LogWarning($"Unbound: gamepads are not read: {e.Message}");
                return;
            }
            if (size < 8 || size > s_State.Length) return; // no SDL, or the set grew again meanwhile
            uint generation = System.Buffers.Binary.BinaryPrimitives.ReadUInt32LittleEndian(s_State);
            if (s_Described && generation == s_Generation)
            {
                ReadState(s_State.AsSpan(0, size));
                return;
            }
            Describe();
        }

        /// <summary>The devices attached and detached, their names and ids, and their input.</summary>
        static void Describe()
        {
            JsonElement root;
            try
            {
                root = JsonDocument.Parse(Native.Call("gamepads-poll", JsonSerializer.Serialize(new { family = System.Text.Encoding.UTF8.GetString(s_Family) }))).RootElement;
            }
            catch (Exception e)
            {
                s_Unavailable = true;
                Debug.LogWarning($"Unbound: gamepads are not read: {e.Message}");
                return;
            }
            s_Described = true;
            s_Generation = root.GetProperty("generation").GetUInt32();
            foreach (var id in root.GetProperty("removed").EnumerateArray())
            {
                int removed = id.GetInt32();
                Attached.RemoveAll(d => d.Id == removed);
                Removed.Add(removed);
            }
            foreach (var e in root.GetProperty("devices").EnumerateArray())
            {
                int id = e.GetProperty("id").GetInt32();
                var device = Attached.Find(d => d.Id == id);
                if (device == null)
                {
                    device = new Device
                    {
                        Id = id,
                        Name = e.GetProperty("name").GetString(),
                        Manufacturer = e.GetProperty("manufacturer").GetString(),
                        Serial = e.TryGetProperty("serial", out var serial) ? serial.GetString() ?? "" : "",
                        Vendor = e.GetProperty("vendor").GetInt32(),
                        Product = e.GetProperty("product").GetInt32(),
                        Version = e.GetProperty("version").GetInt32(),
                        IsGamepad = e.TryGetProperty("padButtons", out _),
                        AxisUsages = e.TryGetProperty("axisUsages", out var axisUsages) ? Ints(axisUsages) : Array.Empty<int>(),
                        ButtonUsages = e.TryGetProperty("buttonUsages", out var buttonUsages) ? Ints(buttonUsages) : Array.Empty<int>(),
                    };
                    Attached.Add(device);
                    Added.Add(device);
                }
                device.Axes = Shorts(e.GetProperty("axes"));
                var buttons = e.GetProperty("buttons");
                if (device.Buttons.Length != buttons.GetArrayLength()) device.Buttons = new bool[buttons.GetArrayLength()];
                int b = 0;
                foreach (var v in buttons.EnumerateArray()) device.Buttons[b++] = v.GetInt32() != 0;
                var hats = e.GetProperty("hats");
                if (device.Hats.Length != hats.GetArrayLength()) device.Hats = new byte[hats.GetArrayLength()];
                int h = 0;
                foreach (var v in hats.EnumerateArray()) device.Hats[h++] = (byte)v.GetInt32();
                if (device.IsGamepad)
                {
                    device.PadButtons = e.GetProperty("padButtons").GetUInt32();
                    device.PadAxes = Shorts(e.GetProperty("padAxes"));
                    var dpad = e.GetProperty("legacyDpad");
                    device.LegacyDpadX = (sbyte)dpad[0].GetInt32();
                    device.LegacyDpadY = (sbyte)dpad[1].GetInt32();
                }
            }
        }

        /// <summary>The frame's input of the described devices (the layout of the native
        /// <c>gamepads::state</c>).</summary>
        static void ReadState(ReadOnlySpan<byte> state)
        {
            int count = System.Buffers.Binary.BinaryPrimitives.ReadInt32LittleEndian(state.Slice(4));
            int at = 8;
            static int Int(ReadOnlySpan<byte> s, ref int offset)
            {
                int v = System.Buffers.Binary.BinaryPrimitives.ReadInt32LittleEndian(s.Slice(offset));
                offset += 4;
                return v;
            }
            static short Short(ReadOnlySpan<byte> s, ref int offset)
            {
                short v = System.Buffers.Binary.BinaryPrimitives.ReadInt16LittleEndian(s.Slice(offset));
                offset += 2;
                return v;
            }
            for (int k = 0; k < count; k++)
            {
                int id = Int(state, ref at), axes = Int(state, ref at), buttons = Int(state, ref at), hats = Int(state, ref at);
                bool isPad = Int(state, ref at) != 0;
                uint padButtons = (uint)Int(state, ref at);
                Device device = null;
                foreach (var d in Attached)
                    if (d.Id == id) device = d;
                if (device != null)
                {
                    device.PadButtons = isPad ? padButtons : 0;
                    for (int i = 0; i < 6; i++) device.PadAxes[i] = Short(state, ref at);
                    device.LegacyDpadX = unchecked((sbyte)state[at++]);
                    device.LegacyDpadY = unchecked((sbyte)state[at++]);
                    if (device.Axes.Length != axes) device.Axes = new short[axes];
                    for (int i = 0; i < axes; i++) device.Axes[i] = Short(state, ref at);
                    if (device.Buttons.Length != buttons) device.Buttons = new bool[buttons];
                    for (int i = 0; i < buttons; i++) device.Buttons[i] = state[at++] != 0;
                    if (device.Hats.Length != hats) device.Hats = new byte[hats];
                    for (int i = 0; i < hats; i++) device.Hats[i] = state[at++];
                }
                else
                {
                    at += 14 + 2 * axes + buttons + hats;
                }
                at = (at + 3) & ~3;
            }
        }

        static short[] Shorts(JsonElement array)
        {
            var values = new short[array.GetArrayLength()];
            int i = 0;
            foreach (var v in array.EnumerateArray()) values[i++] = (short)v.GetInt32();
            return values;
        }

        static int[] Ints(JsonElement array)
        {
            var values = new int[array.GetArrayLength()];
            int i = 0;
            foreach (var v in array.EnumerateArray()) values[i++] = v.GetInt32();
            return values;
        }

        /// <summary>Legacy joystick <paramref name="joystick"/>'s (1-based) button.</summary>
        internal static bool Button(int joystick, int button)
        {
            if (joystick < 1 || joystick > Attached.Count) return false;
            var buttons = Attached[joystick - 1].Buttons;
            return button >= 0 && button < buttons.Length && buttons[button];
        }

        /// <summary>Legacy joystick axis: the analog axes, then hat X and Y in SDL hat order.
        /// Joystick 0 selects the joystick with the largest magnitude for the requested axis.</summary>
        internal static float Axis(int joystick, int axis)
        {
            if (axis < 0) return 0f;
            float best = 0f;
            for (int j = 0; j < Attached.Count; j++)
            {
                if (joystick != 0 && joystick != j + 1) continue;
                float v = AxisValue(Attached[j], axis);
                if (Mathf.Abs(v) > Mathf.Abs(best)) best = v;
            }
            return best;
        }

        static float AxisValue(Device device, int axis)
        {
            if (device.IsGamepad && Compat.LegacyJoystickHatAxes)
            {
                int dpad = axis - device.PadAxes.Length;
                if (dpad == 0) return device.LegacyDpadX;
                if (dpad == 1) return device.LegacyDpadY;
            }
            if (axis < device.Axes.Length)
                return Mathf.Clamp(device.Axes[axis] / 32767f, -1f, 1f);
            if (device.IsGamepad) return 0f;
            int component = axis - device.Axes.Length;
            int hat = component / 2;
            return hat < device.Hats.Length && Compat.LegacyJoystickHatAxes
                ? HatComponent(device.Hats[hat], horizontal: component % 2 == 0)
                : 0f;
        }

        static int HatComponent(byte state, bool horizontal)
        {
            // SDL_HAT_* direction flags.
            const byte up = 1, right = 2, down = 4, left = 8;
            byte positive = horizontal ? right : down;
            byte negative = horizontal ? left : up;
            return ((state & positive) != 0 ? 1 : 0) - ((state & negative) != 0 ? 1 : 0);
        }
    }
}

using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using UnityEngine;
using UnityEngine.InputSystem;
using UnityEngine.InputSystem.Controls;
using UnityEngine.InputSystem.EnhancedTouch;
using UnityEngine.InputSystem.LowLevel;
using UnityEngine.InputSystem.Utilities;

/// <summary>
/// A gamepad as the Editor sees one: a virtual Xbox 360 pad made through Linux's uinput (by this
/// script, so the same device and steps play in every engine), pressed and moved frame by frame.
/// Each frame records what the Input System reports (its devices and their descriptions, the
/// gamepad's and joystick's controls) and what legacy Input does (joystick names, joystick
/// buttons, the InputManager's joystick axes and buttons). Then touches as the Editor makes them:
/// the Input System's touch simulation, driven by mouse states this script queues, and legacy
/// Input's touch answers. Writes <c>gamepad.jsonl</c> into
/// <c>GAMEPAD_PROBE_OUT</c>, then quits.
/// </summary>
public class GamepadProbe : MonoBehaviour
{
    const int Create = 5, Destroy = 150, TouchStart = 155, TouchEnd = 180, End = 190;

    static readonly StringBuilder s_Out = new StringBuilder();
    static readonly string s_HatProbe = Environment.GetEnvironmentVariable("GAMEPAD_LEGACY_HATS");
    static readonly string s_ExtraProbe = Environment.GetEnvironmentVariable("GAMEPAD_RUMBLE_JOYSTICK");
    int m_Frame;
    int m_Fd = -1;
    int m_PadFd = -1;
    int m_StickFd = -1;
    string m_LastDevices;
    readonly object m_FfLock = new object();
    readonly List<string> m_FfEvents = new List<string>();
    volatile bool m_StopFfReader;
    System.Threading.Thread m_FfThread;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Run()
    {
        if (Environment.GetEnvironmentVariable("GAMEPAD_PROBE_OUT") == null) return;
        var go = new GameObject("GamepadProbe");
        DontDestroyOnLoad(go);
        go.AddComponent<GamepadProbe>();
    }

    // ---------------------------------------------------------------- uinput

    [DllImport("libc", SetLastError = true)] static extern int open(string path, int flags);
    [DllImport("libc", SetLastError = true)] static extern int close(int fd);
    [DllImport("libc", SetLastError = true)] static extern int ioctl(int fd, ulong request, int value);
    [DllImport("libc", SetLastError = true)] static extern int ioctl(int fd, ulong request, byte[] data);
    [DllImport("libc", SetLastError = true)] static extern IntPtr write(int fd, byte[] data, IntPtr count);
    [DllImport("libc", SetLastError = true)] static extern IntPtr read(int fd, byte[] data, IntPtr count);

    const ulong UI_SET_EVBIT = 0x40045564, UI_SET_KEYBIT = 0x40045565, UI_SET_ABSBIT = 0x40045567,
        UI_SET_FFBIT = 0x4004556b, UI_BEGIN_FF_UPLOAD = 0xc06855c8, UI_END_FF_UPLOAD = 0x406855c9,
        UI_BEGIN_FF_ERASE = 0xc00c55ca, UI_END_FF_ERASE = 0x400c55cb;
    const ulong UI_DEV_SETUP = 0x405c5503, UI_ABS_SETUP = 0x401c5504, UI_DEV_CREATE = 0x5501, UI_DEV_DESTROY = 0x5502;
    const int EV_SYN = 0, EV_KEY = 1, EV_ABS = 3, EV_FF = 21, EV_UINPUT = 257;
    const int UI_FF_UPLOAD = 1, UI_FF_ERASE = 2, FF_RUMBLE = 80;
    const int BTN_A = 0x130, BTN_B = 0x131, BTN_X = 0x133, BTN_Y = 0x134, BTN_TL = 0x136, BTN_TR = 0x137,
        BTN_SELECT = 0x13a, BTN_START = 0x13b, BTN_MODE = 0x13c, BTN_THUMBL = 0x13d, BTN_THUMBR = 0x13e;
    const int ABS_X = 0, ABS_Y = 1, ABS_Z = 2, ABS_RX = 3, ABS_RY = 4, ABS_RZ = 5,
        ABS_HAT0X = 0x10, ABS_HAT0Y = 0x11, ABS_HAT1X = 0x12, ABS_HAT1Y = 0x13;
    const int ABS_THROTTLE = 6, ABS_BRAKE = 0x0a, ABS_MISC = 0x28;
    const int BTN_TOOL_PEN = 0x140, BTN_TOOL_RUBBER = 0x141, BTN_TOUCH = 0x14a, BTN_STYLUS = 0x14b, BTN_STYLUS2 = 0x14c;
    const int ABS_PRESSURE = 0x18, ABS_TILT_X = 0x1a, ABS_TILT_Y = 0x1b;

    static readonly int[] s_Buttons = { BTN_A, BTN_B, BTN_X, BTN_Y, BTN_TL, BTN_TR, BTN_SELECT, BTN_START, BTN_MODE, BTN_THUMBL, BTN_THUMBR };
    static readonly int[] s_StickButtons = { 0x120, 0x121, 0x122 };
    // 15 buttons across two bytes, covering joystick (0x120..), gamepad (0x130..0x13e), and
    // out-of-range (0x100, 0x13f) button codes.
    static readonly int[] s_RichStickButtons = { 0x100, 0x120, 0x121, 0x122, 0x123, 0x124, 0x125, 0x126, 0x127, 0x130, 0x132, 0x13b, 0x13c, 0x13e, 0x13f };

    bool CreateRumblePad(bool haptic)
    {
        m_Fd = open("/dev/uinput", 0x802); // O_RDWR | O_NONBLOCK
        if (m_Fd < 0) return false;
        ioctl(m_Fd, UI_SET_EVBIT, EV_KEY);
        foreach (var b in s_Buttons) ioctl(m_Fd, UI_SET_KEYBIT, b);
        ioctl(m_Fd, UI_SET_EVBIT, EV_ABS);
        void Abs(int code, int min, int max, int fuzz, int flat)
        {
            ioctl(m_Fd, UI_SET_ABSBIT, code);
            var setup = new byte[28];
            BitConverter.GetBytes((ushort)code).CopyTo(setup, 0);
            BitConverter.GetBytes(min).CopyTo(setup, 8);
            BitConverter.GetBytes(max).CopyTo(setup, 12);
            BitConverter.GetBytes(fuzz).CopyTo(setup, 16);
            BitConverter.GetBytes(flat).CopyTo(setup, 20);
            ioctl(m_Fd, UI_ABS_SETUP, setup);
        }
        foreach (var a in new[] { ABS_X, ABS_Y, ABS_RX, ABS_RY }) Abs(a, -32768, 32767, 16, 128);
        Abs(ABS_Z, 0, 255, 0, 0);
        Abs(ABS_RZ, 0, 255, 0, 0);
        Abs(ABS_HAT0X, -1, 1, 0, 0);
        Abs(ABS_HAT0Y, -1, 1, 0, 0);
        if (haptic)
        {
            ioctl(m_Fd, UI_SET_EVBIT, EV_FF);
            ioctl(m_Fd, UI_SET_FFBIT, FF_RUMBLE);
        }
        var dev = new byte[92];
        BitConverter.GetBytes((ushort)0x03).CopyTo(dev, 0);
        BitConverter.GetBytes((ushort)0x045e).CopyTo(dev, 2);
        BitConverter.GetBytes((ushort)0x028e).CopyTo(dev, 4);
        BitConverter.GetBytes((ushort)0x0110).CopyTo(dev, 6);
        Encoding.ASCII.GetBytes("Microsoft X-Box 360 pad").CopyTo(dev, 8);
        if (haptic) BitConverter.GetBytes((uint)16).CopyTo(dev, 88); // ff_effects_max
        if (ioctl(m_Fd, UI_DEV_SETUP, dev) < 0) return false;
        if (ioctl(m_Fd, UI_DEV_CREATE, 0) < 0) return false;
        if (haptic) StartFfReader(m_Fd);
        return true;
    }

    void StartFfReader(int fd)
    {
        m_StopFfReader = false;
        m_FfThread = new System.Threading.Thread(() =>
        {
            var buf = new byte[24];
            var upload = new byte[104];
            var erase = new byte[12];
            while (!m_StopFfReader)
            {
                long n = (long)read(fd, buf, (IntPtr)buf.Length);
                if (n < 24)
                {
                    System.Threading.Thread.Sleep(1);
                    continue;
                }
                ushort type = BitConverter.ToUInt16(buf, 16);
                ushort code = BitConverter.ToUInt16(buf, 18);
                int value = BitConverter.ToInt32(buf, 20);
                if (type == EV_UINPUT && code == UI_FF_UPLOAD)
                {
                    Array.Clear(upload, 0, upload.Length);
                    BitConverter.GetBytes((uint)value).CopyTo(upload, 0);
                    if (ioctl(fd, UI_BEGIN_FF_UPLOAD, upload) >= 0)
                    {
                        ushort effType = BitConverter.ToUInt16(upload, 8);
                        short effId = BitConverter.ToInt16(upload, 10);
                        ushort length = BitConverter.ToUInt16(upload, 18);
                        ushort delay = BitConverter.ToUInt16(upload, 20);
                        ushort strong = BitConverter.ToUInt16(upload, 24);
                        ushort weak = BitConverter.ToUInt16(upload, 26);
                        BitConverter.GetBytes(0).CopyTo(upload, 4); // retval = 0
                        ioctl(fd, UI_END_FF_UPLOAD, upload);
                        lock (m_FfLock)
                            m_FfEvents.Add($"{{\"ev\":\"upload\",\"type\":{effType},\"id\":{effId},\"length\":{length},\"delay\":{delay},\"strong\":{strong},\"weak\":{weak}}}");
                    }
                }
                else if (type == EV_UINPUT && code == UI_FF_ERASE)
                {
                    Array.Clear(erase, 0, erase.Length);
                    BitConverter.GetBytes((uint)value).CopyTo(erase, 0);
                    if (ioctl(fd, UI_BEGIN_FF_ERASE, erase) >= 0)
                    {
                        uint effId = BitConverter.ToUInt32(erase, 8);
                        BitConverter.GetBytes(0).CopyTo(erase, 4);
                        ioctl(fd, UI_END_FF_ERASE, erase);
                        lock (m_FfLock)
                            m_FfEvents.Add($"{{\"ev\":\"erase\",\"id\":{effId}}}");
                    }
                }
                else if (type == EV_FF)
                {
                    lock (m_FfLock)
                        m_FfEvents.Add($"{{\"ev\":\"play\",\"id\":{code},\"value\":{value}}}");
                }
            }
        }) { IsBackground = true };
        m_FfThread.Start();
    }

    void StopFfReader()
    {
        if (m_FfThread == null) return;
        m_StopFfReader = true;
        m_FfThread.Join(1000);
        m_FfThread = null;
    }

    string TakeFfEvents()
    {
        lock (m_FfLock)
        {
            var s = "[" + string.Join(",", m_FfEvents) + "]";
            m_FfEvents.Clear();
            return s;
        }
    }

    bool CreateStylusTablet()
    {
        m_Fd = open("/dev/uinput", 0x801); // O_WRONLY | O_NONBLOCK
        if (m_Fd < 0) return false;
        ioctl(m_Fd, UI_SET_EVBIT, EV_KEY);
        foreach (var b in new[] { BTN_TOOL_PEN, BTN_TOOL_RUBBER, BTN_TOUCH, BTN_STYLUS, BTN_STYLUS2 })
            ioctl(m_Fd, UI_SET_KEYBIT, b);
        ioctl(m_Fd, UI_SET_EVBIT, EV_ABS);
        void Abs(int code, int min, int max)
        {
            ioctl(m_Fd, UI_SET_ABSBIT, code);
            var setup = new byte[28];
            BitConverter.GetBytes((ushort)code).CopyTo(setup, 0);
            BitConverter.GetBytes(min).CopyTo(setup, 8);
            BitConverter.GetBytes(max).CopyTo(setup, 12);
            ioctl(m_Fd, UI_ABS_SETUP, setup);
        }
        Abs(ABS_X, 0, 10000);
        Abs(ABS_Y, 0, 10000);
        Abs(ABS_PRESSURE, 0, 1024);
        Abs(ABS_TILT_X, -64, 64);
        Abs(ABS_TILT_Y, -64, 64);
        var dev = new byte[92];
        BitConverter.GetBytes((ushort)0x03).CopyTo(dev, 0);
        BitConverter.GetBytes((ushort)0x056a).CopyTo(dev, 2);
        BitConverter.GetBytes((ushort)0x0357).CopyTo(dev, 4);
        BitConverter.GetBytes((ushort)0x0110).CopyTo(dev, 6);
        Encoding.ASCII.GetBytes("Probe Stylus Tablet").CopyTo(dev, 8);
        if (ioctl(m_Fd, UI_DEV_SETUP, dev) < 0) return false;
        return ioctl(m_Fd, UI_DEV_CREATE, 0) >= 0;
    }

    static string TryCall(Action call)
    {
        try { call(); return "ok"; }
        catch (Exception e) { return e.GetType().Name + ": " + e.Message; }
    }

    static string WorkerCall(Action call)
    {
        string result = null;
        var t = new System.Threading.Thread(() => { result = TryCall(call); });
        t.Start();
        t.Join(5000);
        return result ?? "timeout";
    }

    static string PenDataJson(PenData d) =>
        $"{{\"pos\":[{F(d.position.x)},{F(d.position.y)}],\"tilt\":[{F(d.tilt.x)},{F(d.tilt.y)}]," +
        $"\"status\":{(int)d.penStatus},\"twist\":{F(d.twist)},\"pressure\":{F(d.pressure)}," +
        $"\"contact\":{(int)d.contactType},\"delta\":[{F(d.deltaPos.x)},{F(d.deltaPos.y)}]}}";

    // ---------------------------------------------------------------- macOS synthetic Cocoa tablet events

    const string MacCG = "/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics";
    const string MacCF = "/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation";
    const string MacObjC = "/usr/lib/libobjc.A.dylib";
    [StructLayout(LayoutKind.Sequential)] struct MacCGPoint { public double X, Y; }
    [StructLayout(LayoutKind.Sequential)] struct MacCGRect { public double X, Y, W, H; }
    [DllImport(MacCG)] static extern uint CGMainDisplayID();
    [DllImport(MacCG)] static extern MacCGRect CGDisplayBounds(uint display);
    [DllImport(MacCG)] static extern IntPtr CGEventCreateMouseEvent(IntPtr source, uint mouseType, MacCGPoint pos, uint mouseButton);
    [DllImport(MacCG)] static extern void CGEventPostToPid(int pid, IntPtr ev);
    [DllImport(MacCG)] static extern void CGEventSetType(IntPtr ev, uint type);
    [DllImport(MacCG)] static extern void CGEventSetTimestamp(IntPtr ev, ulong timestamp);
    [DllImport(MacCG)] static extern void CGEventSetIntegerValueField(IntPtr ev, uint field, long value);
    [DllImport(MacCG)] static extern void CGEventSetDoubleValueField(IntPtr ev, uint field, double value);
    [DllImport(MacCF)] static extern void CFRelease(IntPtr cf);
    [DllImport(MacObjC)] static extern IntPtr objc_getClass(string name);
    [DllImport(MacObjC)] static extern IntPtr sel_registerName(string name);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern IntPtr MacSendPtr(IntPtr obj, IntPtr sel);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern IntPtr MacSendPtrPtr(IntPtr obj, IntPtr sel, IntPtr a1);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern void MacSendVoidPtrBool(IntPtr obj, IntPtr sel, IntPtr a1, [MarshalAs(UnmanagedType.I1)] bool a2);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern IntPtr MacSendPtrPoint(IntPtr obj, IntPtr sel, MacCGPoint a1);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern MacCGPoint MacSendPoint(IntPtr obj, IntPtr sel);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern MacCGPoint MacSendPointPointPtr(IntPtr obj, IntPtr sel, MacCGPoint a1, IntPtr a2);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern IntPtr MacSendPtrULong(IntPtr obj, IntPtr sel, ulong a1);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern ulong MacSendULong(IntPtr obj, IntPtr sel);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern long MacSendLong(IntPtr obj, IntPtr sel);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern short MacSendShort(IntPtr obj, IntPtr sel);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] [return: MarshalAs(UnmanagedType.I1)] static extern bool MacSendBool(IntPtr obj, IntPtr sel);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] [return: MarshalAs(UnmanagedType.I1)] static extern bool MacSendBoolPtr(IntPtr obj, IntPtr sel, IntPtr a1);
    [DllImport("/usr/lib/libSystem.B.dylib")] static extern ulong clock_gettime_nsec_np(int clockId);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern MacCGRect MacSendRect(IntPtr obj, IntPtr sel);
    [DllImport(MacObjC, EntryPoint = "objc_msgSend")] static extern double MacSendDouble(IntPtr obj, IntPtr sel);

    bool m_MacDownReceived;
    bool m_MacUpReceived;
    InputAction[] m_PenActions;
    Vector2 m_PenPeakDelta;
    Vector2 m_PenPosBase;
    Vector2 m_MacPixelsPerPoint = Vector2.one;

    void OnGUI()
    {
        if (s_ExtraProbe != "macos-pen") return;
        var ev = Event.current;
        if (ev == null) return;
        if (ev.type == EventType.MouseDown && ev.button == 0) m_MacDownReceived = true;
        else if (ev.type == EventType.MouseUp && ev.button == 0) m_MacUpReceived = true;
    }

    static bool TryFindMacTargetWindow(IntPtr nsApp, double screenH, out IntPtr targetWindow, out MacCGPoint targetPoint)
    {
        targetWindow = IntPtr.Zero;
        targetPoint = default;
        bool isUnbound = typeof(Camera).Assembly.GetType("Unbound.Runtime.FrameBuilder") != null;
#if UNITY_EDITOR
        if (!isUnbound)
        {
            Rect gameRect = default;
            bool foundRect = false;
            foreach (var ew in Resources.FindObjectsOfTypeAll<UnityEditor.EditorWindow>())
            {
                string typeName = ew.GetType().Name;
                if (typeName == "GameView" || typeName == "PlayModeWindow")
                {
                    gameRect = ew.position;
                    if (gameRect.width > 0 && gameRect.height > 0) { foundRect = true; break; }
                }
            }
            if (!foundRect && UnityEditor.EditorWindow.focusedWindow != null)
            {
                gameRect = UnityEditor.EditorWindow.focusedWindow.position;
                foundRect = gameRect.width > 0 && gameRect.height > 0;
            }
            if (foundRect)
            {
                // Aim at the center of the GameView render target when available.
                var center = new MacCGPoint
                {
                    X = gameRect.x + gameRect.width * 0.5,
                    Y = gameRect.y + Math.Min(gameRect.height - 20.0, Math.Max(60.0, gameRect.height * 0.6)),
                };
                var gvType = typeof(UnityEditor.EditorWindow).Assembly.GetType("UnityEditor.GameView");
                if (gvType != null)
                {
                    var views = Resources.FindObjectsOfTypeAll(gvType);
                    if (views.Length > 0 && views[0] is UnityEditor.EditorWindow gv)
                    {
                        const System.Reflection.BindingFlags flags = System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic;
                        var tProp = gvType.GetProperty("targetInView", flags);
                        if (tProp?.GetValue(gv) is Rect targetInView
                            && targetInView.width > 1f && targetInView.height > 1f)
                        {
                            center = new MacCGPoint
                            {
                                X = gv.position.x + targetInView.x + targetInView.width * 0.5,
                                Y = gv.position.y + targetInView.y + targetInView.height * 0.5,
                            };
                        }
                    }
                }
                IntPtr windows = MacSendPtr(nsApp, sel_registerName("windows"));
                ulong count = windows != IntPtr.Zero ? MacSendULong(windows, sel_registerName("count")) : 0;
                for (ulong i = 0; i < count; i++)
                {
                    IntPtr w = MacSendPtrULong(windows, sel_registerName("objectAtIndex:"), i);
                    if (w == IntPtr.Zero) continue;
                    MacCGRect f = MacSendRect(w, sel_registerName("frame"));
                    double topY = screenH - (f.Y + f.H);
                    if (center.X >= f.X && center.X <= f.X + f.W && center.Y >= topY && center.Y <= topY + f.H)
                    {
                        targetWindow = w;
                        targetPoint = center;
                        return true;
                    }
                }
            }
        }
#endif
        IntPtr win = MacSendPtr(nsApp, sel_registerName("keyWindow"));
        if (win == IntPtr.Zero) win = MacSendPtr(nsApp, sel_registerName("mainWindow"));
        if (win == IntPtr.Zero)
        {
            IntPtr windows = MacSendPtr(nsApp, sel_registerName("windows"));
            if (windows != IntPtr.Zero && MacSendULong(windows, sel_registerName("count")) > 0)
                win = MacSendPtrULong(windows, sel_registerName("objectAtIndex:"), 0);
        }
        if (win == IntPtr.Zero) return false;
        MacCGRect frame = MacSendRect(win, sel_registerName("frame"));
        targetWindow = win;
        targetPoint = new MacCGPoint
        {
            X = frame.X + frame.W * 0.5,
            Y = screenH - (frame.Y + frame.H * 0.5),
        };
        return true;
    }

    static bool DispatchMacTabletEvent(uint cgEventType, int buttons, double pressure, double tiltX, double tiltY, double offsetX = 0, double offsetY = 0)
    {
        IntPtr nsAppClass = objc_getClass("NSApplication");
        IntPtr nsEventClass = objc_getClass("NSEvent");
        if (nsAppClass == IntPtr.Zero || nsEventClass == IntPtr.Zero) return false;
        IntPtr nsApp = MacSendPtr(nsAppClass, sel_registerName("sharedApplication"));
        if (nsApp == IntPtr.Zero) return false;
        double screenH = CGDisplayBounds(CGMainDisplayID()).H;
        if (!TryFindMacTargetWindow(nsApp, screenH, out IntPtr win, out MacCGPoint basePt)) return false;
        long winNum = MacSendLong(win, sel_registerName("windowNumber"));
        if (winNum <= 0) return false;
        var pt = new MacCGPoint { X = basePt.X + offsetX, Y = basePt.Y + offsetY };
        IntPtr cgEv = CGEventCreateMouseEvent(IntPtr.Zero, cgEventType, pt, 0);
        if (cgEv == IntPtr.Zero) return false;
        try
        {
            // CLOCK_UPTIME_RAW = 8 on macOS: give the event a current uptime timestamp so AppKit /
            // Input System event queues do not discard it as stale.
            CGEventSetTimestamp(cgEv, clock_gettime_nsec_np(8));
            CGEventSetIntegerValueField(cgEv, 51, winNum);   // target NSWindow.windowNumber
            CGEventSetIntegerValueField(cgEv, 7, 1);         // kCGMouseEventSubtype = kCGEventMouseSubtypeTabletPoint
            CGEventSetIntegerValueField(cgEv, 18, buttons);  // kCGTabletEventPointButtons
            CGEventSetDoubleValueField(cgEv, 19, pressure);  // kCGTabletEventPointPressure
            CGEventSetDoubleValueField(cgEv, 20, tiltX);     // kCGTabletEventTiltX
            CGEventSetDoubleValueField(cgEv, 21, tiltY);     // kCGTabletEventTiltY
            IntPtr nsEv = MacSendPtrPtr(nsEventClass, sel_registerName("eventWithCGEvent:"), cgEv);
            if (nsEv == IntPtr.Zero) return false;
            if (MacSendShort(nsEv, sel_registerName("subtype")) != 1) return false;
            if (MacSendLong(nsEv, sel_registerName("windowNumber")) != winNum) return false;
            if (MacSendPtr(nsEv, sel_registerName("window")) != win) return false;
            IntPtr contentView = MacSendPtr(win, sel_registerName("contentView"));
            if (contentView == IntPtr.Zero) return false;
            MacCGPoint loc = MacSendPoint(nsEv, sel_registerName("locationInWindow"));
            IntPtr superView = MacSendPtr(contentView, sel_registerName("superview"));
            MacCGPoint hitPt = superView != IntPtr.Zero
                ? MacSendPointPointPtr(superView, sel_registerName("convertPoint:fromView:"), loc, IntPtr.Zero)
                : loc;
            IntPtr targetView = MacSendPtrPoint(contentView, sel_registerName("hitTest:"), hitPt);
            if (targetView == IntPtr.Zero) targetView = contentView;
            IntPtr appDelegate = MacSendPtr(nsApp, sel_registerName("delegate"));
            IntPtr sendEvSel = sel_registerName("sendEvent:");
            if (appDelegate != IntPtr.Zero && MacSendBoolPtr(appDelegate, sel_registerName("respondsToSelector:"), sendEvSel))
                MacSendPtrPtr(appDelegate, sendEvSel, nsEv);
            string selector = cgEventType == 1 ? "mouseDown:" : (cgEventType == 6 ? "mouseDragged:" : "mouseUp:");
            MacSendPtrPtr(targetView, sel_registerName(selector), nsEv);
            return true;
        }
        finally
        {
            CFRelease(cgEv);
        }
    }

    void MacPenStep()
    {
        if (Input.GetMouseButtonDown(0) || Input.GetMouseButton(0)) m_MacDownReceived = true;
        if (Input.GetMouseButtonUp(0)) m_MacUpReceived = true;
        var pen = Pen.current;
        if (pen != null && pen.tip.isPressed) m_MacDownReceived = true;
        if (pen != null && pen.tip.wasReleasedThisFrame) m_MacUpReceived = true;
        // Also check when pen tip goes back to unpressed after being pressed in case
        // the release was consumed between Update ticks.
        if (m_Frame >= 11 && m_MacDownReceived && pen != null && !pen.tip.isPressed) m_MacUpReceived = true;

        void RecordMacPenSnapshot(string stage, bool includeWorker, string extraFields = "")
        {
            var logs = new List<string>();
            Application.LogCallback cb = (cond, _, type) => logs.Add(type + ":" + cond);
            Application.logMessageReceived += cb;
            int count;
            PenData last;
            string get0, getNeg, get1, getMax, reset, clear;
            bool stylusTouch, touchPressure;
            try
            {
                count = Input.penEventCount;
                get0 = TryCall(() => { _ = Input.GetPenEvent(0); });
                getNeg = TryCall(() => { _ = Input.GetPenEvent(-1); });
                get1 = TryCall(() => { _ = Input.GetPenEvent(1); });
                getMax = TryCall(() => { _ = Input.GetPenEvent(int.MaxValue); });
                last = Input.GetLastPenContactEvent();
                reset = TryCall(() => Input.ResetPenEvents());
                clear = TryCall(() => Input.ClearLastPenContactEvent());
                stylusTouch = Input.stylusTouchSupported;
                touchPressure = Input.touchPressureSupported;
            }
            finally { Application.logMessageReceived -= cb; }

            var extra = extraFields;
            if (includeWorker)
            {
                var wCount = WorkerCall(() => { _ = Input.penEventCount; });
                var wGet0 = WorkerCall(() => { _ = Input.GetPenEvent(0); });
                var wLast = WorkerCall(() => { _ = Input.GetLastPenContactEvent(); });
                var wReset = WorkerCall(() => Input.ResetPenEvents());
                var wClear = WorkerCall(() => Input.ClearLastPenContactEvent());
                var wStylus = WorkerCall(() => { _ = Input.stylusTouchSupported; });
                var wPressure = WorkerCall(() => { _ = Input.touchPressureSupported; });
                extra += $",\"workerCount\":{J(wCount)},\"workerGet0\":{J(wGet0)},\"workerLast\":{J(wLast)}," +
                         $"\"workerReset\":{J(wReset)},\"workerClear\":{J(wClear)}," +
                         $"\"workerStylusTouch\":{J(wStylus)},\"workerTouchPressure\":{J(wPressure)}";
            }
            Record(stage,
                $"\"count\":{count},\"get0\":{J(get0)},\"getNeg\":{J(getNeg)},\"get1\":{J(get1)},\"getMax\":{J(getMax)}," +
                $"\"last\":{PenDataJson(last)},\"reset\":{J(reset)},\"clear\":{J(clear)}," +
                $"\"stylusTouch\":{B(stylusTouch)},\"touchPressure\":{B(touchPressure)}," +
                $"\"logs\":[{string.Join(",", logs.Select(J))}]{extra}");
        }

        switch (m_Frame)
        {
            case Create:
                RecordMacPenSnapshot("initial", includeWorker: true);
                break;
            case 6:
                Record("tablet-down", $"\"ok\":{B(DispatchMacTabletEvent(1, 1, 0.75, 0.25, -0.25))}");
                break;
            case 8:
                Record("tablet-drag", $"\"ok\":{B(DispatchMacTabletEvent(6, 1, 0.9, 0.3, -0.1, 12, 8))}");
                break;
            case 10:
                RecordMacPenSnapshot("during-contact", includeWorker: false, $",\"downReceived\":{B(m_MacDownReceived)}");
                break;
            case 11:
                Record("tablet-up", $"\"ok\":{B(DispatchMacTabletEvent(2, 0, 0.0, 0.0, 0.0, 12, 8))}");
                break;
            case 13:
                RecordMacPenSnapshot("after-release", includeWorker: false, $",\"upReceived\":{B(m_MacUpReceived)}");
                break;
            case 15:
                Input.ResetPenEvents();
                Input.ClearLastPenContactEvent();
                RecordMacPenSnapshot("after-reset", includeWorker: false);
                break;
            case 17:
                Record("complete", "\"ok\":true");
                Finish("macos-pen.jsonl");
                break;
        }
    }

    static Vector2 MacPixelsPerPoint(IntPtr win)
    {
        double backing = win != IntPtr.Zero ? MacSendDouble(win, sel_registerName("backingScaleFactor")) : 1.0;
        if (backing <= 0.0) backing = 1.0;
        bool isUnbound = typeof(Camera).Assembly.GetType("Unbound.Runtime.FrameBuilder") != null;
#if UNITY_EDITOR
        if (!isUnbound)
        {
            var gvType = typeof(UnityEditor.EditorWindow).Assembly.GetType("UnityEditor.GameView");
            if (gvType != null)
            {
                var views = Resources.FindObjectsOfTypeAll(gvType);
                if (views.Length > 0)
                {
                    var prop = gvType.GetProperty("targetInView", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic);
                    if (prop != null && prop.GetValue(views[0]) is Rect target && target.width > 1f && target.height > 1f)
                        return new Vector2(Screen.width / target.width, Screen.height / target.height);
                }
            }
        }
#endif
        return new Vector2((float)backing, (float)backing);
    }

    static bool PostMacRegularMouseMoved(double offsetX, double offsetY, double dx, double dy)
    {
        IntPtr nsAppClass = objc_getClass("NSApplication");
        IntPtr nsEventClass = objc_getClass("NSEvent");
        if (nsAppClass == IntPtr.Zero || nsEventClass == IntPtr.Zero) return false;
        IntPtr nsApp = MacSendPtr(nsAppClass, sel_registerName("sharedApplication"));
        if (nsApp == IntPtr.Zero) return false;
        double screenH = CGDisplayBounds(CGMainDisplayID()).H;
        if (!TryFindMacTargetWindow(nsApp, screenH, out IntPtr win, out MacCGPoint basePt)) return false;
        long winNum = MacSendLong(win, sel_registerName("windowNumber"));
        if (winNum <= 0) return false;
        var pt = new MacCGPoint { X = basePt.X + offsetX, Y = basePt.Y + offsetY };
        IntPtr cgEv = CGEventCreateMouseEvent(IntPtr.Zero, 5 /*MouseMoved*/, pt, 0);
        if (cgEv == IntPtr.Zero) return false;
        try
        {
            CGEventSetTimestamp(cgEv, clock_gettime_nsec_np(8));
            CGEventSetIntegerValueField(cgEv, 4, (long)dx);
            CGEventSetIntegerValueField(cgEv, 5, (long)dy);
            CGEventPostToPid(System.Diagnostics.Process.GetCurrentProcess().Id, cgEv);
            return true;
        }
        finally { CFRelease(cgEv); }
    }

    static bool PostMacTabletProximity(bool entering, int pointingDeviceType)
    {
        IntPtr nsAppClass = objc_getClass("NSApplication");
        IntPtr nsEventClass = objc_getClass("NSEvent");
        if (nsAppClass == IntPtr.Zero || nsEventClass == IntPtr.Zero) return false;
        IntPtr nsApp = MacSendPtr(nsAppClass, sel_registerName("sharedApplication"));
        if (nsApp == IntPtr.Zero) return false;
        double screenH = CGDisplayBounds(CGMainDisplayID()).H;
        if (!TryFindMacTargetWindow(nsApp, screenH, out IntPtr win, out MacCGPoint basePt)) return false;
        long winNum = MacSendLong(win, sel_registerName("windowNumber"));
        if (winNum <= 0) return false;
        IntPtr cgEv = CGEventCreateMouseEvent(IntPtr.Zero, 5, basePt, 0);
        if (cgEv == IntPtr.Zero) return false;
        try
        {
            CGEventSetType(cgEv, 24); // kCGEventTabletProximity
            CGEventSetTimestamp(cgEv, clock_gettime_nsec_np(8));
            CGEventSetIntegerValueField(cgEv, 38, entering ? 1 : 0); // kCGTabletProximityEventEnterProximity
            CGEventSetIntegerValueField(cgEv, 37, pointingDeviceType); // kCGTabletProximityEventPointerType
            IntPtr nsEv = MacSendPtrPtr(nsEventClass, sel_registerName("eventWithCGEvent:"), cgEv);
            if (nsEv == IntPtr.Zero) return false;
            if (MacSendULong(nsEv, sel_registerName("type")) != 24) return false;
            if (MacSendBool(nsEv, sel_registerName("isEnteringProximity")) != entering) return false;
            if ((int)MacSendULong(nsEv, sel_registerName("pointingDeviceType")) != pointingDeviceType) return false;
            CGEventPostToPid(System.Diagnostics.Process.GetCurrentProcess().Id, cgEv);
            return true;
        }
        finally { CFRelease(cgEv); }
    }

    bool PostMacTabletPoint(int buttons, double pressure, double tiltX, double tiltY, double rotation, double dx, double dy, double offsetX = 0.0, double offsetY = 0.0)
    {
        IntPtr nsAppClass = objc_getClass("NSApplication");
        IntPtr nsEventClass = objc_getClass("NSEvent");
        if (nsAppClass == IntPtr.Zero || nsEventClass == IntPtr.Zero) return false;
        IntPtr nsApp = MacSendPtr(nsAppClass, sel_registerName("sharedApplication"));
        if (nsApp == IntPtr.Zero) return false;
        double screenH = CGDisplayBounds(CGMainDisplayID()).H;
        if (!TryFindMacTargetWindow(nsApp, screenH, out IntPtr win, out MacCGPoint basePt)) return false;
        m_MacPixelsPerPoint = MacPixelsPerPoint(win);
        var pt = new MacCGPoint { X = basePt.X + offsetX, Y = basePt.Y + offsetY };
        IntPtr cgEv = CGEventCreateMouseEvent(IntPtr.Zero, 5 /*MouseMoved*/, pt, 0);
        if (cgEv == IntPtr.Zero) return false;
        try
        {
            CGEventSetTimestamp(cgEv, clock_gettime_nsec_np(8));
            CGEventSetIntegerValueField(cgEv, 7, 1);         // kCGEventMouseSubtypeTabletPoint
            CGEventSetIntegerValueField(cgEv, 4, (long)dx);  // kCGMouseEventDeltaX
            CGEventSetIntegerValueField(cgEv, 5, (long)dy);  // kCGMouseEventDeltaY
            CGEventSetIntegerValueField(cgEv, 18, buttons);  // kCGTabletEventPointButtons
            CGEventSetDoubleValueField(cgEv, 19, pressure);  // kCGTabletEventPointPressure
            CGEventSetDoubleValueField(cgEv, 20, tiltX);     // kCGTabletEventTiltX
            CGEventSetDoubleValueField(cgEv, 21, tiltY);     // kCGTabletEventTiltY
            CGEventSetDoubleValueField(cgEv, 22, rotation);  // kCGTabletEventRotation
            IntPtr nsEv = MacSendPtrPtr(nsEventClass, sel_registerName("eventWithCGEvent:"), cgEv);
            if (nsEv == IntPtr.Zero) return false;
            if (MacSendShort(nsEv, sel_registerName("subtype")) != 1) return false;
            CGEventPostToPid(System.Diagnostics.Process.GetCurrentProcess().Id, cgEv);
            return true;
        }
        finally { CFRelease(cgEv); }
    }

    void EnsurePenActions()
    {
        if (m_PenActions != null) return;
        m_PenActions = new[]
        {
            new InputAction("PenTip", binding: "<Pen>/tip"),
            new InputAction("PenPressure", binding: "<Pen>/pressure"),
            new InputAction("PenTilt", binding: "<Pen>/tilt"),
            new InputAction("PenTwist", binding: "<Pen>/twist"),
            new InputAction("PenEraser", binding: "<Pen>/eraser"),
            new InputAction("PenBarrel1", binding: "<Pen>/barrel1"),
            new InputAction("PenInRange", binding: "<Pen>/inRange"),
        };
        foreach (var a in m_PenActions) a.Enable();
    }

    static string PenDescriptorJson(Pen pen, bool includeEnabled)
    {
        if (pen == null) return "null";
        var d = pen.description;
        var enabledPart = includeEnabled ? $",\"enabled\":{B(pen.enabled)}" : "";
        return $"{{\"id\":{pen.deviceId},\"name\":{J(pen.name)},\"layout\":{J(pen.layout)},\"type\":{J(pen.GetType().FullName)}," +
               $"\"native\":{B(pen.native)},\"interface\":{J(d.interfaceName)},\"deviceClass\":{J(d.deviceClass)}," +
               $"\"product\":{J(d.product)},\"manufacturer\":{J(d.manufacturer)},\"version\":{J(d.version)}," +
               $"\"serial\":{J(d.serial)},\"capabilities\":{J(d.capabilities)},\"usages\":{J(string.Join(",", pen.usages))}," +
               $"\"canRunInBackground\":{B(pen.canRunInBackground)}{enabledPart}," +
               $"\"updateBeforeRender\":{B(pen.updateBeforeRender)},\"format\":{J(pen.stateBlock.format.ToString())}," +
               $"\"sizeInBits\":{pen.stateBlock.sizeInBits},\"controls\":{pen.allControls.Count}}}";
    }

    void RecordMacPenDiscoveryAndLegacy(bool includeEnabled, bool recordDeviceCount)
    {
        EnsurePenActions();
        var pen = Pen.current;
        int penCount = InputSystem.devices.Count(d => d is Pen);
        var enabledActions = string.Join(",", InputSystem.ListEnabledActions()
            .Where(a => a.name != null && a.name.StartsWith("Pen", StringComparison.Ordinal))
            .OrderBy(a => a.name, StringComparer.Ordinal)
            .Select(a => J(a.name + ":" + a.bindings.Count)));
        var devCountPart = recordDeviceCount ? $"\"deviceCount\":{InputSystem.devices.Count}," : "";
        Record("pen-discovery",
            $"{devCountPart}\"penCount\":{penCount},\"penCurrent\":{B(pen != null)}," +
            $"\"pen\":{PenDescriptorJson(pen, includeEnabled)},\"enabledActions\":[{enabledActions}]");

        if (pen != null)
        {
            var qenb = QueryEnabledStateCommand.Create();
            var qrib = QueryCanRunInBackground.Create();
            var sync = RequestSyncCommand.Create();
            var enbl = EnableDeviceCommand.Create();
            var rset = RequestResetCommand.Create();
            var dims = QueryDimensionsCommand.Create();
            var zzzz = new InputDeviceCommand(new FourCC('Z', 'Z', 'Z', 'Z'), 0);
            Record("pen-ioctls",
                $"\"QENB\":{pen.ExecuteCommand(ref qenb)},\"QRIB\":{pen.ExecuteCommand(ref qrib)}," +
                $"\"SYNC\":{pen.ExecuteCommand(ref sync)},\"ENBL\":{pen.ExecuteCommand(ref enbl)}," +
                $"\"RSET\":{pen.ExecuteCommand(ref rset)},\"DIMS\":{pen.ExecuteCommand(ref dims)}," +
                $"\"ZZZZ\":{pen.ExecuteCommand(ref zzzz)}");
        }

        var logs = new List<string>();
        Application.LogCallback cb = (cond, _, type) => logs.Add(type + ":" + cond);
        Application.logMessageReceived += cb;
        int count = -1;
        PenData last = default;
        string cCount, get0, getNeg, get1, getMax, cLast, reset, clear, cStylus, cPressure, cMouseBtn, cMousePos;
        bool stylusTouch = false, touchPressure = false;
        try
        {
            cCount = TryCall(() => { count = Input.penEventCount; });
            get0 = TryCall(() => { _ = Input.GetPenEvent(0); });
            getNeg = TryCall(() => { _ = Input.GetPenEvent(-1); });
            get1 = TryCall(() => { _ = Input.GetPenEvent(1); });
            getMax = TryCall(() => { _ = Input.GetPenEvent(int.MaxValue); });
            cLast = TryCall(() => { last = Input.GetLastPenContactEvent(); });
            reset = TryCall(() => Input.ResetPenEvents());
            clear = TryCall(() => Input.ClearLastPenContactEvent());
            cStylus = TryCall(() => { stylusTouch = Input.stylusTouchSupported; });
            cPressure = TryCall(() => { touchPressure = Input.touchPressureSupported; });
            cMouseBtn = TryCall(() => { _ = Input.GetMouseButton(0); });
            cMousePos = TryCall(() => { _ = Input.mousePosition; });
        }
        finally { Application.logMessageReceived -= cb; }

        Record("legacy-main",
            $"\"countCall\":{J(cCount)},\"count\":{count},\"get0\":{J(get0)},\"getNeg\":{J(getNeg)},\"get1\":{J(get1)},\"getMax\":{J(getMax)}," +
            $"\"lastCall\":{J(cLast)},\"last\":{PenDataJson(last)},\"reset\":{J(reset)},\"clear\":{J(clear)}," +
            $"\"stylusCall\":{J(cStylus)},\"stylusTouch\":{B(stylusTouch)},\"pressureCall\":{J(cPressure)},\"touchPressure\":{B(touchPressure)}," +
            $"\"mouseBtn\":{J(cMouseBtn)},\"mousePos\":{J(cMousePos)},\"logs\":[{string.Join(",", logs.Select(J))}]");

        Record("legacy-worker",
            $"\"workerCount\":{J(WorkerCall(() => { _ = Input.penEventCount; }))}," +
            $"\"workerGet0\":{J(WorkerCall(() => { _ = Input.GetPenEvent(0); }))}," +
            $"\"workerLast\":{J(WorkerCall(() => { _ = Input.GetLastPenContactEvent(); }))}," +
            $"\"workerReset\":{J(WorkerCall(() => Input.ResetPenEvents()))}," +
            $"\"workerClear\":{J(WorkerCall(() => Input.ClearLastPenContactEvent()))}," +
            $"\"workerStylusTouch\":{J(WorkerCall(() => { _ = Input.stylusTouchSupported; }))}," +
            $"\"workerTouchPressure\":{J(WorkerCall(() => { _ = Input.touchPressureSupported; }))}," +
            $"\"workerMousePos\":{J(WorkerCall(() => { _ = Input.mousePosition; }))}");
    }

    string MacPenStateSnapshot(bool recordPeakDelta, bool recordPosDelta = false)
    {
        var pen = Pen.current;
        if (pen == null) return "null";
        var mouse = Mouse.current;
        var pos = pen.position.ReadValue();
        var delta = pen.delta.ReadValue();
        var tilt = pen.tilt.ReadValue();
        var peakPart = recordPeakDelta ? $"\"peakDelta\":[{F(m_PenPeakDelta.x)},{F(m_PenPeakDelta.y)}]," : "";
        var posDeltaPart = "";
        if (recordPosDelta)
        {
            var rel = pos - m_PenPosBase;
            float dxPt = m_MacPixelsPerPoint.x > 0f ? rel.x / m_MacPixelsPerPoint.x : rel.x;
            float dyPt = m_MacPixelsPerPoint.y > 0f ? rel.y / m_MacPixelsPerPoint.y : rel.y;
            posDeltaPart = $"\"posDeltaPt\":[{F(Mathf.Round(dxPt * 2f) * 0.5f)},{F(Mathf.Round(dyPt * 2f) * 0.5f)}],";
        }
        return $"{{\"posChanged\":{B(pos != Vector2.zero)},\"posZero\":{B(pos == Vector2.zero)},{posDeltaPart}{peakPart}" +
               $"\"settledDelta\":[{F(delta.x)},{F(delta.y)}],\"tilt\":[{F(tilt.x)},{F(tilt.y)}]," +
               $"\"pressure\":{F(pen.pressure.ReadValue())},\"twist\":{F(pen.twist.ReadValue())}," +
               $"\"tip\":{B(pen.tip.isPressed)},\"press\":{B(pen.press.isPressed)},\"eraser\":{B(pen.eraser.isPressed)}," +
               $"\"inRange\":{B(pen.inRange.isPressed)},\"b1\":{B(pen.firstBarrelButton.isPressed)},\"b2\":{B(pen.secondBarrelButton.isPressed)}," +
               $"\"actionTip\":{B(m_PenActions[0].IsPressed())},\"actionPressure\":{F(m_PenActions[1].ReadValue<float>())}," +
               $"\"mouseLeft\":{B(mouse != null && mouse.leftButton.isPressed)}," +
               $"\"legacyCount\":{Input.penEventCount},\"legacyLast\":{PenDataJson(Input.GetLastPenContactEvent())}}}";
    }

    void MacPenInputSystemStep()
    {
        var curPen = Pen.current;
        if (curPen != null)
        {
            var d = curPen.delta.ReadValue();
            if (d != Vector2.zero) m_PenPeakDelta = d;
        }
        switch (m_Frame)
        {
            case 3:
                RecordMacPenDiscoveryAndLegacy(includeEnabled: true, recordDeviceCount: false);
                break;
            case 6:
                m_PenPeakDelta = Vector2.zero;
                Record("ev-prox-in", $"\"ok\":{B(PostMacTabletProximity(true, 1))}");
                break;
            case 9:
                Record("state-prox-in", $"\"pen\":{MacPenStateSnapshot(recordPeakDelta: false)}");
                break;
            case 10:
                m_PenPeakDelta = Vector2.zero;
                Record("ev-tip-down", $"\"ok\":{B(PostMacTabletPoint(1, 0.75, 0.25, -0.5, 90.0, 8, -4, 0.0, 0.0))}");
                break;
            case 13:
                if (curPen != null) m_PenPosBase = curPen.position.ReadValue();
                Record("state-tip-down", $"\"pen\":{MacPenStateSnapshot(recordPeakDelta: true)}");
                break;
            case 14:
                m_PenPeakDelta = Vector2.zero;
                Record("ev-barrel", $"\"ok\":{B(PostMacTabletPoint(7, 0.5, -0.25, 0.5, 180.0, 4, 4, 30.0, -20.0))}");
                break;
            case 17:
                Record("state-barrel", $"\"pen\":{MacPenStateSnapshot(recordPeakDelta: true, recordPosDelta: true)}");
                break;
            case 18:
                m_PenPeakDelta = Vector2.zero;
                Record("ev-tip-up", $"\"ok\":{B(PostMacTabletPoint(0, 0.0, 0.0, 0.0, 0.0, 0, 0, 0.0, 0.0))}");
                break;
            case 21:
                Record("state-tip-up", $"\"pen\":{MacPenStateSnapshot(recordPeakDelta: false, recordPosDelta: true)}");
                break;
            case 22:
            {
                // Interleave a regular MouseMoved, a pen-mode TabletPoint at a second distinct
                // target point (-16, +10 pt), and an eraser-enter TabletProximity in one frame to
                // verify strict FIFO ordering across mouse and tablet events.
                m_PenPeakDelta = Vector2.zero;
                bool okMouse = PostMacRegularMouseMoved(15.0, -10.0, 6.0, -4.0);
                bool okPoint = PostMacTabletPoint(1, 0.4, 0.2, -0.3, 45.0, 0, 0, -16.0, 10.0);
                bool okEraserProx = PostMacTabletProximity(true, 3);
                Record("ev-interleaved", $"\"ok\":{B(okMouse && okPoint && okEraserProx)}");
                break;
            }
            case 25:
                Record("state-interleaved", $"\"pen\":{MacPenStateSnapshot(recordPeakDelta: false, recordPosDelta: true)}");
                break;
            case 26:
                Record("ev-eraser-down", $"\"ok\":{B(PostMacTabletPoint(1, 0.6, 0.1, 0.2, 270.0, 0, 0, 30.0, -20.0))}");
                break;
            case 29:
                Record("state-eraser-down", $"\"pen\":{MacPenStateSnapshot(recordPeakDelta: false, recordPosDelta: true)}");
                break;
            case 30:
                Record("ev-prox-out", $"\"ok\":{B(PostMacTabletProximity(false, 3))}");
                break;
            case 33:
                Record("state-prox-out", $"\"pen\":{MacPenStateSnapshot(recordPeakDelta: false)}");
                break;
            case 34:
            {
                long rc = -99;
                if (Pen.current != null)
                {
                    var rset = RequestResetCommand.Create();
                    rc = Pen.current.ExecuteCommand(ref rset);
                }
                Record("ev-rset", $"\"rc\":{rc}");
                break;
            }
            case 37:
                Record("state-after-rset", $"\"pen\":{MacPenStateSnapshot(recordPeakDelta: false)}");
                break;
            case 38:
                m_PenPeakDelta = Vector2.zero;
                Record("ev-post-rset-tip", $"\"ok\":{B(PostMacTabletPoint(1, 0.5, 0.0, 0.0, 0.0, 0, 0, 0.0, 0.0))}");
                break;
            case 41:
                Record("state-post-rset-tip", $"\"pen\":{MacPenStateSnapshot(recordPeakDelta: false, recordPosDelta: true)}");
                break;
            case 43:
                Record("complete", "\"ok\":true");
                Finish("macos-pen-inputsystem.jsonl");
                break;
        }
    }

    void MacPenBatchStep(string outFile, bool recordDeviceCount)
    {
        if (m_Frame == 3)
            RecordMacPenDiscoveryAndLegacy(includeEnabled: false, recordDeviceCount: recordDeviceCount);
        else if (m_Frame == 5)
        {
            Record("complete", "\"ok\":true");
            Finish(outFile);
        }
    }

    void PenStep()
    {
        void RecordPenSnapshot(string stage)
        {
            var logs = new List<string>();
            Application.LogCallback cb = (cond, _, type) => logs.Add(type + ":" + cond);
            Application.logMessageReceived += cb;
            int count;
            PenData last;
            string get0, getNeg, get1, reset, clear;
            try
            {
                count = Input.penEventCount;
                get0 = TryCall(() => { _ = Input.GetPenEvent(0); });
                getNeg = TryCall(() => { _ = Input.GetPenEvent(-1); });
                get1 = TryCall(() => { _ = Input.GetPenEvent(1); });
                last = Input.GetLastPenContactEvent();
                reset = TryCall(() => Input.ResetPenEvents());
                clear = TryCall(() => Input.ClearLastPenContactEvent());
            }
            finally { Application.logMessageReceived -= cb; }

            var penCount = InputSystem.devices.Count(d => d is Pen);
            var stylusDevs = InputSystem.devices
                .Where(d => d is Pen || (d.description.product?.Contains("Stylus") ?? false) || (d.name?.Contains("Stylus") ?? false))
                .Select(d => $"{{\"name\":{J(d.name)},\"layout\":{J(d.layout)},\"interface\":{J(d.description.interfaceName)},\"product\":{J(d.description.product)}}}");
            var joyNames = Input.GetJoystickNames();
            var extra = "";
            if (stage == "before")
            {
                var wCount = WorkerCall(() => { _ = Input.penEventCount; });
                var wGet0 = WorkerCall(() => { _ = Input.GetPenEvent(0); });
                var wLast = WorkerCall(() => { _ = Input.GetLastPenContactEvent(); });
                var wReset = WorkerCall(() => Input.ResetPenEvents());
                var wClear = WorkerCall(() => Input.ClearLastPenContactEvent());
                extra = $",\"workerCount\":{J(wCount)},\"workerGet0\":{J(wGet0)},\"workerLast\":{J(wLast)},\"workerReset\":{J(wReset)},\"workerClear\":{J(wClear)}";
            }
            Record(stage,
                $"\"count\":{count},\"get0\":{J(get0)},\"getNeg\":{J(getNeg)},\"get1\":{J(get1)}," +
                $"\"last\":{PenDataJson(last)},\"reset\":{J(reset)},\"clear\":{J(clear)}," +
                $"\"stylusTouch\":{B(Input.stylusTouchSupported)},\"touchPressure\":{B(Input.touchPressureSupported)}," +
                $"\"penCurrent\":{B(Pen.current != null)},\"penDevices\":{penCount}," +
                $"\"stylusDevices\":[{string.Join(",", stylusDevs)}],\"joysticks\":{Joystick.all.Count}," +
                $"\"joystickNames\":[{string.Join(",", joyNames.Select(J))}],\"logs\":[{string.Join(",", logs.Select(J))}]{extra}");
        }

        switch (m_Frame)
        {
            case Create:
                RecordPenSnapshot("before");
                Record("create", $"\"ok\":{B(CreateStylusTablet())}");
                break;
            case 35:
                RecordPenSnapshot("after-attach");
                break;
            case 40:
                Send((EV_KEY, BTN_TOOL_PEN, 1), (EV_KEY, BTN_TOUCH, 1),
                     (EV_ABS, ABS_X, 5000), (EV_ABS, ABS_Y, 5000),
                     (EV_ABS, ABS_PRESSURE, 512), (EV_ABS, ABS_TILT_X, 16), (EV_ABS, ABS_TILT_Y, -16));
                break;
            case 44:
                Send((EV_KEY, BTN_STYLUS, 1), (EV_ABS, ABS_X, 6000), (EV_ABS, ABS_Y, 5500), (EV_ABS, ABS_PRESSURE, 800));
                break;
            case 46:
                RecordPenSnapshot("during-contact");
                break;
            case 50:
                Send((EV_KEY, BTN_STYLUS, 0), (EV_KEY, BTN_TOUCH, 0), (EV_ABS, ABS_PRESSURE, 0), (EV_KEY, BTN_TOOL_PEN, 0));
                break;
            case 54:
                RecordPenSnapshot("after-release");
                break;
            case 56:
                DestroyPad();
                break;
            case 70:
                Record("unplugged", $"\"penDevices\":{InputSystem.devices.Count(d => d is Pen)},\"joysticks\":{Joystick.all.Count}");
                Record("complete", "\"ok\":true");
                Finish("linux-pen.jsonl");
                break;
        }
    }

    bool CreateRichStick()
    {
        m_Fd = open("/dev/uinput", 0x801); // O_WRONLY | O_NONBLOCK
        if (m_Fd < 0) return false;
        ioctl(m_Fd, UI_SET_EVBIT, EV_KEY);
        foreach (var b in s_RichStickButtons) ioctl(m_Fd, UI_SET_KEYBIT, b);
        ioctl(m_Fd, UI_SET_EVBIT, EV_ABS);
        void Abs(int code, int min, int max)
        {
            ioctl(m_Fd, UI_SET_ABSBIT, code);
            var setup = new byte[28];
            BitConverter.GetBytes((ushort)code).CopyTo(setup, 0);
            BitConverter.GetBytes(min).CopyTo(setup, 8);
            BitConverter.GetBytes(max).CopyTo(setup, 12);
            ioctl(m_Fd, UI_ABS_SETUP, setup);
        }
        foreach (var a in new[] { ABS_X, ABS_Y, ABS_Z, ABS_RX, ABS_RY, ABS_RZ, ABS_THROTTLE, ABS_BRAKE, ABS_MISC }) Abs(a, -32768, 32767);
        foreach (var h in new[] { ABS_HAT0X, ABS_HAT0Y, ABS_HAT1X, ABS_HAT1Y }) Abs(h, -1, 1);
        var dev = new byte[92];
        BitConverter.GetBytes((ushort)0x03).CopyTo(dev, 0);
        BitConverter.GetBytes((ushort)0x1234).CopyTo(dev, 2);
        BitConverter.GetBytes((ushort)0x5421).CopyTo(dev, 4);
        BitConverter.GetBytes((ushort)0x0110).CopyTo(dev, 6);
        Encoding.ASCII.GetBytes("Probe Flight Stick").CopyTo(dev, 8);
        if (ioctl(m_Fd, UI_DEV_SETUP, dev) < 0) return false;
        return ioctl(m_Fd, UI_DEV_CREATE, 0) >= 0;
    }

    bool CreatePad(bool unmapped = false, bool shortPad = false)
    {
        m_Fd = open("/dev/uinput", 0x801); // O_WRONLY | O_NONBLOCK
        if (m_Fd < 0) return false;
        ioctl(m_Fd, UI_SET_EVBIT, EV_KEY);
        foreach (var b in unmapped ? s_StickButtons : s_Buttons) ioctl(m_Fd, UI_SET_KEYBIT, b);
        ioctl(m_Fd, UI_SET_EVBIT, EV_ABS);
        void Abs(int code, int min, int max, int fuzz, int flat, int initial = 0)
        {
            ioctl(m_Fd, UI_SET_ABSBIT, code);
            var setup = new byte[28];
            BitConverter.GetBytes((ushort)code).CopyTo(setup, 0);
            BitConverter.GetBytes(initial).CopyTo(setup, 4);
            BitConverter.GetBytes(min).CopyTo(setup, 8);
            BitConverter.GetBytes(max).CopyTo(setup, 12);
            BitConverter.GetBytes(fuzz).CopyTo(setup, 16);
            BitConverter.GetBytes(flat).CopyTo(setup, 20);
            ioctl(m_Fd, UI_ABS_SETUP, setup);
        }
        foreach (var a in new[] { ABS_X, ABS_Y, ABS_RX, ABS_RY }) Abs(a, -32768, 32767, 16, 128);
        if (!unmapped && !shortPad)
        {
            Abs(ABS_Z, 0, 255, 0, 0);
            Abs(ABS_RZ, 0, 255, 0, 0);
            if (s_HatProbe == "mixed") Abs(ABS_THROTTLE, -32768, 32767, 0, 0);
        }
        Abs(ABS_HAT0X, -1, 1, 0, 0, initial: shortPad ? 1 : 0);
        Abs(ABS_HAT0Y, -1, 1, 0, 0);
        if (unmapped)
        {
            Abs(ABS_HAT1X, -1, 1, 0, 0);
            Abs(ABS_HAT1Y, -1, 1, 0, 0);
        }
        var dev = new byte[92];
        BitConverter.GetBytes((ushort)0x03).CopyTo(dev, 0);
        BitConverter.GetBytes((ushort)(unmapped ? 0x1234 : shortPad ? 0x046d : 0x045e)).CopyTo(dev, 2);
        BitConverter.GetBytes((ushort)(unmapped ? 0x5421 : shortPad ? 0xc216 : 0x028e)).CopyTo(dev, 4);
        BitConverter.GetBytes((ushort)0x0110).CopyTo(dev, 6);
        Encoding.ASCII.GetBytes(unmapped ? "Probe Flight Stick" : shortPad ? "Logitech Dual Action" : "Microsoft X-Box 360 pad").CopyTo(dev, 8);
        if (ioctl(m_Fd, UI_DEV_SETUP, dev) < 0) return false;
        return ioctl(m_Fd, UI_DEV_CREATE, 0) >= 0;
    }

    void Emit(int type, int code, int value)
    {
        var e = new byte[24];
        BitConverter.GetBytes((ushort)type).CopyTo(e, 16);
        BitConverter.GetBytes((ushort)code).CopyTo(e, 18);
        BitConverter.GetBytes(value).CopyTo(e, 20);
        write(m_Fd, e, (IntPtr)e.Length);
    }

    void Send(params (int Type, int Code, int Value)[] events)
    {
        if (m_Fd < 0) return;
        foreach (var e in events) Emit(e.Type, e.Code, e.Value);
        Emit(EV_SYN, 0, 0);
    }

    void DestroyPad()
    {
        if (m_Fd < 0) return;
        ioctl(m_Fd, UI_DEV_DESTROY, 0);
        StopFfReader();
        close(m_Fd);
        m_Fd = -1;
    }

    /// <summary>The steps, by frame.</summary>
    void Step(int frame)
    {
        switch (frame)
        {
            case Create: Record("create", $"\"ok\":{B(CreatePad())}"); break;
            case 60: Send((EV_KEY, BTN_A, 1)); break;
            case 64: Send((EV_KEY, BTN_A, 0)); break;
            case 68: Send((EV_KEY, BTN_B, 1), (EV_KEY, BTN_Y, 1)); break;
            case 72: Send((EV_KEY, BTN_B, 0), (EV_KEY, BTN_Y, 0)); break;
            case 76: Send((EV_ABS, ABS_X, 32767)); break;
            case 80: Send((EV_ABS, ABS_Y, -32768)); break;
            case 84: Send((EV_ABS, ABS_X, -16384), (EV_ABS, ABS_Y, 8192)); break;
            case 88: Send((EV_ABS, ABS_X, 0), (EV_ABS, ABS_Y, 0)); break;
            case 92: Send((EV_ABS, ABS_RX, 20000), (EV_ABS, ABS_RY, -20000)); break;
            case 96: Send((EV_ABS, ABS_RX, 0), (EV_ABS, ABS_RY, 0)); break;
            case 100: Send((EV_ABS, ABS_Z, 255)); break;
            case 104: Send((EV_ABS, ABS_RZ, 128)); break;
            case 108: Send((EV_ABS, ABS_Z, 0), (EV_ABS, ABS_RZ, 0)); break;
            case 112: Send((EV_ABS, ABS_HAT0X, 1)); break;
            case 116: Send((EV_ABS, ABS_HAT0Y, -1)); break;
            case 120: Send((EV_ABS, ABS_HAT0X, 0), (EV_ABS, ABS_HAT0Y, 0)); break;
            case 124: Send((EV_KEY, BTN_START, 1), (EV_KEY, BTN_TL, 1), (EV_KEY, BTN_THUMBR, 1)); break;
            case 128: Send((EV_KEY, BTN_START, 0), (EV_KEY, BTN_TL, 0), (EV_KEY, BTN_THUMBR, 0)); break;
            case 132: Send((EV_KEY, BTN_SELECT, 1), (EV_KEY, BTN_X, 1)); break;
            case 136: Send((EV_KEY, BTN_SELECT, 0), (EV_KEY, BTN_X, 0)); break;
            case TouchStart: TouchSimulation.Enable(); break;
            case 158: Pointer(new Vector2(100, 200), true); break;
            case 161: Pointer(new Vector2(130, 180), true); break;
            case 164: Pointer(new Vector2(130, 180), false); break;
            case 167: Pointer(new Vector2(300, 100), true); break;
            case 168: Pointer(new Vector2(300, 100), false); break;
            case 172: TouchSimulation.Disable(); break;
            case Destroy: DestroyPad(); break;
        }
    }

    static void Pointer(Vector2 position, bool pressed)
    {
        if (Mouse.current == null) return;
        InputSystem.QueueStateEvent(Mouse.current, new MouseState { position = position, buttons = (ushort)(pressed ? 1 : 0) });
    }

    // ---------------------------------------------------------------- recording

    static string J(string s) => s == null ? "null" : "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n") + "\"";
    static string F(float v) => v.ToString("R", CultureInfo.InvariantCulture);
    static string B(bool v) => v ? "true" : "false";
    void Record(string kind, string body) => s_Out.Append("{\"frame\":").Append(m_Frame).Append(",\"case\":\"").Append(kind).Append("\",").Append(body).Append("}\n");

    static string Button(ButtonControl b) => b == null ? "null" : $"[{B(b.isPressed)},{B(b.wasPressedThisFrame)},{B(b.wasReleasedThisFrame)},{F(b.ReadValue())}]";
    static string Vec(Vector2Control c) => c == null ? "null" : $"[{F(c.ReadValue().x)},{F(c.ReadValue().y)}]";

    void LegacyAxes(string phase, string extra = "")
    {
        var axes = Enumerable.Range(0, 10).Select(i => F(Input.GetAxisRaw("ProbeAxis" + i)));
        Record(phase, $"\"axes\":[{string.Join(",", axes)}]{extra}");
    }

    void LegacyHatStep()
    {
        switch (m_Frame)
        {
            case Create: Record("create", $"\"ok\":{B(CreatePad(s_HatProbe == "stick"))}"); break;
            case 64: LegacyAxes("centered"); break;
            case 65: Send((EV_ABS, ABS_X, 32767), (EV_ABS, ABS_HAT0X, 1)); break;
            case 73: LegacyAxes("right"); break;
            case 74: Send((EV_ABS, ABS_X, 0), (EV_ABS, ABS_HAT0Y, -1)); break;
            case 82: LegacyAxes("upper-right"); break;
            case 83: Send((EV_ABS, ABS_HAT0X, -1), (EV_ABS, ABS_HAT0Y, 1)); break;
            case 91: LegacyAxes("lower-left"); break;
            case 92:
                Send((EV_ABS, ABS_HAT0X, 0), (EV_ABS, ABS_HAT0Y, 0), (EV_ABS, ABS_HAT1X, -1), (EV_ABS, ABS_HAT1Y, 1));
                break;
            case 100: LegacyAxes("second-lower-left"); break;
            case 101: Send((EV_ABS, ABS_HAT1X, 1), (EV_ABS, ABS_HAT1Y, -1)); break;
            case 109: LegacyAxes("second-upper-right"); break;
            case 110: DestroyPad(); break;
            case 138:
                LegacyAxes("unplugged");
                Record("complete", "\"ok\":true");
                Finish("legacy-hats.jsonl");
                break;
        }
    }

    int ReadInitialHat()
    {
        // UI_GET_SYSNAME with a 256-byte buffer and EVIOCGABS with an input_absinfo.
        const ulong UI_GET_SYSNAME = 0x8100552c, EVIOCGABS = 0x80184540;
        var name = new byte[256];
        if (ioctl(m_Fd, UI_GET_SYSNAME, name) < 0)
            throw new InvalidOperationException("Cannot identify the probe joystick in sysfs.");
        var sysname = Encoding.ASCII.GetString(name, 0, Array.IndexOf(name, (byte)0));
        var input = Path.Combine("/sys/devices/virtual/input", sysname);
        foreach (var evdev in Directory.GetDirectories(input, "event*"))
        {
            var fd = open(Path.Combine("/dev/input", Path.GetFileName(evdev)), 0x800);
            if (fd < 0) continue;
            try
            {
                var info = new byte[24];
                if (ioctl(fd, EVIOCGABS + ABS_HAT0X, info) >= 0)
                    return BitConverter.ToInt32(info, 0);
            }
            finally { close(fd); }
        }
        throw new InvalidOperationException("Cannot read the probe joystick's initial hat position.");
    }

    void ShortPadStep()
    {
        switch (m_Frame)
        {
            case Create:
                Record("create", $"\"ok\":{B(CreatePad(shortPad: true))}");
                break;
            case 64:
                LegacyAxes("held-at-discovery", $",\"kernelHat\":{ReadInitialHat()},\"product\":{J(Gamepad.current?.description.product)}");
                break;
            case 65: Send((EV_ABS, ABS_HAT0X, 0)); break;
            case 73: LegacyAxes("released"); break;
            case 74: Send((EV_ABS, ABS_HAT0X, 1)); break;
            case 82: LegacyAxes("pressed-after-discovery"); break;
            case 83: DestroyPad(); break;
            case 105:
                LegacyAxes("unplugged");
                Record("complete", "\"ok\":true");
                Finish("legacy-hats.jsonl");
                break;
        }
    }

    void MixedAxis(string phase)
    {
        var selectors = new[] { "ProbeAny", "ProbeAxis4", "ProbeSecond" };
        var axes = selectors.Select(name => F(Input.GetAxisRaw(name)));
        Record(phase, $"\"axes\":[{string.Join(",", axes)}]");
    }

    void MixedHatStep()
    {
        switch (m_Frame)
        {
            case Create:
                Record("create", $"\"ok\":{B(CreatePad())}");
                m_PadFd = m_Fd;
                break;
            case 40:
                Record("create-stick", $"\"ok\":{B(CreatePad(unmapped: true))}");
                m_StickFd = m_Fd;
                break;
            case 90:
                m_Fd = m_PadFd;
                Send((EV_ABS, ABS_Z, 96), (EV_ABS, ABS_RY, -20000), (EV_ABS, ABS_THROTTLE, 32767));
                break;
            case 98: Send((EV_ABS, ABS_Z, 128)); break;
            case 105:
                LegacyAxes("pad-analog");
                MixedAxis("pad-only");
                break;
            case 106:
                m_Fd = m_StickFd;
                Send((EV_ABS, ABS_HAT0X, -1));
                break;
            case 113: MixedAxis("both-active"); break;
            case 114:
                m_Fd = m_PadFd;
                Send((EV_ABS, ABS_HAT0X, -1));
                break;
            case 121: LegacyAxes("pad-left"); break;
            case 122: Send((EV_ABS, ABS_HAT0Y, 1)); break;
            case 129: LegacyAxes("pad-left-down"); break;
            case 130: Send((EV_ABS, ABS_HAT0X, 1), (EV_ABS, ABS_HAT0Y, -1)); break;
            case 137: LegacyAxes("pad-lower-left-to-upper-right"); break;
            case 138: Send((EV_ABS, ABS_HAT0Y, 1)); break;
            case 145: LegacyAxes("pad-y-only-reversal"); break;
            case 146: Send((EV_ABS, ABS_HAT0X, -1), (EV_ABS, ABS_HAT0Y, -1)); break;
            case 153: LegacyAxes("pad-lower-right-to-upper-left"); break;
            case 154: Send((EV_ABS, ABS_HAT0X, 1), (EV_ABS, ABS_HAT0Y, 1)); break;
            case 161: LegacyAxes("pad-upper-left-to-lower-right"); break;
            case 162:
                FinishMixedDevices();
                break;
            case 170:
                LegacyAxes("unplugged");
                Record("complete", "\"ok\":true");
                Finish("legacy-hats.jsonl");
                break;
        }
    }

    void FinishMixedDevices()
    {
        m_Fd = m_PadFd;
        DestroyPad();
        m_Fd = m_StickFd;
        DestroyPad();
        m_PadFd = m_StickFd = -1;
    }

    static void Finish(string file)
    {
        var dir = Environment.GetEnvironmentVariable("GAMEPAD_PROBE_OUT");
        Directory.CreateDirectory(dir);
        File.WriteAllText(Path.Combine(dir, file), s_Out.ToString());
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }

    [StructLayout(LayoutKind.Explicit, Size = 16)]
    struct ProbeRumbleCommand : IInputDeviceCommandInfo
    {
        public static UnityEngine.InputSystem.Utilities.FourCC Type => new UnityEngine.InputSystem.Utilities.FourCC('R', 'M', 'B', 'L');
        [FieldOffset(0)] public InputDeviceCommand baseCommand;
        [FieldOffset(8)] public float lowFrequency;
        [FieldOffset(12)] public float highFrequency;
        public UnityEngine.InputSystem.Utilities.FourCC typeStatic => Type;
        public static ProbeRumbleCommand Create(float low, float high) => new ProbeRumbleCommand
        {
            baseCommand = new InputDeviceCommand(Type, 16),
            lowFrequency = low,
            highFrequency = high,
        };
    }

    void RumbleStep(bool haptic)
    {
        switch (m_Frame)
        {
            case Create:
                Record("create", $"\"ok\":{B(CreateRumblePad(haptic))}");
                break;
            case 64:
            {
                var pad = Gamepad.current;
                Record("discovered", $"\"hasPad\":{B(pad != null)},\"product\":{J(pad?.description.product)}");
                break;
            }
            case 68:
            {
                var pad = Gamepad.current;
                long rc = -999;
                if (pad != null)
                {
                    var cmd = ProbeRumbleCommand.Create(0.1f, 0.3f);
                    rc = pad.ExecuteCommand(ref cmd);
                }
                System.Threading.Thread.Sleep(20);
                Record("cmd-basic", $"\"rc\":{rc},\"ff\":{TakeFfEvents()}");
                break;
            }
            case 70:
            {
                var pad = Gamepad.current;
                long rc = -999;
                if (pad != null)
                {
                    var cmd = ProbeRumbleCommand.Create(0.25f, 0.75f);
                    rc = pad.ExecuteCommand(ref cmd);
                }
                System.Threading.Thread.Sleep(20);
                Record("cmd-quarter", $"\"rc\":{rc},\"ff\":{TakeFfEvents()}");
                break;
            }
            case 72:
            {
                var pad = Gamepad.current;
                long rc = -999;
                if (pad != null)
                {
                    var cmd = ProbeRumbleCommand.Create(1.5f, -0.5f);
                    rc = pad.ExecuteCommand(ref cmd);
                }
                System.Threading.Thread.Sleep(20);
                Record("cmd-clamped", $"\"rc\":{rc},\"ff\":{TakeFfEvents()}");
                break;
            }
            case 76:
            {
                var pad = Gamepad.current;
                if (pad != null) pad.SetMotorSpeeds(0.2f, 0.4f);
                System.Threading.Thread.Sleep(20);
                Record("set-motors", $"\"ff\":{TakeFfEvents()}");
                break;
            }
            case 80:
            {
                var pad = Gamepad.current;
                if (pad != null) pad.PauseHaptics();
                System.Threading.Thread.Sleep(20);
                Record("pause", $"\"ff\":{TakeFfEvents()}");
                break;
            }
            case 84:
            {
                var pad = Gamepad.current;
                if (pad != null) pad.ResumeHaptics();
                System.Threading.Thread.Sleep(20);
                Record("resume", $"\"ff\":{TakeFfEvents()}");
                break;
            }
            case 88:
            {
                var pad = Gamepad.current;
                if (pad != null) pad.ResetHaptics();
                System.Threading.Thread.Sleep(20);
                Record("reset", $"\"ff\":{TakeFfEvents()}");
                break;
            }
            case 92:
                DestroyPad();
                break;
            case 112:
                Record("unplugged", $"\"gamepads\":{Gamepad.all.Count}");
                Record("complete", "\"ok\":true");
                Finish("rumble-joystick.jsonl");
                break;
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    struct RawLjoyState : IInputStateTypeInfo
    {
        public UnityEngine.InputSystem.Utilities.FourCC format => new UnityEngine.InputSystem.Utilities.FourCC('L', 'J', 'O', 'Y');
        public int w0, w1, w2, w3, w4, w5, w6, w7, w8, w9, w10, w11, w12, w13;
    }

    static string JoystickRaw(Joystick stick)
    {
        if (stick == null) return "null";
        stick.CopyState(out RawLjoyState s);
        return $"[{s.w0},{s.w1},{s.w2},{s.w3},{s.w4},{s.w5},{s.w6},{s.w7},{s.w8},{s.w9},{s.w10},{s.w11},{s.w12},{s.w13}]";
    }

    static string JoystickSnapshot(Joystick stick)
    {
        if (stick == null) return "null";
        var prefix = "/" + stick.name + "/";
        var vals = new List<string>();
        foreach (var c in stick.allControls)
        {
            var key = c.path.StartsWith(prefix, StringComparison.Ordinal) ? c.path.Substring(prefix.Length) : c.path;
            if (c is ButtonControl b)
                vals.Add($"{J(key)}:{F(b.ReadValue())}");
            else if (c is AxisControl a)
                vals.Add($"{J(key)}:{F(a.ReadValue())}");
            else if (c is Vector2Control v)
                vals.Add($"{J(key)}:{Vec(v)}");
        }
        return "{" + string.Join(",", vals) + "}";
    }

    void RecordStick(string phase)
    {
        var stick = Joystick.current;
        Record(phase, $"\"values\":{JoystickSnapshot(stick)},\"raw\":{JoystickRaw(stick)}");
    }

    void RichJoystickStep()
    {
        switch (m_Frame)
        {
            case Create:
                Record("create", $"\"ok\":{B(CreateRichStick())}");
                break;
            case 64:
            {
                var stick = Joystick.current;
                var d = stick?.description ?? default;
                var controls = stick == null ? "[]" : "[" + string.Join(",", stick.allControls.Select(c =>
                    $"{{\"name\":{J(c.name)},\"path\":{J(c.path)},\"layout\":{J(c.layout)},\"format\":{J(c.stateBlock.format.ToString())},\"byteOffset\":{c.stateBlock.byteOffset},\"bitOffset\":{c.stateBlock.bitOffset},\"sizeInBits\":{c.stateBlock.sizeInBits}}}")) + "]";
                Record("discovered", $"\"count\":{Joystick.all.Count},\"gamepads\":{Gamepad.all.Count},\"name\":{J(stick?.name)},\"layout\":{J(stick?.layout)},\"interface\":{J(d.interfaceName)},\"deviceClass\":{J(d.deviceClass)},\"product\":{J(d.product)},\"manufacturer\":{J(d.manufacturer)},\"version\":{J(d.version)},\"serial\":{J(d.serial)},\"capabilities\":{J(d.capabilities)},\"controls\":{controls}");
                RecordStick("rest");
                break;
            }
            case 68:
                Send((EV_KEY, 0x120, 1), (EV_KEY, 0x127, 1), (EV_KEY, 0x130, 1), (EV_KEY, 0x132, 1));
                break;
            case 76:
                RecordStick("buttons-down");
                Send((EV_KEY, 0x120, 0), (EV_KEY, 0x127, 0), (EV_KEY, 0x130, 0), (EV_KEY, 0x132, 0));
                break;
            case 84:
                RecordStick("buttons-up");
                Send((EV_ABS, ABS_X, 32767), (EV_ABS, ABS_Y, -32768), (EV_ABS, ABS_Z, 16384),
                     (EV_ABS, ABS_RX, -16384), (EV_ABS, ABS_RY, 8192), (EV_ABS, ABS_RZ, -8192));
                break;
            case 86:
                Send((EV_ABS, ABS_THROTTLE, 32767));
                break;
            case 94:
                RecordStick("axes-moved");
                Send((EV_ABS, ABS_X, 0), (EV_ABS, ABS_Y, 0), (EV_ABS, ABS_Z, 0),
                     (EV_ABS, ABS_RX, 0), (EV_ABS, ABS_RY, 0), (EV_ABS, ABS_RZ, 0));
                break;
            case 96:
                Send((EV_ABS, ABS_THROTTLE, 0), (EV_ABS, ABS_HAT0X, 1), (EV_ABS, ABS_HAT0Y, -1));
                break;
            case 104:
                RecordStick("hat0-up-right");
                Send((EV_ABS, ABS_HAT0X, -1), (EV_ABS, ABS_HAT0Y, 1), (EV_ABS, ABS_HAT1X, 1), (EV_ABS, ABS_HAT1Y, 1));
                break;
            case 112:
                RecordStick("hat0-dl-hat1-dr");
                Send((EV_ABS, ABS_HAT0X, 0), (EV_ABS, ABS_HAT0Y, 0), (EV_ABS, ABS_HAT1X, 0), (EV_ABS, ABS_HAT1Y, 0));
                break;
            case 120:
                RecordStick("hats-centered");
                DestroyPad();
                break;
            case 142:
                Record("unplugged", $"\"count\":{Joystick.all.Count}");
                Record("complete", "\"ok\":true");
                Finish("rumble-joystick.jsonl");
                break;
        }
    }

    void Update()
    {
        // Frames take at least 16 ms, so the pad's hotplug (udev, then SDL) lands on the same
        // frames however fast the frames run.
        System.Threading.Thread.Sleep(16);
        m_Frame++;
        if (s_ExtraProbe != null)
        {
            if (s_ExtraProbe == "rumble") RumbleStep(haptic: true);
            else if (s_ExtraProbe == "rumble-nohaptic") RumbleStep(haptic: false);
            else if (s_ExtraProbe == "joystick") RichJoystickStep();
            else if (s_ExtraProbe == "pen") PenStep();
            else if (s_ExtraProbe == "macos-pen") MacPenStep();
            else if (s_ExtraProbe == "macos-pen-inputsystem") MacPenInputSystemStep();
            else if (s_ExtraProbe == "macos-pen-batch-h1") MacPenBatchStep("macos-pen-batch-h1.jsonl", recordDeviceCount: false);
            else if (s_ExtraProbe == "macos-pen-legacy-only") MacPenBatchStep("macos-pen-legacy-only.jsonl", recordDeviceCount: true);
            else if (s_ExtraProbe == "macos-pen-both-batch") MacPenBatchStep("macos-pen-both-batch.jsonl", recordDeviceCount: false);
            return;
        }
        if (s_HatProbe != null)
        {
            if (s_HatProbe == "mixed") MixedHatStep();
            else if (s_HatProbe == "short") ShortPadStep();
            else LegacyHatStep();
            return;
        }
        Step(m_Frame);
        var devices = string.Join(",", InputSystem.devices.Select(d =>
            $"{{\"name\":{J(d.name)},\"layout\":{J(d.layout)},\"type\":{J(d.GetType().FullName)},\"interface\":{J(d.description.interfaceName)},\"product\":{J(d.description.product)}," +
            $"\"manufacturer\":{J(d.description.manufacturer)},\"deviceClass\":{J(d.description.deviceClass)},\"version\":{J(d.description.version)},\"serial\":{J(d.description.serial)}," +
            $"\"capabilities\":{J(d.description.capabilities)},\"controls\":{d.allControls.Count}}}"));
        if (devices != m_LastDevices)
        {
            m_LastDevices = devices;
            Record("devices", $"\"devices\":[{devices}],\"gamepads\":{Gamepad.all.Count},\"joysticks\":{Joystick.all.Count}");
        }
        var pad = Gamepad.current;
        if (pad != null && pad.added)
        {
            Record("gamepad", $"\"name\":{J(pad.name)},\"south\":{Button(pad.buttonSouth)},\"east\":{Button(pad.buttonEast)},\"west\":{Button(pad.buttonWest)},\"north\":{Button(pad.buttonNorth)}," +
                $"\"lb\":{Button(pad.leftShoulder)},\"rb\":{Button(pad.rightShoulder)},\"lt\":{Button(pad.leftTrigger)},\"rt\":{Button(pad.rightTrigger)},\"start\":{Button(pad.startButton)},\"select\":{Button(pad.selectButton)}," +
                $"\"ls\":{Button(pad.leftStickButton)},\"rs\":{Button(pad.rightStickButton)},\"left\":{Vec(pad.leftStick)},\"right\":{Vec(pad.rightStick)},\"dpad\":{Vec(pad.dpad)}," +
                $"\"lastUpdate\":{F((float)(pad.lastUpdateTime > 0 ? 1 : 0))}");
        }
        var stick = Joystick.current;
        if (stick != null && stick.added)
            Record("joystick", $"\"name\":{J(stick.name)},\"trigger\":{Button(stick.trigger)},\"stick\":{Vec(stick.stick)}");
        if (m_Frame >= TouchStart && m_Frame <= TouchEnd)
        {
            var screen = Touchscreen.current;
            string touch = "null";
            if (screen != null)
            {
                var t = screen.primaryTouch;
                touch = $"{{\"name\":{J(screen.name)},\"added\":{B(screen.added)},\"pressed\":{B(t.press.isPressed)},\"phase\":{J(t.phase.ReadValue().ToString())},\"position\":{Vec(t.position)}," +
                    $"\"delta\":{Vec(t.delta)},\"start\":{Vec(t.startPosition)},\"id\":{t.touchId.ReadValue()},\"tap\":{B(t.tap.isPressed)},\"tapCount\":{t.tapCount.ReadValue()}," +
                    $"\"active\":{screen.touches.Count(x => x.isInProgress)}}}";
            }
            Record("touch", $"\"touchscreen\":{touch},\"simulation\":{B(TouchSimulation.instance != null && TouchSimulation.instance.enabled)},\"touchCount\":{Input.touchCount},\"touchSupported\":{B(Input.touchSupported)}," +
                $"\"multiTouch\":{B(Input.multiTouchEnabled)},\"mousePresent\":{B(Input.mousePresent)},\"simulateMouse\":{B(Input.simulateMouseWithTouches)},\"pressure\":{B(Input.touchPressureSupported)},\"stylus\":{B(Input.stylusTouchSupported)}");
        }
        var names = Input.GetJoystickNames();
        var keys = Enumerable.Range(0, 12).Where(i => Input.GetKey(KeyCode.JoystickButton0 + i)).Select(i => i.ToString(CultureInfo.InvariantCulture));
        var downs = Enumerable.Range(0, 12).Where(i => Input.GetKeyDown(KeyCode.JoystickButton0 + i)).Select(i => i.ToString(CultureInfo.InvariantCulture));
        var joy1 = Enumerable.Range(0, 12).Where(i => Input.GetKey(KeyCode.Joystick1Button0 + i)).Select(i => i.ToString(CultureInfo.InvariantCulture));
        string Axis(string axis) { try { return F(Input.GetAxisRaw(axis)); } catch (Exception e) { return J(e.GetType().Name); } }
        string Btn(string button) { try { return B(Input.GetButton(button)); } catch (Exception e) { return J(e.GetType().Name); } }
        Record("legacy", $"\"names\":[{string.Join(",", names.Select(J))}],\"keys\":[{string.Join(",", keys)}],\"downs\":[{string.Join(",", downs)}],\"joy1\":[{string.Join(",", joy1)}]," +
            $"\"horizontal\":{Axis("Horizontal")},\"vertical\":{Axis("Vertical")},\"fire1\":{Btn("Fire1")},\"jump\":{Btn("Jump")},\"submit\":{Btn("Submit")},\"cancel\":{Btn("Cancel")}");
        if (m_Frame == End) Finish("gamepad.jsonl");
    }

    void OnDestroy()
    {
        if (s_HatProbe == "mixed") FinishMixedDevices();
        else DestroyPad();
    }
}

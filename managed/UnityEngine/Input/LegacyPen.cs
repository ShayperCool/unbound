using System;
using Unbound.Runtime;

namespace UnityEngine
{
    public enum PenEventType
    {
        NoContact = 0,
        PenDown = 1,
        PenUp = 2,
    }

    [System.Flags]
    public enum PenStatus
    {
        None = 0,
        Contact = 1,
        Barrel = 2,
        Inverted = 4,
        Eraser = 8,
    }

    /// <summary>A pen sample of the legacy Input Manager.</summary>
    public partial struct PenData
    {
        public Vector2 position;
        public Vector2 tilt;
        public PenStatus penStatus;
        public float twist;
        public float pressure;
        public PenEventType contactType;
        public Vector2 deltaPos;
    }

    /// <summary>Pen input of the legacy Input Manager. On Linux Unity 6000.0.71f1 with the legacy
    /// Input Manager enabled (<c>tests/projects/gamepad</c> <c>linux_pen.py</c>) and on macOS Unity
    /// 6000.0.71f1 across <c>activeInputHandler</c> 0, 1, and 2 (<c>macos_pen.py</c>), Unity
    /// delivers no legacy pen events: <c>penEventCount</c> is 0, <c>GetPenEvent</c> throws
    /// <see cref="ArgumentException"/>, <c>GetLastPenContactEvent</c> returns default,
    /// <c>ResetPenEvents</c>/<c>ClearLastPenContactEvent</c> are silent no-ops, and all five
    /// enforce the main thread (never throwing <see cref="InvalidOperationException"/> under
    /// <c>activeInputHandler == 1</c> on macOS 6000.0). Linux with <c>activeInputHandler == 1</c>,
    /// other platforms, and other release families remain unmeasured and keep the diagnostic
    /// warnings.</summary>
    public partial class Input
    {
        static bool LegacyPenActive => Compat.MacPenMeasured || (Compat.LegacyPenMeasured && !s_InputManagerDisabled);

        /// <summary>The last pen contact, for the engine's own UI input (which must not warn).</summary>
        internal static PenData LastPenContact => default;

        public static int penEventCount
        {
            get
            {
                if (LegacyPenActive)
                {
                    MainThreadCheck.Check("get_penEventCount");
                    return 0;
                }
                Stubs.Ignored("Input.penEventCount", "is not captured yet: no pen events are read");
                return 0;
            }
        }

        public static PenData GetPenEvent(int index)
        {
            if (LegacyPenActive)
            {
                MainThreadCheck.Check("GetPenEvent");
                throw new ArgumentException("Invalid pen event index.");
            }
            Stubs.Ignored("Input.GetPenEvent", "is not captured yet: no pen events are read");
            return default;
        }

        public static PenData GetLastPenContactEvent()
        {
            if (LegacyPenActive)
            {
                MainThreadCheck.Check("GetLastPenContactEvent");
                return LastPenContact;
            }
            Stubs.Ignored("Input.GetLastPenContactEvent", "is not captured yet: no pen events are read");
            return LastPenContact;
        }

        public static void ResetPenEvents()
        {
            if (LegacyPenActive)
            {
                MainThreadCheck.Check("ResetPenEvents");
                return;
            }
            Stubs.Ignored("Input.ResetPenEvents", "is not captured yet: no pen events are read");
        }

        public static void ClearLastPenContactEvent()
        {
            if (LegacyPenActive)
            {
                MainThreadCheck.Check("ClearLastPenContactEvent");
                return;
            }
            Stubs.Ignored("Input.ClearLastPenContactEvent", "is not captured yet: no pen events are read");
        }
    }
}

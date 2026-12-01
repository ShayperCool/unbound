using Unbound.Runtime;

namespace UnityEngine
{
    /// <summary>
    /// Events a <see cref="UnityEditor.GUIView"/> opts into receiving and laying out
    /// (Unity 6000.0 <c>Modules/IMGUI/EventInterests.cs</c>).
    /// </summary>
    internal partial struct EventInterests
    {
        bool m_WantsMouseMove;
        bool m_WantsMouseEnterLeaveWindow;
        bool m_WantsLessLayoutEvents;

        public bool wantsMouseMove
        {
            [Unbound.ImplementedIn("6000.0")]
            readonly get
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.EventInterests.wantsMouseMove");
                    return default;
                }
                return m_WantsMouseMove;
            }
            [Unbound.ImplementedIn("6000.0")]
            set
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.EventInterests.wantsMouseMove");
                    return;
                }
                m_WantsMouseMove = value;
            }
        }

        public bool wantsMouseEnterLeaveWindow
        {
            [Unbound.ImplementedIn("6000.0")]
            readonly get
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.EventInterests.wantsMouseEnterLeaveWindow");
                    return default;
                }
                return m_WantsMouseEnterLeaveWindow;
            }
            [Unbound.ImplementedIn("6000.0")]
            set
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.EventInterests.wantsMouseEnterLeaveWindow");
                    return;
                }
                m_WantsMouseEnterLeaveWindow = value;
            }
        }

        public bool wantsLessLayoutEvents
        {
            [Unbound.ImplementedIn("6000.0")]
            readonly get
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.EventInterests.wantsLessLayoutEvents");
                    return default;
                }
                return m_WantsLessLayoutEvents;
            }
            [Unbound.ImplementedIn("6000.0")]
            set
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.EventInterests.wantsLessLayoutEvents");
                    return;
                }
                m_WantsLessLayoutEvents = value;
            }
        }

        [Unbound.ImplementedIn("6000.0")]
        public bool WantsEvent(EventType type)
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEngine.EventInterests.WantsEvent");
                return default;
            }
            switch (type)
            {
                case EventType.MouseMove:
                    return wantsMouseMove;
                case EventType.MouseEnterWindow:
                case EventType.MouseLeaveWindow:
                    return wantsMouseEnterLeaveWindow;
                default:
                    return true;
            }
        }

        [Unbound.ImplementedIn("6000.0")]
        public bool WantsLayoutPass(EventType type)
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEngine.EventInterests.WantsLayoutPass");
                return default;
            }
            if (!wantsLessLayoutEvents)
                return true;

            switch (type)
            {
                case EventType.Repaint:
                case EventType.ExecuteCommand:
                    return true;

                case EventType.KeyDown:
                case EventType.KeyUp:
                    return GUIUtility.textFieldInput;

                case EventType.MouseDown:
                case EventType.MouseUp:
                    return wantsMouseMove;

                case EventType.MouseEnterWindow:
                case EventType.MouseLeaveWindow:
                    return wantsMouseEnterLeaveWindow;
            }

            return false;
        }
    }
}

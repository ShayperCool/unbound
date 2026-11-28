using System;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Events;

namespace UnityEditor
{
    public sealed partial class EditorGUIUtility : GUIUtility
    {
        [Serializable]
        internal partial class EditorLockTrackerWithActiveEditorTracker : EditorLockTracker
        {
            [SerializeField, HideInInspector]
            ActiveEditorTracker m_Tracker;

            public EditorLockTrackerWithActiveEditorTracker() { }

            internal override bool isLocked
            {
                [Unbound.ImplementedIn(Compat.EditorGuiHelpersFamily)]
                get
                {
                    if (!Compat.EditorGuiHelpersMeasured)
                    {
                        Stubs.NotImplemented("UnityEditor.EditorGUIUtility.EditorLockTrackerWithActiveEditorTracker.isLocked");
                        return default;
                    }
                    if (m_Tracker != null)
                    {
                        base.isLocked = m_Tracker.isLocked;
                        return m_Tracker.isLocked;
                    }
                    return base.isLocked;
                }
                [Unbound.ImplementedIn(Compat.EditorGuiHelpersFamily)]
                set
                {
                    if (!Compat.EditorGuiHelpersMeasured)
                    {
                        Stubs.NotImplemented("UnityEditor.EditorGUIUtility.EditorLockTrackerWithActiveEditorTracker.isLocked");
                        return;
                    }
                    if (m_Tracker != null)
                        m_Tracker.isLocked = value;
                    base.isLocked = value;
                }
            }

            internal ActiveEditorTracker tracker
            {
                [Unbound.ImplementedIn(Compat.EditorGuiHelpersFamily)]
                get
                {
                    if (!Compat.EditorGuiHelpersMeasured)
                    {
                        Stubs.NotImplemented("UnityEditor.EditorGUIUtility.EditorLockTrackerWithActiveEditorTracker.tracker");
                        return default;
                    }
                    return m_Tracker;
                }
                [Unbound.ImplementedIn(Compat.EditorGuiHelpersFamily)]
                set
                {
                    if (!Compat.EditorGuiHelpersMeasured)
                    {
                        Stubs.NotImplemented("UnityEditor.EditorGUIUtility.EditorLockTrackerWithActiveEditorTracker.tracker");
                        return;
                    }
                    m_Tracker = value;
                    if (m_Tracker != null)
                        isLocked = m_Tracker.isLocked;
                }
            }
        }

        [Serializable]
        internal partial class EditorLockTracker
        {
            [Serializable]
            public partial class LockStateEvent : UnityEvent<bool>
            {
                public LockStateEvent() { }
            }

            [HideInInspector]
            internal LockStateEvent lockStateChanged = new LockStateEvent();

            const string k_LockMenuText = "Lock";
            static GUIContent s_LockMenuGUIContent;
            static GUIContent LockMenuGUIContent => s_LockMenuGUIContent ??= TrTextContent(k_LockMenuText);

            [SerializeField, HideInInspector]
            bool m_IsLocked;
            readonly PingData m_Ping = new PingData();

            public EditorLockTracker() { }

            internal virtual bool isLocked
            {
                [Unbound.ImplementedIn(Compat.EditorGuiHelpersFamily)]
                get
                {
                    if (!Compat.EditorGuiHelpersMeasured)
                    {
                        Stubs.NotImplemented("UnityEditor.EditorGUIUtility.EditorLockTracker.isLocked");
                        return default;
                    }
                    return m_IsLocked;
                }
                [Unbound.ImplementedIn(Compat.EditorGuiHelpersFamily)]
                set
                {
                    if (!Compat.EditorGuiHelpersMeasured)
                    {
                        Stubs.NotImplemented("UnityEditor.EditorGUIUtility.EditorLockTracker.isLocked");
                        return;
                    }
                    bool wasLocked = m_IsLocked;
                    m_IsLocked = value;
                    if (wasLocked != m_IsLocked)
                        lockStateChanged.Invoke(m_IsLocked);
                }
            }

            [Unbound.ImplementedIn(Compat.EditorGuiHelpersFamily)]
            internal virtual void AddItemsToMenu(GenericMenu menu, bool disabled = false)
            {
                if (!Compat.EditorGuiHelpersMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.EditorGUIUtility.EditorLockTracker.AddItemsToMenu");
                    return;
                }
                if (disabled)
                    menu.AddDisabledItem(LockMenuGUIContent);
                else
                    menu.AddItem(LockMenuGUIContent, isLocked, FlipLocked);
            }

            [Unbound.ImplementedIn(Compat.EditorGuiHelpersFamily)]
            internal virtual void PingIcon()
            {
                if (!Compat.EditorGuiHelpersMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.EditorGUIUtility.EditorLockTracker.PingIcon");
                    return;
                }
                m_Ping.isPinging = true;
                if (m_Ping.m_PingStyle == null)
                {
                    m_Ping.m_PingStyle = new GUIStyle("TV Ping");
                    m_Ping.m_PingStyle.padding = new RectOffset(8, 0, 0, 0);
                }
            }

            [Unbound.ImplementedIn(Compat.EditorGuiHelpersFamily)]
            internal virtual void StopPingIcon()
            {
                if (!Compat.EditorGuiHelpersMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.EditorGUIUtility.EditorLockTracker.StopPingIcon");
                    return;
                }
                m_Ping.isPinging = false;
            }

            [Unbound.ImplementedIn(Compat.EditorGuiHelpersFamily)]
            internal bool ShowButton(Rect position, GUIStyle lockButtonStyle, bool disabled = false)
            {
                if (!Compat.EditorGuiHelpersMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.EditorGUIUtility.EditorLockTracker.ShowButton");
                    return default;
                }
                using (new EditorGUI.DisabledScope(disabled))
                {
                    EditorGUI.BeginChangeCheck();
                    bool newLock = GUI.Toggle(position, isLocked, GUIContent.none, lockButtonStyle);

                    if (m_Ping.isPinging && Event.current.type == EventType.Layout)
                    {
                        m_Ping.m_ContentRect = position;
                        m_Ping.m_ContentRect.width *= 2f;
                        var view = GUIView.current;
                        m_Ping.m_AvailableWidth = view != null ? view.position.width : Screen.width;
                        m_Ping.m_ContentDraw = r => GUI.Toggle(r, newLock, GUIContent.none, lockButtonStyle);
                    }

                    m_Ping.HandlePing();

                    if (EditorGUI.EndChangeCheck())
                    {
                        if (newLock != isLocked)
                        {
                            FlipLocked();
                            m_Ping.isPinging = false;
                        }
                    }
                }
                return m_Ping.isPinging;
            }

            void FlipLocked() => isLocked = !isLocked;
        }
    }
}

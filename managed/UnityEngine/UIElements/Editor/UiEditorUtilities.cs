using System;
using System.Collections.Generic;
using UnityEditor;
using UnityEngine.UIElements;

namespace UnityEditor.UIElements
{
    /// <summary>Per-window UI Toolkit anti-aliasing configuration (matches the Unity 6000.0.71f1
    /// Editor, tests/projects/uitknav uitk.aa.*).</summary>
    public static partial class UIElementsEntryPoint
    {
        public static void SetAntiAliasing(this EditorWindow window, int aa) => window.antiAliasing = aa;

        public static int GetAntiAliasing(this EditorWindow window) => window.antiAliasing;
    }

    /// <summary>Per-window panel rendering reset flag on asset change (matches the Unity 6000.0.71f1
    /// Editor, tests/projects/uitknav uitk.amu.*).</summary>
    public static partial class AssetMonitoringUtilities
    {
        public static bool GetResetPanelRenderingOnAssetChange(EditorWindow window) =>
            window.resetPanelRenderingOnAssetChange;

        public static void SetResetPanelRenderingOnAssetChange(EditorWindow window, bool reset) =>
            window.resetPanelRenderingOnAssetChange = reset;
    }
}

namespace Unity.UI.Builder
{
    /// <summary>UI Builder hierarchy lookup helpers (matches the Unity 6000.0.71f1 Editor,
    /// tests/projects/uitknav uitk.vee.*).</summary>
    internal static partial class VisualElementExtensions
    {
        public static VisualElement GetFirstAncestorWithClass(this VisualElement element, string className)
        {
            if (element == null || string.IsNullOrEmpty(className)) return null;
            for (var cur = element; cur != null; cur = cur.parent)
                if (cur.ClassListContains(className)) return cur;
            return null;
        }
    }
}

namespace UnityEngine.UIElements
{
    internal partial interface IUIElementsUtility
    {
        bool TakeCapture();
        bool ReleaseCapture();
        bool ProcessEvent(int instanceID, IntPtr nativeEventPtr, ref bool eventHandled);
        bool CleanupRoots();
        bool EndContainerGUIFromException(Exception exception);
        bool MakeCurrentIMGUIContainerDirty();
        void UpdateSchedulers();
        void RequestRepaintForPanels(Action<ScriptableObject> repaintCallback);
    }

    internal partial class UIElementsUtility : IUIElementsUtility
    {
        internal static Action<IMGUIContainer> s_BeginContainerCallback;
        internal static Action<IMGUIContainer> s_EndContainerCallback;
        internal static bool s_EnableOSXContextualMenuEventsOnNonOSXPlatforms;

        /// <summary>Whether contextual menus trigger on pointer press (and Ctrl+left press), as on macOS
        /// (matches the Unity 6000.0.71f1 Editor, tests/projects/uitkmacoscontext macos profile).</summary>
        public static bool isOSXContextualMenuPlatform
        {
            get
            {
                var platform = Application.platform;
                return platform == RuntimePlatform.OSXEditor
                    || platform == RuntimePlatform.OSXPlayer
                    || (Unbound.Runtime.Compat.UitkRuntimeControlsMeasured && s_EnableOSXContextualMenuEventsOnNonOSXPlatforms);
            }
        }

        internal static void EnableOSXContextualMenuEventsOnNonOSXPlatforms() =>
            s_EnableOSXContextualMenuEventsOnNonOSXPlatforms = true;

        internal static void ResetOSXContextualMenuEventsOnNonOSXPlatforms() =>
            s_EnableOSXContextualMenuEventsOnNonOSXPlatforms = false;

        static readonly Stack<IMGUIContainer> s_ContainerStack = new Stack<IMGUIContainer>();

        internal static IMGUIContainer GetCurrentIMGUIContainer() =>
            s_ContainerStack.Count > 0 ? s_ContainerStack.Peek() : null;

        internal static void PushContainer(IMGUIContainer container)
        {
            s_ContainerStack.Push(container);
            try
            {
                s_BeginContainerCallback?.Invoke(container);
            }
            catch
            {
                if (s_ContainerStack.Count > 0 && ReferenceEquals(s_ContainerStack.Peek(), container))
                    s_ContainerStack.Pop();
                throw;
            }
        }

        internal static void PopContainer()
        {
            if (s_ContainerStack.Count == 0) return;
            var top = s_ContainerStack.Peek();
            try
            {
                s_EndContainerCallback?.Invoke(top);
            }
            finally
            {
                if (s_ContainerStack.Count > 0) s_ContainerStack.Pop();
            }
        }

        internal static void ClearContainerStack() => s_ContainerStack.Clear();

        [Unbound.Stub] bool IUIElementsUtility.TakeCapture() { Unbound.Runtime.Stubs.NotImplemented("UnityEngine.UIElements.UIElementsUtility.TakeCapture"); return default; }
        [Unbound.Stub] bool IUIElementsUtility.ReleaseCapture() { Unbound.Runtime.Stubs.NotImplemented("UnityEngine.UIElements.UIElementsUtility.ReleaseCapture"); return default; }
        [Unbound.Stub] bool IUIElementsUtility.ProcessEvent(int instanceID, IntPtr nativeEventPtr, ref bool eventHandled) { Unbound.Runtime.Stubs.NotImplemented("UnityEngine.UIElements.UIElementsUtility.ProcessEvent"); return default; }
        [Unbound.Stub] bool IUIElementsUtility.CleanupRoots() { Unbound.Runtime.Stubs.NotImplemented("UnityEngine.UIElements.UIElementsUtility.CleanupRoots"); return default; }
        [Unbound.Stub] bool IUIElementsUtility.EndContainerGUIFromException(Exception exception) { Unbound.Runtime.Stubs.NotImplemented("UnityEngine.UIElements.UIElementsUtility.EndContainerGUIFromException"); return default; }
        [Unbound.Stub] bool IUIElementsUtility.MakeCurrentIMGUIContainerDirty() { Unbound.Runtime.Stubs.NotImplemented("UnityEngine.UIElements.UIElementsUtility.MakeCurrentIMGUIContainerDirty"); return default; }
        [Unbound.Stub] void IUIElementsUtility.UpdateSchedulers() { Unbound.Runtime.Stubs.NotImplemented("UnityEngine.UIElements.UIElementsUtility.UpdateSchedulers"); }
        [Unbound.Stub] void IUIElementsUtility.RequestRepaintForPanels(Action<ScriptableObject> repaintCallback) { Unbound.Runtime.Stubs.NotImplemented("UnityEngine.UIElements.UIElementsUtility.RequestRepaintForPanels"); }
    }
}

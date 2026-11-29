using System;
using Unbound.Runtime;
using UnityEditor.EditorTools;
using UnityEngine;

namespace UnityEditor
{
    public enum ViewTool
    {
        None = -1,
        Orbit = 0,
        Pan = 1,
        Zoom = 2,
        FPS = 3,
    }

    public enum Tool
    {
        View = 0,
        Move = 1,
        Rotate = 2,
        Scale = 3,
        Rect = 4,
        Transform = 5,
        Custom = 6,
        None = -1,
    }

    public enum PivotMode
    {
        Center = 0,
        Pivot = 1,
    }

    public enum PivotRotation
    {
        Local = 0,
        Global = 1,
    }

    /// <summary>The scene view's tools: the active one, view/hidden flags, handle transform state
    /// and the handle pivot settings, kept in the Editor preferences "PivotMode", "PivotRotation"
    /// and "RectBlueprintMode" as the Editor keeps them, with the events the Editor raises when
    /// they change (measured: tests/projects/editorload tools.*, tests/projects/editortoolsapi).
    /// No scene view draws them.</summary>
    public sealed partial class Tools
    {
        internal static ViewTool s_LockedViewTool = ViewTool.None;
        internal static int s_ButtonDown = -1;
        internal static bool s_Hidden;
        internal static bool vertexDragging;
        internal static Vector3 handleOffset;
        internal static Vector3 localHandleOffset;

        static PivotMode? s_PivotMode;
        static PivotRotation? s_PivotRotation;
        static bool? s_RectBlueprintMode;
        static ViewTool s_ViewTool = ViewTool.Pan;
        static Quaternion s_GlobalHandleRotation = Quaternion.identity;
        static Vector3 s_HandlePosition;
        static bool s_HandlePositionComputed;
        static Vector3 s_LockHandlePosition;
        static bool s_LockHandlePositionActive;

        static Tools()
        {
            Selection.selectionChanged += OnSelectionChange;
            Undo.undoRedoEvent += OnUndoRedo;
        }

        public static Tool current
        {
            get => ToolManager.Current;
            set => ToolManager.Select(value);
        }

        /// <summary>Raised when the pivot mode changes to another value.</summary>
        public static event Action pivotModeChanged;

        /// <summary>Raised when the pivot rotation changes to another value.</summary>
        public static event Action pivotRotationChanged;

        /// <summary>Raised when the active view tool changes to another value.</summary>
        public static event Action viewToolChanged;

        public static ViewTool viewTool
        {
            get => s_ViewTool;
            set
            {
                if (s_ViewTool == value) return;
                s_ViewTool = value;
                viewToolChanged?.Invoke();
            }
        }

        /// <summary>Whether the view tool is active: either locked to a non-None view tool or the
        /// active tool is <see cref="Tool.View"/> (matches Unity 6000.0.71f1, tests/projects/editortoolsapi).</summary>
        public static bool viewToolActive => s_LockedViewTool != ViewTool.None || current == Tool.View;

        public static bool hidden
        {
            get => s_Hidden;
            set => s_Hidden = value;
        }

        public static bool rectBlueprintMode
        {
            get => s_RectBlueprintMode ??= EditorPrefs.GetBool("RectBlueprintMode", false);
            set
            {
                if (rectBlueprintMode == value) return;
                s_RectBlueprintMode = value;
                EditorPrefs.SetBool("RectBlueprintMode", value);
            }
        }

        public static PivotMode pivotMode
        {
            get => s_PivotMode ??= (PivotMode)EditorPrefs.GetInt("PivotMode", 0);
            set
            {
                if (pivotMode == value) return;
                s_PivotMode = value;
                EditorPrefs.SetInt("PivotMode", (int)value);
                InvalidateHandlePosition();
                pivotModeChanged?.Invoke();
            }
        }

        internal static int GetPivotMode() => (int)pivotMode;

        public static PivotRotation pivotRotation
        {
            get => s_PivotRotation ??= (PivotRotation)EditorPrefs.GetInt("PivotRotation", 0);
            set
            {
                if (pivotRotation == value) return;
                s_PivotRotation = value;
                EditorPrefs.SetInt("PivotRotation", (int)value);
                pivotRotationChanged?.Invoke();
            }
        }

        public static Quaternion handleRotation
        {
            get => pivotRotation switch
            {
                PivotRotation.Global => s_GlobalHandleRotation,
                PivotRotation.Local => handleLocalRotation,
                _ => Quaternion.identity,
            };
            set
            {
                if (pivotRotation == PivotRotation.Global)
                    s_GlobalHandleRotation = value;
            }
        }

        static bool SupportsRectLayout(Transform t) => t is RectTransform && t.parent is RectTransform;

        internal static Quaternion handleLocalRotation
        {
            get
            {
                Transform t = Selection.activeTransform;
                if (t == null) return Quaternion.identity;
                if (rectBlueprintMode && SupportsRectLayout(t))
                    return t.parent.rotation;
                return t.rotation;
            }
        }

        internal static Vector3 cachedHandlePosition
        {
            get
            {
                if (!s_HandlePositionComputed)
                {
                    s_HandlePosition = GetHandlePosition();
                    s_HandlePositionComputed = true;
                }
                return s_HandlePosition;
            }
        }

        internal static void InvalidateHandlePosition() => s_HandlePositionComputed = false;

        public static Vector3 handlePosition
        {
            get
            {
                Transform t = Selection.activeTransform;
                if (t == null)
                    return new Vector3(Mathf.Infinity, Mathf.Infinity, Mathf.Infinity);
                if (s_LockHandlePositionActive)
                    return s_LockHandlePosition;
                return cachedHandlePosition;
            }
        }

        internal static Vector3 GetHandlePosition()
        {
            Transform t = Selection.activeTransform;
            if (t == null)
                return new Vector3(Mathf.Infinity, Mathf.Infinity, Mathf.Infinity);

            Vector3 totalOffset = handleOffset + handleRotation * localHandleOffset;
            switch (pivotMode)
            {
                case PivotMode.Center:
                    Stubs.Ignored("UnityEditor.Tools.handlePosition(PivotMode.Center)",
                        "selection bounds are not computed; returns activeTransform.position plus handle offsets");
                    return t.position + totalOffset;
                case PivotMode.Pivot:
                    if (current == Tool.Rect && rectBlueprintMode && SupportsRectLayout(t))
                        return t.parent.TransformPoint(new Vector3(t.localPosition.x, t.localPosition.y, 0f)) + totalOffset;
                    return t.position + totalOffset;
                default:
                    return new Vector3(Mathf.Infinity, Mathf.Infinity, Mathf.Infinity);
            }
        }

        internal static void OnSelectionChange()
        {
            ResetGlobalHandleRotation();
            InvalidateHandlePosition();
            localHandleOffset = Vector3.zero;
        }

        internal static void OnUndoRedo(in UndoRedoInfo info) => OnSelectionChange();

        internal static void ResetGlobalHandleRotation() => s_GlobalHandleRotation = Quaternion.identity;

        internal static void LockHandlePosition(Vector3 pos)
        {
            s_LockHandlePosition = pos;
            s_LockHandlePositionActive = true;
        }

        internal static void LockHandlePosition() => LockHandlePosition(handlePosition);

        internal static void UnlockHandlePosition() => s_LockHandlePositionActive = false;
    }
}

namespace UnityEditor.EditorTools
{
    /// <summary>The active tool and tool context. The first query of the context starts it
    /// (raising activeContextChanged); the first read of Tools.current also starts the Move tool
    /// (raising the tool change events); choosing another tool raises them again (measured:
    /// tests/projects/editorload tools.*).</summary>
    public static partial class ToolManager
    {
        static Tool s_Current = Tool.Move;
        static bool s_ToolStarted, s_ContextStarted;

        /// <summary>Raised before the active tool changes.</summary>
        public static event Action activeToolChanging;

        /// <summary>Raised after the active tool changed.</summary>
        public static event Action activeToolChanged;

        /// <summary>Raised when the tool context changes: when the first query starts it.</summary>
        public static event Action activeContextChanged;

        /// <summary>The active tool's class; none until a tool starts.</summary>
        public static Type activeToolType
        {
            get
            {
                if (!s_ToolStarted) return null;
                return EditorType(s_Current switch
                {
                    Tool.View => "UnityEditor.ViewModeTool",
                    Tool.Move => "UnityEditor.MoveTool",
                    Tool.Rotate => "UnityEditor.RotateTool",
                    Tool.Scale => "UnityEditor.ScaleTool",
                    Tool.Rect => "UnityEditor.RectTool",
                    Tool.Transform => "UnityEditor.TransformTool",
                    _ => "UnityEditor.NoneTool",
                });
            }
        }

        public static Type activeContextType
        {
            get
            {
                StartContext();
                return EditorType("UnityEditor.EditorTools.GameObjectToolContext");
            }
        }

        internal static Tool Current
        {
            get
            {
                StartContext();
                if (!s_ToolStarted)
                {
                    s_ToolStarted = true;
                    Change(Tool.Move);
                }
                return s_Current;
            }
        }

        /// <summary>Chooses a built-in tool; Custom, with no custom tool to choose, selects none
        /// (measured: tests/projects/editorload tools.current_Custom).</summary>
        internal static void Select(Tool tool)
        {
            StartContext();
            if (tool == Tool.Custom) tool = Tool.None;
            if (s_ToolStarted && tool == s_Current) return;
            s_ToolStarted = true;
            Change(tool);
        }

        static void StartContext()
        {
            if (s_ContextStarted) return;
            s_ContextStarted = true;
            activeContextChanged?.Invoke();
        }

        static void Change(Tool tool)
        {
            activeToolChanging?.Invoke();
            s_Current = tool;
            activeToolChanged?.Invoke();
            Tools.InvalidateHandlePosition();
        }

        // The built-in tools are the Editor's own classes, found by name.
        static Type EditorType(string name) => typeof(ToolManager).Assembly.GetType(name);
    }
}

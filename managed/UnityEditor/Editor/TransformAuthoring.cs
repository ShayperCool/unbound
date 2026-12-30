using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.Editor
{
    /// <summary>
    /// Typed specification for a Transform mutation shared across the Editor GUI binary FFI bridge
    /// (<c>EditorGuiNativeBridge.OpTransformSet</c>) and external MCP <c>transform_set</c> calls.
    /// </summary>
    internal readonly struct TransformSetSpec
    {
        internal readonly string Space;
        internal readonly Vector3? Position;
        internal readonly Vector3? LocalPosition;
        internal readonly Quaternion? Rotation;
        internal readonly Quaternion? LocalRotation;
        internal readonly Vector3? EulerAngles;
        internal readonly Vector3? LocalEulerAngles;
        internal readonly Vector3? LocalScale;
        internal readonly byte PosMask;
        internal readonly byte RotMask;
        internal readonly byte ScaleMask;
        internal readonly string UndoGroupName;

        internal TransformSetSpec(
            string space,
            Vector3? position,
            Vector3? localPosition,
            Quaternion? rotation,
            Quaternion? localRotation,
            Vector3? eulerAngles,
            Vector3? localEulerAngles,
            Vector3? localScale,
            byte posMask = 7,
            byte rotMask = 7,
            byte scaleMask = 7,
            string undoGroupName = null)
        {
            Space = space;
            Position = position;
            LocalPosition = localPosition;
            Rotation = rotation;
            LocalRotation = localRotation;
            EulerAngles = eulerAngles;
            LocalEulerAngles = localEulerAngles;
            LocalScale = localScale;
            PosMask = posMask;
            RotMask = rotMask;
            ScaleMask = scaleMask;
            UndoGroupName = undoGroupName;
        }
    }

    /// <summary>
    /// Single typed Transform authoring core shared by the Editor GUI and MCP so multi-target
    /// edits, axis masks, space selection, quaternion/Euler precedence, Undo grouping, Prefab
    /// instance override recording, read-only preview guards, and dirty marking stay identical.
    /// </summary>
    internal static class TransformAuthoring
    {
        static Vector3 MergeAxis(Vector3 cur, Vector3 next, byte mask) => new Vector3(
            (mask & 1) != 0 ? next.x : cur.x,
            (mask & 2) != 0 ? next.y : cur.y,
            (mask & 4) != 0 ? next.z : cur.z);

        static bool IsInReadOnlyModelPreview(GameObject go)
        {
            if (StageNavigationManager.instance.currentStage is ModelAssetPreviewStage ms
                && ms.isValid
                && ms.ContentsRoot != null)
            {
                return go == null || go.m_Scene == ms.ContentsRoot.m_Scene;
            }
            return false;
        }

        static void MarkDirty(GameObject go, bool hasExplicitUndoGroup)
        {
            if (go == null || go.m_Destroyed) return;
            if (!EditorSession.IsPlaying)
            {
                var scene = SceneRegistry.Get(go.m_Scene);
                if (scene != null && !scene.IsPreview)
                    EditorSceneManager.Dirty(scene);
                if (StageNavigationManager.instance.currentStage is PrefabStage ps
                    && ps.isValid
                    && ps.scene.m_Handle == go.m_Scene.Value)
                {
                    ps.MarkStageDirty(triggerAutoSave: !hasExplicitUndoGroup);
                }
            }
            EditorUtility.SetDirty(go);
        }

        internal static void Apply(
            IReadOnlyList<GameObject> targets,
            in TransformSetSpec spec,
            bool hasExplicitUndoGroup,
            string explicitUndoGroupName,
            Func<string, string, Exception> createError)
        {
            if (targets == null || targets.Count == 0)
                throw createError("invalid_argument", "At least one target GameObject is required.");

            string rawSpace = spec.Space;
            string space = string.IsNullOrEmpty(rawSpace) ? "local" : rawSpace.ToLowerInvariant();
            if (space != "local" && space != "world")
                throw createError("invalid_argument", $"Parameter 'space' must be 'local' or 'world', got '{rawSpace}'.");
            bool localDefault = space == "local";

            for (int i = 0; i < targets.Count; i++)
            {
                var target = targets[i];
                if (target == null || target.m_Destroyed)
                    throw createError("stale_object_handle", "Target GameObject no longer exists.");
                if (IsInReadOnlyModelPreview(target))
                    throw createError("read_only", "Cannot edit Transform inside a read-only Model Asset preview.");
            }

            string effUndo = !string.IsNullOrEmpty(explicitUndoGroupName)
                ? explicitUndoGroupName
                : (!string.IsNullOrEmpty(spec.UndoGroupName) ? spec.UndoGroupName : "Transform Set");

            if (!hasExplicitUndoGroup)
            {
                Undo.IncrementCurrentGroup();
                Undo.SetCurrentGroupName(effUndo);
            }
            int undoGroup = Undo.GetCurrentGroup();
            try
            {
                for (int i = 0; i < targets.Count; i++)
                {
                    var t = targets[i].transform;
                    Undo.RecordObject(t, effUndo);
                    if (spec.Position.HasValue)
                    {
                        if (localDefault) t.localPosition = MergeAxis(t.localPosition, spec.Position.Value, spec.PosMask);
                        else t.position = MergeAxis(t.position, spec.Position.Value, spec.PosMask);
                    }
                    if (spec.LocalPosition.HasValue)
                        t.localPosition = MergeAxis(t.localPosition, spec.LocalPosition.Value, spec.PosMask);
                    if (spec.Rotation.HasValue)
                    {
                        if (localDefault) t.localRotation = spec.Rotation.Value;
                        else t.rotation = spec.Rotation.Value;
                    }
                    else if (spec.EulerAngles.HasValue)
                    {
                        if (localDefault) t.localEulerAngles = MergeAxis(t.localEulerAngles, spec.EulerAngles.Value, spec.RotMask);
                        else t.eulerAngles = MergeAxis(t.eulerAngles, spec.EulerAngles.Value, spec.RotMask);
                    }
                    if (spec.LocalRotation.HasValue)
                        t.localRotation = spec.LocalRotation.Value;
                    else if (spec.LocalEulerAngles.HasValue)
                        t.localEulerAngles = MergeAxis(t.localEulerAngles, spec.LocalEulerAngles.Value, spec.RotMask);
                    if (spec.LocalScale.HasValue)
                        t.localScale = MergeAxis(t.localScale, spec.LocalScale.Value, spec.ScaleMask);
                }
            }
            finally
            {
                if (!hasExplicitUndoGroup)
                    Undo.CollapseUndoOperations(undoGroup);
            }

            for (int i = 0; i < targets.Count; i++)
            {
                PrefabUtility.RecordPrefabInstancePropertyModifications(targets[i].transform);
                MarkDirty(targets[i], hasExplicitUndoGroup);
            }
        }
    }
}

using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using EditModeView = Unbound.Editor.EditModeView;
using EditorSession = Unbound.Editor.EditorSession;

namespace Unbound.Host;

public static unsafe partial class EditorGuiNativeBridge
{
    // Only the fields that can move during fly, orbit, pan, zoom and marquee selection.
    // The full status reader owns the baseline, including tools and camera settings.
    [StructLayout(LayoutKind.Sequential)]
    public struct NativeCameraMotion
    {
        public Vector3 Position;
        public Quaternion Rotation;
        public Vector3 EulerAngles;
        public Vector3 Pivot;
        public float OrthographicSize;
        public float FlySpeed;
        public Vector4 MarqueeRect;
        public int MarqueeActive;

        internal NativeCameraMotion(Camera camera)
        {
            var t = camera.transform;
            Position = t.position;
            Rotation = t.rotation;
            EulerAngles = t.eulerAngles;
            Pivot = EditModeView.Pivot;
            OrthographicSize = camera.orthographicSize;
            FlySpeed = EditModeView.FlySpeed;
            MarqueeRect = EditModeView.MarqueeViewportRect;
            MarqueeActive = EditModeView.MarqueeActive ? 1 : 0;
        }
    }

    // Mouse events also complete picks and gizmo edits, and shortcuts can run during
    // navigation. Compare the other status fields before accepting a camera-only update.
    // These are values, never references to scene objects surviving a domain reload.
    readonly record struct NavigationContext
    {
        public readonly long Generation = EditorSession.SessionGeneration;
        public readonly string Phase = CurrentPhaseString();
        public readonly long Hierarchy = SceneRegistry.HierarchyRevision;
        public readonly int Active = Selection.activeInstanceID;
        public readonly int Group = Undo.GetCurrentGroup();
        public readonly bool CanUndo = Undo.HasUndo(), CanRedo = Undo.HasRedo();
        public readonly Undo.RecordSummary UndoSummary = Undo.UndoRecords, RedoSummary = Undo.RedoRecords;
        public readonly string Tool = EditModeView.CurrentToolName();
        public readonly string Space = EditModeView.CurrentPivotSpaceName(), PivotMode = EditModeView.CurrentPivotModeName();
        public readonly bool AutoSave = StageNavigationManager.instance.autoSave;
        public readonly int ContextMode = (int)StageNavigationManager.instance.contextRenderMode;
        public readonly int Stage = StageNavigationManager.instance.currentStage?.GetInstanceID() ?? 0;
        public readonly bool Grid = EditModeView.ShowGrid, Snap = EditModeView.SnapEnabled;
        public readonly byte Plane = EditModeView.GridPlane;
        public readonly Vector3 Offset = EditModeView.GridOffset;
        public readonly float Move = EditModeView.MoveSnapStep, Rotate = EditModeView.RotateSnapStep, Scale = EditModeView.ScaleSnapStep;
        public readonly bool ErrorPause = EditModeView.ConsoleErrorPause, Outline = EditModeView.ShowSelectionOutline;
        public readonly bool Wire = EditModeView.ShowSelectionWire, Colliders = EditModeView.ShowColliders;
        public readonly bool Markers = EditModeView.ShowMarkers, ShowGizmos = EditModeView.ShowGizmos;
        public readonly bool Effects = EditModeView.EffectsEnabled, Sky = EditModeView.ShowSkybox, Fog = EditModeView.ShowFog;
        public readonly bool Flares = EditModeView.ShowFlares, Particles = EditModeView.ShowParticles;
        public readonly bool Animated = EditModeView.ShowAnimatedMaterials, Post = EditModeView.ShowPostProcessing;
        public readonly bool Lighting = EditModeView.SceneLighting, Audio = EditModeView.SceneAudio, Is2D = EditModeView.Is2DMode;
        public readonly int Shading = EditModeView.ShadingMode, Display = EditModeView.GameViewDisplay;
        public readonly bool Locked = EditModeView.LockToSelected, Game = EditModeView.RenderGameViewInEditMode;
        public readonly bool Mute = EditModeView.MuteAudio, GameGizmos = Gizmos.GameViewEnabled;
        public readonly bool Orthographic;
        public readonly float Fov, Near, Far;
        public readonly Color Background;

        public NavigationContext(Camera camera)
        {
            Orthographic = camera.orthographic;
            Fov = camera.fieldOfView;
            Near = camera.nearClipPlane;
            Far = camera.farClipPlane;
            Background = camera.backgroundColor;
        }
    }

    readonly record struct SceneStatus(int Handle, string Name, string Path, int Index, bool Loaded, bool Dirty, int Roots)
    {
        public SceneStatus(SceneData scene) : this(scene.Handle.Value, scene.Name, scene.Path, scene.BuildIndex,
            scene.IsLoaded, scene.IsDirty, scene.Roots.Count) { }
    }

    readonly record struct StageStatus(int Id, string? Path, bool Dirty, bool InContext)
    {
        public StageStatus(Stage stage) : this(stage?.GetInstanceID() ?? 0, stage?.assetPath,
            stage is PrefabStage ps && ps.hasUnsavedChanges, stage is PrefabStage { mode: PrefabStage.Mode.InContext }) { }
    }

    static NavigationContext? s_NavigationContext;
    static readonly List<int> s_StatusSelection = new();
    static readonly List<SceneStatus> s_StatusScenes = new();
    static readonly List<StageStatus> s_StatusStages = new();

    [UnmanagedCallersOnly]
    public static int ReadCameraMotion(NativeCameraMotion* motion)
    {
        if (motion == null) return 1;
        try { return TryReadCameraMotion(out *motion) ? 0 : 1; }
        catch (Exception e)
        {
            Native.Log((int)LogType.Exception, $"EditorGuiNativeBridge.ReadCameraMotion failed: {e}");
            return 1;
        }
    }

    internal static bool TryReadCameraMotion(out NativeCameraMotion motion)
    {
        motion = default;
        if (s_NavigationContext is not { } previous || EditorSession.PlayRestorePending) return false;
        var camera = EditModeView.EnsureCamera();
        if (previous != new NavigationContext(camera)
            || !Selection.CurrentIdsSpan.SequenceEqual(CollectionsMarshal.AsSpan(s_StatusSelection))) return false;
        int index = 0;
        foreach (var scene in SceneRegistry.Loaded)
        {
            if (scene == null || SceneRegistry.IsDontDestroyOnLoad(scene)) continue;
            if (index >= s_StatusScenes.Count || s_StatusScenes[index++] != new SceneStatus(scene)) return false;
        }
        var stages = StageNavigationManager.instance.stageHistory;
        if (index != s_StatusScenes.Count || stages.Count != s_StatusStages.Count) return false;
        for (int i = 0; i < stages.Count; i++)
            if (s_StatusStages[i] != new StageStatus(stages[i])) return false;
        motion = new NativeCameraMotion(camera);
        return true;
    }
}

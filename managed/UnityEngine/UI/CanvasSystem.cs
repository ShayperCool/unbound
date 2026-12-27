using System;
using System.Collections.Generic;
using UnityEngine;

namespace Unbound.Runtime
{
    /// <summary>
    /// Canvases: drives root canvas rects from the screen or their camera, sends willRenderCanvases
    /// (when uGUI rebuilds layouts and meshes), and turns CanvasRenderers into draws: overlay
    /// canvases on top of everything by sorting order, camera and world canvases inside their
    /// cameras' transparent queue; within a canvas, hierarchy order.
    /// </summary>
    internal sealed partial class CanvasSystem : FrameBuilder.IDrawSource
    {
        static readonly CanvasSystem s_Instance = new CanvasSystem();
        internal static CanvasSystem Instance => s_Instance;
        static readonly List<Canvas> s_Canvases = new List<Canvas>();
        internal static IReadOnlyList<Canvas> AllCanvases => s_Canvases;
        static Material s_DefaultMaterial;
        static readonly Vector3[] s_Corners = new Vector3[4];
        static long s_RegistrationOrder;
        static readonly Dictionary<Canvas, long> s_Order = new Dictionary<Canvas, long>();
        static readonly List<Canvas> s_SortedCanvases = new List<Canvas>();
        static readonly List<Canvas> s_OverlayBuffer = new List<Canvas>();
        static readonly Comparison<Canvas> s_MeasuredOrder = CompareMeasuredOrder;
        static bool s_RenderOrderDirty = true;
        internal static int s_CanvasTopologyVersion = 1;
        internal static int s_RenderOrderVersion = 1;
        internal static int s_AnyCanvasHierarchyVersion = 1;
        internal static int s_VisualVersion = 1;
        internal static int s_AttachedCanvasCount;
        internal static bool s_AnyCanvasWithoutRect;
        // Lightweight diagnostic counters for deterministic cache-tier verification in unit tests.
        internal static int s_Tier1Hits;
        internal static int s_Tier2Hits;
        internal static int s_Tier3Walks;
        internal static int s_DepthCanvasWalks;
        static int s_ActiveSortingCount;
        static readonly int s_AlphaTexProperty = Shader.PropertyToID("_AlphaTex");

        // Tracked ScreenSpaceCamera sorting canvases for EnsureRenderOrder dirty checks without
        // forcing an unconditional full re-sort every frame when cameras and canvases are static.
        struct ScreenSpaceCamEntry
        {
            internal Canvas Canvas;
            internal Camera Camera;
            internal int CanvasTransformVer;
            internal int CameraTransformVer;
        }
        static ScreenSpaceCamEntry[] s_ScreenSpaceCamEntries = Array.Empty<ScreenSpaceCamEntry>();
        static int s_ScreenSpaceCamCount;

        // Multi-camera cache for DrawnCameraCanvases so multi-camera scenes (e.g. Main + UI/Minimap)
        // do not ping-pong and re-sort every frame.
        const int CameraCacheSlotCount = 4;
        sealed class CameraCanvasCacheSlot
        {
            internal bool Used;
            internal Camera Target;
            internal bool IsSceneView;
            internal ulong SceneMask;
            internal int RenderOrderVer = -1;
            internal long SceneHierarchyRev = -1;
            internal bool Measured;
            internal int LastUseStamp;
            internal readonly List<Canvas> Canvases = new List<Canvas>();
            internal int[] TransformVersions = Array.Empty<int>();

            internal void Clear()
            {
                Used = false;
                Target = null;
                RenderOrderVer = -1;
                SceneHierarchyRev = -1;
                Canvases.Clear();
            }
        }
        static readonly CameraCanvasCacheSlot[] s_CameraCacheSlots = CreateCameraCacheSlots();
        static int s_CameraCacheStamp;

        static CameraCanvasCacheSlot[] CreateCameraCacheSlots()
        {
            var slots = new CameraCanvasCacheSlot[CameraCacheSlotCount];
            for (int i = 0; i < CameraCacheSlotCount; i++) slots[i] = new CameraCanvasCacheSlot();
            return slots;
        }

        static void ClearCameraCanvasCaches()
        {
            for (int i = 0; i < CameraCacheSlotCount; i++) s_CameraCacheSlots[i].Clear();
            if (s_ScreenSpaceCamCount > 0)
            {
                Array.Clear(s_ScreenSpaceCamEntries, 0, s_ScreenSpaceCamCount);
                s_ScreenSpaceCamCount = 0;
            }
            if (s_WalkCompiledCount > 0)
            {
                Array.Clear(s_WalkCompiledEntries, 0, s_WalkCompiledCount);
                s_WalkCompiledCount = 0;
            }
            s_WalkCompiledCamBounds = Array.Empty<Canvas.CompiledCameraBounds>();
            if (s_WalkTrackedMeshCount > 0)
            {
                Array.Clear(s_WalkTrackedMeshes, 0, s_WalkTrackedMeshCount);
                s_WalkTrackedMeshCount = 0;
            }
            for (int i = 0; i < s_Canvases.Count; i++)
                s_Canvases[i]?.ClearOverlayDrawCache();
        }

        static int s_NestedDriverTopoVer = -1;

        internal static void MarkRenderOrderDirty()
        {
            s_RenderOrderDirty = true;
            s_RenderOrderVersion++;
            if (s_ScreenSpaceCamCount > 0)
            {
                Array.Clear(s_ScreenSpaceCamEntries, 0, s_ScreenSpaceCamCount);
                s_ScreenSpaceCamCount = 0;
            }
        }

        internal static void MarkVisualDirty() => s_VisualVersion++;

        /// <summary>Returns the nearest active-path sorting <see cref="Canvas"/> that owns
        /// <paramref name="start"/> (stopping at any disabled Canvas, since disabled Canvases hide
        /// their non-overriding descendants). O(depth) with a single pointer load per node.</summary>
        internal static Canvas FindSortingCanvasFor(Transform start)
        {
            Canvas candidate = null;
            for (var t = start; t != null; t = t.m_Parent)
            {
                var go = t.m_GameObject;
                if (go == null) continue;
                var c = go.m_Canvas;
                if (c == null || c.m_Destroyed) continue;
                if (!c.m_Enabled)
                    return null;
                if (c.m_OverrideSorting)
                    return c;
                candidate = c;
            }
            return candidate;
        }

        static bool BumpAncestorsHierarchy(Transform start)
        {
            bool any = false;
            for (var t = start; t != null; t = t.m_Parent)
            {
                var go = t.m_GameObject;
                if (go == null) continue;
                var c = go.m_Canvas;
                if (c == null || c.m_Destroyed) continue;
                c.m_HierarchyVersion++;
                any = true;
                if (!c.m_Enabled || c.m_OverrideSorting)
                    break;
            }
            if (any)
                s_AnyCanvasHierarchyVersion++;
            return any;
        }

        static bool MayContainCanvas(Transform t)
        {
            if (s_AnyCanvasWithoutRect) return true;
            var go = t.m_GameObject;
            if (go != null && go.m_Canvas != null && !go.m_Canvas.m_Destroyed) return true;
            unsafe
            {
                var h = t.m_Header;
                if (h == null) return true;
                return (h->Flags & TransformHierarchyHeader.HierarchyFlagHasRect) != 0;
            }
        }

        static bool InvalidateSubtreeCanvases(Transform t, bool includeSelf = true)
        {
            bool found = false;
            if (includeSelf)
            {
                var go = t.m_GameObject;
                var c = go != null ? go.m_Canvas : null;
                if (c != null && !c.m_Destroyed)
                {
                    c.m_HierarchyVersion++;
                    c.m_DepthValid = false;
                    c.m_DriveCacheValid = false;
                    s_AnyCanvasHierarchyVersion++;
                    found = true;
                }
            }
            var children = t.m_Children;
            int count = children.Count;
            for (int i = 0; i < count; i++)
                found |= InvalidateSubtreeCanvases(children[i], includeSelf: true);
            return found;
        }

        internal static void NotifyCanvasAttached(Canvas canvas)
        {
            if (canvas == null) return;
            s_CanvasTopologyVersion++;
            s_AnyCanvasHierarchyVersion++;
            canvas.m_HierarchyVersion++;
            canvas.m_DepthValid = false;
            var t = canvas.m_GameObject != null ? canvas.m_GameObject.m_Transform : null;
            if (t != null)
            {
                if (t.m_Parent != null) BumpAncestorsHierarchy(t.m_Parent);
                if (t.m_Children.Count > 0) InvalidateSubtreeCanvases(t, includeSelf: false);
            }
            MarkRenderOrderDirty();
        }

        internal static void NotifyCanvasTopologyChanged(Canvas canvas, bool affectsRenderOrder, bool invalidateDescendants)
        {
            if (canvas == null) return;
            s_CanvasTopologyVersion++;
            s_AnyCanvasHierarchyVersion++;
            canvas.m_HierarchyVersion++;
            canvas.m_DepthValid = false;
            canvas.m_DriveCacheValid = false;
            var t = canvas.m_GameObject != null ? canvas.m_GameObject.m_Transform : null;
            if (t != null)
            {
                if (t.m_Parent != null) BumpAncestorsHierarchy(t.m_Parent);
                if (invalidateDescendants && t.m_Children.Count > 0)
                    InvalidateSubtreeCanvases(t, includeSelf: false);
            }
            if (affectsRenderOrder)
                MarkRenderOrderDirty();
        }

        internal static void NotifyGameObjectActiveChanged(GameObject go)
        {
            if (s_AttachedCanvasCount <= 0 && s_Canvases.Count == 0) return;
            var t = go.m_Transform;
            if (t == null) return;
            if (go.m_Canvas != null && !go.m_Canvas.m_Destroyed)
            {
                s_CanvasTopologyVersion++;
                go.m_Canvas.m_HierarchyVersion++;
                go.m_Canvas.m_DepthValid = false;
                s_AnyCanvasHierarchyVersion++;
                if (t.m_Parent != null) BumpAncestorsHierarchy(t.m_Parent);
                return;
            }
            BumpAncestorsHierarchy(t);
        }

        /// <summary>Used only by direct internal <c>m_IsActive</c> writes (e.g. checkpoint restore)
        /// that bypass <see cref="GameObject.SetActive"/> and <c>Lifecycle.OnHierarchyActiveChanged</c>.</summary>
        internal static void NotifyDirectActiveFlagChanged(GameObject go)
        {
            if (s_AttachedCanvasCount <= 0 && s_Canvases.Count == 0) return;
            var t = go.m_Transform;
            if (t == null) return;
            BumpAncestorsHierarchy(t);
            if (MayContainCanvas(t) && InvalidateSubtreeCanvases(t, includeSelf: true))
            {
                s_CanvasTopologyVersion++;
                MarkRenderOrderDirty();
            }
        }

        internal static void NotifyComponentAdded(GameObject go, Component component)
        {
            if (!(component is CanvasRenderer || component is CanvasGroup)) return;
            if (s_AttachedCanvasCount <= 0 && s_Canvases.Count == 0) return;
            var t = go.m_Transform;
            if (t == null) return;
            BumpAncestorsHierarchy(t);
        }

        internal static void NotifyHierarchyDirty(GameObject go)
        {
            if (go == null || (s_AttachedCanvasCount <= 0 && s_Canvases.Count == 0)) return;
            var t = go.m_Transform;
            if (t == null) return;
            BumpAncestorsHierarchy(t);
        }

        internal static void NotifyTransformHierarchyChanged(Transform t)
        {
            if (t == null || (s_AttachedCanvasCount <= 0 && s_Canvases.Count == 0)) return;
            BumpAncestorsHierarchy(t);
        }

        internal static void NotifyTransformReparented(Transform t, Transform oldParent, Transform newParent)
        {
            if (t == null || (s_AttachedCanvasCount <= 0 && s_Canvases.Count == 0)) return;
            bool anyOld = oldParent != null && BumpAncestorsHierarchy(oldParent);
            bool anyNew = newParent != null && BumpAncestorsHierarchy(newParent);
            bool hasSubtreeCanvas = MayContainCanvas(t) && InvalidateSubtreeCanvases(t, includeSelf: true);
            if (hasSubtreeCanvas)
            {
                s_CanvasTopologyVersion++;
                MarkRenderOrderDirty();
            }
            else if (anyOld || anyNew)
            {
                var oldOwner = oldParent != null ? FindSortingCanvasFor(oldParent) : null;
                var newOwner = newParent != null ? FindSortingCanvasFor(newParent) : null;
                if (!ReferenceEquals(oldOwner, newOwner))
                    s_CanvasTopologyVersion++;
            }
        }

        static void ResetCaches()
        {
            s_RenderOrderDirty = true;
            s_CanvasTopologyVersion++;
            s_RenderOrderVersion++;
            s_AnyCanvasHierarchyVersion++;
            s_VisualVersion++;
            if (s_ScreenSpaceCamCount > 0)
            {
                Array.Clear(s_ScreenSpaceCamEntries, 0, s_ScreenSpaceCamCount);
                s_ScreenSpaceCamCount = 0;
            }
            s_NestedDriverTopoVer = -1;
            for (int i = 0; i < CameraCacheSlotCount; i++) s_CameraCacheSlots[i].Clear();
            for (int i = 0; i < s_Canvases.Count; i++)
            {
                var c = s_Canvases[i];
                if (c != null)
                {
                    c.m_HierarchyVersion++;
                    c.m_RectVersion++;
                    c.m_DepthValid = false;
                }
            }
        }

        static CanvasSystem()
        {
            FrameBuilder.Sources.Add(s_Instance);
            PlayerLoopDriver.Register(typeof(UnityEngine.PlayerLoop.EarlyUpdate.UpdateCanvasRectTransform), DriveRootRects);
            PlayerLoopDriver.Register(typeof(UnityEngine.PlayerLoop.PostLateUpdate.PlayerUpdateCanvases), UpdateCanvases);
        }

        static Material s_Etc1Material;

        /// <summary>Forgets the cached default and ETC1 canvas materials (tests that stand in for
        /// the built-in UI shaders).</summary>
        internal static void ForgetCanvasMaterialsForTests()
        {
            s_Etc1Material = null;
            s_DefaultMaterial = null;
        }

        /// <summary>Canvas.GetETC1SupportedCanvasMaterial: a material of its own, "ETC1 Supported UI
        /// Material" with UI/DefaultETC1, the same object on every call (matches the Unity
        /// 6000.0.71f1 Editor, tests/projects/uialphaborders etc1Material*).</summary>
        internal static Material Etc1Material
        {
            get
            {
                if (s_Etc1Material == null)
                {
                    using (ObjectRegistry.AsAssets())
                        s_Etc1Material = new Material(Shader.Find("UI/DefaultETC1")) { name = "ETC1 Supported UI Material" };
                    s_Etc1Material.IsPersistentAsset = true;
                }
                return s_Etc1Material;
            }
        }

        internal static Material DefaultMaterial
        {
            get
            {
                if (s_DefaultMaterial == null)
                {
                    using (ObjectRegistry.AsAssets())
                        s_DefaultMaterial = new Material(Shader.Find("UI/Default")) { name = "Default UI Material" };
                    s_DefaultMaterial.IsPersistentAsset = true;
                }
                return s_DefaultMaterial;
            }
        }

        internal static void Register(Canvas canvas)
        {
            if (!s_Canvases.Contains(canvas))
            {
                s_Canvases.Add(canvas);
                s_Order[canvas] = s_RegistrationOrder++;
            }
            canvas.m_IsRegistered = true;
            MarkRenderOrderDirty();
        }

        internal static void Unregister(Canvas canvas)
        {
            canvas.m_IsRegistered = false;
            s_Canvases.Remove(canvas);
            s_Order.Remove(canvas);
            s_RenderOrder.Remove(canvas);
            s_SortedCanvases.Remove(canvas);
            s_OverlayBuffer.Remove(canvas);
            for (int i = 0; i < CameraCacheSlotCount; i++)
            {
                var slot = s_CameraCacheSlots[i];
                if (slot.Used && slot.Canvases.Count > 0)
                    slot.Canvases.Remove(canvas);
            }
            MarkRenderOrderDirty();
        }

        internal static void MarkLayoutDirty(Canvas canvas) => DriveRootRect(canvas);

        static float CameraDepth(Canvas canvas)
        {
            var cam = canvas.rootCanvas.m_Camera;
            return cam != null ? cam.transform.InverseTransformPoint(canvas.transform.position).z : 0f;
        }

        static int CompareMeasuredOrder(Canvas a, Canvas b)
        {
            var modeA = a.RenderModeFast();
            var modeB = b.RenderModeFast();
            int c = ((int)modeA).CompareTo((int)modeB);
            if (c != 0) return c;
            if (modeA == RenderMode.ScreenSpaceOverlay)
            {
                c = a.m_SortingOrder.CompareTo(b.m_SortingOrder);
                if (c != 0) return c;
            }
            else if (modeA == RenderMode.ScreenSpaceCamera)
            {
                c = b.rootCanvas.m_PlaneDistance.CompareTo(a.rootCanvas.m_PlaneDistance);
                if (c != 0) return c;
                c = CameraDepth(b).CompareTo(CameraDepth(a));
                if (c != 0) return c;
            }
            return a.m_InstanceID.CompareTo(b.m_InstanceID);
        }

        static bool ScreenSpaceCamerasChanged()
        {
            for (int i = 0; i < s_ScreenSpaceCamCount; i++)
            {
                ref readonly var entry = ref s_ScreenSpaceCamEntries[i];
                var canvas = entry.Canvas;
                if (canvas == null || canvas.m_Destroyed) return true;
                var cam = canvas.rootCanvas.m_Camera;
                if (!ReferenceEquals(cam, entry.Camera) || cam == null || cam.m_Destroyed) return true;
                if (s_ScreenSpaceCamCount >= 2
                    && (canvas.transform.SyncedVersion != entry.CanvasTransformVer
                        || cam.transform.SyncedVersion != entry.CameraTransformVer))
                    return true;
            }
            return false;
        }

        /// <summary>Computes <c>Canvas.renderOrder</c> across all active sorting canvases (roots
        /// and enabled <c>overrideSorting</c> nested canvases) as Unity 6000.0.71f1 does
        /// (tests/projects/canvasrenderorder): grouped by render mode (Overlay, ScreenSpaceCamera,
        /// WorldSpace), then sortingOrder ascending for Overlay or planeDistance and camera-space
        /// depth descending for ScreenSpaceCamera, then instance ID ascending. Inactive, disabled,
        /// and non-overriding nested canvases receive <see cref="s_ActiveSortingCount"/>.</summary>
        static void EnsureRenderOrder()
        {
            if (!s_RenderOrderDirty
                && (s_ScreenSpaceCamCount == 0 || !ScreenSpaceCamerasChanged()))
                return;
            s_SortedCanvases.Clear();
            s_RenderOrder.Clear();
            int prevCamCount = s_ScreenSpaceCamCount;
            s_ScreenSpaceCamCount = 0;
            for (int i = 0; i < s_Canvases.Count; i++)
            {
                var canvas = s_Canvases[i];
                if (canvas == null || canvas.m_Destroyed || !canvas.IsActiveAndEnabledNoThrow) continue;
                if (!canvas.m_OverrideSorting && canvas.ParentCanvas() != null) continue;
                var root = canvas.rootCanvas;
                if (root.m_RenderMode == RenderMode.ScreenSpaceCamera && root.m_Camera != null)
                {
                    if (s_ScreenSpaceCamCount >= s_ScreenSpaceCamEntries.Length)
                        Array.Resize(ref s_ScreenSpaceCamEntries, Math.Max(4, s_ScreenSpaceCamEntries.Length * 2));
                    s_ScreenSpaceCamEntries[s_ScreenSpaceCamCount++] = new ScreenSpaceCamEntry
                    {
                        Canvas = canvas,
                        Camera = root.m_Camera,
                        CanvasTransformVer = canvas.transform.SyncedVersion,
                        CameraTransformVer = root.m_Camera.transform.SyncedVersion,
                    };
                }
                s_SortedCanvases.Add(canvas);
            }
            if (s_ScreenSpaceCamCount < prevCamCount)
                Array.Clear(s_ScreenSpaceCamEntries, s_ScreenSpaceCamCount, prevCamCount - s_ScreenSpaceCamCount);
            if (s_SortedCanvases.Count > 1) s_SortedCanvases.Sort(s_MeasuredOrder);
            s_ActiveSortingCount = s_SortedCanvases.Count;
            for (int i = 0; i < s_ActiveSortingCount; i++)
                s_RenderOrder[s_SortedCanvases[i]] = i;
            s_RenderOrderDirty = false;
        }

        /// <summary><c>Canvas.renderOrder</c>: on Unity 6000.0, the canvas's place among all active
        /// sorting canvases (or their count when inactive, disabled, or non-overriding); on
        /// unmeasured releases, the overlay drawing order index.</summary>
        internal static int RenderOrderOf(Canvas canvas)
        {
            if (Compat.CanvasRenderOrderMeasured)
            {
                EnsureRenderOrder();
                return canvas != null && s_RenderOrder.TryGetValue(canvas, out var measured) ? measured : s_ActiveSortingCount;
            }
            return s_RenderOrder.TryGetValue(canvas, out var order) ? order : s_Canvases.IndexOf(canvas);
        }

        internal static void SendWillRenderCanvases()
        {
            Canvas.InvokePreWillRender();
            Canvas.InvokeWillRender();
        }

        /// <summary>The frame's canvas update: willRenderCanvases, then the renderers' depths
        /// (<c>Canvas.ForceUpdateCanvases</c> sends the events only and numbers nothing, as
        /// measured: tests/projects/uidepth <c>forced.now</c>).</summary>
        static void UpdateCanvases()
        {
            SendWillRenderCanvases();
            UpdateDepths();
        }

        static readonly List<Canvas> s_DriveScratch = new List<Canvas>();
        static readonly List<Canvas> s_OverlayFallbackScratch = new List<Canvas>();
        static readonly Comparison<Canvas> s_CompareCanvases = CompareCanvases;

        static int CompareCanvases(Canvas a, Canvas b)
        {
            int c = a.cachedSortingLayerValue.CompareTo(b.cachedSortingLayerValue);
            if (c != 0) return c;
            c = a.sortingOrder.CompareTo(b.sortingOrder);
            if (c != 0) return c;
            // Nested canvases draw after their root at equal order.
            c = Depth(a).CompareTo(Depth(b));
            if (c != 0) return c;
            // Then the farther canvas first (games order their overlay screens by z).
            c = b.transform.position.z.CompareTo(a.transform.position.z);
            return c != 0 ? c : s_Order[a].CompareTo(s_Order[b]);
        }

        internal static void DriveRootRects()
        {
            int count = s_Canvases.Count;
            if (count == 0) return;
            s_DriveScratch.Clear();
            for (int i = 0; i < count; i++)
            {
                var canvas = s_Canvases[i];
                if (canvas == null || canvas.m_Destroyed || !canvas.IsActiveAndEnabledNoThrow) continue;
                if (canvas.m_RenderMode == RenderMode.WorldSpace
                    && (canvas.transform is not RectTransform rt || rt.m_DrivenBy != canvas))
                    continue;
                s_DriveScratch.Add(canvas);
            }
            if (s_DriveScratch.Count == 0) return;
            try
            {
                for (int i = 0; i < s_DriveScratch.Count; i++)
                {
                    var canvas = s_DriveScratch[i];
                    if (canvas == null || canvas.m_Destroyed || !canvas.IsActiveAndEnabledNoThrow) continue;
                    DriveRootRect(canvas);
                }
            }
            finally
            {
                s_DriveScratch.Clear();
            }
        }

        /// <summary>Overlay and camera canvases cover the screen: their rect is the screen size divided
        /// by the scale factor, placed in front of the camera (or in pixel space).</summary>
        static void DriveRootRect(Canvas canvas)
        {
            if (canvas == null || canvas.m_Destroyed || !canvas.IsActiveAndEnabledNoThrow) return;
            if (!(canvas.transform is RectTransform rect)) return;
            if (canvas.ParentCanvas() != null)
            {
                canvas.m_DriveCacheValid = false;
                canvas.m_DriveCamera = null;
                return;
            }
            if (canvas.m_RenderMode == RenderMode.WorldSpace)
            {
                canvas.m_DriveCacheValid = false;
                canvas.m_DriveCamera = null;
                if (rect.m_DrivenBy == canvas) { rect.m_DrivenBy = null; rect.m_DrivenProperties = DrivenTransformProperties.None; }
                return;
            }
            float scale = canvas.m_ScaleFactor;
            var camera = canvas.m_RenderMode == RenderMode.ScreenSpaceCamera ? canvas.m_Camera : null;
            if (!ReferenceEquals(camera, null) && camera.m_Destroyed) camera = null;
            int topoVer = s_CanvasTopologyVersion;
            bool nestedCheckDone = s_Canvases.Count <= 1 || s_NestedDriverTopoVer == topoVer;

            if (canvas.m_DriveCacheValid
                && nestedCheckDone
                && ReferenceEquals(rect.m_DrivenBy, canvas)
                && rect.m_DrivenProperties == DrivenTransformProperties.All
                && rect.SyncedVersion == canvas.m_DriveRectVer
                && topoVer == canvas.m_DriveTopologyVer
                && canvas.m_RenderMode == canvas.m_DriveMode
                && FloatBits.Same(scale, canvas.m_DriveScale)
                && ReferenceEquals(camera, canvas.m_DriveCamera))
            {
                if (camera == null)
                {
                    if (Screen.width == canvas.m_DriveScreenW && Screen.height == canvas.m_DriveScreenH)
                        return;
                }
                else
                {
                    var camPixelRect = camera.pixelRect;
                    if (camPixelRect == canvas.m_DriveCamPixelRect
                        && camera.transform.SyncedVersion == canvas.m_DriveCamTransformVer
                        && FloatBits.Same(canvas.m_PlaneDistance, canvas.m_DrivePlaneDist)
                        && camera.orthographic == canvas.m_DriveCamOrtho
                        && (camera.orthographic
                            ? FloatBits.Same(camera.orthographicSize, canvas.m_DriveCamOrthoSize)
                            : FloatBits.Same(camera.fieldOfView, canvas.m_DriveCamFov)))
                        return;
                }
            }

            int screenW = Screen.width;
            int screenH = Screen.height;
            var pixels = camera != null ? camera.pixelRect : new Rect(0, 0, screenW, screenH);
            var size = new Vector2(pixels.width / scale, pixels.height / scale);
            rect.m_DrivenBy = canvas;
            rect.m_DrivenProperties = DrivenTransformProperties.All;
            // The hierarchy below is marked changed only when a driven value changes: marking it
            // every frame re-ran every child rect's change test (most of an idle UI frame).
            // Driven root-canvas layout updates each backing field and notifies dimension listeners
            // without dirtying the RectTransform or running callbacks inside QuietScope
            // (matches Unity 6000.0.71f1: tests/projects/canvaslifecycle).
            var beforeAnchorMin = rect.m_AnchorMin;
            var beforeAnchorMax = rect.m_AnchorMax;
            var beforePivot = rect.m_Pivot;
            var beforeSizeDelta = rect.m_SizeDelta;
            var beforeLocalRot = rect.m_LocalRotation;
            var beforeLocalScale = rect.m_LocalScale;
            var beforeLocalPos = rect.m_LocalPosition;
            var beforeAnchoredPos = rect.m_AnchoredPosition;

            SetDriven(rect, ref rect.m_AnchorMin, Vector2.zero);
            SetDriven(rect, ref rect.m_AnchorMax, Vector2.zero);
            SetDriven(rect, ref rect.m_Pivot, new Vector2(0.5f, 0.5f));
            SetDriven(rect, ref rect.m_SizeDelta, size);
            int camTVer = 0;
            bool camOrtho = false;
            float camOrthoSize = 0f;
            float camFov = 0f;
            var mode = canvas.m_RenderMode;
            float planeDist = canvas.m_PlaneDistance;
            if (camera == null)
            {
                SetWorldPose(rect, new Vector3(pixels.x + pixels.width / 2f, pixels.y + pixels.height / 2f, 0f),
                    Quaternion.identity, scale);
            }
            else
            {
                var ct = camera.transform;
                camTVer = ct.SyncedVersion;
                camOrtho = camera.orthographic;
                camOrthoSize = camera.orthographicSize;
                camFov = camera.fieldOfView;
                float height = camOrtho
                    ? camOrthoSize * 2f
                    : 2f * planeDist * Mathf.Tan(camFov * 0.5f * Mathf.Deg2Rad);
                float unit = height / size.y;
                SetWorldPose(rect, ct.position + ct.forward * planeDist, ct.rotation, unit);
            }
            bool changed = beforeAnchorMin != rect.m_AnchorMin
                || beforeAnchorMax != rect.m_AnchorMax
                || beforePivot != rect.m_Pivot
                || beforeSizeDelta != rect.m_SizeDelta
                || beforeLocalRot != rect.m_LocalRotation
                || beforeLocalScale != rect.m_LocalScale
                || beforeLocalPos != rect.m_LocalPosition
                || beforeAnchoredPos != rect.m_AnchoredPosition;
            if (changed)
            {
                if (mode == RenderMode.ScreenSpaceCamera) MarkRenderOrderDirty();
                rect.MarkChanged(layoutChanged: true, deferDirty: false);
            }
            // A root update also releases the driver of canvases which have become nested.
            topoVer = s_CanvasTopologyVersion;
            if (s_Canvases.Count > 1 && s_NestedDriverTopoVer != topoVer)
            {
                s_NestedDriverTopoVer = topoVer;
                for (int i = 0; i < s_Canvases.Count; i++)
                {
                    var nested = s_Canvases[i];
                    if (nested != null && !nested.m_Destroyed && nested.ParentCanvas() != null)
                        ReleaseNestedDriver(nested);
                }
            }
            if (!canvas.m_Destroyed && (ReferenceEquals(camera, null) || !camera.m_Destroyed))
            {
                canvas.m_DriveScreenW = screenW;
                canvas.m_DriveScreenH = screenH;
                canvas.m_DriveScale = scale;
                canvas.m_DrivePlaneDist = planeDist;
                canvas.m_DriveMode = mode;
                canvas.m_DriveCamera = camera;
                canvas.m_DriveCamPixelRect = pixels;
                canvas.m_DriveCamTransformVer = camTVer;
                canvas.m_DriveCamOrtho = camOrtho;
                canvas.m_DriveCamOrthoSize = camOrthoSize;
                canvas.m_DriveCamFov = camFov;
                canvas.m_DriveRectVer = rect.SyncedVersion;
                canvas.m_DriveTopologyVer = s_CanvasTopologyVersion;
                canvas.m_DriveCacheValid = true;
            }
            else
            {
                canvas.m_DriveCacheValid = false;
                canvas.m_DriveCamera = null;
            }
        }

        static void SetDriven(RectTransform rect, ref Vector2 field, Vector2 value)
        {
            if (field == value) return;
            field = value;
            rect.DimensionsChanged();
        }

        static void ReleaseNestedDriver(Canvas canvas)
        {
            if (canvas.transform is RectTransform rect && rect.m_DrivenBy == canvas)
            {
                rect.m_DrivenBy = null;
                rect.m_DrivenProperties = DrivenTransformProperties.None;
            }
        }

        static void SetWorldPose(RectTransform rect, Vector3 world, Quaternion rotation, float scale)
        {
            var parent = rect.m_Parent;
            if (parent == null)
            {
                rect.m_AnchoredPosition = new Vector2(world.x, world.y);
                rect.m_LocalPosition = world;
                rect.m_LocalRotation = rotation;
                rect.m_LocalScale = Vector3.one * scale;
                return;
            }
            var local = parent.worldToLocalMatrix.MultiplyPoint3x4(world);
            var reference = rect.AnchorReference();
            rect.m_AnchoredPosition = new Vector2(local.x - reference.x, local.y - reference.y);
            rect.m_LocalPosition = local;
            var parentScale = parent.lossyScale;
            rect.m_LocalRotation = QuaternionMath.Normalize(Transform.ReflectRotation(Quaternion.Inverse(parent.rotation) * rotation, parentScale));
            // Unity projects the parent's basis onto the requested world rotation before
            // solving the scale. Dividing by parent.lossyScale fails under rotated,
            // non-uniform scale because that basis contains shear.
            var basis = Matrix4x4.Rotate(Quaternion.Inverse(rotation)) * parent.localToWorldMatrix * Matrix4x4.Rotate(rect.m_LocalRotation);
            rect.m_LocalScale = new Vector3(scale / basis.m00, scale / basis.m11, scale / basis.m22);
        }

        /// <summary>Canvases drawn on their own: roots and nested canvases that override sorting.</summary>
        static List<Canvas> DrawnOverlayCanvasesFallback()
        {
            var list = s_OverlayFallbackScratch;
            list.Clear();
            bool measured = Compat.CanvasRenderOrderMeasured;
            for (int i = 0; i < s_Canvases.Count; i++)
            {
                var canvas = s_Canvases[i];
                if (canvas == null || canvas.m_Destroyed || !canvas.IsActiveAndEnabledNoThrow) continue;
                var cgo = canvas.m_GameObject;
                if (cgo != null && (cgo.EffectiveSceneCullingMask & SceneConstants.GameViewObjects) == 0UL) continue;
                if ((!measured || !canvas.m_OverrideSorting) && UnderDisabledCanvas(canvas)) continue;
                var root = canvas.rootCanvas;
                if (canvas != root && !canvas.m_OverrideSorting) continue;
                if (root.m_RenderMode != RenderMode.ScreenSpaceOverlay &&
                    !(root.m_RenderMode == RenderMode.ScreenSpaceCamera && root.m_Camera == null)) continue;
                list.Add(canvas);
            }
            if (list.Count > 1) list.Sort(s_CompareCanvases);
            return list;
        }

        internal static List<Canvas> DrawnCameraCanvases(Camera targetCamera)
        {
            if (!ReferenceEquals(targetCamera, null) && targetCamera.m_Destroyed)
                targetCamera = null;
            bool measured = Compat.CanvasRenderOrderMeasured;
            bool isSceneView = targetCamera != null && targetCamera.cameraType == CameraType.SceneView;
            ulong camSceneMask = targetCamera != null ? targetCamera.EffectiveSceneCullingMask : SceneConstants.GameViewObjects;
            int renderOrderVer = s_RenderOrderVersion;
            long sceneHierarchyRev = (isSceneView || SceneRegistry.PreviewCount > 0) ? SceneRegistry.HierarchyRevision : 0L;

            CameraCanvasCacheSlot matched = null;
            CameraCanvasCacheSlot lru = s_CameraCacheSlots[0];
            for (int s = 0; s < CameraCacheSlotCount; s++)
            {
                var slot = s_CameraCacheSlots[s];
                if (slot.Used && !ReferenceEquals(slot.Target, null) && slot.Target.m_Destroyed)
                    slot.Clear();
                if (matched == null && slot.Used && ReferenceEquals(slot.Target, targetCamera))
                    matched = slot;
                else if (matched == null && (!slot.Used || (lru.Used && slot.LastUseStamp < lru.LastUseStamp)))
                    lru = slot;
            }

            if (matched != null
                && matched.IsSceneView == isSceneView
                && matched.SceneMask == camSceneMask
                && matched.RenderOrderVer == renderOrderVer
                && matched.SceneHierarchyRev == sceneHierarchyRev
                && matched.Measured == measured)
            {
                var cachedList = matched.Canvases;
                int cachedCount = cachedList.Count;
                bool posesUnchanged = true;
                for (int i = 0; i < cachedCount; i++)
                {
                    var c = cachedList[i];
                    if (c == null || c.m_Destroyed || c.transform.SyncedVersion != matched.TransformVersions[i])
                    {
                        posesUnchanged = false;
                        break;
                    }
                }
                if (posesUnchanged)
                {
                    matched.LastUseStamp = ++s_CameraCacheStamp;
                    return cachedList;
                }
            }

            var dstSlot = matched ?? lru;
            var list = dstSlot.Canvases;
            list.Clear();
            for (int i = 0; i < s_Canvases.Count; i++)
            {
                var canvas = s_Canvases[i];
                if (canvas == null || canvas.m_Destroyed || !canvas.IsActiveAndEnabledNoThrow) continue;
                var cgo = canvas.m_GameObject;
                if (cgo != null && (cgo.EffectiveStageSceneCullingMask & camSceneMask) == 0UL) continue;
                if ((!measured || !canvas.m_OverrideSorting) && UnderDisabledCanvas(canvas)) continue;
                var root = canvas.rootCanvas;
                if (canvas != root && !canvas.m_OverrideSorting) continue;
                // Unity Editor's Scene View renders all active canvases (ScreenSpaceOverlay,
                // ScreenSpaceCamera, and WorldSpace) in 3D world space using their RectTransform
                // world matrix; Game and other cameras keep strictly WorldSpace and their own
                // ScreenSpaceCamera canvases.
                if (!isSceneView
                    && root.m_RenderMode != RenderMode.WorldSpace
                    && !(root.m_RenderMode == RenderMode.ScreenSpaceCamera && root.m_Camera == targetCamera)) continue;
                list.Add(canvas);
            }
            if (list.Count > 1) list.Sort(s_CompareCanvases);
            if (dstSlot.TransformVersions.Length < list.Count)
                dstSlot.TransformVersions = new int[Math.Max(list.Count, 16)];
            for (int i = 0; i < list.Count; i++)
                dstSlot.TransformVersions[i] = list[i].transform.SyncedVersion;
            dstSlot.Used = true;
            dstSlot.Target = targetCamera;
            dstSlot.IsSceneView = isSceneView;
            dstSlot.SceneMask = camSceneMask;
            dstSlot.RenderOrderVer = renderOrderVer;
            dstSlot.SceneHierarchyRev = sceneHierarchyRev;
            dstSlot.Measured = measured;
            dstSlot.LastUseStamp = ++s_CameraCacheStamp;
            return list;
        }

        /// <summary>The overlay canvases drawn on their own, in drawing order (which is their
        /// <c>renderOrder</c>).</summary>
        internal static List<Canvas> OverlayCanvases()
        {
            if (Compat.CanvasRenderOrderMeasured)
            {
                EnsureRenderOrder();
                s_OverlayBuffer.Clear();
                for (int i = 0; i < s_SortedCanvases.Count; i++)
                {
                    var c = s_SortedCanvases[i];
                    if (c.RenderModeFast() != RenderMode.ScreenSpaceOverlay) break;
                    var cgo = c.m_GameObject;
                    if (cgo != null && (cgo.EffectiveSceneCullingMask & SceneConstants.GameViewObjects) == 0UL) continue;
                    s_OverlayBuffer.Add(c);
                }
                return s_OverlayBuffer;
            }
            var overlay = DrawnOverlayCanvasesFallback();
            for (int i = 0; i < overlay.Count; i++) s_RenderOrder[overlay[i]] = i;
            return overlay;
        }

        /// <summary>Each drawn canvas's place in the last frame's drawing order.</summary>
        static readonly Dictionary<Canvas, int> s_RenderOrder = new Dictionary<Canvas, int>();

        static int Depth(Canvas c)
        {
            int depth = 0;
            for (var t = c.transform.m_Parent; t != null; t = t.m_Parent) depth++;
            return depth;
        }

        /// <summary>The overlay canvases of Display 1, the one the Editor's Game view shows (measured:
        /// tests/projects/display, an overlay canvas on Display 2 is not drawn).</summary>
        public void CollectOverlayDraws(List<FrameBuilder.DrawItem> into)
        {
            var canvases = OverlayCanvases();
            for (int i = 0; i < canvases.Count; i++)
            {
                var canvas = canvases[i];
                var root = canvas.rootCanvas;
                if ((root != null ? root : canvas).m_TargetDisplay != 0) continue;
                CollectCanvas(canvas, null, into);
            }
        }

        static bool HasValidDrawSummary(Canvas canvas, int globalVisualVer)
        {
            return canvas.m_CachedDrawHierarchyVer == canvas.m_HierarchyVersion
                && canvas.m_CachedDrawGlobalVisualVer == globalVisualVer
                && canvas.m_CachedDrawLocalVisualVer == canvas.m_LocalVisualVersion
                && FloatBits.Same(canvas.m_CachedDrawParentAlpha, InheritedAlphaAbove(canvas.transform.m_Parent));
        }

        static bool HasValidCullBounds(Canvas canvas, int globalVisualVer)
        {
            return canvas.m_CachedHasCullBounds
                && canvas.m_CachedAllRectTransforms
                && HasValidDrawSummary(canvas, globalVisualVer)
                && canvas.m_CachedDrawRectVer == canvas.m_RectVersion
                && canvas.m_CachedDrawCanvasTransformVer == canvas.transform.SyncedVersion
                && canvas.m_CachedDrawRootTransformVer == canvas.rootCanvas.transform.SyncedVersion;
        }

        static bool CanSkipCameraCanvas(
            Canvas canvas,
            bool isSceneView,
            bool hasFrustum,
            in Matrix4x4 viewProj,
            int rangeLow,
            int rangeHigh,
            int globalVisualVer)
        {
            if (isSceneView) return false;
            if (!HasValidDrawSummary(canvas, globalVisualVer)) return false;
            if (canvas.m_CachedMaxQueue < rangeLow || canvas.m_CachedMinQueue > rangeHigh) return true;
            if (hasFrustum
                && canvas.rootCanvas.m_RenderMode == RenderMode.WorldSpace
                && HasValidCullBounds(canvas, globalVisualVer)
                && !FrameBuilder.InFrustum(viewProj, canvas.m_CachedCullBounds, allowEmpty: true))
                return true;
            return false;
        }

        internal bool HasActiveCameraDraws(FrameBuilder.CameraContext camera) =>
            HasActiveCameraDraws(camera, int.MinValue, int.MaxValue, ~0);

        internal bool HasActiveCameraDraws(FrameBuilder.CameraContext camera, int rangeLow, int rangeHigh, int layerMask)
        {
            if (camera.CanvasCopies <= 0 || camera.Camera == null) return false;
            var cameraCanvases = DrawnCameraCanvases(camera.Camera);
            int count = cameraCanvases.Count;
            if (count == 0) return false;
            int mask = camera.Camera.cullingMask & layerMask;
            if (mask == 0) return false;
            bool isSceneView = camera.Camera.cameraType == CameraType.SceneView;
            bool hasFrustum = !isSceneView && !camera.Projection.Equals(Matrix4x4.zero);
            Matrix4x4 viewProj = hasFrustum ? camera.Projection * camera.View : default;
            int globalVisualVer = s_VisualVersion;
            for (int ci = 0; ci < count; ci++)
            {
                var canvas = cameraCanvases[ci];
                if ((mask & (1 << canvas.m_GameObject.m_Layer)) == 0) continue;
                if (CanSkipCameraCanvas(canvas, isSceneView, hasFrustum, in viewProj, rangeLow, rangeHigh, globalVisualVer))
                    continue;
                return true;
            }
            return false;
        }

        public void CollectCameraDraws(FrameBuilder.CameraContext camera, List<FrameBuilder.DrawItem> into) =>
            CollectCameraDraws(camera, into, int.MinValue, int.MaxValue, ~0);

        internal void CollectCameraDraws(FrameBuilder.CameraContext camera, List<FrameBuilder.DrawItem> into, int rangeLow, int rangeHigh, int layerMask)
        {
            // A Preview camera's scriptable culling draws no canvases unless UI geometry was
            // emitted for it; each emission draws them once more (Unbound.Runtime.Culling.EmitUI).
            if (camera.CanvasCopies <= 0) return;
            int first = into.Count;
            var cameraCanvases = DrawnCameraCanvases(camera.Camera);
            int count = cameraCanvases.Count;
            if (count == 0) return;
            int camMask = camera.Camera != null ? camera.Camera.cullingMask : ~0;
            int mask = camMask & layerMask;
            bool isSceneView = camera.Camera != null && camera.Camera.cameraType == CameraType.SceneView;
            bool hasFrustum = !isSceneView && camera.Camera != null && !camera.Projection.Equals(Matrix4x4.zero);
            Matrix4x4 viewProj = hasFrustum ? camera.Projection * camera.View : default;
            int globalVisualVer = s_VisualVersion;
            for (int ci = 0; ci < count; ci++)
            {
                var canvas = cameraCanvases[ci];
                if ((mask & (1 << canvas.m_GameObject.m_Layer)) == 0)
                {
                    if (Trace.RenderDetailOn && Time.frameCount % 60 == 1 && (camMask & (1 << canvas.m_GameObject.m_Layer)) == 0)
                        Trace.Render($"  canvas '{canvas.name}' culled by camera '{camera.Camera?.name}' (layer {canvas.m_GameObject.m_Layer})");
                    continue;
                }
                if (CanSkipCameraCanvas(canvas, isSceneView, hasFrustum, in viewProj, rangeLow, rangeHigh, globalVisualVer))
                    continue;
                CollectCanvas(canvas, camera, into);
            }
            // The further copies draw the same geometry again, each copy after the one before where
            // the sort leaves them tied (the order between copies is unmeasured: one blended draw
            // over another of the same colour gives the same result either way).
            int added = into.Count - first;
            for (int copy = 1; copy < camera.CanvasCopies; copy++)
                for (int i = 0; i < added; i++)
                {
                    var item = into[first + i];
                    item.Sequence = FrameBuilder.NextSequence();
                    into.Add(item);
                }
        }

        void CollectCanvas(Canvas canvas, FrameBuilder.CameraContext camera, List<FrameBuilder.DrawItem> into)
        {
            int before = into.Count;
            CollectCanvasDraws(canvas, camera, into);
            if (Trace.RenderDetailOn && Time.frameCount % 60 == 1)
                Trace.Render($"  canvas '{canvas.name}' ({canvas.m_RenderMode}, camera '{camera?.Camera?.name ?? "overlay"}', layer {canvas.m_GameObject.m_Layer}, order {canvas.sortingOrder}): {into.Count - before} draws");
        }

        void CollectCanvasDraws(Canvas canvas, FrameBuilder.CameraContext camera, List<FrameBuilder.DrawItem> into)
        {
            Transform.SyncJobs();
            var root = canvas.rootCanvas;
            int layer = canvas.cachedSortingLayerValue;
            int order = canvas.sortingOrder;
            float parentAlpha = InheritedAlphaAbove(canvas.transform.m_Parent);
            bool linearColorSpace = QualitySettings.activeColorSpace == ColorSpace.Linear;
            int alphaTexCount = CanvasRenderer.s_AlphaTextureCount;
            bool isCamera = camera != null;
            bool isSceneView = isCamera && camera.Camera != null && camera.Camera.cameraType == CameraType.SceneView;

            int canvasHierarchyVer = canvas.m_HierarchyVersion;
            int topoVer = s_CanvasTopologyVersion;
            int globalVisualVer = s_VisualVersion;
            int localVisualVer = canvas.m_LocalVisualVersion;
            int localGroupVer = canvas.m_LocalGroupVersion;
            int rectVer = canvas.m_RectVersion;
            int canvasTVer = canvas.transform.SyncedVersion;
            int rootTVer = root.transform.SyncedVersion;
            int matVer = Material.s_AnyVersion;
            int texSync = Texture.s_SyncEpoch;
            int texDestroyed = Texture.s_DestroyedEpoch;

            // Tier 1: Whole-canvas draw cache hit (for both Overlay and non-SceneView Camera canvases).
            if (!isSceneView
                && canvas.m_CachedOverlayValid
                && canvas.m_CachedOverlayIsCamera == isCamera
                && canvas.m_CachedOverlayHierarchyVer == canvasHierarchyVer
                && canvas.m_CachedOverlayGlobalVisualVer == globalVisualVer
                && canvas.m_CachedOverlayLocalVisualVer == localVisualVer
                && canvas.m_CachedOverlayRectVer == rectVer
                && canvas.m_CachedOverlayCanvasTransformVer == canvasTVer
                && canvas.m_CachedOverlayRootTransformVer == rootTVer
                && canvas.m_CachedOverlayMatVer == matVer
                && canvas.m_CachedOverlayTexSync == texSync
                && canvas.m_CachedOverlayTexDestroyed == texDestroyed
                && canvas.m_CachedOverlayLinear == linearColorSpace
                && canvas.m_CachedOverlayAlphaTexCount == alphaTexCount
                && canvas.m_CachedOverlayLayer == layer
                && canvas.m_CachedOverlayOrder == order
                && FloatBits.Same(canvas.m_CachedOverlayParentAlpha, parentAlpha))
            {
                bool meshesValid = true;
                var tracked = canvas.m_CachedOverlayMeshes;
                int meshCount = canvas.m_CachedOverlayMeshCount;
                for (int i = 0; i < meshCount; i++)
                {
                    var (m, ver, bVer) = tracked[i];
                    if (m == null || m.m_Destroyed || m.m_ContentVersion != ver || m.m_BoundsVersion != bVer)
                    {
                        meshesValid = false;
                        break;
                    }
                }
                if (meshesValid)
                {
                    s_Tier1Hits++;
                    var cached = canvas.m_CachedOverlayItems;
                    int count = canvas.m_CachedOverlayCount;
                    if (!isCamera)
                    {
                        for (int i = 0; i < count; i++)
                        {
                            var item = cached[i];
                            item.Sequence = FrameBuilder.NextSequence();
                            into.Add(item);
                        }
                    }
                    else if (count > 0)
                    {
                        float cachedDistance = FrameBuilder.Distance(camera, canvas.m_CachedDrawnBoundsCenter);
                        for (int i = 0; i < count; i++)
                        {
                            var item = cached[i];
                            item.Sequence = FrameBuilder.NextSequence();
                            item.Distance = cachedDistance;
                            into.Add(item);
                        }
                    }
                    return;
                }
            }

            int first = into.Count;
            s_HasDrawnBounds = false;
            s_HasCullBounds = false;
            s_WalkMinQueue = int.MaxValue;
            s_WalkMaxQueue = int.MinValue;
            s_WalkTrackedMeshCount = 0;
            // Nothing the walk does moves the root: its matrices once for the whole canvas.
            long combinedHierarchyKey = ((long)root.m_HierarchyVersion << 32) | (uint)canvasHierarchyVer;
            var placement = new RootPlacement(root.transform, combinedHierarchyKey);

            // Tier 2: Flat compiled entry list — skip DFS walk and m_Components scans, and only
            // rebuild CanvasRenderers whose own visual/transform/mesh version actually changed.
            bool canUseCompiled = !isSceneView
                && alphaTexCount == 0
                && canvas.m_CompiledValid
                && canvas.m_CompiledHierarchyVer == canvasHierarchyVer
                && FloatBits.Same(canvas.m_CompiledParentAlpha, parentAlpha)
                && (!canvas.m_CompiledHasGroups || canvas.m_CompiledLocalGroupVer == localGroupVer);

            if (canUseCompiled)
            {
                s_Tier2Hits++;
                s_WalkAllRectTransforms = canvas.m_CompiledAllRectTransforms;
                bool sharedStateSame = canvas.m_CompiledIsCamera == isCamera
                    && canvas.m_CompiledRootTransformVer == placement.RootTransformVer
                    && canvas.m_CompiledMatVer == matVer
                    && canvas.m_CompiledTexSync == texSync
                    && canvas.m_CompiledTexDestroyed == texDestroyed
                    && canvas.m_CompiledLinear == linearColorSpace
                    && canvas.m_CompiledLayer == layer
                    && canvas.m_CompiledOrder == order
                    && canvas.m_CompiledGlobalVisualVer == globalVisualVer;

                var entries = canvas.m_CompiledEntries;
                int entryCount = canvas.m_CompiledEntryCount;
                var prevItems = canvas.m_CachedOverlayItems;
                int prevItemCount = canvas.m_CachedOverlayCount;
                Canvas.CompiledCameraBounds[] camBounds = null;
                if (isCamera)
                {
                    if (canvas.m_CompiledCamBounds == null || canvas.m_CompiledCamBounds.Length < entryCount)
                        canvas.m_CompiledCamBounds = entryCount > 0 ? new Canvas.CompiledCameraBounds[entryCount] : Array.Empty<Canvas.CompiledCameraBounds>();
                    camBounds = canvas.m_CompiledCamBounds;
                }
                for (int ei = 0; ei < entryCount; ei++)
                {
                    ref var entry = ref entries[ei];
                    byte flags = entry.Flags;
                    if ((flags & Canvas.CompiledEntry.FlagIsPop) == 0)
                    {
                        var cr = entry.Renderer;
                        bool hasCachedDraw = (flags & Canvas.CompiledEntry.FlagHasCachedDraw) != 0;
                        bool cachedCulled = (flags & Canvas.CompiledEntry.FlagCachedCulled) != 0;
                        bool cachedAlwaysGamma = (flags & Canvas.CompiledEntry.FlagCachedAlwaysGamma) != 0;
                        if (sharedStateSame
                            && hasCachedDraw
                            && (cachedCulled || (prevItems != null && (uint)entry.CachedDrawIndex < (uint)prevItemCount))
                            && cr.m_VisualVersion == entry.CachedRendererVer
                            && entry.Transform.m_Version == entry.CachedTransformVer
                            && ReferenceEquals(cr.m_Mesh, entry.CachedMesh)
                            && (ReferenceEquals(entry.CachedMesh, null) || (!entry.CachedMesh.m_Destroyed
                                && entry.CachedMesh.m_ContentVersion == entry.CachedMeshContentVer
                                && entry.CachedMesh.m_BoundsVersion == entry.CachedMeshBoundsVer))
                            && entry.EffectiveCanvas.m_VertexColorAlwaysGammaSpace == cachedAlwaysGamma)
                        {
                            if (!cachedCulled)
                            {
                                if (!ReferenceEquals(entry.CachedMesh, null)) TrackWalkMesh(entry.CachedMesh);
                                var item = prevItems[entry.CachedDrawIndex];
                                item.Sequence = FrameBuilder.NextSequence();
                                entry.CachedDrawIndex = into.Count - first;
                                into.Add(item);
                                int q = entry.CachedQueue;
                                if (q < s_WalkMinQueue) s_WalkMinQueue = q;
                                if (q > s_WalkMaxQueue) s_WalkMaxQueue = q;
                                if (isCamera)
                                {
                                    ref var cb = ref camBounds[ei];
                                    if (cb.HasDrawnBounds) EncapsulateBounds(ref s_DrawnBounds, ref s_HasDrawnBounds, cb.DrawnBounds);
                                    if (cb.HasCullBounds) EncapsulateBounds(ref s_CullBounds, ref s_HasCullBounds, cb.CullBounds);
                                }
                            }
                            else if (!ReferenceEquals(cr.m_Mesh, null) && !cr.m_Mesh.m_Destroyed && !cr.m_Cull && cr.m_MaterialCount != 0)
                            {
                                TrackWalkMesh(cr.m_Mesh);
                            }
                            continue;
                        }
                        if (isCamera)
                            EmitCompiledRendererDraws(ref entry, ref camBounds[ei], in placement, true, into, first, layer, order, linearColorSpace);
                        else
                        {
                            Canvas.CompiledCameraBounds dummyBounds = default;
                            EmitCompiledRendererDraws(ref entry, ref dummyBounds, in placement, false, into, first, layer, order, linearColorSpace);
                        }
                    }
                    else
                    {
                        EmitRendererPopDraws(entry.Renderer, entry.Transform, entry.EffectiveCanvas, in placement, into, layer, order, entry.GroupAlpha, linearColorSpace);
                    }
                }
                canvas.m_CompiledIsCamera = isCamera;
                canvas.m_CompiledRootTransformVer = placement.RootTransformVer;
                canvas.m_CompiledMatVer = matVer;
                canvas.m_CompiledTexSync = texSync;
                canvas.m_CompiledTexDestroyed = texDestroyed;
                canvas.m_CompiledLinear = linearColorSpace;
                canvas.m_CompiledLayer = layer;
                canvas.m_CompiledOrder = order;
                canvas.m_CompiledGlobalVisualVer = globalVisualVer;
            }
            else
            {
                // Tier 3: Full DFS walk (rebuilds flat compiled entry list when !isSceneView && alphaTexCount == 0).
                s_Tier3Walks++;
                s_WalkAllRectTransforms = true;
                s_WalkCompiledCount = 0;
                s_WalkHasGroups = false;
                bool compile = !isSceneView && alphaTexCount == 0;
                if (m_Batches.HasEntries) m_Batches.Clear();
                bool useAlphaBatches = alphaTexCount > 0;
                ulong camSceneMask = isSceneView ? camera.Camera.EffectiveSceneCullingMask : SceneConstants.GameViewObjects;
                Walk(canvas.transform, canvas, canvas, in placement, isCamera, into, first, layer, order, isCanvasRoot: true, parentAlpha, linearColorSpace, useAlphaBatches, isSceneView, camSceneMask, compile, topoVer);

                if (compile)
                {
                    int prevCompiled = canvas.m_CompiledEntryCount;
                    if (s_WalkCompiledCount > 0)
                    {
                        if (canvas.m_CompiledEntries == null || canvas.m_CompiledEntries.Length < s_WalkCompiledCount)
                            canvas.m_CompiledEntries = new Canvas.CompiledEntry[s_WalkCompiledCount];
                        Array.Copy(s_WalkCompiledEntries, 0, canvas.m_CompiledEntries, 0, s_WalkCompiledCount);
                        if (isCamera)
                        {
                            if (canvas.m_CompiledCamBounds == null || canvas.m_CompiledCamBounds.Length < s_WalkCompiledCount)
                                canvas.m_CompiledCamBounds = new Canvas.CompiledCameraBounds[s_WalkCompiledCount];
                            Array.Copy(s_WalkCompiledCamBounds, 0, canvas.m_CompiledCamBounds, 0, s_WalkCompiledCount);
                        }
                        else
                        {
                            canvas.m_CompiledCamBounds = null;
                        }
                    }
                    if (canvas.m_CompiledEntries != null && s_WalkCompiledCount < prevCompiled)
                        Array.Clear(canvas.m_CompiledEntries, s_WalkCompiledCount, prevCompiled - s_WalkCompiledCount);
                    canvas.m_CompiledEntryCount = s_WalkCompiledCount;
                    canvas.m_CompiledAllRectTransforms = s_WalkAllRectTransforms;
                    canvas.m_CompiledHasGroups = s_WalkHasGroups;
                    canvas.m_CompiledIsCamera = isCamera;
                    canvas.m_CompiledHierarchyVer = canvasHierarchyVer;
                    canvas.m_CompiledLocalGroupVer = localGroupVer;
                    canvas.m_CompiledGlobalVisualVer = globalVisualVer;
                    canvas.m_CompiledRootTransformVer = placement.RootTransformVer;
                    canvas.m_CompiledMatVer = matVer;
                    canvas.m_CompiledTexSync = texSync;
                    canvas.m_CompiledTexDestroyed = texDestroyed;
                    canvas.m_CompiledLinear = linearColorSpace;
                    canvas.m_CompiledLayer = layer;
                    canvas.m_CompiledOrder = order;
                    canvas.m_CompiledParentAlpha = parentAlpha;
                    canvas.m_CompiledValid = true;
                }
                else if (!isSceneView)
                {
                    if (canvas.m_CompiledEntries != null && canvas.m_CompiledEntryCount > 0)
                        Array.Clear(canvas.m_CompiledEntries, 0, canvas.m_CompiledEntryCount);
                    canvas.m_CompiledEntryCount = 0;
                    canvas.m_CompiledValid = false;
                }
                if (s_WalkCompiledCount > 0)
                {
                    Array.Clear(s_WalkCompiledEntries, 0, s_WalkCompiledCount);
                    s_WalkCompiledCount = 0;
                }
            }

            if (!isSceneView)
            {
                if (s_WalkAllRectTransforms)
                {
                    int added = into.Count - first;
                    int prevCount = canvas.m_CachedOverlayCount;
                    if (added > 0)
                    {
                        if (canvas.m_CachedOverlayItems == null || canvas.m_CachedOverlayItems.Length < added)
                            canvas.m_CachedOverlayItems = new FrameBuilder.DrawItem[added];
                        for (int i = 0; i < added; i++)
                            canvas.m_CachedOverlayItems[i] = into[first + i];
                    }
                    if (canvas.m_CachedOverlayItems != null && added < prevCount)
                        Array.Clear(canvas.m_CachedOverlayItems, added, prevCount - added);
                    canvas.m_CachedOverlayCount = added;

                    int prevMeshCount = canvas.m_CachedOverlayMeshCount;
                    if (s_WalkTrackedMeshCount > 0)
                    {
                        if (canvas.m_CachedOverlayMeshes == null || canvas.m_CachedOverlayMeshes.Length < s_WalkTrackedMeshCount)
                            canvas.m_CachedOverlayMeshes = new (Mesh, int, int)[s_WalkTrackedMeshCount];
                        Array.Copy(s_WalkTrackedMeshes, 0, canvas.m_CachedOverlayMeshes, 0, s_WalkTrackedMeshCount);
                    }
                    if (canvas.m_CachedOverlayMeshes != null && s_WalkTrackedMeshCount < prevMeshCount)
                        Array.Clear(canvas.m_CachedOverlayMeshes, s_WalkTrackedMeshCount, prevMeshCount - s_WalkTrackedMeshCount);
                    canvas.m_CachedOverlayMeshCount = s_WalkTrackedMeshCount;
                    canvas.m_CachedOverlayHierarchyVer = canvasHierarchyVer;
                    canvas.m_CachedOverlayGlobalVisualVer = globalVisualVer;
                    canvas.m_CachedOverlayLocalVisualVer = localVisualVer;
                    canvas.m_CachedOverlayVisualVer = unchecked(globalVisualVer * 397 ^ localVisualVer);
                    canvas.m_CachedOverlayRectVer = rectVer;
                    canvas.m_CachedOverlayCanvasTransformVer = canvasTVer;
                    canvas.m_CachedOverlayRootTransformVer = rootTVer;
                    canvas.m_CachedOverlayMatVer = matVer;
                    canvas.m_CachedOverlayTexSync = texSync;
                    canvas.m_CachedOverlayTexDestroyed = texDestroyed;
                    canvas.m_CachedOverlayLinear = linearColorSpace;
                    canvas.m_CachedOverlayAlphaTexCount = alphaTexCount;
                    canvas.m_CachedOverlayLayer = layer;
                    canvas.m_CachedOverlayOrder = order;
                    canvas.m_CachedOverlayParentAlpha = parentAlpha;
                    canvas.m_CachedOverlayIsCamera = isCamera;
                    canvas.m_CachedDrawnBoundsCenter = s_HasDrawnBounds ? s_DrawnBounds.center : Vector3.zero;
                    canvas.m_CachedOverlayValid = true;
                }
                else
                {
                    if (canvas.m_CachedOverlayItems != null && canvas.m_CachedOverlayCount > 0)
                        Array.Clear(canvas.m_CachedOverlayItems, 0, canvas.m_CachedOverlayCount);
                    if (canvas.m_CachedOverlayMeshes != null && canvas.m_CachedOverlayMeshCount > 0)
                        Array.Clear(canvas.m_CachedOverlayMeshes, 0, canvas.m_CachedOverlayMeshCount);
                    canvas.m_CachedOverlayCount = 0;
                    canvas.m_CachedOverlayMeshCount = 0;
                    canvas.m_CachedOverlayValid = false;
                }
            }
            if (s_WalkTrackedMeshCount > 0)
            {
                Array.Clear(s_WalkTrackedMeshes, 0, s_WalkTrackedMeshCount);
                s_WalkTrackedMeshCount = 0;
            }
            if (isCamera && !isSceneView)
            {
                canvas.m_CachedDrawHierarchyVer = canvasHierarchyVer;
                canvas.m_CachedDrawGlobalVisualVer = globalVisualVer;
                canvas.m_CachedDrawLocalVisualVer = localVisualVer;
                canvas.m_CachedDrawParentAlpha = parentAlpha;
                canvas.m_CachedDrawRectVer = rectVer;
                canvas.m_CachedDrawCanvasTransformVer = canvasTVer;
                canvas.m_CachedDrawRootTransformVer = rootTVer;
                canvas.m_CachedAllRectTransforms = s_WalkAllRectTransforms;
                canvas.m_CachedMinQueue = s_WalkMinQueue;
                canvas.m_CachedMaxQueue = s_WalkMaxQueue;
                canvas.m_CachedHasCullBounds = s_HasCullBounds;
                canvas.m_CachedCullBounds = s_CullBounds;
            }
            if (!isCamera || first == into.Count) return;
            // Among the camera's draws a canvas sorts as one unit, at the centre of the bounds of
            // what it draws (not at its own transform): a canvas whose content lies behind its root
            // sorts behind (measured in Unity 6, tests/projects/sorting).
            float distance = FrameBuilder.Distance(camera, s_DrawnBounds.center);
            for (int i = first; i < into.Count; i++)
            {
                var item = into[i];
                item.Distance = distance;
                into[i] = item;
            }
        }

        /// <summary>The world bounds of the canvas being collected, so far.</summary>
        static Bounds s_DrawnBounds;
        static bool s_HasDrawnBounds;
        static Bounds s_CullBounds;
        static bool s_HasCullBounds;
        static int s_WalkMinQueue;
        static int s_WalkMaxQueue;
        static bool s_WalkAllRectTransforms;
        static bool s_WalkHasGroups;
        static (Mesh Mesh, int ContentVer, int BoundsVer)[] s_WalkTrackedMeshes = new (Mesh, int, int)[16];
        static int s_WalkTrackedMeshCount;
        static Canvas.CompiledEntry[] s_WalkCompiledEntries = new Canvas.CompiledEntry[16];
        static Canvas.CompiledCameraBounds[] s_WalkCompiledCamBounds = Array.Empty<Canvas.CompiledCameraBounds>();
        static int s_WalkCompiledCount;

        static void TrackWalkMesh(Mesh m)
        {
            if (m == null) return;
            if (s_WalkTrackedMeshCount >= s_WalkTrackedMeshes.Length)
                Array.Resize(ref s_WalkTrackedMeshes, s_WalkTrackedMeshes.Length * 2);
            s_WalkTrackedMeshes[s_WalkTrackedMeshCount++] = (m, m.m_ContentVersion, m.m_BoundsVersion);
        }

        static int AllocWalkCompiledSlot(bool isCamera)
        {
            int idx = s_WalkCompiledCount++;
            if (idx >= s_WalkCompiledEntries.Length)
                Array.Resize(ref s_WalkCompiledEntries, s_WalkCompiledEntries.Length * 2);
            if (isCamera && idx >= s_WalkCompiledCamBounds.Length)
            {
                int nextLen = s_WalkCompiledCamBounds.Length == 0 ? 16 : s_WalkCompiledCamBounds.Length * 2;
                while (nextLen <= idx) nextLen *= 2;
                Array.Resize(ref s_WalkCompiledCamBounds, nextLen);
            }
            return idx;
        }

        static Bounds TransformBounds(Bounds local, in Matrix4x4 model)
        {
            var c = model.MultiplyPoint3x4(local.center);
            var e = local.extents;
            var x = model.MultiplyVector(new Vector3(e.x, 0f, 0f));
            var y = model.MultiplyVector(new Vector3(0f, e.y, 0f));
            var z = model.MultiplyVector(new Vector3(0f, 0f, e.z));
            var extents = new Vector3(
                Math.Abs(x.x) + Math.Abs(y.x) + Math.Abs(z.x),
                Math.Abs(x.y) + Math.Abs(y.y) + Math.Abs(z.y),
                Math.Abs(x.z) + Math.Abs(y.z) + Math.Abs(z.z));
            return new Bounds(c, extents * 2f);
        }

        static void EncapsulateBounds(ref Bounds accum, ref bool hasBounds, Bounds world)
        {
            if (hasBounds) accum.Encapsulate(world);
            else { accum = world; hasBounds = true; }
        }

        static void AddBoundsInto(ref Bounds accum, ref bool hasBounds, Bounds local, in Matrix4x4 model) =>
            EncapsulateBounds(ref accum, ref hasBounds, TransformBounds(local, in model));

        static void AddDrawnBounds(Bounds local, in Matrix4x4 model) =>
            AddBoundsInto(ref s_DrawnBounds, ref s_HasDrawnBounds, local, in model);

        static void AddCullBounds(Bounds local, in Matrix4x4 model) =>
            AddBoundsInto(ref s_CullBounds, ref s_HasCullBounds, local, in model);

        /// <summary>Whether a canvas lies under a disabled one: nothing there is drawn, enabled
        /// canvases included (measured, 6000.0, tests/projects/sorting).</summary>
        static bool UnderDisabledCanvas(Canvas canvas)
        {
            for (var t = canvas.transform.m_Parent; t != null; t = t.m_Parent)
            {
                var parent = t.m_GameObject.m_Canvas;
                if (parent != null && !parent.m_Destroyed && !parent.m_Enabled) return true;
            }
            return false;
        }

        /// <summary>The root canvas's placement: the world matrix its draws carry and its inverse.</summary>
        readonly struct RootPlacement
        {
            internal readonly Transform Root;
            internal readonly Matrix4x4 ToWorld, FromWorld;
            internal readonly int RootTransformVer;
            internal readonly long HierarchyRev;
            internal readonly bool IsIdentity;

            internal RootPlacement(Transform root, long hierarchyRev)
            {
                Root = root;
                ToWorld = root.localToWorldMatrix;
                FromWorld = root.worldToLocalMatrix;
                RootTransformVer = root.m_Version;
                HierarchyRev = hierarchyRev;
                IsIdentity = FromWorld.Equals(Matrix4x4.identity);
            }
        }

        static float InheritedAlphaAbove(Transform parent)
        {
            float alpha = 1f;
            for (var t = parent; t != null; t = t.m_Parent)
            {
                var comps = t.m_GameObject.m_Components;
                for (int i = 0; i < comps.Count; i++)
                {
                    if (comps[i] is CanvasGroup g && g.m_Enabled && !g.m_Destroyed)
                    {
                        alpha *= g.m_Alpha;
                        if (g.m_IgnoreParentGroups) return alpha;
                    }
                }
            }
            return alpha;
        }

        void Walk(Transform t, Canvas sortingCanvas, Canvas canvas, in RootPlacement root, bool isCamera, List<FrameBuilder.DrawItem> into,
            int firstDrawIndex, int layer, int order, bool isCanvasRoot, float parentAlpha, bool linearColorSpace, bool useAlphaBatches,
            bool isSceneView, ulong camSceneMask, bool compile, int topoVer)
        {
            var go = t.m_GameObject;
            if (!go.m_IsActive) return;
            if (t is not RectTransform) s_WalkAllRectTransforms = false;
            bool hiddenInSceneView = isSceneView && (go.EffectiveSceneCullingMask & camSceneMask) == 0UL;
            var comps = go.m_Components;
            int compCount = comps.Count;
            CanvasRenderer singleCr = null;
            bool multiCr = false;
            bool hasPop = false;
            float localGroupAlpha = 1f;
            bool ignoreParentGroups = false;
            bool stopGroups = false;
            for (int ci = 0; ci < compCount; ci++)
            {
                var c = comps[ci];
                if (!isCanvasRoot && c is Canvas nested && !nested.m_Destroyed)
                {
                    // A disabled nested canvas hides everything under it (measured, 6000.0).
                    if (!nested.m_Enabled) return;
                    // A nested canvas that sorts on its own is drawn separately.
                    if (nested.m_OverrideSorting) return;
                    // Color batching follows the nearest Canvas, independently of sorting.
                    canvas = nested;
                }
                else if (c is CanvasGroup g && !g.m_Destroyed)
                {
                    s_WalkHasGroups = true;
                    if (!stopGroups && g.m_Enabled)
                    {
                        localGroupAlpha *= g.m_Alpha;
                        if (g.m_IgnoreParentGroups)
                        {
                            ignoreParentGroups = true;
                            stopGroups = true;
                        }
                    }
                }
                else if (!hiddenInSceneView && c is CanvasRenderer cr && !cr.m_Destroyed)
                {
                    if (singleCr == null) singleCr = cr;
                    else multiCr = true;
                    if (cr.m_PopMaterialCount != 0) hasPop = true;
                }
            }
            float groupAlpha = ignoreParentGroups ? localGroupAlpha : (localGroupAlpha == 1f ? parentAlpha : parentAlpha * localGroupAlpha);
            if (singleCr != null)
            {
                if (!multiCr)
                {
                    EmitWalkRenderer(singleCr, t, sortingCanvas, canvas, in root, isCamera, into, firstDrawIndex, layer, order, groupAlpha, linearColorSpace, useAlphaBatches, isSceneView, compile, topoVer);
                }
                else
                {
                    for (int ci = 0; ci < compCount; ci++)
                        if (comps[ci] is CanvasRenderer cr && !cr.m_Destroyed)
                            EmitWalkRenderer(cr, t, sortingCanvas, canvas, in root, isCamera, into, firstDrawIndex, layer, order, groupAlpha, linearColorSpace, useAlphaBatches, isSceneView, compile, topoVer);
                }
            }
            var children = t.m_Children;
            int childCount = children.Count;
            for (int i = 0; i < childCount; i++)
                Walk(children[i], sortingCanvas, canvas, in root, isCamera, into, firstDrawIndex, layer, order, isCanvasRoot: false, groupAlpha, linearColorSpace, useAlphaBatches, isSceneView, camSceneMask, compile, topoVer);
            // A mask's pop instructions after its children: its mesh again with the materials that
            // undo its stencil (uGUI's Mask sets them; they write no colour). Without them a mask's
            // stencil stays for everything drawn after it.
            if (hasPop)
            {
                if (!multiCr)
                {
                    if (compile)
                    {
                        int idx = AllocWalkCompiledSlot(isCamera);
                        ref var popEntry = ref s_WalkCompiledEntries[idx];
                        popEntry = default;
                        popEntry.Renderer = singleCr;
                        popEntry.Transform = t;
                        popEntry.EffectiveCanvas = canvas;
                        popEntry.GroupAlpha = groupAlpha;
                        popEntry.CachedDrawIndex = -1;
                        popEntry.Flags = Canvas.CompiledEntry.FlagIsPop;
                        if (isCamera) s_WalkCompiledCamBounds[idx] = default;
                    }
                    EmitRendererPopDraws(singleCr, t, canvas, in root, into, layer, order, groupAlpha, linearColorSpace);
                }
                else
                {
                    for (int ci = 0; ci < compCount; ci++)
                        if (comps[ci] is CanvasRenderer cr && !cr.m_Destroyed && cr.m_PopMaterialCount != 0)
                        {
                            if (compile)
                            {
                                int idx = AllocWalkCompiledSlot(isCamera);
                                ref var popEntry = ref s_WalkCompiledEntries[idx];
                                popEntry = default;
                                popEntry.Renderer = cr;
                                popEntry.Transform = t;
                                popEntry.EffectiveCanvas = canvas;
                                popEntry.GroupAlpha = groupAlpha;
                                popEntry.CachedDrawIndex = -1;
                                popEntry.Flags = Canvas.CompiledEntry.FlagIsPop;
                                if (isCamera) s_WalkCompiledCamBounds[idx] = default;
                            }
                            EmitRendererPopDraws(cr, t, canvas, in root, into, layer, order, groupAlpha, linearColorSpace);
                        }
                }
            }
        }

        void EmitWalkRenderer(CanvasRenderer cr, Transform t, Canvas sortingCanvas, Canvas effectiveCanvas, in RootPlacement root, bool isCamera,
            List<FrameBuilder.DrawItem> into, int firstDrawIndex, int layer, int order, float groupAlpha, bool linearColorSpace, bool useAlphaBatches,
            bool isSceneView, bool compile, int topoVer)
        {
            if (compile)
            {
                cr.m_OwningCanvas = sortingCanvas;
                cr.m_OwningTopoVer = topoVer;
                int idx = AllocWalkCompiledSlot(isCamera);
                ref var entry = ref s_WalkCompiledEntries[idx];
                entry = default;
                entry.Renderer = cr;
                entry.Transform = t;
                entry.EffectiveCanvas = effectiveCanvas;
                entry.GroupAlpha = groupAlpha;
                entry.CachedDrawIndex = -1;
                if (isCamera)
                {
                    s_WalkCompiledCamBounds[idx] = default;
                    EmitCompiledRendererDraws(ref entry, ref s_WalkCompiledCamBounds[idx], in root, true, into, firstDrawIndex, layer, order, linearColorSpace);
                }
                else
                {
                    Canvas.CompiledCameraBounds dummyBounds = default;
                    EmitCompiledRendererDraws(ref entry, ref dummyBounds, in root, false, into, firstDrawIndex, layer, order, linearColorSpace);
                }
                return;
            }
            EmitRendererDraws(cr, t, effectiveCanvas, in root, isCamera, isSceneView, into, layer, order, groupAlpha, linearColorSpace, useAlphaBatches);
        }

        void EmitCompiledRendererDraws(ref Canvas.CompiledEntry entry, ref Canvas.CompiledCameraBounds camBounds, in RootPlacement root, bool isCamera,
            List<FrameBuilder.DrawItem> into, int firstDrawIndex, int layer, int order, bool linearColorSpace)
        {
            var cr = entry.Renderer;
            var t = entry.Transform;
            var canvas = entry.EffectiveCanvas;
            float groupAlpha = entry.GroupAlpha;
            bool alwaysGamma = canvas.m_VertexColorAlwaysGammaSpace;
            var srcMesh = cr.m_Mesh;
            bool meshAlive = !ReferenceEquals(srcMesh, null) && !srcMesh.m_Destroyed;
            byte gammaBit = alwaysGamma ? Canvas.CompiledEntry.FlagCachedAlwaysGamma : (byte)0;

            entry.CachedRendererVer = cr.m_VisualVersion;
            entry.CachedTransformVer = t.m_Version;
            entry.CachedMesh = meshAlive ? srcMesh : null;
            entry.CachedMeshContentVer = meshAlive ? srcMesh.m_ContentVersion : 0;
            entry.CachedMeshBoundsVer = meshAlive ? srcMesh.m_BoundsVersion : 0;
            entry.CachedDrawIndex = -1;
            if (isCamera)
            {
                camBounds.HasDrawnBounds = false;
                camBounds.HasCullBounds = false;
            }

            int matCount = cr.m_MaterialCount;
            if (cr.m_Cull || !meshAlive || matCount == 0)
            {
                entry.Flags = (byte)(Canvas.CompiledEntry.FlagHasCachedDraw | Canvas.CompiledEntry.FlagCachedCulled | gammaBit);
                return;
            }
            TrackWalkMesh(srcMesh);
            float alpha = cr.m_Color.a * groupAlpha;
            if (alpha <= 0f || (cr.m_CullTransparentMesh && cr.IsMeshAllTransparent()))
            {
                entry.Flags = (byte)(Canvas.CompiledEntry.FlagHasCachedDraw | Canvas.CompiledEntry.FlagCachedCulled | gammaBit);
                return;
            }
            Material singleHeld = null;
            if (matCount == 1)
            {
                singleHeld = cr.m_Materials.Length > 0 ? cr.m_Materials[0] : null;
                if (!ReferenceEquals(singleHeld, null) && singleHeld == null)
                {
                    entry.Flags = (byte)(Canvas.CompiledEntry.FlagHasCachedDraw | Canvas.CompiledEntry.FlagCachedCulled | gammaBit);
                    return;
                }
            }
            var color = new Color(cr.m_Color.r, cr.m_Color.g, cr.m_Color.b, alpha);
            var model = root.ToWorld;
            Mesh preparedMesh;
            long tPrep = StageProfile.BeginTimestamp();
            if (!isCamera)
            {
                preparedMesh = cr.PrepareCanvasMesh(
                    color,
                    linearColorSpace && !alwaysGamma,
                    t,
                    root.Root,
                    in root.FromWorld,
                    root.RootTransformVer,
                    root.HierarchyRev,
                    root.IsIdentity);
            }
            else
            {
                preparedMesh = cr.PrepareCanvasMesh(
                    color,
                    linearColorSpace && !alwaysGamma,
                    t,
                    root.Root,
                    in root.FromWorld,
                    root.RootTransformVer,
                    root.HierarchyRev,
                    root.IsIdentity,
                    out var localToWorld);
                var drawnBounds = TransformBounds(srcMesh.bounds, in localToWorld);
                EncapsulateBounds(ref s_DrawnBounds, ref s_HasDrawnBounds, drawnBounds);
                camBounds.HasDrawnBounds = true;
                camBounds.DrawnBounds = drawnBounds;
                if (preparedMesh.m_Vertices != null && preparedMesh.m_Vertices.Length > 0)
                {
                    var cullBounds = TransformBounds(preparedMesh.bounds, in model);
                    EncapsulateBounds(ref s_CullBounds, ref s_HasCullBounds, cullBounds);
                    camBounds.HasCullBounds = true;
                    camBounds.CullBounds = cullBounds;
                }
            }
            if (tPrep != 0L) StageProfile.AddCanvasPrepTicks(System.Diagnostics.Stopwatch.GetTimestamp() - tPrep);
            ulong mesh = preparedMesh.SyncFast();
            ulong texture = cr.m_Texture != null ? TextureHandles.Of(cr.m_Texture) : 0;
            if (matCount == 1)
            {
                var material = singleHeld ?? DefaultMaterial;
                var drawMaterial = cr.CanvasMaterial(material);
                Unbound.Runtime.Profiling.RenderStats.MeasureMesh(preparedMesh, 0, 1, out long tris, out long verts);
                int queue = material.RenderQueueInternal();
                if (queue < s_WalkMinQueue) s_WalkMinQueue = queue;
                if (queue > s_WalkMaxQueue) s_WalkMaxQueue = queue;
                int drawIndex = into.Count - firstDrawIndex;
                into.Add(new FrameBuilder.DrawItem
                {
                    Mesh = mesh,
                    CanvasDraw = true,
                    Submesh = 0,
                    Triangles = tris,
                    Vertices = verts,
                    Material = drawMaterial,
                    Model = model,
                    Color = Color.white,
                    Properties = DrawProperties(cr, alwaysGamma, null, cr.m_Texture, 0),
                    MainTexture = texture,
                    Queue = queue,
                    SortingLayer = layer,
                    SortingOrder = order,
                    Sequence = FrameBuilder.NextSequence(),
                });
                entry.CachedQueue = queue;
                entry.CachedDrawIndex = drawIndex;
                entry.Flags = (byte)(Canvas.CompiledEntry.FlagHasCachedDraw | gammaBit);
                return;
            }

            // Multi-material CanvasRenderer: emit all slots directly without single-draw caching.
            entry.Flags = gammaBit;
            int submeshes = Math.Max(1, srcMesh.m_SubMeshes.Count);
            for (int i = 0; i < matCount; i++)
            {
                var held = i < cr.m_Materials.Length ? cr.m_Materials[i] : null;
                if (!ReferenceEquals(held, null) && held == null) continue;
                var material = held ?? DefaultMaterial;
                var drawMaterial = cr.CanvasMaterial(material);
                int submesh = Math.Min(i, submeshes - 1);
                Unbound.Runtime.Profiling.RenderStats.MeasureMesh(preparedMesh, submesh, 1, out long tris, out long verts);
                int queue = material.RenderQueueInternal();
                if (queue < s_WalkMinQueue) s_WalkMinQueue = queue;
                if (queue > s_WalkMaxQueue) s_WalkMaxQueue = queue;
                into.Add(new FrameBuilder.DrawItem
                {
                    Mesh = mesh,
                    CanvasDraw = true,
                    Submesh = submesh,
                    Triangles = tris,
                    Vertices = verts,
                    Material = drawMaterial,
                    Model = model,
                    Color = Color.white,
                    Properties = DrawProperties(cr, alwaysGamma, null, cr.m_Texture, i),
                    MainTexture = texture,
                    Queue = queue,
                    SortingLayer = layer,
                    SortingOrder = order,
                    Sequence = FrameBuilder.NextSequence(),
                });
            }
        }

        void EmitRendererDraws(CanvasRenderer cr, Transform t, Canvas canvas, in RootPlacement root, bool isCamera, bool isSceneView,
            List<FrameBuilder.DrawItem> into, int layer, int order, float groupAlpha, bool linearColorSpace, bool useAlphaBatches)
        {
            if (cr.m_Cull || cr.m_Mesh == null || cr.m_MaterialCount == 0) return;
            if (!isSceneView) TrackWalkMesh(cr.m_Mesh);
            // A renderer whose alpha (its own times its groups') is zero or less is never drawn,
            // cullTransparentMesh or not; the flag adds the test for all-transparent vertices
            // (6000.0.71f1, tests/projects/uitransparentcull).
            float alpha = cr.m_Color.a * groupAlpha;
            if (alpha <= 0f) return;
            if (cr.m_CullTransparentMesh && cr.IsMeshAllTransparent()) return;
            var color = new Color(cr.m_Color.r, cr.m_Color.g, cr.m_Color.b, alpha);
            bool alwaysGamma = canvas.m_VertexColorAlwaysGammaSpace;
            var model = root.ToWorld;
            Mesh preparedMesh;
            long tPrep = StageProfile.BeginTimestamp();
            if (!isCamera)
            {
                preparedMesh = cr.PrepareCanvasMesh(
                    color,
                    linearColorSpace && !alwaysGamma,
                    t,
                    root.Root,
                    in root.FromWorld,
                    root.RootTransformVer,
                    root.HierarchyRev,
                    root.IsIdentity);
            }
            else
            {
                preparedMesh = cr.PrepareCanvasMesh(
                    color,
                    linearColorSpace && !alwaysGamma,
                    t,
                    root.Root,
                    in root.FromWorld,
                    root.RootTransformVer,
                    root.HierarchyRev,
                    root.IsIdentity,
                    out var localToWorld);
                AddDrawnBounds(cr.m_Mesh.bounds, in localToWorld);
                if (preparedMesh.m_Vertices != null && preparedMesh.m_Vertices.Length > 0)
                    AddCullBounds(preparedMesh.bounds, in model);
            }
            if (tPrep != 0L) StageProfile.AddCanvasPrepTicks(System.Diagnostics.Stopwatch.GetTimestamp() - tPrep);
            ulong mesh = preparedMesh.SyncFast();
            ulong texture = cr.m_Texture != null ? TextureHandles.Of(cr.m_Texture) : 0;
            int submeshes = Math.Max(1, cr.m_Mesh.m_SubMeshes.Count);
            // Each material slot of each renderer is a draw of its own. A renderer with the same
            // single material and texture as an earlier one of the canvas takes that one's alpha
            // texture (see AlphaBatches).
            int matCount = cr.m_MaterialCount;
            for (int i = 0; i < matCount; i++)
            {
                // A destroyed material, which a renderer keeps until its Graphic gives it
                // another, draws nothing (6000.0.71f1, tests/projects/uitransparentcull
                // destroyed.*, modifier.*: a StencilMaterial entry removed by its only user);
                // destroyed pop materials are skipped alike below (unmeasured). An unset slot
                // draws the default UI material (unmeasured).
                var held = i < cr.m_Materials.Length ? cr.m_Materials[i] : null;
                if (!ReferenceEquals(held, null) && held == null) continue;
                var material = held ?? DefaultMaterial;
                var drawMaterial = cr.CanvasMaterial(material);
                var alphaTexture = useAlphaBatches ? m_Batches.AlphaFor(canvas, material, cr, matCount) : null;
                int submesh = Math.Min(i, submeshes - 1);
                Unbound.Runtime.Profiling.RenderStats.MeasureMesh(preparedMesh, submesh, 1, out long tris, out long verts);
                int queue = material.RenderQueueInternal();
                if (queue < s_WalkMinQueue) s_WalkMinQueue = queue;
                if (queue > s_WalkMaxQueue) s_WalkMaxQueue = queue;
                into.Add(new FrameBuilder.DrawItem
                {
                    Mesh = mesh,
                    CanvasDraw = true,
                    Submesh = submesh,
                    Triangles = tris,
                    Vertices = verts,
                    Material = drawMaterial,
                    Model = model,
                    Color = Color.white,
                    Properties = DrawProperties(cr, alwaysGamma, alphaTexture, cr.m_Texture, i),
                    MainTexture = texture,
                    Queue = queue,
                    SortingLayer = layer,
                    SortingOrder = order,
                    Sequence = FrameBuilder.NextSequence(),
                });
            }
        }

        void EmitRendererPopDraws(CanvasRenderer cr, Transform t, Canvas canvas, in RootPlacement root,
            List<FrameBuilder.DrawItem> into, int layer, int order, float groupAlpha, bool linearColorSpace)
        {
            if (cr.m_Cull || cr.m_Mesh == null || cr.m_MaterialCount == 0) return;
            bool alwaysGamma = canvas.m_VertexColorAlwaysGammaSpace;
            var color = new Color(cr.m_Color.r, cr.m_Color.g, cr.m_Color.b, cr.m_Color.a * groupAlpha);
            var model = root.ToWorld;
            var popMesh = cr.PrepareCanvasMesh(
                color,
                linearColorSpace && !alwaysGamma,
                t,
                root.Root,
                in root.FromWorld,
                root.RootTransformVer,
                root.HierarchyRev,
                root.IsIdentity);
            ulong mesh = popMesh.SyncFast();
            Unbound.Runtime.Profiling.RenderStats.MeasureMesh(popMesh, 0, 1, out long popTris, out long popVerts);
            ulong texture = cr.m_Texture != null ? TextureHandles.Of(cr.m_Texture) : 0;
            for (int i = 0; i < cr.m_PopMaterialCount && i < cr.m_PopMaterials.Length; i++)
            {
                var material = cr.m_PopMaterials[i];
                if (material == null) continue;
                var drawMaterial = cr.CanvasMaterial(material);
                int popQueue = material.RenderQueueInternal();
                if (popQueue < s_WalkMinQueue) s_WalkMinQueue = popQueue;
                if (popQueue > s_WalkMaxQueue) s_WalkMaxQueue = popQueue;
                into.Add(new FrameBuilder.DrawItem
                {
                    Mesh = mesh,
                    CanvasDraw = true,
                    Submesh = 0,
                    Triangles = popTris,
                    Vertices = popVerts,
                    Material = drawMaterial,
                    Model = model,
                    Color = Color.white,
                    Properties = DrawProperties(cr, alwaysGamma, cr.m_AlphaTexture, cr.m_Texture, cr.m_MaterialCount + i),
                    MainTexture = texture,
                    Queue = popQueue,
                    SortingLayer = layer,
                    SortingOrder = order,
                    Sequence = FrameBuilder.NextSequence(),
                });
            }
        }

        /// <summary>A renderer's per-draw properties, with an alpha texture as <c>_AlphaTex</c>
        /// (CanvasRenderer.SetAlphaTexture, 6000.0 Scripting API: "passed to the Shader under the
        /// _AlphaTex property"), over the material's as its texture is over <c>_MainTex</c>.
        /// Without one nothing is passed and the material's own value, else the shader's default,
        /// is sampled (matches the Unity 6000.0.71f1 Editor, tests/projects/uialphaborders canvas:
        /// UI/DefaultETC1 with and without a material _AlphaTex).</summary>
        static readonly int s_TextureSampleAddProperty = Shader.PropertyToID("_TextureSampleAdd");

        static Dictionary<int, object> DrawProperties(CanvasRenderer cr, bool alwaysGamma, Texture alphaTexture, Texture mainTexture, int drawSlot)
        {
            bool alpha8 = mainTexture != null && mainTexture is Texture2D t2 && t2.format == TextureFormat.Alpha8;
            if (!cr.m_HasRectClipping && alphaTexture == null && drawSlot == 0)
            {
                if (cr.m_Slot0HasAlphaTex) cr.ClearSlot0AlphaTexture(s_AlphaTexProperty);
                return CanvasRenderer.SharedUnclippedProperties(alwaysGamma, alpha8);
            }

            var properties = cr.CanvasPropertiesMutable(alwaysGamma, drawSlot);
            bool mutated = false;
            if (drawSlot == 0)
            {
                if (alphaTexture != null)
                {
                    if (!cr.m_Slot0HasAlphaTex || !properties.TryGetValue(s_AlphaTexProperty, out var prevAlpha) || !ReferenceEquals(prevAlpha, alphaTexture))
                    {
                        properties[s_AlphaTexProperty] = alphaTexture;
                        cr.m_Slot0HasAlphaTex = true;
                        mutated = true;
                    }
                }
                else if (cr.m_Slot0HasAlphaTex)
                {
                    properties.Remove(s_AlphaTexProperty);
                    cr.m_Slot0HasAlphaTex = false;
                    mutated = true;
                }
                if (alpha8)
                {
                    if (!cr.m_Slot0HasSampleAdd)
                    {
                        properties[s_TextureSampleAddProperty] = CanvasRenderer.s_AlphaSampleAddBoxed;
                        cr.m_Slot0HasSampleAdd = true;
                        mutated = true;
                    }
                }
                else if (cr.m_Slot0HasSampleAdd)
                {
                    properties.Remove(s_TextureSampleAddProperty);
                    cr.m_Slot0HasSampleAdd = false;
                    mutated = true;
                }
            }
            else
            {
                if (alphaTexture != null)
                {
                    if (!properties.TryGetValue(s_AlphaTexProperty, out var prevAlpha) || !ReferenceEquals(prevAlpha, alphaTexture))
                    {
                        properties[s_AlphaTexProperty] = alphaTexture;
                        mutated = true;
                    }
                }
                else if (properties.Remove(s_AlphaTexProperty))
                {
                    mutated = true;
                }
                if (alpha8)
                {
                    if (!properties.ContainsKey(s_TextureSampleAddProperty))
                    {
                        properties[s_TextureSampleAddProperty] = CanvasRenderer.s_AlphaSampleAddBoxed;
                        mutated = true;
                    }
                }
                else if (properties.Remove(s_TextureSampleAddProperty))
                {
                    mutated = true;
                }
            }
            if (mutated) GfxStream.InvalidateDrawPropertyReuse();
            return properties;
        }

        /// <summary>The alpha textures a canvas walk has given batches. Renderers under one canvas
        /// with the same single material, texture and rect clipping draw with the alpha texture of
        /// the first of them, whatever the others set and whatever is drawn between them, overlapping
        /// draws included, and clipped by one RectMask2D (matches the Unity 6000.0.71f1 Editor,
        /// tests/projects/uialphaborders canvas `shared*` and batches `apart.*`, `over.*`, `mask.*`).
        /// "First" is in drawing order; in every measured case it is also the shallowest, so the
        /// canvas's depth order is not told apart. Unmeasured: renderers with another clip rect or
        /// softness (they keep their own) and stencil Masks' pop draws between them.</summary>
        sealed class AlphaBatches
        {
            readonly struct Key : IEquatable<Key>
            {
                readonly Canvas m_Canvas;
                readonly Material m_Material;
                readonly Texture m_Texture;
                readonly bool m_Clipped;
                readonly Rect m_ClipRect;
                readonly Vector2 m_Softness;

                internal Key(Canvas canvas, Material material, CanvasRenderer cr)
                {
                    m_Canvas = canvas;
                    m_Material = material;
                    m_Texture = cr.m_Texture;
                    m_Clipped = cr.m_HasRectClipping;
                    m_ClipRect = m_Clipped ? cr.m_ClipRect : default;
                    m_Softness = m_Clipped ? cr.m_ClippingSoftness : default;
                }

                public bool Equals(Key other) => ReferenceEquals(m_Canvas, other.m_Canvas) && ReferenceEquals(m_Material, other.m_Material)
                    && ReferenceEquals(m_Texture, other.m_Texture) && m_Clipped == other.m_Clipped
                    && m_ClipRect == other.m_ClipRect && m_Softness == other.m_Softness;

                public override bool Equals(object obj) => obj is Key other && Equals(other);

                public override int GetHashCode() => HashCode.Combine(
                    System.Runtime.CompilerServices.RuntimeHelpers.GetHashCode(m_Canvas),
                    System.Runtime.CompilerServices.RuntimeHelpers.GetHashCode(m_Material),
                    m_Texture is null ? 0 : System.Runtime.CompilerServices.RuntimeHelpers.GetHashCode(m_Texture),
                    m_Clipped, m_ClipRect, m_Softness);
            }

            readonly Dictionary<Key, Texture> m_First = new Dictionary<Key, Texture>();

            internal bool HasEntries => m_First.Count > 0;

            internal void Clear() => m_First.Clear();

            internal Texture AlphaFor(Canvas canvas, Material material, CanvasRenderer cr, int materials)
            {
                if (materials != 1 || material == null) return cr.m_AlphaTexture;
                var key = new Key(canvas, material, cr);
                if (m_First.TryGetValue(key, out var first)) return first;
                m_First.Add(key, cr.m_AlphaTexture);
                return cr.m_AlphaTexture;
            }
        }

        readonly AlphaBatches m_Batches = new AlphaBatches();

        internal static void EnsureRegistered() { }
    }
}

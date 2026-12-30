using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using UnityEngine.Rendering;

namespace UnityEngine
{
    /// <summary>
    /// The root of a UI hierarchy. A root canvas drives its RectTransform from the screen (overlay and
    /// camera modes) and draws the CanvasRenderers below it in hierarchy order; a nested canvas with
    /// overrideSorting draws as a canvas of its own.
    /// </summary>
    [ClassId(223)]
    [RequireComponent(typeof(RectTransform))]
    public sealed partial class Canvas : Behaviour
    {
        public delegate void WillRenderCanvases();

        public static event WillRenderCanvases preWillRenderCanvases;
        public static event WillRenderCanvases willRenderCanvases;

        internal RenderMode m_RenderMode = RenderMode.WorldSpace;
        internal Camera m_Camera;
        internal float m_PlaneDistance = 100f;
        internal bool m_PixelPerfect;
        internal bool m_ReceivesEvents = true;
        internal bool m_OverrideSorting;
        internal bool m_OverridePixelPerfect;
        const float DefaultSortingGridSize = 0.1f;
        internal float m_SortingBucketNormalizedSize;
        internal bool m_VertexColorAlwaysGammaSpace;
        internal AdditionalCanvasShaderChannels m_AdditionalShaderChannels;
        internal int m_SortingLayerID;
        internal short m_SortingOrder;
        internal int m_TargetDisplay;
        internal float m_ScaleFactor = 1f;
        internal float m_ReferencePixelsPerUnit = 100f;
        internal bool m_UpdateRectTransformForStandalone = true;

        bool m_HasEnabled;
        bool m_AddedActive;
        bool m_CountedAttached;
        internal bool m_IsRegistered;
        /// <summary>The depth update that last numbered this canvas as a sorting canvas, and
        /// whether it numbered any renderer then (CanvasSystem.UpdateDepths).</summary>
        internal int m_DepthPass;
        internal bool m_NumbersRenderers;
        internal List<CanvasRenderer> m_DepthRenderers;
        internal int m_DepthHierarchyVer;
        internal bool m_DepthValid;

        /// <summary>Per-canvas invalidation counters so mutating a RectTransform or GameObject
        /// inside one Canvas (or a non-UI object) never busts unrelated Canvases' Tier-1/Tier-2
        /// draw caches or forces full UpdateDepths traversals across them.</summary>
        internal int m_RectVersion = 1;
        internal int m_HierarchyVersion = 1;
        internal int m_LocalVisualVersion = 1;
        internal int m_LocalGroupVersion = 1;
        internal int m_CachedDrawHierarchyVer;
        internal int m_CachedDrawGlobalVisualVer;
        internal int m_CachedDrawLocalVisualVer;
        internal float m_CachedDrawParentAlpha;
        internal int m_CachedDrawRectVer;
        internal int m_CachedDrawCanvasTransformVer;
        internal int m_CachedDrawRootTransformVer;
        internal bool m_CachedAllRectTransforms;
        internal int m_CachedMinQueue = int.MaxValue;
        internal int m_CachedMaxQueue = int.MinValue;
        internal bool m_CachedHasCullBounds;
        internal Bounds m_CachedCullBounds;
        internal Vector3 m_CachedDrawnBoundsCenter;

        // Cached overlay and non-SceneView camera draw list when the canvas hierarchy, visuals,
        // meshes, materials, and transforms are unchanged between frames.
        internal bool m_CachedOverlayValid;
        internal bool m_CachedOverlayIsCamera;
        internal int m_CachedOverlayHierarchyVer;
        internal int m_CachedOverlayVisualVer;
        internal int m_CachedOverlayGlobalVisualVer;
        internal int m_CachedOverlayLocalVisualVer;
        internal int m_CachedOverlayRectVer;
        internal int m_CachedOverlayCanvasTransformVer;
        internal int m_CachedOverlayRootTransformVer;
        internal int m_CachedOverlayMatVer;
        internal int m_CachedOverlayTexSync;
        internal int m_CachedOverlayTexDestroyed;
        internal bool m_CachedOverlayLinear;
        internal int m_CachedOverlayAlphaTexCount;
        internal int m_CachedOverlayLayer;
        internal int m_CachedOverlayOrder;
        internal float m_CachedOverlayParentAlpha;
        internal int m_CachedOverlayCount;
        internal Unbound.Runtime.FrameBuilder.DrawItem[] m_CachedOverlayItems;
        internal int m_CachedOverlayMeshCount;
        internal (Mesh Mesh, int ContentVer, int BoundsVer)[] m_CachedOverlayMeshes;

        // Flattened renderer order and per-entry draw index cached while hierarchy and canvas
        // structure are unchanged so partial dirty frames only rebuild mutated CanvasRenderers
        // without duplicating DrawItem structs (64 bytes per entry).
        internal struct CompiledEntry
        {
            internal const byte FlagIsPop = 1 << 0;
            internal const byte FlagHasCachedDraw = 1 << 1;
            internal const byte FlagCachedCulled = 1 << 2;
            internal const byte FlagCachedAlwaysGamma = 1 << 3;

            internal CanvasRenderer Renderer;
            internal Transform Transform;
            internal Canvas EffectiveCanvas;
            internal Mesh CachedMesh;
            internal float GroupAlpha;
            internal int CachedRendererVer;
            internal int CachedTransformVer;
            internal int CachedMeshContentVer;
            internal int CachedMeshBoundsVer;
            internal int CachedQueue;
            internal int CachedDrawIndex;
            internal byte Flags;
        }

        internal struct CompiledCameraBounds
        {
            internal Bounds DrawnBounds;
            internal Bounds CullBounds;
            internal bool HasDrawnBounds;
            internal bool HasCullBounds;
        }

        internal bool m_CompiledValid;
        internal bool m_CompiledAllRectTransforms;
        internal bool m_CompiledHasGroups;
        internal bool m_CompiledIsCamera;
        internal int m_CompiledHierarchyVer;
        internal int m_CompiledLocalGroupVer;
        internal int m_CompiledGlobalVisualVer;
        internal int m_CompiledRootTransformVer;
        internal int m_CompiledMatVer;
        internal int m_CompiledTexSync;
        internal int m_CompiledTexDestroyed;
        internal bool m_CompiledLinear;
        internal int m_CompiledLayer;
        internal int m_CompiledOrder;
        internal float m_CompiledParentAlpha;
        internal int m_CompiledEntryCount;
        internal CompiledEntry[] m_CompiledEntries;
        internal CompiledCameraBounds[] m_CompiledCamBounds;

        // Cached DriveRootRect inputs to skip redundant RectTransform writes on steady frames.
        internal bool m_DriveCacheValid;
        internal int m_DriveScreenW;
        internal int m_DriveScreenH;
        internal float m_DriveScale;
        internal float m_DrivePlaneDist;
        internal RenderMode m_DriveMode;
        internal Camera m_DriveCamera;
        internal Rect m_DriveCamPixelRect;
        internal int m_DriveCamTransformVer;
        internal bool m_DriveCamOrtho;
        internal float m_DriveCamOrthoSize;
        internal float m_DriveCamFov;
        internal int m_DriveRectVer;
        internal int m_DriveTopologyVer;

        internal void ClearOverlayDrawCache()
        {
            m_CachedOverlayValid = false;
            m_CachedOverlayHierarchyVer = 0;
            m_CachedOverlayCount = 0;
            m_CachedOverlayMeshCount = 0;
            m_CachedOverlayItems = null;
            m_CachedOverlayMeshes = null;
            m_CachedDrawHierarchyVer = 0;
            m_CachedDrawRectVer = 0;
            m_CachedHasCullBounds = false;
            m_CompiledValid = false;
            m_CompiledHierarchyVer = 0;
            m_CompiledEntryCount = 0;
            m_CompiledEntries = null;
            m_CompiledCamBounds = null;
            m_DriveCacheValid = false;
            m_DriveTopologyVer = -1;
            m_DriveCamera = null;
            m_CachedParentCanvas = null;
            m_CachedParentTopoVer = -1;
            m_CachedRootCanvas = null;
            m_CachedRootTopoVer = -1;
        }

        internal override void OnAttached()
        {
            m_AddedActive = m_GameObject.ActiveInHierarchyNoThrow;
            if (!m_CountedAttached)
            {
                m_CountedAttached = true;
                CanvasSystem.s_AttachedCanvasCount++;
            }
            if (m_GameObject != null)
            {
                if (m_GameObject.m_Canvas == null || m_GameObject.m_Canvas.m_Destroyed)
                    m_GameObject.m_Canvas = this;
                if (m_GameObject.m_Transform != null && !(m_GameObject.m_Transform is RectTransform))
                    CanvasSystem.s_AnyCanvasWithoutRect = true;
            }
            CanvasSystem.NotifyCanvasAttached(this);
        }

        public Canvas() { }

        internal override void OnEngineEnable()
        {
            if (m_GameObject != null)
            {
                if (m_GameObject.m_Canvas == null || m_GameObject.m_Canvas.m_Destroyed)
                    m_GameObject.m_Canvas = this;
                if (m_GameObject.m_Transform != null && !(m_GameObject.m_Transform is RectTransform))
                    CanvasSystem.s_AnyCanvasWithoutRect = true;
            }
            CanvasSystem.Register(this);
            CanvasSystem.NotifyCanvasTopologyChanged(this, affectsRenderOrder: true, invalidateDescendants: true);
            CanvasSystem.ReleaseDepths(transform);
            SendHierarchyChanged(transform);
            CanvasSystem.MarkLayoutDirty(this);
            if (!m_HasEnabled && m_AddedActive && m_RenderMode == RenderMode.WorldSpace)
                UiMessages.DimensionsChanged((RectTransform)transform);
            m_HasEnabled = true;
        }

        static void SendHierarchyChanged(Transform t)
        {
            if (t == null) return;
            Messaging.SendFast(t.gameObject, "OnCanvasHierarchyChanged");
            var children = t.m_Children;
            for (int i = 0; i < children.Count; i++)
            {
                var child = children[i];
                if (child.gameObject.activeInHierarchy) SendHierarchyChanged(child);
            }
        }

        internal override void OnEngineDisable()
        {
            ClearOverlayDrawCache();
            CanvasSystem.ClearCanvasDepths(this);
            CanvasSystem.Unregister(this);
            CanvasSystem.NotifyCanvasTopologyChanged(this, affectsRenderOrder: true, invalidateDescendants: true);
            if (m_GameObject != null) CanvasSystem.ReleaseDepths(m_GameObject.m_Transform);
            if (m_GameObject != null && !m_GameObject.m_Destroyed) SendHierarchyChanged(m_GameObject.m_Transform);
        }

        internal override void OnEngineDestroy()
        {
            if (m_CountedAttached)
            {
                m_CountedAttached = false;
                if (CanvasSystem.s_AttachedCanvasCount > 0) CanvasSystem.s_AttachedCanvasCount--;
            }
            if (m_GameObject != null && ReferenceEquals(m_GameObject.m_Canvas, this))
            {
                Canvas replacement = null;
                var comps = m_GameObject.m_Components;
                for (int i = 0; i < comps.Count; i++)
                {
                    if (comps[i] is Canvas other && !ReferenceEquals(other, this) && !other.m_Destroyed)
                    {
                        replacement = other;
                        break;
                    }
                }
                m_GameObject.m_Canvas = replacement;
            }
            ClearOverlayDrawCache();
            CanvasSystem.ClearCanvasDepths(this);
            CanvasSystem.Unregister(this);
            CanvasSystem.NotifyCanvasTopologyChanged(this, affectsRenderOrder: true, invalidateDescendants: true);
            // The canvas alone goes (its object stays): what was below it changed canvas.
            if (m_GameObject != null && !m_GameObject.m_Destroyed) CanvasSystem.ReleaseDepths(m_GameObject.m_Transform);
            if (m_GameObject != null && !m_GameObject.m_Destroyed) SendHierarchyChanged(m_GameObject.m_Transform);
        }

        internal override void DetachDestroyedReferences()
        {
            m_Camera = null;
            m_DepthRenderers = null;
            base.DetachDestroyedReferences();
        }

        internal RenderMode RenderModeFast()
        {
            var root = rootCanvas;
            return root.m_RenderMode == RenderMode.ScreenSpaceCamera && root.m_Camera == null
                ? RenderMode.ScreenSpaceOverlay
                : root.m_RenderMode;
        }

        // A nested canvas reports its root's render mode, camera and plane distance, whatever its
        // own (a prefab saved as World Space instantiated under a Screen Space - Camera canvas):
        // its GraphicRaycaster casts with the root's camera (measured, 6000.0).
        public RenderMode renderMode
        {
            get { MainThreadCheck.Check("get_renderMode"); return RenderModeFast(); }
            set
            { MainThreadCheck.Check("set_renderMode");
                if (ParentCanvas() is Canvas parent) { parent.renderMode = value; return; }
                if (m_RenderMode == value) return;
                m_RenderMode = value;
                CanvasSystem.NotifyCanvasTopologyChanged(this, affectsRenderOrder: true, invalidateDescendants: true);
                CanvasSystem.MarkLayoutDirty(this);
            }
        }

        public bool isRootCanvas { get { MainThreadCheck.Check("get_isRootCanvas"); return ParentCanvas() == null; } }

        Canvas m_CachedParentCanvas;
        int m_CachedParentTopoVer = -1;
        bool m_CachedParentMeasured;
        Canvas m_CachedRootCanvas;
        int m_CachedRootTopoVer = -1;
        bool m_CachedRootMeasured;

        bool CanCacheHierarchy =>
            m_IsRegistered && !m_Destroyed
            && m_GameObject != null && !m_GameObject.m_IsPrefabAsset && !SceneRegistry.IsDetached(m_GameObject.m_Scene);

        /// <summary>The canvas this one belongs to (itself for a root canvas).</summary>
        public Canvas rootCanvas
        {
            get
            {
                bool canCache = CanCacheHierarchy;
                int topoVer = CanvasSystem.s_CanvasTopologyVersion;
                bool measured = Compat.CanvasRenderOrderMeasured;
                if (canCache
                    && !ReferenceEquals(m_CachedRootCanvas, null)
                    && !m_CachedRootCanvas.m_Destroyed
                    && m_CachedRootTopoVer == topoVer
                    && m_CachedRootMeasured == measured)
                    return m_CachedRootCanvas;

                var c = this;
                for (var p = ParentCanvas(); p != null; p = p.ParentCanvas()) c = p;
                if (canCache)
                {
                    m_CachedRootCanvas = c;
                    m_CachedRootTopoVer = topoVer;
                    m_CachedRootMeasured = measured;
                }
                return c;
            }
        }

        internal Canvas ParentCanvas()
        {
            // A disabled Canvas disconnects from its ancestor canvases in Unity 6000.0.71f1
            // (tests/projects/canvasrenderorder underDis.meta.*): isRootCanvas becomes true and
            // children inherit from this disabled canvas rather than climbing past it.
            bool measured = Compat.CanvasRenderOrderMeasured;
            if (measured && !m_Enabled) return null;
            bool canCache = CanCacheHierarchy;
            int topoVer = CanvasSystem.s_CanvasTopologyVersion;
            if (canCache
                && m_CachedParentTopoVer == topoVer
                && m_CachedParentMeasured == measured
                && (ReferenceEquals(m_CachedParentCanvas, null) || !m_CachedParentCanvas.m_Destroyed))
                return m_CachedParentCanvas;

            Canvas found = null;
            for (var t = transform.m_Parent; t != null; t = t.m_Parent)
            {
                var go = t.m_GameObject;
                if (!go.activeInHierarchy) continue;
                var canvas = go.m_Canvas;
                if (canvas != null && !canvas.m_Destroyed) { found = canvas; break; }
            }
            if (canCache)
            {
                m_CachedParentCanvas = found;
                m_CachedParentTopoVer = topoVer;
                m_CachedParentMeasured = measured;
            }
            return found;
        }

        public Rect pixelRect
        {
            get
            { MainThreadCheck.Check("get_pixelRect");
                var root = rootCanvas;
                if (root.m_RenderMode == RenderMode.ScreenSpaceCamera && root.m_Camera != null) return root.m_Camera.pixelRect;
                return new Rect(0, 0, Screen.width, Screen.height);
            }
        }

        /// <summary>The size of the display the canvas is shown on: the game view; a world-space
        /// canvas's own rectangle (Unity 6000.0.71f1, tests/projects/defaultcontrols canvas.*:
        /// overlay and camera without a camera answer the game view, world space the canvas's
        /// size, also resized; other releases keep the game view, unmeasured); and for
        /// ScreenSpaceCamera with a camera, that camera's pixelRect size when non-empty.</summary>
        public Vector2 renderingDisplaySize
        {
            get
            {
                if (Compat.DefaultConstructorStateMeasured && renderMode == RenderMode.WorldSpace && transform is RectTransform rect)
                    return rect.rect.size;
                var root = rootCanvas;
                if (root.m_RenderMode == RenderMode.ScreenSpaceCamera && root.m_Camera != null)
                {
                    var pr = root.m_Camera.pixelRect;
                    if (pr.width > 0f && pr.height > 0f)
                        return new Vector2(pr.width, pr.height);
                }
                return new Vector2(Screen.width, Screen.height);
            }
        }

        public float scaleFactor
        {
            get { MainThreadCheck.Check("get_scaleFactor"); return rootCanvas.m_ScaleFactor; }
            set
            { MainThreadCheck.Check("set_scaleFactor");
                if (!isRootCanvas || value <= 0f) return;
                if (Mathf.Approximately(m_ScaleFactor, value)) return;
                m_ScaleFactor = value;
                CanvasSystem.MarkLayoutDirty(this);
                UiMessages.DimensionsChanged((RectTransform)transform);
            }
        }

        // Minimum non-NaN value accepted by Canvas.referencePixelsPerUnit (measured in Unity 6000.0.71f1:
        // nested canvases read and write rootCanvas, values < 1e-4f clamp to 1e-4f, NaN is preserved,
        // and any change synchronously delivers OnRectTransformDimensionsChange on the root canvas).
        const float MinReferencePixelsPerUnit = 1e-4f;

        public float referencePixelsPerUnit
        {
            get
            {
                MainThreadCheck.Check("get_referencePixelsPerUnit");
                return rootCanvas.m_ReferencePixelsPerUnit;
            }
            set
            {
                MainThreadCheck.Check("set_referencePixelsPerUnit");
                var root = rootCanvas;
                if (value < MinReferencePixelsPerUnit) value = MinReferencePixelsPerUnit;
                if (root.m_ReferencePixelsPerUnit == value) return;
                root.m_ReferencePixelsPerUnit = value;
                CanvasSystem.MarkLayoutDirty(root);
                if (root.transform is RectTransform rt) UiMessages.DimensionsChanged(rt);
            }
        }
        public bool overridePixelPerfect { get => m_OverridePixelPerfect; set => m_OverridePixelPerfect = value; }
        public bool vertexColorAlwaysGammaSpace
        {
            get => m_VertexColorAlwaysGammaSpace;
            set
            {
                if (m_VertexColorAlwaysGammaSpace == value) return;
                m_VertexColorAlwaysGammaSpace = value;
                var owner = SortingSource;
                if (owner != null && !owner.m_Destroyed)
                {
                    owner.m_LocalVisualVersion++;
                    owner.m_LocalGroupVersion++;
                }
                else
                {
                    CanvasSystem.MarkVisualDirty();
                }
            }
        }

        public bool pixelPerfect
        {
            get => m_OverridePixelPerfect ? m_PixelPerfect : rootCanvas.m_PixelPerfect;
            set => m_PixelPerfect = value;
        }

        public float planeDistance
        {
            get => ParentCanvas() is Canvas parent ? parent.planeDistance : m_PlaneDistance;
            set
            {
                if (m_PlaneDistance == value) return;
                m_PlaneDistance = value;
                CanvasSystem.MarkRenderOrderDirty();
            }
        }
        public int renderOrder => CanvasSystem.RenderOrderOf(this);

        public bool overrideSorting
        {
            get => m_OverrideSorting;
            set
            {
                if (m_OverrideSorting == value) return;
                m_OverrideSorting = value;
                CanvasSystem.NotifyCanvasTopologyChanged(this, affectsRenderOrder: true, invalidateDescendants: true);
                CanvasSystem.ReleaseDepths(transform);
                Messaging.SendCanvasHierarchyChanged(transform);
            }
        }

        // A nested canvas that does not override sorting answers the sorting of the canvas it
        // draws with (measured, 6000.0): its GraphicRaycaster's hits sort with that.
        Canvas SortingSource => !m_OverrideSorting && ParentCanvas() is Canvas parent ? parent.SortingSource : this;

        public int sortingOrder
        {
            get { MainThreadCheck.Check("get_sortingOrder"); return SortingSource.m_SortingOrder; }
            set
            {
                MainThreadCheck.Check("set_sortingOrder");
                short clamped = (short)Mathf.Clamp(value, short.MinValue, short.MaxValue);
                if (m_SortingOrder == clamped) return;
                m_SortingOrder = clamped;
                CanvasSystem.MarkRenderOrderDirty();
            }
        }

        public int targetDisplay { get => m_TargetDisplay; set => m_TargetDisplay = value; }

        public int sortingLayerID
        {
            get => SortingSource.m_SortingLayerID;
            set
            {
                if (Compat.CanvasRenderOrderMeasured)
                {
                    if (renderMode == RenderMode.ScreenSpaceOverlay) return;
                    if (!isRootCanvas && !m_OverrideSorting) return;
                    int next = SortingLayer.IsValid(value) ? value : 0;
                    if (m_SortingLayerID == next) return;
                    m_SortingLayerID = next;
                    CanvasSystem.MarkRenderOrderDirty();
                    return;
                }
                if (m_SortingLayerID == value) return;
                m_SortingLayerID = value;
                CanvasSystem.MarkRenderOrderDirty();
            }
        }

        public string sortingLayerName
        {
            get => SortingLayer.IDToName(sortingLayerID);
            set => sortingLayerID = SortingLayer.NameToID(value);
        }

        public int cachedSortingLayerValue => SortingLayer.GetLayerValueFromID(sortingLayerID);

        public AdditionalCanvasShaderChannels additionalShaderChannels
        {
            get => m_AdditionalShaderChannels;
            set => m_AdditionalShaderChannels = value;
        }

        public Camera worldCamera
        {
            get => ParentCanvas() is Canvas parent ? parent.worldCamera : m_Camera;
            set
            {
                if (ParentCanvas() is Canvas parent) { parent.worldCamera = value; return; }
                if (m_Camera == value) return;
                m_Camera = value;
                CanvasSystem.MarkRenderOrderDirty();
                if (m_RenderMode == RenderMode.ScreenSpaceCamera)
                {
                    CanvasSystem.MarkLayoutDirty(this);
                    UiMessages.DimensionsChanged((RectTransform)transform);
                }
            }
        }

        public float normalizedSortingGridSize
        {
            get
            {
                var root = rootCanvas;
                float size = root.m_SortingBucketNormalizedSize;
                return size == 0f ? DefaultSortingGridSize : size;
            }
            set { if (isRootCanvas) m_SortingBucketNormalizedSize = Mathf.Clamp01(value); }
        }

        public StandaloneRenderResize updateRectTransformForStandalone { get; set; } = StandaloneRenderResize.Enabled;

        [Obsolete("Setting normalizedSize via a int is not supported. Please use normalizedSortingGridSize", false)]
        public int sortingGridNormalizedSize { get; set; }

        public static void ForceUpdateCanvases() => CanvasSystem.SendWillRenderCanvases();

        public static Material GetDefaultCanvasMaterial() => CanvasSystem.DefaultMaterial;

        public static Material GetETC1SupportedCanvasMaterial() => CanvasSystem.Etc1Material;

        [Obsolete("Shared default material now used for text and general UI elements, call Canvas.GetDefaultCanvasMaterial()", false)]
        public static Material GetDefaultCanvasTextMaterial() => CanvasSystem.DefaultMaterial;

        internal static void InvokePreWillRender() => preWillRenderCanvases?.Invoke();

        internal static void InvokeWillRender() => willRenderCanvases?.Invoke();

        internal override void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            m_RenderMode = (RenderMode)body.Int("m_RenderMode");
            var camera = body.Ref("m_Camera");
            m_Camera = camera.IsNull ? null : resolver.Resolve(camera, typeof(Camera)) as Camera;
            m_PlaneDistance = body.Float("m_PlaneDistance", 100f);
            m_PixelPerfect = body.Bool("m_PixelPerfect");
            m_ReceivesEvents = body.Bool("m_ReceivesEvents", true);
            m_OverrideSorting = body.Bool("m_OverrideSorting");
            m_OverridePixelPerfect = body.Bool("m_OverridePixelPerfect");
            m_SortingBucketNormalizedSize = body.Float("m_SortingBucketNormalizedSize");
            m_VertexColorAlwaysGammaSpace = body.Bool("m_VertexColorAlwaysGammaSpace");
            m_AdditionalShaderChannels = (AdditionalCanvasShaderChannels)body.Int("m_AdditionalShaderChannelsFlag");
            updateRectTransformForStandalone = (StandaloneRenderResize)body.Int("m_UpdateRectTransformForStandalone");
            m_SortingLayerID = body.Int("m_SortingLayerID");
            m_SortingOrder = (short)body.Int("m_SortingOrder");
            m_TargetDisplay = body.Int("m_TargetDisplay");
        }

        internal override void WriteSerialized(UnityYamlWriter.Writer w)
        {
            w.Bool("m_Enabled", m_Enabled);
            w.Int("m_RenderMode", (int)m_RenderMode);
            w.Ref("m_Camera", m_Camera);
            w.Float("m_PlaneDistance", m_PlaneDistance);
            w.Bool("m_PixelPerfect", m_PixelPerfect);
            w.Bool("m_ReceivesEvents", m_ReceivesEvents);
            w.Bool("m_OverrideSorting", m_OverrideSorting);
            w.Bool("m_OverridePixelPerfect", m_OverridePixelPerfect);
            w.Float("m_SortingBucketNormalizedSize", m_SortingBucketNormalizedSize);
            w.Bool("m_VertexColorAlwaysGammaSpace", m_VertexColorAlwaysGammaSpace);
            w.Int("m_AdditionalShaderChannelsFlag", (int)m_AdditionalShaderChannels);
            w.Int("m_UpdateRectTransformForStandalone", (int)updateRectTransformForStandalone);
            w.Int("m_SortingLayerID", m_SortingLayerID);
            w.Int("m_SortingOrder", m_SortingOrder);
            w.Int("m_TargetDisplay", m_TargetDisplay);
        }

        internal override void CopyFrom(Component source, Func<Object, Object> remap)
        {
            var s = (Canvas)source;
            m_RenderMode = s.m_RenderMode;
            m_Camera = remap(s.m_Camera) as Camera;
            m_PlaneDistance = s.m_PlaneDistance;
            m_PixelPerfect = s.m_PixelPerfect;
            m_ReceivesEvents = s.m_ReceivesEvents;
            m_OverrideSorting = s.m_OverrideSorting;
            m_OverridePixelPerfect = s.m_OverridePixelPerfect;
            m_SortingBucketNormalizedSize = s.m_SortingBucketNormalizedSize;
            m_VertexColorAlwaysGammaSpace = s.m_VertexColorAlwaysGammaSpace;
            m_AdditionalShaderChannels = s.m_AdditionalShaderChannels;
            updateRectTransformForStandalone = s.updateRectTransformForStandalone;
            m_SortingLayerID = s.m_SortingLayerID;
            m_SortingOrder = s.m_SortingOrder;
            m_TargetDisplay = s.m_TargetDisplay;
            m_ScaleFactor = s.m_ScaleFactor;
            m_ReferencePixelsPerUnit = s.m_ReferencePixelsPerUnit;
        }
    }

    /// <summary>Alpha, interactability and raycast blocking for a UI subtree.</summary>
    [ClassId(225)]
    public sealed partial class CanvasGroup : Behaviour, ICanvasRaycastFilter
    {
        internal float m_Alpha = 1f;
        internal bool m_Interactable = true;
        internal bool m_BlocksRaycasts = true;
        internal bool m_IgnoreParentGroups;

        public CanvasGroup() { }

        public float alpha
        {
            get => m_Alpha;
            set
            {
                if (m_Alpha == value) return;
                m_Alpha = value;
                GroupChanged();
            }
        }

        public bool interactable
        {
            get => m_Interactable;
            set
            {
                if (m_Interactable == value) return;
                m_Interactable = value;
                NotifyGroupHierarchyChanged();
            }
        }

        public bool blocksRaycasts
        {
            get => m_BlocksRaycasts;
            set
            {
                if (m_BlocksRaycasts == value) return;
                m_BlocksRaycasts = value;
                NotifyGroupHierarchyChanged();
            }
        }

        public bool ignoreParentGroups
        {
            get => m_IgnoreParentGroups;
            set
            {
                if (m_IgnoreParentGroups == value) return;
                m_IgnoreParentGroups = value;
                GroupChanged();
            }
        }

        public bool IsRaycastLocationValid(Vector2 sp, Camera eventCamera) => blocksRaycasts;

        void NotifyGroupHierarchyChanged()
        {
            if (m_GameObject == null || !m_GameObject.activeInHierarchy) return;
            Messaging.SendToHierarchy(transform, "OnCanvasGroupChanged");
        }

        /// <summary>Unity sends OnCanvasGroupChanged to the subtree; visual alpha/ignore changes
        /// also dirty the owning sorting canvas (ancestor groups above overriding canvases are
        /// observed via InheritedAlphaAbove).</summary>
        void GroupChanged()
        {
            MarkVisualOwnerDirty();
            NotifyGroupHierarchyChanged();
        }

        void MarkVisualOwnerDirty()
        {
            var t = m_GameObject != null ? m_GameObject.m_Transform : null;
            var owner = t != null ? CanvasSystem.FindSortingCanvasFor(t) : null;
            if (!ReferenceEquals(owner, null) && !owner.m_Destroyed)
            {
                owner.m_LocalVisualVersion++;
                owner.m_LocalGroupVersion++;
            }
        }

        internal override void OnEngineEnable() => GroupChanged();

        internal override void OnEngineDisable() => GroupChanged();

        internal override void OnEngineDestroy()
        {
            if (m_GameObject != null) CanvasSystem.NotifyHierarchyDirty(m_GameObject);
            MarkVisualOwnerDirty();
        }

        internal override void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            m_Alpha = body.Float("m_Alpha", 1f);
            m_Interactable = body.Bool("m_Interactable", true);
            m_BlocksRaycasts = body.Bool("m_BlocksRaycasts", true);
            m_IgnoreParentGroups = body.Bool("m_IgnoreParentGroups");
        }

        internal override void WriteSerialized(UnityYamlWriter.Writer w)
        {
            w.Bool("m_Enabled", m_Enabled);
            w.Float("m_Alpha", m_Alpha);
            w.Bool("m_Interactable", m_Interactable);
            w.Bool("m_BlocksRaycasts", m_BlocksRaycasts);
            w.Bool("m_IgnoreParentGroups", m_IgnoreParentGroups);
        }

        internal override void CopyFrom(Component source, Func<Object, Object> remap)
        {
            var s = (CanvasGroup)source;
            m_Alpha = s.m_Alpha;
            m_Interactable = s.m_Interactable;
            m_BlocksRaycasts = s.m_BlocksRaycasts;
            m_IgnoreParentGroups = s.m_IgnoreParentGroups;
        }
    }

    public partial interface ICanvasRaycastFilter
    {
        bool IsRaycastLocationValid(Vector2 sp, Camera eventCamera);
    }

    /// <summary>The geometry of one UI element: what uGUI's Graphic fills and the canvas draws.</summary>
    [ClassId(222)]
    public sealed partial class CanvasRenderer : Component
    {
        public delegate void OnRequestRebuild();

        public static event OnRequestRebuild onRequestRebuild;

        /// <summary>The geometry drawn: a copy owned by this renderer.</summary>
        internal Mesh m_Mesh;
        Mesh m_Own;
        internal Material[] m_Materials = new Material[1];
        internal Material[] m_PopMaterials = Array.Empty<Material>();
        internal int m_MaterialCount;
        internal int m_PopMaterialCount;
        internal Texture m_Texture;
        internal Texture m_AlphaTexture;
        internal static int s_AlphaTextureCount;
        internal Color m_Color = Color.white;
        internal bool m_Cull;
        internal bool m_HasRectClipping;
        internal Rect m_ClipRect;
        internal Vector2 m_ClippingSoftness;
        internal bool m_CullTransparentMesh = true;
        internal int m_AbsoluteDepth = -1;
        internal int m_RelativeDepth = -1;
        /// <summary>The canvas and the sorting canvas that numbered the depths, and in which
        /// update (CanvasSystem.UpdateDepths).</summary>
        internal Canvas m_DepthCanvas, m_DepthRoot;
        internal int m_DepthPass;

        internal int m_VisualVersion = 1;
        internal Canvas m_OwningCanvas;
        internal int m_OwningTopoVer = -1;
        int m_LastSourceInstanceId;
        int m_LastSourceContentVer;
        int m_LastSourceBoundsVer;
        int m_LastOwnContentVer;
        int m_LastOwnBoundsVer;

        internal void MarkRendererVisualDirty()
        {
            m_VisualVersion++;
            int topoVer = CanvasSystem.s_CanvasTopologyVersion;
            var owner = m_OwningCanvas;
            if (!ReferenceEquals(owner, null) && !owner.m_Destroyed && m_OwningTopoVer == topoVer)
            {
                owner.m_LocalVisualVersion++;
                return;
            }
            var go = m_GameObject;
            owner = go != null && go.m_Transform != null ? CanvasSystem.FindSortingCanvasFor(go.m_Transform) : null;
            m_OwningCanvas = owner;
            m_OwningTopoVer = topoVer;
            if (!ReferenceEquals(owner, null) && !owner.m_Destroyed)
                owner.m_LocalVisualVersion++;
        }

        public CanvasRenderer() { }

        public bool hasPopInstruction { get; set; }

        public int materialCount
        {
            get => m_MaterialCount;
            set
            {
                int next = Math.Max(0, value);
                if (m_MaterialCount != next)
                {
                    m_MaterialCount = next;
                    MarkRendererVisualDirty();
                }
                if (m_Materials.Length < m_MaterialCount) Array.Resize(ref m_Materials, m_MaterialCount);
            }
        }

        public int popMaterialCount
        {
            get => m_PopMaterialCount;
            set
            {
                int next = Math.Max(0, value);
                if (m_PopMaterialCount != next)
                {
                    bool hadPop = m_PopMaterialCount != 0;
                    bool hasPop = next != 0;
                    m_PopMaterialCount = next;
                    MarkRendererVisualDirty();
                    if (hadPop != hasPop && m_GameObject != null) CanvasSystem.NotifyHierarchyDirty(m_GameObject);
                }
                if (m_PopMaterials.Length < m_PopMaterialCount) Array.Resize(ref m_PopMaterials, m_PopMaterialCount);
            }
        }

        public int absoluteDepth => m_AbsoluteDepth;
        [Unbound.EditorFaithful("no-op is equivalent: answering true only makes RectMask2D re-cull, which gives the same result")]
        public bool hasMoved => true;
        public bool cullTransparentMesh
        {
            get => m_CullTransparentMesh;
            set
            {
                if (m_CullTransparentMesh == value) return;
                m_CullTransparentMesh = value;
                MarkRendererVisualDirty();
            }
        }
        public bool hasRectClipping => m_HasRectClipping;
        public int relativeDepth => m_RelativeDepth;
        public bool cull
        {
            get => m_Cull;
            set
            {
                if (m_Cull == value) return;
                m_Cull = value;
                MarkRendererVisualDirty();
            }
        }
        public Vector2 clippingSoftness
        {
            get => m_ClippingSoftness;
            set
            {
                if (FloatBits.Same(m_ClippingSoftness, value)) return;
                m_ClippingSoftness = value;
                m_CanvasClipDirty = true;
                MarkRendererVisualDirty();
            }
        }

        [Obsolete("isMask is no longer supported.See EnableClipping for vertex clipping configuration", false)]
        public bool isMask { get; set; }

        public void SetColor(Color color)
        {
            if (m_Color == color) return;
            m_Color = color;
            MarkRendererVisualDirty();
        }
        public Color GetColor() => m_Color;
        public void EnableRectClipping(Rect rect)
        {
            if (m_HasRectClipping && FloatBits.Same(m_ClipRect.x, rect.x) && FloatBits.Same(m_ClipRect.y, rect.y)
                && FloatBits.Same(m_ClipRect.width, rect.width) && FloatBits.Same(m_ClipRect.height, rect.height))
                return;
            m_HasRectClipping = true;
            m_ClipRect = rect;
            m_CanvasClipDirty = true;
            MarkRendererVisualDirty();
        }

        public void DisableRectClipping()
        {
            if (!m_HasRectClipping) return;
            m_HasRectClipping = false;
            m_CanvasClipDirty = true;
            MarkRendererVisualDirty();
        }

        public void SetMaterial(Material material, int index)
        {
            if (index < 0) return;
            if (index < m_MaterialCount && ReferenceEquals(m_Materials[index], material)) return;
            if (index >= m_Materials.Length) Array.Resize(ref m_Materials, index + 1);
            m_Materials[index] = material;
            if (m_MaterialCount <= index) m_MaterialCount = index + 1;
            MarkRendererVisualDirty();
        }

        public void SetMaterial(Material material, Texture texture)
        {
            materialCount = Math.Max(1, materialCount);
            SetMaterial(material, 0);
            SetTexture(texture);
        }

        public Material GetMaterial() => GetMaterial(0);

        /// <summary>The material in a slot; a destroyed one reads as null (6000.0.71f1,
        /// tests/projects/uitransparentcull `modifier.single.held`), although the renderer still
        /// draws nothing for it (CanvasSystem).</summary>
        public Material GetMaterial(int index) => index >= 0 && index < m_MaterialCount && m_Materials[index] != null ? m_Materials[index] : null;

        public void SetPopMaterial(Material material, int index)
        {
            if (index < 0 || index >= m_PopMaterialCount)
            {
                Debug.LogError("Failed setting material. Index is out of bounds.");
                return;
            }
            if (ReferenceEquals(m_PopMaterials[index], material)) return;
            m_PopMaterials[index] = material;
            MarkRendererVisualDirty();
        }

        /// <summary>A pop material; a destroyed one reads as null, by analogy with a destroyed
        /// material (unmeasured for pop materials).</summary>
        public Material GetPopMaterial(int index) => index >= 0 && index < m_PopMaterials.Length && m_PopMaterials[index] != null ? m_PopMaterials[index] : null;

        public void SetTexture(Texture texture)
        {
            if (ReferenceEquals(m_Texture, texture)) return;
            m_Texture = texture;
            MarkRendererVisualDirty();
        }

        /// <summary>The texture each draw of this renderer passes to the shader as <c>_AlphaTex</c>
        /// (6000.0 Scripting API); null passes none; the last call wins (tests/projects/uialphaborders
        /// canvas etc1.replaced). A renderer batched after another draws with that one's
        /// (CanvasSystem.AlphaRun).</summary>
        public void SetAlphaTexture(Texture texture)
        {
            bool had = !ReferenceEquals(m_AlphaTexture, null);
            bool has = !ReferenceEquals(texture, null);
            bool hadAny = s_AlphaTextureCount > 0;
            if (had != has) s_AlphaTextureCount += has ? 1 : -1;
            if (!ReferenceEquals(m_AlphaTexture, texture))
            {
                m_AlphaTexture = texture;
                MarkRendererVisualDirty();
                if (hadAny || s_AlphaTextureCount > 0) CanvasSystem.MarkVisualDirty();
            }
        }

        /// <summary>The geometry is copied, as in Unity: uGUI fills one shared worker mesh for
        /// every graphic.</summary>
        public void SetMesh(Mesh mesh)
        {
            // A mesh scripts cannot read is refused (matches the Unity 6000.0.71f1 Editor,
            // tests/projects/meshreadable `canvasRenderer.setMesh`; what the renderer keeps then is
            // unmeasured: its mesh stays as it was).
            if (mesh != null && !mesh.ScriptsCanRead)
            {
                Debug.LogError($"Mesh '{mesh.name}' is not readable and can not be used. The CanvasRenderer requires read access to the mesh.");
                return;
            }
            if (mesh == null)
            {
                if (ReferenceEquals(m_Mesh, null)) return;
                m_MeshVersion++;
                m_Mesh = null;
                m_LastSourceInstanceId = 0;
                MarkRendererVisualDirty();
                return;
            }
            if (ReferenceEquals(mesh, m_Own))
            {
                m_MeshVersion++;
                m_Mesh = m_Own;
                m_LastSourceInstanceId = 0;
                MarkRendererVisualDirty();
                return;
            }
            if (ReferenceEquals(m_Mesh, m_Own) && m_Own != null
                && m_LastSourceInstanceId != 0
                && mesh.m_InstanceID == m_LastSourceInstanceId
                && mesh.m_ContentVersion == m_LastSourceContentVer
                && mesh.m_BoundsVersion == m_LastSourceBoundsVer
                && m_Own.m_ContentVersion == m_LastOwnContentVer
                && m_Own.m_BoundsVersion == m_LastOwnBoundsVer
                && !mesh.m_DeferredModel
                && !mesh.m_CpuDataReleased)
            {
                return;
            }
            if (m_Own == null)
            {
                using (ObjectRegistry.AsAssets())
                    m_Own = new Mesh { name = "CanvasRenderer", hideFlags = HideFlags.HideAndDontSave, m_SpriteBatchable = true };
            }
            else if (m_Own.HasIdenticalCanvasGeometry(mesh))
            {
                bool wasNull = ReferenceEquals(m_Mesh, null);
                m_Mesh = m_Own;
                m_LastSourceInstanceId = mesh.m_InstanceID;
                m_LastSourceContentVer = mesh.m_ContentVersion;
                m_LastSourceBoundsVer = mesh.m_BoundsVersion;
                m_LastOwnContentVer = m_Own.m_ContentVersion;
                m_LastOwnBoundsVer = m_Own.m_BoundsVersion;
                if (wasNull)
                {
                    m_MeshVersion++;
                    MarkRendererVisualDirty();
                }
                return;
            }
            // The renderer's own retained copy, refilled in place.
            m_Own.CopyGeometryFrom(mesh, reuseArrays: true);
            m_Mesh = m_Own;
            m_MeshVersion++;
            m_LastSourceInstanceId = mesh.m_InstanceID;
            m_LastSourceContentVer = mesh.m_ContentVersion;
            m_LastSourceBoundsVer = mesh.m_BoundsVersion;
            m_LastOwnContentVer = m_Own.m_ContentVersion;
            m_LastOwnBoundsVer = m_Own.m_BoundsVersion;
            MarkRendererVisualDirty();
        }

        public Mesh GetMesh() => m_Mesh;

        internal override void OnEngineDestroy()
        {
            bool hadAlpha = !ReferenceEquals(m_AlphaTexture, null);
            if (hadAlpha)
            {
                s_AlphaTextureCount--;
                m_AlphaTexture = null;
            }
            if (m_Own != null) DestroyImmediate(m_Own, true);
            if (m_PreparedMesh != null) DestroyImmediate(m_PreparedMesh, true);
            m_PreparedMesh = null;
            m_PreparedSourceMesh = null;
            m_PreparedRootTransform = null;
            m_PreparedHasTransformKey = false;
            m_PreparedHasLocalToWorld = false;
            m_Own = null;
            m_Mesh = null;
            m_LastSourceInstanceId = 0;
            m_CanvasProperties = null;
            m_ExtraCanvasProperties = null;
            m_Slot0HasAlphaTex = false;
            m_Slot0HasSampleAdd = false;
            m_CachedCanvasMatSource = null;
            m_CachedCanvasMatResult = null;
            MarkRendererVisualDirty();
            if (m_GameObject != null) CanvasSystem.NotifyHierarchyDirty(m_GameObject);
            m_OwningCanvas = null;
            m_OwningTopoVer = -1;
            if (hadAlpha || s_AlphaTextureCount > 0) CanvasSystem.MarkVisualDirty();
        }

        internal override void DetachDestroyedReferences()
        {
            m_Materials = Array.Empty<Material>();
            m_PopMaterials = Array.Empty<Material>();
            m_MaterialCount = 0;
            m_PopMaterialCount = 0;
            m_Texture = null;
            m_AlphaTexture = null;
            m_DepthCanvas = null;
            m_DepthRoot = null;
            base.DetachDestroyedReferences();
        }

        public void Clear()
        {
            if (ReferenceEquals(m_Mesh, null) && ReferenceEquals(m_Texture, null) && ReferenceEquals(m_AlphaTexture, null) && m_MaterialCount == 0)
                return;
            m_MeshVersion++;
            m_Mesh = null;
            m_LastSourceInstanceId = 0;
            m_Texture = null;
            // The API says only "Remove all cached vertices"; the alpha texture goes with the
            // texture, until it is set again (matches the Unity 6000.0.71f1 Editor,
            // tests/projects/uialphaborders canvas etc1.cleared).
            bool hadAlpha = !ReferenceEquals(m_AlphaTexture, null);
            if (hadAlpha)
            {
                s_AlphaTextureCount--;
                m_AlphaTexture = null;
            }
            m_MaterialCount = 0;
            ClearCachedAlphaTextures();
            MarkRendererVisualDirty();
            m_OwningCanvas = null;
            m_OwningTopoVer = -1;
            if (hadAlpha || s_AlphaTextureCount > 0) CanvasSystem.MarkVisualDirty();
        }

        public float GetAlpha() => m_Color.a;

        public void SetAlpha(float alpha)
        {
            if (m_Color.a == alpha) return;
            m_Color.a = alpha;
            MarkRendererVisualDirty();
        }

        /// <summary>The product of the alphas of the CanvasGroups above, as Unity applies it.</summary>
        public float GetInheritedAlpha()
        {
            float alpha = 1f;
            for (var t = transform; t != null; t = t.m_Parent)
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

        static void SplitUIVertexStreamsCore(List<UIVertex> verts, List<Vector3> positions, List<Color32> colors, List<Vector4> uv0S, List<Vector4> uv1S, List<Vector4> uv2S, List<Vector4> uv3S, List<Vector3> normals, List<Vector4> tangents, List<int> indices)
        {
            int count = verts.Count;
            CollectionsMarshal.SetCount(positions, count);
            CollectionsMarshal.SetCount(colors, count);
            CollectionsMarshal.SetCount(uv0S, count);
            CollectionsMarshal.SetCount(uv1S, count);
            if (uv2S != null) CollectionsMarshal.SetCount(uv2S, count);
            if (uv3S != null) CollectionsMarshal.SetCount(uv3S, count);
            CollectionsMarshal.SetCount(normals, count);
            CollectionsMarshal.SetCount(tangents, count);

            var vSpan = CollectionsMarshal.AsSpan(verts);
            var pSpan = CollectionsMarshal.AsSpan(positions);
            var cSpan = CollectionsMarshal.AsSpan(colors);
            var u0Span = CollectionsMarshal.AsSpan(uv0S);
            var u1Span = CollectionsMarshal.AsSpan(uv1S);
            var nSpan = CollectionsMarshal.AsSpan(normals);
            var tSpan = CollectionsMarshal.AsSpan(tangents);

            if (uv2S != null && uv3S != null)
            {
                var u2Span = CollectionsMarshal.AsSpan(uv2S);
                var u3Span = CollectionsMarshal.AsSpan(uv3S);
                for (int i = 0; i < count; i++)
                {
                    ref readonly var v = ref vSpan[i];
                    pSpan[i] = v.position;
                    cSpan[i] = v.color;
                    u0Span[i] = v.uv0;
                    u1Span[i] = v.uv1;
                    u2Span[i] = v.uv2;
                    u3Span[i] = v.uv3;
                    nSpan[i] = v.normal;
                    tSpan[i] = v.tangent;
                }
            }
            else
            {
                var u2Span = uv2S != null ? CollectionsMarshal.AsSpan(uv2S) : default;
                var u3Span = uv3S != null ? CollectionsMarshal.AsSpan(uv3S) : default;
                for (int i = 0; i < count; i++)
                {
                    ref readonly var v = ref vSpan[i];
                    pSpan[i] = v.position;
                    cSpan[i] = v.color;
                    u0Span[i] = v.uv0;
                    u1Span[i] = v.uv1;
                    if (!u2Span.IsEmpty) u2Span[i] = v.uv2;
                    if (!u3Span.IsEmpty) u3Span[i] = v.uv3;
                    nSpan[i] = v.normal;
                    tSpan[i] = v.tangent;
                }
            }
            // The stream is a triangle list: each vertex once, in order (measured, 6000.0). Text
            // with an Outline or Shadow comes back through here (VertexHelper.AddUIVertexTriangleStream).
            if (indices != null)
            {
                CollectionsMarshal.SetCount(indices, count);
                var iSpan = CollectionsMarshal.AsSpan(indices);
                for (int i = 0; i < count; i++) iSpan[i] = i;
            }
        }

        public static void SplitUIVertexStreams(List<UIVertex> verts, List<Vector3> positions, List<Color32> colors, List<Vector4> uv0S, List<Vector4> uv1S, List<Vector4> uv2S, List<Vector4> uv3S, List<Vector3> normals, List<Vector4> tangents, List<int> indices) =>
            SplitUIVertexStreamsCore(verts, positions, colors, uv0S, uv1S, uv2S, uv3S, normals, tangents, indices);

        public static void SplitUIVertexStreams(List<UIVertex> verts, List<Vector3> positions, List<Color32> colors, List<Vector4> uv0S, List<Vector4> uv1S, List<Vector3> normals, List<Vector4> tangents, List<int> indices) =>
            SplitUIVertexStreamsCore(verts, positions, colors, uv0S, uv1S, null, null, normals, tangents, indices);

        static void CreateUIVertexStreamCore(List<UIVertex> verts, List<Vector3> positions, List<Color32> colors, List<Vector4> uv0S, List<Vector4> uv1S, List<Vector4> uv2S, List<Vector4> uv3S, List<Vector3> normals, List<Vector4> tangents, List<int> indices)
        {
            int count = indices.Count;
            CollectionsMarshal.SetCount(verts, count);
            if (count == 0) return;

            var vSpan = CollectionsMarshal.AsSpan(verts);
            var idxSpan = CollectionsMarshal.AsSpan(indices);
            var pSpan = CollectionsMarshal.AsSpan(positions);
            var cSpan = CollectionsMarshal.AsSpan(colors);
            var u0Span = CollectionsMarshal.AsSpan(uv0S);
            var u1Span = CollectionsMarshal.AsSpan(uv1S);
            var u2Span = uv2S != null ? CollectionsMarshal.AsSpan(uv2S) : ReadOnlySpan<Vector4>.Empty;
            var u3Span = uv3S != null ? CollectionsMarshal.AsSpan(uv3S) : ReadOnlySpan<Vector4>.Empty;
            var nSpan = CollectionsMarshal.AsSpan(normals);
            var tSpan = CollectionsMarshal.AsSpan(tangents);

            int pLen = pSpan.Length;
            bool allFull = u1Span.Length >= pLen && u2Span.Length >= pLen && u3Span.Length >= pLen
                && nSpan.Length >= pLen && tSpan.Length >= pLen;
            if (allFull)
            {
                for (int idx = 0; idx < count; idx++)
                {
                    int i = idxSpan[idx];
                    ref var dst = ref vSpan[idx];
                    dst.position = pSpan[i];
                    dst.color = cSpan[i];
                    dst.uv0 = u0Span[i];
                    dst.uv1 = u1Span[i];
                    dst.uv2 = u2Span[i];
                    dst.uv3 = u3Span[i];
                    dst.normal = nSpan[i];
                    dst.tangent = tSpan[i];
                }
            }
            else
            {
                var defNormal = Vector3.back;
                var defTangent = new Vector4(1, 0, 0, -1);
                for (int idx = 0; idx < count; idx++)
                {
                    int i = idxSpan[idx];
                    ref var dst = ref vSpan[idx];
                    dst.position = pSpan[i];
                    dst.color = cSpan[i];
                    dst.uv0 = u0Span[i];
                    dst.uv1 = (uint)i < (uint)u1Span.Length ? u1Span[i] : default;
                    dst.uv2 = (uint)i < (uint)u2Span.Length ? u2Span[i] : default;
                    dst.uv3 = (uint)i < (uint)u3Span.Length ? u3Span[i] : default;
                    dst.normal = (uint)i < (uint)nSpan.Length ? nSpan[i] : defNormal;
                    dst.tangent = (uint)i < (uint)tSpan.Length ? tSpan[i] : defTangent;
                }
            }
        }

        public static void CreateUIVertexStream(List<UIVertex> verts, List<Vector3> positions, List<Color32> colors, List<Vector4> uv0S, List<Vector4> uv1S, List<Vector4> uv2S, List<Vector4> uv3S, List<Vector3> normals, List<Vector4> tangents, List<int> indices) =>
            CreateUIVertexStreamCore(verts, positions, colors, uv0S, uv1S, uv2S, uv3S, normals, tangents, indices);

        public static void CreateUIVertexStream(List<UIVertex> verts, List<Vector3> positions, List<Color32> colors, List<Vector4> uv0S, List<Vector4> uv1S, List<Vector3> normals, List<Vector4> tangents, List<int> indices) =>
            CreateUIVertexStreamCore(verts, positions, colors, uv0S, uv1S, null, null, normals, tangents, indices);

        public static void AddUIVertexStream(List<UIVertex> verts, List<Vector3> positions, List<Color32> colors, List<Vector4> uv0S, List<Vector4> uv1S, List<Vector3> normals, List<Vector4> tangents) =>
            SplitUIVertexStreamsCore(verts, positions, colors, uv0S, uv1S, null, null, normals, tangents, null);

        public static void AddUIVertexStream(List<UIVertex> verts, List<Vector3> positions, List<Color32> colors, List<Vector4> uv0S, List<Vector4> uv1S, List<Vector4> uv2S, List<Vector4> uv3S, List<Vector3> normals, List<Vector4> tangents) =>
            SplitUIVertexStreamsCore(verts, positions, colors, uv0S, uv1S, uv2S, uv3S, normals, tangents, null);

        sealed class UiVertexScratch
        {
            public readonly List<Vector3> Positions = new List<Vector3>(16);
            public readonly List<Color32> Colors = new List<Color32>(16);
            public readonly List<Vector4> Uv0 = new List<Vector4>(16);
            public readonly List<Vector4> Uv1 = new List<Vector4>(16);
            public readonly List<Vector4> Uv2 = new List<Vector4>(16);
            public readonly List<Vector4> Uv3 = new List<Vector4>(16);
            public readonly List<Vector3> Normals = new List<Vector3>(16);
            public readonly List<Vector4> Tangents = new List<Vector4>(16);
            public readonly List<int> Indices = new List<int>(24);

            public void Clear()
            {
                Positions.Clear();
                Colors.Clear();
                Uv0.Clear();
                Uv1.Clear();
                Uv2.Clear();
                Uv3.Clear();
                Normals.Clear();
                Tangents.Clear();
                Indices.Clear();
            }
        }

        [ThreadStatic] static Stack<UiVertexScratch> s_UiVertexScratchPool;

        static UiVertexScratch RentUiVertexScratch()
        {
            var pool = s_UiVertexScratchPool;
            return pool != null && pool.Count > 0 ? pool.Pop() : new UiVertexScratch();
        }

        static void ReturnUiVertexScratch(UiVertexScratch scratch)
        {
            scratch.Clear();
            var pool = s_UiVertexScratchPool ??= new Stack<UiVertexScratch>(4);
            if (pool.Count < 4) pool.Push(scratch);
        }

        internal static void ClearDomainState()
        {
            s_UiVertexScratchPool = null;
            ClearClippingDomainState();
        }

        [Obsolete("UI System now uses meshes.Generate a mesh and use 'SetMesh' instead", false)]
        public void SetVertices(List<UIVertex> vertices)
        {
            if (vertices == null) throw new NullReferenceException();
            int quadVerts = vertices.Count & ~3;
            SetVerticesCore(CollectionsMarshal.AsSpan(vertices).Slice(0, quadVerts));
        }

        /// <summary>As Unity does: every four vertices are a quad (two triangles), set as the mesh.</summary>
        [Obsolete("UI System now uses meshes.Generate a mesh and use 'SetMesh' instead", false)]
        public void SetVertices(UIVertex[] vertices, int size)
        {
            int quadVerts = size >= 4 ? (size & ~3) : 0;
            if (quadVerts > 0)
            {
                if (vertices == null) throw new NullReferenceException();
                if (quadVerts > vertices.Length) throw new IndexOutOfRangeException();
                SetVerticesCore(vertices.AsSpan(0, quadVerts));
            }
            else
            {
                SetVerticesCore(ReadOnlySpan<UIVertex>.Empty);
            }
        }

        void SetVerticesCore(ReadOnlySpan<UIVertex> vertices)
        {
            int quadVerts = vertices.Length & ~3;
            var scratch = RentUiVertexScratch();
            try
            {
                var positions = scratch.Positions;
                var colors = scratch.Colors;
                var uv0 = scratch.Uv0;
                var uv1 = scratch.Uv1;
                var uv2 = scratch.Uv2;
                var uv3 = scratch.Uv3;
                var normals = scratch.Normals;
                var tangents = scratch.Tangents;
                var indices = scratch.Indices;
                for (int i = 0; i < quadVerts; i += 4)
                {
                    for (int k = 0; k < 4; k++)
                    {
                        ref readonly var v = ref vertices[i + k];
                        positions.Add(v.position);
                        colors.Add(v.color);
                        uv0.Add(v.uv0);
                        uv1.Add(v.uv1);
                        uv2.Add(v.uv2);
                        uv3.Add(v.uv3);
                        normals.Add(v.normal);
                        tangents.Add(v.tangent);
                    }
                    indices.Add(i); indices.Add(i + 1); indices.Add(i + 2);
                    indices.Add(i + 2); indices.Add(i + 3); indices.Add(i);
                }
                if (m_Own == null)
                {
                    using (ObjectRegistry.AsAssets())
                        m_Own = new Mesh { name = "CanvasRenderer", hideFlags = HideFlags.HideAndDontSave, m_SpriteBatchable = true };
                }
                m_Own.Clear(false);
                if (m_Own.subMeshCount != 1) m_Own.subMeshCount = 1;
                m_Own.SetVertices(positions);
                m_Own.SetColors(colors);
                m_Own.SetNormals(normals);
                m_Own.SetTangents(tangents);
                m_Own.SetUVs(0, uv0);
                m_Own.SetUVs(1, uv1);
                m_Own.SetUVs(2, uv2);
                m_Own.SetUVs(3, uv3);
                m_Own.SetTriangles(indices, 0, calculateBounds: true);
                m_Own.UpdateBounds();
                m_MeshVersion++;
                m_Mesh = m_Own;
                m_LastSourceInstanceId = 0;
                MarkRendererVisualDirty();
            }
            finally
            {
                ReturnUiVertexScratch(scratch);
            }
        }

        internal static void RequestRebuild() => onRequestRebuild?.Invoke();

        internal override void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            m_CullTransparentMesh = body.Bool("m_CullTransparentMesh", true);
        }

        internal override void WriteSerialized(UnityYamlWriter.Writer w)
        {
            w.Bool("m_CullTransparentMesh", m_CullTransparentMesh);
        }

        internal override void CopyFrom(Component source, Func<Object, Object> remap)
        {
            m_CullTransparentMesh = ((CanvasRenderer)source).m_CullTransparentMesh;
        }
    }

    /// <summary>The vertex the UI builds meshes from.</summary>
    public partial struct UIVertex
    {
        public Vector3 position;
        public Vector3 normal;
        public Vector4 tangent;
        public Color32 color;
        public Vector4 uv0;
        public Vector4 uv1;
        public Vector4 uv2;
        public Vector4 uv3;

        static readonly Color32 s_DefaultColor = new Color32(255, 255, 255, 255);
        static readonly Vector4 s_DefaultTangent = new Vector4(1f, 0f, 0f, -1f);

        public static UIVertex simpleVert = new UIVertex
        {
            position = Vector3.zero,
            normal = Vector3.back,
            tangent = s_DefaultTangent,
            color = s_DefaultColor,
            uv0 = Vector4.zero,
            uv1 = Vector4.zero,
            uv2 = Vector4.zero,
            uv3 = Vector4.zero,
        };
    }

    /// <summary>Screen points against RectTransforms, for the UI's raycasts and drags.</summary>
    public sealed partial class RectTransformUtility
    {
        static readonly Vector3[] s_Corners = new Vector3[4];

        public static Vector2 PixelAdjustPoint(Vector2 point, Transform elementTransform, Canvas canvas)
        {
            if (canvas == null || !canvas.pixelPerfect || canvas.renderMode == RenderMode.WorldSpace) return point;
            float scale = canvas.scaleFactor;
            var world = elementTransform.TransformPoint(point);
            var screen = canvas.renderMode == RenderMode.ScreenSpaceOverlay || canvas.worldCamera == null
                ? (Vector2)world
                : (Vector2)canvas.worldCamera.WorldToScreenPoint(world);
            screen = new Vector2(Mathf.Round(screen.x), Mathf.Round(screen.y));
            Vector3 back;
            if (canvas.renderMode == RenderMode.ScreenSpaceOverlay || canvas.worldCamera == null) back = screen;
            else back = canvas.worldCamera.ScreenToWorldPoint(new Vector3(screen.x, screen.y, canvas.worldCamera.WorldToScreenPoint(world).z));
            var local = elementTransform.InverseTransformPoint(back);
            return new Vector2(local.x, local.y);
        }

        public static Rect PixelAdjustRect(RectTransform rectTransform, Canvas canvas)
        {
            if (canvas == null || !canvas.pixelPerfect || canvas.renderMode == RenderMode.WorldSpace) return rectTransform.rect;
            var r = rectTransform.rect;
            var min = PixelAdjustPoint(r.min, rectTransform, canvas);
            var max = PixelAdjustPoint(r.max, rectTransform, canvas);
            return Rect.MinMaxRect(min.x, min.y, max.x, max.y);
        }

        public static bool RectangleContainsScreenPoint(RectTransform rect, Vector2 screenPoint) => RectangleContainsScreenPoint(rect, screenPoint, null);

        public static bool RectangleContainsScreenPoint(RectTransform rect, Vector2 screenPoint, Camera cam) => RectangleContainsScreenPoint(rect, screenPoint, cam, Vector4.zero);

        public static bool RectangleContainsScreenPoint(RectTransform rect, Vector2 screenPoint, Camera cam, Vector4 offset)
        {
            if (rect == null) return false;
            if (!ScreenPointToLocalPointInRectangle(rect, screenPoint, cam, out var local)) return false;
            var r = rect.rect;
            float x0 = r.xMin + offset.x;
            float x1 = r.xMax - offset.z;
            float y0 = r.yMin + offset.y;
            float y1 = r.yMax - offset.w;
            return local.x >= Math.Min(x0, x1) && local.x <= Math.Max(x0, x1)
                && local.y >= Math.Min(y0, y1) && local.y <= Math.Max(y0, y1);
        }

        public static bool ScreenPointToWorldPointInRectangle(RectTransform rect, Vector2 screenPoint, Camera cam, out Vector3 worldPoint)
        {
            worldPoint = Vector2.zero;
            var ray = ScreenPointToRay(cam, screenPoint);
            var plane = new Plane(rect.rotation * Vector3.back, rect.position);
            if (!plane.Raycast(ray, out var distance))
            {
                // Overlay canvases face the screen: the point is on the plane at the ray's origin.
                if (cam == null)
                {
                    worldPoint = new Vector3(screenPoint.x, screenPoint.y, rect.position.z);
                    return true;
                }
                return false;
            }
            worldPoint = ray.GetPoint(distance);
            return true;
        }

        public static bool ScreenPointToLocalPointInRectangle(RectTransform rect, Vector2 screenPoint, Camera cam, out Vector2 localPoint)
        {
            localPoint = Vector2.zero;
            if (!ScreenPointToWorldPointInRectangle(rect, screenPoint, cam, out var world)) return false;
            localPoint = rect.InverseTransformPoint(world);
            return true;
        }

        public static Ray ScreenPointToRay(Camera cam, Vector2 screenPos)
        {
            if (cam != null) return cam.ScreenPointToRay(screenPos);
            var pos = (Vector3)screenPos;
            pos.z -= 100f;
            return new Ray(pos, Vector3.forward);
        }

        public static Vector2 WorldToScreenPoint(Camera cam, Vector3 worldPoint) => cam == null ? new Vector2(worldPoint.x, worldPoint.y) : (Vector2)cam.WorldToScreenPoint(worldPoint);

        static void AccumulateRelativeRectBounds(Transform t, in Matrix4x4 toLocal, ref Vector3 vMin, ref Vector3 vMax, ref bool any)
        {
            if (t is RectTransform r && !r.m_Destroyed)
            {
                r.GetWorldCorners(s_Corners);
                for (int k = 0; k < 4; k++)
                {
                    var v = toLocal.MultiplyPoint3x4(s_Corners[k]);
                    vMin = Vector3.Min(v, vMin);
                    vMax = Vector3.Max(v, vMax);
                }
                any = true;
            }
            var children = t.m_Children;
            for (int i = 0; i < children.Count; i++)
            {
                var c = children[i];
                var g = c.m_GameObject;
                if (!g.m_Destroyed && g.m_IsActive) AccumulateRelativeRectBounds(c, in toLocal, ref vMin, ref vMax, ref any);
            }
        }

        public static Bounds CalculateRelativeRectTransformBounds(Transform root, Transform child)
        {
            if (child.m_GameObject.m_Destroyed) return new Bounds(Vector3.zero, Vector3.zero);
            var vMin = new Vector3(float.MaxValue, float.MaxValue, float.MaxValue);
            var vMax = new Vector3(float.MinValue, float.MinValue, float.MinValue);
            var toLocal = root.worldToLocalMatrix;
            bool any = false;
            AccumulateRelativeRectBounds(child, in toLocal, ref vMin, ref vMax, ref any);
            if (!any) return new Bounds(Vector3.zero, Vector3.zero);
            var b = new Bounds(vMin, Vector3.zero);
            b.Encapsulate(vMax);
            return b;
        }

        public static Bounds CalculateRelativeRectTransformBounds(Transform trans) => CalculateRelativeRectTransformBounds(trans, trans);

        public static void FlipLayoutOnAxis(RectTransform rect, int axis, bool keepPositioning, bool recursive)
        {
            if (rect == null) return;
            if (recursive)
                for (int i = 0; i < rect.childCount; i++)
                    if (rect.GetChild(i) is RectTransform child) FlipLayoutOnAxis(child, axis, false, true);
            var pivot = rect.pivot;
            pivot[axis] = 1f - pivot[axis];
            rect.pivot = pivot;
            if (keepPositioning) return;
            var anchored = rect.anchoredPosition;
            anchored[axis] = -anchored[axis];
            rect.anchoredPosition = anchored;
            var min = rect.anchorMin;
            var max = rect.anchorMax;
            float temp = min[axis];
            min[axis] = 1f - max[axis];
            max[axis] = 1f - temp;
            rect.anchorMin = min;
            rect.anchorMax = max;
        }

        public static void FlipLayoutAxes(RectTransform rect, bool keepPositioning, bool recursive)
        {
            if (rect == null) return;
            if (recursive)
                for (int i = 0; i < rect.childCount; i++)
                    if (rect.GetChild(i) is RectTransform child) FlipLayoutAxes(child, false, true);
            rect.pivot = Swap(rect.pivot);
            rect.sizeDelta = Swap(rect.sizeDelta);
            if (keepPositioning) return;
            rect.anchoredPosition = Swap(rect.anchoredPosition);
            rect.anchorMin = Swap(rect.anchorMin);
            rect.anchorMax = Swap(rect.anchorMax);
        }

        static Vector2 Swap(Vector2 v) => new Vector2(v.y, v.x);
    }

    public static partial class UISystemProfilerApi
    {
        public enum SampleType
        {
            Layout = 0,
            Render = 1,
        }

        [Unbound.EditorFaithful("profiler markers only: nothing a game observes (no profiler is attached)")]
        public static void BeginSample(SampleType type) { }
        [Unbound.EditorFaithful("profiler markers only: nothing a game observes (no profiler is attached)")]
        public static void EndSample(SampleType type) { }
        [Unbound.EditorFaithful("profiler markers only: nothing a game observes (no profiler is attached)")]
        public static void AddMarker(string name, Object obj) { }
    }
}

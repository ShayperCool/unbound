using System;
using System.Buffers;
using System.Collections.Generic;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Experimental.Rendering;
using System.Runtime.InteropServices;
using System.Text;

namespace Unbound.Runtime
{
    /// <summary>
    /// Builds each frame's render packet with the built-in pipeline's rules: cameras by depth
    /// (render-texture cameras first); per camera the renderers its culling mask sees, opaque ones
    /// (queue up to 2500) by queue then front to back, transparent ones by sorting layer, sorting
    /// order, queue, then back to front; then screen-space overlay canvases on top.
    /// </summary>
    internal static partial class FrameBuilder
    {
        [System.Runtime.CompilerServices.InlineArray(32)]
        internal struct LayerCullDistances32
        {
            float m_Element0;
        }

        internal sealed class CameraContext
        {
            internal Camera Camera;
            internal Vector3 Position;
            internal Vector3 Forward;
            internal Matrix4x4 View;
            // Geometry generation has its own light frame; shader and sorting views stay unchanged.
            internal bool StripShadowPass;
            internal bool StripShadowSrp;
            internal Light StripShadowLight;
            internal Matrix4x4 m_StripShadowView;
            internal bool m_StripShadowViewValid;
            internal Matrix4x4 StripShadowView
            {
                get
                {
                    if (!m_StripShadowViewValid)
                    {
                        m_StripShadowView = StripShadowLight != null
                            ? Matrix4x4.TRS(StripShadowLight.transform.position, StripShadowLight.transform.rotation, Vector3.one).inverseDoublePrecision
                            : Matrix4x4.identity;
                        m_StripShadowViewValid = true;
                    }
                    return m_StripShadowView;
                }
                set
                {
                    m_StripShadowView = value;
                    m_StripShadowViewValid = true;
                }
            }
            internal Matrix4x4 Projection;
            internal Rect Viewport;
            internal bool Orthographic;
            /// <summary>Snapshotted camera clip planes and far-plane view rays captured with
            /// <see cref="Projection"/> before <c>OnPreRender</c> so later camera mutations cannot
            /// desynchronize shadow/deferred/motion passes from the rendered projection.</summary>
            internal bool HasClipPlanes;
            internal bool HasExactCullingClips;
            internal float NearClip, FarClip;
            internal float FieldOfView;
            internal Matrix4x4 CameraToWorld;
            internal int CullingMask;
            internal LayerCullDistances32 LayerCullDistances;
            internal int LayerCullDistanceCount;
            internal bool LayerCullSpherical;
            internal LODGroup.CameraLodParams LodParams;
            internal Vector3 FarRay0, FarRay1, FarRay2, FarRay3;

            internal ReadOnlySpan<float> LayerCullDistanceSpan =>
                ((ReadOnlySpan<float>)LayerCullDistances).Slice(0, LayerCullDistanceCount);

            /// <summary>Captures the camera's culling mask, per-layer cull distance values, and
            /// LOD parameters into the context (copying <see cref="Camera.layerCullDistances"/> by
            /// value so later in-place edits cannot desynchronize shadow casters).</summary>
            internal void SnapshotCulling(Camera camera)
            {
                CullingMask = camera.cullingMask;
                LayerCullSpherical = camera.layerCullSpherical;
                var distances = camera.layerCullDistances;
                LayerCullDistanceCount = distances != null ? Math.Min(distances.Length, 32) : 0;
                for (int i = 0; i < LayerCullDistanceCount; i++) LayerCullDistances[i] = distances[i];
                LodParams = LODGroup.CameraLodParams.For(camera, Position);
            }
            /// <summary>How draws sort by distance: from the camera, along its view, or along
            /// <see cref="Axis"/> (the camera's transparency sort mode, else the project's).</summary>
            internal DistanceMetric Metric;
            internal Vector3 Axis;
            /// <summary>How many times the canvases the camera sees are drawn: once, or a
            /// scriptable culling's count (see Unbound.Runtime.CullingData.CanvasCopies).</summary>
            internal int CanvasCopies = 1;

            /// <summary>The camera's transparency sort mode and axis, the project's where the
            /// camera's is Default (measured: tests/projects/builtinrp sort_*).</summary>
            internal void SortLike(Camera camera)
            {
                var mode = camera.transparencySortMode != TransparencySortMode.Default ? camera.transparencySortMode : GraphicsSettings.transparencySortMode;
                Axis = camera.transparencySortMode == TransparencySortMode.CustomAxis ? camera.transparencySortAxis : GraphicsSettings.transparencySortAxis;
                Metric = mode switch
                {
                    TransparencySortMode.Orthographic => DistanceMetric.Orthographic,
                    TransparencySortMode.Perspective => DistanceMetric.Perspective,
                    TransparencySortMode.CustomAxis => DistanceMetric.CustomAxis,
                    _ => camera.orthographic ? DistanceMetric.Orthographic : DistanceMetric.Perspective,
                };
            }

            internal struct MaterialListMatch
            {
                internal bool Outside;
                internal int Queue;
                internal int FirstPass;
                internal int PassCount;
                internal bool HasDisabledPasses;
            }

            /// <summary>A renderer list's pooled scratch buffers, rented per <see cref="DrawRendererList"/>
            /// call so nested/recursive renders never alias and steady-state draws allocate 0 bytes.</summary>
            internal sealed class RendererListScratch
            {
                internal readonly List<DrawItem> Items = new List<DrawItem>();
                internal readonly List<string> PassTags = new List<string>();
                internal readonly Dictionary<ShaderPassInfo, (bool HasAny, int FirstPass, int Count)> PassMatch =
                    new Dictionary<ShaderPassInfo, (bool, int, int)>(ReferenceEqualityComparer.Instance);
                internal readonly Dictionary<Material, MaterialListMatch> MaterialMatch =
                    new Dictionary<Material, MaterialListMatch>(ReferenceEqualityComparer.Instance);
                internal Material LastMatchMaterial;
                internal MaterialListMatch LastMatchResult;
                internal readonly List<int> TaggedScratch = new List<int>();
                internal int[] Order = new int[64];
                internal NativeSortKey[] NativeSortKeys = new NativeSortKey[64];
                internal NativeSortLevel[] NativeSortLevels = new NativeSortLevel[32];
                internal readonly List<SkinnedMeshRenderer> PendingShadowSkinBatch = new List<SkinnedMeshRenderer>();
                internal readonly Dictionary<SortingGroup, SortLevel[]> GroupLevels =
                    new Dictionary<SortingGroup, SortLevel[]>(ReferenceEqualityComparer.Instance);
                internal readonly List<SortLevel[]> GroupPool1 = new List<SortLevel[]>();
                internal readonly List<SortLevel[]> GroupPool2 = new List<SortLevel[]>();
                internal int GroupPool1Used;
                internal int GroupPool2Used;
                internal ulong[] MaterialHandles = new ulong[256];
                internal readonly Matrix4x4[] InstancedModels = new Matrix4x4[GfxStream.MaxGpuInstancesPerBatch];
                internal readonly Vector4[] InstancedLightmapSts = new Vector4[GfxStream.MaxGpuInstancesPerBatch];
                internal readonly Vector4[] InstancedTerrainPatchData = new Vector4[GfxStream.MaxGpuInstancesPerBatch];
                internal readonly Dictionary<Renderer, Dictionary<int, object>> RendererPlainLights =
                    new Dictionary<Renderer, Dictionary<int, object>>(ReferenceEqualityComparer.Instance);
                internal readonly Dictionary<(Renderer Renderer, MaterialPropertyBlock Block), Dictionary<int, object>> RendererBaseLights =
                    new Dictionary<(Renderer, MaterialPropertyBlock), Dictionary<int, object>>();
                internal readonly Dictionary<(Renderer Renderer, Dictionary<int, object> Own, MaterialPropertyBlock Block), Dictionary<int, object>> RendererLights =
                    new Dictionary<(Renderer, Dictionary<int, object>, MaterialPropertyBlock), Dictionary<int, object>>();
                internal readonly Dictionary<(Dictionary<int, object> Own, Bounds Bounds, int Layer, int Offset, int Count), Dictionary<int, object>> QueuedLights =
                    new Dictionary<(Dictionary<int, object>, Bounds, int, int, int), Dictionary<int, object>>();

                internal void ClearMaterialCache()
                {
                    LastMatchMaterial = null;
                    MaterialMatch.Clear();
                }

                internal void Reset()
                {
                    Items.Clear();
                    PendingShadowSkinBatch.Clear();
                    if (GroupLevels.Count > 0)
                    {
                        GroupLevels.Clear();
                        GroupPool1Used = 0;
                        GroupPool2Used = 0;
                    }
                    PassTags.Clear();
                    PassMatch.Clear();
                    LastMatchMaterial = null;
                    MaterialMatch.Clear();
                    TaggedScratch.Clear();
                    RendererPlainLights.Clear();
                    RendererBaseLights.Clear();
                    RendererLights.Clear();
                    QueuedLights.Clear();
                }
            }

            /// <summary>Native visible renderer slots captured by Built-in culling for
            /// direct Built-in forward/depth native draw-table emission (<c>-1</c> when unavailable).</summary>
            internal uint[] BuiltinVisibleSlots;
            internal int BuiltinVisibleCount = -1;
            internal int BuiltinVisibleLayoutEpoch = -1;
            internal bool BuiltinVisibleValid;

            internal void ResetReferences()
            {
                Camera = null;
                StripShadowLight = null;
                StripShadowPass = false;
                StripShadowSrp = false;
                m_StripShadowViewValid = false;
                CanvasCopies = 1;
                BuiltinVisibleCount = -1;
                BuiltinVisibleLayoutEpoch = -1;
                BuiltinVisibleValid = false;
            }
        }

        static readonly Stack<CameraContext> s_ContextPool = new Stack<CameraContext>();
        static readonly Stack<List<DrawItem>> s_DrawItemListPool = new Stack<List<DrawItem>>();
        static readonly Stack<CameraContext.RendererListScratch> s_ListScratchPool = new Stack<CameraContext.RendererListScratch>();
        static CameraContext.RendererListScratch s_ActiveListScratch;

        internal readonly struct ContextScope : IDisposable
        {
            internal readonly CameraContext Context;
            internal ContextScope(CameraContext context) => Context = context;
            public void Dispose()
            {
                Context.ResetReferences();
                s_ContextPool.Push(Context);
            }
        }

        internal readonly struct DrawItemListScope : IDisposable
        {
            readonly List<DrawItem> m_List;
            internal DrawItemListScope(List<DrawItem> list) => m_List = list;
            public void Dispose()
            {
                m_List.Clear();
                s_DrawItemListPool.Push(m_List);
            }
        }

        internal static ContextScope RentContext()
        {
            var context = s_ContextPool.Count > 0 ? s_ContextPool.Pop() : new CameraContext();
            return new ContextScope(context);
        }

        internal static ContextScope RentContext(Camera camera)
        {
            var context = s_ContextPool.Count > 0 ? s_ContextPool.Pop() : new CameraContext();
            FillContext(context, camera);
            return new ContextScope(context);
        }

        internal readonly struct ListFilterSuspendScope : IDisposable
        {
            readonly RenderQueueRange? m_PrevRange;
            readonly CameraContext.RendererListScratch m_PrevScratch;
            readonly bool m_PrevShadows;

            internal ListFilterSuspendScope(bool _)
            {
                m_PrevRange = s_CollectingList;
                m_PrevScratch = s_ActiveListScratch;
                m_PrevShadows = s_CollectingShadows;
                s_CollectingList = null;
                s_ActiveListScratch = null;
                s_CollectingShadows = false;
            }

            public void Dispose()
            {
                m_PrevScratch?.ClearMaterialCache();
                s_CollectingList = m_PrevRange;
                s_ActiveListScratch = m_PrevScratch;
                s_CollectingShadows = m_PrevShadows;
            }
        }

        internal static ListFilterSuspendScope SuspendListFilter() => new ListFilterSuspendScope(true);

        internal static DrawItemListScope RentDrawItems(out List<DrawItem> items)
        {
            items = s_DrawItemListPool.Count > 0 ? s_DrawItemListPool.Pop() : new List<DrawItem>();
            return new DrawItemListScope(items);
        }

        internal readonly struct ActiveListScratchTestScope : IDisposable
        {
            readonly CameraContext.RendererListScratch m_Prev;
            internal readonly CameraContext.RendererListScratch Scratch;

            internal ActiveListScratchTestScope(CameraContext.RendererListScratch scratch)
            {
                m_Prev = s_ActiveListScratch;
                Scratch = scratch;
                s_ActiveListScratch = scratch;
            }

            internal void Reset() => Scratch.Reset();

            public void Dispose()
            {
                s_ActiveListScratch = m_Prev;
                ReturnListScratch(Scratch);
            }
        }

        internal static ActiveListScratchTestScope RentActiveListScratchForTests() =>
            new ActiveListScratchTestScope(RentListScratch());

        static CameraContext.RendererListScratch RentListScratch() =>
            s_ListScratchPool.Count > 0 ? s_ListScratchPool.Pop() : new CameraContext.RendererListScratch();

        static void ReturnListScratch(CameraContext.RendererListScratch scratch)
        {
            scratch.Reset();
            s_ListScratchPool.Push(scratch);
        }

        internal static ContextScope RentContextForRendererList(Camera camera, in SortingSettings sorting, int canvasCopies)
        {
            var context = s_ContextPool.Count > 0 ? s_ContextPool.Pop() : new CameraContext();
            context.Camera = camera;
            var view = sorting.worldToCameraMatrix;
            context.Position = sorting.cameraPosition;
            context.Forward = -new Vector3(view.m20, view.m21, view.m22);
            context.View = camera.worldToCameraMatrix;
            context.StripShadowPass = false;
            context.StripShadowSrp = false;
            context.StripShadowLight = null;
            context.m_StripShadowViewValid = false;
            context.Projection = camera.projectionMatrix;
            context.Viewport = camera.pixelRect;
            context.Orthographic = camera.orthographic;
            context.NearClip = camera.nearClipPlane;
            context.FarClip = camera.farClipPlane;
            context.FieldOfView = camera.fieldOfView;
            context.CanvasCopies = canvasCopies;
            context.Metric = sorting.distanceMetric;
            context.Axis = sorting.customAxis;
            return new ContextScope(context);
        }

        internal readonly struct StripShadowScope : IDisposable
        {
            readonly CameraContext m_Context;
            readonly bool m_PreviousPass;
            readonly bool m_PreviousSrp;
            readonly Light m_PreviousLight;
            readonly Matrix4x4 m_PreviousView;
            readonly bool m_PreviousViewValid;

            internal StripShadowScope(CameraContext context, bool shadows, Light light, bool srp = false)
            {
                m_Context = context;
                m_PreviousPass = context.StripShadowPass;
                m_PreviousSrp = context.StripShadowSrp;
                m_PreviousLight = context.StripShadowLight;
                m_PreviousView = context.m_StripShadowView;
                m_PreviousViewValid = context.m_StripShadowViewValid;
                context.StripShadowPass = shadows;
                context.StripShadowSrp = shadows && srp;
                context.StripShadowLight = light;
                // Strip casters face the light's unscaled axes, with positive forward z (computed
                // lazily on first access in CameraContext.StripShadowView).
                context.m_StripShadowViewValid = false;
            }

            public void Dispose()
            {
                m_Context.StripShadowPass = m_PreviousPass;
                m_Context.StripShadowSrp = m_PreviousSrp;
                m_Context.StripShadowLight = m_PreviousLight;
                m_Context.m_StripShadowView = m_PreviousView;
                m_Context.m_StripShadowViewValid = m_PreviousViewValid;
            }
        }

        internal struct DrawItem
        {
            internal ulong Mesh;
            internal int Submesh;
            /// <summary>Per-pass triangle and vertex counts for <see cref="Unbound.Runtime.Profiling.RenderStats"/>
            /// (per instance for <see cref="Dots"/> draws).</summary>
            internal long Triangles;
            internal long Vertices;
            internal Material Material;
            internal Matrix4x4 Model;
            internal Color Color;
            /// <summary>Whether <see cref="Color"/> is a renderer's own color, and where it goes (see
            /// <see cref="VertexColors"/>).</summary>
            internal DrawTint Tint;
            internal ulong MainTexture;
            internal Rect Clip;
            internal bool ClipEnabled;
            /// <summary>Canvas supplies its clip variant independently of the global keyword.</summary>
            internal bool CanvasDraw;
            /// <summary>An IMGUI draw in a linear project: stored unconverted into sRGB targets (as
            /// with GL.sRGBWrite off), so it blends in gamma space (GuiRender.GuiMaterial).</summary>
            internal bool GammaImgui;
            internal int Queue;
            internal int SortingLayer;
            internal int SortingOrder;
            internal float Distance;
            internal long Sequence;
            /// <summary>1-based index into <see cref="CullingData.QueuedVisible"/> for a queued draw
            /// emitted by <see cref="DrawRendererList"/> (0 otherwise).</summary>
            internal int QueuedVisibleSlot;
            /// <summary>The enclosing sorting groups, outermost first; null when there are none.</summary>
            internal SortLevel[] Groups;
            /// <summary>Per-draw properties (a Graphics.DrawMesh property block); null when none.</summary>
            internal Dictionary<int, object> Properties;
            /// <summary>Typed unboxed per-draw properties (terrain detail constants, etc.); null when none.</summary>
            internal DrawPropertyBuffer TypedProperties;
            /// <summary>The renderer the draw is of (null for engine-made draws).</summary>
            internal Renderer Renderer;
            /// <summary>The renderer whose sprite mask interaction the draw follows (renderers drawn
            /// without <see cref="Renderer"/> set name themselves here).</summary>
            internal Renderer Masked;
            /// <summary>Instances or GPU-read counts; null for one instance.</summary>
            internal DrawSetup? Setup;
            /// <summary>A Graphics.DrawMesh draw's lighting (null for renderers and engine draws),
            /// with its world bounds and layer.</summary>
            internal ImmediateLighting Lighting;
            internal Bounds Bounds;
            /// <summary>What a Graphics.DrawMesh draw is culled by: its set world bounds, else
            /// <see cref="Bounds"/>.</summary>
            internal Bounds CullBounds;
            internal int Layer;
            /// <summary>A Graphics.RenderMesh / DrawMesh draw's rendering layer mask (a renderer's
            /// draws read their renderer's; null for engine-made draws).</summary>
            internal uint? RenderingLayerMask;
            /// <summary>A RenderParams draw's rendererPriority (a renderer's draws read their
            /// renderer's).</summary>
            internal int RendererPriority;
            /// <summary>A RenderParams draw's motionVectorMode (Camera for legacy DrawMesh and
            /// engine-made draws).</summary>
            internal MotionVectorGenerationMode MotionVectorMode;
            /// <summary>A Graphics.RenderMesh draw's explicit prevObjectToWorld, if supplied.</summary>
            internal Matrix4x4? PrevObjectToWorld;
            /// <summary>True when this item already passed the active renderer list's queue, LOD,
            /// pass-tag, and disabled-pass checks during collection.</summary>
            internal bool PreFiltered;
            /// <summary>A BatchRendererGroup draw command's draw; null for others.</summary>
            internal BatchCulling.DrawRef? Dots;
            /// <summary>When non-zero, this draw is a static-batched submesh spanning
            /// <c>[StaticBatchIndexStart .. StaticBatchIndexStart + StaticBatchIndexCount)</c> in
            /// its combined mesh's index buffer.</summary>
            internal uint StaticBatchIndexStart;
            internal uint StaticBatchIndexCount;
        }

        /// <summary>Whether a draw is lit as a mesh: a mesh-like renderer's, or a Graphics.DrawMesh
        /// one.</summary>
        internal static bool IsLit(in DrawItem item) => item.Lighting != null || IsMeshLike(item.Renderer);

        static Bounds BoundsOf(in DrawItem item) => item.Renderer != null ? item.Renderer.bounds : item.Bounds;

        static int LayerOf(in DrawItem item) => item.Renderer != null ? item.Renderer.m_GameObject.m_Layer : item.Layer;

        static bool ReceivesShadows(in DrawItem item) => item.Renderer != null ? item.Renderer.receiveShadows : item.Lighting != null && item.Lighting.Receive;

        static ShadowCastingMode CastingOf(in DrawItem item) => item.Renderer != null ? item.Renderer.shadowCastingMode : item.Lighting?.Cast ?? ShadowCastingMode.Off;

        /// <summary>A sorting group's place in a draw's sort order.</summary>
        internal struct SortLevel
        {
            internal int Id;
            internal int SortingLayer;
            internal int SortingOrder;
            internal float Distance;
        }

        static readonly System.Collections.Generic.List<SortLevel> s_GroupScratch = new System.Collections.Generic.List<SortLevel>();

        /// <summary>The active sorting groups above a renderer, outermost first (a group sorting
        /// at the root cuts off those above it).</summary>
        internal static SortLevel[] GroupsOf(Renderer renderer, CameraContext camera)
        {
            if (!SortingGroup.HasAnyLive) return null;
            var enclosing = SortingGroup.Enclosing(renderer);
            if (enclosing == null) return null;
            var scratch = s_ActiveListScratch;
            if (scratch != null && scratch.GroupLevels.TryGetValue(enclosing, out var cached))
                return cached;
            s_GroupScratch.Clear();
            for (var group = enclosing; group != null; group = SortingGroup.NearestFrom(group.transform.m_Parent))
            {
                var t = group.transform;
                s_GroupScratch.Add(new SortLevel
                {
                    Id = group.GetInstanceID(),
                    SortingLayer = UnityEngine.SortingLayer.GetLayerValueFromID(group.m_SortingLayerID),
                    SortingOrder = group.m_SortingOrder,
                    Distance = Distance(camera, t.position),
                });
                if (group.m_SortAtRoot) break;
            }
            int count = s_GroupScratch.Count;
            if (count == 0) return null;
            SortLevel[] result;
            if (scratch != null && count == 1)
            {
                if (scratch.GroupPool1Used < scratch.GroupPool1.Count)
                    result = scratch.GroupPool1[scratch.GroupPool1Used++];
                else
                {
                    result = new SortLevel[1];
                    scratch.GroupPool1.Add(result);
                    scratch.GroupPool1Used++;
                }
                result[0] = s_GroupScratch[0];
            }
            else if (scratch != null && count == 2)
            {
                if (scratch.GroupPool2Used < scratch.GroupPool2.Count)
                    result = scratch.GroupPool2[scratch.GroupPool2Used++];
                else
                {
                    result = new SortLevel[2];
                    scratch.GroupPool2.Add(result);
                    scratch.GroupPool2Used++;
                }
                result[0] = s_GroupScratch[1];
                result[1] = s_GroupScratch[0];
            }
            else
            {
                s_GroupScratch.Reverse();
                result = s_GroupScratch.ToArray();
            }
            if (scratch != null) scratch.GroupLevels[enclosing] = result;
            return result;
        }

        /// <summary>The sorting layer a renderer list's layer range takes a renderer by: its
        /// outermost sorting group's (up to one sorting at the root, as <see cref="GroupsOf"/>
        /// orders them), else its own. A 2D renderer's layer batches thus draw a group's renderers
        /// with the group (Unity 6000.0.71f1, tests/projects/sortinggroup2d: nested groups too).</summary>
        internal static int FilteredLayerId(Renderer renderer)
        {
            int id = renderer.sortingLayerID;
            for (var group = SortingGroup.Enclosing(renderer); group != null; group = SortingGroup.NearestFrom(group.transform.m_Parent))
            {
                id = group.m_SortingLayerID;
                if (group.m_SortAtRoot) break;
            }
            return id;
        }

        /// <summary>Extra draw sources: canvases. They add draws per camera and overlay draws.</summary>
        internal interface IDrawSource
        {
            void CollectCameraDraws(CameraContext camera, List<DrawItem> into);
            /// <summary>Screen-space overlay draws, drawn after every camera, in order.</summary>
            void CollectOverlayDraws(List<DrawItem> into);
        }

        internal static readonly List<IDrawSource> Sources = new List<IDrawSource>();
        static long s_Sequence;
        static bool s_FlushingDeferredOffscreen;
        static readonly List<DrawItem> s_Items = new List<DrawItem>();
        /// <summary>The renderers the camera being rendered sees.</summary>
        static readonly List<Renderer> s_Visible = new List<Renderer>();
        static readonly List<string> s_DrawDescriptions = new List<string>();
        static readonly Dictionary<ulong, Mesh> s_TraceMeshByHandle = new Dictionary<ulong, Mesh>();
        static bool s_TraceMeshByHandleBuilt;

        static void ClearTraceMeshCache()
        {
            if (s_TraceMeshByHandleBuilt)
            {
                s_TraceMeshByHandle.Clear();
                s_TraceMeshByHandleBuilt = false;
            }
        }

        internal static string MeshBounds(ulong handle)
        {
            if (handle == 0) return "?";
            if (!s_TraceMeshByHandleBuilt || !s_TraceMeshByHandle.TryGetValue(handle, out var oMesh))
            {
                foreach (var o in Resources.FindObjectsOfTypeAll<Mesh>())
                    if (o.m_Handle != 0) s_TraceMeshByHandle[o.m_Handle] = o;
                s_TraceMeshByHandleBuilt = true;
                if (!s_TraceMeshByHandle.TryGetValue(handle, out oMesh))
                {
                    s_TraceMeshByHandle[handle] = null;
                    return "?";
                }
            }
            if (oMesh != null)
            {
                var c = oMesh.m_Colors != null && oMesh.m_Colors.Length > 0 ? oMesh.m_Colors[0].ToString() : oMesh.m_DeferredModel ? "deferred" : "none";
                var uv = oMesh.m_UVs[0] != null && oMesh.m_UVs[0].Length > 0 ? oMesh.m_UVs[0][0].ToString() : oMesh.m_DeferredModel ? "deferred" : "none";
                var v = oMesh.m_Vertices.Length > 0 ? oMesh.m_Vertices[0].ToString() : oMesh.m_DeferredModel ? "deferred" : "none";
                var idx = oMesh.m_SubMeshes.Count > 0 ? oMesh.m_SubMeshes[0].IndexCount : -1;
                return $"{oMesh.bounds} ({oMesh.vertexCount} verts, {idx} indices, v0 {v} c0 {c} uv0 {uv})";
            }
            return "?";
        }

        static void Describe(in DrawItem item)
        {
            if (!Trace.RenderDetailOn || Time.frameCount % 60 != 1) return;
            s_DrawDescriptions.Add($"  draw {s_DrawDescriptions.Count}: mesh {item.Mesh}/{item.Submesh} material '{item.Material?.name}' shader '{item.Material?.shader?.name}' queue {item.Queue} tex {item.MainTexture} color {item.Color} pos {item.Model.GetColumn(3)} scale {item.Model.lossyScale}{(item.ClipEnabled ? $" clip {item.Clip}" : "")} bounds {MeshBounds(item.Mesh)}");
        }

        static FrameBuilder()
        {
            PlayerLoopDriver.RegisterFrameRendering(Render);
            PlayerLoopDriver.Register(typeof(UnityEngine.PlayerLoop.PostLateUpdate.FinishFrameRendering), RenderLegacyFrame);
            // The frame's drawing ends after its end-of-frame callbacks. The next frame starts with
            // no active render texture, whether Update, LateUpdate or an end-of-frame callback left
            // one and whether a camera rendered, before EarlyUpdate (Unity 6000.0.71f1, windowed and
            // batchmode Editors on OpenGL Core and Vulkan: tests/projects/framestate active.*;
            // batchmode Metal: tests/projects/nativegfx metal.jsonl active.*). GL's matrices are
            // then those of the windowed Editor's last window drawing, a pixel matrix (framestate
            // matrices.early and outside.*; the windowed macOS Editor's nativegfx
            // metal-windowed.jsonl outside.* agree): the Game view's, Unbound's one window.
            // Batchmode Editors start from identity instead (matrices.early).
            PlayerLoopDriver.RegisterFrameCleanup(() =>
            {
                InDrawingFrame = false;
                if (RenderTexture.active != null || GraphicsTexture.ActiveStandalone != null) RenderTexture.active = null;
                Immediate.LoadScreenPixels();
            });
            UnityEngine.Rendering.OnDemandRendering.EnsureRegistered();
        }

        internal static void EnsureRegistered() { }

        static void RenderLegacyFrame()
        {
            if (Compat.RenderingAfterPublicLoop) return;
            if (PlayerLoopDriver.SkipRenderThisFrame) SkipRenderFrame();
            else Render();
        }

        static readonly List<Camera> s_SkipRenderCameras = new List<Camera>();
        static readonly List<Light> s_SkipRenderLights = new List<Light>();
        static bool s_InSkipRenderCull;
        static Type s_CachedSrpAssetType;
        static SrpShadowConfigAccessors s_CachedSrpShadowAccessors;
        static readonly string[] s_FogKeywords = { "FOG_LINEAR", "FOG_EXP", "FOG_EXP2" };
        static int s_CameraCount;
        internal static int s_DrawCount;
        /// <summary>The render pipeline renders the player loop's cameras: their per-object motion
        /// vectors make the renderers' matrices the previous ones at the frame's end, as the
        /// built-in renderer's do (<see cref="EndFrameMotion"/>).</summary>
        static bool s_PlayerLoopPipeline;
        static ulong[] s_MaterialHandles = new ulong[256];

        /// <summary>From the frame's rendering until its end-of-frame callbacks and screenshot
        /// are done: reads of the screen outside it read another framebuffer in the Editor.</summary>
        [ThreadStatic]
        internal static bool InDrawingFrame;

        /// <summary>Cameras rendering now (built-in cameras, a pipeline's render loop and render
        /// requests): drawing outside them takes GL's matrices.</summary>
        static int s_CameraRenderings;
        static readonly List<Camera> s_EditSingleCamera = new List<Camera>(1);
        static RenderTexture s_SrpSceneViewRT;
        static bool s_LastScreenWasSceneView;
        static bool s_SuppressEditOverlay;
        static bool s_PinLightingSceneMask;
        static readonly Comparison<Camera> s_CompareGameCameras = (a, b) =>
        {
            int rt = b.RendersOffscreen.CompareTo(a.RendersOffscreen);
            return rt != 0 ? rt : a.depth.CompareTo(b.depth);
        };
        internal static bool s_WarnedForcedMotionVectors;
        static bool s_WarnedOnDemandPipeline;
        static readonly Vector4 s_UnboundedMin = new Vector4(float.NegativeInfinity, float.NegativeInfinity, float.NegativeInfinity, 0f);
        static readonly Vector4 s_UnboundedMax = new Vector4(float.PositiveInfinity, float.PositiveInfinity, float.PositiveInfinity, 0f);
        static readonly Vector4 s_IdentityScaleOffset = new Vector4(1f, 1f, 0f, 0f);
        internal static IOverlayPanels OverlayPanels;

        /// <summary>What a camera shows on its far plane (after the sky: argument false) and on its
        /// near plane (after the transparent objects: true), VideoPlayers' camera modes (measured:
        /// tests/projects/video).</summary>
        internal static Action<Camera, bool> CameraPlanes;
        /// <summary>VideoPlayer's camera far and near planes collected into SRP renderer lists
        /// (set by VideoPlayer when configured under a render pipeline asset; null until then).</summary>
        internal static Action<CameraContext, uint, FilteringSettings, List<DrawItem>> SrpCameraPlanes;

        /// <summary>The skybox sphere mesh (single-pass / procedural / cubemap / panoramic skyboxes).</summary>
        static Mesh s_SkyboxMesh;
        /// <summary>The 6-submesh skybox cube mesh (6-pass background/skybox shaders such as Skybox/6 Sided).</summary>
        static Mesh s_SkyboxCubeMesh;

        /// <summary>The sky draw's light vectors, refilled for each draw (the stream reads them when
        /// the draw is written).</summary>
        static readonly Dictionary<int, object> s_SkyLight = new Dictionary<int, object>();

        /// <summary>The sky mesh's first triangles: an octahedron's.</summary>
        static readonly Vector3[] s_SkyOctahedron =
        {
            new Vector3(0, 1, 0), new Vector3(0, 0, -1), new Vector3(1, 0, 0),
            new Vector3(0, 1, 0), new Vector3(1, 0, 0), new Vector3(0, 0, 1),
            new Vector3(0, 1, 0), new Vector3(0, 0, 1), new Vector3(-1, 0, 0),
            new Vector3(0, 1, 0), new Vector3(-1, 0, 0), new Vector3(0, 0, -1),
            new Vector3(0, -1, 0), new Vector3(1, 0, 0), new Vector3(0, 0, -1),
            new Vector3(0, -1, 0), new Vector3(0, 0, 1), new Vector3(1, 0, 0),
            new Vector3(0, -1, 0), new Vector3(-1, 0, 0), new Vector3(0, 0, 1),
            new Vector3(0, -1, 0), new Vector3(0, 0, -1), new Vector3(-1, 0, 0),
        };
        internal static readonly List<string> s_PassTagScratch = new List<string>();

        /// <summary>The queue range of the renderer list collecting draws (with the LightModes in
        /// the active scratch's <see cref="CameraContext.RendererListScratch.PassTags"/>); null outside one.</summary>
        static RenderQueueRange? s_CollectingList;
        static bool s_CollectingShadows;
        static readonly Matrix4x4 s_IdentityMatrix = Matrix4x4.identity;
        static readonly Matrix4x4 s_MirrorXMatrix = Matrix4x4.Scale(new Vector3(-1f, 1f, 1f));
        static Native.NativeSpriteBatchItem[] s_SpriteBatchItems = new Native.NativeSpriteBatchItem[256];
        static Native.NativeSpriteBatchChunk[] s_SpriteBatchChunks = new Native.NativeSpriteBatchChunk[64];
        static int s_ShadowSlotCacheDepth;

        // Interned session string table sync state for native DrawTable emission.
        static uint s_SyncedStringIdsEpoch;
        static uint s_SyncedStringIdsMask;
        static NativeDrawStringIds s_NativeStringIds;
        static readonly int s_LightmapId = Shader.PropertyToID("unity_Lightmap");
        static readonly int s_LightmapIndId = Shader.PropertyToID("unity_LightmapInd");
        static readonly int s_ShadowMaskId = Shader.PropertyToID("unity_ShadowMask");
        static readonly int s_LightmapSTId = Shader.PropertyToID("unity_LightmapST");
        static readonly int s_LightmapHDRId = Shader.PropertyToID("unity_Lightmap_HDR");
        static readonly int s_ProbesOcclusionId = Shader.PropertyToID("unity_ProbesOcclusion");
        static readonly int s_SpecCube0Id = Shader.PropertyToID("unity_SpecCube0");
        static readonly int s_SpecCube1Id = Shader.PropertyToID("unity_SpecCube1");
        static readonly int s_SpecHdr0Id = Shader.PropertyToID("unity_SpecCube0_HDR");
        static readonly int s_SpecHdr1Id = Shader.PropertyToID("unity_SpecCube1_HDR");
        static readonly int s_SpecMin0Id = Shader.PropertyToID("unity_SpecCube0_BoxMin");
        static readonly int s_SpecMin1Id = Shader.PropertyToID("unity_SpecCube1_BoxMin");
        static readonly int s_SpecMax0Id = Shader.PropertyToID("unity_SpecCube0_BoxMax");
        static readonly int s_SpecMax1Id = Shader.PropertyToID("unity_SpecCube1_BoxMax");
        static readonly int s_SpecPos0Id = Shader.PropertyToID("unity_SpecCube0_ProbePosition");
        static readonly int s_SpecPos1Id = Shader.PropertyToID("unity_SpecCube1_ProbePosition");
        static readonly int s_WorldToLightId = Shader.PropertyToID("unity_WorldToLight");
        static readonly int s_LightTexture0Id = Shader.PropertyToID("_LightTexture0");
        static readonly int s_4LightPosX0Id = Shader.PropertyToID("unity_4LightPosX0");
        static readonly int s_4LightPosY0Id = Shader.PropertyToID("unity_4LightPosY0");
        static readonly int s_4LightPosZ0Id = Shader.PropertyToID("unity_4LightPosZ0");
        static readonly int s_4LightAtten0Id = Shader.PropertyToID("unity_4LightAtten0");
        static readonly int s_UnityLightColorId = Shader.PropertyToID("unity_LightColor");

        // Native SortingGroup sync state (zero work when no SortingGroups exist or unchanged).
        static int s_SyncedSortingGroupVersion = -1;
        static int s_SyncedSortingGroupLayoutEpoch = -1;
        static int s_SyncedSortingGroupRendererGen = -1;
        static int s_SyncedSortingGroupCount;
        static bool s_SyncedSortingGroupHasRect;
        static NativeSortingGroupDesc[] s_NativeSortingGroupScratch = new NativeSortingGroupDesc[16];
        static int[] s_RendererGroupSlotScratch = new int[64];
        static readonly Dictionary<SortingGroup, int> s_SortingGroupSlotMap =
            new Dictionary<SortingGroup, int>(ReferenceEqualityComparer.Instance);

        // Reusable scratch buffers for zero-alloc per-object light syncing into native DrawTable.
        static NativePreparedLight[] s_NativeDrawLightsScratch = new NativePreparedLight[32];
        static NativeObjectIndexRange[] s_NativeDrawSlotRangesScratch = new NativeObjectIndexRange[64];
        static readonly NativeDrawTableState[] s_NativeDrawTables = CreateNativeDrawTables();
        static long s_NativeDrawTableUseTick;
        static NativeDrawEntry[] s_PopulateEntriesScratch = new NativeDrawEntry[16];
        static NativeSortKey[] s_FallbackKeysScratch = new NativeSortKey[64];
        static NativeSortLevel[] s_FallbackGroupLevelsScratch = new NativeSortLevel[32];
        static uint[] s_UncachedSlotsScratch = new uint[64];
        static uint[] s_FallbackSlotsScratch = new uint[64];
        static NativeBuiltinLight[] s_NativeBuiltinLightsScratch = new NativeBuiltinLight[16];
        static readonly Vector4[] s_AmbientShScratch = new Vector4[7];
        static readonly List<int> s_TaggedScratch = new List<int>();

        static bool s_WarnedSharedPassTag;
        static readonly List<string> s_DrawKeywords = new List<string>();
        /// <summary>The light of the built-in forward pass being drawn (the base pass's light, a
        /// ForwardAdd pass's), whose shadow mask mixing picks the pass's keywords; null otherwise.</summary>
        static Light s_ShadowmaskLight;
        static bool s_ShadowmaskLightScreenShadows;
        static readonly int s_RenderingLayerId = Shader.PropertyToID("unity_RenderingLayer");

        /// <summary>The boxed unity_RenderingLayer of each mask drawn (a box is never changed).</summary>
        static readonly Dictionary<uint, object> s_RenderingLayerValues = new Dictionary<uint, object>();
        static readonly Dictionary<uint, Dictionary<int, object>> s_RenderingLayerSingleProps = new Dictionary<uint, Dictionary<int, object>>();
        static readonly DrawPropertyBuffer s_WindProperties = new DrawPropertyBuffer(32);
        static readonly int s_TerrainPatchInstanceDataId = Shader.PropertyToID("_TerrainPatchInstanceData");
        static readonly int s_LightDataId = Shader.PropertyToID("unity_LightData");
        static readonly int s_LightIndicesId = Shader.PropertyToID("unity_LightIndices");
        /// <summary>The constants <see cref="PerObjectLights"/> sets.</summary>
        static readonly int[] s_PerObjectLightIds = { s_LightDataId, s_LightIndicesId };
        static readonly Dictionary<Renderer, Dictionary<int, object>> s_RendererPlainLights =
            new Dictionary<Renderer, Dictionary<int, object>>(ReferenceEqualityComparer.Instance);
        static readonly Dictionary<(Renderer Renderer, MaterialPropertyBlock Block), Dictionary<int, object>> s_RendererBaseLights =
            new Dictionary<(Renderer, MaterialPropertyBlock), Dictionary<int, object>>();
        static readonly Dictionary<(Renderer Renderer, Dictionary<int, object> Own, MaterialPropertyBlock Block), Dictionary<int, object>> s_RendererLights =
            new Dictionary<(Renderer, Dictionary<int, object>, MaterialPropertyBlock), Dictionary<int, object>>();
        static readonly Dictionary<(Dictionary<int, object> Own, Bounds Bounds, int Layer, int Offset, int Count), Dictionary<int, object>> s_QueuedLights =
            new Dictionary<(Dictionary<int, object>, Bounds, int, int, int), Dictionary<int, object>>();

        static readonly Dictionary<int, object> s_ZeroLightsUnlit = new Dictionary<int, object>(2)
        {
            [s_LightDataId] = new Vector4(0f, 0f, 0f, 0f),
            [s_LightIndicesId] = new[] { Vector4.zero, Vector4.zero },
        };
        static readonly Dictionary<int, object> s_ZeroLightsMainLit = new Dictionary<int, object>(2)
        {
            [s_LightDataId] = new Vector4(0f, 0f, 1f, 0f),
            [s_LightIndicesId] = new[] { Vector4.zero, Vector4.zero },
        };

        /// <summary>The per-object lights (unity_LightData, unity_LightIndices) of a renderer or a
        /// Graphics.DrawMesh draw with these world bounds on <paramref name="layer"/>: the visible
        /// lights whose culling mask has the layer, that reach the bounds and that the index map
        /// keeps, the most important first (<see cref="LightImportance"/>). unity_LightData.x holds
        /// the renderer's offset into the culling's per-object light index buffer when measured
        /// (tests/projects/cullindexlists), unity_LightData.y counts them all, unity_LightIndices
        /// holds the first 8 (measured: tests/projects/urp light-order.jsonl, ten lights give 10);
        /// unity_LightData.z: whether the main light lights it: there is one and its culling mask
        /// has the layer. A <paramref name="lightmapped"/> renderer (the list binds lightmaps) leaves
        /// out the lights <see cref="InLightmap"/> (the main light too).</summary>
        static readonly List<LightImportance.Candidate> s_LightCandidates = new List<LightImportance.Candidate>();
        static NativeSortKey[] s_FallbackNativeSortKeys = new NativeSortKey[64];
        static NativeSortLevel[] s_FallbackNativeSortLevels = new NativeSortLevel[32];
        static DrawItem[] s_SortForCameraScratch = new DrawItem[64];
        static readonly List<SkinnedMeshRenderer> s_BuiltinSkinBatch = new List<SkinnedMeshRenderer>();
        static readonly List<DrawItem> s_BuiltinFallbackItems = new List<DrawItem>(64);
        static ulong[] s_BuiltinFallbackMatHandles = new ulong[64];
        static uint[] s_BuiltinExtraFallbackSlots = new uint[64];
        static bool s_DeferredBuiltinItemsPending;
        static CameraContext s_DeferredBuiltinItemsContext;
        static Camera s_DeferredBuiltinItemsCamera;

        /// <summary>Monotonically increasing counter bumped on each <see cref="RenderCameraCore"/>
        /// invocation so per-camera render passes (e.g. shadow caster + main draw collection) can
        /// safely reuse immutable frame geometry without risking staleness across repeated
        /// <see cref="Camera.Render"/> calls in the same frame.</summary>
        internal static long s_CameraRenderEpoch;
        static readonly List<(MonoBehaviour Script, ScriptMessages Messages)> s_EmptyImageEffects =
            new List<(MonoBehaviour Script, ScriptMessages Messages)>(0);

        /// <summary>This camera's Graphics.DrawMesh draws (for its shadow casters too).</summary>
        static readonly List<DrawItem> s_Queued = new List<DrawItem>();

        /// <summary>The intermediate of the last full-screen camera on the screen this frame, kept
        /// for the full-screen cameras after it that keep the color (see RenderCamera).</summary>
        static RenderTexture s_ScreenStack;
        static long s_ScreenStackLease;
        /// <summary><see cref="GfxStream.ScreenWrites"/> after the stack's resolve: anything drawn on
        /// the screen since (late command buffers, blits, GL, scripts) ends it.</summary>
        static long s_StackScreenMark = -1;

        /// <summary>What each full-screen camera that starts a stack this frame renders with: HDR
        /// when any camera of its stack does, the most samples one asks for (measured: a camera
        /// without MSAA is antialiased under a later one with it, tests/projects/camerastack
        /// q4.aLn.*, q4.aHn.*).</summary>
        internal static readonly Dictionary<Camera, (bool Hdr, int Samples)> s_StackNeeds = new Dictionary<Camera, (bool, int)>();
        /// <summary>The first cameras of stacks a deferred camera continues: those render with one
        /// sample whatever their cameras ask for.</summary>
        internal static readonly HashSet<Camera> s_SingleSampleStacks = new HashSet<Camera>();
        /// <summary>The first cameras of stacks where any member sets
        /// <see cref="Camera.forceIntoRenderTexture"/>: those stay on a regular offscreen RT rather
        /// than a standalone multisampled screen stand-in.</summary>
        internal static readonly HashSet<Camera> s_ForceRtStacks = new HashSet<Camera>();
        static readonly ForwardLights.ObjectLights s_ObjectLights = new ForwardLights.ObjectLights();
        static readonly int s_WorldSpaceLightPos0Id = Shader.PropertyToID("_WorldSpaceLightPos0");
        static readonly int s_LightColor0Id = Shader.PropertyToID("_LightColor0");
        static readonly int s_OcclusionMaskSelectorId = Shader.PropertyToID("unity_OcclusionMaskSelector");
        static readonly Dictionary<string, int> s_ForwardAddPass = new Dictionary<string, int>();
        static readonly Dictionary<string, VertexLitKind> s_VertexLit = new Dictionary<string, VertexLitKind>();
        static Matrix4x4 s_CameraView = Matrix4x4.identity;
        static readonly DrawPropertyBuffer s_VertexLitProperties = new DrawPropertyBuffer(4);
        static readonly DrawPropertyBuffer s_ForwardBaseExtra = new DrawPropertyBuffer(16);
        static readonly DrawPropertyBuffer s_ForwardAddExtra = new DrawPropertyBuffer(16);
        static readonly DrawPropertyBuffer s_DeferredLightProperties = new DrawPropertyBuffer(16);
        static readonly int s_SHArId = Shader.PropertyToID("unity_SHAr");
        static readonly int s_SHAgId = Shader.PropertyToID("unity_SHAg");
        static readonly int s_SHAbId = Shader.PropertyToID("unity_SHAb");
        static readonly int s_SHBrId = Shader.PropertyToID("unity_SHBr");
        static readonly int s_SHBgId = Shader.PropertyToID("unity_SHBg");
        static readonly int s_SHBbId = Shader.PropertyToID("unity_SHBb");
        static readonly int s_SHCId = Shader.PropertyToID("unity_SHC");
        static bool s_GammaImgui;

        static void TraceFrame()
        {
            if (!Unbound.Runtime.Trace.RenderOn || Time.frameCount % 60 != 1)
            {
                ClearTraceMeshCache();
                return;
            }
            Unbound.Runtime.Trace.Render($"frame: {s_CameraCount} cameras, {s_DrawCount} draws, {Screen.width}x{Screen.height}, pipeline draws overlay UI: {UnityEngine.Rendering.SupportedRenderingFeatures.active.rendersUIOverlay}");
            if (Unbound.Runtime.Trace.RenderDetailOn)
                foreach (var line in s_DrawDescriptions) Unbound.Runtime.Trace.Render(line);
            ClearTraceMeshCache();
        }
    }
}

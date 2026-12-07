using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.Experimental.Rendering;

namespace UnityEngine
{
    /// <summary>
    /// Collects active <see cref="StreamingController"/> components and scene <see cref="Camera"/>
    /// viewpoints during <see cref="PlayerLoop.EarlyUpdate.UpdateStreamingManager"/> and feeds them
    /// to <see cref="TextureStreamingManager"/>.
    /// </summary>
    internal static class StreamingManager
    {
        static readonly List<StreamingController> s_Controllers = new List<StreamingController>();

        internal static void AddController(StreamingController controller)
        {
            if (controller == null || controller.m_StreamingControllerIndex >= 0) return;
            controller.m_StreamingControllerIndex = s_Controllers.Count;
            s_Controllers.Add(controller);
        }

        internal static void RemoveController(StreamingController controller)
        {
            if (controller == null) return;
            int idx = controller.m_StreamingControllerIndex;
            if (idx < 0 || idx >= s_Controllers.Count) return;
            int last = s_Controllers.Count - 1;
            if (idx != last)
            {
                var moved = s_Controllers[last];
                s_Controllers[idx] = moved;
                moved.m_StreamingControllerIndex = idx;
            }
            s_Controllers.RemoveAt(last);
            controller.m_StreamingControllerIndex = -1;
        }

        internal static void Update()
        {
            if (!Compat.MipmapStreamingMeasured) return;
            TextureStreamingManager.ClearVirtualCameras();
            if (!TextureStreamingManager.IsTrackingActive) return;

            float dt = Time.unscaledDeltaTime;
            for (int i = s_Controllers.Count - 1; i >= 0; i--)
            {
                var ctrl = s_Controllers[i];
                if (ctrl == null || ctrl.m_Destroyed)
                {
                    RemoveController(ctrl);
                    continue;
                }
                if (!ctrl.isActiveAndEnabled) continue;
                ctrl.TickPreloading(dt);
                var go = ctrl.m_GameObject;
                var cam = go != null ? go.GetComponent<Camera>() : null;
                if (cam == null || cam.m_Destroyed) continue;
                if (!cam.isActiveAndEnabled && !ctrl.IsPreloading()) continue;
                TextureStreamingManager.AddCamera(cam, ctrl.streamingMipmapBias);
            }

            if (!QualitySettings.streamingMipmapsAddAllCameras) return;

            var cameras = Camera.s_Enabled;
            for (int i = 0; i < cameras.Count; i++)
            {
                var cam = cameras[i];
                if (cam == null || cam.m_Destroyed || !cam.isActiveAndEnabled) continue;
                var go = cam.m_GameObject;
                if (go != null)
                {
                    var ctrl = go.GetComponent<StreamingController>();
                    if (ctrl != null && !ctrl.m_Destroyed && ctrl.isActiveAndEnabled) continue;
                }
                TextureStreamingManager.AddCamera(cam, 0f);
            }
        }

        internal static void ResetForTest()
        {
            for (int i = 0; i < s_Controllers.Count; i++)
                if (s_Controllers[i] != null) s_Controllers[i].m_StreamingControllerIndex = -1;
            s_Controllers.Clear();
        }
    }

    /// <summary>
    /// Tracks streaming and non-streaming <see cref="Texture2D"/> instances, scene renderers,
    /// camera-based calculated mipmap levels, desired/target/loaded levels, memory budgets, and
    /// global texture streaming statistics (matches the Unity 6000.0.71f1 Editor,
    /// tests/projects/mipstreaming).
    /// </summary>
    internal static class TextureStreamingManager
    {
        /// <summary>Maximum mip reduction index stored in cumulative per-level size tables (0..8).</summary>
        internal const int MaxTrackedMipSlot = 8;
        const int MipSlotCount = MaxTrackedMipSlot + 1;

        /// <summary>Default minimum mip level for a streaming texture before a script overrides it.</summary>
        internal const int DefaultMinimumMipLevel = 8;

        const float MinValidArea = 1e-6f;
        const float MaxEncodedSqrDistance = 16777215f; // 2^24 - 1

        internal enum TrackingKind : byte
        {
            None = 0,
            Streaming = 1,
            NonStreaming = 2,
        }

        unsafe struct StreamingTextureEntry
        {
            public WeakReference<Texture2D> Texture;
            public int Width;
            public int Height;
            public int MipCount;
            public int Priority;
            public int ActiveMipmapLimit;
            public int RequestedMipLevel;
            public int MinimumMipLevel;
            public int LoadedMipLevel;
            public int LoadingMipLevel;
            public bool LoadAllMips;
            public fixed ulong MipSizes[MipSlotCount];

            public ulong MipSizeAt(int mip)
            {
                int maxMip = Math.Min(Math.Max(0, MipCount - 1), MaxTrackedMipSlot);
                int clamped = Math.Clamp(mip, 0, maxMip);
                return MipSizes[clamped];
            }
        }

        struct NonStreamingTextureEntry
        {
            public WeakReference<Texture2D> Texture;
            public ulong MemoryBytes;
        }

        struct LastFrameMipLevels
        {
            public int Calculated;
            public int Desired;
        }

        struct StreamingTextureRef
        {
            public int StreamingIndex;
            public float UvAreaPerUnit;
        }

        struct StreamingRendererEntry
        {
            public WeakReference<Renderer> Renderer;
            public Vector3 BoundsMin;
            public Vector3 BoundsMax;
            public float Scale;
            public bool Active;
            public StreamingTextureRef[] Textures;
            public int TextureCount;
        }

        struct CameraParams
        {
            public Vector3 Position;
            public float Fov;
            public float PixelHeight;
            public float Aspect;
            public float Bias;
            public bool Orthographic;
            public float OrthographicSize;
        }

        struct PriorityEntry
        {
            public int Index;
            public uint SortKey;
        }

        sealed class PriorityKeyComparer : IComparer<PriorityEntry>
        {
            internal static readonly PriorityKeyComparer Instance = new PriorityKeyComparer();
            public int Compare(PriorityEntry a, PriorityEntry b) => a.SortKey.CompareTo(b.SortKey);
        }

        static bool s_TexturesAdded;
        static bool s_AddingAllTextures;
        static bool s_FeatureEnabled;
        static bool s_UpdateMemoryStats = true;
        static bool s_LoadLargestMipLevels;
        static bool s_HasResults;
        static ulong s_BudgetBytes = ComputeBudgetBytes(512f);
        static bool s_ForceLoadAll;
        static bool s_DiscardUnusedMips;

        static ulong s_TotalTextureMemory;
        static ulong s_DesiredTextureMemory;
        static ulong s_TargetTextureMemory;
        static ulong s_CurrentTextureMemory = ulong.MaxValue;
        static ulong s_NonStreamingTextureMemory;
        static ulong s_UploadCount;

        static StreamingTextureEntry[] s_Streaming = new StreamingTextureEntry[16];
        static int s_StreamingCount;

        static NonStreamingTextureEntry[] s_NonStreaming = new NonStreamingTextureEntry[32];
        static int s_NonStreamingCount;

        static LastFrameMipLevels[] s_LastFrameLevels = Array.Empty<LastFrameMipLevels>();
        static int s_LastFrameCount;

        static StreamingRendererEntry[] s_Renderers = new StreamingRendererEntry[16];
        static int s_RendererCount;
        static int s_RendererBatchCursor;

        // Scratch buffers reused every frame (zero per-frame allocations).
        static readonly List<CameraParams> s_VirtualCameras = new List<CameraParams>(8);
        static int[] s_BatchCalculated = Array.Empty<int>();
        static float[] s_BatchMinSqrDist = Array.Empty<float>();
        static bool s_BatchInProgress;
        static int[] s_DesiredWork = Array.Empty<int>();
        static int[] s_TargetWork = Array.Empty<int>();
        static PriorityEntry[] s_PriorityWork = Array.Empty<PriorityEntry>();

        internal static bool IsTrackingActive => s_FeatureEnabled && s_BudgetBytes > 0UL && !s_ForceLoadAll;

        static ulong ComputeBudgetBytes(float budgetMegabytes)
        {
            if (float.IsNaN(budgetMegabytes) || budgetMegabytes <= 0f) return 0UL;
            double bytes = Math.Ceiling((double)budgetMegabytes * 1024.0 * 1024.0);
            if (bytes >= ulong.MaxValue) return ulong.MaxValue;
            return (ulong)bytes;
        }

        static int ClampMaxLevelReduction(int value) => Math.Clamp(value, 0, MaxTrackedMipSlot);

        static bool IsStreamingCandidate(Texture2D tex) => tex != null && !tex.m_Destroyed && tex.m_Streaming && tex.mipmapCount >= 2;

        static void EnsureTexturesAdded()
        {
            if (s_TexturesAdded || s_AddingAllTextures) return;
            s_AddingAllTextures = true;
            bool completed = false;
            try
            {
                var all = ObjectRegistry.All(typeof(Texture2D));
                for (int i = 0; i < all.Count; i++)
                {
                    if (all[i] is Texture2D tex && !tex.m_Destroyed)
                    {
                        tex.ReadStreaming();
                        AddTextureInternal(tex);
                    }
                }
                completed = true;
            }
            finally
            {
                s_AddingAllTextures = false;
                if (completed) s_TexturesAdded = true;
            }
        }

        static ulong ComputeNonStreamingSize(Texture2D tex)
        {
            int w = tex.m_Width, h = tex.m_Height;
            if (w <= 0 || h <= 0) return 0UL;
            var gf = tex.GraphicsFormatOf();
            if (gf == GraphicsFormat.None) return 0UL;
            int limit = Math.Clamp(tex.activeMipmapLimit, 0, Math.Max(0, tex.mipmapCount - 1));
            int mips = Math.Max(1, tex.mipmapCount - limit);
            int lw = Math.Max(1, w >> limit);
            int lh = Math.Max(1, h >> limit);
            ulong total = 0UL;
            for (int i = 0; i < mips; i++)
                total += MemorySizes.SurfaceBytes(Math.Max(1, lw >> i), Math.Max(1, lh >> i), gf);
            return total;
        }

        static unsafe void ComputeStreamingMipSizes(Texture2D tex, ref StreamingTextureEntry entry)
        {
            int w = tex.m_Width, h = tex.m_Height, mipCount = Math.Max(1, tex.mipmapCount);
            var gf = tex.GraphicsFormatOf();
            if (w <= 0 || h <= 0 || gf == GraphicsFormat.None)
            {
                for (int k = 0; k < MipSlotCount; k++) entry.MipSizes[k] = 0UL;
                return;
            }

            // Cumulative size from the bottom of the mip chain up to mip k:
            // MipSizes[k] = sum_{i = k .. mipCount - 1} SurfaceBytes(max(1, w >> i), max(1, h >> i), gf).
            ulong tail = 0UL;
            for (int i = mipCount - 1; i >= MipSlotCount; i--)
                tail += MemorySizes.SurfaceBytes(Math.Max(1, w >> i), Math.Max(1, h >> i), gf);

            for (int k = MaxTrackedMipSlot; k >= 0; k--)
            {
                if (k < mipCount)
                    tail += MemorySizes.SurfaceBytes(Math.Max(1, w >> k), Math.Max(1, h >> k), gf);
                entry.MipSizes[k] = tail;
            }
        }

        static void EnsureStreamingCapacity(int needed)
        {
            if (s_Streaming.Length >= needed) return;
            int next = Math.Max(16, s_Streaming.Length * 2);
            while (next < needed) next *= 2;
            Array.Resize(ref s_Streaming, next);
        }

        static void EnsureNonStreamingCapacity(int needed)
        {
            if (s_NonStreaming.Length >= needed) return;
            int next = Math.Max(32, s_NonStreaming.Length * 2);
            while (next < needed) next *= 2;
            Array.Resize(ref s_NonStreaming, next);
        }

        static void EnsureRendererCapacity(int needed)
        {
            if (s_Renderers.Length >= needed) return;
            int next = Math.Max(16, s_Renderers.Length * 2);
            while (next < needed) next *= 2;
            Array.Resize(ref s_Renderers, next);
        }

        static void AddTextureInternal(Texture2D tex)
        {
            if (tex == null || tex.m_Destroyed) return;
            if (tex.m_StreamingKind != TrackingKind.None) return;

            if (IsStreamingCandidate(tex))
            {
                int idx = s_StreamingCount;
                EnsureStreamingCapacity(idx + 1);
                int limit = Math.Clamp(tex.activeMipmapLimit, 0, Math.Max(0, tex.mipmapCount - 1));
                int maxRed = ClampMaxLevelReduction(QualitySettings.streamingMipmapsMaxLevelReduction);
                int initialLoaded;
                if (s_TexturesAdded && IsTrackingActive)
                    initialLoaded = Math.Clamp(Math.Max(maxRed, limit), 0, Math.Max(0, tex.mipmapCount - 1));
                else
                    initialLoaded = limit;

                var entry = new StreamingTextureEntry
                {
                    Texture = new WeakReference<Texture2D>(tex),
                    Width = tex.m_Width,
                    Height = tex.m_Height,
                    MipCount = Math.Max(1, tex.mipmapCount),
                    Priority = Math.Clamp(tex.m_StreamingPriority, -128, 127),
                    ActiveMipmapLimit = limit,
                    RequestedMipLevel = tex.m_RequestedMipmapLevel,
                    MinimumMipLevel = tex.m_MinimumMipmapLevel >= 0 ? tex.m_MinimumMipmapLevel : DefaultMinimumMipLevel,
                    LoadedMipLevel = initialLoaded,
                    LoadingMipLevel = initialLoaded,
                    LoadAllMips = tex.m_LoadAllMips,
                };
                ComputeStreamingMipSizes(tex, ref entry);
                s_Streaming[idx] = entry;
                s_StreamingCount = idx + 1;
                tex.m_StreamingIndex = idx;
                tex.m_StreamingKind = TrackingKind.Streaming;
                tex.m_LoadedMipmapLevel = initialLoaded;
                s_UpdateMemoryStats = true;
                s_BatchInProgress = false;
            }
            else
            {
                int idx = s_NonStreamingCount;
                EnsureNonStreamingCapacity(idx + 1);
                ulong bytes = ComputeNonStreamingSize(tex);
                s_NonStreaming[idx] = new NonStreamingTextureEntry
                {
                    Texture = new WeakReference<Texture2D>(tex),
                    MemoryBytes = bytes,
                };
                s_NonStreamingCount = idx + 1;
                s_NonStreamingTextureMemory += bytes;
                tex.m_StreamingIndex = idx;
                tex.m_StreamingKind = TrackingKind.NonStreaming;
                s_UpdateMemoryStats = true;
            }
        }

        internal static void OnTextureCreatedOrChanged(Texture2D tex)
        {
            if (!Compat.MipmapStreamingMeasured || !s_TexturesAdded || tex == null || tex.m_Destroyed) return;
            RemoveTexture(tex);
            tex.ReadStreaming();
            AddTextureInternal(tex);
        }

        internal static void RemoveTexture(Texture2D tex)
        {
            if (tex == null || tex.m_StreamingKind == TrackingKind.None) return;
            int idx = tex.m_StreamingIndex;
            var kind = tex.m_StreamingKind;
            tex.m_StreamingIndex = -1;
            tex.m_StreamingKind = TrackingKind.None;

            if (kind == TrackingKind.Streaming)
            {
                if (idx >= 0 && idx < s_StreamingCount)
                    RemoveStreamingAt(idx);
            }
            else if (kind == TrackingKind.NonStreaming)
            {
                if (idx >= 0 && idx < s_NonStreamingCount)
                    RemoveNonStreamingAt(idx);
            }
        }

        static void RemoveStreamingAt(int idx)
        {
            int last = s_StreamingCount - 1;
            if (idx != last)
            {
                s_Streaming[idx] = s_Streaming[last];
                if (s_Streaming[idx].Texture != null && s_Streaming[idx].Texture.TryGetTarget(out var moved) && moved != null)
                    moved.m_StreamingIndex = idx;
                if (idx < s_LastFrameCount)
                {
                    s_LastFrameLevels[idx] = last < s_LastFrameCount
                        ? s_LastFrameLevels[last]
                        : new LastFrameMipLevels { Calculated = -1, Desired = -1 };
                }
            }
            s_Streaming[last] = default;
            s_StreamingCount = last;
            if (s_LastFrameCount > s_StreamingCount) s_LastFrameCount = s_StreamingCount;
            s_UpdateMemoryStats = true;
            s_BatchInProgress = false;
        }

        static void RemoveNonStreamingAt(int idx)
        {
            ulong removedBytes = s_NonStreaming[idx].MemoryBytes;
            s_NonStreamingTextureMemory = s_NonStreamingTextureMemory >= removedBytes
                ? s_NonStreamingTextureMemory - removedBytes
                : 0UL;
            int last = s_NonStreamingCount - 1;
            if (idx != last)
            {
                s_NonStreaming[idx] = s_NonStreaming[last];
                if (s_NonStreaming[idx].Texture != null && s_NonStreaming[idx].Texture.TryGetTarget(out var moved) && moved != null)
                    moved.m_StreamingIndex = idx;
            }
            s_NonStreaming[last] = default;
            s_NonStreamingCount = last;
            s_UpdateMemoryStats = true;
        }

        static void PruneDeadTextures()
        {
            for (int i = s_StreamingCount - 1; i >= 0; i--)
            {
                if (s_Streaming[i].Texture == null || !s_Streaming[i].Texture.TryGetTarget(out var t) || t == null || t.m_Destroyed)
                    RemoveStreamingAt(i);
            }
            for (int i = s_NonStreamingCount - 1; i >= 0; i--)
            {
                if (s_NonStreaming[i].Texture == null || !s_NonStreaming[i].Texture.TryGetTarget(out var t) || t == null || t.m_Destroyed)
                    RemoveNonStreamingAt(i);
            }
        }

        internal static void OnTextureMipmapLimitChanged(Texture2D tex)
        {
            if (!Compat.MipmapStreamingMeasured || !s_TexturesAdded || tex == null || tex.m_Destroyed) return;
            int idx = tex.m_StreamingIndex;
            if (tex.m_StreamingKind == TrackingKind.NonStreaming && idx >= 0 && idx < s_NonStreamingCount)
            {
                ulong oldBytes = s_NonStreaming[idx].MemoryBytes;
                ulong newBytes = ComputeNonStreamingSize(tex);
                s_NonStreaming[idx].MemoryBytes = newBytes;
                s_NonStreamingTextureMemory = s_NonStreamingTextureMemory >= oldBytes
                    ? s_NonStreamingTextureMemory - oldBytes + newBytes
                    : newBytes;
                s_UpdateMemoryStats = true;
            }
            else if (tex.m_StreamingKind == TrackingKind.Streaming && idx >= 0 && idx < s_StreamingCount)
            {
                int limit = Math.Clamp(tex.activeMipmapLimit, 0, Math.Max(0, tex.mipmapCount - 1));
                s_Streaming[idx].ActiveMipmapLimit = limit;
                if (!IsTrackingActive)
                {
                    s_Streaming[idx].LoadedMipLevel = limit;
                    s_Streaming[idx].LoadingMipLevel = limit;
                    tex.m_LoadedMipmapLevel = limit;
                }
                s_UpdateMemoryStats = true;
            }
        }

        internal static void OnAllMipmapLimitsChanged()
        {
            if (!Compat.MipmapStreamingMeasured || !s_TexturesAdded) return;
            ulong nonStreamingSum = 0UL;
            for (int i = s_NonStreamingCount - 1; i >= 0; i--)
            {
                if (s_NonStreaming[i].Texture == null || !s_NonStreaming[i].Texture.TryGetTarget(out var tex) || tex == null || tex.m_Destroyed)
                {
                    RemoveNonStreamingAt(i);
                    continue;
                }
                ulong bytes = ComputeNonStreamingSize(tex);
                s_NonStreaming[i].MemoryBytes = bytes;
                nonStreamingSum += bytes;
            }
            s_NonStreamingTextureMemory = nonStreamingSum;

            for (int i = s_StreamingCount - 1; i >= 0; i--)
            {
                if (s_Streaming[i].Texture == null || !s_Streaming[i].Texture.TryGetTarget(out var tex) || tex == null || tex.m_Destroyed)
                {
                    RemoveStreamingAt(i);
                    continue;
                }
                int limit = Math.Clamp(tex.activeMipmapLimit, 0, Math.Max(0, tex.mipmapCount - 1));
                s_Streaming[i].ActiveMipmapLimit = limit;
                if (!IsTrackingActive)
                {
                    s_Streaming[i].LoadedMipLevel = limit;
                    s_Streaming[i].LoadingMipLevel = limit;
                    tex.m_LoadedMipmapLevel = limit;
                }
            }
            s_UpdateMemoryStats = true;
        }

        internal static void SyncRequestedMipLevel(Texture2D tex, int requested)
        {
            if (!Compat.MipmapStreamingMeasured || !s_TexturesAdded || tex == null) return;
            if (tex.m_StreamingKind == TrackingKind.Streaming && tex.m_StreamingIndex >= 0 && tex.m_StreamingIndex < s_StreamingCount)
                s_Streaming[tex.m_StreamingIndex].RequestedMipLevel = requested;
        }

        internal static void SyncMinimumMipLevel(Texture2D tex, int minimum)
        {
            if (!Compat.MipmapStreamingMeasured || !s_TexturesAdded || tex == null) return;
            if (tex.m_StreamingKind == TrackingKind.Streaming && tex.m_StreamingIndex >= 0 && tex.m_StreamingIndex < s_StreamingCount)
                s_Streaming[tex.m_StreamingIndex].MinimumMipLevel = minimum;
        }

        internal static void SyncLoadAllMips(Texture2D tex, bool loadAll)
        {
            if (!Compat.MipmapStreamingMeasured || !s_TexturesAdded || tex == null) return;
            if (tex.m_StreamingKind == TrackingKind.Streaming && tex.m_StreamingIndex >= 0 && tex.m_StreamingIndex < s_StreamingCount)
                s_Streaming[tex.m_StreamingIndex].LoadAllMips = loadAll;
        }

        // ------------------------------------------------------------------ Quality & Texture settings

        internal static void SetFeatureEnabled(bool enabled)
        {
            if (!Compat.MipmapStreamingMeasured) return;
            if (s_FeatureEnabled == enabled) return;
            s_FeatureEnabled = enabled;
            RescanTextureData();
            if (enabled)
            {
                s_TexturesAdded = true;
            }
            else
            {
                ResetDesiredMipLevelsToLargest();
                s_LoadLargestMipLevels = true;
                s_UpdateMemoryStats = true;
            }
        }

        internal static void SetMemoryBudget(float budgetMegabytes)
        {
            ulong bytes = ComputeBudgetBytes(budgetMegabytes);
            bool wasZero = s_BudgetBytes == 0UL;
            s_BudgetBytes = bytes;
            if (!Compat.MipmapStreamingMeasured || !s_TexturesAdded) return;
            if (bytes == 0UL && !wasZero)
            {
                s_HasResults = false;
                s_LastFrameCount = 0;
                s_LoadLargestMipLevels = true;
                s_UpdateMemoryStats = true;
            }
            else if (bytes > 0UL && wasZero && s_FeatureEnabled)
            {
                RescanTextureData();
            }
        }

        internal static void SetMaxLevelReduction(int reduction)
        {
            if (!Compat.MipmapStreamingMeasured || !s_TexturesAdded) return;
            s_BatchInProgress = false;
        }

        internal static void SetForceLoadAll(bool forceLoadAll)
        {
            if (s_ForceLoadAll == forceLoadAll) return;
            s_ForceLoadAll = forceLoadAll;
            if (!Compat.MipmapStreamingMeasured || !s_TexturesAdded) return;
            if (forceLoadAll)
            {
                s_HasResults = false;
                s_LastFrameCount = 0;
                s_LoadLargestMipLevels = true;
                s_UpdateMemoryStats = true;
            }
            else if (s_FeatureEnabled && s_BudgetBytes > 0UL)
            {
                RescanTextureData();
            }
        }

        internal static void SetDiscardUnusedMips(bool discard) => s_DiscardUnusedMips = discard;

        static void RescanTextureData()
        {
            ClearRenderers();
            s_HasResults = false;
            s_LastFrameCount = 0;
            s_BatchInProgress = false;
            s_CurrentTextureMemory = ulong.MaxValue;
            EnsureTexturesAdded();
            if (s_FeatureEnabled)
                AddAllSceneRenderers();
        }

        static void ResetDesiredMipLevelsToLargest()
        {
            s_HasResults = false;
            s_LastFrameCount = 0;
            s_BatchInProgress = false;
        }

        // ------------------------------------------------------------------ Renderers

        static void ClearRenderers()
        {
            for (int i = 0; i < s_RendererCount; i++)
            {
                if (s_Renderers[i].Renderer != null && s_Renderers[i].Renderer.TryGetTarget(out var r) && r != null)
                    r.m_StreamingRendererIndex = -1;
                s_Renderers[i].Renderer = null;
                s_Renderers[i].TextureCount = 0;
                s_Renderers[i].Active = false;
            }
            s_RendererCount = 0;
            s_RendererBatchCursor = 0;
        }

        static void AddAllSceneRenderers()
        {
            foreach (var renderer in RenderRegistry.Renderers)
            {
                if (renderer == null || renderer.m_Destroyed || renderer.IsPersistentAsset) continue;
                AddRendererInternal(renderer);
            }
        }

        internal static void AddRenderer(Renderer renderer)
        {
            if (!Compat.MipmapStreamingMeasured || !s_FeatureEnabled || !s_TexturesAdded) return;
            if (renderer == null || renderer.m_Destroyed || renderer.IsPersistentAsset) return;
            AddRendererInternal(renderer);
        }

        static void AddRendererInternal(Renderer renderer)
        {
            if (renderer.m_StreamingRendererIndex >= 0) return;
            int idx = s_RendererCount;
            EnsureRendererCapacity(idx + 1);
            var existingArray = s_Renderers[idx].Textures;
            s_Renderers[idx] = new StreamingRendererEntry
            {
                Renderer = new WeakReference<Renderer>(renderer),
                Textures = existingArray,
                TextureCount = 0,
                Active = false,
            };
            s_RendererCount = idx + 1;
            renderer.m_StreamingRendererIndex = idx;
            UpdateSingleRenderer(ref s_Renderers[idx], renderer);
        }

        internal static void RemoveRenderer(Renderer renderer)
        {
            if (renderer == null) return;
            int idx = renderer.m_StreamingRendererIndex;
            if (idx < 0 || idx >= s_RendererCount) return;
            RemoveRendererAt(idx);
            renderer.m_StreamingRendererIndex = -1;
        }

        static void RemoveRendererAt(int idx)
        {
            int last = s_RendererCount - 1;
            if (idx != last)
            {
                var movedTextures = s_Renderers[idx].Textures;
                s_Renderers[idx] = s_Renderers[last];
                s_Renderers[last].Textures = movedTextures;
                if (s_Renderers[idx].Renderer != null && s_Renderers[idx].Renderer.TryGetTarget(out var moved) && moved != null)
                    moved.m_StreamingRendererIndex = idx;
            }
            s_Renderers[last].Renderer = null;
            s_Renderers[last].TextureCount = 0;
            s_Renderers[last].Active = false;
            s_RendererCount = last;
            if (s_BatchInProgress && idx < s_RendererBatchCursor) s_BatchInProgress = false;
            if (s_RendererBatchCursor >= s_RendererCount) s_RendererBatchCursor = 0;
        }

        static void UpdateSingleRenderer(ref StreamingRendererEntry entry, Renderer renderer)
        {
            entry.TextureCount = 0;
            var go = renderer.m_GameObject;
            if (renderer.m_Destroyed || !renderer.m_Enabled || go == null || !go.ActiveInHierarchyNoThrow)
            {
                entry.Active = false;
                return;
            }

            Bounds worldBounds = renderer.bounds;
            entry.BoundsMin = worldBounds.min;
            entry.BoundsMax = worldBounds.max;

            Matrix4x4 m = renderer.RenderMatrix;
            float s0 = m.m00 * m.m00 + m.m10 * m.m10 + m.m20 * m.m20;
            float s1 = m.m01 * m.m01 + m.m11 * m.m11 + m.m21 * m.m21;
            float s2 = m.m02 * m.m02 + m.m12 * m.m12 + m.m22 * m.m22;
            float maxAreaSq = MathF.Max(s0 * s1, MathF.Max(s0 * s2, s1 * s2));
            entry.Scale = maxAreaSq > 0f && float.IsFinite(maxAreaSq) ? MathF.Sqrt(maxAreaSq) : 1f;

            Mesh mesh = renderer.StreamingMesh;
            float uv0 = mesh != null ? mesh.GetUVDistributionMetric(0) : 1f;
            if (!float.IsFinite(uv0) || uv0 < MinValidArea) uv0 = 1f;

            var materials = renderer.m_Materials;
            if (materials != null)
            {
                for (int i = 0; i < materials.Length; i++)
                {
                    var mat = materials[i];
                    if (mat == null || mat.m_Destroyed) continue;
                    mat.Inherit();
                    foreach (var pair in mat.m_Textures)
                    {
                        var slot = pair.Value;
                        if (slot == null) continue;
                        if (slot.Texture is Texture2D tex && !tex.m_Destroyed
                            && tex.m_StreamingKind == TrackingKind.Streaming && tex.m_StreamingIndex >= 0)
                        {
                            float tilingArea = MathF.Abs(slot.Scale.x * slot.Scale.y);
                            if (!float.IsFinite(tilingArea) || tilingArea < MinValidArea) tilingArea = 1f;
                            AddRendererTextureRef(ref entry, tex.m_StreamingIndex, uv0 / tilingArea);
                        }
                    }
                }
            }

            if (renderer is SpriteRenderer sr)
            {
                var sprite = sr.sprite;
                if (sprite != null && sprite.texture is Texture2D st && !st.m_Destroyed
                    && st.m_StreamingKind == TrackingKind.Streaming && st.m_StreamingIndex >= 0)
                {
                    AddRendererTextureRef(ref entry, st.m_StreamingIndex, 1f);
                }
            }

            int lmIndex = renderer.lightmapIndex;
            if (lmIndex >= 0)
            {
                var lm = LightmapSettings.GetLightmapNoAlloc(lmIndex);
                if (lm != null)
                {
                    float uvLm = mesh != null ? mesh.GetUVDistributionMetric(1) : 0f;
                    if (!float.IsFinite(uvLm) || uvLm < MinValidArea) uvLm = uv0;
                    var lmScale = renderer.lightmapScaleOffset;
                    float lmTiling = MathF.Abs(lmScale.x * lmScale.y);
                    if (!float.IsFinite(lmTiling) || lmTiling < MinValidArea) lmTiling = 1f;
                    float lmUvArea = uvLm / lmTiling;
                    TryAddLightmapTexture(ref entry, lm.lightmapColor, lmUvArea);
                    TryAddLightmapTexture(ref entry, lm.lightmapDir, lmUvArea);
                    TryAddLightmapTexture(ref entry, lm.shadowMask, lmUvArea);
                }
            }

            entry.Active = entry.TextureCount > 0;
        }

        static void TryAddLightmapTexture(ref StreamingRendererEntry entry, Texture2D tex, float uvAreaPerUnit)
        {
            if (tex != null && !tex.m_Destroyed && tex.m_StreamingKind == TrackingKind.Streaming && tex.m_StreamingIndex >= 0)
                AddRendererTextureRef(ref entry, tex.m_StreamingIndex, uvAreaPerUnit);
        }

        static void AddRendererTextureRef(ref StreamingRendererEntry entry, int streamingIndex, float uvAreaPerUnit)
        {
            if (entry.Textures == null)
                entry.Textures = new StreamingTextureRef[4];
            else if (entry.TextureCount >= entry.Textures.Length)
                Array.Resize(ref entry.Textures, entry.Textures.Length * 2);
            entry.Textures[entry.TextureCount++] = new StreamingTextureRef
            {
                StreamingIndex = streamingIndex,
                UvAreaPerUnit = uvAreaPerUnit,
            };
        }

        // ------------------------------------------------------------------ Cameras

        internal static void ClearVirtualCameras() => s_VirtualCameras.Clear();

        internal static void AddCamera(Camera cam, float bias)
        {
            if (cam == null || cam.m_Destroyed) return;
            Rect px = cam.pixelRect;
            float pixelHeight = px.height;
            if (pixelHeight <= 0f) return;
            float aspect = cam.aspect;
            if (!float.IsFinite(aspect) || aspect <= 0f) aspect = 1f;
            s_VirtualCameras.Add(new CameraParams
            {
                Position = cam.transform.position,
                Fov = cam.fieldOfView,
                PixelHeight = pixelHeight,
                Aspect = aspect,
                Bias = bias,
                Orthographic = cam.orthographic,
                OrthographicSize = cam.orthographicSize,
            });
        }

        // ------------------------------------------------------------------ Per-frame update

        internal static void Update()
        {
            if (!Compat.MipmapStreamingMeasured) return;
            if (!s_TexturesAdded) return;

            PruneDeadTextures();

            if (!IsTrackingActive)
            {
                if (s_LoadLargestMipLevels)
                {
                    LoadLargestMipLevels();
                    s_LoadLargestMipLevels = false;
                }
                if (s_UpdateMemoryStats)
                {
                    UpdateMemoryStatsForLargestMipLevels();
                    s_UpdateMemoryStats = false;
                }
                return;
            }

            int maxReduction = ClampMaxLevelReduction(QualitySettings.streamingMipmapsMaxLevelReduction);
            int streamingCount = s_StreamingCount;

            if (s_BatchCalculated.Length < streamingCount)
            {
                int next = Math.Max(16, streamingCount);
                s_BatchCalculated = new int[next];
                s_BatchMinSqrDist = new float[next];
                s_BatchInProgress = false;
            }
            if (s_DesiredWork.Length < streamingCount)
            {
                int next = Math.Max(16, streamingCount);
                s_DesiredWork = new int[next];
                s_TargetWork = new int[next];
                s_PriorityWork = new PriorityEntry[next];
            }

            if (!s_BatchInProgress)
            {
                for (int i = 0; i < streamingCount; i++)
                {
                    s_BatchCalculated[i] = maxReduction;
                    s_BatchMinSqrDist[i] = float.MaxValue;
                }
                s_RendererBatchCursor = 0;
                s_BatchInProgress = true;
            }

            int configuredBatch = QualitySettings.streamingMipmapsRenderersPerFrame;
            int batchSize = configuredBatch <= 0 ? s_RendererCount : Math.Min(configuredBatch, s_RendererCount);
            int end = Math.Min(s_RendererBatchCursor + batchSize, s_RendererCount);

            // Refresh renderer state and evaluate cameras for this batch.
            for (int r = s_RendererBatchCursor; r < end; )
            {
                if (s_Renderers[r].Renderer == null || !s_Renderers[r].Renderer.TryGetTarget(out var renderer) || renderer == null || renderer.m_Destroyed)
                {
                    RemoveRendererAt(r);
                    end = Math.Min(end, s_RendererCount);
                    continue;
                }
                UpdateSingleRenderer(ref s_Renderers[r], renderer);
                if (s_Renderers[r].Active)
                    EvaluateRendererAgainstCameras(ref s_Renderers[r], maxReduction);
                r++;
            }

            s_RendererBatchCursor = end;
            if (s_RendererBatchCursor < s_RendererCount)
                return;

            // Completed a full renderer pass: combine desired levels, enforce budget, publish stats.
            s_BatchInProgress = false;
            s_RendererBatchCursor = 0;

            if (s_LastFrameLevels.Length < streamingCount)
                s_LastFrameLevels = new LastFrameMipLevels[Math.Max(16, streamingCount)];

            ulong totalMemory = s_NonStreamingTextureMemory;
            ulong desiredMemory = s_NonStreamingTextureMemory;

            for (int i = 0; i < streamingCount; i++)
            {
                ref var entry = ref s_Streaming[i];
                int calc = s_BatchCalculated[i];
                int desired;
                if (entry.LoadAllMips)
                    desired = entry.ActiveMipmapLimit;
                else if (entry.RequestedMipLevel >= 0)
                    desired = Math.Min(entry.RequestedMipLevel, maxReduction);
                else
                    desired = Math.Min(calc, entry.MinimumMipLevel);
                desired = Math.Max(desired, entry.ActiveMipmapLimit);

                s_LastFrameLevels[i] = new LastFrameMipLevels { Calculated = calc, Desired = desired };
                s_DesiredWork[i] = desired;
                s_TargetWork[i] = desired;

                totalMemory += entry.MipSizeAt(0);
                desiredMemory += entry.MipSizeAt(desired);

                uint prioBucket = (uint)(127 - Math.Clamp(entry.Priority, -128, 127));
                float clampedDist = float.IsFinite(s_BatchMinSqrDist[i])
                    ? Math.Clamp(s_BatchMinSqrDist[i], 0f, MaxEncodedSqrDistance)
                    : MaxEncodedSqrDistance;
                uint distKey = ((uint)clampedDist) & 0xFFFFFFu;
                s_PriorityWork[i] = new PriorityEntry
                {
                    Index = i,
                    SortKey = (prioBucket << 24) | distKey,
                };
            }
            s_LastFrameCount = streamingCount;

            if (streamingCount > 1)
                Array.Sort(s_PriorityWork, 0, streamingCount, PriorityKeyComparer.Instance);

            ulong targetMemory = desiredMemory;
            if (!s_DiscardUnusedMips && desiredMemory <= s_BudgetBytes)
                RetainExistingMips(streamingCount, ref targetMemory);
            else if (targetMemory > s_BudgetBytes)
                ReduceToBudget(streamingCount, maxReduction, ref targetMemory);

            ulong currentMemory = s_NonStreamingTextureMemory;
            for (int i = 0; i < streamingCount; i++)
            {
                ref var entry = ref s_Streaming[i];
                int targetLoaded = Math.Clamp(s_TargetWork[i], entry.ActiveMipmapLimit, Math.Max(0, entry.MipCount - 1));
                if (entry.LoadedMipLevel != targetLoaded)
                {
                    entry.LoadedMipLevel = targetLoaded;
                    entry.LoadingMipLevel = targetLoaded;
                    s_UploadCount++;
                    if (entry.Texture != null && entry.Texture.TryGetTarget(out var tex) && tex != null)
                        tex.m_LoadedMipmapLevel = targetLoaded;
                }
                currentMemory += entry.MipSizeAt(Math.Max(0, entry.LoadedMipLevel));
            }

            s_TotalTextureMemory = totalMemory;
            s_DesiredTextureMemory = desiredMemory;
            s_TargetTextureMemory = targetMemory;
            s_CurrentTextureMemory = currentMemory;
            s_HasResults = true;
            s_UpdateMemoryStats = false;
        }

        static void EvaluateRendererAgainstCameras(ref StreamingRendererEntry renderer, int maxReduction)
        {
            int camCount = s_VirtualCameras.Count;
            if (camCount == 0) return;

            int texCount = renderer.TextureCount;
            var texRefs = renderer.Textures;
            for (int c = 0; c < camCount; c++)
            {
                var cam = s_VirtualCameras[c];
                float cameraFactor;
                float sqrDist;
                if (cam.Orthographic)
                {
                    float worldHeight = MathF.Max(2f * MathF.Abs(cam.OrthographicSize), MinValidArea);
                    float scale = cam.PixelHeight / worldHeight;
                    cameraFactor = scale * scale;
                    if (cam.Aspect > 1f) cameraFactor *= cam.Aspect;
                    sqrDist = 1f;
                }
                else
                {
                    float halfFovRad = Math.Clamp(cam.Fov, 1e-4f, 179.9f) * (MathF.PI / 360f);
                    float tanHalfFov = MathF.Max(MathF.Tan(halfFovRad), MinValidArea);
                    float invScale = (cam.PixelHeight * 0.5f) / tanHalfFov;
                    cameraFactor = invScale * invScale;
                    if (cam.Aspect > 1f) cameraFactor *= cam.Aspect;
                    sqrDist = SqrDistancePointToBounds(cam.Position, renderer.BoundsMin, renderer.BoundsMax);
                }

                if (!float.IsFinite(cameraFactor) || cameraFactor < MinValidArea) continue;

                for (int t = 0; t < texCount; t++)
                {
                    var tref = texRefs[t];
                    int sIdx = tref.StreamingIndex;
                    if ((uint)sIdx >= (uint)s_StreamingCount) continue;

                    int mip;
                    if (!cam.Orthographic && sqrDist < MinValidArea)
                    {
                        mip = Math.Clamp((int)MathF.Floor(cam.Bias), 0, maxReduction);
                    }
                    else
                    {
                        float uvArea = tref.UvAreaPerUnit * renderer.Scale;
                        if (!float.IsFinite(uvArea) || uvArea < MinValidArea) uvArea = 1f;
                        ref var texEntry = ref s_Streaming[sIdx];
                        float texelCount = (float)texEntry.Width * texEntry.Height;
                        float ratio = (texelCount * sqrDist) / (uvArea * cameraFactor);
                        if (!float.IsFinite(ratio) || ratio <= 0f)
                            mip = 0;
                        else
                        {
                            float raw = 0.5f * MathF.Log2(ratio) + cam.Bias;
                            mip = Math.Clamp((int)MathF.Floor(raw), 0, maxReduction);
                        }
                    }

                    if (mip < s_BatchCalculated[sIdx]) s_BatchCalculated[sIdx] = mip;
                    if (sqrDist < s_BatchMinSqrDist[sIdx]) s_BatchMinSqrDist[sIdx] = sqrDist;
                }
            }
        }

        static float SqrDistancePointToBounds(Vector3 p, Vector3 min, Vector3 max)
        {
            float dx = p.x < min.x ? min.x - p.x : (p.x > max.x ? p.x - max.x : 0f);
            float dy = p.y < min.y ? min.y - p.y : (p.y > max.y ? p.y - max.y : 0f);
            float dz = p.z < min.z ? min.z - p.z : (p.z > max.z ? p.z - max.z : 0f);
            return dx * dx + dy * dy + dz * dz;
        }

        static void RetainExistingMips(int streamingCount, ref ulong targetMemory)
        {
            for (int p = 0; p < streamingCount; p++)
            {
                int idx = s_PriorityWork[p].Index;
                ref var entry = ref s_Streaming[idx];
                int loaded = Math.Max(entry.LoadedMipLevel, entry.ActiveMipmapLimit);
                int target = s_TargetWork[idx];
                if (loaded >= 0 && target > loaded)
                {
                    ulong oldSize = entry.MipSizeAt(target);
                    ulong loadedSize = entry.MipSizeAt(loaded);
                    ulong delta = loadedSize >= oldSize ? loadedSize - oldSize : 0UL;
                    if (delta == 0UL || targetMemory + delta <= s_BudgetBytes)
                    {
                        s_TargetWork[idx] = loaded;
                        targetMemory = targetMemory >= oldSize ? targetMemory - oldSize + loadedSize : loadedSize;
                    }
                }
            }
        }

        static void ReduceToBudget(int streamingCount, int maxReduction, ref ulong targetMemory)
        {
            // s_PriorityWork is sorted ascending by (127 - priority, sqrDistance).
            // Walk priority tiers from lowest priority (largest bucket) to highest; within each
            // tier, reduce farthest-first one mip level at a time until within budget.
            int tierEnd = streamingCount - 1;
            while (tierEnd >= 0 && targetMemory > s_BudgetBytes)
            {
                uint tierBucket = s_PriorityWork[tierEnd].SortKey >> 24;
                int tierStart = tierEnd;
                while (tierStart > 0 && (s_PriorityWork[tierStart - 1].SortKey >> 24) == tierBucket)
                    tierStart--;

                for (int step = 0; step < MaxTrackedMipSlot && targetMemory > s_BudgetBytes; step++)
                {
                    bool reducedAny = false;
                    for (int p = tierEnd; p >= tierStart && targetMemory > s_BudgetBytes; p--)
                    {
                        int idx = s_PriorityWork[p].Index;
                        ref var entry = ref s_Streaming[idx];
                        if (entry.LoadAllMips) continue;
                        int maxAllowed = Math.Min(maxReduction, Math.Max(0, entry.MipCount - 1));
                        int cur = s_TargetWork[idx];
                        if (cur >= maxAllowed) continue;
                        int next = cur + 1;
                        ulong oldSize = entry.MipSizeAt(cur);
                        ulong newSize = entry.MipSizeAt(next);
                        s_TargetWork[idx] = next;
                        if (oldSize > newSize)
                        {
                            ulong saved = oldSize - newSize;
                            targetMemory = targetMemory > saved ? targetMemory - saved : 0UL;
                        }
                        reducedAny = true;
                    }
                    if (!reducedAny) break;
                }

                tierEnd = tierStart - 1;
            }
        }

        static void LoadLargestMipLevels()
        {
            for (int i = 0; i < s_StreamingCount; i++)
            {
                ref var entry = ref s_Streaming[i];
                int largest = Math.Clamp(entry.ActiveMipmapLimit, 0, Math.Max(0, entry.MipCount - 1));
                if (entry.LoadedMipLevel != largest)
                {
                    entry.LoadedMipLevel = largest;
                    entry.LoadingMipLevel = largest;
                    s_UploadCount++;
                    if (entry.Texture != null && entry.Texture.TryGetTarget(out var tex) && tex != null)
                        tex.m_LoadedMipmapLevel = largest;
                }
            }
        }

        static void UpdateMemoryStatsForLargestMipLevels()
        {
            ulong total = s_NonStreamingTextureMemory;
            for (int i = 0; i < s_StreamingCount; i++)
                total += s_Streaming[i].MipSizeAt(0);
            s_TotalTextureMemory = total;
            s_DesiredTextureMemory = total;
            s_TargetTextureMemory = total;
        }

        // ------------------------------------------------------------------ Per-texture queries

        internal static int GetCalculatedMipmapLevel(Texture2D tex)
        {
            if (tex == null || tex.m_Destroyed) return -1;
            if (!s_FeatureEnabled || !s_HasResults || !IsTrackingActive) return -1;
            if (tex.m_StreamingKind != TrackingKind.Streaming) return -1;
            int idx = tex.m_StreamingIndex;
            if (idx < 0 || idx >= s_LastFrameCount) return -1;
            return s_LastFrameLevels[idx].Calculated;
        }

        internal static int GetDesiredMipmapLevel(Texture2D tex)
        {
            if (tex == null || tex.m_Destroyed) return -1;
            if (!s_FeatureEnabled || !s_HasResults || !IsTrackingActive) return -1;
            if (tex.m_StreamingKind != TrackingKind.Streaming) return -1;
            int idx = tex.m_StreamingIndex;
            if (idx < 0 || idx >= s_LastFrameCount) return -1;
            return s_LastFrameLevels[idx].Desired;
        }

        internal static int GetLoadedMipmapLevel(Texture2D tex)
        {
            if (tex == null || tex.m_Destroyed) return 0;
            if (tex.m_StreamingKind == TrackingKind.Streaming && tex.m_StreamingIndex >= 0 && tex.m_StreamingIndex < s_StreamingCount)
                return s_Streaming[tex.m_StreamingIndex].LoadedMipLevel;
            return tex.m_LoadedMipmapLevel;
        }

        internal static int GetLoadingMipmapLevel(Texture2D tex)
        {
            if (tex == null || tex.m_Destroyed) return 0;
            if (tex.m_StreamingKind == TrackingKind.Streaming && tex.m_StreamingIndex >= 0 && tex.m_StreamingIndex < s_StreamingCount)
                return s_Streaming[tex.m_StreamingIndex].LoadingMipLevel;
            return tex.m_LoadedMipmapLevel;
        }

        // ------------------------------------------------------------------ Global counters & memory totals

        internal static ulong GetTotalTextureMemory()
        {
            EnsureTexturesAdded();
            return s_TotalTextureMemory;
        }

        internal static ulong GetDesiredTextureMemory()
        {
            EnsureTexturesAdded();
            return s_DesiredTextureMemory;
        }

        internal static ulong GetTargetTextureMemory()
        {
            EnsureTexturesAdded();
            return s_TargetTextureMemory;
        }

        internal static ulong GetCurrentTextureMemory()
        {
            if (IsTrackingActive && s_CurrentTextureMemory != ulong.MaxValue)
                return s_CurrentTextureMemory;
            EnsureTexturesAdded();
            PruneDeadTextures();
            ulong total = s_NonStreamingTextureMemory;
            for (int i = 0; i < s_StreamingCount; i++)
                total += s_Streaming[i].MipSizeAt(Math.Max(0, s_Streaming[i].LoadedMipLevel));
            return total;
        }

        internal static ulong GetNonStreamingTextureMemory()
        {
            EnsureTexturesAdded();
            PruneDeadTextures();
            return s_NonStreamingTextureMemory;
        }

        internal static ulong GetStreamingTextureCount()
        {
            EnsureTexturesAdded();
            PruneDeadTextures();
            return (ulong)s_StreamingCount;
        }

        internal static ulong GetNonStreamingTextureCount()
        {
            EnsureTexturesAdded();
            PruneDeadTextures();
            return (ulong)s_NonStreamingCount;
        }

        internal static ulong GetStreamingRendererCount() => s_FeatureEnabled ? (ulong)s_RendererCount : 0UL;

        internal static ulong GetStreamingMipmapUploadCount() => s_UploadCount;

        internal static ulong GetStreamingTextureLoadingCount() => 0UL;

        internal static ulong GetStreamingTexturePendingLoadCount() => 0UL;

        /// <summary>Resets manager state for isolated unit tests.</summary>
        internal static void ResetForTest()
        {
            ClearRenderers();
            for (int i = 0; i < s_StreamingCount; i++)
            {
                if (s_Streaming[i].Texture != null && s_Streaming[i].Texture.TryGetTarget(out var t) && t != null)
                {
                    t.m_StreamingIndex = -1;
                    t.m_StreamingKind = TrackingKind.None;
                }
                s_Streaming[i] = default;
            }
            for (int i = 0; i < s_NonStreamingCount; i++)
            {
                if (s_NonStreaming[i].Texture != null && s_NonStreaming[i].Texture.TryGetTarget(out var t) && t != null)
                {
                    t.m_StreamingIndex = -1;
                    t.m_StreamingKind = TrackingKind.None;
                }
                s_NonStreaming[i] = default;
            }
            s_StreamingCount = 0;
            s_NonStreamingCount = 0;
            s_LastFrameCount = 0;
            s_VirtualCameras.Clear();
            s_TexturesAdded = false;
            s_FeatureEnabled = QualitySettings.streamingMipmapsActive;
            s_UpdateMemoryStats = true;
            s_LoadLargestMipLevels = false;
            s_HasResults = false;
            s_BatchInProgress = false;
            s_BudgetBytes = ComputeBudgetBytes(QualitySettings.streamingMipmapsMemoryBudget);
            s_ForceLoadAll = Texture.streamingTextureForceLoadAll;
            s_DiscardUnusedMips = Texture.streamingTextureDiscardUnusedMips;
            s_TotalTextureMemory = 0UL;
            s_DesiredTextureMemory = 0UL;
            s_TargetTextureMemory = 0UL;
            s_CurrentTextureMemory = ulong.MaxValue;
            s_NonStreamingTextureMemory = 0UL;
            s_UploadCount = 0UL;
            StreamingManager.ResetForTest();
        }
    }
}

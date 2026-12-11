using System;
using System.Collections.Generic;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Unbound.Runtime;

namespace UnityEngine
{
    public enum SkinQuality
    {
        Auto = 0,
        Bone1 = 1,
        Bone2 = 2,
        Bone4 = 4,
    }

    /// <summary>
    /// A mesh deformed by blend shapes and bones: the shapes' deltas at the renderer's weights, then
    /// linear blend skinning, on the CPU once a frame however many cameras draw it. Each vertex
    /// moves by its bones' current world matrices times their bind poses, weighted (up to the
    /// quality's bone count); the result is drawn in world space. A mesh without bone weights draws
    /// like a MeshRenderer's (with its shapes).
    /// </summary>
    [ClassId(137)]
    public partial class SkinnedMeshRenderer : Renderer
    {
        internal Mesh m_Mesh;
        internal Transform[] m_Bones = Array.Empty<Transform>();
        internal Transform m_RootBone;
        internal SkinQuality m_Quality;
        internal bool m_UpdateWhenOffscreen;
        internal bool m_SkinnedMotionVectors = true;
        internal readonly List<float> m_BlendShapeWeights = new List<float>();

        Bounds m_LocalBounds;
        bool m_HasLocalBounds, m_ExactLocalBounds, m_AuthoredLocalBounds;
        /// <summary>Read from a scene, prefab or model (or cloned from one), not created at runtime.</summary>
        bool m_Deserialized;
        Bounds? m_CullingBounds;
        Mesh m_RigidSource;
        Vector3[] m_RigidVertices;
        BoneWeight[] m_RigidWeights;
        int m_RigidBindposeVersion;
        int m_RigidPositionsVersion;
        Bounds m_RigidBoneBounds;
        bool m_Rigid;

        internal Mesh m_Skinned;
        /// <summary>The skinning pass <see cref="m_Skinned"/> holds (<see cref="SkinPass"/>; -1:
        /// none, or to be redone).</summary>
        int m_SkinnedEpoch = -1;
        Mesh m_SkinnedSource;
        /// <summary>The skinning before <see cref="m_Skinned"/>'s while its buffers alternate
        /// (<see cref="GetPreviousVertexBuffer"/>), with its own arrays; valid in
        /// <see cref="m_PreviousEpoch"/>'s pass only.</summary>
        internal Mesh m_SkinnedPrevious;
        Vector3[] m_PreviousPositions, m_PreviousNormals;
        Vector4[] m_PreviousTangents;
        int m_PreviousEpoch = -1;
        /// <summary>The skinning pass in which a camera drew this renderer's motion vectors.</summary>
        internal int m_MotionEpoch = -1;
        /// <summary>The skinning pass the renderer was created in: none has skinned it yet.</summary>
        readonly int m_BornEpoch = SkinPass;

        /// <summary>Unity skins once a frame, at PostLateUpdate.UpdateAllSkinnedMeshes: a skin buffer
        /// read and a camera rendered before it in a frame both have the last pass's skin (the Unity
        /// 6000.0.71f1 Editor's, tests/projects/renderapi <c>prevskin.*</c>,
        /// <c>prevskin.force.*</c>). A renderer whose buffer was asked for skins at the pass; another
        /// when it is first drawn after it. A pass is named by its frame: before the frame's
        /// UpdateAllSkinnedMeshes the last frame's pass goes on.</summary>
        internal static int SkinPass => s_SkinPassFrame == Time.s_FrameCount ? Time.s_FrameCount : Time.s_FrameCount - 1;

        /// <summary>The frame whose UpdateAllSkinnedMeshes ran last.</summary>
        static int s_SkinPassFrame = -1;

        static SkinnedMeshRenderer() =>
            PlayerLoopDriver.Register(typeof(UnityEngine.PlayerLoop.PostLateUpdate.UpdateAllSkinnedMeshes), SkinningPass);

        /// <summary>The renderers whose buffers were asked for (each at <see cref="m_BufferUser"/>):
        /// they skin at the pass itself.</summary>
        static readonly List<SkinnedMeshRenderer> s_BufferUsers = new List<SkinnedMeshRenderer>();
        int m_BufferUser = -1;

        internal static void SkinningPass()
        {
            s_SkinPassFrame = Time.s_FrameCount;
            if (SkinningNative.HasBatch && s_BufferUsers.Count >= 2)
            {
                SkinBatchCore(CollectionsMarshal.AsSpan(s_BufferUsers), filterSkinning: true);
                return;
            }
            for (int i = 0; i < s_BufferUsers.Count; i++)
            {
                var r = s_BufferUsers[i];
                if (r.Skinning && !r.ClothSimulating) r.Deform();
            }
        }

        /// <summary>Skins a batch of renderers for the current <see cref="SkinPass"/> in one parallel
        /// native dispatch when native skinning is active, preserving exact per-renderer semantics.</summary>
        internal static void SkinBatch(ReadOnlySpan<SkinnedMeshRenderer> renderers)
        {
            if (renderers.Length == 0) return;
            if (!SkinningNative.HasBatch || renderers.Length == 1)
            {
                for (int i = 0; i < renderers.Length; i++)
                {
                    var r = renderers[i];
                    if (r != null && r.m_Mesh != null) r.Deform();
                }
                return;
            }
            SkinBatchCore(renderers, filterSkinning: false);
        }

        struct PendingSkinBatchItem
        {
            internal SkinnedMeshRenderer Renderer;
            internal Mesh SourceMesh;
            internal Vector3[] Positions;
            internal Vector3[] Normals;
            internal Vector4[] Tangents;
            internal bool Rooted;
            internal bool IsSkinned;
            internal bool ClampWeights;
            internal int MaxBones;
            internal int PrevEpoch;
        }

        [ThreadStatic] static PendingSkinBatchItem[] t_BatchItems;
        [ThreadStatic] static NativeSkinJob[] t_BatchJobs;
        [ThreadStatic] static NativeSkinBounds[] t_BatchBounds;
        [ThreadStatic] static NativeBlendShapeTerm[] t_BatchBlendTerms;

        static unsafe void SkinBatchCore(ReadOnlySpan<SkinnedMeshRenderer> renderers, bool filterSkinning)
        {
            int n = renderers.Length;
            if (t_BatchItems == null || t_BatchItems.Length < n) t_BatchItems = new PendingSkinBatchItem[Math.Max(n, 32)];
            if (t_BatchJobs == null || t_BatchJobs.Length < n) t_BatchJobs = new NativeSkinJob[Math.Max(n, 32)];
            if (t_BatchBounds == null || t_BatchBounds.Length < n) t_BatchBounds = new NativeSkinBounds[Math.Max(n, 32)];
            var items = t_BatchItems;
            var jobs = t_BatchJobs;
            var boundsArr = t_BatchBounds;
            var blendTerms = t_BatchBlendTerms;
            if (blendTerms == null) t_BatchBlendTerms = blendTerms = new NativeBlendShapeTerm[32];
            int totalBlendTerms = 0;

            var pins = SkinningNative.EnsurePins(Math.Max(n * 12, 64));
            int pinCount = 0;
            int jobCount = 0;
            int pass = SkinPass;
            bool batchExecuted = false;

            try
            {
                var boundsPtr = SkinningNative.PinArray(boundsArr, ref pins, ref pinCount);
                for (int i = 0; i < n; i++)
                {
                    var r = renderers[i];
                    if (r == null || r.m_Mesh == null) continue;
                    if (filterSkinning && (!r.Skinning || r.ClothSimulating)) continue;
                    if (r.m_Skinned != null && r.m_SkinnedEpoch == pass && r.m_SkinnedSource == r.m_Mesh) continue;

                    int prevEpoch = r.m_SkinnedEpoch;
                    r.PreparePassTransition();
                    bool rooted = r.m_GraphicsOutputRequested;
                    if (!r.PrepareSkinPass(rooted, out var mesh, out bool isSkinned, out bool clampWeights, out int maxBones))
                    {
                        r.m_SkinnedEpoch = pass;
                        continue;
                    }

                    // Mark epoch now to deduplicate repeated entries of the same renderer in `renderers`;
                    // rolled back below if batch preparation throws or `TrySkinBatch` does not execute.
                    r.m_SkinnedEpoch = pass;

                    var blendWeights = CollectionsMarshal.AsSpan(r.m_BlendShapeWeights);
                    var srcPositions = mesh.m_Vertices;
                    int vertCount = srcPositions.Length;
                    var srcNormals = mesh.m_Normals != null && mesh.m_Normals.Length == vertCount ? mesh.m_Normals : null;
                    var srcTangents = mesh.m_Tangents != null && mesh.m_Tangents.Length == vertCount ? mesh.m_Tangents : null;
                    var positions = EnsureBuffer(ref r.m_DeformedPositions, vertCount);
                    var normals = srcNormals != null ? EnsureBuffer(ref r.m_DeformedNormals, vertCount) : null;
                    var tangents = srcTangents != null ? EnsureBuffer(ref r.m_DeformedTangents, vertCount) : null;

                    ManagedBlendShapeTerm[] managedTerms = null;
                    int termCount = mesh.blendShapeCount > 0
                        ? mesh.ResolveBlendShapeTerms(blendWeights, vertCount, clampWeights, ref managedTerms)
                        : 0;
                    int termOffset = totalBlendTerms;
                    if (termCount > 0)
                    {
                        if (totalBlendTerms + termCount > blendTerms.Length)
                        {
                            Array.Resize(ref blendTerms, Math.Max(totalBlendTerms + termCount, blendTerms.Length * 2));
                            t_BatchBlendTerms = blendTerms;
                        }
                        SkinningNative.PinBlendShapeTerms(
                            managedTerms, termCount,
                            normals != null, tangents != null,
                            blendTerms, termOffset,
                            ref pins, ref pinCount);
                        totalBlendTerms += termCount;
                    }

                    var normalMatrices = rooted ? r.m_SkinCache.NormalMatrices : r.m_SkinCache.Matrices;
                    var varWeights = isSkinned ? mesh.VariableSkinningWeights : null;
                    var fixedWeights = isSkinned && varWeights == null ? mesh.FixedSkinningWeights : null;
                    bool sameNormMat = !rooted;
                    bool variable = isSkinned && varWeights != null;

                    int clampedBoneCount = 0;
                    if (isSkinned)
                    {
                        clampedBoneCount = Math.Max(0, r.m_SkinCache.BoneCount);
                        if (r.m_SkinCache.Matrices == null || r.m_SkinCache.Matrices.Length < clampedBoneCount)
                            clampedBoneCount = r.m_SkinCache.Matrices != null ? r.m_SkinCache.Matrices.Length : 0;
                        if (!sameNormMat && (normalMatrices == null || normalMatrices.Length < clampedBoneCount))
                            clampedBoneCount = normalMatrices != null ? normalMatrices.Length : 0;
                    }

                    uint flags = SkinningNative.FlagComputeBounds;
                    if (isSkinned) flags |= SkinningNative.FlagIsSkinned;
                    if (variable) flags |= SkinningNative.FlagVariableWeights;
                    if (sameNormMat) flags |= SkinningNative.FlagSameNormalMat;
                    if (SkinningNative.ForceSingleThread) flags |= SkinningNative.FlagForceSingleThread;

                    NativeSkinJob job = default;
                    job.VertexCount = (uint)vertCount;
                    job.Flags = flags;
                    job.MaxBones = (uint)Math.Max(0, maxBones);
                    job.BoneCount = (uint)clampedBoneCount;
                    job.SrcPositions = SkinningNative.PinArray(srcPositions, ref pins, ref pinCount);
                    job.DstPositions = SkinningNative.PinArray(positions, ref pins, ref pinCount);
                    if (normals != null)
                    {
                        job.SrcNormals = SkinningNative.PinArray(srcNormals, ref pins, ref pinCount);
                        job.DstNormals = SkinningNative.PinArray(normals, ref pins, ref pinCount);
                    }
                    if (tangents != null)
                    {
                        job.SrcTangents = SkinningNative.PinArray(srcTangents, ref pins, ref pinCount);
                        job.DstTangents = SkinningNative.PinArray(tangents, ref pins, ref pinCount);
                    }
                    if (isSkinned)
                    {
                        if (variable)
                        {
                            job.VarCounts = SkinningNative.PinArray(varWeights.Counts, ref pins, ref pinCount);
                            job.VarCountsLen = varWeights.Counts != null ? (uint)varWeights.Counts.Length : 0u;
                            job.VarOffsets = SkinningNative.PinArray(varWeights.Offsets, ref pins, ref pinCount);
                            job.VarInfluences = SkinningNative.PinArray(varWeights.Weights, ref pins, ref pinCount);
                            job.VarInfluencesLen = varWeights.Weights != null ? (uint)varWeights.Weights.Length : 0u;
                        }
                        else
                        {
                            job.FixedWeights = SkinningNative.PinArray(fixedWeights, ref pins, ref pinCount);
                        }
                        if (clampedBoneCount > 0)
                        {
                            job.Matrices = SkinningNative.PinArray(r.m_SkinCache.Matrices, ref pins, ref pinCount);
                            job.NormalMatrices = sameNormMat
                                ? job.Matrices
                                : SkinningNative.PinArray(normalMatrices, ref pins, ref pinCount);
                        }
                    }
                    job.Fallback = r.m_SkinCache.Fallback;
                    job.NormalFallback = r.m_SkinCache.NormalFallback;
                    // Store relative term offset in Pad temporarily; patch to pinned pointer after loop
                    // in case `blendTerms` grew during iteration.
                    job.BlendTermCount = (uint)termCount;
                    job.Pad = (uint)termOffset;
                    job.OutBounds = boundsPtr + jobCount;

                    jobs[jobCount] = job;
                    items[jobCount] = new PendingSkinBatchItem
                    {
                        Renderer = r,
                        SourceMesh = mesh,
                        Positions = positions,
                        Normals = normals,
                        Tangents = tangents,
                        Rooted = rooted,
                        IsSkinned = isSkinned,
                        ClampWeights = clampWeights,
                        MaxBones = maxBones,
                        PrevEpoch = prevEpoch,
                    };
                    jobCount++;
                }

                if (jobCount > 0)
                {
                    if (totalBlendTerms > 0)
                    {
                        var termsPtr = SkinningNative.PinArray(blendTerms, ref pins, ref pinCount);
                        for (int j = 0; j < jobCount; j++)
                        {
                            if (jobs[j].BlendTermCount > 0)
                                jobs[j].BlendTerms = termsPtr + jobs[j].Pad;
                            jobs[j].Pad = 0;
                        }
                    }
                    else
                    {
                        for (int j = 0; j < jobCount; j++) jobs[j].Pad = 0;
                    }
                    batchExecuted = SkinningNative.TrySkinBatch(jobs, jobCount);
                }
                else
                {
                    batchExecuted = true;
                }
            }
            finally
            {
                SkinningNative.FreePins(pins, pinCount);
                if (!batchExecuted)
                {
                    // Roll back queued items' epochs so partial failure or unavailable batch API never
                    // marks unskinned buffers as valid for this pass.
                    for (int j = 0; j < jobCount; j++)
                    {
                        var r = items[j].Renderer;
                        if (r != null)
                        {
                            r.m_SkinnedEpoch = items[j].PrevEpoch;
                            r.m_SkinCache.Valid = false;
                        }
                        items[j] = default;
                    }
                }
            }

            if (!batchExecuted)
            {
                for (int i = 0; i < n; i++)
                {
                    var r = renderers[i];
                    if (r == null || r.m_Mesh == null) continue;
                    if (filterSkinning && (!r.Skinning || r.ClothSimulating)) continue;
                    r.Deform();
                }
                return;
            }

            for (int j = 0; j < jobCount; j++)
            {
                ref var item = ref items[j];
                var bounds = item.Positions.Length > 0
                    ? Mesh.BoundsOf(boundsArr[j].Min, boundsArr[j].Max)
                    : default;
                item.Renderer.CommitSkinResult(
                    item.SourceMesh, item.Positions, item.Normals, item.Tangents, bounds,
                    item.Rooted, item.IsSkinned, item.ClampWeights, item.MaxBones);
                item = default;
            }
        }

        static void RemoveBufferUser(SkinnedMeshRenderer r)
        {
            int i = r.m_BufferUser;
            if (i < 0) return;
            var last = s_BufferUsers[s_BufferUsers.Count - 1];
            s_BufferUsers[i] = last;
            last.m_BufferUser = i;
            s_BufferUsers.RemoveAt(s_BufferUsers.Count - 1);
            r.m_BufferUser = -1;
        }

        /// <summary>The pass skins enabled renderers with a mesh that are visible or update offscreen.</summary>
        bool Skinning => m_Mesh != null && enabled && m_GameObject != null && m_GameObject.ActiveInHierarchyNoThrow && (m_UpdateWhenOffscreen || isVisible);

        bool ClothSimulating
        {
            get
            {
                if (!ClothWorld.HasAny) return false;
                var cloth = GetComponent<Cloth>();
                return cloth != null && cloth.enabled && cloth.m_Active && cloth.RenderMesh() != null;
            }
        }

        /// <summary>Whether this renderer still needs its pass skin computed for <see cref="SkinPass"/>
        /// and can participate in a parallel <see cref="SkinBatch"/> dispatch.</summary>
        internal bool NeedsSkinForCurrentPass =>
            m_Mesh != null
            && !forceMatrixRecalculationPerRender
            && !(m_Skinned != null && m_SkinnedEpoch == SkinPass && m_SkinnedSource == m_Mesh)
            && (IsSkinned || HasShapes || m_GraphicsOutputRequested)
            && !ClothSimulating;

        /// <summary>Returns the current pass's world-space deformed mesh when this renderer is already
        /// skinned for <see cref="SkinPass"/> and eligible for direct <see cref="FrameBuilder"/> native
        /// draw-table emission (no property blocks, cloth, mask interaction, graphics output, per-render
        /// recalculation, or negative-determinant winding flip).</summary>
        internal bool TryGetCurrentWorldSkinnedMesh(out Mesh skinnedMesh)
        {
            skinnedMesh = null;
            if (forceMatrixRecalculationPerRender || m_GraphicsOutputRequested || ClothSimulating
                || !IsSkinned || !HasNoPropertyBlocks || MaskInteraction != SpriteMaskInteraction.None)
                return false;
            if (m_Skinned == null || m_Skinned.m_Destroyed || m_SkinnedEpoch != SkinPass || m_SkinnedSource != m_Mesh
                || m_Skinned.HasGraphicsBufferSync)
                return false;
            if (DrawFlipWinding(Matrix4x4.identity))
                return false;
            skinnedMesh = m_Skinned;
            return true;
        }
        struct SkinCacheState
        {
            internal bool Valid;
            internal int DeformVersion;
            internal int BindposeVersion;
            internal int IndicesVersion;
            internal int OutputPositionsVersion;
            internal bool Rooted;
            internal bool IsSkinned;
            internal bool ClampWeights;
            internal int MaxBones;
            internal int BoneCount;
            internal Matrix4x4 Fallback;
            internal Matrix4x4 NormalFallback;
            internal Matrix4x4[] Matrices;
            internal Matrix4x4[] NormalMatrices;
            internal float[] BlendWeights;
            internal int BlendWeightCount;
        }

        SkinCacheState m_SkinCache;
        SkinCacheState m_NowSkinCache;

        // Cached TransformWorld handles for `m_Bones`, invalidated on TransformWorld topology change.
        NativeBoneTransform[] m_NativeBoneRefs;
        Transform[] m_NativeBoneSource;
        long m_NativeBoneTopologyVersion = long.MinValue;
        int m_NativeBoneCount;
        bool m_HasRectBones;
        bool m_AllBonesNative;

        unsafe bool EnsureNativeBoneRefs(int boneCount)
        {
            long topo = TransformWorldNative.TopologyVersion;
            if (ReferenceEquals(m_NativeBoneSource, m_Bones)
                && m_NativeBoneTopologyVersion == topo
                && m_NativeBoneCount >= boneCount)
            {
                return m_AllBonesNative;
            }

            var bones = m_Bones;
            int totalBones = bones.Length;
            if (totalBones > 0 && (m_NativeBoneRefs == null || m_NativeBoneRefs.Length < totalBones))
                m_NativeBoneRefs = new NativeBoneTransform[totalBones];

            bool allNative = true;
            bool hasRect = false;
            var refs = m_NativeBoneRefs;
            int populated = 0;
            for (int b = 0; b < totalBones; b++)
            {
                var bone = bones[b];
                if (bone == null)
                {
                    refs[b] = default;
                    populated = b + 1;
                    continue;
                }
                var h = bone.m_Header;
                if (h == null || (h->Flags & TransformHierarchyHeader.HierarchyFlagManagedFallback) != 0)
                {
                    allNative = false;
                    break;
                }
                if ((h->Flags & TransformHierarchyHeader.HierarchyFlagHasRect) != 0)
                    hasRect = true;
                refs[b] = new NativeBoneTransform { Header = h, Slot = (uint)bone.m_Slot };
                populated = b + 1;
            }
            if (refs != null && populated < refs.Length)
                Array.Clear(refs, populated, refs.Length - populated);

            m_NativeBoneSource = bones;
            m_NativeBoneTopologyVersion = topo;
            m_NativeBoneCount = allNative ? totalBones : 0;
            m_HasRectBones = hasRect;
            m_AllBonesNative = allNative;
            return allNative;
        }

        public SkinnedMeshRenderer()
        {
            if (Compat.DefaultConstructorStateMeasured) rayTracingMode = UnityEngine.Experimental.Rendering.RayTracingMode.DynamicGeometry;
        }

        internal override Mesh StreamingMesh => m_Mesh;

        public Mesh sharedMesh
        {
            get => m_Mesh;
            set
            {
                m_Mesh = value;
                FitWeights();
                RenderWorldNative.InvalidateDynamicSync();
            }
        }

        /// <summary>One weight per blend shape of the mesh (kept where they were).</summary>
        void FitWeights()
        {
            int count = m_Mesh != null ? m_Mesh.blendShapeCount : 0;
            if (m_BlendShapeWeights.Count > count) m_BlendShapeWeights.RemoveRange(count, m_BlendShapeWeights.Count - count);
            while (m_BlendShapeWeights.Count < count) m_BlendShapeWeights.Add(0f);
        }

        public Transform[] bones
        {
            get => (Transform[])m_Bones.Clone();
            set
            {
                m_Bones = value != null ? (Transform[])value.Clone() : Array.Empty<Transform>();
                RenderWorldNative.InvalidateDynamicSync();
            }
        }

        public Transform rootBone
        {
            get => m_RootBone;
            set
            {
                m_RootBone = value;
                RenderWorldNative.InvalidateDynamicSync();
            }
        }

        public SkinQuality quality
        {
            get => m_Quality;
            set => m_Quality = value;
        }

        public bool updateWhenOffscreen
        {
            get => m_UpdateWhenOffscreen;
            set
            {
                m_UpdateWhenOffscreen = value;
                RenderWorldNative.InvalidateDynamicSync();
            }
        }

        public bool forceMatrixRecalculationPerRender { get; set; }

        public bool skinnedMotionVectors
        {
            get => m_SkinnedMotionVectors;
            set => m_SkinnedMotionVectors = value;
        }

        bool m_GraphicsOutputRequested;
        GraphicsBuffer.Target m_VertexBufferTarget = GraphicsBuffer.Target.Vertex;
        public GraphicsBuffer.Target vertexBufferTarget
        {
            get => m_VertexBufferTarget;
            set
            {
                m_VertexBufferTarget = value | GraphicsBuffer.Target.Vertex;
                if (m_Skinned != null) m_Skinned.vertexBufferTarget = m_VertexBufferTarget;
            }
        }

        /// <summary>The skin of the pass before the current one while the renderer's buffers
        /// alternate: with <see cref="skinnedMotionVectors"/> and a camera that drew its motion
        /// vectors in the last pass. Otherwise the current buffer itself (Unity 6000.0.71f1 Editor,
        /// tests/projects/renderapi <c>prevskin.*</c>; the Scripting API: "skinned meshes that have
        /// skinnedMotionVectors on alternate between two GPU vertex buffers").</summary>
        public GraphicsBuffer GetPreviousVertexBuffer() => SkinBuffer(true);

        public GraphicsBuffer GetVertexBuffer() => SkinBuffer(false);

        /// <summary>The skin output buffer: null until a skinning pass has run since the renderer
        /// was created; a simulating cloth's is its particles' mesh, in the cloth's frame, and has no
        /// previous one of its own (measured: tests/projects/renderapi <c>prevskin.cloth.*</c>; the
        /// particles' positions and normals are the cloth's <c>vertices</c> and <c>normals</c>).</summary>
        GraphicsBuffer SkinBuffer(bool previous)
        {
            var output = SkinMesh(previous);
            if (output == null) return null;
            output.vertexBufferTarget = m_VertexBufferTarget;
            var buffer = output.GetVertexBuffer(0);
            output.Sync();
            return buffer;
        }

        /// <summary>The mesh whose first stream is the skin output buffer (<see cref="SkinBuffer"/>):
        /// its layout puts positions, normals and tangents in that stream and the other attributes
        /// in a second; null while there is no skin yet.</summary>
        Mesh SkinMesh(bool previous)
        {
            if (m_Mesh == null) return null;
            Mesh output = null;
            var cloth = GetComponent<Cloth>();
            // Before its first simulation step a cloth draws, and reads, the skin it targets.
            if (cloth != null && cloth.enabled && cloth.m_Active) output = cloth.RenderMesh();
            if (output == null)
            {
                if (m_SkinnedEpoch < 0 && SkinPass == m_BornEpoch) return null;
                if (!m_GraphicsOutputRequested)
                {
                    m_GraphicsOutputRequested = true;
                    // The pass's skin is in the root bone's space from now on (SkinRoot).
                    m_SkinnedEpoch = m_NowFrame = -1;
                    m_BufferUser = s_BufferUsers.Count;
                    s_BufferUsers.Add(this);
                }
                // A renderer the pass does not skin keeps its last skin (measured: prevskin.*.disabled).
                output = Skinning || m_Skinned == null || m_SkinnedEpoch < 0 || m_SkinnedSource != m_Mesh ? Deform() : m_Skinned;
                if (previous && m_SkinnedPrevious != null && m_PreviousEpoch == m_SkinnedEpoch) output = m_SkinnedPrevious;
            }
            return output;
        }

        /// <summary>What an effect samples of the renderer (Sample Skinned Mesh, Set Position
        /// (Skinned Mesh)): the skin output mesh of the frame or of the frame before, whose layout
        /// and first stream are the skin's; the renderer's vertex buffer gains the target effects'
        /// programs read (<see cref="GraphicsDeviceProfile.VfxMeshBufferTarget"/>). Null while
        /// there is no skin yet. Matches the Unity 6000.0.71f1 Editor (tests/projects/vfx
        /// `skinned*`).</summary>
        internal Mesh EffectSkin(bool previous)
        {
            if (!m_EffectClothWarned && GetComponent<Cloth>() is Cloth cloth && cloth.enabled && cloth.m_Active)
            {
                m_EffectClothWarned = true;
                Debug.LogWarning($"Unbound: an effect samples SkinnedMeshRenderer '{name}', whose Cloth simulates: once the cloth has stepped it reads the cloth's particles, which is not measured.", this);
            }
            var target = GraphicsDeviceProfile.Current.VfxMeshBufferTarget;
            if ((m_VertexBufferTarget & target) != target) vertexBufferTarget = m_VertexBufferTarget | target;
            var output = SkinMesh(previous);
            if (output == null) return null;
            output.vertexBufferTarget = m_VertexBufferTarget;
            output.Sync();
            return output;
        }

        /// <summary>The space of the skin output buffer: the root bone's (the renderer's own
        /// transform without one). Measured: the Unity 6000.0.71f1 Editor's buffer of a renderer
        /// whose root bone is turned and moved from it holds the vertices in that bone's space
        /// (tests/projects/vfx <c>skinned/*/buffer</c>; tests/projects/renderapi measured renderers
        /// whose root bone is their own transform).</summary>
        Transform SkinRoot => rootBone != null ? rootBone : transform;

        /// <summary>The root bone's transform an effect applies to the skin it samples, as it is
        /// now or as it was when last asked in the frame before (the transform of this frame when
        /// it was not). Measured: the Unity 6000.0.71f1 Editor answers the root bone's world
        /// transform for both the local and the world root transform (tests/projects/vfx
        /// <c>skinned operations</c>: a root bone turned and moved from its renderer), though
        /// the package's manual describes the local one as relative to the renderer. The root is
        /// the renderer's own transform when it has no root bone.</summary>
        internal Matrix4x4 EffectRootTransform(bool previous)
        {
            int frame = Time.s_FrameCount;
            if (m_RootFrame != frame)
            {
                var root = SkinRoot.localToWorldMatrix;
                m_PreviousRoot = m_RootFrame == frame - 1 ? m_Root : root;
                (m_Root, m_RootFrame) = (root, frame);
            }
            return previous ? m_PreviousRoot : m_Root;
        }

        bool m_EffectClothWarned;
        int m_RootFrame = int.MinValue;
        Matrix4x4 m_Root, m_PreviousRoot;

        public float GetBlendShapeWeight(int index) => index >= 0 && index < m_BlendShapeWeights.Count ? m_BlendShapeWeights[index] : 0f;

        public void SetBlendShapeWeight(int index, float value)
        {
            FitWeights();
            if (index < 0 || index >= m_BlendShapeWeights.Count)
            {
                Debug.LogError($"Array index ({index}) is out of bounds (size={m_BlendShapeWeights.Count})", this);
                return;
            }
            m_BlendShapeWeights[index] = value;
            RenderWorldNative.InvalidateDynamicSync();
        }

        bool HasShapes => m_Mesh != null && m_Mesh.HasActiveBlendShapes(CollectionsMarshal.AsSpan(m_BlendShapeWeights));

        bool IsSkinned => m_Mesh != null && m_Mesh.m_BoneWeights != null && m_Mesh.m_BoneWeights.Length == m_Mesh.vertexCount
            && m_Mesh.HasBindposes && (m_Bones.Length > 0 || SkeletonSkin() != null);

        // Skinning from an Animator's skeleton (a renderer without bones below an Animator without
        // its transform hierarchy): the mesh's bone paths as the skeleton's nodes.
        Animator m_SkinAnimator;
        AnimatorSkeleton m_SkinSkeleton;
        Mesh m_SkinMesh;
        int[] m_SkinNodes = Array.Empty<int>();
        int m_SkinRoot;
        int m_SkinMissFrame = -1;

        /// <summary>The skeleton that skins this renderer: the nearest Animator's above it (itself
        /// included) when it has no transform hierarchy and the mesh names its bones; else null.</summary>
        AnimatorSkeleton SkeletonSkin()
        {
            var mesh = m_Mesh;
            if (m_Bones.Length != 0 || mesh == null || mesh.m_BoneNameHashes == null || !mesh.HasBindposes
                || mesh.m_BoneNameHashes.Length != mesh.BindposeData.Count) return null;
            if (m_SkinAnimator == null || !transform.IsChildOf(m_SkinAnimator.transform))
            {
                // Without an Animator above, looked for again once a frame (a renderer moved under
                // an optimized Animator skins from it from the next frame).
                if (m_SkinMissFrame == Time.s_FrameCount) return null;
                m_SkinAnimator = null;
                for (var t = transform; t != null && m_SkinAnimator == null; t = t.m_Parent)
                    m_SkinAnimator = t.m_GameObject.GetComponent<Animator>();
                if (m_SkinAnimator == null)
                {
                    m_SkinMissFrame = Time.s_FrameCount;
                    return null;
                }
            }
            var skeleton = m_SkinAnimator != null ? m_SkinAnimator.Skeleton : null;
            if (skeleton == null) return null;
            if (skeleton != m_SkinSkeleton || mesh != m_SkinMesh)
            {
                // The root: the mesh's root bone, else this renderer's own path below the Animator.
                var root = m_SkinAnimator.transform;
                m_SkinRoot = mesh.m_RootBoneNameHash != 0 ? skeleton.NodeOfPath(mesh.m_RootBoneNameHash)
                    : transform == root ? 0 : skeleton.NodeOfPath(HashedBindings.Crc32(HierarchyOptimizer.PathBelow(transform, root)));
                var hashes = mesh.m_BoneNameHashes;
                if (m_SkinNodes.Length != hashes.Length) m_SkinNodes = new int[hashes.Length];
                for (int b = 0; b < hashes.Length; b++) m_SkinNodes[b] = skeleton.NodeOfPath(hashes[b]);
                m_SkinSkeleton = skeleton;
                m_SkinMesh = mesh;
            }
            return skeleton;
        }

        /// <summary>The bones a vertex takes: the renderer's quality, Auto following the quality
        /// level's skin weights (measured: tests/projects/builtinfx skin_*).</summary>
        int MaxBones => m_Quality switch
        {
            SkinQuality.Bone1 => 1,
            SkinQuality.Bone2 => 2,
            SkinQuality.Bone4 => 4,
            _ => QualitySettings.skinWeights switch
            {
                SkinWeights.OneBone => 1,
                SkinWeights.TwoBones => 2,
                SkinWeights.Unlimited when m_Mesh?.RuntimeSkinWeights != null => byte.MaxValue,
                _ => 4,
            },
        };

        /// <summary>The deformed mesh, computed once a skinning pass (<see cref="SkinPass"/>; or
        /// now): the shapes added in the mesh's space, then skinned into world space when the mesh
        /// has bones (the pass's skin in the root bone's space once its buffer is asked for:
        /// SkinRoot; a skin made now stays in world space).</summary>
        Mesh Deform(bool now = false, bool reuse = false)
        {
            if (now)
            {
                // Skinned into a mesh of its own: the pass's skin and its buffers stay as they are.
                // reuse: this frame's current pose when CurrentGeometry made the last now-skin
                // (another, BakeMesh's or a forced draw's, may be an earlier pose).
                if (reuse && m_SkinnedNow != null && m_NowFrame == Time.s_FrameCount && m_NowSource == m_Mesh) return m_SkinnedNow;
                m_NowFrame = reuse ? Time.s_FrameCount : -1;
                SwapNowSkin();
                try { return Skin(rooted: false); }
                finally { SwapNowSkin(); }
            }
            int pass = SkinPass;
            if (m_Skinned != null && m_SkinnedEpoch == pass && m_SkinnedSource == m_Mesh) return m_Skinned;
            PreparePassTransition();
            m_SkinnedEpoch = pass;
            return Skin(rooted: m_GraphicsOutputRequested);
        }

        void PreparePassTransition()
        {
            if (m_Skinned != null && m_SkinnedSource != m_Mesh) DropPreviousSkin();
            // The buffers alternate: the last pass's skin becomes the previous one.
            if (m_Skinned != null && m_SkinnedSource == m_Mesh && m_GraphicsOutputRequested && m_SkinnedMotionVectors
                && m_SkinnedEpoch >= 0 && m_MotionEpoch == m_SkinnedEpoch)
                AlternateSkin();
        }

        /// <summary>A skin computed now (<see cref="BakeMesh(Mesh, bool)"/>, cloth targets) and its
        /// arrays, apart from the pass's.</summary>
        Mesh m_SkinnedNow, m_NowSource;
        int m_NowFrame = -1;
        Vector3[] m_NowPositions, m_NowNormals;
        Vector4[] m_NowTangents;

        void SwapNowSkin()
        {
            (m_Skinned, m_SkinnedNow) = (m_SkinnedNow, m_Skinned);
            (m_SkinnedSource, m_NowSource) = (m_NowSource, m_SkinnedSource);
            (m_DeformedPositions, m_NowPositions) = (m_NowPositions, m_DeformedPositions);
            (m_DeformedNormals, m_NowNormals) = (m_NowNormals, m_DeformedNormals);
            (m_DeformedTangents, m_NowTangents) = (m_NowTangents, m_DeformedTangents);
            (m_SkinCache, m_NowSkinCache) = (m_NowSkinCache, m_SkinCache);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static unsafe bool MatrixBitEquals(in Matrix4x4 a, in Matrix4x4 b)
        {
            fixed (Matrix4x4* pa = &a, pb = &b)
            {
                ulong* la = (ulong*)pa;
                ulong* lb = (ulong*)pb;
                return ((la[0] ^ lb[0]) | (la[1] ^ lb[1]) | (la[2] ^ lb[2]) | (la[3] ^ lb[3])
                      | (la[4] ^ lb[4]) | (la[5] ^ lb[5]) | (la[6] ^ lb[6]) | (la[7] ^ lb[7])) == 0UL;
            }
        }

        static bool UpdateBlendWeightsCache(ref SkinCacheState cache, ReadOnlySpan<float> weights)
        {
            int count = weights.Length;
            bool changed = !cache.Valid || cache.BlendWeightCount != count;
            if (count == 0)
            {
                cache.BlendWeightCount = 0;
                return changed;
            }
            if (cache.BlendWeights == null || cache.BlendWeights.Length < count)
            {
                cache.BlendWeights = new float[count];
                changed = true;
            }
            var cached = cache.BlendWeights;
            if (!changed)
            {
                for (int i = 0; i < count; i++)
                {
                    if (BitConverter.SingleToInt32Bits(cached[i]) != BitConverter.SingleToInt32Bits(weights[i]))
                    {
                        changed = true;
                        break;
                    }
                }
            }
            if (changed)
            {
                weights.CopyTo(cached);
                cache.BlendWeightCount = count;
            }
            return changed;
        }

        /// <summary>Computes bone skin matrices into <paramref name="cache"/> and reports whether
        /// any matrix, fallback, or bone count differs bit-for-bit from the cached skin.</summary>
        bool UpdateBoneMatrices(Mesh mesh, bool rooted, ref SkinCacheState cache)
        {
            Matrix4x4 toRoot = default, normalToRoot = default;
            if (rooted)
            {
                var root = SkinRoot;
                toRoot = root.worldToLocalMatrix;
                normalToRoot = root.localToWorldMatrix.transpose;
            }
            return UpdateBoneMatricesInto(mesh, rooted, toRoot, normalToRoot, ref cache);
        }

        /// <summary>Computes bone skin matrices into <paramref name="cache"/> in world space
        /// (<paramref name="applyTarget"/> false) or transformed into a custom target space
        /// (<paramref name="toTarget"/> / <paramref name="normalToTarget"/>).</summary>
        bool UpdateBoneMatricesInto(
            Mesh mesh, bool applyTarget, in Matrix4x4 toTarget, in Matrix4x4 normalToTarget,
            ref SkinCacheState cache)
        {
            var bindposes = mesh.BindposeData.AsSpan();
            var skeleton = m_Bones.Length == 0 ? SkeletonSkin() : null;
            int boneCount = Math.Min(skeleton != null ? m_SkinNodes.Length : m_Bones.Length, bindposes.Length);
            bool changed = !cache.Valid || cache.BoneCount != boneCount;
            if (cache.Matrices == null || cache.Matrices.Length < boneCount)
            {
                cache.Matrices = boneCount == 0 ? Array.Empty<Matrix4x4>() : new Matrix4x4[boneCount];
                changed = true;
            }
            if (applyTarget && (cache.NormalMatrices == null || cache.NormalMatrices.Length < boneCount))
            {
                cache.NormalMatrices = boneCount == 0 ? Array.Empty<Matrix4x4>() : new Matrix4x4[boneCount];
                changed = true;
            }
            var matrices = cache.Matrices;
            var normalMatrices = cache.NormalMatrices;

            // Into world space; or into the root bone's / BakeMesh target space (tests/projects/vfx
            // skinned/*/buffer, renderapi skinNormal.*, modelbakeaxis ZupRh_ZeroBoneNoPivot_Unbaked):
            // each bone's world skin matrix is made first, then multiplied by the target space so
            // singular zero bindposes stay zero instead of picking up the target's translation.
            var rendererToWorld = transform.localToWorldMatrix;
            Matrix4x4 fallback, normalFallback;
            if (applyTarget)
            {
                normalFallback = normalToTarget * rendererToWorld;
                fallback = toTarget * rendererToWorld;
            }
            else
            {
                fallback = rendererToWorld;
                normalFallback = rendererToWorld;
            }

            if (!changed)
            {
                if (!MatrixBitEquals(cache.Fallback, fallback) || (applyTarget && !MatrixBitEquals(cache.NormalFallback, normalFallback)))
                    changed = true;
            }
            cache.Fallback = fallback;
            cache.NormalFallback = normalFallback;
            cache.BoneCount = boneCount;

            if (skeleton != null)
            {
                // Relative to the skin's root node, placed by this renderer's transform (which the
                // Animator keeps at that node's pose when it is exposed).
                var toWorld = m_SkinRoot > 0 ? rendererToWorld * skeleton.Global(m_SkinRoot).inverseDoublePrecision : rendererToWorld;
                if (SkinningNative.TryAssembleBoneMatricesFromSkeleton(
                    skeleton.GlobalMatrices(), m_SkinNodes, bindposes, boneCount,
                    toWorld, rendererToWorld, applyTarget, toTarget, normalToTarget,
                    matrices, normalMatrices, !changed, out bool nativeChanged))
                {
                    return changed || nativeChanged;
                }
                for (int b = 0; b < boneCount; b++)
                {
                    int node = m_SkinNodes[b];
                    var world = (node >= 0 ? toWorld * skeleton.Global(node) : rendererToWorld) * bindposes[b];
                    var next = applyTarget ? toTarget * world : world;
                    if (!changed && !MatrixBitEquals(matrices[b], next)) changed = true;
                    matrices[b] = next;
                    if (applyTarget)
                    {
                        var nextNorm = normalToTarget * world;
                        if (!changed && !MatrixBitEquals(normalMatrices[b], nextNorm)) changed = true;
                        normalMatrices[b] = nextNorm;
                    }
                }
            }
            else
            {
                if (SkinningNative.Enabled && EnsureNativeBoneRefs(boneCount))
                {
                    if (m_HasRectBones)
                    {
                        for (int b = 0; b < boneCount; b++)
                        {
                            var bone = m_Bones[b];
                            if (bone != null) bone.EnsureWorld();
                        }
                    }
                    if (SkinningNative.TryAssembleBoneMatricesFromTransforms(
                        m_NativeBoneRefs, bindposes, boneCount,
                        rendererToWorld, applyTarget, toTarget, normalToTarget,
                        Compat.TransformLocalPoseMatrixMeasured,
                        matrices, normalMatrices, !changed, out bool nativeChanged))
                    {
                        return changed || nativeChanged;
                    }
                }
                for (int b = 0; b < boneCount; b++)
                {
                    var bone = m_Bones[b];
                    var world = (bone != null ? bone.localToWorldMatrix : rendererToWorld) * bindposes[b];
                    var next = applyTarget ? toTarget * world : world;
                    if (!changed && !MatrixBitEquals(matrices[b], next)) changed = true;
                    matrices[b] = next;
                    if (applyTarget)
                    {
                        var nextNorm = normalToTarget * world;
                        if (!changed && !MatrixBitEquals(normalMatrices[b], nextNorm)) changed = true;
                        normalMatrices[b] = nextNorm;
                    }
                }
            }
            return changed;
        }

        /// <summary>Prepares <see cref="m_Skinned"/>, blend weights, and bone matrices for a skinning
        /// pass. Returns <see langword="false"/> when the cached skin is already up to date (after
        /// refreshing shared indices and any rooted GPU dirty state).</summary>
        bool PrepareSkinPass(bool rooted, out Mesh mesh, out bool isSkinned, out bool clampWeights, out int maxBones)
        {
            mesh = m_Mesh;
            mesh.EnsureModelLoaded();
            bool freshMesh = m_Skinned == null || m_SkinnedSource != mesh;
            if (freshMesh)
            {
                // The deformed copy shares everything but positions, normals and tangents with its source.
                if (m_Skinned != null) DestroyImmediate(m_Skinned);
                m_Skinned = (Mesh)mesh.CloneObject();
                m_Skinned.m_UsedByMeshFilter = false;
                m_Skinned.ClearBlendShapes();
                m_Skinned.m_BoneWeights = null;
                m_Skinned.DropRuntimeBoneWeights();
                m_Skinned.ResetBindposes();
                m_Skinned.SetSkinOutputLayout();
                m_Skinned.vertexBufferTarget = m_VertexBufferTarget;
                m_Skinned.name = mesh.name + " (Skinned)";
                m_SkinnedSource = mesh;
                m_SkinCache.Valid = false;
            }
            FitWeights();
            var blendWeights = CollectionsMarshal.AsSpan(m_BlendShapeWeights);
            isSkinned = IsSkinned;
            clampWeights = mesh.blendShapeCount > 0 && Compat.BlendShapeBuffersMeasured && UnityEditor.PlayerSettings.LegacyClampBlendShapeWeightsFast;
            maxBones = isSkinned ? MaxBones : 0;

            bool changed = freshMesh
                || !m_SkinCache.Valid
                || m_SkinCache.DeformVersion != mesh.m_DeformVersion
                || m_SkinCache.BindposeVersion != mesh.BindposeVersion
                || m_SkinCache.OutputPositionsVersion != m_Skinned.m_PositionsVersion
                || m_SkinCache.Rooted != rooted
                || m_SkinCache.IsSkinned != isSkinned
                || m_SkinCache.MaxBones != maxBones
                || m_SkinCache.ClampWeights != clampWeights;

            if (UpdateBlendWeightsCache(ref m_SkinCache, blendWeights))
                changed = true;
            if (isSkinned && UpdateBoneMatrices(mesh, rooted, ref m_SkinCache))
                changed = true;

            if (!changed)
            {
                if (m_SkinCache.IndicesVersion != mesh.m_IndicesVersion)
                {
                    m_Skinned.ShareDrawIndices(mesh);
                    m_Skinned.MarkIndicesDirtyForFullUpload();
                    m_SkinCache.IndicesVersion = mesh.m_IndicesVersion;
                }
                // A renderer whose GPU skin buffer was handed out (GetVertexBuffer / EffectSkin) may
                // have had its GPU buffer modified by a compute shader; refresh the GPU vertex stream
                // on each skinning pass even when the CPU pose did not change (tests/projects/renderapi
                // followup.skin.nextFrame).
                if (rooted)
                    m_Skinned.MarkGraphicsVerticesDirty();
                return false;
            }
            return true;
        }

        void CommitSkinResult(
            Mesh mesh, Vector3[] positions, Vector3[] normals, Vector4[] tangents, Bounds bounds,
            bool rooted, bool isSkinned, bool clampWeights, int maxBones)
        {
            bool layoutChanged = (m_Skinned.m_Normals == null) != (normals == null) || (m_Skinned.m_Tangents == null) != (tangents == null);
            if (!m_SkinCache.Valid || m_SkinCache.IndicesVersion != mesh.m_IndicesVersion)
                m_Skinned.ShareDrawIndices(mesh);
            m_Skinned.AdoptDeformedGeometry(positions, normals, tangents, bounds);
            if (layoutChanged) m_Skinned.SetSkinOutputLayout();

            m_SkinCache.Valid = true;
            m_SkinCache.DeformVersion = mesh.m_DeformVersion;
            m_SkinCache.BindposeVersion = mesh.BindposeVersion;
            m_SkinCache.IndicesVersion = mesh.m_IndicesVersion;
            m_SkinCache.OutputPositionsVersion = m_Skinned.m_PositionsVersion;
            m_SkinCache.Rooted = rooted;
            m_SkinCache.IsSkinned = isSkinned;
            m_SkinCache.MaxBones = maxBones;
            m_SkinCache.ClampWeights = clampWeights;
        }

        /// <summary>Deforms the mesh into <see cref="m_Skinned"/> (made for its source the first
        /// time) and its arrays: in world space, or (<paramref name="rooted"/>: the pass's skin
        /// once its buffer was asked for) in the root bone's space. A skin made now (BakeMesh, a
        /// particle shape, cloth targets, a forced draw) is in world space whatever was asked
        /// for.</summary>
        Mesh Skin(bool rooted)
        {
            if (!PrepareSkinPass(rooted, out var mesh, out bool isSkinned, out bool clampWeights, out int maxBones))
                return m_Skinned;

            var blendWeights = CollectionsMarshal.AsSpan(m_BlendShapeWeights);
            // The deformed copy keeps its arrays from frame to frame, so steady-state skinning allocates nothing.
            var srcPositions = mesh.m_Vertices;
            var srcNormals = mesh.m_Normals != null && mesh.m_Normals.Length == srcPositions.Length ? mesh.m_Normals : null;
            var srcTangents = mesh.m_Tangents != null && mesh.m_Tangents.Length == srcPositions.Length ? mesh.m_Tangents : null;

            Vector3[] positions;
            Vector3[] normals;
            Vector4[] tangents;
            Bounds bounds;

            if (SkinningNative.Enabled)
            {
                ManagedBlendShapeTerm[] blendTerms = null;
                int blendTermCount = mesh.blendShapeCount > 0
                    ? mesh.ResolveBlendShapeTerms(blendWeights, srcPositions.Length, clampWeights, ref blendTerms)
                    : 0;
                positions = EnsureBuffer(ref m_DeformedPositions, srcPositions.Length);
                normals = srcNormals != null ? EnsureBuffer(ref m_DeformedNormals, srcPositions.Length) : null;
                tangents = srcTangents != null ? EnsureBuffer(ref m_DeformedTangents, srcPositions.Length) : null;
                var normalMatrices = rooted ? m_SkinCache.NormalMatrices : m_SkinCache.Matrices;
                var varWeights = isSkinned ? mesh.VariableSkinningWeights : null;
                var fixedWeights = isSkinned && varWeights == null ? mesh.FixedSkinningWeights : null;
                if (!SkinningNative.TrySkinMesh(
                    srcPositions.Length, isSkinned, !rooted,
                    srcPositions, positions, srcNormals, normals, srcTangents, tangents,
                    fixedWeights, varWeights,
                    m_SkinCache.Matrices, normalMatrices, m_SkinCache.BoneCount,
                    m_SkinCache.Fallback, m_SkinCache.NormalFallback, maxBones,
                    blendTerms, blendTermCount, out bounds))
                {
                    bounds = SkinManagedFallback(mesh, blendWeights, isSkinned, rooted, maxBones,
                        srcPositions, srcNormals, srcTangents, out positions, out normals, out tangents);
                }
            }
            else
            {
                bounds = SkinManagedFallback(mesh, blendWeights, isSkinned, rooted, maxBones,
                    srcPositions, srcNormals, srcTangents, out positions, out normals, out tangents);
            }

            CommitSkinResult(mesh, positions, normals, tangents, bounds, rooted, isSkinned, clampWeights, maxBones);
            return m_Skinned;
        }

        Bounds SkinManagedFallback(
            Mesh mesh, ReadOnlySpan<float> blendWeights, bool isSkinned, bool rooted, int maxBones,
            Vector3[] srcPositions, Vector3[] srcNormals, Vector4[] srcTangents,
            out Vector3[] positions, out Vector3[] normals, out Vector4[] tangents)
        {
            bool activeShapes = mesh.HasActiveBlendShapes(blendWeights);
            if (isSkinned && !activeShapes)
            {
                positions = EnsureBuffer(ref m_DeformedPositions, srcPositions.Length);
                normals = srcNormals != null ? EnsureBuffer(ref m_DeformedNormals, srcPositions.Length) : null;
                tangents = srcTangents != null ? EnsureBuffer(ref m_DeformedTangents, srcPositions.Length) : null;
                var normalMatrices = rooted ? m_SkinCache.NormalMatrices : m_SkinCache.Matrices;
                return SkinVertices(mesh, srcPositions, positions, srcNormals, normals, srcTangents, tangents,
                    m_SkinCache.Matrices, normalMatrices, m_SkinCache.BoneCount, m_SkinCache.Fallback, m_SkinCache.NormalFallback, maxBones);
            }

            positions = Refill(ref m_DeformedPositions, srcPositions);
            normals = srcNormals != null ? Refill(ref m_DeformedNormals, srcNormals) : null;
            tangents = srcTangents != null ? Refill(ref m_DeformedTangents, srcTangents) : null;
            if (activeShapes)
                mesh.AddBlendShapes(blendWeights, positions, normals, tangents);
            if (isSkinned)
            {
                var normalMatrices = rooted ? m_SkinCache.NormalMatrices : m_SkinCache.Matrices;
                return SkinVertices(mesh, positions, positions, normals, normals, tangents, tangents,
                    m_SkinCache.Matrices, normalMatrices, m_SkinCache.BoneCount, m_SkinCache.Fallback, m_SkinCache.NormalFallback, maxBones);
            }
            return ComputeBounds(positions);
        }

        /// <summary>The current skin becomes the previous one, with its arrays; the other mesh (a
        /// copy of the current one the first time) takes the next skin.</summary>
        void AlternateSkin()
        {
            if (m_SkinnedPrevious == null)
            {
                m_SkinnedPrevious = (Mesh)m_Skinned.CloneObject();
                m_SkinnedPrevious.name = m_Skinned.name;
            }
            (m_Skinned, m_SkinnedPrevious) = (m_SkinnedPrevious, m_Skinned);
            (m_DeformedPositions, m_PreviousPositions) = (m_PreviousPositions, m_DeformedPositions);
            (m_DeformedNormals, m_PreviousNormals) = (m_PreviousNormals, m_DeformedNormals);
            (m_DeformedTangents, m_PreviousTangents) = (m_PreviousTangents, m_DeformedTangents);
            m_PreviousEpoch = SkinPass;
            // The newly active buffer holds the older skin, so the next pass must re-skin into it.
            m_SkinCache.Valid = false;
        }

        void DropPreviousSkin()
        {
            if (m_SkinnedPrevious != null) DestroyImmediate(m_SkinnedPrevious);
            m_SkinnedPrevious = null;
            m_PreviousPositions = m_PreviousNormals = null;
            m_PreviousTangents = null;
            m_PreviousEpoch = -1;
            m_SkinCache.Valid = false;
        }

        Vector3[] m_DeformedPositions, m_DeformedNormals;
        Vector4[] m_DeformedTangents;

        static T[] EnsureBuffer<T>(ref T[] buffer, int length)
        {
            if (length == 0) return Array.Empty<T>();
            if (buffer == null || buffer.Length != length) buffer = new T[length];
            return buffer;
        }

        /// <summary>A copy of <paramref name="source"/> in <paramref name="buffer"/>, made anew
        /// only when the length changes.</summary>
        static T[] Refill<T>(ref T[] buffer, T[] source)
        {
            if (source.Length == 0) return Array.Empty<T>();
            if (buffer == null || buffer.Length != source.Length) buffer = new T[source.Length];
            Array.Copy(source, buffer, source.Length);
            return buffer;
        }

        static Bounds ComputeBounds(Vector3[] positions)
        {
            int count = positions.Length;
            if (count == 0) return default;
            var min = positions[0];
            var max = positions[0];
            for (int i = 1; i < count; i++)
            {
                var v = positions[i];
                min = Vector3.Min(min, v);
                max = Vector3.Max(max, v);
            }
            return Mesh.BoundsOf(min, max);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static unsafe Vector3 MulPoint3x4(Matrix4x4* m, in Vector3 v) => new Vector3(
            m->m00 * v.x + m->m01 * v.y + m->m02 * v.z + m->m03,
            m->m10 * v.x + m->m11 * v.y + m->m12 * v.z + m->m13,
            m->m20 * v.x + m->m21 * v.y + m->m22 * v.z + m->m23);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static unsafe Vector3 MulVec(Matrix4x4* m, in Vector3 v) => new Vector3(
            m->m00 * v.x + m->m01 * v.y + m->m02 * v.z,
            m->m10 * v.x + m->m11 * v.y + m->m12 * v.z,
            m->m20 * v.x + m->m21 * v.y + m->m22 * v.z);

        /// <summary>Skins positions, optional normals and tangents into destination arrays using
        /// precomputed bone matrices (normals and tangents keep the matrices' scale, as Unity's do),
        /// returning the deformed positions' bounding box.</summary>
        static unsafe Bounds SkinVertices(
            Mesh mesh,
            Vector3[] srcPositions, Vector3[] dstPositions,
            Vector3[] srcNormals, Vector3[] dstNormals,
            Vector4[] srcTangents, Vector4[] dstTangents,
            Matrix4x4[] matrices, Matrix4x4[] normalMatrices,
            int boneCount, Matrix4x4 fallback, Matrix4x4 normalFallback, int maxBones)
        {
            int count = dstPositions.Length;
            if (count == 0) return default;

            var runtimeWeights = mesh.VariableSkinningWeights;
            bool sameNormMat = ReferenceEquals(matrices, normalMatrices);
            fixed (Vector3* pSrcPos = srcPositions, pDstPos = dstPositions)
            fixed (Vector3* pSrcNorm = srcNormals, pDstNorm = dstNormals)
            fixed (Vector4* pSrcTan = srcTangents, pDstTan = dstTangents)
            fixed (Matrix4x4* pMat = matrices, pNormMat = normalMatrices)
            {
                if (runtimeWeights != null)
                {
                    return SkinVariable(runtimeWeights, count, pSrcPos, pDstPos, pSrcNorm, pDstNorm, pSrcTan, pDstTan,
                        pMat, pNormMat, sameNormMat, (uint)boneCount, &fallback, &normalFallback, maxBones);
                }

                var weights = mesh.FixedSkinningWeights;
                fixed (BoneWeight* pWeights = weights)
                {
                    if (maxBones == 1)
                        return SkinFixed1(pWeights, count, pSrcPos, pDstPos, pSrcNorm, pDstNorm, pSrcTan, pDstTan,
                            pMat, pNormMat, sameNormMat, (uint)boneCount, &fallback, &normalFallback);
                    if (maxBones == 2)
                        return SkinFixed2(pWeights, count, pSrcPos, pDstPos, pSrcNorm, pDstNorm, pSrcTan, pDstTan,
                            pMat, pNormMat, sameNormMat, (uint)boneCount, &fallback, &normalFallback);
                    return SkinFixed4(pWeights, count, pSrcPos, pDstPos, pSrcNorm, pDstNorm, pSrcTan, pDstTan,
                        pMat, pNormMat, sameNormMat, (uint)boneCount, &fallback, &normalFallback);
                }
            }
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static unsafe void AccumulateBone(
            Matrix4x4* m, Matrix4x4* nm, bool sameNormMat, float weight,
            float vx, float vy, float vz,
            bool hasNormals, float snx, float sny, float snz,
            bool hasTangents, float stx, float sty, float stz,
            ref float px, ref float py, ref float pz,
            ref float nx, ref float ny, ref float nz,
            ref float tx, ref float ty, ref float tz)
        {
            float m00 = m->m00, m01 = m->m01, m02 = m->m02;
            float m10 = m->m10, m11 = m->m11, m12 = m->m12;
            float m20 = m->m20, m21 = m->m21, m22 = m->m22;
            px += (m00 * vx + m01 * vy + m02 * vz + m->m03) * weight;
            py += (m10 * vx + m11 * vy + m12 * vz + m->m13) * weight;
            pz += (m20 * vx + m21 * vy + m22 * vz + m->m23) * weight;
            if (hasNormals)
            {
                if (sameNormMat)
                {
                    nx += (m00 * snx + m01 * sny + m02 * snz) * weight;
                    ny += (m10 * snx + m11 * sny + m12 * snz) * weight;
                    nz += (m20 * snx + m21 * sny + m22 * snz) * weight;
                }
                else
                {
                    nx += (nm->m00 * snx + nm->m01 * sny + nm->m02 * snz) * weight;
                    ny += (nm->m10 * snx + nm->m11 * sny + nm->m12 * snz) * weight;
                    nz += (nm->m20 * snx + nm->m21 * sny + nm->m22 * snz) * weight;
                }
            }
            if (hasTangents)
            {
                tx += (m00 * stx + m01 * sty + m02 * stz) * weight;
                ty += (m10 * stx + m11 * sty + m12 * stz) * weight;
                tz += (m20 * stx + m21 * sty + m22 * stz) * weight;
            }
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static unsafe void TransformSingleBone(
            Matrix4x4* m, Matrix4x4* nm, bool sameNormMat,
            float vx, float vy, float vz,
            bool hasNormals, Vector3* pSrcNorm, Vector3* pDstNorm,
            bool hasTangents, Vector4* pSrcTan, Vector4* pDstTan,
            int i, out float px, out float py, out float pz)
        {
            float m00 = m->m00, m01 = m->m01, m02 = m->m02;
            float m10 = m->m10, m11 = m->m11, m12 = m->m12;
            float m20 = m->m20, m21 = m->m21, m22 = m->m22;
            px = m00 * vx + m01 * vy + m02 * vz + m->m03;
            py = m10 * vx + m11 * vy + m12 * vz + m->m13;
            pz = m20 * vx + m21 * vy + m22 * vz + m->m23;
            if (hasNormals)
            {
                var sn = pSrcNorm[i];
                if (sameNormMat)
                {
                    pDstNorm[i] = new Vector3(
                        m00 * sn.x + m01 * sn.y + m02 * sn.z,
                        m10 * sn.x + m11 * sn.y + m12 * sn.z,
                        m20 * sn.x + m21 * sn.y + m22 * sn.z);
                }
                else
                {
                    pDstNorm[i] = MulVec(nm, sn);
                }
            }
            if (hasTangents)
            {
                var st = pSrcTan[i];
                pDstTan[i] = new Vector4(
                    m00 * st.x + m01 * st.y + m02 * st.z,
                    m10 * st.x + m11 * st.y + m12 * st.z,
                    m20 * st.x + m21 * st.y + m22 * st.z,
                    st.w);
            }
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static void ExpandBounds(int i, float px, float py, float pz,
            ref float minX, ref float minY, ref float minZ,
            ref float maxX, ref float maxY, ref float maxZ)
        {
            if (i == 0)
            {
                minX = maxX = px;
                minY = maxY = py;
                minZ = maxZ = pz;
            }
            else
            {
                minX = minX < px ? minX : px;
                minY = minY < py ? minY : py;
                minZ = minZ < pz ? minZ : pz;
                maxX = maxX > px ? maxX : px;
                maxY = maxY > py ? maxY : py;
                maxZ = maxZ > pz ? maxZ : pz;
            }
        }

        static unsafe Bounds SkinFixed1(
            BoneWeight* pWeights, int count,
            Vector3* pSrcPos, Vector3* pDstPos,
            Vector3* pSrcNorm, Vector3* pDstNorm,
            Vector4* pSrcTan, Vector4* pDstTan,
            Matrix4x4* pMat, Matrix4x4* pNormMat, bool sameNormMat, uint uBoneCount,
            Matrix4x4* fallback, Matrix4x4* normalFallback)
        {
            bool hasNormals = pDstNorm != null;
            bool hasTangents = pDstTan != null;
            float minX = 0f, minY = 0f, minZ = 0f, maxX = 0f, maxY = 0f, maxZ = 0f;
            for (int i = 0; i < count; i++)
            {
                var v = pSrcPos[i];
                BoneWeight* w = pWeights + i;
                int i0 = w->boneIndex0;
                float px, py, pz;
                if (w->weight0 > 0f && (uint)i0 < uBoneCount)
                    TransformSingleBone(pMat + i0, pNormMat + i0, sameNormMat, v.x, v.y, v.z, hasNormals, pSrcNorm, pDstNorm, hasTangents, pSrcTan, pDstTan, i, out px, out py, out pz);
                else
                    TransformSingleBone(fallback, normalFallback, sameNormMat, v.x, v.y, v.z, hasNormals, pSrcNorm, pDstNorm, hasTangents, pSrcTan, pDstTan, i, out px, out py, out pz);
                pDstPos[i] = new Vector3(px, py, pz);
                ExpandBounds(i, px, py, pz, ref minX, ref minY, ref minZ, ref maxX, ref maxY, ref maxZ);
            }
            return Mesh.BoundsOf(new Vector3(minX, minY, minZ), new Vector3(maxX, maxY, maxZ));
        }

        static unsafe Bounds SkinFixed2(
            BoneWeight* pWeights, int count,
            Vector3* pSrcPos, Vector3* pDstPos,
            Vector3* pSrcNorm, Vector3* pDstNorm,
            Vector4* pSrcTan, Vector4* pDstTan,
            Matrix4x4* pMat, Matrix4x4* pNormMat, bool sameNormMat, uint uBoneCount,
            Matrix4x4* fallback, Matrix4x4* normalFallback)
        {
            bool hasNormals = pDstNorm != null;
            bool hasTangents = pDstTan != null;
            float minX = 0f, minY = 0f, minZ = 0f, maxX = 0f, maxY = 0f, maxZ = 0f;
            for (int i = 0; i < count; i++)
            {
                var v = pSrcPos[i];
                BoneWeight* w = pWeights + i;
                float w0 = w->weight0, w1 = w->weight1;
                int i0 = w->boneIndex0, i1 = w->boneIndex1;
                float px, py, pz;
                if (w0 == 1f && (uint)i0 < uBoneCount && w1 <= 0f)
                {
                    TransformSingleBone(pMat + i0, pNormMat + i0, sameNormMat, v.x, v.y, v.z, hasNormals, pSrcNorm, pDstNorm, hasTangents, pSrcTan, pDstTan, i, out px, out py, out pz);
                }
                else
                {
                    float snx = 0f, sny = 0f, snz = 0f, stx = 0f, sty = 0f, stz = 0f, tw = 0f;
                    if (hasNormals) { var sn = pSrcNorm[i]; snx = sn.x; sny = sn.y; snz = sn.z; }
                    if (hasTangents) { var st = pSrcTan[i]; stx = st.x; sty = st.y; stz = st.z; tw = st.w; }
                    px = 0f; py = 0f; pz = 0f;
                    float nx = 0f, ny = 0f, nz = 0f, tx = 0f, ty = 0f, tz = 0f, total = 0f;
                    if (w0 > 0f && (uint)i0 < uBoneCount)
                    {
                        AccumulateBone(pMat + i0, pNormMat + i0, sameNormMat, w0, v.x, v.y, v.z, hasNormals, snx, sny, snz, hasTangents, stx, sty, stz, ref px, ref py, ref pz, ref nx, ref ny, ref nz, ref tx, ref ty, ref tz);
                        total += w0;
                    }
                    if (w1 > 0f && (uint)i1 < uBoneCount)
                    {
                        AccumulateBone(pMat + i1, pNormMat + i1, sameNormMat, w1, v.x, v.y, v.z, hasNormals, snx, sny, snz, hasTangents, stx, sty, stz, ref px, ref py, ref pz, ref nx, ref ny, ref nz, ref tx, ref ty, ref tz);
                        total += w1;
                    }
                    if (total <= 0f)
                    {
                        TransformSingleBone(fallback, normalFallback, sameNormMat, v.x, v.y, v.z, hasNormals, pSrcNorm, pDstNorm, hasTangents, pSrcTan, pDstTan, i, out px, out py, out pz);
                    }
                    else
                    {
                        if (total < 0.999f)
                        {
                            px /= total; py /= total; pz /= total;
                            if (hasNormals) { nx /= total; ny /= total; nz /= total; }
                            if (hasTangents) { tx /= total; ty /= total; tz /= total; }
                        }
                        if (hasNormals) pDstNorm[i] = new Vector3(nx, ny, nz);
                        if (hasTangents) pDstTan[i] = new Vector4(tx, ty, tz, tw);
                    }
                }
                pDstPos[i] = new Vector3(px, py, pz);
                ExpandBounds(i, px, py, pz, ref minX, ref minY, ref minZ, ref maxX, ref maxY, ref maxZ);
            }
            return Mesh.BoundsOf(new Vector3(minX, minY, minZ), new Vector3(maxX, maxY, maxZ));
        }

        static unsafe Bounds SkinFixed4(
            BoneWeight* pWeights, int count,
            Vector3* pSrcPos, Vector3* pDstPos,
            Vector3* pSrcNorm, Vector3* pDstNorm,
            Vector4* pSrcTan, Vector4* pDstTan,
            Matrix4x4* pMat, Matrix4x4* pNormMat, bool sameNormMat, uint uBoneCount,
            Matrix4x4* fallback, Matrix4x4* normalFallback)
        {
            bool hasNormals = pDstNorm != null;
            bool hasTangents = pDstTan != null;
            float minX = 0f, minY = 0f, minZ = 0f, maxX = 0f, maxY = 0f, maxZ = 0f;
            for (int i = 0; i < count; i++)
            {
                var v = pSrcPos[i];
                BoneWeight* w = pWeights + i;
                float w0 = w->weight0, w1 = w->weight1, w2 = w->weight2, w3 = w->weight3;
                int i0 = w->boneIndex0;
                float px, py, pz;
                if (w0 == 1f && (uint)i0 < uBoneCount && w1 <= 0f && w2 <= 0f && w3 <= 0f)
                {
                    TransformSingleBone(pMat + i0, pNormMat + i0, sameNormMat, v.x, v.y, v.z, hasNormals, pSrcNorm, pDstNorm, hasTangents, pSrcTan, pDstTan, i, out px, out py, out pz);
                }
                else
                {
                    float snx = 0f, sny = 0f, snz = 0f, stx = 0f, sty = 0f, stz = 0f, tw = 0f;
                    if (hasNormals) { var sn = pSrcNorm[i]; snx = sn.x; sny = sn.y; snz = sn.z; }
                    if (hasTangents) { var st = pSrcTan[i]; stx = st.x; sty = st.y; stz = st.z; tw = st.w; }
                    px = 0f; py = 0f; pz = 0f;
                    float nx = 0f, ny = 0f, nz = 0f, tx = 0f, ty = 0f, tz = 0f, total = 0f;
                    if (w0 > 0f && (uint)i0 < uBoneCount)
                    {
                        AccumulateBone(pMat + i0, pNormMat + i0, sameNormMat, w0, v.x, v.y, v.z, hasNormals, snx, sny, snz, hasTangents, stx, sty, stz, ref px, ref py, ref pz, ref nx, ref ny, ref nz, ref tx, ref ty, ref tz);
                        total += w0;
                    }
                    if (w1 > 0f)
                    {
                        int i1 = w->boneIndex1;
                        if ((uint)i1 < uBoneCount)
                        {
                            AccumulateBone(pMat + i1, pNormMat + i1, sameNormMat, w1, v.x, v.y, v.z, hasNormals, snx, sny, snz, hasTangents, stx, sty, stz, ref px, ref py, ref pz, ref nx, ref ny, ref nz, ref tx, ref ty, ref tz);
                            total += w1;
                        }
                    }
                    if (w2 > 0f)
                    {
                        int i2 = w->boneIndex2;
                        if ((uint)i2 < uBoneCount)
                        {
                            AccumulateBone(pMat + i2, pNormMat + i2, sameNormMat, w2, v.x, v.y, v.z, hasNormals, snx, sny, snz, hasTangents, stx, sty, stz, ref px, ref py, ref pz, ref nx, ref ny, ref nz, ref tx, ref ty, ref tz);
                            total += w2;
                        }
                    }
                    if (w3 > 0f)
                    {
                        int i3 = w->boneIndex3;
                        if ((uint)i3 < uBoneCount)
                        {
                            AccumulateBone(pMat + i3, pNormMat + i3, sameNormMat, w3, v.x, v.y, v.z, hasNormals, snx, sny, snz, hasTangents, stx, sty, stz, ref px, ref py, ref pz, ref nx, ref ny, ref nz, ref tx, ref ty, ref tz);
                            total += w3;
                        }
                    }
                    if (total <= 0f)
                    {
                        TransformSingleBone(fallback, normalFallback, sameNormMat, v.x, v.y, v.z, hasNormals, pSrcNorm, pDstNorm, hasTangents, pSrcTan, pDstTan, i, out px, out py, out pz);
                    }
                    else
                    {
                        if (total < 0.999f)
                        {
                            px /= total; py /= total; pz /= total;
                            if (hasNormals) { nx /= total; ny /= total; nz /= total; }
                            if (hasTangents) { tx /= total; ty /= total; tz /= total; }
                        }
                        if (hasNormals) pDstNorm[i] = new Vector3(nx, ny, nz);
                        if (hasTangents) pDstTan[i] = new Vector4(tx, ty, tz, tw);
                    }
                }
                pDstPos[i] = new Vector3(px, py, pz);
                ExpandBounds(i, px, py, pz, ref minX, ref minY, ref minZ, ref maxX, ref maxY, ref maxZ);
            }
            return Mesh.BoundsOf(new Vector3(minX, minY, minZ), new Vector3(maxX, maxY, maxZ));
        }

        static unsafe Bounds SkinVariable(
            MeshSkinWeightData runtimeWeights, int count,
            Vector3* pSrcPos, Vector3* pDstPos,
            Vector3* pSrcNorm, Vector3* pDstNorm,
            Vector4* pSrcTan, Vector4* pDstTan,
            Matrix4x4* pMat, Matrix4x4* pNormMat, bool sameNormMat, uint uBoneCount,
            Matrix4x4* fallback, Matrix4x4* normalFallback, int maxBones)
        {
            bool hasNormals = pDstNorm != null;
            bool hasTangents = pDstTan != null;
            int countsLen = runtimeWeights.Counts.Length;
            float minX = 0f, minY = 0f, minZ = 0f, maxX = 0f, maxY = 0f, maxZ = 0f;
            fixed (byte* pCounts = runtimeWeights.Counts)
            fixed (int* pOffsets = runtimeWeights.Offsets)
            fixed (BoneWeight1* pInfluences = runtimeWeights.Weights)
            {
                for (int i = 0; i < count; i++)
                {
                    var v = pSrcPos[i];
                    float snx = 0f, sny = 0f, snz = 0f, stx = 0f, sty = 0f, stz = 0f, tw = 0f;
                    if (hasNormals) { var sn = pSrcNorm[i]; snx = sn.x; sny = sn.y; snz = sn.z; }
                    if (hasTangents) { var st = pSrcTan[i]; stx = st.x; sty = st.y; stz = st.z; tw = st.w; }
                    float px = 0f, py = 0f, pz = 0f;
                    float nx = 0f, ny = 0f, nz = 0f, tx = 0f, ty = 0f, tz = 0f, total = 0f;
                    int infCount = i < countsLen ? pCounts[i] : 0;
                    int limit = Math.Min(maxBones, infCount);
                    if (limit > 0)
                    {
                        BoneWeight1* row = pInfluences + pOffsets[i];
                        for (int k = 0; k < limit; k++)
                        {
                            float weight = row[k].weight;
                            int index = row[k].boneIndex;
                            if (weight <= 0f || (uint)index >= uBoneCount) continue;
                            if (maxBones == 1) weight = 1f;
                            AccumulateBone(pMat + index, pNormMat + index, sameNormMat, weight, v.x, v.y, v.z, hasNormals, snx, sny, snz, hasTangents, stx, sty, stz, ref px, ref py, ref pz, ref nx, ref ny, ref nz, ref tx, ref ty, ref tz);
                            total += weight;
                        }
                    }
                    if (total <= 0f)
                    {
                        TransformSingleBone(fallback, normalFallback, sameNormMat, v.x, v.y, v.z, hasNormals, pSrcNorm, pDstNorm, hasTangents, pSrcTan, pDstTan, i, out px, out py, out pz);
                    }
                    else
                    {
                        if (total < 0.999f)
                        {
                            px /= total; py /= total; pz /= total;
                            if (hasNormals) { nx /= total; ny /= total; nz /= total; }
                            if (hasTangents) { tx /= total; ty /= total; tz /= total; }
                        }
                        if (hasNormals) pDstNorm[i] = new Vector3(nx, ny, nz);
                        if (hasTangents) pDstTan[i] = new Vector4(tx, ty, tz, tw);
                    }
                    pDstPos[i] = new Vector3(px, py, pz);
                    ExpandBounds(i, px, py, pz, ref minX, ref minY, ref minZ, ref maxX, ref maxY, ref maxZ);
                }
            }
            return Mesh.BoundsOf(new Vector3(minX, minY, minZ), new Vector3(maxX, maxY, maxZ));
        }

        /// <summary>The object matrix of a bone-skinned mesh, which its object motion follows: its
        /// actual root bone's (rootBone, else the renderer's own transform) position and rotation,
        /// without scale (the skin's scale is in its pose). Moving only the root bone moves the
        /// skin; moving the renderer apart from its bones does not (Unity 6000.0.71f1,
        /// tests/projects/urp motion_blur_skinned_root, motion_blur_skinned_renderer,
        /// motion_blur_skinned_root_scale).</summary>
        internal override bool HasDynamicMotionMatrix => true;

        internal override Matrix4x4 MotionMatrix
        {
            get
            {
                if (!IsSkinned) return base.MotionMatrix;
                var root = m_RootBone != null ? m_RootBone : transform;
                root.GetPositionAndRotation(out var position, out var rotation);
                return Matrix4x4.TRS(position, rotation, Vector3.one);
            }
        }

        // The authored local bound belongs to rootBone, falling back to the renderer transform.
        // It is independent of the drawing matrix (bone-skinned geometry is already in world space).
        Matrix4x4 RootMatrix => (m_RootBone != null ? m_RootBone : transform).localToWorldMatrix;

        /// <summary>Only the rigid single-bone dynamic bound is measured here. This computes a
        /// bone-space envelope once from the authored vertices/bind pose, never from a sampled
        /// deformed mesh. Multi-bone deformation, blend shapes and cloth need separate measurements.</summary>
        bool RigidBounds(out Bounds local)
        {
            local = default;
            var mesh = m_Mesh;
            if (mesh == null || mesh.m_UnmeasuredSkinBoundsMutation) return false;
            if (m_RigidSource != mesh || m_RigidVertices != mesh.m_Vertices ||
                m_RigidWeights != mesh.m_BoneWeights || m_RigidBindposeVersion != mesh.BindposeVersion ||
                m_RigidPositionsVersion != mesh.m_PositionsVersion)
            {
                m_RigidSource = mesh;
                m_RigidVertices = mesh.m_Vertices;
                m_RigidWeights = mesh.m_BoneWeights;
                m_RigidBindposeVersion = mesh.BindposeVersion;
                m_RigidPositionsVersion = mesh.m_PositionsVersion;
                var bindposes = mesh.BindposeData.AsSpan();
                m_Rigid = mesh.vertexCount > 0 && m_RigidWeights?.Length == mesh.vertexCount &&
                    bindposes.Length == 1 && mesh.blendShapeCount == 0;
                if (m_Rigid)
                {
                    var bind = bindposes[0];
                    var lo = Vector3.positiveInfinity;
                    var hi = Vector3.negativeInfinity;
                    for (int i = 0; i < m_RigidVertices.Length; i++)
                    {
                        var w = m_RigidWeights[i];
                        if (w.boneIndex0 != 0 || w.weight0 != 1f || w.weight1 != 0f || w.weight2 != 0f || w.weight3 != 0f)
                        { m_Rigid = false; break; }
                        var v = bind.MultiplyPoint3x4(m_RigidVertices[i]);
                        lo = Vector3.Min(lo, v);
                        hi = Vector3.Max(hi, v);
                    }
                    m_RigidBoneBounds.SetMinMax(lo, hi);
                }
            }
            if (!m_Rigid || mesh.blendShapeCount != 0 || m_Bones.Length != 1 || m_Bones[0] == null || GetComponent<Cloth>() != null) return false;
            local = TransformBounds(m_RigidBoneBounds, RootMatrix.inverseDoublePrecision * m_Bones[0].localToWorldMatrix);
            return true;
        }

        void EnsureLocalBounds()
        {
            if (m_HasLocalBounds || m_Mesh == null) return;
            m_ExactLocalBounds = RigidBounds(out m_LocalBounds);
            if (!m_ExactLocalBounds) m_LocalBounds = m_Mesh.bounds;
            m_HasLocalBounds = true;
        }

        internal bool HasMeasuredCullingBounds
        {
            get
            {
                if (!Compat.SkinnedBoundsMeasured) return false;
                EnsureLocalBounds();
                return m_UpdateWhenOffscreen ? RigidBounds(out _) :
                    m_AuthoredLocalBounds || m_ExactLocalBounds && RigidBounds(out _);
            }
        }

        /// <summary>Non-mutating check of <see cref="HasMeasuredCullingBounds"/> used during
        /// registration/metadata updates before any camera or script queries bounds, so lazy
        /// <see cref="EnsureLocalBounds"/> is never triggered prematurely.</summary>
        internal bool CachedHasMeasuredCullingBounds
        {
            get
            {
                if (!Compat.SkinnedBoundsMeasured || !m_HasLocalBounds) return false;
                if (m_UpdateWhenOffscreen)
                    return m_Rigid && m_Mesh != null && !m_Mesh.m_UnmeasuredSkinBoundsMutation
                        && m_Mesh.blendShapeCount == 0 && m_Bones.Length == 1 && m_Bones[0] != null;
                return m_AuthoredLocalBounds || (m_ExactLocalBounds && m_Rigid);
            }
        }

        internal void ReportBoundsLimitation()
        {
            if (HasMeasuredCullingBounds || m_Mesh == null) return;
            Stubs.Ignored("SkinnedMeshRenderer bounds outside measured support",
                "root-space culling bounds are measured for the Unity 6000.0 release family with authored local bounds, " +
                "or a rigid single-bone mesh. Offscreen bounds updates for multi-bone, blend-shape and cloth meshes " +
                "and automatic bounds after raw vertex/weight buffer edits or for other runtime meshes remain unsupported; " +
                "provide localBounds and disable updateWhenOffscreen");
        }

        internal override Bounds GetLocalBounds()
        {
            if (!Compat.SkinnedBoundsMeasured) return m_Mesh != null ? m_Mesh.bounds : default;
            EnsureLocalBounds();
            if (m_UpdateWhenOffscreen && RigidBounds(out var dynamicBounds)) return dynamicBounds;
            ReportBoundsLimitation();
            return m_LocalBounds;
        }

        internal override void SetLocalBounds(Bounds value)
        {
            if (!Compat.SkinnedBoundsMeasured) { base.SetLocalBounds(value); return; }
            m_LocalBounds = value;
            m_HasLocalBounds = m_ExactLocalBounds = m_AuthoredLocalBounds = true;
            // Unlike transform/root changes, a local-bounds write invalidates cached world bounds.
            m_CullingBounds = null;
            RenderWorldNative.InvalidateDynamicSync();
        }

        internal override void ResetLocalBoundsCore()
        {
            // Measured: the skinned local bound survives Renderer.ResetLocalBounds.
            if (!Compat.SkinnedBoundsMeasured) base.ResetLocalBoundsCore();
        }

        internal override Bounds GetWorldBounds()
        {
            if (!Compat.SkinnedBoundsMeasured) return base.GetWorldBounds();
            if (!HasMeasuredCullingBounds)
            {
                // A renderer created at runtime keeps its first-queried local bound in root space
                // even when that bound is only the mesh's (multi-bone) or outlived its mesh
                // (skinnedbounds static/swap). A loaded renderer without an authored bound has
                // only its mesh-space bounds, so it keeps the renderer-space fallback.
                return m_HasLocalBounds && !m_Deserialized ? TransformBoundsToWorld(localBounds, RootMatrix) : base.GetWorldBounds();
            }
            if (!m_UpdateWhenOffscreen && m_Enabled && gameObject.activeInHierarchy)
            {
                // The first query (including after a local-bounds write) captures this box until
                // culling refreshes it, even if animation changes the root later in the frame.
                if (m_CullingBounds is { } cached) return cached;
                var world = TransformBoundsToWorld(localBounds, RootMatrix);
                m_CullingBounds = world;
                return world;
            }
            return TransformBoundsToWorld(localBounds, RootMatrix);
        }

        internal override void PrepareCullingBounds()
        {
            if (!Compat.SkinnedBoundsMeasured) return;
            ReportBoundsLimitation();
            if (!HasMeasuredCullingBounds) { m_CullingBounds = null; return; }
            m_CullingBounds = TransformBoundsToWorld(localBounds, RootMatrix);
        }

        /// <summary>The mesh has bones to skin it by.</summary>
        internal bool IsBoneSkinned => IsSkinned;

        /// <summary>The skinned pose in world space, when the mesh has bones.</summary>
        internal bool SkinnedPose(out Vector3[] positions, out Vector3[] normals)
        {
            using var engineReads = Mesh.EngineReads();
            positions = null;
            normals = null;
            if (!IsSkinned) return false;
            var deformed = Deform(now: true);
            positions = deformed.vertices;
            var n = deformed.normals;
            normals = n != null && n.Length == positions.Length ? n : null;
            return true;
        }

        internal override void CollectDraws(FrameBuilder.CameraContext camera, List<FrameBuilder.DrawItem> into)
        {
            var mesh = DrawGeometry(out var model);
            if (mesh != null) FrameBuilder.AddMeshDraws(this, mesh, model, Color.white, camera, into);
        }

        /// <summary>The pose as it is now (a particle system's emission shape): the drawn
        /// geometry skinned apart from the pass's skin, once a frame (again after another skin was
        /// made now, by BakeMesh or a forced draw). The Editor's emission takes a bone moved before it
        /// (tests/projects/particlemeshshape <c>skinned/bone</c>).</summary>
        internal Mesh CurrentGeometry(out Matrix4x4 model) => Geometry(out model, now: true, reuse: true);

        // World-space skinning submits an identity model. Keep the renderer's winding even
        // when its transform was applied to the vertices; local-buffer skinning already has it.
        internal override bool DrawFlipWinding(in Matrix4x4 model) => Compat.RenderingMeasured
            && ((transform.localToWorldMatrix.determinant < 0) != (model.determinant < 0));

        internal override Mesh DrawGeometry(out Matrix4x4 model) => Geometry(out model, forceMatrixRecalculationPerRender, false);

        Mesh Geometry(out Matrix4x4 model, bool now, bool reuse)
        {
            model = transform.localToWorldMatrix;
            if (m_Mesh == null) return null;
            // A simulating cloth draws its particles instead.
            if (ClothWorld.HasAny)
            {
                var cloth = GetComponent<Cloth>();
                if (cloth != null && cloth.m_Active && cloth.enabled)
                {
                    var clothMesh = cloth.RenderMesh();
                    if (clothMesh != null)
                    {
                        model = cloth.RenderMatrix;
                        return clothMesh;
                    }
                }
            }
            if (!IsSkinned)
            {
                return HasShapes || m_GraphicsOutputRequested ? Deform(now, reuse) : m_Mesh;
            }
            model = m_GraphicsOutputRequested && !now ? SkinRoot.localToWorldMatrix : Matrix4x4.identity;
            // forceMatrixRecalculationPerRender "must be set ... to manually render a skinned mesh
            // multiple times within a single update" (the Scripting API): each draw then skins now,
            // apart from the pass's skin (measured: renderapi prevskin.force.forced).
            return Deform(now, reuse);
        }

        public void BakeMesh(Mesh mesh) => BakeMesh(mesh, false);

        ManagedBlendShapeTerm[] m_BakeBlendTerms;

        /// <summary>The current pose in the renderer's space (with its scale only when asked).</summary>
        public unsafe void BakeMesh(Mesh mesh, bool useScale)
        {
            using var engineReads = Mesh.EngineReads();
            if (mesh == null) throw new ArgumentNullException(nameof(mesh), "The mesh to bake into is null");
            if (m_Mesh == null) return;
            var t = transform;
            var toLocal = useScale ? t.worldToLocalMatrix : Matrix4x4.TRS(t.position, t.rotation, Vector3.one).inverseDoublePrecision;
            if (IsSkinned)
            {
                BakeSkinnedMesh(mesh, toLocal);
                return;
            }
            var source = HasShapes ? Deform(now: true) : m_Mesh;
            source.EnsureModelLoaded();
            m_Mesh.EnsureModelLoaded();
            var fromSource = useScale ? Matrix4x4.identity : Matrix4x4.Scale(t.lossyScale);

            if (ReferenceEquals(mesh, m_Mesh) || ReferenceEquals(mesh, source))
            {
                BakeMeshAliased(mesh, source, fromSource);
                return;
            }

            mesh.Clear();
            int count = source.m_Vertices.Length;
            var dstVerts = mesh.PrepareBakeVertices(count);
            bool hasNorms = count > 0 && source.m_Normals != null && source.m_Normals.Length == count;
            bool hasTans = count > 0 && source.m_Tangents != null && source.m_Tangents.Length == count;

            if (count > 0 && SkinningNative.HasTransformVertices)
            {
                bool keepZeroNorms = !hasNorms && mesh.m_Normals != null;
                bool keepZeroTans = !hasTans && mesh.m_Tangents != null;
                var dstNorms = hasNorms || keepZeroNorms ? mesh.PrepareBakeNormals(count) : null;
                var dstTans = hasTans || keepZeroTans ? mesh.PrepareBakeTangents(count) : null;
                if (keepZeroNorms) Array.Clear(dstNorms);
                if (keepZeroTans) Array.Clear(dstTans);
                if (SkinningNative.TryTransformVertices(
                    count, fromSource,
                    source.m_Vertices, dstVerts,
                    hasNorms ? source.m_Normals : null, hasNorms ? dstNorms : null,
                    hasTans ? source.m_Tangents : null, hasTans ? dstTans : null,
                    out var bounds))
                {
                    mesh.AdoptDeformedGeometry(dstVerts, dstNorms, dstTans, bounds);
                    mesh.CopyUV0ForBake(m_Mesh);
                    mesh.CopyColorsForBake(m_Mesh);
                    mesh.CopyTriangleSubMeshesForBake(m_Mesh);
                    return;
                }
            }

            if (count > 0)
            {
                fixed (Vector3* src = source.m_Vertices, dst = dstVerts)
                {
                    for (int i = 0; i < count; i++) dst[i] = MulPoint3x4(&fromSource, src[i]);
                }
            }
            mesh.AdoptVertices(dstVerts);

            // Normals and tangents as the matrices take them, not renormalized (as Unity's).
            if (hasNorms)
            {
                var dstNorms = mesh.PrepareBakeNormals(count);
                fixed (Vector3* src = source.m_Normals, dst = dstNorms)
                {
                    for (int i = 0; i < count; i++) dst[i] = MulVec(&fromSource, src[i]);
                }
                mesh.AdoptNormals(dstNorms);
            }
            if (hasTans)
            {
                var dstTans = mesh.PrepareBakeTangents(count);
                fixed (Vector4* src = source.m_Tangents, dst = dstTans)
                {
                    for (int i = 0; i < count; i++)
                    {
                        var st = src[i];
                        var d = MulVec(&fromSource, new Vector3(st.x, st.y, st.z));
                        dst[i] = new Vector4(d.x, d.y, d.z, st.w);
                    }
                }
                mesh.AdoptTangents(dstTans);
            }
            mesh.CopyUV0ForBake(m_Mesh);
            mesh.CopyColorsForBake(m_Mesh);
            mesh.CopyTriangleSubMeshesForBake(m_Mesh);
        }

        void BakeSkinnedMesh(Mesh mesh, in Matrix4x4 toLocal)
        {
            var srcMesh = m_Mesh;
            srcMesh.EnsureModelLoaded();
            FitWeights();
            var blendWeights = CollectionsMarshal.AsSpan(m_BlendShapeWeights);
            bool clampWeights = srcMesh.blendShapeCount > 0 && Compat.BlendShapeBuffersMeasured && UnityEditor.PlayerSettings.LegacyClampBlendShapeWeightsFast;
            int maxBones = MaxBones;

            // Assemble bone matrices directly in the renderer's bake space (toLocal * boneWorld * bindpose),
            // matching Unity's BakeMesh (including singular zero bindposes staying zero instead of picking
            // up toLocal's translation). Leave m_NowSkinCache invalid so world-space Deform(now: true)
            // never reuses bake-space matrices.
            m_NowFrame = -1;
            m_NowSkinCache.Valid = false;
            UpdateBoneMatricesInto(srcMesh, applyTarget: true, toLocal, toLocal, ref m_NowSkinCache);
            m_NowSkinCache.Valid = false;

            var srcPositions = srcMesh.m_Vertices;
            int count = srcPositions.Length;
            var srcNormals = count > 0 && srcMesh.m_Normals != null && srcMesh.m_Normals.Length == count ? srcMesh.m_Normals : null;
            var srcTangents = count > 0 && srcMesh.m_Tangents != null && srcMesh.m_Tangents.Length == count ? srcMesh.m_Tangents : null;

            if (ReferenceEquals(mesh, srcMesh))
            {
                var dstVerts = new Vector3[count];
                var dstNorms = srcNormals != null ? new Vector3[count] : null;
                var dstTans = srcTangents != null ? new Vector4[count] : null;
                var bounds = SkinBakeTarget(srcMesh, blendWeights, clampWeights, maxBones,
                    srcPositions, dstVerts, srcNormals, dstNorms, srcTangents, dstTans);
                var uv = srcMesh.uv;
                var colors = srcMesh.colors;
                int subCount = srcMesh.subMeshCount;
                var tris = new int[subCount][];
                for (int s = 0; s < subCount; s++)
                    tris[s] = srcMesh.GetTopology(s) == MeshTopology.Triangles ? srcMesh.GetTriangles(s) : Array.Empty<int>();
                mesh.Clear();
                mesh.AdoptDeformedGeometry(dstVerts, dstNorms, dstTans, bounds);
                mesh.uv = uv;
                mesh.colors = colors;
                mesh.subMeshCount = subCount;
                for (int s = 0; s < subCount; s++) mesh.SetTriangles(tris[s], s);
                return;
            }

            mesh.Clear();
            var bakedVerts = mesh.PrepareBakeVertices(count);
            bool keepZeroNorms = srcNormals == null && mesh.m_Normals != null;
            bool keepZeroTans = srcTangents == null && mesh.m_Tangents != null;
            var bakedNorms = srcNormals != null || keepZeroNorms ? mesh.PrepareBakeNormals(count) : null;
            var bakedTans = srcTangents != null || keepZeroTans ? mesh.PrepareBakeTangents(count) : null;
            if (keepZeroNorms) Array.Clear(bakedNorms);
            if (keepZeroTans) Array.Clear(bakedTans);

            var bakedBounds = count > 0
                ? SkinBakeTarget(srcMesh, blendWeights, clampWeights, maxBones,
                    srcPositions, bakedVerts, srcNormals, srcNormals != null ? bakedNorms : null,
                    srcTangents, srcTangents != null ? bakedTans : null)
                : default;
            mesh.AdoptDeformedGeometry(bakedVerts, bakedNorms, bakedTans, bakedBounds);
            mesh.CopyUV0ForBake(srcMesh);
            mesh.CopyColorsForBake(srcMesh);
            mesh.CopyTriangleSubMeshesForBake(srcMesh);
        }

        Bounds SkinBakeTarget(
            Mesh srcMesh, ReadOnlySpan<float> blendWeights, bool clampWeights, int maxBones,
            Vector3[] srcPositions, Vector3[] dstPositions,
            Vector3[] srcNormals, Vector3[] dstNormals,
            Vector4[] srcTangents, Vector4[] dstTangents)
        {
            var matrices = m_NowSkinCache.Matrices;
            int boneCount = m_NowSkinCache.BoneCount;
            var fallback = m_NowSkinCache.Fallback;
            if (SkinningNative.Enabled)
            {
                int blendTermCount = srcMesh.blendShapeCount > 0
                    ? srcMesh.ResolveBlendShapeTerms(blendWeights, srcPositions.Length, clampWeights, ref m_BakeBlendTerms)
                    : 0;
                var varWeights = srcMesh.VariableSkinningWeights;
                var fixedWeights = varWeights == null ? srcMesh.FixedSkinningWeights : null;
                if (SkinningNative.TrySkinMesh(
                    srcPositions.Length, true, true,
                    srcPositions, dstPositions, srcNormals, dstNormals, srcTangents, dstTangents,
                    fixedWeights, varWeights,
                    matrices, matrices, boneCount, fallback, fallback, maxBones,
                    m_BakeBlendTerms, blendTermCount, out var bounds))
                {
                    return bounds;
                }
            }
            if (srcMesh.HasActiveBlendShapes(blendWeights))
            {
                Array.Copy(srcPositions, dstPositions, srcPositions.Length);
                if (srcNormals != null && dstNormals != null) Array.Copy(srcNormals, dstNormals, srcPositions.Length);
                if (srcTangents != null && dstTangents != null) Array.Copy(srcTangents, dstTangents, srcPositions.Length);
                srcMesh.AddBlendShapes(blendWeights, dstPositions, dstNormals, dstTangents);
                return SkinVertices(srcMesh, dstPositions, dstPositions, dstNormals, dstNormals, dstTangents, dstTangents,
                    matrices, matrices, boneCount, fallback, fallback, maxBones);
            }
            return SkinVertices(srcMesh, srcPositions, dstPositions, srcNormals, dstNormals, srcTangents, dstTangents,
                matrices, matrices, boneCount, fallback, fallback, maxBones);
        }

        void BakeMeshAliased(Mesh mesh, Mesh source, Matrix4x4 fromSource)
        {
            var vertices = (Vector3[])source.m_Vertices.Clone();
            for (int i = 0; i < vertices.Length; i++) vertices[i] = fromSource.MultiplyPoint3x4(vertices[i]);
            var normals = source.normals;
            if (normals != null && normals.Length == vertices.Length)
                for (int i = 0; i < normals.Length; i++) normals[i] = fromSource.MultiplyVector(normals[i]);
            else
                normals = null;
            var tangents = source.tangents;
            if (tangents != null && tangents.Length == vertices.Length)
            {
                for (int i = 0; i < tangents.Length; i++)
                {
                    var d = fromSource.MultiplyVector(tangents[i]);
                    tangents[i] = new Vector4(d.x, d.y, d.z, tangents[i].w);
                }
            }
            else
            {
                tangents = null;
            }
            var uv = m_Mesh.uv;
            var colors = m_Mesh.colors;
            int subCount = m_Mesh.subMeshCount;
            var tris = new int[subCount][];
            for (int s = 0; s < subCount; s++)
                tris[s] = m_Mesh.GetTopology(s) == MeshTopology.Triangles ? m_Mesh.GetTriangles(s) : Array.Empty<int>();
            mesh.Clear();
            mesh.vertices = vertices;
            if (normals != null) mesh.normals = normals;
            if (tangents != null) mesh.tangents = tangents;
            mesh.uv = uv;
            mesh.colors = colors;
            mesh.subMeshCount = subCount;
            for (int s = 0; s < subCount; s++) mesh.SetTriangles(tris[s], s);
            mesh.UpdateBounds();
        }

        internal override void OnEngineDestroy()
        {
            base.OnEngineDestroy();
            if (m_Skinned != null) DestroyImmediate(m_Skinned);
            if (m_SkinnedNow != null) DestroyImmediate(m_SkinnedNow);
            m_Skinned = m_SkinnedNow = null;
            m_SkinCache = default;
            m_NowSkinCache = default;
            m_NativeBoneRefs = null;
            m_NativeBoneSource = null;
            m_NativeBoneTopologyVersion = long.MinValue;
            m_NativeBoneCount = 0;
            DropPreviousSkin();
            RemoveBufferUser(this);
        }

        internal override void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            ReadRendererData(body, resolver);
            m_Deserialized = true;
            var mesh = body.Ref("m_Mesh");
            m_Mesh = mesh.IsNull ? null : resolver.Resolve(mesh, typeof(Mesh)) as Mesh;
            var bones = new List<Transform>();
            foreach (var item in body.Get("m_Bones")?.Seq() ?? Array.Empty<YNode>())
            {
                var r = item.AsRef();
                bones.Add(r.IsNull ? null : resolver.Resolve(r, typeof(Transform)) as Transform);
            }
            m_Bones = bones.ToArray();
            var root = body.Ref("m_RootBone");
            m_RootBone = root.IsNull ? null : resolver.Resolve(root, typeof(Transform)) as Transform;
            m_Quality = (SkinQuality)body.Int("m_Quality");
            m_UpdateWhenOffscreen = body.Bool("m_UpdateWhenOffscreen");
            m_SkinnedMotionVectors = body.Bool("m_SkinnedMotionVectors", true);
            var aabb = body.Get("m_AABB");
            if (aabb != null && Compat.SkinnedBoundsMeasured)
            {
                m_LocalBounds = new Bounds(aabb.Vector3("m_Center"), aabb.Vector3("m_Extent") * 2f);
                m_HasLocalBounds = m_ExactLocalBounds = m_AuthoredLocalBounds = true;
            }
            m_BlendShapeWeights.Clear();
            foreach (var item in body.Get("m_BlendShapeWeights")?.Seq() ?? Array.Empty<YNode>()) m_BlendShapeWeights.Add(item.AsFloat());
        }

        /// <summary>What <see cref="ReadSerialized"/> reads (an imported prefab's documents).</summary>
        internal override void WriteSerialized(Unbound.Runtime.UnityYamlWriter.Writer w)
        {
            WriteRendererData(w);
            w.Int("m_Quality", (int)m_Quality);
            w.Bool("m_UpdateWhenOffscreen", m_UpdateWhenOffscreen);
            w.Bool("m_SkinnedMotionVectors", m_SkinnedMotionVectors);
            w.Ref("m_Mesh", m_Mesh);
            w.RefList("m_Bones", m_Bones ?? Array.Empty<Transform>());
            w.Scalars("m_BlendShapeWeights", m_BlendShapeWeights.ConvertAll(Unbound.Runtime.UnityYamlWriter.Writer.Number));
            w.Ref("m_RootBone", m_RootBone);
            if (m_AuthoredLocalBounds)
            {
                w.Key("m_AABB", 1);
                w.Vector3("m_Center", m_LocalBounds.center, 2);
                w.Vector3("m_Extent", m_LocalBounds.extents, 2);
            }
        }

        internal override void CopyFrom(Component source, Func<Object, Object> remap)
        {
            var s = (SkinnedMeshRenderer)source;
            CopyRendererData(s, remap);
            m_Mesh = s.m_Mesh;
            m_LocalBounds = s.m_LocalBounds;
            m_HasLocalBounds = s.m_HasLocalBounds;
            m_ExactLocalBounds = s.m_ExactLocalBounds;
            m_AuthoredLocalBounds = s.m_AuthoredLocalBounds;
            m_Deserialized = s.m_Deserialized;
            m_CullingBounds = null;
            m_Bones = new Transform[s.m_Bones.Length];
            for (int i = 0; i < m_Bones.Length; i++) m_Bones[i] = remap(s.m_Bones[i]) as Transform;
            m_RootBone = remap(s.m_RootBone) as Transform;
            m_Quality = s.m_Quality;
            m_UpdateWhenOffscreen = s.m_UpdateWhenOffscreen;
            m_SkinnedMotionVectors = s.m_SkinnedMotionVectors;
            m_BlendShapeWeights.Clear();
            m_BlendShapeWeights.AddRange(s.m_BlendShapeWeights);
        }
    }
}

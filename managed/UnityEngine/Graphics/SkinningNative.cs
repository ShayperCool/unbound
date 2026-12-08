using System;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using UnityEngine;

namespace Unbound.Runtime
{
    /// <summary>Direct bone reference into <c>TransformWorld</c>, mirroring <c>NativeBoneTransform</c>.</summary>
    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct NativeBoneTransform
    {
        internal TransformHierarchyHeader* Header;
        internal uint Slot;
        internal uint Pad;
    }

    /// <summary>Resolved active blend-shape term mirroring <c>NativeBlendShapeTerm</c>.</summary>
    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct NativeBlendShapeTerm
    {
        internal Vector3* VertsA;
        internal uint VertsALen;
        internal uint Pad0;
        internal Vector3* VertsB;
        internal uint VertsBLen;
        internal uint Pad1;
        internal Vector3* NormsA;
        internal uint NormsALen;
        internal uint Pad2;
        internal Vector3* NormsB;
        internal uint NormsBLen;
        internal uint Pad3;
        internal Vector3* TansA;
        internal uint TansALen;
        internal uint Pad4;
        internal Vector3* TansB;
        internal uint TansBLen;
        internal uint Pad5;
        internal float WeightA;
        internal float WeightB;
    }

    /// <summary>Min/max AABB output mirroring <c>NativeSkinBounds</c>.</summary>
    [StructLayout(LayoutKind.Sequential)]
    internal struct NativeSkinBounds
    {
        internal Vector3 Min;
        internal Vector3 Max;
    }

    /// <summary>Complete mesh deformation job mirroring <c>NativeSkinJob</c>.</summary>
    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct NativeSkinJob
    {
        internal uint VertexCount;
        internal uint Flags;
        internal uint MaxBones;
        internal uint BoneCount;

        internal Vector3* SrcPositions;
        internal Vector3* DstPositions;
        internal Vector3* SrcNormals;
        internal Vector3* DstNormals;
        internal Vector4* SrcTangents;
        internal Vector4* DstTangents;

        internal BoneWeight* FixedWeights;

        internal byte* VarCounts;
        internal uint VarCountsLen;
        internal uint VarInfluencesLen;
        internal int* VarOffsets;
        internal BoneWeight1* VarInfluences;

        internal Matrix4x4* Matrices;
        internal Matrix4x4* NormalMatrices;
        internal Matrix4x4 Fallback;
        internal Matrix4x4 NormalFallback;

        internal NativeBlendShapeTerm* BlendTerms;
        internal uint BlendTermCount;
        internal uint Pad;

        internal NativeSkinBounds* OutBounds;
    }

    /// <summary>Native skinning C function table (<c>crates/unbound-world/src/skinning.rs</c>).</summary>
    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct SkinningApi
    {
        internal const uint CurrentVersion = 1;

        internal uint Version;
        internal uint BoneWeightSize;
        internal uint BoneWeight1Size;
        internal uint BoneTransformSize;
        internal uint BlendTermSize;
        internal uint SkinJobSize;
        internal uint BoundsSize;
        internal uint Pad;

        internal delegate* unmanaged[Cdecl]<
            NativeBoneTransform*, Matrix4x4*, uint, Matrix4x4*, Matrix4x4*, Matrix4x4*,
            int, Matrix4x4*, Matrix4x4*, int, int> AssembleBoneMatricesFromTransforms;

        internal delegate* unmanaged[Cdecl]<
            Matrix4x4*, uint, int*, Matrix4x4*, uint, Matrix4x4*, Matrix4x4*, Matrix4x4*, Matrix4x4*,
            Matrix4x4*, Matrix4x4*, int, int> AssembleBoneMatricesFromSkeleton;

        internal delegate* unmanaged[Cdecl]<NativeSkinJob*, void> SkinMesh;
        internal delegate* unmanaged[Cdecl]<NativeSkinJob*, uint, void> SkinBatch;
        internal delegate* unmanaged[Cdecl]<uint, Vector3*, Vector3*, Vector4*, NativeBlendShapeTerm*, uint, int, void> ApplyBlendShapes;
        internal delegate* unmanaged[Cdecl]<uint, Matrix4x4*, Vector3*, Vector3*, Vector3*, Vector3*, Vector4*, Vector4*, NativeSkinBounds*, int, void> TransformVertices;
    }

    /// <summary>Managed representation of one resolved active blend-shape contribution prior to pinning.</summary>
    internal struct ManagedBlendShapeTerm
    {
        internal Mesh.BlendShapeFrame FrameA;
        internal Mesh.BlendShapeFrame FrameB;
        internal float WeightA;
        internal float WeightB;
    }

    /// <summary>
    /// Managed bridge to native SIMD + parallel skinning kernels in <c>crates/unbound-world</c>.
    /// Falls back transparently to the managed implementation when no native table is installed.
    /// </summary>
    internal static unsafe class SkinningNative
    {
        internal const uint FlagIsSkinned = 1u << 0;
        internal const uint FlagVariableWeights = 1u << 1;
        internal const uint FlagSameNormalMat = 1u << 2;
        internal const uint FlagComputeBounds = 1u << 3;
        internal const uint FlagForceSingleThread = 1u << 4;

        static SkinningApi* s_Api;

        // Internal test toggles for differential native vs managed and parallel vs single-thread checks.
        internal static bool ForceManagedFallback;
        internal static bool ForceSingleThread;

        [ThreadStatic] static ManagedBlendShapeTerm[] t_ManagedTerms;
        [ThreadStatic] static NativeBlendShapeTerm[] t_NativeTerms;
        [ThreadStatic] static GCHandle[] t_Pins;

        internal static bool HasNative => s_Api != null;
        internal static bool Enabled => s_Api != null && !ForceManagedFallback;
        internal static bool HasBatch => Enabled && s_Api->SkinBatch != null;
        internal static bool HasTransformVertices => Enabled && s_Api->TransformVertices != null;

        internal static void Install(void* table)
        {
            if (table == null) return;
            var api = (SkinningApi*)table;
            if (api->Version != SkinningApi.CurrentVersion)
                throw new InvalidOperationException($"native skinning API version {api->Version}, managed expects {SkinningApi.CurrentVersion}");
            int bwSize = Unsafe.SizeOf<BoneWeight>();
            if (api->BoneWeightSize != (uint)bwSize)
                throw new InvalidOperationException($"native BoneWeight size {api->BoneWeightSize}, managed size is {bwSize}");
            int bw1Size = Unsafe.SizeOf<BoneWeight1>();
            if (api->BoneWeight1Size != (uint)bw1Size)
                throw new InvalidOperationException($"native BoneWeight1 size {api->BoneWeight1Size}, managed size is {bw1Size}");
            int btSize = Unsafe.SizeOf<NativeBoneTransform>();
            if (api->BoneTransformSize != (uint)btSize)
                throw new InvalidOperationException($"native bone transform size {api->BoneTransformSize}, managed size is {btSize}");
            int termSize = Unsafe.SizeOf<NativeBlendShapeTerm>();
            if (api->BlendTermSize != (uint)termSize)
                throw new InvalidOperationException($"native blend term size {api->BlendTermSize}, managed size is {termSize}");
            int jobSize = Unsafe.SizeOf<NativeSkinJob>();
            if (api->SkinJobSize != (uint)jobSize)
                throw new InvalidOperationException($"native skin job size {api->SkinJobSize}, managed size is {jobSize}");
            int boundsSize = Unsafe.SizeOf<NativeSkinBounds>();
            if (api->BoundsSize != (uint)boundsSize)
                throw new InvalidOperationException($"native skin bounds size {api->BoundsSize}, managed size is {boundsSize}");
            s_Api = api;
        }

        internal static ManagedBlendShapeTerm[] EnsureManagedTerms(int required)
        {
            var buf = t_ManagedTerms;
            if (buf == null || buf.Length < required)
                t_ManagedTerms = buf = new ManagedBlendShapeTerm[Math.Max(required, 16)];
            return buf;
        }

        internal static void GrowManagedTerms(ref ManagedBlendShapeTerm[] dst, int preserveCount, int required)
        {
            int target = Math.Max(required, 16);
            if (dst == null)
            {
                dst = EnsureManagedTerms(target);
                return;
            }
            if (dst.Length >= target) return;
            int nextLen = Math.Max(target, dst.Length * 2);
            bool isThreadBuf = ReferenceEquals(dst, t_ManagedTerms);
            Array.Resize(ref dst, nextLen);
            if (isThreadBuf) t_ManagedTerms = dst;
            _ = preserveCount;
        }

        internal static NativeBlendShapeTerm[] EnsureNativeTerms(int required)
        {
            var buf = t_NativeTerms;
            if (buf == null || buf.Length < required)
                t_NativeTerms = buf = new NativeBlendShapeTerm[Math.Max(required, 16)];
            return buf;
        }

        internal static GCHandle[] EnsurePins(int required)
        {
            var buf = t_Pins;
            if (buf == null || buf.Length < required)
                t_Pins = buf = new GCHandle[Math.Max(required, 64)];
            return buf;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static T* PinArray<T>(T[] array, ref GCHandle[] pins, ref int pinCount) where T : unmanaged
        {
            if (array == null || array.Length == 0) return null;
            if (pins == null || pins.Length == 0)
            {
                pins = EnsurePins(Math.Max(pinCount + 1, 64));
            }
            else if (pinCount >= pins.Length)
            {
                bool isThreadBuf = ReferenceEquals(pins, t_Pins);
                Array.Resize(ref pins, Math.Max(pins.Length * 2, 64));
                if (isThreadBuf) t_Pins = pins;
            }
            var h = GCHandle.Alloc(array, GCHandleType.Pinned);
            pins[pinCount++] = h;
            return (T*)h.AddrOfPinnedObject();
        }

        internal static void FreePins(GCHandle[] pins, int pinCount)
        {
            if (pins == null) return;
            int limit = Math.Min(pinCount, pins.Length);
            for (int i = 0; i < limit; i++)
            {
                if (pins[i].IsAllocated)
                    pins[i].Free();
                pins[i] = default;
            }
        }

        internal static void PinBlendShapeTerms(
            ManagedBlendShapeTerm[] managedTerms,
            int termCount,
            bool needNormals,
            bool needTangents,
            NativeBlendShapeTerm[] nativeTerms,
            int nativeOffset,
            ref GCHandle[] pins,
            ref int pinCount)
        {
            for (int t = 0; t < termCount; t++)
            {
                ref readonly var mt = ref managedTerms[t];
                var a = mt.FrameA;
                var b = mt.FrameB;
                NativeBlendShapeTerm nt = default;
                nt.WeightA = mt.WeightA;
                nt.WeightB = mt.WeightB;
                if (a != null)
                {
                    if (a.Vertices != null)
                    {
                        nt.VertsA = PinArray(a.Vertices, ref pins, ref pinCount);
                        nt.VertsALen = (uint)a.Vertices.Length;
                    }
                    if (needNormals && a.Normals != null)
                    {
                        nt.NormsA = PinArray(a.Normals, ref pins, ref pinCount);
                        nt.NormsALen = (uint)a.Normals.Length;
                    }
                    if (needTangents && a.Tangents != null)
                    {
                        nt.TansA = PinArray(a.Tangents, ref pins, ref pinCount);
                        nt.TansALen = (uint)a.Tangents.Length;
                    }
                }
                if (b != null)
                {
                    if (b.Vertices != null)
                    {
                        nt.VertsB = PinArray(b.Vertices, ref pins, ref pinCount);
                        nt.VertsBLen = (uint)b.Vertices.Length;
                    }
                    if (needNormals && b.Normals != null)
                    {
                        nt.NormsB = PinArray(b.Normals, ref pins, ref pinCount);
                        nt.NormsBLen = (uint)b.Normals.Length;
                    }
                    if (needTangents && b.Tangents != null)
                    {
                        nt.TansB = PinArray(b.Tangents, ref pins, ref pinCount);
                        nt.TansBLen = (uint)b.Tangents.Length;
                    }
                }
                nativeTerms[nativeOffset + t] = nt;
            }
        }

        internal static bool TryAssembleBoneMatricesFromTransforms(
            NativeBoneTransform[] bones,
            ReadOnlySpan<Matrix4x4> bindposes,
            int boneCount,
            in Matrix4x4 rendererToWorld,
            bool rooted,
            in Matrix4x4 toRoot,
            in Matrix4x4 normalToRoot,
            bool measuredTransform,
            Matrix4x4[] outMatrices,
            Matrix4x4[] outNormalMatrices,
            bool checkChanged,
            out bool changed)
        {
            changed = true;
            var api = s_Api;
            if (!Enabled || api == null || api->AssembleBoneMatricesFromTransforms == null)
                return false;
            if (boneCount <= 0)
            {
                changed = !checkChanged;
                return true;
            }
            if (bones == null || bones.Length < boneCount || bindposes.Length < boneCount
                || outMatrices == null || outMatrices.Length < boneCount
                || (rooted && (outNormalMatrices == null || outNormalMatrices.Length < boneCount)))
                return false;
            Matrix4x4 r2w = rendererToWorld;
            Matrix4x4 tr = toRoot;
            Matrix4x4 ntr = normalToRoot;
            fixed (NativeBoneTransform* pBones = bones)
            fixed (Matrix4x4* pBind = bindposes)
            fixed (Matrix4x4* pOut = outMatrices)
            fixed (Matrix4x4* pOutNorm = rooted ? outNormalMatrices : null)
            {
                int res = api->AssembleBoneMatricesFromTransforms(
                    pBones,
                    pBind,
                    (uint)boneCount,
                    &r2w,
                    rooted ? &tr : null,
                    rooted ? &ntr : null,
                    measuredTransform ? 1 : 0,
                    pOut,
                    rooted ? pOutNorm : null,
                    checkChanged ? 1 : 0);
                changed = res != 0;
            }
            return true;
        }

        internal static bool TryAssembleBoneMatricesFromSkeleton(
            Matrix4x4[] skeletonMatrices,
            int[] skinNodes,
            ReadOnlySpan<Matrix4x4> bindposes,
            int boneCount,
            in Matrix4x4 toWorld,
            in Matrix4x4 rendererToWorld,
            bool rooted,
            in Matrix4x4 toRoot,
            in Matrix4x4 normalToRoot,
            Matrix4x4[] outMatrices,
            Matrix4x4[] outNormalMatrices,
            bool checkChanged,
            out bool changed)
        {
            changed = true;
            var api = s_Api;
            if (!Enabled || api == null || api->AssembleBoneMatricesFromSkeleton == null)
                return false;
            if (boneCount <= 0)
            {
                changed = !checkChanged;
                return true;
            }
            if (skinNodes == null || skinNodes.Length < boneCount || bindposes.Length < boneCount
                || outMatrices == null || outMatrices.Length < boneCount
                || (rooted && (outNormalMatrices == null || outNormalMatrices.Length < boneCount)))
                return false;
            Matrix4x4 tw = toWorld;
            Matrix4x4 r2w = rendererToWorld;
            Matrix4x4 tr = toRoot;
            Matrix4x4 ntr = normalToRoot;
            fixed (Matrix4x4* pSkel = skeletonMatrices)
            fixed (int* pNodes = skinNodes)
            fixed (Matrix4x4* pBind = bindposes)
            fixed (Matrix4x4* pOut = outMatrices)
            fixed (Matrix4x4* pOutNorm = rooted ? outNormalMatrices : null)
            {
                int res = api->AssembleBoneMatricesFromSkeleton(
                    pSkel,
                    skeletonMatrices != null ? (uint)skeletonMatrices.Length : 0u,
                    pNodes,
                    pBind,
                    (uint)boneCount,
                    &tw,
                    &r2w,
                    rooted ? &tr : null,
                    rooted ? &ntr : null,
                    pOut,
                    rooted ? pOutNorm : null,
                    checkChanged ? 1 : 0);
                changed = res != 0;
            }
            return true;
        }

        internal static bool TrySkinMesh(
            int vertexCount,
            bool isSkinned,
            bool sameNormalMat,
            Vector3[] srcPositions, Vector3[] dstPositions,
            Vector3[] srcNormals, Vector3[] dstNormals,
            Vector4[] srcTangents, Vector4[] dstTangents,
            BoneWeight[] fixedWeights,
            MeshSkinWeightData varWeights,
            Matrix4x4[] matrices, Matrix4x4[] normalMatrices,
            int boneCount, in Matrix4x4 fallback, in Matrix4x4 normalFallback, int maxBones,
            ManagedBlendShapeTerm[] blendTerms, int blendTermCount,
            out Bounds bounds)
        {
            bounds = default;
            var api = s_Api;
            if (!Enabled || api == null || api->SkinMesh == null)
                return false;
            if (vertexCount <= 0)
                return true;
            if (srcPositions == null || dstPositions == null
                || srcPositions.Length < vertexCount || dstPositions.Length < vertexCount)
                return false;
            if (blendTermCount > 0 && (blendTerms == null || blendTerms.Length < blendTermCount))
                return false;

            bool hasNormals = srcNormals != null && dstNormals != null;
            bool hasTangents = srcTangents != null && dstTangents != null;
            if (hasNormals && (srcNormals.Length < vertexCount || dstNormals.Length < vertexCount))
                return false;
            if (hasTangents && (srcTangents.Length < vertexCount || dstTangents.Length < vertexCount))
                return false;

            bool variable = isSkinned && varWeights != null;
            int clampedBoneCount = 0;
            if (isSkinned)
            {
                if (variable)
                {
                    if (varWeights.Offsets == null || varWeights.Offsets.Length < vertexCount)
                        return false;
                }
                else
                {
                    if (fixedWeights == null || fixedWeights.Length < vertexCount)
                        return false;
                }
                clampedBoneCount = Math.Max(0, boneCount);
                if (matrices == null || matrices.Length < clampedBoneCount)
                    clampedBoneCount = matrices != null ? matrices.Length : 0;
                if (!sameNormalMat)
                {
                    if (normalMatrices == null || normalMatrices.Length < clampedBoneCount)
                        clampedBoneCount = normalMatrices != null ? normalMatrices.Length : 0;
                }
            }

            uint flags = FlagComputeBounds;
            if (isSkinned) flags |= FlagIsSkinned;
            if (variable) flags |= FlagVariableWeights;
            if (sameNormalMat) flags |= FlagSameNormalMat;
            if (ForceSingleThread) flags |= FlagForceSingleThread;

            NativeSkinBounds nativeBounds = default;
            NativeSkinJob job = default;
            job.VertexCount = (uint)vertexCount;
            job.Flags = flags;
            job.MaxBones = (uint)Math.Max(0, maxBones);
            job.BoneCount = (uint)clampedBoneCount;
            job.Fallback = fallback;
            job.NormalFallback = normalFallback;
            job.OutBounds = &nativeBounds;

            fixed (Vector3* pSrcPos = srcPositions, pDstPos = dstPositions)
            fixed (Vector3* pSrcNorm = hasNormals ? srcNormals : null, pDstNorm = hasNormals ? dstNormals : null)
            fixed (Vector4* pSrcTan = hasTangents ? srcTangents : null, pDstTan = hasTangents ? dstTangents : null)
            fixed (BoneWeight* pFixed = !variable && isSkinned ? fixedWeights : null)
            fixed (byte* pVarCounts = variable ? varWeights.Counts : null)
            fixed (int* pVarOffsets = variable ? varWeights.Offsets : null)
            fixed (BoneWeight1* pVarInf = variable ? varWeights.Weights : null)
            fixed (Matrix4x4* pMat = isSkinned && clampedBoneCount > 0 ? matrices : null)
            fixed (Matrix4x4* pNormMat = isSkinned && clampedBoneCount > 0 && !sameNormalMat ? normalMatrices : null)
            {
                job.SrcPositions = pSrcPos;
                job.DstPositions = pDstPos;
                job.SrcNormals = pSrcNorm;
                job.DstNormals = pDstNorm;
                job.SrcTangents = pSrcTan;
                job.DstTangents = pDstTan;
                job.FixedWeights = pFixed;
                job.VarCounts = pVarCounts;
                job.VarCountsLen = variable && varWeights.Counts != null ? (uint)varWeights.Counts.Length : 0u;
                job.VarInfluencesLen = variable && varWeights.Weights != null ? (uint)varWeights.Weights.Length : 0u;
                job.VarOffsets = pVarOffsets;
                job.VarInfluences = pVarInf;
                job.Matrices = pMat;
                job.NormalMatrices = sameNormalMat ? pMat : pNormMat;

                if (blendTermCount <= 0)
                {
                    api->SkinMesh(&job);
                }
                else if (blendTermCount == 1)
                {
                    // Single active blend shape fast path: stack-pin directly with zero GCHandle overhead.
                    ref readonly var mt = ref blendTerms[0];
                    var a = mt.FrameA;
                    var b = mt.FrameB;
                    fixed (Vector3* pVa = a?.Vertices, pVb = b?.Vertices)
                    fixed (Vector3* pNa = hasNormals ? a?.Normals : null, pNb = hasNormals ? b?.Normals : null)
                    fixed (Vector3* pTa = hasTangents ? a?.Tangents : null, pTb = hasTangents ? b?.Tangents : null)
                    {
                        NativeBlendShapeTerm nt = default;
                        nt.VertsA = pVa;
                        nt.VertsALen = a?.Vertices != null ? (uint)a.Vertices.Length : 0u;
                        nt.VertsB = pVb;
                        nt.VertsBLen = b?.Vertices != null ? (uint)b.Vertices.Length : 0u;
                        nt.NormsA = pNa;
                        nt.NormsALen = hasNormals && a?.Normals != null ? (uint)a.Normals.Length : 0u;
                        nt.NormsB = pNb;
                        nt.NormsBLen = hasNormals && b?.Normals != null ? (uint)b.Normals.Length : 0u;
                        nt.TansA = pTa;
                        nt.TansALen = hasTangents && a?.Tangents != null ? (uint)a.Tangents.Length : 0u;
                        nt.TansB = pTb;
                        nt.TansBLen = hasTangents && b?.Tangents != null ? (uint)b.Tangents.Length : 0u;
                        nt.WeightA = mt.WeightA;
                        nt.WeightB = mt.WeightB;
                        job.BlendTerms = &nt;
                        job.BlendTermCount = 1;
                        api->SkinMesh(&job);
                    }
                }
                else
                {
                    var nativeTerms = EnsureNativeTerms(blendTermCount);
                    var pins = EnsurePins(blendTermCount * 6);
                    int pinCount = 0;
                    try
                    {
                        PinBlendShapeTerms(blendTerms, blendTermCount, hasNormals, hasTangents, nativeTerms, 0, ref pins, ref pinCount);
                        fixed (NativeBlendShapeTerm* pTerms = nativeTerms)
                        {
                            job.BlendTerms = pTerms;
                            job.BlendTermCount = (uint)blendTermCount;
                            api->SkinMesh(&job);
                        }
                    }
                    finally
                    {
                        FreePins(pins, pinCount);
                    }
                }
            }

            bounds = Mesh.BoundsOf(nativeBounds.Min, nativeBounds.Max);
            return true;
        }

        internal static bool TrySkinBatch(NativeSkinJob[] jobs, int jobCount)
        {
            var api = s_Api;
            if (!Enabled || api == null || api->SkinBatch == null)
                return false;
            if (jobCount <= 0)
                return true;
            if (jobs == null || jobs.Length < jobCount)
                return false;
            fixed (NativeSkinJob* pJobs = jobs)
            {
                api->SkinBatch(pJobs, (uint)jobCount);
            }
            return true;
        }

        internal static bool TryApplyBlendShapes(
            int vertexCount,
            Vector3[] dstPositions,
            Vector3[] dstNormals,
            Vector4[] dstTangents,
            ManagedBlendShapeTerm[] blendTerms,
            int blendTermCount)
        {
            var api = s_Api;
            if (!Enabled || api == null || api->ApplyBlendShapes == null)
                return false;
            if (vertexCount <= 0 || blendTermCount <= 0)
                return true;
            if (dstPositions == null || dstPositions.Length < vertexCount
                || blendTerms == null || blendTerms.Length < blendTermCount)
                return false;
            if ((dstNormals != null && dstNormals.Length < vertexCount)
                || (dstTangents != null && dstTangents.Length < vertexCount))
                return false;

            bool hasNormals = dstNormals != null;
            bool hasTangents = dstTangents != null;
            int forceSingle = ForceSingleThread ? 1 : 0;

            fixed (Vector3* pDstPos = dstPositions)
            fixed (Vector3* pDstNorm = hasNormals ? dstNormals : null)
            fixed (Vector4* pDstTan = hasTangents ? dstTangents : null)
            {
                if (blendTermCount == 1)
                {
                    ref readonly var mt = ref blendTerms[0];
                    var a = mt.FrameA;
                    var b = mt.FrameB;
                    fixed (Vector3* pVa = a?.Vertices, pVb = b?.Vertices)
                    fixed (Vector3* pNa = hasNormals ? a?.Normals : null, pNb = hasNormals ? b?.Normals : null)
                    fixed (Vector3* pTa = hasTangents ? a?.Tangents : null, pTb = hasTangents ? b?.Tangents : null)
                    {
                        NativeBlendShapeTerm nt = default;
                        nt.VertsA = pVa;
                        nt.VertsALen = a?.Vertices != null ? (uint)a.Vertices.Length : 0u;
                        nt.VertsB = pVb;
                        nt.VertsBLen = b?.Vertices != null ? (uint)b.Vertices.Length : 0u;
                        nt.NormsA = pNa;
                        nt.NormsALen = hasNormals && a?.Normals != null ? (uint)a.Normals.Length : 0u;
                        nt.NormsB = pNb;
                        nt.NormsBLen = hasNormals && b?.Normals != null ? (uint)b.Normals.Length : 0u;
                        nt.TansA = pTa;
                        nt.TansALen = hasTangents && a?.Tangents != null ? (uint)a.Tangents.Length : 0u;
                        nt.TansB = pTb;
                        nt.TansBLen = hasTangents && b?.Tangents != null ? (uint)b.Tangents.Length : 0u;
                        nt.WeightA = mt.WeightA;
                        nt.WeightB = mt.WeightB;
                        api->ApplyBlendShapes((uint)vertexCount, pDstPos, pDstNorm, pDstTan, &nt, 1, forceSingle);
                    }
                }
                else
                {
                    var nativeTerms = EnsureNativeTerms(blendTermCount);
                    var pins = EnsurePins(blendTermCount * 6);
                    int pinCount = 0;
                    try
                    {
                        PinBlendShapeTerms(blendTerms, blendTermCount, hasNormals, hasTangents, nativeTerms, 0, ref pins, ref pinCount);
                        fixed (NativeBlendShapeTerm* pTerms = nativeTerms)
                        {
                            api->ApplyBlendShapes((uint)vertexCount, pDstPos, pDstNorm, pDstTan, pTerms, (uint)blendTermCount, forceSingle);
                        }
                    }
                    finally
                    {
                        FreePins(pins, pinCount);
                    }
                }
            }
            return true;
        }

        internal static bool TryTransformVertices(
            int vertexCount,
            in Matrix4x4 matrix,
            Vector3[] srcPositions, Vector3[] dstPositions,
            Vector3[] srcNormals, Vector3[] dstNormals,
            Vector4[] srcTangents, Vector4[] dstTangents,
            out Bounds bounds)
        {
            bounds = default;
            var api = s_Api;
            if (!Enabled || api == null || api->TransformVertices == null)
                return false;
            if (vertexCount <= 0)
                return true;
            if (srcPositions == null || dstPositions == null
                || srcPositions.Length < vertexCount || dstPositions.Length < vertexCount)
                return false;

            bool hasNormals = srcNormals != null && dstNormals != null;
            bool hasTangents = srcTangents != null && dstTangents != null;
            if (hasNormals && (srcNormals.Length < vertexCount || dstNormals.Length < vertexCount))
                return false;
            if (hasTangents && (srcTangents.Length < vertexCount || dstTangents.Length < vertexCount))
                return false;
            Matrix4x4 mat = matrix;
            NativeSkinBounds nativeBounds = default;

            fixed (Vector3* pSrcPos = srcPositions, pDstPos = dstPositions)
            fixed (Vector3* pSrcNorm = hasNormals ? srcNormals : null, pDstNorm = hasNormals ? dstNormals : null)
            fixed (Vector4* pSrcTan = hasTangents ? srcTangents : null, pDstTan = hasTangents ? dstTangents : null)
            {
                api->TransformVertices(
                    (uint)vertexCount,
                    &mat,
                    pSrcPos, pDstPos,
                    pSrcNorm, pDstNorm,
                    pSrcTan, pDstTan,
                    &nativeBounds,
                    ForceSingleThread ? 1 : 0);
            }
            bounds = Mesh.BoundsOf(nativeBounds.Min, nativeBounds.Max);
            return true;
        }
    }
}

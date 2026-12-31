using System;
using System.Diagnostics;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using Unity.Collections;
using UnityEngine.Animations;
using UnityEngine.Playables;
using Xunit;
using Xunit.Abstractions;
using static UnityEngine.Tests.AllocationMeasurement;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class NativeSkinningTests
    {
        readonly ITestOutputHelper m_Output;

        public NativeSkinningTests(ITestOutputHelper output) => m_Output = output;

        [MethodImpl(MethodImplOptions.NoInlining)]
        static long MeasureAlloc(Action action, int iterations = 4)
        {
            action();
            for (int i = 0; i < 2; i++)
            {
                GC.Collect();
                GC.WaitForPendingFinalizers();
            }
            EmptyAllocationContext();
            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < iterations; i++) action();
            return GC.GetAllocatedBytesForCurrentThread() - before;
        }

        static (GameObject root, Transform[] bones, Mesh mesh, SkinnedMeshRenderer smr) BuildRig(
            int vertexCount,
            int boneCount,
            int blendShapeCount = 0,
            bool negativeScale = false,
            bool nullBoneEntry = false,
            bool variableWeights = false,
            bool includeEdgeCases = false)
        {
            var root = new GameObject("native-skin-rig");
            root.transform.position = new Vector3(1.25f, -0.75f, 2.5f);
            root.transform.rotation = Quaternion.Euler(15f, -35f, 22f);
            root.transform.localScale = negativeScale ? new Vector3(-1.5f, 2.25f, 0.75f) : new Vector3(1.2f, 0.9f, 1.4f);

            var bones = new Transform[boneCount];
            var bindposes = new Matrix4x4[boneCount];
            for (int b = 0; b < boneCount; b++)
            {
                var bone = new GameObject($"bone-{b}").transform;
                bone.SetParent(b == 0 ? root.transform : bones[b - 1], false);
                bone.localPosition = new Vector3(0.1f * (b % 3), 0.5f, -0.05f * b);
                bone.localRotation = Quaternion.Euler(5f * b, -3f * b, 7f * b);
                if (negativeScale && b == 1)
                    bone.localScale = new Vector3(1.4f, -0.8f, 1.9f);
                bones[b] = bone;
                bindposes[b] = bone.worldToLocalMatrix;
            }

            var verts = new Vector3[vertexCount];
            var norms = new Vector3[vertexCount];
            var tans = new Vector4[vertexCount];
            var weights = new BoneWeight[vertexCount];
            int triCount = Math.Max(3, (vertexCount / 3) * 3);
            var tris = new int[triCount];

            for (int i = 0; i < vertexCount; i++)
            {
                verts[i] = new Vector3(
                    ((i * 13) % 97) * 0.03f - 1.4f,
                    ((i * 29) % 89) * 0.04f - 1.0f,
                    ((i * 7) % 53) * 0.05f - 1.2f);
                norms[i] = new Vector3(0.3f + (i % 5) * 0.1f, 0.7f, -0.4f + (i % 3) * 0.2f).normalized;
                tans[i] = new Vector4(0.8f, -0.6f, 0f, (i & 1) == 0 ? 1f : -1f);
                int b0 = i % boneCount;
                int b1 = (i + 1) % boneCount;
                int b2 = (i + 2) % boneCount;
                int b3 = (i + 3) % boneCount;
                weights[i] = (i % 5) switch
                {
                    0 => new BoneWeight { boneIndex0 = b0, weight0 = 1f },
                    1 => new BoneWeight { boneIndex0 = b0, weight0 = 0.65f, boneIndex1 = b1, weight1 = 0.35f },
                    2 => new BoneWeight { boneIndex0 = b0, weight0 = 0.5f, boneIndex1 = b1, weight1 = 0.3f, boneIndex2 = b2, weight2 = 0.2f },
                    3 => new BoneWeight { boneIndex0 = b0, weight0 = 0.4f, boneIndex1 = b1, weight1 = 0.3f, boneIndex2 = b2, weight2 = 0.2f, boneIndex3 = b3, weight3 = 0.1f },
                    // Partial weights summing < 0.999 to exercise normalization.
                    _ => new BoneWeight { boneIndex0 = b0, weight0 = 0.45f, boneIndex1 = b1, weight1 = 0.25f },
                };
            }

            if (includeEdgeCases && vertexCount >= 8)
            {
                // Zero-weight vertex -> fallback transform.
                weights[0] = new BoneWeight { boneIndex0 = 0, weight0 = 0f };
                // Out-of-range bone indices (negative & >= boneCount) -> skipped, fallback when total <= 0.
                weights[1] = new BoneWeight { boneIndex0 = -1, weight0 = 0.5f, boneIndex1 = boneCount + 4, weight1 = 0.5f };
                // Partial valid + out-of-range bone -> normalize over valid only.
                weights[2] = new BoneWeight { boneIndex0 = boneCount + 1, weight0 = 0.6f, boneIndex1 = 1 % boneCount, weight1 = 0.4f };
                // NaN weight skipped cleanly -> fallback.
                weights[3] = new BoneWeight { boneIndex0 = 0, weight0 = float.NaN, boneIndex1 = 1 % boneCount, weight1 = 0.5f };
                // Degenerate zero-length normal and tangent preserved cleanly without NaN.
                norms[4] = Vector3.zero;
                tans[4] = new Vector4(0f, 0f, 0f, -1f);
            }

            for (int i = 0; i < triCount; i++) tris[i] = i % vertexCount;

            var mesh = new Mesh
            {
                vertices = verts,
                normals = norms,
                tangents = tans,
                boneWeights = weights,
                bindposes = bindposes,
            };
            mesh.SetTriangles(tris, 0);

            if (variableWeights)
            {
                var counts = new byte[vertexCount];
                int totalInf = 0;
                for (int i = 0; i < vertexCount; i++)
                {
                    byte c = (byte)((i % 6) + 1); // 1..6 bones per vertex
                    counts[i] = c;
                    totalInf += c;
                }
                var all = new BoneWeight1[totalInf];
                int cursor = 0;
                for (int i = 0; i < vertexCount; i++)
                {
                    int c = counts[i];
                    float sum = 0f;
                    for (int k = 0; k < c; k++)
                    {
                        float wk = 1f / (k + 1.5f);
                        sum += wk;
                    }
                    for (int k = 0; k < c; k++)
                    {
                        int bi = (i + k) % boneCount;
                        float wk = (1f / (k + 1.5f)) / sum;
                        if (includeEdgeCases && i == 0) wk = 0f; // zero weight -> fallback
                        if (includeEdgeCases && i == 1 && k == 0) bi = boneCount + 9;
                        if (includeEdgeCases && i == 2) wk *= 0.5f; // sum < 0.999
                        all[cursor++] = new BoneWeight1 { boneIndex = bi, weight = wk };
                    }
                }
                using var nc = new NativeArray<byte>(counts, Allocator.Temp);
                using var nw = new NativeArray<BoneWeight1>(all, Allocator.Temp);
                mesh.SetBoneWeights(nc, nw);
            }

            for (int s = 0; s < blendShapeCount; s++)
            {
                var dv1 = new Vector3[vertexCount];
                var dn1 = (s % 3 != 2) ? new Vector3[vertexCount] : null;
                var dt1 = (s % 2 == 0) ? new Vector3[vertexCount] : null;
                var dv2 = new Vector3[vertexCount];
                var dn2 = (s % 2 == 0) ? new Vector3[vertexCount] : null;
                var dt2 = (s % 3 == 0) ? new Vector3[vertexCount] : null;
                for (int i = 0; i < vertexCount; i++)
                {
                    float scale = 0.05f * (s + 1);
                    dv1[i] = new Vector3(scale, -scale * 0.5f, scale * 0.25f);
                    dv2[i] = new Vector3(-scale * 0.3f, scale * 0.8f, scale * 0.6f);
                    if (dn1 != null) dn1[i] = new Vector3(0.02f * (s + 1), 0.01f, -0.015f);
                    if (dn2 != null) dn2[i] = new Vector3(-0.01f, 0.03f, 0.02f);
                    if (dt1 != null) dt1[i] = new Vector3(0.01f, -0.02f, 0.005f);
                    if (dt2 != null) dt2[i] = new Vector3(0.02f, 0.01f, -0.01f);
                }
                mesh.AddBlendShapeFrame($"Shape{s}", 50f, dv1, dn1, dt1);
                if (s % 2 == 0)
                    mesh.AddBlendShapeFrame($"Shape{s}", 100f, dv2, dn2, dt2);
            }

            var boneList = (Transform[])bones.Clone();
            if (nullBoneEntry && boneCount > 2)
                boneList[2] = null;

            var smr = root.AddComponent<SkinnedMeshRenderer>();
            smr.sharedMesh = mesh;
            smr.bones = boneList;
            smr.rootBone = bones[0];
            smr.updateWhenOffscreen = true;
            return (root, bones, mesh, smr);
        }

        static void PoseBones(Transform[] bones, float phase)
        {
            for (int b = 0; b < bones.Length; b++)
            {
                if (bones[b] == null) continue;
                bones[b].localRotation = Quaternion.Euler(
                    MathF.Sin(phase + b * 0.7f) * 35f,
                    MathF.Cos(phase * 0.8f + b * 0.5f) * 28f,
                    MathF.Sin(phase * 1.1f - b * 0.4f) * 20f);
                bones[b].localPosition = new Vector3(
                    0.1f * (b % 3) + MathF.Sin(phase + b) * 0.05f,
                    0.5f,
                    -0.05f * b + MathF.Cos(phase + b) * 0.05f);
            }
        }

        static void AssertVec3Close(Vector3[] expected, Vector3[] actual, float tol, string label)
        {
            Assert.Equal(expected.Length, actual.Length);
            for (int i = 0; i < expected.Length; i++)
            {
                float dx = MathF.Abs(expected[i].x - actual[i].x);
                float dy = MathF.Abs(expected[i].y - actual[i].y);
                float dz = MathF.Abs(expected[i].z - actual[i].z);
                Assert.True(dx <= tol && dy <= tol && dz <= tol,
                    $"{label}[{i}] mismatch: expected {expected[i]}, got {actual[i]} (diff=({dx},{dy},{dz}), tol={tol})");
            }
        }

        static void AssertVec4Close(Vector4[] expected, Vector4[] actual, float tol, string label)
        {
            Assert.Equal(expected.Length, actual.Length);
            for (int i = 0; i < expected.Length; i++)
            {
                float dx = MathF.Abs(expected[i].x - actual[i].x);
                float dy = MathF.Abs(expected[i].y - actual[i].y);
                float dz = MathF.Abs(expected[i].z - actual[i].z);
                Assert.Equal(expected[i].w, actual[i].w);
                Assert.True(dx <= tol && dy <= tol && dz <= tol,
                    $"{label}[{i}] mismatch: expected {expected[i]}, got {actual[i]} (diff=({dx},{dy},{dz}), tol={tol})");
            }
        }

        static void AssertVec3BitEqual(Vector3[] expected, Vector3[] actual, string label)
        {
            Assert.Equal(expected.Length, actual.Length);
            for (int i = 0; i < expected.Length; i++)
            {
                Assert.True(
                    BitConverter.SingleToInt32Bits(expected[i].x) == BitConverter.SingleToInt32Bits(actual[i].x)
                    && BitConverter.SingleToInt32Bits(expected[i].y) == BitConverter.SingleToInt32Bits(actual[i].y)
                    && BitConverter.SingleToInt32Bits(expected[i].z) == BitConverter.SingleToInt32Bits(actual[i].z),
                    $"{label}[{i}] bit mismatch: expected {expected[i]}, got {actual[i]}");
            }
        }

        static void AssertVec4BitEqual(Vector4[] expected, Vector4[] actual, string label)
        {
            Assert.Equal(expected.Length, actual.Length);
            for (int i = 0; i < expected.Length; i++)
            {
                Assert.True(
                    BitConverter.SingleToInt32Bits(expected[i].x) == BitConverter.SingleToInt32Bits(actual[i].x)
                    && BitConverter.SingleToInt32Bits(expected[i].y) == BitConverter.SingleToInt32Bits(actual[i].y)
                    && BitConverter.SingleToInt32Bits(expected[i].z) == BitConverter.SingleToInt32Bits(actual[i].z)
                    && BitConverter.SingleToInt32Bits(expected[i].w) == BitConverter.SingleToInt32Bits(actual[i].w),
                    $"{label}[{i}] bit mismatch: expected {expected[i]}, got {actual[i]}");
            }
        }

        [Fact]
        public void NativeSkinningApiIsInstalled()
        {
            Assert.True(SkinningNative.HasNative, "libunbound_world native SkinningApi should be loaded");
            Assert.True(SkinningNative.Enabled);
            Assert.True(SkinningNative.HasRetained);
        }

        [Theory]
        [InlineData(SkinQuality.Bone1, false, false, 0)]
        [InlineData(SkinQuality.Bone2, false, false, 1)]
        [InlineData(SkinQuality.Bone4, false, false, 6)]
        [InlineData(SkinQuality.Bone4, true, true, 6)]
        [InlineData(SkinQuality.Bone2, true, false, 2)]
        [InlineData(SkinQuality.Bone1, true, true, 1)]
        public void RetainedNativeFixedWeightsAndBlendShapesMatchSingleThreadAndBatch(
            SkinQuality quality, bool rooted, bool negativeScale, int blendShapes)
        {
            Assert.True(SkinningNative.HasRetained);
            var (rootA, bonesA, meshA, smrA) = BuildRig(2600, 10, blendShapes, negativeScale, nullBoneEntry: true, variableWeights: false, includeEdgeCases: true);
            var (rootB, bonesB, meshB, smrB) = BuildRig(2600, 10, blendShapes, negativeScale, nullBoneEntry: true, variableWeights: false, includeEdgeCases: true);
            var bakedA = new Mesh();
            var bakedB = new Mesh();
            try
            {
                smrA.quality = smrB.quality = quality;
                PoseBones(bonesA, 1.37f);
                PoseBones(bonesB, 1.37f);
                for (int s = 0; s < blendShapes; s++)
                {
                    float w = s switch { 0 => 72.5f, 1 => -25f, 2 => 135f, 3 => 0f, _ => 42.3f + s * 7f };
                    smrA.SetBlendShapeWeight(s, w);
                    smrB.SetBlendShapeWeight(s, w);
                }

                if (rooted)
                {
                    SkinnedMeshTests.NextSkinningFrame();
                    using (smrA.GetVertexBuffer()) { }
                    using (smrB.GetVertexBuffer()) { }
                }

                SkinningNative.ForceSingleThread = false;
                SkinnedMeshTests.NextSkinningFrame();
                var drawnPar = smrA.DrawGeometry(out _);
                if (!rooted) Assert.True(drawnPar.m_NativeSkinReadbackPending);
                smrA.BakeMesh(bakedA, useScale: negativeScale);

                SkinningNative.ForceSingleThread = true;
                SkinnedMeshTests.NextSkinningFrame();
                SkinnedMeshRenderer.SkinBatch(new[] { smrB });
                var drawnSeq = smrB.DrawGeometry(out _);
                smrB.BakeMesh(bakedB, useScale: negativeScale);

                AssertVec3BitEqual(drawnSeq.vertices, drawnPar.vertices, "positions");
                AssertVec3BitEqual(drawnSeq.normals, drawnPar.normals, "normals");
                AssertVec4BitEqual(drawnSeq.tangents, drawnPar.tangents, "tangents");
                Assert.Equal(drawnSeq.bounds, drawnPar.bounds);

                AssertVec3BitEqual(bakedB.vertices, bakedA.vertices, "baked.positions");
                AssertVec3BitEqual(bakedB.normals, bakedA.normals, "baked.normals");
                AssertVec4BitEqual(bakedB.tangents, bakedA.tangents, "baked.tangents");
            }
            finally
            {
                SkinningNative.ForceSingleThread = false;
                Object.DestroyImmediate(rootA);
                Object.DestroyImmediate(rootB);
                Object.DestroyImmediate(meshA);
                Object.DestroyImmediate(meshB);
                Object.DestroyImmediate(bakedA);
                Object.DestroyImmediate(bakedB);
            }
        }

        [Theory]
        [InlineData(SkinWeights.OneBone, false)]
        [InlineData(SkinWeights.TwoBones, false)]
        [InlineData(SkinWeights.FourBones, true)]
        [InlineData(SkinWeights.Unlimited, false)]
        [InlineData(SkinWeights.Unlimited, true)]
        public void RetainedNativeVariableBoneWeightsMatchSingleThreadAndParallel(SkinWeights skinWeights, bool rooted)
        {
            Assert.True(SkinningNative.HasRetained);
            var prev = QualitySettings.skinWeights;
            var (rootA, bonesA, meshA, smrA) = BuildRig(2400, 12, blendShapeCount: 3, negativeScale: rooted, nullBoneEntry: true, variableWeights: true, includeEdgeCases: true);
            var (rootB, bonesB, meshB, smrB) = BuildRig(2400, 12, blendShapeCount: 3, negativeScale: rooted, nullBoneEntry: true, variableWeights: true, includeEdgeCases: true);
            try
            {
                Assert.NotNull(meshA.VariableSkinningWeights);
                Assert.NotNull(meshB.VariableSkinningWeights);
                QualitySettings.skinWeights = skinWeights;
                smrA.quality = smrB.quality = SkinQuality.Auto;
                PoseBones(bonesA, 2.15f);
                PoseBones(bonesB, 2.15f);
                smrA.SetBlendShapeWeight(0, 80f);
                smrB.SetBlendShapeWeight(0, 80f);
                smrA.SetBlendShapeWeight(1, 33.3f);
                smrB.SetBlendShapeWeight(1, 33.3f);

                if (rooted)
                {
                    SkinnedMeshTests.NextSkinningFrame();
                    using (smrA.GetVertexBuffer()) { }
                    using (smrB.GetVertexBuffer()) { }
                }

                SkinningNative.ForceSingleThread = false;
                SkinnedMeshTests.NextSkinningFrame();
                var drawnPar = smrA.DrawGeometry(out _);

                SkinningNative.ForceSingleThread = true;
                SkinnedMeshTests.NextSkinningFrame();
                var drawnSeq = smrB.DrawGeometry(out _);

                AssertVec3BitEqual(drawnSeq.vertices, drawnPar.vertices, "var.positions");
                AssertVec3BitEqual(drawnSeq.normals, drawnPar.normals, "var.normals");
                AssertVec4BitEqual(drawnSeq.tangents, drawnPar.tangents, "var.tangents");
                Assert.Equal(drawnSeq.bounds, drawnPar.bounds);
            }
            finally
            {
                QualitySettings.skinWeights = prev;
                SkinningNative.ForceSingleThread = false;
                Object.DestroyImmediate(rootA);
                Object.DestroyImmediate(rootB);
                Object.DestroyImmediate(meshA);
                Object.DestroyImmediate(meshB);
            }
        }

        [Fact]
        public void ParallelAndSingleThreadNativeSkinningAreBitIdentical()
        {
            Assert.True(SkinningNative.HasNative);
            var (rootPar, bonesPar, meshPar, smrPar) = BuildRig(5000, 16, blendShapeCount: 4, negativeScale: true, nullBoneEntry: true, variableWeights: false, includeEdgeCases: true);
            var (rootSeq, bonesSeq, meshSeq, smrSeq) = BuildRig(5000, 16, blendShapeCount: 4, negativeScale: true, nullBoneEntry: true, variableWeights: false, includeEdgeCases: true);
            try
            {
                PoseBones(bonesPar, 0.91f);
                PoseBones(bonesSeq, 0.91f);
                for (int s = 0; s < 4; s++)
                {
                    smrPar.SetBlendShapeWeight(s, 20f + s * 25f);
                    smrSeq.SetBlendShapeWeight(s, 20f + s * 25f);
                }

                SkinningNative.ForceSingleThread = false;
                SkinnedMeshTests.NextSkinningFrame();
                var drawnPar = smrPar.DrawGeometry(out _);

                SkinningNative.ForceSingleThread = true;
                SkinnedMeshTests.NextSkinningFrame();
                var drawnSeq = smrSeq.DrawGeometry(out _);

                AssertVec3BitEqual(drawnSeq.vertices, drawnPar.vertices, "par_vs_seq.positions");
                AssertVec3BitEqual(drawnSeq.normals, drawnPar.normals, "par_vs_seq.normals");
                AssertVec4BitEqual(drawnSeq.tangents, drawnPar.tangents, "par_vs_seq.tangents");
                Assert.Equal(drawnSeq.bounds, drawnPar.bounds);
            }
            finally
            {
                SkinningNative.ForceSingleThread = false;
                Object.DestroyImmediate(rootPar);
                Object.DestroyImmediate(rootSeq);
                Object.DestroyImmediate(meshPar);
                Object.DestroyImmediate(meshSeq);
            }
        }

        [Fact]
        public void DestroyedBoneInvalidatesNativeBoneHandleCacheSafely()
        {
            Assert.True(SkinningNative.HasNative);
            var (rootA, bonesA, meshA, smrA) = BuildRig(128, 6, blendShapeCount: 1);
            var (rootB, bonesB, meshB, smrB) = BuildRig(128, 6, blendShapeCount: 1);
            try
            {
                PoseBones(bonesA, 0.5f);
                PoseBones(bonesB, 0.5f);
                SkinnedMeshTests.NextSkinningFrame();
                smrA.DrawGeometry(out _);
                smrB.DrawGeometry(out _);

                // Destroy a leaf bone mid-session: native bone cache must refresh via TopologyVersion and fall back to rendererToWorld.
                Object.DestroyImmediate(bonesA[5].gameObject);
                bonesB[5] = null;
                smrB.bones = bonesB;
                PoseBones(bonesA, 1.2f);
                PoseBones(bonesB, 1.2f);

                SkinnedMeshTests.NextSkinningFrame();
                var drawnA = smrA.DrawGeometry(out _);
                var drawnB = smrB.DrawGeometry(out _);

                AssertVec3Close(drawnB.vertices, drawnA.vertices, 1e-5f, "destroyedBone.positions");
            }
            finally
            {
                Object.DestroyImmediate(rootA);
                Object.DestroyImmediate(rootB);
                Object.DestroyImmediate(meshA);
                Object.DestroyImmediate(meshB);
            }
        }

        [Fact]
        public void SkinBatchMatchesSequentialDeformBitForBitWithZeroAllocations()
        {
            Assert.True(SkinningNative.HasRetained);
            const int rigCount = 12;
            var rootsBatch = new GameObject[rigCount];
            var bonesBatch = new Transform[rigCount][];
            var meshesBatch = new Mesh[rigCount];
            var smrsBatch = new SkinnedMeshRenderer[rigCount];

            var rootsSeq = new GameObject[rigCount];
            var bonesSeq = new Transform[rigCount][];
            var meshesSeq = new Mesh[rigCount];
            var smrsSeq = new SkinnedMeshRenderer[rigCount];

            try
            {
                for (int r = 0; r < rigCount; r++)
                {
                    (rootsBatch[r], bonesBatch[r], meshesBatch[r], smrsBatch[r]) = BuildRig(512, 8, blendShapeCount: r % 3, negativeScale: (r & 1) == 1);
                    (rootsSeq[r], bonesSeq[r], meshesSeq[r], smrsSeq[r]) = BuildRig(512, 8, blendShapeCount: r % 3, negativeScale: (r & 1) == 1);
                }

                // Warmup + verify bit-identical output.
                for (int r = 0; r < rigCount; r++)
                {
                    PoseBones(bonesBatch[r], 0.4f + r * 0.2f);
                    PoseBones(bonesSeq[r], 0.4f + r * 0.2f);
                    if (r % 3 > 0)
                    {
                        smrsBatch[r].SetBlendShapeWeight(0, 45f);
                        smrsSeq[r].SetBlendShapeWeight(0, 45f);
                    }
                }
                SkinnedMeshTests.NextSkinningFrame();
                SkinnedMeshRenderer.SkinBatch(smrsBatch);
                for (int r = 0; r < rigCount; r++)
                {
                    var mSeq = smrsSeq[r].DrawGeometry(out _);
                    var mBatch = smrsBatch[r].DrawGeometry(out _);
                    Assert.True(mBatch.m_NativeSkinReadbackPending);
                    AssertVec3BitEqual(mSeq.vertices, mBatch.vertices, $"batch[{r}].positions");
                    AssertVec3BitEqual(mSeq.normals, mBatch.normals, $"batch[{r}].normals");
                    AssertVec4BitEqual(mSeq.tangents, mBatch.tangents, $"batch[{r}].tangents");
                    Assert.Equal(mSeq.bounds, mBatch.bounds);
                }

                // Steady-state animated SkinBatch allocates 0 bytes on managed GC heap.
                float phase = 1f;
                long batchAlloc = MeasureAlloc(() =>
                {
                    phase += 0.1f;
                    SkinnedMeshTests.NextSkinningFrame();
                    for (int r = 0; r < rigCount; r++)
                        bonesBatch[r][1].localRotation = Quaternion.Euler(0f, phase * 10f, 0f);
                    SkinnedMeshRenderer.SkinBatch(smrsBatch);
                });
                Assert.Equal(0L, batchAlloc);
            }
            finally
            {
                for (int r = 0; r < rigCount; r++)
                {
                    if (rootsBatch[r] != null) Object.DestroyImmediate(rootsBatch[r]);
                    if (meshesBatch[r] != null) Object.DestroyImmediate(meshesBatch[r]);
                    if (rootsSeq[r] != null) Object.DestroyImmediate(rootsSeq[r]);
                    if (meshesSeq[r] != null) Object.DestroyImmediate(meshesSeq[r]);
                }
            }
        }

        [Fact]
        public void NativeRetainedMicroBenchmarksAllWorkloadsZeroAlloc()
        {
            Assert.True(SkinningNative.HasRetained);

            void RunCase(string name, int rigCount, int vertsPerRig, int blendShapes, int frames, bool testBatch)
            {
                var roots = new GameObject[rigCount];
                var bones = new Transform[rigCount][];
                var meshes = new Mesh[rigCount];
                var smrs = new SkinnedMeshRenderer[rigCount];
                try
                {
                    for (int r = 0; r < rigCount; r++)
                        (roots[r], bones[r], meshes[r], smrs[r]) = BuildRig(vertsPerRig, 12, blendShapeCount: blendShapes);

                    double Measure(bool batched, out long allocBytes)
                    {
                        for (int w = 0; w < 3; w++)
                        {
                            SkinnedMeshTests.NextSkinningFrame();
                            var q = Quaternion.Euler(0f, w * 5f, w * 3f);
                            float wbw = w switch { 0 => 25f, 1 => 75f, _ => 110f };
                            for (int r = 0; r < rigCount; r++)
                            {
                                bones[r][1].localRotation = q;
                                if (blendShapes > 0) smrs[r].SetBlendShapeWeight(0, wbw);
                            }
                            if (batched) SkinnedMeshRenderer.SkinBatch(smrs);
                            else for (int r = 0; r < rigCount; r++) smrs[r].DrawGeometry(out _);
                        }

                        EmptyAllocationContext();
                        long before = GC.GetAllocatedBytesForCurrentThread();
                        long t0 = Stopwatch.GetTimestamp();
                        for (int f = 0; f < frames; f++)
                        {
                            SkinnedMeshTests.NextSkinningFrame();
                            var q = Quaternion.Euler(0f, (f + 10) * 5f, (f + 10) * 3f);
                            float bw = ((f + 1) * 13f) % 100f;
                            for (int r = 0; r < rigCount; r++)
                            {
                                bones[r][1].localRotation = q;
                                if (blendShapes > 0) smrs[r].SetBlendShapeWeight(0, bw);
                            }
                            if (batched) SkinnedMeshRenderer.SkinBatch(smrs);
                            else for (int r = 0; r < rigCount; r++) smrs[r].DrawGeometry(out _);
                        }
                        long t1 = Stopwatch.GetTimestamp();
                        allocBytes = GC.GetAllocatedBytesForCurrentThread() - before;
                        return (t1 - t0) * 1000.0 / Stopwatch.Frequency / frames;
                    }

                    double nativeSeqMs = Measure(batched: false, out long nativeSeqAlloc);
                    long nativeBatchAlloc = 0;
                    double nativeBatchMs = testBatch
                        ? Measure(batched: true, out nativeBatchAlloc)
                        : nativeSeqMs;

                    m_Output.WriteLine(
                        $"[Retained Microbench] {name}: native_seq={nativeSeqMs:F3} ms/f ({nativeSeqAlloc} B), " +
                        $"native_batch={nativeBatchMs:F3} ms/f ({nativeBatchAlloc} B)");

                    Assert.Equal(0L, nativeSeqAlloc);
                    if (testBatch) Assert.Equal(0L, nativeBatchAlloc);
                }
                finally
                {
                    for (int r = 0; r < rigCount; r++)
                    {
                        if (roots[r] != null) Object.DestroyImmediate(roots[r]);
                        if (meshes[r] != null) Object.DestroyImmediate(meshes[r]);
                    }
                }
            }

            RunCase("A: 200x5000v (4-bone + 2 blend shapes)", 200, 5000, 2, 10, testBatch: true);
            RunCase("B: 1x50000v (4-bone + 2 blend shapes)", 1, 50000, 2, 20, testBatch: false);
            RunCase("C: 200x128v tiny (4-bone)", 200, 128, 0, 20, testBatch: true);
        }

        [Fact]
        public void PinArrayGrowthPreservesAndFreesAllHandlesWithoutLeaking()
        {
            var pins = new GCHandle[2];
            int pinCount = 0;
            var arrays = new Vector3[16][];
            for (int i = 0; i < arrays.Length; i++) arrays[i] = new Vector3[4];
            try
            {
                unsafe
                {
                    for (int i = 0; i < arrays.Length; i++)
                    {
                        var ptr = SkinningNative.PinArray(arrays[i], ref pins, ref pinCount);
                        Assert.True(ptr != null);
                    }
                }
                Assert.Equal(arrays.Length, pinCount);
                Assert.True(pins.Length >= arrays.Length);
                for (int i = 0; i < pinCount; i++)
                    Assert.True(pins[i].IsAllocated, $"Pin {i} was lost during array growth");
            }
            finally
            {
                SkinningNative.FreePins(pins, pinCount);
            }
            for (int i = 0; i < pinCount; i++)
                Assert.False(pins[i].IsAllocated, $"Pin {i} was not freed");
        }

        [Fact]
        public void GrowingBindposeCountAfterPriorBoneDestructionRefreshesNativeBoneCache()
        {
            Assert.True(SkinningNative.HasNative);
            var (rootA, bonesA, mesh4, smr) = BuildRig(32, 4, blendShapeCount: 0);
            var rootB = new GameObject("rig-B");
            var bonesB = new Transform[4];
            var bind2 = new Matrix4x4[2];
            var bind4 = new Matrix4x4[4];
            for (int b = 0; b < 4; b++)
            {
                var bone = new GameObject($"boneB-{b}").transform;
                bone.SetParent(b == 0 ? rootB.transform : bonesB[b - 1], false);
                bone.localPosition = new Vector3(b + 1f, 0.5f, 0f);
                bonesB[b] = bone;
                if (b < 2) bind2[b] = bone.worldToLocalMatrix;
                bind4[b] = bone.worldToLocalMatrix;
            }
            var mesh2 = (Mesh)Object.Instantiate(mesh4);
            mesh2.bindposes = bind2;
            var mesh4B = (Mesh)Object.Instantiate(mesh4);
            mesh4B.bindposes = bind4;
            try
            {
                // 1. Skin with bone array A (4 bones) -> m_NativeBoneRefs populated with A[0..4].
                SkinnedMeshTests.NextSkinningFrame();
                smr.DrawGeometry(out _);

                // 2. Swap to bone array B (4 bones) with 2-bindpose mesh, then destroy A's bone hierarchies.
                smr.bones = bonesB;
                smr.rootBone = bonesB[0];
                smr.sharedMesh = mesh2;
                for (int b = 3; b >= 0; b--)
                    if (bonesA[b] != null) Object.DestroyImmediate(bonesA[b].gameObject);
                SkinnedMeshTests.NextSkinningFrame();
                smr.DrawGeometry(out _);

                // 3. Grow bindposes back to 4 with NO transform topology change: must use B[2..4], never freed A[2..4].
                bonesB[2].localPosition += new Vector3(0f, 5f, 0f);
                bonesB[3].localPosition += new Vector3(0f, 0f, -4f);
                smr.sharedMesh = mesh4B;

                SkinnedMeshTests.NextSkinningFrame();
                var nativeVerts = smr.DrawGeometry(out _).vertices;

                // Compare against an independent rig built directly on bonesB + mesh4B.
                var smrRef = rootB.AddComponent<SkinnedMeshRenderer>();
                smrRef.sharedMesh = mesh4B;
                smrRef.bones = bonesB;
                smrRef.rootBone = bonesB[0];
                SkinnedMeshTests.NextSkinningFrame();
                var refVerts = smrRef.DrawGeometry(out _).vertices;

                AssertVec3Close(refVerts, nativeVerts, 1e-5f, "growingBindposes.positions");
            }
            finally
            {
                Object.DestroyImmediate(rootA);
                Object.DestroyImmediate(rootB);
                Object.DestroyImmediate(mesh4);
                Object.DestroyImmediate(mesh2);
                Object.DestroyImmediate(mesh4B);
            }
        }

        [Fact]
        public void BakeMeshReusingTargetWithExistingNormalsAndTangentsPreservesZeroedChannels()
        {
            Assert.True(SkinningNative.HasNative);
            var (root, bones, meshWithAttribs, smr) = BuildRig(32, 4);
            var meshPosOnly = new Mesh
            {
                vertices = meshWithAttribs.vertices,
                boneWeights = meshWithAttribs.boneWeights,
                bindposes = meshWithAttribs.bindposes,
            };
            meshPosOnly.SetTriangles(meshWithAttribs.GetTriangles(0), 0);
            var target = new Mesh();
            try
            {
                PoseBones(bones, 0.7f);
                smr.BakeMesh(target, useScale: false);
                Assert.NotNull(target.m_Normals);
                Assert.NotNull(target.m_Tangents);

                // Second bake uses a position-only source mesh: existing normal/tangent arrays stay allocated and zeroed.
                smr.sharedMesh = meshPosOnly;
                smr.BakeMesh(target, useScale: false);

                Assert.Equal(32, target.vertices.Length);
                Assert.NotNull(target.m_Normals);
                Assert.NotNull(target.m_Tangents);
                foreach (var n in target.m_Normals) Assert.Equal(Vector3.zero, n);
                foreach (var t in target.m_Tangents) Assert.Equal(Vector4.zero, t);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(meshWithAttribs);
                Object.DestroyImmediate(meshPosOnly);
                Object.DestroyImmediate(target);
            }
        }

        [Fact]
        public void OptimizedHierarchyAnimatorSkeletonRetainedMatchesDirectBoneSkinning()
        {
            Assert.True(SkinningNative.HasRetained);
            GameObject MakeOptRig(out Animator anim, out SkinnedMeshRenderer smr)
            {
                var root = new GameObject("opt-root");
                var rig = new GameObject("Rig");
                rig.transform.SetParent(root.transform, false);
                var hips = new GameObject("Hips");
                hips.transform.SetParent(rig.transform, false);
                hips.transform.localPosition = new Vector3(0f, 1f, 0f);
                var spine = new GameObject("Spine");
                spine.transform.SetParent(hips.transform, false);
                spine.transform.localPosition = new Vector3(0f, 1f, 0f);
                var hand = new GameObject("Hand");
                hand.transform.SetParent(spine.transform, false);
                hand.transform.localPosition = new Vector3(1f, 0f, 0f);

                var body = new GameObject("Body");
                body.transform.SetParent(root.transform, false);
                smr = body.AddComponent<SkinnedMeshRenderer>();
                var mesh = new Mesh
                {
                    vertices = new[] { new Vector3(0, 1, 0), new Vector3(0, 2, 0), new Vector3(1, 2, 0), new Vector3(0.5f, 1.5f, 0.2f) },
                    normals = new[] { Vector3.up, Vector3.up, Vector3.right, Vector3.forward },
                    tangents = new[] { new Vector4(1, 0, 0, 1), new Vector4(1, 0, 0, -1), new Vector4(0, 1, 0, 1), new Vector4(0, 0, 1, -1) },
                    triangles = new[] { 0, 1, 2, 1, 2, 3 },
                    boneWeights = new[]
                    {
                        new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                        new BoneWeight { boneIndex0 = 1, weight0 = 1f },
                        new BoneWeight { boneIndex0 = 2, weight0 = 1f },
                        new BoneWeight { boneIndex0 = 0, weight0 = 0.5f, boneIndex1 = 2, weight1 = 0.5f },
                    },
                    bindposes = new[] { hips.transform.worldToLocalMatrix, spine.transform.worldToLocalMatrix, hand.transform.worldToLocalMatrix },
                };
                mesh.m_BoneNameHashes = new[]
                {
                    HashedBindings.Crc32("Rig/Hips"),
                    HashedBindings.Crc32("Rig/Hips/Spine"),
                    HashedBindings.Crc32("Rig/Hips/Spine/Hand"),
                };
                mesh.m_RootBoneNameHash = HashedBindings.Crc32("Rig/Hips");
                smr.sharedMesh = mesh;
                smr.bones = new[] { hips.transform, spine.transform, hand.transform };
                smr.rootBone = hips.transform;
                anim = root.AddComponent<Animator>();
                anim.avatar = AvatarBuilder.BuildGenericAvatar(root, "");
                return root;
            }

            var clip = new AnimationClip();
            clip.SetCurve("Rig/Hips", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 3f));
            clip.SetCurve("Rig/Hips/Spine", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Linear(0f, 1f, 1f, 2.5f));

            var optA = MakeOptRig(out var animA, out var smrA);
            var optB = MakeOptRig(out var animB, out var smrB);
            optA.transform.SetPositionAndRotation(new Vector3(2f, -1f, 3f), Quaternion.Euler(0f, 25f, 0f));
            optB.transform.SetPositionAndRotation(new Vector3(2f, -1f, 3f), Quaternion.Euler(0f, 25f, 0f));
            var gA = PlayableGraph.Create("optA");
            var gB = PlayableGraph.Create("optB");
            try
            {
                AnimatorUtility.OptimizeTransformHierarchy(optA, new[] { "Rig/Hips/Spine/Hand" });
                AnimationPlayableOutput.Create(gA, "a", animA).SetSourcePlayable(AnimationClipPlayable.Create(gA, clip));
                AnimationPlayableOutput.Create(gB, "b", animB).SetSourcePlayable(AnimationClipPlayable.Create(gB, clip));
                gA.Evaluate(0.5f);
                gB.Evaluate(0.5f);

                SkinnedMeshTests.NextSkinningFrame();
                var mOpt = smrA.DrawGeometry(out _);
                var mUnopt = smrB.DrawGeometry(out _);

                AssertVec3Close(mUnopt.vertices, mOpt.vertices, 1e-4f, "optSkel.pos");
                AssertVec3Close(mUnopt.normals, mOpt.normals, 1e-4f, "optSkel.norm");
                AssertVec4Close(mUnopt.tangents, mOpt.tangents, 1e-4f, "optSkel.tan");
            }
            finally
            {
                gA.Destroy();
                gB.Destroy();
                Object.DestroyImmediate(optA);
                Object.DestroyImmediate(optB);
                Object.DestroyImmediate(clip);
            }
        }

        [Fact]
        public void RectTransformBoneHierarchyRetainedSkinsCleanly()
        {
            Assert.True(SkinningNative.HasRetained);
            var (rootA, bonesA, meshA, smrA) = BuildRig(32, 3);
            var rectA = new GameObject("rect-bone-A", typeof(RectTransform)).GetComponent<RectTransform>();
            try
            {
                rectA.SetParent(bonesA[0], false);
                rectA.anchoredPosition = new Vector2(12f, -7f);
                bonesA[1] = rectA;
                smrA.bones = bonesA;

                SkinnedMeshTests.NextSkinningFrame();
                var drawn = smrA.DrawGeometry(out var drawModel);
                var baked = new Mesh();
                try
                {
                    smrA.BakeMesh(baked, useScale: true);
                    Assert.Equal(32, drawn.vertices.Length);
                    Assert.Equal(32, baked.vertices.Length);
                    // Vertex 1 has 100% weight on bone 1 (or mix with bone 1); verify world-to-local bake matches drawn.
                    var w2l = smrA.transform.worldToLocalMatrix;
                    for (int i = 0; i < 32; i++)
                    {
                        var expected = w2l.MultiplyPoint3x4(drawModel.MultiplyPoint3x4(drawn.vertices[i]));
                        Assert.True((expected - baked.vertices[i]).magnitude < 1e-4f, $"rectBone[{i}]");
                    }
                }
                finally { Object.DestroyImmediate(baked); }
            }
            finally
            {
                Object.DestroyImmediate(rootA);
                Object.DestroyImmediate(meshA);
            }
        }

        [Fact]
        public void BlendShapeOnlyNegativeFrameAndLegacyClampMatchAnalyticalValues()
        {
            Assert.True(SkinningNative.HasRetained);
            Mesh BuildShapeMesh()
            {
                var m = new Mesh
                {
                    vertices = new[] { Vector3.zero, Vector3.right, Vector3.up, Vector3.forward },
                    normals = new[] { Vector3.up, Vector3.up, Vector3.up, Vector3.up },
                    tangents = new[] { new Vector4(1, 0, 0, 1), new Vector4(1, 0, 0, -1), new Vector4(1, 0, 0, 1), new Vector4(1, 0, 0, -1) },
                    triangles = new[] { 0, 1, 2, 1, 2, 3 },
                };
                var dNeg = new[] { new Vector3(-1, 0, 0), new Vector3(0, -1, 0), new Vector3(0, 0, -1), new Vector3(-0.5f, 0.5f, 0) };
                var dPos = new[] { new Vector3(2, 0, 0), new Vector3(0, 2, 0), new Vector3(0, 0, 2), new Vector3(1, -1, 0.5f) };
                var dn = new[] { new Vector3(0.1f, 0, 0), new Vector3(0, 0.1f, 0), new Vector3(0, 0, 0.1f), new Vector3(0.05f, 0.05f, 0) };
                m.AddBlendShapeFrame("NegToPos", -50f, dNeg, dn, null);
                m.AddBlendShapeFrame("NegToPos", 100f, dPos, null, dn);
                return m;
            }

            var goA = new GameObject("bs-only-A");
            var mA = BuildShapeMesh();
            var smrA = goA.AddComponent<SkinnedMeshRenderer>();
            smrA.sharedMesh = mA;
            bool prevClamp = UnityEditor.PlayerSettings.legacyClampBlendShapeWeights;
            try
            {
                foreach (bool clamp in new[] { false, true })
                {
                    UnityEditor.PlayerSettings.legacyClampBlendShapeWeights = clamp;
                    foreach (float w in new[] { -75f, 0f, 40f, 150f })
                    {
                        smrA.SetBlendShapeWeight(0, w);
                        SkinnedMeshTests.NextSkinningFrame();
                        var outNative = smrA.DrawGeometry(out _);

                        var expectedVerts = (Vector3[])mA.m_Vertices.Clone();
                        var expectedNorms = (Vector3[])mA.m_Normals.Clone();
                        var expectedTans = (Vector4[])mA.m_Tangents.Clone();
                        mA.AddBlendShapes(new[] { w }, expectedVerts, expectedNorms, expectedTans);

                        AssertVec3Close(expectedVerts, outNative.vertices, 1e-5f, $"bsOnly(clamp={clamp},w={w}).pos");
                        AssertVec3Close(expectedNorms, outNative.normals, 1e-5f, $"bsOnly(clamp={clamp},w={w}).norm");
                        AssertVec4Close(expectedTans, outNative.tangents, 1e-5f, $"bsOnly(clamp={clamp},w={w}).tan");
                    }
                }
            }
            finally
            {
                UnityEditor.PlayerSettings.legacyClampBlendShapeWeights = prevClamp;
                Object.DestroyImmediate(goA);
                Object.DestroyImmediate(mA);
            }
        }

        [Fact]
        public void SkinningPassBatchesMultipleBufferUsersWithAlternationAndStaticDirtyRefresh()
        {
            Assert.True(SkinningNative.HasRetained);
            var (root1, bones1, mesh1, smr1) = BuildRig(64, 6, blendShapeCount: 2, negativeScale: true);
            var (root2, bones2, mesh2, smr2) = BuildRig(64, 6, blendShapeCount: 2, negativeScale: false);
            try
            {
                // Advance past birth pass so GetVertexBuffer registers both in s_BufferUsers.
                SkinnedMeshTests.NextSkinningFrame();
                using (smr1.GetVertexBuffer()) { }
                using (smr2.GetVertexBuffer()) { }

                // Pass 1: move both rigs and mark motion vectors drawn.
                PoseBones(bones1, 0.5f);
                PoseBones(bones2, 1.1f);
                smr1.SetBlendShapeWeight(0, 65f);
                smr2.SetBlendShapeWeight(0, 80f);
                SkinnedMeshTests.NextSkinningFrame();
                var pos1Pass1 = (Vector3[])smr1.m_Skinned.vertices.Clone();
                smr1.m_MotionEpoch = SkinnedMeshRenderer.SkinPass;
                smr2.m_MotionEpoch = SkinnedMeshRenderer.SkinPass;

                // Pass 2: move bones1 only; bones2 stays static. Both alternate buffers; smr1's previous == pass1!
                PoseBones(bones1, 1.8f);
                SkinnedMeshTests.NextSkinningFrame();
                Assert.NotNull(smr1.m_SkinnedPrevious);
                AssertVec3BitEqual(pos1Pass1, smr1.m_SkinnedPrevious.vertices, "pass.prev");
                Assert.NotEqual(pos1Pass1[1], smr1.m_Skinned.vertices[1]);

                // Pass 3: no motion vectors drawn, static pose on both -> rooted GPU dirty refresh must still fire!
                smr1.m_Skinned.Sync();
                smr2.m_Skinned.Sync();
                SkinnedMeshTests.NextSkinningFrame();
                Assert.True(smr1.m_Skinned.HasPendingGraphicsVertexUpload);
                Assert.True(smr2.m_Skinned.HasPendingGraphicsVertexUpload);
            }
            finally
            {
                Object.DestroyImmediate(root1);
                Object.DestroyImmediate(root2);
                Object.DestroyImmediate(mesh1);
                Object.DestroyImmediate(mesh2);
            }
        }

        [Fact]
        public void BakeMeshZeroBindposeStaysZeroWithNonIdentityRendererTransform()
        {
            Assert.True(SkinningNative.HasRetained);
            var go = new GameObject("zero-bindpose-smr");
            go.transform.position = new Vector3(10f, -5f, 7f);
            go.transform.rotation = Quaternion.Euler(0f, 45f, 0f);
            var bone = new GameObject("bone0").transform;
            bone.SetParent(go.transform, false);
            bone.localPosition = new Vector3(2f, 3f, 4f);
            var mesh = new Mesh
            {
                vertices = new[] { new Vector3(1f, 2f, 3f), new Vector3(-2f, 0.5f, 1.5f), new Vector3(0.5f, -1f, 2f) },
                normals = new[] { Vector3.up, Vector3.right, Vector3.forward },
                triangles = new[] { 0, 1, 2 },
                boneWeights = new[]
                {
                    new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                    new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                    new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                },
                bindposes = new[] { Matrix4x4.zero },
            };
            var smr = go.AddComponent<SkinnedMeshRenderer>();
            smr.sharedMesh = mesh;
            smr.bones = new[] { bone };
            var baked = new Mesh();
            try
            {
                smr.BakeMesh(baked, useScale: false);
                var verts = baked.vertices;
                Assert.Equal(3, verts.Length);
                for (int i = 0; i < verts.Length; i++)
                    Assert.Equal(Vector3.zero, verts[i]);
            }
            finally
            {
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(mesh);
                Object.DestroyImmediate(baked);
            }
        }

        [Fact]
        public void EmptyAndMissingBoneMeshesSkinAndBakeWithoutThrowing()
        {
            Assert.True(SkinningNative.HasRetained);
            var go = new GameObject("empty-smr");
            go.transform.position = new Vector3(3f, 4f, 5f);
            var emptyMesh = new Mesh();
            var missingBoneMesh = new Mesh
            {
                vertices = new[] { new Vector3(1f, 0f, 0f), new Vector3(0f, 1f, 0f), new Vector3(0f, 0f, 1f) },
                triangles = new[] { 0, 1, 2 },
                boneWeights = new[]
                {
                    new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                    new BoneWeight { boneIndex0 = 99, weight0 = 1f },
                    new BoneWeight { boneIndex0 = -1, weight0 = 0f },
                },
                bindposes = new[] { Matrix4x4.identity },
            };
            var smr = go.AddComponent<SkinnedMeshRenderer>();
            var baked = new Mesh();
            try
            {
                smr.sharedMesh = emptyMesh;
                SkinnedMeshTests.NextSkinningFrame();
                var drawnEmpty = smr.DrawGeometry(out _);
                Assert.Empty(drawnEmpty.vertices);
                smr.BakeMesh(baked);
                Assert.Empty(baked.vertices);

                smr.sharedMesh = missingBoneMesh;
                smr.bones = new Transform[] { null };
                SkinnedMeshTests.NextSkinningFrame();
                var drawnMissing = smr.DrawGeometry(out var missingModel);
                Assert.Equal(3, drawnMissing.vertices.Length);
                var worldMissing = new Vector3[3];
                for (int i = 0; i < 3; i++)
                    worldMissing[i] = missingModel.MultiplyPoint3x4(drawnMissing.vertices[i]);
                AssertVec3Close(
                    new[] { new Vector3(4f, 4f, 5f), new Vector3(3f, 5f, 5f), new Vector3(3f, 4f, 6f) },
                    worldMissing, 1e-5f, "missingBone");
            }
            finally
            {
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(emptyMesh);
                Object.DestroyImmediate(missingBoneMesh);
                Object.DestroyImmediate(baked);
            }
        }

        [Fact]
        public void RetainedSkinningUpdatesVertexAttributeQueriesWithoutCpuReadback()
        {
            Assert.True(SkinningNative.HasRetained);
            var go = new GameObject("attr-change-smr");
            var mesh = new Mesh
            {
                vertices = new[] { Vector3.zero, Vector3.right, Vector3.up },
                triangles = new[] { 0, 1, 2 },
                boneWeights = new[]
                {
                    new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                    new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                    new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                },
                bindposes = new[] { Matrix4x4.identity },
            };
            var smr = go.AddComponent<SkinnedMeshRenderer>();
            smr.bones = new[] { go.transform };
            smr.sharedMesh = mesh;
            try
            {
                // Initial skin: position only (no normals, no tangents).
                SkinnedMeshTests.NextSkinningFrame();
                var drawn = smr.DrawGeometry(out _);
                Assert.True(drawn.m_NativeSkinReadbackPending);
                Assert.True(drawn.HasVertexAttribute(Rendering.VertexAttribute.Position));
                Assert.False(drawn.HasVertexAttribute(Rendering.VertexAttribute.Normal));
                Assert.False(drawn.HasVertexAttribute(Rendering.VertexAttribute.Tangent));

                // Source mesh gains normals & tangents -> layout queries must reflect them BEFORE readback.
                mesh.normals = new[] { Vector3.forward, Vector3.forward, Vector3.forward };
                mesh.tangents = new[] { new Vector4(1, 0, 0, 1), new Vector4(1, 0, 0, 1), new Vector4(1, 0, 0, 1) };
                SkinnedMeshTests.NextSkinningFrame();
                drawn = smr.DrawGeometry(out _);
                Assert.True(drawn.m_NativeSkinReadbackPending);
                Assert.True(drawn.HasVertexAttribute(Rendering.VertexAttribute.Normal));
                Assert.True(drawn.HasVertexAttribute(Rendering.VertexAttribute.Tangent));

                // Source mesh drops tangents -> layout queries must drop Tangent BEFORE readback.
                mesh.tangents = null;
                SkinnedMeshTests.NextSkinningFrame();
                drawn = smr.DrawGeometry(out _);
                Assert.True(drawn.m_NativeSkinReadbackPending);
                Assert.True(drawn.HasVertexAttribute(Rendering.VertexAttribute.Normal));
                Assert.False(drawn.HasVertexAttribute(Rendering.VertexAttribute.Tangent));
            }
            finally
            {
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(mesh);
            }
        }

        [Fact]
        public void NativeRecalculateNormalsMatchesReferenceWithZeroAllocations()
        {
            Assert.True(SkinningNative.HasRecalculateNormals, "native RecalculateNormalsSubmesh should be installed");

            // Build a multi-submesh >4096-vert grid with baseVertex, degenerate triangle, NaN vertex,
            // and a Lines submesh (which must be ignored).
            const int grid = 68; // 4624 verts + 4 extra = 4628 (> PARALLEL_VERTEX_THRESHOLD)
            int gridVerts = grid * grid;
            var verts = new Vector3[gridVerts + 4];
            for (int y = 0; y < grid; y++)
            {
                for (int x = 0; x < grid; x++)
                {
                    float fx = x * 0.1f, fy = y * 0.1f;
                    verts[y * grid + x] = new Vector3(fx, fy, Mathf.Sin(fx * 1.1f) * Mathf.Cos(fy * 0.7f));
                }
            }
            verts[gridVerts + 0] = new Vector3(1f, 2f, 3f); // degenerate vertex
            verts[gridVerts + 1] = new Vector3(float.NaN, 0f, 0f); // NaN vertex
            verts[gridVerts + 2] = new Vector3(1f, 0f, 0f);
            verts[gridVerts + 3] = new Vector3(0f, 1f, 0f);

            int halfRows = (grid - 1) / 2;
            var sub0 = new System.Collections.Generic.List<int>();
            var sub1 = new System.Collections.Generic.List<int>();
            for (int y = 0; y < grid - 1; y++)
            {
                var dst = y < halfRows ? sub0 : sub1;
                int baseOff = y < halfRows ? 0 : halfRows * grid;
                for (int x = 0; x < grid - 1; x++)
                {
                    int i0 = y * grid + x - baseOff;
                    int i1 = i0 + 1;
                    int i2 = i0 + grid;
                    int i3 = i2 + 1;
                    dst.Add(i0); dst.Add(i1); dst.Add(i2);
                    dst.Add(i1); dst.Add(i3); dst.Add(i2);
                }
            }
            // Add degenerate + NaN triangles to sub0
            sub0.Add(gridVerts); sub0.Add(gridVerts); sub0.Add(gridVerts);
            sub0.Add(gridVerts + 1); sub0.Add(gridVerts + 2); sub0.Add(gridVerts + 3);

            var sub0Arr = sub0.ToArray();
            var sub1Arr = sub1.ToArray();
            int sub1Base = halfRows * grid;

            var mesh = new Mesh { indexFormat = Rendering.IndexFormat.UInt32 };
            try
            {
                mesh.vertices = verts;
                mesh.subMeshCount = 3;
                mesh.SetIndices(sub0Arr, MeshTopology.Triangles, 0, calculateBounds: false, baseVertex: 0);
                mesh.SetIndices(new[] { 0, 1, 2, 3 }, MeshTopology.Lines, 1, calculateBounds: false, baseVertex: 0);
                mesh.SetIndices(sub1Arr, MeshTopology.Triangles, 2, calculateBounds: false, baseVertex: sub1Base);

                // Warm up once so m_Normals buffer is allocated & reusable.
                mesh.RecalculateNormals();

                // Verify zero steady-state managed allocations on repeated RecalculateNormals calls.
                long allocBefore = System.GC.GetAllocatedBytesForCurrentThread();
                for (int iter = 0; iter < 5; iter++)
                    mesh.RecalculateNormals();
                long allocAfter = System.GC.GetAllocatedBytesForCurrentThread();
                Assert.Equal(0L, allocAfter - allocBefore);

                var actual = mesh.normals;

                // Compute scalar C# reference.
                var expected = new Vector3[verts.Length];
                void Accum(int[] idxs, int bv)
                {
                    for (int i = 0; i + 2 < idxs.Length; i += 3)
                    {
                        int a = idxs[i] + bv, b = idxs[i + 1] + bv, c = idxs[i + 2] + bv;
                        var n = Vector3.Cross(verts[b] - verts[a], verts[c] - verts[a]);
                        expected[a] += n;
                        expected[b] += n;
                        expected[c] += n;
                    }
                }
                Accum(sub0Arr, 0);
                Accum(sub1Arr, sub1Base);
                for (int i = 0; i < expected.Length; i++) expected[i] = expected[i].normalized;

                Assert.Equal(expected.Length, actual.Length);
                for (int i = 0; i < expected.Length; i++)
                {
                    Assert.True(
                        Mathf.Abs(expected[i].x - actual[i].x) <= 1e-5f
                        && Mathf.Abs(expected[i].y - actual[i].y) <= 1e-5f
                        && Mathf.Abs(expected[i].z - actual[i].z) <= 1e-5f,
                        $"normal[{i}] mismatch: expected {expected[i]}, got {actual[i]}");
                }
                Assert.Equal(Vector3.zero, actual[gridVerts]);
                Assert.Equal(Vector3.zero, actual[gridVerts + 1]);
            }
            finally
            {
                Object.DestroyImmediate(mesh);
            }
        }
    }
}

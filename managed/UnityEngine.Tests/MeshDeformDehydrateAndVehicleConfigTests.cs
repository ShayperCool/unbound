using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class MeshDeformDehydrateAndVehicleConfigTests
    {
        static readonly FieldInfo s_NativeApi = typeof(Native).GetField("s_Api", BindingFlags.NonPublic | BindingFlags.Static);
        static readonly FieldInfo s_NativeReady = typeof(Native).GetField("s_Ready", BindingFlags.NonPublic | BindingFlags.Static);

        sealed class CapturedMeshUpload
        {
            public ulong Handle;
            public int VertexCount;
            public int IndexCount;
            public int SubmeshCount;
            public Vector3[] Positions;
            public Vector3[] Normals;
            public Vector4[] Tangents;
        }

        static readonly List<CapturedMeshUpload> s_Uploads = new List<CapturedMeshUpload>();

        [UnmanagedCallersOnly]
        static unsafe void CaptureUpload(ulong handle, MeshPacket* p)
        {
            int n = p->VertexCount;
            bool isNativeDeform = p->SubmeshCount == Native.MeshPacketDeformedNative
                || p->SubmeshCount == Native.MeshPacketParticleNative;
            var entry = new CapturedMeshUpload
            {
                Handle = handle,
                VertexCount = n,
                IndexCount = p->IndexCount,
                SubmeshCount = p->SubmeshCount,
            };
            if (!isNativeDeform && n > 0)
            {
                if (p->Positions != null)
                {
                    entry.Positions = new Vector3[n];
                    new ReadOnlySpan<Vector3>(p->Positions, n).CopyTo(entry.Positions);
                }
                if (p->Normals != null)
                {
                    entry.Normals = new Vector3[n];
                    new ReadOnlySpan<Vector3>(p->Normals, n).CopyTo(entry.Normals);
                }
                if (p->Tangents != null)
                {
                    entry.Tangents = new Vector4[n];
                    new ReadOnlySpan<Vector4>(p->Tangents, n).CopyTo(entry.Tangents);
                }
            }
            s_Uploads.Add(entry);
        }

        [UnmanagedCallersOnly]
        static void NoRelease(ulong handle) { }

        [UnmanagedCallersOnly]
        static unsafe void NoSubmit(byte* commands, long length) { }

        static unsafe IDisposable InstallCaptureApi()
        {
            s_Uploads.Clear();
            object prevApi = s_NativeApi.GetValue(null);
            object prevReady = s_NativeReady.GetValue(null);
            var api = new NativeApi
            {
                Version = NativeApi.CurrentVersion,
                UploadMesh = &CaptureUpload,
                ReleaseMesh = &NoRelease,
                SubmitCommands = &NoSubmit,
            };
            Native.Initialize(&api);
            return new RestoreAction(() =>
            {
                s_NativeApi.SetValue(null, prevApi);
                s_NativeReady.SetValue(null, prevReady);
                s_Uploads.Clear();
            });
        }

        sealed class RestoreAction : IDisposable
        {
            readonly Action m_Restore;
            public RestoreAction(Action restore) => m_Restore = restore;
            public void Dispose() => m_Restore();
        }

        static YDocument MakeSerializedMeshDoc(long fileId, string name, bool isReadable)
        {
            var verts = new Vector3[]
            {
                new(0f, 0f, 0f),
                new(2f, 0f, 0f),
                new(2f, 3f, 0f),
                new(0f, 3f, 0f),
            };
            var norms = new Vector3[]
            {
                Vector3.back, Vector3.back, Vector3.back, Vector3.back,
            };
            var uvs = new Vector2[]
            {
                new(0f, 0f), new(1f, 0f), new(1f, 1f), new(0f, 1f),
            };
            // Stream 0: pos(12) + normal(12) + uv0(8) = 32 bytes/vertex.
            var vBytes = new byte[4 * 32];
            var vSpan = vBytes.AsSpan();
            for (int i = 0; i < 4; i++)
            {
                int off = i * 32;
                MemoryMarshal.Write(vSpan.Slice(off, 12), in verts[i]);
                MemoryMarshal.Write(vSpan.Slice(off + 12, 12), in norms[i]);
                MemoryMarshal.Write(vSpan.Slice(off + 24, 8), in uvs[i]);
            }
            var idx = new ushort[] { 0, 1, 2, 0, 2, 3 };
            var idxBytes = MemoryMarshal.AsBytes(idx.AsSpan()).ToArray();

            string vHex = Convert.ToHexString(vBytes).ToLowerInvariant();
            string idxHex = Convert.ToHexString(idxBytes).ToLowerInvariant();
            string yaml = $@"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!43 &{fileId}
Mesh:
  m_Name: {name}
  m_SubMeshes:
  - firstByte: 0
    indexCount: 6
    topology: 0
    baseVertex: 0
    firstVertex: 0
    vertexCount: 4
    localAABB:
      m_Center: {{x: 1, y: 1.5, z: 0}}
      m_Extent: {{x: 1, y: 1.5, z: 0}}
  m_IndexFormat: 0
  m_IndexBuffer: {idxHex}
  m_VertexData:
    m_VertexCount: 4
    m_Channels:
    - stream: 0
      offset: 0
      format: 0
      dimension: 3
    - stream: 0
      offset: 12
      format: 0
      dimension: 3
    - stream: 0
      offset: 0
      format: 0
      dimension: 0
    - stream: 0
      offset: 0
      format: 0
      dimension: 0
    - stream: 0
      offset: 24
      format: 0
      dimension: 2
    _typelessdata: {vHex}
  m_LocalAABB:
    m_Center: {{x: 1, y: 1.5, z: 0}}
    m_Extent: {{x: 1, y: 1.5, z: 0}}
  m_IsReadable: {(isReadable ? 1 : 0)}
";
            return Unbound.Tests.UnityYaml.Parse(yaml)[0];
        }

        [Fact]
        public void DynamicMeshScriptDeformUploadPacketsUseDeformedOnlyAndFallbackOnTopologyOrAttributeChange()
        {
            using var _ = InstallCaptureApi();
            var mesh = new Mesh { name = "DynamicSoftbody" };
            try
            {
                var v0 = new Vector3[] { new(0, 0, 0), new(1, 0, 0), new(1, 1, 0), new(0, 1, 0) };
                var n0 = new Vector3[] { Vector3.back, Vector3.back, Vector3.back, Vector3.back };
                var t0 = new Vector4[] { new(1, 0, 0, 1), new(1, 0, 0, 1), new(1, 0, 0, 1), new(1, 0, 0, 1) };
                var uv0 = new Vector2[] { new(0, 0), new(1, 0), new(1, 1), new(0, 1) };
                var tris = new int[] { 0, 1, 2, 0, 2, 3 };

                mesh.SetVertices(v0);
                mesh.SetNormals(n0);
                mesh.SetTangents(t0);
                mesh.SetUVs(0, uv0);
                mesh.SetTriangles(tris, 0);

                // Initial full upload establishes m_FullUploadedVertexCount = 4.
                mesh.Sync();
                Assert.Single(s_Uploads);
                Assert.Equal(1, s_Uploads[0].SubmeshCount);
                Assert.Equal(4, s_Uploads[0].VertexCount);
                Assert.Equal(6, s_Uploads[0].IndexCount);
                Assert.False(mesh.m_DeformedOnlyDirty);

                // Sequential property setters (vertices + normals + tangents) in one frame keep deformedOnly.
                var v1 = new Vector3[] { new(0, 0, 1), new(1, 0, 1), new(1, 1, 2), new(0, 1, 1) };
                var n1 = new Vector3[] { Vector3.up, Vector3.up, Vector3.up, Vector3.up };
                var t1 = new Vector4[] { new(0, 0, 1, -1), new(0, 0, 1, -1), new(0, 0, 1, -1), new(0, 0, 1, -1) };
                mesh.vertices = v1;
                Assert.True(mesh.m_DeformedOnlyDirty);
                mesh.normals = n1;
                Assert.True(mesh.m_DeformedOnlyDirty);
                mesh.tangents = t1;
                Assert.True(mesh.m_DeformedOnlyDirty);

                mesh.Sync();
                Assert.Equal(2, s_Uploads.Count);
                Assert.Equal(-1, s_Uploads[1].SubmeshCount);
                Assert.Equal(4, s_Uploads[1].VertexCount);
                Assert.Equal(v1, s_Uploads[1].Positions);
                Assert.Equal(n1, s_Uploads[1].Normals);
                Assert.Equal(t1, s_Uploads[1].Tangents);

                // Sequential SetVertices + SetNormals + SetTangents in one frame keep deformedOnly.
                var v2 = new Vector3[] { new(0, 1, 0), new(2, 1, 0), new(2, 2, 0), new(0, 2, 0) };
                var n2 = new Vector3[] { Vector3.forward, Vector3.forward, Vector3.forward, Vector3.forward };
                var t2 = new Vector4[] { new(0, 1, 0, 1), new(0, 1, 0, 1), new(0, 1, 0, 1), new(0, 1, 0, 1) };
                mesh.SetVertices(v2);
                mesh.SetNormals(n2);
                mesh.SetTangents(t2);
                Assert.True(mesh.m_DeformedOnlyDirty);

                mesh.Sync();
                Assert.Equal(3, s_Uploads.Count);
                Assert.Equal(-1, s_Uploads[2].SubmeshCount);
                Assert.Equal(v2, s_Uploads[2].Positions);
                Assert.Equal(n2, s_Uploads[2].Normals);
                Assert.Equal(t2, s_Uploads[2].Tangents);

                // RecalculateNormals + RecalculateTangents in one frame preserve deformedOnly.
                mesh.SetVertices(v1);
                mesh.RecalculateNormals();
                mesh.RecalculateTangents();
                Assert.True(mesh.m_DeformedOnlyDirty);
                mesh.Sync();
                Assert.Equal(-1, s_Uploads[3].SubmeshCount);

                // Control 1: UV mutation clears deformedOnly even if SetVertices/SetNormals/SetTangents follow.
                mesh.SetUVs(0, uv0);
                Assert.False(mesh.m_DeformedOnlyDirty);
                mesh.SetVertices(v2);
                mesh.SetNormals(n2);
                mesh.SetTangents(t2);
                Assert.False(mesh.m_DeformedOnlyDirty);
                mesh.Sync();
                Assert.Equal(1, s_Uploads[4].SubmeshCount);

                // Control 2: Index / topology mutation forces full upload.
                mesh.SetTriangles(new[] { 0, 1, 2 }, 0);
                Assert.False(mesh.m_DeformedOnlyDirty);
                mesh.Sync();
                Assert.Equal(1, s_Uploads[5].SubmeshCount);
                Assert.Equal(3, s_Uploads[5].IndexCount);

                // Control 3: BoneWeight mutation forces full upload.
                mesh.boneWeights = new BoneWeight[4];
                Assert.False(mesh.m_DeformedOnlyDirty);
                mesh.Sync();
                Assert.Equal(1, s_Uploads[6].SubmeshCount);

                // Control 4: Vertex count change forces full upload.
                mesh.SetVertices(new Vector3[] { new(0, 0, 0), new(1, 0, 0), new(1, 1, 0), new(0, 1, 0), new(2, 2, 0) });
                Assert.False(mesh.m_DeformedOnlyDirty);
                mesh.Sync();
                Assert.Equal(1, s_Uploads[7].SubmeshCount);
                Assert.Equal(5, s_Uploads[7].VertexCount);

                // Control 5: Clear() clears deformedOnly.
                mesh.Clear(true);
                Assert.False(mesh.m_DeformedOnlyDirty);

                // Control 6: Streamed mesh followed by same-count SetVertices falls back to full upload.
                mesh.SetVertices(v0);
                mesh.SetTriangles(tris, 0);
                mesh.WriteStreamedTriangles(tris, 3, index32: false, streaming: true);
                mesh.FinishStreamedWrite(4, 3, streaming: true);
                mesh.Sync();
                int uploadsBeforeStreamEdit = s_Uploads.Count;
                mesh.SetVertices(v1);
                Assert.False(mesh.m_DeformedOnlyDirty);
                mesh.Sync();
                Assert.Equal(uploadsBeforeStreamEdit + 1, s_Uploads.Count);
                Assert.Equal(1, s_Uploads[^1].SubmeshCount);
                Assert.Equal(6, s_Uploads[^1].IndexCount);
            }
            finally
            {
                Object.DestroyImmediate(mesh);
            }
        }

        [Fact]
        public void AndroidSerializedAssetAndBundleNonReadableMeshesDehydrateAndRehydrateWhileReadableRetainsCpu()
        {
            using var _ = InstallCaptureApi();
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            var prevLoadDoc = Mesh.LoadSerializedMeshDocument;
            var prevHydrator = Mesh.DeferredMeshHydrator;

            var assetNonReadableDoc = MakeSerializedMeshDoc(4300000, "AssetStaticProp", isReadable: false);
            var assetReadableDoc = MakeSerializedMeshDoc(4300001, "AssetReadableProp", isReadable: true);
            var bundleNonReadableDoc = MakeSerializedMeshDoc(5300000, "BundleStaticProp", isReadable: false);
            var bundleReadableDoc = MakeSerializedMeshDoc(5300001, "BundleReadableProp", isReadable: true);

            const string assetGuid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
            const string bundleFile = "CAB-android-dehydrate-test";
            const string bundleGuid = "bundle:" + bundleFile;

            int assetReloads = 0;
            Mesh assetNonReadable = null, assetReadable = null, bundleNonReadable = null, bundleReadable = null, editorMesh = null;
            AssetBundle fakeBundle = null;
            try
            {
                Mesh.LoadSerializedMeshDocument = (guid, fileId) =>
                {
                    if (guid == assetGuid && fileId == assetNonReadableDoc.FileId)
                    {
                        assetReloads++;
                        return assetNonReadableDoc;
                    }
                    return prevLoadDoc(guid, fileId);
                };

                ProjectInfo.IsAndroidPlayer = true;

                // 1. Serialized .asset meshes on Android: non-readable dehydrates, readable retains CPU.
                var assetFile = ObjectGraphBuilder.Build(
                    new List<YDocument> { assetNonReadableDoc, assetReadableDoc },
                    "Assets/Props/TestMeshes.asset",
                    assetGuid,
                    ObjectGraphBuilder.Kind.Asset,
                    scene: null);

                assetNonReadable = (Mesh)assetFile.Objects[assetNonReadableDoc.FileId];
                assetReadable = (Mesh)assetFile.Objects[assetReadableDoc.FileId];

                Assert.False(assetNonReadable.isReadable);
                Assert.True(assetNonReadable.m_DeferredModel);
                Assert.Equal(0L, assetNonReadable.CpuGeometryBytes);
                Assert.Empty(assetNonReadable.m_Vertices);
                Assert.Null(assetNonReadable.m_Normals);
                Assert.NotEqual(0UL, assetNonReadable.m_Handle);
                Assert.False(assetNonReadable.m_Dirty);
                Assert.Equal(4, assetNonReadable.vertexCount);
                Assert.Equal(1, assetNonReadable.subMeshCount);
                Assert.Equal(6u, assetNonReadable.GetIndexCount(0));
                Assert.Equal(new Vector3(1f, 1.5f, 0f), assetNonReadable.bounds.center);
                Assert.Equal(new Vector3(2f, 3f, 0f), assetNonReadable.bounds.size);
                Assert.True(assetNonReadable.HasVertexAttribute(VertexAttribute.Normal));
                Assert.True(assetNonReadable.HasVertexAttribute(VertexAttribute.TexCoord0));

                // Fast sync on dehydrated mesh is a no-op with zero re-uploads or rehydration.
                int uploadCountAfterAssetLoad = s_Uploads.Count;
                Assert.Equal(assetNonReadable.m_Handle, assetNonReadable.SyncFast());
                Assert.Equal(assetNonReadable.m_Handle, assetNonReadable.Sync());
                Assert.Equal(uploadCountAfterAssetLoad, s_Uploads.Count);
                Assert.Equal(0, assetReloads);

                // Control: readable .asset mesh stays hydrated with full CPU geometry.
                Assert.True(assetReadable.isReadable);
                Assert.False(assetReadable.m_DeferredModel);
                Assert.True(assetReadable.CpuGeometryBytes > 0);
                Assert.Equal(4, assetReadable.vertices.Length);
                Assert.Equal(new Vector3(2f, 3f, 0f), assetReadable.vertices[2]);

                // Engine read (e.g. MeshCollider) transparently rehydrates the .asset mesh.
                using (Mesh.EngineReads())
                {
                    Assert.Equal(assetReadable.vertices, assetNonReadable.vertices);
                    Assert.Equal(assetReadable.normals, assetNonReadable.normals);
                    Assert.Equal(assetReadable.GetTriangles(0), assetNonReadable.GetTriangles(0));
                }
                Assert.Equal(1, assetReloads);
                Assert.False(assetNonReadable.m_DeferredModel);
                Assert.False(assetNonReadable.isReadable);
                Assert.False(assetNonReadable.m_Dirty);

                // 2. AssetBundle meshes on Android: non-readable dehydrates, readable retains CPU,
                //    and BundleFiles.TryLoadMeshDocument transparently rehydrates on EngineReads.
                fakeBundle = (AssetBundle)Activator.CreateInstance(typeof(AssetBundle), nonPublic: true);
                var bundleDocs = new List<YDocument> { bundleNonReadableDoc, bundleReadableDoc };
                BundleFiles.Register(fakeBundle, bundleFile);
                BundleFiles.KeepDocuments(fakeBundle, bundleFile, bundleDocs);

                var bundleBuilt = ObjectGraphBuilder.Build(
                    bundleDocs,
                    bundleFile,
                    bundleGuid,
                    ObjectGraphBuilder.Kind.Bundle,
                    scene: null);

                bundleNonReadable = (Mesh)bundleBuilt.Objects[bundleNonReadableDoc.FileId];
                bundleReadable = (Mesh)bundleBuilt.Objects[bundleReadableDoc.FileId];

                Assert.False(bundleNonReadable.isReadable);
                Assert.True(bundleNonReadable.m_DeferredModel);
                Assert.Equal(0L, bundleNonReadable.CpuGeometryBytes);
                Assert.NotEqual(0UL, bundleNonReadable.m_Handle);
                Assert.Equal(4, bundleNonReadable.vertexCount);
                Assert.Equal(6u, bundleNonReadable.GetIndexCount(0));
                Assert.Equal(new Vector3(1f, 1.5f, 0f), bundleNonReadable.bounds.center);

                Assert.True(bundleReadable.isReadable);
                Assert.False(bundleReadable.m_DeferredModel);
                Assert.True(bundleReadable.CpuGeometryBytes > 0);

                using (Mesh.EngineReads())
                {
                    Assert.Equal(bundleReadable.vertices, bundleNonReadable.vertices);
                    Assert.Equal(bundleReadable.GetTriangles(0), bundleNonReadable.GetTriangles(0));
                }
                Assert.False(bundleNonReadable.m_DeferredModel);
                Assert.False(bundleNonReadable.isReadable);
                Assert.False(bundleNonReadable.m_Dirty);

                // 3. Control: non-Android (Editor) does not dehydrate serialized .asset meshes on load.
                ProjectInfo.IsAndroidPlayer = false;
                var editorFile = ObjectGraphBuilder.Build(
                    new List<YDocument> { MakeSerializedMeshDoc(6300000, "EditorStaticProp", isReadable: false) },
                    "Assets/Props/EditorProp.asset",
                    "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    ObjectGraphBuilder.Kind.Asset,
                    scene: null);
                editorMesh = (Mesh)editorFile.Objects[6300000];
                Assert.False(editorMesh.isReadable);
                Assert.False(editorMesh.m_DeferredModel);
                Assert.True(editorMesh.CpuGeometryBytes > 0);
            }
            finally
            {
                BundleFiles.Unregister(bundleFile, destroyObjects: false);
                if (fakeBundle != null) Object.DestroyImmediate(fakeBundle, allowDestroyingAssets: true);
                if (assetNonReadable != null) Object.DestroyImmediate(assetNonReadable);
                if (assetReadable != null) Object.DestroyImmediate(assetReadable);
                if (bundleNonReadable != null) Object.DestroyImmediate(bundleNonReadable);
                if (bundleReadable != null) Object.DestroyImmediate(bundleReadable);
                if (editorMesh != null) Object.DestroyImmediate(editorMesh);
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                Mesh.LoadSerializedMeshDocument = prevLoadDoc;
                Mesh.DeferredMeshHydrator = prevHydrator;
            }
        }

        static (GameObject Root, SkinnedMeshRenderer Renderer, Transform Bone, Mesh SourceMesh) MakeSkinnedRig(string name, bool readable)
        {
            var root = new GameObject(name);
            var boneGo = new GameObject(name + "_Bone");
            boneGo.transform.SetParent(root.transform, false);
            var smr = root.AddComponent<SkinnedMeshRenderer>();

            var mesh = new Mesh { name = name + "_Mesh" };
            mesh.SetVertices(new Vector3[]
            {
                new(0f, 0f, 0f),
                new(1f, 0f, 0f),
                new(1f, 1f, 0f),
                new(0f, 1f, 0f),
            });
            mesh.SetNormals(new Vector3[] { Vector3.back, Vector3.back, Vector3.back, Vector3.back });
            mesh.SetTangents(new Vector4[]
            {
                new(1f, 0f, 0f, 1f), new(1f, 0f, 0f, 1f), new(1f, 0f, 0f, 1f), new(1f, 0f, 0f, 1f),
            });
            mesh.SetUVs(0, new Vector2[] { new(0, 0), new(1, 0), new(1, 1), new(0, 1) });
            mesh.SetTriangles(new[] { 0, 1, 2, 0, 2, 3 }, 0);
            mesh.boneWeights = new BoneWeight[]
            {
                new() { boneIndex0 = 0, weight0 = 1f },
                new() { boneIndex0 = 0, weight0 = 1f },
                new() { boneIndex0 = 0, weight0 = 1f },
                new() { boneIndex0 = 0, weight0 = 1f },
            };
            mesh.bindposes = new[] { Matrix4x4.identity };
            mesh.RecalculateBounds();
            if (!readable) mesh.SetReadableQuietly(false);

            smr.sharedMesh = mesh;
            smr.bones = new[] { boneGo.transform };
            smr.rootBone = boneGo.transform;
            return (root, smr, boneGo.transform, mesh);
        }

        [Fact]
        public void NonReadableSkinnedOutputMeshDropsDuplicateDeformedCpuArraysAfterNativeUploadWhileReadableRetains()
        {
            Assert.True(SkinningNative.HasRetained, "Native retained skinning must be available");
            using var capture = InstallCaptureApi();

            var nonReadable = MakeSkinnedRig("NonReadableRig", readable: false);
            var readable = MakeSkinnedRig("ReadableRig", readable: true);
            var baked = new Mesh { name = "BakedCheck" };
            try
            {
                // Frame 1: initial skin pass + full GPU upload.
                SkinnedMeshTests.NextSkinningFrame();
                var nonReadableOut = nonReadable.Renderer.DrawGeometry(out _);
                var readableOut = readable.Renderer.DrawGeometry(out _);
                Assert.NotNull(nonReadableOut);
                Assert.NotNull(readableOut);

                nonReadableOut.Sync();
                readableOut.Sync();

                // Non-readable deformed output mesh released duplicate managed positions/normals/tangents
                // while retaining vertexCount, layout, bounds, and lazy native readback.
                Assert.False(nonReadableOut.isReadable);
                Assert.True(nonReadableOut.m_NativeSkinReadbackPending);
                Assert.Empty(nonReadableOut.m_Vertices);
                Assert.Null(nonReadableOut.m_Normals);
                Assert.Null(nonReadableOut.m_Tangents);
                Assert.Equal(4, nonReadableOut.vertexCount);
                Assert.True(nonReadableOut.HasVertexAttribute(VertexAttribute.Normal));
                Assert.True(nonReadableOut.HasVertexAttribute(VertexAttribute.Tangent));

                // Control: readable deformed output mesh keeps its CPU arrays.
                Assert.True(readableOut.isReadable);
                Assert.Equal(4, readableOut.m_Vertices.Length);
                Assert.NotNull(readableOut.m_Normals);
                Assert.NotNull(readableOut.m_Tangents);
                Assert.True(readableOut.CpuGeometryBytes > nonReadableOut.CpuGeometryBytes);

                // Frame 2: animate bone, skin again -> non-readable output uses MeshPacketDeformedNative
                // without re-allocating managed positions/normals/tangents.
                nonReadable.Bone.localPosition = new Vector3(0f, 2f, 0f);
                nonReadable.Bone.localRotation = Quaternion.Euler(0f, 0f, 90f);
                readable.Bone.localPosition = new Vector3(0f, 2f, 0f);
                readable.Bone.localRotation = Quaternion.Euler(0f, 0f, 90f);

                s_Uploads.Clear();
                SkinnedMeshTests.NextSkinningFrame();
                nonReadableOut = nonReadable.Renderer.DrawGeometry(out _);
                readableOut = readable.Renderer.DrawGeometry(out _);
                nonReadableOut.Sync();
                readableOut.Sync();

                Assert.Equal(2, s_Uploads.Count);
                Assert.Equal(Native.MeshPacketDeformedNative, s_Uploads[0].SubmeshCount);
                Assert.Equal(Native.MeshPacketDeformedNative, s_Uploads[1].SubmeshCount);
                Assert.Empty(nonReadableOut.m_Vertices);
                Assert.Null(nonReadableOut.m_Normals);
                Assert.Null(nonReadableOut.m_Tangents);

                // Lazy readback from native output matches readable control bit-for-bit.
                nonReadableOut.EnsureNativeSkinReadback();
                readableOut.EnsureNativeSkinReadback();
                Assert.Equal(readableOut.m_Vertices, nonReadableOut.m_Vertices);
                Assert.Equal(readableOut.m_Normals, nonReadableOut.m_Normals);
                Assert.Equal(readableOut.m_Tangents, nonReadableOut.m_Tangents);

                // Non-readable source mesh still supports BakeMesh cleanly.
                nonReadable.Renderer.BakeMesh(baked);
                Assert.Equal(4, baked.vertexCount);
            }
            finally
            {
                Object.DestroyImmediate(baked);
                Object.DestroyImmediate(nonReadable.Root);
                Object.DestroyImmediate(nonReadable.SourceMesh);
                Object.DestroyImmediate(readable.Root);
                Object.DestroyImmediate(readable.SourceMesh);
            }
        }

        [Fact]
        public void VehiclePrepareSkipsConfigureWhenUnchangedWhileMovingAndReconfiguresOnAnyChange()
        {
            const float dt = 0.02f;
            Physics.gravity = new Vector3(0f, -9.81f, 0f);
            Physics.autoSyncTransforms = true;
            Physics.simulationMode = SimulationMode.Script;
            for (int i = 0; i < 32; i++)
                for (int j = 0; j < 32; j++)
                    Physics.IgnoreLayerCollision(i, j, false);

            var made = new List<GameObject>();
            GameObject Make(string name, Vector3 pos)
            {
                var go = new GameObject(name);
                go.transform.position = pos;
                made.Add(go);
                return go;
            }
            WheelCollider AddWheel(GameObject parent, string name, Vector3 localPos)
            {
                var go = new GameObject(name);
                go.transform.SetParent(parent.transform, false);
                go.transform.localPosition = localPos;
                var w = go.AddComponent<WheelCollider>();
                w.radius = 0.35f;
                w.suspensionDistance = 0.2f;
                w.mass = 20f;
                return w;
            }

            try
            {
                var ground = Make("VehicleTrackGround", new Vector3(0f, -0.5f, 0f));
                var groundBox = ground.AddComponent<BoxCollider>();
                groundBox.size = new Vector3(200f, 1f, 200f);

                var car = Make("VehicleConfigDirtyCar", new Vector3(0f, 0.7f, 0f));
                var rb = car.AddComponent<Rigidbody>();
                rb.mass = 1000f;
                var chassis = car.AddComponent<BoxCollider>();
                chassis.size = new Vector3(1.6f, 0.5f, 3.6f);

                var fl = AddWheel(car, "FL", new Vector3(-0.75f, -0.1f, 1.2f));
                var fr = AddWheel(car, "FR", new Vector3(0.75f, -0.1f, 1.2f));
                var rl = AddWheel(car, "RL", new Vector3(-0.75f, -0.1f, -1.2f));
                var rr = AddWheel(car, "RR", new Vector3(0.75f, -0.1f, -1.2f));

                long beforeFirst = Vehicles.s_ConfigureCallCount;
                Physics.Simulate(dt);
                long afterFirst = Vehicles.s_ConfigureCallCount;
                Assert.Equal(beforeFirst + 1, afterFirst);

                // Drive forward, steer, and brake across multiple FixedUpdate steps without changing config:
                // vehicle must accelerate and move while ua3_vehicle_configure is skipped every step.
                Vector3 startPos = rb.position;
                for (int step = 0; step < 25; step++)
                {
                    rl.motorTorque = 400f + step * 5f;
                    rr.motorTorque = 400f + step * 5f;
                    fl.steerAngle = step > 10 ? 12f : 0f;
                    fr.steerAngle = step > 10 ? 12f : 0f;
                    fl.brakeTorque = step == 24 ? 50f : 0f;
                    Physics.Simulate(dt);
                }
                Assert.Equal(afterFirst, Vehicles.s_ConfigureCallCount);
                Assert.True((rb.position - startPos).sqrMagnitude > 0.01f, $"Expected moving vehicle, delta={rb.position - startPos}");
                Assert.True(rl.isGrounded);
                Assert.True(Mathf.Abs(rl.rpm) > 1f);
                fl.GetWorldPose(out var posePos, out var poseRot);
                Assert.True(posePos != Vector3.zero);
                Assert.True(poseRot != default);

                void AssertReconfiguresOnce(Action mutate, string label)
                {
                    long countBefore = Vehicles.s_ConfigureCallCount;
                    mutate();
                    Physics.Simulate(dt);
                    Assert.True(Vehicles.s_ConfigureCallCount == countBefore + 1,
                        $"Expected ua3_vehicle_configure once after mutating {label}, got {Vehicles.s_ConfigureCallCount - countBefore}");
                    // Following unchanged step must skip configure again.
                    Physics.Simulate(dt);
                    Assert.True(Vehicles.s_ConfigureCallCount == countBefore + 1,
                        $"Expected steady step after {label} to skip ua3_vehicle_configure");
                }

                AssertReconfiguresOnce(() => fl.radius = 0.4f, "radius");
                AssertReconfiguresOnce(() => fl.mass = 25f, "mass");
                AssertReconfiguresOnce(() => fl.suspensionDistance = 0.25f, "suspensionDistance");
                AssertReconfiguresOnce(() => fl.suspensionSpring = new JointSpring { spring = 40000f, damper = 5000f, targetPosition = 0.45f }, "suspensionSpring");
                AssertReconfiguresOnce(() => fl.forwardFriction = WheelFrictionCurve.Make(0.35f, 1.1f, 0.75f, 0.6f, 1.2f), "forwardFriction");
                AssertReconfiguresOnce(() => fl.sidewaysFriction = WheelFrictionCurve.Make(0.25f, 1.05f, 0.55f, 0.8f, 1.1f), "sidewaysFriction");
                AssertReconfiguresOnce(() => fl.forceAppPointDistance = 0.1f, "forceAppPointDistance");
                AssertReconfiguresOnce(() => fl.wheelDampingRate = 0.35f, "wheelDampingRate");
                AssertReconfiguresOnce(() => fl.suspensionExpansionLimited = true, "suspensionExpansionLimited");
                AssertReconfiguresOnce(() => fl.center = new Vector3(0f, 0.02f, 0f), "center");
                AssertReconfiguresOnce(() => fl.transform.localPosition = new Vector3(-0.78f, -0.1f, 1.2f), "wheel.localPosition");
                AssertReconfiguresOnce(() => fl.transform.localScale = new Vector3(1.1f, 1.1f, 1.1f), "wheel.localScale");
                AssertReconfiguresOnce(() => fl.ConfigureVehicleSubsteps(6f, 6, 2), "ConfigureVehicleSubsteps");
                AssertReconfiguresOnce(() => rb.mass = 1200f, "rb.mass");
                AssertReconfiguresOnce(() => Physics.IgnoreLayerCollision(car.layer, 2, true), "Physics.IgnoreLayerCollision");
                AssertReconfiguresOnce(() => fl.enabled = false, "wheel.enabled=false");
                AssertReconfiguresOnce(() => fl.enabled = true, "wheel.enabled=true");
            }
            finally
            {
                foreach (var go in made)
                    if (go != null) Object.DestroyImmediate(go);
                Physics.Simulate(dt);
                for (int i = 0; i < 32; i++)
                    for (int j = 0; j < 32; j++)
                        Physics.IgnoreLayerCollision(i, j, false);
            }
        }
    }
}

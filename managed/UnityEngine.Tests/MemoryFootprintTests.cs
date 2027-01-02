using System;
using Unity.Collections;
using Unity.Jobs;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("UnityEngine")]
    public sealed class MemoryFootprintTests
    {
        [Theory]
        [InlineData(TextureFormat.R16, 2)]
        [InlineData(TextureFormat.RHalf, 2)]
        [InlineData(TextureFormat.RFloat, 4)]
        [InlineData(TextureFormat.RG32, 4)]
        [InlineData(TextureFormat.RGBAHalf, 8)]
        [InlineData(TextureFormat.Alpha8, 1)]
        [InlineData(TextureFormat.R8, 1)]
        [InlineData(TextureFormat.RG16, 2)]
        [InlineData(TextureFormat.RGB565, 2)]
        public void CompactTexture2DFormatsStayNativeRawThroughSetPixelDataAndApply(TextureFormat format, int bytesPerTexel)
        {
            const int w = 64, h = 64;
            var tex = new Texture2D(w, h, format, false, linear: true);
            try
            {
                long expected = (long)w * h * bytesPerTexel;
                Assert.Null(tex.m_Pixels);
                Assert.Null(tex.m_Hdr);
                Assert.Equal(expected, tex.RawBytes);

                var src = new byte[expected];
                for (int i = 0; i < src.Length; i++) src[i] = (byte)((i * 37 + 11) & 0xFF);
                tex.SetPixelData(src, 0);
                tex.Apply(updateMipmaps: false, makeNoLongerReadable: false);

                // Applying compact raw data must not permanently expand to Color[]/Color32[].
                Assert.Null(tex.m_Pixels);
                Assert.Null(tex.m_Hdr);
                Assert.Equal(expected, tex.RawBytes);
                Assert.Equal(src, tex.GetRawTextureData());

                // Making non-readable transfers raw storage cleanly and forbids pixel reads.
                tex.Apply(updateMipmaps: false, makeNoLongerReadable: true);
                Assert.False(tex.isReadable);
                Assert.Null(tex.m_Pixels);
                Assert.Null(tex.m_Hdr);
                Assert.Equal(expected, tex.RawBytes);
                Assert.Throws<UnityException>(() => tex.GetPixel(0, 0));
                Assert.Equal(src, tex.GetRawTextureData());
            }
            finally
            {
                Object.DestroyImmediate(tex);
            }
            // Destroyed Texture2D releases all CPU pixel/raw buffers.
            Assert.Null(tex.m_Pixels);
            Assert.Null(tex.m_Hdr);
            Assert.Equal(0, tex.RawBytes);
        }

        [Fact]
        public void CompactR16TextureLazyPixelReadsMatchExactValues()
        {
            var tex = new Texture2D(4, 2, TextureFormat.R16, false, linear: true);
            try
            {
                ushort[] heights = { 0, 16384, 32768, 65535, 1000, 20000, 40000, 60000 };
                tex.SetPixelData(heights, 0);
                tex.Apply(false, false);

                // Still compact raw before any GetPixel call.
                Assert.Null(tex.m_Hdr);
                Assert.Equal(heights.Length * 2, tex.RawBytes);

                // Cloning keeps compact storage without expanding either texture.
                var clone = Object.Instantiate(tex);
                try
                {
                    Assert.Null(tex.m_Hdr);
                    Assert.Null(clone.m_Hdr);
                    Assert.Equal(heights.Length * 2, clone.RawBytes);
                    Assert.Equal(tex.GetRawTextureData(), clone.GetRawTextureData());
                }
                finally
                {
                    Object.DestroyImmediate(clone);
                }

                // First GetPixel transparently decodes and returns exact normalized values.
                Color p0 = tex.GetPixel(0, 0);
                Color p3 = tex.GetPixel(3, 0);
                Color p7 = tex.GetPixel(3, 1);
                Assert.Equal(0f, p0.r, 5);
                Assert.Equal(1f, p3.r, 5);
                Assert.Equal(60000f / 65535f, p7.r, 5);
            }
            finally
            {
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void GetPixelDataAdoptsCompactRawAndDropsDuplicateCellArrays()
        {
            var compact = new Texture2D(16, 16, TextureFormat.R16, false, linear: true);
            var rgba = new Texture2D(16, 16, TextureFormat.RGBA32, false, linear: true);
            try
            {
                var view = compact.GetPixelData<ushort>(0);
                Assert.Equal(256, view.Length);
                Assert.Null(compact.m_Pixels);
                Assert.Null(compact.m_Hdr);
                Assert.Equal(512, compact.RawBytes);
                view[5] = 43210;
                Assert.Equal(43210f / 65535f, compact.GetPixel(5, 0).r, 5);

                // RGBA32 starts in m_Pixels; entering GetPixelData releases m_Pixels so only m_Store stays.
                Assert.NotNull(rgba.m_Pixels);
                var rgbaView = rgba.GetPixelData<Color32>(0);
                Assert.Equal(256, rgbaView.Length);
                Assert.Null(rgba.m_Pixels);
                Assert.Equal(1024, rgba.RawBytes);
                rgbaView[0] = new Color32(10, 20, 30, 40);
                rgba.Apply(false, false);
                Assert.Equal(new Color32(10, 20, 30, 40), rgba.GetPixels32()[0]);
            }
            finally
            {
                Object.DestroyImmediate(compact);
                Object.DestroyImmediate(rgba);
            }
        }

        [Fact]
        public void LoadRawTextureDataNativeArrayStaysCompact()
        {
            var tex = new Texture2D(8, 8, TextureFormat.Alpha8, false, linear: true);
            var native = new NativeArray<byte>(64, Allocator.Temp);
            try
            {
                for (int i = 0; i < native.Length; i++) native[i] = (byte)(i * 3);
                tex.LoadRawTextureData(native);
                tex.Apply(false, false);
                Assert.Null(tex.m_Pixels);
                Assert.Equal(64, tex.RawBytes);
                Assert.Equal((byte)9, tex.GetRawTextureData()[3]);
                Assert.Equal(9f / 255f, tex.GetPixel(3, 0).a, 5);
            }
            finally
            {
                native.Dispose();
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void LayeredTexturesReleaseCpuPixelsOnDestroyAndMakeNoLongerReadable()
        {
            var arr = new Texture2DArray(8, 8, 2, TextureFormat.RGBA32, false);
            var vol = new Texture3D(4, 4, 4, TextureFormat.RGBA32, false);
            try
            {
                Assert.NotNull(arr.m_Pixels);
                arr.Apply(false, makeNoLongerReadable: true);
                Assert.False(arr.isReadable);
                Assert.Null(arr.m_Pixels);

                Assert.NotNull(vol.m_Pixels);
            }
            finally
            {
                Object.DestroyImmediate(arr);
                Object.DestroyImmediate(vol);
            }
            Assert.Null(vol.m_Pixels);
        }

        [Fact]
        public void MeshUploadMeshDataAndDestroyReleaseScratchAndGeometryBuffers()
        {
            var mesh = new Mesh();
            mesh.vertices = new[] { Vector3.zero, Vector3.right, Vector3.up };
            mesh.triangles = new[] { 0, 1, 2 };
            mesh.Clear();
            // Refill so Clear stashed CachedIndices and cached vertex arrays.
            mesh.vertices = new[] { Vector3.zero, Vector3.right, Vector3.up };
            mesh.triangles = new[] { 0, 1, 2 };
            mesh.UploadMeshData(markNoLongerReadable: true);
            Assert.False(mesh.isReadable);
            Assert.Null(mesh.m_SubMeshes[0].CachedIndices);

            Object.DestroyImmediate(mesh);
            Assert.Empty(mesh.m_Vertices);
            Assert.Null(mesh.m_Normals);
            Assert.Empty(mesh.m_SubMeshes);
        }

        [Fact]
        public void MeshSyncTrimsOversizedUploadIndexScratch()
        {
            var single = new Mesh { indexFormat = IndexFormat.UInt32 };
            var multi = new Mesh { indexFormat = IndexFormat.UInt32 };
            try
            {
                const int verts = 24000;
                const int indicesCount = 72000; // > 65536 threshold
                var v = new Vector3[verts];
                var idx = new int[indicesCount];
                for (int i = 0; i < indicesCount; i++) idx[i] = i % verts;

                // Single-submesh meshes pin s0.Indices directly and never allocate s_UploadIndices.
                Mesh.s_UploadIndices = null;
                single.vertices = v;
                single.triangles = idx;
                single.Sync();
                Assert.Null(Mesh.s_UploadIndices);

                // Multi-submesh meshes (> 65536 total indices) allocate s_UploadIndices and trim it after Sync.
                var half = new int[indicesCount / 2];
                for (int i = 0; i < half.Length; i++) half[i] = i % verts;
                multi.vertices = v;
                multi.subMeshCount = 2;
                multi.SetTriangles(half, 0);
                multi.SetTriangles(half, 1);
                multi.Sync();
                Assert.Null(Mesh.s_UploadIndices);
            }
            finally
            {
                Object.DestroyImmediate(single);
                Object.DestroyImmediate(multi);
            }
        }

        [Fact]
        public void MeshCombineMeshesPreservesGeometryWithExactAllocations()
        {
            var a = new Mesh
            {
                vertices = new[] { new Vector3(0, 0, 0), new Vector3(1, 0, 0), new Vector3(0, 1, 0) },
                uv = new[] { new Vector2(0, 0), new Vector2(1, 0), new Vector2(0, 1) },
                triangles = new[] { 0, 1, 2 },
            };
            var b = new Mesh
            {
                vertices = new[] { new Vector3(0, 0, 1), new Vector3(1, 0, 1), new Vector3(0, 1, 1) },
                triangles = new[] { 0, 1, 2 },
            };
            var combined = new Mesh();
            try
            {
                combined.CombineMeshes(new[]
                {
                    new CombineInstance { mesh = a, transform = Matrix4x4.identity },
                    new CombineInstance { mesh = b, transform = Matrix4x4.Translate(new Vector3(10, 0, 0)) },
                }, mergeSubMeshes: true, useMatrices: true);

                Assert.Equal(6, combined.vertexCount);
                Assert.Equal(new Vector3(10, 0, 1), combined.vertices[3]);
                Assert.Equal(new[] { 0, 1, 2, 3, 4, 5 }, combined.triangles);
            }
            finally
            {
                Object.DestroyImmediate(a);
                Object.DestroyImmediate(b);
                Object.DestroyImmediate(combined);
            }
        }

        struct WriteBytesJob : IJob
        {
            public NativeArray<byte> Data;
            public void Execute() { for (int i = 0; i < Data.Length; i++) Data[i] = (byte)(i & 0xFF); }
        }

        [Fact]
        public void EditorCompressOnFloatStoredTextureInCellStorePreservesPixels()
        {
            var tex = new Texture2D(4, 4, TextureFormat.R16, false, linear: true);
            try
            {
                var view = tex.GetPixelData<ushort>(0);
                for (int i = 0; i < view.Length; i++) view[i] = 65535;
                Assert.Null(tex.m_Hdr);
                tex.EditorCompress(TextureFormat.RGBA32, 50);
                Assert.Equal(TextureFormat.RGBA32, tex.format);
                Assert.Equal(255, tex.GetPixels32()[0].r);
            }
            finally
            {
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void EnsurePixelsRefreshesSourceBlockEditsWrittenThroughRawStore()
        {
            var tex = new Texture2D(4, 4, TextureFormat.DXT1, false);
            try
            {
                // Seed decoded pixels on a fresh DXT1 texture (m_BlockCellsDirty is false) so only
                // m_Store block hash changes trigger RefreshBlockCells.
                tex.m_Pixels = new Color32[16];

                // Unmodified block store does not re-decode.
                var unchangedView = tex.GetRawTextureData<byte>();
                Assert.Equal(8, unchangedView.Length);
                Assert.NotNull(tex.EnsurePixels());

                // Mutating block bytes through the raw store must be observed by RefreshBlockCells before LeaveStore clears m_Store.
                var editedView = tex.GetRawTextureData<byte>();
                editedView[0] ^= 0xFF;
                var ex = Assert.Throws<InvalidOperationException>(() => tex.EnsurePixels());
                Assert.Contains("native side is not connected", ex.Message);
            }
            finally
            {
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void SetAtlasReadableFalseUploadsAndPreservesTextureInCellStore()
        {
            var tex = new Texture2D(4, 4, TextureFormat.RGBA32, false);
            try
            {
                var view = tex.GetPixelData<Color32>(0);
                view[0] = new Color32(12, 34, 56, 255);
                Assert.Null(tex.m_Pixels);
                Assert.Null(tex.m_Hdr);
                Assert.True(tex.HasCpuTexels);

                tex.SetAtlasReadableInternal(false);
                Assert.False(tex.isReadable);
                Assert.False(tex.m_PixelsDirty);

                tex.SetAtlasReadableInternal(true);
                Assert.True(tex.isReadable);
                Assert.Equal(new Color32(12, 34, 56, 255), tex.GetPixels32()[0]);
            }
            finally
            {
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void CloneObjectRespectsCellStoreWriteSafetyHandle()
        {
            var tex = new Texture2D(4, 4, TextureFormat.R16, false, linear: true);
            var view = tex.GetPixelData<byte>(0);
            var job = new WriteBytesJob { Data = view }.Schedule();
            try
            {
                Assert.Throws<InvalidOperationException>(() => tex.CloneObject());
                job.Complete();
            }
            finally
            {
                job.Complete();
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void EnterStoreAndApplySliceOversizedRawBufferToExactMipChainLength()
        {
            const int expected = 4 * 4 * 2;
            var oversized = new byte[expected + 16];
            oversized[0] = 0x34;
            oversized[1] = 0x12;
            oversized[expected] = 0xAA;

            var storeTex = new Texture2D(4, 4, TextureFormat.R16, false, linear: true);
            var applyTex = new Texture2D(4, 4, TextureFormat.R16, false, linear: true);
            try
            {
                // Seed oversized serialized m_Raw directly so EnterStore exercises the slice branch.
                storeTex.m_Raw = (byte[])oversized.Clone();
                Assert.Equal(expected + 16, storeTex.RawBytes);
                var view = storeTex.GetRawTextureData<byte>();
                Assert.Equal(expected, view.Length);
                Assert.Equal(0x34, view[0]);
                Assert.Equal(0x12, view[1]);

                // Apply(false, makeNoLongerReadable: true) must also slice oversized m_Raw for m_UnreadableRaw.
                applyTex.m_Raw = (byte[])oversized.Clone();
                Assert.Equal(expected + 16, applyTex.RawBytes);
                applyTex.Apply(updateMipmaps: false, makeNoLongerReadable: true);
                Assert.Equal(expected, applyTex.RawBytes);
                var unreadRaw = applyTex.GetRawTextureData();
                Assert.Equal(expected, unreadRaw.Length);
                Assert.Equal(0x34, unreadRaw[0]);
                Assert.Equal(0x12, unreadRaw[1]);
            }
            finally
            {
                Object.DestroyImmediate(storeTex);
                Object.DestroyImmediate(applyTex);
            }
        }

        [Fact]
        public void ShortRawBufferThrowsUnityExceptionInsteadOfNullReference()
        {
            // 4x4 mipmapped R16 needs (16 + 4 + 1) * 2 = 42 bytes; provide only mip 0 (32 bytes).
            var shortRaw = new byte[4 * 4 * 2];

            var texStore = new Texture2D(4, 4, TextureFormat.R16, mipChain: true, linear: true);
            var texRaw = new Texture2D(4, 4, TextureFormat.R16, mipChain: true, linear: true);
            var texApply = new Texture2D(4, 4, TextureFormat.R16, mipChain: true, linear: true);
            try
            {
                texStore.m_Raw = (byte[])shortRaw.Clone();
                Assert.Throws<UnityException>(() => texStore.GetPixelData<ushort>(0));

                texRaw.m_Raw = (byte[])shortRaw.Clone();
                Assert.Throws<UnityException>(() => texRaw.GetRawTextureData());

                texApply.m_Raw = (byte[])shortRaw.Clone();
                Assert.Throws<UnityException>(() => texApply.Apply(updateMipmaps: false, makeNoLongerReadable: true));
            }
            finally
            {
                Object.DestroyImmediate(texStore);
                Object.DestroyImmediate(texRaw);
                Object.DestroyImmediate(texApply);
            }
        }
    }
}

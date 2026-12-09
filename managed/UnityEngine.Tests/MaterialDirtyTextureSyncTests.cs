using System;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;
using Object = UnityEngine.Object;

namespace Unbound.Tests
{
    /// <summary>Verifies that <see cref="Material.SetTexture(int, Texture)"/> and
    /// <see cref="Material.Sync"/> upload bound textures that have pending GPU work or changed
    /// native handles (with or without re-calling <c>SetTexture</c>), while preserving the
    /// zero-allocation fast path when bound textures are clean.</summary>
    public class MaterialDirtyTextureSyncTests
    {
        static readonly int MainTexId = Shader.PropertyToID("_MainTex");
        static readonly int CubeId = Shader.PropertyToID("_Cube");

        static Shader MakeTestShader() => ShaderUtil.CreateShaderAsset(
            "Shader \"Tests/MaterialDirtyTextureSync\" {\n"
            + "Properties { _MainTex (\"Texture\", 2D) = \"white\" {} _Cube (\"Cube\", Cube) = \"\" {} }\n"
            + "SubShader { Pass { } } }");

        static ulong SlotSentHandle(Material mat, int propertyId)
        {
            var textures = (System.Collections.IDictionary)typeof(Material)
                .GetProperty("m_Textures", BindingFlags.Instance | BindingFlags.NonPublic)
                .GetValue(mat);
            object slot = textures[propertyId];
            Assert.NotNull(slot);
            return (ulong)slot.GetType().GetField("SentHandle", BindingFlags.Instance | BindingFlags.NonPublic).GetValue(slot);
        }

        [Fact]
        public void SetTextureSameInstanceUploadsPendingDirtyPixels()
        {
            var shader = MakeTestShader();
            var mat = new Material(shader);
            var tex = new Texture2D(4, 4, TextureFormat.RGBA32, false);
            try
            {
                mat.SetTexture(MainTexId, tex);
                mat.Sync(profileDraw: false);
                Assert.NotEqual(0UL, tex.m_NativeHandle);
                Assert.False(tex.m_PixelsDirty);
                uint beforeCount = tex.updateCount;

                // Simulate deferred in-place pixel mutation (such as dynamic font atlas rasterization).
                tex.EnsurePixels();
                tex.m_Pixels[0] = new Color32(10, 20, 30, 255);
                tex.m_PixelsDirty = true;

                mat.SetTexture(MainTexId, tex);
                mat.Sync(profileDraw: false);

                Assert.False(tex.m_PixelsDirty);
                Assert.Equal(beforeCount + 1, tex.updateCount);
                Assert.Equal(tex.m_NativeHandle, SlotSentHandle(mat, MainTexId));
            }
            finally
            {
                Object.DestroyImmediate(mat);
                Object.DestroyImmediate(shader);
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void BlitSameTextureUploadsPendingDirtyPixels()
        {
            var tex = new Texture2D(4, 4, TextureFormat.Alpha8, false);
            var rt = new RenderTexture(4, 4, 0);
            try
            {
                GfxStream.Flush();
                Graphics.Blit(tex, rt);
                Assert.NotEqual(0UL, tex.m_NativeHandle);
                Assert.False(tex.m_PixelsDirty);
                uint beforeCount = tex.updateCount;

                tex.EnsurePixels();
                tex.m_Pixels[0] = new Color32(255, 255, 255, 180);
                tex.m_PixelsDirty = true;

                Graphics.Blit(tex, rt);
                GfxStream.Flush();

                Assert.False(tex.m_PixelsDirty);
                Assert.Equal(beforeCount + 1, tex.updateCount);
            }
            finally
            {
                GfxStream.Flush();
                Object.DestroyImmediate(rt);
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void SyncWithoutRebindingUploadsPendingDirtyTexture()
        {
            var shader = MakeTestShader();
            var mat = new Material(shader);
            var tex = new Texture2D(4, 4, TextureFormat.RGBA32, false);
            try
            {
                mat.SetTexture(MainTexId, tex);
                mat.Sync(profileDraw: false);
                Assert.False(tex.m_PixelsDirty);
                uint beforeCount = tex.updateCount;

                // Mutate bound Texture2D in place without calling mat.SetTexture again.
                tex.EnsurePixels();
                tex.m_Pixels[0] = new Color32(200, 100, 50, 255);
                tex.m_PixelsDirty = true;

                mat.Sync(profileDraw: false);

                Assert.False(tex.m_PixelsDirty);
                Assert.Equal(beforeCount + 1, tex.updateCount);
                Assert.Equal(tex.m_NativeHandle, SlotSentHandle(mat, MainTexId));
            }
            finally
            {
                Object.DestroyImmediate(mat);
                Object.DestroyImmediate(shader);
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void UnappliedSetPixelOnUploadedTextureDoesNotUploadOnSync()
        {
            var shader = MakeTestShader();
            var mat = new Material(shader);
            var tex = new Texture2D(4, 4, TextureFormat.RGBA32, false);
            try
            {
                mat.SetTexture(MainTexId, tex);
                mat.Sync(profileDraw: false);
                uint afterInitial = tex.updateCount;

                // Control: once GPU storage exists, SetPixel without Apply must not upload on draw.
                tex.SetPixel(0, 0, Color.red);
                mat.Sync(profileDraw: false);
                Assert.Equal(afterInitial, tex.updateCount);
                Assert.False(tex.m_PixelsDirty);

                // Calling Apply(false) uploads immediately and keeps the same handle.
                ulong handleBefore = tex.m_NativeHandle;
                tex.Apply(false);
                Assert.Equal(afterInitial + 1, tex.updateCount);
                Assert.Equal(handleBefore, tex.m_NativeHandle);
                Assert.False(tex.m_PixelsDirty);
                mat.Sync(profileDraw: false);
                Assert.Equal(afterInitial + 1, tex.updateCount);
            }
            finally
            {
                Object.DestroyImmediate(mat);
                Object.DestroyImmediate(shader);
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void SyncPicksUpCubemapHandleAssignedByLaterApplyWithoutRebinding()
        {
            var shader = MakeTestShader();
            var mat = new Material(shader);
            var cube = new Cubemap(4, TextureFormat.RGBA32, false);
            try
            {
                Assert.Equal(0UL, cube.m_NativeHandle);
                mat.SetTexture(CubeId, cube);
                mat.Sync(profileDraw: false);
                Assert.Equal(0UL, SlotSentHandle(mat, CubeId));

                cube.Apply(false);
                Assert.NotEqual(0UL, cube.m_NativeHandle);

                // Sync without calling SetTexture again must pick up the newly allocated GPU handle.
                mat.Sync(profileDraw: false);
                Assert.Equal(cube.m_NativeHandle, SlotSentHandle(mat, CubeId));
            }
            finally
            {
                Object.DestroyImmediate(mat);
                Object.DestroyImmediate(shader);
                Object.DestroyImmediate(cube);
            }
        }

        [Fact]
        public void SyncRecreatesReleasedRenderTextureWithoutRebinding()
        {
            var shader = MakeTestShader();
            var mat = new Material(shader);
            var rt = new RenderTexture(8, 8, 0);
            try
            {
                mat.SetTexture(MainTexId, rt);
                mat.Sync(profileDraw: false);
                ulong firstHandle = rt.m_NativeHandle;
                Assert.True(rt.IsCreated());
                Assert.NotEqual(0UL, firstHandle);
                Assert.Equal(firstHandle, SlotSentHandle(mat, MainTexId));

                rt.Release();
                Assert.False(rt.IsCreated());
                Assert.Equal(0UL, rt.m_NativeHandle);

                mat.Sync(profileDraw: false);
                Assert.True(rt.IsCreated());
                Assert.NotEqual(0UL, rt.m_NativeHandle);
                Assert.NotEqual(firstHandle, rt.m_NativeHandle);
                Assert.Equal(rt.m_NativeHandle, SlotSentHandle(mat, MainTexId));
            }
            finally
            {
                Object.DestroyImmediate(mat);
                Object.DestroyImmediate(shader);
                Object.DestroyImmediate(rt);
            }
        }

        [Fact]
        public void SyncUploadsDirtySparseTextureBackingTiles()
        {
            var shader = MakeTestShader();
            var mat = new Material(shader);
            var sparse = new SparseTexture(256, 256, TextureFormat.RGBA32, 1);
            try
            {
                Assert.True(sparse.isCreated);
                mat.SetTexture(MainTexId, sparse);
                mat.Sync(profileDraw: false);
                Assert.False(sparse.Tiles.m_PixelsDirty);
                uint beforeCount = sparse.Tiles.updateCount;

                sparse.Tiles.m_PixelsDirty = true;
                mat.Sync(profileDraw: false);

                Assert.False(sparse.Tiles.m_PixelsDirty);
                Assert.Equal(beforeCount + 1, sparse.Tiles.updateCount);
                Assert.Equal(sparse.Tiles.m_NativeHandle, SlotSentHandle(mat, MainTexId));
            }
            finally
            {
                Object.DestroyImmediate(mat);
                Object.DestroyImmediate(shader);
                Object.DestroyImmediate(sparse);
            }
        }

        [Fact]
        public void CleanSyncAndNoopSetTextureStayZeroAlloc()
        {
            var shader = MakeTestShader();
            var mat = new Material(shader);
            var tex = new Texture2D(4, 4, TextureFormat.RGBA32, false);
            var unrelated = new Texture2D(4, 4, TextureFormat.RGBA32, false);
            try
            {
                tex.Apply(false);
                unrelated.Apply(false);
                mat.SetTexture(MainTexId, tex);
                mat.Sync(profileDraw: false);
                // Warm up both SetTexture and Sync paths.
                mat.SetTexture(MainTexId, tex);
                mat.Sync(profileDraw: false);

                long beforeClean = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 64; i++)
                    mat.Sync(profileDraw: false);
                long cleanAlloc = GC.GetAllocatedBytesForCurrentThread() - beforeClean;
                Assert.Equal(0L, cleanAlloc);

                long beforeRebind = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 64; i++)
                {
                    mat.SetTexture(MainTexId, tex);
                    mat.Sync(profileDraw: false);
                }
                long rebindAlloc = GC.GetAllocatedBytesForCurrentThread() - beforeRebind;
                Assert.Equal(0L, rebindAlloc);

                // Even when an unrelated texture becomes dirty and bumps the global sync epoch,
                // checking bound textures on a clean material allocates nothing.
                unrelated.m_PixelsDirty = true;
                long beforeEpoch = GC.GetAllocatedBytesForCurrentThread();
                mat.Sync(profileDraw: false);
                long epochAlloc = GC.GetAllocatedBytesForCurrentThread() - beforeEpoch;
                Assert.Equal(0L, epochAlloc);
                Assert.True(unrelated.m_PixelsDirty);
            }
            finally
            {
                Object.DestroyImmediate(mat);
                Object.DestroyImmediate(shader);
                Object.DestroyImmediate(tex);
                Object.DestroyImmediate(unrelated);
            }
        }
    }
}

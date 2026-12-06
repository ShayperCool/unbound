using System;
using System.Collections.Generic;
using Unbound.Runtime;
using Unity.Collections;
using UnityEngine.Profiling;
using UnityEngine.Rendering;
using UnityEngine.U2D;
using Xunit;

namespace UnityEngine.Tests
{
    public class SpriteGeometryMemoryTests
    {
        [Fact]
        public void SecondaryTexturesAndOverridePhysicsShapesAreMeasured()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var texture = new Texture2D(64, 64);
            var secondaryTex = new Texture2D(8, 8);
            var rect = new Rect(0, 0, 64, 64);
            var ordinary = Sprite.Create(texture, rect, Vector2.zero, 100f, 0, SpriteMeshType.FullRect, Vector4.zero, false);
            var secondary = Sprite.Create(texture, rect, Vector2.zero, 100f, 0, SpriteMeshType.FullRect, Vector4.zero, false,
                new[] { new SecondarySpriteTexture { name = "_NormalMap", texture = secondaryTex } });
            try
            {
                Assert.Equal(1460L, MemorySizes.RuntimeSize(ordinary));
                Assert.Equal(1556L, MemorySizes.RuntimeSize(secondary));
                ordinary.OverridePhysicsShape(new List<Vector2[]>
                {
                    new[] { new Vector2(0, 0), new Vector2(32, 0), new Vector2(32, 32) },
                    new[] { new Vector2(0, 0), new Vector2(64, 0), new Vector2(64, 64), new Vector2(0, 64) },
                });
                Assert.Equal(1580L, MemorySizes.RuntimeSize(ordinary));
                ordinary.OverridePhysicsShape(new List<Vector2[]>());
                Assert.Equal(1524L, MemorySizes.RuntimeSize(ordinary));
            }
            finally
            {
                Object.DestroyImmediate(secondary);
                Object.DestroyImmediate(ordinary);
                Object.DestroyImmediate(secondaryTex);
                Object.DestroyImmediate(texture);
            }
        }

        [Fact]
        public void DataAccessWritesAndBonesTrackExactCapacitiesAndChannels()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var texture = new Texture2D(64, 64);
            var sprite = Sprite.Create(texture, new Rect(0, 0, 64, 64), Vector2.zero, 100f, 0, SpriteMeshType.FullRect);
            try
            {
                Assert.Equal(1460L, Profiler.GetRuntimeMemorySizeLong(sprite));
                sprite.SetVertexCount(5);
                Assert.Equal(2064L, Profiler.GetRuntimeMemorySizeLong(sprite));
                using (var norm = new NativeArray<Vector3>(5, Allocator.Temp)) sprite.SetVertexAttribute(VertexAttribute.Normal, norm);
                Assert.Equal(2128L, Profiler.GetRuntimeMemorySizeLong(sprite));
                using (var tan = new NativeArray<Vector4>(5, Allocator.Temp)) sprite.SetVertexAttribute(VertexAttribute.Tangent, tan);
                Assert.Equal(2208L, Profiler.GetRuntimeMemorySizeLong(sprite));
                using (var col = new NativeArray<Color32>(5, Allocator.Temp)) sprite.SetVertexAttribute(VertexAttribute.Color, col);
                Assert.Equal(2228L, Profiler.GetRuntimeMemorySizeLong(sprite));
                using (var uv1 = new NativeArray<Vector2>(5, Allocator.Temp)) sprite.SetVertexAttribute(VertexAttribute.TexCoord1, uv1);
                Assert.Equal(2268L, Profiler.GetRuntimeMemorySizeLong(sprite));
                using (var bw = new NativeArray<BoneWeight>(5, Allocator.Temp)) sprite.SetVertexAttribute(VertexAttribute.BlendWeight, bw);
                Assert.Equal(2428L, Profiler.GetRuntimeMemorySizeLong(sprite));
                using (var idx = new NativeArray<ushort>(9, Allocator.Temp)) sprite.SetIndices(idx);
                Assert.Equal(2434L, Profiler.GetRuntimeMemorySizeLong(sprite));
                using (var bp = new NativeArray<Matrix4x4>(2, Allocator.Temp)) sprite.SetBindPoses(bp);
                Assert.Equal(2562L, Profiler.GetRuntimeMemorySizeLong(sprite));
                sprite.SetBones(new[]
                {
                    new SpriteBone { name = "root", parentId = -1, rotation = Quaternion.identity },
                    new SpriteBone { name = "child_with_long_name_exceeding_31_bytes_1234", parentId = 0, rotation = Quaternion.identity },
                });
                Assert.Equal(2, sprite.GetBones().Length);
                Assert.Equal(2802L, Profiler.GetRuntimeMemorySizeLong(sprite));
                sprite.SetBones(Array.Empty<SpriteBone>());
                Assert.Equal(2802L, Profiler.GetRuntimeMemorySizeLong(sprite));
                sprite.SetVertexCount(0);
                Assert.Equal(2318L, Profiler.GetRuntimeMemorySizeLong(sprite));
            }
            finally
            {
                Object.DestroyImmediate(sprite);
                Object.DestroyImmediate(texture);
            }
        }

        [Fact]
        public void ImportedSpritesAndClonesIncludeAssetIdAndSecondaryNameBytes()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var texture = new Texture2D(64, 64);
            var imported = Sprite.FromImport(
                texture, "diamond", new Rect(0, 0, 64, 64), Vector2.one * 0.5f, Vector4.zero, 100f,
                (int)SpriteMeshType.FullRect, null, null, null, null,
                new[] { new[] { Vector2.zero, Vector2.right, Vector2.one, Vector2.up } });
            imported.SetImportedSecondaryTextures(new[]
            {
                ("_NormalMap", "00000000000000000000000000000001"),
                ("_VeryLongSecondaryTextureNameExceeding31Bytes", "00000000000000000000000000000002"),
            });
            Sprite clone = null;
            try
            {
                // Base 1352 + vertex header 16 + quad 80 + idx 12 + asset id 33 + 1 shape (32 + 4*8) + 2 sec (192 + 2*46) = 1841
                Assert.Equal(1841L, MemorySizes.RuntimeSize(imported));
                clone = Object.Instantiate(imported);
                Assert.NotNull(clone);
                Assert.Equal(1841L + 580L, MemorySizes.RuntimeSize(imported));
                Assert.Equal(1841L, MemorySizes.RuntimeSize(clone));
            }
            finally
            {
                Object.DestroyImmediate(clone);
                Object.DestroyImmediate(imported);
                Object.DestroyImmediate(texture);
            }
        }

        [Fact]
        public void AnUnmeasuredFamilyRetainsTheUnknownSpriteSize()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            var texture = new Texture2D(4, 4);
            var sprite = Sprite.Create(texture, new Rect(0, 0, 4, 4), Vector2.zero);
            var imported = Sprite.FromImport(texture, "s", new Rect(0, 0, 4, 4), Vector2.zero, Vector4.zero, 100f, 0, null, null, null, null, null);
            try
            {
                Assert.NotNull(sprite);
                Assert.Null(MemorySizes.RuntimeSize(sprite));
                Assert.Null(MemorySizes.RuntimeSize(imported));
            }
            finally
            {
                Object.DestroyImmediate(imported);
                Object.DestroyImmediate(sprite);
                Object.DestroyImmediate(texture);
            }
        }
    }
}

using System;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;
using UnityEngine.Rendering;
using UnityEngine.U2D;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Regression tests for <see cref="SpriteDataAccessExtensions.GetVertexAttribute{T}"/> when a
    /// sprite does not carry an optional vertex channel (such as <see cref="VertexAttribute.Tangent"/>),
    /// matching the Unity 6000.0.71f1 Editor's non-null buffer and vertex-count slice contract.
    /// </summary>
    public sealed unsafe class SpriteDataAccessTests
    {
        static Sprite CreateBasicSprite(out Texture2D tex)
        {
            tex = new Texture2D(16, 16);
            return Sprite.Create(tex, new Rect(0f, 0f, 16f, 16f), new Vector2(0.5f, 0.5f));
        }

        [Fact]
        public void MissingOptionalChannelsReturnNonNullReadableSlicesWithoutMutatingHasVertexAttribute()
        {
            var sprite = CreateBasicSprite(out var tex);
            try
            {
                int vertexCount = sprite.GetVertexCount();
                Assert.True(vertexCount > 0);
                Assert.True(sprite.HasVertexAttribute(VertexAttribute.Position));
                Assert.True(sprite.HasVertexAttribute(VertexAttribute.TexCoord0));
                Assert.False(sprite.HasVertexAttribute(VertexAttribute.Tangent));
                Assert.False(sprite.HasVertexAttribute(VertexAttribute.Normal));
                Assert.False(sprite.HasVertexAttribute(VertexAttribute.Color));
                Assert.False(sprite.HasVertexAttribute(VertexAttribute.TexCoord1));
                Assert.False(sprite.HasVertexAttribute(VertexAttribute.BlendWeight));

                int streamSizeBefore = SpriteDataAccessExtensions.GetPrimaryVertexStreamSize(sprite);
                Assert.Equal(12, streamSizeBefore);

                var tangents = sprite.GetVertexAttribute<Vector4>(VertexAttribute.Tangent);
                Assert.Equal(vertexCount, tangents.Length);
                void* tangentPtr = tangents.GetUnsafeReadOnlyPtr();
                Assert.True(tangentPtr != null);
                for (int i = 0; i < vertexCount; i++)
                {
                    Assert.Equal(default(Vector4), tangents[i]);
                    Assert.Equal(default(Vector4), UnsafeUtility.ReadArrayElementWithStride<Vector4>(tangentPtr, i, tangents.Stride));
                }
                Assert.Equal(vertexCount, tangents.ToArray().Length);

                var normals = sprite.GetVertexAttribute<Vector3>(VertexAttribute.Normal);
                Assert.Equal(vertexCount, normals.Length);
                Assert.True(normals.GetUnsafeReadOnlyPtr() != null);
                Assert.Equal(default(Vector3), normals[vertexCount - 1]);

                var colors = sprite.GetVertexAttribute<Color32>(VertexAttribute.Color);
                Assert.Equal(vertexCount, colors.Length);
                Assert.True(colors.GetUnsafeReadOnlyPtr() != null);
                Assert.Equal(default(Color32), colors[0]);

                var uv1 = sprite.GetVertexAttribute<Vector2>(VertexAttribute.TexCoord1);
                Assert.Equal(vertexCount, uv1.Length);
                Assert.True(uv1.GetUnsafeReadOnlyPtr() != null);
                Assert.Equal(default(Vector2), uv1[0]);

                var weights = sprite.GetVertexAttribute<BoneWeight>(VertexAttribute.BlendWeight);
                Assert.Equal(vertexCount, weights.Length);
                Assert.True(weights.GetUnsafeReadOnlyPtr() != null);
                Assert.Equal(default(BoneWeight), weights[0]);

                // Querying missing channels must not add them to the sprite or inflate its stream size.
                Assert.False(sprite.HasVertexAttribute(VertexAttribute.Tangent));
                Assert.False(sprite.HasVertexAttribute(VertexAttribute.Normal));
                Assert.False(sprite.HasVertexAttribute(VertexAttribute.Color));
                Assert.False(sprite.HasVertexAttribute(VertexAttribute.TexCoord1));
                Assert.False(sprite.HasVertexAttribute(VertexAttribute.BlendWeight));
                Assert.Equal(12, SpriteDataAccessExtensions.GetPrimaryVertexStreamSize(sprite));
            }
            finally
            {
                Object.DestroyImmediate(sprite);
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void SettingTangentAfterReadingMissingSlicePopulatesChannelAndInvalidatesOldSliceOnGeometryOverride()
        {
            var sprite = CreateBasicSprite(out var tex);
            try
            {
                int vertexCount = sprite.GetVertexCount();
                var staleMissing = sprite.GetVertexAttribute<Vector4>(VertexAttribute.Tangent);
                Assert.False(sprite.HasVertexAttribute(VertexAttribute.Tangent));

                var written = new NativeArray<Vector4>(vertexCount, Allocator.Temp);
                try
                {
                    for (int i = 0; i < vertexCount; i++)
                        written[i] = new Vector4(1f, i, 0f, -1f);
                    sprite.SetVertexAttribute(VertexAttribute.Tangent, written);
                }
                finally
                {
                    written.Dispose();
                }

                Assert.True(sprite.HasVertexAttribute(VertexAttribute.Tangent));
                Assert.Equal(28, SpriteDataAccessExtensions.GetPrimaryVertexStreamSize(sprite));
                var liveTangents = sprite.GetVertexAttribute<Vector4>(VertexAttribute.Tangent);
                Assert.Equal(vertexCount, liveTangents.Length);
                Assert.Equal(16, liveTangents.Stride);
                for (int i = 0; i < vertexCount; i++)
                    Assert.Equal(new Vector4(1f, i, 0f, -1f), liveTangents[i]);

                // Replacing sprite geometry invalidates prior slices via AtomicSafetyHandle.
                sprite.OverrideGeometry(
                    new[] { new Vector2(0, 0), new Vector2(16, 0), new Vector2(0, 16) },
                    new ushort[] { 0, 2, 1 });
                Assert.ThrowsAny<Exception>(() => staleMissing[0]);
            }
            finally
            {
                Object.DestroyImmediate(sprite);
                Object.DestroyImmediate(tex);
            }
        }
    }
}

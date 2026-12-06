using UnityEngine;
using UnityEngine.Rendering;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    /// <summary>Texture.wrapModeW and its interaction with wrapMode / wrapModeU / wrapModeV on
    /// Texture3D and 3D RenderTexture (matches Unity 6000.0.71f1, tests/projects/renderindirectwrapw).</summary>
    public sealed class TextureWrapModeWTests
    {
        [Fact]
        public void Texture3DWrapModeAxesAreIndependentAndWrapModeSetsAllThree()
        {
            var tex = new Texture3D(2, 2, 4, TextureFormat.RGBA32, false);
            try
            {
                Assert.Equal(TextureWrapMode.Repeat, tex.wrapMode);
                Assert.Equal(TextureWrapMode.Repeat, tex.wrapModeU);
                Assert.Equal(TextureWrapMode.Repeat, tex.wrapModeV);
                Assert.Equal(TextureWrapMode.Repeat, tex.wrapModeW);

                tex.wrapModeU = TextureWrapMode.Clamp;
                tex.wrapModeV = TextureWrapMode.Mirror;
                tex.wrapModeW = TextureWrapMode.MirrorOnce;
                Assert.Equal(TextureWrapMode.Clamp, tex.wrapMode);
                Assert.Equal(TextureWrapMode.Clamp, tex.wrapModeU);
                Assert.Equal(TextureWrapMode.Mirror, tex.wrapModeV);
                Assert.Equal(TextureWrapMode.MirrorOnce, tex.wrapModeW);

                tex.wrapMode = TextureWrapMode.Mirror;
                Assert.Equal(TextureWrapMode.Mirror, tex.wrapMode);
                Assert.Equal(TextureWrapMode.Mirror, tex.wrapModeU);
                Assert.Equal(TextureWrapMode.Mirror, tex.wrapModeV);
                Assert.Equal(TextureWrapMode.Mirror, tex.wrapModeW);

                tex.wrapModeW = TextureWrapMode.Repeat;
                Assert.Equal(TextureWrapMode.Mirror, tex.wrapMode);
                Assert.Equal(TextureWrapMode.Mirror, tex.wrapModeU);
                Assert.Equal(TextureWrapMode.Mirror, tex.wrapModeV);
                Assert.Equal(TextureWrapMode.Repeat, tex.wrapModeW);

                tex.wrapModeU = TextureWrapMode.Clamp;
                Assert.Equal(TextureWrapMode.Clamp, tex.wrapMode);
                Assert.Equal(TextureWrapMode.Mirror, tex.wrapModeV);
                Assert.Equal(TextureWrapMode.Repeat, tex.wrapModeW);
            }
            finally
            {
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void VolumeRenderTextureWrapModeWTracksAllFourModesIndependently()
        {
            var desc = new RenderTextureDescriptor(2, 2, RenderTextureFormat.ARGB32, 0)
            {
                dimension = TextureDimension.Tex3D,
                volumeDepth = 4,
            };
            var rt = new RenderTexture(desc);
            try
            {
                Assert.Equal(TextureWrapMode.Clamp, rt.wrapModeW);
                foreach (var mode in new[] { TextureWrapMode.Repeat, TextureWrapMode.Clamp, TextureWrapMode.Mirror, TextureWrapMode.MirrorOnce })
                {
                    rt.wrapModeU = TextureWrapMode.Clamp;
                    rt.wrapModeV = TextureWrapMode.Clamp;
                    rt.wrapModeW = mode;
                    Assert.Equal(TextureWrapMode.Clamp, rt.wrapMode);
                    Assert.Equal(TextureWrapMode.Clamp, rt.wrapModeU);
                    Assert.Equal(TextureWrapMode.Clamp, rt.wrapModeV);
                    Assert.Equal(mode, rt.wrapModeW);
                }
            }
            finally
            {
                rt.Release();
                Object.DestroyImmediate(rt);
            }
        }
    }
}

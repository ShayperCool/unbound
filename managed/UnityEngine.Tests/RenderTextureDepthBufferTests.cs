using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;
using Xunit;
using Object = UnityEngine.Object;

namespace Unbound.Tests
{
    /// <summary>The depth buffer a render texture's depth-stencil format is stored with: 16 bits
    /// alone as 16 (no stencil, as documented for RenderTexture.depth), a 16-bit format with
    /// stencil with 24 bits and stencil (tests/projects/samplerstates Stencil.*), others as they
    /// say.</summary>
    [Collection("Project release")]
    public class RenderTextureDepthBufferTests
    {
        [Theory]
        [InlineData(GraphicsFormat.None, 0)]
        [InlineData(GraphicsFormat.D16_UNorm, 16)]
        [InlineData(GraphicsFormat.D16_UNorm_S8_UInt, 24)]
        [InlineData(GraphicsFormat.D24_UNorm_S8_UInt, 24)]
        [InlineData(GraphicsFormat.D32_SFloat, 32)]
        public void FormatsAreStoredWithTheirDepthBits(GraphicsFormat format, int bits) =>
            Assert.Equal(bits, RenderTexture.StoredDepthBits(format));

        /// <summary>A format the device cannot render is kept as its compatible one, a format it
        /// renders as it is.</summary>
        [Fact]
        public void AnUnrenderableDepthFormatIsKeptAsItsCompatibleOne()
        {
            var format = GraphicsFormat.D16_UNorm_S8_UInt;
            var expected = SystemInfo.IsFormatSupported(format, GraphicsFormatUsage.Render) ? format
                : SystemInfo.GetCompatibleFormat(format, GraphicsFormatUsage.Render);
            if (expected == GraphicsFormat.None) expected = format;
            var texture = new RenderTexture(2, 1, GraphicsFormat.R8G8B8A8_UNorm, format);
            try
            {
                Assert.Equal(expected, texture.depthStencilFormat);
                texture.depthStencilFormat = GraphicsFormat.D16_UNorm;
                Assert.Equal(GraphicsFormat.D16_UNorm, texture.depthStencilFormat);
            }
            finally { Object.DestroyImmediate(texture); }
        }

        /// <summary>A temporary texture of a format kept as another is found again in the pool.</summary>
        [Fact]
        public void ATemporaryOfAConvertedFormatIsReused()
        {
            var desc = new RenderTextureDescriptor(4, 4, GraphicsFormat.R8G8B8A8_UNorm, GraphicsFormat.D16_UNorm_S8_UInt);
            var first = RenderTexture.GetTemporary(desc);
            RenderTexture.ReleaseTemporary(first);
            var second = RenderTexture.GetTemporary(desc);
            try { Assert.Same(first, second); }
            finally { RenderTexture.ReleaseTemporary(second); }
        }

        static GraphicsFormat Compatible(GraphicsFormat format)
        {
            if (SystemInfo.IsFormatSupported(format, GraphicsFormatUsage.Render)) return format;
            var compatible = SystemInfo.GetCompatibleFormat(format, GraphicsFormatUsage.Render);
            return compatible == GraphicsFormat.None ? format : compatible;
        }

        /// <summary>A render texture asset keeps the compatible format of one the device cannot
        /// render unless m_EnableCompatibleFormat is 0 (on when the field is missing); the
        /// descriptor setter converts as the constructor does.</summary>
        [Theory]
        [InlineData("  m_EnableCompatibleFormat: 1\n", true)]
        [InlineData("  m_EnableCompatibleFormat: 0\n", false)]
        [InlineData("", true)]
        public void AssetsKeepTheCompatibleFormatUnlessTheySayNot(string flag, bool converted)
        {
            var format = GraphicsFormat.D16_UNorm_S8_UInt;
            var body = UnityEngine.Tests.TestYaml.DocumentBody("RenderTexture:\n  m_Width: 8\n  m_Height: 4\n  m_ColorFormat: 8\n  m_DepthStencilFormat: "
                + (int)format + "\n" + flag);
            var texture = (RenderTexture)Activator.CreateInstance(typeof(RenderTexture), nonPublic: true);
            try
            {
                texture.ReadSerialized(body, null);
                Assert.Equal(converted ? Compatible(format) : format, texture.depthStencilFormat);
                texture.descriptor = new RenderTextureDescriptor(4, 2, GraphicsFormat.R8G8B8A8_UNorm, format);
                Assert.Equal(Compatible(format), texture.depthStencilFormat);
            }
            finally { Object.DestroyImmediate(texture); }
        }

        [Fact]
        public void ADepthOf16HasNoStencilAndKeepsItsFormat()
        {
            var texture = new RenderTexture(2, 1, 16);
            try
            {
                Assert.Equal(GraphicsFormat.D16_UNorm, texture.depthStencilFormat);
                Assert.Equal(16, RenderTexture.StoredDepthBits(texture.depthStencilFormat));
            }
            finally { Object.DestroyImmediate(texture); }
        }

        [Fact]
        public void DepthOnlyZeroDepthUpgradesToD16OnMeasuredReleaseOnly()
        {
            string prevVersion = ProjectInfo.UnityVersion;
            var logs = new List<(LogType Type, string Message)>();
            Application.LogCallback onLog = (msg, _, type) =>
            {
                if (type is LogType.Warning or LogType.Error) logs.Add((type, msg));
            };
            Application.logMessageReceived += onLog;
            try
            {
                ProjectInfo.UnityVersion = "6000.0.71f1";

                logs.Clear();
                var d0 = new RenderTexture(4, 4, 0, RenderTextureFormat.Depth);
                try
                {
                    Assert.Equal(GraphicsFormat.D16_UNorm, d0.depthStencilFormat);
                    Assert.Equal(16, d0.depth);
                    Assert.Single(logs);
                    Assert.Equal(LogType.Warning, logs[0].Type);
                    Assert.StartsWith("Depth RenderTexture requested without a depth buffer.", logs[0].Message);
                }
                finally { Object.DestroyImmediate(d0); }

                logs.Clear();
                var s0 = new RenderTexture(4, 4, 0, RenderTextureFormat.Shadowmap);
                try
                {
                    Assert.Equal(GraphicsFormat.D16_UNorm, s0.depthStencilFormat);
                    Assert.Equal(16, s0.depth);
                    Assert.Single(logs);
                    Assert.StartsWith("Shadowmap RenderTexture requested without a depth buffer.", logs[0].Message);
                }
                finally { Object.DestroyImmediate(s0); }

                logs.Clear();
                var noneNone = new RenderTexture(new RenderTextureDescriptor(4, 4, GraphicsFormat.None, GraphicsFormat.None));
                try
                {
                    Assert.Equal(GraphicsFormat.D16_UNorm, noneNone.depthStencilFormat);
                    Assert.Single(logs);
                    Assert.StartsWith("Depth RenderTexture requested without a depth buffer.", logs[0].Message);
                }
                finally { Object.DestroyImmediate(noneNone); }

                // Control: ordinary color RT with 0 depth bits logs nothing and keeps None depth.
                logs.Clear();
                var colorCtrl = new RenderTexture(4, 4, 0, RenderTextureFormat.ARGB32);
                try
                {
                    Assert.Equal(GraphicsFormat.None, colorCtrl.depthStencilFormat);
                    Assert.Empty(logs);
                }
                finally { Object.DestroyImmediate(colorCtrl); }

                // Unmeasured release family does not apply the 6000.0 upgrade.
                ProjectInfo.UnityVersion = "6000.3.0f1";
                logs.Clear();
                var unmeasured = new RenderTexture(4, 4, 0, RenderTextureFormat.Depth);
                try
                {
                    Assert.Equal(GraphicsFormat.None, unmeasured.depthStencilFormat);
                    Assert.Empty(logs);
                }
                finally { Object.DestroyImmediate(unmeasured); }
            }
            finally
            {
                Application.logMessageReceived -= onLog;
                ProjectInfo.UnityVersion = prevVersion;
            }
        }

        [Fact]
        public void DepthOnlyReadPixelsAsyncReadbackAndCopyTextureValidation()
        {
            string prevVersion = ProjectInfo.UnityVersion;
            var prevDevice = GraphicsDeviceProfile.Current;
            var prevThreading = GraphicsDeviceProfile.CurrentThreadingMode.ToString();
            var prevActive = RenderTexture.active;
            var logs = new List<(LogType Type, string Message)>();
            Application.LogCallback onLog = (msg, _, type) =>
            {
                if (type is LogType.Warning or LogType.Error) logs.Add((type, msg));
            };
            Application.logMessageReceived += onLog;
            RenderTexture d24a = null, d24b = null, d16 = null, s24 = null, d24Mip = null, color = null;
            Texture2D dst = null;
            try
            {
                ProjectInfo.UnityVersion = "6000.0.71f1";
                GraphicsDeviceProfile.Select("OpenGLCore");

                d24a = new RenderTexture(4, 4, 24, RenderTextureFormat.Depth);
                d24b = new RenderTexture(4, 4, 24, RenderTextureFormat.Depth);
                d16 = new RenderTexture(4, 4, 16, RenderTextureFormat.Depth);
                s24 = new RenderTexture(4, 4, 24, RenderTextureFormat.Shadowmap);
                d24Mip = new RenderTexture(8, 8, 24, RenderTextureFormat.Depth) { useMipMap = true, autoGenerateMips = false };
                color = new RenderTexture(4, 4, 0, RenderTextureFormat.ARGB32);
                d24a.Create(); d24b.Create(); d16.Create(); s24.Create(); d24Mip.Create(); color.Create();

                // ReadPixels on depth-only RT logs nothing and leaves sentinel untouched on both GL and Vulkan.
                dst = new Texture2D(4, 4, TextureFormat.RGBA32, false, true);
                var sentinel = new Color32(0xaa, 0x55, 0xcc, 0xff);
                dst.SetPixels32(new Color32[16].AsSpan().ToArray());
                var init = new Color32[16];
                Array.Fill(init, sentinel);
                dst.SetPixels32(init);
                foreach (var dev in new[] { "OpenGLCore", "Vulkan" })
                {
                    GraphicsDeviceProfile.Select(dev);
                    logs.Clear();
                    RenderTexture.active = d24a;
                    dst.ReadPixels(new Rect(0, 0, 4, 4), 0, 0, false);
                    Assert.Empty(logs);
                    Assert.Equal(sentinel, dst.GetPixels32()[0]);
                }
                RenderTexture.active = null;

                // AsyncGPUReadback on depth-only RT errors with exact None (0) message.
                logs.Clear();
                var req = AsyncGPUReadback.Request(d24a);
                Assert.True(req.done);
                Assert.True(req.hasError);
                Assert.Single(logs);
                Assert.Equal("AsyncGPUReadback - None (0) graphics format is not supported as source for async read back", logs[0].Message);

                // Matching depth copy emits a stream command with 0 errors; partial region logs exact error and emits nothing.
                GraphicsDeviceProfile.Select("OpenGLCore");
                logs.Clear();
                GfxStream.Flush();
                Graphics.CopyTexture(d24a, d24b);
                Assert.Empty(logs);
                Assert.True(GfxStream.Recorded.Length > 0);
                GfxStream.Flush();

                logs.Clear();
                Graphics.CopyTexture(d24a, 0, 0, 0, 0, 4, 4, d24b, 0, 0, 0, 0);
                Assert.Empty(logs);
                Assert.True(GfxStream.Recorded.Length > 0);
                GfxStream.Flush();

                logs.Clear();
                Graphics.CopyTexture(d24a, 0, 0, 2, 2, 2, 2, d24b, 0, 0, 0, 0);
                Assert.Single(logs);
                Assert.Equal("Graphics.CopyTexture called with depth resource with region not fitting whole subresource (dst offset on gpu = 0, 0 ; src size 2 x 2 at mip 0)", logs[0].Message);
                Assert.Equal(0, GfxStream.Recorded.Length);

                // CommandBuffer.CopyTexture enforces the same partial-region rule.
                logs.Clear();
                using (var cmd = new CommandBuffer())
                {
                    cmd.CopyTexture(d24a, 0, 0, 2, 0, 2, 2, d24b, 0, 0, 0, 2);
                    Graphics.ExecuteCommandBuffer(cmd);
                }
                Assert.Single(logs);
                Assert.Equal("Graphics.CopyTexture called with depth resource with region not fitting whole subresource (dst offset on gpu = 0, 2 ; src size 2 x 2 at mip 0)", logs[0].Message);

                // Mismatched depth formats: OpenGL Core logs format-group error; elem logs byte size mismatch; Vulkan logs nothing.
                logs.Clear();
                Graphics.CopyTexture(d24a, d16);
                Assert.Single(logs);
                Assert.Equal("Graphics.CopyTexture can only copy between same texture format groups (OpenGL internal formats: src=35056, blockSize=4 ; dst=33189, blockSize=2)", logs[0].Message);

                logs.Clear();
                Graphics.CopyTexture(d24a, 0, 0, d16, 0, 0);
                Assert.Single(logs);
                Assert.Equal("Graphics.CopyTexture called with mismatching data size (src (4x4 with format 92 -> 64 bytes) dst (4x4 with format 90 -> 32 bytes))", logs[0].Message);

                logs.Clear();
                Graphics.CopyTexture(d16, color);
                Assert.Single(logs);
                Assert.Equal("Graphics.CopyTexture can only copy between same texture format groups (OpenGL internal formats: src=33189, blockSize=2 ; dst=32856, blockSize=4)", logs[0].Message);

                GraphicsDeviceProfile.Select("Vulkan");
                logs.Clear();
                GfxStream.Flush();
                Graphics.CopyTexture(d24a, d16);
                Graphics.CopyTexture(d16, color);
                Assert.Empty(logs);
                Assert.Equal(0, GfxStream.Recorded.Length);

                // Mipmapped depth-only RT reports 1 GPU mip for CopyTexture.
                logs.Clear();
                Graphics.CopyTexture(d24Mip, 0, 1, d24Mip, 0, 1);
                Assert.Single(logs);
                Assert.Equal("Graphics.CopyTexture called with invalid source mip level: got 1, have 1 mips (after mipmap limits if applicable)", logs[0].Message);
            }
            finally
            {
                RenderTexture.active = prevActive;
                Application.logMessageReceived -= onLog;
                ProjectInfo.UnityVersion = prevVersion;
                GraphicsDeviceProfile.Select(prevDevice.Type.ToString(), prevThreading);
                if (dst != null) Object.DestroyImmediate(dst);
                foreach (var rt in new[] { d24a, d24b, d16, s24, d24Mip, color })
                    if (rt != null) { rt.Release(); Object.DestroyImmediate(rt); }
            }
        }
    }
}

using System;
using System.Linq;
using Unbound.Runtime;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    /// <summary>tests/projects/texturecompression: two identical Unity 6000.0.71f1 captures.</summary>
    public class TextureCompressionTests
    {
        /// <summary>Uncompressed integer and normalized formats are supported through a CPU
        /// conversion; compressed and float formats need the device's own support.</summary>
        [Theory]
        [InlineData(TextureFormat.ARGB4444, true)]
        [InlineData(TextureFormat.R8_SIGNED, true)]
        [InlineData(TextureFormat.RGBA64_SIGNED, true)]
        [InlineData(TextureFormat.EAC_R, true)]
        [InlineData(TextureFormat.EAC_RG_SIGNED, true)]
        [InlineData(TextureFormat.DXT1, true)]
        [InlineData(TextureFormat.BC7, true)]
        [InlineData(TextureFormat.RGBAFloat, true)]
        [InlineData(TextureFormat.ASTC_4x4, false)]
        [InlineData(TextureFormat.PVRTC_RGB4, false)]
        [InlineData(TextureFormat.YUY2, false)]
        public void SupportsTextureFormatAsTheEditor(TextureFormat format, bool supported)
        {
            Assert.Equal(supported, SystemInfo.SupportsTextureFormat(format));
        }

        [Theory]
        [InlineData(TextureFormat.DXT1, 64, 64, 2048)]
        [InlineData(TextureFormat.DXT5, 64, 64, 4096)]
        [InlineData(TextureFormat.BC4, 2, 2, 8)]
        [InlineData(TextureFormat.BC7, 1, 1, 16)]
        [InlineData(TextureFormat.DXT5, 20, 12, 240)]
        [InlineData(TextureFormat.ETC_RGB4, 64, 64, 2048)]
        [InlineData(TextureFormat.ETC2_RGB, 2, 2, 8)]
        [InlineData(TextureFormat.ETC2_RGBA8, 20, 12, 240)]
        [InlineData(TextureFormat.EAC_R, 4, 4, 8)]
        [InlineData(TextureFormat.EAC_RG, 5, 3, 32)]
        [InlineData(TextureFormat.RGBA32, 4, 4, 0)]
        public void BlockLevelsAreWholeBlocks(TextureFormat format, int width, int height, int bytes)
        {
            Assert.Equal(bytes, BlockFormats.LevelSize(format, width, height));
        }

        [Theory]
        [InlineData(TextureFormat.DXT1Crunched)]
        [InlineData(TextureFormat.DXT5Crunched)]
        [InlineData(TextureFormat.ETC_RGB4Crunched)]
        [InlineData(TextureFormat.ETC2_RGBA8Crunched)]
        public void NewCrunchTextureKeepsAnEmptyArchive(TextureFormat format)
        {
            var texture = new Texture2D(8, 8, format, false) { hideFlags = HideFlags.HideAndDontSave };
            try
            {
                Assert.Equal(format, texture.format);
                Assert.NotEqual(UnityEngine.Experimental.Rendering.GraphicsFormat.None, texture.graphicsFormat);
                Assert.Empty(texture.GetRawTextureData());
                Assert.Equal(0, texture.GetRawTextureData<byte>().Length);
                var view = texture.GetPixelData<byte>(0);
                Assert.Equal(BlockFormats.LevelSize(format, 8, 8), view.Length);
                // Unmeasured bytes beyond an empty archive are safe padding, not a decoder input.
                Assert.Equal(0, view[view.Length - 1]);
                Assert.Empty(texture.GetRawTextureData());
            }
            finally { Object.DestroyImmediate(texture); }
        }

        [Fact]
        public void RetainedBlockCopiesChangeCpuDataWithoutAllocatingPerExecution()
        {
            var source = SerializedDxt1(true);
            var destination = SerializedDxt1(true);
            try
            {
                var view = destination.GetPixelData<byte>(0);
                view[0] = 31;
                view[1] = 0;
                Assert.Equal(Color.blue, destination.GetPixel(0, 0));
                Assert.True(Texture2D.CopyBlockData(source, 0, destination, 0));
                Assert.Equal(Color.white, destination.GetPixel(0, 0));
                long before = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 128; i++)
                {
                    Texture2D.CopyBlockData(source, 0, destination, 0);
                    _ = destination.GetPixel(0, 0);
                }
                Assert.Equal(0, GC.GetAllocatedBytesForCurrentThread() - before);
                Assert.Equal(source.GetRawTextureData(), destination.GetRawTextureData());
            }
            finally { Object.DestroyImmediate(source); Object.DestroyImmediate(destination); }
        }

        [Fact]
        public void BlockCopyRegionsUseTheirFootprintBeforeDeviceFallback()
        {
            var source = new Texture2D(12, 12, TextureFormat.ASTC_5x5, false, true);
            var destination = new Texture2D(12, 12, TextureFormat.ASTC_5x5, false, true);
            try
            {
                Assert.True(Texture2D.ValidateBlockCopy(source, 0, 0, 0, -1, -1, destination, 0, 0, 0));
                Assert.True(Texture2D.ValidateBlockCopy(source, 0, 5, 0, 5, 5, destination, 0, 0, 5));
                Assert.False(Texture2D.ValidateBlockCopy(source, 0, 4, 0, 4, 4, destination, 0, 0, 4));
                Assert.False(Texture2D.ValidateBlockCopy(source, 1, 0, 0, -1, -1, destination, 0, 0, 0));
            }
            finally { Object.DestroyImmediate(source); Object.DestroyImmediate(destination); }
        }

        [Theory]
        [InlineData(12, 8, 1, true)]
        [InlineData(12, 8, 4, false)]
        [InlineData(12, 4, 4, true)]
        [InlineData(16, 8, 5, true)]
        [InlineData(20, 12, 5, false)]
        public void AndroidRuntimeChecksIntermediateMipDimensions(int width, int height, int levels, bool valid)
        {
            Assert.Equal(valid, BlockFormats.RuntimeMipChainFits(width, height, levels));
        }

        [Theory]
        [InlineData(TextureFormat.ASTC_4x4, 47, 53)]
        [InlineData(TextureFormat.ASTC_12x12, 52, 58)]
        [InlineData(TextureFormat.ASTC_HDR_5x5, 60, 60)]
        [InlineData(TextureFormat.ASTC_HDR_12x12, 64, 64)]
        public void AstcPacketsPreserveFootprintAndChannel(TextureFormat format, int colour, int linear)
        {
            Assert.Equal(colour, BlockFormats.GpuCode(format, false));
            Assert.Equal(linear, BlockFormats.GpuCode(format, true));
        }

        /// <summary>A serialized (AssetBundle) DXT1 texture: one white block over decoded pixels.</summary>
        static Texture2D SerializedDxt1(bool readable)
        {
            const string yaml = @"Texture2D:
  m_Name: Bundled
  m_Width: 4
  m_Height: 4
  m_TextureFormat: 4
  m_MipCount: 1
  m_SourceTextureFormat: 10
  m_SourceMipCount: 1
  m_SourceTextureData: ffff000000000000
  m_IsReadable: READABLE
  m_ColorSpace: 1
  _typelessdata: ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff
";
            var texture = new Texture2D(1, 1) { hideFlags = HideFlags.HideAndDontSave };
            texture.ReadSerialized(TestYaml.DocumentBody(yaml.Replace("READABLE", readable ? "1" : "0")), null);
            texture.name = "Bundled";
            return texture;
        }

        sealed class LogCapture : ILogHandler
        {
            public readonly System.Collections.Generic.List<string> Messages = new System.Collections.Generic.List<string>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Messages.Add(logType + ": " + (args == null || args.Length == 0 ? format : string.Format(format, args)));
            public void LogException(Exception exception, Object context) => Messages.Add("Exception: " + exception.Message);
        }

        /// <summary>A texture an asset file holds in DXT5 (a package's 16x16 editor icon, not readable,
        /// one mip, as com.unity.ai.navigation ships one): read without an exception or a warning,
        /// its format DXT5, its blocks what GetRawTextureData answers (a readable one's pixels are
        /// decoded from them when first read, by the native decoder).</summary>
        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void AssetFileBlockTexturesKeepTheirBlocks(bool readable)
        {
            const string block = "ff00000000000000ffff000000000000";
            string yaml = @"Texture2D:
  m_Name: Icon
  m_Width: 16
  m_Height: 16
  m_CompleteImageSize: 256
  m_TextureFormat: 12
  m_MipCount: 1
  m_IsReadable: " + (readable ? "1" : "0") + @"
  m_ColorSpace: 1
  image data: 256
  _typelessdata: " + string.Concat(Enumerable.Repeat(block, 16)) + @"
";
            var capture = new LogCapture();
            var previous = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = capture;
            var texture = new Texture2D(1, 1) { hideFlags = HideFlags.HideAndDontSave };
            try
            {
                texture.ReadSerialized(TestYaml.DocumentBody(yaml), null);
            }
            finally
            {
                Debug.unityLogger.logHandler = previous;
            }
            try
            {
                Assert.Empty(capture.Messages);
                Assert.Equal(TextureFormat.DXT5, texture.format);
                Assert.Equal(readable, texture.isReadable);
                Assert.Equal(Convert.FromHexString(string.Concat(Enumerable.Repeat(block, 16))), texture.GetRawTextureData());
            }
            finally
            {
                Object.DestroyImmediate(texture);
            }
        }

        /// <summary>An unreadable texture an asset file holds in a format Unbound cannot read (PVRTC):
        /// a warning, no exception, and GetRawTextureData answers the file's bytes.</summary>
        [Fact]
        public void AssetFileTexturesOfUnreadFormatsKeepTheirBytes()
        {
            string data = string.Concat(Enumerable.Range(0, 32).Select(i => i.ToString("x2")));
            string yaml = @"Texture2D:
  m_Name: Pvrtc
  m_Width: 8
  m_Height: 8
  m_TextureFormat: 30
  m_MipCount: 1
  m_IsReadable: 0
  m_ColorSpace: 1
  image data: 32
  _typelessdata: " + data + @"
";
            var capture = new LogCapture();
            var previous = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = capture;
            var texture = new Texture2D(1, 1) { hideFlags = HideFlags.HideAndDontSave };
            try
            {
                texture.ReadSerialized(TestYaml.DocumentBody(yaml), null);
            }
            finally
            {
                Debug.unityLogger.logHandler = previous;
            }
            try
            {
                // The loader names the texture after reading it.
                // m_TextureFormat 30 is PVRTC_RGB2.
                Assert.True(capture.Messages.Any(m => m == $"Warning: Unbound: texture '' has pixel data in {TextureFormat.PVRTC_RGB2}, which is not supported."),
                    string.Join("\n", capture.Messages));
                Assert.DoesNotContain(capture.Messages, m => m.StartsWith("Exception") || m.StartsWith("Error"));
                Assert.Equal(Convert.FromHexString(data), texture.GetRawTextureData());
            }
            finally
            {
                Object.DestroyImmediate(texture);
            }
        }

        /// <summary>An unreadable RGBA32 asset texture whose data is short (pixels in a stream file)
        /// keeps the encoded chain of its blank pixels as its raw data, as before.</summary>
        [Fact]
        public void ShortUncompressedAssetTexturesKeepTheirEncodedChain()
        {
            const string yaml = @"Texture2D:
  m_Name: Streamed
  m_Width: 16
  m_Height: 16
  m_TextureFormat: 4
  m_MipCount: 1
  m_IsReadable: 0
  m_ColorSpace: 1
  image data: 0
  _typelessdata: 
";
            var capture = new LogCapture();
            var previous = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = capture;
            var texture = new Texture2D(1, 1) { hideFlags = HideFlags.HideAndDontSave };
            try
            {
                texture.ReadSerialized(TestYaml.DocumentBody(yaml), null);
            }
            finally
            {
                Debug.unityLogger.logHandler = previous;
            }
            try
            {
                Assert.DoesNotContain(capture.Messages, m => m.StartsWith("Exception") || m.StartsWith("Error"));
                Assert.Equal(new byte[16 * 16 * 4], texture.GetRawTextureData());
            }
            finally
            {
                Object.DestroyImmediate(texture);
            }
        }

        /// <summary>The blocks are a compressed texture's storage (tests/projects/texturecompression
        /// write.*): views write them and texel reads decode them; SetPixels and SetPixels32 throw,
        /// SetPixel leaves the texel; copies keep the blocks.</summary>
        [Fact]
        public void CompressedTexturesKeepTheirBlocks()
        {
            var texture = SerializedDxt1(true);
            Assert.Equal(TextureFormat.DXT1, texture.format);
            Assert.Equal(new byte[] { 0xff, 0xff, 0, 0, 0, 0, 0, 0 }, texture.GetRawTextureData());
            var e = Assert.Throws<ArgumentException>(() => texture.SetPixels(new Color[16]));
            Assert.Equal("Texture2D.SetPixels: texture uses an unsupported format. (Texture 'Bundled')", e.Message);
            Assert.Throws<ArgumentException>(() => texture.SetPixels32(new Color32[16]));
            texture.SetPixel(1, 1, Color.red);
            Assert.Equal(Color.white, texture.GetPixel(1, 1));

            var copy = Object.Instantiate(texture);
            Assert.Equal(texture.GetRawTextureData(), copy.GetRawTextureData());
            Object.DestroyImmediate(copy);

            // Colour 0 black, colour 1 white (c0 <= c1: three colours), texel 5 index 1, texel 6
            // index 3 (transparent black), the rest index 0.
            var view = texture.GetPixelData<byte>(0);
            view[0] = 0; view[1] = 0; view[2] = 0xff; view[3] = 0xff;
            view[5] = 0b0011_0100;
            Assert.Equal(new byte[] { 0, 0, 0xff, 0xff, 0, 0b0011_0100, 0, 0 }, texture.GetRawTextureData());
            Assert.Equal(Color.black, texture.GetPixel(0, 0));
            Assert.Equal(Color.white, texture.GetPixel(1, 1));
            Assert.Equal(new Color(0, 0, 0, 0), texture.GetPixel(2, 1));
            Object.DestroyImmediate(texture);
        }

        /// <summary>Compressed textures made by code (tests/projects/texturecompression new.*):
        /// block-sized sides only, blocks of 205 until written.</summary>
        [Fact]
        public void CompressedTexturesMadeByCodeHoldBlocksOf205()
        {
            var e = Assert.Throws<UnityException>(() => new Texture2D(30, 18, TextureFormat.DXT1, false));
            Assert.Equal("Failed to create texture because of invalid parameters.", e.Message);
            var texture = new Texture2D(20, 12, TextureFormat.DXT5, true) { hideFlags = HideFlags.HideAndDontSave };
            Assert.Equal(TextureFormat.DXT5, texture.format);
            Assert.Equal(5, texture.mipmapCount);
            var raw = texture.GetRawTextureData();
            // 20x12, 10x6, 5x3, 2x1, 1x1: 15, 6, 2, 1 and 1 blocks of 16 bytes.
            Assert.Equal((15 + 6 + 2 + 1 + 1) * 16, raw.Length);
            Assert.All(raw, b => Assert.Equal(205, b));
            Assert.Equal(new[] { 240, 96, 32, 16, 16 }, Enumerable.Range(0, 5).Select(m => texture.GetPixelData<byte>(m).Length));
            var shortData = Assert.Throws<UnityException>(() => texture.LoadRawTextureData(new byte[raw.Length - 1]));
            Assert.Equal("LoadRawTextureData: not enough data provided (will result in overread).", shortData.Message);
            Object.DestroyImmediate(texture);
        }

        /// <summary>CopyTexture copies whole levels of blocks between formats with the same block
        /// size and nothing between DXT1 and DXT5 (tests/projects/texturecompression copy.*).</summary>
        [Fact]
        public void CopyTextureCopiesBlocksOfTheSameSize()
        {
            var dxt5 = new Texture2D(8, 8, TextureFormat.DXT5, true) { hideFlags = HideFlags.HideAndDontSave };
            var bc7 = new Texture2D(8, 8, TextureFormat.BC7, true) { hideFlags = HideFlags.HideAndDontSave };
            var dxt1 = new Texture2D(8, 8, TextureFormat.DXT1, true) { hideFlags = HideFlags.HideAndDontSave };
            var blocks = Enumerable.Range(0, dxt5.GetRawTextureData().Length).Select(i => (byte)i).ToArray();
            // Written through a view (no decoding needed).
            var view = dxt5.GetRawTextureData<byte>();
            for (int i = 0; i < blocks.Length; i++) view[i] = blocks[i];
            Graphics.CopyTexture(dxt5, bc7);
            Assert.Equal(blocks, bc7.GetRawTextureData());
            Graphics.CopyTexture(dxt5, dxt1);
            Assert.All(dxt1.GetRawTextureData(), b => Assert.Equal(205, b));
            Object.DestroyImmediate(dxt5);
            Object.DestroyImmediate(bc7);
            Object.DestroyImmediate(dxt1);
        }

        /// <summary>Compress leaves any compressed texture alone (the documentation), also an
        /// AssetBundle texture Unbound keeps decoded (ETC2 here).</summary>
        [Fact]
        public void CompressLeavesCompressedTexturesAlone()
        {
            const string yaml = @"Texture2D:
  m_Width: 4
  m_Height: 4
  m_TextureFormat: 4
  m_MipCount: 1
  m_SourceTextureFormat: 47
  m_SourceMipCount: 1
  m_SourceTextureData: 00000000000000000000000000000000
  m_IsReadable: 1
  m_ColorSpace: 1
  _typelessdata: ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff
";
            var texture = new Texture2D(1, 1) { hideFlags = HideFlags.HideAndDontSave };
            texture.ReadSerialized(TestYaml.DocumentBody(yaml), null);
            texture.Compress(false);
            Assert.Equal(TextureFormat.ETC2_RGBA8, texture.format);
            Assert.Equal(16, texture.GetRawTextureData().Length);
            Object.DestroyImmediate(texture);
        }

        /// <summary>ETC formats keep their blocks like BC ones, decode natively and go to the
        /// renderer as native packets, with decoding on devices without ETC2.</summary>
        [Theory]
        [InlineData(TextureFormat.ETC_RGB4, 8)]
        [InlineData(TextureFormat.ETC2_RGB, 8)]
        [InlineData(TextureFormat.ETC2_RGBA8, 16)]
        public void EtcFormatsAreBlockFormats(TextureFormat format, int blockBytes)
        {
            Assert.Equal(blockBytes, BlockFormats.BlockBytes(format));
            Assert.True(BlockFormats.NativeDecoded(format));
            int colour = format == TextureFormat.ETC2_RGBA8 ? 67 : 65;
            Assert.Equal(colour, BlockFormats.GpuCode(format, false));
            Assert.Equal(colour + 1, BlockFormats.GpuCode(format, true));
            Assert.False(BlockFormats.NativeDecoded(TextureFormat.DXT1));
        }

        /// <summary>ETC2_RGBA1 keeps 8-byte blocks on Texture2D, decodes natively, and uploads
        /// decoded RGBA8 pixels rather than native ETC2 packets.</summary>
        [Fact]
        public void Etc2Rgba1IsBlockFormatWithDecodedGpuUpload()
        {
            Assert.Equal(8, BlockFormats.BlockBytes(TextureFormat.ETC2_RGBA1));
            Assert.Equal(8, BlockFormats.LayeredBlockBytes(TextureFormat.ETC2_RGBA1));
            Assert.True(BlockFormats.NativeDecoded(TextureFormat.ETC2_RGBA1));
            Assert.Equal(-1, BlockFormats.GpuCode(TextureFormat.ETC2_RGBA1, false));
            Assert.Equal(-1, BlockFormats.GpuCode(TextureFormat.ETC2_RGBA1, true));
            Assert.Equal(4, BlockFormats.DecodedUploadBytes(TextureFormat.ETC2_RGBA1));

            var texture = new Texture2D(8, 8, TextureFormat.ETC2_RGBA1, false) { hideFlags = HideFlags.HideAndDontSave };
            Assert.Equal(TextureFormat.ETC2_RGBA1, texture.format);
            var raw = texture.GetRawTextureData();
            Assert.Equal(32, raw.Length);
            Assert.All(raw, b => Assert.Equal(205, b));
            Object.DestroyImmediate(texture);
        }

        /// <summary>Texture2D.Compress's format: DXT/BC on Standalone; with the Android target
        /// active ETC2_RGBA8 for formats with alpha, EAC_R and EAC_RG for R8 and RG16 and ETC2_RGB
        /// otherwise (tests/projects/texturecompression AndroidGamma compress.seed.*,
        /// compress.partial.mips.*: textures made R8 and RG16; compress.r8 and compress.rg16 copy
        /// imports that are RGB24 on that target).</summary>
        [Theory]
        [InlineData(TextureFormat.RGBA32, false, TextureFormat.DXT5)]
        [InlineData(TextureFormat.RGB24, false, TextureFormat.DXT1)]
        [InlineData(TextureFormat.R8, false, TextureFormat.BC4)]
        [InlineData(TextureFormat.RG16, false, TextureFormat.BC5)]
        [InlineData(TextureFormat.RGBA32, true, TextureFormat.ETC2_RGBA8)]
        [InlineData(TextureFormat.ARGB4444, true, TextureFormat.ETC2_RGBA8)]
        [InlineData(TextureFormat.RGB24, true, TextureFormat.ETC2_RGB)]
        [InlineData(TextureFormat.R8, true, TextureFormat.EAC_R)]
        [InlineData(TextureFormat.RG16, true, TextureFormat.EAC_RG)]
        public void CompressTargetsFollowTheBuildTarget(TextureFormat format, bool android, TextureFormat want)
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            Assert.Equal(want, BlockFormats.CompressTarget(format, android));
            Assert.Null(BlockFormats.CompressTarget(TextureFormat.RHalf, android));
        }

        /// <summary>Releases without a measurement keep ETC2_RGB for R8 and RG16 on Android; the
        /// other formats as on 6000.0.71f1.</summary>
        [Theory]
        [InlineData(TextureFormat.R8, TextureFormat.ETC2_RGB)]
        [InlineData(TextureFormat.RG16, TextureFormat.ETC2_RGB)]
        [InlineData(TextureFormat.RGBA32, TextureFormat.ETC2_RGBA8)]
        public void OtherReleasesCompressSingleAndDualChannelsAsRgb(TextureFormat format, TextureFormat want)
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            Assert.Equal(want, BlockFormats.CompressTarget(format, true));
        }

        /// <summary>Reinitialize to sides a block format cannot have changes nothing
        /// (tests/projects/texturecompression reinit.*): it returns false.</summary>
        [Fact]
        public void ReinitializeRefusesSidesThatAreNotBlockSized()
        {
            var texture = new Texture2D(64, 64, TextureFormat.DXT1, true) { hideFlags = HideFlags.HideAndDontSave };
            Assert.True(texture.Reinitialize(32, 32));
            Assert.Equal((32, 32, 6, TextureFormat.DXT1), (texture.width, texture.height, texture.mipmapCount, texture.format));
            Assert.False(texture.Reinitialize(30, 18, TextureFormat.DXT1, false));
            Assert.Equal((32, 32, 6, TextureFormat.DXT1), (texture.width, texture.height, texture.mipmapCount, texture.format));
            Object.DestroyImmediate(texture);
        }

        [Fact]
        public void UnreadableCompressedTexturesAnswerTheirBlocks()
        {
            var texture = SerializedDxt1(false);
            Assert.Equal(new byte[] { 0xff, 0xff, 0, 0, 0, 0, 0, 0 }, texture.GetRawTextureData());
            Assert.Throws<UnityException>(() => texture.GetPixelData<byte>(0));
            Object.DestroyImmediate(texture);
        }

        /// <summary>R8 and RG16 go to the GPU in their channels unless sampled through an sRGB
        /// view (tests/projects/texturecompression channels.*); Alpha8 alone; others as RGBA8.</summary>
        [Fact]
        public void OneAndTwoChannelTexturesUploadTheirChannels()
        {
            int Code(TextureFormat format, bool linear)
            {
                var t = new Texture2D(4, 4, format, false, linear) { hideFlags = HideFlags.HideAndDontSave };
                int code = t.GpuByteFormat();
                Object.DestroyImmediate(t);
                return code;
            }
            Assert.Equal(45, Code(TextureFormat.R8, true));
            Assert.Equal(46, Code(TextureFormat.RG16, true));
            Assert.Equal(3, Code(TextureFormat.Alpha8, false));
            Assert.Equal(1, Code(TextureFormat.RGBA32, true));
            bool gamma = QualitySettings.activeColorSpace == ColorSpace.Gamma;
            Assert.Equal(gamma ? 45 : 0, Code(TextureFormat.R8, false));
            Assert.Equal(gamma ? 46 : 0, Code(TextureFormat.RG16, false));
            // Render textures of the same formats share the storage, so copies between them work.
            foreach (var (format, code) in new[] { (RenderTextureFormat.R8, 45), (RenderTextureFormat.RG16, 46) })
            {
                var rt = new RenderTexture(4, 4, 0, format) { hideFlags = HideFlags.HideAndDontSave };
                Assert.Equal(code, rt.PacketFormat());
                Object.DestroyImmediate(rt);
            }
            Assert.Equal(45, PixelFormats.GpuChannelFormat(TextureFormat.R8, true));
            Assert.Equal(-1, PixelFormats.GpuChannelFormat(TextureFormat.Alpha8, true));
            Assert.Equal(45, PixelFormats.GpuNormFormat(GraphicsFormatUtility.Texture2DAlpha8));
            var texels = new byte[4];
            PixelFormats.GpuTexels(46, new[] { new Color32(1, 2, 0, 255), new Color32(3, 4, 0, 255) }, texels);
            Assert.Equal(new byte[] { 1, 2, 3, 4 }, texels);
            var alphaBytes = new byte[2];
            PixelFormats.GpuTexels(PixelFormats.GpuAlpha8, new[] { new Color32(255, 255, 255, 42), new Color32(0, 0, 0, 211) }, alphaBytes);
            Assert.Equal(new byte[] { 42, 211 }, alphaBytes);
        }

        [Fact]
        public void Alpha8CapabilitiesAndCopyValidationFollowMeasuredRelease()
        {
            var previousDevice = GraphicsDeviceProfile.Current;
            try
            {
                using (TestRelease.Pin("6000.0.71f1"))
                {
                    GraphicsDeviceProfile.Select("OpenGLCore");
                    Assert.True(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.Sample));
                    Assert.True(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.Linear));
                    Assert.False(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.Render));
                    Assert.False(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.ReadPixels));

                    GraphicsDeviceProfile.Select("Vulkan");
                    Assert.True(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.Sample));
                    Assert.True(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.Render));
                    Assert.True(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.Blend));
                    Assert.True(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.ReadPixels));
                    Assert.True(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.LoadStore));

                    GraphicsDeviceProfile.Select("Metal");
                    Assert.True(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.Sample));
                    Assert.True(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.Linear));
                    Assert.True(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.Render));
                    Assert.True(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.Blend));
                    Assert.True(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.GetPixels));
                    Assert.True(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.SetPixels));
                    Assert.True(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.SetPixels32));
                    Assert.True(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.ReadPixels));
                    Assert.True(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.LoadStore));
                }

                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    GraphicsDeviceProfile.Select("Vulkan");
                    Assert.False(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.Render));
                    Assert.False(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.ReadPixels));

                    GraphicsDeviceProfile.Select("Metal");
                    Assert.False(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.Sample));
                    Assert.False(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.Render));
                    Assert.False(SystemInfo.IsFormatSupported(GraphicsFormatUtility.Texture2DAlpha8, GraphicsFormatUsage.ReadPixels));
                }

                // Whole CopyTexture copies all mip levels of mipmapped Alpha8 textures on CPU too.
                var src = new Texture2D(4, 4, TextureFormat.Alpha8, true, false) { hideFlags = HideFlags.HideAndDontSave };
                var dst = new Texture2D(4, 4, TextureFormat.Alpha8, true, false) { hideFlags = HideFlags.HideAndDontSave };
                try
                {
                    var m0 = new byte[16];
                    for (int i = 0; i < 16; i++) m0[i] = (byte)(10 + i);
                    src.SetPixelData(m0, 0);
                    src.SetPixelData(new byte[] { 60, 120, 180, 240 }, 1);
                    src.SetPixelData(new byte[] { 150 }, 2);
                    dst.SetPixelData(new byte[16], 0);
                    dst.SetPixelData(new byte[4], 1);
                    dst.SetPixelData(new byte[1], 2);
                    Graphics.CopyTexture(src, dst);
                    Assert.Equal(src.GetRawTextureData(), dst.GetRawTextureData());

                    // Non-readable mipmapped Alpha8 whole copy preserves all retained mips in one pass.
                    var expectedBytes = src.GetRawTextureData();
                    src.Apply(false, true);
                    Assert.False(src.isReadable);
                    dst.SetPixelData(new byte[16], 0);
                    dst.SetPixelData(new byte[4], 1);
                    dst.SetPixelData(new byte[1], 2);
                    Graphics.CopyTexture(src, dst);
                    Assert.Equal(expectedBytes, dst.GetRawTextureData());

                    // Region CopyTexture between Alpha8 (1 Bpp) and RGBA32 (4 Bpp) logs a size-mismatch
                    // error under 6000.0 and leaves destination CPU pixels untouched.
                    var rgba = new Texture2D(4, 4, TextureFormat.RGBA32, false, false) { hideFlags = HideFlags.HideAndDontSave };
                    var logger = Debug.unityLogger;
                    var previousHandler = logger.logHandler;
                    var captured = new System.Collections.Generic.List<string>();
                    try
                    {
                        rgba.SetPixels32(Enumerable.Repeat(new Color32(11, 22, 33, 44), 16).ToArray());
                        logger.logHandler = new CapturingLogHandler(captured);
                        using (TestRelease.Pin("6000.0.71f1"))
                        {
                            Graphics.CopyTexture(src, 0, 0, 0, 0, 2, 2, rgba, 0, 0, 0, 0);
                            Assert.Single(captured);
                            Assert.Contains("same size (src=4 bytes dst=16 bytes)", captured[0]);
                            Assert.Contains("src=Alpha8 UNorm dst=RGBA8 UNorm", captured[0]);
                            Assert.Equal(new Color32(11, 22, 33, 44), rgba.GetPixels32()[0]);

                            // Depth-only RT <-> color region copy must route to ValidateDepthCopy
                            // instead of logging a bogus src=0 bytes / format=None size mismatch.
                            var d24Desc = new RenderTextureDescriptor(4, 4, GraphicsFormat.None, GraphicsFormat.D24_UNorm_S8_UInt)
                            {
                                useMipMap = true,
                                autoGenerateMips = false,
                            };
                            var d16Desc = new RenderTextureDescriptor(4, 4, GraphicsFormat.None, GraphicsFormat.D16_UNorm)
                            {
                                useMipMap = true,
                                autoGenerateMips = false,
                            };
                            var d24Rt = new RenderTexture(d24Desc) { hideFlags = HideFlags.HideAndDontSave };
                            var d16Rt = new RenderTexture(d16Desc) { hideFlags = HideFlags.HideAndDontSave };
                            try
                            {
                                d24Rt.Create();
                                d16Rt.Create();
                                Assert.Equal(3, d24Rt.mipmapCount);
                                Assert.Equal(3, d16Rt.mipmapCount);

                                GraphicsDeviceProfile.Select("OpenGLCore");
                                captured.Clear();
                                Graphics.CopyTexture(d24Rt, 0, 0, 0, 0, 2, 2, rgba, 0, 0, 0, 0);
                                Assert.Single(captured);
                                Assert.Contains("depth resource with region not fitting whole subresource", captured[0]);
                                Assert.DoesNotContain("src=0 bytes", captured[0]);

                                // 2-argument whole copy of mipmapped incompatible depth-only RTs on OpenGL Core
                                // logs the format-group mismatch once, not once per logical mip level.
                                captured.Clear();
                                Graphics.CopyTexture(d24Rt, d16Rt);
                                Assert.Single(captured);
                                Assert.Contains("same texture format groups", captured[0]);
                            }
                            finally
                            {
                                d24Rt.Release();
                                d16Rt.Release();
                                Object.DestroyImmediate(d24Rt);
                                Object.DestroyImmediate(d16Rt);
                            }
                        }
                    }
                    finally
                    {
                        logger.logHandler = previousHandler;
                        Object.DestroyImmediate(rgba);
                    }
                }
                finally
                {
                    Object.DestroyImmediate(src);
                    Object.DestroyImmediate(dst);
                }
            }
            finally
            {
                GraphicsDeviceProfile.Select(previousDevice.Type.ToString());
            }
        }

        sealed class CapturingLogHandler : ILogHandler
        {
            readonly System.Collections.Generic.List<string> m_Messages;
            internal CapturingLogHandler(System.Collections.Generic.List<string> messages) => m_Messages = messages;
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                m_Messages.Add(string.Format(format, args));
            public void LogException(Exception exception, Object context) => m_Messages.Add(exception.Message);
        }

        /// <summary>The engine's own reads of an unreadable compressed texture (particle shapes,
        /// terrain details) decode its blocks: a bundle's and one made by code and locked by Apply.</summary>
        [Fact]
        public void EngineReadsOfUnreadableCompressedTexturesDecodeTheirBlocks()
        {
            var bundled = SerializedDxt1(false);
            Assert.All(bundled.EnginePixels32(), p => Assert.Equal(new Color32(255, 255, 255, 255), p));
            Object.DestroyImmediate(bundled);

            var made = new Texture2D(8, 4, TextureFormat.DXT1, false) { hideFlags = HideFlags.HideAndDontSave };
            // Block 0 red, block 1 blue (index 0 = colour 0).
            made.LoadRawTextureData(new byte[] { 0x00, 0xf8, 0, 0, 0, 0, 0, 0, 0x1f, 0x00, 0, 0, 0, 0, 0, 0 });
            made.Apply(false, true);
            Assert.False(made.isReadable);
            var pixels = made.EnginePixels32();
            Assert.Equal(new Color32(255, 0, 0, 255), pixels[1 * 8 + 3]);
            Assert.Equal(new Color32(0, 0, 255, 255), pixels[2 * 8 + 4]);
            Object.DestroyImmediate(made);
        }

        [Theory]
        [InlineData(new byte[] { 0x00, 0xf8, 0x1f, 0x00, 0b1110_0100, 0, 0, 0 }, 0, 255, 0, 0)]
        [InlineData(new byte[] { 0x00, 0xf8, 0x1f, 0x00, 0b1110_0100, 0, 0, 0 }, 1, 0, 0, 255)]
        [InlineData(new byte[] { 0x00, 0xf8, 0x1f, 0x00, 0b1110_0100, 0, 0, 0 }, 2, 170, 0, 85)]
        [InlineData(new byte[] { 0x00, 0xf8, 0x1f, 0x00, 0b1110_0100, 0, 0, 0 }, 3, 85, 0, 170)]
        public void Dxt1TexelsUseTruncatingThirds(byte[] block, int k, byte r, byte g, byte b)
        {
            Assert.Equal(new Color32(r, g, b, 255), BlockFormats.DecodeTexel(TextureFormat.DXT1, block, k));
        }

        [Fact]
        public void AlphaStepsRoundToNearest()
        {
            // a0 = 255 > a1 = 0, texel 0 index 2: (255 * 6 + 3) / 7 = 219.
            var block = new byte[] { 255, 0, 2, 0, 0, 0, 0, 0 };
            Assert.Equal(new Color32(219, 0, 0, 255), BlockFormats.DecodeTexel(TextureFormat.BC4, block, 0));
            // a0 = 0 <= a1 = 255: index 6 is 0, 7 is 255; index 2 is (0 * 4 + 255 + 2) / 5 = 51.
            Assert.Equal(new Color32(51, 0, 0, 255), BlockFormats.DecodeTexel(TextureFormat.BC4, new byte[] { 0, 255, 2, 0, 0, 0, 0, 0 }, 0));
        }

        /// <summary>GetPixels of an unreadable texture has no data to read, compressed or not.</summary>
        [Fact]
        public void GetPixelsOfAnUnreadableTextureHasNoData()
        {
            var texture = new Texture2D(4, 4, TextureFormat.RGBA32, false) { name = "Locked", hideFlags = HideFlags.HideAndDontSave };
            texture.Apply(false, true);
            var e = Assert.Throws<ArgumentException>(() => texture.GetPixels());
            Assert.Equal("Texture2D.GetPixels: texture data is either not readable, corrupted or does not exist. (Texture 'Locked')", e.Message);
            // GetPixelData keeps the not-readable error.
            Assert.Throws<UnityException>(() => texture.GetPixelData<byte>(0));
            Object.DestroyImmediate(texture);
        }

        [Fact]
        public void ImportedArgb32PreservesStorageOnMeasuredReleaseAndFallsBackWhenUnmeasured()
        {
            var info2d = new ImportedTextureInfo
            {
                Width = 2,
                Height = 1,
                MipCount = 1,
                Dimension = (int)UnityEngine.Rendering.TextureDimension.Tex2D,
                Format = 0,
                TextureFormat = (int)TextureFormat.ARGB32,
                Readable = 1,
                Srgb = 1,
            };
            var infoCube = info2d;
            infoCube.Dimension = (int)UnityEngine.Rendering.TextureDimension.Cube;
            using (TestRelease.Pin("6000.0.71f1"))
            {
                Assert.Equal(TextureFormat.ARGB32, PixelFormats.ImportedFormat(info2d));
                // Uncompressed 32-bit BGRA DDS cubemaps remain unmeasured and keep RGBA32 storage.
                Assert.Equal(TextureFormat.RGBA32, PixelFormats.ImportedFormat(infoCube));
                Assert.Equal((UnityEngine.Experimental.Rendering.GraphicsFormat)88,
                    UnityEngine.Experimental.Rendering.GraphicsFormatUtility.Texture2DGraphicsFormat(TextureFormat.ARGB32, false));
                Assert.Equal((UnityEngine.Experimental.Rendering.GraphicsFormat)87,
                    UnityEngine.Experimental.Rendering.GraphicsFormatUtility.Texture2DGraphicsFormat(TextureFormat.ARGB32, true));

                var texture = new Texture2D(2, 1, TextureFormat.ARGB32, false) { hideFlags = HideFlags.HideAndDontSave };
                try
                {
                    texture.SetPixels32(new[] { new Color32(200, 199, 216, 8), new Color32(10, 20, 30, 40) });
                    Assert.Equal(new byte[] { 8, 200, 199, 216, 40, 10, 20, 30 }, texture.GetRawTextureData());
                }
                finally { Object.DestroyImmediate(texture); }
            }
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                Assert.Equal(TextureFormat.RGBA32, PixelFormats.ImportedFormat(info2d));
                Assert.Equal(TextureFormat.RGBA32, PixelFormats.ImportedFormat(infoCube));
            }
        }

        [Fact]
        public void PublicTextureFormatsMapToMeasuredGraphicsFormatsAndSwizzles()
        {
            using (TestRelease.Pin("6000.0.71f1"))
            {
                Assert.Equal((GraphicsFormat)54, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.Alpha8, false));
                Assert.Equal((GraphicsFormat)54, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.Alpha8, true));
                Assert.Equal((GraphicsFormat)88, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.ARGB32, false));
                Assert.Equal((GraphicsFormat)87, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.ARGB32, true));
                Assert.Equal(GraphicsFormat.YUV2, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.YUY2, false));
                Assert.Equal(GraphicsFormat.YUV2, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.YUY2, true));
                Assert.Equal(GraphicsFormat.RGBA_DXT1_UNorm, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.DXT1Crunched, false));
                Assert.Equal(GraphicsFormat.RGBA_DXT1_SRGB, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.DXT1Crunched, true));
                Assert.Equal(GraphicsFormat.RGBA_DXT5_UNorm, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.DXT5Crunched, false));
                Assert.Equal(GraphicsFormat.RGBA_DXT5_SRGB, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.DXT5Crunched, true));
                Assert.Equal(GraphicsFormat.RGB_ETC_UNorm, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.ETC_RGB4, false));
                Assert.Equal(GraphicsFormat.RGB_ETC2_SRGB, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.ETC_RGB4, true));
                Assert.Equal(GraphicsFormat.RGB_ETC_UNorm, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.ETC_RGB4Crunched, false));
                Assert.Equal(GraphicsFormat.RGB_ETC2_SRGB, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.ETC_RGB4Crunched, true));
                Assert.Equal(GraphicsFormat.RGBA_ETC2_UNorm, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.ETC2_RGBA8Crunched, false));
                Assert.Equal(GraphicsFormat.RGBA_ETC2_SRGB, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.ETC2_RGBA8Crunched, true));
                Assert.Equal(GraphicsFormat.RGB_PVRTC_2Bpp_UNorm, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.PVRTC_RGB2, false));
                Assert.Equal(GraphicsFormat.RGB_PVRTC_2Bpp_SRGB, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.PVRTC_RGB2, true));
                Assert.Equal(GraphicsFormat.RGBA_PVRTC_4Bpp_UNorm, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.PVRTC_RGBA4, false));
                Assert.Equal(GraphicsFormat.RGBA_PVRTC_4Bpp_SRGB, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.PVRTC_RGBA4, true));

                // Reverse lookup preserves canonical formats and supports unnamed Alpha8 / ARGB32.
                Assert.Equal(TextureFormat.Alpha8, GraphicsFormatUtility.GetTextureFormat((GraphicsFormat)54));
                Assert.Equal(TextureFormat.ARGB32, GraphicsFormatUtility.GetTextureFormat((GraphicsFormat)88));
                Assert.Equal(TextureFormat.ARGB32, GraphicsFormatUtility.GetTextureFormat((GraphicsFormat)87));
                Assert.Equal(TextureFormat.BGRA32, GraphicsFormatUtility.GetTextureFormat(GraphicsFormat.B8G8R8A8_UNorm));
                Assert.Equal(TextureFormat.DXT1, GraphicsFormatUtility.GetTextureFormat(GraphicsFormat.RGBA_DXT1_UNorm));
                Assert.Equal(TextureFormat.ETC2_RGB, GraphicsFormatUtility.GetTextureFormat(GraphicsFormat.RGB_ETC2_SRGB));
                Assert.Equal(TextureFormat.ETC2_RGBA8, GraphicsFormatUtility.GetTextureFormat(GraphicsFormat.RGBA_ETC2_SRGB));

                // Unnamed Alpha8 / ARGB32 metadata, linear/sRGB pair and swizzles.
                Assert.Equal(1u, GraphicsFormatUtility.GetBlockSize((GraphicsFormat)54));
                Assert.Equal(4u, GraphicsFormatUtility.GetBlockSize((GraphicsFormat)88));
                Assert.Equal((GraphicsFormat)87, GraphicsFormatUtility.GetSRGBFormat((GraphicsFormat)88));
                Assert.Equal((GraphicsFormat)88, GraphicsFormatUtility.GetLinearFormat((GraphicsFormat)87));
                Assert.Equal(FormatSwizzle.FormatSwizzle0, GraphicsFormatUtility.GetSwizzleR(TextureFormat.Alpha8));
                Assert.Equal(FormatSwizzle.FormatSwizzleR, GraphicsFormatUtility.GetSwizzleA(TextureFormat.Alpha8));
                Assert.Equal(FormatSwizzle.FormatSwizzleA, GraphicsFormatUtility.GetSwizzleR(TextureFormat.ARGB32));
                Assert.Equal(FormatSwizzle.FormatSwizzleR, GraphicsFormatUtility.GetSwizzleG(TextureFormat.ARGB32));
                Assert.Equal(FormatSwizzle.FormatSwizzleG, GraphicsFormatUtility.GetSwizzleB(TextureFormat.ARGB32));
                Assert.Equal(FormatSwizzle.FormatSwizzleB, GraphicsFormatUtility.GetSwizzleA(TextureFormat.ARGB32));

                // SystemInfo.SupportsTextureFormat keeps YUY2 unsupported and Alpha8/ARGB32 supported.
                Assert.False(SystemInfo.SupportsTextureFormat(TextureFormat.YUY2));
                Assert.True(SystemInfo.SupportsTextureFormat(TextureFormat.Alpha8));
                Assert.True(SystemInfo.SupportsTextureFormat(TextureFormat.ARGB32));

                // RenderTextureFormat.R8 / RG16 keep linear GraphicsFormats for Default read-write;
                // explicit RenderTextureReadWrite.sRGB in Linear color space promotes to R8_SRGB /
                // R8G8_SRGB and falls back to R8G8B8A8_SRGB on OpenGLCore/Vulkan.
                Assert.Equal(GraphicsFormat.R8_UNorm, GraphicsFormatUtility.GetGraphicsFormat(RenderTextureFormat.R8, true));
                Assert.Equal(GraphicsFormat.R8G8_UNorm, GraphicsFormatUtility.GetGraphicsFormat(RenderTextureFormat.RG16, true));
                Assert.Equal(GraphicsFormat.R8_UNorm, GraphicsFormatUtility.GetGraphicsFormat(RenderTextureFormat.R8, false));
                Assert.Equal(GraphicsFormat.R8G8_UNorm, GraphicsFormatUtility.GetGraphicsFormat(RenderTextureFormat.RG16, false));
                var previousSpace = QualitySettings.activeColorSpace;
                var previousDevice = GraphicsDeviceProfile.Current;
                try
                {
                    GraphicsDeviceProfile.Select("OpenGLCore");
                    QualitySettings.s_ColorSpace = ColorSpace.Linear;
                    var r8Default = new RenderTexture(2, 1, 0, RenderTextureFormat.R8, RenderTextureReadWrite.Default) { hideFlags = HideFlags.HideAndDontSave };
                    var rg16Default = new RenderTexture(2, 1, 0, RenderTextureFormat.RG16, RenderTextureReadWrite.Default) { hideFlags = HideFlags.HideAndDontSave };
                    var r8Srgb = new RenderTexture(2, 1, 0, RenderTextureFormat.R8, RenderTextureReadWrite.sRGB) { hideFlags = HideFlags.HideAndDontSave };
                    var rg16Srgb = new RenderTexture(2, 1, 0, RenderTextureFormat.RG16, RenderTextureReadWrite.sRGB) { hideFlags = HideFlags.HideAndDontSave };
                    try
                    {
                        Assert.Equal(GraphicsFormat.R8_UNorm, r8Default.graphicsFormat);
                        Assert.Equal(GraphicsFormat.R8G8_UNorm, rg16Default.graphicsFormat);
                        Assert.Equal(GraphicsFormat.R8G8B8A8_SRGB, r8Srgb.graphicsFormat);
                        Assert.Equal(GraphicsFormat.R8G8B8A8_SRGB, rg16Srgb.graphicsFormat);
                    }
                    finally
                    {
                        Object.DestroyImmediate(r8Default);
                        Object.DestroyImmediate(rg16Default);
                        Object.DestroyImmediate(r8Srgb);
                        Object.DestroyImmediate(rg16Srgb);
                    }
                }
                finally
                {
                    QualitySettings.s_ColorSpace = previousSpace;
                    GraphicsDeviceProfile.Select(previousDevice.Type.ToString());
                }
            }

            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                // Unmeasured release families keep the earlier fallback table.
                Assert.Equal(GraphicsFormat.R8_UNorm, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.Alpha8, false));
                Assert.Equal(GraphicsFormat.B8G8R8A8_UNorm, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.ARGB32, false));
                Assert.Equal(GraphicsFormat.None, GraphicsFormatUtility.GetGraphicsFormat(TextureFormat.YUY2, false));
                Assert.Equal(GraphicsFormat.R8_UNorm, GraphicsFormatUtility.GetGraphicsFormat(RenderTextureFormat.R8, true));
                Assert.Equal(GraphicsFormat.R8G8_UNorm, GraphicsFormatUtility.GetGraphicsFormat(RenderTextureFormat.RG16, true));
            }
        }

        [Fact]
        public void SamplesBlueOneFollowsDeviceR8G8SrgbSupport()
        {
            var previous = GraphicsDeviceProfile.Current;
            try
            {
                var grey = new[] { new Color32(205, 205, 205, 205) };
                var dst = new byte[4];

                GraphicsDeviceProfile.Select("OpenGLCore");
                Assert.True(PixelFormats.SamplesBlueOne(TextureFormat.RG16, 0));
                Assert.False(PixelFormats.SamplesBlueOne(TextureFormat.RG16, 1));
                Assert.False(PixelFormats.SamplesBlueOne(TextureFormat.R8, 0));
                PixelFormats.GpuRgbaFallbackTexels(TextureFormat.RG16, 0, grey, dst);
                Assert.Equal(new byte[] { 205, 205, 255, 255 }, dst);
                PixelFormats.GpuRgbaFallbackTexels(TextureFormat.R8, 0, grey, dst);
                Assert.Equal(new byte[] { 205, 0, 0, 255 }, dst);

                GraphicsDeviceProfile.Select("Vulkan");
                Assert.True(PixelFormats.SamplesBlueOne(TextureFormat.RG16, 0));
                PixelFormats.GpuRgbaFallbackTexels(TextureFormat.RG16, 0, grey, dst);
                Assert.Equal(new byte[] { 205, 205, 255, 255 }, dst);

                // Metal natively supports R8G8_SRGB sampling, so blue stays zero.
                GraphicsDeviceProfile.Select("Metal");
                Assert.False(PixelFormats.SamplesBlueOne(TextureFormat.RG16, 0));
                PixelFormats.GpuRgbaFallbackTexels(TextureFormat.RG16, 0, grey, dst);
                Assert.Equal(new byte[] { 205, 205, 0, 255 }, dst);
            }
            finally
            {
                GraphicsDeviceProfile.Select(previous.Type.ToString());
            }
        }

        [Fact]
        public void Texture2DArraySupportsRg16PixelDataRoundTrip()
        {
            var array = new Texture2DArray(2, 1, 2, TextureFormat.RG16, false, false) { hideFlags = HideFlags.HideAndDontSave };
            try
            {
                var layer0 = new byte[] { 0x40, 0x80, 0xC0, 0x20 };
                var layer1 = new byte[] { 0x80, 0xF0, 0x20, 0x60 };
                array.SetPixelData(layer0, 0, 0);
                array.SetPixelData(layer1, 0, 1);
                Assert.Equal(layer0, array.GetPixelData<byte>(0, 0).ToArray());
                Assert.Equal(layer1, array.GetPixelData<byte>(0, 1).ToArray());
            }
            finally { Object.DestroyImmediate(array); }
        }

        [Fact]
        public void CopyBlocksAllowsWholeCopyBetweenAstcFallbackAndRgba8()
        {
            var previous = GraphicsDeviceProfile.Current;
            try
            {
                GraphicsDeviceProfile.Select("OpenGLCore");
                var astc = new Texture2D(8, 8, TextureFormat.ASTC_4x4, false, true) { hideFlags = HideFlags.HideAndDontSave };
                var rgba = new Texture2D(8, 8, TextureFormat.RGBA32, false, true) { hideFlags = HideFlags.HideAndDontSave };
                try
                {
                    int gpuCopies = 0;
                    Texture2D.CopyBlocks(astc, 0, 0, 0, -1, -1, rgba, 0, 0, 0, () => gpuCopies++);
                    Assert.Equal(1, gpuCopies);

                    // Region copies still go through block validation and do not copy across incompatible formats.
                    Texture2D.CopyBlocks(astc, 0, 0, 0, 4, 4, rgba, 0, 0, 0, () => gpuCopies++);
                    Assert.Equal(1, gpuCopies);

                    // On a device with native ASTC sampling (Metal), ASTC stays compressed and does not copy to RGBA32.
                    GraphicsDeviceProfile.Select("Metal");
                    Texture2D.CopyBlocks(astc, 0, 0, 0, -1, -1, rgba, 0, 0, 0, () => gpuCopies++);
                    Assert.Equal(1, gpuCopies);
                }
                finally
                {
                    Object.DestroyImmediate(astc);
                    Object.DestroyImmediate(rgba);
                }
            }
            finally
            {
                GraphicsDeviceProfile.Select(previous.Type.ToString());
            }
        }

        [Fact]
        public void CompactSerializedNonReadableBlockTexturesDropCpuBytesInStandaloneAndStayCompactInEditor()
        {
            const string block = "ff00000000000000ffff000000000000";
            string blocksHex = string.Concat(Enumerable.Repeat(block, 16));
            byte[] expectedBlocks = Convert.FromHexString(blocksHex);
            string MakeYaml(bool readable) => @"Texture2D:
  m_Name: CompactBundledDxt5
  m_Width: 16
  m_Height: 16
  m_CompleteImageSize: 256
  m_TextureFormat: 12
  m_MipCount: 1
  m_IsReadable: " + (readable ? "1" : "0") + @"
  m_ColorSpace: 1
  image data: 256
  _typelessdata: " + blocksHex + @"
";

            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            try
            {
                // Standalone player: non-readable compact block texture drops all CPU bytes after upload.
                ProjectInfo.IsDesktopPlayer = true;
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                Assert.True(ProjectInfo.IsStandalonePlayer);

                var standaloneUnreadable = new Texture2D(1, 1) { hideFlags = HideFlags.HideAndDontSave };
                var standaloneReadable = new Texture2D(1, 1) { hideFlags = HideFlags.HideAndDontSave };
                try
                {
                    standaloneUnreadable.ReadSerialized(TestYaml.DocumentBody(MakeYaml(false)), null);
                    Assert.Equal(TextureFormat.DXT5, standaloneUnreadable.format);
                    Assert.False(standaloneUnreadable.isReadable);
                    Assert.Equal(0, standaloneUnreadable.RawBytes);

                    // Positive control 1: readable texture retains its compressed blocks even in standalone.
                    standaloneReadable.ReadSerialized(TestYaml.DocumentBody(MakeYaml(true)), null);
                    Assert.Equal(TextureFormat.DXT5, standaloneReadable.format);
                    Assert.True(standaloneReadable.isReadable);
                    Assert.Equal(expectedBlocks.Length, standaloneReadable.RawBytes);
                    Assert.Equal(expectedBlocks, standaloneReadable.GetRawTextureData());
                }
                finally
                {
                    Object.DestroyImmediate(standaloneUnreadable);
                    Object.DestroyImmediate(standaloneReadable);
                }

                // Positive control 2: Editor keeps only the compact 256-byte DXT5 blocks (not 1024-byte RGBA32)
                // so GetRawTextureData() preserves Editor parity without 4x-10x RGBA expansion.
                ProjectInfo.IsDesktopPlayer = false;
                Assert.False(ProjectInfo.IsStandalonePlayer);
                var editorUnreadable = new Texture2D(1, 1) { hideFlags = HideFlags.HideAndDontSave };
                try
                {
                    editorUnreadable.ReadSerialized(TestYaml.DocumentBody(MakeYaml(false)), null);
                    Assert.Equal(TextureFormat.DXT5, editorUnreadable.format);
                    Assert.False(editorUnreadable.isReadable);
                    Assert.Equal(expectedBlocks.Length, editorUnreadable.RawBytes);
                    Assert.Equal(expectedBlocks, editorUnreadable.GetRawTextureData());
                }
                finally
                {
                    Object.DestroyImmediate(editorUnreadable);
                }
            }
            finally
            {
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
            }
        }

        [Theory]
        [InlineData(28, 10, 24)] // DXT1Crunched -> DXT1 (2 + 1 blocks * 8B)
        [InlineData(29, 12, 48)] // DXT5Crunched -> DXT5 (2 + 1 blocks * 16B)
        [InlineData(64, 34, 24)] // ETC_RGB4Crunched -> ETC_RGB4
        [InlineData(64, 45, 24)] // ETC_RGB4Crunched -> ETC2_RGB
        [InlineData(65, 47, 48)] // ETC2_RGBA8Crunched -> ETC2_RGBA8
        public void PreUnpackedCrunchBlocksKeepFormatUploadDirectlyAndDropCpuCopy(
            int sourceFormat, int blockFormat, int blockBytes)
        {
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            string blockHex = Convert.ToHexString(new byte[blockBytes]).ToLowerInvariant();
            string archiveHex = "4878004e00010203";
            string MakeYaml(bool includeSourceArchive)
            {
                string srcLine = includeSourceArchive ? $"  m_SourceTextureData: {archiveHex}\n" : "";
                return $@"Texture2D:
  m_Name: crunch_preunpacked
  m_Width: 8
  m_Height: 4
  m_TextureFormat: {blockFormat}
  m_SourceTextureFormat: {sourceFormat}
  m_SourceMipCount: 2
  m_MipCount: 2
  m_IsReadable: 0
{srcLine}  image data: {blockHex}
";
            }
            try
            {
                // Android standalone compact mode: uploads pre-unpacked blocks directly (no RGBA32
                // expansion, no Crunch RPC) and drops CPU blocks after GPU upload.
                ProjectInfo.IsDesktopPlayer = false;
                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsIosPlayer = false;
                Assert.True(ProjectInfo.IsStandalonePlayer);

                var mobileTex = new Texture2D(1, 1) { hideFlags = HideFlags.HideAndDontSave };
                try
                {
                    mobileTex.ReadSerialized(TestYaml.DocumentBody(MakeYaml(includeSourceArchive: false)), null);
                    Assert.Equal((TextureFormat)sourceFormat, mobileTex.format);
                    Assert.Equal(2, mobileTex.mipmapCount);
                    Assert.False(mobileTex.isReadable);
                    Assert.NotEqual(0UL, mobileTex.m_NativeHandle);
                    Assert.Equal(0L, mobileTex.RawBytes);
                }
                finally
                {
                    Object.DestroyImmediate(mobileTex);
                }

                // Editor compact mode: preserves m_SourceTextureData for GetRawTextureData() and
                // supports cloning pre-unpacked Crunch textures without requiring Crunch RPC.
                ProjectInfo.IsAndroidPlayer = false;
                Assert.False(ProjectInfo.IsStandalonePlayer);
                var editorTex = new Texture2D(1, 1) { hideFlags = HideFlags.HideAndDontSave };
                Texture2D clone = null;
                try
                {
                    editorTex.ReadSerialized(TestYaml.DocumentBody(MakeYaml(includeSourceArchive: true)), null);
                    Assert.Equal((TextureFormat)sourceFormat, editorTex.format);
                    Assert.Equal(2, editorTex.mipmapCount);
                    Assert.NotEqual(0UL, editorTex.m_NativeHandle);
                    Assert.Equal(Convert.FromHexString(archiveHex), editorTex.GetRawTextureData());
                    clone = Object.Instantiate(editorTex);
                    Assert.Equal((TextureFormat)sourceFormat, clone.format);
                    Assert.NotEqual(0UL, clone.m_NativeHandle);
                }
                finally
                {
                    if (clone != null) Object.DestroyImmediate(clone);
                    Object.DestroyImmediate(editorTex);
                }
            }
            finally
            {
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
            }
        }
    }
}

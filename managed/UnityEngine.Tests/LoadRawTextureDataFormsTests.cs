using System;
using System.Collections.Generic;
using Unity.Collections;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Texture2D.LoadRawTextureData's three forms as Unity 6000.0's own C# (Texture.cs) has them: the
    /// NativeArray form loads what the array form loads; empty input is logged by the array and
    /// pointer forms and thrown by the NativeArray form.
    /// </summary>
    public class LoadRawTextureDataFormsTests
    {
        sealed class Capture : ILogHandler
        {
            internal readonly List<(LogType Type, string Text, Object Context)> Logs = new List<(LogType, string, Object)>();
            public void LogException(Exception exception, Object context) { }
            public void LogFormat(LogType type, Object context, string format, params object[] args) =>
                Logs.Add((type, string.Format(System.Globalization.CultureInfo.InvariantCulture, format, args), context));
        }

        static readonly byte[] k_Pixels = { 0, 255, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 10, 20, 30, 40 };

        static Texture2D Texture() => new Texture2D(2, 2, TextureFormat.RGBA32, false);

        [Fact]
        public void TheNativeArrayFormLoadsWhatTheArrayFormLoads()
        {
            var expected = Texture();
            var actual = Texture();
            var array = new NativeArray<byte>(k_Pixels, Allocator.Temp);
            try
            {
                expected.LoadRawTextureData(k_Pixels);
                actual.LoadRawTextureData(array);
                Assert.Equal(expected.GetPixels32(), actual.GetPixels32());
                Assert.Equal(new Color32(10, 20, 30, 40), actual.GetPixels32()[3]);
            }
            finally
            {
                array.Dispose();
                Object.DestroyImmediate(expected);
                Object.DestroyImmediate(actual);
            }
        }

        [Fact]
        public void TheNativeArrayFormCountsElementSizes()
        {
            var texture = Texture();
            var words = new NativeArray<uint>(4, Allocator.Temp);
            try
            {
                for (int i = 0; i < 4; i++) words[i] = BitConverter.ToUInt32(k_Pixels, i * 4);
                texture.LoadRawTextureData(words);
                Assert.Equal(new Color32(10, 20, 30, 40), texture.GetPixels32()[3]);
                // Three words are 12 bytes, short of the 16 the level needs.
                var shortWords = new NativeArray<uint>(3, Allocator.Temp);
                try
                {
                    var error = Assert.Throws<UnityException>(() => texture.LoadRawTextureData(shortWords));
                    Assert.Equal("LoadRawTextureData: not enough data provided (will result in overread).", error.Message);
                }
                finally { shortWords.Dispose(); }
            }
            finally
            {
                words.Dispose();
                Object.DestroyImmediate(texture);
            }
        }

        [Fact]
        public void EmptyInputIsLoggedByTheArrayAndPointerFormsAndThrownByTheNativeArrayForm()
        {
            var texture = Texture();
            texture.LoadRawTextureData(k_Pixels);
            var logs = new Capture();
            var handler = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = logs;
            try
            {
                texture.LoadRawTextureData((byte[])null);
                texture.LoadRawTextureData(new byte[0]);
                texture.LoadRawTextureData(IntPtr.Zero, 16);
                Assert.Equal(3, logs.Logs.Count);
                foreach (var log in logs.Logs)
                {
                    Assert.Equal(LogType.Error, log.Type);
                    Assert.Equal("No texture data provided to LoadRawTextureData", log.Text);
                    Assert.Same(texture, log.Context);
                }
                var error = Assert.Throws<UnityException>(() => texture.LoadRawTextureData(default(NativeArray<byte>)));
                Assert.Equal("No texture data provided to LoadRawTextureData", error.Message);
                var empty = new NativeArray<byte>(0, Allocator.Temp);
                try { Assert.Throws<UnityException>(() => texture.LoadRawTextureData(empty)); }
                finally { empty.Dispose(); }
                // Nothing was loaded: the texels stay as they were.
                Assert.Equal(new Color32(10, 20, 30, 40), texture.GetPixels32()[3]);
            }
            finally
            {
                Debug.unityLogger.logHandler = handler;
                Object.DestroyImmediate(texture);
            }
        }

        [Theory]
        [InlineData(TextureFormat.RGBA32)]
        [InlineData(TextureFormat.ARGB32)]
        [InlineData(TextureFormat.BGRA32)]
        [InlineData(TextureFormat.RGB24)]
        [InlineData(TextureFormat.Alpha8)]
        [InlineData(TextureFormat.R8)]
        [InlineData(TextureFormat.RG16)]
        [InlineData(TextureFormat.RGBA4444)]
        [InlineData(TextureFormat.ARGB4444)]
        [InlineData(TextureFormat.RGB565)]
        public void BulkRawLoadAndGetRoundTripsAndMatchesPerTexelSemantics(TextureFormat format)
        {
            var tex = new Texture2D(3, 2, format, false);
            try
            {
                int texelBytes = Unbound.Runtime.Texture2DTexels.TexelBytes(format);
                var raw = new byte[3 * 2 * texelBytes];
                for (int i = 0; i < raw.Length; i++) raw[i] = (byte)((i * 37 + 11) & 0xFF);
                tex.LoadRawTextureData(raw);

                var expectedCells = new Color32[6];
                var bulkCells = new Color32[6];
                for (int i = 0; i < 6; i++)
                    expectedCells[i] = Unbound.Runtime.Texture2DTexels.DecodeCell(format, raw.AsSpan(i * texelBytes, texelBytes));
                Unbound.Runtime.Texture2DTexels.DecodeCells(format, raw, bulkCells);
                Assert.Equal(expectedCells, bulkCells);

                var expectedPixels32 = new Color32[6];
                for (int i = 0; i < 6; i++)
                    expectedPixels32[i] = Unbound.Runtime.Texture2DTexels.Pixel32(format, expectedCells[i]);
                Assert.Equal(expectedPixels32, tex.GetPixels32());

                var roundTrip = tex.GetRawTextureData();
                Assert.Equal(raw.Length, roundTrip.Length);
                var expectedRaw = new byte[raw.Length];
                for (int i = 0; i < 6; i++)
                    Unbound.Runtime.Texture2DTexels.EncodeCell(format, expectedCells[i], expectedRaw.AsSpan(i * texelBytes, texelBytes));
                Assert.Equal(expectedRaw, roundTrip);
                var bulkEncoded = new byte[raw.Length];
                Unbound.Runtime.Texture2DTexels.EncodeCells(format, expectedCells, bulkEncoded);
                Assert.Equal(expectedRaw, bulkEncoded);
            }
            finally
            {
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void MultiMipRgba32LoadAndGetPreservesAllLevels()
        {
            var tex = new Texture2D(4, 4, TextureFormat.RGBA32, true);
            try
            {
                // 4x4 (64B) + 2x2 (16B) + 1x1 (4B) = 84 bytes
                var raw = new byte[84];
                for (int i = 0; i < raw.Length; i++) raw[i] = (byte)((i * 19 + 5) & 0xFF);
                tex.LoadRawTextureData(raw);
                Assert.Equal(raw, tex.GetRawTextureData());
                Assert.Equal(new Color32(raw[0], raw[1], raw[2], raw[3]), tex.GetPixels32(0)[0]);
                Assert.Equal(new Color32(raw[64], raw[65], raw[66], raw[67]), tex.GetPixels32(1)[0]);
                Assert.Equal(new Color32(raw[80], raw[81], raw[82], raw[83]), tex.GetPixels32(2)[0]);
            }
            finally
            {
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void FromCapturedRgba32MatchesStandardLoadAndDoesNotAliasSource()
        {
            var source = new byte[3 * 2 * 4];
            for (int i = 0; i < source.Length; i++) source[i] = (byte)((i * 29 + 7) & 0xFF);
            var snapshot = (byte[])source.Clone();

            var reference = new Texture2D(3, 2, TextureFormat.RGBA32, false, true);
            Texture2D captured = null;
            try
            {
                reference.LoadRawTextureData(source);
                reference.Apply(false);

                captured = Texture2D.FromCapturedRgba32(3, 2, source);
                captured.Apply(false);

                // Mutate caller buffer afterwards to confirm ownership isolation.
                Array.Fill(source, (byte)0xEE);

                Assert.Equal(reference.width, captured.width);
                Assert.Equal(reference.height, captured.height);
                Assert.Equal(reference.format, captured.format);
                Assert.Equal(reference.graphicsFormat, captured.graphicsFormat);
                Assert.Equal(reference.mipmapCount, captured.mipmapCount);
                Assert.Equal(reference.isReadable, captured.isReadable);
                Assert.Equal(reference.ignoreMipmapLimit, captured.ignoreMipmapLimit);
                Assert.Equal(reference.updateCount, captured.updateCount);
                Assert.Equal(reference.GetPixels32(), captured.GetPixels32());
                Assert.Equal(snapshot, captured.GetRawTextureData());
            }
            finally
            {
                Object.DestroyImmediate(reference);
                if (captured != null) Object.DestroyImmediate(captured);
            }
        }

        [Fact]
        public void PixelFormatsDecodeRgba32HandlesExactOversizedAndShortBuffers()
        {
            var exact = new Color32[2];
            Unbound.Runtime.PixelFormats.Decode(TextureFormat.RGBA32, new byte[] { 1, 2, 3, 4, 5, 6, 7, 8 }, exact);
            Assert.Equal(new Color32(1, 2, 3, 4), exact[0]);
            Assert.Equal(new Color32(5, 6, 7, 8), exact[1]);

            var oversized = new Color32[2];
            Unbound.Runtime.PixelFormats.Decode(TextureFormat.RGBA32, new byte[] { 11, 22, 33, 44, 55, 66, 77, 88, 99, 100 }, oversized);
            Assert.Equal(new Color32(11, 22, 33, 44), oversized[0]);
            Assert.Equal(new Color32(55, 66, 77, 88), oversized[1]);

            var shortDst = new Color32[3];
            shortDst[2] = new Color32(9, 8, 7, 6);
            Unbound.Runtime.PixelFormats.Decode(TextureFormat.RGBA32, new byte[] { 1, 2, 3, 4, 5, 6, 7, 8, 99 }, shortDst);
            Assert.Equal(new Color32(1, 2, 3, 4), shortDst[0]);
            Assert.Equal(new Color32(5, 6, 7, 8), shortDst[1]);
            Assert.Equal(new Color32(9, 8, 7, 6), shortDst[2]);
        }
    }
}

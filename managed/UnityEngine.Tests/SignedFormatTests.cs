using System;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Tests;
using Xunit;
using Object = UnityEngine.Object;

namespace Unbound.Tests
{
    /// <summary>Tests for signed normalized (SNorm8/SNorm16) Texture2D texel storage, quantization,
    /// and Metal 6000.0 readback conversions (both measured and unmeasured release families).</summary>
    public class SignedFormatTests
    {
        static byte[] Floats(params float[] values)
        {
            var bytes = new byte[values.Length * 4];
            for (int i = 0; i < values.Length; i++) BitConverter.TryWriteBytes(new Span<byte>(bytes, i * 4, 4), values[i]);
            return bytes;
        }

        [Fact]
        public void MetalSNorm8ConversionsMatchMeasuredTables()
        {
            // SNorm8 -> UNorm8: negative clamps to 0, positive shifts left by 1 (127 -> 254).
            Assert.Equal((byte)0, Texture2DTexels.SNorm8ToUNorm8(-128));
            Assert.Equal((byte)0, Texture2DTexels.SNorm8ToUNorm8(-1));
            Assert.Equal((byte)0, Texture2DTexels.SNorm8ToUNorm8(0));
            Assert.Equal((byte)2, Texture2DTexels.SNorm8ToUNorm8(1));
            Assert.Equal((byte)64, Texture2DTexels.SNorm8ToUNorm8(32));
            Assert.Equal((byte)128, Texture2DTexels.SNorm8ToUNorm8(64));
            Assert.Equal((byte)190, Texture2DTexels.SNorm8ToUNorm8(95));
            Assert.Equal((byte)254, Texture2DTexels.SNorm8ToUNorm8(127));

            // SNorm8 -> UNorm16: replicate u8 byte into high and low bytes.
            Assert.Equal((ushort)0x0000, Texture2DTexels.SNorm8ToUNorm16(-127));
            Assert.Equal((ushort)0x0202, Texture2DTexels.SNorm8ToUNorm16(1));
            Assert.Equal((ushort)0x4040, Texture2DTexels.SNorm8ToUNorm16(32));
            Assert.Equal((ushort)0xFEFE, Texture2DTexels.SNorm8ToUNorm16(127));

            // SNorm8 -> SNorm16: bit-replicated magnitude, negated with +1 for negative values.
            Assert.Equal((short)-32766, Texture2DTexels.SNorm8ToSNorm16(-128));
            Assert.Equal((short)-32766, Texture2DTexels.SNorm8ToSNorm16(-127));
            Assert.Equal((short)-16834, Texture2DTexels.SNorm8ToSNorm16(-65));
            Assert.Equal((short)-16575, Texture2DTexels.SNorm8ToSNorm16(-64));
            Assert.Equal((short)-517, Texture2DTexels.SNorm8ToSNorm16(-2));
            Assert.Equal((short)-258, Texture2DTexels.SNorm8ToSNorm16(-1));
            Assert.Equal((short)0, Texture2DTexels.SNorm8ToSNorm16(0));
            Assert.Equal((short)259, Texture2DTexels.SNorm8ToSNorm16(1));
            Assert.Equal((short)775, Texture2DTexels.SNorm8ToSNorm16(3));
            Assert.Equal((short)8288, Texture2DTexels.SNorm8ToSNorm16(32));
            Assert.Equal((short)16576, Texture2DTexels.SNorm8ToSNorm16(64));
            Assert.Equal((short)32767, Texture2DTexels.SNorm8ToSNorm16(127));
        }

        [Fact]
        public void MetalSNorm16ConversionsMatchMeasuredTables()
        {
            // SNorm16 -> UNorm8: rounds rather than truncates.
            Assert.Equal((byte)0, Texture2DTexels.SNorm16ToUNorm8(-32768));
            Assert.Equal((byte)0, Texture2DTexels.SNorm16ToUNorm8(64));
            Assert.Equal((byte)1, Texture2DTexels.SNorm16ToUNorm8(65));
            Assert.Equal((byte)1, Texture2DTexels.SNorm16ToUNorm8(192));
            Assert.Equal((byte)2, Texture2DTexels.SNorm16ToUNorm8(193));
            Assert.Equal((byte)127, Texture2DTexels.SNorm16ToUNorm8(16383));
            Assert.Equal((byte)128, Texture2DTexels.SNorm16ToUNorm8(16384));
            Assert.Equal((byte)254, Texture2DTexels.SNorm16ToUNorm8(32702));
            Assert.Equal((byte)255, Texture2DTexels.SNorm16ToUNorm8(32703));
            Assert.Equal((byte)255, Texture2DTexels.SNorm16ToUNorm8(32767));

            // SNorm16 -> UNorm16: shift left by 1 (32767 -> 0xFFFE).
            Assert.Equal((ushort)0x0000, Texture2DTexels.SNorm16ToUNorm16(-1));
            Assert.Equal((ushort)0x0002, Texture2DTexels.SNorm16ToUNorm16(1));
            Assert.Equal((ushort)0x8000, Texture2DTexels.SNorm16ToUNorm16(16384));
            Assert.Equal((ushort)0xFFFE, Texture2DTexels.SNorm16ToUNorm16(32767));

            // SNorm16 -> SNorm8: symmetric nearest rounding.
            Assert.Equal((sbyte)-127, Texture2DTexels.SNorm16ToSNorm8(-32768));
            Assert.Equal((sbyte)-64, Texture2DTexels.SNorm16ToSNorm8(-16384));
            Assert.Equal((sbyte)-1, Texture2DTexels.SNorm16ToSNorm8(-130));
            Assert.Equal((sbyte)0, Texture2DTexels.SNorm16ToSNorm8(-129));
            Assert.Equal((sbyte)0, Texture2DTexels.SNorm16ToSNorm8(129));
            Assert.Equal((sbyte)1, Texture2DTexels.SNorm16ToSNorm8(130));
            Assert.Equal((sbyte)63, Texture2DTexels.SNorm16ToSNorm8(16383));
            Assert.Equal((sbyte)64, Texture2DTexels.SNorm16ToSNorm8(16384));
            Assert.Equal((sbyte)127, Texture2DTexels.SNorm16ToSNorm8(32767));
        }

        [Fact]
        public void SignedTexture2DTexelsRoundTripAndPreserveMinRaw()
        {
            using var _ = TestRelease.Pin("6000.0.71f1");
            // SetPixel rounding midpoints including -0.5 -> 0 and -1.5 -> -2 (6000.0 measured).
            var t8 = new Texture2D(6, 1, TextureFormat.RGBA32_SIGNED, false, true);
            var t16 = new Texture2D(6, 1, TextureFormat.RGBA64_SIGNED, false, true);
            try
            {
                float[] mids8 = { -1.5f / 127f, -0.5f / 127f, 0.5f / 127f, 1.5f / 127f, -1.5f, 1.5f };
                float[] mids16 = { -1.5f / 32767f, -0.5f / 32767f, 0.5f / 32767f, 1.5f / 32767f, -1.5f, 1.5f };
                sbyte[] expected8 = { -2, 0, 1, 2, -127, 127 };
                short[] expected16 = { -2, 0, 1, 2, -32767, 32767 };
                for (int i = 0; i < mids8.Length; i++)
                {
                    t8.SetPixel(i, 0, new Color(mids8[i], 0.25f, -0.5f, 1f));
                    t16.SetPixel(i, 0, new Color(mids16[i], 0.25f, -0.5f, 1f));
                }
                var raw8 = t8.GetRawTextureData();
                var raw16 = t16.GetRawTextureData();
                for (int i = 0; i < mids8.Length; i++)
                {
                    Assert.Equal(expected8[i], (sbyte)raw8[i * 4]);
                    Assert.Equal(expected16[i], BitConverter.ToInt16(raw16, i * 8));
                }

                // LoadRawTextureData with raw -128 / -32768 preserves unclamped GetPixel values.
                t8.LoadRawTextureData(new byte[] { 0x80, 0x81, 0x20, 0x7F, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0 });
                var px8 = t8.GetPixel(0, 0);
                Assert.Equal(-128 / 127f, px8.r);
                Assert.Equal(-1f, px8.g);
                Assert.Equal(32 / 127f, px8.b);
                Assert.Equal(1f, px8.a);
                var px32_8 = t8.GetPixels32()[0];
                Assert.Equal(new Color32(0, 0, 64, 254), px32_8);

                var min16 = new byte[6 * 8];
                BitConverter.TryWriteBytes(min16.AsSpan(0, 2), short.MinValue);
                BitConverter.TryWriteBytes(min16.AsSpan(2, 2), (short)-32767);
                BitConverter.TryWriteBytes(min16.AsSpan(4, 2), (short)8192);
                BitConverter.TryWriteBytes(min16.AsSpan(6, 2), (short)32767);
                t16.LoadRawTextureData(min16);
                var px16 = t16.GetPixel(0, 0);
                Assert.Equal(-32768 / 32767f, px16.r);
                Assert.Equal(-1f, px16.g);
                Assert.Equal(8192 / 32767f, px16.b);
                Assert.Equal(1f, px16.a);
                var px32_16 = t16.GetPixels32()[0];
                Assert.Equal(new Color32(0, 0, 64, 255), px32_16);

                // SetPixels(Color[]) preserves negative values on signed formats (unlike SetPixels32).
                var colors = new[]
                {
                    new Color(-1f, -0.5f, -0.25f, 0.5f),
                    new Color(-0.75f, 0f, 0.25f, 1f),
                    new Color(0f, 0f, 0f, 0f),
                    new Color(0f, 0f, 0f, 0f),
                    new Color(0f, 0f, 0f, 0f),
                    new Color(0f, 0f, 0f, 0f),
                };
                t8.SetPixels(colors);
                var sp8 = t8.GetRawTextureData();
                Assert.Equal((sbyte)-127, (sbyte)sp8[0]);
                Assert.Equal((sbyte)-64, (sbyte)sp8[1]);
                Assert.Equal((sbyte)-32, (sbyte)sp8[2]);
                Assert.Equal((sbyte)64, (sbyte)sp8[3]);
                Assert.Equal((sbyte)-95, (sbyte)sp8[4]);

                t16.SetPixels(colors);
                var sp16 = t16.GetRawTextureData();
                Assert.Equal((short)-32767, BitConverter.ToInt16(sp16, 0));
                Assert.Equal((short)-16384, BitConverter.ToInt16(sp16, 2));
                Assert.Equal((short)-8192, BitConverter.ToInt16(sp16, 4));
                Assert.Equal((short)16384, BitConverter.ToInt16(sp16, 6));
                Assert.Equal((short)-24575, BitConverter.ToInt16(sp16, 8));
            }
            finally
            {
                Object.DestroyImmediate(t8);
                Object.DestroyImmediate(t16);
            }
        }

        [Fact]
        public void AsyncReadbackEncodesSNorm8AndSNorm16WithMetalRules()
        {
            var floats8 = Floats(32 / 127f, 64 / 127f, 95 / 127f, 127 / 127f);
            var rgba32 = ReadbackFormat.Of(GraphicsFormat.R8G8B8A8_UNorm);
            var rgba64 = ReadbackFormat.Of(GraphicsFormat.R16G16B16A16_UNorm);
            var rgbaS8 = ReadbackFormat.Of(GraphicsFormat.R8G8B8A8_SNorm);
            var rgbaS16 = ReadbackFormat.Of(GraphicsFormat.R16G16B16A16_SNorm);
            Assert.NotNull(rgbaS8);

            // Metal 6000.0 SNorm8 -> UNorm8 shifts left by 1 (127 -> 254).
            Assert.Equal(new byte[] { 64, 128, 190, 254 }, rgba32.Encode(floats8, 1, true, metalSignedBits: 8));
            // Without metalSignedBits (unmeasured / non-Metal), rounding maps 64/127 -> 129, 127/127 -> 255.
            Assert.Equal(new byte[] { 64, 129, 191, 255 }, rgba32.Encode(floats8, 1, true, metalSignedBits: 0));
            // Metal SNorm8 -> UNorm16 replicates u8 byte.
            var u16From8 = rgba64.Encode(floats8, 1, true, metalSignedBits: 8);
            Assert.Equal((ushort)0x4040, BitConverter.ToUInt16(u16From8, 0));
            Assert.Equal((ushort)0xFEFE, BitConverter.ToUInt16(u16From8, 6));
            // Metal SNorm8 -> SNorm8 preserves signed integers.
            Assert.Equal(new byte[] { 32, 64, 95, 127 }, rgbaS8.Encode(floats8, 1, true, metalSignedBits: 8));
            // Metal SNorm8 -> SNorm16 uses exact bit-replication formula.
            var s16From8 = rgbaS16.Encode(Floats(-1f, 32 / 127f, 64 / 127f, 1f), 1, true, metalSignedBits: 8);
            Assert.Equal((short)-32766, BitConverter.ToInt16(s16From8, 0));
            Assert.Equal((short)8288, BitConverter.ToInt16(s16From8, 2));
            Assert.Equal((short)16576, BitConverter.ToInt16(s16From8, 4));
            Assert.Equal((short)32767, BitConverter.ToInt16(s16From8, 6));

            // Metal SNorm16 -> UNorm8 rounds, SNorm16 -> UNorm16 shifts left by 1, SNorm16 -> SNorm8 rounds.
            var floats16 = Floats(65 / 32767f, 16384 / 32767f, 32702 / 32767f, 32767 / 32767f);
            Assert.Equal(new byte[] { 1, 128, 254, 255 }, rgba32.Encode(floats16, 1, true, metalSignedBits: 16));
            var u16From16 = rgba64.Encode(floats16, 1, true, metalSignedBits: 16);
            Assert.Equal((ushort)130, BitConverter.ToUInt16(u16From16, 0));
            Assert.Equal((ushort)0x8000, BitConverter.ToUInt16(u16From16, 2));
            Assert.Equal((ushort)0xFFFE, BitConverter.ToUInt16(u16From16, 6));
            Assert.Equal(new byte[] { 0, 64, 127, 127 }, rgbaS8.Encode(floats16, 1, true, metalSignedBits: 16));
        }

        [Fact]
        public void SetPixels32OnSignedFormatsIsCompatGated()
        {
            var c32 = new[] { new Color32(0, 1, 2, 3), new Color32(127, 128, 254, 255) };
            using (TestRelease.Pin("6000.0.71f1"))
            {
                var t8 = new Texture2D(2, 1, TextureFormat.RGBA32_SIGNED, false, true);
                var t16 = new Texture2D(2, 1, TextureFormat.RGBA64_SIGNED, false, true);
                try
                {
                    t8.SetPixels32(c32);
                    Assert.Equal("000001013F407F7F", Convert.ToHexString(t8.GetRawTextureData()));
                    t16.SetPixels32(c32);
                    Assert.Equal("0000800000018101803F0040007FFF7F", Convert.ToHexString(t16.GetRawTextureData()));
                }
                finally
                {
                    Object.DestroyImmediate(t8);
                    Object.DestroyImmediate(t16);
                }
            }

            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                // On unmeasured releases, signed CPU conversions fall back to standard rules:
                // SetPixels32 uses Color quantization, QuantizeSNorm rounds -0.5 away from zero
                // (-1), and GetPixels32 maps 127/127 -> 255 rather than 254.
                var t8 = new Texture2D(2, 1, TextureFormat.RGBA32_SIGNED, false, true);
                try
                {
                    t8.SetPixels32(c32);
                    Assert.Equal((sbyte)64, (sbyte)t8.GetRawTextureData()[5]);
                    Assert.Equal((sbyte)127, (sbyte)t8.GetRawTextureData()[7]);

                    t8.SetPixel(0, 0, new Color(-0.5f / 127f, 0.5f / 127f, -1f, 1f));
                    var raw = t8.GetRawTextureData();
                    Assert.Equal((sbyte)-1, (sbyte)raw[0]);
                    Assert.Equal((sbyte)1, (sbyte)raw[1]);
                    Assert.Equal((sbyte)-127, (sbyte)raw[2]);
                    Assert.Equal((sbyte)127, (sbyte)raw[3]);
                    var p32 = t8.GetPixels32()[0];
                    Assert.Equal(new Color32(0, 2, 0, 255), p32);
                }
                finally { Object.DestroyImmediate(t8); }
            }
        }
    }
}

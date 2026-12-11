using System;
using System.Runtime.InteropServices;
using UnityEngine;
using UnityEngine.Experimental.Rendering;

namespace Unbound.Runtime
{
    /// <summary>
    /// A Texture2D's texels per format: the stored bytes, the CPU cell Unbound keeps for them, and
    /// what each pixel reader returns (tests/projects/texturepixels, Unity 6000.0.71f1).
    ///
    /// Byte formats keep a Color32 cell holding each channel as the GPU samples it: R8 (r, 0, 0, 255),
    /// RG16 (r, g, 0, 255), Alpha8 (255, 255, 255, a), RGB24 alpha 255, a 4-bit channel n as 17 n,
    /// RGB565's 5- and 6-bit channels widened by repeating their top bits. The normalized 16-bit
    /// formats (R16, RG32, RGBA64) and the float formats keep a Color cell (16-bit channels:
    /// n / 65535 in single precision, exact for every n; channels the format lacks 1).
    /// RG32 and RGBA64 as measured in tests/projects/textureformats (GetPixel (r, g, 1, 1) and
    /// round-half-up quantization, the raw data their 16-bit values); their GetPixels32 bytes are
    /// unmeasured (each channel's nearest byte, missing ones 255).
    ///
    /// Readers, for a stored 8-bit channel b:
    /// <list type="bullet">
    /// <item><c>GetPixels32</c>: R8 (r, 255, 255, 255), RG16 (r, g, 255, 255), Alpha8 (0, 0, 0, a),
    /// R16 round(n / 257) in r, g and b with alpha 255, 4-bit 17 n, RGB565 the widened bits.</item>
    /// <item><c>GetPixels</c>: b × (1 / 255) of those bytes; Alpha8 (1, 1, 1, a / 255); RGB565 n × (1 / 31)
    /// and n × (1 / 63); R16 (n × (1 / 65535), 1, 1, 1).</item>
    /// <item><c>GetPixel</c>: b / 255 of the <c>GetPixels32</c> bytes; R16 (n / 65535, 1, 1, 1); the
    /// 4-bit formats and RGB565 read as <c>GetPixels</c> does.</item>
    /// </list>
    /// </summary>
    internal static class Texture2DTexels
    {
        /// <summary>Formats whose CPU cells are floats.</summary>
        internal static bool FloatStored(TextureFormat format) =>
            GraphicsFormatUtility.IsHDRFormat(format) || Norm16(format) || SignedNorm(format);

        /// <summary>The normalized 16-bit formats.</summary>
        internal static bool Norm16(TextureFormat format) => format is TextureFormat.R16 or TextureFormat.RG32 or TextureFormat.RGBA64;

        /// <summary>The signed normalized 8-bit formats.</summary>
        internal static bool SignedNorm8(TextureFormat format) =>
            format is TextureFormat.R8_SIGNED or TextureFormat.RG16_SIGNED or TextureFormat.RGB24_SIGNED or TextureFormat.RGBA32_SIGNED;

        /// <summary>The signed normalized 16-bit formats.</summary>
        internal static bool SignedNorm16(TextureFormat format) =>
            format is TextureFormat.R16_SIGNED or TextureFormat.RG32_SIGNED or TextureFormat.RGB48_SIGNED or TextureFormat.RGBA64_SIGNED;

        /// <summary>The signed normalized 8- and 16-bit formats.</summary>
        internal static bool SignedNorm(TextureFormat format) => SignedNorm8(format) || SignedNorm16(format);

        /// <summary>Normalized integer formats stored in float CPU cells (UNorm16 and SNorm8/SNorm16).</summary>
        internal static bool NormFloatStored(TextureFormat format) => Norm16(format) || SignedNorm(format);

        /// <summary>Channels of a normalized 16-bit format (0 for other formats).</summary>
        static int Norm16Channels(TextureFormat format) => format switch
        {
            TextureFormat.R16 => 1,
            TextureFormat.RG32 => 2,
            TextureFormat.RGBA64 => 4,
            _ => 0,
        };

        /// <summary>Channels of a signed normalized format (0 for other formats).</summary>
        internal static int SignedNormChannels(TextureFormat format) => format switch
        {
            TextureFormat.R8_SIGNED or TextureFormat.R16_SIGNED => 1,
            TextureFormat.RG16_SIGNED or TextureFormat.RG32_SIGNED => 2,
            TextureFormat.RGB24_SIGNED or TextureFormat.RGB48_SIGNED => 3,
            TextureFormat.RGBA32_SIGNED or TextureFormat.RGBA64_SIGNED => 4,
            _ => 0,
        };

        static bool Packed16(TextureFormat format) => format is TextureFormat.RGBA4444 or TextureFormat.ARGB4444 or TextureFormat.RGB565;

        /// <summary>Bytes of one texel, or 0 for formats whose texels Unbound does not store.</summary>
        internal static int TexelBytes(TextureFormat format) =>
            Norm16(format) ? 2 * Norm16Channels(format)
            : SignedNorm8(format) ? SignedNormChannels(format)
            : SignedNorm16(format) ? 2 * SignedNormChannels(format)
            : format is TextureFormat.RG16 || Packed16(format) ? 2 : PixelFormats.Size(format, 1, 1);

        /// <summary>Bytes of a level, or 0 for formats whose texels Unbound does not store.</summary>
        internal static int Size(TextureFormat format, int width, int height) => TexelBytes(format) * width * height;

        /// <summary>Whether Unbound decodes and encodes the format's texels itself.</summary>
        internal static bool Coded(TextureFormat format) => format switch
        {
            TextureFormat.RGBA32 or TextureFormat.ARGB32 or TextureFormat.BGRA32 or TextureFormat.RGB24 or TextureFormat.Alpha8
                or TextureFormat.R8 or TextureFormat.RG16 or TextureFormat.R16 or TextureFormat.RG32 or TextureFormat.RGBA64
                or TextureFormat.R8_SIGNED or TextureFormat.RG16_SIGNED or TextureFormat.RGB24_SIGNED or TextureFormat.RGBA32_SIGNED
                or TextureFormat.R16_SIGNED or TextureFormat.RG32_SIGNED or TextureFormat.RGB48_SIGNED or TextureFormat.RGBA64_SIGNED
                or TextureFormat.RGBA4444 or TextureFormat.ARGB4444 or TextureFormat.RGB565 => true,
            _ => FloatStored(format) && PixelFormats.Size(format, 1, 1) > 0,
        };

        static byte Nibble17(byte b) => (byte)((b + 8) / 17 * 17);
        static byte Widen5(int n) => (byte)((n << 3) | (n >> 2));
        static byte Widen6(int n) => (byte)((n << 2) | (n >> 4));
        static int Quantize(float v, int max) => (int)Math.Floor(Mathf.Clamp01(v) * max + 0.5f);
        static int Norm16Of(float v) => (int)Math.Round(Mathf.Clamp01(v) * 65535.0);

        /// <summary>Quantizes a float in [-1, 1] to a signed normalized integer in [-max, max].
        /// On the measured 6000.0 release family (`Compat.DeviceTextureReadback`), ties round away
        /// from zero except -0.5 -> 0 (matches Unity 6000.0.71f1 macOS Metal Editor Texture2D.SetPixel
        /// on *_SIGNED formats); unmeasured release families use symmetric round-half-away-from-zero.</summary>
        internal static int QuantizeSNorm(float v, int max)
        {
            if (float.IsNaN(v)) return 0;
            float clamped = Math.Clamp(v, -1f, 1f);
            float scaled = clamped * max;
            if (!Compat.DeviceTextureReadback)
                return (int)Math.Round(scaled, MidpointRounding.AwayFromZero);
            if (scaled >= 0f) return (int)MathF.Floor(scaled + 0.5f);
            float neg = -scaled;
            int q = neg <= 0.5f ? 0 : (int)MathF.Floor(neg + 0.5f);
            return -q;
        }

        /// <summary>Decodes an encoded signed 8-bit normalized integer from a float CPU cell,
        /// preserving raw -128 (loaded via LoadRawTextureData) without clamping.</summary>
        internal static sbyte SNorm8FromCell(float v)
        {
            if (float.IsNaN(v)) return 0;
            int q = (int)Math.Round(v * 127.0, MidpointRounding.AwayFromZero);
            return (sbyte)Math.Clamp(q, sbyte.MinValue, sbyte.MaxValue);
        }

        /// <summary>Decodes an encoded signed 16-bit normalized integer from a float CPU cell,
        /// preserving raw -32768 (loaded via LoadRawTextureData) without clamping.</summary>
        internal static short SNorm16FromCell(float v)
        {
            if (float.IsNaN(v)) return 0;
            int q = (int)Math.Round(v * 32767.0, MidpointRounding.AwayFromZero);
            return (short)Math.Clamp(q, short.MinValue, short.MaxValue);
        }

        /// <summary>Exact Metal 6000.0 SNorm8 to UNorm8 conversion: negative values clamp to 0 and
        /// positive values shift left by 1 (127 -> 254).</summary>
        internal static byte SNorm8ToUNorm8(int s) => s <= 0 ? (byte)0 : (byte)(s << 1);

        /// <summary>Exact Metal 6000.0 SNorm8 to UNorm16 conversion: shifts left by 1 into an 8-bit
        /// value and replicates it into both bytes (127 -> 0xFEFE).</summary>
        internal static ushort SNorm8ToUNorm16(int s)
        {
            int u8 = SNorm8ToUNorm8(s);
            return (ushort)((u8 << 8) | u8);
        }

        /// <summary>Exact Metal 6000.0 SNorm8 to SNorm16 conversion: bit-replicates magnitude
        /// (|s| << 8) | (|s| << 1) | |s|, negating with +1 for negative values (-127 -> -32766).</summary>
        internal static short SNorm8ToSNorm16(int s)
        {
            s = Math.Clamp(s, -127, 127);
            if (s == 0) return 0;
            int a = Math.Abs(s);
            int mag = (a << 8) | (a << 1) | a;
            return (short)(s > 0 ? mag : 1 - mag);
        }

        /// <summary>Exact Metal 6000.0 SNorm16 to UNorm8 conversion: negative values clamp to 0 and
        /// positive values round to nearest 8-bit value ((s * 255 + 16383) / 32767).</summary>
        internal static byte SNorm16ToUNorm8(int s) => s <= 0 ? (byte)0 : (byte)((Math.Min(s, 32767) * 255 + 16383) / 32767);

        /// <summary>Exact Metal 6000.0 SNorm16 to UNorm16 conversion: negative values clamp to 0
        /// and positive values shift left by 1 (32767 -> 0xFFFE).</summary>
        internal static ushort SNorm16ToUNorm16(int s) => s <= 0 ? (ushort)0 : (ushort)(Math.Min(s, 32767) << 1);

        /// <summary>Exact Metal 6000.0 SNorm16 to SNorm8 conversion: symmetric nearest rounding
        /// across [-32767, 32767] -> [-127, 127].</summary>
        internal static sbyte SNorm16ToSNorm8(int s)
        {
            s = Math.Clamp(s, -32767, 32767);
            int a = Math.Abs(s);
            int mag = (a * 127 + 16383) / 32767;
            return (sbyte)(s >= 0 ? mag : -mag);
        }

        /// <summary>The 16-bit cell of a color's nearest steps (channels the format lacks 1).</summary>
        static Color Norm16Cell(TextureFormat format, Color c)
        {
            var cell = new Color(1f, 1f, 1f, 1f);
            for (int k = 0; k < Norm16Channels(format); k++) cell[k] = Quantize(c[k], 65535) / 65535f;
            return cell;
        }

        /// <summary>The signed normalized float cell of a color's nearest steps (missing channels 1).</summary>
        static Color SignedNormCell(TextureFormat format, Color c)
        {
            var cell = new Color(1f, 1f, 1f, 1f);
            int max = SignedNorm8(format) ? 127 : 32767;
            float inv = 1f / max;
            for (int k = 0; k < SignedNormChannels(format); k++) cell[k] = QuantizeSNorm(c[k], max) / (float)max;
            _ = inv;
            return cell;
        }

        /// <summary>The cell a byte-channel color becomes (channels the format lacks dropped, fewer
        /// bits rounded to the nearest value).</summary>
        internal static Color32 Canonical(TextureFormat format, Color32 c)
        {
            switch (format)
            {
                case TextureFormat.RGB24: c.a = 255; break;
                case TextureFormat.Alpha8: c.r = c.g = c.b = 255; break;
                case TextureFormat.R8: c.g = c.b = 0; c.a = 255; break;
                case TextureFormat.RG16: c.b = 0; c.a = 255; break;
                case TextureFormat.RGBA4444:
                case TextureFormat.ARGB4444:
                    c = new Color32(Nibble17(c.r), Nibble17(c.g), Nibble17(c.b), Nibble17(c.a));
                    break;
                case TextureFormat.RGB565:
                    c = new Color32(Widen5((c.r * 31 + 127) / 255), Widen6((c.g * 63 + 127) / 255), Widen5((c.b * 31 + 127) / 255), 255);
                    break;
            }
            return c;
        }

        /// <summary>The cell a set color becomes; a byte half way between two values rounds upward.</summary>
        internal static Color32 Quantize(TextureFormat format, Color c)
        {
            switch (format)
            {
                case TextureFormat.RGBA4444:
                case TextureFormat.ARGB4444:
                    return new Color32((byte)(17 * Quantize(c.r, 15)), (byte)(17 * Quantize(c.g, 15)), (byte)(17 * Quantize(c.b, 15)), (byte)(17 * Quantize(c.a, 15)));
                case TextureFormat.RGB565:
                    return new Color32(Widen5(Quantize(c.r, 31)), Widen6(Quantize(c.g, 63)), Widen5(Quantize(c.b, 31)), 255);
            }
            return Canonical(format, new Color32((byte)Quantize(c.r, 255), (byte)Quantize(c.g, 255), (byte)Quantize(c.b, 255), (byte)Quantize(c.a, 255)));
        }

        /// <summary>The float cell a set color becomes (16-bit and signed normalized channels: the nearest value).</summary>
        internal static Color QuantizeFloat(TextureFormat format, Color c) =>
            Norm16(format) ? Norm16Cell(format, c)
            : SignedNorm(format) ? SignedNormCell(format, c)
            : PixelFormats.QuantizeFloat(format, c);

        /// <summary>The signed normalized float cell written by <c>SetPixels32</c> (measured on
        /// Unity 6000.0.71f1 macOS Metal Editor: SNorm8 stores <c>b &gt;&gt; 1</c>; SNorm16 stores
        /// <c>b &lt;&lt; 7</c> for RGB and <c>(b * 257) &gt;&gt; 1</c> for A).</summary>
        internal static Color SignedNormCellFromByte(TextureFormat format, Color32 c)
        {
            var cell = new Color(1f, 1f, 1f, 1f);
            int ch = SignedNormChannels(format);
            if (SignedNorm8(format))
            {
                if (ch > 0) cell.r = (c.r >> 1) / 127f;
                if (ch > 1) cell.g = (c.g >> 1) / 127f;
                if (ch > 2) cell.b = (c.b >> 1) / 127f;
                if (ch > 3) cell.a = (c.a >> 1) / 127f;
            }
            else if (SignedNorm16(format))
            {
                if (ch > 0) cell.r = (c.r << 7) / 32767f;
                if (ch > 1) cell.g = (c.g << 7) / 32767f;
                if (ch > 2) cell.b = (c.b << 7) / 32767f;
                if (ch > 3) cell.a = ((c.a * 257) >> 1) / 32767f;
            }
            return cell;
        }

        internal static Color32 DecodeCell(TextureFormat format, ReadOnlySpan<byte> t)
        {
            switch (format)
            {
                case TextureFormat.RGBA32: return new Color32(t[0], t[1], t[2], t[3]);
                case TextureFormat.ARGB32: return new Color32(t[1], t[2], t[3], t[0]);
                case TextureFormat.BGRA32: return new Color32(t[2], t[1], t[0], t[3]);
                case TextureFormat.RGB24: return new Color32(t[0], t[1], t[2], 255);
                case TextureFormat.Alpha8: return new Color32(255, 255, 255, t[0]);
                case TextureFormat.R8: return new Color32(t[0], 0, 0, 255);
                case TextureFormat.RG16: return new Color32(t[0], t[1], 0, 255);
            }
            int v = t[0] | t[1] << 8;
            return format switch
            {
                TextureFormat.RGBA4444 => new Color32((byte)(17 * (v >> 12)), (byte)(17 * ((v >> 8) & 15)), (byte)(17 * ((v >> 4) & 15)), (byte)(17 * (v & 15))),
                TextureFormat.ARGB4444 => new Color32((byte)(17 * ((v >> 8) & 15)), (byte)(17 * ((v >> 4) & 15)), (byte)(17 * (v & 15)), (byte)(17 * (v >> 12))),
                TextureFormat.RGB565 => new Color32(Widen5(v >> 11), Widen6((v >> 5) & 63), Widen5(v & 31), 255),
                _ => throw new UnityException($"Unbound: Texture2D texels in {format} are not supported."),
            };
        }

        internal static void EncodeCell(TextureFormat format, Color32 c, Span<byte> t)
        {
            switch (format)
            {
                case TextureFormat.RGBA32: t[0] = c.r; t[1] = c.g; t[2] = c.b; t[3] = c.a; return;
                case TextureFormat.ARGB32: t[0] = c.a; t[1] = c.r; t[2] = c.g; t[3] = c.b; return;
                case TextureFormat.BGRA32: t[0] = c.b; t[1] = c.g; t[2] = c.r; t[3] = c.a; return;
                case TextureFormat.RGB24: t[0] = c.r; t[1] = c.g; t[2] = c.b; return;
                case TextureFormat.Alpha8: t[0] = c.a; return;
                case TextureFormat.R8: t[0] = c.r; return;
                case TextureFormat.RG16: t[0] = c.r; t[1] = c.g; return;
            }
            int v = format switch
            {
                TextureFormat.RGBA4444 => (c.r / 17) << 12 | (c.g / 17) << 8 | (c.b / 17) << 4 | c.a / 17,
                TextureFormat.ARGB4444 => (c.a / 17) << 12 | (c.r / 17) << 8 | (c.g / 17) << 4 | c.b / 17,
                TextureFormat.RGB565 => (c.r >> 3) << 11 | (c.g >> 2) << 5 | c.b >> 3,
                _ => throw new UnityException($"Unbound: Texture2D texels in {format} are not supported."),
            };
            t[0] = (byte)v;
            t[1] = (byte)(v >> 8);
        }

        /// <summary>Decodes a contiguous span of byte-format texels into <see cref="Color32"/> cells.</summary>
        internal static void DecodeCells(TextureFormat format, ReadOnlySpan<byte> data, Span<Color32> into)
        {
            int count = into.Length;
            if (count == 0) return;
            switch (format)
            {
                case TextureFormat.RGBA32:
                    data.Slice(0, count * 4).CopyTo(MemoryMarshal.AsBytes(into));
                    return;
                case TextureFormat.ARGB32:
                    for (int i = 0, o = 0; i < count; i++, o += 4)
                        into[i] = new Color32(data[o + 1], data[o + 2], data[o + 3], data[o]);
                    return;
                case TextureFormat.BGRA32:
                    for (int i = 0, o = 0; i < count; i++, o += 4)
                        into[i] = new Color32(data[o + 2], data[o + 1], data[o], data[o + 3]);
                    return;
                case TextureFormat.RGB24:
                    for (int i = 0, o = 0; i < count; i++, o += 3)
                        into[i] = new Color32(data[o], data[o + 1], data[o + 2], 255);
                    return;
                case TextureFormat.Alpha8:
                    for (int i = 0; i < count; i++)
                        into[i] = new Color32(255, 255, 255, data[i]);
                    return;
                case TextureFormat.R8:
                    for (int i = 0; i < count; i++)
                        into[i] = new Color32(data[i], 0, 0, 255);
                    return;
                case TextureFormat.RG16:
                    for (int i = 0, o = 0; i < count; i++, o += 2)
                        into[i] = new Color32(data[o], data[o + 1], 0, 255);
                    return;
            }
            int n = TexelBytes(format);
            for (int i = 0; i < count; i++)
                into[i] = DecodeCell(format, data.Slice(i * n, n));
        }

        /// <summary>Encodes a contiguous span of <see cref="Color32"/> cells into raw byte-format texels.</summary>
        internal static void EncodeCells(TextureFormat format, ReadOnlySpan<Color32> pixels, Span<byte> into)
        {
            int count = pixels.Length;
            if (count == 0) return;
            switch (format)
            {
                case TextureFormat.RGBA32:
                    MemoryMarshal.AsBytes(pixels).CopyTo(into);
                    return;
                case TextureFormat.ARGB32:
                    for (int i = 0, o = 0; i < count; i++, o += 4)
                    {
                        var c = pixels[i];
                        into[o] = c.a; into[o + 1] = c.r; into[o + 2] = c.g; into[o + 3] = c.b;
                    }
                    return;
                case TextureFormat.BGRA32:
                    for (int i = 0, o = 0; i < count; i++, o += 4)
                    {
                        var c = pixels[i];
                        into[o] = c.b; into[o + 1] = c.g; into[o + 2] = c.r; into[o + 3] = c.a;
                    }
                    return;
                case TextureFormat.RGB24:
                    for (int i = 0, o = 0; i < count; i++, o += 3)
                    {
                        var c = pixels[i];
                        into[o] = c.r; into[o + 1] = c.g; into[o + 2] = c.b;
                    }
                    return;
                case TextureFormat.Alpha8:
                    for (int i = 0; i < count; i++) into[i] = pixels[i].a;
                    return;
                case TextureFormat.R8:
                    for (int i = 0; i < count; i++) into[i] = pixels[i].r;
                    return;
                case TextureFormat.RG16:
                    for (int i = 0, o = 0; i < count; i++, o += 2)
                    {
                        var c = pixels[i];
                        into[o] = c.r; into[o + 1] = c.g;
                    }
                    return;
            }
            int n = TexelBytes(format);
            for (int i = 0; i < count; i++)
                EncodeCell(format, pixels[i], into.Slice(i * n, n));
        }

        internal static Color DecodeFloatCell(TextureFormat format, ReadOnlySpan<byte> t)
        {
            if (Norm16(format))
            {
                var cell = new Color(1f, 1f, 1f, 1f);
                for (int k = 0; k < Norm16Channels(format); k++) cell[k] = (t[2 * k] | t[2 * k + 1] << 8) / 65535f;
                return cell;
            }
            if (SignedNorm8(format))
            {
                var cell = new Color(1f, 1f, 1f, 1f);
                for (int k = 0; k < SignedNormChannels(format); k++) cell[k] = (sbyte)t[k] / 127f;
                return cell;
            }
            if (SignedNorm16(format))
            {
                var cell = new Color(1f, 1f, 1f, 1f);
                for (int k = 0; k < SignedNormChannels(format); k++) cell[k] = (short)(t[2 * k] | (t[2 * k + 1] << 8)) / 32767f;
                return cell;
            }
            return PixelFormats.QuantizeFloat(format, PixelFormats.DecodeFloatTexel(format, t));
        }

        internal static void EncodeFloatCell(TextureFormat format, Color c, Span<byte> t)
        {
            if (Norm16(format))
            {
                for (int k = 0; k < Norm16Channels(format); k++)
                {
                    int n = Norm16Of(c[k]);
                    t[2 * k] = (byte)n;
                    t[2 * k + 1] = (byte)(n >> 8);
                }
                return;
            }
            if (SignedNorm8(format))
            {
                for (int k = 0; k < SignedNormChannels(format); k++) t[k] = (byte)SNorm8FromCell(c[k]);
                return;
            }
            if (SignedNorm16(format))
            {
                for (int k = 0; k < SignedNormChannels(format); k++)
                {
                    short n = SNorm16FromCell(c[k]);
                    t[2 * k] = (byte)n;
                    t[2 * k + 1] = (byte)(n >> 8);
                }
                return;
            }
            PixelFormats.EncodeFloatTexel(format, c, t);
        }

        internal static Color32 Pixel32(TextureFormat format, Color32 cell) => format switch
        {
            TextureFormat.R8 => new Color32(cell.r, 255, 255, 255),
            TextureFormat.RG16 => new Color32(cell.r, cell.g, 255, 255),
            TextureFormat.Alpha8 => new Color32(0, 0, 0, cell.a),
            _ => cell,
        };

        internal static Color32 Pixel32(TextureFormat format, Color cell)
        {
            static byte Byte(int n) => (byte)((n * 255 + 32767) / 65535);
            if (format == TextureFormat.R16)
            {
                byte v = Byte(Norm16Of(cell.r));
                return new Color32(v, v, v, 255);
            }
            if (SignedNorm8(format))
            {
                if (!Compat.DeviceTextureReadback) return cell;
                int ch = SignedNormChannels(format);
                return new Color32(
                    ch > 0 ? SNorm8ToUNorm8(SNorm8FromCell(cell.r)) : (byte)255,
                    ch > 1 ? SNorm8ToUNorm8(SNorm8FromCell(cell.g)) : (byte)255,
                    ch > 2 ? SNorm8ToUNorm8(SNorm8FromCell(cell.b)) : (byte)255,
                    ch > 3 ? SNorm8ToUNorm8(SNorm8FromCell(cell.a)) : (byte)255);
            }
            if (SignedNorm16(format))
            {
                if (!Compat.DeviceTextureReadback) return cell;
                int ch = SignedNormChannels(format);
                return new Color32(
                    ch > 0 ? SNorm16ToUNorm8(SNorm16FromCell(cell.r)) : (byte)255,
                    ch > 1 ? SNorm16ToUNorm8(SNorm16FromCell(cell.g)) : (byte)255,
                    ch > 2 ? SNorm16ToUNorm8(SNorm16FromCell(cell.b)) : (byte)255,
                    ch > 3 ? SNorm16ToUNorm8(SNorm16FromCell(cell.a)) : (byte)255);
            }
            if (!Norm16(format)) return cell;
            return new Color32(Byte(Norm16Of(cell.r)), Byte(Norm16Of(cell.g)), Byte(Norm16Of(cell.b)), Byte(Norm16Of(cell.a)));
        }

        const float Scale = 1f / 255f;

        /// <summary>As <c>GetPixels</c> reads a byte cell.</summary>
        internal static Color Pixels(TextureFormat format, Color32 cell)
        {
            if (format == TextureFormat.Alpha8) return new Color(1f, 1f, 1f, cell.a / 255f);
            if (format == TextureFormat.RGB565)
                return new Color((cell.r >> 3) * (1f / 31f), (cell.g >> 2) * (1f / 63f), (cell.b >> 3) * (1f / 31f), 1f);
            var c = Pixel32(format, cell);
            return new Color(c.r * Scale, c.g * Scale, c.b * Scale, c.a * Scale);
        }

        /// <summary>As <c>GetPixels</c> reads a float cell (16-bit channels n × (1 / 65535), the
        /// channels the format lacks 1).</summary>
        internal static Color Pixels(TextureFormat format, Color cell)
        {
            if (Norm16(format))
            {
                var c = new Color(1f, 1f, 1f, 1f);
                for (int k = 0; k < Norm16Channels(format); k++) c[k] = Norm16Of(cell[k]) * (1f / 65535f);
                return c;
            }
            return cell;
        }

        /// <summary>As <c>GetPixel</c> reads a byte cell.</summary>
        internal static Color Pixel(TextureFormat format, Color32 cell)
        {
            if (Packed16(format) || format == TextureFormat.Alpha8) return Pixels(format, cell);
            var c = Pixel32(format, cell);
            return new Color(c.r / 255f, c.g / 255f, c.b / 255f, c.a / 255f);
        }
    }
}

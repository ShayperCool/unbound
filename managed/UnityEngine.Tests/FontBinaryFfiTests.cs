using System;
using System.Buffers.Binary;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.TextCore.LowLevel;
using Xunit;

namespace Unbound.Tests
{
    [Collection("Frames")]
    public unsafe class FontBinaryFfiTests : IDisposable
    {
        const BindingFlags PrivateStatic = BindingFlags.NonPublic | BindingFlags.Static;
        static readonly FieldInfo s_ApiField = typeof(Native).GetField("s_Api", PrivateStatic);
        static readonly FieldInfo s_ReadyField = typeof(Native).GetField("s_Ready", PrivateStatic);
        static readonly FieldInfo s_OsFontsField = typeof(Font).GetField("s_OsFonts", PrivateStatic);

        static int s_LegacyJsonCallCount;
        static int s_NonEmptyJsonReqCount;
        static int s_GlyphIndexCalls;
        static readonly List<string> s_BinaryMethods = new();
        static byte[] s_LastRawOpenData;
        static bool s_ReturnStrike;

        readonly object m_PrevApi = s_ApiField.GetValue(null);
        readonly object m_PrevReady = s_ReadyField.GetValue(null);
        readonly object m_PrevOsFonts = s_OsFontsField.GetValue(null);
        readonly Func<string, string> m_PrevOpenTestHook = NativeGlyphSource.s_CallForTests;

        public FontBinaryFfiTests()
        {
            s_LegacyJsonCallCount = 0;
            s_NonEmptyJsonReqCount = 0;
            s_GlyphIndexCalls = 0;
            s_BinaryMethods.Clear();
            s_LastRawOpenData = null;
            s_ReturnStrike = false;

            NativeGlyphSource.s_CallForTests = null;
            NativeGlyphSource.ClearCache();
            FontEngine.ClearCacheForTests();
            s_OsFontsField.SetValue(null, null);

            var api = new NativeApi
            {
                Version = NativeApi.CurrentVersion,
                Call = &FailIfLegacyJsonCall,
                FreeBuffer = &Free,
                CallBinary = &HandleFontBinary,
                FontGlyphIndex = &HandleGlyphIndex,
                FontRenderGlyph = &HandleRenderGlyph,
            };
            Native.Initialize(&api);
        }

        public void Dispose()
        {
            FontEngine.ClearCacheForTests();
            NativeGlyphSource.ClearCache();
            NativeGlyphSource.s_CallForTests = m_PrevOpenTestHook;
            s_OsFontsField.SetValue(null, m_PrevOsFonts);
            s_ReadyField.SetValue(null, m_PrevReady);
            s_ApiField.SetValue(null, m_PrevApi);
        }

        static NativeBuffer AllocCopy(ReadOnlySpan<byte> bytes)
        {
            if (bytes.IsEmpty) return default;
            byte* ptr = (byte*)NativeMemory.Alloc((nuint)bytes.Length);
            bytes.CopyTo(new Span<byte>(ptr, bytes.Length));
            return new NativeBuffer { Data = ptr, Length = bytes.Length };
        }

        [UnmanagedCallersOnly]
        static void Free(NativeBuffer buf)
        {
            if (buf.Data != null) NativeMemory.Free(buf.Data);
        }

        [UnmanagedCallersOnly]
        static int FailIfLegacyJsonCall(byte* method, int methodLen, byte* req, int reqLen, NativeBuffer* outBuf)
        {
            s_LegacyJsonCallCount++;
            string name = method != null && methodLen > 0 ? Encoding.UTF8.GetString(method, methodLen) : "";
            *outBuf = AllocCopy(Encoding.UTF8.GetBytes($"unexpected legacy JSON font call `{name}`"));
            return 1;
        }

        [UnmanagedCallersOnly]
        static uint HandleGlyphIndex(ulong font, uint codepoint)
        {
            s_GlyphIndexCalls++;
            if (font == 0) return 0;
            return codepoint switch
            {
                'A' => 36u,
                'H' => 43u,
                'x' => 91u,
                ' ' => 3u,
                _ => 0u,
            };
        }

        [UnmanagedCallersOnly]
        static int HandleRenderGlyph(ulong font, uint glyph, int pixelSize, int loadFlags, int renderMode,
            int padding, TextCoreGlyphInfo* outInfo, NativeBuffer* outBuf)
        {
            *outBuf = default;
            if (font == 0 || glyph == 0) return 0;
            *outInfo = glyph switch
            {
                43u => new TextCoreGlyphInfo { BearingY = 24f, Advance = 18f, Width = 16f, Height = 24f },
                91u => new TextCoreGlyphInfo { BearingY = 16f, Advance = 14f, Width = 12f, Height = 16f },
                3u => new TextCoreGlyphInfo { Advance = 9f },
                _ => new TextCoreGlyphInfo { Advance = 12f },
            };
            return 1;
        }

        static void AppendU16(List<byte> buf, ushort v) { Span<byte> b = stackalloc byte[2]; BinaryPrimitives.WriteUInt16LittleEndian(b, v); buf.AddRange(b.ToArray()); }
        static void AppendI16(List<byte> buf, short v) { Span<byte> b = stackalloc byte[2]; BinaryPrimitives.WriteInt16LittleEndian(b, v); buf.AddRange(b.ToArray()); }
        static void AppendU32(List<byte> buf, uint v) { Span<byte> b = stackalloc byte[4]; BinaryPrimitives.WriteUInt32LittleEndian(b, v); buf.AddRange(b.ToArray()); }
        static void AppendI32(List<byte> buf, int v) { Span<byte> b = stackalloc byte[4]; BinaryPrimitives.WriteInt32LittleEndian(b, v); buf.AddRange(b.ToArray()); }
        static void AppendU64(List<byte> buf, ulong v) { Span<byte> b = stackalloc byte[8]; BinaryPrimitives.WriteUInt64LittleEndian(b, v); buf.AddRange(b.ToArray()); }
        static void AppendF32(List<byte> buf, float v) { Span<byte> b = stackalloc byte[4]; BinaryPrimitives.WriteSingleLittleEndian(b, v); buf.AddRange(b.ToArray()); }
        static void AppendStr(List<byte> buf, string s)
        {
            byte[] bytes = Encoding.UTF8.GetBytes(s ?? "");
            AppendU32(buf, (uint)bytes.Length);
            buf.AddRange(bytes);
        }

        [UnmanagedCallersOnly]
        static int HandleFontBinary(byte* method, int methodLen, byte* req, int reqLen, byte* blob, long blobLen,
            NativeBuffer* outJson, NativeBuffer* outBlob)
        {
            *outJson = default;
            *outBlob = default;
            if (reqLen > 0) s_NonEmptyJsonReqCount++;
            string m = Encoding.UTF8.GetString(method, methodLen);
            s_BinaryMethods.Add(m);
            var input = blob != null && blobLen > 0
                ? new ReadOnlySpan<byte>(blob, checked((int)blobLen))
                : ReadOnlySpan<byte>.Empty;

            var reply = new List<byte>();
            switch (m)
            {
                case "font-open-bin":
                {
                    byte kind = input[0];
                    if (kind == FontBinaryFfi.OpenKindData)
                    {
                        uint len = BinaryPrimitives.ReadUInt32LittleEndian(input.Slice(8, 4));
                        s_LastRawOpenData = input.Slice(12, checked((int)len)).ToArray();
                    }
                    bool withSettings = kind == FontBinaryFfi.OpenKindGuid;
                    AppendU64(reply, 701ul);
                    AppendI32(reply, 1000); // unitsPerEm
                    AppendI32(reply, 800);  // ascender
                    AppendI32(reply, -200); // descender
                    AppendI32(reply, 100);  // lineGap
                    AppendI32(reply, 900);  // yMax
                    AppendI32(reply, -250); // yMin
                    reply.Add(1); // found
                    reply.Add((byte)(withSettings ? 1 : 0));
                    reply.AddRange(new byte[6]); // reserved
                    AppendStr(reply, "BinarySans");
                    AppendStr(reply, "Regular");
                    AppendStr(reply, "/fonts/BinarySans.ttf");
                    if (withSettings)
                    {
                        AppendI32(reply, 24); // fontSize
                        AppendI32(reply, -2); // textureCase
                        AppendI32(reply, 2);  // characterSpacing
                        AppendI32(reply, 3);  // characterPadding
                        AppendI32(reply, 1);  // renderingMode
                        AppendI32(reply, 2);  // ascentCalculationMode
                        reply.Add(0);         // shouldRoundAdvanceValue = false
                        reply.AddRange(new byte[3]);
                        AppendU32(reply, 1u); AppendStr(reply, "BinarySans");
                        AppendU32(reply, 1u); AppendStr(reply, "0123456789abcdef0123456789abcdef");
                    }
                    break;
                }
                case "font-face-bin":
                {
                    AppendI32(reply, 1000); // unitsPerEm
                    AppendI32(reply, 800);  // ascender
                    AppendI32(reply, -200); // descender
                    AppendI32(reply, 100);  // lineGap
                    AppendI32(reply, -100); // underlinePos
                    AppendI32(reply, 50);   // underlineThickness
                    AppendI32(reply, 250);  // strikeoutPos
                    AppendI32(reply, 40);   // strikeoutThickness
                    AppendI32(reply, 350);  // superscriptOffset
                    AppendI32(reply, 500);  // superscriptSize
                    AppendI32(reply, -140); // subscriptOffset
                    AppendI32(reply, 500);  // subscriptSize
                    AppendU32(reply, 256u); // glyphCount
                    AppendU32(reply, 2u);   // faceCount
                    reply.Add(1);           // color = true
                    reply.AddRange(new byte[3]);
                    AppendStr(reply, "BinarySans");
                    AppendStr(reply, "Bold");
                    break;
                }
                case "font-strike-bin":
                {
                    if (s_ReturnStrike)
                    {
                        reply.Add(1);
                        reply.AddRange(new byte[3]);
                        AppendI32(reply, 109);
                        AppendF32(reply, 95.5f);
                        AppendF32(reply, -22.5f);
                        AppendF32(reply, 128.0f);
                    }
                    else
                    {
                        reply.AddRange(new byte[20]);
                    }
                    break;
                }
                case "font-kerning-bin":
                {
                    AppendU32(reply, 1u);
                    AppendU16(reply, 36);
                    AppendU16(reply, 57);
                    AppendI16(reply, -75);
                    AppendU16(reply, 0);
                    break;
                }
                case "font-legacy-kerning-bin":
                {
                    bool unscaled = input[12] != 0;
                    AppendU32(reply, 1u);
                    AppendU16(reply, 36);
                    AppendU16(reply, 57);
                    AppendF32(reply, unscaled ? -80f : -2.56f);
                    break;
                }
                case "font-pair-adjustments-bin":
                {
                    AppendU32(reply, 1u);
                    AppendU32(reply, 36u);
                    AppendU32(reply, 57u);
                    AppendI16(reply, 1); AppendI16(reply, -2); AppendI16(reply, -60); AppendI16(reply, 0);
                    AppendI16(reply, 0); AppendI16(reply, 0); AppendI16(reply, 5); AppendI16(reply, 0);
                    break;
                }
                case "font-single-adjustments-bin":
                {
                    AppendU32(reply, 1u);
                    AppendU32(reply, 36u);
                    AppendI16(reply, 11); AppendI16(reply, -12); AppendI16(reply, 13); AppendI16(reply, -14);
                    break;
                }
                case "font-ligatures-bin":
                {
                    AppendU32(reply, 1u);
                    AppendU32(reply, 192u);
                    AppendU32(reply, 2u);
                    AppendU32(reply, 73u);
                    AppendU32(reply, 76u);
                    break;
                }
                case "font-marks-bin":
                {
                    AppendU32(reply, 1u);
                    AppendU32(reply, 36u);
                    AppendU32(reply, 210u);
                    AppendI16(reply, 300); AppendI16(reply, 700);
                    AppendI16(reply, 20); AppendI16(reply, 120);
                    reply.Add(0);
                    reply.AddRange(new byte[3]);
                    break;
                }
                case "font-os-fonts-bin":
                {
                    AppendU32(reply, 1u); AppendStr(reply, "BinarySans");
                    AppendU32(reply, 1u); AppendStr(reply, "/fonts/BinarySans.ttf");
                    AppendU32(reply, 1u);
                    AppendU32(reply, 0u);
                    AppendStr(reply, "BinarySans");
                    AppendStr(reply, "Regular");
                    AppendStr(reply, "/fonts/BinarySans.ttf");
                    break;
                }
                default:
                    *outJson = AllocCopy(Encoding.UTF8.GetBytes($"unknown binary method `{m}`"));
                    return 1;
            }

            *outBlob = AllocCopy(CollectionsMarshal.AsSpan(reply));
            return 0;
        }

        [Fact]
        public void FontOpenMetricsKerningFeaturesAndOsFontsUseBinaryFfiWithZeroJson()
        {
            // 1. OpenGuid with importer settings + direct FontGlyphIndex for HasCharacter.
            var byGuid = NativeGlyphSource.OpenGuid("abcdef0123456789abcdef0123456789");
            Assert.NotNull(byGuid);
            Assert.Equal(701ul, byGuid.Handle);
            Assert.Equal(1000, byGuid.UnitsPerEm);
            Assert.Equal(800, byGuid.Ascender);
            Assert.Equal(-200, byGuid.Descender);
            Assert.Equal("BinarySans", byGuid.Family);
            Assert.NotNull(byGuid.Settings);
            Assert.Equal(24, byGuid.Settings.FontSize);
            Assert.Equal(3, byGuid.Settings.CharacterPadding);
            Assert.False(byGuid.Settings.ShouldRoundAdvanceValue);
            Assert.Equal(new[] { "BinarySans" }, byGuid.Settings.FontNames);
            Assert.Equal(new[] { "0123456789abcdef0123456789abcdef" }, byGuid.Settings.FallbackFonts);

            Assert.True(byGuid.HasCharacter('A'));
            Assert.False(byGuid.HasCharacter('Z'));
            Assert.False(byGuid.HasCharacter(-1));
            Assert.Equal(2, s_GlyphIndexCalls);

            // 2. OpenData sends raw bytes directly (zero Base64).
            byte[] sfntBytes = { 0x4F, 0x54, 0x54, 0x4F, 0xDE, 0xAD, 0xBE, 0xEF };
            Assert.Equal(FontEngineError.Success, FontEngine.LoadFontFace(sfntBytes, 32f, 0));
            Assert.Equal(sfntBytes, s_LastRawOpenData);

            // 3. FaceInfo + metrics from font-face-bin (scalable).
            var faceInfo = FontEngine.GetFaceInfo();
            Assert.Equal("BinarySans", faceInfo.familyName);
            Assert.Equal("Bold", faceInfo.styleName);
            Assert.Equal(1000, faceInfo.unitsPerEM);
            Assert.Equal(32f, faceInfo.pointSize);
            Assert.Equal(25.6f, faceInfo.ascentLine, 4);
            Assert.Equal(-6.4f, faceInfo.descentLine, 4);
            Assert.Equal(35.2f, faceInfo.lineHeight, 4);
            Assert.Equal(24f, faceInfo.capLine);
            Assert.Equal(16f, faceInfo.meanLine);
            Assert.Equal(9f, faceInfo.tabWidth);
            Assert.True(FontEngine.IsColorFontFace());

            // 4. Bitmap strike override via font-strike-bin.
            s_ReturnStrike = true;
            Assert.Equal(FontEngineError.Success, FontEngine.SetFaceSize(48));
            var strikeFace = FontEngine.GetFaceInfo();
            Assert.Equal(109f, strikeFace.pointSize);
            Assert.Equal(95.5f, strikeFace.ascentLine);
            Assert.Equal(-22.5f, strikeFace.descentLine);
            Assert.Equal(128.0f, strikeFace.lineHeight);

            // 5. GPOS pair adjustments, KERN legacy kerning, single adjustments, ligatures, marks.
            var pairs = FontEngine.GetAllPairAdjustmentRecords();
            Assert.Single(pairs);
            Assert.Equal(36u, pairs[0].firstAdjustmentRecord.glyphIndex);
            Assert.Equal(57u, pairs[0].secondAdjustmentRecord.glyphIndex);
            Assert.Equal(-60f, pairs[0].firstAdjustmentRecord.glyphValueRecord.xAdvance);
            Assert.Equal(5f, pairs[0].secondAdjustmentRecord.glyphValueRecord.xAdvance);

            var legacyRec = FontEngine.GetGlyphPairAdjustmentRecord(36u, 57u);
            Assert.Equal(36u, legacyRec.firstAdjustmentRecord.glyphIndex);
            Assert.Equal(-2.56f, legacyRec.firstAdjustmentRecord.glyphValueRecord.xAdvance, 4);

            var singles = FontEngine.GetSingleAdjustmentRecords(0, 36u);
            Assert.NotNull(singles);
            Assert.Equal(36u, singles[0].glyphIndex);
            Assert.Equal(11f, singles[0].glyphValueRecord.xPlacement);
            Assert.Equal(-12f, singles[0].glyphValueRecord.yPlacement);
            Assert.Equal(13f, singles[0].glyphValueRecord.xAdvance);
            Assert.Equal(-14f, singles[0].glyphValueRecord.yAdvance);

            var ligs = FontEngine.GetAllLigatureSubstitutionRecords();
            Assert.Single(ligs);
            Assert.Equal(192u, ligs[0].ligatureGlyphID);
            Assert.Equal(new[] { 73u, 76u }, ligs[0].componentGlyphIDs);

            var m2b = FontEngine.GetAllMarkToBaseAdjustmentRecords();
            Assert.Single(m2b);
            Assert.Equal(36u, m2b[0].baseGlyphID);
            Assert.Equal(210u, m2b[0].markGlyphID);
            Assert.Equal(300f, m2b[0].baseGlyphAnchorPoint.xCoordinate);
            Assert.Equal(700f, m2b[0].baseGlyphAnchorPoint.yCoordinate);
            Assert.Equal(20f, m2b[0].markPositionAdjustment.xPositionAdjustment);
            Assert.Equal(120f, m2b[0].markPositionAdjustment.yPositionAdjustment);

            var m2m = FontEngine.GetAllMarkToMarkAdjustmentRecords();
            Assert.Single(m2m);
            Assert.Equal(36u, m2m[0].baseMarkGlyphID);
            Assert.Equal(210u, m2m[0].combiningMarkGlyphID);

            // 6. Unmeasured kerning path (font-kerning-bin).
            using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Unmeasured))
            {
                var kernRec = FontEngine.GetPairAdjustmentRecord(36u, 57u);
                Assert.Equal(36u, kernRec.firstAdjustmentRecord.glyphIndex);
                Assert.Equal(-75f, kernRec.firstAdjustmentRecord.glyphValueRecord.xAdvance);
            }

            // 7. OS font list via font-os-fonts-bin.
            Assert.Equal(new[] { "BinarySans" }, Font.GetOSInstalledFontNames());
            Assert.Equal(new[] { "/fonts/BinarySans.ttf" }, Font.GetPathsToOSFonts());
            Assert.Equal(new[] { "BinarySans - Regular" }, FontEngine.GetSystemFontNames());

            // 8. Zero legacy JSON calls and zero JSON metadata payloads on CallBinary.
            Assert.Equal(0, s_LegacyJsonCallCount);
            Assert.Equal(0, s_NonEmptyJsonReqCount);
            Assert.Contains("font-open-bin", s_BinaryMethods);
            Assert.Contains("font-face-bin", s_BinaryMethods);
            Assert.Contains("font-strike-bin", s_BinaryMethods);
            Assert.Contains("font-pair-adjustments-bin", s_BinaryMethods);
            Assert.Contains("font-legacy-kerning-bin", s_BinaryMethods);
            Assert.Contains("font-single-adjustments-bin", s_BinaryMethods);
            Assert.Contains("font-ligatures-bin", s_BinaryMethods);
            Assert.Contains("font-marks-bin", s_BinaryMethods);
            Assert.Contains("font-kerning-bin", s_BinaryMethods);
            Assert.Contains("font-os-fonts-bin", s_BinaryMethods);
        }
    }
}

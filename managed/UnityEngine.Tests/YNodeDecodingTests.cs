using System;
using System.IO;
using System.Text;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    public class YNodeDecodingTests
    {
        [Fact]
        public void AsLongFastPathMatchesFallbackAcrossEdgeCases()
        {
            Assert.Equal(0L, YNode.MakeScalar("0").AsLong(-1));
            Assert.Equal(9L, YNode.MakeScalar("9").AsLong(-1));
            Assert.Equal(-1L, YNode.MakeScalar("-1").AsLong(0));
            Assert.Equal(919132149155446097L, YNode.MakeScalar("919132149155446097").AsLong(0));
            Assert.Equal(-999999999999999999L, YNode.MakeScalar("-999999999999999999").AsLong(0));
            Assert.Equal(long.MaxValue, YNode.MakeScalar(long.MaxValue.ToString()).AsLong(0));
            Assert.Equal(long.MinValue, YNode.MakeScalar(long.MinValue.ToString()).AsLong(0));
            Assert.Equal(unchecked((long)18446744073709551615UL), YNode.MakeScalar("18446744073709551615").AsLong(0));
            Assert.Equal(0L, YNode.MakeScalar("-0").AsLong(7));
            Assert.Equal(42L, YNode.MakeScalar("42.7").AsLong(0));
            Assert.Equal(7L, YNode.MakeScalar("-").AsLong(7));
            Assert.Equal(7L, YNode.MakeScalar("").AsLong(7));
            Assert.Equal(7L, YNode.MakeScalar("not-a-number").AsLong(7));
        }

        [Fact]
        public void AsDoubleFastPathPreservesNegativeZeroAndSpecials()
        {
            Assert.Equal(-1.0, YNode.MakeScalar("-1").AsDouble());
            Assert.Equal(0.5, YNode.MakeScalar("0.5").AsDouble());
            Assert.Equal(-0.5, YNode.MakeScalar("-0.5").AsDouble());
            Assert.True(double.IsNegative(YNode.MakeScalar("-0").AsDouble()));
            Assert.True(double.IsNegative(YNode.MakeScalar("-0.0").AsDouble()));
            Assert.True(double.IsPositiveInfinity(YNode.MakeScalar("Infinity").AsDouble()));
            Assert.True(double.IsNegativeInfinity(YNode.MakeScalar("-inf").AsDouble()));
            Assert.True(double.IsNaN(YNode.MakeScalar("NaN").AsDouble()));
        }

        [Fact]
        public unsafe void Uyb2DecodeInternsCommonKeysAndDecodesHexBlob()
        {
            string hexPayload = new string('a', 1024);
            using var ms = new MemoryStream();
            using (var bw = new BinaryWriter(ms, Encoding.UTF8, leaveOpen: true))
            {
                void WriteStr(string s)
                {
                    var b = Encoding.UTF8.GetBytes(s);
                    bw.Write((uint)b.Length);
                    bw.Write(b);
                }

                // Magic "UYB2"
                bw.Write(0x32425955u);
                // String table: 0="GameObject", 1="m_Name", 2="Hero", 3="_typelessdata", 4="CustomField"
                bw.Write(5u);
                WriteStr("GameObject");
                WriteStr("m_Name");
                WriteStr("Hero");
                WriteStr("_typelessdata");
                WriteStr("CustomField");

                // 1 document
                bw.Write(1u);
                bw.Write(1);       // ClassId
                bw.Write(123456L); // FileId
                bw.Write((byte)0); // Stripped
                bw.Write(0u);      // TypeName = "GameObject"

                // Body: Map with 3 entries
                bw.Write((byte)YKind.Map);
                bw.Write(3u);

                // Entry 0: "m_Name" -> Scalar(2 = "Hero")
                bw.Write(1u);
                bw.Write((byte)YKind.Scalar);
                bw.Write(2u);

                // Entry 1: "_typelessdata" -> InlineScalar(4) hex blob
                bw.Write(3u);
                bw.Write((byte)4);
                var hexBytes = Encoding.UTF8.GetBytes(hexPayload);
                bw.Write((uint)hexBytes.Length);
                bw.Write(hexBytes);

                // Entry 2: "CustomField" -> Scalar(2 = "Hero")
                bw.Write(4u);
                bw.Write((byte)YKind.Scalar);
                bw.Write(2u);
            }

            var buf = ms.ToArray();
            fixed (byte* ptr = buf)
            {
                var docs = YBinary.DecodeDocuments(ptr, buf.Length);
                Assert.Single(docs);
                var body = docs[0].Body;
                Assert.Equal("Hero", body.Str("m_Name"));
                Assert.Equal("Hero", body.Str("CustomField"));
                // Common key "m_Name" is interned to the compile-time literal reference.
                Assert.True(ReferenceEquals(body.Keys[0], "m_Name"));
                // Hex blob key "_typelessdata" decoded directly into RawBytes.
                var raw = body.HexBytes("_typelessdata");
                Assert.Equal(512, raw.Length);
                Assert.Equal(0xAA, raw[0]);
                Assert.Equal(0xAA, raw[511]);
            }
        }

        private static void WriteUVarint(BinaryWriter bw, ulong v)
        {
            while (v >= 0x80UL)
            {
                bw.Write((byte)((v & 0x7FUL) | 0x80UL));
                v >>= 7;
            }
            bw.Write((byte)v);
        }

        private static void WriteSVarint(BinaryWriter bw, long v)
        {
            ulong zz = unchecked((ulong)((v << 1) ^ (v >> 63)));
            WriteUVarint(bw, zz);
        }

        private static void WriteVarStr(BinaryWriter bw, string s)
        {
            var b = Encoding.UTF8.GetBytes(s);
            WriteUVarint(bw, (ulong)b.Length);
            bw.Write(b);
        }

        [Fact]
        public unsafe void Uyb3DecodeSupportsShapesTypedScalarsCanonicalMapsAndFieldCoverage()
        {
            using var ms = new MemoryStream();
            using (var bw = new BinaryWriter(ms, Encoding.UTF8, leaveOpen: true))
            {
                // Magic "UYB3"
                bw.Write(0x33425955u);
                // String table:
                // 0="Hero" (hot scalar 0x40)
                // 1="Transform" (type name)
                // 2="m_Name", 3="m_LocalPosition", 4="m_LocalScale", 5="m_LocalRotation",
                // 6="m_Father", 7="m_Uv", 8="m_IntSmall", 9="m_IntMid", 10="m_IntBig",
                // 11="m_Float", 12="m_Guid", 13="m_ZeroGuid", 14="m_Raw", 15="m_Short",
                // 16="m_Seq", 17="m_Empty"
                string[] table =
                {
                    "Hero", "Transform", "m_Name", "m_LocalPosition", "m_LocalScale", "m_LocalRotation",
                    "m_Father", "m_Uv", "m_IntSmall", "m_IntMid", "m_IntBig",
                    "m_Float", "m_Guid", "m_ZeroGuid", "m_Raw", "m_Short",
                    "m_Seq", "m_Empty",
                };
                WriteUVarint(bw, (ulong)table.Length);
                foreach (var s in table) WriteVarStr(bw, s);

                // Shape table: 1 shape with keys 2..17
                WriteUVarint(bw, 1UL);
                WriteUVarint(bw, 16UL);
                for (ulong k = 2; k <= 17; k++) WriteUVarint(bw, k);

                // 2 documents (testing fileId delta + stripped bit)
                WriteUVarint(bw, 2UL);

                // Doc 0: classId=4 (Transform), stripped=false, fileId=1000
                ulong h0 = (((ulong)unchecked((uint)((4 << 1) ^ (4 >> 31)))) << 1) | 0UL;
                WriteUVarint(bw, h0);
                WriteSVarint(bw, 1000L);
                WriteUVarint(bw, 1UL); // "Transform"

                // HotShapedMap shape 0 (0x80)
                bw.Write((byte)0x80);
                bw.Write((byte)0x40); // m_Name = HotScalar(0 = "Hero")
                bw.Write((byte)0x0C); // m_LocalPosition = Vec3Zero
                bw.Write((byte)0x0D); // m_LocalScale = Vec3One
                bw.Write((byte)0x0E); // m_LocalRotation = QuatIdentity
                bw.Write((byte)0x0B); // m_Father = NullRef {fileID: 0}
                bw.Write((byte)0x0F); // m_Uv = Vec2Zero
                bw.Write((byte)0x07); WriteSVarint(bw, 42L);            // m_IntSmall
                bw.Write((byte)0x07); WriteSVarint(bw, -1234567L);      // m_IntMid
                bw.Write((byte)0x07); WriteSVarint(bw, 919132149155446097L); // m_IntBig
                bw.Write((byte)0x08); bw.Write(0.1f);                   // m_Float
                bw.Write((byte)0x09); bw.Write(new byte[] { 0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54, 0x32, 0x10 }); // m_Guid
                bw.Write((byte)0x09); bw.Write(new byte[16]);           // m_ZeroGuid
                bw.Write((byte)0x05); WriteUVarint(bw, 3UL); bw.Write(new byte[] { 0xde, 0xad, 0xbe }); // m_Raw
                bw.Write((byte)(0x20 + 5)); bw.Write(Encoding.UTF8.GetBytes("hello")); // m_Short
                bw.Write((byte)(0x10 + 2)); bw.Write((byte)0x00); bw.Write((byte)0x07); WriteSVarint(bw, 7L); // m_Seq = [null, 7]
                bw.Write((byte)0x0A); // m_Empty = {}

                // Doc 1: classId=-5, stripped=true, fileId=950 (delta -50)
                ulong h1 = (((ulong)unchecked((uint)((-5 << 1) ^ (-5 >> 31)))) << 1) | 1UL;
                WriteUVarint(bw, h1);
                WriteSVarint(bw, -50L);
                WriteUVarint(bw, 1UL);
                bw.Write((byte)0x0B);
            }

            var buf = ms.ToArray();
            fixed (byte* ptr = buf)
            {
                var docs = YBinary.DecodeDocuments(ptr, buf.Length);
                Assert.Equal(2, docs.Count);

                var d0 = docs[0];
                Assert.Equal(4, d0.ClassId);
                Assert.Equal(1000L, d0.FileId);
                Assert.False(d0.Stripped);
                Assert.Equal("Transform", d0.TypeName);

                var b = d0.Body;
                Assert.Equal("Hero", b.Str("m_Name"));
                Assert.Equal(UnityEngine.Vector3.zero, b.Vector3("m_LocalPosition"));
                Assert.Equal(UnityEngine.Vector3.one, b.Vector3("m_LocalScale"));
                Assert.Equal(UnityEngine.Quaternion.identity, b.Quaternion("m_LocalRotation"));
                Assert.True(b.Ref("m_Father").IsNull);
                Assert.Equal(UnityEngine.Vector2.zero, b.Vector2("m_Uv"));
                Assert.Equal(42, b.Int("m_IntSmall"));
                Assert.Equal("42", b["m_IntSmall"].Scalar);
                Assert.Equal(-1234567, b.Int("m_IntMid"));
                Assert.Equal("-1234567", b["m_IntMid"].Scalar);
                Assert.Equal(919132149155446097L, b.Long("m_IntBig"));
                Assert.Equal(0.1f, b.Float("m_Float"));
                Assert.Equal(0.1, b["m_Float"].AsDouble());
                Assert.Equal("0.1", b["m_Float"].Scalar);
                Assert.Equal("0123456789abcdeffedcba9876543210", b.Str("m_Guid"));
                Assert.Equal("00000000000000000000000000000000", b.Str("m_ZeroGuid"));
                Assert.Equal(new byte[] { 0xde, 0xad, 0xbe }, b.HexBytes("m_Raw"));
                Assert.Equal("deadbe", b.Str("m_Raw"));
                Assert.Equal("hello", b.Str("m_Short"));
                Assert.Equal(2, b["m_Seq"].Count);
                Assert.True(b["m_Seq"].Items[0].IsNull);
                Assert.Equal(7, b["m_Seq"].Items[1].AsInt());
                Assert.Equal(0, b["m_Empty"].Count);

                // Verify FieldCoverage.Track does not mutate shared canonical singletons across docs.
                FieldCoverage.Track(d0.Body);
                Assert.Equal(0L, d0.Body.Ref("m_Father").FileId);
                Assert.False(docs[1].Body.CoverageOn);
                Assert.Equal(-5, docs[1].ClassId);
                Assert.Equal(950L, docs[1].FileId);
                Assert.True(docs[1].Stripped);
                Assert.Equal(0L, docs[1].Body.Ref("fileID").FileId);
            }
        }

        private class LongHexStringHolder
        {
            public string m_LongHexString;
        }

        [Fact]
        public unsafe void Uyb3RawBytesAndLazyInt32WorkWithScalarHexBytesAndFieldCoverage()
        {
            byte[] rawToken = new byte[128];
            for (int i = 0; i < rawToken.Length; i++) rawToken[i] = (byte)(i * 3 + 1);
            string expectedHex = Convert.ToHexString(rawToken).ToLowerInvariant();

            using var ms = new MemoryStream();
            using (var bw = new BinaryWriter(ms, Encoding.UTF8, leaveOpen: true))
            {
                bw.Write(Encoding.ASCII.GetBytes("UYB3"));
                string[] table = { "MonoBehaviour", "m_LongHexString", "m_ShortDigitHex" };
                WriteUVarint(bw, (ulong)table.Length);
                foreach (var s in table)
                {
                    var utf8 = Encoding.UTF8.GetBytes(s);
                    WriteUVarint(bw, (ulong)utf8.Length);
                    bw.Write(utf8);
                }
                // 1 shape: [m_LongHexString, m_ShortDigitHex]
                WriteUVarint(bw, 1UL);
                WriteUVarint(bw, 2UL);
                WriteUVarint(bw, 1UL);
                WriteUVarint(bw, 2UL);

                // 1 doc
                WriteUVarint(bw, 1UL);
                WriteUVarint(bw, ((ulong)unchecked((uint)((114 << 1) ^ (114 >> 31)))) << 1);
                WriteSVarint(bw, 100L);
                WriteUVarint(bw, 0UL);

                bw.Write((byte)0x80); // shape 0
                bw.Write((byte)0x05); // TAG_RAW_BYTES for >=256-char hex string
                WriteUVarint(bw, (ulong)rawToken.Length);
                bw.Write(rawToken);
                bw.Write((byte)0x07); // TAG_INT64 for short all-digit hex ("10001100", >255 -> lazy FlagHasInt32)
                WriteSVarint(bw, 10001100L);
            }

            var buf = ms.ToArray();
            fixed (byte* ptr = buf)
            {
                var docs = YBinary.DecodeDocuments(ptr, buf.Length);
                var body = docs[0].Body;

                // TAG_RAW_BYTES avoids eager UTF-16 LOH allocation (Scalar stays null until AsString),
                // while YamlReader string deserialization and AsString() lazily materialize lower hex.
                var longHexNode = body["m_LongHexString"];
                Assert.Null(longHexNode.Scalar);
                Assert.Equal(rawToken, longHexNode.AsHexBytes());

                var holder = new LongHexStringHolder();
                new YamlReader(null).ReadScriptObject(holder, body);
                Assert.Equal(expectedHex, holder.m_LongHexString);
                Assert.Equal(expectedHex, longHexNode.AsString());

                // P1 #2: YNode.AsHexBytes / HexBytes must work on lazy FlagHasInt32 nodes.
                Assert.Equal(new byte[] { 0x10, 0x00, 0x11, 0x00 }, body.HexBytes("m_ShortDigitHex"));

                // FieldCoverage.Track must preserve RawBytes without losing AsString or AsHexBytes.
                var docs2 = YBinary.DecodeDocuments(ptr, buf.Length);
                FieldCoverage.Track(docs2[0].Body);
                var trackedRaw = docs2[0].Body["m_LongHexString"];
                Assert.NotNull(trackedRaw.RawBytes);
                Assert.Null(trackedRaw.Scalar);
                Assert.Equal(rawToken, trackedRaw.AsHexBytes());
                Assert.Equal(expectedHex, trackedRaw.AsString());

                // Mutating Scalar must clear stale RawBytes.
                trackedRaw.Scalar = "abcd";
                Assert.Null(trackedRaw.RawBytes);
                Assert.Equal(new byte[] { 0xab, 0xcd }, trackedRaw.AsHexBytes());
            }
        }

        [Fact]
        public unsafe void Uyb3RejectsReservedTagsAndOverflowClassId()
        {
            // 1) Reserved tag 0x18 must throw FormatException (matching Rust decoder).
            using (var ms = new MemoryStream())
            using (var bw = new BinaryWriter(ms, Encoding.UTF8, leaveOpen: true))
            {
                bw.Write(Encoding.ASCII.GetBytes("UYB3"));
                WriteUVarint(bw, 1UL);
                WriteUVarint(bw, 1UL);
                bw.Write((byte)'A');
                WriteUVarint(bw, 0UL); // 0 shapes
                WriteUVarint(bw, 1UL); // 1 doc
                WriteUVarint(bw, 2UL); // classId=1, stripped=0
                WriteSVarint(bw, 1L);
                WriteUVarint(bw, 0UL);
                bw.Write((byte)0x18); // reserved tag!
                bw.Flush();
                var buf = ms.ToArray();
                Assert.Throws<FormatException>(() =>
                {
                    fixed (byte* ptr = buf)
                        YBinary.DecodeDocuments(ptr, buf.Length);
                });
            }

            // 2) class_id header overflow ((header >> 1) > uint.MaxValue) must throw FormatException.
            using (var ms = new MemoryStream())
            using (var bw = new BinaryWriter(ms, Encoding.UTF8, leaveOpen: true))
            {
                bw.Write(Encoding.ASCII.GetBytes("UYB3"));
                WriteUVarint(bw, 1UL);
                WriteUVarint(bw, 1UL);
                bw.Write((byte)'A');
                WriteUVarint(bw, 0UL);
                WriteUVarint(bw, 1UL);
                WriteUVarint(bw, ((ulong)uint.MaxValue + 1UL) << 1);
                WriteSVarint(bw, 1L);
                WriteUVarint(bw, 0UL);
                bw.Write((byte)0x0A);
                bw.Flush();
                var buf = ms.ToArray();
                Assert.Throws<FormatException>(() =>
                {
                    fixed (byte* ptr = buf)
                        YBinary.DecodeDocuments(ptr, buf.Length);
                });
            }
        }
    }
}

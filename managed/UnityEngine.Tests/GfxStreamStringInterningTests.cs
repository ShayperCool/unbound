using System;
using System.Collections.Generic;
using System.Reflection;
using System.Text;
using Unbound.Runtime;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public class GfxStreamStringInterningTests
    {
        const byte SetTargetOp = 3;
        const byte ViewportOp = 5;
        const byte CameraOp = 6;
        const byte GlobalOp = 7;
        const byte KeywordOp = 8;
        const byte DrawOp = 9;
        const byte DispatchOp = 14;
        const byte RenderPipelineOp = 15;
        const byte PassTagsOp = 16;
        const byte DispatchIndirectOp = 27;
        const byte DefineStringOp = 44;

        sealed class DecodedStream
        {
            public readonly Dictionary<uint, string> NameTable = new Dictionary<uint, string> { [0] = "" };
            public readonly List<(uint Id, string Value)> Definitions = new List<(uint, string)>();
            public readonly List<List<string>> DrawPropNames = new List<List<string>>();
            public readonly List<string> GlobalNames = new List<string>();
            public readonly List<(string Name, bool Enabled)> Keywords = new List<(string, bool)>();
            public readonly List<string> Pipelines = new List<string>();
            public readonly List<string[]> PassTagSets = new List<string[]>();
            public readonly List<(string File, string Kernel, string[] Keywords, string[] Props)> Dispatches =
                new List<(string, string, string[], string[])>();
        }

        static DecodedStream Decode(byte[] stream)
        {
            var d = new DecodedStream();
            int pos = 0;
            string Lookup(uint id)
            {
                Assert.True(d.NameTable.TryGetValue(id, out var s), $"Reference to undefined string id {id} at byte {pos - 4}");
                return s;
            }
            void SkipValue(byte kind)
            {
                switch (kind)
                {
                    case GfxStream.FloatKind:
                    case GfxStream.IntKind:
                    case GfxStream.ArrayRefKind:
                        pos += 4;
                        break;
                    case GfxStream.VectorKind:
                        pos += 16;
                        break;
                    case GfxStream.MatrixKind:
                        pos += 64;
                        break;
                    case GfxStream.TextureKind:
                        pos += 24;
                        break;
                    case GfxStream.ImageKind:
                        pos += 12;
                        break;
                    case GfxStream.BufferKind:
                        pos += 8;
                        break;
                    case GfxStream.ArrayKind:
                    {
                        int floats = BitConverter.ToInt32(stream, pos + 4);
                        pos += 8 + floats * 4;
                        break;
                    }
                    case GfxStream.SharedArrayKind:
                    {
                        int floats = BitConverter.ToInt32(stream, pos + 8);
                        pos += 12 + floats * 4;
                        break;
                    }
                    default:
                        throw new InvalidOperationException($"Unexpected property kind {kind}");
                }
            }

            while (pos < stream.Length)
            {
                byte op = stream[pos++];
                switch (op)
                {
                    case SetTargetOp:
                        pos += 24;
                        break;
                    case ViewportOp:
                        pos += 16;
                        break;
                    case CameraOp:
                    {
                        uint flags = BitConverter.ToUInt32(stream, pos + 128);
                        pos += 132 + ((flags & GfxStream.CameraClipPlanes) != 0 ? 8 : 0);
                        break;
                    }
                    case DefineStringOp:
                    {
                        uint id = BitConverter.ToUInt32(stream, pos);
                        int len = BitConverter.ToInt32(stream, pos + 4);
                        pos += 8;
                        string text = Encoding.UTF8.GetString(stream, pos, len);
                        pos += len;
                        d.NameTable[id] = text;
                        d.Definitions.Add((id, text));
                        break;
                    }
                    case GlobalOp:
                    {
                        uint nameId = BitConverter.ToUInt32(stream, pos);
                        pos += 4;
                        d.GlobalNames.Add(Lookup(nameId));
                        byte kind = stream[pos++];
                        SkipValue(kind);
                        break;
                    }
                    case KeywordOp:
                    {
                        uint nameId = BitConverter.ToUInt32(stream, pos);
                        pos += 4;
                        bool enabled = stream[pos++] != 0;
                        d.Keywords.Add((Lookup(nameId), enabled));
                        break;
                    }
                    case RenderPipelineOp:
                    {
                        uint tagId = BitConverter.ToUInt32(stream, pos);
                        pos += 4;
                        d.Pipelines.Add(Lookup(tagId));
                        break;
                    }
                    case PassTagsOp:
                    {
                        uint count = BitConverter.ToUInt32(stream, pos);
                        pos += 4;
                        var tags = new string[count];
                        for (uint i = 0; i < count; i++)
                        {
                            tags[i] = Lookup(BitConverter.ToUInt32(stream, pos));
                            pos += 4;
                        }
                        d.PassTagSets.Add(tags);
                        break;
                    }
                    case DrawOp:
                    {
                        pos += 8 + 4 + 8 + 4 + 64 + 16 + 8 + 1 + 16;
                        uint count = BitConverter.ToUInt32(stream, pos);
                        pos += 4;
                        var names = new List<string>((int)count);
                        for (uint i = 0; i < count; i++)
                        {
                            uint nameId = BitConverter.ToUInt32(stream, pos);
                            pos += 4;
                            names.Add(Lookup(nameId));
                            byte kind = stream[pos++];
                            SkipValue(kind);
                        }
                        d.DrawPropNames.Add(names);
                        break;
                    }
                    case DispatchIndirectOp:
                        pos += 12; // args handle + offset
                        goto case DispatchOp;
                    case DispatchOp:
                    {
                        string file = Lookup(BitConverter.ToUInt32(stream, pos));
                        string kernel = Lookup(BitConverter.ToUInt32(stream, pos + 4));
                        uint kwCount = BitConverter.ToUInt32(stream, pos + 8);
                        pos += 12;
                        var kws = new string[kwCount];
                        for (uint i = 0; i < kwCount; i++)
                        {
                            kws[i] = Lookup(BitConverter.ToUInt32(stream, pos));
                            pos += 4;
                        }
                        pos += 12; // x, y, z
                        uint propCount = BitConverter.ToUInt32(stream, pos);
                        pos += 4;
                        var props = new string[propCount];
                        for (uint i = 0; i < propCount; i++)
                        {
                            props[i] = Lookup(BitConverter.ToUInt32(stream, pos));
                            pos += 4;
                            byte kind = stream[pos++];
                            SkipValue(kind);
                        }
                        d.Dispatches.Add((file, kernel, kws, props));
                        break;
                    }
                    default:
                        throw new InvalidOperationException($"Unexpected opcode {op} at byte {pos - 1}");
                }
            }
            return d;
        }

        [Fact]
        public void RepeatedDrawsDefineEachPropertyOncePerFlushAndShrinkWireBytes()
        {
            var saved = GfxStream.Current;
            try
            {
                GfxStream.Flush();
                string[] names =
                {
                    "_BaseColor",
                    "_BaseMap_ST",
                    "unity_LightData",
                    "unity_LightIndices",
                    "unity_WorldTransformParams",
                    "unity_SpecCube0_HDR",
                    "unity_SHAr",
                    "unity_SHAg",
                };
                var props = new Dictionary<int, object>();
                int rawUtf8PerDraw = 0;
                for (int i = 0; i < names.Length; i++)
                {
                    props[Shader.PropertyToID(names[i])] = (float)i;
                    rawUtf8PerDraw += Encoding.UTF8.GetByteCount(names[i]);
                }

                const int draws = 200;
                for (int i = 0; i < draws; i++)
                    GfxStream.Draw(1, 0, 2, 0, Matrix4x4.identity, Color.white, properties: props);

                byte[] wire = GfxStream.CopyForTests(0);
                var decoded = Decode(wire);

                Assert.Equal(names.Length, decoded.Definitions.Count);
                Assert.Equal(draws, decoded.DrawPropNames.Count);
                foreach (var drawProps in decoded.DrawPropNames)
                    Assert.Equal(names.Length, drawProps.Count);

                // Inline UTF-8 would have spent draws * rawUtf8PerDraw extra name bytes.
                int savedBytes = (draws - 1) * rawUtf8PerDraw - names.Length * 9;
                Assert.True(savedBytes > 20_000, $"Expected >20KB savings, got {savedBytes}");
            }
            finally
            {
                GfxStream.Restore(saved);
                GfxStream.Flush();
            }
        }

        [Fact]
        public void FlushAndDirectLengthResetBothReEmitStringDefinitions()
        {
            var saved = GfxStream.Current;
            try
            {
                int id = Shader.PropertyToID("_InternResetControl");
                var props = new Dictionary<int, object> { [id] = 1.5f };

                // Stream 1
                GfxStream.Flush();
                GfxStream.Draw(1, 0, 2, 0, Matrix4x4.identity, Color.white, properties: props);
                var s1 = Decode(GfxStream.CopyForTests(0));
                Assert.Single(s1.Definitions);
                Assert.Equal("_InternResetControl", s1.Definitions[0].Value);

                // Stream 2 after Flush(): must re-emit DefineStringOp so the stream is self-contained.
                GfxStream.Flush();
                GfxStream.Draw(1, 0, 2, 0, Matrix4x4.identity, Color.white, properties: props);
                var s2 = Decode(GfxStream.CopyForTests(0));
                Assert.Single(s2.Definitions);
                Assert.Equal("_InternResetControl", s2.Definitions[0].Value);
                Assert.Equal("_InternResetControl", Assert.Single(Assert.Single(s2.DrawPropNames)));

                // Stream 3 after direct reflection reset of s_Length = 0 (without calling Flush).
                var lengthField = typeof(GfxStream).GetField("s_Length", BindingFlags.Static | BindingFlags.NonPublic);
                lengthField.SetValue(null, 0);
                GfxStream.Draw(1, 0, 2, 0, Matrix4x4.identity, Color.white, properties: props);
                var s3 = Decode(GfxStream.CopyForTests(0));
                Assert.Single(s3.Definitions);
                Assert.Equal("_InternResetControl", s3.Definitions[0].Value);
                Assert.Equal("_InternResetControl", Assert.Single(Assert.Single(s3.DrawPropNames)));

                // Stream 4: tiny initial DefineStringOp followed by reflection s_Length = 0 reset
                // and non-string commands (SetTarget + Camera) advancing s_Length far past the
                // old watermark before the next string-bearing command.
                GfxStream.Flush();
                int shortId = Shader.PropertyToID("a");
                var shortProps = new Dictionary<int, object> { [shortId] = 2f };
                GfxStream.GlobalFloat(shortId, 2f);
                Assert.True(GfxStream.RecordedLength < 32);

                lengthField.SetValue(null, 0);
                GfxStream.SetTarget(0, 0, 0, 0, 1);
                GfxStream.Camera(Matrix4x4.identity, Matrix4x4.identity);
                Assert.True(GfxStream.RecordedLength > 100);
                GfxStream.Draw(1, 0, 2, 0, Matrix4x4.identity, Color.white, properties: shortProps);
                var s4 = Decode(GfxStream.CopyForTests(0));
                Assert.Single(s4.Definitions);
                Assert.Equal("a", s4.Definitions[0].Value);
                Assert.Equal("a", Assert.Single(Assert.Single(s4.DrawPropNames)));
            }
            finally
            {
                GfxStream.Restore(saved);
                GfxStream.Flush();
            }
        }

        [Fact]
        public void AllStringBearingOpsHandleEmptyUnicodeLongAndComputeKeywords()
        {
            var saved = GfxStream.Current;
            try
            {
                GfxStream.Flush();
                string unicode = "_カラー_🎨";
                string longName = "_" + new string('x', 512);
                int unicodeId = Shader.PropertyToID(unicode);
                int longId = Shader.PropertyToID(longName);

                GfxStream.GlobalFloat("", 1f);
                GfxStream.GlobalFloat(unicodeId, 2f);
                GfxStream.GlobalInt(longId, 3);
                GfxStream.Keyword("SHADOWS_SOFT", true);
                GfxStream.Keyword("SHADOWS_SOFT", false);
                GfxStream.RenderPipeline("");
                GfxStream.RenderPipeline("UniversalPipeline");
                GfxStream.PassTags(new[] { "UniversalForward", "SRPDefaultUnlit" });
                GfxStream.Dispatch(
                    "Assets/Test/Sim.compute",
                    "CSMain",
                    new HashSet<string> { "USE_FP16", "USE_COLOR" },
                    4, 2, 1,
                    new List<GfxStream.DispatchProperty>
                    {
                        new GfxStream.DispatchProperty { Name = unicode, PropertyIdPlusOne = unicodeId + 1, Kind = GfxStream.FloatKind, Vector = new Vector4(7f, 0, 0, 0) },
                        new GfxStream.DispatchProperty { Name = "_DynamicComputeProp", Kind = GfxStream.IntKind, Int = 42 },
                    });

                var decoded = Decode(GfxStream.CopyForTests(0));
                // Empty string never emits a DefineStringOp (always built-in id 0).
                Assert.DoesNotContain(decoded.Definitions, def => def.Value.Length == 0);
                Assert.Equal(new[] { "", unicode, longName }, decoded.GlobalNames);
                Assert.Equal(new[] { ("SHADOWS_SOFT", true), ("SHADOWS_SOFT", false) }, decoded.Keywords);
                // SHADOWS_SOFT was used twice but defined only once.
                Assert.Single(decoded.Definitions, def => def.Value == "SHADOWS_SOFT");
                Assert.Equal(new[] { "", "UniversalPipeline" }, decoded.Pipelines);
                Assert.Equal(new[] { "UniversalForward", "SRPDefaultUnlit" }, Assert.Single(decoded.PassTagSets));

                var dispatch = Assert.Single(decoded.Dispatches);
                Assert.Equal("Assets/Test/Sim.compute", dispatch.File);
                Assert.Equal("CSMain", dispatch.Kernel);
                Assert.Contains("USE_FP16", dispatch.Keywords);
                Assert.Contains("USE_COLOR", dispatch.Keywords);
                Assert.Equal(new[] { unicode, "_DynamicComputeProp" }, dispatch.Props);
            }
            finally
            {
                GfxStream.PassTags(Array.Empty<string>());
                GfxStream.Restore(saved);
                GfxStream.Flush();
            }
        }

        [Fact]
        public void SteadyStateDrawsAllocateZeroManagedBytes()
        {
            var saved = GfxStream.Current;
            try
            {
                var props = new Dictionary<int, object>
                {
                    [Shader.PropertyToID("_SteadyColor")] = Color.red,
                    [Shader.PropertyToID("_SteadyFloat")] = 0.5f,
                    [Shader.PropertyToID("_SteadyVec")] = new Vector4(1, 2, 3, 4),
                    [Shader.PropertyToID("_SteadyInt")] = 7,
                };

                // Warm up the stream buffer capacity and property tables.
                GfxStream.Flush();
                for (int i = 0; i < 64; i++)
                    GfxStream.Draw(1, 0, 2, 0, Matrix4x4.identity, Color.white, properties: props);
                GfxStream.Flush();
                // Prime first draw after flush so DefineStringOp is also warm.
                GfxStream.Draw(1, 0, 2, 0, Matrix4x4.identity, Color.white, properties: props);

                long before = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 64; i++)
                    GfxStream.Draw(1, 0, 2, 0, Matrix4x4.identity, Color.white, properties: props);
                long after = GC.GetAllocatedBytesForCurrentThread();

                Assert.Equal(0L, after - before);
            }
            finally
            {
                GfxStream.Restore(saved);
                GfxStream.Flush();
            }
        }

        [Fact]
        public void PersistentSessionMode_AvoidsDuplicateDefinesAcrossFlushesAndResetsOnTeardown()
        {
            var saved = GfxStream.Current;
            bool prevForce = GfxStream.s_ForcePersistentStringsForTests;
            try
            {
                GfxStream.Flush();
                GfxStream.s_ForcePersistentStringsForTests = true;
                GfxStream.ResetSessionStrings();

                int propA = Shader.PropertyToID("_SessionPersistA");
                int propB = Shader.PropertyToID("_SessionPersistB");
                var props = new Dictionary<int, object> { [propA] = 1f };

                // Flush 1: defines propA once.
                GfxStream.Draw(1, 0, 2, 0, Matrix4x4.identity, Color.white, properties: props);
                byte[] wire1 = GfxStream.CopyForTests(0);
                var sessionTable = new Dictionary<uint, string> { [0] = string.Empty };
                var defs1 = CollectDefines(wire1, sessionTable);
                Assert.Single(defs1);
                Assert.Equal("_SessionPersistA", defs1[0].Value);
                uint idA = defs1[0].Key;
                GfxStream.Flush();

                // Flush 2 (mid-frame flush): propA is already known in the session -> ZERO DefineStringOp records!
                GfxStream.Draw(1, 0, 2, 0, Matrix4x4.identity, Color.white, properties: props);
                byte[] wire2 = GfxStream.CopyForTests(0);
                var defs2 = CollectDefines(wire2, sessionTable);
                Assert.Empty(defs2);
                Assert.Equal(idA, GfxStream.TryGetInternedPropertyId(propA));
                GfxStream.Flush();

                // Flush 3: introduces propB while reusing propA -> defines ONLY propB with next sequential ID.
                props[propB] = 2f;
                GfxStream.Draw(1, 0, 2, 0, Matrix4x4.identity, Color.white, properties: props);
                byte[] wire3 = GfxStream.CopyForTests(0);
                var defs3 = CollectDefines(wire3, sessionTable);
                Assert.Single(defs3);
                Assert.Equal(idA + 1, defs3[0].Key);
                Assert.Equal("_SessionPersistB", defs3[0].Value);
                GfxStream.Flush();

                // Session teardown reset: resets table back to ID 1 so propA is cleanly redefined.
                GfxStream.ResetSessionStrings();
                sessionTable.Clear();
                sessionTable[0] = string.Empty;
                GfxStream.GlobalFloat(propA, 3f);
                byte[] wire4 = GfxStream.CopyForTests(0);
                var defs4 = CollectDefines(wire4, sessionTable);
                Assert.Single(defs4);
                Assert.Equal(1u, defs4[0].Key);
                Assert.Equal("_SessionPersistA", defs4[0].Value);
                GfxStream.Flush();
            }
            finally
            {
                GfxStream.s_ForcePersistentStringsForTests = prevForce;
                GfxStream.ResetSessionStrings();
                GfxStream.Restore(saved);
                GfxStream.Flush();
            }
        }

        static List<KeyValuePair<uint, string>> CollectDefines(byte[] wire, Dictionary<uint, string> sessionTable)
        {
            var defs = new List<KeyValuePair<uint, string>>();
            int pos = 0;
            while (pos < wire.Length && wire[pos] == DefineStringOp)
            {
                pos++;
                uint id = BitConverter.ToUInt32(wire, pos); pos += 4;
                int len = (int)BitConverter.ToUInt32(wire, pos); pos += 4;
                string value = Encoding.UTF8.GetString(wire, pos, len); pos += len;
                Assert.Equal((uint)sessionTable.Count, id);
                sessionTable[id] = value;
                defs.Add(new KeyValuePair<uint, string>(id, value));
            }
            return defs;
        }
    }
}

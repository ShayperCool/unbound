using System;
using System.Collections.Generic;
using System.Linq;
using Unbound.Runtime;
using UnityEngine;
using Xunit;

namespace Unbound.Tests
{
    public class FieldCoverageTests
    {
        [Fact]
        public void StoppingAReadExposesTheFieldAndThereIsNoKeyLimit()
        {
            var body = YNode.MakeMap(Enumerable.Range(0, 100).Select(i => ("key" + i, YNode.MakeScalar("0"))).ToArray());
            List<string> Read(bool last)
            {
                FieldCoverage.Track(body);
                body.Int("key0");
                if (last) body.Int("key99");
                var paths = new List<string>();
                FieldCoverage.Leaves(body, "", paths);
                return paths;
            }
            Assert.Equal(new[] { "key0", "key99" }, Read(true));
            Assert.Equal(new[] { "key0" }, Read(false));
        }

        static void DeclaredBoth(YNode body)
        {
            body.Int("a");
            body.Int("b");
            DeclaredHelper(body, "nested");
        }
        static void DeclaredStopped(YNode body) => body.Int("a");
        static void DeclaredHelper(YNode body, string key) => body.Get(key)?.Int("value");
        static void DeclaredMatrix(YNode body)
        {
            for (int r = 0; r < 4; r++)
                for (int c = 0; c < 4; c++) body.Float($"e{r}{c}");
        }
        static void DeclaredIndexed(YNode body)
        {
            for (int i = 2; i < 6; i += 2) body.Int($"k{i}");
        }
        static void DeclaredCounted(YNode body)
        {
            for (int i = 0; i < body.Int("count"); i++) body.Int($"key{i}");
        }
        static void DeclaredDotted(YNode body) => body.Int("a.b");
        static void DeclaredEmpty(YNode body)
        {
            for (int i = 0; i < 0; i++) body.Int($"key{i}");
        }
        static void DeclaredPadded(YNode body)
        {
            for (int i = 9; i < 11; i++) body.Int($"p{i,2}");
        }
        static void DeclaredLeftAligned(YNode body)
        {
            for (int i = 0; i < 2; i++) body.Int($"q{i,-3}.");
        }
        static void DeclaredFormatted(YNode body)
        {
            for (int i = 3; i < 5; i++) body.Int($"f{i:D2}");
            for (short n = -1; n < 0; n++) body.Int($"h{n:X}");
            const string text = "5";
            body.Int($"t{text:D2}");
        }
        static void DeclaredPaddedCounted(YNode body)
        {
            for (int i = 0; i < body.Int("count"); i++) body.Int($"c{i,2}");
        }
        static void DeclaredPaddedArgument(YNode body) => DeclaredPaddedHelper(body, "x");
        static void DeclaredPaddedHelper(YNode body, string name) => body.Int($"{name,3}");

        /// <summary>Interpolated keys are formatted as string formatting formats them: alignment
        /// pads, an integer format applies at the operand's width and a string ignores it; a value
        /// known only as a pattern or a parameter cannot be padded and is declared unknown.</summary>
        [Fact]
        public void InterpolatedKeysKeepTheirAlignmentAndFormat()
        {
            string[] Fields(string method) => ReaderFieldSchema.Fields(typeof(FieldCoverageTests), method, method == nameof(DeclaredPaddedHelper) ? 2 : 1);
            Assert.Equal(new[] { "kp 9", "kp10" }, Fields(nameof(DeclaredPadded)).OrderBy(f => f, StringComparer.Ordinal));
            Assert.Equal(new[] { "kq0  .", "kq1  ." }, Fields(nameof(DeclaredLeftAligned)).OrderBy(f => f, StringComparer.Ordinal));
            Assert.Equal(new[] { "kf03", "kf04", "khFFFF", "kt5" }, Fields(nameof(DeclaredFormatted)).OrderBy(f => f, StringComparer.Ordinal));
            var counted = Fields(nameof(DeclaredPaddedCounted));
            Assert.Contains(counted, f => f.Contains("!unknown formatted interpolation"));
            var empty = new YNode { Kind = YKind.Map, Keys = Array.Empty<string>(), Values = Array.Empty<YNode>() };
            Assert.Throws<NotSupportedException>(() => ReaderFieldSchema.Consume(empty, counted));
            Assert.Contains(Fields(nameof(DeclaredPaddedArgument)), f => f.Contains("!unknown formatted interpolation"));
        }

        [Fact]
        public void GeneratedFieldsFollowReadersAndHelpersWithoutInvokingThem()
        {
            var body = UnityYaml.Parse("--- !u!4 &1\nTransform:\n  a: 0\n  b: 0\n  nested:\n    value: 2\n    extra: 0\n").Single().Body;
            List<string> Read(string method)
            {
                FieldCoverage.Track(body);
                ReaderFieldSchema.Consume(body, ReaderFieldSchema.Fields(typeof(FieldCoverageTests), method, 1));
                var paths = new List<string>();
                FieldCoverage.Leaves(body, "", paths);
                return paths;
            }
            Assert.Contains("b", Read(nameof(DeclaredBoth)));
            Assert.Contains("nested.value", Read(nameof(DeclaredBoth)));
            Assert.DoesNotContain("nested.extra", Read(nameof(DeclaredBoth)));
            Assert.DoesNotContain("b", Read(nameof(DeclaredStopped)));
            var matrix = YNode.MakeMap(("e33", YNode.MakeScalar("1")), ("e44", YNode.MakeScalar("1")));
            ReaderFieldSchema.Consume(matrix, ReaderFieldSchema.Fields(typeof(FieldCoverageTests), nameof(DeclaredMatrix), 1));
            Assert.True(matrix.Get("e33").CoverageRead);
            Assert.False(matrix.Get("e44").CoverageRead);
            var indexed = YNode.MakeMap(Enumerable.Range(0, 7).Select(i => ($"k{i}", YNode.MakeScalar("0"))).ToArray());
            ReaderFieldSchema.Consume(indexed, ReaderFieldSchema.Fields(typeof(FieldCoverageTests), nameof(DeclaredIndexed), 1));
            Assert.Equal(new[] { "k2", "k4" }, indexed.Keys.Where((key, i) => indexed.Values[i].CoverageRead));
            var counted = YNode.MakeMap(("key42", YNode.MakeScalar("0")), ("keyWrong", YNode.MakeScalar("0")));
            ReaderFieldSchema.Consume(counted, ReaderFieldSchema.Fields(typeof(FieldCoverageTests), nameof(DeclaredCounted), 1));
            Assert.True(counted.Values[0].CoverageRead);
            Assert.False(counted.Values[1].CoverageRead);
            Assert.Empty(ReaderFieldSchema.Fields(typeof(FieldCoverageTests), nameof(DeclaredEmpty), 1));
            var dotted = YNode.MakeMap(("a.b", YNode.MakeScalar("0")), ("a", YNode.MakeMap(("b", YNode.MakeScalar("0")))));
            ReaderFieldSchema.Consume(dotted, ReaderFieldSchema.Fields(typeof(FieldCoverageTests), nameof(DeclaredDotted), 1));
            var dottedReads = new List<string>();
            FieldCoverage.Leaves(dotted, "", dottedReads);
            Assert.Equal(new[] { "a\\.b" }, dottedReads);
        }

        [Fact]
        public void BuiltInDeclarationsReadNestedFieldsAndTheEnabledFlag()
        {
            var documents = new List<FieldCoverage.Input>();
            foreach (var pair in new[] { (4, "Transform", "{\"m_LocalPosition\":{\"x\":\"0\",\"y\":\"1\",\"extra\":\"2\"}}"), (81, "AudioListener", "{\"m_Enabled\":\"0\"}") })
                documents.Add(new FieldCoverage.Input { ClassId = pair.Item1, FileId = pair.Item1, TypeName = pair.Item2, Body = System.Text.Json.JsonDocument.Parse(pair.Item3).RootElement });
            var read = FieldCoverage.Report(documents);
            Assert.Null(read[0].Error);
            Assert.Contains("m_LocalPosition.x", read[0].Consumed);
            Assert.DoesNotContain("m_LocalPosition.extra", read[0].Consumed);
            Assert.Null(read[1].Error);
            Assert.Contains("m_Enabled", read[1].Consumed);
        }

        [Fact]
        public void ReferenceDependentFieldsAndCallbackInputsRemainDeclared()
        {
            var input = new List<FieldCoverage.Input>();
            foreach (var pair in new[] {
                (21, "Material", "{\"m_Parent\":{\"fileID\":\"1\"},\"m_ModifiedSerializedProperties\":\"1\"}"),
                (1839735485, "Tilemap", "{\"m_TileAssetArray\":[{\"m_Data\":{\"fileID\":\"0\",\"extra\":\"0\"}}],\"m_TileColorArray\":[{\"m_Data\":{\"r\":\"1\",\"extra\":\"0\"}}]}") })
                input.Add(new FieldCoverage.Input { ClassId = pair.Item1, FileId = pair.Item1, TypeName = pair.Item2, Body = System.Text.Json.JsonDocument.Parse(pair.Item3).RootElement });
            var result = FieldCoverage.Report(input);
            Assert.Null(result[0].Error);
            Assert.Contains("m_ModifiedSerializedProperties", result[0].Consumed);
            Assert.Null(result[1].Error);
            Assert.Contains("m_TileAssetArray[].m_Data.fileID", result[1].Consumed);
            Assert.Contains("m_TileColorArray[].m_Data.r", result[1].Consumed);
            Assert.DoesNotContain("m_TileColorArray[].m_Data.extra", result[1].Consumed);
        }

        [Fact]
        public void PrefabAttachmentHeadersMatchTheLoaderForObjectsAndComponents()
        {
            const string fields = "{\"m_GameObject\":{\"fileID\":\"7\"},\"m_PrefabInstance\":{\"fileID\":\"8\"},\"m_CorrespondingSourceObject\":{\"fileID\":\"9\",\"guid\":\"source\",\"type\":\"3\",\"extra\":\"0\"}}";
            var input = new List<FieldCoverage.Input>();
            foreach (int id in new[] { 1, 4, 81 }) input.Add(new FieldCoverage.Input { ClassId = id, FileId = id, Body = System.Text.Json.JsonDocument.Parse(fields).RootElement });
            foreach (var result in FieldCoverage.Report(input))
            {
                Assert.Null(result.Error);
                Assert.Contains("m_PrefabInstance.fileID", result.Consumed);
                Assert.Contains("m_CorrespondingSourceObject.fileID", result.Consumed);
                Assert.Contains("m_CorrespondingSourceObject.guid", result.Consumed);
                Assert.DoesNotContain("m_CorrespondingSourceObject.extra", result.Consumed);
            }
            var body = UnityYaml.Parse("--- !u!4 &4\nTransform:\n  m_GameObject: {fileID: 7}\n  m_PrefabInstance: {fileID: 8}\n  m_CorrespondingSourceObject: {fileID: 9, guid: source, type: 3}\n").Single().Body;
            var instance = new PrefabInstanceData { SourceGuid = "fallback" };
            var header = ObjectGraphBuilder.ReadComponentHeader(body, new Dictionary<long, PrefabInstanceData> { [8] = instance });
            Assert.Equal(7, header.Owner.FileId);
            Assert.Equal(9, header.Link.SourceFileId);
            Assert.Equal("source", header.Link.SourceGuid);
            Assert.Same(instance, header.Link.Instance);
        }

        [Fact]
        public void BundleScriptResolutionKeepsFileIdentityAndDoesNotChangeTheRuntimeRegistry()
        {
            var inputs = new List<FieldCoverage.Input>();
            void Add(int id, long fileId, string file, string json) => inputs.Add(new FieldCoverage.Input
            {
                ClassId = id, FileId = fileId, FileGuid = "bundle:" + file, Body = System.Text.Json.JsonDocument.Parse(json).RootElement,
            });
            Add(115, 1, "doctor-a", "{\"m_AssemblyName\":\"UnityEngine.CoreModule.dll\",\"m_Namespace\":\"UnityEngine\",\"m_ClassName\":\"MonoBehaviour\"}");
            Add(115, 1, "doctor-b", "{\"m_AssemblyName\":\"UnityEngine.CoreModule.dll\",\"m_Namespace\":\"UnityEngine\",\"m_ClassName\":\"ScriptableObject\"}");
            Add(114, 2, "doctor-a", "{\"m_Script\":{\"fileID\":\"1\"},\"m_Enabled\":\"0\"}");
            Add(114, 2, "doctor-b", "{\"m_Script\":{\"fileID\":\"1\"},\"m_Enabled\":\"0\"}");
            Add(114, 3, "doctor-b", "{\"m_Script\":{\"fileID\":\"1\",\"guid\":\"bundle:doctor-a\"},\"m_Enabled\":\"0\"}");
            var results = FieldCoverage.Report(inputs);
            Assert.All(results, result => Assert.Null(result.Error));
            Assert.Contains("m_Enabled", results[2].Consumed);
            Assert.DoesNotContain("m_Enabled", results[3].Consumed);
            Assert.Contains("m_Enabled", results[4].Consumed);
            Assert.Null(BundleFiles.Script(new ObjectRef(1, null, 0), "bundle:doctor-a"));
        }

        [Fact]
        public void EveryRegisteredReaderHasAGeneratedDeclaration()
        {
            var input = new List<FieldCoverage.Input>();
            foreach (var id in EngineTypes.RegisteredIds)
            {
                var reading = ClassCoverage.Classify(id, null).Reading;
                if (reading != ClassReading.Read && reading != ClassReading.Loader) continue;
                input.Add(new FieldCoverage.Input { ClassId = id, FileId = id, TypeName = "registered", Body = System.Text.Json.JsonDocument.Parse("{}").RootElement });
            }
            var issues = new List<string>();
            foreach (var result in FieldCoverage.Report(input))
                if (result.Error != null) issues.Add(result.FileId + ": " + result.Error);
            Assert.True(issues.Count == 0, string.Join("\n", issues));
        }

        [Serializable]
        class Nested { public int value; [NonSerialized] public int ignored; }
        class Script : MonoBehaviour, ISerializationCallbackReceiver
        {
            public Nested nested;
            public int[] values;
            [UnityEngine.Serialization.FormerlySerializedAs("old")] public int renamed;
            public Script() => throw new Exception("doctor constructed a script");
            public void OnBeforeSerialize() => throw new Exception("callback");
            public void OnAfterDeserialize() => throw new Exception("callback");
        }

        [Fact]
        public void ScriptCoverageUsesTheReadersMemberTableWithoutConstructorsOrCallbacks()
        {
            var body = UnityYaml.Parse("--- !u!114 &1\nMonoBehaviour:\n  old: 9\n  values: [1, 2]\n  nested:\n    value: 1\n    ignored: 2\n    extra: 3\n").Single().Body;
            FieldCoverage.Track(body);
            new YamlReader(null).ScanScriptObject(typeof(Script), body);
            var paths = new List<string>();
            FieldCoverage.Leaves(body, "", paths);
            Assert.Contains("old", paths);
            Assert.Contains("values[]", paths);
            Assert.Contains("nested.value", paths);
            Assert.DoesNotContain("nested.ignored", paths);
            Assert.DoesNotContain("nested.extra", paths);
        }

        class LargeCoverageScript : MonoBehaviour
        {
            public float[] samples;
            public Vector3[] points;
            public Color tint;
            public Rect area;
            public Bounds bounds;
            public GameObject target;
            [SerializeReference] public LargeCoverageManagedRefPayload[] refs;
        }

        [Fact]
        public void LargeArraysDeduplicateConsumedPathsAndScanPrimitivesWithoutBoxedReads()
        {
            const int scalarCount = 20_000;
            const int structCount = 2_000;
            var sb = new System.Text.StringBuilder();
            sb.Append("{\"samples\":[");
            for (int i = 0; i < scalarCount; i++) { if (i > 0) sb.Append(','); sb.Append("\"1.5\""); }
            sb.Append("],\"points\":[");
            for (int i = 0; i < structCount; i++) { if (i > 0) sb.Append(','); sb.Append("{\"x\":\"1\",\"y\":\"2\",\"z\":\"3\",\"extra\":\"4\"}"); }
            sb.Append("],\"tint\":{\"r\":\"1\",\"g\":\"0.5\",\"b\":\"0.25\",\"a\":\"1\"}");
            sb.Append(",\"area\":{\"x\":\"0\",\"y\":\"0\",\"width\":\"10\",\"height\":\"20\"}");
            sb.Append(",\"bounds\":{\"m_Center\":{\"x\":\"0\",\"y\":\"0\",\"z\":\"0\"},\"m_Extent\":{\"x\":\"1\",\"y\":\"1\",\"z\":\"1\"}}");
            sb.Append(",\"target\":{\"fileID\":\"0\"}");
            sb.Append(",\"refs\":[{\"rid\":\"100\"},{\"rid\":\"101\"}]");
            sb.Append(",\"references\":{\"RefIds\":[");
            sb.Append("{\"rid\":\"100\",\"type\":{\"class\":\"LargeCoverageManagedRefPayload\",\"ns\":\"Unbound.Tests\",\"asm\":\"UnityEngine.Tests\"},\"data\":{\"payloadValue\":\"7\",\"unused\":\"8\"}},");
            sb.Append("{\"rid\":\"101\",\"type\":{\"class\":\"LargeCoverageManagedRefPayload\",\"ns\":\"Unbound.Tests\",\"asm\":\"UnityEngine.Tests\"},\"data\":{\"payloadValue\":\"9\"}}");
            sb.Append("]}}");

            using var json = System.Text.Json.JsonDocument.Parse(sb.ToString());
            var body = YNode.FromJson(json.RootElement, track: true);
            new YamlReader(null).ScanScriptObject(typeof(LargeCoverageScript), body);
            var consumed = new List<string>();
            FieldCoverage.Leaves(body, "", consumed);
            Assert.Equal(consumed.Count, consumed.Distinct(StringComparer.Ordinal).Count());
            Assert.Contains("samples[]", consumed);
            Assert.Contains("points[].x", consumed);
            Assert.Contains("points[].y", consumed);
            Assert.Contains("points[].z", consumed);
            Assert.DoesNotContain("points[].extra", consumed);
            Assert.Contains("tint.r", consumed);
            Assert.Contains("area.width", consumed);
            Assert.Contains("bounds.m_Center.x", consumed);
            Assert.Contains("bounds.m_Extent.z", consumed);
            Assert.Contains("target.fileID", consumed);
            Assert.Contains("refs[].rid", consumed);
            Assert.Contains("references.RefIds[].rid", consumed);
            Assert.Contains("references.RefIds[].data.payloadValue", consumed);
            Assert.DoesNotContain("references.RefIds[].data.unused", consumed);
        }

        class OverlaidStructScript : MonoBehaviour
        {
            [UnityEngine.Serialization.FormerlySerializedAs("oldOffset")] public Vector3 offset;
            [UnityEngine.Serialization.FormerlySerializedAs("oldBox")] public Bounds box;
        }

        [Fact]
        public void FormerlySerializedAsOverlaidStructMarksSubfieldsRead()
        {
            var body = UnityYaml.Parse(
                "--- !u!114 &1\nMonoBehaviour:\n"
                + "  offset: {x: 1, y: 2, z: 3, extra: 4}\n"
                + "  oldOffset: {x: 9}\n"
                + "  box:\n    m_Center: {x: 0, y: 1, z: 2}\n    m_Extent: {x: 3, y: 4, z: 5}\n"
                + "  oldBox:\n    m_Center: {y: 8}\n"
            ).Single().Body;
            FieldCoverage.Track(body);
            new YamlReader(null).ScanScriptObject(typeof(OverlaidStructScript), body);
            var consumed = new List<string>();
            FieldCoverage.Leaves(body, "", consumed);
            Assert.Contains("oldOffset.x", consumed);
            Assert.Contains("offset.y", consumed);
            Assert.Contains("offset.z", consumed);
            Assert.DoesNotContain("offset.extra", consumed);
            Assert.Contains("box.m_Center.x", consumed);
            Assert.Contains("oldBox.m_Center.y", consumed);
            Assert.Contains("box.m_Center.z", consumed);
            Assert.Contains("box.m_Extent.x", consumed);
            Assert.Contains("box.m_Extent.y", consumed);
            Assert.Contains("box.m_Extent.z", consumed);
        }
    }

    [Serializable]
    internal sealed class LargeCoverageManagedRefPayload
    {
        public int payloadValue;
    }
}

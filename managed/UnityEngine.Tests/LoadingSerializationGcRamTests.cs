using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Serialization;
using Xunit;
using Xunit.Abstractions;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public class LoadingSerializationGcRamTests
    {
        readonly ITestOutputHelper m_Output;

        public LoadingSerializationGcRamTests(ITestOutputHelper output) => m_Output = output;

        public enum BenchRarity { Common = 0, Rare = 1, Epic = 2, Legendary = 3 }

        [Serializable]
        public struct BenchItemEntry
        {
            public int id;
            public float weight;
            public bool active;
            public BenchRarity rarity;
            public string label;
            public Vector3 offset;
            public Quaternion rotation;
            public Color tint;
            public Object target;
        }

        [Serializable]
        public class BenchNestedNode
        {
            public string tag;
            public int count;
            public Vector2 uv;
            public BenchItemEntry primary;
        }

        [Serializable]
        public class BenchPolyBase
        {
            public int kind;
            [SerializeReference] public BenchPolyBase next;
        }

        [Serializable]
        public class BenchPolyDerived : BenchPolyBase
        {
            public string extra;
            public Vector3 point;
        }

        public class BenchRichComponent : MonoBehaviour, ISerializationCallbackReceiver
        {
            public int score;
            public float speed;
            public bool ready;
            public BenchRarity rarity;
            public string title;
            public Vector3 position;
            public Quaternion orientation;
            public Color color;
            public Color32 color32;
            public Rect viewport;
            public Bounds bounds;
            public Matrix4x4 matrix;
            public LayerMask mask;
            public BenchItemEntry inlineEntry;
            public BenchNestedNode nested;
            public List<BenchItemEntry> entryList;
            public BenchItemEntry[] entryArray;
            public List<int> hexInts;
            public BenchRarity[] hexEnums;
            public AnimationCurve curve;
            public Gradient gradient;
            public Matrix4x4[] matrices;
            [SerializeReference] public BenchPolyBase polyRoot;
            [SerializeReference] public List<BenchPolyBase> polyList;
            public Object linkedAsset;

            [NonSerialized] public int afterDeserializeCount;
            public void OnBeforeSerialize() { }
            public void OnAfterDeserialize() => afterDeserializeCount++;
        }

        public struct BenchDictPayload
        {
            public int id;
            public Object asset;
            public string tag;
        }

        public class BenchReachHolder : MonoBehaviour
        {
            public Dictionary<int, BenchDictPayload> map;
            public List<BenchDictPayload> list;
            public BenchDictPayload[] array;
            public BenchDictPayload inlinePayload;
        }

        public class BenchBlobAsset : ScriptableObject
        {
            public byte[] payload;
        }

        static byte[] BuildSceneUyb2Buffer(int goCount)
        {
            var stringList = new List<string>();
            var stringIds = new Dictionary<string, uint>(StringComparer.Ordinal);
            uint StrId(string s)
            {
                if (!stringIds.TryGetValue(s, out uint id))
                {
                    id = (uint)stringList.Count;
                    stringIds[s] = id;
                    stringList.Add(s);
                }
                return id;
            }

            // Pre-populate string table so we can stream documents directly.
            using var docStream = new MemoryStream(goCount * 512);
            using var dw = new BinaryWriter(docStream, Encoding.UTF8, leaveOpen: true);

            void WriteStrScalar(string s)
            {
                dw.Write((byte)YKind.Scalar);
                dw.Write(StrId(s));
            }

            void WriteNullRef()
            {
                dw.Write((byte)YKind.Map);
                dw.Write(1u);
                dw.Write(StrId("fileID"));
                WriteStrScalar("0");
            }

            void WriteLocalRef(long fid)
            {
                dw.Write((byte)YKind.Map);
                dw.Write(1u);
                dw.Write(StrId("fileID"));
                dw.Write((byte)4); // inline scalar
                var b = Encoding.UTF8.GetBytes(fid.ToString());
                dw.Write((uint)b.Length);
                dw.Write(b);
            }

            void WriteVec3(string x, string y, string z)
            {
                dw.Write((byte)YKind.Map);
                dw.Write(3u);
                dw.Write(StrId("x")); WriteStrScalar(x);
                dw.Write(StrId("y")); WriteStrScalar(y);
                dw.Write(StrId("z")); WriteStrScalar(z);
            }

            void WriteQuat(string x, string y, string z, string w)
            {
                dw.Write((byte)YKind.Map);
                dw.Write(4u);
                dw.Write(StrId("x")); WriteStrScalar(x);
                dw.Write(StrId("y")); WriteStrScalar(y);
                dw.Write(StrId("z")); WriteStrScalar(z);
                dw.Write(StrId("w")); WriteStrScalar(w);
            }

            int totalDocs = goCount * 2;
            dw.Write((uint)totalDocs);
            for (int i = 0; i < goCount; i++)
            {
                long goId = 1000 + i * 10L;
                long trId = goId + 1;
                long parentTrId = i > 0 ? 1000 + ((i - 1) / 4) * 10L + 1 : 0;

                // GameObject doc
                dw.Write(EngineTypes.GameObjectId);
                dw.Write(goId);
                dw.Write((byte)0);
                dw.Write(StrId("GameObject"));
                dw.Write((byte)YKind.Map);
                dw.Write(10u);
                dw.Write(StrId("m_ObjectHideFlags")); WriteStrScalar("0");
                dw.Write(StrId("m_CorrespondingSourceObject")); WriteNullRef();
                dw.Write(StrId("m_PrefabInstance")); WriteNullRef();
                dw.Write(StrId("m_PrefabAsset")); WriteNullRef();
                dw.Write(StrId("m_Name")); WriteStrScalar($"Node_{i}");
                dw.Write(StrId("m_IsActive")); WriteStrScalar("1");
                dw.Write(StrId("m_Layer")); WriteStrScalar("0");
                dw.Write(StrId("m_TagString")); WriteStrScalar("Untagged");
                dw.Write(StrId("m_Icon")); WriteNullRef();
                dw.Write(StrId("m_Component"));
                dw.Write((byte)YKind.Seq);
                dw.Write(1u);
                dw.Write((byte)YKind.Map);
                dw.Write(1u);
                dw.Write(StrId("component"));
                WriteLocalRef(trId);

                // Transform doc
                dw.Write(EngineTypes.TransformId);
                dw.Write(trId);
                dw.Write((byte)0);
                dw.Write(StrId("Transform"));
                dw.Write((byte)YKind.Map);
                dw.Write(10u);
                dw.Write(StrId("m_ObjectHideFlags")); WriteStrScalar("0");
                dw.Write(StrId("m_CorrespondingSourceObject")); WriteNullRef();
                dw.Write(StrId("m_PrefabInstance")); WriteNullRef();
                dw.Write(StrId("m_PrefabAsset")); WriteNullRef();
                dw.Write(StrId("m_GameObject")); WriteLocalRef(goId);
                dw.Write(StrId("m_LocalRotation")); WriteQuat("0", "0", "0", "1");
                dw.Write(StrId("m_LocalPosition")); WriteVec3("0", "0", "0");
                dw.Write(StrId("m_LocalScale")); WriteVec3("1", "1", "1");
                dw.Write(StrId("m_Father"));
                if (parentTrId == 0) WriteNullRef();
                else WriteLocalRef(parentTrId);
                dw.Write(StrId("m_Children"));
                dw.Write((byte)YKind.Seq);
                dw.Write(0u);
            }

            using var finalMs = new MemoryStream();
            using (var fw = new BinaryWriter(finalMs, Encoding.UTF8, leaveOpen: true))
            {
                fw.Write(0x32425955u); // "UYB2"
                fw.Write((uint)stringList.Count);
                for (int i = 0; i < stringList.Count; i++)
                {
                    var b = Encoding.UTF8.GetBytes(stringList[i]);
                    fw.Write((uint)b.Length);
                    fw.Write(b);
                }
                docStream.Position = 0;
                docStream.CopyTo(finalMs);
            }
            return finalMs.ToArray();
        }

        static YNode BuildRichComponentBody(int entryCount, int hexCount, int curveKeys, int matrixCount)
        {
            static YNode MakeVec3(float x, float y, float z) => YNode.MakeMap(
                ("x", YNode.MakeScalar(x.ToString(System.Globalization.CultureInfo.InvariantCulture))),
                ("y", YNode.MakeScalar(y.ToString(System.Globalization.CultureInfo.InvariantCulture))),
                ("z", YNode.MakeScalar(z.ToString(System.Globalization.CultureInfo.InvariantCulture))));
            static YNode MakeQuat(float x, float y, float z, float w) => YNode.MakeMap(
                ("x", YNode.MakeScalar(x.ToString(System.Globalization.CultureInfo.InvariantCulture))),
                ("y", YNode.MakeScalar(y.ToString(System.Globalization.CultureInfo.InvariantCulture))),
                ("z", YNode.MakeScalar(z.ToString(System.Globalization.CultureInfo.InvariantCulture))),
                ("w", YNode.MakeScalar(w.ToString(System.Globalization.CultureInfo.InvariantCulture))));
            static YNode MakeColor(float r, float g, float b, float a) => YNode.MakeMap(
                ("r", YNode.MakeScalar(r.ToString(System.Globalization.CultureInfo.InvariantCulture))),
                ("g", YNode.MakeScalar(g.ToString(System.Globalization.CultureInfo.InvariantCulture))),
                ("b", YNode.MakeScalar(b.ToString(System.Globalization.CultureInfo.InvariantCulture))),
                ("a", YNode.MakeScalar(a.ToString(System.Globalization.CultureInfo.InvariantCulture))));
            static YNode MakeEntry(int idx) => YNode.MakeMap(
                ("id", YNode.MakeScalar(idx.ToString())),
                ("weight", YNode.MakeScalar("1.25")),
                ("active", YNode.MakeScalar((idx & 1) == 0 ? "1" : "0")),
                ("rarity", YNode.MakeScalar((idx % 4).ToString())),
                ("label", YNode.MakeScalar($"item_{idx}")),
                ("offset", MakeVec3(idx, idx * 0.5f, -idx)),
                ("rotation", MakeQuat(0f, 0f, 0f, 1f)),
                ("tint", MakeColor(1f, 0.5f, 0.25f, 1f)),
                ("target", YNode.MakeMap(("fileID", YNode.MakeScalar("0")))));

            var entries = new YNode[entryCount];
            for (int i = 0; i < entryCount; i++) entries[i] = MakeEntry(i);

            var intBytes = new byte[hexCount * 4];
            for (int i = 0; i < hexCount; i++)
                System.Buffers.Binary.BinaryPrimitives.WriteInt32LittleEndian(intBytes.AsSpan(i * 4, 4), i * 3);
            string hexInts = Convert.ToHexString(intBytes).ToLowerInvariant();

            var enumBytes = new byte[hexCount * 4];
            for (int i = 0; i < hexCount; i++)
                System.Buffers.Binary.BinaryPrimitives.WriteInt32LittleEndian(enumBytes.AsSpan(i * 4, 4), i % 4);
            string hexEnums = Convert.ToHexString(enumBytes).ToLowerInvariant();

            var keys = new YNode[curveKeys];
            for (int i = 0; i < curveKeys; i++)
            {
                float t = i / (float)Math.Max(1, curveKeys - 1);
                keys[i] = YNode.MakeMap(
                    ("time", YNode.MakeScalar(t.ToString(System.Globalization.CultureInfo.InvariantCulture))),
                    ("value", YNode.MakeScalar((t * t).ToString(System.Globalization.CultureInfo.InvariantCulture))),
                    ("inSlope", YNode.MakeScalar("0")),
                    ("outSlope", YNode.MakeScalar("0")),
                    ("tangentMode", YNode.MakeScalar("0")),
                    ("weightedMode", YNode.MakeScalar("0")),
                    ("inWeight", YNode.MakeScalar("0.33333334")),
                    ("outWeight", YNode.MakeScalar("0.33333334")));
            }
            var curveNode = YNode.MakeMap(
                ("m_Curve", new YNode { Kind = YKind.Seq, Items = keys }),
                ("m_PreInfinity", YNode.MakeScalar("2")),
                ("m_PostInfinity", YNode.MakeScalar("2")),
                ("m_RotationOrder", YNode.MakeScalar("4")));

            var gradNode = YNode.MakeMap(
                ("key0", MakeColor(1, 0, 0, 1)),
                ("key1", MakeColor(0, 1, 0, 1)),
                ("ctime0", YNode.MakeScalar("0")),
                ("ctime1", YNode.MakeScalar("65535")),
                ("atime0", YNode.MakeScalar("0")),
                ("atime1", YNode.MakeScalar("65535")),
                ("m_Mode", YNode.MakeScalar("0")),
                ("m_NumColorKeys", YNode.MakeScalar("2")),
                ("m_NumAlphaKeys", YNode.MakeScalar("2")));

            YNode MakeMatrix() => YNode.MakeMap(
                ("e00", YNode.MakeScalar("1")), ("e01", YNode.MakeScalar("0")), ("e02", YNode.MakeScalar("0")), ("e03", YNode.MakeScalar("1")),
                ("e10", YNode.MakeScalar("0")), ("e11", YNode.MakeScalar("1")), ("e12", YNode.MakeScalar("0")), ("e13", YNode.MakeScalar("2")),
                ("e20", YNode.MakeScalar("0")), ("e21", YNode.MakeScalar("0")), ("e22", YNode.MakeScalar("1")), ("e23", YNode.MakeScalar("3")),
                ("e30", YNode.MakeScalar("0")), ("e31", YNode.MakeScalar("0")), ("e32", YNode.MakeScalar("0")), ("e33", YNode.MakeScalar("1")));

            var mats = new YNode[matrixCount];
            for (int i = 0; i < matrixCount; i++) mats[i] = MakeMatrix();

            var refIds = new[]
            {
                YNode.MakeMap(
                    ("rid", YNode.MakeScalar("100")),
                    ("type", YNode.MakeMap(
                        ("class", YNode.MakeScalar("LoadingSerializationGcRamTests/BenchPolyDerived")),
                        ("ns", YNode.MakeScalar("UnityEngine.Tests")),
                        ("asm", YNode.MakeScalar(typeof(BenchPolyDerived).Assembly.GetName().Name)))),
                    ("data", YNode.MakeMap(
                        ("kind", YNode.MakeScalar("7")),
                        ("extra", YNode.MakeScalar("hello")),
                        ("point", MakeVec3(1, 2, 3)),
                        ("next", YNode.MakeMap(("rid", YNode.MakeScalar("100"))))))),
            };

            return YNode.MakeMap(
                ("score", YNode.MakeScalar("42")),
                ("speed", YNode.MakeScalar("3.5")),
                ("ready", YNode.MakeScalar("1")),
                ("rarity", YNode.MakeScalar("2")),
                ("title", YNode.MakeScalar("Benchmark")),
                ("position", MakeVec3(1, 2, 3)),
                ("orientation", MakeQuat(0, 0, 0, 1)),
                ("color", MakeColor(1, 0.5f, 0.25f, 1)),
                ("color32", YNode.MakeMap(("rgba", YNode.MakeScalar("4294967295")))),
                ("viewport", YNode.MakeMap(("x", YNode.MakeScalar("0")), ("y", YNode.MakeScalar("0")), ("width", YNode.MakeScalar("100")), ("height", YNode.MakeScalar("50")))),
                ("bounds", YNode.MakeMap(("m_Center", MakeVec3(0, 1, 0)), ("m_Extent", MakeVec3(2, 2, 2)))),
                ("matrix", MakeMatrix()),
                ("mask", YNode.MakeMap(("m_Bits", YNode.MakeScalar("7")))),
                ("inlineEntry", MakeEntry(999)),
                ("nested", YNode.MakeMap(
                    ("tag", YNode.MakeScalar("nested")),
                    ("count", YNode.MakeScalar("5")),
                    ("uv", YNode.MakeMap(("x", YNode.MakeScalar("0.5")), ("y", YNode.MakeScalar("0.5")))),
                    ("primary", MakeEntry(1000)))),
                ("entryList", new YNode { Kind = YKind.Seq, Items = entries }),
                ("entryArray", new YNode { Kind = YKind.Seq, Items = entries }),
                ("hexInts", YNode.MakeScalar(hexInts)),
                ("hexEnums", YNode.MakeScalar(hexEnums)),
                ("curve", curveNode),
                ("gradient", gradNode),
                ("matrices", new YNode { Kind = YKind.Seq, Items = mats }),
                ("polyRoot", YNode.MakeMap(("rid", YNode.MakeScalar("100")))),
                ("polyList", new YNode { Kind = YKind.Seq, Items = new[] { YNode.MakeMap(("rid", YNode.MakeScalar("100"))) } }),
                ("linkedAsset", YNode.MakeMap(("fileID", YNode.MakeScalar("0")))),
                ("references", YNode.MakeMap(("RefIds", new YNode { Kind = YKind.Seq, Items = refIds }))));
        }

        internal static byte[] BuildSiczMeshTexturePayload(int vertexCount, int indexCount, int texWidth, int texHeight)
        {
            using var bodyMs = new MemoryStream();
            using (var bw = new BinaryWriter(bodyMs, Encoding.UTF8, leaveOpen: true))
            {
                bw.Write(2); // standaloneCount: 1 Mesh + 1 Texture2D

                // Mesh (fileId = 100)
                bw.Write((byte)ScriptedArtifactReader.ObjectKind.Mesh);
                bw.Write(100L);
                bw.Write("BenchMesh");
                bw.Write((uint)HideFlags.None);
                bw.Write(true); // isReadable
                bw.Write((int)IndexFormat.UInt32);
                // Bounds (center, size)
                for (int i = 0; i < 6; i++) bw.Write(1f);
                var verts = new Vector3[vertexCount];
                var norms = new Vector3[vertexCount];
                var tangs = new Vector4[vertexCount];
                var uvs = new Vector4[vertexCount];
                for (int i = 0; i < vertexCount; i++)
                {
                    verts[i] = new Vector3(i, i * 0.5f, 0f);
                    norms[i] = Vector3.up;
                    tangs[i] = new Vector4(1, 0, 0, 1);
                    uvs[i] = new Vector4(0.5f, 0.5f, 0, 0);
                }
                ScriptedArtifactReader.WriteBlittableArray(bw, verts);
                ScriptedArtifactReader.WriteBlittableArray(bw, norms);
                ScriptedArtifactReader.WriteBlittableArray(bw, tangs);
                ScriptedArtifactReader.WriteBlittableArray<Color32>(bw, null);
                for (int c = 0; c < 8; c++)
                {
                    bw.Write(c == 0 ? 2 : 0);
                    ScriptedArtifactReader.WriteBlittableArray(bw, c == 0 ? uvs : null);
                }
                bw.Write(0); // metricLen
                ScriptedArtifactReader.WriteBlittableArray<BoneWeight>(bw, null);
                ScriptedArtifactReader.WriteBlittableArray<Matrix4x4>(bw, null);
                bw.Write(1); // subMeshCount
                bw.Write((int)MeshTopology.Triangles);
                bw.Write(0); bw.Write(0);
                for (int i = 0; i < 6; i++) bw.Write(1f);
                bw.Write(0); bw.Write(vertexCount);
                var indices = new int[indexCount];
                for (int i = 0; i < indexCount; i++) indices[i] = i % vertexCount;
                ScriptedArtifactReader.WriteBlittableArray(bw, indices);
                bw.Write(0); // blendCount
                bw.Write(-1); // layoutLen
                bw.Write(true); // hasPos
                ScriptedArtifactReader.WriteBlittableArray<uint>(bw, null);
                bw.Write(0u); // rootBoneHash
                bw.Write(0); // compression
                bw.Write(0); // packedCount

                // Texture2D (fileId = 200)
                bw.Write((byte)ScriptedArtifactReader.ObjectKind.Texture2D);
                bw.Write(200L);
                bw.Write("BenchTex");
                bw.Write((uint)HideFlags.None);
                bw.Write((byte)Texture2D.ArtifactPixelStorage.RawBytes);
                bw.Write(texWidth);
                bw.Write(texHeight);
                bw.Write(1); // mipCount
                bw.Write((int)TextureFormat.RGBA32);
                bw.Write((int)TextureFormat.RGBA32);
                bw.Write(1); // sourceMips
                bw.Write(false); // linear
                bw.Write(true); // isReadable
                bw.Write(0); // usageMode
                bw.Write(false); // alphaIsTransparency
                bw.Write(false); // ignoreMipmapLimit
                bw.Write(""); // mipmapLimitGroupName
                bw.Write((int)FilterMode.Bilinear);
                bw.Write((int)TextureWrapMode.Repeat);
                bw.Write((int)TextureWrapMode.Repeat);
                bw.Write((int)TextureWrapMode.Repeat);
                bw.Write(1); // aniso
                bw.Write(0f); // mipBias
                var pixels = new byte[texWidth * texHeight * 4];
                for (int i = 0; i < pixels.Length; i++) pixels[i] = (byte)(i & 255);
                bw.Write(pixels.Length);
                bw.Write(pixels);

                bw.Write(""); // hierarchyYaml
                bw.Write(0); // hierarchyFlags
            }
            var body = bodyMs.ToArray();

            using var outerMs = new MemoryStream();
            using (var fw = new BinaryWriter(outerMs, Encoding.UTF8, leaveOpen: true))
            {
                fw.Write(ScriptedArtifactReader.PayloadMagic);
                fw.Write(ScriptedArtifactReader.PayloadVersion);
                fw.Write(100L);
                fw.Write("BenchMesh");
                fw.Write(0); // builtinCount
                fw.Write(body.Length);
                fw.Write(body);
            }
            return ScriptedArtifactReader.CompressPayload(outerMs.ToArray());
        }

        [Fact]
        public unsafe void BenchmarkAllHotspots()
        {
            // 1. YNode UYB2 Decode
            var uyb2 = BuildSceneUyb2Buffer(500);
            fixed (byte* ptr = uyb2)
            {
                _ = YBinary.DecodeDocuments(ptr, uyb2.Length); // warmup
            }
            GC.Collect(2, GCCollectionMode.Forced, true);
            long memBeforeDocs = GC.GetTotalMemory(true);
            var retainedBatch = new List<YDocument>[5];
            fixed (byte* ptr = uyb2)
            {
                for (int i = 0; i < retainedBatch.Length; i++)
                    retainedBatch[i] = YBinary.DecodeDocuments(ptr, uyb2.Length);
            }
            GC.Collect(2, GCCollectionMode.Forced, true);
            long retainedY = (GC.GetTotalMemory(true) - memBeforeDocs) / retainedBatch.Length;
            GC.KeepAlive(retainedBatch);
            retainedBatch = null;
            GC.Collect(2, GCCollectionMode.Forced, true);

            AllocationMeasurement.EmptyAllocationContext();
            long allocBeforeY = GC.GetAllocatedBytesForCurrentThread();
            var sw = Stopwatch.StartNew();
            const int yIters = 10;
            fixed (byte* ptr = uyb2)
            {
                for (int i = 0; i < yIters; i++)
                    _ = YBinary.DecodeDocuments(ptr, uyb2.Length);
            }
            sw.Stop();
            long allocY = (GC.GetAllocatedBytesForCurrentThread() - allocBeforeY) / yIters;
            double msY = sw.Elapsed.TotalMilliseconds / yIters;
            m_Output.WriteLine($"BENCH_YNODE_UYB2_500GO: alloc={allocY:N0} B, retained={retainedY:N0} B, time={msY:F3} ms");
            // Baseline before optimization: alloc=1,309,484 B, retained=2,603,532 B
            Assert.True(allocY < 1_050_000, $"YNode UYB2 alloc regression: {allocY:N0} B (ceiling 1,050,000 B)");
            Assert.True(retainedY < 2_150_000, $"YNode UYB2 retained heap regression: {retainedY:N0} B (ceiling 2,150,000 B)");

            // 2. Serialization YamlReader
            var richBody = BuildRichComponentBody(entryCount: 250, hexCount: 2000, curveKeys: 64, matrixCount: 64);
            var resolver = new LoadedFile();
            var go = new GameObject("RichBench");
            var comp = go.AddComponent<BenchRichComponent>();
            var reader = new YamlReader(resolver);
            reader.ReadScriptObject(comp, richBody); // warmup
            Assert.Equal(250, comp.entryList.Count);
            Assert.Equal(250, comp.entryArray.Length);
            Assert.Equal(2000, comp.hexInts.Count);
            Assert.Equal(2000, comp.hexEnums.Length);
            Assert.Equal(64, comp.curve.length);
            Assert.Equal(64, comp.matrices.Length);
            Assert.NotNull(comp.polyRoot);
            Assert.Same(comp.polyRoot, comp.polyRoot.next);

            AllocationMeasurement.EmptyAllocationContext();
            long allocBeforeSer = GC.GetAllocatedBytesForCurrentThread();
            sw.Restart();
            const int serIters = 20;
            for (int i = 0; i < serIters; i++)
                reader.ReadScriptObject(comp, richBody);
            sw.Stop();
            long allocSer = (GC.GetAllocatedBytesForCurrentThread() - allocBeforeSer) / serIters;
            double msSer = sw.Elapsed.TotalMilliseconds / serIters;
            Assert.NotNull(comp.polyRoot);
            Assert.Same(comp.polyRoot, comp.polyRoot.next);
            Assert.Equal("hello", Assert.IsType<BenchPolyDerived>(comp.polyRoot).extra);
            Assert.Single(comp.polyList);
            Assert.Same(comp.polyRoot, comp.polyList[0]);
            Object.DestroyImmediate(go);
            m_Output.WriteLine($"BENCH_SERIALIZATION_RICH: alloc={allocSer:N0} B, time={msSer:F3} ms");
            // Baseline before optimization: alloc=470,252 B, time=2.275 ms
            Assert.True(allocSer < 160_000, $"Serialization alloc regression: {allocSer:N0} B (ceiling 160,000 B)");

            // 3. ScriptedArtifactReader (SICZ Mesh + Texture2D)
            var sicz = BuildSiczMeshTexturePayload(vertexCount: 10000, indexCount: 30000, texWidth: 512, texHeight: 512);
            Assert.True(ScriptedArtifactReader.TryDeserialize(sicz, "Assets/Bench.sico", "bench000000000000000000000000000", out var warmFile, out var warmErr), warmErr);
            foreach (var o in warmFile.Objects.Values) Object.DestroyImmediate(o, true);

            AllocationMeasurement.EmptyAllocationContext();
            long allocBeforeSico = GC.GetAllocatedBytesForCurrentThread();
            sw.Restart();
            const int sicoIters = 5;
            for (int i = 0; i < sicoIters; i++)
            {
                Assert.True(ScriptedArtifactReader.TryDeserialize(sicz, "Assets/Bench.sico", "bench000000000000000000000000000", out var f, out var err), err);
                foreach (var o in f.Objects.Values) Object.DestroyImmediate(o, true);
            }
            sw.Stop();
            long allocSico = (GC.GetAllocatedBytesForCurrentThread() - allocBeforeSico) / sicoIters;
            double msSico = sw.Elapsed.TotalMilliseconds / sicoIters;
            m_Output.WriteLine($"BENCH_SCRIPTED_ARTIFACT_SICZ: alloc={allocSico:N0} B, time={msSico:F3} ms");
            // Baseline before optimization: alloc=10,889,152 B, time=6.162 ms
            Assert.True(allocSico < 3_000_000, $"ScriptedArtifactReader SICZ alloc regression: {allocSico:N0} B (ceiling 3,000,000 B)");

            // 4. AssetReachability.Walk & UnloadUnused over 1000 GameObjects + Dictionaries + 200 unreachable assets
            var sceneGos = new List<GameObject>(1000);
            var keptAssets = new List<Object>(50);
            var keptGuids = new List<string>(50);
            for (int i = 0; i < 50; i++)
            {
                string g = $"aaaa000000000000000000000000{i:x4}";
                var so = ScriptableObject.CreateInstance<BenchBlobAsset>();
                so.IsPersistentAsset = true;
                so.m_InNativeFile = true;
                so.payload = new byte[4096];
                var lf = new LoadedFile { Guid = g, Path = $"Assets/Kept_{i}.asset", MainObject = so };
                lf.Objects[11400000] = so;
                AssetDatabaseRuntime.AddLoaded(lf);
                keptAssets.Add(so);
                keptGuids.Add(g);
            }
            for (int i = 0; i < 1000; i++)
            {
                var gObj = new GameObject($"ReachGO_{i}");
                var h = gObj.AddComponent<BenchReachHolder>();
                h.map = new Dictionary<int, BenchDictPayload>(8);
                h.list = new List<BenchDictPayload>(4);
                h.array = new BenchDictPayload[4];
                var target = keptAssets[i % keptAssets.Count];
                for (int k = 0; k < 4; k++)
                {
                    var p = new BenchDictPayload { id = k, asset = target, tag = "k" };
                    h.map[k] = p;
                    h.list.Add(p);
                    h.array[k] = p;
                }
                h.inlinePayload = new BenchDictPayload { id = 99, asset = target, tag = "in" };
                sceneGos.Add(gObj);
            }
            try
            {
                // 4a. Isolated graph walk over our 1,000 GameObjects + Dictionaries + Lists + Struct arrays
                // (immune to other tests' leftover objects in ObjectRegistry).
                var sentinel = ScriptableObject.CreateInstance<BenchBlobAsset>();
                sentinel.IsPersistentAsset = true;
                var sentinelSet = new HashSet<Object>(ReferenceEqualityComparer.Instance) { sentinel };
                try
                {
                    Assert.False(AssetDatabaseRuntime.Reachability.ObjectsReferenceAny(sceneGos, sentinelSet)); // warmup
                    AllocationMeasurement.EmptyAllocationContext();
                    long allocBeforeIso = GC.GetAllocatedBytesForCurrentThread();
                    sw.Restart();
                    const int isoIters = 10;
                    for (int i = 0; i < isoIters; i++)
                        Assert.False(AssetDatabaseRuntime.Reachability.ObjectsReferenceAny(sceneGos, sentinelSet));
                    sw.Stop();
                    long allocIso = (GC.GetAllocatedBytesForCurrentThread() - allocBeforeIso) / isoIters;
                    double msIso = sw.Elapsed.TotalMilliseconds / isoIters;
                    m_Output.WriteLine($"BENCH_REACHABILITY_ISO_1000GO: alloc={allocIso:N0} B, time={msIso:F3} ms");
                    // Zero-boxing compiled walkers over 1,000 GOs + 1,000 Dicts + 1,000 Lists + 1,000 Struct arrays
                    Assert.True(allocIso < 900_000, $"Reachability.ObjectsReferenceAny alloc regression: {allocIso:N0} B (ceiling 900,000 B)");
                }
                finally
                {
                    Object.DestroyImmediate(sentinel, true);
                }

                // 4b. Full-process Reachability.Walk (normalize by visited node count so full-suite runs
                // with other tests' live objects remain deterministic while still catching boxing regressions).
                int seenCount = AssetDatabaseRuntime.Reachability.Walk().Count; // warmup
                AllocationMeasurement.EmptyAllocationContext();
                long allocBeforeWalk = GC.GetAllocatedBytesForCurrentThread();
                sw.Restart();
                const int walkIters = 10;
                for (int i = 0; i < walkIters; i++)
                    seenCount = AssetDatabaseRuntime.Reachability.Walk().Count;
                sw.Stop();
                long allocWalk = (GC.GetAllocatedBytesForCurrentThread() - allocBeforeWalk) / walkIters;
                double msWalk = sw.Elapsed.TotalMilliseconds / walkIters;
                double bytesPerNode = seenCount > 0 ? (double)allocWalk / seenCount : 0;
                m_Output.WriteLine($"BENCH_REACHABILITY_WALK_1000GO: alloc={allocWalk:N0} B, seen={seenCount:N0}, B/node={bytesPerNode:F1}, time={msWalk:F3} ms");
                // Baseline before optimization: alloc=4,564,521 B (~570 B/node), time=15.330 ms
                Assert.True(bytesPerNode < 160.0, $"Reachability.Walk per-node alloc regression: {bytesPerNode:F1} B/node (alloc={allocWalk:N0} B, seen={seenCount:N0}, ceiling 160 B/node)");

                // UnloadUnused with 200 unreachable 64KB ScriptableObjects
                var unreachGuids = new List<string>(200);
                var unreachWeaks = new List<WeakReference<Object>>(200);
                RegisterUnreachableAssets(unreachGuids, unreachWeaks);
                GC.Collect(2, GCCollectionMode.Forced, true);
                long heapBeforeUnload = GC.GetTotalMemory(true);
                AllocationMeasurement.EmptyAllocationContext();
                long allocBeforeUnload = GC.GetAllocatedBytesForCurrentThread();
                sw.Restart();
                int unloaded = AssetDatabaseRuntime.UnloadUnused();
                sw.Stop();
                long allocUnload = GC.GetAllocatedBytesForCurrentThread() - allocBeforeUnload;
                GC.Collect(2, GCCollectionMode.Forced, true);
                long heapAfterUnload = GC.GetTotalMemory(true);
                int stillAlive = 0;
                foreach (var w in unreachWeaks) if (w.TryGetTarget(out _)) stillAlive++;
                double unloadBytesPerNode = seenCount > 0 ? (double)allocUnload / seenCount : 0;
                m_Output.WriteLine($"BENCH_UNLOAD_UNUSED_200ASSETS: unloaded={unloaded}, stillAlive={stillAlive}, alloc={allocUnload:N0} B, B/node={unloadBytesPerNode:F1}, reclaimed={heapBeforeUnload - heapAfterUnload:N0} B, time={sw.Elapsed.TotalMilliseconds:F3} ms");
                Assert.True(unloaded >= 200, $"Expected at least 200 unreachable assets unloaded, got {unloaded}.");
                Assert.Equal(0, stillAlive);
                // Baseline before optimization: alloc=4,724,192 B (~590 B/node)
                Assert.True(unloadBytesPerNode < 220.0, $"UnloadUnused per-node alloc regression: {unloadBytesPerNode:F1} B/node (alloc={allocUnload:N0} B, seen={seenCount:N0}, ceiling 220 B/node)");
                foreach (var g in unreachGuids) AssetDatabaseRuntime.Invalidate(g);
            }
            finally
            {
                foreach (var gObj in sceneGos) Object.DestroyImmediate(gObj);
                foreach (var g in keptGuids) AssetDatabaseRuntime.Invalidate(g);
                foreach (var a in keptAssets) if (!a.m_Destroyed) Object.DestroyImmediate(a, true);
            }

            // 5. OnAssetDestroyed scaling (500 persistent assets destroyed)
            var destroyAssets = new List<Object>(500);
            var destroyGuids = new List<string>(500);
            for (int i = 0; i < 500; i++)
            {
                string g = $"dddd000000000000000000000000{i:x4}";
                var so = ScriptableObject.CreateInstance<BenchBlobAsset>();
                so.IsPersistentAsset = true;
                var lf = new LoadedFile { Guid = g, Path = $"Assets/Dest_{i}.asset", MainObject = so };
                lf.Objects[11400000] = so;
                AssetDatabaseRuntime.AddLoaded(lf);
                destroyAssets.Add(so);
                destroyGuids.Add(g);
            }
            AllocationMeasurement.EmptyAllocationContext();
            long allocBeforeDestroy = GC.GetAllocatedBytesForCurrentThread();
            sw.Restart();
            for (int i = 0; i < destroyAssets.Count; i++)
                Object.DestroyImmediate(destroyAssets[i], true);
            sw.Stop();
            long allocDestroy = GC.GetAllocatedBytesForCurrentThread() - allocBeforeDestroy;
            foreach (var g in destroyGuids) AssetDatabaseRuntime.Invalidate(g);
            m_Output.WriteLine($"BENCH_ASSET_DESTROY_500: alloc={allocDestroy:N0} B, time={sw.Elapsed.TotalMilliseconds:F3} ms");
            Assert.Equal(0, allocDestroy);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void RegisterUnreachableAssets(List<string> guids, List<WeakReference<Object>> weaks)
        {
            for (int i = 0; i < 200; i++)
            {
                string g = $"bbbb000000000000000000000000{i:x4}";
                var so = ScriptableObject.CreateInstance<BenchBlobAsset>();
                so.IsPersistentAsset = true;
                so.m_InNativeFile = true;
                so.payload = new byte[65536];
                var lf = new LoadedFile { Guid = g, Path = $"Assets/Unreach_{i}.asset", MainObject = so };
                lf.Objects[11400000] = so;
                AssetDatabaseRuntime.AddLoaded(lf);
                guids.Add(g);
                weaks.Add(new WeakReference<Object>(so));
            }
        }

        // ------------------------------------------------------------------ Behavioral Parity & Edge-Case Controls

        public enum EnumSByte : sbyte { Neg = -12, Pos = 42 }
        public enum EnumByte : byte { A = 1, B = 200 }
        public enum EnumShort : short { Low = -1234, High = 3456 }
        public enum EnumUShort : ushort { X = 10, Y = 50000 }
        public enum EnumUInt : uint { Big = 3_000_000_000u }
        public enum EnumLong : long { NegBig = -5_000_000_000L }
        public enum EnumULong : ulong { Huge = 15_000_000_000_000UL }

        [Serializable]
        public struct CallbackStruct : ISerializationCallbackReceiver
        {
            public int rawValue;
            [NonSerialized] public int doubledInCallback;
            public void OnBeforeSerialize() { }
            public void OnAfterDeserialize() => doubledInCallback = rawValue * 2;
        }

        [Serializable]
        public struct InnerNestedStruct
        {
            [FormerlySerializedAs("legacyTag")]
            public string tag;
            public string missingString;
            public int[] missingArray;
            public List<int> missingList;
            public Object asset;
            [NonSerialized] public int nonSerializedSentinel;
        }

        [Serializable]
        public struct OuterNestedStruct
        {
            public int code;
            public InnerNestedStruct inner;
            public CallbackStruct callbackChild;
            [NonSerialized] public int outerSentinel;
        }

        public class ParityControlComponent : MonoBehaviour
        {
            public EnumSByte eSByte;
            public EnumByte eByte;
            public EnumShort eShort;
            public EnumUShort eUShort;
            public EnumUInt eUInt;
            public EnumLong eLong;
            public EnumULong eULong;

            public List<EnumByte> hexByteEnums;
            public EnumShort[] hexShortEnums;
            public List<bool> hexBools;
            public bool[] rawBytesBools;
            public List<int> rawBytesInts;
            public EnumULong[] seqULongEnums;
            public List<EnumSByte> seqSByteEnums;

            public Vector2Int v2i;
            public Vector3Int v3i;
            public RectInt rectInt;
            public BoundsInt boundsInt;
            public Hash128 hash;
            public PropertyName propName;

            public OuterNestedStruct outer = new OuterNestedStruct
            {
                outerSentinel = 777,
                inner = new InnerNestedStruct { nonSerializedSentinel = 888 },
            };
            public List<OuterNestedStruct> outerList;
            public CallbackStruct[] callbackArray;
            public List<CallbackStruct> callbackList;
        }

        [Fact]
        public void YamlReader_AllEnumTypes_PackedHex_NestedStructs_Callbacks_And_FillMissing_Parity()
        {
            var targetAsset = ScriptableObject.CreateInstance<BenchBlobAsset>();
            var resolver = new LoadedFile();
            resolver.Objects[555] = targetAsset;

            var body = YNode.MakeMap(
                ("eSByte", YNode.MakeScalar("-12")),
                ("eByte", YNode.MakeScalar("200")),
                ("eShort", YNode.MakeScalar("-1234")),
                ("eUShort", YNode.MakeScalar("50000")),
                ("eUInt", YNode.MakeScalar("3000000000")),
                ("eLong", YNode.MakeScalar("-5000000000")),
                ("eULong", YNode.MakeScalar("15000000000000")),
                // Packed hex strings
                ("hexByteEnums", YNode.MakeScalar("01c8")), // 1, 200
                ("hexShortEnums", YNode.MakeScalar("2efb800d")), // -1234 (0xFB2E LE), 3456 (0x0D80 LE)
                ("hexBools", YNode.MakeScalar("000102ff00")), // false, true, true (non-1 truthy!), true, false
                // Pre-decoded RawBytes (as produced by YBinary tag 5 / hex blobs)
                ("rawBytesBools", new YNode { Kind = YKind.Scalar, RawBytes = new byte[] { 0, 5, 0, 1 } }),
                ("rawBytesInts", new YNode { Kind = YKind.Scalar, RawBytes = new byte[] { 10, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF } }),
                // Seq enum collections
                ("seqULongEnums", new YNode { Kind = YKind.Seq, Items = new[] { YNode.MakeScalar("15000000000000") } }),
                ("seqSByteEnums", new YNode { Kind = YKind.Seq, Items = new[] { YNode.MakeScalar("-12"), YNode.MakeScalar("42") } }),
                // Additional built-in value types
                ("v2i", YNode.MakeMap(("x", YNode.MakeScalar("7")), ("y", YNode.MakeScalar("-3")))),
                ("v3i", YNode.MakeMap(("x", YNode.MakeScalar("1")), ("y", YNode.MakeScalar("2")), ("z", YNode.MakeScalar("3")))),
                ("rectInt", YNode.MakeMap(("x", YNode.MakeScalar("4")), ("y", YNode.MakeScalar("5")), ("width", YNode.MakeScalar("60")), ("height", YNode.MakeScalar("70")))),
                ("boundsInt", YNode.MakeMap(
                    ("m_Position", YNode.MakeMap(("x", YNode.MakeScalar("1")), ("y", YNode.MakeScalar("2")), ("z", YNode.MakeScalar("3")))),
                    ("m_Size", YNode.MakeMap(("x", YNode.MakeScalar("10")), ("y", YNode.MakeScalar("20")), ("z", YNode.MakeScalar("30")))))),
                ("hash", YNode.MakeMap(("Hash", YNode.MakeScalar("0123456789abcdef0123456789abcdef")))),
                ("propName", YNode.MakeScalar("MyProp")),
                // Inline nested struct: uses [FormerlySerializedAs("legacyTag")], omits missingString/missingArray/missingList,
                // has CallbackStruct child, and must preserve nonSerializedSentinel/outerSentinel!
                ("outer", YNode.MakeMap(
                    ("code", YNode.MakeScalar("99")),
                    ("inner", YNode.MakeMap(
                        ("legacyTag", YNode.MakeScalar("renamed-ok")),
                        ("asset", YNode.MakeMap(("fileID", YNode.MakeScalar("555")))))),
                    ("callbackChild", YNode.MakeMap(("rawValue", YNode.MakeScalar("21")))))),
                // Struct list with missing fields + asset ref + callback child
                ("outerList", new YNode
                {
                    Kind = YKind.Seq,
                    Items = new[]
                    {
                        YNode.MakeMap(
                            ("code", YNode.MakeScalar("101")),
                            ("inner", YNode.MakeMap(("legacyTag", YNode.MakeScalar("list-item")), ("asset", YNode.MakeMap(("fileID", YNode.MakeScalar("555")))))),
                            ("callbackChild", YNode.MakeMap(("rawValue", YNode.MakeScalar("15"))))),
                    }
                }),
                // Direct struct collections implementing ISerializationCallbackReceiver
                ("callbackArray", new YNode { Kind = YKind.Seq, Items = new[] { YNode.MakeMap(("rawValue", YNode.MakeScalar("7"))), YNode.MakeMap(("rawValue", YNode.MakeScalar("11"))) } }),
                ("callbackList", new YNode { Kind = YKind.Seq, Items = new[] { YNode.MakeMap(("rawValue", YNode.MakeScalar("13"))) } })
            );

            var go = new GameObject("ParityGO");
            try
            {
                var c = go.AddComponent<ParityControlComponent>();
                new YamlReader(resolver).ReadScriptObject(c, body);

                Assert.Equal(EnumSByte.Neg, c.eSByte);
                Assert.Equal(EnumByte.B, c.eByte);
                Assert.Equal(EnumShort.Low, c.eShort);
                Assert.Equal(EnumUShort.Y, c.eUShort);
                Assert.Equal(EnumUInt.Big, c.eUInt);
                Assert.Equal(EnumLong.NegBig, c.eLong);
                Assert.Equal(EnumULong.Huge, c.eULong);

                Assert.Equal(new[] { EnumByte.A, EnumByte.B }, c.hexByteEnums);
                Assert.Equal(new[] { EnumShort.Low, EnumShort.High }, c.hexShortEnums);
                Assert.Equal(new[] { false, true, true, true, false }, c.hexBools);
                Assert.Equal(new[] { false, true, false, true }, c.rawBytesBools);
                Assert.Equal(new[] { 10, -1 }, c.rawBytesInts);
                Assert.Equal(new[] { EnumULong.Huge }, c.seqULongEnums);
                Assert.Equal(new[] { EnumSByte.Neg, EnumSByte.Pos }, c.seqSByteEnums);

                Assert.Equal(new Vector2Int(7, -3), c.v2i);
                Assert.Equal(new Vector3Int(1, 2, 3), c.v3i);
                Assert.Equal(new RectInt(4, 5, 60, 70), c.rectInt);
                Assert.Equal(new BoundsInt(1, 2, 3, 10, 20, 30), c.boundsInt);
                Assert.Equal(Hash128.Parse("0123456789abcdef0123456789abcdef"), c.hash);
                Assert.Equal(new PropertyName("MyProp"), c.propName);

                // Inline struct: values read, [FormerlySerializedAs] applied, FillMissing initialized,
                // ISerializationCallbackReceiver ran on struct box before write-back, and non-serialized fields preserved!
                Assert.Equal(99, c.outer.code);
                Assert.Equal(777, c.outer.outerSentinel);
                Assert.Equal("renamed-ok", c.outer.inner.tag);
                Assert.Equal("", c.outer.inner.missingString);
                Assert.NotNull(c.outer.inner.missingArray);
                Assert.Empty(c.outer.inner.missingArray);
                Assert.NotNull(c.outer.inner.missingList);
                Assert.Empty(c.outer.inner.missingList);
                Assert.Same(targetAsset, c.outer.inner.asset);
                Assert.Equal(888, c.outer.inner.nonSerializedSentinel);
                Assert.Equal(21, c.outer.callbackChild.rawValue);
                Assert.Equal(42, c.outer.callbackChild.doubledInCallback);

                // Struct list element parity
                Assert.Single(c.outerList);
                Assert.Equal(101, c.outerList[0].code);
                Assert.Equal("list-item", c.outerList[0].inner.tag);
                Assert.Equal("", c.outerList[0].inner.missingString);
                Assert.Same(targetAsset, c.outerList[0].inner.asset);
                Assert.Equal(30, c.outerList[0].callbackChild.doubledInCallback);

                // Struct callback arrays & lists
                Assert.Equal(2, c.callbackArray.Length);
                Assert.Equal(14, c.callbackArray[0].doubledInCallback);
                Assert.Equal(22, c.callbackArray[1].doubledInCallback);
                Assert.Single(c.callbackList);
                Assert.Equal(26, c.callbackList[0].doubledInCallback);
            }
            finally
            {
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(targetAsset, true);
            }
        }

        [Fact]
        public void YamlReader_ReuseDoesNotRetainPreviousYNodeOrManagedReferences()
        {
            var resolver = new LoadedFile();
            var reader = new YamlReader(resolver);
            var (bodyRef, polyRef) = ReadOneAndDrop(reader, resolver);

            GC.Collect(2, GCCollectionMode.Forced, true);
            GC.WaitForPendingFinalizers();
            GC.Collect(2, GCCollectionMode.Forced, true);

            Assert.False(bodyRef.TryGetTarget(out _), "YamlReader retained previous YNode reference table after ReadScriptObject.");
            Assert.False(polyRef.TryGetTarget(out _), "YamlReader retained previous SerializeReference object after ReadScriptObject.");
            GC.KeepAlive(reader);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static (WeakReference<YNode>, WeakReference<BenchPolyBase>) ReadOneAndDrop(YamlReader reader, LoadedFile resolver)
        {
            var body = BuildRichComponentBody(entryCount: 4, hexCount: 8, curveKeys: 2, matrixCount: 2);
            var go = new GameObject("TransientReaderGO");
            var comp = go.AddComponent<BenchRichComponent>();
            reader.ReadScriptObject(comp, body);
            Assert.NotNull(comp.polyRoot);
            var bodyWeak = new WeakReference<YNode>(body);
            var polyWeak = new WeakReference<BenchPolyBase>(comp.polyRoot);
            Object.DestroyImmediate(go);
            return (bodyWeak, polyWeak);
        }

        [Fact]
        public void SceneLoader_LoadInto_And_LoadPrepared_ReleaseTransientYNodeGraph()
        {
            // 1. LoadInto must drop the parsed YDocument/YNode tree BEFORE Awake/OnEnable run
            // (ReadAndBuildInto frame exits before FinishLoadPrepared/ActivateRoots).
            WeakReference<YNode> loadIntoWeak = null;
            bool loadIntoCollectedBeforeAwake = false;
            var scene1 = SceneRegistry.Create("TransientYNodeLoadInto", "Assets/GcCheckLoadInto.unity", -1);
            var prevReader = SceneLoader.DocumentReader;
            try
            {
                SceneLoader.DocumentReader = _ => CreateTransientSceneDocuments(out loadIntoWeak);
                SceneLoader.LoadInto(scene1, beforeAwake: () =>
                {
                    GC.Collect(2, GCCollectionMode.Forced, true);
                    GC.WaitForPendingFinalizers();
                    GC.Collect(2, GCCollectionMode.Forced, true);
                    loadIntoCollectedBeforeAwake = !loadIntoWeak.TryGetTarget(out _);
                });
                Assert.True(loadIntoCollectedBeforeAwake, "SceneLoader.LoadInto retained the parsed YDocument/YNode tree during Awake.");
            }
            finally
            {
                SceneLoader.DocumentReader = prevReader;
                foreach (var root in new List<GameObject>(scene1.Roots))
                    Object.DestroyImmediate(root);
                SceneRegistry.Forget(scene1);
            }

            // 2. LoadPrepared must retain zero references to the YDocument/YNode tree on the
            // live SceneData, LoadedFile, or instantiated GameObjects after load completes.
            var scene2 = SceneRegistry.Create("TransientYNodePrepared", "Assets/GcCheckPrepared.unity", -1);
            try
            {
                WeakReference<YNode> preparedWeak = InvokeLoadPreparedWithTransientDocs(scene2);
                GC.Collect(2, GCCollectionMode.Forced, true);
                GC.WaitForPendingFinalizers();
                GC.Collect(2, GCCollectionMode.Forced, true);
                Assert.Single(scene2.Roots);
                Assert.False(preparedWeak.TryGetTarget(out _), "SceneLoader.LoadPrepared retained a YNode reference on the loaded scene.");
            }
            finally
            {
                foreach (var root in new List<GameObject>(scene2.Roots))
                    Object.DestroyImmediate(root);
                SceneRegistry.Forget(scene2);
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference<YNode> InvokeLoadPreparedWithTransientDocs(SceneData scene)
        {
            var docs = CreateTransientSceneDocuments(out var docBodyWeak);
            SceneLoader.LoadPrepared(scene, docs);
            return docBodyWeak;
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static List<YDocument> CreateTransientSceneDocuments(out WeakReference<YNode> docBodyWeak)
        {
            var goBody = YNode.MakeMap(
                ("m_Name", YNode.MakeScalar("GcCheckRoot")),
                ("m_IsActive", YNode.MakeScalar("1")),
                ("m_Component", new YNode
                {
                    Kind = YKind.Seq,
                    Items = new[] { YNode.MakeMap(("component", YNode.MakeMap(("fileID", YNode.MakeScalar("200"))))) }
                }));
            var trBody = YNode.MakeMap(
                ("m_GameObject", YNode.MakeMap(("fileID", YNode.MakeScalar("100")))),
                ("m_Father", YNode.MakeMap(("fileID", YNode.MakeScalar("0")))),
                ("m_Children", new YNode { Kind = YKind.Seq, Items = Array.Empty<YNode>() }));
            docBodyWeak = new WeakReference<YNode>(goBody);
            return new List<YDocument>
            {
                new YDocument { ClassId = 1, FileId = 100, TypeName = "GameObject", Body = goBody },
                new YDocument { ClassId = 4, FileId = 200, TypeName = "Transform", Body = trBody },
            };
        }

        [Fact]
        public void ScriptedArtifactReader_Sicz_RoundTripFidelity_And_TruncatedPayloadError()
        {
            var sicz = BuildSiczMeshTexturePayload(vertexCount: 128, indexCount: 384, texWidth: 16, texHeight: 16);
            Assert.True(ScriptedArtifactReader.TryDeserialize(sicz, "Assets/Fidelity.sico", "fide0000000000000000000000000001", out var file, out var err), err);
            try
            {
                Assert.Equal(2, file.Objects.Count);
                var mesh = Assert.IsType<Mesh>(file.Objects[100]);
                Assert.Equal(128, mesh.vertexCount);
                Assert.Equal(384, mesh.triangles.Length);
                Assert.Equal(new Vector3(1f, 0.5f, 0f), mesh.vertices[1]);
                Assert.Equal(Vector3.up, mesh.normals[1]);

                var tex = Assert.IsType<Texture2D>(file.Objects[200]);
                Assert.Equal(16, tex.width);
                Assert.Equal(16, tex.height);
                var raw = tex.GetRawTextureData();
                Assert.Equal(16 * 16 * 4, raw.Length);
                Assert.Equal(0, raw[0]);
                Assert.Equal(3, raw[3]);
            }
            finally
            {
                foreach (var o in file.Objects.Values) Object.DestroyImmediate(o, true);
            }

            // Truncated compressed SICZ payload must fail cleanly with a clear error message.
            var truncated = new byte[Math.Min(24, sicz.Length - 1)];
            Buffer.BlockCopy(sicz, 0, truncated, 0, truncated.Length);
            Assert.False(ScriptedArtifactReader.TryDeserialize(truncated, "Assets/Bad.sico", "fide0000000000000000000000000002", out var badFile, out var badErr));
            Assert.Null(badFile);
            Assert.False(string.IsNullOrEmpty(badErr));
        }

        [Serializable]
        public struct DeepInnerRef
        {
            public Object asset;
        }

        [Serializable]
        public struct DeepOuterRef
        {
            public DeepInnerRef inner;
        }

        public class DeepReachHolder : MonoBehaviour
        {
            public Dictionary<int, DeepOuterRef> dictRef;
            public List<DeepOuterRef> listRef;
            public DeepOuterRef[] arrayRef;
            public DeepOuterRef inlineRef;
            public object boxedRef;
        }

        [Fact]
        public void Reachability_And_UnloadUnused_PreserveStructContainerRefs_DontUnloadFlag_And_ClearAliasesOnDestroy()
        {
            string guidDict = "cc010000000000000000000000000001";
            string guidList = "cc010000000000000000000000000002";
            string guidArr = "cc010000000000000000000000000003";
            string guidInline = "cc010000000000000000000000000004";
            string guidBoxed = "cc010000000000000000000000000005";
            string guidFlagged = "cc010000000000000000000000000006";
            string guidDead = "cc010000000000000000000000000007";
            string guidAlias = "cc010000000000000000000000000008";

            static BenchBlobAsset MakeAsset(string guid, HideFlags flags = HideFlags.None)
            {
                var so = ScriptableObject.CreateInstance<BenchBlobAsset>();
                so.IsPersistentAsset = true;
                so.m_InNativeFile = true;
                so.hideFlags = flags;
                so.payload = new byte[1024];
                var lf = new LoadedFile { Guid = guid, Path = $"Assets/{guid}.asset", MainObject = so };
                lf.Objects[11400000] = so;
                AssetDatabaseRuntime.AddLoaded(lf);
                return so;
            }

            var aDict = MakeAsset(guidDict);
            var aList = MakeAsset(guidList);
            var aArr = MakeAsset(guidArr);
            var aInline = MakeAsset(guidInline);
            var aBoxed = MakeAsset(guidBoxed);
            var aFlagged = MakeAsset(guidFlagged, HideFlags.DontUnloadUnusedAsset);
            var deadWeak = CreateUnreachableAssetWeak(guidDead);

            var holderGo = new GameObject("DeepReachGO");
            try
            {
                var holder = holderGo.AddComponent<DeepReachHolder>();
                holder.dictRef = new Dictionary<int, DeepOuterRef> { [42] = new DeepOuterRef { inner = new DeepInnerRef { asset = aDict } } };
                holder.listRef = new List<DeepOuterRef> { new DeepOuterRef { inner = new DeepInnerRef { asset = aList } } };
                holder.arrayRef = new[] { new DeepOuterRef { inner = new DeepInnerRef { asset = aArr } } };
                holder.inlineRef = new DeepOuterRef { inner = new DeepInnerRef { asset = aInline } };
                holder.boxedRef = new DeepOuterRef { inner = new DeepInnerRef { asset = aBoxed } };

                // ObjectsReferenceAny control through Dictionary<int, NestedStruct>
                Assert.True(AssetDatabaseRuntime.Reachability.ObjectsReferenceAny(new Object[] { holderGo }, new HashSet<Object> { aDict }));
                Assert.True(AssetDatabaseRuntime.Reachability.ObjectsReferenceAny(new Object[] { holderGo }, new HashSet<Object> { aList }));
                Assert.True(AssetDatabaseRuntime.Reachability.ObjectsReferenceAny(new Object[] { holderGo }, new HashSet<Object> { aArr }));
                Assert.True(AssetDatabaseRuntime.Reachability.ObjectsReferenceAny(new Object[] { holderGo }, new HashSet<Object> { aInline }));
                Assert.True(AssetDatabaseRuntime.Reachability.ObjectsReferenceAny(new Object[] { holderGo }, new HashSet<Object> { aBoxed }));
                Assert.False(AssetDatabaseRuntime.Reachability.ObjectsReferenceAny(new Object[] { holderGo }, new HashSet<Object> { aFlagged }));

                int unloaded = AssetDatabaseRuntime.UnloadUnused();
                Assert.True(unloaded >= 1);

                // Every reachable asset + DontUnloadUnusedAsset stays loaded and intact
                Assert.True(AssetDatabaseRuntime.IsLoaded(guidDict));
                Assert.True(AssetDatabaseRuntime.IsLoaded(guidList));
                Assert.True(AssetDatabaseRuntime.IsLoaded(guidArr));
                Assert.True(AssetDatabaseRuntime.IsLoaded(guidInline));
                Assert.True(AssetDatabaseRuntime.IsLoaded(guidBoxed));
                Assert.True(AssetDatabaseRuntime.IsLoaded(guidFlagged));

                // Unreachable asset was detached and collected
                GC.Collect(2, GCCollectionMode.Forced, true);
                Assert.False(AssetDatabaseRuntime.IsLoaded(guidDead));
                Assert.False(deadWeak.TryGetTarget(out _));

                // O(1) OnAssetDestroyed alias cleanup control: register same asset under two fileIDs
                var aliased = ScriptableObject.CreateInstance<BenchBlobAsset>();
                aliased.IsPersistentAsset = true;
                int aliasInstanceId = aliased.GetInstanceID();
                var aliasFile = new LoadedFile { Guid = guidAlias, Path = "Assets/Alias.asset", MainObject = aliased };
                aliasFile.Objects[11400000] = aliased;
                aliasFile.Objects[687078895] = aliased;
                AssetDatabaseRuntime.AddLoaded(aliasFile);
                Assert.True(AssetDatabaseRuntime.HasPersistentId(aliasInstanceId));
                Object.DestroyImmediate(aliased, true);
                Assert.False(AssetDatabaseRuntime.HasPersistentId(aliasInstanceId));
                AssetDatabaseRuntime.Invalidate(guidAlias);
            }
            finally
            {
                Object.DestroyImmediate(holderGo);
                foreach (var g in new[] { guidDict, guidList, guidArr, guidInline, guidBoxed, guidFlagged, guidDead, guidAlias })
                    AssetDatabaseRuntime.Invalidate(g);
                foreach (var a in new Object[] { aDict, aList, aArr, aInline, aBoxed, aFlagged })
                    if (!a.m_Destroyed) Object.DestroyImmediate(a, true);
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference<Object> CreateUnreachableAssetWeak(string guid)
        {
            var so = ScriptableObject.CreateInstance<BenchBlobAsset>();
            so.IsPersistentAsset = true;
            so.m_InNativeFile = true;
            so.payload = new byte[8192];
            var lf = new LoadedFile { Guid = guid, Path = $"Assets/{guid}.asset", MainObject = so };
            lf.Objects[11400000] = so;
            AssetDatabaseRuntime.AddLoaded(lf);
            return new WeakReference<Object>(so);
        }

        [Serializable]
        public struct OmittedInnerStruct
        {
            public GameObject goRef;
            public string label;
            public List<int> nums;
        }

        [Serializable]
        public struct OuterStructWithNested
        {
            public int tag;
            public OmittedInnerStruct omittedInner;
            public OmittedInnerStruct presentInner;
        }

        public class NestedStructOmissionHolder : MonoBehaviour
        {
            public OuterStructWithNested outer;
        }

        [Fact]
        public void YamlReader_OmittedNestedStruct_DoesNotAssignUnityObjectPlaceholders()
        {
            var go = new GameObject("OmittedNestedStructGO");
            try
            {
                var comp = go.AddComponent<NestedStructOmissionHolder>();
                var body = YNode.MakeMap(
                    ("outer", YNode.MakeMap(
                        ("tag", YNode.MakeScalar("7")),
                        // omittedInner intentionally absent -> FillMissing path (no Unassigned placeholder)
                        // presentInner explicitly present as empty map -> ReadMembers path (Unassigned placeholder)
                        ("presentInner", YNode.MakeMap()))));
                var reader = new YamlReader(new LoadedFile());
                reader.ReadScriptObject(comp, body);

                Assert.Equal(7, comp.outer.tag);
                // Omitted nested struct: UnityObject remains true CLR null, while FillMissing initializes string/List.
                Assert.True((object)comp.outer.omittedInner.goRef == null,
                    "Omitted nested struct must not allocate Unassigned UnityObject placeholders.");
                Assert.Equal("", comp.outer.omittedInner.label);
                Assert.NotNull(comp.outer.omittedInner.nums);

                // Control: present nested struct with omitted UnityObject field DOES create an Unassigned placeholder.
                Assert.True((object)comp.outer.presentInner.goRef != null,
                    "Present nested struct with missing UnityObject field should receive an Unassigned placeholder.");
                Assert.Equal("", comp.outer.presentInner.label);
                Assert.NotNull(comp.outer.presentInner.nums);
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }

        [Serializable]
        public struct TextAssetContainerStruct
        {
            public TextAsset text;
        }

        public class TextAndDomainHolder : MonoBehaviour
        {
            public Dictionary<int, TextAssetContainerStruct> textMap;
            public object domainPayload;
        }

        [Fact]
        public void Reachability_WalkTargets_TextAssets_And_DomainContext_Modes_Parity()
        {
            var keptText = new TextAsset("kept");
            keptText.IsPersistentAsset = true;
            var otherText = new TextAsset("other");
            otherText.IsPersistentAsset = true;
            var go = new GameObject("WalkModesGO");
            try
            {
                var holder = go.AddComponent<TextAndDomainHolder>();
                holder.textMap = new Dictionary<int, TextAssetContainerStruct>
                {
                    [1] = new TextAssetContainerStruct { text = keptText },
                };

                // WalkTargets (WalkMode.TextAssets): finds TextAsset nested inside Dictionary<int, Struct>.
                var targets = new HashSet<Object>(ReferenceEqualityComparer.Instance) { keptText, otherText };
                var found = AssetDatabaseRuntime.Reachability.WalkTargets(targets);
                Assert.Contains(keptText, found);
                Assert.DoesNotContain(otherText, found);

                // ObjectsHoldDomainReference (WalkMode.DomainContext): negative and positive controls.
                var alc = new System.Runtime.Loader.AssemblyLoadContext("ReachabilityTestAlc", isCollectible: true);
                try
                {
                    holder.domainPayload = new Dictionary<int, object> { [0] = "plain" };
                    Assert.False(AssetDatabaseRuntime.Reachability.ObjectsHoldDomainReference(new Object[] { go }, alc));

                    var selfAlc = System.Runtime.Loader.AssemblyLoadContext.GetLoadContext(typeof(TextAndDomainHolder).Assembly);
                    Assert.True(AssetDatabaseRuntime.Reachability.ObjectsHoldDomainReference(new Object[] { go }, selfAlc));
                }
                finally
                {
                    alc.Unload();
                }
            }
            finally
            {
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(keptText, true);
                Object.DestroyImmediate(otherText, true);
            }
        }

        [Fact]
        public unsafe void YBinary_SharedInternedScalars_AreNeverMutatedByFieldCoverageTrack()
        {
            var uyb2 = BuildSceneUyb2Buffer(4);
            List<YDocument> docs;
            fixed (byte* ptr = uyb2)
                docs = YBinary.DecodeDocuments(ptr, uyb2.Length);

            var emptyBefore = YNode.EmptyScalar;
            Assert.False(emptyBefore.CoverageOn);

            foreach (var doc in docs)
                FieldCoverage.Track(doc.Body);

            // Tracking must clone/replace or skip shared static scalar singletons rather than setting CoverageOn on them.
            Assert.False(YNode.EmptyScalar.CoverageOn, "YNode.EmptyScalar shared singleton must never have CoverageOn mutated.");

            // Fresh decode after FieldCoverage.Track must yield untracked nodes.
            List<YDocument> fresh;
            fixed (byte* ptr = uyb2)
                fresh = YBinary.DecodeDocuments(ptr, uyb2.Length);
            foreach (var doc in fresh)
            {
                Assert.False(doc.Body.CoverageOn);
                var nameNode = doc.Body.Get("m_Name");
                if (nameNode != null) Assert.False(nameNode.CoverageOn);
                var activeNode = doc.Body.Get("m_IsActive");
                if (activeNode != null) Assert.False(activeNode.CoverageOn);
            }
        }

        [Fact]
        public void YamlReader_ReuseAcrossMultipleObjects_RepopulatesManagedReferenceRefIds()
        {
            static YNode MakePolyBody(long rid, int kind, string extra)
            {
                var refEntry = YNode.MakeMap(
                    ("rid", YNode.MakeScalar(rid.ToString(System.Globalization.CultureInfo.InvariantCulture))),
                    ("type", YNode.MakeMap(
                        ("class", YNode.MakeScalar("LoadingSerializationGcRamTests/BenchPolyDerived")),
                        ("ns", YNode.MakeScalar("UnityEngine.Tests")),
                        ("asm", YNode.MakeScalar(typeof(BenchPolyDerived).Assembly.GetName().Name)))),
                    ("data", YNode.MakeMap(
                        ("kind", YNode.MakeScalar(kind.ToString(System.Globalization.CultureInfo.InvariantCulture))),
                        ("extra", YNode.MakeScalar(extra)),
                        ("next", YNode.MakeMap(("rid", YNode.MakeScalar(rid.ToString(System.Globalization.CultureInfo.InvariantCulture))))))));
                return YNode.MakeMap(
                    ("polyRoot", YNode.MakeMap(("rid", YNode.MakeScalar(rid.ToString(System.Globalization.CultureInfo.InvariantCulture))))),
                    ("polyList", new YNode { Kind = YKind.Seq, Items = new[] { YNode.MakeMap(("rid", YNode.MakeScalar(rid.ToString(System.Globalization.CultureInfo.InvariantCulture)))) } }),
                    ("references", YNode.MakeMap(("RefIds", new YNode { Kind = YKind.Seq, Items = new[] { refEntry } }))));
            }

            var resolver = new LoadedFile();
            var reader = new YamlReader(resolver);
            var go1 = new GameObject("PolyReuse1");
            var go2 = new GameObject("PolyReuse2");
            var go3 = new GameObject("PolyReuse3");
            try
            {
                var c1 = go1.AddComponent<BenchRichComponent>();
                var c2 = go2.AddComponent<BenchRichComponent>();
                var c3 = go3.AddComponent<BenchRichComponent>();

                // Object 1 populates m_RefIdIndex with <= 64 entries and clears it in finally.
                reader.ReadScriptObject(c1, MakePolyBody(10, 1, "first"));
                var d1 = Assert.IsType<BenchPolyDerived>(c1.polyRoot);
                Assert.Equal(1, d1.kind);
                Assert.Equal("first", d1.extra);
                Assert.Same(d1, d1.next);
                Assert.Single(c1.polyList);
                Assert.Same(d1, c1.polyList[0]);

                // Object 2 uses a distinct rid on the same reused YamlReader; must repopulate RefIds.
                reader.ReadScriptObject(c2, MakePolyBody(20, 2, "second"));
                var d2 = Assert.IsType<BenchPolyDerived>(c2.polyRoot);
                Assert.Equal(2, d2.kind);
                Assert.Equal("second", d2.extra);
                Assert.Same(d2, d2.next);
                Assert.Single(c2.polyList);
                Assert.Same(d2, c2.polyList[0]);

                // Object 3 reuses rid 10 with different payload; must not retain stale object 1 data.
                reader.ReadScriptObject(c3, MakePolyBody(10, 3, "third"));
                var d3 = Assert.IsType<BenchPolyDerived>(c3.polyRoot);
                Assert.Equal(3, d3.kind);
                Assert.Equal("third", d3.extra);
                Assert.Same(d3, d3.next);
                Assert.NotSame(d1, d3);
            }
            finally
            {
                Object.DestroyImmediate(go1);
                Object.DestroyImmediate(go2);
                Object.DestroyImmediate(go3);
            }
        }

        [Fact]
        public void PrefabLinks_OrderByTarget_LargeUnsorted_IsStableAndSorted()
        {
            var data = new PrefabInstanceData();
            // 200 unsorted modifications with duplicate FileIds to exercise the > 64 O(N log N) stable fallback.
            for (int i = 0; i < 200; i++)
            {
                long fileId = (200 - i) % 17;
                data.Stored.Add((new ObjectRef(fileId, null, 0), $"prop_{i}", i.ToString(), default));
            }
            data.OrderByTarget();
            Assert.Equal(200, data.Stored.Count);
            for (int i = 1; i < data.Stored.Count; i++)
            {
                long prevId = data.Stored[i - 1].Target.FileId;
                long curId = data.Stored[i].Target.FileId;
                Assert.True(prevId <= curId, $"Out of order at index {i}: {prevId} > {curId}");
                if (prevId == curId)
                {
                    int prevIdx = int.Parse(data.Stored[i - 1].Value);
                    int curIdx = int.Parse(data.Stored[i].Value);
                    Assert.True(prevIdx < curIdx, $"Stability violated for FileId {curId}: {prevIdx} before {curIdx}");
                }
            }
        }
    }
}

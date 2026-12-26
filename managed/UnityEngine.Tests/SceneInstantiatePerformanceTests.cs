using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Text;
using Unbound.Runtime;
using UnityEngine.SceneManagement;
using Xunit;
using Xunit.Abstractions;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class SceneInstantiatePerformanceTests : IDisposable
    {
        readonly ITestOutputHelper m_Output;
        readonly string m_PrevRelease = ProjectInfo.UnityVersion;

        public SceneInstantiatePerformanceTests(ITestOutputHelper output)
        {
            m_Output = output;
            ProjectInfo.UnityVersion = "6000.0.71f1";
        }

        public void Dispose()
        {
            ProjectInfo.UnityVersion = m_PrevRelease;
        }

        [Serializable]
        public struct ItemStat
        {
            public int id;
            public float weight;
            public Vector3 offset;
        }

        [Serializable]
        public sealed class NodePayload
        {
            public string label = "";
            public int tier;
            public float factor;
            public Color tint;
            public Transform linkedTarget;
        }

        public sealed class BenchActor : MonoBehaviour
        {
            public int actorId;
            public float health = 100f;
            public bool activeFlag = true;
            public string tagName = "actor";
            public Vector3 anchor;
            public Quaternion orient = Quaternion.identity;
            public Color accent = Color.white;
            public GameObject peerObject;
            public BenchActor peerActor;
            public Transform targetTransform;
            public int[] scores;
            public List<string> labels;
            public ItemStat[] stats;
            public NodePayload payload;

            internal int awakeCount;
            internal int enableCount;

            void Awake() => awakeCount++;
            void OnEnable() => enableCount++;
        }

        [DefaultExecutionOrder(-50)]
        public sealed class OrderedEarlyBehaviour : MonoBehaviour
        {
            public static readonly List<string> Log = new List<string>();
            public string key = "";
            void Awake() => Log.Add("early-awake:" + key);
            void OnEnable() => Log.Add("early-enable:" + key);
        }

        [DefaultExecutionOrder(50)]
        public sealed class OrderedLateBehaviour : MonoBehaviour
        {
            public string key = "";
            void Awake() => OrderedEarlyBehaviour.Log.Add("late-awake:" + key);
            void OnEnable() => OrderedEarlyBehaviour.Log.Add("late-enable:" + key);
        }

        interface IBenchMarker { }

        public sealed class BenchMarker : MonoBehaviour, IBenchMarker
        {
            public int markerValue;
        }

        static GameObject BuildPrefabTree(int totalNodes, bool rootActive = true)
        {
            var root = new GameObject("BenchPrefabRoot");
            root.SetActive(false);

            var nodes = new List<GameObject>(totalNodes) { root };
            var actors = new List<BenchActor>(totalNodes);

            var rootActor = root.AddComponent<BenchActor>();
            rootActor.actorId = 0;
            rootActor.tagName = "root";
            rootActor.scores = new[] { 1, 2, 3, 4 };
            rootActor.labels = new List<string> { "a", "b" };
            rootActor.stats = new[]
            {
                new ItemStat { id = 1, weight = 1.5f, offset = new Vector3(1f, 2f, 3f) },
                new ItemStat { id = 2, weight = 2.5f, offset = new Vector3(4f, 5f, 6f) },
            };
            rootActor.payload = new NodePayload { label = "root-payload", tier = 3, factor = 0.75f, tint = Color.red, linkedTarget = root.transform };
            actors.Add(rootActor);

            // 3-level hierarchy: root -> branches -> leaves.
            int branchCount = Math.Max(1, (int)Math.Sqrt(totalNodes));
            for (int i = 1; i < totalNodes; i++)
            {
                var go = new GameObject("Node_" + i);
                int parentIdx = i <= branchCount ? 0 : 1 + ((i - 1) % branchCount);
                go.transform.SetParent(nodes[parentIdx].transform, false);
                go.transform.localPosition = new Vector3(i * 0.1f, (i % 7) * 0.5f, (i % 13) * 0.25f);
                go.transform.localRotation = Quaternion.Euler(0f, i % 360, 0f);
                go.transform.localScale = Vector3.one;

                if ((i & 1) == 0)
                {
                    go.AddComponent<MeshFilter>();
                    go.AddComponent<MeshRenderer>();
                }
                if ((i % 3) == 0)
                    go.AddComponent<BoxCollider>();
                if ((i % 5) == 0)
                    go.AddComponent<BenchMarker>().markerValue = i;

                var actor = go.AddComponent<BenchActor>();
                actor.actorId = i;
                actor.health = 50f + (i % 50);
                actor.tagName = "node_" + (i % 16);
                actor.anchor = new Vector3(i, i * 0.5f, -i);
                actor.accent = new Color(0.2f, 0.4f, 0.6f, 1f);
                actor.scores = new[] { i, i + 1, i + 2 };
                actor.labels = new List<string> { "x", "y" };
                actor.stats = new[] { new ItemStat { id = i, weight = 0.5f, offset = Vector3.up } };
                actor.payload = new NodePayload
                {
                    label = "p_" + (i % 8),
                    tier = i % 4,
                    factor = 1.25f,
                    tint = Color.green,
                    linkedTarget = nodes[parentIdx].transform,
                };
                actor.peerObject = nodes[parentIdx];
                actor.targetTransform = nodes[parentIdx].transform;

                nodes.Add(go);
                actors.Add(actor);
            }

            // Add circular actor cross-references across siblings and root.
            for (int i = 0; i < actors.Count; i++)
                actors[i].peerActor = actors[(i + 1) % actors.Count];

            // Mark a few leaf subtrees inactive to exercise mixed active/inactive hierarchies.
            for (int i = branchCount + 1; i < nodes.Count; i += 25)
                nodes[i].SetActive(false);

            root.SetActive(rootActive);
            return root;
        }

        static byte[] BuildSyntheticUyb2Scene(int nodeCount, string scriptGuid, long scriptFileId)
        {
            var table = new List<string>();
            var index = new Dictionary<string, uint>(StringComparer.Ordinal);
            uint Intern(string s)
            {
                if (index.TryGetValue(s, out uint id)) return id;
                id = (uint)table.Count;
                table.Add(s);
                index[s] = id;
                return id;
            }

            using var bodyStream = new MemoryStream(nodeCount * 512);
            using var bw = new BinaryWriter(bodyStream, Encoding.UTF8, leaveOpen: true);

            void WriteScalar(string s)
            {
                bw.Write((byte)1);
                bw.Write(Intern(s));
            }
            void WriteRef(long fileId, string guid = null, int type = 0)
            {
                if (guid == null)
                {
                    bw.Write((byte)3);
                    bw.Write(1u);
                    bw.Write(Intern("fileID"));
                    WriteScalar(fileId.ToString(System.Globalization.CultureInfo.InvariantCulture));
                }
                else
                {
                    bw.Write((byte)3);
                    bw.Write(3u);
                    bw.Write(Intern("fileID"));
                    WriteScalar(fileId.ToString(System.Globalization.CultureInfo.InvariantCulture));
                    bw.Write(Intern("guid"));
                    WriteScalar(guid);
                    bw.Write(Intern("type"));
                    WriteScalar(type.ToString(System.Globalization.CultureInfo.InvariantCulture));
                }
            }
            void WriteVec3(float x, float y, float z)
            {
                bw.Write((byte)3);
                bw.Write(3u);
                bw.Write(Intern("x")); WriteScalar(x.ToString("R", System.Globalization.CultureInfo.InvariantCulture));
                bw.Write(Intern("y")); WriteScalar(y.ToString("R", System.Globalization.CultureInfo.InvariantCulture));
                bw.Write(Intern("z")); WriteScalar(z.ToString("R", System.Globalization.CultureInfo.InvariantCulture));
            }
            void WriteQuat(float x, float y, float z, float w)
            {
                bw.Write((byte)3);
                bw.Write(4u);
                bw.Write(Intern("x")); WriteScalar(x.ToString("R", System.Globalization.CultureInfo.InvariantCulture));
                bw.Write(Intern("y")); WriteScalar(y.ToString("R", System.Globalization.CultureInfo.InvariantCulture));
                bw.Write(Intern("z")); WriteScalar(z.ToString("R", System.Globalization.CultureInfo.InvariantCulture));
                bw.Write(Intern("w")); WriteScalar(w.ToString("R", System.Globalization.CultureInfo.InvariantCulture));
            }
            void WriteColor(float r, float g, float b, float a)
            {
                bw.Write((byte)3);
                bw.Write(4u);
                bw.Write(Intern("r")); WriteScalar(r.ToString("R", System.Globalization.CultureInfo.InvariantCulture));
                bw.Write(Intern("g")); WriteScalar(g.ToString("R", System.Globalization.CultureInfo.InvariantCulture));
                bw.Write(Intern("b")); WriteScalar(b.ToString("R", System.Globalization.CultureInfo.InvariantCulture));
                bw.Write(Intern("a")); WriteScalar(a.ToString("R", System.Globalization.CultureInfo.InvariantCulture));
            }

            int docCount = 0;
            int branchCount = Math.Max(1, (int)Math.Sqrt(nodeCount));
            var childrenByParent = new List<long>[nodeCount];
            for (int i = 0; i < nodeCount; i++) childrenByParent[i] = new List<long>();
            for (int i = 1; i < nodeCount; i++)
            {
                int parentIdx = i <= branchCount ? 0 : 1 + ((i - 1) % branchCount);
                childrenByParent[parentIdx].Add(10000L + i * 10L + 1L);
            }

            for (int i = 0; i < nodeCount; i++)
            {
                long goId = 10000L + i * 10L;
                long trId = goId + 1L;
                long mfId = goId + 2L;
                long mrId = goId + 3L;
                long mbId = goId + 4L;
                bool hasMesh = (i & 1) == 0;

                // GameObject (class 1)
                docCount++;
                bw.Write(1);
                bw.Write(goId);
                bw.Write((byte)0);
                bw.Write(Intern("GameObject"));
                bw.Write((byte)3);
                bw.Write(5u);
                bw.Write(Intern("m_Name")); WriteScalar("SceneNode_" + i);
                bw.Write(Intern("m_IsActive")); WriteScalar((i % 25 == 24) ? "0" : "1");
                bw.Write(Intern("m_Layer")); WriteScalar("0");
                bw.Write(Intern("m_TagString")); WriteScalar("Untagged");
                bw.Write(Intern("m_Component"));
                bw.Write((byte)2);
                bw.Write(hasMesh ? 4u : 2u);
                void WriteCompEntry(long cid)
                {
                    bw.Write((byte)3);
                    bw.Write(1u);
                    bw.Write(Intern("component"));
                    WriteRef(cid);
                }
                WriteCompEntry(trId);
                if (hasMesh) { WriteCompEntry(mfId); WriteCompEntry(mrId); }
                WriteCompEntry(mbId);

                // Transform (class 4)
                docCount++;
                bw.Write(4);
                bw.Write(trId);
                bw.Write((byte)0);
                bw.Write(Intern("Transform"));
                bw.Write((byte)3);
                bw.Write(6u);
                bw.Write(Intern("m_GameObject")); WriteRef(goId);
                bw.Write(Intern("m_LocalPosition")); WriteVec3(i * 0.5f, 1f, -i * 0.25f);
                bw.Write(Intern("m_LocalRotation")); WriteQuat(0f, 0f, 0f, 1f);
                bw.Write(Intern("m_LocalScale")); WriteVec3(1f, 1f, 1f);
                bw.Write(Intern("m_Father"));
                if (i == 0) WriteRef(0);
                else
                {
                    int parentIdx = i <= branchCount ? 0 : 1 + ((i - 1) % branchCount);
                    WriteRef(10000L + parentIdx * 10L + 1L);
                }
                bw.Write(Intern("m_Children"));
                bw.Write((byte)2);
                var kids = childrenByParent[i];
                bw.Write((uint)kids.Count);
                for (int k = 0; k < kids.Count; k++) WriteRef(kids[k]);

                if (hasMesh)
                {
                    // MeshFilter (class 33)
                    docCount++;
                    bw.Write(33);
                    bw.Write(mfId);
                    bw.Write((byte)0);
                    bw.Write(Intern("MeshFilter"));
                    bw.Write((byte)3);
                    bw.Write(2u);
                    bw.Write(Intern("m_GameObject")); WriteRef(goId);
                    bw.Write(Intern("m_Mesh")); WriteRef(0);

                    // MeshRenderer (class 23)
                    docCount++;
                    bw.Write(23);
                    bw.Write(mrId);
                    bw.Write((byte)0);
                    bw.Write(Intern("MeshRenderer"));
                    bw.Write((byte)3);
                    bw.Write(5u);
                    bw.Write(Intern("m_GameObject")); WriteRef(goId);
                    bw.Write(Intern("m_Enabled")); WriteScalar("1");
                    bw.Write(Intern("m_CastShadows")); WriteScalar("1");
                    bw.Write(Intern("m_ReceiveShadows")); WriteScalar("1");
                    bw.Write(Intern("m_Materials")); bw.Write((byte)2); bw.Write(0u);
                }

                // MonoBehaviour (class 114)
                docCount++;
                bw.Write(114);
                bw.Write(mbId);
                bw.Write((byte)0);
                bw.Write(Intern("MonoBehaviour"));
                bw.Write((byte)3);
                bw.Write(14u);
                bw.Write(Intern("m_GameObject")); WriteRef(goId);
                bw.Write(Intern("m_Enabled")); WriteScalar("1");
                bw.Write(Intern("m_Script")); WriteRef(scriptFileId, scriptGuid, 3);
                bw.Write(Intern("actorId")); WriteScalar(i.ToString(System.Globalization.CultureInfo.InvariantCulture));
                bw.Write(Intern("health")); WriteScalar("87.5");
                bw.Write(Intern("activeFlag")); WriteScalar("1");
                bw.Write(Intern("tagName")); WriteScalar("actor_" + (i % 16));
                bw.Write(Intern("anchor")); WriteVec3(1f, 2f, 3f);
                bw.Write(Intern("orient")); WriteQuat(0f, 0f, 0f, 1f);
                bw.Write(Intern("accent")); WriteColor(0.5f, 0.6f, 0.7f, 1f);
                bw.Write(Intern("peerObject")); WriteRef(10000L + ((i + 1) % nodeCount) * 10L);
                bw.Write(Intern("peerActor")); WriteRef(10000L + ((i + 1) % nodeCount) * 10L + 4L);
                bw.Write(Intern("targetTransform")); WriteRef(trId);
                bw.Write(Intern("scores"));
                bw.Write((byte)2);
                bw.Write(3u);
                WriteScalar("10"); WriteScalar("20"); WriteScalar("30");
            }

            bw.Flush();
            var bodyBytes = bodyStream.ToArray();
            using var outStream = new MemoryStream(12 + table.Count * 16 + bodyBytes.Length);
            using var ow = new BinaryWriter(outStream, Encoding.UTF8, leaveOpen: true);
            ow.Write((uint)0x32425955); // "UYB2"
            ow.Write((uint)table.Count);
            for (int i = 0; i < table.Count; i++)
            {
                var utf8 = Encoding.UTF8.GetBytes(table[i]);
                ow.Write((uint)utf8.Length);
                ow.Write(utf8);
            }
            ow.Write((uint)docCount);
            ow.Write(bodyBytes);
            ow.Flush();
            return outStream.ToArray();
        }

        static (double MedianMs, long MedianAllocBytes) Measure(int warmup, int iterations, Action action, Action cleanup = null)
        {
            for (int i = 0; i < warmup; i++)
            {
                action();
                cleanup?.Invoke();
            }
            var times = new double[iterations];
            var allocs = new long[iterations];
            for (int i = 0; i < iterations; i++)
            {
                long allocBefore = GC.GetAllocatedBytesForCurrentThread();
                long t0 = Stopwatch.GetTimestamp();
                action();
                long t1 = Stopwatch.GetTimestamp();
                long allocAfter = GC.GetAllocatedBytesForCurrentThread();
                times[i] = (t1 - t0) * 1000.0 / Stopwatch.Frequency;
                allocs[i] = allocAfter - allocBefore;
                cleanup?.Invoke();
            }
            Array.Sort(times);
            Array.Sort(allocs);
            return (times[iterations / 2], allocs[iterations / 2]);
        }

        [Fact]
        public unsafe void Benchmark_Instantiate_Hydration_And_ComponentLookups()
        {
            const int nodeCount = 500;
            var prefab = BuildPrefabTree(nodeCount, rootActive: true);
            var parentHolder = new GameObject("BenchParent");
            try
            {
                // 1. Object.Instantiate(prefab) — 500 GameObjects, rootless (pure Instantiate, teardown excluded)
                GameObject lastClone = null;
                var (instMs, instAlloc) = Measure(warmup: 35, iterations: 15,
                    () => lastClone = Object.Instantiate(prefab),
                    () => { Object.DestroyImmediate(lastClone); lastClone = null; });

                // 1b. Breakdown of Prepare / Place / Activate for rootless Instantiate(500)
                Instantiation.Prepared lastPrep = null;
                var (prepMs, prepAlloc) = Measure(warmup: 35, iterations: 15,
                    () => lastPrep = Instantiation.Prepare(prefab, prefab, Instantiation.TargetScene(null, default), "(Clone)", initNativeHierarchy: true),
                    () => { Instantiation.Discard(lastPrep); lastPrep = null; });

                // 1c. Split Place / Activate inside a single rootless Instantiate
                double placeMedianMs = 0, activateMedianMs = 0;
                {
                    var placeTimes = new double[15];
                    var actTimes = new double[15];
                    var scene = Instantiation.TargetScene(null, default);
                    for (int i = -15; i < 15; i++)
                    {
                        var p = Instantiation.Prepare(prefab, prefab, scene, "(Clone)", initNativeHierarchy: true);
                        long t0 = Stopwatch.GetTimestamp();
                        Instantiation.Place(p, null, scene, false, false, null, null);
                        long t1 = Stopwatch.GetTimestamp();
                        Instantiation.Activate(p);
                        long t2 = Stopwatch.GetTimestamp();
                        if (i >= 0)
                        {
                            placeTimes[i] = (t1 - t0) * 1000.0 / Stopwatch.Frequency;
                            actTimes[i] = (t2 - t1) * 1000.0 / Stopwatch.Frequency;
                        }
                        Object.DestroyImmediate(p.RootGo);
                    }
                    Array.Sort(placeTimes);
                    Array.Sort(actTimes);
                    placeMedianMs = placeTimes[7];
                    activateMedianMs = actTimes[7];
                }

                // 2. Object.Instantiate(prefab, parent) — 500 GameObjects, parented (pure Instantiate)
                var (instParentMs, instParentAlloc) = Measure(warmup: 35, iterations: 15,
                    () => lastClone = Object.Instantiate(prefab, parentHolder.transform),
                    () => { Object.DestroyImmediate(lastClone); lastClone = null; });

                // 3. UYB2 Binary Decode + ObjectGraphBuilder.Build (500 GameObjects, ~2000 docs)
                const string fakeGuid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
                const long fakeFileId = 11500000L;
                var scriptsField = typeof(GameDomain).GetField("s_ScriptsByGuid", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
                var scriptsMap = (Dictionary<string, Type>)scriptsField.GetValue(null);
                scriptsMap[fakeGuid] = typeof(BenchActor);
                byte[] uyb2 = BuildSyntheticUyb2Scene(nodeCount, fakeGuid, fakeFileId);
                try
                {
                    var (decodeMs, decodeAlloc) = Measure(warmup: 35, iterations: 15, () =>
                    {
                        fixed (byte* ptr = uyb2)
                        {
                            var docs = YBinary.DecodeDocuments(ptr, uyb2.Length);
                            Assert.True(docs.Count > nodeCount * 3);
                        }
                    });

                    List<YDocument> cachedDocs;
                    fixed (byte* ptr = uyb2)
                        cachedDocs = YBinary.DecodeDocuments(ptr, uyb2.Length);

                    LoadedFile lastLoaded = null;
                    var (hydrateMs, hydrateAlloc) = Measure(warmup: 25, iterations: 15,
                        () => lastLoaded = ObjectGraphBuilder.Build(cachedDocs, "Bench.prefab", "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", ObjectGraphBuilder.Kind.PrefabAsset, null),
                        () =>
                        {
                            foreach (var rootGo in lastLoaded.Roots)
                                Object.DestroyImmediate(rootGo, allowDestroyingAssets: true);
                            lastLoaded = null;
                        });

                    // 4. Component creation (AddComponent hot path) — 300 GameObjects x 4 components
                    GameObject lastHolder = null;
                    var (addCompMs, addCompAlloc) = Measure(warmup: 25, iterations: 15, () =>
                    {
                        var holder = new GameObject("AddCompHolder");
                        holder.SetActive(false);
                        for (int i = 0; i < 300; i++)
                        {
                            var go = new GameObject("C");
                            go.transform.SetParent(holder.transform, false);
                            go.AddComponent<MeshFilter>();
                            go.AddComponent<MeshRenderer>();
                            go.AddComponent<BoxCollider>();
                            go.AddComponent<BenchActor>();
                        }
                        lastHolder = holder;
                    }, () => { Object.DestroyImmediate(lastHolder); lastHolder = null; });

                    // 5. GetComponent<T> / TryGetComponent<T> / GetComponent(Type) / GetComponentsInChildren<T>
                    var liveClone = Object.Instantiate(prefab);
                    try
                    {
                        var sampleNodes = new List<GameObject>(nodeCount);
                        void Collect(Transform t)
                        {
                            sampleNodes.Add(t.gameObject);
                            for (int i = 0; i < t.childCount; i++) Collect(t.GetChild(i));
                        }
                        Collect(liveClone.transform);

                        var (getCompMs, getCompAlloc) = Measure(warmup: 35, iterations: 15, () =>
                        {
                            int hits = 0;
                            for (int r = 0; r < 20; r++)
                            {
                                for (int i = 0; i < sampleNodes.Count; i++)
                                {
                                    var g = sampleNodes[i];
                                    if (g.GetComponent<BenchActor>() != null) hits++;
                                    if (g.TryGetComponent<IBenchMarker>(out _)) hits++;
                                    if (g.GetComponent(typeof(MeshRenderer)) != null) hits++;
                                }
                            }
                            Assert.True(hits > 0);
                        });

                        var results = new List<BenchActor>(nodeCount);
                        var (inChildrenMs, inChildrenAlloc) = Measure(warmup: 35, iterations: 15, () =>
                        {
                            for (int r = 0; r < 20; r++)
                            {
                                liveClone.GetComponentsInChildren(false, results);
                                Assert.True(results.Count > 400);
                            }
                        });

                        m_Output.WriteLine($"BENCH Instantiate(500, root):     {instMs:F3} ms | {instAlloc:N0} B");
                        m_Output.WriteLine($"BENCH   Prepare(500, root):       {prepMs:F3} ms | {prepAlloc:N0} B");
                        m_Output.WriteLine($"BENCH   Place(500, root):         {placeMedianMs:F3} ms");
                        m_Output.WriteLine($"BENCH   Activate(500, root):      {activateMedianMs:F3} ms");
                        m_Output.WriteLine($"BENCH Instantiate(500, parent):   {instParentMs:F3} ms | {instParentAlloc:N0} B");
                        m_Output.WriteLine($"BENCH YBinary.Decode(500):        {decodeMs:F3} ms | {decodeAlloc:N0} B");
                        m_Output.WriteLine($"BENCH ObjectGraph.Build(500):     {hydrateMs:F3} ms | {hydrateAlloc:N0} B");
                        m_Output.WriteLine($"BENCH AddComponent(300x4):        {addCompMs:F3} ms | {addCompAlloc:N0} B");
                        m_Output.WriteLine($"BENCH GetComponent(30k calls):    {getCompMs:F3} ms | {getCompAlloc:N0} B");
                        m_Output.WriteLine($"BENCH GetComponentsInChildren(20):{inChildrenMs:F3} ms | {inChildrenAlloc:N0} B");
                    }
                    finally
                    {
                        Object.DestroyImmediate(liveClone);
                    }
                }
                finally
                {
                    scriptsMap.Remove(fakeGuid);
                }
            }
            finally
            {
                Object.DestroyImmediate(parentHolder);
                Object.DestroyImmediate(prefab);
            }
        }

        [Fact]
        public void Instantiate_PreservesCircularReferences_InactiveSubtrees_ExecutionOrder_And_DomainReloadClear()
        {
            var prefab = BuildPrefabTree(60, rootActive: false);
            var early = prefab.AddComponent<OrderedEarlyBehaviour>();
            early.key = "root";
            var late = prefab.AddComponent<OrderedLateBehaviour>();
            late.key = "root";

            var parent = new GameObject("CloneParent");
            try
            {
                // 1. Inactive prefab: Awake/OnEnable must not run during Instantiate.
                OrderedEarlyBehaviour.Log.Clear();
                var inactiveClone = Object.Instantiate(prefab, parent.transform);
                try
                {
                    Assert.False(inactiveClone.activeSelf);
                    Assert.False(inactiveClone.activeInHierarchy);
                    Assert.Empty(OrderedEarlyBehaviour.Log);

                    var cloneActors = inactiveClone.GetComponentsInChildren<BenchActor>(includeInactive: true);
                    Assert.Equal(60, cloneActors.Length);

                    // Circular references point to clones, never back to source prefab.
                    var cloneSet = new HashSet<BenchActor>(cloneActors, ReferenceEqualityComparer.Instance);
                    for (int i = 0; i < cloneActors.Length; i++)
                    {
                        var a = cloneActors[i];
                        Assert.Equal(0, a.awakeCount);
                        Assert.Equal(0, a.enableCount);
                        Assert.NotNull(a.peerActor);
                        Assert.Contains(a.peerActor, cloneSet);
                        Assert.NotSame(prefab, a.peerObject);
                        Assert.NotNull(a.payload);
                        Assert.NotNull(a.payload.linkedTarget);
                        Assert.True(a.payload.linkedTarget.IsChildOf(inactiveClone.transform));
                    }

                    // Activating runs Awake/OnEnable in DefaultExecutionOrder and skips inactive leaves.
                    inactiveClone.SetActive(true);
                    Assert.Equal(new[] { "early-awake:root", "early-enable:root", "late-awake:root", "late-enable:root" }, OrderedEarlyBehaviour.Log);

                    int awakeActors = 0;
                    int asleepActors = 0;
                    for (int i = 0; i < cloneActors.Length; i++)
                    {
                        if (cloneActors[i].gameObject.activeInHierarchy)
                        {
                            Assert.Equal(1, cloneActors[i].awakeCount);
                            Assert.Equal(1, cloneActors[i].enableCount);
                            awakeActors++;
                        }
                        else
                        {
                            Assert.Equal(0, cloneActors[i].awakeCount);
                            Assert.Equal(0, cloneActors[i].enableCount);
                            asleepActors++;
                        }
                    }
                    Assert.True(awakeActors > 0);
                    Assert.True(asleepActors > 0);
                }
                finally
                {
                    Object.DestroyImmediate(inactiveClone);
                }

                // 2. Active prefab: Awake/OnEnable run during Instantiate in execution order.
                prefab.SetActive(true);
                OrderedEarlyBehaviour.Log.Clear();
                var activeClone = Object.Instantiate(prefab);
                try
                {
                    Assert.Equal(new[] { "early-awake:root", "early-enable:root", "late-awake:root", "late-enable:root" }, OrderedEarlyBehaviour.Log);
                }
                finally
                {
                    Object.DestroyImmediate(activeClone);
                }

                // 3. Domain reload cache clearing leaves subsequent Instantiate & lookups working cleanly.
                SerializationRules.ClearCache();
                ObjectConstruction.ClearCache();
                ScriptMessages.ClearCache();
                ClassCoverage.ClearCache();
                OrderedEarlyBehaviour.Log.Clear();
                var postReloadClone = Object.Instantiate(prefab);
                try
                {
                    Assert.Equal(new[] { "early-awake:root", "early-enable:root", "late-awake:root", "late-enable:root" }, OrderedEarlyBehaviour.Log);
                    Assert.Equal(60, postReloadClone.GetComponentsInChildren<BenchActor>(includeInactive: true).Length);
                }
                finally
                {
                    Object.DestroyImmediate(postReloadClone);
                }
            }
            finally
            {
                Object.DestroyImmediate(parent);
                Object.DestroyImmediate(prefab);
            }
        }

        public sealed class TypedSeqAndFillMissingActor : MonoBehaviour
        {
            public int[] ints;
            public float[] floats;
            public string[] strings;
            public Vector3[] vectors;
            public Color[] colors;
            public List<int> intList;
            public List<string> stringList;
            public List<Color> colorList;
            public int[] missingArray;
            public List<string> missingList;
            public string missingString;
            public NodePayload missingPayload;
        }

        [Fact]
        public void YamlReader_TypedSequenceHydration_And_FillMissing_PreservesUnityDefaultsAndColorAlpha()
        {
            const string yaml = @"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!114 &11400001
MonoBehaviour:
  m_Enabled: 1
  ints:
  - 10
  - 20
  floats:
  - 1.5
  - -2.25
  strings:
  - alpha
  - beta
  vectors:
  - {x: 1, y: 2, z: 3}
  colors:
  - {r: 0.25, g: 0.5, b: 0.75}
  - {r: 1, g: 0, b: 0, a: 0.5}
  intList:
  - 7
  - 8
  stringList:
  - one
  colorList:
  - {r: 0.1, g: 0.2, b: 0.3}
";
            var docs = UnityYamlText.Parse(yaml);
            Assert.Single(docs);
            var body = docs[0].Body.ToNode();

            var go = new GameObject("TypedSeqHost");
            try
            {
                var actor = go.AddComponent<TypedSeqAndFillMissingActor>();
                var reader = new YamlReader(new LoadedFile());
                reader.ReadScriptObject(actor, body);

                Assert.Equal(new[] { 10, 20 }, actor.ints);
                Assert.Equal(new[] { 1.5f, -2.25f }, actor.floats);
                Assert.Equal(new[] { "alpha", "beta" }, actor.strings);
                Assert.Equal(new[] { new Vector3(1f, 2f, 3f) }, actor.vectors);
                Assert.Equal(2, actor.colors.Length);
                Assert.Equal(new Color(0.25f, 0.5f, 0.75f, 0f), actor.colors[0]);
                Assert.Equal(new Color(1f, 0f, 0f, 0.5f), actor.colors[1]);
                Assert.Equal(new List<int> { 7, 8 }, actor.intList);
                Assert.Equal(new List<string> { "one" }, actor.stringList);
                Assert.Single(actor.colorList);
                Assert.Equal(new Color(0.1f, 0.2f, 0.3f, 0f), actor.colorList[0]);

                // FillMissing populates omitted fields with Unity defaults.
                Assert.NotNull(actor.missingArray);
                Assert.Empty(actor.missingArray);
                Assert.NotNull(actor.missingList);
                Assert.Empty(actor.missingList);
                Assert.Equal("", actor.missingString);
                Assert.NotNull(actor.missingPayload);
                Assert.Equal("", actor.missingPayload.label);
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }

        [DisallowMultipleComponent]
        public class UniqueBaseBehaviour : MonoBehaviour { }

        public sealed class UniqueDerivedBehaviour : UniqueBaseBehaviour
        {
            public int validateCount;
            void OnValidate() => validateCount++;
        }

        public sealed class ReentrantSpawnerBehaviour : MonoBehaviour
        {
            public GameObject childPrefab;
            public GameObject spawned;
            void Awake()
            {
                if (childPrefab != null)
                    spawned = Object.Instantiate(childPrefab);
            }
        }

        [Fact]
        public void ComponentFactory_CachedTypeInfo_PreservesConflicts_And_ReentrantInstantiatePool()
        {
            var go = new GameObject("ConflictHost");
            try
            {
                // DisallowMultipleComponent inherited from base class + OnValidate fast path.
                var first = go.AddComponent<UniqueDerivedBehaviour>();
                Assert.NotNull(first);
                Assert.Equal(1, first.validateCount);
                Assert.Null(go.AddComponent<UniqueDerivedBehaviour>());
                Assert.Null(go.AddComponent<UniqueBaseBehaviour>());

                // Measured release (6000.0): unique engine component (MeshFilter) and TerrainCollider+Rigidbody conflict.
                Assert.NotNull(go.AddComponent<MeshFilter>());
                Assert.Null(go.AddComponent<MeshFilter>());

                var terrainGo = new GameObject("TerrainConflict");
                try
                {
                    Assert.NotNull(terrainGo.AddComponent<TerrainCollider>());
                    Assert.Null(terrainGo.AddComponent<Rigidbody>());
                }
                finally
                {
                    Object.DestroyImmediate(terrainGo);
                }

                // Unmeasured release: Compat gates must dynamically reflect release switch without stale cache.
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    var unmeasuredGo = new GameObject("UnmeasuredHost");
                    try
                    {
                        Assert.NotNull(unmeasuredGo.AddComponent<MeshFilter>());
                        Assert.NotNull(unmeasuredGo.AddComponent<MeshFilter>());
                    }
                    finally
                    {
                        Object.DestroyImmediate(unmeasuredGo);
                    }
                }
            }
            finally
            {
                Object.DestroyImmediate(go);
            }

            // Reentrant Instantiate inside Awake must not corrupt pooled map/pairs buffers.
            var leafPrefab = new GameObject("LeafPrefab");
            leafPrefab.AddComponent<BenchActor>().actorId = 77;
            var outerPrefab = new GameObject("OuterPrefab");
            outerPrefab.SetActive(false);
            var spawner = outerPrefab.AddComponent<ReentrantSpawnerBehaviour>();
            spawner.childPrefab = leafPrefab;
            outerPrefab.SetActive(true);
            try
            {
                var outerClone = Object.Instantiate(outerPrefab);
                try
                {
                    var clonedSpawner = outerClone.GetComponent<ReentrantSpawnerBehaviour>();
                    Assert.NotNull(clonedSpawner.spawned);
                    Assert.NotSame(leafPrefab, clonedSpawner.spawned);
                    Assert.Equal(77, clonedSpawner.spawned.GetComponent<BenchActor>().actorId);
                    Object.DestroyImmediate(clonedSpawner.spawned);
                }
                finally
                {
                    Object.DestroyImmediate(outerClone);
                }
            }
            finally
            {
                Object.DestroyImmediate(outerPrefab);
                Object.DestroyImmediate(leafPrefab);
            }
        }

        [Fact]
        public void YNode_AsRef_SingleKeyFastPath_PreservesNonFileIdKeys()
        {
            var fileIdOnly = YNode.MakeMap(("fileID", YNode.MakeScalar("12345"))).AsRef();
            Assert.Equal(12345L, fileIdOnly.FileId);
            Assert.Null(fileIdOnly.Guid);
            Assert.Equal(0, fileIdOnly.Type);

            var guidOnly = YNode.MakeMap(("guid", YNode.MakeScalar("0123456789abcdef0123456789abcdef"))).AsRef();
            Assert.Equal(0L, guidOnly.FileId);
            Assert.Equal("0123456789abcdef0123456789abcdef", guidOnly.Guid);
            Assert.Equal(0, guidOnly.Type);

            var typeOnly = YNode.MakeMap(("type", YNode.MakeScalar("2"))).AsRef();
            Assert.Equal(0L, typeOnly.FileId);
            Assert.Null(typeOnly.Guid);
            Assert.Equal(2, typeOnly.Type);

            var full = YNode.MakeMap(
                ("fileID", YNode.MakeScalar("99")),
                ("guid", YNode.MakeScalar("abcdef0123456789abcdef0123456789")),
                ("type", YNode.MakeScalar("3"))).AsRef();
            Assert.Equal(99L, full.FileId);
            Assert.Equal("abcdef0123456789abcdef0123456789", full.Guid);
            Assert.Equal(3, full.Type);
        }
    }
}

using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using System.Runtime.Loader;
using System.Runtime.InteropServices;
using System.Text.RegularExpressions;
using Unbound.Runtime;
using Unbound.Tests;
using Unity.Collections;
using UnityEngine.SceneManagement;
using UnityEngine.UIElements;
using Xunit;

namespace UnityEngine.Tests
{
    public enum CheckpointTestMode
    {
        Idle = 0,
        Combat = 1,
        Boss = 2,
    }

    public struct CheckpointTestStats
    {
        public int Level;
        public float Mana;
        public Vector3 Anchor;
    }

    public class CheckpointGraphNode
    {
        public string Label;
        public int Weight;
        public CheckpointGraphNode Next;
        public List<CheckpointGraphNode> Children;
    }

    public class CheckpointTestSO : ScriptableObject
    {
        public string ConfigName;
        public int Difficulty;
        public float[] CurveWeights;
    }

    public static class CheckpointTestGlobalState
    {
        public static int TotalScore;
        private static string s_LastMilestone;
        public static List<string> UnlockedBadges;
        public static Action OnScoreChanged; // non-serializable delegate -> skipped cleanly

        public static string GetMilestone() => s_LastMilestone;
        public static void SetMilestone(string v) => s_LastMilestone = v;
    }

    public class CheckpointTestAgent : MonoBehaviour
    {
        public int Health = 100;
        public string DisplayName = "Hero";
        public CheckpointTestMode Mode = CheckpointTestMode.Idle;
        public CheckpointTestStats Stats;
        public Vector3 Waypoint;
        public Color Tint;

        private float m_PrivateCooldown;
        private bool m_HasKey;
        private int[] m_Scores;
        private float[] m_Samples;
        private List<string> m_Inventory;
        private Dictionary<string, int> m_Counters;
        private HashSet<int> m_VisitedRooms;
        private CheckpointGraphNode m_RootNode;
        private CheckpointGraphNode m_AliasNode;
        private Transform m_TargetTransform;
        private CheckpointTestSO m_RuntimeConfig;

        // Non-serializable runtime handles that must be skipped cleanly and reported in RestoreFidelityReport.
        public event Action OnDamaged;
        private Task m_PendingTask;
        private CancellationTokenSource m_Cts;
        private IntPtr m_NativeHandle;
        private MemoryStream m_LiveStream;
        private Coroutine m_ActiveRoutine;
        private AsyncOperation m_PendingAsyncOp;

        public int AwakeCalls { get; private set; }
        public int StartCalls { get; private set; }

        void Awake() => AwakeCalls++;
        void Start() => StartCalls++;

        public void ConfigureRichState(Transform target, CheckpointTestSO cfg)
        {
            Health = 73;
            DisplayName = "Paladin";
            Mode = CheckpointTestMode.Boss;
            Stats = new CheckpointTestStats { Level = 12, Mana = 42.5f, Anchor = new Vector3(1f, 2f, 3f) };
            Waypoint = new Vector3(10f, 0.5f, -4f);
            Tint = new Color(0.25f, 0.75f, 1f, 0.9f);
            m_PrivateCooldown = 3.25f;
            m_HasKey = true;
            m_Scores = new[] { 10, 20, 30, 40 };
            m_Samples = new[] { 0.5f, 1.5f, 2.5f };
            m_Inventory = new List<string> { "Sword", "Shield", "Potion" };
            m_Counters = new Dictionary<string, int> { ["kills"] = 9, ["gold"] = 250 };
            m_VisitedRooms = new HashSet<int> { 1, 5, 9 };

            var a = new CheckpointGraphNode { Label = "A", Weight = 1 };
            var b = new CheckpointGraphNode { Label = "B", Weight = 2 };
            a.Next = b;
            b.Next = a; // circular reference
            a.Children = new List<CheckpointGraphNode> { b, a };
            m_RootNode = a;
            m_AliasNode = b; // shared reference (must keep ReferenceEquals with m_RootNode.Next)

            m_TargetTransform = target;
            m_RuntimeConfig = cfg;

            OnDamaged += () => { };
            m_PendingTask = Task.CompletedTask;
            m_Cts = new CancellationTokenSource();
            m_NativeHandle = new IntPtr(0x1234);
            m_LiveStream = new MemoryStream(new byte[] { 1, 2, 3 });
            m_PendingAsyncOp = new AsyncOperation();
        }

        public void MutateState()
        {
            Health = 1;
            DisplayName = "Mutated";
            Mode = CheckpointTestMode.Idle;
            Stats = default;
            Waypoint = Vector3.zero;
            Tint = Color.black;
            m_PrivateCooldown = 999f;
            m_HasKey = false;
            m_Scores = new[] { 999 };
            m_Samples = Array.Empty<float>();
            m_Inventory = new List<string> { "Junk" };
            m_Counters = new Dictionary<string, int> { ["broken"] = -1 };
            m_VisitedRooms = new HashSet<int> { 42 };
            m_RootNode = new CheckpointGraphNode { Label = "Diverged", Weight = 99 };
            m_AliasNode = null;
            m_TargetTransform = null;
            m_RuntimeConfig = null;
        }

        public void StartTestCoroutine()
        {
            m_ActiveRoutine = StartCoroutine(LoopForever());
        }

        IEnumerator LoopForever()
        {
            while (true) yield return null;
        }

        public float PrivateCooldown => m_PrivateCooldown;
        public bool HasKey => m_HasKey;
        public int[] Scores => m_Scores;
        public float[] Samples => m_Samples;
        public List<string> Inventory => m_Inventory;
        public Dictionary<string, int> Counters => m_Counters;
        public HashSet<int> VisitedRooms => m_VisitedRooms;
        public CheckpointGraphNode RootNode => m_RootNode;
        public CheckpointGraphNode AliasNode => m_AliasNode;
        public Transform TargetTransform => m_TargetTransform;
        public CheckpointTestSO RuntimeConfig => m_RuntimeConfig;
        public Coroutine ActiveRoutine => m_ActiveRoutine;
    }

    [Collection("Frames")]
    public class PlayModeCheckpointTests : IDisposable
    {
        readonly IDisposable m_Release = TestRelease.Pin(TestRelease.Measured);
        readonly List<Object> m_Created = new List<Object>();

        public void Dispose()
        {
            PlayModeCheckpoint.s_TestExtraStaticTypes = null;
            for (int i = m_Created.Count - 1; i >= 0; i--)
            {
                if (m_Created[i] != null)
                    Object.DestroyImmediate(m_Created[i]);
            }
            m_Created.Clear();
            Coroutines.StopAllActive();
            m_Release.Dispose();
        }

        T Track<T>(T obj) where T : Object
        {
            m_Created.Add(obj);
            return obj;
        }

        [Fact]
        public void RoundTrip_HierarchySpawnDestroy_Transform_RectTransform_And_Globals()
        {
            var root = Track(new GameObject("CpRoot"));
            root.transform.localPosition = new Vector3(1f, 2f, 3f);
            root.transform.localRotation = Quaternion.Euler(15f, 30f, 45f);
            root.transform.localScale = new Vector3(2f, 3f, 4f);

            var childA = Track(new GameObject("ChildA"));
            childA.transform.SetParent(root.transform, false);
            childA.transform.localPosition = new Vector3(4f, 5f, 6f);

            var childB = Track(new GameObject("ChildB"));
            childB.transform.SetParent(root.transform, false);
            childB.SetActive(false);

            var uiObj = Track(new GameObject("UiPanel", typeof(RectTransform), typeof(Canvas), typeof(CanvasGroup)));
            uiObj.transform.SetParent(root.transform, false);
            var rt = uiObj.GetComponent<RectTransform>();
            rt.anchorMin = new Vector2(0.1f, 0.2f);
            rt.anchorMax = new Vector2(0.9f, 0.8f);
            rt.anchoredPosition = new Vector2(12f, -18f);
            rt.sizeDelta = new Vector2(320f, 180f);
            var cg = uiObj.GetComponent<CanvasGroup>();
            cg.alpha = 0.65f;
            cg.interactable = false;

            var ddol = Track(new GameObject("PersistentService"));
            Object.DontDestroyOnLoad(ddol);
            ddol.transform.localPosition = new Vector3(-7f, 8f, -9f);

            // Set deterministic globals at T0
            Time.timeScale = 0.75f;
            Random.InitState(133742);
            float expectedRand1 = Random.value;
            // Re-seed right before capture so we can compare post-restore stream
            Random.InitState(133742);
            Physics.gravity = new Vector3(0f, -12.5f, 0f);
            Physics2D.gravity = new Vector2(0.5f, -8.5f);
            RenderSettings.fog = true;
            RenderSettings.fogDensity = 0.045f;

            byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out var metrics);
            Assert.True(snapshot.Length > 64);
            Assert.True(metrics.GameObjectCount >= 5);
            Assert.True(metrics.Tier1Bytes > 0);

            int rootIdBefore = root.GetInstanceID();
            int childAIdBefore = childA.GetInstanceID();

            // Diverge aggressively after T0:
            // 1. Mutate surviving objects
            root.transform.localPosition = new Vector3(99f, 99f, 99f);
            childA.transform.SetParent(null, false);
            childB.SetActive(true);
            rt.anchoredPosition = new Vector2(-500f, 500f);
            cg.alpha = 0.1f;
            cg.interactable = true;
            ddol.transform.localPosition = Vector3.zero;

            // 2. Spawn post-checkpoint objects (must be destroyed on restore)
            var spawnedPost = new GameObject("SpawnedAfterT0");
            spawnedPost.transform.SetParent(root.transform, false);
            var spawnedDdol = new GameObject("SpawnedDdolAfterT0");
            Object.DontDestroyOnLoad(spawnedDdol);

            // 3. Destroy an object that existed at T0 (must be recreated on restore)
            Object.DestroyImmediate(childB);
            Assert.True(childB == null);

            // 4. Diverge globals & RNG
            Time.timeScale = 2.0f;
            _ = Random.value;
            _ = Random.value;
            Physics.gravity = new Vector3(1f, -1f, 0f);
            Physics2D.gravity = new Vector2(0f, 0f);
            RenderSettings.fog = false;
            RenderSettings.fogDensity = 0.99f;

            // Restore checkpoint!
            var report = PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);
            Assert.True(report.DestroyedObjects >= 2, $"Expected >=2 post-checkpoint objects destroyed, got {report.DestroyedObjects}");
            Assert.True(report.RecreatedObjects >= 1, $"Expected >=1 destroyed object recreated, got {report.RecreatedObjects}");
            Assert.True(report.RestoredObjects >= 4);

            // Surviving objects reused in-place (same C# reference & instance ID!)
            Assert.Equal(rootIdBefore, root.GetInstanceID());
            Assert.Equal(childAIdBefore, childA.GetInstanceID());
            Assert.Equal(new Vector3(1f, 2f, 3f), root.transform.localPosition);
            Assert.Equal(new Vector3(2f, 3f, 4f), root.transform.localScale);
            Assert.Same(root.transform, childA.transform.parent);
            Assert.Equal(new Vector3(4f, 5f, 6f), childA.transform.localPosition);

            // Post-checkpoint spawns were destroyed
            Assert.True(spawnedPost == null);
            Assert.True(spawnedDdol == null);

            // Destroyed ChildB was recreated under root with activeSelf == false and exact sibling order
            var restoredChildB = root.transform.Find("ChildB");
            Assert.NotNull(restoredChildB);
            Track(restoredChildB.gameObject);
            Assert.False(restoredChildB.gameObject.activeSelf);
            Assert.Equal(0, childA.transform.GetSiblingIndex());
            Assert.Equal(1, restoredChildB.GetSiblingIndex());
            Assert.Equal(2, uiObj.transform.GetSiblingIndex());

            // RectTransform & CanvasGroup restored
            Assert.Equal(new Vector2(0.1f, 0.2f), rt.anchorMin);
            Assert.Equal(new Vector2(0.9f, 0.8f), rt.anchorMax);
            Assert.Equal(new Vector2(12f, -18f), rt.anchoredPosition);
            Assert.Equal(new Vector2(320f, 180f), rt.sizeDelta);
            Assert.Equal(0.65f, cg.alpha, 3);
            Assert.False(cg.interactable);

            // DontDestroyOnLoad object restored
            Assert.Equal(new Vector3(-7f, 8f, -9f), ddol.transform.localPosition);

            // Globals & RNG stream restored identically
            Assert.Equal(0.75f, Time.timeScale, 4);
            Assert.Equal(expectedRand1, Random.value, 6);
            Assert.Equal(new Vector3(0f, -12.5f, 0f), Physics.gravity);
            Assert.Equal(new Vector2(0.5f, -8.5f), Physics2D.gravity);
            Assert.True(RenderSettings.fog);
            Assert.Equal(0.045f, RenderSettings.fogDensity, 4);
        }

        [Fact]
        public void RoundTrip_Tier2_PrivateFields_CyclicGraph_SharedRefs_Collections_SO_Statics_And_FidelityReport()
        {
            PlayModeCheckpoint.s_TestExtraStaticTypes = new[] { typeof(CheckpointTestGlobalState) };

            var targetGo = Track(new GameObject("TargetMarker"));
            targetGo.transform.localPosition = new Vector3(5f, 0f, 5f);

            var agentGo = Track(new GameObject("HeroAgent"));
            var agent = agentGo.AddComponent<CheckpointTestAgent>();

            var runtimeSo = Track(ScriptableObject.CreateInstance<CheckpointTestSO>());
            runtimeSo.name = "RuntimeDifficultySO";
            runtimeSo.ConfigName = "Nightmare";
            runtimeSo.Difficulty = 5;
            runtimeSo.CurveWeights = new[] { 0.2f, 0.5f, 1.0f };

            agent.ConfigureRichState(targetGo.transform, runtimeSo);
            agent.StartTestCoroutine();

            CheckpointTestGlobalState.TotalScore = 4200;
            CheckpointTestGlobalState.SetMilestone("ClearedBoss1");
            CheckpointTestGlobalState.UnlockedBadges = new List<string> { "FirstBlood", "NoHit" };
            CheckpointTestGlobalState.OnScoreChanged = () => { };

            int awakeBefore = agent.AwakeCalls;

            byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out var metrics);
            Assert.True(metrics.Tier2BehaviourCount >= 1);
            Assert.True(metrics.Tier2StaticFieldCount >= 3);
            Assert.True(metrics.Tier2ScriptableObjectCount >= 1);
            Assert.True(metrics.SkippedFieldCount >= 5, $"Expected >=5 skipped non-serializable handles, got {metrics.SkippedFieldCount}");

            // Mutate everything after T0
            agent.MutateState();
            runtimeSo.ConfigName = "Easy";
            runtimeSo.Difficulty = 1;
            runtimeSo.CurveWeights = new[] { 0.0f };
            CheckpointTestGlobalState.TotalScore = -1;
            CheckpointTestGlobalState.SetMilestone("Corrupted");
            CheckpointTestGlobalState.UnlockedBadges = null;

            // Restore!
            var report = PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);

            // In-place restore must NOT re-trigger Awake on surviving MonoBehaviour
            Assert.Equal(awakeBefore, agent.AwakeCalls);

            // Public & private fields restored accurately
            Assert.Equal(73, agent.Health);
            Assert.Equal("Paladin", agent.DisplayName);
            Assert.Equal(CheckpointTestMode.Boss, agent.Mode);
            Assert.Equal(12, agent.Stats.Level);
            Assert.Equal(42.5f, agent.Stats.Mana, 4);
            Assert.Equal(new Vector3(1f, 2f, 3f), agent.Stats.Anchor);
            Assert.Equal(new Vector3(10f, 0.5f, -4f), agent.Waypoint);
            Assert.Equal(new Color(0.25f, 0.75f, 1f, 0.9f), agent.Tint);
            Assert.Equal(3.25f, agent.PrivateCooldown, 4);
            Assert.True(agent.HasKey);

            // Arrays, List, Dictionary, HashSet restored
            Assert.Equal(new[] { 10, 20, 30, 40 }, agent.Scores);
            Assert.Equal(new[] { 0.5f, 1.5f, 2.5f }, agent.Samples);
            Assert.Equal(new List<string> { "Sword", "Shield", "Potion" }, agent.Inventory);
            Assert.Equal(2, agent.Counters.Count);
            Assert.Equal(9, agent.Counters["kills"]);
            Assert.Equal(250, agent.Counters["gold"]);
            Assert.Equal(new HashSet<int> { 1, 5, 9 }, agent.VisitedRooms);

            // Cyclic graph & shared reference identity preserved!
            Assert.NotNull(agent.RootNode);
            Assert.NotNull(agent.AliasNode);
            Assert.Equal("A", agent.RootNode.Label);
            Assert.Equal("B", agent.AliasNode.Label);
            Assert.Same(agent.AliasNode, agent.RootNode.Next);
            Assert.Same(agent.RootNode, agent.AliasNode.Next);
            Assert.Same(agent.AliasNode, agent.RootNode.Children[0]);
            Assert.Same(agent.RootNode, agent.RootNode.Children[1]);

            // Scene component reference & runtime ScriptableObject restored
            Assert.Same(targetGo.transform, agent.TargetTransform);
            Assert.Same(runtimeSo, agent.RuntimeConfig);
            Assert.Equal("Nightmare", runtimeSo.ConfigName);
            Assert.Equal(5, runtimeSo.Difficulty);
            Assert.Equal(new[] { 0.2f, 0.5f, 1.0f }, runtimeSo.CurveWeights);

            // Static fields restored
            Assert.Equal(4200, CheckpointTestGlobalState.TotalScore);
            Assert.Equal("ClearedBoss1", CheckpointTestGlobalState.GetMilestone());
            Assert.Equal(new List<string> { "FirstBlood", "NoHit" }, CheckpointTestGlobalState.UnlockedBadges);

            // Active serializable coroutine was captured & restored cleanly with live Coroutine handle;
            // non-serializable handles were skipped and reported.
            Assert.Equal(1, Coroutines.ActiveCount);
            Assert.NotNull(agent.ActiveRoutine);
            agent.StopCoroutine(agent.ActiveRoutine);
            Assert.Equal(0, Coroutines.ActiveCount);

            Assert.True(report.SkippedFieldsTotal >= 5);
            Assert.Contains(report.SkippedGroups, g => g.Reason == "delegate_or_event");
            Assert.Contains(report.SkippedGroups, g => g.Reason == "async_task");
            Assert.Contains(report.SkippedGroups, g => g.Reason == "threading_handle");
            Assert.Contains(report.SkippedGroups, g => g.Reason == "native_pointer_or_handle");
            Assert.Contains(report.SkippedGroups, g => g.Reason == "io_or_network_handle");
            Assert.Contains(report.SkippedGroups, g => g.Reason == "coroutine_or_async_op");
        }

        [Fact]
        public void SchemaEvolution_UnknownFieldName_SkipsCleanlyWithoutCrashAndRestoresOtherFields()
        {
            var go = Track(new GameObject("SchemaEvolutionHost"));
            var agent = go.AddComponent<CheckpointTestAgent>();
            agent.Health = 88;
            agent.DisplayName = "EvolvedHero";
            agent.Mode = CheckpointTestMode.Combat;

            byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out _);

            // Mutate the captured string table in-place: replace "DisplayName" (11 ASCII bytes)
            // with "RenamedName" (11 ASCII bytes) to simulate a refactored/removed script field
            // between checkpoint save and restore.
            byte[] oldBytes = Encoding.UTF8.GetBytes("DisplayName");
            byte[] newBytes = Encoding.UTF8.GetBytes("RenamedName");
            int idx = IndexOfBytes(snapshot, oldBytes);
            Assert.True(idx >= 0, "Expected 'DisplayName' in snapshot string table");
            Buffer.BlockCopy(newBytes, 0, snapshot, idx, newBytes.Length);

            // Diverge live state before restore
            agent.Health = 5;
            agent.DisplayName = "KeptOrUntouched";
            agent.Mode = CheckpointTestMode.Idle;

            // Must restore without throwing, restore surviving fields (Health, Mode), and record
            // schema_missing_field in RestoreFidelityReport.
            var report = PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);
            Assert.Equal(88, agent.Health);
            Assert.Equal(CheckpointTestMode.Combat, agent.Mode);
            Assert.Contains(report.SkippedGroups, g => g.Reason == "schema_missing_field" && g.SampleField == "RenamedName");
        }

        [Fact]
        public void ZeroElision_ResetsNonDefaultInitializerFieldsBackToZeroOnRestore()
        {
            // Regression guard: Health defaults to 100 in C# field initializer, DisplayName to "Hero".
            // If Health == 0 and DisplayName == null at T0, restoring T0 after mutating Health = 50
            // MUST reset Health back to 0 and DisplayName back to null (not leave 50 / "Hero").
            var go = Track(new GameObject("ZeroElisionHost"));
            var agent = go.AddComponent<CheckpointTestAgent>();
            agent.Health = 0;
            agent.DisplayName = null;

            byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out _);

            agent.Health = 50;
            agent.DisplayName = "Changed";

            PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);
            Assert.Equal(0, agent.Health);
            Assert.Null(agent.DisplayName);
        }

        [Fact]
        public void RigidbodyAndRigidbody2D_StatePreservedAcrossRestore()
        {
            var rbGo = Track(new GameObject("Body3D", typeof(Rigidbody), typeof(BoxCollider)));
            rbGo.transform.position = new Vector3(1f, 5f, 2f);
            var rb = rbGo.GetComponent<Rigidbody>();
            rb.mass = 3.5f;
            rb.useGravity = false;
            rb.isKinematic = false;
            rb.linearVelocity = new Vector3(4f, -2f, 1.5f);
            rb.angularVelocity = new Vector3(0.1f, 0.5f, -0.2f);

            var rb2Go = Track(new GameObject("Body2D", typeof(Rigidbody2D), typeof(BoxCollider2D)));
            rb2Go.transform.position = new Vector3(-3f, 2f, 0f);
            var rb2 = rb2Go.GetComponent<Rigidbody2D>();
            rb2.mass = 2.0f;
            rb2.gravityScale = 0.5f;
            rb2.linearVelocity = new Vector2(6f, -3f);
            rb2.angularVelocity = 15f;

            byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out _);

            // Mutate both bodies
            rbGo.transform.position = new Vector3(50f, 50f, 50f);
            rb.mass = 99f;
            rb.useGravity = true;
            rb.linearVelocity = Vector3.zero;
            rb.angularVelocity = Vector3.zero;

            rb2Go.transform.position = Vector3.zero;
            rb2.mass = 10f;
            rb2.gravityScale = 4f;
            rb2.linearVelocity = Vector2.zero;
            rb2.angularVelocity = 0f;

            PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);

            Assert.Equal(new Vector3(1f, 5f, 2f), rbGo.transform.position);
            Assert.Equal(3.5f, rb.mass, 3);
            Assert.False(rb.useGravity);
            Assert.Equal(4f, rb.linearVelocity.x, 2);
            Assert.Equal(-2f, rb.linearVelocity.y, 2);
            Assert.Equal(1.5f, rb.linearVelocity.z, 2);

            Assert.Equal(new Vector3(-3f, 2f, 0f), rb2Go.transform.position);
            Assert.Equal(2.0f, rb2.mass, 3);
            Assert.Equal(0.5f, rb2.gravityScale, 3);
            Assert.Equal(6f, rb2.linearVelocity.x, 2);
            Assert.Equal(-3f, rb2.linearVelocity.y, 2);
            Assert.Equal(15f, rb2.angularVelocity, 2);
        }

        [Fact]
        public void DeepGraph_MaxDepthSkip_InValueTypeCollections_RestoresWithoutArgumentNullException()
        {
            // Regression test for real-world deep graphs where MaxGraphDepth skips elements inside
            // List<ValueType>, Dictionary<string, ValueType>, and HashSet<ValueType>.
            var go = Track(new GameObject("DeepGraphHost"));
            var host = go.AddComponent<CheckpointDeepEdgeCaseBehaviour>();
            host.BuildDeepChain(depth: 70);

            byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out var metrics);
            Assert.True(metrics.SkippedFieldCount > 0, "Expected deep leaf fields to record max_depth_exceeded");

            // Mutate root state and restore — must NEVER throw ArgumentNullException in List<T>.Add(null)
            host.RootChain = null;
            host.NullableZero = 42;
            host.BigFlags = 0;

            var report = PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);
            Assert.Contains(report.SkippedGroups, g => g.Reason == "max_depth_exceeded");
            Assert.NotNull(host.RootChain);
            Assert.Equal(0, host.RootChain.Depth);
            // Walk down to the deepest restored list of value types and verify it was reconstructed safely.
            var cur = host.RootChain;
            int walked = 0;
            while (cur.Child != null && walked < 80)
            {
                cur = cur.Child;
                walked++;
            }
            Assert.True(walked >= 55, $"Expected deep chain restored up to depth budget, walked={walked}");
            // Verify Nullable<int> == 0 and ulong high-bit enum both survived round-trip!
            Assert.True(host.NullableZero.HasValue);
            Assert.Equal(0, host.NullableZero.Value);
            Assert.Equal(CheckpointBigUlongFlags.HighBit | CheckpointBigUlongFlags.LowBit, host.BigFlags);
        }

        [Fact]
        public void InPlaceNestedRestore_PreservesDelegatesNativeHandlesAndDistinctAliasing()
        {
            var go = Track(new GameObject("InPlaceHost"));
            var host = go.AddComponent<CheckpointInPlaceEdgeCaseBehaviour>();

            int callbackHits = 0;
            int structCallbackHits = 0;
            int listCallbackHits = 0;

            var helper = new CheckpointHelperWithHandle
            {
                Counter = 15,
                NativePtr = new IntPtr(0xCAFE),
                OnChanged = () => callbackHits++,
                Callbacks = new List<Action> { () => listCallbackHits++ },
            };
            host.Helper = helper;
            host.StructWithCallback = new CheckpointStructWithHandle
            {
                Value = 77,
                OnTick = () => structCallbackHits++,
            };
            host.DirectCallbacks = new List<Action> { () => listCallbackHits += 10 };
            host.DistinctA = new CheckpointGraphNode { Label = "First", Weight = 1 };
            host.DistinctB = new CheckpointGraphNode { Label = "Second", Weight = 2 };

            byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out _);

            // Mutate serializable fields AND alias DistinctB = DistinctA after T0
            host.Helper.Counter = 999;
            host.StructWithCallback.Value = -1;
            host.DistinctA.Label = "MutatedA";
            host.DistinctB = host.DistinctA;

            PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);

            // Serializable fields reverted cleanly
            Assert.Equal(15, host.Helper.Counter);
            Assert.Equal(77, host.StructWithCallback.Value);

            // Live nested helper was restored IN-PLACE so its delegate, IntPtr, and List<Action> survived!
            Assert.Same(helper, host.Helper);
            Assert.Equal(new IntPtr(0xCAFE), host.Helper.NativePtr);
            Assert.NotNull(host.Helper.OnChanged);
            host.Helper.OnChanged();
            Assert.Equal(1, callbackHits);

            Assert.NotNull(host.Helper.Callbacks);
            Assert.Single(host.Helper.Callbacks);
            host.Helper.Callbacks[0]();
            Assert.Equal(1, listCallbackHits);

            // Struct non-serializable delegate survived while serializable Value reverted
            Assert.NotNull(host.StructWithCallback.OnTick);
            host.StructWithCallback.OnTick();
            Assert.Equal(1, structCallbackHits);

            // Homogeneous List<Action> field was skipped instead of overwritten with nulls
            Assert.NotNull(host.DirectCallbacks);
            Assert.Single(host.DirectCallbacks);
            host.DirectCallbacks[0]();
            Assert.Equal(11, listCallbackHits);

            // Distinct T0 objects that became aliased at T1 must become distinct again on restore!
            Assert.NotNull(host.DistinctA);
            Assert.NotNull(host.DistinctB);
            Assert.NotSame(host.DistinctA, host.DistinctB);
            Assert.Equal("First", host.DistinctA.Label);
            Assert.Equal("Second", host.DistinctB.Label);
        }

        [Fact]
        public void UserSubclassOfVisualElement_IsSkippedAsUiRuntimeHandleAndPreservedInPlace()
        {
            // Regression test: user-namespace subclasses of UnityEngine.UIElements.VisualElement
            // (e.g. custom UI Toolkit widgets) must be recognized across
            // all namespaces as ui_runtime_handle so Tier 2 never clones/corrupts live UI DOM trees.
            Assert.Equal("ui_runtime_handle", PlayModeCheckpoint.GetNonSerializableReason(typeof(CustomUserVisualElement)));

            var go = Track(new GameObject("UiWidgetHost"));
            var host = go.AddComponent<CheckpointUiWidgetHost>();
            var liveWidget = new CustomUserVisualElement { TagValue = "live-hud" };
            host.Widget = liveWidget;
            host.Score = 100;

            byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out _);

            host.Score = 999;
            var report = PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);

            Assert.Equal(100, host.Score);
            Assert.Same(liveWidget, host.Widget);
            Assert.Equal("live-hud", host.Widget.TagValue);
            Assert.Contains(report.SkippedGroups, g => g.Reason == "ui_runtime_handle");
        }

        [Fact]
        public void TypePlan_UnloadableFieldType_SkipsGracefullyInsteadOfThrowingTypeLoadException()
        {
            // Simulates a third-party DLL type containing a platform-specific (e.g. Windows-only)
            // field type whose FieldInfo.FieldType throws TypeLoadException at reflection time.
            var fakeType = new FakeUnloadableType(typeof(CheckpointUnloadableStub));
            PlayModeCheckpoint.InspectTypePlanForTest(
                fakeType,
                out int instFields,
                out int skippedInst,
                out int staticFields,
                out int skippedStatic,
                out string[] reasons);

            Assert.Equal(1, instFields);
            Assert.Equal(1, skippedInst);
            Assert.Equal(1, staticFields);
            Assert.Equal(1, skippedStatic);
            Assert.Contains("field_type_load_error", reasons);
        }

        [Fact]
        public void LinkedList_DeepChainAndInPlaceContainerReuse_PreservesIdentityComparersAndDistinctAliasing()
        {
            var go = Track(new GameObject("ContainerHost"));
            var host = go.AddComponent<CheckpointContainerEdgeCaseBehaviour>();

            // 100-node LinkedList exceeds MaxGraphDepth (64): flat ValLinkedList serialization must handle it cleanly!
            var origLinked = host.DeepLinked;
            for (int i = 0; i < 100; i++)
                origLinked.AddLast(i * 3);

            var origDict = host.CaseInsensitiveMap;
            origDict["Hero"] = 42;
            origDict["Boss"] = 99;

            var origListA = host.DistinctListA;
            origListA.Add(1);
            origListA.Add(2);
            var origListB = host.DistinctListB;
            origListB.Add(10);

            byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out _);

            // Mutate all containers & alias DistinctListB = DistinctListA
            origLinked.Clear();
            origLinked.AddLast(-1);
            origDict.Clear();
            origDict["Mutated"] = 777;
            origListA.Clear();
            origListA.Add(999);
            host.DistinctListB = origListA;

            var report = PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);
            Assert.Empty(report.Warnings);

            // LinkedList restored in-place with all 100 elements intact
            Assert.Same(origLinked, host.DeepLinked);
            Assert.Equal(100, host.DeepLinked.Count);
            int idx = 0;
            foreach (int v in host.DeepLinked)
            {
                Assert.Equal(idx * 3, v);
                idx++;
            }

            // Dictionary restored in-place preserving StringComparer.OrdinalIgnoreCase
            Assert.Same(origDict, host.CaseInsensitiveMap);
            Assert.Equal(2, host.CaseInsensitiveMap.Count);
            Assert.True(host.CaseInsensitiveMap.TryGetValue("HERO", out int heroVal));
            Assert.Equal(42, heroVal);
            Assert.True(host.CaseInsensitiveMap.TryGetValue("boss", out int bossVal));
            Assert.Equal(99, bossVal);

            // Distinct T0 lists that became aliased at T1 must become distinct again on restore!
            Assert.NotSame(host.DistinctListA, host.DistinctListB);
            Assert.Equal(new[] { 1, 2 }, host.DistinctListA);
            Assert.Equal(new[] { 10 }, host.DistinctListB);
        }

        [Fact]
        public void ResolveTypeFast_ClosedGenericWithCustomAssemblyLoadContextArg_ResolvesCleanly()
        {
            // Regression test: BCL generic containers (LinkedList<T>, Dictionary<K,V>) live in the
            // default ALC while game types live in GameDomain's custom ALC. ResolveTypeFast must resolve
            // the closed generic type against the custom-ALC assembly in asmMap rather than returning null.
            var alc = new AssemblyLoadContext("CheckpointTestIsolatedAlc", isCollectible: true);
            try
            {
                string dllPath = typeof(PlayModeCheckpointTests).Assembly.Location;
                Assert.False(string.IsNullOrEmpty(dllPath));
                Assembly isolatedAsm = alc.LoadFromAssemblyPath(dllPath);
                Type isolatedArg = isolatedAsm.GetType(typeof(CheckpointGraphNode).FullName, throwOnError: true);
                Assert.NotSame(typeof(CheckpointGraphNode), isolatedArg);

                Type isolatedLinked = typeof(LinkedList<>).MakeGenericType(isolatedArg);
                Type isolatedDict = typeof(Dictionary<,>).MakeGenericType(typeof(int), isolatedArg);

                var asmMap = new Dictionary<string, Assembly>(StringComparer.OrdinalIgnoreCase)
                {
                    [isolatedAsm.GetName().Name] = isolatedAsm,
                    [isolatedLinked.Assembly.GetName().Name] = isolatedLinked.Assembly,
                    [isolatedDict.Assembly.GetName().Name] = isolatedDict.Assembly,
                };

                Type resolvedLinked = PlayModeCheckpoint.RestoreTables.ResolveTypeFast(
                    isolatedLinked.Assembly.GetName().Name, isolatedLinked.FullName, asmMap);
                Type resolvedDict = PlayModeCheckpoint.RestoreTables.ResolveTypeFast(
                    isolatedDict.Assembly.GetName().Name, isolatedDict.FullName, asmMap);

                Assert.Equal(isolatedLinked, resolvedLinked);
                Assert.Equal(isolatedDict, resolvedDict);
            }
            finally
            {
                alc.Unload();
            }
        }

        [Fact]
        public void RuntimeHandles_LazyRegexReaderWriterLockAndHandleRef_AreSkippedAndPreservedInPlace()
        {
            var go = Track(new GameObject("RuntimeHandleHost"));
            var host = go.AddComponent<CheckpointRuntimeHandlesBehaviour>();
            int factoryCalls = 0;
            var lazy = new Lazy<int>(() => { factoryCalls++; return 123; });
            var regex = new Regex(@"^\d+$", RegexOptions.Compiled);
            var rwLock = new ReaderWriterLock();
            host.LazyValue = lazy;
            host.Matcher = regex;
            host.RwLock = rwLock;
            host.Handle = new HandleRef(host, new IntPtr(0x55AA));
            host.Counter = 7;

            byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out _);

            host.Counter = 999;
            var report = PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);

            Assert.Equal(7, host.Counter);
            Assert.Same(lazy, host.LazyValue);
            Assert.False(host.LazyValue.IsValueCreated);
            Assert.Equal(123, host.LazyValue.Value);
            Assert.Equal(1, factoryCalls);
            Assert.Same(regex, host.Matcher);
            Assert.Matches(host.Matcher, "42");
            Assert.Same(rwLock, host.RwLock);
            Assert.Equal(new IntPtr(0x55AA), host.Handle.Handle);
            Assert.Contains(report.SkippedGroups, g => g.Reason == "delegate_or_event");
            Assert.Contains(report.SkippedGroups, g => g.Reason == "reflection_handle");
            Assert.Contains(report.SkippedGroups, g => g.Reason == "threading_handle");
            Assert.Contains(report.SkippedGroups, g => g.Reason == "native_pointer_or_handle");
        }

        [Fact]
        public void StaticAndScriptableObject_SharedManagedObject_RestoresWithoutNullingScriptableObjectField()
        {
            // Regression test (P1): CaptureTier2 serializes Statics before ScriptableObjects, so a
            // managed object first reached from a static field is written in full under Statics and
            // as a ValManagedBackRef inside the ScriptableObject. RestoreTier2 must apply Statics
            // before ScriptableObjects so that ValManagedBackRef resolves instead of nulling the field!
            var so = Track(ScriptableObject.CreateInstance<CheckpointSharedStaticSo>());
            var sharedList = new List<string> { "alpha", "beta" };
            CheckpointSharedStaticHolder.SharedList = sharedList;
            so.SharedList = sharedList;
            so.ConfigSoRef = so; // ensure SO is also referenced via static

            var go = Track(new GameObject("SoHolder"));
            var mb = go.AddComponent<CheckpointSoRefBehaviour>();
            mb.Asset = so;

            PlayModeCheckpoint.s_TestExtraStaticTypes = new[] { typeof(CheckpointSharedStaticHolder) };
            byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out _);

            // Mutate both references before restore
            CheckpointSharedStaticHolder.SharedList = new List<string> { "mutated" };
            so.SharedList = new List<string> { "also_mutated" };

            PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);

            Assert.NotNull(CheckpointSharedStaticHolder.SharedList);
            Assert.NotNull(so.SharedList);
            Assert.Same(CheckpointSharedStaticHolder.SharedList, so.SharedList);
            Assert.Equal(new[] { "alpha", "beta" }, so.SharedList);
        }

        [Fact]
        public void OversizedAliasedCollection_SkippedOnCapture_DoesNotNullSecondAliasedField()
        {
            // Regression test (P1): when two fields alias a collection exceeding MaxCollectionElements,
            // skipping the first field must NOT poison ManagedObjIds and cause the second field to emit
            // a dangling ValManagedBackRef that overwrites it with null on restore.
            var go = Track(new GameObject("BigArrayHost"));
            var host = go.AddComponent<CheckpointAliasedOversizedBehaviour>();
            var huge = new byte[300_000];
            huge[0] = 42;
            host.Primary = huge;
            host.Alias = huge;
            host.Tag = 123;

            byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out _);

            host.Tag = 999;
            var report = PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);

            Assert.Equal(123, host.Tag);
            Assert.Same(huge, host.Primary);
            Assert.Same(huge, host.Alias);
            Assert.Equal(42, host.Alias[0]);
            Assert.Contains(report.SkippedGroups, g => g.Reason == "collection_too_large");
        }

        [Fact]
        public void RecreatedAudioSource_PlayOnAwakeStoppedAtT0_NotRestartedByOnEngineEnable()
        {
            // Regression test (P1): an active AudioSource with playOnAwake=true that was stopped
            // before T0 must remain stopped when recreated during restore (OnEngineEnable runs before
            // deferred AudioSource Play/Stop finalization).
            var go = Track(new GameObject("AudioHost"));
            var src = go.AddComponent<AudioSource>();
            src.clip = AudioClip.Create("TestTone", 4410, 1, 44100, false);
            src.playOnAwake = true;
            src.Stop();
            Assert.False(src.isPlaying);

            byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out _);

            // Destroy the GameObject after T0 so restore has to recreate it and invoke OnEngineEnable()
            Object.DestroyImmediate(go);

            var report = PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);
            Assert.Equal(1u, report.RecreatedObjects);

            var restoredGo = GameObject.Find("AudioHost");
            Assert.NotNull(restoredGo);
            Track(restoredGo);
            var restoredSrc = restoredGo.GetComponent<AudioSource>();
            Assert.NotNull(restoredSrc);
            Assert.True(restoredSrc.playOnAwake);
            Assert.False(restoredSrc.isPlaying);
        }

        [Fact]
        public void CorruptedCheckpointPayload_OversizedTableCounts_ThrowsInvalidDataException()
        {
            // Regression test (P1): corrupted UBCK headers claiming huge table counts must fail fast
            // with InvalidDataException before attempting large allocations.
            var w = new PlayModeCheckpoint.BinWriter(128);
            // 64-byte UBCK header: magic + current version + flags=0 + tablesOffset=64, tablesBytes=8
            w.WriteU32(0x4B434255u); // 'UBCK'
            w.WriteU16(PlayModeCheckpoint.SnapshotVersion);
            w.WriteU16(0);
            w.WriteU32(PlayModeCheckpoint.DefaultFlags);
            w.WriteI32(1);
            w.WriteF64(0.0);
            w.WriteU32(64); // tablesOffset
            w.WriteU32(8);  // tablesBytes
            w.WriteU32(72); // globalsOffset
            w.WriteU32(0);  // globalsBytes
            w.WriteU32(72); // tier1Offset
            w.WriteU32(0);  // tier1Bytes
            w.WriteU32(72); // tier2Offset
            w.WriteU32(0);  // tier2Bytes
            while (w.Position < 64) w.WriteU8(0);
            // Tables section: strCount = 100_000_000 (varint) with only 3 bytes remaining!
            w.WriteVarU32(100_000_000u);
            w.WriteU32(0);
            byte[] bad = w.ToArray();

            Assert.Throws<InvalidDataException>(() => PlayModeCheckpoint.Restore(bad, PlayModeCheckpoint.DefaultFlags));
        }

        [Fact]
        public void UnsupportedSnapshotVersion_ThrowsInvalidDataException()
        {
            var w = new PlayModeCheckpoint.BinWriter(64);
            w.WriteU32(0x4B434255u); // 'UBCK'
            w.WriteU16(1); // obsolete v1
            while (w.Position < 64) w.WriteU8(0);
            Assert.Throws<InvalidDataException>(() => PlayModeCheckpoint.Restore(w.ToArray(), PlayModeCheckpoint.DefaultFlags));
        }

        [Fact]
        public void Coroutines_WaitTypes_NestedStack_ChildWait_WaitUntil_And_DeterministicOrder_RoundTrip()
        {
            // Pin deterministic engine clocks for this test.
            double origTime = Time.s_Time;
            double origUnscaled = Time.s_UnscaledTime;
            int origFrame = Time.s_FrameCount;
            try
            {
                Time.s_FrameCount = 100;
                Time.s_Time = 10.0;
                Time.s_UnscaledTime = 10.0;

                var go = Track(new GameObject("CoroutineHost"));
                var host = go.AddComponent<CheckpointCoroutineBehaviour>();

                // Start 6 distinct coroutines in exact deterministic order:
                // 1. WaitForSeconds(1.0f) with locals
                // 2. WaitForSecondsRealtime(0.5f)
                // 3. WaitForFixedUpdate -> WaitForEndOfFrame
                // 4. Nested yield return InnerEnumerator(...)
                // 5. Parent yielding yield return StartCoroutine(ChildRoutine())
                // 6. WaitUntil(() => host.GateOpen) -> WaitWhile(() => host.Busy)
                host.StartAllRoutines();
                Assert.Equal(7, Coroutines.ActiveCount); // 6 top-level + 1 child coroutine

                // Advance partway through waits (still mid-yield at T0):
                // +0.40s game time (0.60s left on WaitForSeconds(1.0f)), frame 101.
                Time.s_FrameCount = 101;
                Time.s_Time = 10.4;
                Time.s_UnscaledTime = 10.4f;
                Coroutines.Run(Coroutines.Phase.Update);

                // Verify none of the timed/gated/fixedUpdate/child routines have completed yet.
                Assert.Equal(0, host.SecondsCompleted);
                Assert.Equal(0, host.FixedCompleted);
                Assert.Equal(0, host.EndOfFrameCompleted);
                Assert.Equal(2, host.NestedInnerTicks); // 1 sync on Start + 1 on frame 101; still yielded mid-inner!
                Assert.Equal(0, host.NestedOuterCompleted);
                Assert.Equal(0, host.ParentAfterChildCompleted);
                Assert.Equal(0, host.WaitUntilCompleted);

                // Capture checkpoint at T0!
                byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out _);

                // Diverge aggressively after T0: complete EVERY coroutine!
                host.GateOpen = true;
                host.Busy = false;
                Time.s_FrameCount = 200;
                Time.s_Time = 50.0;
                Time.s_UnscaledTime = 50.0f;
                Coroutines.Run(Coroutines.Phase.FixedUpdate);
                Coroutines.Run(Coroutines.Phase.Update);
                Coroutines.Run(Coroutines.Phase.EndOfFrame);
                Time.s_FrameCount = 201;
                Time.s_Time = 51.0;
                Coroutines.Run(Coroutines.Phase.Update);
                Coroutines.Run(Coroutines.Phase.EndOfFrame);
                Assert.Equal(1, host.SecondsCompleted);
                Assert.Equal(1, host.FixedCompleted);
                Assert.Equal(1, host.ParentAfterChildCompleted);
                Assert.Equal(1, host.WaitUntilCompleted);

                // Restore checkpoint back to T0!
                var report = PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);
                Assert.DoesNotContain(report.SkippedGroups, g => g.Reason == "coroutine_non_serializable" || g.Reason == "coroutine_restore_failed");
                Assert.Equal(7, Coroutines.ActiveCount);
                Assert.Equal(0, host.SecondsCompleted);
                Assert.Equal(0, host.RealtimeCompleted);
                Assert.Equal(0, host.FixedCompleted);
                Assert.Equal(0, host.EndOfFrameCompleted);
                Assert.Equal(2, host.NestedInnerTicks);
                Assert.Equal(0, host.NestedOuterCompleted);
                Assert.Equal(0, host.ParentAfterChildCompleted);
                Assert.Equal(0, host.WaitUntilCompleted);
                Assert.NotNull(host.SecondsHandle);
                Assert.NotNull(host.CachedFixedYield);

                // Frame 102, +0.30s game time (total +0.70s < 1.0s): WaitForSeconds and WaitForSecondsRealtime
                // MUST NOT wake immediately on restore!
                // Nested coroutine (yield return null) and Child coroutine (yield return null) WILL tick.
                Time.s_FrameCount = 102;
                Time.s_Time = 10.7;
                Time.s_UnscaledTime = 10.7;
                Coroutines.Run(Coroutines.Phase.Update);
                Assert.Equal(0, host.SecondsCompleted);
                Assert.Equal(0, host.RealtimeCompleted);
                Assert.Equal(0, host.FixedCompleted);
                Assert.Equal(3, host.NestedInnerTicks);
                Assert.Equal(1, host.NestedOuterCompleted);
                Assert.Equal("inner-42-done", host.NestedResult);
                // Child finished on frame 102 -> wakes parent immediately in order!
                Assert.Equal(1, host.ChildCompleted);
                Assert.Equal(1, host.ParentAfterChildCompleted);
                // OrderLog proves nested resumed before child/parent in exact captured order!
                Assert.Equal(new[] { "nested-inner-3", "nested-outer-done", "child-done", "parent-done" }, host.OrderLog);

                // FixedUpdate stage resumes WaitForFixedUpdate -> transitions to WaitForEndOfFrame!
                Coroutines.Run(Coroutines.Phase.FixedUpdate);
                Assert.Equal(1, host.FixedCompleted);
                Assert.Equal(0, host.EndOfFrameCompleted);

                // EndOfFrame stage resumes WaitForEndOfFrame!
                Coroutines.Run(Coroutines.Phase.EndOfFrame);
                Assert.Equal(1, host.EndOfFrameCompleted);

                // Flip WaitUntil/WaitWhile gates and advance game time past 1.0s (11.05s) + real time past 0.12s:
                System.Threading.Thread.Sleep(160);
                host.GateOpen = true;
                Time.s_FrameCount = 103;
                Time.s_Time = 11.05;
                Time.s_UnscaledTime = 11.05;
                Coroutines.Run(Coroutines.Phase.Update);
                Assert.Equal(1, host.SecondsCompleted);
                Assert.Equal(1, host.RealtimeCompleted);
                Assert.Equal(99, host.SecondsLocalSum); // state-machine local preserved!
                Assert.Equal(1, host.WaitUntilCompleted);
                Assert.Equal(0, host.WaitWhileCompleted);

                host.Busy = false;
                Time.s_FrameCount = 104;
                Time.s_Time = 11.10;
                Coroutines.Run(Coroutines.Phase.Update);
                Assert.Equal(1, host.WaitWhileCompleted);

                // Re-restore T0 and verify StopCoroutine(host.SecondsHandle) works on the restored handle!
                PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);
                Assert.Equal(7, Coroutines.ActiveCount);
                host.StopCoroutine(host.SecondsHandle);
                Assert.Equal(6, Coroutines.ActiveCount);
                Time.s_FrameCount = 110;
                Time.s_Time = 20.0;
                Coroutines.Run(Coroutines.Phase.Update);
                Assert.Equal(0, host.SecondsCompleted);
            }
            finally
            {
                Time.s_Time = origTime;
                Time.s_UnscaledTime = origUnscaled;
                Time.s_FrameCount = origFrame;
            }
        }

        [Fact]
        public void Coroutines_NonSerializableCoroutine_SkippedAtomicallyWhileSiblingsAndSharedStateSurvive()
        {
            double origTime = Time.s_Time;
            int origFrame = Time.s_FrameCount;
            try
            {
                Time.s_FrameCount = 50;
                Time.s_Time = 5.0;

                var go = Track(new GameObject("MixedCoroutinesHost"));
                var host = go.AddComponent<CheckpointMixedCoroutinesBehaviour>();
                host.StartMixed();
                Assert.Equal(4, Coroutines.ActiveCount); // GoodBefore + BadStream + WaitOnBad + GoodAfter

                byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out _);

                // Diverge counters
                host.GoodBeforeTicks = 99;
                host.GoodAfterTicks = 99;
                host.SharedTag.Add("mutated");

                var report = PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);

                // Exactly the 2 serializable coroutines survived; BadStream + WaitOnBad were cleanly skipped!
                Assert.Equal(2, Coroutines.ActiveCount);
                Assert.Contains(report.SkippedGroups, g => g.Reason == "coroutine_non_serializable" && g.TypeName.Contains("MemoryStream"));
                Assert.Contains(report.SkippedGroups, g => g.Reason == "coroutine_non_serializable" && g.SampleField.Contains("waiting_on_skipped_coroutine"));
                Assert.Equal(new[] { "t0" }, host.SharedTag);
                // Handle field pointing to the skipped coroutine was cleared to null so scripts don't see a stale handle.
                Assert.Null(host.BadHandle);
                Assert.NotNull(host.GoodBeforeHandle);

                // Advance one frame and verify BOTH sibling coroutines resume in exact original order!
                Time.s_FrameCount = 51;
                Time.s_Time = 5.1;
                Coroutines.Run(Coroutines.Phase.Update);
                Assert.Equal(1, host.GoodBeforeTicks);
                Assert.Equal(1, host.GoodAfterTicks);
                Assert.Equal(new[] { "before", "after" }, host.ResumeOrder);
            }
            finally
            {
                Time.s_Time = origTime;
                Time.s_FrameCount = origFrame;
            }
        }

        [Fact]
        public void NativeCollections_NativeArrayAndNativeList_BulkRoundTrip_InPlaceNoLeak_And_Safety()
        {
            var go = Track(new GameObject("NativeColHost"));
            var host = go.AddComponent<CheckpointNativeCollectionsBehaviour>();

            // 1. Live NativeArray<float> (same-length in-place restore)
            host.Floats = new NativeArray<float>(8, Allocator.Persistent);
            for (int i = 0; i < 8; i++) host.Floats[i] = i * 1.5f + 0.25f;
            var aliasSameLen = host.Floats; // alias pointing to the exact same native buffer

            // 2. Live NativeArray<int> that will be disposed & resized post-T0
            host.ResizedInts = new NativeArray<int>(4, Allocator.Persistent);
            host.ResizedInts[0] = 11; host.ResizedInts[1] = 22; host.ResizedInts[2] = 33; host.ResizedInts[3] = 44;

            // 3. Uncreated at T0 (will be allocated post-T0 and must be disposed on restore)
            host.UncreatedAtT0 = default;

            // 4. Already-disposed NativeArray<int> at T0 (stale alias — must skip cleanly without throwing!)
            var doomed = new NativeArray<int>(4, Allocator.Persistent);
            host.StaleDisposed = doomed;
            doomed.Dispose();

            // 5. NativeArray<IntPtr> — must be rejected cleanly (never serialize raw pointers!)
            host.PointerArray = new NativeArray<IntPtr>(2, Allocator.Persistent);
            host.PointerArray[0] = new IntPtr(0x1111);

            // 6. Oversized NativeArray<byte> (> 4 MiB) — must skip cleanly with native_container_too_large!
            host.OversizedBytes = new NativeArray<byte>(5 * 1024 * 1024, Allocator.Persistent);

            // 7. Duck-typed NativeList<int> (in-place resize & copy, plus disposed->recreated)
            host.IntList = new Unbound.Collections.NativeList<int>(4, Allocator.Persistent);
            for (int i = 0; i < 5; i++) host.IntList.Add((i + 1) * 10);
            int listGenAtT0 = host.IntList.BufferIdentity;

            host.RecreatedList = new Unbound.Collections.NativeList<int>(2, Allocator.Persistent);
            host.RecreatedList.Add(777);
            host.RecreatedList.Add(888);

            try
            {
                byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out _);

                // Diverge everything after T0!
                for (int i = 0; i < 8; i++) host.Floats[i] = -999f;

                host.ResizedInts.Dispose();
                host.ResizedInts = new NativeArray<int>(2, Allocator.Persistent);
                host.ResizedInts[0] = -1;

                host.UncreatedAtT0 = new NativeArray<float>(3, Allocator.Persistent);
                host.UncreatedAtT0[0] = 123f;
                var postT0UncreatedAlias = host.UncreatedAtT0;

                // Grow IntList in-place from 5 -> 12 and mutate elements
                for (int i = 0; i < host.IntList.Length; i++) host.IntList[i] = -5;
                for (int i = 0; i < 7; i++) host.IntList.Add(999 + i);
                Assert.Equal(12, host.IntList.Length);

                // Dispose RecreatedList post-T0
                host.RecreatedList.Dispose();
                host.RecreatedList = default;

                // Restore!
                var report = PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);

                // Same-length NativeArray<float> was restored IN-PLACE (alias still valid & holds T0 data!)
                Assert.True(host.Floats.IsCreated);
                Assert.Equal(8, host.Floats.Length);
                for (int i = 0; i < 8; i++)
                {
                    Assert.Equal(i * 1.5f + 0.25f, host.Floats[i], 5);
                    Assert.Equal(i * 1.5f + 0.25f, aliasSameLen[i], 5);
                }

                // Length-changed NativeArray<int> was cleanly reallocated with exact T0 bytes
                Assert.True(host.ResizedInts.IsCreated);
                Assert.Equal(4, host.ResizedInts.Length);
                Assert.Equal(11, host.ResizedInts[0]);
                Assert.Equal(22, host.ResizedInts[1]);
                Assert.Equal(33, host.ResizedInts[2]);
                Assert.Equal(44, host.ResizedInts[3]);

                // UncreatedAtT0 restored back to uncreated AND post-T0 buffer was disposed cleanly!
                Assert.False(host.UncreatedAtT0.IsCreated);
                Assert.Throws<ObjectDisposedException>(() => _ = postT0UncreatedAlias[0]);

                // Duck-typed NativeList<int> resized IN-PLACE back to length 5 with same backing identity!
                Assert.True(host.IntList.IsCreated);
                Assert.Equal(listGenAtT0, host.IntList.BufferIdentity);
                Assert.Equal(5, host.IntList.Length);
                Assert.Equal(10, host.IntList[0]);
                Assert.Equal(50, host.IntList[4]);

                // Disposed NativeList<int> reconstructed cleanly with T0 contents!
                Assert.True(host.RecreatedList.IsCreated);
                Assert.Equal(2, host.RecreatedList.Length);
                Assert.Equal(777, host.RecreatedList[0]);
                Assert.Equal(888, host.RecreatedList[1]);

                // Diagnostics accurately recorded for disposed, pointer-element, and oversized buffers!
                Assert.Contains(report.SkippedGroups, g => g.Reason == "native_container_disposed");
                Assert.Contains(report.SkippedGroups, g => g.Reason == "native_engine_handle");
                Assert.Contains(report.SkippedGroups, g => g.Reason == "native_container_too_large");
            }
            finally
            {
                if (host.Floats.IsCreated) host.Floats.Dispose();
                if (host.ResizedInts.IsCreated) host.ResizedInts.Dispose();
                if (host.UncreatedAtT0.IsCreated) host.UncreatedAtT0.Dispose();
                if (host.PointerArray.IsCreated) host.PointerArray.Dispose();
                if (host.OversizedBytes.IsCreated) host.OversizedBytes.Dispose();
                if (host.IntList.IsCreated) host.IntList.Dispose();
                if (host.RecreatedList.IsCreated) host.RecreatedList.Dispose();
            }
        }

        [Fact]
        public void UIDocument_VisualElementMutableState_RoundTrip_PreservesLiveTreeAndCallbacksWithoutFiring()
        {
            var settings = Track(ScriptableObject.CreateInstance<PanelSettings>());
            var go = Track(new GameObject("HudUiDoc"));
            var doc = go.AddComponent<UIDocument>();
            doc.panelSettings = settings;
            var root = doc.rootVisualElement;
            Assert.NotNull(root);

            var label = new Label("Score: 42") { name = "score-label" };
            label.AddToClassList("hud-text");
            label.AddToClassList("highlight");
            label.style.color = new Color(1f, 0.5f, 0.25f, 1f);
            label.style.backgroundColor = new Color(0.1f, 0.2f, 0.3f, 0.8f);
            label.style.opacity = 0.75f;
            label.style.width = new Length(220f, LengthUnit.Pixel);
            label.style.height = new Length(40f, LengthUnit.Pixel);
            label.userData = "score-tag-t0";

            int toggleEvents = 0, sliderEvents = 0, intSliderEvents = 0, textEvents = 0, progressEvents = 0;

            var toggle = new Toggle("Mute") { name = "mute-toggle", value = true };
            toggle.RegisterValueChangedCallback(_ => toggleEvents++);

            var slider = new Slider("Volume", 0f, 1f) { name = "vol-slider", value = 0.75f };
            slider.RegisterValueChangedCallback(_ => sliderEvents++);

            var sliderInt = new SliderInt("Level", 1, 10) { name = "lvl-slider", value = 7 };
            sliderInt.RegisterValueChangedCallback(_ => intSliderEvents++);

            var textField = new TextField("Name") { name = "name-field", value = "Hero" };
            textField.RegisterValueChangedCallback(_ => textEvents++);

            var progress = new ProgressBar { name = "hp-bar", lowValue = 0f, highValue = 100f, value = 65f, title = "HP 65%" };
            progress.RegisterValueChangedCallback(_ => progressEvents++);

            var btn = new Button { name = "disabled-btn", text = "Locked" };
            btn.SetEnabled(false);
            btn.pickingMode = PickingMode.Ignore;

            root.Add(label);
            root.Add(toggle);
            root.Add(slider);
            root.Add(sliderInt);
            root.Add(textField);
            root.Add(progress);
            root.Add(btn);

            var panelBefore = root.panel;

            // Capture at T0!
            byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out _);

            // Mutate every single UI element post-T0!
            label.text = "Score: 9999";
            label.RemoveFromClassList("highlight");
            label.AddToClassList("danger");
            label.style.color = Color.red;
            label.style.display = DisplayStyle.None; // was StyleKeyword.Null at T0 -> must reset back to Null!
            label.style.visibility = Visibility.Hidden; // was StyleKeyword.Null at T0 -> must reset back to Null!
            label.style.opacity = 0.1f;
            label.style.width = new Length(50f, LengthUnit.Percent);
            label.userData = "mutated-tag";

            toggle.value = false;
            slider.value = 0.1f;
            sliderInt.value = 2;
            textField.value = "Villain";
            progress.value = 5f;
            progress.title = "DEAD";
            btn.SetEnabled(true);
            btn.pickingMode = PickingMode.Position;
            btn.text = "Unlocked";

            // Reset callback counters right before Restore to prove Restore uses SetValueWithoutNotify!
            toggleEvents = sliderEvents = intSliderEvents = textEvents = progressEvents = 0;

            var report = PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);
            Assert.Empty(report.Warnings);

            // Live tree identity & Panel preserved intact!
            Assert.Same(root, doc.rootVisualElement);
            Assert.Same(panelBefore, doc.rootVisualElement.panel);
            Assert.Same(label, doc.rootVisualElement.Q<Label>("score-label"));
            Assert.Same(toggle, doc.rootVisualElement.Q<Toggle>("mute-toggle"));

            // Zero callbacks fired during restore!
            Assert.Equal(0, toggleEvents);
            Assert.Equal(0, sliderEvents);
            Assert.Equal(0, intSliderEvents);
            Assert.Equal(0, textEvents);
            Assert.Equal(0, progressEvents);

            // All mutable properties reverted accurately!
            Assert.Equal("Score: 42", label.text);
            Assert.True(label.ClassListContains("hud-text"));
            Assert.True(label.ClassListContains("highlight"));
            Assert.False(label.ClassListContains("danger"));
            Assert.Equal(new Color(1f, 0.5f, 0.25f, 1f), label.style.color.value);
            Assert.Equal(new Color(0.1f, 0.2f, 0.3f, 0.8f), label.style.backgroundColor.value);
            Assert.Equal(0.75f, label.style.opacity.value, 4);
            Assert.Equal(StyleKeyword.Null, label.style.display.keyword);
            Assert.Equal(StyleKeyword.Null, label.style.visibility.keyword);
            Assert.Equal(new Length(220f, LengthUnit.Pixel), label.style.width.value);
            Assert.Equal(new Length(40f, LengthUnit.Pixel), label.style.height.value);
            Assert.Equal("score-tag-t0", label.userData);

            Assert.True(toggle.value);
            Assert.Equal(0.75f, slider.value, 4);
            Assert.Equal(7, sliderInt.value);
            Assert.Equal("Hero", textField.value);
            Assert.Equal(65f, progress.value, 4);
            Assert.Equal("HP 65%", progress.title);
            Assert.False(btn.enabledSelf);
            Assert.Equal(PickingMode.Ignore, btn.pickingMode);
            Assert.Equal("Locked", btn.text);

            // Registered callbacks are STILL wired and fire normally AFTER restore!
            toggle.value = false;
            slider.value = 0.25f;
            sliderInt.value = 3;
            textField.value = "Updated";
            progress.value = 50f;
            Assert.Equal(1, toggleEvents);
            Assert.Equal(1, sliderEvents);
            Assert.Equal(1, intSliderEvents);
            Assert.Equal(1, textEvents);
            Assert.Equal(1, progressEvents);
        }

        [Fact]
        public void Coroutines_MultiLevelWaitChainPrune_PreservesSharedBackRef_And_SupportsDelegatesAndVisualElements()
        {
            double origTime = Time.s_Time;
            int origFrame = Time.s_FrameCount;
            try
            {
                Time.s_FrameCount = 70;
                Time.s_Time = 7.0;

                var settings = Track(ScriptableObject.CreateInstance<PanelSettings>());
                var uiGo = Track(new GameObject("CoroUiDoc"));
                var doc = uiGo.AddComponent<UIDocument>();
                doc.panelSettings = settings;
                var liveLabel = new Label("Initial") { name = "coro-label" };
                doc.rootVisualElement.Add(liveLabel);

                var go = Track(new GameObject("ChainAndDelegateHost"));
                var host = go.AddComponent<CheckpointChainAndDelegateBehaviour>();
                host.StartChainAndDelegates(liveLabel);
                // 5 active coroutines: ChainA -> ChainB -> BadC, SurvivorD (shares payload with ChainA!), DelegateAndUiRoutine.
                Assert.Equal(5, Coroutines.ActiveCount);

                byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out _);

                liveLabel.text = "Mutated";
                host.SurvivorSawSharedCount = -1;
                host.DelegateSum = -1;
                host.UiLabelTextSeen = null;

                var report = PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);
                // ChainA, ChainB, BadC were all pruned via fixed-point pruning; SurvivorD + DelegateAndUiRoutine survived!
                Assert.Equal(2, Coroutines.ActiveCount);
                Assert.Contains(report.SkippedGroups, g => g.Reason == "coroutine_non_serializable" && g.TypeName.Contains("MemoryStream"));
                Assert.Contains(report.SkippedGroups, g => g.Reason == "coroutine_non_serializable" && g.SampleField.Contains("waiting_on_skipped_coroutine"));

                Time.s_FrameCount = 71;
                Time.s_Time = 7.1;
                Coroutines.Run(Coroutines.Phase.Update);

                // SurvivorD MUST still hold the non-null shared list (re-captured after ChainA was pruned!).
                Assert.Equal(2, host.SurvivorSawSharedCount);
                // Open instance delegate (7*10=70) + closed static bound delegate (5+100=105) + live VisualElement ref!
                Assert.Equal(175, host.DelegateSum);
                Assert.Equal("Initial", host.UiLabelTextSeen);
                Assert.Equal("UpdatedByCoroutine", liveLabel.text);
            }
            finally
            {
                Time.s_Time = origTime;
                Time.s_FrameCount = origFrame;
            }
        }

        [Fact]
        public void UIDocument_PanelSettingsSwap_DisabledTransition_ChildParentUI_And_RemovedNamedSibling()
        {
            var settingsA = Track(ScriptableObject.CreateInstance<PanelSettings>());
            var settingsB = Track(ScriptableObject.CreateInstance<PanelSettings>());
            var assetA = Track(ScriptableObject.CreateInstance<VisualTreeAsset>());
            var assetB = Track(ScriptableObject.CreateInstance<VisualTreeAsset>());

            var parentGo = Track(new GameObject("ParentHud"));
            var parentDoc = parentGo.AddComponent<UIDocument>();
            parentDoc.panelSettings = settingsA;
            parentDoc.visualTreeAsset = assetA;

            var childGo = Track(new GameObject("ChildHud"));
            childGo.transform.SetParent(parentGo.transform, false);
            var childDoc = childGo.AddComponent<UIDocument>();
            // Child inherits parent's PanelSettings via m_ParentUI.
            Assert.NotNull(childDoc.rootVisualElement);

            var badge = new Label("Badge T0") { name = "deleted-badge" };
            var survivor = new Label("Survivor T0") { name = "survivor-label" };
            parentDoc.rootVisualElement.Add(badge);
            parentDoc.rootVisualElement.Add(survivor);

            var disabledGo = Track(new GameObject("DisabledHud"));
            var disabledDoc = disabledGo.AddComponent<UIDocument>();
            disabledDoc.panelSettings = settingsA;
            disabledDoc.enabled = false;
            Assert.Null(disabledDoc.rootVisualElement);

            byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out _);

            // Mutate post-T0:
            // 1. Swap BOTH visualTreeAsset AND panelSettings on parentDoc to settingsB/assetB.
            parentDoc.visualTreeAsset = assetB;
            parentDoc.panelSettings = settingsB;
            Assert.Contains(parentDoc, settingsB.m_AttachedUIDocuments);
            Assert.DoesNotContain(parentDoc, settingsA.m_AttachedUIDocuments);

            // 2. Enable disabledDoc post-T0 so it attaches a root tree.
            disabledDoc.enabled = true;
            Assert.NotNull(disabledDoc.rootVisualElement);

            // Restore!
            PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);

            // Old settingsB MUST have detached parentDoc cleanly (no leak!), and settingsA re-attached!
            Assert.Same(settingsA, parentDoc.panelSettings);
            Assert.Same(assetA, parentDoc.visualTreeAsset);
            Assert.DoesNotContain(parentDoc, settingsB.m_AttachedUIDocuments);
            Assert.Contains(parentDoc, settingsA.m_AttachedUIDocuments);

            // disabledDoc restored back to disabled & detached!
            Assert.False(disabledDoc.enabled);
            Assert.Null(disabledDoc.rootVisualElement);

            // Child UIDocument stayed attached under parentDoc's root!
            Assert.NotNull(childDoc.rootVisualElement);
            Assert.Same(parentDoc.rootVisualElement, childDoc.rootVisualElement.hierarchy.parent);

            // Now test removed named sibling fallback:
            // Capture a clean snapshot with [badge("deleted-badge"), survivor("survivor-label")],
            // remove badge post-T0 so survivor shifts into index 0, and verify restore does NOT
            // overwrite survivor with badge's text!
            var freshRoot = parentDoc.rootVisualElement;
            freshRoot.Clear();
            var badge2 = new Label("Badge T0") { name = "deleted-badge" };
            var survivor2 = new Label("Survivor T0") { name = "survivor-label" };
            freshRoot.Add(badge2);
            freshRoot.Add(survivor2);
            byte[] siblingSnap = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out _);

            freshRoot.Remove(badge2);
            survivor2.text = "Survivor Mutated";
            Assert.Equal(1, freshRoot.hierarchy.childCount);
            Assert.Same(survivor2, freshRoot.hierarchy[0]);

            PlayModeCheckpoint.Restore(siblingSnap, PlayModeCheckpoint.DefaultFlags);
            Assert.Equal("Survivor T0", survivor2.text);
        }

        [Fact]
        public void LegacyAnimation_MidClipPlaybackState_RestoresExactTimeAndResumesPlaying()
        {
            // Regression test: legacy UnityEngine.Animation clips (e.g. intro camera zoom clips)
            // that finish after T0 must rewind back to their exact T0 time/enabled/playing state,
            // clear stale culled time, and continue animating forward when restored.
            var go = Track(new GameObject("LegacyAnimHost"));
            var anim = go.AddComponent<Animation>();
            var clip = Track(new AnimationClip { name = "ZoomClip", legacy = true });
            clip.SetCurve("", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 2f, 10f));
            anim.AddClip(clip, "ZoomClip");
            anim.clip = clip;
            anim.playAutomatically = true;
            Assert.True(anim.Play("ZoomClip"));
            anim.Step(0f); // clear initial m_Fresh tick (simulating mid-playback clip)

            // Advance to t=0.5s (mid-clip: x=2.5)
            var state = anim["ZoomClip"];
            state.time = 0.5f;
            anim.Sample();
            Assert.Equal(2.5f, go.transform.localPosition.x, 2);
            Assert.True(anim.isPlaying);

            byte[] snapshot = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out _);

            // Simulate post-T0 culled time accumulation AND finish/stop clip (x=10.0, isPlaying=false).
            anim.cullingType = AnimationCullingType.BasedOnRenderers;
            anim.Step(0.1f); // fresh step
            anim.Step(0.75f); // culled time accumulated on invisible GO
            state.time = 2.0f;
            anim.Sample();
            anim.Stop();
            Assert.False(anim.isPlaying);
            Assert.Equal(10f, go.transform.localPosition.x, 2);

            PlayModeCheckpoint.Restore(snapshot, PlayModeCheckpoint.DefaultFlags);

            // Exact mid-clip playback state restored!
            Assert.True(anim.isPlaying);
            Assert.Equal(AnimationCullingType.AlwaysAnimate, anim.cullingType);
            Assert.Equal(0.5f, anim["ZoomClip"].time, 3);
            Assert.Equal(2.5f, go.transform.localPosition.x, 2);

            // Stepping forward by 0.25s must advance from 0.50s -> 0.75s (x=3.75), NOT jump by stale 0.75s culled time!
            anim.Step(0.25f);
            Assert.Equal(0.75f, anim["ZoomClip"].time, 3);
            Assert.Equal(3.75f, go.transform.localPosition.x, 2);
        }

        [Fact]
        public void CorruptUBCKv2_DuplicateCoroutineIdAndMidRestoreFailure_RejectWithoutLeakingShells()
        {
            double origTime = Time.s_Time;
            int origFrame = Time.s_FrameCount;
            try
            {
                Time.s_FrameCount = 10;
                Time.s_Time = 1.0;

                var go = Track(new GameObject("CorruptCoroHost"));
                var host = go.AddComponent<CheckpointMixedCoroutinesBehaviour>();
                host.GoodBeforeHandle = host.StartCoroutine(SimpleCoro());
                var second = host.StartCoroutine(SimpleCoro());
                Assert.NotNull(second);
                Assert.Equal(2, Coroutines.ActiveCount);

                byte[] validSnap = PlayModeCheckpoint.Capture(PlayModeCheckpoint.DefaultFlags, out _);

                // Patch Tier 2's trailing skipped-fields count (at the very end of the UBCK buffer,
                // right AFTER ParseAndPreallocateCoroutines has preallocated all 2 shells!) to a
                // huge invalid varint so Restore throws AFTER Step 4 -> finally block must discard
                // all preallocated shells with 0 leaks in Coroutines.s_ByPtr!
                byte[] corruptAfterPrealloc = (byte[])validSnap.Clone();
                // Last 2 bytes of validSnap are skipCount=0, warnCount=0 inside the Tier 2 section.
                // Corrupting skipCount to 120 causes ReadVarU32 string reads to hit EOF mid-Tier 2!
                corruptAfterPrealloc[corruptAfterPrealloc.Length - 2] = 120;
                Assert.Throws<InvalidDataException>(() => PlayModeCheckpoint.Restore(corruptAfterPrealloc, PlayModeCheckpoint.DefaultFlags));
                Assert.Equal(0, Coroutines.ActiveCount);

                // Sanity: restoring the untouched valid snapshot still succeeds cleanly!
                PlayModeCheckpoint.Restore(validSnap, PlayModeCheckpoint.DefaultFlags);
                Assert.Equal(2, Coroutines.ActiveCount);
            }
            finally
            {
                Time.s_Time = origTime;
                Time.s_FrameCount = origFrame;
            }

            static IEnumerator SimpleCoro()
            {
                yield return null;
                yield return null;
            }
        }

        static int IndexOfBytes(byte[] haystack, byte[] needle)
        {
            for (int i = 0; i <= haystack.Length - needle.Length; i++)
            {
                bool match = true;
                for (int j = 0; j < needle.Length; j++)
                {
                    if (haystack[i + j] != needle[j]) { match = false; break; }
                }
                if (match) return i;
            }
            return -1;
        }
    }

    [Flags]
    public enum CheckpointBigUlongFlags : ulong
    {
        None = 0UL,
        LowBit = 1UL,
        HighBit = 1UL << 63,
    }

    public sealed class CheckpointDeepNode
    {
        public int Depth;
        public CheckpointDeepNode Child;
        public List<CheckpointTestStats> ValueList;
        public Dictionary<string, CheckpointTestStats> ValueDict;
        public HashSet<CheckpointTestStats> ValueSet;
    }

    public sealed class CheckpointDeepEdgeCaseBehaviour : MonoBehaviour
    {
        public CheckpointDeepNode RootChain;
        public int? NullableZero = 0;
        public CheckpointBigUlongFlags BigFlags = CheckpointBigUlongFlags.HighBit | CheckpointBigUlongFlags.LowBit;

        public void BuildDeepChain(int depth)
        {
            var root = new CheckpointDeepNode { Depth = 0 };
            var cur = root;
            for (int i = 1; i <= depth; i++)
            {
                var next = new CheckpointDeepNode
                {
                    Depth = i,
                    ValueList = i >= depth - 6
                        ? new List<CheckpointTestStats>
                        {
                            new CheckpointTestStats { Level = i, Mana = 1.5f, Anchor = Vector3.one },
                            new CheckpointTestStats { Level = i + 1, Mana = 2.5f, Anchor = Vector3.up },
                        }
                        : null,
                    ValueDict = i >= depth - 6
                        ? new Dictionary<string, CheckpointTestStats>
                        {
                            ["k"] = new CheckpointTestStats { Level = i, Mana = 3.5f },
                        }
                        : null,
                    ValueSet = i >= depth - 6
                        ? new HashSet<CheckpointTestStats>
                        {
                            new CheckpointTestStats { Level = i, Mana = 4.5f },
                        }
                        : null,
                };
                cur.Child = next;
                cur = next;
            }
            RootChain = root;
        }
    }

    public sealed class CheckpointHelperWithHandle
    {
        public int Counter;
        public IntPtr NativePtr;
        public Action OnChanged;
        public List<Action> Callbacks;
    }

    public struct CheckpointStructWithHandle
    {
        public int Value;
        public Action OnTick;
    }

    public sealed class CheckpointInPlaceEdgeCaseBehaviour : MonoBehaviour
    {
        public CheckpointHelperWithHandle Helper;
        public CheckpointStructWithHandle StructWithCallback;
        public List<Action> DirectCallbacks;
        public CheckpointGraphNode DistinctA;
        public CheckpointGraphNode DistinctB;
    }

    sealed class CheckpointUnloadableStub
    {
        public int GoodInstanceField;
        public static int GoodStaticField;
    }

    public sealed class CustomUserVisualElement : UnityEngine.UIElements.VisualElement
    {
        public string TagValue;
    }

    public sealed class CheckpointUiWidgetHost : MonoBehaviour
    {
        public int Score;
        public CustomUserVisualElement Widget;
    }

    public sealed class CheckpointContainerEdgeCaseBehaviour : MonoBehaviour
    {
        public readonly LinkedList<int> DeepLinked = new LinkedList<int>();
        public readonly Dictionary<string, int> CaseInsensitiveMap = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        public List<int> DistinctListA = new List<int>();
        public List<int> DistinctListB = new List<int>();
    }

    public sealed class CheckpointRuntimeHandlesBehaviour : MonoBehaviour
    {
        public int Counter;
        public Lazy<int> LazyValue;
        public Regex Matcher;
        public ReaderWriterLock RwLock;
        public HandleRef Handle;
    }

    public static class CheckpointSharedStaticHolder
    {
        public static List<string> SharedList;
    }

    public sealed class CheckpointSharedStaticSo : ScriptableObject
    {
        public List<string> SharedList;
        public ScriptableObject ConfigSoRef;
    }

    public sealed class CheckpointSoRefBehaviour : MonoBehaviour
    {
        public CheckpointSharedStaticSo Asset;
    }

    public sealed class CheckpointAliasedOversizedBehaviour : MonoBehaviour
    {
        public int Tag;
        public byte[] Primary;
        public byte[] Alias;
    }

    sealed class FakeUnloadableType : TypeDelegator
    {
        public FakeUnloadableType(Type inner) : base(inner) { }

        public override Type BaseType => typeof(object);

        public override FieldInfo[] GetFields(BindingFlags bindingAttr)
        {
            var real = base.GetFields(bindingAttr);
            var list = new List<FieldInfo>(real.Length + 1);
            list.AddRange(real);
            bool wantStatic = (bindingAttr & BindingFlags.Static) != 0;
            list.Add(new ThrowingFieldInfo(wantStatic ? "BrokenStaticField" : "BrokenInstanceField", wantStatic, this));
            return list.ToArray();
        }
    }

    sealed class ThrowingFieldInfo : FieldInfo
    {
        readonly string m_Name;
        readonly bool m_IsStatic;
        readonly Type m_Declaring;

        public ThrowingFieldInfo(string name, bool isStatic, Type declaring)
        {
            m_Name = name;
            m_IsStatic = isStatic;
            m_Declaring = declaring;
        }

        public override Type FieldType => throw new TypeLoadException("Could not load type 'System.Security.Principal.WindowsImpersonationContext'.");
        public override FieldAttributes Attributes => m_IsStatic ? (FieldAttributes.Public | FieldAttributes.Static) : FieldAttributes.Public;
        public override string Name => m_Name;
        public override Type DeclaringType => m_Declaring;
        public override Type ReflectedType => m_Declaring;
        public override RuntimeFieldHandle FieldHandle => default;
        public override object[] GetCustomAttributes(bool inherit) => Array.Empty<object>();
        public override object[] GetCustomAttributes(Type attributeType, bool inherit) => Array.Empty<object>();
        public override bool IsDefined(Type attributeType, bool inherit) => false;
        public override object GetValue(object obj) => null;
        public override void SetValue(object obj, object value, BindingFlags invokeAttr, Binder binder, CultureInfo culture) { }
    }

    public sealed class CheckpointCoroutineBehaviour : MonoBehaviour
    {
        public int SecondsCompleted;
        public int SecondsLocalSum;
        public int RealtimeCompleted;
        public int FixedCompleted;
        public int EndOfFrameCompleted;
        public int NestedInnerTicks;
        public int NestedOuterCompleted;
        public string NestedResult;
        public int ChildCompleted;
        public int ParentAfterChildCompleted;
        public int WaitUntilCompleted;
        public int WaitWhileCompleted;
        public bool GateOpen;
        public bool Busy = true;
        public List<string> OrderLog = new List<string>();
        public Coroutine SecondsHandle;
        public WaitForFixedUpdate CachedFixedYield = new WaitForFixedUpdate();

        public void StartAllRoutines()
        {
            SecondsHandle = StartCoroutine(SecondsRoutine(33, 66));
            StartCoroutine(RealtimeRoutine());
            StartCoroutine(FixedThenEndOfFrameRoutine());
            StartCoroutine(OuterNestedRoutine());
            StartCoroutine(ParentChildRoutine());
            StartCoroutine(WaitPredicateRoutine());
        }

        IEnumerator SecondsRoutine(int a, int b)
        {
            int localSum = a + b;
            yield return new WaitForSeconds(1.0f);
            SecondsLocalSum = localSum;
            SecondsCompleted++;
        }

        IEnumerator RealtimeRoutine()
        {
            yield return new WaitForSecondsRealtime(0.12f);
            RealtimeCompleted++;
        }

        IEnumerator FixedThenEndOfFrameRoutine()
        {
            yield return CachedFixedYield;
            FixedCompleted++;
            yield return new WaitForEndOfFrame();
            EndOfFrameCompleted++;
        }

        IEnumerator OuterNestedRoutine()
        {
            string prefix = "inner-";
            yield return InnerRoutine(42);
            NestedResult = prefix + "42-done";
            NestedOuterCompleted++;
            OrderLog.Add("nested-outer-done");
        }

        IEnumerator InnerRoutine(int code)
        {
            NestedInnerTicks++;
            yield return null;
            NestedInnerTicks++;
            yield return null;
            NestedInnerTicks++;
            OrderLog.Add("nested-inner-" + NestedInnerTicks);
        }

        IEnumerator ParentChildRoutine()
        {
            yield return StartCoroutine(ChildRoutine());
            ParentAfterChildCompleted++;
            OrderLog.Add("parent-done");
        }

        IEnumerator ChildRoutine()
        {
            yield return null;
            yield return null;
            ChildCompleted++;
            OrderLog.Add("child-done");
        }

        IEnumerator WaitPredicateRoutine()
        {
            yield return new WaitUntil(() => GateOpen);
            WaitUntilCompleted++;
            yield return new WaitWhile(() => Busy);
            WaitWhileCompleted++;
        }
    }

    public sealed class CheckpointMixedCoroutinesBehaviour : MonoBehaviour
    {
        public int GoodBeforeTicks;
        public int GoodAfterTicks;
        public List<string> SharedTag = new List<string> { "t0" };
        public List<string> ResumeOrder = new List<string>();
        public Coroutine GoodBeforeHandle;
        public Coroutine BadHandle;

        public void StartMixed()
        {
            GoodBeforeHandle = StartCoroutine(GoodBefore());
            BadHandle = StartCoroutine(BadStreamRoutine());
            StartCoroutine(WaitOnBadRoutine());
            StartCoroutine(GoodAfter());
        }

        IEnumerator GoodBefore()
        {
            yield return null;
            GoodBeforeTicks++;
            ResumeOrder.Add("before");
        }

        IEnumerator BadStreamRoutine()
        {
            var transientList = new List<string> { "should-rollback" };
            var liveStream = new MemoryStream(new byte[] { 1, 2, 3 });
            yield return null;
            GC.KeepAlive(transientList);
            liveStream.Dispose();
        }

        IEnumerator WaitOnBadRoutine()
        {
            yield return BadHandle;
        }

        IEnumerator GoodAfter()
        {
            yield return null;
            GoodAfterTicks++;
            ResumeOrder.Add("after");
        }
    }

    public sealed class CheckpointDelegateTarget
    {
        public int Scale;
        public int ComputeScaled(int x) => x * Scale;
        public static int StaticOffset(CheckpointDelegateTarget self) => self.Scale + 100;
    }

    public sealed class CheckpointChainAndDelegateBehaviour : MonoBehaviour
    {
        public int SurvivorSawSharedCount;
        public int DelegateSum;
        public string UiLabelTextSeen;
        Coroutine m_ChainB;
        Coroutine m_BadC;

        public void StartChainAndDelegates(Label liveLabel)
        {
            // Shared object created exclusively inside coroutines (not stored on MonoBehaviour):
            // ChainA is started BEFORE SurvivorD, so ChainA defines ValManagedObject(shared)
            // during pass 1 while SurvivorD emits ValManagedBackRef(shared).
            // ChainA waits on ChainB -> BadC (MemoryStream fails), so both ChainA and ChainB
            // get pruned; pass 2 must re-capture SurvivorD with a valid definition of shared!
            var shared = new List<string> { "alpha", "beta" };

            m_BadC = StartCoroutine(BadLeafRoutine());
            m_ChainB = StartCoroutine(ChainBRoutine());
            StartCoroutine(ChainARoutine(shared));
            StartCoroutine(SurvivorDRoutine(shared));
            StartCoroutine(DelegateAndUiRoutine(liveLabel));
        }

        IEnumerator BadLeafRoutine()
        {
            var s = new MemoryStream(new byte[] { 9, 8, 7 });
            yield return null;
            s.Dispose();
        }

        IEnumerator ChainBRoutine()
        {
            yield return m_BadC;
        }

        IEnumerator ChainARoutine(List<string> shared)
        {
            yield return m_ChainB;
            GC.KeepAlive(shared);
        }

        IEnumerator SurvivorDRoutine(List<string> shared)
        {
            yield return null;
            SurvivorSawSharedCount = shared != null ? shared.Count : -99;
        }

        IEnumerator DelegateAndUiRoutine(Label liveLabel)
        {
            var targetA = new CheckpointDelegateTarget { Scale = 10 };
            var targetB = new CheckpointDelegateTarget { Scale = 5 };
            // Open instance delegate (IsStatic=false, Target=null)
            var openInst = (Func<CheckpointDelegateTarget, int, int>)Delegate.CreateDelegate(
                typeof(Func<CheckpointDelegateTarget, int, int>),
                typeof(CheckpointDelegateTarget).GetMethod(nameof(CheckpointDelegateTarget.ComputeScaled))!);
            // Closed static delegate bound to first argument (IsStatic=true, Target=targetB)
            var closedStatic = (Func<int>)Delegate.CreateDelegate(
                typeof(Func<int>),
                targetB,
                typeof(CheckpointDelegateTarget).GetMethod(nameof(CheckpointDelegateTarget.StaticOffset))!);

            yield return null;
            DelegateSum = openInst(targetA, 7) + closedStatic();
            UiLabelTextSeen = liveLabel.text;
            liveLabel.text = "UpdatedByCoroutine";
        }
    }

    public sealed class CheckpointNativeCollectionsBehaviour : MonoBehaviour
    {
        public NativeArray<float> Floats;
        public NativeArray<int> ResizedInts;
        public NativeArray<float> UncreatedAtT0;
        public NativeArray<int> StaleDisposed;
        public NativeArray<IntPtr> PointerArray;
        public NativeArray<byte> OversizedBytes;
        public Unbound.Collections.NativeList<int> IntList;
        public Unbound.Collections.NativeList<int> RecreatedList;
    }
}

namespace Unbound.Collections
{
    /// <summary>Duck-typed test NativeList matching the Unity.Collections.NativeList&lt;T&gt; API
    /// surface (IsCreated, Length, AsArray, ResizeUninitialized, Dispose, (int, Allocator) ctor)
    /// to verify zero-hard-dependency reflection/duck-typed capture and in-place restore.</summary>
    public struct NativeList<T> : IDisposable where T : struct
    {
        sealed class Storage
        {
            public static int NextIdentity = 1;
            public readonly int Identity = NextIdentity++;
            public NativeArray<T> Buffer;
            public int Length;
            public bool Disposed;
        }

        Storage m_Storage;

        public NativeList(int initialCapacity, Allocator allocator)
        {
            m_Storage = new Storage
            {
                Buffer = new NativeArray<T>(Math.Max(1, initialCapacity), allocator),
                Length = 0,
            };
        }

        public bool IsCreated => m_Storage != null && !m_Storage.Disposed && m_Storage.Buffer.IsCreated;
        public int BufferIdentity => m_Storage != null ? m_Storage.Identity : 0;
        public int Length => IsCreated ? m_Storage.Length : 0;

        public T this[int index]
        {
            get => m_Storage.Buffer[index];
            set => m_Storage.Buffer[index] = value;
        }

        public void Add(T value)
        {
            int idx = m_Storage.Length;
            EnsureCapacity(idx + 1);
            m_Storage.Buffer[idx] = value;
            m_Storage.Length = idx + 1;
        }

        public void ResizeUninitialized(int newLength)
        {
            EnsureCapacity(newLength);
            m_Storage.Length = newLength;
        }

        void EnsureCapacity(int needed)
        {
            if (needed <= m_Storage.Buffer.Length) return;
            int newCap = Math.Max(needed, m_Storage.Buffer.Length * 2);
            var next = new NativeArray<T>(newCap, Allocator.Persistent);
            for (int i = 0; i < m_Storage.Length; i++) next[i] = m_Storage.Buffer[i];
            m_Storage.Buffer.Dispose();
            m_Storage.Buffer = next;
        }

        public NativeArray<T> AsArray()
        {
            return m_Storage.Buffer.GetSubArray(0, m_Storage.Length);
        }

        public void Dispose()
        {
            if (m_Storage != null && !m_Storage.Disposed)
            {
                if (m_Storage.Buffer.IsCreated) m_Storage.Buffer.Dispose();
                m_Storage.Disposed = true;
            }
        }
    }
}

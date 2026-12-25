using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using Unbound.Runtime;
using Unbound.Tests;
using UnityEngine.SceneManagement;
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

            // Active coroutine was stopped cleanly & non-serializable handles reported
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
}

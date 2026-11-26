using System.Collections.Generic;
using Unbound.Runtime;
using Unbound.Tests;
using Xunit;

namespace UnityEngine.Tests
{
    public class ActivationOrderRecorder : MonoBehaviour
    {
        internal static readonly List<string> s_Log = new List<string>();
        public string Label;

        void Awake() => Note("A");
        void OnEnable() => Note("E");
        void OnDisable() => Note("D");

        void Note(string callback)
        {
            if (Label != null) s_Log.Add(Label + ":" + callback);
        }
    }

    [DefaultExecutionOrder(-10)]
    public class EarlyActivationOrderRecorder : ActivationOrderRecorder
    {
    }

    public class OtherActivationOrderRecorder : ActivationOrderRecorder
    {
    }

    [ExecuteAlways]
    public class EditActivationOrderRecorder : ActivationOrderRecorder
    {
    }

    [ExecuteAlways, DefaultExecutionOrder(-10)]
    public class EarlyEditActivationOrderRecorder : ActivationOrderRecorder
    {
    }

    /// <summary>The order of a hierarchy's callbacks when it is activated or deactivated (Unity 6000.0.71f1,
    /// tests/projects/activationcontrols).</summary>
    public class ActivationOrderTests : System.IDisposable
    {
        readonly System.IDisposable m_Release = TestRelease.Pin(TestRelease.Measured);

        public void Dispose() => m_Release.Dispose();

        static Dictionary<string, GameObject> Tree(bool active = true)
        {
            var nodes = new Dictionary<string, GameObject>();
            foreach (var name in new[] { "P", "C1", "G", "C2" }) nodes[name] = new GameObject(name);
            if (!active) nodes["P"].SetActive(false);
            nodes["C1"].transform.SetParent(nodes["P"].transform, false);
            nodes["G"].transform.SetParent(nodes["C1"].transform, false);
            nodes["C2"].transform.SetParent(nodes["P"].transform, false);
            return nodes;
        }

        static T Add<T>(Dictionary<string, GameObject> nodes, string node, string label) where T : ActivationOrderRecorder
        {
            var r = nodes[node].AddComponent<T>();
            r.Label = label;
            return r;
        }

        static string[] Logged(System.Action action)
        {
            ActivationOrderRecorder.s_Log.Clear();
            action();
            var log = ActivationOrderRecorder.s_Log.ToArray();
            ActivationOrderRecorder.s_Log.Clear();
            return log;
        }

        [Fact]
        public void DeactivationRunsInHierarchyPostOrderWhateverTheExecutionOrder()
        {
            var t = Tree();
            try
            {
                Add<ActivationOrderRecorder>(t, "C2", "C2");
                Add<ActivationOrderRecorder>(t, "G", "G");
                Add<ActivationOrderRecorder>(t, "P", "P.a");
                Add<EarlyActivationOrderRecorder>(t, "P", "P.early");
                Add<ActivationOrderRecorder>(t, "C1", "C1");
                Assert.Equal(new[] { "G:D", "C1:D", "C2:D", "P.a:D", "P.early:D" }, Logged(() => t["P"].SetActive(false)));
                // A subtree: its children before it.
                t["P"].SetActive(true);
                Assert.Equal(new[] { "G:D", "C1:D" }, Logged(() => t["C1"].SetActive(false)));
            }
            finally
            {
                Object.DestroyImmediate(t["P"]);
            }
        }

        [Fact]
        public void ActivationRunsInExecutionOrderThenOldestRuntimeObjectFirst()
        {
            var t = Tree();
            try
            {
                Add<ActivationOrderRecorder>(t, "C2", "C2");
                Add<OtherActivationOrderRecorder>(t, "C1", "C1.other");
                Add<ActivationOrderRecorder>(t, "P", "P");
                Add<ActivationOrderRecorder>(t, "G", "G");
                Add<EarlyActivationOrderRecorder>(t, "C2", "C2.early");
                t["P"].SetActive(false);
                // Neither the hierarchy nor the class: execution order, then descending instance id
                // (among runtime objects, creation order); re-enabling one does not move it.
                var c1 = t["C1"].GetComponent<OtherActivationOrderRecorder>();
                t["P"].SetActive(true);
                c1.enabled = false;
                c1.enabled = true;
                t["P"].SetActive(false);
                Assert.Equal(new[] { "C2.early:E", "C2:E", "C1.other:E", "P:E", "G:E" }, Logged(() => t["P"].SetActive(true)));
            }
            finally
            {
                Object.DestroyImmediate(t["P"]);
            }
        }

        [Fact]
        public void AFirstActivationWakesEachScriptInTheSameOrder()
        {
            var t = Tree(active: false);
            try
            {
                Add<ActivationOrderRecorder>(t, "C2", "C2");
                Add<ActivationOrderRecorder>(t, "C1", "C1");
                Add<ActivationOrderRecorder>(t, "P", "P");
                Add<ActivationOrderRecorder>(t, "G", "G");
                Assert.Equal(new[] { "C2:A", "C2:E", "C1:A", "C1:E", "P:A", "P:E", "G:A", "G:E" }, Logged(() => t["P"].SetActive(true)));
            }
            finally
            {
                Object.DestroyImmediate(t["P"]);
            }
        }

        [Fact]
        public void ReparentingUnderAnInactiveParentDeactivatesInPostOrder()
        {
            var t = Tree();
            var holder = new GameObject("H");
            holder.SetActive(false);
            try
            {
                Add<ActivationOrderRecorder>(t, "G", "G");
                Add<ActivationOrderRecorder>(t, "C1", "C1");
                Assert.Equal(new[] { "G:D", "C1:D" }, Logged(() => t["C1"].transform.SetParent(holder.transform, false)));
                Assert.Equal(new[] { "G:E", "C1:E" }, Logged(() => t["C1"].transform.SetParent(t["P"].transform, false)));
            }
            finally
            {
                Object.DestroyImmediate(t["P"]);
                Object.DestroyImmediate(holder);
            }
        }

        // A Play-mode scene with its prefab instance expanded: instance 100's root IP (written after
        // its child IC) and the scene's own GameObject Own.
        const string InstanceScene = @"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &10
GameObject:
  m_Component:
  - component: {fileID: 11}
  m_Name: Own
  m_IsActive: 1
--- !u!4 &11
Transform:
  m_GameObject: {fileID: 10}
  m_Children: []
  m_Father: {fileID: 0}
--- !u!1 &40
GameObject:
  m_PrefabInstance: {fileID: 100}
  m_Component:
  - component: {fileID: 41}
  m_Name: IC
  m_IsActive: 1
--- !u!4 &41
Transform:
  m_PrefabInstance: {fileID: 100}
  m_GameObject: {fileID: 40}
  m_Children: []
  m_Father: {fileID: 31}
--- !u!1 &30
GameObject:
  m_PrefabInstance: {fileID: 100}
  m_Component:
  - component: {fileID: 31}
  m_Name: IP
  m_IsActive: 1
--- !u!4 &31
Transform:
  m_PrefabInstance: {fileID: 100}
  m_GameObject: {fileID: 30}
  m_Children:
  - {fileID: 41}
  m_Father: {fileID: 0}
--- !u!1001 &100
PrefabInstance:
  m_SourcePrefab: {fileID: 100100000, guid: 0123456789abcdef0123456789abcdef, type: 3}
";

        [Fact]
        public void APlayModeScenesPrefabInstanceIsCopiedWithRuntimeIdsInHierarchyOrder()
        {
            bool playing = EditorSession.IsPlaying;
            EditorSession.IsPlaying = true;
            LoadedFile file = null;
            try
            {
                file = ObjectGraphBuilder.Build(UnityYaml.Parse(InstanceScene), "instance.unity", null, ObjectGraphBuilder.Kind.Scene, null);
            }
            finally
            {
                EditorSession.IsPlaying = playing;
            }
            var own = (GameObject)file.Objects[10];
            var ip = (GameObject)file.Objects[30];
            var ic = (GameObject)file.Objects[40];
            try
            {
                Assert.True(own.GetInstanceID() > 0);
                Assert.True(file.Objects[11].GetInstanceID() > 0);
                // The copy's objects are made after the file's own in hierarchy order, the root
                // before its child (GameObjects, then components).
                Assert.True(ip.GetInstanceID() < 0);
                Assert.True(ip.GetInstanceID() > ic.GetInstanceID());
                Assert.True(file.Objects[31].GetInstanceID() < 0);
                Assert.True(file.Objects[31].GetInstanceID() > file.Objects[41].GetInstanceID());
                // The hierarchy and the component lists are as written.
                Assert.Same(ip.transform, ic.transform.parent);
                Assert.Same(file.Objects[41], ic.transform);
            }
            finally
            {
                foreach (var go in new[] { own, ip }) Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void AnUnmeasuredReleaseKeepsTheHierarchyOrder()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            var t = Tree();
            try
            {
                Add<ActivationOrderRecorder>(t, "C2", "C2");
                Add<ActivationOrderRecorder>(t, "G", "G");
                Add<ActivationOrderRecorder>(t, "P", "P");
                Add<ActivationOrderRecorder>(t, "C1", "C1");
                Assert.Equal(new[] { "P:D", "C1:D", "G:D", "C2:D" }, Logged(() => t["P"].SetActive(false)));
                Assert.Equal(new[] { "P:E", "C1:E", "G:E", "C2:E" }, Logged(() => t["P"].SetActive(true)));
            }
            finally
            {
                Object.DestroyImmediate(t["P"]);
            }
        }

        [Fact]
        public void APlayModeSceneLoadWakesInAscendingInstanceIdOrder()
        {
            // A scene's own objects are read in fileID order with ascending ids; runtime objects stand
            // in for them here, so the newest (lowest id) wakes first.
            Assert.Equal(new[] { "G.early:A", "G.early:E", "C1:A", "C1:E", "C2:A", "C2:E", "P:A", "P:E" },
                SceneWake<ActivationOrderRecorder>(playing: true));
        }

        [Fact]
        public void AnEditModeSceneOpenWakesInHierarchyOrder()
        {
            // Unmeasured: an Edit-mode open keeps its prefab instances linked; the hierarchy order.
            Assert.Equal(new[] { "G.early:A", "G.early:E", "P:A", "P:E", "C1:A", "C1:E", "C2:A", "C2:E" },
                SceneWake<EditActivationOrderRecorder>(playing: false));
        }

        static string[] SceneWake<T>(bool playing) where T : ActivationOrderRecorder
        {
            bool wasPlaying = EditorSession.IsPlaying;
            var t = Tree(active: false);
            try
            {
                Add<T>(t, "P", "P");
                Add<T>(t, "C2", "C2");
                Add<T>(t, "C1", "C1");
                Add<EarlyEditActivationOrderRecorder>(t, "G", "G.early");
                var root = t["P"];
                root.m_IsActive = true;
                EditorSession.IsPlaying = playing;
                return Logged(() => SceneLoader.ActivateRoots(new[] { root }));
            }
            finally
            {
                EditorSession.IsPlaying = wasPlaying;
                Object.DestroyImmediate(t["P"]);
            }
        }
    }
}

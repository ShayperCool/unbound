using System.Collections.Generic;
using Unbound.Runtime;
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

    /// <summary>The order of a hierarchy's callbacks when it is activated or deactivated (Unity 6000.0.71f1,
    /// tests/projects/activationcontrols).</summary>
    public class ActivationOrderTests
    {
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

        [Fact]
        public void ASceneWakesItsPrefabInstancesScriptsFirstInTheListedOrder()
        {
            var t = Tree(active: false);
            try
            {
                var p = Add<ActivationOrderRecorder>(t, "P", "P");
                Add<ActivationOrderRecorder>(t, "C2", "C2");
                var c1 = Add<ActivationOrderRecorder>(t, "C1", "C1");
                Add<ActivationOrderRecorder>(t, "G", "G");
                t["P"].m_IsActive = true;
                var listed = new List<Component> { c1, t["C2"].GetComponent<ActivationOrderRecorder>(), t["G"].GetComponent<ActivationOrderRecorder>(), p };
                var instances = new HashSet<Component> { p, c1 };
                // The instances' scripts keep the list's order (P after C1), then the others go by
                // ascending instance id (G, the newest, before C2).
                Assert.Equal(new[] { "C1:A", "C1:E", "P:A", "P:E", "G:A", "G:E", "C2:A", "C2:E" },
                    Logged(() => Lifecycle.Activate(listed, Lifecycle.ScriptOrder.SceneLoad, instances)));
            }
            finally
            {
                Object.DestroyImmediate(t["P"]);
            }
        }

        [Fact]
        public void ALoadedSceneWakesInAscendingInstanceIdOrder()
        {
            // A scene's objects are read in fileID order with ascending ids; runtime objects stand in
            // for them here, so the newest (lowest id) wakes first.
            var t = Tree(active: false);
            try
            {
                Add<ActivationOrderRecorder>(t, "P", "P");
                Add<ActivationOrderRecorder>(t, "C2", "C2");
                Add<ActivationOrderRecorder>(t, "C1", "C1");
                Add<EarlyActivationOrderRecorder>(t, "G", "G.early");
                var root = t["P"];
                root.m_IsActive = true;
                Assert.Equal(new[] { "G.early:A", "G.early:E", "C1:A", "C1:E", "C2:A", "C2:E", "P:A", "P:E" },
                    Logged(() => SceneLoader.ActivateRoots(new[] { root })));
            }
            finally
            {
                Object.DestroyImmediate(t["P"]);
            }
        }
    }
}

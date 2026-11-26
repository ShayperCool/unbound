using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using Unity.Collections;
using UnityEngine;
using UnityEngine.SceneManagement;

/// <summary>
/// Writes values.jsonl in $ACTIVATIONCONTROLS_OUT (tests/value_probe.py rows): the order of
/// OnDisable and OnEnable when an already-awake hierarchy is deactivated and reactivated, in
/// cases that tell apart the orders that fit tests/projects/activationorder's capture: the order
/// the recorders were added, the order they were last enabled, the order their GameObjects were
/// last activated, several recorders on one GameObject, and a recorder added after the others.
/// Each case builds its own tree P { C1 { G }, C2 } from code, waits for every Start, then toggles
/// P; the rows are the callbacks in raw order with the recorder's label and its GameObject's
/// activeSelf and activeInHierarchy at that moment. Later cases add Awake (<c>A</c>) and the other
/// activation paths: a first activation, scene-loaded and instantiated hierarchies,
/// SetGameObjectsActive, reparenting, a subtree, an inactive child and scripts of several
/// classes and execution orders.
/// </summary>
public class ActivationControlsProbe : MonoBehaviour
{
    const string Variable = "ACTIVATIONCONTROLS_OUT";
    static StreamWriter output;
    static StreamWriter ids;
    static readonly List<string> s_Trace = new List<string>();
    static bool s_Recording;
    // The initial scene's callbacks, recorded until the driver starts (after that scene woke up).
    static bool s_Booting = true;
    static readonly List<string> s_Boot = new List<string>();

    public string Label;

    static void Row(string key, string value) => output.Write("{\"k\":\"" + key + "\",\"v\":\"" + value.Replace("\"", "'") + "\"}\n");

    void Record(string callback)
    {
        if (Label == null || !(s_Recording || s_Booting)) return;
        (s_Booting ? s_Boot : s_Trace).Add(Label + ":" + callback + (gameObject.activeSelf ? "+" : "-") + (gameObject.activeInHierarchy ? "+" : "-"));
    }

    void Awake() => Record("A");
    void OnEnable() => Record("E");
    void OnDisable() => Record("D");

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        s_Booting = false;
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
        var driver = new GameObject("driver").AddComponent<ActivationControlsProbe>();
        driver.StartCoroutine(driver.Run());
    }

    static Dictionary<string, GameObject> Tree()
    {
        var nodes = new Dictionary<string, GameObject>();
        foreach (var name in new[] { "P", "C1", "G", "C2" }) nodes[name] = new GameObject(name);
        nodes["C1"].transform.SetParent(nodes["P"].transform, false);
        nodes["G"].transform.SetParent(nodes["C1"].transform, false);
        nodes["C2"].transform.SetParent(nodes["P"].transform, false);
        return nodes;
    }

    static ActivationControlsProbe Add(Dictionary<string, GameObject> nodes, string node, string label)
    {
        var r = nodes[node].AddComponent<ActivationControlsProbe>();
        r.Label = label;
        return r;
    }

    /// <summary>The callbacks without their order (sorted), so their states stay compared apart
    /// from the order.</summary>
    static string States() => string.Join(" ", s_Trace.OrderBy(x => x, StringComparer.Ordinal).ToArray());

    IEnumerator Cycle(string key, Dictionary<string, GameObject> nodes, Action before, int settle = 0)
        => Cycle(key, nodes["P"], before, settle);

    /// <summary>Waits for every Start, then deactivates and reactivates <paramref name="target"/>
    /// (its root is destroyed afterwards).</summary>
    IEnumerator Cycle(string key, GameObject target, Action before, int settle = 0)
    {
        yield return null;
        yield return null;
        before?.Invoke();
        for (int i = 0; i < settle; i++) yield return null;
        Ids(key, target.transform.root.gameObject);
        Traced(key + ".off", () => target.SetActive(false));
        Traced(key + ".on", () => target.SetActive(true));
        UnityEngine.Object.Destroy(target.transform.root.gameObject);
        yield return null;
    }

    /// <summary>The callbacks <paramref name="action"/> sends: <c>key</c> in raw order and
    /// <c>key + "States"</c> sorted.</summary>
    static void Traced(string key, Action action)
    {
        s_Trace.Clear();
        s_Recording = true;
        action();
        s_Recording = false;
        Row(key, string.Join(" ", s_Trace.ToArray()));
        Row(key + "States", States());
        s_Trace.Clear();
    }

    /// <summary>Diagnostics outside the gated values: the recorders under a root by instance id.</summary>
    static void Ids(string key, GameObject root)
    {
        var all = root.GetComponentsInChildren<ActivationControlsProbe>(true);
        ids.Write(key + ": " + string.Join(" ", all.OrderBy(r => r.GetInstanceID()).Select(r => r.Label + "=" + r.GetInstanceID()
            + "/" + r.gameObject.GetInstanceID()).ToArray()) + "\n");
    }

    /// <summary>A tree whose root is inactive before its recorders are added, so they first wake when
    /// the root is activated.</summary>
    static Dictionary<string, GameObject> SleepingTree()
    {
        var t = Tree();
        t["P"].SetActive(false);
        return t;
    }

    static T Add<T>(Dictionary<string, GameObject> nodes, string node, string label) where T : ActivationControlsProbe
    {
        var r = nodes[node].AddComponent<T>();
        r.Label = label;
        return r;
    }

    /// <summary>The activation paths besides a SetActive toggle of an awake runtime tree.</summary>
    IEnumerator Paths()
    {
        // initial: Probe.unity's tree I (fileIDs ranked G < P < C2 < C1), woken by entering Play
        // mode before the driver started; then toggled.
        Row("initial.load", string.Join(" ", s_Boot.ToArray()));
        Row("initial.loadStates", string.Join(" ", s_Boot.OrderBy(x => x, StringComparer.Ordinal).ToArray()));
        var initial = SceneManager.GetActiveScene().GetRootGameObjects().First(root => root.name == "IP");
        yield return Cycle("initial", initial, null);

        // firstActivation: recorders added C2, C1, P, G under an inactive root, then the root
        // activated: their first Awake and OnEnable.
        var t = SleepingTree();
        foreach (var n in new[] { "C2", "C1", "P", "G" }) Add(t, n, n);
        Ids("firstActivation", t["P"]);
        var t1 = t;
        Traced("firstActivation.wake", () => t1["P"].SetActive(true));
        yield return Cycle("firstActivation", t, null);

        // classes: two classes of the default execution order, interleaved: C2 (other), C1, P
        // (other), G, added in that order under an inactive root.
        t = SleepingTree();
        Add<OtherActivationRecorder>(t, "C2", "C2.other");
        Add(t, "C1", "C1");
        Add<OtherActivationRecorder>(t, "P", "P.other");
        Add(t, "G", "G");
        var t2 = t;
        Traced("classes.wake", () => t2["P"].SetActive(true));
        yield return Cycle("classes", t, null);

        // ordersWake: order 10 on G added first, defaults on C2 and C1, order -10 on P added last,
        // under an inactive root.
        t = SleepingTree();
        Add<LateActivationRecorder>(t, "G", "G.late");
        Add(t, "C2", "C2");
        Add(t, "C1", "C1");
        Add<EarlyActivationRecorder>(t, "P", "P.early");
        var t3 = t;
        Traced("ordersWake.wake", () => t3["P"].SetActive(true));
        yield return Cycle("ordersWake", t, null);

        // inactiveChild: as add, with C2's GameObject inactive before P is toggled.
        t = Tree();
        foreach (var n in new[] { "C2", "C1", "P", "G" }) Add(t, n, n);
        var t4 = t;
        yield return Cycle("inactiveChild", t, () => t4["C2"].SetActive(false));

        // subtree: as add, toggling C1 instead of the root.
        t = Tree();
        foreach (var n in new[] { "C2", "C1", "P", "G" }) Add(t, n, n);
        yield return Cycle("subtree", t["C1"], null);

        // reparent: as add; C1 moved under an inactive root H, then back under P.
        t = Tree();
        foreach (var n in new[] { "C2", "C1", "P", "G" }) Add(t, n, n);
        yield return null;
        yield return null;
        var holder = new GameObject("H");
        holder.SetActive(false);
        var t5 = t;
        Traced("reparent.detach", () => t5["C1"].transform.SetParent(holder.transform, false));
        Traced("reparent.attach", () => t5["C1"].transform.SetParent(t5["P"].transform, false));
        Destroy(holder);
        Destroy(t["P"]);
        yield return null;

        // batch: SetGameObjectsActive over two trees, the later one first: [2P, 1P]; then
        // batchNested: [1C1, 1P] of one tree.
        var first = Tree();
        foreach (var n in new[] { "C2", "C1", "P", "G" }) Add(first, n, "1" + n);
        var second = Tree();
        foreach (var n in new[] { "C2", "C1", "P", "G" }) Add(second, n, "2" + n);
        yield return null;
        yield return null;
        using (var batch = new NativeArray<int>(new[] { second["P"].GetInstanceID(), first["P"].GetInstanceID() }, Allocator.Temp))
        {
            var b = batch;
            Traced("batch.off", () => GameObject.SetGameObjectsActive(b, false));
            Traced("batch.on", () => GameObject.SetGameObjectsActive(b, true));
        }
        using (var batch = new NativeArray<int>(new[] { first["C1"].GetInstanceID(), first["P"].GetInstanceID() }, Allocator.Temp))
        {
            var b = batch;
            Traced("batchNested.off", () => GameObject.SetGameObjectsActive(b, false));
            Traced("batchNested.on", () => GameObject.SetGameObjectsActive(b, true));
        }
        Destroy(first["P"]);
        Destroy(second["P"]);
        yield return null;

        // cloneRuntime: an awake source added C2, C1, P, G, instantiated; the copy toggled.
        t = Tree();
        foreach (var n in new[] { "C2", "C1", "P", "G" }) Add(t, n, n);
        yield return null;
        yield return null;
        GameObject clone = null;
        var t6 = t;
        Traced("cloneRuntime.wake", () => clone = Instantiate(t6["P"]));
        Destroy(t["P"]);
        yield return Cycle("cloneRuntime", clone, null);

        // cloneSleeping: a never-awake inactive source added C2, C1, P, G, instantiated (the copy
        // is inactive too), then the copy activated.
        t = SleepingTree();
        foreach (var n in new[] { "C2", "C1", "P", "G" }) Add(t, n, n);
        var t7 = t;
        Traced("cloneSleeping.instantiate", () => clone = Instantiate(t7["P"]));
        Destroy(t["P"]);
        Ids("cloneSleeping", clone);
        var sleeping = clone;
        Traced("cloneSleeping.wake", () => sleeping.SetActive(true));
        yield return Cycle("cloneSleeping", clone, null);

        // prefab: Resources/ActivationPrefab (fileIDs ranked C1 < C2 < P < G) instantiated; the
        // copy toggled.
        var prefab = Resources.Load<GameObject>("ActivationPrefab");
        Traced("prefab.wake", () => clone = Instantiate(prefab));
        yield return Cycle("prefab", clone, null);

        // scene: Loaded.unity additively (written in fileID order, as Unity writes it); S active
        // (fileIDs ranked C2 < P < G < C1), Q's root inactive (ranked G < C2 < C1 < P), and a
        // lone root X; a prefab instance K of ActivationPrefab is SP's last child and another, J,
        // a scene root. A runtime tree M (added C2, C1, P, G) is made before the load.
        var mixed = Tree();
        foreach (var n in new[] { "C2", "C1", "P", "G" }) Add(mixed, n, "M" + n);
        s_Trace.Clear();
        s_Recording = true;
        var load = SceneManager.LoadSceneAsync("Loaded", LoadSceneMode.Additive);
        while (!load.isDone) yield return null;
        s_Recording = false;
        Row("scene.load", string.Join(" ", s_Trace.ToArray()));
        Row("scene.loadStates", States());
        s_Trace.Clear();
        var loaded = SceneManager.GetSceneByName("Loaded");
        GameObject sp = null, qp = null, x = null, j = null;
        foreach (var root in loaded.GetRootGameObjects())
        {
            if (root.name == "SP") sp = root;
            if (root.name == "QP") qp = root;
            if (root.name == "X") x = root;
            if (root.name == "J") j = root;
        }
        // The sign of each recorder's instance id: the scene's own objects and its instances' copies.
        var signs = new List<string>();
        foreach (var root in loaded.GetRootGameObjects())
            foreach (var r in root.GetComponentsInChildren<ActivationControlsProbe>(true))
                signs.Add(r.Label + (r.GetInstanceID() < 0 ? "-" : "+"));
        Row("scene.idSigns", string.Join(" ", signs.OrderBy(x => x, StringComparer.Ordinal).ToArray()));
        yield return Cycle("scene", sp, null);
        Ids("sceneSleeping", qp);
        Traced("sceneSleeping.wake", () => qp.SetActive(true));
        yield return Cycle("sceneSleeping", qp, null);
        yield return Cycle("sceneInstance", j, null);

        // mixed: the scene's X moved under the runtime tree's C1 (made before the load), then the
        // runtime tree toggled.
        x.transform.SetParent(mixed["C1"].transform, false);
        yield return Cycle("mixed", mixed, null);
    }

    IEnumerator Run()
    {
        var dir = Environment.GetEnvironmentVariable(Variable);
        Directory.CreateDirectory(dir);
        output = new StreamWriter(Path.Combine(dir, "values.jsonl"), false, new UTF8Encoding(false));
        ids = new StreamWriter(Path.Combine(dir, "ids.txt"), false, new UTF8Encoding(false));

        // add: recorders added C2, C1, P, G (the activationorder fixture's order).
        var t = Tree();
        foreach (var n in new[] { "C2", "C1", "P", "G" }) Add(t, n, n);
        yield return Cycle("add", t, null);

        // addHierarchy: recorders added in pre-order P, C1, G, C2.
        t = Tree();
        foreach (var n in new[] { "P", "C1", "G", "C2" }) Add(t, n, n);
        yield return Cycle("addHierarchy", t, null);

        // reenabled: added C2, C1, P, G, then C1's recorder disabled and enabled again.
        t = Tree();
        var rs = new Dictionary<string, ActivationControlsProbe>();
        foreach (var n in new[] { "C2", "C1", "P", "G" }) rs[n] = Add(t, n, n);
        yield return Cycle("reenabled", t, () => { rs["C1"].enabled = false; rs["C1"].enabled = true; });

        // reactivated: added C2, C1, P, G, then C2's GameObject deactivated and activated again.
        t = Tree();
        foreach (var n in new[] { "C2", "C1", "P", "G" }) Add(t, n, n);
        var t4 = t;
        yield return Cycle("reactivated", t, () => { t4["C2"].SetActive(false); t4["C2"].SetActive(true); });

        // two: two recorders on P, one added first and one last: P.a, C2, C1, G, P.b.
        t = Tree();
        Add(t, "P", "P.a");
        foreach (var n in new[] { "C2", "C1", "G" }) Add(t, n, n);
        Add(t, "P", "P.b");
        yield return Cycle("two", t, null);

        // late: added C2, C1, P, G; after Start, a second recorder added to C1.
        t = Tree();
        foreach (var n in new[] { "C2", "C1", "P", "G" }) Add(t, n, n);
        var t6 = t;
        yield return Cycle("late", t, () => Add(t6, "C1", "C1.late"));

        // lateStarted: as late, the second recorder's Start run before the toggle.
        t = Tree();
        foreach (var n in new[] { "C2", "C1", "P", "G" }) Add(t, n, n);
        var t7 = t;
        yield return Cycle("lateStarted", t, () => Add(t7, "C1", "C1.late"), settle: 2);

        // orders: a recorder with an earlier script execution order (-10) on P, added last;
        // C2, C1, G default order, added first.
        t = Tree();
        foreach (var n in new[] { "C2", "C1", "G" }) Add(t, n, n);
        var early = t["P"].AddComponent<EarlyActivationRecorder>();
        early.Label = "P.early";
        yield return Cycle("orders", t, null);

        // created: GameObjects created G, C2, P, C1 (not in the hierarchy's order), recorders
        // added in pre-order.
        var created = new Dictionary<string, GameObject>();
        foreach (var name in new[] { "G", "C2", "P", "C1" }) created[name] = new GameObject(name);
        created["C1"].transform.SetParent(created["P"].transform, false);
        created["G"].transform.SetParent(created["C1"].transform, false);
        created["C2"].transform.SetParent(created["P"].transform, false);
        foreach (var n in new[] { "P", "C1", "G", "C2" }) Add(created, n, n);
        yield return Cycle("created", created, null);

        yield return Paths();

        output.Write("{\"k\":\"complete\",\"v\":true}\n");
        ids.Dispose();
        output.Dispose();
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#endif
    }
}

/// <summary>A second recorder class of the default execution order.</summary>
public class OtherActivationRecorder : ActivationControlsProbe
{
}

/// <summary>A recorder whose script runs after the default order (Script Execution Order 10).</summary>
[DefaultExecutionOrder(10)]
public class LateActivationRecorder : ActivationControlsProbe
{
}

/// <summary>A recorder whose script runs before the default order (Script Execution Order -10).</summary>
[DefaultExecutionOrder(-10)]
public class EarlyActivationRecorder : ActivationControlsProbe
{
}

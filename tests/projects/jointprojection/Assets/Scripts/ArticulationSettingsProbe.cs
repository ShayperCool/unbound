using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using UnityEditor;
using UnityEngine;

public sealed class ArticulationSettingsProbe : MonoBehaviour
{
    const float Dt = 0.02f;
    static string Output => Environment.GetEnvironmentVariable("ARTICULATION_SETTINGS_OUT");
    static string F(float value) => value.ToString("R", CultureInfo.InvariantCulture);
    static string B(bool value) => value ? "true" : "false";

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (!string.IsNullOrEmpty(Output))
            new GameObject(nameof(ArticulationSettingsProbe)).AddComponent<ArticulationSettingsProbe>();
    }

    static void Row(TextWriter file, string key, string value) =>
        file.WriteLine("{\"k\":\"" + key + "\",\"v\":" + value + "}");

    static BoxCollider Box(string name, Vector3 position, Transform parent = null)
    {
        var go = new GameObject(name);
        go.transform.SetParent(parent, false);
        go.transform.localPosition = position;
        return go.AddComponent<BoxCollider>();
    }

    static ArticulationBody Body(string name, Vector3 position, Transform parent = null) =>
        Box(name, position, parent).gameObject.AddComponent<ArticulationBody>();

    static void Step(int count)
    {
        for (int i = 0; i < count; i++) Physics.Simulate(Dt);
    }

    static void Topology(TextWriter file, string label, ArticulationBody root, ArticulationBody child)
    {
        var offsets = new List<int>();
        int count = root.GetDofStartIndices(offsets);
        Row(file, "topology/" + label, $"[{B(child.isRoot)},{child.index},{child.dofCount},{count},[{string.Join(",", offsets)}]]");
    }

    static float Rotation(Transform transform)
    {
        var right = transform.rotation * Vector3.right;
        return Mathf.Atan2(right.y, right.x) * Mathf.Rad2Deg;
    }

    void Start()
    {
        Directory.CreateDirectory(Output);
        using (var file = File.CreateText(Path.Combine(Output, "values.jsonl")))
        {
            Physics.simulationMode = SimulationMode.Script;
            var top = Body("Top", new Vector3(90, 25, 0));
            top.immovable = true;
            var middle = Body("Middle", Vector3.right * 3, top.transform);
            var leaf = Body("Leaf", Vector3.right * 3, middle.transform);
            leaf.jointType = ArticulationJointType.PrismaticJoint;
            var newRoot = Body("NewRoot", new Vector3(105, 25, 0));
            newRoot.immovable = true;
            Topology(file, "all-enabled", top, leaf);
            middle.enabled = false;
            Topology(file, "disabled-parent", top, leaf);
            top.enabled = false;
            Topology(file, "no-enabled-ancestor", leaf, leaf);
            top.enabled = true;
            middle.enabled = true;
            Topology(file, "enabled-again", top, leaf);
            leaf.transform.SetParent(newRoot.transform, true);
            Topology(file, "new-parent", newRoot, leaf);
            Row(file, "iterations/initial", $"[{newRoot.solverIterations},{leaf.solverIterations},{newRoot.solverVelocityIterations},{leaf.solverVelocityIterations}]");
            newRoot.solverIterations = 2;
            newRoot.solverVelocityIterations = 3;
            Row(file, "iterations/root", $"[{newRoot.solverIterations},{leaf.solverIterations},{newRoot.solverVelocityIterations},{leaf.solverVelocityIterations}]");
            leaf.solverIterations = 24;
            leaf.solverVelocityIterations = 8;
            Row(file, "iterations/child", $"[{newRoot.solverIterations},{leaf.solverIterations},{newRoot.solverVelocityIterations},{leaf.solverVelocityIterations}]");
            top.gameObject.SetActive(false);
            newRoot.gameObject.SetActive(false);
            var movable = Body("MovableTree", new Vector3(108, 25, 0));
            var movingLeaf = Body("MovableTreeLeaf", Vector3.right * 3, movable.transform);
            movingLeaf.jointType = ArticulationJointType.PrismaticJoint;
            Topology(file, "movable-with-leaf", movable, movingLeaf);
            movable.gameObject.SetActive(false);

            var fall = Body("Fall", new Vector3(110, 80, 0));
            fall.linearDamping = 0;
            Step(10);
            float y = fall.transform.position.y;
            fall.mass = fall.mass;
            Step(1);
            Row(file, "live/redundant-mass", F(fall.transform.position.y - y));
            y = fall.transform.position.y;
            fall.mass = 3;
            fall.useGravity = false;
            fall.linearDamping = 1;
            Step(1);
            Row(file, "live/gravity-damping-mass", F(fall.transform.position.y - y));
            fall.gameObject.SetActive(false);

            Physics.gravity = Vector3.zero;
            var spins = new ArticulationBody[2];
            var darts = new Rigidbody[spins.Length];
            for (int i = 0; i < spins.Length; i++)
            {
                var position = new Vector3(120, 25, i * 8);
                var body = spins[i] = Body("Spin" + i, position);
                body.GetComponent<BoxCollider>().size = Vector3.one * 2;
                body.angularDamping = 0;
                body.linearDamping = 0;
                var dart = Box("Dart" + i, position + new Vector3(-1.75f, 0.8f, 0));
                dart.size = Vector3.one * 0.5f;
                var rb = darts[i] = dart.gameObject.AddComponent<Rigidbody>();
                rb.mass = 0.5f;
                rb.linearVelocity = Vector3.right * 5;
            }
            Step(12);
            foreach (var dart in darts) dart.gameObject.SetActive(false);
            float first = Rotation(spins[0].transform), second = Rotation(spins[1].transform);
            Step(1);
            float speed0 = Mathf.DeltaAngle(first, Rotation(spins[0].transform));
            float speed1 = Mathf.DeltaAngle(second, Rotation(spins[1].transform));
            Row(file, "angular/contact-generated", $"[{B(Mathf.Abs(speed0) > 0.01f)},{B(Mathf.Abs(speed1) > 0.01f)}]");
            spins[1].angularDamping = 1;
            Step(4);
            first = Rotation(spins[0].transform);
            second = Rotation(spins[1].transform);
            Step(1);
            Row(file, "angular/damping-ratio", $"[{F(Mathf.DeltaAngle(first, Rotation(spins[0].transform)) / speed0)},{F(Mathf.DeltaAngle(second, Rotation(spins[1].transform)) / speed1)}]");
            Row(file, "complete", "true");
        }
        EditorApplication.Exit(0);
    }
}

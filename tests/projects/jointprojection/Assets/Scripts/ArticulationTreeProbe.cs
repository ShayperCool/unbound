using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using UnityEditor;
using UnityEngine;

public sealed class ArticulationTreeProbe : MonoBehaviour
{
    static string Output => Environment.GetEnvironmentVariable("ARTICULATION_TREE_OUT");

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (!string.IsNullOrEmpty(Output))
            new GameObject(nameof(ArticulationTreeProbe)).AddComponent<ArticulationTreeProbe>();
    }

    static ArticulationBody AddBody(string name, Vector3 localPosition, Transform parent = null, float rotationZ = 0f)
    {
        var node = new GameObject(name);
        node.transform.SetParent(parent, false);
        node.transform.localPosition = localPosition;
        node.transform.localRotation = Quaternion.Euler(0f, 0f, rotationZ);
        var collider = node.AddComponent<BoxCollider>();
        collider.size = Vector3.one * 0.25f;
        return node.AddComponent<ArticulationBody>();
    }

    static string F(float value) => value.ToString("R", CultureInfo.InvariantCulture);

    static string V(Vector3 value) => $"[{F(value.x)},{F(value.y)},{F(value.z)}]";

    static string Q(Quaternion value) => $"[{F(value.x)},{F(value.y)},{F(value.z)},{F(value.w)}]";

    static void Row(TextWriter output, string name, string value) =>
        output.WriteLine("{\"k\":\"" + name + "\",\"v\":" + value + "}");

    static void Report(TextWriter output, string phase, ArticulationBody body)
    {
        string name = phase + "/" + body.name + ".";
        Row(output, name + "root", body.isRoot ? "true" : "false");
        Row(output, name + "index", body.index.ToString(CultureInfo.InvariantCulture));
        Row(output, name + "dof", body.dofCount.ToString(CultureInfo.InvariantCulture));
        Row(output, name + "position", V(body.transform.position));
        Row(output, name + "rotation", Q(body.transform.rotation));
        Row(output, name + "anchor", V(body.anchorPosition));
        Row(output, name + "parentAnchor", V(body.parentAnchorPosition));
    }

    void Start()
    {
        Directory.CreateDirectory(Output);
        using (var output = File.CreateText(Path.Combine(Output, "values.jsonl")))
        {
            var root = AddBody("fixedRoot", new Vector3(0, 10, 0), rotationZ: 30);
            Row(output, "defaults/mass", F(root.mass));
            Row(output, "defaults/matchAnchors", root.matchAnchors ? "true" : "false");
            Row(output, "defaults/gravity", root.useGravity ? "true" : "false");
            Row(output, "defaults/solverIterations", root.solverIterations.ToString(CultureInfo.InvariantCulture));
            Row(output, "defaults/solverVelocityIterations", root.solverVelocityIterations.ToString(CultureInfo.InvariantCulture));
            Row(output, "defaults/linearDamping", F(root.linearDamping));
            Row(output, "defaults/angularDamping", F(root.angularDamping));
            Row(output, "defaults/locks", $"[{(int)root.twistLock},{(int)root.swingYLock},{(int)root.swingZLock},{(int)root.linearLockX},{(int)root.linearLockY},{(int)root.linearLockZ}]");
            root.immovable = true;

            var bridge = new GameObject("plainTransform").transform;
            bridge.SetParent(root.transform, false);
            bridge.localPosition = new Vector3(2, 0, 0);
            var fixedLink = AddBody("fixedLink", Vector3.right, bridge);
            fixedLink.anchorPosition = new Vector3(-0.5f, 0.15f, 0);
            var slide = AddBody("slide", new Vector3(0, -2, 0), root.transform);
            slide.jointType = ArticulationJointType.PrismaticJoint;
            slide.linearLockX = ArticulationDofLock.LockedMotion;
            slide.linearLockY = ArticulationDofLock.FreeMotion;
            var hinge = AddBody("hinge", new Vector3(0, 0, 3), root.transform);
            hinge.anchorPosition = Vector3.up;
            hinge.jointType = ArticulationJointType.RevoluteJoint;
            hinge.twistLock = ArticulationDofLock.FreeMotion;
            var ball = AddBody("ball", new Vector3(0, 0, -3), root.transform);
            ball.anchorPosition = Vector3.right;
            ball.jointType = ArticulationJointType.SphericalJoint;
            ball.swingYLock = ball.swingZLock = ball.twistLock = ArticulationDofLock.FreeMotion;
            var fallingRoot = AddBody("fallingRoot", new Vector3(10, 10, 0));
            var fallingChild = AddBody("fallingChild", Vector3.right, fallingRoot.transform);
            var freeRoot = AddBody("freeRoot", new Vector3(20, 10, 0));
            freeRoot.useGravity = false;
            var bodies = new[] { root, fixedLink, slide, hinge, ball, fallingRoot, fallingChild, freeRoot };

            Physics.simulationMode = SimulationMode.Script;
            Physics.SyncTransforms();
            foreach (var body in bodies) Report(output, "configured", body);
            var starts = new List<int>();
            Row(output, "tree/dofStarts.count", root.GetDofStartIndices(starts).ToString(CultureInfo.InvariantCulture));
            Row(output, "tree/dofStarts", "[" + string.Join(",", starts) + "]");
            for (int i = 0; i < 40; i++) Physics.Simulate(0.02f);
            foreach (var body in bodies) Report(output, "simulated", body);
            var floor = new GameObject("articulationFloor");
            floor.transform.position = new Vector3(10.5f, 4, 0);
            floor.AddComponent<BoxCollider>().size = new Vector3(3, 0.5f, 3);
            Physics.SyncTransforms();
            for (int i = 0; i < 80; i++) Physics.Simulate(0.02f);
            foreach (var body in new[] { fallingRoot, fallingChild })
            {
                Row(output, "contact/" + body.name + ".position", V(body.transform.position));
                bool found = Physics.Raycast(body.transform.position + Vector3.up, Vector3.down, out var hit, 1.5f)
                    && hit.collider.attachedArticulationBody == body;
                Row(output, "contact/" + body.name + ".rayOwner", found ? "true" : "false");
            }
            Row(output, "complete", "true");
        }
        EditorApplication.Exit(0);
    }
}

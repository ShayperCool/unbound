using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using UnityEditor;
using UnityEngine;

public sealed class ArticulationAxesProbe : MonoBehaviour
{
    static string Output => Environment.GetEnvironmentVariable("ARTICULATION_AXES_OUT");
    static string F(float v) => v.ToString("R", CultureInfo.InvariantCulture);
    static string V(Vector3 v) => $"[{F(v.x)},{F(v.y)},{F(v.z)}]";

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (!string.IsNullOrEmpty(Output))
            new GameObject(nameof(ArticulationAxesProbe)).AddComponent<ArticulationAxesProbe>();
    }

    static void Row(TextWriter file, string key, string value) =>
        file.WriteLine("{\"k\":\"" + key + "\",\"v\":" + value + "}");

    static ArticulationBody Create(string name, Vector3 position, Transform parent = null)
    {
        var go = new GameObject(name);
        go.transform.SetParent(parent, false);
        go.transform.localPosition = position;
        go.AddComponent<BoxCollider>().size = Vector3.one / 4;
        return go.AddComponent<ArticulationBody>();
    }

    static void Locks(TextWriter file, string label, ArticulationBody body) =>
        Row(file, label, $"[{(int)body.linearLockX},{(int)body.linearLockY},{(int)body.linearLockZ},{body.dofCount}]");

    void Start()
    {
        Directory.CreateDirectory(Output);
        using (var file = File.CreateText(Path.Combine(Output, "values.jsonl")))
        {
            Physics.simulationMode = SimulationMode.Script;
            Physics.gravity = new Vector3(-3, -9, -6);
            var axisRoot = Create("axisRoot", new Vector3(0, 10, 0));
            axisRoot.immovable = true;
            var slide = Create("slide", new Vector3(0, 0, 2), axisRoot.transform);
            Locks(file, "slide.beforeType", slide);
            slide.jointType = ArticulationJointType.PrismaticJoint;
            Locks(file, "slide.afterType", slide);
            slide.linearLockX = ArticulationDofLock.LockedMotion;
            Locks(file, "slide.afterLockX", slide);
            slide.linearLockY = ArticulationDofLock.FreeMotion;
            Locks(file, "slide.afterFreeY", slide);

            var chosenY = Create("chosenY", new Vector3(0, 0, 5), axisRoot.transform);
            chosenY.linearLockX = ArticulationDofLock.LockedMotion;
            chosenY.linearLockZ = ArticulationDofLock.LockedMotion;
            Locks(file, "chosenY.beforeType", chosenY);
            chosenY.jointType = ArticulationJointType.PrismaticJoint;
            Locks(file, "chosenY.afterType", chosenY);

            var chosenZ = Create("chosenZ", new Vector3(0, 0, 8), axisRoot.transform);
            chosenZ.linearLockX = ArticulationDofLock.LockedMotion;
            chosenZ.linearLockY = ArticulationDofLock.LockedMotion;
            chosenZ.jointType = ArticulationJointType.PrismaticJoint;
            Locks(file, "chosenZ.afterType", chosenZ);

            var bodies = new[] { slide, chosenY, chosenZ };
            var startPos = new Dictionary<ArticulationBody, Vector3>();
            foreach (var body in bodies) startPos.Add(body, body.transform.position);

            var falls = new ArticulationBody[3];
            float[] dampings = { 0f, 0.05f, 1f };
            for (int i = 0; i < falls.Length; i++)
            {
                falls[i] = Create("fall" + i, new Vector3(15 + i * 3, 10, 0));
                falls[i].linearDamping = dampings[i];
                startPos.Add(falls[i], falls[i].transform.position);
            }
            Physics.SyncTransforms();
            for (int i = 0; i < 20; i++) Physics.Simulate(0.02f);
            for (int i = 0; i < falls.Length; i++)
                Row(file, $"after20/fall{i}", V(falls[i].transform.position - startPos[falls[i]]));
            for (int i = 0; i < 20; i++) Physics.Simulate(0.02f);
            foreach (var body in bodies)
                Row(file, $"after40/{body.name}", V(body.transform.position - startPos[body]));
            for (int i = 0; i < falls.Length; i++)
                Row(file, $"after40/fall{i}", V(falls[i].transform.position - startPos[falls[i]]));
            Row(file, "complete", "true");
#if UNITY_EDITOR
            if (Environment.GetEnvironmentVariable("ARTICULATION_SAVE_YAML") == "1")
                PrefabUtility.SaveAsPrefabAsset(axisRoot.gameObject, "Assets/ArticulationControl.prefab");
#endif
        }
        EditorApplication.Exit(0);
    }
}

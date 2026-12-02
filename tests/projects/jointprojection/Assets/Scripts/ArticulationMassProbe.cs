using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using UnityEditor;
using UnityEngine;

public sealed class ArticulationMassProbe : MonoBehaviour
{
    const float Dt = 0.02f;
    static string Output => Environment.GetEnvironmentVariable("ARTICULATION_MASS_OUT");
    static string F(float value) => value.ToString("R", CultureInfo.InvariantCulture);
    static string Classify(float value) =>
        float.IsNaN(value) ? S("NaN") :
        float.IsPositiveInfinity(value) ? S("Inf") :
        float.IsNegativeInfinity(value) ? S("-Inf") :
        S(F(value));
    static string B(bool value) => value ? "true" : "false";
    static string S(string value) => "\"" + (value ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r") + "\"";

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (!string.IsNullOrEmpty(Output))
            new GameObject(nameof(ArticulationMassProbe)).AddComponent<ArticulationMassProbe>();
    }

    static void Row(TextWriter file, string key, string value) =>
        file.WriteLine("{\"k\":\"" + key + "\",\"v\":" + value + "}");

    static string Vec3(Vector3 v) => $"[{F(v.x)},{F(v.y)},{F(v.z)}]";
    static string Quat(Quaternion q) => $"[{F(q.x)},{F(q.y)},{F(q.z)},{F(q.w)}]";
    static string Mat4(Matrix4x4 m) =>
        $"[{F(m.m00)},{F(m.m01)},{F(m.m02)},{F(m.m03)},{F(m.m10)},{F(m.m11)},{F(m.m12)},{F(m.m13)},{F(m.m20)},{F(m.m21)},{F(m.m22)},{F(m.m23)},{F(m.m30)},{F(m.m31)},{F(m.m32)},{F(m.m33)}]";
    static readonly PropertyInfo WorldInertiaMatrixProp =
        typeof(ArticulationBody).GetProperty("worldInertiaTensorMatrix", BindingFlags.Instance | BindingFlags.NonPublic);
    static Matrix4x4 WorldInertiaMatrix(ArticulationBody ab) => (Matrix4x4)WorldInertiaMatrixProp.GetValue(ab);

    static void Step(int count)
    {
        for (int i = 0; i < count; i++) Physics.Simulate(Dt);
    }

    void Start()
    {
        Directory.CreateDirectory(Output);
        using (var file = File.CreateText(Path.Combine(Output, "values.jsonl")))
        {
            Physics.simulationMode = SimulationMode.Script;
            Physics.gravity = new Vector3(0f, -9.81f, 0f);

            var logs = new List<string>();
            Application.LogCallback capture = (cond, _, type) =>
            {
                if (type == LogType.Error || type == LogType.Exception || type == LogType.Warning)
                    logs.Add($"{type}:{cond}");
            };
            Application.logMessageReceived += capture;
            try
            {
                // 1. Defaults: no collider, trigger-only collider, solid box collider, offset rotated box, compound off-axis boxes
                var emptyGo = new GameObject("EmptyArt");
                emptyGo.transform.position = new Vector3(0f, 30f, 0f);
                var empty = emptyGo.AddComponent<ArticulationBody>();
                Row(file, "empty/auto-com", B(empty.automaticCenterOfMass));
                Row(file, "empty/auto-inertia", B(empty.automaticInertiaTensor));
                Row(file, "empty/com", Vec3(empty.centerOfMass));
                Row(file, "empty/world-com", Vec3(empty.worldCenterOfMass));
                Row(file, "empty/inertia", Vec3(empty.inertiaTensor));
                Row(file, "empty/inertia-rot", Quat(empty.inertiaTensorRotation));
                emptyGo.SetActive(false);

                var trigGo = new GameObject("TriggerOnlyArt");
                trigGo.transform.position = new Vector3(10f, 30f, 0f);
                var trigBox = trigGo.AddComponent<BoxCollider>();
                trigBox.size = new Vector3(4f, 4f, 4f);
                trigBox.center = new Vector3(3f, 0f, 0f);
                trigBox.isTrigger = true;
                var trigArt = trigGo.AddComponent<ArticulationBody>();
                trigArt.mass = 5f;
                Row(file, "trigger/com", Vec3(trigArt.centerOfMass));
                Row(file, "trigger/inertia", Vec3(trigArt.inertiaTensor));
                Row(file, "trigger/inertia-rot", Quat(trigArt.inertiaTensorRotation));
                trigGo.SetActive(false);

                var boxGo = new GameObject("BoxArt");
                boxGo.transform.position = new Vector3(20f, 30f, 0f);
                boxGo.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
                var boxCol = boxGo.AddComponent<BoxCollider>();
                boxCol.size = new Vector3(2f, 1f, 4f);
                boxCol.center = new Vector3(1f, 0.5f, 0f);
                var boxArt = boxGo.AddComponent<ArticulationBody>();
                boxArt.mass = 6f;
                Row(file, "box/com", Vec3(boxArt.centerOfMass));
                Row(file, "box/world-com", Vec3(boxArt.worldCenterOfMass));
                Row(file, "box/inertia", Vec3(boxArt.inertiaTensor));
                Row(file, "box/inertia-rot", Quat(boxArt.inertiaTensorRotation));
                boxGo.SetActive(false);

                // Scaled box link: verify worldCenterOfMass & local centerOfMass behavior under scale
                var scaledGo = new GameObject("ScaledBoxArt");
                scaledGo.transform.position = new Vector3(30f, 30f, 0f);
                scaledGo.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
                scaledGo.transform.localScale = new Vector3(2f, 2f, 2f);
                var scaledBox = scaledGo.AddComponent<BoxCollider>();
                scaledBox.size = new Vector3(1f, 1f, 1f);
                scaledBox.center = new Vector3(1f, 0f, 0f);
                var scaledArt = scaledGo.AddComponent<ArticulationBody>();
                scaledArt.mass = 4f;
                Row(file, "scaled/com", Vec3(scaledArt.centerOfMass));
                Row(file, "scaled/world-com", Vec3(scaledArt.worldCenterOfMass));
                Row(file, "scaled/inertia", Vec3(scaledArt.inertiaTensor));
                scaledGo.SetActive(false);

                // 2. Inactive body: reads while inactive, writes while inactive, then enable
                var inactGo = new GameObject("InactiveMassArt");
                inactGo.SetActive(false);
                inactGo.transform.position = new Vector3(40f, 30f, 0f);
                inactGo.AddComponent<BoxCollider>();
                var inact = inactGo.AddComponent<ArticulationBody>();
                Row(file, "inactive/auto-com", B(inact.automaticCenterOfMass));
                Row(file, "inactive/auto-inertia", B(inact.automaticInertiaTensor));
                Row(file, "inactive/com", Vec3(inact.centerOfMass));
                Row(file, "inactive/world-com", Vec3(inact.worldCenterOfMass));
                Row(file, "inactive/inertia", Vec3(inact.inertiaTensor));
                Row(file, "inactive/inertia-rot", Quat(inact.inertiaTensorRotation));
                Row(file, "inactive/world-inertia-mat", Mat4(WorldInertiaMatrix(inact)));

                inact.centerOfMass = new Vector3(0.5f, 1.5f, -0.5f);
                inact.inertiaTensor = new Vector3(2f, 3f, 4f);
                inact.inertiaTensorRotation = Quaternion.Euler(0f, 45f, 0f);
                Row(file, "inactive/after-write-auto-com", B(inact.automaticCenterOfMass));
                Row(file, "inactive/after-write-auto-inertia", B(inact.automaticInertiaTensor));
                Row(file, "inactive/after-write-com", Vec3(inact.centerOfMass));
                Row(file, "inactive/after-write-inertia", Vec3(inact.inertiaTensor));
                inactGo.SetActive(true);
                Row(file, "inactive/after-enable-auto-com", B(inact.automaticCenterOfMass));
                Row(file, "inactive/after-enable-auto-inertia", B(inact.automaticInertiaTensor));
                Row(file, "inactive/after-enable-com", Vec3(inact.centerOfMass));
                Row(file, "inactive/after-enable-world-com", Vec3(inact.worldCenterOfMass));
                Row(file, "inactive/after-enable-inertia", Vec3(inact.inertiaTensor));
                Row(file, "inactive/after-enable-inertia-rot", Quat(inact.inertiaTensorRotation));
                inactGo.SetActive(false);

                // 3. Mode transitions, partial overrides, ResetCenterOfMass, ResetInertiaTensor, live mass change
                var modeGo = new GameObject("ModeArt");
                modeGo.transform.position = new Vector3(50f, 30f, 0f);
                var modeBox = modeGo.AddComponent<BoxCollider>();
                modeBox.size = new Vector3(2f, 2f, 2f);
                modeBox.center = new Vector3(1f, 0f, 0f);
                var mode = modeGo.AddComponent<ArticulationBody>();
                mode.mass = 6f;
                Row(file, "mode/initial-com", Vec3(mode.centerOfMass));
                Row(file, "mode/initial-inertia", Vec3(mode.inertiaTensor));

                // Explicit CoM while automaticInertiaTensor == true recomputes inertia around new CoM (parallel-axis theorem)
                mode.centerOfMass = new Vector3(3f, 0f, 0f);
                Row(file, "mode/after-com-auto-com", B(mode.automaticCenterOfMass));
                Row(file, "mode/after-com-auto-inertia", B(mode.automaticInertiaTensor));
                Row(file, "mode/after-com-com", Vec3(mode.centerOfMass));
                Row(file, "mode/after-com-inertia", Vec3(mode.inertiaTensor));

                // Changing mass while automaticInertiaTensor == true rescales inertia around explicit CoM
                mode.mass = 12f;
                Row(file, "mode/mass12-auto-inertia", Vec3(mode.inertiaTensor));
                Row(file, "mode/mass12-com", Vec3(mode.centerOfMass));

                // ResetCenterOfMass restores collider CoM and recomputes inertia
                mode.ResetCenterOfMass();
                Row(file, "mode/after-reset-com-flag", B(mode.automaticCenterOfMass));
                Row(file, "mode/after-reset-com", Vec3(mode.centerOfMass));
                Row(file, "mode/after-reset-com-inertia", Vec3(mode.inertiaTensor));

                // Explicit inertiaTensor while automaticCenterOfMass == true keeps collider CoM
                mode.inertiaTensor = new Vector3(3f, 4f, 5f);
                Row(file, "mode/after-inertia-auto-com", B(mode.automaticCenterOfMass));
                Row(file, "mode/after-inertia-auto-inertia", B(mode.automaticInertiaTensor));
                Row(file, "mode/after-inertia-com", Vec3(mode.centerOfMass));
                Row(file, "mode/after-inertia-tensor", Vec3(mode.inertiaTensor));
                Row(file, "mode/after-inertia-rot", Quat(mode.inertiaTensorRotation));

                // Changing mass while automaticInertiaTensor == false preserves custom inertiaTensor
                mode.mass = 24f;
                Row(file, "mode/mass24-explicit-inertia", Vec3(mode.inertiaTensor));

                // Diverge inertiaTensorRotation before ResetInertiaTensor so the reset is observable
                mode.inertiaTensorRotation = Quaternion.Euler(0f, 30f, 0f);
                Row(file, "mode/before-reset-inertia-rot", Quat(mode.inertiaTensorRotation));

                // ResetInertiaTensor restores automatic inertia (scaled to mass 24) and identity rotation
                mode.ResetInertiaTensor();
                Row(file, "mode/after-reset-inertia-flag", B(mode.automaticInertiaTensor));
                Row(file, "mode/after-reset-inertia", Vec3(mode.inertiaTensor));
                Row(file, "mode/after-reset-inertia-rot", Quat(mode.inertiaTensorRotation));

                // Explicit CoM (autoCom=false, autoInertia=true), then setting inertiaTensor flips autoInertia=false: measure whether stored m_InertiaRotation (30 deg Y) is applied
                mode.centerOfMass = new Vector3(0.5f, 0f, 0f);
                mode.inertiaTensor = new Vector3(6f, 7f, 8f);
                Row(file, "mode/tensor-flip-explicit-com-rot", Quat(mode.inertiaTensorRotation));
                Row(file, "mode/tensor-flip-explicit-com-inertia", Vec3(mode.inertiaTensor));

                // Auto CoM (autoCom=true, autoInertia=true), then setting inertiaTensor flips autoInertia=false with stored non-identity m_InertiaRotation
                mode.ResetCenterOfMass();
                mode.ResetInertiaTensor();
                mode.inertiaTensor = new Vector3(3f, 4f, 5f);
                Row(file, "mode/tensor-flip-auto-com-rot", Quat(mode.inertiaTensorRotation));

                // Explicit CoM (autoCom=false, autoInertia=true), then setting inertiaTensorRotation flips autoInertia=false and applies stored m_InertiaTensor (3,4,5)
                mode.ResetInertiaTensor();
                mode.centerOfMass = new Vector3(0.5f, 0f, 0f);
                mode.inertiaTensorRotation = Quaternion.Euler(0f, 30f, 0f);
                Row(file, "mode/rot-flip-auto-inertia", B(mode.automaticInertiaTensor));
                Row(file, "mode/rot-flip-inertia", Vec3(mode.inertiaTensor));
                Row(file, "mode/rot-flip-rot", Quat(mode.inertiaTensorRotation));

                // Explicit toggling automaticCenterOfMass / automaticInertiaTensor properties
                mode.automaticCenterOfMass = true;
                Row(file, "mode/toggle-auto-com-on", Vec3(mode.centerOfMass));
                mode.automaticInertiaTensor = true;
                Row(file, "mode/toggle-auto-inertia-on", Vec3(mode.inertiaTensor));
                mode.automaticCenterOfMass = false;
                mode.automaticInertiaTensor = false;
                Row(file, "mode/toggle-both-off-com", Vec3(mode.centerOfMass));
                Row(file, "mode/toggle-both-off-inertia", Vec3(mode.inertiaTensor));

                // Toggling automaticInertiaTensor=false FIRST while automaticCenterOfMass==true, then automaticCenterOfMass=false second
                mode.automaticCenterOfMass = true;
                mode.automaticInertiaTensor = true;
                mode.automaticInertiaTensor = false;
                Row(file, "mode/toggle-inertia-off-first-com", Vec3(mode.centerOfMass));
                Row(file, "mode/toggle-inertia-off-first-inertia", Vec3(mode.inertiaTensor));
                Row(file, "mode/toggle-inertia-off-first-rot", Quat(mode.inertiaTensorRotation));
                mode.automaticCenterOfMass = false;
                Row(file, "mode/toggle-com-off-second-com", Vec3(mode.centerOfMass));
                Row(file, "mode/toggle-com-off-second-inertia", Vec3(mode.inertiaTensor));

                // Collider resize recomputes when auto=true and preserves custom mass when auto=false
                mode.automaticCenterOfMass = true;
                mode.automaticInertiaTensor = true;
                modeBox.size = new Vector3(4f, 2f, 2f);
                modeBox.center = new Vector3(2f, 0f, 0f);
                Row(file, "mode/resize-auto-com", Vec3(mode.centerOfMass));
                Row(file, "mode/resize-auto-inertia", Vec3(mode.inertiaTensor));
                mode.centerOfMass = new Vector3(0.5f, 0f, 0f);
                mode.inertiaTensor = new Vector3(3f, 4f, 5f);
                modeBox.size = new Vector3(1f, 1f, 1f);
                Row(file, "mode/resize-explicit-com", Vec3(mode.centerOfMass));
                Row(file, "mode/resize-explicit-inertia", Vec3(mode.inertiaTensor));
                modeGo.SetActive(false);

                // 4. Dynamics controls: custom CoM torque arm, custom inertiaTensor angular response, rotated principal axes
                var dynGo = new GameObject("DynMassArt");
                dynGo.transform.position = new Vector3(60f, 30f, 0f);
                dynGo.AddComponent<BoxCollider>();
                var dyn = dynGo.AddComponent<ArticulationBody>();
                dyn.useGravity = false;
                dyn.linearDamping = 0f;
                dyn.angularDamping = 0f;
                dyn.mass = 2f;
                dyn.centerOfMass = new Vector3(1f, 0f, 0f);
                dyn.inertiaTensor = new Vector3(10f, 2f, 1f);
                dyn.inertiaTensorRotation = Quaternion.identity;
                Step(1);

                // Force at link origin (60, 30, 0) has lever arm r = (60,30,0) - (61,30,0) = (-1, 0, 0)
                // Force (0, 0, 4) -> torque = (-1,0,0) x (0,0,4) = (0, 4, 0) -> angVel.y = 4 / 2 = 2
                dyn.AddForceAtPosition(new Vector3(0f, 0f, 4f), new Vector3(60f, 30f, 0f), ForceMode.Impulse);
                Row(file, "dyn/com-accum-torque", Vec3(dyn.GetAccumulatedTorque(Dt)));
                Step(1);
                Row(file, "dyn/com-linvel", Vec3(dyn.linearVelocity));
                Row(file, "dyn/com-angvel", Vec3(dyn.angularVelocity));

                // Rotated principal axes: 90 deg around Z swaps local X (I=10) and Y (I=2), so torque along +X sees I_y = 2
                dyn.linearVelocity = Vector3.zero;
                dyn.angularVelocity = Vector3.zero;
                dyn.TeleportRoot(new Vector3(60f, 30f, 0f), Quaternion.identity);
                dyn.inertiaTensorRotation = Quaternion.Euler(0f, 0f, 90f);
                Row(file, "dyn/rot-world-inertia-mat", Mat4(WorldInertiaMatrix(dyn)));
                dyn.AddTorque(new Vector3(4f, 0f, 0f), ForceMode.Impulse);
                Step(1);
                Row(file, "dyn/rot-inertia-angvel", Vec3(dyn.angularVelocity));
                dynGo.SetActive(false);

                // 5. Validation & diagnostics
                var valGo = new GameObject("ValMassArt");
                valGo.transform.position = new Vector3(70f, 30f, 0f);
                valGo.AddComponent<BoxCollider>();
                var val = valGo.AddComponent<ArticulationBody>();
                val.inertiaTensor = new Vector3(2f, 3f, 4f);
                val.inertiaTensorRotation = Quaternion.Euler(0f, 45f, 0f);
                logs.Clear();
                val.inertiaTensor = new Vector3(0f, 1f, 1f);
                val.inertiaTensor = new Vector3(-1f, 1f, 1f);
                val.inertiaTensor = new Vector3(float.NaN, 1f, 1f);
                val.inertiaTensorRotation = new Quaternion(float.NaN, 0f, 0f, 1f);
                val.inertiaTensorRotation = new Quaternion(float.PositiveInfinity, 0f, 0f, 1f);
                Row(file, "val/after-invalid-inertia", Vec3(val.inertiaTensor));
                Row(file, "val/after-invalid-rot", Quat(val.inertiaTensorRotation));
                Row(file, "val/log-count", logs.Count.ToString(CultureInfo.InvariantCulture));
                for (int i = 0; i < logs.Count; i++)
                    Row(file, $"val/log-{i}", S(logs[i]));

                // +Infinity passes the > 0 check and becomes zero inverse-inertia (reads back as 0)
                logs.Clear();
                val.inertiaTensor = new Vector3(float.PositiveInfinity, 1f, 1f);
                Row(file, "val/after-posinf-inertia", Vec3(val.inertiaTensor));
                Row(file, "val/posinf-logs", logs.Count.ToString(CultureInfo.InvariantCulture));

                // Unnormalized & zero quaternion, plus non-finite centerOfMass
                logs.Clear();
                val.inertiaTensorRotation = new Quaternion(0f, 0f, 0f, 2f);
                Row(file, "val/unnorm-rot", Quat(val.inertiaTensorRotation));
                val.inertiaTensorRotation = new Quaternion(0f, 0f, 0f, 0f);
                var zq = val.inertiaTensorRotation;
                Row(file, "val/zero-rot", $"[{Classify(zq.x)},{Classify(zq.y)},{Classify(zq.z)},{Classify(zq.w)}]");
                Row(file, "val/rot-edge-logs", logs.Count.ToString(CultureInfo.InvariantCulture));
                logs.Clear();
                val.centerOfMass = new Vector3(float.NaN, 0f, 0f);
                var ncom = val.centerOfMass;
                Row(file, "val/nan-com", $"[{Classify(ncom.x)},{Classify(ncom.y)},{Classify(ncom.z)}]");
                Row(file, "val/nan-com-logs", logs.Count.ToString(CultureInfo.InvariantCulture));
                Row(file, "val/nan-com-log0", S(logs.Count > 0 ? logs[0] : ""));
                valGo.SetActive(false);

                // 6. Sibling rebuild persistence & Instantiate CopyFrom
                var treeGo = new GameObject("TreeMassRoot");
                treeGo.transform.position = new Vector3(80f, 30f, 0f);
                treeGo.AddComponent<BoxCollider>();
                var treeRoot = treeGo.AddComponent<ArticulationBody>();
                treeRoot.useGravity = false;
                treeRoot.centerOfMass = new Vector3(0.25f, 0.5f, 0.75f);
                treeRoot.inertiaTensor = new Vector3(2f, 5f, 8f);
                treeRoot.inertiaTensorRotation = Quaternion.Euler(0f, 60f, 0f);

                var childGo = new GameObject("TreeMassChild");
                childGo.transform.SetParent(treeGo.transform, false);
                childGo.transform.localPosition = Vector3.right * 2f;
                childGo.AddComponent<BoxCollider>();
                var treeChild = childGo.AddComponent<ArticulationBody>();
                treeChild.useGravity = false;
                treeChild.jointType = ArticulationJointType.RevoluteJoint;
                Row(file, "rebuild/root-com", Vec3(treeRoot.centerOfMass));
                Row(file, "rebuild/root-inertia", Vec3(treeRoot.inertiaTensor));
                Row(file, "rebuild/root-rot", Quat(treeRoot.inertiaTensorRotation));

                var cloneGo = Instantiate(treeGo);
                cloneGo.transform.position = new Vector3(90f, 30f, 0f);
                var clone = cloneGo.GetComponent<ArticulationBody>();
                Row(file, "clone/auto-com", B(clone.automaticCenterOfMass));
                Row(file, "clone/auto-inertia", B(clone.automaticInertiaTensor));
                Row(file, "clone/com", Vec3(clone.centerOfMass));
                Row(file, "clone/inertia", Vec3(clone.inertiaTensor));
                Row(file, "clone/rot", Quat(clone.inertiaTensorRotation));
                treeGo.SetActive(false);
                cloneGo.SetActive(false);
            }
            finally
            {
                Application.logMessageReceived -= capture;
            }

            Row(file, "complete", "true");
        }
        EditorApplication.Exit(0);
    }
}

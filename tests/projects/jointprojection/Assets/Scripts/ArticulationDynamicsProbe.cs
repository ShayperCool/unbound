using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using UnityEditor;
using UnityEngine;

public sealed class ArticulationDynamicsProbe : MonoBehaviour
{
    const float Dt = 0.02f;
    static string Output => Environment.GetEnvironmentVariable("ARTICULATION_DYNAMICS_OUT");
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
            new GameObject(nameof(ArticulationDynamicsProbe)).AddComponent<ArticulationDynamicsProbe>();
    }

    static void Row(TextWriter file, string key, string value) =>
        file.WriteLine("{\"k\":\"" + key + "\",\"v\":" + value + "}");

    static string Vec3(Vector3 v) => $"[{F(v.x)},{F(v.y)},{F(v.z)}]";
    static string Quat(Quaternion q) => $"[{F(q.x)},{F(q.y)},{F(q.z)},{F(q.w)}]";

    static ArticulationBody Body(string name, Vector3 position, Transform parent = null, Quaternion? rotation = null)
    {
        var go = new GameObject(name);
        go.transform.SetParent(parent, false);
        go.transform.localPosition = position;
        if (rotation.HasValue) go.transform.localRotation = rotation.Value;
        go.AddComponent<BoxCollider>();
        return go.AddComponent<ArticulationBody>();
    }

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
                // 1. Defaults & inactive controls
                var defRoot = Body("DefRoot", new Vector3(0f, 30f, 0f));
                var defChild = Body("DefChild", Vector3.right * 2f, defRoot.transform);
                defChild.jointType = ArticulationJointType.RevoluteJoint;
                Row(file, "defaults/root-linvel", Vec3(defRoot.linearVelocity));
                Row(file, "defaults/root-angvel", Vec3(defRoot.angularVelocity));
#pragma warning disable CS0618
                Row(file, "defaults/root-vel", Vec3(defRoot.velocity));
#pragma warning restore CS0618
                Row(file, "defaults/root-maxlin", F(defRoot.maxLinearVelocity));
                Row(file, "defaults/root-maxang", F(defRoot.maxAngularVelocity));
                Row(file, "defaults/root-maxdep", F(defRoot.maxDepenetrationVelocity));
                Row(file, "defaults/root-sleep-thresh", F(defRoot.sleepThreshold));
                Row(file, "defaults/root-sleeping", B(defRoot.IsSleeping()));
                Row(file, "defaults/child-maxlin", F(defChild.maxLinearVelocity));
                Row(file, "defaults/child-sleep-thresh", F(defChild.sleepThreshold));
                defRoot.gameObject.SetActive(false);

                var inactGo = new GameObject("InactiveBody");
                inactGo.SetActive(false);
                inactGo.transform.position = new Vector3(5f, 30f, 0f);
                inactGo.AddComponent<BoxCollider>();
                var inact = inactGo.AddComponent<ArticulationBody>();
                Row(file, "inactive/maxlin", F(inact.maxLinearVelocity));
                Row(file, "inactive/maxang", F(inact.maxAngularVelocity));
                Row(file, "inactive/maxdep", F(inact.maxDepenetrationVelocity));
                Row(file, "inactive/sleep-thresh", F(inact.sleepThreshold));
                Row(file, "inactive/sleeping", B(inact.IsSleeping()));
                Row(file, "inactive/pointvel", Vec3(inact.GetPointVelocity(Vector3.one)));
                Row(file, "inactive/relpointvel", Vec3(inact.GetRelativePointVelocity(Vector3.one)));
                inact.maxLinearVelocity = 25f;
                inact.maxAngularVelocity = 12f;
                inact.maxDepenetrationVelocity = 4f;
                inact.sleepThreshold = 0.2f;
                inact.linearVelocity = new Vector3(1f, 2f, 3f);
                inact.AddForce(new Vector3(5f, 0f, 0f), ForceMode.Impulse);
                inact.Sleep();
                inactGo.SetActive(true);
                Row(file, "inactive/after-enable-maxlin", F(inact.maxLinearVelocity));
                Row(file, "inactive/after-enable-maxang", F(inact.maxAngularVelocity));
                Row(file, "inactive/after-enable-maxdep", F(inact.maxDepenetrationVelocity));
                Row(file, "inactive/after-enable-sleep-thresh", F(inact.sleepThreshold));
                Row(file, "inactive/after-enable-linvel", Vec3(inact.linearVelocity));
                Row(file, "inactive/after-enable-sleeping", B(inact.IsSleeping()));
                inactGo.SetActive(false);

                // 2. Velocities, velocity clamps, negative/NaN validation, and sibling persistence
                var velRoot = Body("VelRoot", new Vector3(10f, 30f, 0f));
                velRoot.useGravity = false;
                velRoot.linearDamping = 0f;
                velRoot.angularDamping = 0f;
                velRoot.mass = 2f;
                velRoot.linearVelocity = new Vector3(3f, -2f, 1f);
                Row(file, "vel/lin-readback", Vec3(velRoot.linearVelocity));
#pragma warning disable CS0618
                Row(file, "vel/alias-readback", Vec3(velRoot.velocity));
                velRoot.velocity = new Vector3(2f, 0f, -1f);
                Row(file, "vel/alias-write-lin", Vec3(velRoot.linearVelocity));
#pragma warning restore CS0618
                velRoot.angularVelocity = new Vector3(0.5f, 1.5f, -0.5f);
                Row(file, "vel/ang-readback", Vec3(velRoot.angularVelocity));
                Step(5);
                Row(file, "vel/after-step-pos", Vec3(velRoot.transform.position));
                Row(file, "vel/after-step-lin", Vec3(velRoot.linearVelocity));
                Row(file, "vel/after-step-ang", Vec3(velRoot.angularVelocity));

                // Clamps
                velRoot.maxLinearVelocity = 4f;
                velRoot.maxAngularVelocity = 2f;
                velRoot.linearVelocity = new Vector3(10f, 0f, 0f);
                velRoot.angularVelocity = new Vector3(0f, 10f, 0f);
                Row(file, "vel/pre-clamp-lin", Vec3(velRoot.linearVelocity));
                Step(3);
                Row(file, "vel/clamped-lin", Vec3(velRoot.linearVelocity));
                Row(file, "vel/clamped-ang", Vec3(velRoot.angularVelocity));

                // Negative / zero clamp setters + persistence across tree rebuild
                velRoot.maxLinearVelocity = 7f;
                velRoot.maxAngularVelocity = 6f;
                velRoot.maxDepenetrationVelocity = 3.5f;
                velRoot.sleepThreshold = 0.08f;
                var velChild = Body("VelChild", Vector3.right * 2f, velRoot.transform);
                velChild.jointType = ArticulationJointType.RevoluteJoint;
                Row(file, "vel/after-sibling-limits", $"[{F(velRoot.maxLinearVelocity)},{F(velRoot.maxAngularVelocity)},{F(velRoot.maxDepenetrationVelocity)},{F(velRoot.sleepThreshold)}]");
                velRoot.maxLinearVelocity = -5f;
                velRoot.maxAngularVelocity = -3f;
                velRoot.maxDepenetrationVelocity = -2f;
                velRoot.sleepThreshold = -1f;
                Row(file, "vel/after-negative-limits", $"[{F(velRoot.maxLinearVelocity)},{F(velRoot.maxAngularVelocity)},{F(velRoot.maxDepenetrationVelocity)},{F(velRoot.sleepThreshold)}]");

                // Non-finite velocity diagnostics
                logs.Clear();
                velRoot.linearVelocity = new Vector3(float.NaN, 1f, 2f);
                velRoot.angularVelocity = new Vector3(1f, float.PositiveInfinity, 2f);
                Row(file, "vel/nonfinite-log-count", logs.Count.ToString(CultureInfo.InvariantCulture));
                Row(file, "vel/nonfinite-lin-log", S(logs.Count > 0 ? logs[0] : ""));
                Row(file, "vel/nonfinite-ang-log", S(logs.Count > 1 ? logs[1] : ""));
                velRoot.gameObject.SetActive(false);

                // 3. Forces, RelativeForces, Torques, RelativeTorques & GetAccumulatedForce/Torque
                var fRoot = Body("ForceRoot", new Vector3(20f, 30f, 0f), rotation: Quaternion.Euler(0f, 90f, 0f));
                fRoot.useGravity = false;
                fRoot.linearDamping = 0f;
                fRoot.angularDamping = 0f;
                fRoot.mass = 2f;
                Step(1);

                // ForceMode.Force
                fRoot.AddForce(new Vector3(4f, 0f, 0f), ForceMode.Force);
                Row(file, "force/force-accum-default", Vec3(fRoot.GetAccumulatedForce()));
                Row(file, "force/force-accum-dt01", Vec3(fRoot.GetAccumulatedForce(0.1f)));
                Step(1);
                Row(file, "force/force-vel", Vec3(fRoot.linearVelocity));
                Row(file, "force/force-accum-after-step", Vec3(fRoot.GetAccumulatedForce()));

                // ForceMode.Acceleration
                fRoot.linearVelocity = Vector3.zero;
                fRoot.AddForce(new Vector3(0f, 6f, 0f), ForceMode.Acceleration);
                Row(file, "force/accel-accum-dt002", Vec3(fRoot.GetAccumulatedForce(Dt)));
                Step(1);
                Row(file, "force/accel-vel", Vec3(fRoot.linearVelocity));

                // ForceMode.Impulse
                fRoot.linearVelocity = Vector3.zero;
                fRoot.AddForce(new Vector3(0f, 0f, 4f), ForceMode.Impulse);
                Row(file, "force/impulse-accum-dt002", Vec3(fRoot.GetAccumulatedForce(Dt)));
                Row(file, "force/impulse-accum-dt01", Vec3(fRoot.GetAccumulatedForce(0.1f)));
                Step(1);
                Row(file, "force/impulse-vel", Vec3(fRoot.linearVelocity));

                // ForceMode.VelocityChange
                fRoot.linearVelocity = Vector3.zero;
                fRoot.AddForce(new Vector3(3f, 0f, 0f), ForceMode.VelocityChange);
                Row(file, "force/velchange-accum-dt002", Vec3(fRoot.GetAccumulatedForce(Dt)));
                Step(1);
                Row(file, "force/velchange-vel", Vec3(fRoot.linearVelocity));

                // Combined Force + Impulse
                fRoot.linearVelocity = Vector3.zero;
                fRoot.AddForce(new Vector3(2f, 0f, 0f), ForceMode.Force);
                fRoot.AddForce(new Vector3(0f, 1f, 0f), ForceMode.Impulse);
                Row(file, "force/combo-accum-dt002", Vec3(fRoot.GetAccumulatedForce(Dt)));
                Row(file, "force/combo-accum-dt005", Vec3(fRoot.GetAccumulatedForce(0.05f)));
                Step(1);
                Row(file, "force/combo-vel", Vec3(fRoot.linearVelocity));

                // AddRelativeForce (90 deg Y rotated: local +X -> world -Z)
                fRoot.linearVelocity = Vector3.zero;
                fRoot.AddRelativeForce(new Vector3(5f, 0f, 0f), ForceMode.Impulse);
                Row(file, "force/rel-accum-dt002", Vec3(fRoot.GetAccumulatedForce(Dt)));
                Step(1);
                Row(file, "force/rel-vel", Vec3(fRoot.linearVelocity));

                // Torques: Force, Acceleration, Impulse, VelocityChange, RelativeTorque
                fRoot.linearVelocity = Vector3.zero;
                fRoot.angularVelocity = Vector3.zero;
                fRoot.AddTorque(new Vector3(0f, 4f, 0f), ForceMode.Force);
                Row(file, "torque/force-accum-dt002", Vec3(fRoot.GetAccumulatedTorque(Dt)));
                Step(1);
                Row(file, "torque/force-angvel", Vec3(fRoot.angularVelocity));
                Row(file, "torque/force-accum-after-step", Vec3(fRoot.GetAccumulatedTorque()));

                fRoot.angularVelocity = Vector3.zero;
                fRoot.AddTorque(new Vector3(0f, 3f, 0f), ForceMode.Acceleration);
                Row(file, "torque/accel-accum-dt002", Vec3(fRoot.GetAccumulatedTorque(Dt)));
                Step(1);
                Row(file, "torque/accel-angvel", Vec3(fRoot.angularVelocity));

                fRoot.angularVelocity = Vector3.zero;
                fRoot.AddTorque(new Vector3(0f, 1f, 0f), ForceMode.Impulse);
                Row(file, "torque/impulse-accum-dt002", Vec3(fRoot.GetAccumulatedTorque(Dt)));
                Row(file, "torque/impulse-accum-dt01", Vec3(fRoot.GetAccumulatedTorque(0.1f)));
                Step(1);
                Row(file, "torque/impulse-angvel", Vec3(fRoot.angularVelocity));

                fRoot.angularVelocity = Vector3.zero;
                fRoot.AddTorque(new Vector3(0f, 2f, 0f), ForceMode.VelocityChange);
                Row(file, "torque/velchange-accum-dt002", Vec3(fRoot.GetAccumulatedTorque(Dt)));
                Step(1);
                Row(file, "torque/velchange-angvel", Vec3(fRoot.angularVelocity));

                // Reset rotation cleanly to 90 deg Y before AddRelativeTorque so local != world
                fRoot.TeleportRoot(new Vector3(20f, 30f, 0f), Quaternion.Euler(0f, 90f, 0f));
                fRoot.angularVelocity = Vector3.zero;
                fRoot.AddRelativeTorque(new Vector3(2f, 0f, 0f), ForceMode.Impulse);
                Row(file, "torque/rel-accum-dt002", Vec3(fRoot.GetAccumulatedTorque(Dt)));
                Step(1);
                Row(file, "torque/rel-angvel", Vec3(fRoot.angularVelocity));

                // Diagnostics: GetAccumulatedForce(0), GetAccumulatedTorque(0), non-finite force/torque, invalid ForceMode
                logs.Clear();
                Row(file, "diag/accum-force-zero-dt", Vec3(fRoot.GetAccumulatedForce(0f)));
                Row(file, "diag/accum-torque-zero-dt", Vec3(fRoot.GetAccumulatedTorque(0f)));
                fRoot.AddForce(new Vector3(float.NaN, 0f, 0f));
                fRoot.AddTorque(new Vector3(0f, float.NegativeInfinity, 0f));
                fRoot.linearVelocity = Vector3.zero;
                fRoot.AddForce(new Vector3(4f, 0f, 0f), (ForceMode)99);
                Step(1);
                Row(file, "diag/invalid-mode-vel", Vec3(fRoot.linearVelocity));
                Row(file, "diag/force-log-count", logs.Count.ToString(CultureInfo.InvariantCulture));
                for (int i = 0; i < logs.Count; i++)
                    Row(file, $"diag/force-log-{i}", S(logs[i]));
                fRoot.gameObject.SetActive(false);

                // 4. AddForceAtPosition
                var fpRoot = Body("ForcePosRoot", new Vector3(30f, 30f, 0f));
                fpRoot.useGravity = false;
                fpRoot.linearDamping = 0f;
                fpRoot.angularDamping = 0f;
                fpRoot.mass = 2f;
                Step(1);

                fpRoot.AddForceAtPosition(new Vector3(0f, 0f, 4f), new Vector3(31f, 30f, 0f), ForceMode.Impulse);
                Row(file, "forcepos/impulse-accum-f", Vec3(fpRoot.GetAccumulatedForce(Dt)));
                Row(file, "forcepos/impulse-accum-t", Vec3(fpRoot.GetAccumulatedTorque(Dt)));
                Step(1);
                Row(file, "forcepos/impulse-linvel", Vec3(fpRoot.linearVelocity));
                Row(file, "forcepos/impulse-angvel", Vec3(fpRoot.angularVelocity));

                fpRoot.linearVelocity = Vector3.zero;
                fpRoot.angularVelocity = Vector3.zero;
                fpRoot.TeleportRoot(new Vector3(30f, 30f, 0f), Quaternion.identity);
                fpRoot.AddForceAtPosition(new Vector3(0f, 0f, 4f), new Vector3(31f, 30f, 0f), ForceMode.Force);
                Row(file, "forcepos/force-accum-f", Vec3(fpRoot.GetAccumulatedForce(Dt)));
                Row(file, "forcepos/force-accum-t", Vec3(fpRoot.GetAccumulatedTorque(Dt)));
                Step(1);
                Row(file, "forcepos/force-linvel", Vec3(fpRoot.linearVelocity));
                Row(file, "forcepos/force-angvel", Vec3(fpRoot.angularVelocity));

                logs.Clear();
                fpRoot.linearVelocity = Vector3.zero;
                fpRoot.angularVelocity = Vector3.zero;
                fpRoot.AddForceAtPosition(new Vector3(1f, 0f, 0f), new Vector3(31f, 30f, 0f), ForceMode.Acceleration);
                fpRoot.AddForceAtPosition(new Vector3(1f, 0f, 0f), new Vector3(31f, 30f, 0f), ForceMode.VelocityChange);
                fpRoot.AddForceAtPosition(new Vector3(float.NaN, 0f, 0f), new Vector3(31f, 30f, 0f), ForceMode.Force);
                fpRoot.AddForceAtPosition(new Vector3(1f, 0f, 0f), new Vector3(31f, float.NaN, 0f), ForceMode.Force);
                Step(1);
                Row(file, "forcepos/rejected-linvel", Vec3(fpRoot.linearVelocity));
                Row(file, "forcepos/log-count", logs.Count.ToString(CultureInfo.InvariantCulture));
                for (int i = 0; i < logs.Count; i++)
                    Row(file, $"forcepos/log-{i}", S(logs[i]));
                fpRoot.gameObject.SetActive(false);

                // 5. GetPointVelocity & GetRelativePointVelocity (90 deg Y rotated so local +X == world -Z)
                var pvRoot = Body("PointVelRoot", new Vector3(40f, 30f, 0f), rotation: Quaternion.Euler(0f, 90f, 0f));
                pvRoot.useGravity = false;
                pvRoot.linearDamping = 0f;
                pvRoot.angularDamping = 0f;
                Step(1);
                pvRoot.linearVelocity = new Vector3(1f, 2f, 3f);
                pvRoot.angularVelocity = new Vector3(0f, 2f, 0f);
                Row(file, "pointvel/world", Vec3(pvRoot.GetPointVelocity(new Vector3(41f, 30f, 0f))));
                Row(file, "pointvel/relative", Vec3(pvRoot.GetRelativePointVelocity(new Vector3(1f, 0f, 0f))));
                pvRoot.gameObject.SetActive(false);

                // 6. TeleportRoot (free root + child, immediate vs post-step, immovable root, sleeping wake, non-root error)
                var tpRoot = Body("TeleportRoot", new Vector3(50f, 30f, 0f));
                tpRoot.useGravity = false;
                var tpChild = Body("TeleportChild", Vector3.right * 2f, tpRoot.transform);
                tpChild.useGravity = false;
                tpChild.jointType = ArticulationJointType.RevoluteJoint;
                Step(1);
                tpRoot.Sleep();
                Row(file, "teleport/before-sleeping", B(tpRoot.IsSleeping()));
                tpRoot.TeleportRoot(new Vector3(60f, 35f, -5f), Quaternion.Euler(0f, 90f, 0f));
                Row(file, "teleport/immediate-root-pos", Vec3(tpRoot.transform.position));
                Row(file, "teleport/immediate-child-pos", Vec3(tpChild.transform.position));
                Row(file, "teleport/immediate-sleeping", B(tpRoot.IsSleeping()));
                Step(1);
                Row(file, "teleport/post-step-root-pos", Vec3(tpRoot.transform.position));
                Row(file, "teleport/post-step-root-rot", Quat(tpRoot.transform.rotation));
                Row(file, "teleport/post-step-child-pos", Vec3(tpChild.transform.position));

                // Immovable root teleport
                tpRoot.immovable = true;
                Step(1);
                tpRoot.TeleportRoot(new Vector3(70f, 40f, 0f), Quaternion.identity);
                Step(1);
                Row(file, "teleport/immovable-root-pos", Vec3(tpRoot.transform.position));
                Row(file, "teleport/immovable-child-pos", Vec3(tpChild.transform.position));

                // Non-root error
                logs.Clear();
                tpChild.TeleportRoot(new Vector3(80f, 40f, 0f), Quaternion.identity);
                Row(file, "teleport/nonroot-log-count", logs.Count.ToString(CultureInfo.InvariantCulture));
                Row(file, "teleport/nonroot-log", S(logs.Count > 0 ? logs[0] : ""));
                Step(1);
                Row(file, "teleport/nonroot-root-pos", Vec3(tpRoot.transform.position));
                tpRoot.gameObject.SetActive(false);

                // 7. Sleep, IsSleeping, WakeUp, sleepThreshold
                var slRoot = Body("SleepRoot", new Vector3(90f, 30f, 0f));
                slRoot.useGravity = false;
                slRoot.linearDamping = 0f;
                slRoot.angularDamping = 0f;
                var slChild = Body("SleepChild", Vector3.right * 2f, slRoot.transform);
                slChild.useGravity = false;
                slChild.jointType = ArticulationJointType.RevoluteJoint;
                Step(1);
                Row(file, "sleep/initial", $"[{B(slRoot.IsSleeping())},{B(slChild.IsSleeping())}]");
                slRoot.Sleep();
                Row(file, "sleep/after-root-sleep", $"[{B(slRoot.IsSleeping())},{B(slChild.IsSleeping())}]");
                slRoot.AddForce(Vector3.zero, ForceMode.Force);
                Row(file, "sleep/after-zero-force", B(slRoot.IsSleeping()));
                slChild.WakeUp();
                Row(file, "sleep/after-child-wakeup", $"[{B(slRoot.IsSleeping())},{B(slChild.IsSleeping())}]");
                slChild.Sleep();
                Row(file, "sleep/after-child-sleep", $"[{B(slRoot.IsSleeping())},{B(slChild.IsSleeping())}]");
                slChild.AddForce(new Vector3(1f, 0f, 0f), ForceMode.Impulse);
                Row(file, "sleep/after-child-impulse", $"[{B(slRoot.IsSleeping())},{B(slChild.IsSleeping())}]");

                // Sleep clears pending force/velocity
                slRoot.AddForce(new Vector3(10f, 0f, 0f), ForceMode.Force);
                slRoot.Sleep();
                Row(file, "sleep/accum-after-sleep", Vec3(slRoot.GetAccumulatedForce(Dt)));
                Row(file, "sleep/linvel-after-sleep", Vec3(slRoot.linearVelocity));

                // Shared sleepThreshold & natural sleeping control
                slChild.sleepThreshold = 5f;
                Row(file, "sleep/shared-thresh-root", F(slRoot.sleepThreshold));
                slRoot.WakeUp();
                slRoot.linearVelocity = new Vector3(0.05f, 0f, 0f);
                Step(40);
                Row(file, "sleep/high-thresh-sleeping", B(slRoot.IsSleeping()));

                slRoot.sleepThreshold = 0f;
                slRoot.WakeUp();
                slRoot.linearVelocity = new Vector3(0.05f, 0f, 0f);
                Step(40);
                Row(file, "sleep/zero-thresh-sleeping", B(slRoot.IsSleeping()));
                slRoot.gameObject.SetActive(false);

                // 8. maxDepenetrationVelocity control (overlapping box in static floor)
                var floorA = new GameObject("DepFloorA");
                floorA.transform.position = new Vector3(110f, 0f, 0f);
                var bcA = floorA.AddComponent<BoxCollider>();
                bcA.size = new Vector3(6f, 2f, 6f);
                var depSlow = Body("DepSlow", new Vector3(110f, 1.0f, 0f)); // overlaps floor top (y=1) by 0.5m
                depSlow.useGravity = false;
                depSlow.maxDepenetrationVelocity = 0.5f;

                var floorB = new GameObject("DepFloorB");
                floorB.transform.position = new Vector3(120f, 0f, 0f);
                var bcB = floorB.AddComponent<BoxCollider>();
                bcB.size = new Vector3(6f, 2f, 6f);
                var depFast = Body("DepFast", new Vector3(120f, 1.0f, 0f));
                depFast.useGravity = false;
                depFast.maxDepenetrationVelocity = 10f;

                Step(2);
                Row(file, "depen/slow-y", F(depSlow.transform.position.y));
                Row(file, "depen/fast-y", F(depFast.transform.position.y));
                Row(file, "depen/fast-gt-slow", B(depFast.transform.position.y > depSlow.transform.position.y + 0.05f));
                depSlow.gameObject.SetActive(false);
                depFast.gameObject.SetActive(false);
                floorA.SetActive(false);
                floorB.SetActive(false);

                // 9. Documented guarantees, globals, mass-change cancellation, non-finite limits & edge controls
                // 9a. Non-root linearVelocity / angularVelocity writes & sleeping zero-velocity wake
                var nrRoot = Body("NonRootVelRoot", new Vector3(140f, 30f, 0f));
                nrRoot.useGravity = false;
                nrRoot.linearDamping = 0f;
                nrRoot.angularDamping = 0f;
                var nrChild = Body("NonRootVelChild", Vector3.right * 2f, nrRoot.transform);
                nrChild.useGravity = false;
                nrChild.linearDamping = 0f;
                nrChild.angularDamping = 0f;
                nrChild.jointType = ArticulationJointType.RevoluteJoint;
                Step(1);
                nrRoot.Sleep();
                nrChild.linearVelocity = new Vector3(10f, 0f, 0f);
                Row(file, "ctrl/nonroot-vel-imm-lin", Vec3(nrChild.linearVelocity));
                Row(file, "ctrl/nonroot-vel-imm-pt", Vec3(nrChild.GetPointVelocity(nrChild.transform.position)));
                Row(file, "ctrl/nonroot-vel-imm-sleep", B(nrRoot.IsSleeping()));
                nrChild.angularVelocity = new Vector3(0f, 5f, 0f);
                Row(file, "ctrl/nonroot-vel-imm-ang", Vec3(nrChild.angularVelocity));
                Row(file, "ctrl/nonroot-vel-imm-sleep2", B(nrRoot.IsSleeping()));
                Step(1);
                Row(file, "ctrl/nonroot-vel-post-lin", Vec3(nrChild.linearVelocity));
                Row(file, "ctrl/nonroot-vel-post-root", Vec3(nrRoot.linearVelocity));
                nrRoot.Sleep();
                nrRoot.linearVelocity = Vector3.zero;
                Row(file, "ctrl/zero-linvel-sleeping", B(nrRoot.IsSleeping()));
                nrRoot.Sleep();
                nrRoot.angularVelocity = Vector3.zero;
                Row(file, "ctrl/zero-angvel-sleeping", B(nrRoot.IsSleeping()));
                nrRoot.gameObject.SetActive(false);

                // 9b. Immovable root AddForce/AddTorque/AddForceAtPosition/GetAccumulatedForce + child of immovable root
                var immRoot = Body("ImmForceRoot", new Vector3(160f, 30f, 0f));
                immRoot.useGravity = false;
                immRoot.linearDamping = 0f;
                immRoot.angularDamping = 0f;
                immRoot.immovable = true;
                var immChild = Body("ImmForceChild", Vector3.right * 2f, immRoot.transform);
                immChild.useGravity = false;
                immChild.linearDamping = 0f;
                immChild.angularDamping = 0f;
                immChild.jointType = ArticulationJointType.RevoluteJoint;
                Step(1);
                immRoot.Sleep();
                logs.Clear();
                immRoot.AddForce(new Vector3(10f, 0f, 0f), ForceMode.Force);
                immRoot.AddTorque(new Vector3(0f, 5f, 0f), ForceMode.Force);
                Row(file, "ctrl/immovable-root-sleeping", B(immRoot.IsSleeping()));
                Row(file, "ctrl/immovable-root-accum-f", Vec3(immRoot.GetAccumulatedForce(Dt)));
                Row(file, "ctrl/immovable-root-accum-t", Vec3(immRoot.GetAccumulatedTorque(Dt)));
                Row(file, "ctrl/immovable-root-logs", logs.Count.ToString(CultureInfo.InvariantCulture));
                Row(file, "ctrl/immovable-root-log0", S(logs.Count > 0 ? logs[0] : ""));
                Step(1);
                Row(file, "ctrl/immovable-root-post-vel", Vec3(immRoot.linearVelocity));

                immRoot.Sleep();
                immChild.AddForce(new Vector3(0f, 0f, 10f), ForceMode.Impulse);
                Row(file, "ctrl/immovable-child-sleeping", B(immRoot.IsSleeping()));
                Row(file, "ctrl/immovable-child-accum-f", Vec3(immChild.GetAccumulatedForce(Dt)));
                Step(1);
                Row(file, "ctrl/immovable-child-post-vel", Vec3(immChild.linearVelocity));
                immRoot.gameObject.SetActive(false);

                // 9c. Live Physics.* globals (sleepThreshold, defaultMaxDepenetrationVelocity, defaultMaxAngularSpeed)
                float savedSleepThresh = Physics.sleepThreshold;
                float savedMaxDep = Physics.defaultMaxDepenetrationVelocity;
                float savedMaxAng = Physics.defaultMaxAngularSpeed;
                try
                {
                    Physics.sleepThreshold = 0.25f;
                    Physics.defaultMaxDepenetrationVelocity = 4f;
                    Physics.defaultMaxAngularSpeed = 12f;
                    var globRoot = Body("GlobRoot", new Vector3(180f, 30f, 0f));
                    Row(file, "ctrl/global-sleep-thresh", F(globRoot.sleepThreshold));
                    Row(file, "ctrl/global-max-depen", F(globRoot.maxDepenetrationVelocity));
                    Row(file, "ctrl/global-max-ang", F(globRoot.maxAngularVelocity));
                    Row(file, "ctrl/global-max-lin", F(globRoot.maxLinearVelocity));
                    globRoot.sleepThreshold = 0.75f;
                    Body("GlobChild", Vector3.right * 2f, globRoot.transform);
                    Row(file, "ctrl/global-rebuild-sleep-thresh", F(globRoot.sleepThreshold));
                    globRoot.gameObject.SetActive(false);
                }
                finally
                {
                    Physics.sleepThreshold = savedSleepThresh;
                    Physics.defaultMaxDepenetrationVelocity = savedMaxDep;
                    Physics.defaultMaxAngularSpeed = savedMaxAng;
                }

                // 9d. Live mass change + GetAccumulatedForce cancellation contract
                var mcRoot = Body("MassChangeRoot", new Vector3(200f, 30f, 0f));
                mcRoot.useGravity = false;
                mcRoot.linearDamping = 0f;
                mcRoot.angularDamping = 0f;
                mcRoot.mass = 2f;
                Step(1);
                mcRoot.AddForce(new Vector3(4f, 0f, 0f), ForceMode.Force);
                mcRoot.mass = 10f;
                Vector3 mcAccum = mcRoot.GetAccumulatedForce(Dt);
                Row(file, "ctrl/masschange-accum-f", Vec3(mcAccum));
                mcRoot.AddForce(-mcAccum, ForceMode.Force);
                Step(1);
                Row(file, "ctrl/masschange-cancel-vel", Vec3(mcRoot.linearVelocity));
                mcRoot.gameObject.SetActive(false);

                // 9e. Active -> disable -> re-enable persistence & non-finite (NaN / +Inf) limit writes
                var limRoot = Body("LimEdgeRoot", new Vector3(220f, 30f, 0f));
                limRoot.useGravity = false;
                Step(1);
                limRoot.maxLinearVelocity = 7f;
                limRoot.maxAngularVelocity = 8f;
                limRoot.maxDepenetrationVelocity = 9f;
                limRoot.sleepThreshold = 0.15f;
                limRoot.gameObject.SetActive(false);
                limRoot.gameObject.SetActive(true);
                Row(file, "ctrl/reenable-limits",
                    $"[{F(limRoot.maxLinearVelocity)},{F(limRoot.maxAngularVelocity)},{F(limRoot.maxDepenetrationVelocity)},{F(limRoot.sleepThreshold)}]");

                limRoot.maxLinearVelocity = 7f;
                limRoot.maxAngularVelocity = 8f;
                limRoot.maxDepenetrationVelocity = 9f;
                limRoot.sleepThreshold = 0.15f;
                logs.Clear();
                limRoot.maxLinearVelocity = float.NaN;
                limRoot.maxAngularVelocity = float.NaN;
                limRoot.maxDepenetrationVelocity = float.NaN;
                limRoot.sleepThreshold = float.NaN;
                Row(file, "ctrl/nan-limits",
                    $"[{Classify(limRoot.maxLinearVelocity)},{Classify(limRoot.maxAngularVelocity)},{Classify(limRoot.maxDepenetrationVelocity)},{Classify(limRoot.sleepThreshold)}]");
                Row(file, "ctrl/nan-limit-logs", logs.Count.ToString(CultureInfo.InvariantCulture));
                Row(file, "ctrl/nan-limit-log0", S(logs.Count > 0 ? logs[0] : ""));

                limRoot.maxLinearVelocity = 7f;
                limRoot.maxAngularVelocity = 8f;
                limRoot.maxDepenetrationVelocity = 9f;
                limRoot.sleepThreshold = 0.15f;
                logs.Clear();
                limRoot.maxLinearVelocity = float.PositiveInfinity;
                limRoot.maxAngularVelocity = float.PositiveInfinity;
                limRoot.maxDepenetrationVelocity = float.PositiveInfinity;
                limRoot.sleepThreshold = float.PositiveInfinity;
                Row(file, "ctrl/inf-limits",
                    $"[{Classify(limRoot.maxLinearVelocity)},{Classify(limRoot.maxAngularVelocity)},{Classify(limRoot.maxDepenetrationVelocity)},{Classify(limRoot.sleepThreshold)}]");
                Row(file, "ctrl/inf-limit-logs", logs.Count.ToString(CultureInfo.InvariantCulture));
                Body("LimEdgeChild", Vector3.right * 2f, limRoot.transform);
                Row(file, "ctrl/inf-limits-after-rebuild",
                    $"[{Classify(limRoot.maxLinearVelocity)},{Classify(limRoot.maxAngularVelocity)},{Classify(limRoot.maxDepenetrationVelocity)},{Classify(limRoot.sleepThreshold)}]");
                limRoot.gameObject.SetActive(false);

                // 9f. Zero-vector + invalid ForceMode diagnostic order
                var zmRoot = Body("ZeroModeRoot", new Vector3(240f, 30f, 0f));
                zmRoot.useGravity = false;
                Step(1);
                logs.Clear();
                zmRoot.AddForce(Vector3.zero, (ForceMode)99);
                zmRoot.AddTorque(Vector3.zero, (ForceMode)99);
                Row(file, "ctrl/zero-invalid-mode-logs", logs.Count.ToString(CultureInfo.InvariantCulture));
                Row(file, "ctrl/zero-invalid-mode-log0", S(logs.Count > 0 ? logs[0] : ""));
                zmRoot.gameObject.SetActive(false);

                // 9g. Scaled GetRelativePointVelocity
                var pvScaledGo = new GameObject("PointVelScaled");
                pvScaledGo.transform.position = new Vector3(260f, 30f, 0f);
                pvScaledGo.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
                pvScaledGo.transform.localScale = new Vector3(2f, 2f, 2f);
                pvScaledGo.AddComponent<BoxCollider>();
                var pvScaled = pvScaledGo.AddComponent<ArticulationBody>();
                pvScaled.useGravity = false;
                pvScaled.linearDamping = 0f;
                pvScaled.angularDamping = 0f;
                Step(1);
                pvScaled.linearVelocity = new Vector3(1f, 2f, 3f);
                pvScaled.angularVelocity = new Vector3(0f, 2f, 0f);
                Row(file, "ctrl/pointvel-scaled-rel", Vec3(pvScaled.GetRelativePointVelocity(new Vector3(1f, 0f, 0f))));
                pvScaledGo.SetActive(false);

                // 9h. Non-finite TeleportRoot diagnostic
                var tpNfRoot = Body("TeleportNonFiniteRoot", new Vector3(280f, 30f, 0f));
                tpNfRoot.useGravity = false;
                Step(1);
                logs.Clear();
                tpNfRoot.TeleportRoot(new Vector3(float.NaN, 0f, 0f), Quaternion.identity);
                tpNfRoot.TeleportRoot(new Vector3(280f, 30f, 0f), new Quaternion(float.NaN, 0f, 0f, 1f));
                Row(file, "ctrl/teleport-nonfinite-logs", logs.Count.ToString(CultureInfo.InvariantCulture));
                Row(file, "ctrl/teleport-nonfinite-log0", S(logs.Count > 0 ? logs[0] : ""));
                Row(file, "ctrl/teleport-nonfinite-log1", S(logs.Count > 1 ? logs[1] : ""));
                tpNfRoot.gameObject.SetActive(false);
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

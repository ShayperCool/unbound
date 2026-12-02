using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using UnityEditor;
using UnityEngine;

public sealed class ArticulationBatchProbe : MonoBehaviour
{
    const float Dt = 0.02f;
    static string Output => Environment.GetEnvironmentVariable("ARTICULATION_BATCH_OUT");
    static string F(float value) => value.ToString("R", CultureInfo.InvariantCulture);
    static string S(string value) => "\"" + (value ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r") + "\"";

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (!string.IsNullOrEmpty(Output))
            new GameObject(nameof(ArticulationBatchProbe)).AddComponent<ArticulationBatchProbe>();
    }

    static void Row(TextWriter file, string key, string value) =>
        file.WriteLine("{\"k\":\"" + key + "\",\"v\":" + value + "}");

    static string Floats(IReadOnlyList<float> list)
    {
        var parts = new string[list.Count];
        for (int i = 0; i < list.Count; i++) parts[i] = F(list[i]);
        return "[" + string.Join(",", parts) + "]";
    }

    static string Ints(IReadOnlyList<int> list)
    {
        var parts = new string[list.Count];
        for (int i = 0; i < list.Count; i++) parts[i] = list[i].ToString(CultureInfo.InvariantCulture);
        return "[" + string.Join(",", parts) + "]";
    }

    static string Space(ArticulationReducedSpace s)
    {
        var parts = new string[s.dofCount];
        for (int i = 0; i < s.dofCount; i++) parts[i] = F(s[i]);
        return "[" + string.Join(",", parts) + "]";
    }

    static void Step(int count)
    {
        for (int i = 0; i < count; i++) Physics.Simulate(Dt);
    }

    static string CatchType(Action action)
    {
        try
        {
            action();
            return "none";
        }
        catch (Exception ex)
        {
            return ex.GetType().Name;
        }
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
                // 1. Immovable-root tree:
                //    Root(0) -> Rev(1) -> Pris(1) -> Sph1(Y only, 1) -> Sph2(Y+Z, 3 in cache!) -> Fixed(0) -> Sph3(X+Y+Z, 3) => 9 DOFs
                var rootGo = new GameObject("ImmovRoot");
                rootGo.transform.position = new Vector3(0f, 20f, 0f);
                rootGo.AddComponent<BoxCollider>();
                var root = rootGo.AddComponent<ArticulationBody>();
                root.immovable = true;
                root.useGravity = false;

                var revGo = new GameObject("Rev");
                revGo.transform.SetParent(rootGo.transform, false);
                revGo.transform.localPosition = new Vector3(0f, -1f, 0f);
                revGo.AddComponent<BoxCollider>();
                var rev = revGo.AddComponent<ArticulationBody>();
                rev.jointType = ArticulationJointType.RevoluteJoint;
                rev.useGravity = false;
                rev.linearDamping = 0f;
                rev.angularDamping = 0f;
                rev.jointFriction = 0f;

                var prisGo = new GameObject("Pris");
                prisGo.transform.SetParent(revGo.transform, false);
                prisGo.transform.localPosition = new Vector3(0f, -1f, 0f);
                prisGo.AddComponent<BoxCollider>();
                var pris = prisGo.AddComponent<ArticulationBody>();
                pris.jointType = ArticulationJointType.PrismaticJoint;
                pris.linearLockX = ArticulationDofLock.FreeMotion;
                pris.linearLockY = ArticulationDofLock.LockedMotion;
                pris.linearLockZ = ArticulationDofLock.LockedMotion;
                pris.useGravity = false;
                pris.linearDamping = 0f;
                pris.angularDamping = 0f;
                pris.jointFriction = 0f;

                var sph1Go = new GameObject("Sph1");
                sph1Go.transform.SetParent(prisGo.transform, false);
                sph1Go.transform.localPosition = new Vector3(0f, -1f, 0f);
                sph1Go.AddComponent<BoxCollider>();
                var sph1 = sph1Go.AddComponent<ArticulationBody>();
                sph1.jointType = ArticulationJointType.SphericalJoint;
                sph1.twistLock = ArticulationDofLock.LockedMotion;
                sph1.swingYLock = ArticulationDofLock.FreeMotion;
                sph1.swingZLock = ArticulationDofLock.LockedMotion;
                sph1.useGravity = false;
                sph1.linearDamping = 0f;
                sph1.angularDamping = 0f;
                sph1.jointFriction = 0f;

                var sph2Go = new GameObject("Sph2");
                sph2Go.transform.SetParent(sph1Go.transform, false);
                sph2Go.transform.localPosition = new Vector3(0f, -1f, 0f);
                sph2Go.AddComponent<BoxCollider>();
                var sph2 = sph2Go.AddComponent<ArticulationBody>();
                sph2.jointType = ArticulationJointType.SphericalJoint;
                sph2.twistLock = ArticulationDofLock.LockedMotion;
                sph2.swingYLock = ArticulationDofLock.LimitedMotion;
                sph2.swingZLock = ArticulationDofLock.FreeMotion;
                sph2.useGravity = false;
                sph2.linearDamping = 0f;
                sph2.angularDamping = 0f;
                sph2.jointFriction = 0f;

                var fixGo = new GameObject("Fixed");
                fixGo.transform.SetParent(sph2Go.transform, false);
                fixGo.transform.localPosition = new Vector3(0f, -1f, 0f);
                fixGo.AddComponent<BoxCollider>();
                var fix = fixGo.AddComponent<ArticulationBody>();
                fix.jointType = ArticulationJointType.FixedJoint;
                fix.useGravity = false;

                var sph3Go = new GameObject("Sph3");
                sph3Go.transform.SetParent(fixGo.transform, false);
                sph3Go.transform.localPosition = new Vector3(0f, -1f, 0f);
                sph3Go.AddComponent<BoxCollider>();
                var sph3 = sph3Go.AddComponent<ArticulationBody>();
                sph3.jointType = ArticulationJointType.SphericalJoint;
                sph3.twistLock = ArticulationDofLock.FreeMotion;
                sph3.swingYLock = ArticulationDofLock.FreeMotion;
                sph3.swingZLock = ArticulationDofLock.FreeMotion;
                sph3.useGravity = false;
                sph3.linearDamping = 0f;
                sph3.angularDamping = 0f;
                sph3.jointFriction = 0f;

                var starts = new List<int>();
                Row(file, "immov/dof-starts-ret", root.GetDofStartIndices(starts).ToString(CultureInfo.InvariantCulture));
                Row(file, "immov/dof-starts", Ints(starts));
                Row(file, "immov/sph1-dofcount", sph1.dofCount.ToString(CultureInfo.InvariantCulture));
                Row(file, "immov/sph2-dofcount", sph2.dofCount.ToString(CultureInfo.InvariantCulture));
                Row(file, "immov/sph3-dofcount", sph3.dofCount.ToString(CultureInfo.InvariantCulture));

                // Pre-filled list overwrite check for cache reads
                var buf = new List<float> { 99f, 98f, 97f, 96f, 95f, 94f, 93f, 92f, 91f, 90f, 89f };
                int posRet = root.GetJointPositions(buf);
                Row(file, "immov/init-pos-ret", posRet.ToString(CultureInfo.InvariantCulture));
                Row(file, "immov/init-pos", Floats(buf));

                // Before any step: driveForce and GetDriveForces
                Row(file, "immov/init-df-ret", root.GetDriveForces(buf).ToString(CultureInfo.InvariantCulture));
                Row(file, "immov/init-df", Floats(buf));
                Row(file, "immov/init-rev-df", Space(rev.driveForce));
                Row(file, "immov/init-root-df", Space(root.driveForce));
                Row(file, "immov/init-fixed-df", Space(fix.driveForce));

                // Set/Get JointPositions (9 DOFs) & non-root read/write
                root.SetJointPositions(new List<float> { 0.5f, 0.25f, 0.15f, 0.3f, -0.4f, 0.05f, 0.1f, 0.2f, -0.3f });
                Row(file, "immov/set-pos-ret", root.GetJointPositions(buf).ToString(CultureInfo.InvariantCulture));
                Row(file, "immov/set-pos", Floats(buf));
                Row(file, "immov/set-pos-from-child", Floats(ReadList(l => pris.GetJointPositions(l))));
                Row(file, "immov/set-pos-rev", Space(rev.jointPosition));
                Row(file, "immov/set-pos-pris", Space(pris.jointPosition));
                Row(file, "immov/set-pos-sph1", Space(sph1.jointPosition));
                Row(file, "immov/set-pos-sph2", Space(sph2.jointPosition));
                Row(file, "immov/set-pos-sph3", Space(sph3.jointPosition));

                pris.SetJointPositions(new List<float> { 0.4f, 0.2f, 0.1f, 0.2f, -0.3f, 0.0f, 0.05f, 0.15f, -0.25f });
                Row(file, "immov/set-pos-by-child", Floats(ReadList(l => root.GetJointPositions(l))));

                // Set/Get JointVelocities
                root.SetJointVelocities(new List<float> { 1.2f, -0.5f, 0.35f, 0.6f, -0.7f, 0.15f, 0.2f, -0.3f, 0.4f });
                Row(file, "immov/set-vel", Floats(ReadList(l => root.GetJointVelocities(l))));
                Row(file, "immov/set-vel-sph1", Space(sph1.jointVelocity));
                Row(file, "immov/set-vel-sph2", Space(sph2.jointVelocity));

                // Set/Get JointForces
                root.SetJointForces(new List<float> { 2.0f, 3.0f, 0.25f, 0.5f, -0.5f, 0.0f, 0.1f, 0.2f, 0.3f });
                Row(file, "immov/set-force", Floats(ReadList(l => root.GetJointForces(l))));
                Row(file, "immov/set-force-pris", Space(pris.jointForce));

                // Obsolete SetJointAccelerations (via reflection)
                logs.Clear();
                var setAcc = typeof(ArticulationBody).GetMethod("SetJointAccelerations", BindingFlags.Instance | BindingFlags.Public);
                setAcc.Invoke(root, new object[] { new List<float> { 1.0f, 2.0f, 0.2f, 0.5f, -0.5f, 0.0f, 0.1f, 0.2f, 0.3f } });
                Row(file, "immov/set-acc-logs", logs.Count.ToString(CultureInfo.InvariantCulture));
                Row(file, "immov/set-acc", Floats(ReadList(l => root.GetJointAccelerations(l))));

                // Set/Get DriveTargets & DriveTargetVelocities (9 DOFs: check deg<->rad and Sph1/Sph2 axis mapping!)
                logs.Clear();
                root.SetDriveTargets(new List<float> { 0.5f, 1.5f, 0.2f, 0.25f, -0.25f, 0.75f, 0.1f, 0.2f, 0.3f });
                Row(file, "immov/set-dt-logs", logs.Count.ToString(CultureInfo.InvariantCulture));
                var dtEmpty = new List<float>();
                Row(file, "immov/set-dt-ret", root.GetDriveTargets(dtEmpty).ToString(CultureInfo.InvariantCulture));
                Row(file, "immov/set-dt", Floats(dtEmpty));
                var dtPrefill = new List<float> { 77f };
                Row(file, "immov/dt-prefill-ret", root.GetDriveTargets(dtPrefill).ToString(CultureInfo.InvariantCulture));
                Row(file, "immov/dt-prefill", Floats(dtPrefill));
                Row(file, "immov/set-dt-rev-x", F(rev.xDrive.target));
                Row(file, "immov/set-dt-pris-x", F(pris.xDrive.target));
                Row(file, "immov/set-dt-sph1-xyz", Floats(new[] { sph1.xDrive.target, sph1.yDrive.target, sph1.zDrive.target }));
                Row(file, "immov/set-dt-sph2-xyz", Floats(new[] { sph2.xDrive.target, sph2.yDrive.target, sph2.zDrive.target }));
                Row(file, "immov/set-dt-sph3-xyz", Floats(new[] { sph3.xDrive.target, sph3.yDrive.target, sph3.zDrive.target }));

                root.SetDriveTargetVelocities(new List<float> { 1.0f, 2.0f, 0.4f, 0.5f, -0.5f, 0.8f, 0.3f, -0.3f, 0.6f });
                var dtvEmpty = new List<float>();
                Row(file, "immov/set-dtv-ret", root.GetDriveTargetVelocities(dtvEmpty).ToString(CultureInfo.InvariantCulture));
                Row(file, "immov/set-dtv", Floats(dtvEmpty));
                Row(file, "immov/set-dtv-rev-x", F(rev.xDrive.targetVelocity));
                Row(file, "immov/set-dtv-pris-x", F(pris.xDrive.targetVelocity));
                Row(file, "immov/set-dtv-sph1-xyz", Floats(new[] { sph1.xDrive.targetVelocity, sph1.yDrive.targetVelocity, sph1.zDrive.targetVelocity }));
                Row(file, "immov/set-dtv-sph2-xyz", Floats(new[] { sph2.xDrive.targetVelocity, sph2.yDrive.targetVelocity, sph2.zDrive.targetVelocity }));
                Row(file, "immov/set-dtv-sph3-xyz", Floats(new[] { sph3.xDrive.targetVelocity, sph3.yDrive.targetVelocity, sph3.zDrive.targetVelocity }));

                // 2. Drive forces after simulation (Force, Acceleration, Target, Velocity drives + forceLimit clamping)
                root.SetJointPositions(new List<float> { 0f, 0f, 0f, 0f, 0f, 0f, 0f, 0f, 0f });
                root.SetJointVelocities(new List<float> { 0f, 0f, 0f, 0f, 0f, 0f, 0f, 0f, 0f });
                root.SetJointForces(new List<float> { 0f, 0f, 0f, 0f, 0f, 0f, 0f, 0f, 0f });

                rev.xDrive = new ArticulationDrive { stiffness = 100f, damping = 5f, forceLimit = 20f, target = 45f, driveType = ArticulationDriveType.Force };
                pris.xDrive = new ArticulationDrive { stiffness = 50f, damping = 2f, forceLimit = 100f, target = 2f, driveType = ArticulationDriveType.Force };
                sph1.yDrive = new ArticulationDrive { stiffness = 60f, damping = 3f, forceLimit = 40f, target = 25f, driveType = ArticulationDriveType.Force };
                sph2.yDrive = new ArticulationDrive { lowerLimit = -60f, upperLimit = 60f, stiffness = 30f, damping = 2f, forceLimit = 50f, target = 30f, driveType = ArticulationDriveType.Acceleration };
                sph2.zDrive = new ArticulationDrive { stiffness = 0f, damping = 10f, forceLimit = 50f, targetVelocity = 20f, driveType = ArticulationDriveType.Velocity };
                sph3.xDrive = new ArticulationDrive { stiffness = 40f, damping = 2f, forceLimit = 50f, target = 15f, driveType = ArticulationDriveType.Target };
                sph3.yDrive = new ArticulationDrive { forceLimit = float.MaxValue };
                sph3.zDrive = new ArticulationDrive { forceLimit = float.MaxValue };

                Step(1);
                Row(file, "sim/step1-df", Floats(ReadList(l => root.GetDriveForces(l))));
                Row(file, "sim/step1-rev-df", Space(rev.driveForce));
                Row(file, "sim/step1-pris-df", Space(pris.driveForce));
                Row(file, "sim/step1-sph1-df", Space(sph1.driveForce));
                Row(file, "sim/step1-sph2-df", Space(sph2.driveForce));
                Row(file, "sim/step1-sph3-df", Space(sph3.driveForce));
                Row(file, "sim/step1-root-df", Space(root.driveForce));
                Row(file, "sim/step1-fixed-df", Space(fix.driveForce));
                Row(file, "sim/step1-pos", Floats(ReadList(l => root.GetJointPositions(l))));
                Row(file, "sim/step1-vel", Floats(ReadList(l => root.GetJointVelocities(l))));
                Row(file, "sim/step1-acc", Floats(ReadList(l => root.GetJointAccelerations(l))));
                Row(file, "sim/step1-force", Floats(ReadList(l => root.GetJointForces(l))));

                Step(4);
                Row(file, "sim/step5-df", Floats(ReadList(l => root.GetDriveForces(l))));
                Row(file, "sim/step5-rev-df", Space(rev.driveForce));
                Row(file, "sim/step5-pris-df", Space(pris.driveForce));
                Row(file, "sim/step5-sph1-df", Space(sph1.driveForce));
                Row(file, "sim/step5-sph2-df", Space(sph2.driveForce));
                Row(file, "sim/step5-pos", Floats(ReadList(l => root.GetJointPositions(l))));
                Row(file, "sim/step5-vel", Floats(ReadList(l => root.GetJointVelocities(l))));
                Row(file, "sim/step5-acc", Floats(ReadList(l => root.GetJointAccelerations(l))));

                // Tight forceLimit clamp check
                rev.xDrive = new ArticulationDrive { stiffness = 10000f, damping = 0f, forceLimit = 5f, target = 90f, driveType = ArticulationDriveType.Force };
                Step(1);
                Row(file, "sim/clamp-rev-df", Space(rev.driveForce));
                rootGo.SetActive(false);

                // 3. Movable-root tree: mRoot(6) -> mRev(1) -> mPris(1) => 8 cache entries
                var movGo = new GameObject("MovRoot");
                movGo.transform.position = new Vector3(20f, 20f, 0f);
                movGo.AddComponent<BoxCollider>();
                var movRoot = movGo.AddComponent<ArticulationBody>();
                movRoot.immovable = false;
                movRoot.useGravity = false;

                var mRevGo = new GameObject("MovRev");
                mRevGo.transform.SetParent(movGo.transform, false);
                mRevGo.transform.localPosition = new Vector3(0f, -1f, 0f);
                mRevGo.AddComponent<BoxCollider>();
                var mRev = mRevGo.AddComponent<ArticulationBody>();
                mRev.jointType = ArticulationJointType.RevoluteJoint;
                mRev.useGravity = false;
                mRev.xDrive = new ArticulationDrive { stiffness = 80f, damping = 4f, forceLimit = 30f, target = 30f, driveType = ArticulationDriveType.Force };

                var mPrisGo = new GameObject("MovPris");
                mPrisGo.transform.SetParent(mRevGo.transform, false);
                mPrisGo.transform.localPosition = new Vector3(0f, -1f, 0f);
                mPrisGo.AddComponent<BoxCollider>();
                var mPris = mPrisGo.AddComponent<ArticulationBody>();
                mPris.jointType = ArticulationJointType.PrismaticJoint;
                mPris.linearLockX = ArticulationDofLock.LockedMotion;
                mPris.linearLockY = ArticulationDofLock.FreeMotion;
                mPris.linearLockZ = ArticulationDofLock.LockedMotion;
                mPris.useGravity = false;
                mPris.yDrive = new ArticulationDrive { stiffness = 40f, damping = 2f, forceLimit = 30f, target = 1f, driveType = ArticulationDriveType.Force };

                starts.Clear();
                Row(file, "mov/dof-starts-ret", movRoot.GetDofStartIndices(starts).ToString(CultureInfo.InvariantCulture));
                Row(file, "mov/dof-starts", Ints(starts));

                movRoot.SetJointPositions(new List<float> { 11f, 22f, 33f, 44f, 55f, 66f, 0.75f, -0.5f });
                Row(file, "mov/set-pos-ret", movRoot.GetJointPositions(buf).ToString(CultureInfo.InvariantCulture));
                Row(file, "mov/set-pos", Floats(buf));
                Row(file, "mov/root-pos-after-set", Floats(new[] { movGo.transform.position.x, movGo.transform.position.y, movGo.transform.position.z }));

                movRoot.SetJointVelocities(new List<float> { 1f, 2f, 3f, 4f, 5f, 6f, 0.5f, -0.25f });
                Row(file, "mov/set-vel", Floats(ReadList(l => movRoot.GetJointVelocities(l))));

                movRoot.SetDriveTargets(new List<float> { 1f, 2f, 3f, 4f, 5f, 6f, 0.5f, 1.25f });
                Row(file, "mov/set-dt-ret", movRoot.GetDriveTargets(buf).ToString(CultureInfo.InvariantCulture));
                Row(file, "mov/set-dt", Floats(buf));
                Row(file, "mov/set-dt-rev-x", F(mRev.xDrive.target));
                Row(file, "mov/set-dt-pris-y", F(mPris.yDrive.target));

                movRoot.SetDriveTargetVelocities(new List<float> { 1f, 2f, 3f, 4f, 5f, 6f, 1.0f, 2.5f });
                Row(file, "mov/set-dtv-ret", movRoot.GetDriveTargetVelocities(buf).ToString(CultureInfo.InvariantCulture));
                Row(file, "mov/set-dtv", Floats(buf));
                Row(file, "mov/set-dtv-rev-x", F(mRev.xDrive.targetVelocity));
                Row(file, "mov/set-dtv-pris-y", F(mPris.yDrive.targetVelocity));

                Step(1);
                Row(file, "mov/step1-df-ret", movRoot.GetDriveForces(buf).ToString(CultureInfo.InvariantCulture));
                Row(file, "mov/step1-df", Floats(buf));

                // 4. Size mismatch diagnostics, null checks, non-finite drive target, inactive body, single-body trees
                logs.Clear();
                movRoot.SetJointPositions(new List<float> { 1f, 2f, 3f });
                movRoot.SetDriveTargets(new List<float> { 1f, 2f, 3f });
                Row(file, "val/mismatch-log-count", logs.Count.ToString(CultureInfo.InvariantCulture));
                for (int i = 0; i < logs.Count; i++)
                    Row(file, $"val/mismatch-log-{i}", S(logs[i]));

                logs.Clear();
                Row(file, "val/null-get-pos-ret", movRoot.GetJointPositions(null).ToString(CultureInfo.InvariantCulture));
                Row(file, "val/null-set-pos", S(CatchType(() => movRoot.SetJointPositions(null))));
                Row(file, "val/null-get-dt-ret", movRoot.GetDriveTargets(null).ToString(CultureInfo.InvariantCulture));
                Row(file, "val/null-set-dt", S(CatchType(() => movRoot.SetDriveTargets(null))));
                Row(file, "val/null-get-df-ret", movRoot.GetDriveForces(null).ToString(CultureInfo.InvariantCulture));
                Row(file, "val/null-log-count", logs.Count.ToString(CultureInfo.InvariantCulture));
                for (int i = 0; i < logs.Count; i++)
                    Row(file, $"val/null-log-{i}", S(logs[i]));

                logs.Clear();
                movRoot.SetDriveTargets(new List<float> { 0f, 0f, 0f, 0f, 0f, 0f, float.NaN, 3.0f });
                Row(file, "val/nan-dt-log-count", logs.Count.ToString(CultureInfo.InvariantCulture));
                Row(file, "val/nan-dt-rev-x", F(mRev.xDrive.target));
                Row(file, "val/nan-dt-pris-y", F(mPris.yDrive.target));
                movGo.SetActive(false);

                // Inactive body
                var inactGo = new GameObject("InactiveBatch");
                inactGo.SetActive(false);
                var inact = inactGo.AddComponent<ArticulationBody>();
                var inactBuf = new List<float> { 7f, 8f };
                Row(file, "inact/get-pos-ret", inact.GetJointPositions(inactBuf).ToString(CultureInfo.InvariantCulture));
                Row(file, "inact/get-pos-buf", Floats(inactBuf));
                var inactDtBuf = new List<float> { 7f, 8f };
                Row(file, "inact/get-dt-ret", inact.GetDriveTargets(inactDtBuf).ToString(CultureInfo.InvariantCulture));
                Row(file, "inact/get-dt-buf", Floats(inactDtBuf));
                var inactDfBuf = new List<float> { 7f, 8f };
                Row(file, "inact/get-df-ret", inact.GetDriveForces(inactDfBuf).ToString(CultureInfo.InvariantCulture));
                Row(file, "inact/get-df-buf", Floats(inactDfBuf));
                Row(file, "inact/drive-force", Space(inact.driveForce));

                // Single-body trees: immovable (0 DOFs) vs movable (6 DOFs)
                var singleImmovGo = new GameObject("SingleImmov");
                singleImmovGo.transform.position = new Vector3(40f, 20f, 0f);
                var singleImmov = singleImmovGo.AddComponent<ArticulationBody>();
                singleImmov.immovable = true;
                var sBuf = new List<float> { 42f };
                Row(file, "single-immov/pos-ret", singleImmov.GetJointPositions(sBuf).ToString(CultureInfo.InvariantCulture));
                Row(file, "single-immov/pos", Floats(sBuf));
                sBuf = new List<float> { 42f };
                Row(file, "single-immov/dt-ret", singleImmov.GetDriveTargets(sBuf).ToString(CultureInfo.InvariantCulture));
                Row(file, "single-immov/dt", Floats(sBuf));
                singleImmovGo.SetActive(false);

                var singleMovGo = new GameObject("SingleMov");
                singleMovGo.transform.position = new Vector3(50f, 20f, 0f);
                var singleMov = singleMovGo.AddComponent<ArticulationBody>();
                singleMov.immovable = false;
                sBuf = new List<float> { 42f };
                Row(file, "single-mov/pos-ret", singleMov.GetJointPositions(sBuf).ToString(CultureInfo.InvariantCulture));
                Row(file, "single-mov/pos", Floats(sBuf));
                sBuf = new List<float> { 42f };
                Row(file, "single-mov/dt-ret", singleMov.GetDriveTargets(sBuf).ToString(CultureInfo.InvariantCulture));
                Row(file, "single-mov/dt", Floats(sBuf));
                singleMovGo.SetActive(false);
            }
            finally
            {
                Application.logMessageReceived -= capture;
            }

            Row(file, "complete", "true");
        }
        EditorApplication.Exit(0);
    }

    static List<float> ReadList(Action<List<float>> fill)
    {
        var list = new List<float>();
        fill(list);
        return list;
    }
}

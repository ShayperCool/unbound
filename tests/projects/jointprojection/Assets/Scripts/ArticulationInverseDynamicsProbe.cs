using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using UnityEditor;
using UnityEngine;

public sealed class ArticulationInverseDynamicsProbe : MonoBehaviour
{
    const float Dt = 0.02f;
    static string Output => Environment.GetEnvironmentVariable("ARTICULATION_INVDYN_OUT");
    static string F(float value) =>
        float.IsNaN(value) ? "\"NaN\"" :
        float.IsPositiveInfinity(value) ? "\"Infinity\"" :
        float.IsNegativeInfinity(value) ? "\"-Infinity\"" :
        value.ToString("R", CultureInfo.InvariantCulture);
    static string S(string value) => "\"" + (value ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r") + "\"";

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (!string.IsNullOrEmpty(Output))
            new GameObject(nameof(ArticulationInverseDynamicsProbe)).AddComponent<ArticulationInverseDynamicsProbe>();
    }

    static void Row(TextWriter file, string key, string value) =>
        file.WriteLine("{\"k\":\"" + key + "\",\"v\":" + value + "}");

    static string Floats(IReadOnlyList<float> list)
    {
        if (list == null) return "null";
        var parts = new string[list.Count];
        for (int i = 0; i < list.Count; i++) parts[i] = F(list[i]);
        return "[" + string.Join(",", parts) + "]";
    }

    static string Vec3(Vector3 v) => "[" + F(v.x) + "," + F(v.y) + "," + F(v.z) + "]";
    static string Quat(Quaternion q) => "[" + F(q.x) + "," + F(q.y) + "," + F(q.z) + "," + F(q.w) + "]";

    static string Space(ArticulationReducedSpace s)
    {
        var parts = new string[s.dofCount];
        for (int i = 0; i < s.dofCount; i++) parts[i] = F(s[i]);
        return "[" + string.Join(",", parts) + "]";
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

    static List<float> ReadList(Action<List<float>> fill)
    {
        var list = new List<float>();
        fill(list);
        return list;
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
                // 1. ArticulationJacobian struct behavior
                var jDef = default(ArticulationJacobian);
                Row(file, "jac-struct/default-dims", $"[{jDef.rows},{jDef.columns},{(jDef.elements == null ? 1 : 0)}]");
                var j = new ArticulationJacobian(2, 3);
                Row(file, "jac-struct/ctor-dims", $"[{j.rows},{j.columns},{j.elements.Count}]");
                Row(file, "jac-struct/ctor-init", Floats(j.elements));
                j[1, 2] = 7.5f;
                Row(file, "jac-struct/indexer-get", F(j[1, 2]));
                Row(file, "jac-struct/elements-after-set", Floats(j.elements));
                Row(file, "jac-struct/oob-r-neg", S(CatchType(() => { _ = j[-1, 0]; })));
                Row(file, "jac-struct/oob-r-hi", S(CatchType(() => { _ = j[2, 0]; })));
                Row(file, "jac-struct/oob-c-neg", S(CatchType(() => { _ = j[0, -1]; })));
                Row(file, "jac-struct/oob-c-hi", S(CatchType(() => { _ = j[0, 3]; })));

                // 2. Immovable-root branching tree:
                //    Root(0) -> ArmA(1, Rev, mass=2, useGravity=true) -> ForeA(2, Pris X, mass=3, useGravity=false)
                //            -> ArmB(3, Sph2 Y+Z -> 3 DOFs, mass=4, useGravity=true)
                var rootGo = new GameObject("InvRoot");
                rootGo.transform.position = new Vector3(0f, 10f, 0f);
                rootGo.AddComponent<BoxCollider>();
                var root = rootGo.AddComponent<ArticulationBody>();
                root.immovable = true;
                root.useGravity = true;

                var armAGo = new GameObject("ArmA");
                armAGo.transform.SetParent(rootGo.transform, false);
                armAGo.transform.localPosition = new Vector3(1.5f, 0f, 0f);
                armAGo.AddComponent<BoxCollider>();
                var armA = armAGo.AddComponent<ArticulationBody>();
                armA.jointType = ArticulationJointType.RevoluteJoint;
                armA.mass = 2f;
                armA.centerOfMass = new Vector3(0f, 0f, 1f);
                armA.useGravity = true;
                armA.linearDamping = 0f;
                armA.angularDamping = 0f;
                armA.jointFriction = 0f;

                var armBGo = new GameObject("ArmB");
                armBGo.transform.SetParent(rootGo.transform, false);
                armBGo.transform.localPosition = new Vector3(0f, 0f, 2f);
                armBGo.AddComponent<BoxCollider>();
                var armB = armBGo.AddComponent<ArticulationBody>();
                armB.jointType = ArticulationJointType.SphericalJoint;
                armB.twistLock = ArticulationDofLock.LockedMotion;
                armB.swingYLock = ArticulationDofLock.FreeMotion;
                armB.swingZLock = ArticulationDofLock.FreeMotion;
                armB.mass = 4f;
                armB.centerOfMass = new Vector3(0f, 0f, 1.5f);
                armB.useGravity = true;
                armB.linearDamping = 0f;
                armB.angularDamping = 0f;
                armB.jointFriction = 0f;

                var foreAGo = new GameObject("ForeA");
                foreAGo.transform.SetParent(armAGo.transform, false);
                foreAGo.transform.localPosition = new Vector3(1f, -0.5f, 0f);
                foreAGo.AddComponent<BoxCollider>();
                var foreA = foreAGo.AddComponent<ArticulationBody>();
                foreA.jointType = ArticulationJointType.PrismaticJoint;
                foreA.linearLockX = ArticulationDofLock.FreeMotion;
                foreA.linearLockY = ArticulationDofLock.LockedMotion;
                foreA.linearLockZ = ArticulationDofLock.LockedMotion;
                foreA.mass = 3f;
                foreA.useGravity = false;
                foreA.linearDamping = 0f;
                foreA.angularDamping = 0f;
                foreA.jointFriction = 0f;

                // Initial dense Jacobian (default struct with null elements)
                var jac0 = default(ArticulationJacobian);
                int jac0Ret = root.GetDenseJacobian(ref jac0);
                Row(file, "immov/jac0-ret", jac0Ret.ToString(CultureInfo.InvariantCulture));
                Row(file, "immov/jac0-dims", $"[{jac0.rows},{jac0.columns}]");
                Row(file, "immov/jac0-data", Floats(jac0.elements));

                // Gravity forces at rest (note ForeA has useGravity=false -> check whether PhysX ignores link flag)
                var buf = new List<float> { 99f, 98f };
                int grav0Ret = root.GetJointGravityForces(buf);
                Row(file, "immov/grav0-ret", grav0Ret.ToString(CultureInfo.InvariantCulture));
                Row(file, "immov/grav0", Floats(buf));
                Row(file, "immov/grav0-from-child", Floats(ReadList(l => foreA.GetJointGravityForces(l))));

                // Control: mutating Physics.gravity takes effect immediately before Physics.Simulate
                var savedG = Physics.gravity;
                Physics.gravity = new Vector3(0f, -19.62f, 0f);
                Row(file, "immov/grav0-double-g", Floats(ReadList(l => root.GetJointGravityForces(l))));
                Physics.gravity = savedG;

                // Coriolis at rest (all zeros)
                Row(file, "immov/cor0-ret", root.GetJointCoriolisCentrifugalForces(buf).ToString(CultureInfo.InvariantCulture));
                Row(file, "immov/cor0", Floats(buf));

                // External forces before AddForce (all zeros) and step == 0f control (no pending forces -> NaN, 0 logs)
                Row(file, "immov/ext0-ret", root.GetJointExternalForces(buf, Dt).ToString(CultureInfo.InvariantCulture));
                Row(file, "immov/ext0", Floats(buf));
                logs.Clear();
                Row(file, "immov/ext-zero-dt-noforce", Floats(ReadList(l => root.GetJointExternalForces(l, 0f))));
                Row(file, "immov/ext-zero-dt-noforce-logs", logs.Count.ToString(CultureInfo.InvariantCulture));

                // Set non-zero positions & velocities, then re-read Jacobian, Gravity, Coriolis
                // DOFs: ArmA(1), ArmB(3), ForeA(1) => 5 DOFs (verify via GetJointPositions count)
                root.SetJointPositions(new List<float> { 0.4f, 0.2f, -0.3f, 0.1f, 0.5f });
                root.SetJointVelocities(new List<float> { 1.5f, -0.8f, 0.6f, 0.2f, 2.0f });

                var jac1 = new ArticulationJacobian(1, 1);
                jac1[0, 0] = 42f;
                int jac1Ret = foreA.GetDenseJacobian(ref jac1);
                Row(file, "immov/jac1-ret", jac1Ret.ToString(CultureInfo.InvariantCulture));
                Row(file, "immov/jac1-dims", $"[{jac1.rows},{jac1.columns}]");
                Row(file, "immov/jac1-data", Floats(jac1.elements));
                Row(file, "immov/grav1", Floats(ReadList(l => root.GetJointGravityForces(l))));
                Row(file, "immov/cor1", Floats(ReadList(l => root.GetJointCoriolisCentrifugalForces(l))));

                // External forces after AddForce (Force), AddTorque (Impulse), AddForceAtPosition (Force)
                armA.AddForce(new Vector3(0f, 10f, 5f), ForceMode.Force);
                armB.AddTorque(new Vector3(0f, 0.4f, -0.2f), ForceMode.Impulse);
                foreA.AddForceAtPosition(new Vector3(6f, -3f, 0f), foreAGo.transform.position + new Vector3(0f, 0.5f, 0f), ForceMode.Force);
                Row(file, "immov/ext-dt002", Floats(ReadList(l => root.GetJointExternalForces(l, 0.02f))));
                Row(file, "immov/ext-dt01", Floats(ReadList(l => root.GetJointExternalForces(l, 0.1f))));
                logs.Clear();
                Row(file, "immov/ext-zero-dt-force", Floats(ReadList(l => root.GetJointExternalForces(l, 0f))));
                Row(file, "immov/ext-zero-dt-force-logs", logs.Count.ToString(CultureInfo.InvariantCulture));

                // GetJointForcesForAcceleration
                Row(file, "immov/acc-arma", Space(armA.GetJointForcesForAcceleration(new ArticulationReducedSpace(2.5f))));
                Row(file, "immov/acc-forea", Space(foreA.GetJointForcesForAcceleration(new ArticulationReducedSpace(-1.25f))));
                Row(file, "immov/acc-armb", Space(armB.GetJointForcesForAcceleration(new ArticulationReducedSpace(0.5f, -1.0f, 0.25f))));
                logs.Clear();
                Row(file, "immov/acc-root-empty", Space(root.GetJointForcesForAcceleration(default)));
                Row(file, "immov/acc-root-logs", logs.Count.ToString(CultureInfo.InvariantCulture));
                logs.Clear();
                Row(file, "immov/acc-mismatch", Space(armA.GetJointForcesForAcceleration(new ArticulationReducedSpace(1f, 2f))));
                Row(file, "immov/acc-mismatch-logs", logs.Count.ToString(CultureInfo.InvariantCulture));
                for (int i = 0; i < logs.Count; i++)
                    Row(file, $"immov/acc-mismatch-log-{i}", S(logs[i]));

                // Null list handling on tree inverse dynamics getters
                logs.Clear();
                Row(file, "immov/null-grav-ret", root.GetJointGravityForces(null).ToString(CultureInfo.InvariantCulture));
                Row(file, "immov/null-cor-ret", root.GetJointCoriolisCentrifugalForces(null).ToString(CultureInfo.InvariantCulture));
                Row(file, "immov/null-ext-ret", root.GetJointExternalForces(null, Dt).ToString(CultureInfo.InvariantCulture));
                Row(file, "immov/null-logs", logs.Count.ToString(CultureInfo.InvariantCulture));

                // PublishTransform controls:
                // (a) After SetJointPositions, compare transform before vs after PublishTransform
                Row(file, "pub/arma-pos-before", Vec3(armAGo.transform.position));
                Row(file, "pub/arma-rot-before", Quat(armAGo.transform.rotation));
                armA.PublishTransform();
                Row(file, "pub/arma-pos-after", Vec3(armAGo.transform.position));
                Row(file, "pub/arma-rot-after", Quat(armAGo.transform.rotation));

                // (b) Manually diverge transform away from physics pose, then PublishTransform restores physics pose
                foreAGo.transform.position = new Vector3(99f, 88f, 77f);
                foreAGo.transform.rotation = Quaternion.Euler(30f, 45f, 60f);
                foreA.PublishTransform();
                Row(file, "pub/forea-pos-restored", Vec3(foreAGo.transform.position));
                Row(file, "pub/forea-rot-restored", Quat(foreAGo.transform.rotation));

                // Post-Simulate control for GetJointForcesForAcceleration
                Physics.Simulate(Dt);
                Row(file, "immov/acc-forea-postsim", Space(foreA.GetJointForcesForAcceleration(new ArticulationReducedSpace(-1.25f))));
                Row(file, "immov/acc-arma-postsim", Space(armA.GetJointForcesForAcceleration(new ArticulationReducedSpace(2.5f))));
                rootGo.SetActive(false);

                // 3. Movable-root tree: MovRoot(6) -> MovRev(1)
                var movGo = new GameObject("MovInvRoot");
                movGo.transform.position = new Vector3(20f, 10f, 0f);
                movGo.AddComponent<BoxCollider>();
                var movRoot = movGo.AddComponent<ArticulationBody>();
                movRoot.immovable = false;
                movRoot.mass = 5f;
                movRoot.useGravity = true;

                var movRevGo = new GameObject("MovInvRev");
                movRevGo.transform.SetParent(movGo.transform, false);
                movRevGo.transform.localPosition = new Vector3(1f, 0f, 0f);
                movRevGo.AddComponent<BoxCollider>();
                var movRev = movRevGo.AddComponent<ArticulationBody>();
                movRev.jointType = ArticulationJointType.RevoluteJoint;
                movRev.mass = 2f;
                movRev.centerOfMass = new Vector3(0f, 0f, 1f);
                movRev.useGravity = true;

                movRoot.SetJointPositions(new List<float> { 0f, 0f, 0f, 0f, 0f, 0f, 0.3f });
                movRoot.SetJointVelocities(new List<float> { 0f, 0f, 0f, 0f, 0f, 0f, 1.2f });
                movRoot.AddForce(new Vector3(0f, 10f, 0f), ForceMode.Force);
                movRev.AddForce(new Vector3(0f, -4f, 2f), ForceMode.Force);

                var movJac = default(ArticulationJacobian);
                Row(file, "mov/jac-ret", movRoot.GetDenseJacobian(ref movJac).ToString(CultureInfo.InvariantCulture));
                Row(file, "mov/jac-dims", $"[{movJac.rows},{movJac.columns}]");
                Row(file, "mov/jac-data", Floats(movJac.elements));
                Row(file, "mov/grav", Floats(ReadList(l => movRoot.GetJointGravityForces(l))));
                Row(file, "mov/cor", Floats(ReadList(l => movRoot.GetJointCoriolisCentrifugalForces(l))));
                Row(file, "mov/ext", Floats(ReadList(l => movRoot.GetJointExternalForces(l, Dt))));
                Row(file, "mov/acc-rev", Space(movRev.GetJointForcesForAcceleration(new ArticulationReducedSpace(3.0f))));
                movGo.SetActive(false);

                // 4. Single-body trees & inactive body
                var sImmovGo = new GameObject("SingleImmovInv");
                sImmovGo.transform.position = new Vector3(40f, 10f, 0f);
                var sImmov = sImmovGo.AddComponent<ArticulationBody>();
                sImmov.immovable = true;
                var sImmovJac = default(ArticulationJacobian);
                Row(file, "single-immov/jac-ret", sImmov.GetDenseJacobian(ref sImmovJac).ToString(CultureInfo.InvariantCulture));
                Row(file, "single-immov/jac-dims", $"[{sImmovJac.rows},{sImmovJac.columns}]");
                Row(file, "single-immov/grav-ret", sImmov.GetJointGravityForces(buf).ToString(CultureInfo.InvariantCulture));
                Row(file, "single-immov/grav", Floats(buf));
                sImmovGo.SetActive(false);

                var sMovGo = new GameObject("SingleMovInv");
                sMovGo.transform.position = new Vector3(50f, 10f, 0f);
                var sMov = sMovGo.AddComponent<ArticulationBody>();
                sMov.immovable = false;
                var sMovJac = default(ArticulationJacobian);
                Row(file, "single-mov/jac-ret", sMov.GetDenseJacobian(ref sMovJac).ToString(CultureInfo.InvariantCulture));
                Row(file, "single-mov/jac-dims", $"[{sMovJac.rows},{sMovJac.columns}]");
                Row(file, "single-mov/jac-data", Floats(sMovJac.elements));
                Row(file, "single-mov/grav", Floats(ReadList(l => sMov.GetJointGravityForces(l))));
                sMovGo.SetActive(false);

                var inactGo = new GameObject("InactiveInv");
                inactGo.SetActive(false);
                var inact = inactGo.AddComponent<ArticulationBody>();
                var inactJac = new ArticulationJacobian(1, 2);
                inactJac[0, 1] = 9f;
                Row(file, "inact/jac-ret", inact.GetDenseJacobian(ref inactJac).ToString(CultureInfo.InvariantCulture));
                Row(file, "inact/jac-dims", $"[{inactJac.rows},{inactJac.columns}]");
                var inactBuf = new List<float> { 7f, 8f };
                Row(file, "inact/grav-ret", inact.GetJointGravityForces(inactBuf).ToString(CultureInfo.InvariantCulture));
                Row(file, "inact/grav-buf", Floats(inactBuf));
                Row(file, "inact/cor-ret", inact.GetJointCoriolisCentrifugalForces(inactBuf).ToString(CultureInfo.InvariantCulture));
                Row(file, "inact/ext-ret", inact.GetJointExternalForces(inactBuf, Dt).ToString(CultureInfo.InvariantCulture));
                Row(file, "inact/acc", Space(inact.GetJointForcesForAcceleration(new ArticulationReducedSpace(1f))));
                Row(file, "inact/closest", Vec3(inact.GetClosestPoint(new Vector3(1f, 2f, 3f))));

                // 5. GetClosestPoint & SnapAnchorToClosestContact
                var cpRootGo = new GameObject("CpRoot");
                cpRootGo.transform.position = new Vector3(0f, 30f, 0f);
                var cpRootBox = cpRootGo.AddComponent<BoxCollider>();
                cpRootBox.size = new Vector3(2f, 2f, 2f);
                var cpRoot = cpRootGo.AddComponent<ArticulationBody>();
                cpRoot.immovable = true;

                // Outside box face, outside box corner, and after unsynced transform move + rotation
                Row(file, "cp/box-outside", Vec3(cpRoot.GetClosestPoint(new Vector3(5f, 30.5f, 0f))));
                Row(file, "cp/box-corner", Vec3(cpRoot.GetClosestPoint(new Vector3(3f, 33f, 3f))));
                cpRootGo.transform.position = new Vector3(10f, 30f, 0f);
                cpRootGo.transform.rotation = Quaternion.Euler(0f, 45f, 0f);
                Row(file, "cp/box-moved-unsynced", Vec3(cpRoot.GetClosestPoint(new Vector3(15f, 30f, 0f))));
                cpRootGo.transform.position = new Vector3(0f, 30f, 0f);
                cpRootGo.transform.rotation = Quaternion.identity;

                // Compound colliders (box + sphere) & trigger collider
                var compGo = new GameObject("CpCompound");
                compGo.transform.SetParent(cpRootGo.transform, false);
                compGo.transform.localPosition = new Vector3(4f, 0f, 0f);
                var compBox = compGo.AddComponent<BoxCollider>();
                compBox.size = new Vector3(1f, 1f, 1f);
                var compSph = compGo.AddComponent<SphereCollider>();
                compSph.center = new Vector3(3f, 0f, 0f);
                compSph.radius = 0.5f;
                var compTrig = compGo.AddComponent<SphereCollider>();
                compTrig.center = new Vector3(-2f, 0f, 0f);
                compTrig.radius = 0.5f;
                compTrig.isTrigger = true;
                var comp = compGo.AddComponent<ArticulationBody>();
                comp.jointType = ArticulationJointType.RevoluteJoint;
                Row(file, "cp/compound-near-sphere", Vec3(comp.GetClosestPoint(new Vector3(10f, 30f, 0f))));
                Row(file, "cp/compound-near-trigger", Vec3(comp.GetClosestPoint(new Vector3(1f, 30f, 0f))));

                // No-collider body with custom centerOfMass -> returns world CoM
                var noColGo = new GameObject("CpNoCollider");
                noColGo.transform.SetParent(cpRootGo.transform, false);
                noColGo.transform.localPosition = new Vector3(0f, 5f, 0f);
                var noCol = noColGo.AddComponent<ArticulationBody>();
                noCol.jointType = ArticulationJointType.FixedJoint;
                noCol.centerOfMass = new Vector3(1f, 2f, 3f);
                Row(file, "cp/no-collider", Vec3(noCol.GetClosestPoint(new Vector3(99f, 99f, 99f))));

                // SnapAnchorToClosestContact: active child (matchAnchors=false and matchAnchors=true), root no-op, and skipping disabled intermediate body
                var snapChildGo = new GameObject("SnapChild");
                snapChildGo.transform.SetParent(cpRootGo.transform, false);
                snapChildGo.transform.localPosition = new Vector3(0f, -3f, 2f);
                snapChildGo.transform.localRotation = Quaternion.Euler(0f, 0f, 30f);
                var snapBox = snapChildGo.AddComponent<BoxCollider>();
                snapBox.size = new Vector3(1f, 2f, 1f);
                var snapChild = snapChildGo.AddComponent<ArticulationBody>();
                snapChild.jointType = ArticulationJointType.RevoluteJoint;
                snapChild.matchAnchors = false;
                snapChild.SnapAnchorToClosestContact();
                Row(file, "snap/child-anchor-pos", Vec3(snapChild.anchorPosition));
                Row(file, "snap/child-anchor-rot", Quat(snapChild.anchorRotation));

                // Control for documented guarantee: matchAnchors=true updates parentAnchorPosition/Rotation too.
                var snapMatchGo = new GameObject("SnapChildMatch");
                snapMatchGo.transform.SetParent(cpRootGo.transform, false);
                snapMatchGo.transform.localPosition = new Vector3(0f, -3f, 2f);
                snapMatchGo.transform.localRotation = Quaternion.Euler(0f, 0f, 30f);
                var snapMatchBox = snapMatchGo.AddComponent<BoxCollider>();
                snapMatchBox.size = new Vector3(1f, 2f, 1f);
                var snapMatch = snapMatchGo.AddComponent<ArticulationBody>();
                snapMatch.jointType = ArticulationJointType.RevoluteJoint;
                snapMatch.matchAnchors = true;
                Row(file, "snap/match-parent-pos-before", Vec3(snapMatch.parentAnchorPosition));
                Row(file, "snap/match-parent-rot-before", Quat(snapMatch.parentAnchorRotation));
                snapMatch.SnapAnchorToClosestContact();
                Row(file, "snap/match-child-pos", Vec3(snapMatch.anchorPosition));
                Row(file, "snap/match-child-rot", Quat(snapMatch.anchorRotation));
                Row(file, "snap/match-parent-pos-after", Vec3(snapMatch.parentAnchorPosition));
                Row(file, "snap/match-parent-rot-after", Quat(snapMatch.parentAnchorRotation));

                // Root SnapAnchorToClosestContact (no parent -> no-op)
                cpRoot.anchorPosition = new Vector3(1f, 2f, 3f);
                cpRoot.SnapAnchorToClosestContact();
                Row(file, "snap/root-anchor-pos", Vec3(cpRoot.anchorPosition));

                // Child under disabled intermediate ArticulationBody -> snaps to enabled grandparent (cpRoot)
                var disMidGo = new GameObject("SnapDisabledMid");
                disMidGo.transform.SetParent(cpRootGo.transform, false);
                disMidGo.transform.localPosition = new Vector3(0f, 10f, 0f);
                disMidGo.AddComponent<BoxCollider>();
                var disMid = disMidGo.AddComponent<ArticulationBody>();
                disMid.enabled = false;

                var grandChildGo = new GameObject("SnapGrandChild");
                grandChildGo.transform.SetParent(disMidGo.transform, false);
                grandChildGo.transform.localPosition = new Vector3(3f, -10f, 0f);
                grandChildGo.AddComponent<BoxCollider>();
                var grandChild = grandChildGo.AddComponent<ArticulationBody>();
                grandChild.jointType = ArticulationJointType.RevoluteJoint;
                grandChild.matchAnchors = false;
                grandChild.SnapAnchorToClosestContact();
                Row(file, "snap/skip-disabled-pos", Vec3(grandChild.anchorPosition));
                Row(file, "snap/skip-disabled-rot", Quat(grandChild.anchorRotation));
                cpRootGo.SetActive(false);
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

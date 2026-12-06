using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using UnityEditor;
using UnityEngine;

public sealed class ArticulationTopologyProbe : MonoBehaviour
{
    const float Dt = 0.02f;
    static string Output => Environment.GetEnvironmentVariable("ARTICULATION_TOPOLOGY_OUT");

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (!string.IsNullOrEmpty(Output))
            new GameObject(nameof(ArticulationTopologyProbe)).AddComponent<ArticulationTopologyProbe>();
    }

    static string F(float value) =>
        float.IsNaN(value) ? "\"NaN\"" :
        float.IsPositiveInfinity(value) ? "\"Infinity\"" :
        float.IsNegativeInfinity(value) ? "\"-Infinity\"" :
        value.ToString("R", CultureInfo.InvariantCulture);

    static string B(bool value) => value ? "true" : "false";
    static string Vec3(Vector3 v) => "[" + F(v.x) + "," + F(v.y) + "," + F(v.z) + "]";
    static string Ints(IReadOnlyList<int> list) => "[" + string.Join(",", list) + "]";
    static string Floats(IReadOnlyList<float> list)
    {
        var parts = new string[list.Count];
        for (int i = 0; i < list.Count; i++) parts[i] = F(list[i]);
        return "[" + string.Join(",", parts) + "]";
    }

    static string Space(ArticulationReducedSpace s)
    {
        var parts = new string[s.dofCount];
        for (int i = 0; i < s.dofCount; i++) parts[i] = F(s[i]);
        return "[" + string.Join(",", parts) + "]";
    }

    static void Row(TextWriter file, string key, string value) =>
        file.WriteLine("{\"k\":\"" + key + "\",\"v\":" + value + "}");

    static void Step(int count = 1)
    {
        for (int i = 0; i < count; i++) Physics.Simulate(Dt);
    }

    static ArticulationBody MakeLink(string name, Vector3 pos, Transform parent = null, bool active = true)
    {
        var go = new GameObject(name);
        go.SetActive(active);
        go.transform.SetParent(parent, false);
        go.transform.localPosition = pos;
        go.AddComponent<BoxCollider>().size = Vector3.one * 0.5f;
        var ab = go.AddComponent<ArticulationBody>();
        ab.linearDamping = 0f;
        ab.angularDamping = 0f;
        ab.jointFriction = 0f;
        return ab;
    }

    static string Snapshot(ArticulationBody body)
    {
        var starts = new List<int>();
        int totalDof = body.GetDofStartIndices(starts);
        var jp = new List<float>();
        int jpCount = body.GetJointPositions(jp);
        var jac = new ArticulationJacobian();
        int jacCount = body.GetDenseJacobian(ref jac);
        return $"[{B(body.isRoot)},{body.index},{body.dofCount},{totalDof},{Ints(starts)},{jpCount},{jac.rows},{jac.columns},{jacCount}]";
    }

    IEnumerator Start()
    {
        Directory.CreateDirectory(Output);
        Physics.simulationMode = SimulationMode.Script;
        Physics.gravity = new Vector3(0f, -9.81f, 0f);

        using (var file = File.CreateText(Path.Combine(Output, "values.jsonl")))
        {
            // =========================================================================
            // PART 1: LIVE JOINT TYPE & AXIS LOCK EDITS AFTER Physics.Simulate()
            // =========================================================================
            {
                Physics.gravity = new Vector3(4f, -9.81f, 3f);
                var root = MakeLink("LiveJointRoot", new Vector3(0f, 30f, 0f));
                root.immovable = true;

                // Sibling A: revolute pendulum that stays untouched while B changes
                var sib = MakeLink("LiveJointSib", new Vector3(0f, 0f, -3f), root.transform);
                sib.jointType = ArticulationJointType.RevoluteJoint;
                sib.anchorPosition = new Vector3(0f, 1f, 0f);
                sib.anchorRotation = Quaternion.identity;

                // Link B: starts Fixed, transitions Fixed -> Revolute -> Prismatic -> Spherical -> Fixed
                var link = MakeLink("LiveJointTarget", new Vector3(0f, 0f, 3f), root.transform);
                link.jointType = ArticulationJointType.FixedJoint;
                link.anchorPosition = new Vector3(0f, 1f, 0f);
                link.anchorRotation = Quaternion.identity;

                Step(5);
                Row(file, "joint/0-fixed-snap", Snapshot(link));
                Row(file, "joint/0-sib-jp-jv", $"[{Space(sib.jointPosition)},{Space(sib.jointVelocity)}]");

                // 1a. Fixed -> Revolute (live after stepping!)
                link.jointType = ArticulationJointType.RevoluteJoint;
                var grav1 = new List<float>();
                int grav1Count = root.GetJointGravityForces(grav1);
                Row(file, "joint/1-rev-imm-snap", Snapshot(link));
                Row(file, "joint/1-rev-imm-grav", $"[{grav1Count},{Floats(grav1)}]");
                Row(file, "joint/1-rev-imm-sib-jp-jv", $"[{Space(sib.jointPosition)},{Space(sib.jointVelocity)}]");
                Step(8);
                Row(file, "joint/1-rev-post-jp-jv", $"[{Space(link.jointPosition)},{Space(link.jointVelocity)}]");
                Row(file, "joint/1-rev-post-sib-jp", Space(sib.jointPosition));

                // 1b. Revolute -> Prismatic (X axis default Free)
                link.linearLockX = ArticulationDofLock.FreeMotion;
                link.linearLockY = ArticulationDofLock.LockedMotion;
                link.linearLockZ = ArticulationDofLock.LockedMotion;
                link.jointType = ArticulationJointType.PrismaticJoint;
                var jp1b = new List<float>();
                root.GetJointPositions(jp1b);
                Row(file, "joint/2-prisX-imm-snap", Snapshot(link));
                Row(file, "joint/2-prisX-imm-jps", Floats(jp1b));
                Vector3 posBeforeX = link.transform.position;
                Step(8);
                Row(file, "joint/2-prisX-delta", Vec3(link.transform.position - posBeforeX));
                Row(file, "joint/2-prisX-jp-jv", $"[{Space(link.jointPosition)},{Space(link.jointVelocity)}]");

                // 1c. Live Prismatic axis switch: X -> Y -> Z (without changing jointType)
                link.linearLockX = ArticulationDofLock.LockedMotion;
                link.linearLockY = ArticulationDofLock.FreeMotion;
                Vector3 posBeforeY = link.transform.position;
                Row(file, "joint/3-prisY-imm-snap", Snapshot(link));
                Step(8);
                Row(file, "joint/3-prisY-delta", Vec3(link.transform.position - posBeforeY));

                link.linearLockY = ArticulationDofLock.LockedMotion;
                link.linearLockZ = ArticulationDofLock.FreeMotion;
                Vector3 posBeforeZ = link.transform.position;
                Row(file, "joint/4-prisZ-imm-snap", Snapshot(link));
                Step(8);
                Row(file, "joint/4-prisZ-delta", Vec3(link.transform.position - posBeforeZ));

                // 1d. Live Prismatic Free -> Limited clamping
                var zDrive = link.zDrive;
                zDrive.lowerLimit = -0.1f;
                zDrive.upperLimit = 0.1f;
                link.zDrive = zDrive;
                link.linearLockZ = ArticulationDofLock.LimitedMotion;
                Step(10);
                Row(file, "joint/5-prisZ-limited-jp", Space(link.jointPosition));

                // 1e. Prismatic -> Spherical (3-DOF -> 2-unlocked [3-DOF] -> 1-DOF -> 3-DOF)
                link.twistLock = ArticulationDofLock.FreeMotion;
                link.swingYLock = ArticulationDofLock.FreeMotion;
                link.swingZLock = ArticulationDofLock.FreeMotion;
                link.jointType = ArticulationJointType.SphericalJoint;
                var gravSph3 = new List<float>();
                root.GetJointGravityForces(gravSph3);
                Row(file, "joint/6-sph3-imm-snap", Snapshot(link));
                Row(file, "joint/6-sph3-imm-grav", Floats(gravSph3));
                Step(5);
                Row(file, "joint/6-sph3-post-jp", Space(link.jointPosition));

                // Lock twist -> 2 unlocked axes (still 3 DOFs in cache)
                link.twistLock = ArticulationDofLock.LockedMotion;
                Row(file, "joint/7-sph2-imm-snap", Snapshot(link));
                Step(4);
                Row(file, "joint/7-sph2-post-jp", Space(link.jointPosition));

                // Lock swingY -> 1 unlocked axis (swingZ only, 1 DOF)
                link.swingYLock = ArticulationDofLock.LockedMotion;
                var gravSph1 = new List<float>();
                root.GetJointGravityForces(gravSph1);
                Row(file, "joint/8-sph1-imm-snap", Snapshot(link));
                Row(file, "joint/8-sph1-imm-grav", Floats(gravSph1));
                Step(4);
                Row(file, "joint/8-sph1-post-jp", Space(link.jointPosition));

                // 1f. Spherical -> Fixed (0 DOFs, stops moving)
                link.jointType = ArticulationJointType.FixedJoint;
                Row(file, "joint/9-fixed-imm-snap", Snapshot(link));
                Vector3 posFixed = link.transform.position;
                Step(6);
                Row(file, "joint/9-fixed-delta", Vec3(link.transform.position - posFixed));

                // 1g. Live jointType edit wakes a sleeping tree
                root.Sleep();
                bool asleepBefore = root.IsSleeping();
                link.jointType = ArticulationJointType.RevoluteJoint;
                bool asleepAfter = root.IsSleeping();
                Row(file, "joint/10-sleep-wake", $"[{B(asleepBefore)},{B(asleepAfter)}]");

                DestroyImmediate(root.gameObject);
            }

            // =========================================================================
            // PART 2: ALL-AXES-LOCKED CONTROLS (Revolute / Prismatic / Spherical)
            // =========================================================================
            {
                Physics.gravity = new Vector3(4f, -9.81f, 3f);
                var root = MakeLink("AllLockedRoot", new Vector3(30f, 30f, 0f));
                root.immovable = true;

                var revLock = MakeLink("AllLockedRev", new Vector3(0f, -2f, 0f), root.transform);
                revLock.anchorPosition = new Vector3(0f, 1f, 0f);
                revLock.anchorRotation = Quaternion.identity;
                revLock.jointType = ArticulationJointType.RevoluteJoint;
                revLock.twistLock = ArticulationDofLock.LockedMotion;

                var prisLock = MakeLink("AllLockedPris", new Vector3(3f, -2f, 0f), root.transform);
                prisLock.anchorRotation = Quaternion.identity;
                prisLock.jointType = ArticulationJointType.PrismaticJoint;
                prisLock.linearLockX = ArticulationDofLock.LockedMotion;
                prisLock.linearLockY = ArticulationDofLock.LockedMotion;
                prisLock.linearLockZ = ArticulationDofLock.LockedMotion;

                var sphLock = MakeLink("AllLockedSph", new Vector3(6f, -2f, 0f), root.transform);
                sphLock.anchorPosition = new Vector3(0f, 1f, 0f);
                sphLock.anchorRotation = Quaternion.identity;
                sphLock.jointType = ArticulationJointType.SphericalJoint;
                sphLock.twistLock = ArticulationDofLock.LockedMotion;
                sphLock.swingYLock = ArticulationDofLock.LockedMotion;
                sphLock.swingZLock = ArticulationDofLock.LockedMotion;

                Row(file, "alllocked/imm-dofs", $"[{revLock.dofCount},{prisLock.dofCount},{sphLock.dofCount}]");
                var starts = new List<int>();
                int tot = root.GetDofStartIndices(starts);
                Row(file, "alllocked/imm-starts", $"[{tot},{Ints(starts)}]");
                Step(8);
                Row(file, "alllocked/post-jps", $"[{Space(revLock.jointPosition)},{Space(prisLock.jointPosition)},{Space(sphLock.jointPosition)}]");
                DestroyImmediate(root.gameObject);
            }

            // =========================================================================
            // PART 3: LIVE HIERARCHY REPARENTING AFTER Physics.Simulate()
            // =========================================================================
            {
                Physics.gravity = new Vector3(0f, -9.81f, 0f);

                // 3a. Detaching a subtree (B -> C) to a new root via SetParent(null, true)
                var rootA = MakeLink("RepRootA", new Vector3(60f, 30f, 0f));
                rootA.immovable = true;
                var sibA = MakeLink("RepSibA", new Vector3(-3f, 0f, 0f), rootA.transform);
                sibA.jointType = ArticulationJointType.PrismaticJoint;
                sibA.linearLockX = ArticulationDofLock.LockedMotion;
                sibA.linearLockY = ArticulationDofLock.FreeMotion;
                sibA.linearLockZ = ArticulationDofLock.LockedMotion;
                sibA.anchorRotation = Quaternion.identity;

                var subB = MakeLink("RepSubB", new Vector3(3f, 0f, 0f), rootA.transform);
                subB.jointType = ArticulationJointType.RevoluteJoint;
                subB.anchorRotation = Quaternion.identity;
                var subC = MakeLink("RepSubC", new Vector3(0f, -2f, 0f), subB.transform);
                subC.jointType = ArticulationJointType.PrismaticJoint;
                subC.linearLockX = ArticulationDofLock.FreeMotion;
                subC.linearLockY = ArticulationDofLock.LockedMotion;
                subC.linearLockZ = ArticulationDofLock.LockedMotion;
                subC.anchorRotation = Quaternion.identity;

                Step(6);
                Row(file, "reparent/detach-before-sib-vel", Vec3(sibA.linearVelocity));
                Row(file, "reparent/detach-before-sib-jp-jv", $"[{Space(sibA.jointPosition)},{Space(sibA.jointVelocity)}]");
                Row(file, "reparent/detach-before-snaps", $"[{Snapshot(rootA)},{Snapshot(sibA)},{Snapshot(subB)},{Snapshot(subC)}]");

                subB.transform.SetParent(null, true);
                Row(file, "reparent/detach-after-snaps", $"[{Snapshot(rootA)},{Snapshot(sibA)},{Snapshot(subB)},{Snapshot(subC)}]");
                Row(file, "reparent/detach-after-sib-vel", Vec3(sibA.linearVelocity));
                Row(file, "reparent/detach-after-sib-jp-jv", $"[{Space(sibA.jointPosition)},{Space(sibA.jointVelocity)}]");
                Row(file, "reparent/detach-after-subB-vel", Vec3(subB.linearVelocity));
                Vector3 subBPos0 = subB.transform.position;
                Step(6);
                Row(file, "reparent/detach-post-subB-fall", F(subB.transform.position.y - subBPos0.y));
                Row(file, "reparent/detach-post-sib-jp", Space(sibA.jointPosition));

                // 3b. Attaching standalone root/subtree (B -> C) under another stepped articulation root2 and child2
                var root2 = MakeLink("RepRoot2", new Vector3(80f, 30f, 0f));
                root2.immovable = true;
                var child2 = MakeLink("RepChild2", new Vector3(-3f, 0f, 0f), root2.transform);
                child2.jointType = ArticulationJointType.PrismaticJoint;
                child2.linearLockX = ArticulationDofLock.LockedMotion;
                child2.linearLockY = ArticulationDofLock.FreeMotion;
                child2.linearLockZ = ArticulationDofLock.LockedMotion;
                child2.anchorRotation = Quaternion.identity;
                Step(5);
                Vector3 c2VelBefore = child2.linearVelocity;

                subB.transform.SetParent(root2.transform, true);
                Row(file, "reparent/attach-root-snaps", $"[{Snapshot(root2)},{Snapshot(child2)},{Snapshot(subB)},{Snapshot(subC)}]");
                Row(file, "reparent/attach-root-c2-vel", $"[{Vec3(c2VelBefore)},{Vec3(child2.linearVelocity)}]");
                Row(file, "reparent/attach-root-subB-panchor", Vec3(subB.parentAnchorPosition));
                var grav2 = new List<float>();
                int g2c = root2.GetJointGravityForces(grav2);
                Row(file, "reparent/attach-root-grav", $"[{g2c},{Floats(grav2)}]");
                Step(5);
                Row(file, "reparent/attach-root-post-jp", Space(subB.jointPosition));

                // 3c. Moving link C between parents within the SAME articulation tree (subB -> child2)
                //     Test both matchAnchors = true and matchAnchors = false controls!
                subC.matchAnchors = true;
                subC.transform.SetParent(child2.transform, true);
                Row(file, "reparent/same-tree-snaps", $"[{Snapshot(root2)},{Snapshot(child2)},{Snapshot(subB)},{Snapshot(subC)}]");
                Row(file, "reparent/same-tree-match-true-panchor", Vec3(subC.parentAnchorPosition));
                Step(4);
                Vector3 cPosAfterMatchTrue = subC.transform.position;

                // Control: matchAnchors = false preserves explicit parentAnchorPosition
                subC.matchAnchors = false;
                subC.parentAnchorPosition = new Vector3(0f, -1.5f, 0f);
                subC.transform.SetParent(subB.transform, true);
                Row(file, "reparent/same-tree-match-false-panchor", Vec3(subC.parentAnchorPosition));
                Step(4);
                Row(file, "reparent/same-tree-post-pos", $"[{Vec3(cPosAfterMatchTrue)},{Vec3(subC.transform.position - subB.transform.position)}]");

                // 3d. Moving a link between TWO DIFFERENT stepped articulation trees (subB from root2 -> rootA)
                subB.transform.SetParent(rootA.transform, true);
                Row(file, "reparent/cross-tree-rootA-snaps", $"[{Snapshot(rootA)},{Snapshot(sibA)},{Snapshot(subB)},{Snapshot(subC)}]");
                Row(file, "reparent/cross-tree-root2-snaps", $"[{Snapshot(root2)},{Snapshot(child2)}]");
                Step(4);
                Row(file, "reparent/cross-tree-post-jps", $"[{Space(sibA.jointPosition)},{Space(child2.jointPosition)}]");

                DestroyImmediate(rootA.gameObject);
                DestroyImmediate(root2.gameObject);
            }

            // =========================================================================
            // PART 4: RUNTIME AddComponent / DestroyImmediate / Destroy / enabled / SetActive
            // =========================================================================
            {
                Physics.gravity = new Vector3(0f, -9.81f, 0f);

                // 4a. Insert intermediate ArticulationBody via AddComponent on a plain GO between stepped Root and Child!
                var root = MakeLink("DynRoot", new Vector3(110f, 30f, 0f));
                root.immovable = true;
                var plainMid = new GameObject("DynPlainMid");
                plainMid.transform.SetParent(root.transform, false);
                plainMid.transform.localPosition = new Vector3(2f, 0f, 0f);
                plainMid.AddComponent<BoxCollider>().size = Vector3.one * 0.5f;
                var leaf = MakeLink("DynLeaf", new Vector3(2f, 0f, 0f), plainMid.transform);
                leaf.jointType = ArticulationJointType.RevoluteJoint;
                leaf.anchorRotation = Quaternion.identity;

                Step(5);
                Row(file, "dyn/0-before-insert", $"[{Snapshot(root)},{Snapshot(leaf)}]");
                Row(file, "dyn/0-leaf-panchor", Vec3(leaf.parentAnchorPosition));

                var midAb = plainMid.AddComponent<ArticulationBody>();
                midAb.jointType = ArticulationJointType.PrismaticJoint;
                midAb.linearLockX = ArticulationDofLock.LockedMotion;
                midAb.linearLockY = ArticulationDofLock.FreeMotion;
                midAb.linearLockZ = ArticulationDofLock.LockedMotion;
                midAb.anchorRotation = Quaternion.identity;
                midAb.linearDamping = 0f;
                midAb.jointFriction = 0f;
                Row(file, "dyn/1-after-insert", $"[{Snapshot(root)},{Snapshot(midAb)},{Snapshot(leaf)}]");
                Row(file, "dyn/1-leaf-panchor", Vec3(leaf.parentAnchorPosition));
                Step(5);
                Row(file, "dyn/1-post-jps", $"[{Space(midAb.jointPosition)},{Space(leaf.jointPosition)}]");

                // 4b. Disable middle ArticulationBody -> check disabled properties (index == -1, dofCount == 0) & leaf re-links to root
                midAb.enabled = false;
                Row(file, "dyn/2-mid-disabled", $"[{Snapshot(root)},{Snapshot(midAb)},{Snapshot(leaf)}]");
                Step(4);
                Row(file, "dyn/2-mid-disabled-post-jp", Space(leaf.jointPosition));

                // Re-enable middle ArticulationBody -> re-inserts!
                midAb.enabled = true;
                Row(file, "dyn/3-mid-reenabled", $"[{Snapshot(root)},{Snapshot(midAb)},{Snapshot(leaf)}]");
                Step(4);

                // 4c. DestroyImmediate on middle ArticulationBody component (keeps GO) -> leaf re-links to root
                DestroyImmediate(midAb);
                Row(file, "dyn/4-mid-destroyed", $"[{Snapshot(root)},{Snapshot(leaf)}]");
                Step(4);

                // 4d. SetActive(false) / SetActive(true) on intermediate plain GO -> disables/re-enables leaf
                plainMid.SetActive(false);
                Row(file, "dyn/5-plain-inactive", $"[{Snapshot(root)},{Snapshot(leaf)}]");
                Step(3);
                plainMid.SetActive(true);
                Row(file, "dyn/6-plain-active", $"[{Snapshot(root)},{Snapshot(leaf)}]");
                Step(3);

                // 4e. DestroyImmediate on Root ArticulationBody -> leaf becomes its own movable root!
                DestroyImmediate(root);
                Row(file, "dyn/7-root-destroyed", Snapshot(leaf));
                float leafY0 = leaf.transform.position.y;
                Step(6);
                Row(file, "dyn/7-leaf-now-root-fall", F(leaf.transform.position.y - leafY0));

                DestroyImmediate(plainMid.transform.parent.gameObject);
            }

            // 4f. Deferred Destroy() of a leaf ArticulationBody across a frame boundary
            {
                Physics.gravity = new Vector3(0f, -9.81f, 0f);
                var defRoot = MakeLink("DefDestroyRoot", new Vector3(140f, 30f, 0f));
                defRoot.immovable = true;
                var defLeaf = MakeLink("DefDestroyLeaf", new Vector3(2f, 0f, 0f), defRoot.transform);
                defLeaf.jointType = ArticulationJointType.RevoluteJoint;
                Step(3);

                Destroy(defLeaf);
                Row(file, "dyn/8-destroy-same-frame", $"[{Snapshot(defRoot)},{Snapshot(defLeaf)}]");
                yield return null;
                Row(file, "dyn/8-destroy-next-frame", Snapshot(defRoot));
                DestroyImmediate(defRoot.gameObject);
            }

            Row(file, "complete", "true");
        }
        EditorApplication.Exit(0);
    }
}

using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using UnityEditor;
using UnityEngine;

public sealed class ArticulationDrivesProbe : MonoBehaviour
{
    const float Dt = 0.02f;
    static string Output => Environment.GetEnvironmentVariable("ARTICULATION_DRIVES_OUT");
    static string F(float value) => value.ToString("R", CultureInfo.InvariantCulture);
    static string B(bool value) => value ? "true" : "false";
    static string S(string value) => "\"" + (value ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r") + "\"";

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (!string.IsNullOrEmpty(Output))
            new GameObject(nameof(ArticulationDrivesProbe)).AddComponent<ArticulationDrivesProbe>();
    }

    static void Row(TextWriter file, string key, string value) =>
        file.WriteLine("{\"k\":\"" + key + "\",\"v\":" + value + "}");

    static string Vec3(Vector3 v) => $"[{F(v.x)},{F(v.y)},{F(v.z)}]";

    static string Space(ArticulationReducedSpace s)
    {
        var parts = new List<string> { s.dofCount.ToString(CultureInfo.InvariantCulture) };
        for (int i = 0; i < s.dofCount; i++) parts.Add(F(s[i]));
        return "[" + string.Join(",", parts) + "]";
    }

    static ArticulationBody Body(string name, Vector3 position, Transform parent = null)
    {
        var go = new GameObject(name);
        go.transform.SetParent(parent, false);
        go.transform.localPosition = position;
        go.AddComponent<BoxCollider>();
        return go.AddComponent<ArticulationBody>();
    }

    static void Step(int count)
    {
        for (int i = 0; i < count; i++) Physics.Simulate(Dt);
    }

    static string DriveVec(ArticulationDrive d) =>
        $"[{F(d.lowerLimit)},{F(d.upperLimit)},{F(d.stiffness)},{F(d.damping)},{F(d.forceLimit)},{F(d.target)},{F(d.targetVelocity)},{(int)d.driveType}]";

    void Start()
    {
        Directory.CreateDirectory(Output);
        using (var file = File.CreateText(Path.Combine(Output, "values.jsonl")))
        {
            Physics.simulationMode = SimulationMode.Script;
            Physics.gravity = new Vector3(0f, -9.81f, 0f);

            // 1. Defaults, validation (non-finite rejection & lower > upper clamp), and maxJointVelocity
            var defRoot = Body("DefRoot", new Vector3(0f, 30f, 0f));
            defRoot.immovable = true;
            var defChild = Body("DefChild", Vector3.right * 2f, defRoot.transform);
            defChild.jointType = ArticulationJointType.RevoluteJoint;
            Row(file, "defaults/root-xdrive", DriveVec(defRoot.xDrive));
            Row(file, "defaults/root-maxvel", F(defRoot.maxJointVelocity));
            Row(file, "defaults/child-maxvel", F(defChild.maxJointVelocity));

            var logs = new List<string>();
            Application.LogCallback capture = (cond, _, type) =>
            {
                if (type == LogType.Error || type == LogType.Exception) logs.Add(cond);
            };
            Application.logMessageReceived += capture;
            try
            {
                var dValid = new ArticulationDrive
                {
                    lowerLimit = 30f,
                    upperLimit = 10f, // lower > upper must clamp lower to 10
                    stiffness = 25f,
                    damping = 4f,
                    forceLimit = 50f,
                    target = 5f,
                    targetVelocity = 2f,
                    driveType = ArticulationDriveType.Force,
                };
                defChild.xDrive = dValid;
                Row(file, "validate/clamped-xdrive", DriveVec(defChild.xDrive));

                var dNan = dValid;
                dNan.target = float.NaN;
                defChild.xDrive = dNan;
                defChild.SetDriveTarget(ArticulationDriveAxis.X, float.PositiveInfinity);
                defChild.SetDriveTargetVelocity(ArticulationDriveAxis.X, float.NegativeInfinity);
                defChild.SetDriveStiffness(ArticulationDriveAxis.X, float.NaN);
                defChild.SetDriveDamping(ArticulationDriveAxis.X, float.NaN);
                defChild.SetDriveForceLimit(ArticulationDriveAxis.X, float.NaN);
                defChild.SetDriveLimits(ArticulationDriveAxis.X, 20f, -5f);
                Row(file, "validate/after-invalid-and-limits", DriveVec(defChild.xDrive));
                Row(file, "validate/error-count", logs.Count.ToString(CultureInfo.InvariantCulture));
                Row(file, "validate/error-message", S(logs.Count > 0 ? logs[0] : ""));
                Row(file, "validate/error-message-prop", S(logs.Count > 1 ? logs[1] : ""));

                int beforeLim = logs.Count;
                defChild.SetDriveLimits(ArticulationDriveAxis.X, float.NaN, 10f);
                Row(file, "validate/error-message-limits", S(logs.Count > beforeLim ? logs[beforeLim] : ""));

                // Small delta limits controls (bracket threshold & absolute-vs-relative) + sibling SetDrive* mutators
                defChild.SetDriveLimits(ArticulationDriveAxis.Y, 0f, 5e-7f);
                Row(file, "validate/small-limits-y", $"[{F(defChild.yDrive.lowerLimit)},{F(defChild.yDrive.upperLimit)}]");
                defChild.SetDriveLimits(ArticulationDriveAxis.Y, 0f, 2e-6f);
                Row(file, "validate/small-limits-2e6", $"[{F(defChild.yDrive.lowerLimit)},{F(defChild.yDrive.upperLimit)}]");
                defChild.SetDriveLimits(ArticulationDriveAxis.Y, 100f, 100f);
                defChild.SetDriveLimits(ArticulationDriveAxis.Y, 100f, 100.00005f);
                Row(file, "validate/small-limits-large-mag", $"[{F(defChild.yDrive.lowerLimit)},{F(defChild.yDrive.upperLimit)}]");

                defChild.SetDriveTarget(ArticulationDriveAxis.Y, 5e-7f);
                defChild.SetDriveTargetVelocity(ArticulationDriveAxis.Y, 5e-7f);
                defChild.SetDriveStiffness(ArticulationDriveAxis.Y, 5e-7f);
                defChild.SetDriveDamping(ArticulationDriveAxis.Y, 5e-7f);
                defChild.SetDriveForceLimit(ArticulationDriveAxis.Y, 0f);
                defChild.SetDriveForceLimit(ArticulationDriveAxis.Y, 5e-7f);
                var sy = defChild.yDrive;
                Row(file, "validate/small-siblings-y", $"[{F(sy.target)},{F(sy.targetVelocity)},{F(sy.stiffness)},{F(sy.damping)},{F(sy.forceLimit)}]");
            }
            finally { Application.logMessageReceived -= capture; }

            // Inactive child maxJointVelocity before and after activation
            var inactGo = new GameObject("InactiveChild");
            inactGo.SetActive(false);
            inactGo.transform.SetParent(defRoot.transform, false);
            var inactChild = inactGo.AddComponent<ArticulationBody>();
            inactChild.jointType = ArticulationJointType.RevoluteJoint;
            Row(file, "defaults/inactive-child-maxvel", F(inactChild.maxJointVelocity));
            inactGo.SetActive(true);
            Row(file, "defaults/reactivated-child-maxvel", F(inactChild.maxJointVelocity));
            defRoot.gameObject.SetActive(false);

            // 2. Revolute joint limits stopping gravity swing (anchor at parent pivot so gravity exerts torque)
            var revLimRoot = Body("RevLimRoot", new Vector3(10f, 30f, 0f));
            revLimRoot.immovable = true;
            var revLim = Body("RevLim", Vector3.right * 2f, revLimRoot.transform);
            revLim.jointType = ArticulationJointType.RevoluteJoint;
            revLim.anchorPosition = new Vector3(-2f, 0f, 0f);
            revLim.anchorRotation = Quaternion.Euler(0f, 90f, 0f);
            revLim.twistLock = ArticulationDofLock.LimitedMotion;
            revLim.SetDriveLimits(ArticulationDriveAxis.X, -30f, 45f);
            Step(40);
            Row(file, "revolute/limit-pos", Vec3(revLim.transform.position - revLimRoot.transform.position));
            Row(file, "revolute/limit-jpos", Space(revLim.jointPosition));
            Row(file, "revolute/limit-jvel", Space(revLim.jointVelocity));
            revLimRoot.gameObject.SetActive(false);

            // 3. Revolute Force drive (uncapped vs low forceLimit control)
            for (int c = 0; c < 2; c++)
            {
                var r = Body("RevForceRoot" + c, new Vector3(20f + c * 6f, 30f, 0f));
                r.immovable = true;
                var link = Body("RevForce" + c, Vector3.right * 2f, r.transform);
                link.useGravity = false;
                link.jointType = ArticulationJointType.RevoluteJoint;
                link.anchorRotation = Quaternion.Euler(0f, 90f, 0f);
                link.twistLock = ArticulationDofLock.FreeMotion;
                link.xDrive = new ArticulationDrive
                {
                    stiffness = 60f,
                    damping = 6f,
                    forceLimit = c == 0 ? 500f : 1.5f,
                    target = 60f,
                    driveType = ArticulationDriveType.Force,
                };
                Step(20);
                string tag = c == 0 ? "uncapped" : "capped";
                Row(file, "revolute/force-" + tag + "-jpos", Space(link.jointPosition));
                Row(file, "revolute/force-" + tag + "-jvel", Space(link.jointVelocity));
                r.gameObject.SetActive(false);
            }

            // 4. Revolute Acceleration drive (mass=1 vs mass=4 control)
            for (int c = 0; c < 2; c++)
            {
                var r = Body("RevAccelRoot" + c, new Vector3(35f + c * 6f, 30f, 0f));
                r.immovable = true;
                var link = Body("RevAccel" + c, Vector3.right * 2f, r.transform);
                link.useGravity = false;
                link.mass = c == 0 ? 1f : 4f;
                link.jointType = ArticulationJointType.RevoluteJoint;
                link.anchorRotation = Quaternion.Euler(0f, 90f, 0f);
                link.twistLock = ArticulationDofLock.FreeMotion;
                link.xDrive = new ArticulationDrive
                {
                    stiffness = 50f,
                    damping = 5f,
                    forceLimit = 500f,
                    target = 45f,
                    driveType = ArticulationDriveType.Acceleration,
                };
                Step(15);
                string tag = c == 0 ? "mass1" : "mass4";
                Row(file, "revolute/accel-" + tag + "-jpos", Space(link.jointPosition));
                r.gameObject.SetActive(false);
            }

            // 5. Revolute Target & Velocity drives + live SetDrive* updates + maxJointVelocity clamp
            var revTvRoot = Body("RevTvRoot", new Vector3(50f, 30f, 0f));
            revTvRoot.immovable = true;
            var revTarget = Body("RevTarget", Vector3.right * 2f, revTvRoot.transform);
            revTarget.useGravity = false;
            revTarget.jointType = ArticulationJointType.RevoluteJoint;
            revTarget.anchorRotation = Quaternion.Euler(0f, 90f, 0f);
            revTarget.twistLock = ArticulationDofLock.LimitedMotion;
            revTarget.xDrive = new ArticulationDrive
            {
                lowerLimit = -90f,
                upperLimit = 90f,
                forceLimit = 200f,
                target = 45f,
                driveType = ArticulationDriveType.Target,
            };
            Step(10);
            Row(file, "revolute/target-step10", Space(revTarget.jointPosition));
            revTarget.SetDriveTarget(ArticulationDriveAxis.X, -30f);
            Step(10);
            Row(file, "revolute/target-live-step20", Space(revTarget.jointPosition));
            revTvRoot.gameObject.SetActive(false);

            for (int c = 0; c < 2; c++)
            {
                var r = Body("RevVelRoot" + c, new Vector3(60f + c * 6f, 30f, 0f));
                r.immovable = true;
                var link = Body("RevVel" + c, Vector3.right * 2f, r.transform);
                link.useGravity = false;
                link.jointType = ArticulationJointType.RevoluteJoint;
                link.anchorRotation = Quaternion.Euler(0f, 90f, 0f);
                link.twistLock = ArticulationDofLock.FreeMotion;
                link.xDrive = new ArticulationDrive
                {
                    forceLimit = 200f,
                    targetVelocity = 120f,
                    driveType = ArticulationDriveType.Velocity,
                };
                if (c == 1) link.maxJointVelocity = 0.5f;
                Step(15);
                string tag = c == 0 ? "free" : "clamped";
                Row(file, "revolute/vel-" + tag + "-maxvel", F(link.maxJointVelocity));
                Row(file, "revolute/vel-" + tag + "-jpos", Space(link.jointPosition));
                Row(file, "revolute/vel-" + tag + "-jvel", Space(link.jointVelocity));
                r.gameObject.SetActive(false);
            }

            // 5b. maxJointVelocity clamping a Force-driven revolute swing
            for (int c = 0; c < 2; c++)
            {
                var r = Body("RevMaxVelRoot" + c, new Vector3(68f + c * 3f, 30f, 0f));
                r.immovable = true;
                var link = Body("RevMaxVel" + c, Vector3.right * 2f, r.transform);
                link.useGravity = false;
                link.jointType = ArticulationJointType.RevoluteJoint;
                link.anchorRotation = Quaternion.Euler(0f, 90f, 0f);
                link.twistLock = ArticulationDofLock.FreeMotion;
                link.xDrive = new ArticulationDrive
                {
                    stiffness = 200f,
                    damping = 0f,
                    forceLimit = 500f,
                    target = 90f,
                    driveType = ArticulationDriveType.Force,
                };
                if (c == 1) link.maxJointVelocity = 0.5f;
                Step(10);
                string tag = c == 0 ? "default" : "clamped";
                Row(file, "revolute/maxvel-" + tag + "-jpos", Space(link.jointPosition));
                Row(file, "revolute/maxvel-" + tag + "-jvel", Space(link.jointVelocity));
                r.gameObject.SetActive(false);
            }

            // 6. Prismatic X (Force target + Velocity sign), Y (yDrive), Z (zDrive)
            var priXRoot = Body("PriXRoot", new Vector3(75f, 30f, 0f));
            priXRoot.immovable = true;
            var priX = Body("PriX", Vector3.zero, priXRoot.transform);
            priX.useGravity = false;
            priX.jointType = ArticulationJointType.PrismaticJoint;
            priX.anchorRotation = Quaternion.identity;
            priX.linearLockX = ArticulationDofLock.LimitedMotion;
            priX.linearLockY = ArticulationDofLock.LockedMotion;
            priX.linearLockZ = ArticulationDofLock.LockedMotion;
            priX.xDrive = new ArticulationDrive
            {
                lowerLimit = -0.25f,
                upperLimit = 0.6f,
                stiffness = 120f,
                damping = 10f,
                forceLimit = 200f,
                target = 0.45f,
                driveType = ArticulationDriveType.Force,
            };
            Step(25);
            Row(file, "prismatic/x-force-pos", Vec3(priX.transform.position - priXRoot.transform.position));
            Row(file, "prismatic/x-force-jpos", Space(priX.jointPosition));

            // Switch to Velocity drive to verify Prismatic targetVelocity sign
            priX.xDrive = new ArticulationDrive
            {
                lowerLimit = -2f,
                upperLimit = 2f,
                forceLimit = 200f,
                targetVelocity = 1.5f,
                driveType = ArticulationDriveType.Velocity,
            };
            Step(15);
            Row(file, "prismatic/x-vel-pos", Vec3(priX.transform.position - priXRoot.transform.position));
            Row(file, "prismatic/x-vel-jpos", Space(priX.jointPosition));
            Row(file, "prismatic/x-vel-jvel", Space(priX.jointVelocity));
            priXRoot.gameObject.SetActive(false);

            var priYRoot = Body("PriYRoot", new Vector3(82f, 30f, 0f));
            priYRoot.immovable = true;
            var priY = Body("PriY", Vector3.zero, priYRoot.transform);
            priY.useGravity = false;
            priY.jointType = ArticulationJointType.PrismaticJoint;
            priY.anchorRotation = Quaternion.identity;
            priY.linearLockX = ArticulationDofLock.LockedMotion;
            priY.linearLockY = ArticulationDofLock.LimitedMotion;
            priY.linearLockZ = ArticulationDofLock.LockedMotion;
            priY.yDrive = new ArticulationDrive
            {
                lowerLimit = -0.5f,
                upperLimit = 0.5f,
                stiffness = 100f,
                damping = 10f,
                forceLimit = 200f,
                target = 0.3f,
                driveType = ArticulationDriveType.Force,
            };
            Step(25);
            Row(file, "prismatic/y-force-pos", Vec3(priY.transform.position - priYRoot.transform.position));
            Row(file, "prismatic/y-force-jpos", Space(priY.jointPosition));
            priYRoot.gameObject.SetActive(false);

            var priZRoot = Body("PriZRoot", new Vector3(88f, 30f, 0f));
            priZRoot.immovable = true;
            var priZ = Body("PriZ", Vector3.zero, priZRoot.transform);
            priZ.useGravity = false;
            priZ.jointType = ArticulationJointType.PrismaticJoint;
            priZ.anchorRotation = Quaternion.identity;
            priZ.linearLockX = ArticulationDofLock.LockedMotion;
            priZ.linearLockY = ArticulationDofLock.LockedMotion;
            priZ.linearLockZ = ArticulationDofLock.LimitedMotion;
            priZ.zDrive = new ArticulationDrive
            {
                lowerLimit = -0.5f,
                upperLimit = 0.5f,
                stiffness = 100f,
                damping = 10f,
                forceLimit = 200f,
                target = -0.2f,
                driveType = ArticulationDriveType.Force,
            };
            Step(25);
            Row(file, "prismatic/z-force-pos", Vec3(priZ.transform.position - priZRoot.transform.position));
            Row(file, "prismatic/z-force-jpos", Space(priZ.jointPosition));
            priZRoot.gameObject.SetActive(false);

            // 7. Spherical 3-DOF drives & limits + reduced-space readouts
            var sphRoot = Body("SphRoot", new Vector3(95f, 30f, 0f));
            sphRoot.immovable = true;
            var sph = Body("Sph", Vector3.right * 2f, sphRoot.transform);
            sph.useGravity = false;
            sph.jointType = ArticulationJointType.SphericalJoint;
            sph.anchorRotation = Quaternion.identity;
            sph.twistLock = ArticulationDofLock.LimitedMotion;
            sph.swingYLock = ArticulationDofLock.LimitedMotion;
            sph.swingZLock = ArticulationDofLock.FreeMotion;
            sph.xDrive = new ArticulationDrive { lowerLimit = -40f, upperLimit = 40f, stiffness = 80f, damping = 8f, forceLimit = 200f, target = 20f, driveType = ArticulationDriveType.Force };
            sph.yDrive = new ArticulationDrive { lowerLimit = -30f, upperLimit = 30f, stiffness = 80f, damping = 8f, forceLimit = 200f, target = -15f, driveType = ArticulationDriveType.Force };
            sph.zDrive = new ArticulationDrive { stiffness = 80f, damping = 8f, forceLimit = 200f, target = 25f, driveType = ArticulationDriveType.Force };
            Step(25);
            Row(file, "spherical/jpos", Space(sph.jointPosition));
            Row(file, "spherical/jvel", Space(sph.jointVelocity));
            Row(file, "spherical/jacc", Space(sph.jointAcceleration));
            sphRoot.gameObject.SetActive(false);

            // 8. Multi-link chain: setting jointPosition, jointVelocity, and jointForce on link 1 preserves link 2
            var chainRoot = Body("ChainRoot", new Vector3(105f, 30f, 0f));
            chainRoot.immovable = true;
            var link1 = Body("ChainLink1", Vector3.right * 2f, chainRoot.transform);
            link1.useGravity = false;
            link1.jointType = ArticulationJointType.RevoluteJoint;
            link1.anchorRotation = Quaternion.Euler(0f, 90f, 0f);
            link1.twistLock = ArticulationDofLock.FreeMotion;
            var link2 = Body("ChainLink2", Vector3.right * 2f, link1.transform);
            link2.useGravity = false;
            link2.jointType = ArticulationJointType.RevoluteJoint;
            link2.anchorRotation = Quaternion.Euler(0f, 90f, 0f);
            link2.twistLock = ArticulationDofLock.FreeMotion;
            Step(1);
            link1.jointPosition = new ArticulationReducedSpace(0.5f);
            link2.jointPosition = new ArticulationReducedSpace(-0.25f);
            Row(file, "chain/set-jpos-l1", Space(link1.jointPosition));
            Row(file, "chain/set-jpos-l2", Space(link2.jointPosition));
            link1.jointVelocity = new ArticulationReducedSpace(1.2f);
            link2.jointForce = new ArticulationReducedSpace(3.0f);
            Step(5);
            Row(file, "chain/after-vel-force-l1-jpos", Space(link1.jointPosition));
            Row(file, "chain/after-vel-force-l2-jpos", Space(link2.jointPosition));
            Row(file, "chain/after-vel-force-l2-jvel", Space(link2.jointVelocity));

            // 9. Live maxJointVelocity read-after-write, negative write, and post-rebuild persistence
            var liveRoot = Body("LiveMaxVelRoot", new Vector3(115f, 30f, 0f));
            liveRoot.immovable = true;
            var liveChild = Body("LiveMaxVelChild", Vector3.right * 2f, liveRoot.transform);
            liveChild.useGravity = false;
            liveChild.jointType = ArticulationJointType.RevoluteJoint;
            Step(1);
            liveChild.maxJointVelocity = 5f;
            Row(file, "maxvel/live-read-after-set", F(liveChild.maxJointVelocity));
            liveChild.maxJointVelocity = -5f;
            Row(file, "maxvel/after-negative-set", F(liveChild.maxJointVelocity));
            Step(1);
            Row(file, "maxvel/after-negative-step", F(liveChild.maxJointVelocity));
            var liveSib = Body("LiveMaxVelSib", Vector3.left * 2f, liveRoot.transform);
            liveSib.jointType = ArticulationJointType.RevoluteJoint;
            Row(file, "maxvel/after-sibling-added", F(liveChild.maxJointVelocity));
            liveRoot.gameObject.SetActive(false);

            bool oobThrew = false;
            try { var _ = new ArticulationReducedSpace(1f)[1]; }
            catch (IndexOutOfRangeException) { oobThrew = true; }
            Row(file, "reducedspace/oob-indexoutofrange", B(oobThrew));
            Row(file, "complete", "true");
        }
        EditorApplication.Exit(0);
    }
}

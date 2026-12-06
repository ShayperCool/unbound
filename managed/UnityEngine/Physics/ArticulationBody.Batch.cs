using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using Unbound.Box3D;
using Unbound.Runtime;

namespace UnityEngine
{
    public partial class ArticulationBody
    {
        const int MovableRootDofs = 6;
        const string ObsoleteSetAccelerationsMessage =
            "Setting joint accelerations is not supported in forward kinematics. To have inverse dynamics take acceleration into account, use GetJointForcesForAcceleration instead";

        public ArticulationReducedSpace driveForce
        {
            get
            {
                if (!Compat.ArticulationPhysicsMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.ArticulationBody.driveForce");
                    return default;
                }
                return ReadJointDofs(B3.ArticulationCacheDriveForce);
            }
        }

        public int GetJointPositions(List<float> positions) =>
            ReadTreeCache(B3.ArticulationCachePosition, positions, "UnityEngine.ArticulationBody.GetJointPositions");

        public void SetJointPositions(List<float> positions) =>
            WriteTreeCache(B3.ArticulationCachePosition, positions, "UnityEngine.ArticulationBody.SetJointPositions");

        public int GetJointVelocities(List<float> velocities) =>
            ReadTreeCache(B3.ArticulationCacheVelocity, velocities, "UnityEngine.ArticulationBody.GetJointVelocities");

        public void SetJointVelocities(List<float> velocities) =>
            WriteTreeCache(B3.ArticulationCacheVelocity, velocities, "UnityEngine.ArticulationBody.SetJointVelocities");

        public int GetJointAccelerations(List<float> accelerations) =>
            ReadTreeCache(B3.ArticulationCacheAcceleration, accelerations, "UnityEngine.ArticulationBody.GetJointAccelerations");

        [Obsolete(ObsoleteSetAccelerationsMessage, true)]
        public unsafe void SetJointAccelerations(List<float> accelerations)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.SetJointAccelerations");
                return;
            }
            PhysicsWorld.FlushArticulation(this);
            if (m_Link == 0) return;
            int expected = B3.ua3_articulation_get_tree_cache(m_Link, B3.ArticulationCacheAcceleration, null, 0);
            if (expected < 0) return;
            int supplied = accelerations?.Count ?? 0;
            if (supplied != expected)
                LogCacheSizeMismatch(expected, supplied);
        }

        public int GetJointForces(List<float> forces) =>
            ReadTreeCache(B3.ArticulationCacheForce, forces, "UnityEngine.ArticulationBody.GetJointForces");

        public void SetJointForces(List<float> forces) =>
            WriteTreeCache(B3.ArticulationCacheForce, forces, "UnityEngine.ArticulationBody.SetJointForces");

        public int GetDriveForces(List<float> forces) =>
            ReadTreeCache(B3.ArticulationCacheDriveForce, forces, "UnityEngine.ArticulationBody.GetDriveForces");

        public int GetDriveTargets(List<float> targets) =>
            ReadDriveTargetData(targets, velocities: false, "UnityEngine.ArticulationBody.GetDriveTargets");

        public void SetDriveTargets(List<float> targets) =>
            WriteDriveTargetData(targets, velocities: false, "UnityEngine.ArticulationBody.SetDriveTargets");

        public int GetDriveTargetVelocities(List<float> targetVelocities) =>
            ReadDriveTargetData(targetVelocities, velocities: true, "UnityEngine.ArticulationBody.GetDriveTargetVelocities");

        public void SetDriveTargetVelocities(List<float> targetVelocities) =>
            WriteDriveTargetData(targetVelocities, velocities: true, "UnityEngine.ArticulationBody.SetDriveTargetVelocities");

        unsafe int ReadTreeCache(uint cacheFlag, List<float> target, string member)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented(member);
                return 0;
            }
            PhysicsWorld.FlushArticulation(this);
            if (m_Link == 0) return 0;
            int total = B3.ua3_articulation_get_tree_cache(m_Link, cacheFlag, null, 0);
            if (total < 0) return 0;
            if (target == null) return total;
            CollectionsMarshal.SetCount(target, total);
            if (total > 0)
            {
                fixed (float* ptr = CollectionsMarshal.AsSpan(target))
                    B3.ua3_articulation_get_tree_cache(m_Link, cacheFlag, ptr, total);
            }
            return total;
        }

        unsafe void WriteTreeCache(uint cacheFlag, List<float> values, string member)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented(member);
                return;
            }
            PhysicsWorld.FlushArticulation(this);
            if (m_Link == 0) return;
            int supplied = values?.Count ?? 0;
            int status;
            int expected;
            if (values != null && supplied > 0)
            {
                fixed (float* ptr = CollectionsMarshal.AsSpan(values))
                    status = B3.ua3_articulation_set_tree_cache(m_Link, cacheFlag, ptr, supplied, out expected);
            }
            else
            {
                status = B3.ua3_articulation_set_tree_cache(m_Link, cacheFlag, null, supplied, out expected);
            }
            if (status == 0)
                LogCacheSizeMismatch(expected, supplied);
        }

        int ReadDriveTargetData(List<float> target, bool velocities, string member)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented(member);
                return 0;
            }
            PhysicsWorld.FlushArticulation(this);
            if (m_Link == 0 || m_Tree == null) return 0;
            var members = m_Tree.Members;
            if (members.Count == 0) return 0;

            bool fixedBase = members[0].immovable;
            int count = fixedBase ? 0 : MovableRootDofs;
            if (target != null && !fixedBase)
            {
                CollectionsMarshal.SetCount(target, MovableRootDofs);
                CollectionsMarshal.AsSpan(target).Clear();
            }

            for (int i = 1; i < members.Count; i++)
            {
                var body = members[i];
                switch ((ArticulationJointType)body.m_Settings.JointType)
                {
                    case ArticulationJointType.RevoluteJoint:
                        if ((body.ActiveAxes() & 3u) != 0)
                        {
                            target?.Add(DegreesToRadians(ReadDriveField(body.m_XDrive, velocities)));
                            count++;
                        }
                        break;

                    case ArticulationJointType.PrismaticJoint:
                    {
                        uint prisAxes = body.ActiveAxes();
                        if (((prisAxes >> 6) & 3u) != 0)
                        {
                            target?.Add(ReadDriveField(body.m_XDrive, velocities));
                            count++;
                        }
                        else if (((prisAxes >> 8) & 3u) != 0)
                        {
                            target?.Add(ReadDriveField(body.m_YDrive, velocities));
                            count++;
                        }
                        else if (((prisAxes >> 10) & 3u) != 0)
                        {
                            target?.Add(ReadDriveField(body.m_ZDrive, velocities));
                            count++;
                        }
                        break;
                    }

                    case ArticulationJointType.SphericalJoint:
                        int dofs = body.CountDofs();
                        if (dofs == 3)
                        {
                            if (target != null)
                            {
                                target.Add(DegreesToRadians(ReadDriveField(body.m_XDrive, velocities)));
                                target.Add(DegreesToRadians(ReadDriveField(body.m_YDrive, velocities)));
                                target.Add(DegreesToRadians(ReadDriveField(body.m_ZDrive, velocities)));
                            }
                            count += 3;
                        }
                        else if (dofs == 1)
                        {
                            if (body.twistLock != ArticulationDofLock.LockedMotion)
                                target?.Add(DegreesToRadians(ReadDriveField(body.m_XDrive, velocities)));
                            else if (body.swingYLock != ArticulationDofLock.LockedMotion)
                                target?.Add(DegreesToRadians(ReadDriveField(body.m_YDrive, velocities)));
                            else if (body.swingZLock != ArticulationDofLock.LockedMotion)
                                target?.Add(DegreesToRadians(ReadDriveField(body.m_ZDrive, velocities)));
                            count++;
                        }
                        break;
                }
            }
            return count;
        }

        void WriteDriveTargetData(List<float> values, bool velocities, string member)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented(member);
                return;
            }
            PhysicsWorld.FlushArticulation(this);
            if (m_Link == 0 || m_Tree == null) return;
            var members = m_Tree.Members;
            if (members.Count == 0) return;

            bool fixedBase = members[0].immovable;
            int expected = fixedBase ? 0 : MovableRootDofs;
            for (int i = 1; i < members.Count; i++) expected += members[i].CountDofs();

            int supplied = values?.Count ?? 0;
            if (supplied != expected)
            {
                LogCacheSizeMismatch(expected, supplied);
                return;
            }
            if (values == null || expected == 0) return;

            int index = fixedBase ? 0 : MovableRootDofs;
            for (int i = 1; i < members.Count; i++)
            {
                var body = members[i];
                switch ((ArticulationJointType)body.m_Settings.JointType)
                {
                    case ArticulationJointType.RevoluteJoint:
                        if ((body.ActiveAxes() & 3u) != 0)
                            WriteAxisDrive(body, ArticulationDriveAxis.X, RadiansToDegrees(values[index++]), velocities);
                        break;

                    case ArticulationJointType.PrismaticJoint:
                    {
                        uint prisAxes = body.ActiveAxes();
                        if (((prisAxes >> 6) & 3u) != 0)
                            WriteAxisDrive(body, ArticulationDriveAxis.X, values[index++], velocities);
                        else if (((prisAxes >> 8) & 3u) != 0)
                            WriteAxisDrive(body, ArticulationDriveAxis.Y, values[index++], velocities);
                        else if (((prisAxes >> 10) & 3u) != 0)
                            WriteAxisDrive(body, ArticulationDriveAxis.Z, values[index++], velocities);
                        break;
                    }

                    case ArticulationJointType.SphericalJoint:
                        int dofs = body.CountDofs();
                        if (dofs == 3)
                        {
                            WriteAxisDrive(body, ArticulationDriveAxis.X, RadiansToDegrees(values[index++]), velocities);
                            WriteAxisDrive(body, ArticulationDriveAxis.Y, RadiansToDegrees(values[index++]), velocities);
                            WriteAxisDrive(body, ArticulationDriveAxis.Z, RadiansToDegrees(values[index++]), velocities);
                        }
                        else if (dofs == 1)
                        {
                            if (body.twistLock != ArticulationDofLock.LockedMotion)
                                WriteAxisDrive(body, ArticulationDriveAxis.X, RadiansToDegrees(values[index++]), velocities);
                            else if (body.swingYLock != ArticulationDofLock.LockedMotion)
                                WriteAxisDrive(body, ArticulationDriveAxis.Y, RadiansToDegrees(values[index++]), velocities);
                            else if (body.swingZLock != ArticulationDofLock.LockedMotion)
                                WriteAxisDrive(body, ArticulationDriveAxis.Z, RadiansToDegrees(values[index++]), velocities);
                        }
                        break;
                }
            }
        }

        void LogCacheSizeMismatch(int expected, int supplied) =>
            Debug.LogError(
                $"Articulation cache size ({expected}) does not match supplied list size ({supplied}). Articulation cache size is calculated as a sum of all joints' degrees of freedom increased by 6 if the root body is not immovable",
                this);

        static float ReadDriveField(in ArticulationDrive drive, bool velocity) =>
            velocity ? drive.targetVelocity : drive.target;

        static void WriteAxisDrive(ArticulationBody body, ArticulationDriveAxis axis, float value, bool velocity)
        {
            ArticulationDrive d = axis switch
            {
                ArticulationDriveAxis.X => body.m_XDrive,
                ArticulationDriveAxis.Y => body.m_YDrive,
                _ => body.m_ZDrive,
            };
            if (velocity) d.targetVelocity = value;
            else d.target = value;
            switch (axis)
            {
                case ArticulationDriveAxis.X: body.xDrive = d; break;
                case ArticulationDriveAxis.Y: body.yDrive = d; break;
                default: body.zDrive = d; break;
            }
        }

        // Matches Unity 6000.0.71f1 float32 degree/radian conversion (tests/projects/jointprojection articulation-batch).
        static float DegreesToRadians(float degrees) => (degrees / 360f) * 2f * Mathf.PI;
        static float RadiansToDegrees(float radians) => (radians * 0.5f / Mathf.PI) * 360f;
    }
}

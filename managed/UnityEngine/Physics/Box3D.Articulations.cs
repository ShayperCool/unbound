using System.Runtime.InteropServices;
using UnityEngine;

namespace Unbound.Box3D
{
    internal static unsafe partial class B3
    {
        [StructLayout(LayoutKind.Sequential)]
        internal struct ArticulationDriveDef
        {
            internal float LowerLimit, UpperLimit, Stiffness, Damping, ForceLimit, Target, TargetVelocity;
            internal int DriveType;
        }

        [StructLayout(LayoutKind.Sequential)]
        internal struct ArticulationLinkDef
        {
            internal Vector3 Position;
            internal Quaternion Rotation;
            internal Vector3 ChildAnchorPosition;
            internal Quaternion ChildAnchorRotation;
            internal Vector3 ParentAnchorPosition;
            internal Quaternion ParentAnchorRotation;
            internal float Mass, LinearDamping, AngularDamping, JointFriction;
            internal int Parent, JointType, UseGravity;
            internal uint Motions;
            internal ArticulationDriveDef DriveX, DriveY, DriveZ;
            internal float MaxJointVelocity;
        }

        internal const uint ArticulationCacheVelocity = 1u << 0;
        internal const uint ArticulationCacheAcceleration = 1u << 1;
        internal const uint ArticulationCachePosition = 1u << 2;
        internal const uint ArticulationCacheForce = 1u << 3;

        [LibraryImport(Library)]
        internal static partial ulong ua3_articulation_create(uint world, ArticulationLinkDef* definitions,
            uint count, int fixedBase, uint positionIterations, uint velocityIterations, ulong* handles);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_destroy(uint world, ulong handle);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_link_mass(ulong handle, float mass);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_link_settings(ulong handle, float linearDamping,
            float angularDamping, float jointFriction, int useGravity, int positionIterations, int velocityIterations, int fixedBase);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_joint_frames(ulong handle, Vector3 parentPosition,
            Quaternion parentRotation, Vector3 childPosition, Quaternion childRotation);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_joint_drives(ulong handle, int jointType, uint motions,
            ArticulationDriveDef* drives, float maxJointVelocity);

        [LibraryImport(Library)]
        internal static partial float ua3_articulation_get_max_joint_velocity(ulong handle);

        [LibraryImport(Library)]
        internal static partial int ua3_articulation_get_joint_dofs(ulong handle, uint cacheFlag, float* outValues);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_set_joint_dofs(ulong handle, uint cacheFlag, float* values, int count);
    }
}

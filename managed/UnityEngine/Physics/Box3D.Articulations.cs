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
            internal float MaxLinearVelocity, MaxAngularVelocity, MaxDepenetrationVelocity;
            internal uint LimitOverrides;
            internal int CollisionDetectionMode;
        }

        internal const uint ArticulationCacheVelocity = 1u << 0;
        internal const uint ArticulationCacheAcceleration = 1u << 1;
        internal const uint ArticulationCachePosition = 1u << 2;
        internal const uint ArticulationCacheForce = 1u << 3;
        internal const uint ArticulationCacheDriveForce = 1u << 7;

        [LibraryImport(Library)]
        internal static partial ulong ua3_articulation_create(uint world, ArticulationLinkDef* definitions,
            uint count, int fixedBase, uint positionIterations, uint velocityIterations, float sleepThreshold, ulong* handles);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_destroy(uint world, ulong handle);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_set_mass(ulong handle, float mass);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_recompute_mass(ulong handle, float mass,
            int explicitCom, int explicitTensor, Vector3 centerOfMass, Vector3 inertiaTensor, Quaternion inertiaRotation);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_set_center_of_mass(ulong handle, Vector3 centerOfMass);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_set_inertia_tensor(ulong handle, Vector3 inertiaTensor);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_set_inertia_rotation(ulong handle, Quaternion inertiaRotation);

        [LibraryImport(Library)]
        internal static partial int ua3_articulation_get_mass_properties(ulong handle, out Vector3 centerOfMass,
            out Vector3 worldCenterOfMass, out Vector3 inertiaTensor, out Quaternion inertiaRotation);

        [LibraryImport(Library)]
        internal static partial int ua3_articulation_get_world_inertia_matrix(ulong handle, float* outMat3x3);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_link_settings(ulong handle, float linearDamping,
            float angularDamping, float jointFriction, int useGravity, int positionIterations, int velocityIterations, int fixedBase);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_joint_frames(ulong handle, Vector3 parentPosition,
            Quaternion parentRotation, Vector3 childPosition, Quaternion childRotation);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_joint_configure(ulong handle, int jointType, uint motions,
            ArticulationDriveDef* drives, float maxJointVelocity, float jointFriction);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_joint_drives(ulong handle, int jointType, uint motions,
            ArticulationDriveDef* drives, float maxJointVelocity);

        [LibraryImport(Library)]
        internal static partial float ua3_articulation_get_max_joint_velocity(ulong handle);

        [LibraryImport(Library)]
        internal static partial int ua3_articulation_get_joint_dofs(ulong handle, uint cacheFlag, float* outValues);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_set_joint_dofs(ulong handle, uint cacheFlag, float* values, int count);

        [LibraryImport(Library)]
        internal static partial int ua3_articulation_get_tree_cache(ulong handle, uint cacheFlag, float* outValues, int capacity);

        [LibraryImport(Library)]
        internal static partial int ua3_articulation_set_tree_cache(ulong handle, uint cacheFlag, float* values, int count, out int expectedSize);

        [LibraryImport(Library)]
        internal static partial Vector3 ua3_articulation_get_linear_velocity(ulong handle);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_set_linear_velocity(ulong handle, Vector3 velocity);

        [LibraryImport(Library)]
        internal static partial Vector3 ua3_articulation_get_angular_velocity(ulong handle);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_set_angular_velocity(ulong handle, Vector3 velocity);

        [LibraryImport(Library)]
        internal static partial Vector3 ua3_articulation_get_point_velocity(ulong handle, Vector3 point, int local);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_add_force(ulong handle, Vector3 force, int mode, int relative,
            int hasPosition, Vector3 position);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_add_torque(ulong handle, Vector3 torque, int mode, int relative);

        [LibraryImport(Library)]
        internal static partial Vector3 ua3_articulation_get_accumulated_force(ulong handle, float step);

        [LibraryImport(Library)]
        internal static partial Vector3 ua3_articulation_get_accumulated_torque(ulong handle, float step);

        [LibraryImport(Library)]
        internal static partial int ua3_articulation_get_dense_jacobian(ulong handle, out int rows, out int cols,
            float* outValues, int capacity);

        [LibraryImport(Library)]
        internal static partial int ua3_articulation_get_tree_inverse_dynamics(ulong handle, int mode, float step,
            float* outValues, int capacity);

        [LibraryImport(Library)]
        internal static partial Vector3 ua3_articulation_get_closest_point(ulong handle, Vector3 linkPos,
            Quaternion linkRot, Vector3 point);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_teleport_root(ulong handle, Vector3 position, Quaternion rotation);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_set_awake(ulong handle, int awake);

        [LibraryImport(Library)]
        internal static partial int ua3_articulation_is_sleeping(ulong handle);

        [LibraryImport(Library)]
        internal static partial int ua3_articulation_get_limits(ulong handle, out float maxLinear, out float maxAngular,
            out float maxDepenetration, out float sleepThreshold);

        [LibraryImport(Library)]
        internal static partial void ua3_articulation_set_limit(ulong handle, int kind, float value);
    }
}

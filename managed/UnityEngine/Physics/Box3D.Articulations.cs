using System.Runtime.InteropServices;
using UnityEngine;

namespace Unbound.Box3D
{
    internal static unsafe partial class B3
    {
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
        }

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
    }
}

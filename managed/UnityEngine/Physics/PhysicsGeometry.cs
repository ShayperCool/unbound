using System;
using System.Runtime.InteropServices;
using Unity.Collections.LowLevel.Unsafe;

namespace UnityEngine.LowLevelPhysics
{
    public partial interface IGeometry
    {
        GeometryType GeometryType { get; }
    }

    public enum GeometryType : int
    {
        Sphere = 0,
        Capsule = 2,
        Box = 3,
        ConvexMesh = 4,
        TriangleMesh = 5,
        Terrain = 6,
        Invalid = -1,
    }

    /// <summary>
    /// Low-level physics geometry structs and <see cref="GeometryHolder"/> container
    /// (Unity 6000.0 <c>Modules/Physics/ScriptBindings/PhysicsGeometry.bindings.cs</c>).
    /// Layout and conversion semantics match Unity 6000.0.71f1 (<c>tests/projects/defaultcontrols</c>
    /// <c>geom.*</c> and <c>tests/projects/defaultstate</c>).
    /// </summary>
    [StructLayout(LayoutKind.Sequential)]
    public partial struct BoxGeometry : IGeometry
    {
        Vector3 m_HalfExtents;

        public Vector3 HalfExtents
        {
            get => m_HalfExtents;
            set => m_HalfExtents = value;
        }

        public BoxGeometry(Vector3 halfExtents) => m_HalfExtents = halfExtents;

        public GeometryType GeometryType => GeometryType.Box;
    }

    [StructLayout(LayoutKind.Sequential)]
    public partial struct SphereGeometry : IGeometry
    {
        float m_Radius;

        public float Radius
        {
            get => m_Radius;
            set => m_Radius = value;
        }

        public SphereGeometry(float radius) => m_Radius = radius;

        public GeometryType GeometryType => GeometryType.Sphere;
    }

    [StructLayout(LayoutKind.Sequential)]
    public partial struct CapsuleGeometry : IGeometry
    {
        float m_Radius;
        float m_HalfLength;

        public float Radius
        {
            get => m_Radius;
            set => m_Radius = value;
        }

        public float HalfLength
        {
            get => m_HalfLength;
            set => m_HalfLength = value;
        }

        public CapsuleGeometry(float radius, float halfLength)
        {
            m_Radius = radius;
            m_HalfLength = halfLength;
        }

        public GeometryType GeometryType => GeometryType.Capsule;
    }

    [StructLayout(LayoutKind.Sequential)]
    public partial struct ConvexMeshGeometry : IGeometry
    {
        Vector3 m_Scale;
        Quaternion m_Rotation;
        IntPtr m_ConvexMesh;
        byte m_MeshFlags;
        byte pad1;
        short pad2;
        uint pad3;

        public Vector3 Scale
        {
            get => m_Scale;
            set => m_Scale = value;
        }

        public Quaternion ScaleAxisRotation
        {
            get => m_Rotation;
            set => m_Rotation = value;
        }

        public GeometryType GeometryType => GeometryType.ConvexMesh;
    }

    [StructLayout(LayoutKind.Sequential)]
    public partial struct TriangleMeshGeometry : IGeometry
    {
        Vector3 m_Scale;
        Quaternion m_Rotation;
        byte m_MeshFlags;
        byte pad1;
        short pad2;
        IntPtr m_TriangleMesh;
        uint pad3;

        public Vector3 Scale
        {
            get => m_Scale;
            set => m_Scale = value;
        }

        public Quaternion ScaleAxisRotation
        {
            get => m_Rotation;
            set => m_Rotation = value;
        }

        public GeometryType GeometryType => GeometryType.TriangleMesh;
    }

    [StructLayout(LayoutKind.Sequential)]
    public partial struct TerrainGeometry : IGeometry
    {
        IntPtr m_TerrainData;
        float m_HeightScale;
        float m_RowScale;
        float m_ColumnScale;
        byte m_TerrainFlags;
        byte pad1;
        short pad2;
        uint pad3;

        public GeometryType GeometryType => GeometryType.Terrain;
    }

    // Intentional layout deviation: Unbound stores an 8-byte header (m_Type + m_Reserved) plus
    // 48-byte inline payload (56 bytes total) instead of Unity's 48-byte layout so
    // GeometryHolder.Create/As can copy ConvexMeshGeometry/TriangleMeshGeometry cleanly without
    // overflowing past the 48-byte struct boundary (offset 4 + 48 bytes). Revisit if/when
    // ImmediatePhysics.GenerateContacts marshals GeometryHolder directly across native boundaries.
    [StructLayout(LayoutKind.Sequential)]
    public unsafe partial struct GeometryHolder
    {
        const int k_PayloadBytes = 48;

        int m_Type;
        int m_Reserved;
        fixed ulong m_Payload[6];

        internal static GeometryHolder Invalid => new GeometryHolder { m_Type = (int)GeometryType.Invalid };

        void SetGeometry<T>(T geometry) where T : struct, IGeometry
        {
            if (UnsafeUtility.SizeOf<T>() > k_PayloadBytes)
                throw new ArgumentException($"Geometry type {typeof(T).Name} ({UnsafeUtility.SizeOf<T>()} bytes) exceeds GeometryHolder capacity ({k_PayloadBytes} bytes).");
            m_Type = (int)geometry.GeometryType;
            fixed (ulong* dst = m_Payload)
                UnsafeUtility.CopyStructureToPtr(ref geometry, dst);
        }

        public T As<T>() where T : struct, IGeometry
        {
            T geometry = default;
            if ((int)geometry.GeometryType != m_Type)
                throw new InvalidOperationException(
                    $"Unable to get geometry of type {geometry.GeometryType} from a geometry holder that stores {m_Type}.");
            if (UnsafeUtility.SizeOf<T>() > k_PayloadBytes)
                throw new ArgumentException($"Geometry type {typeof(T).Name} ({UnsafeUtility.SizeOf<T>()} bytes) exceeds GeometryHolder capacity ({k_PayloadBytes} bytes).");
            fixed (ulong* src = m_Payload)
                UnsafeUtility.CopyPtrToStructure(src, out geometry);
            return geometry;
        }

        public static GeometryHolder Create<T>(T geometry) where T : struct, IGeometry
        {
            var holder = new GeometryHolder
            {
                m_Type = (int)GeometryType.Invalid,
            };
            holder.SetGeometry(geometry);
            return holder;
        }

        public GeometryType Type => (GeometryType)m_Type;
    }
}

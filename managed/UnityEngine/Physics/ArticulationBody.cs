using System;
using System.Collections.Generic;
using Unbound.Box3D;
using Unbound.Runtime;

namespace UnityEngine
{
    public enum ArticulationDofLock
    {
        LockedMotion = 0,
        LimitedMotion = 1,
        FreeMotion = 2,
    }

    [ClassId(171741748)]
    [RequireComponent(typeof(Transform))]
    public partial class ArticulationBody : Behaviour
    {
        // Six DofLock.FreeMotion entries, two bits per axis in PhysX order.
        const uint FreeAxes = 0xAAA;
        static readonly Quaternion s_DefaultAnchorRotation = new Quaternion(0f, 0f, 0.7071068f, 0.7071068f);

        B3.ArticulationLinkDef m_Settings = new B3.ArticulationLinkDef
        {
            ChildAnchorRotation = s_DefaultAnchorRotation,
            ParentAnchorRotation = s_DefaultAnchorRotation,
            Mass = 1,
            LinearDamping = 0.05f,
            AngularDamping = 0.05f,
            JointFriction = 0.05f,
            UseGravity = 1,
            Motions = FreeAxes,
        };
        bool m_MatchAnchors = true;
        bool m_Driven;
        bool m_Immovable;
        int m_SolverIterations = Physics.defaultSolverIterations;
        int m_SolverVelocityIterations = Physics.defaultSolverVelocityIterations;

        internal PhysicsWorld.Space m_Space;
        internal PhysicsWorld.ArticulationTree m_Tree;
        internal ArticulationBody m_ParentBody;
        internal int m_Index;
        internal ulong m_Link;
        internal Vector3 m_PreStepVelocity;
        internal bool m_Changed;

        public ArticulationBody() { }

        public bool isRoot => PhysicsWorld.FindArticulation(m_GameObject?.m_Transform.m_Parent) == null;
        public int index { get { PhysicsWorld.Flush(); return m_Index; } }
        public int dofCount => isRoot ? 0 : CountDofs();
        public ArticulationJointType jointType
        {
            get => (ArticulationJointType)m_Settings.JointType;
            set { m_Settings.JointType = (int)value; Changed(); }
        }
        public bool immovable { get => m_Immovable; set { m_Immovable = value; Changed(); } }
        public bool useGravity { get => m_Settings.UseGravity != 0; set { m_Settings.UseGravity = value ? 1 : 0; Changed(); } }
        public float mass { get => m_Settings.Mass; set { m_Settings.Mass = Mathf.Max(1e-7f, value); Changed(); } }
        public float linearDamping { get => m_Settings.LinearDamping; set { m_Settings.LinearDamping = Mathf.Max(0, value); Changed(); } }
        public float angularDamping { get => m_Settings.AngularDamping; set { m_Settings.AngularDamping = Mathf.Max(0, value); Changed(); } }
        public float jointFriction { get => m_Settings.JointFriction; set { m_Settings.JointFriction = Mathf.Max(0, value); Changed(); } }
        public int solverIterations { get => m_SolverIterations; set { m_SolverIterations = Math.Clamp(value, 1, 255); Changed(); } }
        public int solverVelocityIterations { get => m_SolverVelocityIterations; set { m_SolverVelocityIterations = Math.Clamp(value, 1, 255); Changed(); } }

        public Vector3 anchorPosition
        {
            get => m_Settings.ChildAnchorPosition;
            set { m_Settings.ChildAnchorPosition = value; UpdateAnchors(); }
        }
        public Quaternion anchorRotation
        {
            get => m_Settings.ChildAnchorRotation;
            set { m_Settings.ChildAnchorRotation = value.normalized; UpdateAnchors(); }
        }
        public Vector3 parentAnchorPosition
        {
            get => m_Settings.ParentAnchorPosition;
            set { if (!m_MatchAnchors) { m_Settings.ParentAnchorPosition = value; Changed(); } }
        }
        public Quaternion parentAnchorRotation
        {
            get => m_Settings.ParentAnchorRotation;
            set { if (!m_MatchAnchors) { m_Settings.ParentAnchorRotation = value.normalized; Changed(); } }
        }
        public bool matchAnchors
        {
            get => m_MatchAnchors;
            set { m_MatchAnchors = value; UpdateAnchors(); }
        }

        [Obsolete("computeParentAnchor has been renamed to matchAnchors (UnityUpgradable) -> matchAnchors")]
        public bool computeParentAnchor { get => matchAnchors; set => matchAnchors = value; }

        public ArticulationDofLock twistLock { get => GetMotion(0); set => SetMotion(0, value); }
        public ArticulationDofLock swingYLock { get => GetMotion(1); set => SetMotion(1, value); }
        public ArticulationDofLock swingZLock { get => GetMotion(2); set => SetMotion(2, value); }
        public ArticulationDofLock linearLockX { get => GetMotion(3); set => SetMotion(3, value); }
        public ArticulationDofLock linearLockY { get => GetMotion(4); set => SetMotion(4, value); }
        public ArticulationDofLock linearLockZ { get => GetMotion(5); set => SetMotion(5, value); }

        ArticulationDofLock GetMotion(int axis) =>
            (ArticulationDofLock)((m_Settings.Motions >> (axis * 2)) & 3u);

        void SetMotion(int axis, ArticulationDofLock motion)
        {
            int shift = axis * 2;
            m_Settings.Motions = (m_Settings.Motions & ~(3u << shift)) | (((uint)motion & 3u) << shift);
            Changed();
        }

        uint ActiveAxes()
        {
            switch (jointType)
            {
                case ArticulationJointType.PrismaticJoint:
                    for (int axis = 3; axis <= 5; axis++)
                        if (GetMotion(axis) != ArticulationDofLock.LockedMotion)
                            return m_Settings.Motions & (3u << (axis * 2));
                    return 0;
                case ArticulationJointType.RevoluteJoint: return m_Settings.Motions & 3;
                case ArticulationJointType.SphericalJoint: return m_Settings.Motions & 63;
                default: return 0;
            }
        }

        internal int CountDofs()
        {
            int count = 0;
            for (uint motions = ActiveAxes(); motions != 0; motions >>= 2)
                if ((motions & 3) != 0) count++;
            return count;
        }

        public int GetDofStartIndices(List<int> dofStartIndices)
        {
            ArgumentNullException.ThrowIfNull(dofStartIndices);
            PhysicsWorld.Flush();
            dofStartIndices.Clear();
            return PhysicsWorld.ArticulationDofStarts(this, dofStartIndices);
        }

        void UpdateAnchors()
        {
            var parent = PhysicsWorld.FindArticulation(m_GameObject?.m_Transform.m_Parent);
            if (m_MatchAnchors && parent != null)
            {
                m_Settings.ParentAnchorPosition = parent.transform.InverseTransformPoint(transform.TransformPoint(anchorPosition));
                m_Settings.ParentAnchorRotation = Quaternion.Inverse(parent.transform.rotation) * transform.rotation * anchorRotation;
            }
            Changed();
        }

        internal B3.ArticulationLinkDef Definition(ArticulationBody parent)
        {
            var def = m_Settings;
            def.Position = transform.position;
            def.Rotation = transform.rotation;
            def.Parent = parent != null ? parent.m_Index : -1;
            def.Motions = parent != null ? ActiveAxes() : 0;
            if (def.Motions == 0) def.JointType = (int)ArticulationJointType.FixedJoint;
            if (parent != null)
            {
                if (m_MatchAnchors)
                {
                    m_Settings.ParentAnchorPosition = parent.transform.InverseTransformPoint(transform.TransformPoint(anchorPosition));
                    m_Settings.ParentAnchorRotation = Quaternion.Inverse(parent.transform.rotation) * transform.rotation * anchorRotation;
                }
                def.ChildAnchorPosition = Quaternion.Inverse(transform.rotation) * transform.TransformVector(anchorPosition);
                def.ParentAnchorPosition = Quaternion.Inverse(parent.transform.rotation) * parent.transform.TransformVector(parentAnchorPosition);
                def.ParentAnchorRotation = parentAnchorRotation;
            }
            return def;
        }

        internal void Changed()
        {
            if (m_Space is not { } space) return;
            m_Changed = true;
            space.ArticulationsDirty = space.StructureDirty = true;
        }

        internal override void OnEngineEnable() => PhysicsWorld.Add(this);
        internal override void OnEngineDisable() => PhysicsWorld.Remove(this);
        internal override void OnEngineDestroy() => PhysicsWorld.Remove(this);

        internal bool HasUnsupportedJointSettings => m_Driven || (ActiveAxes() & ~FreeAxes) != 0;

        internal override void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            base.ReadSerialized(body, resolver);
            m_Settings.Mass = body.Float("m_Mass", 1f);
            m_Settings.LinearDamping = body.Float("m_LinearDamping", 0.05f);
            m_Settings.AngularDamping = body.Float("m_AngularDamping", 0.05f);
            m_Settings.JointFriction = body.Float("m_JointFriction", 0.05f);
            m_Settings.UseGravity = body.Bool("m_UseGravity", true) ? 1 : 0;
            m_Settings.JointType = body.Int("m_ArticulationJointType");
            m_Settings.ChildAnchorPosition = body.Vector3("m_AnchorPosition");
            m_Settings.ChildAnchorRotation = ReadAnchorRotation("m_AnchorRotation");
            m_Settings.ParentAnchorPosition = body.Vector3("m_ParentAnchorPosition");
            m_Settings.ParentAnchorRotation = ReadAnchorRotation("m_ParentAnchorRotation");
            m_MatchAnchors = body.Bool("m_MatchAnchors", true);
            m_Immovable = body.Bool("m_Immovable");

            SetMotion(0, (ArticulationDofLock)body.Int("m_Twist", (int)ArticulationDofLock.FreeMotion));
            SetMotion(1, (ArticulationDofLock)body.Int("m_SwingY", (int)ArticulationDofLock.FreeMotion));
            SetMotion(2, (ArticulationDofLock)body.Int("m_SwingZ", (int)ArticulationDofLock.FreeMotion));
            SetMotion(3, (ArticulationDofLock)body.Int("m_LinearX", (int)ArticulationDofLock.FreeMotion));
            SetMotion(4, (ArticulationDofLock)body.Int("m_LinearY", (int)ArticulationDofLock.FreeMotion));
            SetMotion(5, (ArticulationDofLock)body.Int("m_LinearZ", (int)ArticulationDofLock.FreeMotion));
            m_Driven = Driven(body.Get("m_XDrive")) || Driven(body.Get("m_YDrive")) || Driven(body.Get("m_ZDrive"));

            Quaternion ReadAnchorRotation(string key) =>
                body.Get(key) == null ? s_DefaultAnchorRotation : body.Quaternion(key).normalized;

            static bool Driven(YNode drive) =>
                drive != null && (drive.Float("stiffness") != 0 || drive.Float("damping") != 0 || drive.Int("driveType") != 0);
        }

        internal override void CopyFrom(Component source, Func<Object, Object> remap)
        {
            base.CopyFrom(source, remap);
            var original = (ArticulationBody)source;
            m_Settings = original.m_Settings;
            m_MatchAnchors = original.m_MatchAnchors;
            m_Driven = original.m_Driven;
            m_Immovable = original.m_Immovable;
            m_SolverIterations = original.m_SolverIterations;
            m_SolverVelocityIterations = original.m_SolverVelocityIterations;
        }
    }
}

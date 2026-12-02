using Unbound.Box3D;
using Unbound.Runtime;

namespace UnityEngine
{
    public partial class ArticulationBody
    {
        const string InvalidInertiaTensorError = "Inertia tensor must be greater than zero in all coordinates.";
        const string InvalidInertiaRotationError = "Inertia tensor rotation components must be finite.";

        bool m_ImplicitCom = true;
        bool m_ImplicitTensor = true;
        Vector3 m_CenterOfMass = Vector3.zero;
        Vector3 m_InertiaTensor = Vector3.one;
        Quaternion m_InertiaRotation = Quaternion.identity;

        internal bool m_InitialMassPending;
        internal bool m_MassScalarDirty;

        public bool automaticCenterOfMass
        {
            get
            {
                if (!Compat.ArticulationPhysicsMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.ArticulationBody.automaticCenterOfMass");
                    return default;
                }
                return m_ImplicitCom;
            }
            set
            {
                if (!Compat.ArticulationPhysicsMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.ArticulationBody.automaticCenterOfMass");
                    return;
                }
                if (m_ImplicitCom == value) return;
                m_ImplicitCom = value;
                PhysicsWorld.FlushArticulation(this);
                if (m_Link != 0 && (m_ImplicitCom || m_ImplicitTensor)) ApplyMassDistribution();
            }
        }

        public bool automaticInertiaTensor
        {
            get
            {
                if (!Compat.ArticulationPhysicsMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.ArticulationBody.automaticInertiaTensor");
                    return default;
                }
                return m_ImplicitTensor;
            }
            set
            {
                if (!Compat.ArticulationPhysicsMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.ArticulationBody.automaticInertiaTensor");
                    return;
                }
                if (m_ImplicitTensor == value) return;
                m_ImplicitTensor = value;
                PhysicsWorld.FlushArticulation(this);
                if (m_Link != 0 && (m_ImplicitCom || m_ImplicitTensor)) ApplyMassDistribution();
            }
        }

        public Vector3 centerOfMass
        {
            get
            {
                if (!Compat.ArticulationPhysicsMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.ArticulationBody.centerOfMass");
                    return default;
                }
                PhysicsWorld.FlushArticulation(this);
                if (m_Link == 0 || B3.ua3_articulation_get_mass_properties(m_Link, out var com, out _, out _, out _) == 0)
                    return Vector3.zero;
                return com;
            }
            set
            {
                if (!Compat.ArticulationPhysicsMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.ArticulationBody.centerOfMass");
                    return;
                }
                m_CenterOfMass = value;
                m_ImplicitCom = false;
                PhysicsWorld.FlushArticulation(this);
                if (m_Link == 0) return;
                if (m_ImplicitTensor) ApplyMassDistribution();
                else B3.ua3_articulation_set_center_of_mass(m_Link, value);
            }
        }

        public Vector3 worldCenterOfMass
        {
            get
            {
                if (!Compat.ArticulationPhysicsMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.ArticulationBody.worldCenterOfMass");
                    return default;
                }
                PhysicsWorld.FlushArticulation(this);
                if (m_Link == 0 || B3.ua3_articulation_get_mass_properties(m_Link, out _, out var worldCom, out _, out _) == 0)
                    return Vector3.zero;
                return worldCom;
            }
        }

        public Vector3 inertiaTensor
        {
            get
            {
                if (!Compat.ArticulationPhysicsMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.ArticulationBody.inertiaTensor");
                    return default;
                }
                PhysicsWorld.FlushArticulation(this);
                if (m_Link == 0 || B3.ua3_articulation_get_mass_properties(m_Link, out _, out _, out var inertia, out _) == 0)
                    return Vector3.zero;
                return inertia;
            }
            set
            {
                if (!Compat.ArticulationPhysicsMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.ArticulationBody.inertiaTensor");
                    return;
                }
                if (!(value.x > 0f && value.y > 0f && value.z > 0f))
                {
                    Debug.LogError(InvalidInertiaTensorError, this);
                    return;
                }
                m_ImplicitTensor = false;
                m_InertiaTensor = value;
                PhysicsWorld.FlushArticulation(this);
                if (m_Link == 0) return;
                if (m_ImplicitCom) ApplyMassDistribution();
                else B3.ua3_articulation_set_inertia_tensor(m_Link, value);
            }
        }

        public Quaternion inertiaTensorRotation
        {
            get
            {
                if (!Compat.ArticulationPhysicsMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.ArticulationBody.inertiaTensorRotation");
                    return default;
                }
                PhysicsWorld.FlushArticulation(this);
                if (m_Link == 0 || B3.ua3_articulation_get_mass_properties(m_Link, out _, out _, out _, out var rot) == 0)
                    return Quaternion.identity;
                return rot;
            }
            set
            {
                if (!Compat.ArticulationPhysicsMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.ArticulationBody.inertiaTensorRotation");
                    return;
                }
                if (!float.IsFinite(value.x) || !float.IsFinite(value.y) || !float.IsFinite(value.z) || !float.IsFinite(value.w))
                {
                    Debug.LogError(InvalidInertiaRotationError, this);
                    return;
                }
                bool wasImplicitTensor = m_ImplicitTensor;
                m_InertiaRotation = value;
                m_ImplicitTensor = false;
                PhysicsWorld.FlushArticulation(this);
                if (m_Link == 0) return;
                if (m_ImplicitCom)
                {
                    ApplyMassDistribution();
                }
                else
                {
                    B3.ua3_articulation_set_inertia_rotation(m_Link, value);
                    if (wasImplicitTensor) B3.ua3_articulation_set_inertia_tensor(m_Link, m_InertiaTensor);
                }
            }
        }

        internal unsafe Matrix4x4 worldInertiaTensorMatrix
        {
            get
            {
                if (!Compat.ArticulationPhysicsMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.ArticulationBody.worldInertiaTensorMatrix");
                    return default;
                }
                PhysicsWorld.FlushArticulation(this);
                float* m = stackalloc float[9];
                if (m_Link == 0 || B3.ua3_articulation_get_world_inertia_matrix(m_Link, m) == 0)
                    return Matrix4x4.identity;
                return new Matrix4x4(
                    new Vector4(m[0], m[1], m[2], 0f),
                    new Vector4(m[3], m[4], m[5], 0f),
                    new Vector4(m[6], m[7], m[8], 0f),
                    new Vector4(0f, 0f, 0f, 1f));
            }
        }

        public void ResetCenterOfMass()
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.ResetCenterOfMass");
                return;
            }
            if (m_ImplicitCom) return;
            m_ImplicitCom = true;
            PhysicsWorld.FlushArticulation(this);
            if (m_Link != 0) ApplyMassDistribution();
        }

        public void ResetInertiaTensor()
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.ResetInertiaTensor");
                return;
            }
            if (m_ImplicitTensor) return;
            m_ImplicitTensor = true;
            PhysicsWorld.FlushArticulation(this);
            if (m_Link != 0) ApplyMassDistribution();
        }

        internal void FlushMassIfDirty()
        {
            if (m_Link == 0) return;
            bool initial = m_InitialMassPending;
            bool recompute = m_MassDirty;
            bool scalar = m_MassScalarDirty;
            if (!initial && !recompute && !scalar) return;
            m_InitialMassPending = false;
            m_MassDirty = false;
            m_MassScalarDirty = false;
            if (initial || (recompute && (m_ImplicitCom || m_ImplicitTensor)))
                ApplyMassDistribution();
            else if (scalar)
                B3.ua3_articulation_set_mass(m_Link, m_Settings.Mass);
        }

        void ApplyMassDistribution()
        {
            B3.ua3_articulation_recompute_mass(
                m_Link,
                m_Settings.Mass,
                m_ImplicitCom ? 0 : 1,
                m_ImplicitTensor ? 0 : 1,
                m_CenterOfMass,
                m_InertiaTensor,
                m_InertiaRotation);
        }

        void ReadSerializedMassProperties(YNode body)
        {
            m_ImplicitCom = body.Bool("m_ImplicitCom", true);
            m_ImplicitTensor = body.Bool("m_ImplicitTensor", true);
            m_CenterOfMass = body.Vector3("m_CenterOfMass");
            m_InertiaTensor = body.Get("m_InertiaTensor") != null ? body.Vector3("m_InertiaTensor") : Vector3.one;
            m_InertiaRotation = body.Get("m_InertiaRotation") != null ? body.Quaternion("m_InertiaRotation") : Quaternion.identity;
        }

        void CopyMassPropertiesFrom(ArticulationBody original)
        {
            m_ImplicitCom = original.m_ImplicitCom;
            m_ImplicitTensor = original.m_ImplicitTensor;
            m_CenterOfMass = original.m_CenterOfMass;
            m_InertiaTensor = original.m_InertiaTensor;
            m_InertiaRotation = original.m_InertiaRotation;
        }
    }
}

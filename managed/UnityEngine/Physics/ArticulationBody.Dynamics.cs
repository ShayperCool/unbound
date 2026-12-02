using System;
using System.Globalization;
using Unbound.Box3D;
using Unbound.Runtime;

namespace UnityEngine
{
    public partial class ArticulationBody
    {
        const string InvalidForceModeError = "[PhysX - Backend] Invalid Physics::ForceMode provided, falling back to physx::PxForceMode::eFORCE.";
        const string UnsupportedForceAtPositionModeError = "Acceleration and Velocity Change aren't supported by the AddForceAtPosition function";
        const string NonRootTeleportError = "Only the root body of this articulation can be teleported.";
        const string ZeroDeltaTimeError = "Delta time cannot be 0!";

        // NaN means "not explicitly overridden while active; keep the native default"
        // (tests/projects/jointprojection articulation-dynamics defaults/*, inactive/*, vel/after-sibling-limits).
        float m_MaxLinearVelocity = float.NaN;
        float m_MaxAngularVelocity = float.NaN;
        float m_MaxDepenetrationVelocity = float.NaN;

        Vector3 m_AccumulatedForce;
        Vector3 m_AccumulatedImpulse;
        Vector3 m_AccumulatedTorque;
        Vector3 m_AccumulatedAngularImpulse;

        public Vector3 linearVelocity
        {
            get
            {
                if (!Compat.ArticulationPhysicsMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.ArticulationBody.linearVelocity");
                    return default;
                }
                PhysicsWorld.FlushArticulationSettings();
                return m_Link != 0 ? B3.ua3_articulation_get_linear_velocity(m_Link) : Vector3.zero;
            }
            set
            {
                if (!Compat.ArticulationPhysicsMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.ArticulationBody.linearVelocity");
                    return;
                }
                if (!CheckFiniteVector("articulationBody", "velocity", value)) return;
                PhysicsWorld.FlushArticulationSettings();
                if (m_Link != 0) B3.ua3_articulation_set_linear_velocity(m_Link, value);
            }
        }

        [Obsolete("Please use ArticulationBody.linearVelocity instead. (UnityUpgradable) -> linearVelocity")]
        public Vector3 velocity
        {
            get => linearVelocity;
            set => linearVelocity = value;
        }

        public Vector3 angularVelocity
        {
            get
            {
                if (!Compat.ArticulationPhysicsMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.ArticulationBody.angularVelocity");
                    return default;
                }
                PhysicsWorld.FlushArticulationSettings();
                return m_Link != 0 ? B3.ua3_articulation_get_angular_velocity(m_Link) : Vector3.zero;
            }
            set
            {
                if (!Compat.ArticulationPhysicsMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.ArticulationBody.angularVelocity");
                    return;
                }
                if (!CheckFiniteVector("articulationBody", "velocity", value)) return;
                PhysicsWorld.FlushArticulationSettings();
                if (m_Link != 0) B3.ua3_articulation_set_angular_velocity(m_Link, value);
            }
        }

        public float maxLinearVelocity
        {
            get => ReadLimit(0, "UnityEngine.ArticulationBody.maxLinearVelocity");
            set => WriteLimit(0, value, "UnityEngine.ArticulationBody.maxLinearVelocity");
        }

        public float maxAngularVelocity
        {
            get => ReadLimit(1, "UnityEngine.ArticulationBody.maxAngularVelocity");
            set => WriteLimit(1, value, "UnityEngine.ArticulationBody.maxAngularVelocity");
        }

        public float maxDepenetrationVelocity
        {
            get => ReadLimit(2, "UnityEngine.ArticulationBody.maxDepenetrationVelocity");
            set => WriteLimit(2, value, "UnityEngine.ArticulationBody.maxDepenetrationVelocity");
        }

        public float sleepThreshold
        {
            get => ReadLimit(3, "UnityEngine.ArticulationBody.sleepThreshold");
            set => WriteLimit(3, value, "UnityEngine.ArticulationBody.sleepThreshold");
        }

        public Vector3 GetPointVelocity(Vector3 worldPoint)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.GetPointVelocity");
                return default;
            }
            PhysicsWorld.FlushArticulationSettings();
            return m_Link != 0 ? B3.ua3_articulation_get_point_velocity(m_Link, worldPoint, local: 0) : Vector3.zero;
        }

        public Vector3 GetRelativePointVelocity(Vector3 relativePoint)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.GetRelativePointVelocity");
                return default;
            }
            PhysicsWorld.FlushArticulationSettings();
            return m_Link != 0 ? B3.ua3_articulation_get_point_velocity(m_Link, relativePoint, local: 1) : Vector3.zero;
        }

        public void AddForce(Vector3 force, [Internal.DefaultValue("ForceMode.Force")] ForceMode mode)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.AddForce");
                return;
            }
            ApplyForce(force, mode, relative: false, hasPosition: false, default);
        }

        public void AddForce(Vector3 force) => AddForce(force, ForceMode.Force);

        public void AddRelativeForce(Vector3 force, [Internal.DefaultValue("ForceMode.Force")] ForceMode mode)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.AddRelativeForce");
                return;
            }
            ApplyForce(force, mode, relative: true, hasPosition: false, default);
        }

        public void AddRelativeForce(Vector3 force) => AddRelativeForce(force, ForceMode.Force);

        public void AddTorque(Vector3 torque, [Internal.DefaultValue("ForceMode.Force")] ForceMode mode)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.AddTorque");
                return;
            }
            ApplyTorque(torque, mode, relative: false);
        }

        public void AddTorque(Vector3 torque) => AddTorque(torque, ForceMode.Force);

        public void AddRelativeTorque(Vector3 torque, [Internal.DefaultValue("ForceMode.Force")] ForceMode mode)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.AddRelativeTorque");
                return;
            }
            ApplyTorque(torque, mode, relative: true);
        }

        public void AddRelativeTorque(Vector3 torque) => AddRelativeTorque(torque, ForceMode.Force);

        public void AddForceAtPosition(Vector3 force, Vector3 position, [Internal.DefaultValue("ForceMode.Force")] ForceMode mode)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.AddForceAtPosition");
                return;
            }
            if (mode == ForceMode.Acceleration || mode == ForceMode.VelocityChange)
            {
                Debug.LogError(UnsupportedForceAtPositionModeError, this);
                return;
            }
            ApplyForce(force, mode, relative: false, hasPosition: true, position);
        }

        public void AddForceAtPosition(Vector3 force, Vector3 position) => AddForceAtPosition(force, position, ForceMode.Force);

        public Vector3 GetAccumulatedForce([Internal.DefaultValue("Time.fixedDeltaTime")] float step)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.GetAccumulatedForce");
                return default;
            }
            if (step == 0f)
            {
                Debug.LogError(ZeroDeltaTimeError, this);
                return Vector3.zero;
            }
            PhysicsWorld.FlushArticulationSettings();
            if (m_Link == 0) return Vector3.zero;
            return m_AccumulatedForce + m_AccumulatedImpulse * (1f / step);
        }

        public Vector3 GetAccumulatedForce() => GetAccumulatedForce(Time.fixedDeltaTime);

        public Vector3 GetAccumulatedTorque([Internal.DefaultValue("Time.fixedDeltaTime")] float step)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.GetAccumulatedTorque");
                return default;
            }
            if (step == 0f)
            {
                Debug.LogError(ZeroDeltaTimeError, this);
                return Vector3.zero;
            }
            PhysicsWorld.FlushArticulationSettings();
            if (m_Link == 0) return Vector3.zero;
            return m_AccumulatedTorque + m_AccumulatedAngularImpulse * (1f / step);
        }

        public Vector3 GetAccumulatedTorque() => GetAccumulatedTorque(Time.fixedDeltaTime);

        public void TeleportRoot(Vector3 position, Quaternion rotation)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.TeleportRoot");
                return;
            }
            PhysicsWorld.FlushArticulationSettings();
            if (m_Link == 0) return;
            if (m_ParentBody != null)
            {
                Debug.LogError(NonRootTeleportError, this);
                return;
            }
            B3.ua3_articulation_teleport_root(m_Link, position, rotation);
        }

        public void Sleep()
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.Sleep");
                return;
            }
            PhysicsWorld.FlushArticulationSettings();
            if (m_Link == 0) return;
            B3.ua3_articulation_set_awake(m_Link, 0);
            if (m_Tree != null)
            {
                foreach (var member in m_Tree.Members) member.ClearAccumulatedForces();
            }
            else
            {
                ClearAccumulatedForces();
            }
        }

        public bool IsSleeping()
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.IsSleeping");
                return default;
            }
            PhysicsWorld.FlushArticulationSettings();
            return m_Link != 0 && B3.ua3_articulation_is_sleeping(m_Link) != 0;
        }

        public void WakeUp()
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.WakeUp");
                return;
            }
            PhysicsWorld.FlushArticulationSettings();
            if (m_Link != 0) B3.ua3_articulation_set_awake(m_Link, 1);
        }

        void ApplyForce(Vector3 force, ForceMode mode, bool relative, bool hasPosition, Vector3 position)
        {
            if (!CheckFiniteVector("ArticulationBody", "force", force)) return;
            if (hasPosition && !CheckFiniteVector("ArticulationBody", "position", position)) return;
            PhysicsWorld.FlushArticulationSettings();
            if (m_Link == 0) return;
            if (force.x == 0f && force.y == 0f && force.z == 0f) return;
            int rawMode = ValidateForceMode(mode);
            int isImpulse = B3.ua3_articulation_add_force(m_Link, force, rawMode, relative ? 1 : 0,
                hasPosition ? 1 : 0, position, out var appliedForce, out var appliedTorque);
            if (isImpulse != 0)
            {
                m_AccumulatedImpulse += appliedForce;
                m_AccumulatedAngularImpulse += appliedTorque;
            }
            else
            {
                m_AccumulatedForce += appliedForce;
                m_AccumulatedTorque += appliedTorque;
            }
        }

        void ApplyTorque(Vector3 torque, ForceMode mode, bool relative)
        {
            if (!CheckFiniteVector("ArticulationBody", "torque", torque)) return;
            PhysicsWorld.FlushArticulationSettings();
            if (m_Link == 0) return;
            if (torque.x == 0f && torque.y == 0f && torque.z == 0f) return;
            int rawMode = ValidateForceMode(mode);
            int isImpulse = B3.ua3_articulation_add_torque(m_Link, torque, rawMode, relative ? 1 : 0, out var appliedTorque);
            if (isImpulse != 0) m_AccumulatedAngularImpulse += appliedTorque;
            else m_AccumulatedTorque += appliedTorque;
        }

        int ValidateForceMode(ForceMode mode)
        {
            switch (mode)
            {
                case ForceMode.Force:
                case ForceMode.Impulse:
                case ForceMode.VelocityChange:
                case ForceMode.Acceleration:
                    return (int)mode;
                default:
                    Debug.LogError(InvalidForceModeError, this);
                    return (int)ForceMode.Force;
            }
        }

        float ReadLimit(int kind, string stubName)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented(stubName);
                return default;
            }
            PhysicsWorld.FlushArticulationSettings();
            if (m_Link == 0 || B3.ua3_articulation_get_limits(m_Link, out float maxLin, out float maxAng,
                    out float maxDep, out float sleepThresh) == 0)
                return 0f;
            return kind switch
            {
                0 => maxLin,
                1 => maxAng,
                2 => maxDep,
                _ => sleepThresh,
            };
        }

        void WriteLimit(int kind, float value, string stubName)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented(stubName);
                return;
            }
            PhysicsWorld.FlushArticulationSettings();
            if (m_Link == 0) return;
            B3.ua3_articulation_set_limit(m_Link, kind, value);
            if (kind == 0) m_MaxLinearVelocity = value;
            else if (kind == 1) m_MaxAngularVelocity = value;
            else if (kind == 2) m_MaxDepenetrationVelocity = value;
        }

        internal void PopulateLinkLimits(ref B3.ArticulationLinkDef def)
        {
            def.MaxLinearVelocity = m_MaxLinearVelocity;
            def.MaxAngularVelocity = m_MaxAngularVelocity;
            def.MaxDepenetrationVelocity = m_MaxDepenetrationVelocity;
        }

        internal void ClearAccumulatedForces()
        {
            m_AccumulatedForce = Vector3.zero;
            m_AccumulatedImpulse = Vector3.zero;
            m_AccumulatedTorque = Vector3.zero;
            m_AccumulatedAngularImpulse = Vector3.zero;
        }

        internal void ResetTransientLimits()
        {
            m_MaxLinearVelocity = float.NaN;
            m_MaxAngularVelocity = float.NaN;
            m_MaxDepenetrationVelocity = float.NaN;
            ClearAccumulatedForces();
        }

        bool CheckFiniteVector(string ownerLabel, string fieldLabel, Vector3 v)
        {
            if (float.IsFinite(v.x) && float.IsFinite(v.y) && float.IsFinite(v.z)) return true;
            Debug.LogError(
                $"{ownerLabel}.{fieldLabel} assign attempt for '{name}' is not valid. Input {fieldLabel} is {{ {FormatInvalidFloat(v.x)}, {FormatInvalidFloat(v.y)}, {FormatInvalidFloat(v.z)} }}.",
                this);
            return false;
        }

        static string FormatInvalidFloat(float value) =>
            float.IsNaN(value) ? "NaN" :
            float.IsPositiveInfinity(value) ? "Infinity" :
            float.IsNegativeInfinity(value) ? "-Infinity" :
            value.ToString("F6", CultureInfo.InvariantCulture);
    }
}

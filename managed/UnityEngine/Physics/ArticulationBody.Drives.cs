using System;
using Unbound.Box3D;
using Unbound.Runtime;

namespace UnityEngine
{
    public enum ArticulationDriveAxis
    {
        X = 0,
        Y = 1,
        Z = 2,
    }

    public enum ArticulationDriveType
    {
        Force = 0,
        Acceleration = 1,
        Target = 2,
        Velocity = 3,
    }

    public unsafe partial struct ArticulationDrive
    {
        public float lowerLimit;
        public float upperLimit;
        public float stiffness;
        public float damping;
        public float forceLimit;
        public float target;
        public float targetVelocity;
        public ArticulationDriveType driveType;
    }

    public unsafe partial struct ArticulationReducedSpace
    {
        fixed float x[3];
        public int dofCount;

        public ArticulationReducedSpace(float a)
        {
            x[0] = a;
            dofCount = 1;
        }

        public ArticulationReducedSpace(float a, float b)
        {
            x[0] = a;
            x[1] = b;
            dofCount = 2;
        }

        public ArticulationReducedSpace(float a, float b, float c)
        {
            x[0] = a;
            x[1] = b;
            x[2] = c;
            dofCount = 3;
        }

        public float this[int i]
        {
            get
            {
                if (i < 0 || i >= dofCount || i >= 3) throw new IndexOutOfRangeException();
                return x[i];
            }
            set
            {
                if (i < 0 || i >= dofCount || i >= 3) throw new IndexOutOfRangeException();
                x[i] = value;
            }
        }
    }

    public partial class ArticulationBody
    {
        // Unity 6000.0.71f1 ignores SetDrive* updates whose absolute delta is below 1e-6
        // (tests/projects/jointprojection articulation-drives validate/small-limits-y,
        // validate/small-limits-2e6, validate/small-limits-large-mag, validate/small-siblings-y).
        const float DriveEpsilon = 1e-6f;
        const string NonFiniteDriveStructError = "The supplied joint drive has non-finite values. The drive was not set.";
        const string NonFiniteDrivePropertyError = "Supplied Articulation Body Drive property is not finite. The drive property was not set.";

        static ArticulationDrive DefaultDrive() => new ArticulationDrive { forceLimit = float.MaxValue };

        ArticulationDrive m_XDrive = DefaultDrive();
        ArticulationDrive m_YDrive = DefaultDrive();
        ArticulationDrive m_ZDrive = DefaultDrive();
        // NaN means "not explicitly set by script; keep the native joint default (100)".
        float m_MaxJointVelocity = float.NaN;
        bool m_DrivesDirty;

        public ArticulationDrive xDrive
        {
            get => m_XDrive;
            set => SetDrive(ref m_XDrive, value);
        }

        public ArticulationDrive yDrive
        {
            get => m_YDrive;
            set => SetDrive(ref m_YDrive, value);
        }

        public ArticulationDrive zDrive
        {
            get => m_ZDrive;
            set => SetDrive(ref m_ZDrive, value);
        }

        public float maxJointVelocity
        {
            get
            {
                if (!Compat.ArticulationPhysicsMeasured) return 0f;
                PhysicsWorld.FlushArticulation(this);
                if (m_Link != 0 && m_ParentBody != null)
                    return B3.ua3_articulation_get_max_joint_velocity(m_Link);
                return 0f;
            }
            set
            {
                if (!float.IsFinite(value)) return;
                if (value.Equals(m_MaxJointVelocity)) return;
                m_MaxJointVelocity = value;
                DrivesChanged();
            }
        }

        public ArticulationReducedSpace jointPosition
        {
            get => ReadJointDofs(B3.ArticulationCachePosition);
            set => WriteJointDofs(B3.ArticulationCachePosition, value);
        }

        public ArticulationReducedSpace jointVelocity
        {
            get => ReadJointDofs(B3.ArticulationCacheVelocity);
            set => WriteJointDofs(B3.ArticulationCacheVelocity, value);
        }

        public ArticulationReducedSpace jointAcceleration
        {
            get => ReadJointDofs(B3.ArticulationCacheAcceleration);
            [Obsolete("Setting joint accelerations is not supported in forward kinematics. To have inverse dynamics take acceleration into account, use GetJointForcesForAcceleration instead", true)]
            set => Stubs.Ignored("UnityEngine.ArticulationBody.jointAcceleration.set", "setting joint accelerations is not supported in forward kinematics");
        }

        public ArticulationReducedSpace jointForce
        {
            get => ReadJointDofs(B3.ArticulationCacheForce);
            set => WriteJointDofs(B3.ArticulationCacheForce, value);
        }

        public void SetDriveTarget(ArticulationDriveAxis axis, float value)
        {
            ref var drive = ref DriveSlot(axis, out bool valid);
            if (valid) UpdateDriveValue(ref drive.target, value);
        }

        public void SetDriveTargetVelocity(ArticulationDriveAxis axis, float value)
        {
            ref var drive = ref DriveSlot(axis, out bool valid);
            if (valid) UpdateDriveValue(ref drive.targetVelocity, value);
        }

        public void SetDriveLimits(ArticulationDriveAxis axis, float lower, float upper)
        {
            ref var drive = ref DriveSlot(axis, out bool valid);
            // Matches Unity 6000.0.71f1: SetDriveLimits ignores non-finite bounds silently
            // (articulation-drives validate/error-message-limits).
            if (!valid || !float.IsFinite(lower) || !float.IsFinite(upper)) return;
            if (Mathf.Abs(lower - drive.lowerLimit) < DriveEpsilon && Mathf.Abs(upper - drive.upperLimit) < DriveEpsilon)
                return;
            drive.upperLimit = upper;
            drive.lowerLimit = Mathf.Min(lower, upper);
            DrivesChanged();
        }

        public void SetDriveStiffness(ArticulationDriveAxis axis, float value)
        {
            ref var drive = ref DriveSlot(axis, out bool valid);
            if (valid) UpdateDriveValue(ref drive.stiffness, value);
        }

        public void SetDriveDamping(ArticulationDriveAxis axis, float value)
        {
            ref var drive = ref DriveSlot(axis, out bool valid);
            if (valid) UpdateDriveValue(ref drive.damping, value);
        }

        public void SetDriveForceLimit(ArticulationDriveAxis axis, float value)
        {
            ref var drive = ref DriveSlot(axis, out bool valid);
            if (valid) UpdateDriveValue(ref drive.forceLimit, value);
        }

        void UpdateDriveValue(ref float field, float value)
        {
            if (!CheckFinite(value) || Mathf.Abs(value - field) < DriveEpsilon) return;
            field = value;
            DrivesChanged();
        }

        bool CheckFinite(float value)
        {
            if (float.IsFinite(value)) return true;
            Debug.LogError(NonFiniteDrivePropertyError, this);
            return false;
        }

        void SetDrive(ref ArticulationDrive target, ArticulationDrive value)
        {
            if (!float.IsFinite(value.lowerLimit) || !float.IsFinite(value.upperLimit) ||
                !float.IsFinite(value.stiffness) || !float.IsFinite(value.damping) ||
                !float.IsFinite(value.forceLimit) || !float.IsFinite(value.target) ||
                !float.IsFinite(value.targetVelocity))
            {
                Debug.LogError(NonFiniteDriveStructError, this);
                return;
            }
            value.lowerLimit = Mathf.Min(value.lowerLimit, value.upperLimit);
            target = value;
            DrivesChanged();
        }

        ref ArticulationDrive DriveSlot(ArticulationDriveAxis axis, out bool valid)
        {
            valid = true;
            switch (axis)
            {
                case ArticulationDriveAxis.X: return ref m_XDrive;
                case ArticulationDriveAxis.Y: return ref m_YDrive;
                case ArticulationDriveAxis.Z: return ref m_ZDrive;
                default:
                    valid = false;
                    return ref m_XDrive;
            }
        }

        void DrivesChanged()
        {
            if (m_Link == 0) return;
            m_DrivesDirty = true;
            SimulationSettingsChanged();
        }

        static B3.ArticulationDriveDef ToNativeDrive(in ArticulationDrive d) => new B3.ArticulationDriveDef
        {
            LowerLimit = d.lowerLimit,
            UpperLimit = d.upperLimit,
            Stiffness = d.stiffness,
            Damping = d.damping,
            ForceLimit = d.forceLimit,
            Target = d.target,
            TargetVelocity = d.targetVelocity,
            DriveType = (int)d.driveType,
        };

        void PopulateLinkDrives(ref B3.ArticulationLinkDef def)
        {
            def.DriveX = ToNativeDrive(m_XDrive);
            def.DriveY = ToNativeDrive(m_YDrive);
            def.DriveZ = ToNativeDrive(m_ZDrive);
            def.MaxJointVelocity = m_MaxJointVelocity;
        }

        unsafe void ApplyJointConfig()
        {
            if (m_Link == 0 || m_ParentBody == null) return;
            B3.ArticulationDriveDef* drives = stackalloc B3.ArticulationDriveDef[3];
            drives[0] = ToNativeDrive(m_XDrive);
            drives[1] = ToNativeDrive(m_YDrive);
            drives[2] = ToNativeDrive(m_ZDrive);
            uint motions = ActiveAxes();
            int joint = motions == 0 ? (int)ArticulationJointType.FixedJoint : m_Settings.JointType;
            B3.ua3_articulation_joint_configure(m_Link, joint, motions, drives, m_MaxJointVelocity, jointFriction);
        }

        unsafe void ApplyDriveSettings()
        {
            if (m_Link == 0 || m_ParentBody == null) return;
            B3.ArticulationDriveDef* drives = stackalloc B3.ArticulationDriveDef[3];
            drives[0] = ToNativeDrive(m_XDrive);
            drives[1] = ToNativeDrive(m_YDrive);
            drives[2] = ToNativeDrive(m_ZDrive);
            uint motions = ActiveAxes();
            int joint = motions == 0 ? (int)ArticulationJointType.FixedJoint : m_Settings.JointType;
            B3.ua3_articulation_joint_drives(m_Link, joint, motions, drives, m_MaxJointVelocity);
        }

        unsafe ArticulationReducedSpace ReadJointDofs(uint cacheFlag)
        {
            if (!Compat.ArticulationPhysicsMeasured) return default;
            PhysicsWorld.FlushArticulation(this);
            if (m_Link == 0 || m_ParentBody == null) return default;
            float* buf = stackalloc float[3];
            int count = B3.ua3_articulation_get_joint_dofs(m_Link, cacheFlag, buf);
            return count switch
            {
                1 => new ArticulationReducedSpace(buf[0]),
                2 => new ArticulationReducedSpace(buf[0], buf[1]),
                3 => new ArticulationReducedSpace(buf[0], buf[1], buf[2]),
                _ => default,
            };
        }

        unsafe void WriteJointDofs(uint cacheFlag, ArticulationReducedSpace value)
        {
            if (!Compat.ArticulationPhysicsMeasured) return;
            PhysicsWorld.FlushArticulation(this);
            if (m_Link == 0 || m_ParentBody == null || value.dofCount <= 0 || value.dofCount > 3) return;
            float* buf = stackalloc float[3];
            for (int i = 0; i < value.dofCount; i++)
            {
                float v = value[i];
                if (!float.IsFinite(v)) return;
                buf[i] = v;
            }
            B3.ua3_articulation_set_joint_dofs(m_Link, cacheFlag, buf, value.dofCount);
        }

        void ReadSerializedDrives(YNode body)
        {
            m_XDrive = ReadDrive(body.Get("m_XDrive"));
            m_YDrive = ReadDrive(body.Get("m_YDrive"));
            m_ZDrive = ReadDrive(body.Get("m_ZDrive"));

            static ArticulationDrive ReadDrive(YNode node)
            {
                if (node == null) return DefaultDrive();
                float lower = node.Float("lowerLimit");
                float upper = node.Float("upperLimit");
                return new ArticulationDrive
                {
                    lowerLimit = Mathf.Min(lower, upper),
                    upperLimit = upper,
                    stiffness = node.Float("stiffness"),
                    damping = node.Float("damping"),
                    forceLimit = node.Float("forceLimit", float.MaxValue),
                    target = node.Float("target"),
                    targetVelocity = node.Float("targetVelocity"),
                    driveType = (ArticulationDriveType)node.Int("driveType"),
                };
            }
        }

        void CopyDrivesFrom(ArticulationBody original)
        {
            m_XDrive = original.m_XDrive;
            m_YDrive = original.m_YDrive;
            m_ZDrive = original.m_ZDrive;
            m_MaxJointVelocity = original.m_MaxJointVelocity;
        }
    }
}

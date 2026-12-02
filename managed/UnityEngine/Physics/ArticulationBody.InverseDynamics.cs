using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using Unbound.Box3D;
using Unbound.Runtime;

namespace UnityEngine
{
    public partial struct ArticulationJacobian
    {
        int rowsCount;
        int colsCount;
        List<float> matrixData;

        public ArticulationJacobian(int rows, int cols)
        {
            rowsCount = rows;
            colsCount = cols;
            matrixData = new List<float>(rows * cols);
            for (int i = 0; i < rows * cols; i++)
                matrixData.Add(0f);
        }

        public float this[int row, int col]
        {
            get
            {
                if (row < 0 || row >= rowsCount) throw new IndexOutOfRangeException();
                if (col < 0 || col >= colsCount) throw new IndexOutOfRangeException();
                return matrixData[row * colsCount + col];
            }
            set
            {
                if (row < 0 || row >= rowsCount) throw new IndexOutOfRangeException();
                if (col < 0 || col >= colsCount) throw new IndexOutOfRangeException();
                matrixData[row * colsCount + col] = value;
            }
        }

        public int rows
        {
            get => rowsCount;
            set => rowsCount = value;
        }

        public int columns
        {
            get => colsCount;
            set => colsCount = value;
        }

        public List<float> elements
        {
            get => matrixData;
            set => matrixData = value;
        }
    }

    public partial class ArticulationBody
    {
        const int InverseDynamicsGravity = 0;
        const int InverseDynamicsCoriolisCentrifugal = 1;
        const int InverseDynamicsExternal = 2;
        const string AccelerationDofMismatchError =
            "The DoFs of the provided acceleration should match those of the inbound joint";

        public unsafe int GetDenseJacobian(ref ArticulationJacobian jacobian)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.GetDenseJacobian");
                return 0;
            }
            if (jacobian.elements == null)
                jacobian.elements = new List<float>();
            PhysicsWorld.FlushArticulation(this);
            if (m_Link == 0) return 0;

            int count = B3.ua3_articulation_get_dense_jacobian(m_Link, out int rows, out int cols, null, 0);
            if (count < 0) return 0;
            jacobian.rows = rows;
            jacobian.columns = cols;
            CollectionsMarshal.SetCount(jacobian.elements, count);
            if (count > 0)
            {
                fixed (float* ptr = CollectionsMarshal.AsSpan(jacobian.elements))
                {
                    count = B3.ua3_articulation_get_dense_jacobian(m_Link, out rows, out cols, ptr, count);
                    if (count < 0) return 0;
                    jacobian.rows = rows;
                    jacobian.columns = cols;
                }
            }
            return count;
        }

        public int GetJointGravityForces(List<float> forces) =>
            ReadTreeInverseDynamics(InverseDynamicsGravity, 0f, forces, "UnityEngine.ArticulationBody.GetJointGravityForces");

        public int GetJointCoriolisCentrifugalForces(List<float> forces) =>
            ReadTreeInverseDynamics(InverseDynamicsCoriolisCentrifugal, 0f, forces, "UnityEngine.ArticulationBody.GetJointCoriolisCentrifugalForces");

        public int GetJointExternalForces(List<float> forces, float step) =>
            ReadTreeInverseDynamics(InverseDynamicsExternal, step, forces, "UnityEngine.ArticulationBody.GetJointExternalForces");

        public ArticulationReducedSpace GetJointForcesForAcceleration(ArticulationReducedSpace acceleration)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.GetJointForcesForAcceleration");
                return default;
            }
            PhysicsWorld.FlushArticulation(this);
            if (m_Link == 0) return default;

            int expected = dofCount;
            if (acceleration.dofCount != expected)
            {
                Debug.LogError(AccelerationDofMismatchError, this);
                return default;
            }
            // Matches Unity 6000.0.71f1 Editor (tests/projects/jointprojection articulation-invdyn
            // immov/acc-arma, immov/acc-forea, immov/acc-armb, immov/acc-root-empty, mov/acc-rev).
            return expected == 0 ? default : acceleration;
        }

        public Vector3 GetClosestPoint(Vector3 point)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.GetClosestPoint");
                return default;
            }
            PhysicsWorld.FlushArticulation(this);
            if (m_Link == 0) return point;
            return B3.ua3_articulation_get_closest_point(m_Link, transform.position, transform.rotation, point);
        }

        public void PublishTransform()
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.PublishTransform");
                return;
            }
            PhysicsWorld.FlushArticulation(this);
            if (m_Link == 0) return;
            B3.ua3_body_get_transform(m_Link, out var position, out var rotation);
            transform.SetPositionAndRotation(position, rotation);
        }

        public void SnapAnchorToClosestContact()
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.ArticulationBody.SnapAnchorToClosestContact");
                return;
            }
            if (!transform.parent) return;
            var parent = transform.parent.GetComponentInParent<ArticulationBody>();
            while (parent && !parent.enabled)
            {
                if (!parent.transform.parent)
                {
                    parent = null;
                    break;
                }
                parent = parent.transform.parent.GetComponentInParent<ArticulationBody>();
            }
            if (!parent) return;

            Vector3 parentCom = parent.worldCenterOfMass;
            Vector3 closest = GetClosestPoint(parentCom);
            anchorPosition = transform.InverseTransformPoint(closest);
            anchorRotation = Quaternion.FromToRotation(
                Vector3.right,
                transform.InverseTransformDirection(parentCom - closest).normalized);
        }

        unsafe int ReadTreeInverseDynamics(int mode, float step, List<float> target, string member)
        {
            if (!Compat.ArticulationPhysicsMeasured)
            {
                Stubs.NotImplemented(member);
                return 0;
            }
            PhysicsWorld.FlushArticulation(this);
            if (m_Link == 0) return 0;

            int total = B3.ua3_articulation_get_tree_inverse_dynamics(m_Link, mode, step, null, 0);
            if (total < 0) return 0;
            if (target == null) return total;
            CollectionsMarshal.SetCount(target, total);
            if (total > 0)
            {
                fixed (float* ptr = CollectionsMarshal.AsSpan(target))
                    B3.ua3_articulation_get_tree_inverse_dynamics(m_Link, mode, step, ptr, total);
            }
            return total;
        }
    }
}

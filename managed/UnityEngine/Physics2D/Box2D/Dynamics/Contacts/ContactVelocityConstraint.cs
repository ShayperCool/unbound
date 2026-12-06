using System.Numerics;
using Unbound.Box2D.Common;

namespace Unbound.Box2D.Dynamics.Contacts
{
    internal struct ContactVelocityConstraint
    {
        /// <summary>
        /// Size <see cref="Settings.MaxManifoldPoints"/>
        /// </summary>
        public FixedArray2<VelocityConstraintPoint> Points;

        public int ContactIndex;

        public float Friction;

        public int IndexA;

        public int IndexB;

        public float InvIa, InvIb;

        /// <summary>Unbound: the body takes no velocity impulse from the contact (force layers).</summary>
        public bool NoResponseA, NoResponseB;

        public float InvMassA, InvMassB;

        public Vector2 MotionMaskA, MotionMaskB;

        public Matrix2x2 K;

        public Vector2 Normal;

        public Matrix2x2 NormalMass;

        public int PointCount;

        public float Restitution;

        public float Threshold;

        public float TangentSpeed;
    }
}
using System;

namespace Unbound.Box2D.Dynamics.Contacts
{
    internal ref struct ContactSolverDef
    {
        public readonly TimeStep Step;

        public readonly int BodyCount;

        public readonly int ContactCount;

        public readonly Contact[] Contacts;

        public readonly Position[] Positions;

        public readonly Velocity[] Velocities;

        public ContactSolverDef(in TimeStep step, int bodyCount, int contactCount, Contact[] contacts, Position[] positions, Velocity[] velocities)
        {
            Step = step;
            BodyCount = bodyCount;
            Contacts = contacts;
            ContactCount = contactCount;
            Positions = positions;
            Velocities = velocities;
        }
    }
}
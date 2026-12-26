using System;
using System.Buffers;
using System.Diagnostics;
using System.Numerics;
using Unbound.Box2D.Common;
using Unbound.Box2D.Dynamics.Contacts;
using Unbound.Box2D.Dynamics.Joints;

namespace Unbound.Box2D.Dynamics
{
    /// This is an internal class.
    internal class Island
    {
        internal Body[] Bodies;

        internal int BodyCount;

        internal int ContactCount;

        internal IContactListener ContactListener;

        internal Contact[] Contacts;

        internal int JointCount;

        internal Joint[] Joints;

        internal Position[] Positions;

        internal Velocity[] Velocities;

        private int _peakBodyCount;
        private int _peakContactCount;
        private int _peakJointCount;

        public void Setup(
            int bodyCapacity,
            int contactCapacity,
            int jointCapacity,
            IContactListener contactListener)
        {
            BodyCount = 0;
            ContactCount = 0;
            JointCount = 0;
            _peakBodyCount = 0;
            _peakContactCount = 0;
            _peakJointCount = 0;

            ContactListener = contactListener;

            if (Bodies == null || Bodies.Length < bodyCapacity)
            {
                int cap = Math.Max(bodyCapacity, Bodies == null ? 16 : Bodies.Length * 2);
                Bodies = new Body[cap];
                Positions = new Position[cap];
                Velocities = new Velocity[cap];
            }

            if (Contacts == null || Contacts.Length < contactCapacity)
            {
                int cap = Math.Max(contactCapacity, Contacts == null ? 16 : Contacts.Length * 2);
                Contacts = new Contact[cap];
            }

            if (Joints == null || Joints.Length < jointCapacity)
            {
                int cap = Math.Max(jointCapacity, Joints == null ? 8 : Joints.Length * 2);
                Joints = new Joint[cap];
            }
        }

        internal void Reset()
        {
            int clearBodies = Math.Max(_peakBodyCount, BodyCount);
            if (clearBodies > 0 && Bodies != null)
            {
                Array.Clear(Bodies, 0, clearBodies);
            }

            int clearContacts = Math.Max(_peakContactCount, ContactCount);
            if (clearContacts > 0 && Contacts != null)
            {
                Array.Clear(Contacts, 0, clearContacts);
            }

            int clearJoints = Math.Max(_peakJointCount, JointCount);
            if (clearJoints > 0 && Joints != null)
            {
                Array.Clear(Joints, 0, clearJoints);
            }

            BodyCount = 0;
            ContactCount = 0;
            JointCount = 0;
            _peakBodyCount = 0;
            _peakContactCount = 0;
            _peakJointCount = 0;
            ContactListener = null;
        }

        internal void Clear()
        {
            if (BodyCount > _peakBodyCount) _peakBodyCount = BodyCount;
            if (ContactCount > _peakContactCount) _peakContactCount = ContactCount;
            if (JointCount > _peakJointCount) _peakJointCount = JointCount;
            BodyCount = 0;
            ContactCount = 0;
            JointCount = 0;
        }

        private readonly ContactSolver _solveContactSolver = new ContactSolver();

        internal void Solve(in TimeStep step, in Vector2 gravity, bool allowSleep)
        {
            var h = step.Dt;

            // Integrate velocities and apply damping. Initialize the body state.
            for (var i = 0; i < BodyCount; ++i)
            {
                var b = Bodies[i];

                var c = b.Sweep.C;
                var a = b.Sweep.A;
                var v = b.LinearVelocity;
                var w = b.AngularVelocity;

                // Store positions for continuous collision.
                b.Sweep.C0 = b.Sweep.C;
                b.Sweep.A0 = b.Sweep.A;

                if (b.BodyType == BodyType.DynamicBody)
                {
                    // Integrate velocities.
                    v += h * b.InvMass * (b.GravityScale * b.Mass * gravity + b.Force);
                    w += h * b.InverseInertia * b.Torque;

                    // Apply damping.
                    // ODE: dv/dt + c * v = 0
                    // Solution: v(t) = v0 * exp(-c * t)
                    // Time step: v(t + dt) = v0 * exp(-c * (t + dt)) = v0 * exp(-c * t) * exp(-c * dt) = v * exp(-c * dt)
                    // v2 = exp(-c * dt) * v1
                    // Pade approximation:
                    // v2 = v1 * 1 / (1 + c * dt)
                    v *= 1.0f / (1.0f + h * b.LinearDamping);
                    w *= 1.0f / (1.0f + h * b.AngularDamping);
                }

                Positions[i].Center = c;
                Positions[i].Angle = a;
                Velocities[i].V = v;
                Velocities[i].W = w;
            }

            // Solver data
            var solverData = new SolverData(in step, Positions, Velocities);

            // Initialize velocity constraints.
            var contactSolverDef = new ContactSolverDef(in step, BodyCount, ContactCount, Contacts, Positions, Velocities);

            var contactSolver = _solveContactSolver;
            contactSolver.Setup(in contactSolverDef);
            contactSolver.InitializeVelocityConstraints();

            if (step.WarmStarting)
            {
                contactSolver.WarmStart();
            }

            for (var i = 0; i < JointCount; ++i)
            {
                Joints[i].InitVelocityConstraints(in solverData);
            }

            // Solve velocity constraints
            for (var i = 0; i < step.VelocityIterations; ++i)
            {
                for (var j = 0; j < JointCount; ++j)
                {
                    Joints[j].SolveVelocityConstraints(in solverData);
                }

                contactSolver.SolveVelocityConstraints();
            }

            // Store impulses for warm starting
            contactSolver.StoreImpulses();

            // Integrate positions
            for (var i = 0; i < BodyCount; ++i)
            {
                var c = Positions[i].Center;
                var a = Positions[i].Angle;
                var v = Velocities[i].V;
                var w = Velocities[i].W;

                // Unbound: RigidbodyConstraints2D position freezes.
                if (Bodies[i].FreezeX)
                {
                    v.X = 0.0f;
                }

                if (Bodies[i].FreezeY)
                {
                    v.Y = 0.0f;
                }

                // Check for large velocities
                var translation = h * v;
                if (Vector2.Dot(translation, translation) > Settings.MaxTranslationSquared)
                {
                    var ratio = Settings.MaxTranslation / translation.Length();
                    v *= ratio;
                }

                var rotation = h * w;
                if (rotation * rotation > Settings.MaxRotationSquared)
                {
                    var ratio = Settings.MaxRotation / Math.Abs(rotation);
                    w *= ratio;
                }

                // Integrate
                c += h * v;
                a += h * w;

                Positions[i].Center = c;
                Positions[i].Angle = a;
                Velocities[i].V = v;
                Velocities[i].W = w;
            }

            // Solve position constraints
            var positionSolved = false;
            for (var i = 0; i < step.PositionIterations; ++i)
            {
                var contactsOkay = contactSolver.SolvePositionConstraints();

                var jointsOkay = true;
                for (var j = 0; j < JointCount; ++j)
                {
                    var jointOkay = Joints[j].SolvePositionConstraints(in solverData);
                    jointsOkay = jointsOkay && jointOkay;
                }

                if (contactsOkay && jointsOkay)
                {
                    // Exit early if the position errors are small.
                    positionSolved = true;
                    break;
                }
            }

            // Copy state buffers back to the bodies
            for (var i = 0; i < BodyCount; ++i)
            {
                var body = Bodies[i];

                // Unbound: the position solver must not move a frozen axis either.
                if (body.FreezeX)
                {
                    Positions[i].Center.X = body.Sweep.C0.X;
                }

                if (body.FreezeY)
                {
                    Positions[i].Center.Y = body.Sweep.C0.Y;
                }

                body.Sweep.C = Positions[i].Center;
                body.Sweep.A = Positions[i].Angle;
                body.LinearVelocity = Velocities[i].V;
                body.AngularVelocity = Velocities[i].W;
                body.SynchronizeTransform();
            }

            Report(contactSolver.VelocityConstraints);

            if (allowSleep)
            {
                var minSleepTime = Settings.MaxFloat;

                // 线速度最小值平方
                float linTolSqr = Settings.LinearSleepTolerance * Settings.LinearSleepTolerance;

                // 角速度最小值平方
                float angTolSqr = Settings.AngularSleepTolerance * Settings.AngularSleepTolerance;

                for (var i = 0; i < BodyCount; ++i)
                {
                    var b = Bodies[i];
                    if (b.BodyType == BodyType.StaticBody) // 静态物体没有休眠
                    {
                        continue;
                    }

                    if (!b.Flags.IsSet(BodyFlags.AutoSleep)                              // 不允许休眠
                     || b.AngularVelocity * b.AngularVelocity > angTolSqr            // 或 角速度大于最小值
                     || Vector2.Dot(b.LinearVelocity, b.LinearVelocity) > linTolSqr) // 或 线速度大于最小值
                    {
                        b.SleepTime = 0.0f;
                        minSleepTime = 0.0f;
                    }
                    else
                    {
                        b.SleepTime += h;
                        minSleepTime = Math.Min(minSleepTime, b.SleepTime);
                    }
                }

                if (minSleepTime >= Settings.TimeToSleep && positionSolved)
                {
                    for (var i = 0; i < BodyCount; ++i)
                    {
                        var b = Bodies[i];
                        b.IsAwake = false;
                    }
                }
            }

            contactSolver.Reset();
        }

        private readonly ContactSolver _solveToiContactSolver = new ContactSolver();

        internal void SolveTOI(in TimeStep subStep, int toiIndexA, int toiIndexB)
        {
            Debug.Assert(toiIndexA < BodyCount);
            Debug.Assert(toiIndexB < BodyCount);

            // Initialize the body state.
            for (var i = 0; i < BodyCount; ++i)
            {
                var b = Bodies[i];
                Positions[i].Center = b.Sweep.C;
                Positions[i].Angle = b.Sweep.A;
                Velocities[i].V = b.LinearVelocity;
                Velocities[i].W = b.AngularVelocity;
            }

            var contactSolverDef = new ContactSolverDef(in subStep, BodyCount, ContactCount, Contacts, Positions, Velocities);
            var contactSolver = _solveToiContactSolver;
            contactSolver.Setup(in contactSolverDef);

            // Solve position constraints.
            for (var i = 0; i < subStep.PositionIterations; ++i)
            {
                var contactsOkay = contactSolver.SolveTOIPositionConstraints(toiIndexA, toiIndexB);
                if (contactsOkay)
                {
                    break;
                }
            }

#if FALSE
// Is the new position really safe?
            for (int i = 0; i < m_contactCount; ++i)
            {
                var c = m_contacts[i];
                var fA = c.FixtureA;
                var fB = c.FixtureB;

                var bA = fA.GetBody();
                var bB = fB.GetBody();

                int indexA = c.GetChildIndexA();
                int indexB = c.GetChildIndexB();

                b2DistanceInput input = new b2DistanceInput();
                input.proxyA.Set(fA.Shape, indexA);
                input.proxyB.Set(fB.Shape, indexB);
                input.transformA = bA.GetTransform();
                input.transformB = bB.GetTransform();
                input.useRadii = false;

                b2DistanceOutput output = new b2DistanceOutput();
                SimplexCache     cache = new SimplexCache {count = 0};
                DistanceAlgorithm.b2Distance(ref output, ref cache, ref input);

                if (output.distance.Equals(0) || cache.count == 3)
                {
                    cache.count += 0;
                }
            }
#endif

            // Leap of faith to new safe state.
            Bodies[toiIndexA].Sweep.C0 = Positions[toiIndexA].Center;
            Bodies[toiIndexA].Sweep.A0 = Positions[toiIndexA].Angle;
            Bodies[toiIndexB].Sweep.C0 = Positions[toiIndexB].Center;
            Bodies[toiIndexB].Sweep.A0 = Positions[toiIndexB].Angle;

            // No warm starting is needed for TOI events because warm
            // starting impulses were applied in the discrete solver.
            contactSolver.InitializeVelocityConstraints();

            // Solve velocity constraints.
            for (var i = 0; i < subStep.VelocityIterations; ++i)
            {
                contactSolver.SolveVelocityConstraints();
            }

            // Don't store the TOI contact forces for warm starting
            // because they can be quite large.

            var h = subStep.Dt;

            // Integrate positions
            for (var i = 0; i < BodyCount; ++i)
            {
                var c = Positions[i].Center;
                var a = Positions[i].Angle;
                var v = Velocities[i].V;
                var w = Velocities[i].W;

                // Check for large velocities
                var translation = h * v;
                if (Vector2.Dot(translation, translation) > Settings.MaxTranslationSquared)
                {
                    var ratio = Settings.MaxTranslation / translation.Length();
                    v *= ratio;
                }

                var rotation = h * w;
                if (rotation * rotation > Settings.MaxRotationSquared)
                {
                    var ratio = Settings.MaxRotation / Math.Abs(rotation);
                    w *= ratio;
                }

                // Integrate
                c += h * v;
                a += h * w;

                Positions[i].Center = c;
                Positions[i].Angle = a;
                Velocities[i].V = v;
                Velocities[i].W = w;

                // Sync bodies
                var body = Bodies[i];
                body.Sweep.C = c;
                body.Sweep.A = a;
                body.LinearVelocity = v;
                body.AngularVelocity = w;
                body.SynchronizeTransform();
            }

            Report(contactSolver.VelocityConstraints);
            contactSolver.Reset();
        }

        internal void Add(Body body)
        {
            Debug.Assert(BodyCount < Bodies.Length);
            body.IslandIndex = BodyCount;
            Bodies[BodyCount] = body;
            ++BodyCount;
        }

        internal void Add(Contact contact)
        {
            Debug.Assert(ContactCount < Contacts.Length);
            Contacts[ContactCount++] = contact;
        }

        internal void Add(Joint joint)
        {
            Debug.Assert(JointCount < Joints.Length);
            Joints[JointCount++] = joint;
        }

        private void Report(ContactVelocityConstraint[] constraints)
        {
            if (ContactListener == null)
            {
                return;
            }

            for (var i = 0; i < ContactCount; ++i)
            {
                var c = Contacts[i];
                ref readonly var vc = ref constraints[i];
                int pointCount = vc.PointCount;

                var impulse = new ContactImpulse { Count = pointCount };
                if (pointCount > 0)
                {
                    impulse.NormalImpulses.Value0 = vc.Points.Value0.NormalImpulse;
                    impulse.TangentImpulses.Value0 = vc.Points.Value0.TangentImpulse;
                    if (pointCount > 1)
                    {
                        impulse.NormalImpulses.Value1 = vc.Points.Value1.NormalImpulse;
                        impulse.TangentImpulses.Value1 = vc.Points.Value1.TangentImpulse;
                    }
                }

                ContactListener.PostSolve(c, in impulse);
            }
        }
    }
}
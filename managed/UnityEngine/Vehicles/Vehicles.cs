using System;
using System.Collections.Generic;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using UnityEngine;
using W = Unbound.Runtime.PhysicsWorld;

namespace Unbound.Runtime
{
    /// <summary>
    /// The vehicles WheelColliders make, as Unity has PhysX simulate them: every Rigidbody with
    /// wheels is a PxVehicleNoDrive (native/unbound_physx.cpp) whose suspension rays and update run
    /// before each physics step, with Unity's tire model; this side sets the wheels up from the
    /// components before the step and reads their state after it (measured:
    /// tests/projects/vehicles). Unity's set-up: the wheel's center is its position at full
    /// compression and targetPosition places the rest position along the travel; the suspension
    /// and the tire axes follow the body; the wheel object's scale scales radius and travel; forces
    /// apply at the resting wheel's base raised by forceAppPointDistance; 5 substeps below 5 m/s
    /// and 1 above by default; adding a wheel rebuilds the vehicle.
    /// </summary>
    internal static partial class Vehicles
    {
        static readonly Vector3 Up = Vector3.up, Right = Vector3.right;

        /// <summary>A body's vehicle.</summary>
        sealed class Vehicle
        {
            internal ulong Native;
            internal ulong Body;
            internal WheelCollider[] Wheels = Array.Empty<WheelCollider>();
            internal int ActiveCount;
            internal long WheelsVersion = -1;
            internal float Threshold = 5f;
            internal int Below = 5, Above = 1;
            // The mass and center of mass the sprung masses were shared for.
            internal float Mass = float.NaN;
            internal Vector3 Center;
        }

        static readonly ConditionalWeakTable<Rigidbody, Vehicle> s_Vehicles = new ConditionalWeakTable<Rigidbody, Vehicle>();
        static readonly List<Rigidbody> s_Bodies = new List<Rigidbody>();

        [StructLayout(LayoutKind.Sequential)]
        unsafe struct WheelDef
        {
            internal Vector3 Centre, Travel, ForcePoint;
            internal float Radius, Mass, DampingRate;
            internal float Spring, Damper, MaxCompression, MaxDroop, SprungMass;
            internal fixed float Forward[5];
            internal fixed float Sideways[5];
            internal uint LayerMask;
            internal int Enabled;
        }

        [StructLayout(LayoutKind.Sequential)]
        struct WheelState
        {
            internal int Grounded;
            internal float Omega, Jounce, Steer, RotationAngle;
            internal ulong Shape;
            internal Vector3 Point, Normal;
            internal float Force;
            internal Vector3 ForwardDir, SidewaysDir;
            internal float ForwardSlip, SidewaysSlip;
            internal float RawOmega;
        }

        const string Library = "unbound_physx";
        [LibraryImport(Library)] private static partial ulong ua3_vehicle_create(ulong body, int wheels);
        [LibraryImport(Library)] private static partial void ua3_vehicle_destroy(ulong vehicle);
        [LibraryImport(Library)] private static unsafe partial void ua3_vehicle_configure(ulong vehicle, WheelDef* wheels, int count, float threshold, int below, int above, int expansionLimited);
        [LibraryImport(Library)] private static partial void ua3_vehicle_inputs(ulong vehicle, int index, float motorTorque, float brakeTorque, float steer);
        [LibraryImport(Library)] private static partial void ua3_vehicle_set_wheel_speed(ulong vehicle, int index, float omega);
        [LibraryImport(Library)] private static partial int ua3_vehicle_state(ulong vehicle, int index, out WheelState state);
        [LibraryImport(Library)] private static unsafe partial void ua3_sprung_masses(int count, Vector3* positions, Vector3 centre, float mass, float* masses);

        // ------------------------------------------------------------------ set-up

        static float Scale(WheelCollider w) => Mathf.Abs(w.transform.lossyScale.y);

        /// <summary>The wheel's position in the body's frame at full compression (its center).</summary>
        static Vector3 BodyLocalTop(WheelCollider w, Rigidbody rb)
        {
            var world = w.transform.TransformPoint(w.m_Center);
            return Quaternion.Inverse(rb.transform.rotation) * (world - rb.transform.position);
        }

        static void Travel(WheelCollider c, out float radius, out float maxCompression, out float maxDroop)
        {
            float scale = Scale(c);
            radius = Mathf.Max(1e-5f, c.m_Radius * scale);
            float travel = Mathf.Max(0f, c.m_SuspensionDistance * scale);
            float target = Mathf.Clamp01(c.m_SuspensionSpring.targetPosition);
            // The rest position sits targetPosition of the way from full extension to the center.
            maxCompression = travel * (1f - target);
            maxDroop = travel * target;
        }

        static Rigidbody BodyOf(WheelCollider w) => w.m_Registered ? W.FindRigidbody(w) : null;

        /// <summary>The body's wheels in component order, disabled ones too.</summary>
        static WheelCollider[] WheelsOf(Rigidbody rb) => rb.GetComponentsInChildren<WheelCollider>(true);

        static Vehicle VehicleOf(Rigidbody rb) => s_Vehicles.GetValue(rb, _ => new Vehicle());

        static WheelCollider[] ActiveWheelsOf(Rigidbody rb)
        {
            var all = WheelsOf(rb);
            int count = 0;
            for (int i = 0; i < all.Length; i++)
                if (all[i].m_Registered) count++;
            if (count == 0) return Array.Empty<WheelCollider>();
            if (count == all.Length) return all;
            var active = new WheelCollider[count];
            int k = 0;
            for (int i = 0; i < all.Length; i++)
                if (all[i].m_Registered) active[k++] = all[i];
            return active;
        }

        static void DestroyNative(Vehicle v, Rigidbody rb)
        {
            if (v.Native != 0 && v.Body == rb.m_Body) ua3_vehicle_destroy(v.Native);
            v.Native = 0;
        }

        /// <summary>Updates the owning body's vehicle when a wheel becomes active: re-enabling a
        /// wheel already in a live vehicle keeps the body moving, whereas bringing a body from
        /// zero active wheels or adding a new wheel rebuilds the vehicle to rest state and shares
        /// sprung masses across the active wheels (measured on Unity 6000.0.71f1).</summary>
        internal static void OnWheelEnabled(WheelCollider w)
        {
            var rb = W.FindRigidbody(w);
            if (rb == null) return;
            var v = VehicleOf(rb);
            if (v.ActiveCount > 0 && Array.IndexOf(v.Wheels, w) >= 0)
            {
                v.ActiveCount++;
                w.m_VehicleBody = rb;
                return;
            }
            RebuildVehicle(rb, v, added: w);
        }

        /// <summary>Updates the owning body's vehicle when a wheel disables: while another wheel
        /// remains active the vehicle stays alive without redistributing sprung masses; disabling
        /// the last active wheel tears the native vehicle down (measured on Unity 6000.0.71f1).</summary>
        internal static void OnWheelDisabled(WheelCollider w)
        {
            // A disabled wheel leaves the vehicle: no ground, no spin, and its getter reports
            // sprungMass 0 while disabled (keeping m_SprungMass intact if re-enabled on the same
            // live vehicle).
            w.ResetDynamics();
            w.m_InAir = true;
            w.m_Simulated = false;
            var rb = w.m_VehicleBody;
            w.m_VehicleBody = null;
            if (rb == null || !s_Vehicles.TryGetValue(rb, out var v)) return;
            if (v.ActiveCount > 0) v.ActiveCount--;
            if (v.ActiveCount == 0)
            {
                DestroyNative(v, rb);
                v.Wheels = Array.Empty<WheelCollider>();
                v.WheelsVersion = -1;
            }
        }

        static void RebuildVehicle(Rigidbody rb, Vehicle v, WheelCollider added)
        {
            DestroyNative(v, rb);
            var active = ActiveWheelsOf(rb);
            v.Wheels = active;
            v.ActiveCount = active.Length;
            v.WheelsVersion = W.WheelTopologyVersion;
            for (int i = 0; i < active.Length; i++)
            {
                var c = active[i];
                c.m_VehicleBody = rb;
                c.m_Simulated = false;
                c.m_SprungMass = -1f;
                c.ResetDynamics();
                if (!ReferenceEquals(c, added))
                    c.m_MotorTorque = c.m_BrakeTorque = c.m_SteerAngle = 0f;
            }
            rb.ClearVelocityForVehicleReset();
            v.Mass = float.NaN;
            if (active.Length > 0 && !W.IsStepping)
                EnsureSprungMasses(rb, active[0], force: true);
        }

        // ------------------------------------------------------------------ sprung masses

        internal static float SprungMass(WheelCollider w)
        {
            var rb = BodyOf(w);
            if (rb == null) return w.m_SprungMass >= 0f ? w.m_SprungMass : 0f;
            EnsureSprungMasses(rb, w, force: false);
            return w.m_SprungMass;
        }

        /// <summary>Shares the body's mass anew when a wheel needs it or the mass or the center of
        /// mass changed (measured: a disabled wheel's share is not redistributed).</summary>
        static void EnsureSprungMasses(Rigidbody rb, WheelCollider any, bool force)
        {
            var vehicle = VehicleOf(rb);
            float mass = rb.mass;
            var center = rb.centerOfMass;
            if (!force && any.m_SprungMass >= 0f && mass == vehicle.Mass && center == vehicle.Center) return;
            vehicle.Mass = mass;
            vehicle.Center = center;
            ResetSprungMasses(rb);
        }

        /// <summary>The sprung masses of the body's enabled wheels (PhysX's computeSprungMasses).</summary>
        internal static void ResetSprungMasses(WheelCollider any)
        {
            var rb = BodyOf(any);
            if (rb != null) ResetSprungMasses(rb);
        }

        static unsafe void ResetSprungMasses(Rigidbody rb)
        {
            var wheels = ActiveWheelsOf(rb);
            if (wheels.Length == 0) return;
            var positions = new Vector3[wheels.Length];
            for (int i = 0; i < wheels.Length; i++) positions[i] = BodyLocalTop(wheels[i], rb);
            var masses = new float[wheels.Length];
            fixed (Vector3* p = positions)
            fixed (float* m = masses)
                ua3_sprung_masses(wheels.Length, p, rb.centerOfMass, rb.mass, m);
            for (int i = 0; i < wheels.Length; i++) wheels[i].m_SprungMass = masses[i];
        }

        // ------------------------------------------------------------------ queries

        internal static void ConfigureSubsteps(WheelCollider w, float threshold, int below, int above)
        {
            var rb = BodyOf(w);
            if (rb == null) return;
            var v = VehicleOf(rb);
            v.Threshold = threshold;
            v.Below = Math.Max(1, below);
            v.Above = Math.Max(1, above);
        }

        internal static void SetRotationSpeed(WheelCollider w, float omega)
        {
            var rb = BodyOf(w);
            if (rb == null || !s_Vehicles.TryGetValue(rb, out var v) || v.Native == 0) return;
            int index = Array.IndexOf(v.Wheels, w);
            if (index >= 0) ua3_vehicle_set_wheel_speed(v.Native, index, omega);
        }

        internal static void WorldPose(WheelCollider c, out Vector3 position, out Quaternion rotation)
        {
            var rb = BodyOf(c);
            if (rb == null)
            {
                position = c.transform.TransformPoint(c.m_Center);
                rotation = c.transform.rotation;
                return;
            }
            var t = rb.transform;
            Travel(c, out _, out float maxCompression, out _);
            float jounce = c.m_Simulated ? c.m_Jounce : 0f;
            var local = BodyLocalTop(c, rb) - Up * maxCompression + Up * jounce;
            position = t.position + t.rotation * local;
            float steer = c.m_Simulated ? c.m_PoseSteer : 0f;
            var q3 = QuaternionMath.AngleAxis(steer * Mathf.Rad2Deg, Up);
            var q4 = QuaternionMath.AngleAxis(c.m_RotationAngle * Mathf.Rad2Deg, q3 * Right);
            rotation = t.rotation * (q4 * q3);
        }

        // ------------------------------------------------------------------ the step

        /// <summary>Before the world steps: every body with wheels gets its vehicle set up for the step.</summary>
        internal static void Update(float dt)
        {
            s_Bodies.Clear();
            var wheels = W.WheelColliders;
            int count = wheels.Count;
            if (count == 0) return;
            for (int i = 0; i < count; i++)
            {
                var w = wheels[i];
                var rb = W.FindRigidbody(w);
                if (rb == null || rb.m_Body == 0 || s_Bodies.Contains(rb)) continue;
                s_Bodies.Add(rb);
            }
            for (int i = 0; i < s_Bodies.Count; i++)
            {
                var rb = s_Bodies[i];
                try { Prepare(rb); }
                catch (Exception e) { Debug.LogException(e, rb); }
            }
        }

        static unsafe void Prepare(Rigidbody rb)
        {
            var v = VehicleOf(rb);
            long wheelVer = W.WheelTopologyVersion;
            WheelCollider[] wheels = v.Wheels;
            bool needNative = v.Native == 0 || v.Body != rb.m_Body;
            if (needNative || v.WheelsVersion != wheelVer)
            {
                // Detect active wheels added/reparented before rb existed or while detached from v.Wheels.
                var active = ActiveWheelsOf(rb);
                bool topologyChanged = wheels.Length == 0 && active.Length > 0;
                for (int i = 0; !topologyChanged && i < active.Length; i++)
                    if (Array.IndexOf(wheels, active[i]) < 0) topologyChanged = true;
                for (int i = 0; !topologyChanged && i < wheels.Length; i++)
                {
                    var existing = wheels[i];
                    if (existing != null && !existing.m_Destroyed && existing.m_Registered
                        && !ReferenceEquals(W.FindRigidbody(existing), rb))
                        topologyChanged = true;
                }
                if (topologyChanged)
                {
                    DestroyNative(v, rb);
                    wheels = active;
                    v.Wheels = wheels;
                    v.ActiveCount = active.Length;
                    for (int i = 0; i < wheels.Length; i++)
                    {
                        wheels[i].m_VehicleBody = rb;
                        wheels[i].m_Simulated = false;
                        wheels[i].m_SprungMass = -1f;
                    }
                    needNative = true;
                }
                else
                {
                    int activeCount = 0;
                    for (int i = 0; i < wheels.Length; i++)
                    {
                        var existing = wheels[i];
                        if (existing != null && !existing.m_Destroyed && existing.m_Registered)
                        {
                            existing.m_VehicleBody = rb;
                            activeCount++;
                        }
                    }
                    v.ActiveCount = activeCount;
                }
                v.WheelsVersion = wheelVer;
            }
            if (needNative)
            {
                DestroyNative(v, rb);
                v.Native = wheels.Length > 0 ? ua3_vehicle_create(rb.m_Body, wheels.Length) : 0;
                v.Body = rb.m_Body;
                foreach (var w in wheels) if (w != null && !w.m_Destroyed) w.m_Simulated = false;
                if (v.Native == 0) return;
            }

            int n = wheels.Length;
            WheelCollider registered = null;
            bool needMasses = false;
            foreach (var w in wheels)
            {
                if (w == null || w.m_Destroyed || !w.m_Registered) continue;
                registered ??= w;
                if (w.m_SprungMass < 0f) needMasses = true;
            }
            if (registered != null && (needMasses || rb.mass != v.Mass || rb.centerOfMass != v.Center))
                EnsureSprungMasses(rb, registered, force: needMasses);

            var cm = rb.centerOfMass;
            uint baseMask = unchecked((uint)Physics.s_LayerCollisionMatrix[rb.gameObject.layer & 31]);
            uint bodyInclude = unchecked((uint)rb.m_IncludeLayers);
            uint bodyExclude = unchecked((uint)rb.m_ExcludeLayers);
            var defs = stackalloc WheelDef[n];
            bool expansionLimited = false;
            for (int i = 0; i < n; i++)
            {
                var c = wheels[i];
                WheelDef* d = defs + i;
                if (c == null || c.m_Destroyed)
                {
                    d->Centre = Vector3.zero;
                    d->Travel = -Up;
                    d->ForcePoint = Vector3.zero;
                    d->Radius = 0.5f;
                    d->Mass = 20f;
                    d->DampingRate = 0.25f;
                    d->Spring = 0f;
                    d->Damper = 0f;
                    d->MaxCompression = 0.15f;
                    d->MaxDroop = 0.15f;
                    d->SprungMass = 1e-5f;
                    d->LayerMask = 0;
                    d->Enabled = 0;
                    continue;
                }
                Travel(c, out float radius, out float maxCompression, out float maxDroop);
                var centre = BodyLocalTop(c, rb) - Up * maxCompression - cm;
                d->Centre = centre;
                d->Travel = -Up;
                d->ForcePoint = centre + Up * (c.m_ForceAppPointDistance - radius);
                d->Radius = radius;
                d->Mass = Mathf.Max(1e-5f, c.m_Mass);
                d->DampingRate = c.m_WheelDampingRate;
                d->Spring = c.m_SuspensionSpring.spring;
                d->Damper = c.m_SuspensionSpring.damper;
                d->MaxCompression = maxCompression;
                d->MaxDroop = maxDroop;
                d->SprungMass = Mathf.Max(1e-5f, c.m_SprungMass);
                Curve(d->Forward, c.m_ForwardFriction);
                Curve(d->Sideways, c.m_SidewaysFriction);
                d->LayerMask = (baseMask | unchecked((uint)c.m_IncludeLayers) | bodyInclude)
                    & ~(unchecked((uint)c.m_ExcludeLayers) | bodyExclude);
                d->Enabled = c.m_Registered ? 1 : 0;
                if (c.m_Registered) expansionLimited |= c.m_SuspensionExpansionLimited;
            }
            ua3_vehicle_configure(v.Native, defs, n, v.Threshold, v.Below, v.Above, expansionLimited ? 1 : 0);
            for (int i = 0; i < n; i++)
            {
                var c = wheels[i];
                if (c != null && !c.m_Destroyed && c.m_Registered)
                    ua3_vehicle_inputs(v.Native, i, c.m_MotorTorque, c.m_BrakeTorque, c.m_SteerAngle * Mathf.Deg2Rad);
            }
        }

        static unsafe void Curve(float* into, WheelFrictionCurve f)
        {
            into[0] = f.extremumSlip;
            into[1] = f.extremumValue;
            into[2] = f.asymptoteSlip;
            into[3] = f.asymptoteValue;
            into[4] = f.stiffness;
        }

        /// <summary>After the world's step: the wheels' state.</summary>
        internal static void AfterStep()
        {
            try
            {
                foreach (var rb in s_Bodies)
                {
                    if (rb == null || !s_Vehicles.TryGetValue(rb, out var v) || v.Native == 0) continue;
                    for (int i = 0; i < v.Wheels.Length; i++)
                    {
                        var c = v.Wheels[i];
                        if (c == null) continue;
                        bool simulated = ua3_vehicle_state(v.Native, i, out var s) != 0;
                        c.m_CorrectedOmega = s.Omega;
                        c.m_Omega = s.RawOmega;
                        c.m_RotationAngle = s.RotationAngle;
                        if (!simulated) continue;
                        c.m_Simulated = true;
                        c.m_Jounce = s.Jounce;
                        c.m_PoseSteer = s.Steer;
                        c.m_InAir = s.Grounded == 0;
                        c.m_Hit = new WheelHit
                        {
                            collider = s.Shape != 0 ? W.ColliderOf(s.Shape) : null,
                            point = s.Point,
                            normal = s.Normal,
                            force = s.Force,
                            forwardDir = s.ForwardDir,
                            sidewaysDir = s.SidewaysDir,
                            forwardSlip = s.ForwardSlip,
                            sidewaysSlip = s.SidewaysSlip,
                        };
                    }
                }
            }
            finally
            {
                s_Bodies.Clear();
            }
        }

        internal static void ClearDomainCaches()
        {
            s_Bodies.Clear();
            foreach (var entry in s_Vehicles)
            {
                var rb = entry.Key;
                var v = entry.Value;
                if (v.Native != 0 && v.Body != 0 && rb != null && v.Body == rb.m_Body)
                    ua3_vehicle_destroy(v.Native);
                v.Native = 0;
                v.Body = 0;
                v.Wheels = Array.Empty<WheelCollider>();
                v.WheelsVersion = -1;
            }
            s_Vehicles.Clear();
        }
    }
}

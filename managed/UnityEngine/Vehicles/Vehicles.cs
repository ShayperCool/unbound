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
            internal int LiveIndex = -1;
            internal bool PendingVelocityReset;
            internal long WheelsVersion = -1;
            internal int RigidbodiesVersion = -1;
            internal float Threshold = 5f;
            internal int Below = 5, Above = 1;
            // The mass and center of mass the sprung masses were shared for.
            internal float Mass = float.NaN;
            internal Vector3 Center;
            // Last configuration sent to ua3_vehicle_configure so unchanged FixedUpdate steps skip it.
            internal WheelDef[] LastDefs = Array.Empty<WheelDef>();
            internal bool Configured;
            internal float LastThreshold;
            internal int LastBelow, LastAbove;
            internal bool LastExpansionLimited;
            // Steady-state config & local-transform snapshot so unchanged moving vehicles skip
            // WheelDef reconstruction and Travel() hierarchy math altogether.
            internal bool HasConfigCache;
            internal Vector3 CachedRbLocalScale;
            internal uint CachedBaseMask;
            internal int CachedBodyInclude, CachedBodyExclude;
            internal WheelSnapshot[] CachedWheels = Array.Empty<WheelSnapshot>();
            internal LocalTransformSnapshot[] CachedChain = Array.Empty<LocalTransformSnapshot>();
            internal int CachedChainCount;
        }

        struct WheelSnapshot
        {
            internal Vector3 Center;
            internal float Radius;
            internal float SuspensionDistance;
            internal JointSpring SuspensionSpring;
            internal bool SuspensionExpansionLimited;
            internal float ForceAppPointDistance;
            internal float Mass;
            internal float WheelDampingRate;
            internal WheelFrictionCurve ForwardFriction;
            internal WheelFrictionCurve SidewaysFriction;
            internal float SprungMass;
            internal int IncludeLayers;
            internal int ExcludeLayers;
            internal bool Registered;
            internal bool Destroyed;
        }

        struct LocalTransformSnapshot
        {
            internal Transform Node;
            internal Transform ExpectedParent;
            internal Vector3 Pos;
            internal Quaternion Rot;
            internal Vector3 Scale;
        }

        internal static long s_ConfigureCallCount;
        internal static long s_PrepareDefRebuildCount;
        internal static long s_InputBatchCallCount;
        internal static long s_StateBatchCallCount;
        internal static long s_FindRigidbodyFullWalks;

        sealed class SpaceBodyCache
        {
            internal long WheelVersion = -1;
            internal int RigidbodiesVersion = -1;
            internal readonly Dictionary<WheelCollider, Rigidbody> ByWheel = new Dictionary<WheelCollider, Rigidbody>();
            internal readonly List<Rigidbody> UniqueBodies = new List<Rigidbody>();
            internal bool UniqueBodiesValid;
        }

        [UnsafeAccessor(UnsafeAccessorKind.Field, Name = "_version")]
        static extern ref int RigidbodyListVersion(List<Rigidbody> list);

        static readonly ConditionalWeakTable<Rigidbody, Vehicle> s_Vehicles = new ConditionalWeakTable<Rigidbody, Vehicle>();
        static readonly ConditionalWeakTable<W.Space, SpaceBodyCache> s_SpaceCaches = new ConditionalWeakTable<W.Space, SpaceBodyCache>();
        static readonly List<Rigidbody> s_Bodies = new List<Rigidbody>();
        static readonly List<Rigidbody> s_LiveVehicles = new List<Rigidbody>();
        static readonly List<ulong> s_PendingDestroyVehicles = new List<ulong>();
        static readonly List<WheelCollider> s_ActiveScratch = new List<WheelCollider>(8);
        static readonly HashSet<Rigidbody> s_BodySetScratch = new HashSet<Rigidbody>();
        static W.Space s_LastCacheSpace;
        static SpaceBodyCache s_LastSpaceCache;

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
        struct WheelInput
        {
            internal float MotorTorque;
            internal float BrakeTorque;
            internal float Steer;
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

        static WheelInput[] s_WheelInputScratch = Array.Empty<WheelInput>();
        static WheelState[] s_WheelStateScratch = Array.Empty<WheelState>();

        const string Library = "unbound_physx";
        [LibraryImport(Library)] private static partial ulong ua3_vehicle_create(ulong body, int wheels);
        [LibraryImport(Library)] private static partial void ua3_vehicle_destroy(ulong vehicle);
        [LibraryImport(Library)] private static unsafe partial void ua3_vehicle_configure(ulong vehicle, WheelDef* wheels, int count, float threshold, int below, int above, int expansionLimited);
        [LibraryImport(Library)] private static unsafe partial void ua3_vehicle_set_all_inputs(ulong vehicle, WheelInput* inputs, int count);
        [LibraryImport(Library)] private static partial void ua3_vehicle_set_wheel_speed(ulong vehicle, int index, float omega);
        [LibraryImport(Library)] private static unsafe partial int ua3_vehicle_get_all_states(ulong vehicle, WheelState* states, int count);
        [LibraryImport(Library)] private static unsafe partial void ua3_sprung_masses(int count, Vector3* positions, Vector3 centre, float mass, float* masses);

        // ------------------------------------------------------------------ set-up

        static float Scale(WheelCollider w) => Mathf.Abs(w.transform.lossyScale.y);

        static bool HasUnitScaleAncestors(Transform rbTransform)
        {
            for (var p = rbTransform.m_Parent; p != null; p = p.m_Parent)
            {
                var s = p.localScale;
                if (s.x != 1f || s.y != 1f || s.z != 1f) return false;
            }
            return true;
        }

        /// <summary>Computes a wheel's position in <paramref name="rb"/>'s unscaled frame and its
        /// world Y scale directly along the local parent chain from <paramref name="wheelTransform"/>
        /// to <paramref name="rbTransform"/> whenever <paramref name="rbTransform"/>'s ancestors have
        /// unit scale. Avoiding the world-space round-trip makes the result invariant to the body's
        /// world position and rotation so unchanged moving vehicles skip <c>ua3_vehicle_configure</c>.</summary>
        internal static bool TryLocalChain(Transform wheelTransform, Transform rbTransform, Vector3 center, out Vector3 localTop, out float scaleY)
        {
            localTop = default;
            scaleY = 0f;
            if (!HasUnitScaleAncestors(rbTransform)) return false;

            if (ReferenceEquals(wheelTransform, rbTransform))
            {
                var rs = rbTransform.localScale;
                localTop = Vector3.Scale(center, rs);
                scaleY = Mathf.Abs(rs.y);
                return true;
            }

            if (ReferenceEquals(wheelTransform.m_Parent, rbTransform))
            {
                var ws = wheelTransform.localScale;
                var wr = wheelTransform.localRotation;
                var rs = rbTransform.localScale;
                localTop = Vector3.Scale(rs, wheelTransform.localPosition + wr * Vector3.Scale(ws, center));
                if ((rs.x == rs.y && rs.y == rs.z)
                    || (wr.x == 0f && wr.y == 0f && wr.z == 0f))
                {
                    scaleY = Mathf.Abs(rs.y * ws.y);
                }
                else
                {
                    var m = Matrix4x4.Scale(rs) * Matrix4x4.TRS(Vector3.zero, wr, ws);
                    var reflected = Transform.ReflectRotation(wr, rs);
                    scaleY = Mathf.Abs((Matrix4x4.Rotate(Quaternion.Inverse(reflected)) * m).m11);
                }
                return true;
            }

            Vector3 p = center;
            bool simpleScale = true;
            bool anyRotatedBelow = false;
            float accumY = 1f;
            var rsAll = rbTransform.localScale;
            var cur = wheelTransform;
            int depth = 0;
            while (cur != null && !ReferenceEquals(cur, rbTransform))
            {
                if (++depth > 32) return false;
                var s = cur.localScale;
                var r = cur.localRotation;
                p = cur.localPosition + r * Vector3.Scale(s, p);
                if (simpleScale)
                {
                    if (anyRotatedBelow && (s.x != s.y || s.y != s.z))
                        simpleScale = false;
                    accumY *= s.y;
                    if (r.x != 0f || r.y != 0f || r.z != 0f)
                        anyRotatedBelow = true;
                }
                cur = cur.m_Parent;
            }
            if (!ReferenceEquals(cur, rbTransform)) return false;
            if (anyRotatedBelow && (rsAll.x != rsAll.y || rsAll.y != rsAll.z))
                simpleScale = false;
            localTop = Vector3.Scale(rsAll, p);
            if (simpleScale)
            {
                scaleY = Mathf.Abs(rsAll.y * accumY);
            }
            else
            {
                var mat = Matrix4x4.TRS(Vector3.zero, wheelTransform.localRotation, wheelTransform.localScale);
                var rot = wheelTransform.localRotation;
                for (var t = wheelTransform.m_Parent; !ReferenceEquals(t, rbTransform); t = t.m_Parent)
                {
                    mat = Matrix4x4.TRS(Vector3.zero, t.localRotation, t.localScale) * mat;
                    rot = t.localRotation * Transform.ReflectRotation(rot, t.localScale);
                }
                mat = Matrix4x4.Scale(rsAll) * mat;
                rot = Transform.ReflectRotation(rot, rsAll);
                scaleY = Mathf.Abs((Matrix4x4.Rotate(Quaternion.Inverse(rot)) * mat).m11);
            }
            return true;
        }

        /// <summary>The wheel's position in the body's frame at full compression (its center).</summary>
        static Vector3 BodyLocalTop(WheelCollider w, Rigidbody rb)
        {
            if (TryLocalChain(w.transform, rb.transform, w.m_Center, out var localTop, out _))
                return localTop;
            var world = w.transform.TransformPoint(w.m_Center);
            return Quaternion.Inverse(rb.transform.rotation) * (world - rb.transform.position);
        }

        static void Travel(WheelCollider c, Rigidbody rb, out Vector3 localTop, out float radius, out float maxCompression, out float maxDroop)
        {
            float scale;
            if (!TryLocalChain(c.transform, rb.transform, c.m_Center, out localTop, out scale))
            {
                var world = c.transform.TransformPoint(c.m_Center);
                localTop = Quaternion.Inverse(rb.transform.rotation) * (world - rb.transform.position);
                scale = Scale(c);
            }
            radius = Mathf.Max(1e-5f, c.m_Radius * scale);
            float travel = Mathf.Max(0f, c.m_SuspensionDistance * scale);
            float target = Mathf.Clamp01(c.m_SuspensionSpring.targetPosition);
            // The rest position sits targetPosition of the way from full extension to the center.
            maxCompression = travel * (1f - target);
            maxDroop = travel * target;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static SpaceBodyCache GetSpaceCache(W.Space space)
        {
            if (ReferenceEquals(space, s_LastCacheSpace) && s_LastSpaceCache != null)
                return s_LastSpaceCache;
            if (!s_SpaceCaches.TryGetValue(space, out var cache))
            {
                cache = new SpaceBodyCache();
                s_SpaceCaches.Add(space, cache);
            }
            if (ReferenceEquals(space, W.CurrentSpace))
            {
                s_LastCacheSpace = space;
                s_LastSpaceCache = cache;
            }
            return cache;
        }

        static SpaceBodyCache EnsureSpaceCacheCurrent(W.Space space, out long wheelVer, out int rbVer)
        {
            var cache = GetSpaceCache(space);
            wheelVer = W.WheelTopologyVersion;
            rbVer = RigidbodyListVersion(space.Rigidbodies);
            if (cache.WheelVersion != wheelVer || cache.RigidbodiesVersion != rbVer)
            {
                cache.ByWheel.Clear();
                cache.UniqueBodies.Clear();
                cache.UniqueBodiesValid = false;
                cache.WheelVersion = wheelVer;
                cache.RigidbodiesVersion = rbVer;
            }
            return cache;
        }

        /// <summary>Resolves the owning <see cref="Rigidbody"/> for <paramref name="w"/> using a
        /// per-space cache invalidated whenever wheel/parent topology (<see cref="W.WheelTopologyVersion"/>)
        /// or registered rigidbody membership (<c>Space.Rigidbodies</c>) changes.</summary>
        internal static Rigidbody FindRigidbodyCached(WheelCollider w)
        {
            if (w == null || w.m_Destroyed) return null;
            var space = w.m_Space ?? W.CurrentSpace;
            var cache = EnsureSpaceCacheCurrent(space, out _, out _);
            if (cache.ByWheel.TryGetValue(w, out var cached)
                && (cached == null || (!cached.m_Destroyed && cached.m_Registered)))
                return cached;
            s_FindRigidbodyFullWalks++;
            var resolved = W.FindRigidbody(w);
            cache.ByWheel[w] = resolved;
            return resolved;
        }

        static Rigidbody BodyOf(WheelCollider w) => w.m_Registered ? FindRigidbodyCached(w) : null;

        static Vehicle VehicleOf(Rigidbody rb)
        {
            if (s_Vehicles.TryGetValue(rb, out var v)) return v;
            v = new Vehicle();
            s_Vehicles.Add(rb, v);
            return v;
        }

        /// <summary>Collects currently registered wheels owned directly by <paramref name="rb"/>
        /// (excluding wheels under nested child Rigidbodies) in hierarchy order without allocating.</summary>
        static void CollectActiveWheels(Rigidbody rb, List<WheelCollider> into)
        {
            into.Clear();
            rb.GetComponentsInChildren<WheelCollider>(false, into);
            int write = 0;
            for (int i = 0; i < into.Count; i++)
            {
                var c = into[i];
                if (c != null && !c.m_Destroyed && c.m_Registered && ReferenceEquals(FindRigidbodyCached(c), rb))
                    into[write++] = c;
            }
            if (write < into.Count) into.RemoveRange(write, into.Count - write);
        }

        /// <summary>Counts registered wheels in <paramref name="wheels"/> still owned by
        /// <paramref name="rb"/>, clearing any destroyed entries along the way.</summary>
        static int CountOwnedActiveWheels(Rigidbody rb, WheelCollider[] wheels)
        {
            int count = 0;
            for (int i = 0; i < wheels.Length; i++)
            {
                var c = wheels[i];
                if (c == null) continue;
                if (c.m_Destroyed)
                {
                    wheels[i] = null;
                    continue;
                }
                if (c.m_Registered && ReferenceEquals(FindRigidbodyCached(c), rb)) count++;
            }
            return count;
        }

        static void RegisterLive(Rigidbody rb, Vehicle v)
        {
            if (v.LiveIndex >= 0) return;
            v.LiveIndex = s_LiveVehicles.Count;
            s_LiveVehicles.Add(rb);
        }

        static void UnregisterLiveAt(int idx)
        {
            int last = s_LiveVehicles.Count - 1;
            if (idx != last)
            {
                var moved = s_LiveVehicles[last];
                s_LiveVehicles[idx] = moved;
                if (moved != null && s_Vehicles.TryGetValue(moved, out var movedVehicle))
                    movedVehicle.LiveIndex = idx;
            }
            s_LiveVehicles.RemoveAt(last);
        }

        static void UnregisterLive(Vehicle v)
        {
            int idx = v.LiveIndex;
            if (idx < 0) return;
            UnregisterLiveAt(idx);
            v.LiveIndex = -1;
        }

        static void DrainPendingDestroy()
        {
            if (W.IsStepping || s_PendingDestroyVehicles.Count == 0) return;
            for (int i = 0; i < s_PendingDestroyVehicles.Count; i++)
                ua3_vehicle_destroy(s_PendingDestroyVehicles[i]);
            s_PendingDestroyVehicles.Clear();
        }

        static void DestroyNative(Vehicle v, Rigidbody rb)
        {
            UnregisterLive(v);
            if (v.Native != 0 && rb != null && v.Body == rb.m_Body)
            {
                if (W.IsStepping) s_PendingDestroyVehicles.Add(v.Native);
                else ua3_vehicle_destroy(v.Native);
            }
            v.Native = 0;
            v.Configured = false;
            v.HasConfigCache = false;
            v.CachedChainCount = 0;
        }

        /// <summary>Clears cached native vehicle state when its owning body is torn down
        /// (e.g. scene migration or body deactivation); ua3_body_destroy releases the native
        /// vehicle with the actor while preserving the body's velocity and wheel inputs.</summary>
        internal static void OnBodyDestroyed(Rigidbody rb)
        {
            if (rb == null || !s_Vehicles.TryGetValue(rb, out var v)) return;
            UnregisterLive(v);
            v.Native = 0;
            v.Body = 0;
            v.WheelsVersion = -1;
            v.RigidbodiesVersion = -1;
            v.Configured = false;
            v.HasConfigCache = false;
            v.CachedChainCount = 0;
        }

        /// <summary>Updates the owning body's vehicle when a wheel becomes active: re-enabling a
        /// wheel already in a live vehicle keeps the body moving, whereas bringing a body from
        /// zero active wheels or adding a new wheel rebuilds the vehicle to rest state and resets
        /// sprung masses across the active wheels (measured on Unity 6000.0.71f1).</summary>
        internal static void OnWheelEnabled(WheelCollider w)
        {
            var rb = FindRigidbodyCached(w);
            if (rb == null) return;
            var v = VehicleOf(rb);
            int ownedActive = CountOwnedActiveWheels(rb, v.Wheels);
            if (ownedActive > 1 && Array.IndexOf(v.Wheels, w) >= 0)
            {
                v.ActiveCount = ownedActive;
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
            if (w.m_Destroyed)
            {
                int idx = Array.IndexOf(v.Wheels, w);
                if (idx >= 0) v.Wheels[idx] = null;
            }
            v.ActiveCount = CountOwnedActiveWheels(rb, v.Wheels);
            if (v.ActiveCount == 0)
            {
                DestroyNative(v, rb);
                v.Wheels = Array.Empty<WheelCollider>();
                v.WheelsVersion = -1;
                v.RigidbodiesVersion = -1;
            }
        }

        static void RebuildVehicle(Rigidbody rb, Vehicle v, WheelCollider added)
        {
            DestroyNative(v, rb);
            CollectActiveWheels(rb, s_ActiveScratch);
            var active = s_ActiveScratch.Count > 0 ? s_ActiveScratch.ToArray() : Array.Empty<WheelCollider>();
            v.Wheels = active;
            v.ActiveCount = active.Length;
            v.WheelsVersion = W.WheelTopologyVersion;
            v.RigidbodiesVersion = RigidbodyListVersion((rb.m_Space ?? W.CurrentSpace).Rigidbodies);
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
            if (W.IsStepping)
            {
                v.PendingVelocityReset = true;
                if (!rb.m_IsKinematic)
                {
                    rb.m_PendingVelocity = Vector3.zero;
                    rb.m_PendingAngularVelocity = Vector3.zero;
                }
            }
            else
            {
                v.PendingVelocityReset = false;
                rb.ClearVelocityForVehicleReset();
            }
            // Sprung masses stay marked dirty (-1) so the first sprungMass read (after pending
            // chassis colliders flush) or Prepare() computes them once with the final centerOfMass.
            v.Mass = float.NaN;
        }

        // ------------------------------------------------------------------ sprung masses

        internal static float SprungMass(WheelCollider w)
        {
            var rb = BodyOf(w);
            if (rb == null) return w.m_SprungMass >= 0f ? w.m_SprungMass : 0f;
            EnsureSprungMasses(rb, w, force: false, flush: true);
            return w.m_SprungMass;
        }

        /// <summary>Shares the body's mass anew when a wheel needs it or the mass or the center of
        /// mass changed (measured: a disabled wheel's share is not redistributed).</summary>
        static void EnsureSprungMasses(Rigidbody rb, WheelCollider any, bool force, bool flush)
        {
            if (flush && !W.IsStepping) W.Flush();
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
            if (rb != null)
            {
                if (!W.IsStepping) W.Flush();
                ResetSprungMasses(rb);
            }
        }

        static unsafe void ResetSprungMasses(Rigidbody rb)
        {
            CollectActiveWheels(rb, s_ActiveScratch);
            int count = s_ActiveScratch.Count;
            if (count == 0) return;
            if (count <= 64)
            {
                var positions = stackalloc Vector3[count];
                var masses = stackalloc float[count];
                for (int i = 0; i < count; i++) positions[i] = BodyLocalTop(s_ActiveScratch[i], rb);
                ua3_sprung_masses(count, positions, rb.centerOfMass, rb.mass, masses);
                for (int i = 0; i < count; i++) s_ActiveScratch[i].m_SprungMass = masses[i];
            }
            else
            {
                var positions = new Vector3[count];
                for (int i = 0; i < count; i++) positions[i] = BodyLocalTop(s_ActiveScratch[i], rb);
                var masses = new float[count];
                fixed (Vector3* p = positions)
                fixed (float* m = masses)
                    ua3_sprung_masses(count, p, rb.centerOfMass, rb.mass, m);
                for (int i = 0; i < count; i++) s_ActiveScratch[i].m_SprungMass = masses[i];
            }
            // Invalidate disabled wheels on the same vehicle so a later re-enable does not keep
            // a stale sprung mass computed for an older body mass or center of mass.
            if (s_Vehicles.TryGetValue(rb, out var v))
            {
                v.HasConfigCache = false;
                var all = v.Wheels;
                for (int i = 0; i < all.Length; i++)
                {
                    var w = all[i];
                    if (w != null && !w.m_Destroyed && !w.m_Registered) w.m_SprungMass = -1f;
                }
            }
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
            Travel(c, rb, out var localTop, out _, out float maxCompression, out _);
            float jounce = c.m_Simulated ? c.m_Jounce : 0f;
            var local = localTop - Up * maxCompression + Up * jounce;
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
            DrainPendingDestroy();
            s_Bodies.Clear();
            var wheels = W.WheelColliders;
            if (wheels.Count == 0 && s_LiveVehicles.Count == 0) return;
            var currentSpace = W.CurrentSpace;
            var cache = EnsureSpaceCacheCurrent(currentSpace, out long wheelVer, out int rbVer);
            if (!cache.UniqueBodiesValid)
            {
                cache.UniqueBodies.Clear();
                s_BodySetScratch.Clear();
                int count = wheels.Count;
                for (int i = 0; i < count; i++)
                {
                    var w = wheels[i];
                    if (w == null || w.m_Destroyed) continue;
                    if (!cache.ByWheel.TryGetValue(w, out var rb) || (rb != null && (rb.m_Destroyed || !rb.m_Registered)))
                    {
                        s_FindRigidbodyFullWalks++;
                        rb = W.FindRigidbody(w);
                        cache.ByWheel[w] = rb;
                    }
                    if (rb != null && s_BodySetScratch.Add(rb))
                        cache.UniqueBodies.Add(rb);
                }
                s_BodySetScratch.Clear();
                cache.UniqueBodiesValid = true;
            }
            var uniqueBodies = cache.UniqueBodies;
            for (int i = 0; i < uniqueBodies.Count; i++)
            {
                var rb = uniqueBodies[i];
                if (rb != null && !rb.m_Destroyed && rb.m_Registered && rb.m_Body != 0)
                    s_Bodies.Add(rb);
            }
            if (s_LiveVehicles.Count > 0)
            {
                for (int i = s_LiveVehicles.Count - 1; i >= 0; i--)
                {
                    var rb = s_LiveVehicles[i];
                    if (rb == null || !s_Vehicles.TryGetValue(rb, out var v))
                    {
                        UnregisterLiveAt(i);
                        continue;
                    }
                    if (rb.m_Destroyed || rb.m_Body == 0 || !rb.m_Registered)
                    {
                        DestroyNative(v, rb);
                        v.Wheels = Array.Empty<WheelCollider>();
                        v.ActiveCount = 0;
                        v.WheelsVersion = -1;
                        v.RigidbodiesVersion = -1;
                        continue;
                    }
                    if (ReferenceEquals(rb.m_Space, currentSpace)
                        && (v.WheelsVersion != wheelVer || v.RigidbodiesVersion != rbVer)
                        && !s_Bodies.Contains(rb))
                    {
                        // All active wheels were reparented away from this body: tear down the
                        // orphaned native vehicle so it stops casting rays or applying forces.
                        DestroyNative(v, rb);
                        v.Wheels = Array.Empty<WheelCollider>();
                        v.ActiveCount = 0;
                        v.WheelsVersion = wheelVer;
                        v.RigidbodiesVersion = rbVer;
                    }
                }
            }
            for (int i = 0; i < s_Bodies.Count; i++)
            {
                var rb = s_Bodies[i];
                try { Prepare(rb); }
                catch (Exception e) { Debug.LogException(e, rb); }
            }
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static bool ExactFloat(float a, float b) =>
            BitConverter.SingleToInt32Bits(a) == BitConverter.SingleToInt32Bits(b);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static bool ExactVec3(Vector3 a, Vector3 b) =>
            BitConverter.SingleToInt32Bits(a.x) == BitConverter.SingleToInt32Bits(b.x)
            && BitConverter.SingleToInt32Bits(a.y) == BitConverter.SingleToInt32Bits(b.y)
            && BitConverter.SingleToInt32Bits(a.z) == BitConverter.SingleToInt32Bits(b.z);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static bool ExactQuat(Quaternion a, Quaternion b) =>
            BitConverter.SingleToInt32Bits(a.x) == BitConverter.SingleToInt32Bits(b.x)
            && BitConverter.SingleToInt32Bits(a.y) == BitConverter.SingleToInt32Bits(b.y)
            && BitConverter.SingleToInt32Bits(a.z) == BitConverter.SingleToInt32Bits(b.z)
            && BitConverter.SingleToInt32Bits(a.w) == BitConverter.SingleToInt32Bits(b.w);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static bool ExactFriction(in WheelFrictionCurve a, in WheelFrictionCurve b) =>
            ExactFloat(a.extremumSlip, b.extremumSlip)
            && ExactFloat(a.extremumValue, b.extremumValue)
            && ExactFloat(a.asymptoteSlip, b.asymptoteSlip)
            && ExactFloat(a.asymptoteValue, b.asymptoteValue)
            && ExactFloat(a.stiffness, b.stiffness);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static bool ExactSpring(in JointSpring a, in JointSpring b) =>
            ExactFloat(a.spring, b.spring)
            && ExactFloat(a.damper, b.damper)
            && ExactFloat(a.targetPosition, b.targetPosition);

        static bool IsConfigCacheCurrent(Vehicle v, Rigidbody rb, WheelCollider[] wheels, uint baseMask, int bodyInclude, int bodyExclude)
        {
            int n = wheels.Length;
            if (!v.Configured || !v.HasConfigCache || v.CachedWheels.Length != n) return false;
            if (!ExactFloat(v.LastThreshold, v.Threshold) || v.LastBelow != v.Below || v.LastAbove != v.Above) return false;
            if (baseMask != v.CachedBaseMask || bodyInclude != v.CachedBodyInclude || bodyExclude != v.CachedBodyExclude) return false;
            var rbTransform = rb.transform;
            if (rbTransform.m_Parent != null) return false;
            if (!ExactVec3(rbTransform.m_LocalScale, v.CachedRbLocalScale)) return false;
            if (!ExactFloat(rb.mass, v.Mass) || !ExactVec3(rb.centerOfMass, v.Center)) return false;

            var cachedWheels = v.CachedWheels;
            for (int i = 0; i < n; i++)
            {
                var c = wheels[i];
                ref readonly var snap = ref cachedWheels[i];
                bool destroyed = c == null || c.m_Destroyed;
                if (destroyed != snap.Destroyed) return false;
                if (destroyed) continue;
                if (c.m_Registered != snap.Registered
                    || c.m_IncludeLayers != snap.IncludeLayers
                    || c.m_ExcludeLayers != snap.ExcludeLayers
                    || c.m_SuspensionExpansionLimited != snap.SuspensionExpansionLimited
                    || !ExactVec3(c.m_Center, snap.Center)
                    || !ExactFloat(c.m_Radius, snap.Radius)
                    || !ExactFloat(c.m_SuspensionDistance, snap.SuspensionDistance)
                    || !ExactSpring(in c.m_SuspensionSpring, in snap.SuspensionSpring)
                    || !ExactFloat(c.m_ForceAppPointDistance, snap.ForceAppPointDistance)
                    || !ExactFloat(c.m_Mass, snap.Mass)
                    || !ExactFloat(c.m_WheelDampingRate, snap.WheelDampingRate)
                    || !ExactFriction(in c.m_ForwardFriction, in snap.ForwardFriction)
                    || !ExactFriction(in c.m_SidewaysFriction, in snap.SidewaysFriction)
                    || !ExactFloat(c.m_SprungMass, snap.SprungMass))
                    return false;
                if (c.m_Registered && c.m_SprungMass < 0f) return false;
            }

            var chain = v.CachedChain;
            int chainCount = v.CachedChainCount;
            for (int i = 0; i < chainCount; i++)
            {
                ref readonly var entry = ref chain[i];
                var node = entry.Node;
                if (!ReferenceEquals(node.m_Parent, entry.ExpectedParent)) return false;
                if (!ExactVec3(node.GetLocalPosition(), entry.Pos)
                    || !ExactQuat(node.m_LocalRotation, entry.Rot)
                    || !ExactVec3(node.m_LocalScale, entry.Scale))
                    return false;
            }
            return true;
        }

        static bool TryCaptureConfigCache(Vehicle v, Rigidbody rb, WheelCollider[] wheels, uint baseMask, int bodyInclude, int bodyExclude)
        {
            var rbTransform = rb.transform;
            if (!v.Configured || rbTransform.m_Parent != null)
            {
                v.HasConfigCache = false;
                v.CachedChainCount = 0;
                return false;
            }
            int n = wheels.Length;
            if (v.CachedWheels.Length != n)
                v.CachedWheels = n > 0 ? new WheelSnapshot[n] : Array.Empty<WheelSnapshot>();
            int chainCount = 0;
            for (int i = 0; i < n; i++)
            {
                var c = wheels[i];
                bool destroyed = c == null || c.m_Destroyed;
                if (destroyed)
                {
                    v.CachedWheels[i] = new WheelSnapshot { Destroyed = true };
                    continue;
                }
                v.CachedWheels[i] = new WheelSnapshot
                {
                    Center = c.m_Center,
                    Radius = c.m_Radius,
                    SuspensionDistance = c.m_SuspensionDistance,
                    SuspensionSpring = c.m_SuspensionSpring,
                    SuspensionExpansionLimited = c.m_SuspensionExpansionLimited,
                    ForceAppPointDistance = c.m_ForceAppPointDistance,
                    Mass = c.m_Mass,
                    WheelDampingRate = c.m_WheelDampingRate,
                    ForwardFriction = c.m_ForwardFriction,
                    SidewaysFriction = c.m_SidewaysFriction,
                    SprungMass = c.m_SprungMass,
                    IncludeLayers = c.m_IncludeLayers,
                    ExcludeLayers = c.m_ExcludeLayers,
                    Registered = c.m_Registered,
                    Destroyed = false,
                };
                var cur = c.transform;
                int depth = 0;
                while (cur != null && !ReferenceEquals(cur, rbTransform))
                {
                    if (++depth > 32)
                    {
                        v.HasConfigCache = false;
                        v.CachedChainCount = 0;
                        return false;
                    }
                    bool seen = false;
                    for (int k = 0; k < chainCount; k++)
                    {
                        if (ReferenceEquals(v.CachedChain[k].Node, cur))
                        {
                            seen = true;
                            break;
                        }
                    }
                    if (!seen)
                    {
                        if (chainCount == v.CachedChain.Length)
                        {
                            int newCap = Math.Max(4, v.CachedChain.Length * 2);
                            Array.Resize(ref v.CachedChain, newCap);
                        }
                        v.CachedChain[chainCount++] = new LocalTransformSnapshot
                        {
                            Node = cur,
                            ExpectedParent = cur.m_Parent,
                            Pos = cur.GetLocalPosition(),
                            Rot = cur.m_LocalRotation,
                            Scale = cur.m_LocalScale,
                        };
                    }
                    cur = cur.m_Parent;
                }
                if (!ReferenceEquals(cur, rbTransform))
                {
                    v.HasConfigCache = false;
                    v.CachedChainCount = 0;
                    return false;
                }
            }
            v.CachedRbLocalScale = rbTransform.m_LocalScale;
            v.CachedBaseMask = baseMask;
            v.CachedBodyInclude = bodyInclude;
            v.CachedBodyExclude = bodyExclude;
            v.CachedChainCount = chainCount;
            v.HasConfigCache = true;
            return true;
        }

        static unsafe void SendAllInputs(Vehicle v, WheelCollider[] wheels)
        {
            int n = wheels.Length;
            if (n == 0) return;
            if (n <= 32)
            {
                var inputs = stackalloc WheelInput[n];
                bool anyEnabled = false;
                for (int i = 0; i < n; i++)
                {
                    var c = wheels[i];
                    if (c != null && !c.m_Destroyed && c.m_Registered)
                    {
                        inputs[i] = new WheelInput
                        {
                            MotorTorque = c.m_MotorTorque,
                            BrakeTorque = c.m_BrakeTorque,
                            Steer = c.m_SteerAngle * Mathf.Deg2Rad,
                            Enabled = 1,
                        };
                        anyEnabled = true;
                    }
                    else
                    {
                        inputs[i] = default;
                    }
                }
                if (anyEnabled)
                {
                    ua3_vehicle_set_all_inputs(v.Native, inputs, n);
                    s_InputBatchCallCount++;
                }
                return;
            }
            if (s_WheelInputScratch.Length < n) s_WheelInputScratch = new WheelInput[n];
            bool any = false;
            for (int i = 0; i < n; i++)
            {
                var c = wheels[i];
                if (c != null && !c.m_Destroyed && c.m_Registered)
                {
                    s_WheelInputScratch[i] = new WheelInput
                    {
                        MotorTorque = c.m_MotorTorque,
                        BrakeTorque = c.m_BrakeTorque,
                        Steer = c.m_SteerAngle * Mathf.Deg2Rad,
                        Enabled = 1,
                    };
                    any = true;
                }
                else
                {
                    s_WheelInputScratch[i] = default;
                }
            }
            if (any)
            {
                fixed (WheelInput* p = s_WheelInputScratch)
                    ua3_vehicle_set_all_inputs(v.Native, p, n);
                s_InputBatchCallCount++;
            }
        }

        static unsafe void Prepare(Rigidbody rb)
        {
            Transform.SyncJobs();
            var v = VehicleOf(rb);
            if (v.PendingVelocityReset)
            {
                v.PendingVelocityReset = false;
                rb.ClearVelocityForVehicleReset();
            }
            long wheelVer = W.WheelTopologyVersion;
            int rbVer = RigidbodyListVersion((rb.m_Space ?? W.CurrentSpace).Rigidbodies);
            WheelCollider[] wheels = v.Wheels;
            bool needNative = v.Native == 0 || v.Body != rb.m_Body;
            if (needNative || v.WheelsVersion != wheelVer || v.RigidbodiesVersion != rbVer)
            {
                // Detect active wheels added/reparented before rb existed or while detached from v.Wheels.
                CollectActiveWheels(rb, s_ActiveScratch);
                int activeCount = s_ActiveScratch.Count;
                bool topologyChanged = wheels.Length == 0 && activeCount > 0;
                for (int i = 0; !topologyChanged && i < activeCount; i++)
                    if (Array.IndexOf(wheels, s_ActiveScratch[i]) < 0) topologyChanged = true;
                for (int i = 0; !topologyChanged && i < wheels.Length; i++)
                {
                    var existing = wheels[i];
                    if (existing == null) continue;
                    if (existing.m_Destroyed)
                    {
                        wheels[i] = null;
                        continue;
                    }
                    if (existing.m_Registered && !ReferenceEquals(FindRigidbodyCached(existing), rb))
                        topologyChanged = true;
                }
                if (topologyChanged)
                {
                    DestroyNative(v, rb);
                    wheels = activeCount > 0 ? s_ActiveScratch.ToArray() : Array.Empty<WheelCollider>();
                    v.Wheels = wheels;
                    v.ActiveCount = activeCount;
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
                    for (int i = 0; i < activeCount; i++)
                        s_ActiveScratch[i].m_VehicleBody = rb;
                    v.ActiveCount = activeCount;
                }
                v.WheelsVersion = wheelVer;
                v.RigidbodiesVersion = rbVer;
            }
            if (needNative)
            {
                DestroyNative(v, rb);
                v.Native = wheels.Length > 0 ? ua3_vehicle_create(rb.m_Body, wheels.Length) : 0;
                v.Body = rb.m_Body;
                if (v.Native != 0) RegisterLive(rb, v);
                foreach (var w in wheels) if (w != null && !w.m_Destroyed) w.m_Simulated = false;
                if (v.Native == 0) return;
            }

            int n = wheels.Length;
            uint baseMask = unchecked((uint)Physics.s_LayerCollisionMatrix[rb.gameObject.layer & 31]);
            int bodyIncludeRaw = rb.m_IncludeLayers;
            int bodyExcludeRaw = rb.m_ExcludeLayers;

            if (IsConfigCacheCurrent(v, rb, wheels, baseMask, bodyIncludeRaw, bodyExcludeRaw))
            {
                SendAllInputs(v, wheels);
                return;
            }

            s_PrepareDefRebuildCount++;
            WheelCollider registered = null;
            bool needMasses = false;
            foreach (var w in wheels)
            {
                if (w == null || w.m_Destroyed || !w.m_Registered) continue;
                registered ??= w;
                if (w.m_SprungMass < 0f) needMasses = true;
            }
            if (registered != null && (needMasses || rb.mass != v.Mass || rb.centerOfMass != v.Center))
                EnsureSprungMasses(rb, registered, force: needMasses, flush: false);

            var cm = rb.centerOfMass;
            uint bodyInclude = unchecked((uint)bodyIncludeRaw);
            uint bodyExclude = unchecked((uint)bodyExcludeRaw);
            var defs = stackalloc WheelDef[n];
            bool expansionLimited = false;
            for (int i = 0; i < n; i++)
            {
                var c = wheels[i];
                WheelDef* d = defs + i;
                if (c == null || c.m_Destroyed)
                {
                    *d = default;
                    d->Travel = -Up;
                    d->Radius = 0.5f;
                    d->Mass = 20f;
                    d->DampingRate = 0.25f;
                    d->MaxCompression = 0.15f;
                    d->MaxDroop = 0.15f;
                    d->SprungMass = 1e-5f;
                    continue;
                }
                Travel(c, rb, out var localTop, out float radius, out float maxCompression, out float maxDroop);
                var centre = localTop - Up * maxCompression - cm;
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
            bool configChanged = !v.Configured
                || v.LastDefs.Length != n
                || BitConverter.SingleToInt32Bits(v.LastThreshold) != BitConverter.SingleToInt32Bits(v.Threshold)
                || v.LastBelow != v.Below
                || v.LastAbove != v.Above
                || v.LastExpansionLimited != expansionLimited;
            if (!configChanged && n > 0)
            {
                var currBytes = MemoryMarshal.AsBytes(new ReadOnlySpan<WheelDef>(defs, n));
                var prevBytes = MemoryMarshal.AsBytes(v.LastDefs.AsSpan(0, n));
                configChanged = !currBytes.SequenceEqual(prevBytes);
            }
            if (configChanged)
            {
                ua3_vehicle_configure(v.Native, defs, n, v.Threshold, v.Below, v.Above, expansionLimited ? 1 : 0);
                s_ConfigureCallCount++;
                if (v.LastDefs.Length != n) v.LastDefs = n > 0 ? new WheelDef[n] : Array.Empty<WheelDef>();
                if (n > 0) new ReadOnlySpan<WheelDef>(defs, n).CopyTo(v.LastDefs);
                v.Configured = true;
                v.LastThreshold = v.Threshold;
                v.LastBelow = v.Below;
                v.LastAbove = v.Above;
                v.LastExpansionLimited = expansionLimited;
            }
            TryCaptureConfigCache(v, rb, wheels, baseMask, bodyIncludeRaw, bodyExcludeRaw);
            SendAllInputs(v, wheels);
        }

        static unsafe void Curve(float* into, WheelFrictionCurve f)
        {
            into[0] = f.extremumSlip;
            into[1] = f.extremumValue;
            into[2] = f.asymptoteSlip;
            into[3] = f.asymptoteValue;
            into[4] = f.stiffness;
        }

        static unsafe void ApplyStates(WheelCollider[] wheels, WheelState* states, int count, int simulatedCount)
        {
            for (int i = 0; i < count; i++)
            {
                var c = wheels[i];
                if (c == null || c.m_Destroyed || !c.m_Registered) continue;
                ref readonly var s = ref states[i];
                c.m_CorrectedOmega = s.Omega;
                c.m_Omega = s.RawOmega;
                c.m_RotationAngle = s.RotationAngle;
                if (i >= simulatedCount) continue;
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

        /// <summary>After the world's step: the wheels' state.</summary>
        internal static unsafe void AfterStep()
        {
            try
            {
                DrainPendingDestroy();
                var stackStates = stackalloc WheelState[32];
                for (int b = 0; b < s_Bodies.Count; b++)
                {
                    var rb = s_Bodies[b];
                    if (rb == null || !s_Vehicles.TryGetValue(rb, out var v) || v.Native == 0) continue;
                    var wheels = v.Wheels;
                    int n = wheels.Length;
                    if (n == 0) continue;
                    if (n <= 32)
                    {
                        int simulatedCount = ua3_vehicle_get_all_states(v.Native, stackStates, n);
                        s_StateBatchCallCount++;
                        ApplyStates(wheels, stackStates, n, simulatedCount);
                    }
                    else
                    {
                        if (s_WheelStateScratch.Length < n) s_WheelStateScratch = new WheelState[n];
                        fixed (WheelState* p = s_WheelStateScratch)
                        {
                            int simulatedCount = ua3_vehicle_get_all_states(v.Native, p, n);
                            s_StateBatchCallCount++;
                            ApplyStates(wheels, p, n, simulatedCount);
                        }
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
            s_LiveVehicles.Clear();
            s_ActiveScratch.Clear();
            s_BodySetScratch.Clear();
            s_WheelInputScratch = Array.Empty<WheelInput>();
            s_WheelStateScratch = Array.Empty<WheelState>();
            s_SpaceCaches.Clear();
            s_LastCacheSpace = null;
            s_LastSpaceCache = null;
            for (int i = 0; i < s_PendingDestroyVehicles.Count; i++)
                ua3_vehicle_destroy(s_PendingDestroyVehicles[i]);
            s_PendingDestroyVehicles.Clear();
            foreach (var entry in s_Vehicles)
            {
                var rb = entry.Key;
                var v = entry.Value;
                if (v.Native != 0 && v.Body != 0 && rb != null && v.Body == rb.m_Body)
                    ua3_vehicle_destroy(v.Native);
                v.Native = 0;
                v.Body = 0;
                v.Wheels = Array.Empty<WheelCollider>();
                v.ActiveCount = 0;
                v.LiveIndex = -1;
                v.PendingVelocityReset = false;
                v.WheelsVersion = -1;
                v.RigidbodiesVersion = -1;
                v.Configured = false;
                v.HasConfigCache = false;
                v.CachedChainCount = 0;
                v.CachedWheels = Array.Empty<WheelSnapshot>();
                v.CachedChain = Array.Empty<LocalTransformSnapshot>();
                v.LastDefs = Array.Empty<WheelDef>();
            }
            s_Vehicles.Clear();
        }
    }
}

using System.Collections.Generic;
using System.Runtime.InteropServices;
using UnityEngine;
using PL = UnityEngine.PlayerLoop;

namespace Unbound.Runtime
{
    /// <summary>
    /// The cloths: one NvCloth solver (native/unbound_cloth.cpp) stepped after the frame's scripts
    /// (PostLateUpdate.PhysicsSkinnedClothBeginUpdate) by the fixed time step, once per physics step
    /// the frame ran (measured: a cloth's step is 0.02 s at 60 frames per second, some frames none).
    /// </summary>
    internal static class ClothWorld
    {
        // Dedicated cloth acceleration RNG (independent of UnityEngine.Random; measured on Unity 6000.0.71f1,
        // tests/projects/clothrandomaccel). Initial seed 49415 (0xc107).
        internal const int ClothRandInitialSeed = 49415;
        static readonly List<Cloth> s_Cloths = new List<Cloth>();
        internal static bool HasAny => s_Cloths.Count > 0;
        static readonly List<Cloth> s_StepCloths = new List<Cloth>();
        static Random.State s_ClothRand = Random.State.FromSeed(ClothRandInitialSeed);
        static bool s_Registered;
        static int s_Steps;
        static float s_AccumulatedDt;

        internal static Vector3 SampleClothAcceleration(Vector3 externalAcceleration, Vector3 randomAcceleration)
        {
            float ux = s_ClothRand.NextValue();
            float uy = s_ClothRand.NextValue();
            float uz = s_ClothRand.NextValue();
            return new Vector3(
                (1f - ux) * randomAcceleration.x - ux * randomAcceleration.x + externalAcceleration.x,
                (1f - uy) * randomAcceleration.y - uy * randomAcceleration.y + externalAcceleration.y,
                (1f - uz) * randomAcceleration.z - uz * randomAcceleration.z + externalAcceleration.z);
        }

        internal static void ResetClothRandom() => s_ClothRand = Random.State.FromSeed(ClothRandInitialSeed);

        internal static void EnsureRegistered()
        {
            if (s_Registered) return;
            s_Registered = true;
            PlayerLoopDriver.Register(typeof(PL.FixedUpdate.PhysicsFixedUpdate), () =>
            {
                s_Steps++;
                s_AccumulatedDt += Time.fixedDeltaTime;
            });
            PlayerLoopDriver.Register(typeof(PL.PostLateUpdate.PhysicsSkinnedClothBeginUpdate), Step);
        }

        internal static void Add(Cloth cloth)
        {
            EnsureRegistered();
            if (s_Cloths.Contains(cloth)) return;
            s_Cloths.Add(cloth);
            // Created at its first step, from the pose then (a scale set after adding counts).
            cloth.Release();
            cloth.m_SetupPending = true;
        }

        internal static void Remove(Cloth cloth)
        {
            s_Cloths.Remove(cloth);
            cloth.Release();
        }

        internal static void Reset()
        {
            foreach (var cloth in s_Cloths) cloth.Release();
            s_Cloths.Clear();
            s_Steps = 0;
            s_AccumulatedDt = 0f;
            ResetClothRandom();
        }

        internal static void ResolveInterCollisionParams(out float distance, out float stiffness, out int iterations)
        {
            if (Compat.ClothInterCollisionMeasured)
            {
                Physics.EnsureSettings();
                float rawDist = Physics.interCollisionDistance;
                float rawStiff = Physics.interCollisionStiffness;
                distance = float.IsFinite(rawDist) && rawDist > 0f ? rawDist : 0f;
                stiffness = float.IsFinite(rawStiff) && rawStiff > 0f ? (rawStiff > 1f ? 1f : rawStiff) : 0f;
                iterations = Physics.interCollisionSettingsToggle ? 1 : 0;
            }
            else
            {
                if (Physics.interCollisionSettingsToggle)
                    Stubs.Ignored("UnityEngine.Physics.interCollisionSettingsToggle", "cloth inter-collision is unmeasured for this Unity release family");
                distance = 0f;
                stiffness = 0f;
                iterations = 0;
            }
        }

        internal static void ResolveStepSchedule(int steps, float accumulatedDt, float fixedDeltaTime, out int iterations, out float dt)
        {
            if (Compat.ClothInterCollisionMeasured)
            {
                iterations = 1;
                dt = accumulatedDt;
            }
            else
            {
                iterations = steps;
                dt = fixedDeltaTime;
            }
        }

        static unsafe void Step()
        {
            int steps = s_Steps;
            float accumulatedDt = s_AccumulatedDt;
            s_Steps = 0;
            s_AccumulatedDt = 0f;
            if (steps == 0 || s_Cloths.Count == 0) return;
            ResolveInterCollisionParams(out float icDist, out float icStiff, out int icIter);
            if (Compat.ClothInterCollisionMeasured)
            {
                fixed (int* matrix = Physics.s_LayerCollisionMatrix)
                    ClothNative.uac_set_layer_collision_matrix(matrix);
            }
            ClothNative.uac_inter_collision(icDist, icStiff, icIter);
            s_StepCloths.Clear();
            s_StepCloths.AddRange(s_Cloths);
            try
            {
                // Matches Unity 6000.0.71f1 (tests/projects/clothrandomaccel multi_step.*):
                // accumulated FixedUpdate delta time runs a single cloth update per frame
                // (sampling randomAcceleration once per frame). Unmeasured releases keep
                // the previous per-fixed-step loop.
                ResolveStepSchedule(steps, accumulatedDt, Time.fixedDeltaTime, out int iterations, out float dt);
                for (int k = 0; k < iterations; k++)
                {
                    bool any = false;
                    for (int i = 0; i < s_StepCloths.Count; i++)
                    {
                        var cloth = s_StepCloths[i];
                        if (cloth.m_SetupPending && cloth.ShouldSimulate) cloth.Setup();
                        bool simulate = cloth.m_Native != 0 && cloth.ShouldSimulate;
                        if (cloth.m_Native != 0 && cloth.m_NativeSimulated != simulate)
                        {
                            ClothNative.uac_cloth_set_simulated(cloth.m_Native, simulate ? 1 : 0);
                            cloth.m_NativeSimulated = simulate;
                        }
                        if (!simulate) continue;
                        cloth.BeforeStep();
                        any = true;
                    }
                    if (!any) return;
                    ClothNative.uac_simulate(dt);
                    for (int i = 0; i < s_StepCloths.Count; i++)
                    {
                        var cloth = s_StepCloths[i];
                        if (cloth.m_Native == 0 || !cloth.ShouldSimulate) continue;
                        cloth.Fade(dt);
                        cloth.AfterStep();
                        if (cloth.m_FadedOut)
                        {
                            cloth.m_FadedOut = false;
                            cloth.enabled = false;
                        }
                    }
                }
            }
            finally
            {
                s_StepCloths.Clear();
            }
        }
    }

    /// <summary>The flat C API of native/unbound_cloth.cpp (in the unbound_physx library).</summary>
    internal static unsafe partial class ClothNative
    {
        const string Library = "unbound_physx";

        [StructLayout(LayoutKind.Sequential)]
        internal struct Params
        {
            internal Vector3 Gravity;
            internal Vector3 Damping;
            internal Vector3 LinearDrag;
            internal Vector3 AngularDrag;
            internal Vector3 LinearInertia;
            internal Vector3 AngularInertia;
            internal Vector3 CentrifugalInertia;
            internal float SolverFrequency;
            internal float StiffnessFrequency;
            internal float StretchStiffness;
            internal float ShearStiffness;
            internal float BendStiffness;
            internal float TetherStiffness;
            internal float TetherScale;
            internal float Friction;
            internal float CollisionMassScale;
            internal int ContinuousCollision;
            internal float SelfCollisionDistance;
            internal float SelfCollisionStiffness;
            internal float SleepThreshold;
            internal float MotionConstraintStiffness;
        }

        [LibraryImport(Library)] internal static partial ulong uac_cloth_create(float* particles, int count, uint* triangles, int triangleCount, Vector3 gravity, int geodesicTethers);
        [LibraryImport(Library)] internal static partial void uac_cloth_destroy(ulong cloth);
        [LibraryImport(Library)] internal static partial void uac_cloth_configure(ulong cloth, in Params p);
        [LibraryImport(Library)] internal static partial void uac_cloth_set_frame(ulong cloth, Vector3 position, Quaternion rotation);
        [LibraryImport(Library)] internal static partial void uac_cloth_teleport(ulong cloth, Vector3 position, Quaternion rotation);
        [LibraryImport(Library)] internal static partial void uac_cloth_clear_inertia(ulong cloth);
        [LibraryImport(Library)] internal static partial void uac_cloth_set_particle_acceleration(ulong cloth, Vector3 accel, int clear);
        [LibraryImport(Library)] internal static partial void uac_cloth_motion_constraints(ulong cloth, float* values, int count);
        [LibraryImport(Library)] internal static partial void uac_cloth_separation_constraints(ulong cloth, float* values, int count);
        [LibraryImport(Library)] internal static partial void uac_cloth_collision(ulong cloth, float* spheres, int sphereCount, uint* capsules, int capsuleCount);
        [LibraryImport(Library)] internal static partial void uac_cloth_virtual_particles(ulong cloth, uint* indices, int count, float* weights, int weightCount);
        [LibraryImport(Library)] internal static partial void uac_cloth_self_collision_indices(ulong cloth, uint* indices, int count);
        [LibraryImport(Library)] internal static partial void uac_cloth_set_particles(ulong cloth, float* values, int count, int previousToo);
        [LibraryImport(Library)] internal static partial int uac_cloth_particles(ulong cloth, float* output, int capacity);
        [LibraryImport(Library)] internal static partial void uac_cloth_set_simulated(ulong cloth, int simulated);
        [LibraryImport(Library)] internal static partial void uac_simulate(float dt);
        [LibraryImport(Library)] internal static partial void uac_cloth_set_layer(ulong cloth, int layer);
        [LibraryImport(Library)] internal static partial void uac_set_layer_collision_matrix(int* matrix);
        [LibraryImport(Library)] internal static partial void uac_inter_collision(float distance, float stiffness, int iterations);
    }
}

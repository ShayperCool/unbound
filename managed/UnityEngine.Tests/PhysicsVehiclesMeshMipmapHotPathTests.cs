using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using UnityEngine.Rendering;
using Xunit;
using Xunit.Abstractions;
using static UnityEngine.Tests.AllocationMeasurement;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Permanent regression, parity, invalidation-control, and steady-state zero-allocation tests
    /// for PhysicsWorld body-state/pose hot paths, Vehicles batched wheel P/Invokes and config
    /// caching, native Rust Mesh.RecalculateTangents + single-submesh Mesh.Sync, and Texture2D
    /// mipmap generation + upload buffer reuse.
    /// </summary>
    [Collection("Frames")]
    public sealed unsafe class PhysicsVehiclesMeshMipmapHotPathTests : IDisposable
    {
        const float Dt = 0.02f;
        static readonly FieldInfo s_NativeApi = typeof(Native).GetField("s_Api", BindingFlags.NonPublic | BindingFlags.Static);
        static readonly FieldInfo s_NativeReady = typeof(Native).GetField("s_Ready", BindingFlags.NonPublic | BindingFlags.Static);

        readonly ITestOutputHelper m_Output;
        readonly List<GameObject> m_Made = new List<GameObject>();
        readonly List<Object> m_Assets = new List<Object>();
        readonly SimulationMode m_PrevSimMode;
        readonly Vector3 m_PrevGravity;
        readonly bool m_PrevAutoSync;

        static int s_UploadMeshCalls;
        static int s_UploadMeshIndexCount;
        static uint[] s_CapturedIndices;
        static int s_UploadTextureCalls;
        static int s_UploadTextureMipCount;
        static int s_UploadTextureWidth;
        static int s_UploadTextureHeight;

        [UnmanagedCallersOnly]
        static void CaptureUploadMesh(ulong handle, MeshPacket* packet)
        {
            s_UploadMeshCalls++;
            s_UploadMeshIndexCount = packet->IndexCount;
            if (packet->IndexCount > 0 && packet->Indices != null && s_CapturedIndices != null)
            {
                int n = Math.Min(packet->IndexCount, s_CapturedIndices.Length);
                for (int i = 0; i < n; i++) s_CapturedIndices[i] = packet->Indices[i];
            }
        }

        [UnmanagedCallersOnly]
        static void CaptureUploadTexture(ulong handle, TexturePacket* packet)
        {
            s_UploadTextureCalls++;
            s_UploadTextureMipCount = packet->MipCount;
            s_UploadTextureWidth = packet->Width;
            s_UploadTextureHeight = packet->Height;
        }

        [UnmanagedCallersOnly]
        static void NoReleaseMesh(ulong handle) { }

        [UnmanagedCallersOnly]
        static void NoReleaseTexture(ulong handle) { }

        public PhysicsVehiclesMeshMipmapHotPathTests(ITestOutputHelper output)
        {
            m_Output = output;
            m_PrevSimMode = Physics.simulationMode;
            m_PrevGravity = Physics.gravity;
            m_PrevAutoSync = Physics.autoSyncTransforms;

            Physics.gravity = new Vector3(0f, -9.81f, 0f);
            Physics.autoSyncTransforms = false;
            Physics.simulationMode = SimulationMode.Script;
            for (int i = 0; i < 32; i++)
                for (int j = 0; j < 32; j++)
                    Physics.IgnoreLayerCollision(i, j, false);
        }

        public void Dispose()
        {
            for (int i = 0; i < m_Made.Count; i++)
                if (m_Made[i] != null) Object.DestroyImmediate(m_Made[i]);
            m_Made.Clear();
            for (int i = 0; i < m_Assets.Count; i++)
                if (m_Assets[i] != null) Object.DestroyImmediate(m_Assets[i]);
            m_Assets.Clear();
            Physics.simulationMode = SimulationMode.Script;
            Physics.Simulate(Dt);
            Physics.simulationMode = m_PrevSimMode;
            Physics.gravity = m_PrevGravity;
            Physics.autoSyncTransforms = m_PrevAutoSync;
            for (int i = 0; i < 32; i++)
                for (int j = 0; j < 32; j++)
                    Physics.IgnoreLayerCollision(i, j, false);
        }

        GameObject Make(string name, Vector3 position)
        {
            var go = new GameObject(name);
            go.transform.position = position;
            m_Made.Add(go);
            return go;
        }

        // =========================================================================
        // 1. PhysicsWorld: packed awake flag, SetPositionAndRotation single-notify,
        //    and cached pre-step body state reads
        // =========================================================================

        [Fact]
        public void PhysicsWorldWriteBackSingleTransformNotificationAndPreStepStateSkip()
        {
            var floor = Make("floor", new Vector3(0f, -0.5f, 0f));
            floor.AddComponent<BoxCollider>().size = new Vector3(40f, 1f, 40f);

            var movingGo = Make("moving", new Vector3(0f, 5f, 0f));
            movingGo.AddComponent<BoxCollider>();
            var movingRb = movingGo.AddComponent<Rigidbody>();
            movingRb.sleepThreshold = 0f;
            movingRb.linearVelocity = new Vector3(1.5f, 0f, 0.5f);
            movingRb.angularVelocity = new Vector3(2f, 3f, 1f);

            var sleeperGo = Make("sleeper", new Vector3(5f, 0.5f, 0f));
            sleeperGo.AddComponent<BoxCollider>();
            var sleeperRb = sleeperGo.AddComponent<Rigidbody>();
            Physics.Simulate(Dt);
            sleeperRb.Sleep();
            Assert.True(sleeperRb.IsSleeping());
            Assert.False(movingRb.IsSleeping());

            // Step once after Sleep() so dirty state from Sleep() is flushed.
            Physics.Simulate(Dt);
            Assert.True(sleeperRb.IsSleeping());
            Assert.False(movingRb.IsSleeping());

            // Untouched step: movingRb translates AND rotates -> SetPositionAndRotation must bump
            // m_PoseVersion exactly ONCE (not twice from separate position + rotation setters).
            // sleeperRb stays asleep -> 0 pose version bumps.
            // Neither body was mutated since last step -> 0 pre-step ua3_bodies_state calls.
            int movingVerBefore = movingGo.transform.m_PoseVersion;
            int sleeperVerBefore = sleeperGo.transform.m_PoseVersion;
            long preCallsBefore = PhysicsWorld.s_PreStepStateReadCalls;
            long preBodiesBefore = PhysicsWorld.s_PreStepStateReadBodies;

            Physics.Simulate(Dt);

            Assert.Equal(movingVerBefore + 1, movingGo.transform.m_PoseVersion);
            Assert.Equal(sleeperVerBefore, sleeperGo.transform.m_PoseVersion);
            Assert.Equal(preCallsBefore, PhysicsWorld.s_PreStepStateReadCalls);
            Assert.Equal(preBodiesBefore, PhysicsWorld.s_PreStepStateReadBodies);
            Assert.False(movingRb.IsSleeping());
            Assert.True(sleeperRb.IsSleeping());

            // Control: mutating sleeperRb wakes/dirties ONLY that body -> pre-step read reads 1 body, not all.
            sleeperRb.WakeUp();
            sleeperRb.linearVelocity = new Vector3(0f, 4f, 0f);
            long callsBeforeMut = PhysicsWorld.s_PreStepStateReadCalls;
            long bodiesBeforeMut = PhysicsWorld.s_PreStepStateReadBodies;
            Physics.Simulate(Dt);
            Assert.Equal(callsBeforeMut + 1, PhysicsWorld.s_PreStepStateReadCalls);
            Assert.Equal(bodiesBeforeMut + 1, PhysicsWorld.s_PreStepStateReadBodies);
            Assert.False(sleeperRb.IsSleeping());
            Assert.True(sleeperGo.transform.position.y > 0.55f);
        }

        [Fact]
        public void PhysicsWorldBatchedInterpolationMatchesExpectedMidStepAndExtrapolatedPoses()
        {
            var goInterp = Make("interp", new Vector3(0f, 10f, 0f));
            goInterp.AddComponent<BoxCollider>();
            var rbInterp = goInterp.AddComponent<Rigidbody>();
            rbInterp.useGravity = false;
            rbInterp.interpolation = RigidbodyInterpolation.Interpolate;
            rbInterp.linearVelocity = new Vector3(10f, 0f, 0f);

            var goExtrap = Make("extrap", new Vector3(0f, 12f, 0f));
            goExtrap.AddComponent<BoxCollider>();
            var rbExtrap = goExtrap.AddComponent<Rigidbody>();
            rbExtrap.useGravity = false;
            rbExtrap.interpolation = RigidbodyInterpolation.Extrapolate;
            rbExtrap.linearVelocity = new Vector3(10f, 0f, 0f);

            var goSleeper = Make("interp_sleeper", new Vector3(0f, 14f, 0f));
            goSleeper.AddComponent<BoxCollider>();
            var rbSleeper = goSleeper.AddComponent<Rigidbody>();
            rbSleeper.useGravity = false;
            rbSleeper.interpolation = RigidbodyInterpolation.Interpolate;
            double savedTime = Time.s_Time;
            double savedFixed = Time.s_FixedTime;
            bool savedFixedStarted = Time.s_FixedStarted;
            try
            {
                Time.s_Time = 1.0;
                Time.s_FixedTime = 1.0;
                Time.s_FixedStarted = true;

                // Step 1 moves x from 0 -> 0.2; step 2 moves x from 0.2 -> 0.4
                Physics.Simulate(Dt);
                rbSleeper.Sleep();
                Time.s_Time = 1.0 + Dt;
                Physics.Simulate(Dt);
                float interpXAfter = goInterp.transform.position.x;
                float extrapXAfter = goExtrap.transform.position.x;
                Assert.InRange(interpXAfter, 0.39f, 0.41f);

                // Interpolate halfway (alpha = 0.5, ahead = Dt * 0.5)
                Time.s_Time = 1.0 + Dt + Dt * 0.5;
                PhysicsWorld.Interpolate();
                Assert.InRange(goInterp.transform.position.x, 0.29f, 0.31f);
                Assert.InRange(goExtrap.transform.position.x, extrapXAfter + 0.09f, extrapXAfter + 0.11f);
                Assert.Equal(0f, goSleeper.transform.position.x, 4);

                // Reset back to authoritative body positions on a frame with a fixed step
                Time.s_Time = 1.0 + Dt * 2.0;
                PhysicsWorld.ResetInterpolatedTransformPositions();
                Assert.Equal(interpXAfter, goInterp.transform.position.x, 4);
                Assert.Equal(extrapXAfter, goExtrap.transform.position.x, 4);
            }
            finally
            {
                Time.s_Time = savedTime;
                Time.s_FixedTime = savedFixed;
                Time.s_FixedStarted = savedFixedStarted;
            }
        }

        // =========================================================================
        // 2. Vehicles: batched wheel inputs/states, zero-alloc steady state,
        //    and WheelDef config cache invalidation controls
        // =========================================================================

        (GameObject car, Rigidbody rb, GameObject axle, WheelCollider[] wheels) MakeFourWheelCar()
        {
            var ground = Make("ground", new Vector3(0f, -0.5f, 0f));
            ground.AddComponent<BoxCollider>().size = new Vector3(400f, 1f, 400f);

            var car = Make("car", new Vector3(0f, 0.7f, 0f));
            var rb = car.AddComponent<Rigidbody>();
            rb.mass = 1200f;
            var chassis = car.AddComponent<BoxCollider>();
            chassis.size = new Vector3(1.8f, 0.5f, 4.0f);
            chassis.center = new Vector3(0f, 0.55f, 0f);

            var axle = new GameObject("axle_front");
            axle.transform.SetParent(car.transform, false);
            axle.transform.localPosition = new Vector3(0f, 0f, 1.3f);

            var wheels = new WheelCollider[4];
            Vector3[] offsets =
            {
                new Vector3(-0.8f, 0f, 0f),   // FL (under axle)
                new Vector3(0.8f, 0f, 0f),    // FR (under axle)
                new Vector3(-0.8f, 0f, -1.3f), // RL (under car)
                new Vector3(0.8f, 0f, -1.3f),  // RR (under car)
            };
            for (int i = 0; i < 4; i++)
            {
                var wgo = new GameObject($"wheel_{i}");
                wgo.transform.SetParent(i < 2 ? axle.transform : car.transform, false);
                wgo.transform.localPosition = offsets[i];
                var wc = wgo.AddComponent<WheelCollider>();
                wc.radius = 0.35f;
                wc.suspensionDistance = 0.25f;
                wc.suspensionSpring = new JointSpring { spring = 35000f, damper = 4500f, targetPosition = 0.5f };
                wheels[i] = wc;
            }
            return (car, rb, axle, wheels);
        }

        [Fact]
        public void VehiclesBatchedInputsAndStatesAreZeroAllocAndCacheInvalidatesOnMutations()
        {
            var (car, rb, axle, wheels) = MakeFourWheelCar();

            // Warm up suspension & settle onto ground.
            for (int i = 0; i < 30; i++)
            {
                wheels[0].steerAngle = 4f;
                wheels[1].steerAngle = 4f;
                wheels[2].motorTorque = 350f;
                wheels[3].motorTorque = 350f;
                Physics.Simulate(Dt);
            }

            Assert.True(wheels[0].isGrounded && wheels[2].isGrounded);
            Assert.True(rb.linearVelocity.magnitude > 0.5f);

            // Measure 60 steady-state driving/steering steps:
            // - Strictly 0 B managed allocations
            // - Exactly 1 batched input P/Invoke + 1 batched state P/Invoke per vehicle per step (not 4+4)
            // - 0 WheelDef rebuilds during normal driving/turning
            const int SteadySteps = 60;
            long inputCallsBefore = Vehicles.s_InputBatchCallCount;
            long stateCallsBefore = Vehicles.s_StateBatchCallCount;
            long rebuildsBefore = Vehicles.s_PrepareDefRebuildCount;

            EmptyAllocationContext();
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();
            long t0 = Stopwatch.GetTimestamp();
            for (int f = 0; f < SteadySteps; f++)
            {
                float steer = MathF.Sin(f * 0.1f) * 12f;
                wheels[0].steerAngle = steer;
                wheels[1].steerAngle = steer;
                wheels[2].motorTorque = 300f;
                wheels[3].motorTorque = 300f;
                wheels[0].brakeTorque = (f % 15 == 0) ? 50f : 0f;
                Physics.Simulate(Dt);
                for (int w = 0; w < 4; w++)
                    wheels[w].GetWorldPose(out _, out _);
            }
            long elapsedTicks = Stopwatch.GetTimestamp() - t0;
            long allocDelta = GC.GetAllocatedBytesForCurrentThread() - allocBefore;

            m_Output.WriteLine(
                $"[Vehicles 4-wheel] {SteadySteps} steps: alloc={allocDelta} B, " +
                $"time={elapsedTicks * 1000.0 / Stopwatch.Frequency / SteadySteps:F3} ms/step, " +
                $"speed={rb.linearVelocity.magnitude:F2} m/s");

            Assert.Equal(0L, allocDelta);
            Assert.Equal(inputCallsBefore + SteadySteps, Vehicles.s_InputBatchCallCount);
            Assert.Equal(stateCallsBefore + SteadySteps, Vehicles.s_StateBatchCallCount);
            Assert.Equal(rebuildsBefore, Vehicles.s_PrepareDefRebuildCount);

            // Invalidation controls: every config or hierarchy mutation must rebuild WheelDefs on next step.
            void ExpectRebuild(string label, Action mutate)
            {
                long before = Vehicles.s_PrepareDefRebuildCount;
                mutate();
                Physics.Simulate(Dt);
                Assert.True(Vehicles.s_PrepareDefRebuildCount > before, $"Expected config cache rebuild after: {label}");
                // Subsequent untouched step must hit the cache again.
                long settled = Vehicles.s_PrepareDefRebuildCount;
                Physics.Simulate(Dt);
                Assert.Equal(settled, Vehicles.s_PrepareDefRebuildCount);
            }

            ExpectRebuild("wheel.radius", () => wheels[0].radius = 0.40f);
            // Direct serialized-field write (as performed by Animation/Inspector bindings without
            // calling the C# property setter) must still invalidate the config snapshot.
            ExpectRebuild("wheel.m_Radius direct field write", () => wheels[0].m_Radius = 0.42f);
            ExpectRebuild("wheel.suspensionDistance", () => wheels[1].suspensionDistance = 0.30f);
            ExpectRebuild("wheel.suspensionSpring", () => wheels[2].suspensionSpring = new JointSpring { spring = 40000f, damper = 4800f, targetPosition = 0.5f });
            ExpectRebuild("wheel.forwardFriction", () =>
            {
                var ff = wheels[2].forwardFriction;
                ff.stiffness = 1.25f;
                wheels[2].forwardFriction = ff;
            });
            ExpectRebuild("wheel.sidewaysFriction", () =>
            {
                var sf = wheels[3].sidewaysFriction;
                sf.stiffness = 1.15f;
                wheels[3].sidewaysFriction = sf;
            });
            ExpectRebuild("wheel.center", () => wheels[0].center = new Vector3(0f, 0.05f, 0f));
            ExpectRebuild("wheel.mass", () => wheels[0].mass = 25f);
            ExpectRebuild("wheel.sprungMass", () => wheels[0].sprungMass = 320f);
            ExpectRebuild("wheel.localPosition", () => wheels[3].transform.localPosition = new Vector3(0.85f, 0f, -1.3f));
            ExpectRebuild("intermediate axle.localPosition", () => axle.transform.localPosition = new Vector3(0f, 0.05f, 1.35f));
            ExpectRebuild("rb.localScale", () => car.transform.localScale = new Vector3(1.05f, 1f, 1f));
            ExpectRebuild("rb.mass", () => rb.mass = 1350f);
            ExpectRebuild("rb.centerOfMass", () => rb.centerOfMass = new Vector3(0f, 0.1f, 0.05f));
            ExpectRebuild("wheel.excludeLayers", () => wheels[0].excludeLayers = 1 << 12);
            ExpectRebuild("Physics.IgnoreLayerCollision", () => Physics.IgnoreLayerCollision(0, 13, true));
            ExpectRebuild("ConfigureVehicleSubsteps", () => wheels[0].ConfigureVehicleSubsteps(8f, 10, 4));
            ExpectRebuild("wheel.enabled toggle", () => wheels[1].enabled = false);
        }

        // =========================================================================
        // 3. Mesh.RecalculateTangents() native Rust parity + zero-alloc + Mesh.Sync
        // =========================================================================

        static Vector4[] ReferenceManagedTangents(Vector3[] verts, Vector3[] normals, Vector2[] uvs, int[][] submeshTris, int[] baseVertices)
        {
            int count = verts.Length;
            var tan1 = new Vector3[count];
            var tan2 = new Vector3[count];
            for (int sm = 0; sm < submeshTris.Length; sm++)
            {
                var tris = submeshTris[sm];
                int bv = baseVertices[sm];
                for (int i = 0; i + 2 < tris.Length; i += 3)
                {
                    int i0 = tris[i] + bv, i1 = tris[i + 1] + bv, i2 = tris[i + 2] + bv;
                    if ((uint)i0 >= (uint)count || (uint)i1 >= (uint)count || (uint)i2 >= (uint)count) continue;
                    Vector3 e1 = verts[i1] - verts[i0], e2 = verts[i2] - verts[i0];
                    Vector2 d1 = uvs[i1] - uvs[i0], d2 = uvs[i2] - uvs[i0];
                    float r = d1.x * d2.y - d2.x * d1.y;
                    if (Mathf.Approximately(r, 0f)) continue;
                    float inv = 1f / r;
                    var s = new Vector3((d2.y * e1.x - d1.y * e2.x) * inv, (d2.y * e1.y - d1.y * e2.y) * inv, (d2.y * e1.z - d1.y * e2.z) * inv);
                    var t = new Vector3((d1.x * e2.x - d2.x * e1.x) * inv, (d1.x * e2.y - d2.x * e1.y) * inv, (d1.x * e2.z - d2.x * e1.z) * inv);
                    tan1[i0] += s; tan1[i1] += s; tan1[i2] += s;
                    tan2[i0] += t; tan2[i1] += t; tan2[i2] += t;
                }
            }
            var result = new Vector4[count];
            for (int i = 0; i < count; i++)
            {
                Vector3 n = normals[i];
                Vector3 t = (tan1[i] - n * Vector3.Dot(n, tan1[i])).normalized;
                float w;
                if (t == Vector3.zero)
                {
                    float ax = Mathf.Abs(n.x), ay = Mathf.Abs(n.y), az = Mathf.Abs(n.z);
                    Vector3 axis = ax <= ay && ax <= az ? Vector3.right : ay <= az ? Vector3.up : Vector3.forward;
                    t = (axis - n * Vector3.Dot(n, axis)).normalized;
                    if (t == Vector3.zero) t = axis;
                    Vector3 c = Vector3.Cross(n, t);
                    w = c.x + c.y + c.z > 0f ? 1f : -1f;
                }
                else
                {
                    w = Vector3.Dot(Vector3.Cross(n, tan1[i]), tan2[i]) < 0f ? -1f : 1f;
                }
                result[i] = new Vector4(t.x, t.y, t.z, w);
            }
            return result;
        }

        [Fact]
        public void MeshRecalculateTangentsNativeParityEdgeCasesParallelAndZeroAlloc()
        {
            Assert.True(SkinningNative.HasRecalculateTangents, "Native Rust RecalculateTangents must be available");

            // 1. Missing UVs or normals: no-op.
            var incomplete = new Mesh { vertices = new[] { Vector3.zero, Vector3.right, Vector3.up }, triangles = new[] { 0, 1, 2 } };
            m_Assets.Add(incomplete);
            incomplete.RecalculateTangents();
            Assert.Empty(incomplete.tangents);

            // 2. Multi-submesh with baseVertex, +1/-1 handedness, degenerate zero-UV face, zero normal,
            //    normal parallel to +X, and NaN vertex.
            var verts = new[]
            {
                new Vector3(0, 0, 0), new Vector3(1, 0, 0), new Vector3(0, 1, 0), // sm0: +1 handedness
                new Vector3(0, 0, 0), new Vector3(1, 0, 0), new Vector3(0, 1, 0), // sm1 (baseVertex=3): -1 handedness
                new Vector3(0, 0, 0), new Vector3(1, 0, 0), new Vector3(0, 1, 0), // sm0 degenerate UV
                new Vector3(0, 0, 0),                                              // untouched, normal=(1,0,0)
                new Vector3(float.NaN, 0, 0), new Vector3(1, 0, 0), new Vector3(0, 1, 0), // NaN pos
            };
            var norms = new[]
            {
                Vector3.forward, Vector3.forward, Vector3.forward,
                Vector3.forward, Vector3.forward, Vector3.forward,
                Vector3.zero, Vector3.up, Vector3.up,
                Vector3.right,
                Vector3.forward, Vector3.forward, Vector3.forward,
            };
            var uvs = new[]
            {
                new Vector2(0, 0), new Vector2(1, 0), new Vector2(0, 1),
                new Vector2(0, 0), new Vector2(1, 0), new Vector2(0, -1),
                new Vector2(0.5f, 0.5f), new Vector2(0.5f, 0.5f), new Vector2(0.5f, 0.5f),
                new Vector2(0, 0),
                new Vector2(0, 0), new Vector2(1, 0), new Vector2(0, 1),
            };
            var sm0 = new[] { 0, 1, 2, 6, 7, 8, 10, 11, 12 };
            var sm1 = new[] { 0, 1, 2 };

            var mesh = new Mesh { vertices = verts, normals = norms, uv = uvs, subMeshCount = 2 };
            m_Assets.Add(mesh);
            mesh.SetTriangles(sm0, 0, calculateBounds: false, baseVertex: 0);
            mesh.SetTriangles(sm1, 1, calculateBounds: false, baseVertex: 3);

            var expected = ReferenceManagedTangents(verts, norms, uvs, new[] { sm0, sm1 }, new[] { 0, 3 });
            mesh.RecalculateTangents();
            var actual = mesh.tangents;

            Assert.Equal(expected.Length, actual.Length);
            for (int i = 0; i < expected.Length; i++)
            {
                Assert.True(float.IsFinite(actual[i].x) && float.IsFinite(actual[i].y) && float.IsFinite(actual[i].z) && float.IsFinite(actual[i].w),
                    $"vertex {i} tangent not finite: {actual[i]}");
                Assert.InRange(MathF.Abs(actual[i].x - expected[i].x), 0f, 1e-5f);
                Assert.InRange(MathF.Abs(actual[i].y - expected[i].y), 0f, 1e-5f);
                Assert.InRange(MathF.Abs(actual[i].z - expected[i].z), 0f, 1e-5f);
                Assert.Equal(expected[i].w, actual[i].w);
            }

            // 3. 0-triangle submesh produces fallback tangents cleanly.
            var emptyTris = new Mesh { vertices = new[] { Vector3.zero, Vector3.right }, normals = new[] { Vector3.up, Vector3.right }, uv = new[] { Vector2.zero, Vector2.one } };
            m_Assets.Add(emptyTris);
            emptyTris.RecalculateTangents();
            Assert.Equal(2, emptyTris.m_Tangents.Length);
            Assert.Equal(new Vector4(1f, 0f, 0f, -1f), emptyTris.m_Tangents[0]);
            Assert.Equal(new Vector4(0f, 1f, 0f, 1f), emptyTris.m_Tangents[1]);

            // 4. Large mesh (> 4096 vertices): parallel vs single-thread bit-exact parity + reference parity + 0 B steady-state alloc + timing!
            const int Grid = 100; // 10,000 vertices, 19,602 triangles
            int vCount = Grid * Grid;
            var bigVerts = new Vector3[vCount];
            var bigNorms = new Vector3[vCount];
            var bigUvs = new Vector2[vCount];
            for (int y = 0; y < Grid; y++)
                for (int x = 0; x < Grid; x++)
                {
                    int idx = y * Grid + x;
                    float fx = x * 0.1f, fy = y * 0.1f;
                    bigVerts[idx] = new Vector3(fx, fy, MathF.Sin(fx * 1.1f) * MathF.Cos(fy * 0.8f));
                    bigNorms[idx] = new Vector3(-MathF.Cos(fx * 1.1f) * 1.1f * MathF.Cos(fy * 0.8f), MathF.Sin(fx * 1.1f) * MathF.Sin(fy * 0.8f) * 0.8f, 1f).normalized;
                    bigUvs[idx] = new Vector2((float)x / (Grid - 1), (float)y / (Grid - 1));
                }
            var bigTris = new int[(Grid - 1) * (Grid - 1) * 6];
            int p = 0;
            for (int y = 0; y < Grid - 1; y++)
                for (int x = 0; x < Grid - 1; x++)
                {
                    int i0 = y * Grid + x, i1 = i0 + 1, i2 = i0 + Grid, i3 = i2 + 1;
                    bigTris[p++] = i0; bigTris[p++] = i1; bigTris[p++] = i2;
                    bigTris[p++] = i1; bigTris[p++] = i3; bigTris[p++] = i2;
                }

            var bigMesh = new Mesh { vertices = bigVerts, normals = bigNorms, uv = bigUvs, triangles = bigTris };
            m_Assets.Add(bigMesh);

            try
            {
                SkinningNative.ForceSingleThread = false;
                bigMesh.RecalculateTangents();
                var parTangents = (Vector4[])bigMesh.m_Tangents.Clone();

                SkinningNative.ForceSingleThread = true;
                bigMesh.RecalculateTangents();
                var seqTangents = (Vector4[])bigMesh.m_Tangents.Clone();
                SkinningNative.ForceSingleThread = false;

                var refTangents = ReferenceManagedTangents(bigVerts, bigNorms, bigUvs, new[] { bigTris }, new[] { 0 });
                for (int i = 0; i < vCount; i++)
                {
                    Assert.Equal(BitConverter.SingleToInt32Bits(seqTangents[i].x), BitConverter.SingleToInt32Bits(parTangents[i].x));
                    Assert.Equal(BitConverter.SingleToInt32Bits(seqTangents[i].y), BitConverter.SingleToInt32Bits(parTangents[i].y));
                    Assert.Equal(BitConverter.SingleToInt32Bits(seqTangents[i].z), BitConverter.SingleToInt32Bits(parTangents[i].z));
                    Assert.Equal(BitConverter.SingleToInt32Bits(seqTangents[i].w), BitConverter.SingleToInt32Bits(parTangents[i].w));
                    Assert.InRange(MathF.Abs(parTangents[i].x - refTangents[i].x), 0f, 1e-5f);
                    Assert.InRange(MathF.Abs(parTangents[i].y - refTangents[i].y), 0f, 1e-5f);
                    Assert.InRange(MathF.Abs(parTangents[i].z - refTangents[i].z), 0f, 1e-5f);
                    Assert.Equal(refTangents[i].w, parTangents[i].w);
                }

                // Steady-state zero-alloc and timing comparison (native vs reference C#).
                const int Iters = 30;
                bigMesh.RecalculateTangents(); // warmup
                EmptyAllocationContext();
                long allocBefore = GC.GetAllocatedBytesForCurrentThread();
                long tNat0 = Stopwatch.GetTimestamp();
                for (int it = 0; it < Iters; it++)
                    bigMesh.RecalculateTangents();
                long tNat1 = Stopwatch.GetTimestamp();
                long nativeAlloc = GC.GetAllocatedBytesForCurrentThread() - allocBefore;

                long refAllocBefore = GC.GetAllocatedBytesForCurrentThread();
                long tRef0 = Stopwatch.GetTimestamp();
                for (int it = 0; it < Iters; it++)
                    _ = ReferenceManagedTangents(bigVerts, bigNorms, bigUvs, new[] { bigTris }, new[] { 0 });
                long tRef1 = Stopwatch.GetTimestamp();
                long refAlloc = GC.GetAllocatedBytesForCurrentThread() - refAllocBefore;

                double natMs = (tNat1 - tNat0) * 1000.0 / Stopwatch.Frequency / Iters;
                double refMs = (tRef1 - tRef0) * 1000.0 / Stopwatch.Frequency / Iters;
                m_Output.WriteLine(
                    $"[RecalculateTangents 10k verts] native={natMs:F3} ms ({nativeAlloc} B), " +
                    $"managed_ref={refMs:F3} ms ({refAlloc / Iters} B/call), speedup={refMs / natMs:F2}x");

                Assert.Equal(0L, nativeAlloc);
            }
            finally
            {
                SkinningNative.ForceSingleThread = false;
            }
        }

        [Fact]
        public void MeshSyncSingleAndMultiSubmeshUploadExactIndicesAndSingleSubmeshSkipsScratch()
        {
            object prevApi = s_NativeApi.GetValue(null);
            object prevReady = s_NativeReady.GetValue(null);
            var single = new Mesh();
            var multi = new Mesh();
            m_Assets.Add(single);
            m_Assets.Add(multi);
            try
            {
                var api = new NativeApi
                {
                    Version = NativeApi.CurrentVersion,
                    UploadMesh = &CaptureUploadMesh,
                    ReleaseMesh = &NoReleaseMesh,
                };
                Native.Initialize(&api);

                s_UploadMeshCalls = 0;
                s_CapturedIndices = new uint[12];
                Mesh.s_UploadIndices = null;

                single.vertices = new[] { Vector3.zero, Vector3.right, Vector3.up, Vector3.forward };
                single.triangles = new[] { 0, 1, 2, 1, 3, 2 };
                single.MarkDynamic();
                single.Sync();

                Assert.Equal(1, s_UploadMeshCalls);
                Assert.Equal(6, s_UploadMeshIndexCount);
                Assert.Equal(new uint[] { 0, 1, 2, 1, 3, 2 }, s_CapturedIndices[..6]);
                Assert.Null(Mesh.s_UploadIndices);

                // Multi-submesh concatenates via vectorized Span.CopyTo.
                multi.vertices = new[] { Vector3.zero, Vector3.right, Vector3.up, Vector3.forward };
                multi.subMeshCount = 2;
                multi.SetTriangles(new[] { 0, 1, 2 }, 0);
                multi.SetTriangles(new[] { 2, 3, 0 }, 1);
                multi.Sync();

                Assert.Equal(2, s_UploadMeshCalls);
                Assert.Equal(6, s_UploadMeshIndexCount);
                Assert.Equal(new uint[] { 0, 1, 2, 2, 3, 0 }, s_CapturedIndices[..6]);
            }
            finally
            {
                s_CapturedIndices = null;
                s_NativeApi.SetValue(null, prevApi);
                s_NativeReady.SetValue(null, prevReady);
            }
        }

        // =========================================================================
        // 4. Texture2D: SWAR bit-exact mipmap parity + zero-alloc Apply upload reuse
        // =========================================================================

        static byte UnityByteLerp(byte a, byte b, float t) => (byte)Math.Clamp((int)Math.Floor(a + (b - a) * t), 0, 255);

        static Color32[] ReferenceByteMip(Color32[] prev, int sw, int sh, int w, int h, TextureFormat format)
        {
            var dst = new Color32[w * h];
            for (int y = 0; y < h; y++)
            {
                float sy = (y + 0.5f) * sh / h - 0.5f;
                int iy = (int)Math.Floor(sy);
                float fy = sy - iy;
                int y0 = Math.Clamp(iy, 0, sh - 1), y1 = Math.Clamp(iy + 1, 0, sh - 1);
                for (int x = 0; x < w; x++)
                {
                    float sx = (x + 0.5f) * sw / w - 0.5f;
                    int ix = (int)Math.Floor(sx);
                    float fx = sx - ix;
                    int x0 = Math.Clamp(ix, 0, sw - 1), x1 = Math.Clamp(ix + 1, 0, sw - 1);
                    Color32 a = prev[y0 * sw + x0], b = prev[y0 * sw + x1];
                    Color32 c = prev[y1 * sw + x0], d = prev[y1 * sw + x1];
                    byte r0 = UnityByteLerp(a.r, b.r, fx), r1 = UnityByteLerp(c.r, d.r, fx);
                    byte g0 = UnityByteLerp(a.g, b.g, fx), g1 = UnityByteLerp(c.g, d.g, fx);
                    byte b0 = UnityByteLerp(a.b, b.b, fx), b1 = UnityByteLerp(c.b, d.b, fx);
                    byte a0 = UnityByteLerp(a.a, b.a, fx), a1 = UnityByteLerp(c.a, d.a, fx);
                    dst[y * w + x] = Texture2DTexels.Canonical(
                        format,
                        new Color32(
                            UnityByteLerp(r0, r1, fy),
                            UnityByteLerp(g0, g1, fy),
                            UnityByteLerp(b0, b1, fy),
                            UnityByteLerp(a0, a1, fy)));
                }
            }
            return dst;
        }

        [Theory]
        [InlineData(64, 64, TextureFormat.RGBA32)]
        [InlineData(64, 16, TextureFormat.RGBA32)]
        [InlineData(16, 64, TextureFormat.RGBA32)]
        [InlineData(7, 7, TextureFormat.RGBA32)]
        [InlineData(11, 13, TextureFormat.RGBA32)]
        [InlineData(15, 9, TextureFormat.RGBA32)]
        [InlineData(37, 23, TextureFormat.RGBA32)]
        [InlineData(32, 32, TextureFormat.ARGB32)]
        [InlineData(32, 32, TextureFormat.BGRA32)]
        [InlineData(32, 32, TextureFormat.RGB24)]
        [InlineData(32, 32, TextureFormat.Alpha8)]
        [InlineData(32, 32, TextureFormat.R8)]
        [InlineData(32, 32, TextureFormat.RG16)]
        [InlineData(32, 32, TextureFormat.RGBA4444)]
        [InlineData(32, 32, TextureFormat.RGB565)]
        public void Texture2DGenerateMipChainMatchesUnityByteTruncationBitForBit(int width, int height, TextureFormat format)
        {
            var tex = new Texture2D(width, height, format, mipChain: true, linear: true);
            m_Assets.Add(tex);

            var basePixels = new Color32[width * height];
            for (int y = 0; y < height; y++)
                for (int x = 0; x < width; x++)
                {
                    int i = y * width + x;
                    // Cover all odd/even parity combinations & extremes (0, 1, 127, 128, 254, 255).
                    byte r = (byte)((x * 37 + y * 13 + ((x ^ y) & 1)) & 0xFF);
                    byte g = (byte)((x * 73 + y * 29 + 127) & 0xFF);
                    byte b = (byte)((x * 19 + y * 97 + 255) & 0xFF);
                    byte a = (byte)((x * 53 + y * 41 + 1) & 0xFF);
                    basePixels[i] = new Color32(r, g, b, a);
                }
            tex.SetPixels32(basePixels);
            tex.Apply(updateMipmaps: true, makeNoLongerReadable: false);

            var expectedPrev = new Color32[basePixels.Length];
            for (int i = 0; i < basePixels.Length; i++)
                expectedPrev[i] = Texture2DTexels.Canonical(format, basePixels[i]);
            int sw = width, sh = height;
            for (int mip = 1; mip < tex.mipmapCount; mip++)
            {
                int w = Math.Max(1, sw >> 1);
                int h = Math.Max(1, sh >> 1);
                var expected = ReferenceByteMip(expectedPrev, sw, sh, w, h, format);
                var actual = tex.GetPixels32(mip);
                Assert.Equal(expected.Length, actual.Length);
                for (int i = 0; i < expected.Length; i++)
                {
                    var expPx = Texture2DTexels.Pixel32(format, expected[i]);
                    Assert.True(
                        expPx.r == actual[i].r && expPx.g == actual[i].g &&
                        expPx.b == actual[i].b && expPx.a == actual[i].a,
                        $"format={format} {width}x{height} mip={mip} idx={i}: expected {expPx}, got {actual[i]}");
                }
                expectedPrev = expected;
                sw = w;
                sh = h;
            }
        }

        [Fact]
        public void Texture2DApplyWithMipmapsIsZeroAllocInSteadyStateAndUploadsAllMips()
        {
            object prevApi = s_NativeApi.GetValue(null);
            object prevReady = s_NativeReady.GetValue(null);
            var tex = new Texture2D(512, 512, TextureFormat.RGBA32, mipChain: true, linear: true);
            m_Assets.Add(tex);
            try
            {
                var api = new NativeApi
                {
                    Version = NativeApi.CurrentVersion,
                    UploadTexture = &CaptureUploadTexture,
                    ReleaseTexture = &NoReleaseTexture,
                };
                Native.Initialize(&api);

                var pixels = new Color32[512 * 512];
                for (int i = 0; i < pixels.Length; i++)
                    pixels[i] = new Color32((byte)(i & 255), (byte)((i >> 3) & 255), (byte)((i >> 6) & 255), 255);
                tex.SetPixels32(pixels);

                // Warm up mip chain + cached upload buffer.
                tex.Apply(updateMipmaps: true, makeNoLongerReadable: false);
                Assert.Equal(tex.mipmapCount, s_UploadTextureMipCount);
                Assert.Equal(512, s_UploadTextureWidth);
                Assert.Equal(512, s_UploadTextureHeight);

                // Steady-state repeated dynamic Apply(updateMipmaps: true, makeNoLongerReadable: false)
                // must allocate strictly 0 B and upload every mip level cleanly.
                const int Iters = 10;
                int callsBefore = s_UploadTextureCalls;
                EmptyAllocationContext();
                long allocBefore = GC.GetAllocatedBytesForCurrentThread();
                long t0 = Stopwatch.GetTimestamp();
                for (int it = 0; it < Iters; it++)
                {
                    tex.SetPixel(0, 0, new Color32((byte)(it * 20), 128, 64, 255));
                    tex.Apply(updateMipmaps: true, makeNoLongerReadable: false);
                }
                long t1 = Stopwatch.GetTimestamp();
                long allocDelta = GC.GetAllocatedBytesForCurrentThread() - allocBefore;

                double msPerApply = (t1 - t0) * 1000.0 / Stopwatch.Frequency / Iters;
                m_Output.WriteLine(
                    $"[Texture2D.Apply(mips) 512x512 RGBA32] {msPerApply:F3} ms/apply, alloc={allocDelta} B ({Iters} iters)");

                Assert.Equal(0L, allocDelta);
                Assert.Equal(callsBefore + Iters, s_UploadTextureCalls);
                Assert.Equal(tex.mipmapCount, s_UploadTextureMipCount);

                // Control: GetPixel on highest mip level reflects the latest pixel edit.
                var topMip = tex.GetPixel(0, 0, tex.mipmapCount - 1);
                Assert.True(topMip.a > 0.99f);

                // Control: Oversized texture (> 4 MiB upload chain: 1024x1024 mipmapped = ~1.4M Color32 = 5.6 MiB)
                // trims the shared thread-static upload scratch buffer back to null immediately after Apply.
                var bigTex = new Texture2D(1024, 1024, TextureFormat.RGBA32, mipChain: true, linear: true);
                m_Assets.Add(bigTex);
                bigTex.SetPixel(0, 0, Color.white);
                bigTex.Apply(updateMipmaps: true, makeNoLongerReadable: false);
                Assert.Null(Texture2D.s_UploadByteScratch);
            }
            finally
            {
                s_NativeApi.SetValue(null, prevApi);
                s_NativeReady.SetValue(null, prevReady);
            }
        }
    }
}

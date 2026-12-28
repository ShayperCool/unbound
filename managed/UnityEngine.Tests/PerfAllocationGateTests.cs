using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.Rendering;
using Xunit;
using static UnityEngine.Tests.AllocationMeasurement;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Deterministic Tier 1 CI managed GC allocation gates.
    /// Each test warms up steady-state buffers, empties the thread allocation context, and
    /// asserts strict 0 B GC allocations on engine hot paths.
    /// </summary>
    [Collection("Frames")]
    public sealed class PerfAllocationGateTests : IDisposable
    {
        readonly List<Object> m_Owned = new List<Object>();
        readonly string m_SavedVersion;

        public PerfAllocationGateTests()
        {
            m_SavedVersion = ProjectInfo.UnityVersion;
            ProjectInfo.UnityVersion = "6000.0.71f1";
        }

        public void Dispose()
        {
            for (int i = m_Owned.Count - 1; i >= 0; i--)
            {
                if (m_Owned[i] != null)
                    Object.DestroyImmediate(m_Owned[i], true);
            }
            m_Owned.Clear();
            ProjectInfo.UnityVersion = m_SavedVersion;
        }

        T Track<T>(T obj) where T : Object
        {
            m_Owned.Add(obj);
            return obj;
        }

        static long MeasureZeroAllocLoop(int iterations, Action step)
        {
            // Warmup to ensure JIT, static ctors, and pooled buffers are settled.
            for (int i = 0; i < 4; i++)
                step();

            EmptyAllocationContext();
            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < iterations; i++)
                step();
            long after = GC.GetAllocatedBytesForCurrentThread();
            return after - before;
        }

        [Fact]
        public void Gate_TransformHierarchy_1000Nodes_ZeroAlloc()
        {
            const int RootCount = 10;
            const int ChildrenPerRoot = 100;
            const int TotalNodes = RootCount * ChildrenPerRoot;

            var transforms = new Transform[TotalNodes];
            int idx = 0;
            for (int r = 0; r < RootCount; r++)
            {
                var rootGo = Track(new GameObject($"PerfRoot_{r}"));
                var root = rootGo.transform;
                root.localPosition = new Vector3(r * 5f, 0f, 0f);
                transforms[idx++] = root;

                for (int c = 1; c < ChildrenPerRoot; c++)
                {
                    var childGo = Track(new GameObject($"PerfChild_{r}_{c}"));
                    var child = childGo.transform;
                    int parentOffset = c < 20 ? 0 : (c % 19);
                    child.SetParent(transforms[r * ChildrenPerRoot + parentOffset], false);
                    child.localPosition = new Vector3(c * 0.25f, (c % 5) * 0.1f, -c * 0.15f);
                    child.localRotation = Quaternion.identity;
                    child.localScale = Vector3.one;
                    transforms[idx++] = child;
                }
            }

            float angle = 0f;
            float accum = 0f;
            long allocated = MeasureZeroAllocLoop(5, () =>
            {
                angle += 0.05f;
                var rot = Quaternion.Euler(0f, angle, 0f);
                for (int i = 0; i < TotalNodes; i++)
                {
                    var tr = transforms[i];
                    if (i % ChildrenPerRoot == 0)
                    {
                        tr.localPosition = new Vector3(i * 0.01f + angle, 0.5f, 0f);
                        tr.localRotation = rot;
                    }
                    else
                    {
                        tr.localPosition = new Vector3((i % ChildrenPerRoot) * 0.25f, 0.1f, angle * 0.01f);
                    }
                }
                for (int i = 0; i < TotalNodes; i++)
                {
                    var p = transforms[i].position;
                    var m = transforms[i].localToWorldMatrix;
                    accum += p.x + m.m03;
                }
            });

            Assert.True(float.IsFinite(accum));
            Assert.Equal(0L, allocated);
        }

        [Fact]
        public void Gate_CommandBuffer_1000Draws_ZeroAlloc()
        {
            const int DrawCount = 1_000;
            var mesh = Track(new Mesh { name = "PerfGateMesh" });
            mesh.vertices = new[] { Vector3.zero, Vector3.right, Vector3.up };
            mesh.triangles = new[] { 0, 1, 2 };

            var shader = Track(Shader.Find("Standard") ?? Shader.Create("Standard", 2000));
            var material = Track(new Material(shader) { name = "PerfGateMat" });
            var matrices = new Matrix4x4[DrawCount];
            for (int i = 0; i < DrawCount; i++)
            {
                matrices[i] = Matrix4x4.TRS(
                    new Vector3(i * 0.5f, (i % 16) * 0.25f, (i / 16) * 1.5f),
                    Quaternion.identity,
                    Vector3.one);
            }

            int propId = Shader.PropertyToID("_PerfGateTime");
            using var cmd = new CommandBuffer { name = "PerfGateDraws" };

            long allocated = MeasureZeroAllocLoop(5, () =>
            {
                cmd.Clear();
                cmd.SetGlobalFloat(propId, 1.25f);
                for (int i = 0; i < DrawCount; i++)
                    cmd.DrawMesh(mesh, matrices[i], material, 0, 0);
            });

            Assert.Equal(DrawCount + 1, cmd.CommandCount);
            Assert.Equal(0L, allocated);
        }

        [Fact]
        public void Gate_MathAndFrustumCulling_1000Bounds_ZeroAlloc()
        {
            const int Count = 1_000;
            var bounds = new Bounds[Count];
            var positions = new Vector3[Count];
            var rotations = new Quaternion[Count];
            var scales = new Vector3[Count];
            for (int i = 0; i < Count; i++)
            {
                positions[i] = new Vector3((i % 50) - 25f, ((i / 50) % 10) - 5f, (i / 500) * 12f + 10f);
                rotations[i] = Quaternion.Euler(i * 0.7f, i * 1.3f, 0f);
                scales[i] = new Vector3(1f, 1.2f, 0.8f);
                bounds[i] = new Bounds(positions[i], new Vector3(2f, 2f, 2f));
            }

            var proj = Matrix4x4.Perspective(60f, 16f / 9f, 0.1f, 200f);
            // Unity's worldToCameraMatrix uses OpenGL view convention (camera looks down -Z).
            var view = Matrix4x4.Scale(new Vector3(1f, 1f, -1f))
                * Matrix4x4.TRS(new Vector3(0f, 2f, -15f), Quaternion.identity, Vector3.one).inverse;
            var vp = proj * view;
            var planes = new Plane[6];

            int visible = 0;
            float checksum = 0f;
            long allocated = MeasureZeroAllocLoop(10, () =>
            {
                GeometryUtility.CalculateFrustumPlanes(vp, planes);
                int vis = 0;
                for (int i = 0; i < Count; i++)
                {
                    var m = Matrix4x4.TRS(positions[i], rotations[i], scales[i]);
                    var center = m.MultiplyPoint3x4(Vector3.zero);
                    float d = Mathf.Clamp01(Vector3.Dot(center, Vector3.forward) * 0.01f);
                    var b = bounds[i];
                    b.center = center;
                    if (GeometryUtility.TestPlanesAABB(planes, b))
                        vis++;
                    checksum += d;
                }
                visible = vis;
            });

            Assert.True(visible > 0);
            Assert.True(float.IsFinite(checksum));
            Assert.Equal(0L, allocated);
        }

        [Fact]
        public void Gate_MobileTouchTracker_And_ParticleSystemHotPath_ZeroAlloc()
        {
            var tracker = new MobileTouchTracker();
            var scratch = new Touch[MobileTouchTracker.MaxTouches];
            int totalTouches = 0;

            long touchAllocated = MeasureZeroAllocLoop(20, () =>
            {
                tracker.BeginFrame(1f / 60f);
                tracker.PushEvent(0, TouchPhase.Began, new Vector2(120f, 240f), multiTouchEnabled: true);
                tracker.PushEvent(1, TouchPhase.Began, new Vector2(480f, 320f), multiTouchEnabled: true);
                totalTouches += tracker.CopyTo(scratch, multiTouchEnabled: true);

                tracker.BeginFrame(1f / 60f);
                tracker.PushEvent(0, TouchPhase.Moved, new Vector2(135f, 255f), multiTouchEnabled: true);
                tracker.PushEvent(1, TouchPhase.Moved, new Vector2(470f, 330f), multiTouchEnabled: true);
                totalTouches += tracker.CopyTo(scratch, multiTouchEnabled: true);

                tracker.BeginFrame(1f / 60f);
                tracker.PushEvent(0, TouchPhase.Ended, new Vector2(140f, 260f), multiTouchEnabled: true);
                tracker.PushEvent(1, TouchPhase.Ended, new Vector2(465f, 335f), multiTouchEnabled: true);
                totalTouches += tracker.CopyTo(scratch, multiTouchEnabled: true);

                tracker.BeginFrame(1f / 60f);
                totalTouches += tracker.CopyTo(scratch, multiTouchEnabled: true);
            });

            Assert.True(totalTouches > 0);
            Assert.Equal(0L, touchAllocated);

            const int MaxParticles = 512;
            var psGo = Track(new GameObject("PerfGateParticles"));
            var ps = psGo.AddComponent<ParticleSystem>();
            var main = ps.main;
            main.maxParticles = MaxParticles;
            main.loop = true;
            main.startLifetime = 5f;
            main.startSpeed = 3f;
            main.startSize = 0.25f;
            main.simulationSpace = ParticleSystemSimulationSpace.Local;
            var emission = ps.emission;
            emission.enabled = true;
            emission.rateOverTime = 120f;

            ps.Emit(256);
            ps.Simulate(0.1f, withChildren: false, restart: false, fixedTimeStep: true);

            var particles = new ParticleSystem.Particle[MaxParticles];
            int liveCount = 0;
            float posSum = 0f;
            long particleAllocated = MeasureZeroAllocLoop(10, () =>
            {
                ps.Simulate(1f / 60f, withChildren: false, restart: false, fixedTimeStep: true);
                int count = ps.GetParticles(particles);
                for (int i = 0; i < count; i++)
                {
                    particles[i].position += new Vector3(0f, 0.01f, 0f);
                    posSum += particles[i].position.y;
                }
                ps.SetParticles(particles, count);
                liveCount = count;
            });

            Assert.True(liveCount > 0);
            Assert.True(float.IsFinite(posSum));
            Assert.Equal(0L, particleAllocated);
        }
    }
}

using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Threading;
using System.Threading.Tasks;
using Unbound.Box3D;
using Unbound.Runtime;
using UnityEngine.SceneManagement;
using Xunit;
using Xunit.Abstractions;

namespace UnityEngine.Tests
{
    public sealed class HotpathContactCounter3D : MonoBehaviour
    {
        public int enters;
        public int stays;
        public int exits;
        public int triggerEnters;
        public int triggerStays;
        public int triggerExits;
        public int totalContactPoints;

        void OnCollisionEnter(Collision c) { enters++; totalContactPoints += c.contactCount; }
        void OnCollisionStay(Collision c) { stays++; totalContactPoints += c.contactCount; }
        void OnCollisionExit(Collision c) { exits++; }
        void OnTriggerEnter(Collider other) { triggerEnters++; }
        void OnTriggerStay(Collider other) { triggerStays++; }
        void OnTriggerExit(Collider other) { triggerExits++; }
    }

    public sealed class HotpathContactCounter2D : MonoBehaviour
    {
        public int enters;
        public int stays;
        public int exits;
        public int triggerEnters;
        public int triggerExits;

        void OnCollisionEnter2D(Collision2D c) { enters++; }
        void OnCollisionStay2D(Collision2D c) { stays++; }
        void OnCollisionExit2D(Collision2D c) { exits++; }
        void OnTriggerEnter2D(Collider2D other) { triggerEnters++; }
        void OnTriggerExit2D(Collider2D other) { triggerExits++; }
    }

    /// <summary>
    /// Benchmarks and permanent regression tests for native 3D PhysX (native/unbound_physx.cpp)
    /// hot paths: step, contact extraction/lookup, transform sync, queries, sleep/wake, and
    /// lifecycle cleanup, plus 2D Box2D baseline timing.
    /// </summary>
    [Collection("Physics")]
    public sealed unsafe partial class PhysicsHotpathTests : IDisposable
    {
        const float Dt = 0.02f;
        readonly ITestOutputHelper m_Output;
        readonly List<GameObject> m_Made = new List<GameObject>();
        readonly List<Scene> m_LocalScenes = new List<Scene>();
        readonly bool m_SavedReuseCollisionCallbacks;
        readonly bool m_SavedAutoSync3D;
        readonly bool m_SavedAutoSync2D;
        readonly bool m_SavedQueriesHitTriggers3D;
        readonly bool m_SavedQueriesHitBackfaces3D;
        readonly bool m_SavedQueriesHitTriggers2D;
        readonly Vector3 m_SavedGravity3D;
        readonly Vector2 m_SavedGravity2D;
        readonly SimulationMode m_SavedSimMode3D;
        readonly SimulationMode2D m_SavedSimMode2D;

        public PhysicsHotpathTests(ITestOutputHelper output)
        {
            m_Output = output;
            m_SavedReuseCollisionCallbacks = Physics.reuseCollisionCallbacks;
            m_SavedAutoSync3D = Physics.autoSyncTransforms;
            m_SavedAutoSync2D = Physics2D.autoSyncTransforms;
            m_SavedQueriesHitTriggers3D = Physics.queriesHitTriggers;
            m_SavedQueriesHitBackfaces3D = Physics.queriesHitBackfaces;
            m_SavedQueriesHitTriggers2D = Physics2D.queriesHitTriggers;
            m_SavedGravity3D = Physics.gravity;
            m_SavedGravity2D = Physics2D.gravity;
            m_SavedSimMode3D = Physics.simulationMode;
            m_SavedSimMode2D = Physics2D.simulationMode;

            Physics.reuseCollisionCallbacks = true;
            Physics.gravity = new Vector3(0f, -9.81f, 0f);
            Physics.queriesHitTriggers = false;
            Physics.queriesHitBackfaces = false;
            Physics.autoSyncTransforms = false;
            for (int i = 0; i < 32; i++)
            for (int j = 0; j < 32; j++)
                Physics.IgnoreLayerCollision(i, j, false);
            Physics.simulationMode = SimulationMode.Script;

            Physics2D.gravity = new Vector2(0f, -9.81f);
            Physics2D.queriesHitTriggers = false;
            Physics2D.autoSyncTransforms = false;
            for (int i = 0; i < 32; i++) Physics2D.SetLayerCollisionMask(i, -1);
            Physics2D.simulationMode = SimulationMode2D.Script;
        }

        public void Dispose()
        {
            foreach (var go in m_Made)
                if (go != null) Object.DestroyImmediate(go);
            foreach (var s in m_LocalScenes)
                if (s.IsValid()) SceneManager.UnloadScene(s);
            Physics.Simulate(Dt);
            Physics2D.Simulate(Dt);
            Physics.reuseCollisionCallbacks = m_SavedReuseCollisionCallbacks;
            Physics.autoSyncTransforms = m_SavedAutoSync3D;
            Physics2D.autoSyncTransforms = m_SavedAutoSync2D;
            Physics.queriesHitTriggers = m_SavedQueriesHitTriggers3D;
            Physics.queriesHitBackfaces = m_SavedQueriesHitBackfaces3D;
            Physics2D.queriesHitTriggers = m_SavedQueriesHitTriggers2D;
            Physics.gravity = m_SavedGravity3D;
            Physics2D.gravity = m_SavedGravity2D;
            Physics.simulationMode = m_SavedSimMode3D;
            Physics2D.simulationMode = m_SavedSimMode2D;
        }

        Scene CreateIsolatedScene(string name)
        {
            var scene = SceneManager.CreateScene(name + "_" + Guid.NewGuid().ToString("N"),
                new CreateSceneParameters(LocalPhysicsMode.Physics3D));
            m_LocalScenes.Add(scene);
            return scene;
        }

        GameObject MakeIn(Scene scene, string name, Vector3 position)
        {
            var go = new GameObject(name);
            SceneManager.MoveGameObjectToScene(go, scene);
            go.transform.position = position;
            m_Made.Add(go);
            return go;
        }

        GameObject Make(string name, Vector3 position)
        {
            var go = new GameObject(name);
            go.transform.position = position;
            m_Made.Add(go);
            return go;
        }

        static Mesh CreateGridFloorMesh(int cellsX, int cellsZ, float sizeX, float sizeZ)
        {
            int vertsX = cellsX + 1;
            int vertsZ = cellsZ + 1;
            var verts = new Vector3[vertsX * vertsZ];
            for (int z = 0; z < vertsZ; z++)
            for (int x = 0; x < vertsX; x++)
            {
                float px = ((float)x / cellsX - 0.5f) * sizeX;
                float pz = ((float)z / cellsZ - 0.5f) * sizeZ;
                verts[z * vertsX + x] = new Vector3(px, 0f, pz);
            }
            var tris = new int[cellsX * cellsZ * 6];
            int idx = 0;
            for (int z = 0; z < cellsZ; z++)
            for (int x = 0; x < cellsX; x++)
            {
                int bl = z * vertsX + x;
                int br = bl + 1;
                int tl = bl + vertsX;
                int tr = tl + 1;
                tris[idx++] = bl;
                tris[idx++] = tl;
                tris[idx++] = br;
                tris[idx++] = br;
                tris[idx++] = tl;
                tris[idx++] = tr;
            }
            var mesh = new Mesh();
            mesh.vertices = verts;
            mesh.triangles = tris;
            return mesh;
        }

        [Fact]
        public void Benchmark3DPhysxRealisticWorkload()
        {
            // Ground triangle mesh (16x16 grid = 512 triangles)
            var floor = Make("floor_mesh", Vector3.zero);
            var floorMc = floor.AddComponent<MeshCollider>();
            floorMc.sharedMesh = CreateGridFloorMesh(16, 16, 40f, 40f);

            // Containment walls
            Vector3[] wallPos =
            {
                new Vector3(0f, 4f, -15f),
                new Vector3(0f, 4f, 15f),
                new Vector3(-15f, 4f, 0f),
                new Vector3(15f, 4f, 0f),
            };
            Vector3[] wallSize =
            {
                new Vector3(32f, 8f, 1f),
                new Vector3(32f, 8f, 1f),
                new Vector3(1f, 8f, 32f),
                new Vector3(1f, 8f, 32f),
            };
            for (int i = 0; i < 4; i++)
            {
                var wall = Make("wall_" + i, wallPos[i]);
                var bc = wall.AddComponent<BoxCollider>();
                bc.size = wallSize[i];
            }

            // 8 trigger zones across the arena
            for (int i = 0; i < 8; i++)
            {
                float x = (i % 4 - 1.5f) * 6f;
                float z = (i / 4 - 0.5f) * 8f;
                var trig = Make("trigger_" + i, new Vector3(x, 1.5f, z));
                var bc = trig.AddComponent<BoxCollider>();
                bc.size = new Vector3(4f, 3f, 4f);
                bc.isTrigger = true;
            }

            // 280 dynamic rigidbodies (box, sphere, capsule mix) + 40 kinematic rigidbodies = 320 bodies
            var dynamics = new List<Rigidbody>(280);
            var kinematics = new List<Rigidbody>(40);
            var counters = new List<HotpathContactCounter3D>(280);

            for (int i = 0; i < 280; i++)
            {
                int gx = i % 10;
                int gz = (i / 10) % 7;
                int gy = i / 70;
                float x = (gx - 4.5f) * 1.15f + (gy % 2) * 0.25f;
                float z = (gz - 3.0f) * 1.15f + (gy % 2) * 0.2f;
                float y = 0.7f + gy * 1.15f;
                var go = Make("dyn_" + i, new Vector3(x, y, z));
                var rb = go.AddComponent<Rigidbody>();
                rb.mass = 1f + (i % 4) * 0.5f;
                int shapeKind = i % 3;
                if (shapeKind == 0)
                {
                    var bc = go.AddComponent<BoxCollider>();
                    bc.size = new Vector3(0.95f, 0.95f, 0.95f);
                }
                else if (shapeKind == 1)
                {
                    var sc = go.AddComponent<SphereCollider>();
                    sc.radius = 0.48f;
                }
                else
                {
                    var cc = go.AddComponent<CapsuleCollider>();
                    cc.radius = 0.35f;
                    cc.height = 1.1f;
                }
                if (i % 2 == 0)
                    counters.Add(go.AddComponent<HotpathContactCounter3D>());
                dynamics.Add(rb);
            }

            for (int i = 0; i < 40; i++)
            {
                float angle = i * (Mathf.PI * 2f / 40f);
                var go = Make("kin_" + i, new Vector3(Mathf.Cos(angle) * 9f, 1.0f, Mathf.Sin(angle) * 9f));
                var rb = go.AddComponent<Rigidbody>();
                rb.isKinematic = true;
                var bc = go.AddComponent<BoxCollider>();
                bc.size = new Vector3(1.0f, 1.5f, 1.0f);
                kinematics.Add(rb);
            }

            // Warmup 20 ticks
            for (int step = 0; step < 20; step++)
                Physics.Simulate(Dt);

            const int Ticks = 500;
            var overlapBuf = new Collider[64];
            var rayAllHits = 0L;
            var rayClosestHits = 0L;
            var sphereClosestHits = 0L;
            var overlapHits = 0L;
            double distSum = 0.0;

            long simTicks = 0;
            long rayTicks = 0;
            long sphereTicks = 0;
            long overlapTicks = 0;

            var totalSw = Stopwatch.StartNew();
            var phaseSw = new Stopwatch();

            for (int step = 0; step < Ticks; step++)
            {
                // Move kinematic bodies smoothly each step
                float t = step * Dt;
                for (int k = 0; k < kinematics.Count; k++)
                {
                    float angle = k * (Mathf.PI * 2f / 40f) + t * 0.6f;
                    float r = 7.5f + Mathf.Sin(t * 1.5f + k) * 1.5f;
                    kinematics[k].MovePosition(new Vector3(Mathf.Cos(angle) * r, 0.8f, Mathf.Sin(angle) * r));
                }

                // Periodic impulse to keep some bodies active & churning contacts
                if (step % 50 == 0)
                {
                    for (int d = 0; d < 20; d++)
                    {
                        int idx = (step + d * 13) % dynamics.Count;
                        dynamics[idx].AddForce(new Vector3(((d & 1) == 0 ? 1f : -1f) * 4f, 6f, 0f), ForceMode.Impulse);
                    }
                }

                phaseSw.Restart();
                Physics.Simulate(Dt);
                phaseSw.Stop();
                simTicks += phaseSw.ElapsedTicks;

                // 100 closest raycasts + 25 RaycastAll
                phaseSw.Restart();
                for (int q = 0; q < 100; q++)
                {
                    float qx = ((q % 10) - 4.5f) * 1.6f;
                    float qz = ((q / 10) - 4.5f) * 1.6f;
                    if (Physics.Raycast(new Vector3(qx, 12f, qz), Vector3.down, out RaycastHit hit, 50f))
                    {
                        rayClosestHits++;
                        distSum += hit.distance;
                    }
                }
                for (int q = 0; q < 25; q++)
                {
                    float qz = (q - 12f) * 0.8f;
                    var hits = Physics.RaycastAll(new Vector3(-16f, 1.0f + (q % 3) * 0.8f, qz), Vector3.right, 32f);
                    rayAllHits += hits.Length;
                }
                phaseSw.Stop();
                rayTicks += phaseSw.ElapsedTicks;

                // 50 closest spherecasts
                phaseSw.Restart();
                for (int q = 0; q < 50; q++)
                {
                    float qz = (q - 25f) * 0.45f;
                    if (Physics.SphereCast(new Vector3(-14f, 1.2f + (q % 3) * 0.7f, qz), 0.35f, Vector3.right, out RaycastHit hit, 28f))
                    {
                        sphereClosestHits++;
                        distSum += hit.distance;
                    }
                }
                phaseSw.Stop();
                sphereTicks += phaseSw.ElapsedTicks;

                // 25 overlap spheres
                phaseSw.Restart();
                for (int q = 0; q < 25; q++)
                {
                    float qx = ((q % 5) - 2f) * 2.5f;
                    float qz = ((q / 5) - 2f) * 2.5f;
                    overlapHits += Physics.OverlapSphereNonAlloc(new Vector3(qx, 1.2f, qz), 1.8f, overlapBuf);
                }
                phaseSw.Stop();
                overlapTicks += phaseSw.ElapsedTicks;
            }
            totalSw.Stop();

            double usPerTick = 1_000_000.0 / Stopwatch.Frequency;
            double totalUsPerStep = totalSw.ElapsedTicks * usPerTick / Ticks;
            double simUsPerStep = simTicks * usPerTick / Ticks;
            double rayUsPerStep = rayTicks * usPerTick / Ticks;
            double sphereUsPerStep = sphereTicks * usPerTick / Ticks;
            double overlapUsPerStep = overlapTicks * usPerTick / Ticks;

            long totalEnters = 0, totalStays = 0, totalExits = 0, totalPts = 0, totalTrig = 0;
            for (int i = 0; i < counters.Count; i++)
            {
                totalEnters += counters[i].enters;
                totalStays += counters[i].stays;
                totalExits += counters[i].exits;
                totalPts += counters[i].totalContactPoints;
                totalTrig += counters[i].triggerEnters;
            }

            double posSum = 0.0;
            for (int i = 0; i < dynamics.Count; i++)
            {
                var p = dynamics[i].position;
                posSum += p.x + p.y + p.z;
            }

            m_Output.WriteLine(
                $"[3D PhysX 500 ticks, 320 bodies, 200 queries/step] " +
                $"total={totalUsPerStep:F1} us/step | sim+cb={simUsPerStep:F1} us/step | " +
                $"ray(100+25all)={rayUsPerStep:F1} us/step | sphere(50)={sphereUsPerStep:F1} us/step | overlap(25)={overlapUsPerStep:F1} us/step");
            m_Output.WriteLine(
                $"[3D PhysX Checksum] posSum={posSum:F4} rayClosest={rayClosestHits} rayAll={rayAllHits} " +
                $"sphereClosest={sphereClosestHits} overlap={overlapHits} distSum={distSum:F3} " +
                $"enters={totalEnters} stays={totalStays} exits={totalExits} pts={totalPts} trig={totalTrig}");

            Assert.True(rayClosestHits > 0);
            Assert.True(sphereClosestHits > 0);
            Assert.True(overlapHits > 0);
            Assert.True(totalEnters > 0);
            Assert.True(totalPts > 0);
            Assert.True(double.IsFinite(posSum));
        }

        [Fact]
        public void Benchmark3DPhysxContactStormAndDenseQueries()
        {
            // Tightly packed pile of 160 dynamic boxes all reporting OnCollisionStay ->
            // stresses Events::onContact + ua3_shape_contacts quadratic scan.
            var floor = Make("storm_floor", new Vector3(0f, -0.5f, 0f));
            floor.AddComponent<BoxCollider>().size = new Vector3(20f, 1f, 20f);

            var walls = new (Vector3 pos, Vector3 size)[]
            {
                (new Vector3(0f, 3f, -3.5f), new Vector3(8f, 6f, 0.5f)),
                (new Vector3(0f, 3f, 3.5f), new Vector3(8f, 6f, 0.5f)),
                (new Vector3(-3.5f, 3f, 0f), new Vector3(0.5f, 6f, 8f)),
                (new Vector3(3.5f, 3f, 0f), new Vector3(0.5f, 6f, 8f)),
            };
            foreach (var (pos, size) in walls)
            {
                var w = Make("storm_wall", pos);
                w.AddComponent<BoxCollider>().size = size;
            }

            var bodies = new List<Rigidbody>(160);
            var counters = new List<HotpathContactCounter3D>(160);
            for (int i = 0; i < 160; i++)
            {
                int x = i % 5;
                int z = (i / 5) % 5;
                int y = i / 25;
                var go = Make("box_" + i, new Vector3((x - 2f) * 1.02f, 0.55f + y * 1.02f, (z - 2f) * 1.02f));
                var rb = go.AddComponent<Rigidbody>();
                rb.sleepThreshold = 0f; // stay awake to sustain contact callbacks
                go.AddComponent<BoxCollider>().size = Vector3.one;
                counters.Add(go.AddComponent<HotpathContactCounter3D>());
                bodies.Add(rb);
            }

            // Warmup so pile settles into dense contacts
            for (int i = 0; i < 40; i++) Physics.Simulate(Dt);

            long staysBefore = 0, ptsBefore = 0;
            for (int i = 0; i < counters.Count; i++) { staysBefore += counters[i].stays; ptsBefore += counters[i].totalContactPoints; }

            const int Ticks = 200;
            var sw = Stopwatch.StartNew();
            for (int i = 0; i < Ticks; i++) Physics.Simulate(Dt);
            sw.Stop();

            long staysAfter = 0, ptsAfter = 0;
            for (int i = 0; i < counters.Count; i++) { staysAfter += counters[i].stays; ptsAfter += counters[i].totalContactPoints; }
            long staysDelta = staysAfter - staysBefore;
            long ptsDelta = ptsAfter - ptsBefore;

            // Now measure 100 steps * 400 long closest raycasts + 200 closest spherecasts through the dense pile
            long rayHits = 0, sphereHits = 0;
            double hitDistSum = 0.0;
            var qSw = Stopwatch.StartNew();
            for (int s = 0; s < 100; s++)
            {
                for (int q = 0; q < 400; q++)
                {
                    float qy = 0.5f + (q % 20) * 0.3f;
                    float qz = ((q / 20) - 10f) * 0.32f;
                    if (Physics.Raycast(new Vector3(-10f, qy, qz), Vector3.right, out RaycastHit h, 1000f))
                    {
                        rayHits++;
                        hitDistSum += h.distance;
                    }
                }
                for (int q = 0; q < 200; q++)
                {
                    float qy = 0.5f + (q % 10) * 0.6f;
                    float qz = ((q / 10) - 10f) * 0.32f;
                    if (Physics.SphereCast(new Vector3(-10f, qy, qz), 0.25f, Vector3.right, out RaycastHit h, 1000f))
                    {
                        sphereHits++;
                        hitDistSum += h.distance;
                    }
                }
            }
            qSw.Stop();

            double usPerTick = 1_000_000.0 / Stopwatch.Frequency;
            double stormUs = sw.ElapsedTicks * usPerTick / Ticks;
            double queryUs = qSw.ElapsedTicks * usPerTick / 100.0;

            m_Output.WriteLine(
                $"[3D Contact Storm 200 ticks, 160 awake stacked boxes] {stormUs:F1} us/step " +
                $"(stays={staysDelta}, contactPts={ptsDelta})");
            m_Output.WriteLine(
                $"[3D Dense Closest Queries 100x(400 ray + 200 sphere, len=1000m)] {queryUs:F1} us/batch " +
                $"(rayHits={rayHits}, sphereHits={sphereHits}, distSum={hitDistSum:F3})");

            Assert.True(staysDelta > 10000);
            Assert.True(rayHits > 10000);
            Assert.True(sphereHits > 5000);
        }

        [Fact]
        public void Benchmark2DBox2DRealisticWorkload()
        {
            var floor = Make("floor2d", new Vector3(0f, -0.5f, 0f));
            floor.AddComponent<BoxCollider2D>().size = new Vector2(40f, 1f);

            var leftWall = Make("wall2d_l", new Vector3(-15f, 8f, 0f));
            leftWall.AddComponent<BoxCollider2D>().size = new Vector2(1f, 20f);
            var rightWall = Make("wall2d_r", new Vector3(15f, 8f, 0f));
            rightWall.AddComponent<BoxCollider2D>().size = new Vector2(1f, 20f);

            for (int i = 0; i < 6; i++)
            {
                var trig = Make("trig2d_" + i, new Vector3((i - 2.5f) * 4f, 2f, 0f));
                var bc = trig.AddComponent<BoxCollider2D>();
                bc.size = new Vector2(3f, 3f);
                bc.isTrigger = true;
            }

            var dynamics = new List<Rigidbody2D>(280);
            var kinematics = new List<Rigidbody2D>(40);
            var counters = new List<HotpathContactCounter2D>(140);

            for (int i = 0; i < 280; i++)
            {
                int gx = i % 20;
                int gy = i / 20;
                var go = Make("dyn2d_" + i, new Vector3((gx - 9.5f) * 1.1f, 0.7f + gy * 1.1f, 0f));
                var rb = go.AddComponent<Rigidbody2D>();
                if (i % 2 == 0)
                    go.AddComponent<BoxCollider2D>().size = new Vector2(0.95f, 0.95f);
                else
                    go.AddComponent<CircleCollider2D>().radius = 0.46f;
                if (i % 2 == 0)
                    counters.Add(go.AddComponent<HotpathContactCounter2D>());
                dynamics.Add(rb);
            }

            for (int i = 0; i < 40; i++)
            {
                var go = Make("kin2d_" + i, new Vector3((i - 19.5f) * 0.65f, 16f, 0f));
                var rb = go.AddComponent<Rigidbody2D>();
                rb.bodyType = RigidbodyType2D.Kinematic;
                go.AddComponent<BoxCollider2D>().size = new Vector2(0.5f, 0.5f);
                kinematics.Add(rb);
            }

            for (int i = 0; i < 20; i++) Physics2D.Simulate(Dt);

            const int Ticks = 500;
            var overlapBuf = new Collider2D[64];
            var contactFilter = new ContactFilter2D().NoFilter();
            long rayHits = 0, overlapHits = 0;
            long simTicks = 0, queryTicks = 0;

            var totalSw = Stopwatch.StartNew();
            var phaseSw = new Stopwatch();
            for (int step = 0; step < Ticks; step++)
            {
                float t = step * Dt;
                for (int k = 0; k < kinematics.Count; k++)
                    kinematics[k].MovePosition(new Vector2((k - 19.5f) * 0.65f, 16f + Mathf.Sin(t + k) * 0.5f));

                phaseSw.Restart();
                Physics2D.Simulate(Dt);
                phaseSw.Stop();
                simTicks += phaseSw.ElapsedTicks;

                phaseSw.Restart();
                for (int q = 0; q < 150; q++)
                {
                    float qx = ((q % 30) - 14.5f) * 0.8f;
                    var hit = Physics2D.Raycast(new Vector2(qx, 18f), Vector2.down, 25f);
                    if (hit.collider != null) rayHits++;
                }
                for (int q = 0; q < 50; q++)
                {
                    float qx = ((q % 10) - 4.5f) * 2.2f;
                    float qy = 1f + (q / 10) * 1.5f;
                    overlapHits += Physics2D.OverlapCircle(new Vector2(qx, qy), 1.5f, contactFilter, overlapBuf);
                }
                phaseSw.Stop();
                queryTicks += phaseSw.ElapsedTicks;
            }
            totalSw.Stop();

            double usPerTick = 1_000_000.0 / Stopwatch.Frequency;
            m_Output.WriteLine(
                $"[2D Box2D 500 ticks, 320 bodies, 200 queries/step] " +
                $"total={totalSw.ElapsedTicks * usPerTick / Ticks:F1} us/step | " +
                $"sim+cb={simTicks * usPerTick / Ticks:F1} us/step | " +
                $"queries={queryTicks * usPerTick / Ticks:F1} us/step (rayHits={rayHits}, overlapHits={overlapHits})");

            Assert.True(rayHits > 0);
            Assert.True(overlapHits > 0);
        }

        // ------------------------------------------------------------------ Permanent Regression Tests

        [Fact]
        public void Determinism_RepeatedRunsProduceBitExactTransformsContactsAndQueries()
        {
            (int[] posBits, int[] rotBits, long enters, long stays, long exits, long pts, long rayHits, long sphereHits, double distSum) RunOnce(string tag)
            {
                var scene = CreateIsolatedScene(tag);
                var ps = scene.GetPhysicsScene();

                var floor = MakeIn(scene, "floor", Vector3.zero);
                floor.AddComponent<MeshCollider>().sharedMesh = CreateGridFloorMesh(8, 8, 24f, 24f);

                var trig = MakeIn(scene, "trig", new Vector3(0f, 1.5f, 0f));
                var tbc = trig.AddComponent<BoxCollider>();
                tbc.size = new Vector3(4f, 3f, 4f);
                tbc.isTrigger = true;

                var bodies = new Rigidbody[60];
                var counters = new HotpathContactCounter3D[60];
                for (int i = 0; i < bodies.Length; i++)
                {
                    int gx = i % 5;
                    int gz = (i / 5) % 4;
                    int gy = i / 20;
                    var go = MakeIn(scene, "b_" + i, new Vector3((gx - 2f) * 1.1f, 0.7f + gy * 1.15f, (gz - 1.5f) * 1.1f));
                    var rb = go.AddComponent<Rigidbody>();
                    if (i % 3 == 0) go.AddComponent<BoxCollider>().size = new Vector3(0.95f, 0.95f, 0.95f);
                    else if (i % 3 == 1) go.AddComponent<SphereCollider>().radius = 0.46f;
                    else
                    {
                        var cc = go.AddComponent<CapsuleCollider>();
                        cc.radius = 0.35f;
                        cc.height = 1.05f;
                    }
                    counters[i] = go.AddComponent<HotpathContactCounter3D>();
                    bodies[i] = rb;
                }

                long rHits = 0, sHits = 0;
                double dSum = 0.0;
                for (int step = 0; step < 120; step++)
                {
                    if (step == 40)
                        for (int i = 0; i < 10; i++)
                            bodies[i * 5].AddForce(new Vector3(3f, 5f, -2f), ForceMode.Impulse);

                    ps.Simulate(Dt);

                    for (int q = 0; q < 20; q++)
                    {
                        float x = ((q % 5) - 2f) * 1.2f;
                        float z = ((q / 5) - 1.5f) * 1.2f;
                        if (ps.Raycast(new Vector3(x, 10f, z), Vector3.down, out RaycastHit hit, 30f))
                        {
                            rHits++;
                            dSum += hit.distance;
                        }
                    }
                    for (int q = 0; q < 10; q++)
                    {
                        if (ps.SphereCast(new Vector3(-8f, 0.8f + (q % 3) * 0.8f, (q - 5f) * 0.5f), 0.3f, Vector3.right, out RaycastHit hit, 20f))
                        {
                            sHits++;
                            dSum += hit.distance;
                        }
                    }
                }

                var pBits = new int[bodies.Length * 3];
                var rBits = new int[bodies.Length * 4];
                long en = 0, st = 0, ex = 0, cp = 0;
                for (int i = 0; i < bodies.Length; i++)
                {
                    var p = bodies[i].position;
                    var r = bodies[i].rotation;
                    pBits[i * 3 + 0] = BitConverter.SingleToInt32Bits(p.x);
                    pBits[i * 3 + 1] = BitConverter.SingleToInt32Bits(p.y);
                    pBits[i * 3 + 2] = BitConverter.SingleToInt32Bits(p.z);
                    rBits[i * 4 + 0] = BitConverter.SingleToInt32Bits(r.x);
                    rBits[i * 4 + 1] = BitConverter.SingleToInt32Bits(r.y);
                    rBits[i * 4 + 2] = BitConverter.SingleToInt32Bits(r.z);
                    rBits[i * 4 + 3] = BitConverter.SingleToInt32Bits(r.w);
                    en += counters[i].enters;
                    st += counters[i].stays;
                    ex += counters[i].exits;
                    cp += counters[i].totalContactPoints;
                }
                return (pBits, rBits, en, st, ex, cp, rHits, sHits, dSum);
            }

            var a = RunOnce("det_a");
            var b = RunOnce("det_b");

            Assert.Equal(a.posBits, b.posBits);
            Assert.Equal(a.rotBits, b.rotBits);
            Assert.Equal(a.enters, b.enters);
            Assert.Equal(a.stays, b.stays);
            Assert.Equal(a.exits, b.exits);
            Assert.Equal(a.pts, b.pts);
            Assert.Equal(a.rayHits, b.rayHits);
            Assert.Equal(a.sphereHits, b.sphereHits);
            Assert.Equal(BitConverter.DoubleToInt64Bits(a.distSum), BitConverter.DoubleToInt64Bits(b.distSum));
            Assert.True(a.enters > 0 && a.rayHits > 0 && a.sphereHits > 0);
        }

        [Fact]
        public void ClosestCastPruning_MatchesAllHitsMinimumTriggersInitialOverlapAndTriangleIndex()
        {
            var scene = CreateIsolatedScene("closest_cast");
            var ps = scene.GetPhysicsScene();

            // Collider at x=0 that encloses the ray/sphere origin (initial overlap must be skipped)
            var enclosing = MakeIn(scene, "enclosing", new Vector3(0f, 1f, 0f));
            enclosing.AddComponent<BoxCollider>().size = new Vector3(2f, 2f, 2f);

            // Trigger at x=4 (closer than any solid collider ahead)
            var triggerGo = MakeIn(scene, "trigger_near", new Vector3(4f, 1f, 0f));
            var triggerCol = triggerGo.AddComponent<BoxCollider>();
            triggerCol.size = new Vector3(1f, 2f, 2f);
            triggerCol.isTrigger = true;

            // 20 staggered solid colliders from x=7..64 + another trigger at x=12
            var solids = new List<Collider>();
            for (int i = 0; i < 20; i++)
            {
                var go = MakeIn(scene, "solid_" + i, new Vector3(7f + i * 3f, 1f, 0f));
                if (i % 3 == 0)
                {
                    var bc = go.AddComponent<BoxCollider>();
                    bc.size = new Vector3(1f, 2f, 2f);
                    solids.Add(bc);
                }
                else if (i % 3 == 1)
                {
                    var sc = go.AddComponent<SphereCollider>();
                    sc.radius = 0.7f;
                    solids.Add(sc);
                }
                else
                {
                    var cc = go.AddComponent<CapsuleCollider>();
                    cc.radius = 0.6f;
                    cc.height = 2f;
                    solids.Add(cc);
                }
            }

            // Triangle mesh at x=-10 for testing mesh_triangle_index remapping vs non-mesh (-1)
            var meshGo = MakeIn(scene, "mesh_target", new Vector3(-10f, 0f, 0f));
            var mc = meshGo.AddComponent<MeshCollider>();
            mc.sharedMesh = CreateGridFloorMesh(4, 4, 4f, 4f);

            ps.Simulate(Dt);

            // 1. Closest raycast ignoring triggers: must skip enclosing (distance==0) AND trigger at x=4, hitting solid_0 at x=6.5
            Assert.True(ps.Raycast(new Vector3(0f, 1f, 0f), Vector3.right, out RaycastHit rayIgnore, 100f, Physics.AllLayers, QueryTriggerInteraction.Ignore));
            Assert.Same(solids[0], rayIgnore.collider);
            Assert.InRange(rayIgnore.distance, 6.49f, 6.51f);
            Assert.Equal(-1, rayIgnore.triangleIndex);

            // 2. Closest raycast colliding with triggers: must hit trigger_near at x=3.5 (exercises needPreFilter==false path)
            Assert.True(ps.Raycast(new Vector3(0f, 1f, 0f), Vector3.right, out RaycastHit rayCollide, 100f, Physics.AllLayers, QueryTriggerInteraction.Collide));
            Assert.Same(triggerCol, rayCollide.collider);
            Assert.InRange(rayCollide.distance, 3.49f, 3.51f);

            // 3. RaycastAll with Collide must return trigger + all 20 solids (verifies needPreFilter==false never early-blocks)
            var allRayBuf = new RaycastHit[32];
            int allRayCount = ps.Raycast(new Vector3(0f, 1f, 0f), Vector3.right, allRayBuf, 100f, Physics.AllLayers, QueryTriggerInteraction.Collide);
            Assert.Equal(21, allRayCount);
            float minPositive = float.MaxValue;
            for (int i = 0; i < allRayCount; i++)
                if (allRayBuf[i].distance > 0f && allRayBuf[i].distance < minPositive)
                    minPositive = allRayBuf[i].distance;
            Assert.Equal(minPositive, rayCollide.distance, 4);

            // 4. Closest SphereCast ignoring triggers: skips enclosing box (initial overlap), skips trigger_near, hits solid_0
            Assert.True(ps.SphereCast(new Vector3(0f, 1f, 0f), 0.25f, Vector3.right, out RaycastHit sphereIgnore, 100f, Physics.AllLayers, QueryTriggerInteraction.Ignore));
            Assert.Same(solids[0], sphereIgnore.collider);
            Assert.InRange(sphereIgnore.distance, 6.24f, 6.26f);
            Assert.Equal(-1, sphereIgnore.triangleIndex);

            // 5. Closest SphereCast colliding with triggers: hits trigger_near
            Assert.True(ps.SphereCast(new Vector3(0f, 1f, 0f), 0.25f, Vector3.right, out RaycastHit sphereCollide, 100f, Physics.AllLayers, QueryTriggerInteraction.Collide));
            Assert.Same(triggerCol, sphereCollide.collider);
            Assert.InRange(sphereCollide.distance, 3.24f, 3.26f);

            // 6. Triangle mesh hit reports a valid triangle index >= 0
            Assert.True(ps.Raycast(new Vector3(-10f, 5f, 0f), Vector3.down, out RaycastHit meshHit, 20f));
            Assert.Same(mc, meshHit.collider);
            Assert.True(meshHit.triangleIndex >= 0 && meshHit.triangleIndex < 32);

            // 7. OverlapSphere Ignore vs Collide triggers
            var ovBuf = new Collider[16];
            int ovIgnore = ps.OverlapSphere(new Vector3(4f, 1f, 0f), 0.4f, ovBuf, Physics.AllLayers, QueryTriggerInteraction.Ignore);
            int ovCollide = ps.OverlapSphere(new Vector3(4f, 1f, 0f), 0.4f, ovBuf, Physics.AllLayers, QueryTriggerInteraction.Collide);
            Assert.Equal(0, ovIgnore);
            Assert.Equal(1, ovCollide);
            Assert.Same(triggerCol, ovBuf[0]);
        }

        [Fact]
        public void ContactIndex_MultiNeighborContactsAndMidStepDestructionScrubCleanly()
        {
            var scene = CreateIsolatedScene("contact_scrub");
            var ps = scene.GetPhysicsScene();

            var floor = MakeIn(scene, "floor", new Vector3(0f, -0.5f, 0f));
            floor.AddComponent<BoxCollider>().size = new Vector3(20f, 1f, 20f);

            var centerGo = MakeIn(scene, "center", new Vector3(0f, 0.5f, 0f));
            var centerRb = centerGo.AddComponent<Rigidbody>();
            centerRb.sleepThreshold = 0f;
            centerGo.AddComponent<BoxCollider>().size = Vector3.one;
            var centerCounter = centerGo.AddComponent<HotpathContactCounter3D>();

            var neighbors = new List<GameObject>();
            Vector3[] offsets =
            {
                new Vector3(0.95f, 0.5f, 0f),
                new Vector3(-0.95f, 0.5f, 0f),
                new Vector3(0f, 0.5f, 0.95f),
                new Vector3(0f, 0.5f, -0.95f),
                new Vector3(0f, 1.48f, 0f),
            };
            for (int i = 0; i < offsets.Length; i++)
            {
                var n = MakeIn(scene, "n_" + i, offsets[i]);
                var rb = n.AddComponent<Rigidbody>();
                rb.sleepThreshold = 0f;
                n.AddComponent<BoxCollider>().size = Vector3.one;
                n.AddComponent<HotpathContactCounter3D>();
                neighbors.Add(n);
            }

            // Establish simultaneous contacts with floor + all neighbors
            for (int i = 0; i < 10; i++) ps.Simulate(Dt);
            Assert.True(centerCounter.enters >= 2);
            Assert.True(centerCounter.stays > 0);
            Assert.True(centerCounter.totalContactPoints > 0);

            // Destroy half the neighbors while contacts are live -> exercises scrub_shape_world + contactEpoch
            for (int i = 0; i < 3; i++)
            {
                Object.DestroyImmediate(neighbors[i]);
                neighbors[i] = null;
            }

            // Continue stepping: surviving bodies must not crash and must still report contacts cleanly
            int staysBefore = centerCounter.stays;
            for (int i = 0; i < 15; i++) ps.Simulate(Dt);
            Assert.True(centerCounter.stays > staysBefore);
            Assert.True(float.IsFinite(centerRb.position.y));
        }

        [Fact]
        public void SleepWakeAndCompoundMassOverStackThreshold_AccurateAndClean()
        {
            var scene = CreateIsolatedScene("sleep_mass");
            var ps = scene.GetPhysicsScene();

            var floor = MakeIn(scene, "floor", new Vector3(0f, -0.5f, 0f));
            floor.AddComponent<BoxCollider>().size = new Vector3(30f, 1f, 30f);

            // Normal body (<= 16 shapes stack fast path in ua3_body_shape_mass & ua3_body_destroy)
            var smallGo = MakeIn(scene, "small_body", new Vector3(0f, 0.6f, 0f));
            var smallRb = smallGo.AddComponent<Rigidbody>();
            smallGo.AddComponent<BoxCollider>().size = Vector3.one;
            smallRb.SetDensity(2f);
            Assert.InRange(smallRb.mass, 1.99f, 2.01f);

            // Compound body with 20 child BoxColliders (> 16 shapes heap fallback path in ua3_body_shape_mass & ua3_body_destroy)
            var compoundGo = MakeIn(scene, "compound_body", new Vector3(6f, 2f, 0f));
            var compoundRb = compoundGo.AddComponent<Rigidbody>();
            for (int i = 0; i < 20; i++)
            {
                var child = new GameObject("c_" + i);
                child.transform.SetParent(compoundGo.transform, false);
                child.transform.localPosition = new Vector3((i % 5 - 2f) * 0.5f, (i / 5) * 0.5f, 0f);
                child.AddComponent<BoxCollider>().size = new Vector3(0.4f, 0.4f, 0.4f);
            }
            compoundRb.SetDensity(1.5f);
            // 20 boxes * 0.4^3 * 1.5 = 1.92
            Assert.InRange(compoundRb.mass, 1.90f, 1.94f);
            Assert.True(float.IsFinite(compoundRb.inertiaTensor.x) && compoundRb.inertiaTensor.x > 0f);

            // Let smallRb fall and sleep
            for (int i = 0; i < 150; i++) ps.Simulate(Dt);
            Assert.True(smallRb.IsSleeping());

            Vector3 sleptPos = smallRb.position;
            for (int i = 0; i < 20; i++) ps.Simulate(Dt);
            Assert.Equal(sleptPos, smallRb.position);
            Assert.True(smallRb.IsSleeping());

            // Wake with impulse and verify movement
            smallRb.AddForce(new Vector3(0f, 12f, 0f), ForceMode.Impulse);
            Assert.False(smallRb.IsSleeping());
            for (int i = 0; i < 5; i++) ps.Simulate(Dt);
            Assert.True(smallRb.position.y > sleptPos.y + 0.1f);

            // Destroy compound body (> 16 shapes) and step cleanly
            Object.DestroyImmediate(compoundGo);
            for (int i = 0; i < 5; i++) ps.Simulate(Dt);
        }

        [Fact]
        public void LifecycleChurn_FlatPtrTablesTombstoneRehashAndPointerReuseSafe()
        {
            var scene = CreateIsolatedScene("churn");
            var ps = scene.GetPhysicsScene();

            var floor = MakeIn(scene, "floor", new Vector3(0f, -0.5f, 0f));
            floor.AddComponent<BoxCollider>().size = new Vector3(40f, 1f, 40f);

            // Persistent sentinel body that must stay healthy throughout heavy create/destroy churn
            var sentinel = MakeIn(scene, "sentinel", new Vector3(0f, 1.5f, 0f));
            var sentinelRb = sentinel.AddComponent<Rigidbody>();
            var sentinelCol = sentinel.AddComponent<BoxCollider>();
            sentinelCol.size = Vector3.one;

            // 10 waves x 200 bodies = 2,000 body + collider + joint creations/destructions
            // (forces multiple FlatPtrSet/FlatPtrMap tombstone rehashes and heap address reuse)
            var wave = new GameObject[200];
            for (int w = 0; w < 10; w++)
            {
                for (int i = 0; i < wave.Length; i++)
                {
                    var go = new GameObject($"churn_{w}_{i}");
                    SceneManager.MoveGameObjectToScene(go, scene);
                    go.transform.position = new Vector3((i % 20 - 10f) * 1.2f, 2f + (i / 20) * 1.2f, 4f);
                    go.AddComponent<Rigidbody>();
                    var bc = go.AddComponent<BoxCollider>();
                    bc.size = new Vector3(0.8f, 0.8f, 0.8f);
                    if (i % 4 == 0)
                        Physics.IgnoreCollision(bc, sentinelCol, true);
                    if (i > 0 && i % 5 == 0)
                    {
                        var fj = go.AddComponent<FixedJoint>();
                        fj.connectedBody = wave[i - 1].GetComponent<Rigidbody>();
                    }
                    wave[i] = go;
                }
                ps.Simulate(Dt);
                for (int i = 0; i < wave.Length; i++)
                {
                    Object.DestroyImmediate(wave[i]);
                    wave[i] = null;
                }
                ps.Simulate(Dt);
            }

            Assert.True(float.IsFinite(sentinelRb.position.y));
            Assert.True(ps.Raycast(new Vector3(0f, 10f, 0f), Vector3.down, out RaycastHit hit, 20f));
            Assert.Same(sentinelCol, hit.collider);
        }

        [Fact]
        public void ConcurrentReadWriteContention_FastSharedMutexStress()
        {
            var sceneDef = new B3.SceneDef { EnablePcm = 1 };
            uint world = B3.ua3_world_create(new Vector3(0f, -9.81f, 0f), 2f, 0f, 1, in sceneDef);
            Assert.NotEqual(0u, world);
            try
            {
                var staticDef = new B3.BodyDef { Type = (int)B3.BodyType.Static, Rotation = Quaternion.identity };
                var shapeDef = new B3.ShapeDef
                {
                    Density = 1f,
                    Friction = 0.6f,
                    StaticFriction = 0.6f,
                    CategoryBits = 1ul,
                    MaskBits = ~0ul,
                    EnableContactEvents = 1,
                    UpdateBodyMass = 1,
                    LayerFlags = B3.LayerContactReports,
                };
                for (int i = 0; i < 40; i++)
                {
                    staticDef.Position = new Vector3((i % 10 - 4.5f) * 2f, 1f, (i / 10 - 1.5f) * 2f);
                    ulong body = B3.ua3_body_create(world, in staticDef);
                    Assert.NotEqual(0ul, body);
                    ulong shape = B3.ua3_shape_box(body, in shapeDef, Vector3.zero, Quaternion.identity, new Vector3(0.5f, 0.5f, 0.5f));
                    Assert.NotEqual(0ul, shape);
                }
                B3.ua3_world_step(world, Dt, 1);

                using var cts = new CancellationTokenSource();
                using var readersReady = new CountdownEvent(4);
                using var writersReady = new CountdownEvent(2);
                long totalReaderQueries = 0;
                long totalReaderHits = 0;
                Exception workerError = null;
                var readerThreads = new Thread[4];
                var writerThreads = new Thread[2];

                try
                {
                    for (int t = 0; t < readerThreads.Length; t++)
                    {
                        int tid = t;
                        readerThreads[t] = new Thread(() =>
                        {
                            try
                            {
                                long localQueries = 0;
                                long localHits = 0;
                                int step = 0;
                                B3.Hit hit;
                                ulong* overlapIds = stackalloc ulong[16];
                                readersReady.Signal();
                                while (!cts.IsCancellationRequested)
                                {
                                    float x = (((step + tid * 3) % 10) - 4.5f) * 2f;
                                    float z = ((((step + tid) / 10) % 4) - 1.5f) * 2f;
                                    if (B3.ua3_raycast(world, new Vector3(x, 8f, z), new Vector3(0f, -20f, 0f), ~0ul, 0, 1, &hit, 1) > 0)
                                        localHits++;
                                    if (B3.ua3_shapecast(world, (int)B3.Proxy.Sphere, new Vector3(-12f, 1f, z), Vector3.zero, Quaternion.identity, 0.3f, new Vector3(25f, 0f, 0f), ~0ul, 0, 1, &hit, 1) > 0)
                                        localHits++;
                                    if (B3.ua3_overlap(world, (int)B3.Proxy.Sphere, new Vector3(x, 1f, z), Vector3.zero, Quaternion.identity, 0.8f, ~0ul, 0, overlapIds, 16) > 0)
                                        localHits++;
                                    localQueries += 3;
                                    step++;
                                }
                                Interlocked.Add(ref totalReaderQueries, localQueries);
                                Interlocked.Add(ref totalReaderHits, localHits);
                            }
                            catch (Exception ex)
                            {
                                Interlocked.CompareExchange(ref workerError, ex, null);
                            }
                        }) { IsBackground = true };
                        readerThreads[t].Start();
                    }

                    Assert.True(readersReady.Wait(TimeSpan.FromSeconds(10)), "Reader threads failed to start");

                    // 2 concurrent writer threads acquire StateUniqueGuard (create/destroy bodies & shapes)
                    // simultaneously while main thread steps the scene, exercising FastSharedMutex multi-writer
                    // queueing (m_waitingWriters > 1) and writer-to-writer handoff alongside 4 active readers.
                    for (int w = 0; w < writerThreads.Length; w++)
                    {
                        int wid = w;
                        writerThreads[w] = new Thread(() =>
                        {
                            try
                            {
                                var tempBodies = new ulong[4];
                                var dynDef = new B3.BodyDef
                                {
                                    Type = (int)B3.BodyType.Dynamic,
                                    Rotation = Quaternion.identity,
                                    GravityScale = 1f,
                                    EnableSleep = 1,
                                    IsAwake = 1,
                                };
                                writersReady.Signal();
                                for (int iter = 0; iter < 60; iter++)
                                {
                                    for (int j = 0; j < tempBodies.Length; j++)
                                    {
                                        dynDef.Position = new Vector3((j - 1.5f) * 1.5f, 3f + wid * 2f, wid * 3f);
                                        ulong body = B3.ua3_body_create(world, in dynDef);
                                        B3.ua3_shape_box(body, in shapeDef, Vector3.zero, Quaternion.identity, new Vector3(0.4f, 0.4f, 0.4f));
                                        tempBodies[j] = body;
                                    }
                                    for (int j = 0; j < tempBodies.Length; j++)
                                        B3.ua3_body_destroy(tempBodies[j]);
                                }
                            }
                            catch (Exception ex)
                            {
                                Interlocked.CompareExchange(ref workerError, ex, null);
                            }
                        }) { IsBackground = true };
                        writerThreads[w].Start();
                    }

                    Assert.True(writersReady.Wait(TimeSpan.FromSeconds(10)), "Writer threads failed to start");
                    for (int iter = 0; iter < 60; iter++)
                        B3.ua3_world_step(world, Dt, 1);

                    foreach (var wt in writerThreads)
                        Assert.True(wt.Join(TimeSpan.FromSeconds(15)), "Writer thread deadlocked under FastSharedMutex multi-writer contention");
                }
                finally
                {
                    cts.Cancel();
                    foreach (var wt in writerThreads)
                        wt?.Join(TimeSpan.FromSeconds(15));
                    foreach (var rt in readerThreads)
                        rt?.Join(TimeSpan.FromSeconds(15));
                }

                Assert.Null(workerError);
                Assert.True(Volatile.Read(ref totalReaderQueries) > 0);
                Assert.True(Volatile.Read(ref totalReaderHits) > 0);
            }
            finally
            {
                B3.ua3_world_destroy(world);
            }
        }

        [Fact]
        public void NativeEdgeCases_NullBuffersTruncationInitialDepthAndVehicleBodyDestroy()
        {
            var sceneDef = new B3.SceneDef { EnablePcm = 1 };
            uint world = B3.ua3_world_create(new Vector3(0f, -9.81f, 0f), 2f, 0f, 1, in sceneDef);
            Assert.NotEqual(0u, world);
            try
            {
                var staticDef = new B3.BodyDef { Type = (int)B3.BodyType.Static, Rotation = Quaternion.identity };
                var dynDef = new B3.BodyDef
                {
                    Type = (int)B3.BodyType.Dynamic,
                    Rotation = Quaternion.identity,
                    GravityScale = 1f,
                    EnableSleep = 0,
                    IsAwake = 1,
                };
                var shapeDef = new B3.ShapeDef
                {
                    Density = 1f,
                    Friction = 0.6f,
                    StaticFriction = 0.6f,
                    CategoryBits = 1ul,
                    MaskBits = ~0ul,
                    EnableContactEvents = 1,
                    UpdateBodyMass = 1,
                    LayerFlags = B3.LayerContactReports,
                };

                // Floor + dynamic box resting on it
                staticDef.Position = new Vector3(0f, -0.5f, 0f);
                ulong floorBody = B3.ua3_body_create(world, in staticDef);
                ulong floorShape = B3.ua3_shape_box(floorBody, in shapeDef, Vector3.zero, Quaternion.identity, new Vector3(10f, 0.5f, 10f));

                dynDef.Position = new Vector3(0f, 0.45f, 0f);
                ulong boxBody = B3.ua3_body_create(world, in dynDef);
                ulong boxShape = B3.ua3_shape_box(boxBody, in shapeDef, Vector3.zero, Quaternion.identity, new Vector3(0.5f, 0.5f, 0.5f));

                // Two identical co-planar boxes at exact same distance x=5 for closest tie-breaking
                staticDef.Position = new Vector3(5f, 5f, 0f);
                ulong tieA = B3.ua3_body_create(world, in staticDef);
                B3.ua3_shape_box(tieA, in shapeDef, Vector3.zero, Quaternion.identity, new Vector3(0.5f, 0.5f, 0.5f));
                ulong tieB = B3.ua3_body_create(world, in staticDef);
                B3.ua3_shape_box(tieB, in shapeDef, Vector3.zero, Quaternion.identity, new Vector3(0.5f, 0.5f, 0.5f));

                for (int i = 0; i < 5; i++) B3.ua3_world_step(world, Dt, 1);

                // 1. ua3_shape_contacts null buffer / negative & zero capacity / truncated capacity
                int fullContacts = B3.ua3_shape_contacts(boxShape, null, 0);
                Assert.True(fullContacts >= 2, $"Expected >=2 contact points, got {fullContacts}");
                Assert.Equal(fullContacts, B3.ua3_shape_contacts(boxShape, null, -5));
                B3.Contact oneContact;
                Assert.Equal(fullContacts, B3.ua3_shape_contacts(boxShape, &oneContact, 1));
                Assert.True(oneContact.ShapeA == boxShape || oneContact.ShapeB == boxShape);
                Assert.True(oneContact.ShapeA == floorShape || oneContact.ShapeB == floorShape);

                // 2. ua3_world_events null buffer / negative capacity / zero capacity
                int persistCount = B3.ua3_world_events(world, (int)B3.Events.ContactPersist, null, 0);
                Assert.True(persistCount >= 1);
                Assert.Equal(persistCount, B3.ua3_world_events(world, (int)B3.Events.ContactPersist, null, -1));

                // 3. Closest raycast & shapecast with null hits / capacity == 0
                Assert.Equal(1, B3.ua3_raycast(world, new Vector3(0f, 5f, 0f), new Vector3(20f, 0f, 0f), ~0ul, 0, 1, null, 0));
                Assert.Equal(1, B3.ua3_shapecast(world, (int)B3.Proxy.Sphere, new Vector3(0f, 5f, 0f), Vector3.zero, Quaternion.identity, 0.2f, new Vector3(20f, 0f, 0f), ~0ul, 0, 1, null, 0));

                // 4. Exact-distance tie-breaking is deterministic across repeated closest raycasts
                B3.Hit tieHit1, tieHit2;
                Assert.Equal(1, B3.ua3_raycast(world, new Vector3(0f, 5f, 0f), new Vector3(20f, 0f, 0f), ~0ul, 0, 1, &tieHit1, 1));
                Assert.Equal(1, B3.ua3_raycast(world, new Vector3(0f, 5f, 0f), new Vector3(20f, 0f, 0f), ~0ul, 0, 1, &tieHit2, 1));
                Assert.Equal(tieHit1.Shape, tieHit2.Shape);
                Assert.Equal(tieHit1.Fraction, tieHit2.Fraction);

                // 5. QueryInitialDepth (bit 4 = 16) on closest spherecast starting inside box reports negative MTD fraction
                B3.Hit depthHit;
                const int QueryInitialDepth = 16;
                int depthCount = B3.ua3_shapecast(world, (int)B3.Proxy.Sphere, new Vector3(5f, 5f, 0f), Vector3.zero, Quaternion.identity, 0.25f, new Vector3(10f, 0f, 0f), ~0ul, QueryInitialDepth, 1, &depthHit, 1);
                Assert.Equal(1, depthCount);
                Assert.True(depthHit.Fraction <= 0f, $"Expected negative/zero MTD penetration fraction, got {depthHit.Fraction}");
            }
            finally
            {
                B3.ua3_world_destroy(world);
            }

            // 6. Vehicle + WheelCollider step (update_vehicles scratch pooling) and body destroy (backward vehicle loop)
            var vScene = CreateIsolatedScene("vehicle_destroy");
            var vPs = vScene.GetPhysicsScene();
            var vFloor = MakeIn(vScene, "v_floor", new Vector3(0f, -0.5f, 0f));
            vFloor.AddComponent<BoxCollider>().size = new Vector3(40f, 1f, 40f);

            var car = MakeIn(vScene, "car", new Vector3(0f, 1.0f, 0f));
            var carRb = car.AddComponent<Rigidbody>();
            carRb.mass = 1200f;
            car.AddComponent<BoxCollider>().size = new Vector3(1.8f, 0.6f, 3.6f);
            Vector3[] wheelOffsets =
            {
                new Vector3(-0.8f, -0.2f, 1.2f),
                new Vector3(0.8f, -0.2f, 1.2f),
                new Vector3(-0.8f, -0.2f, -1.2f),
                new Vector3(0.8f, -0.2f, -1.2f),
            };
            for (int i = 0; i < wheelOffsets.Length; i++)
            {
                var w = new GameObject("w_" + i);
                w.transform.SetParent(car.transform, false);
                w.transform.localPosition = wheelOffsets[i];
                var wc = w.AddComponent<WheelCollider>();
                wc.radius = 0.35f;
                wc.suspensionDistance = 0.25f;
            }
            for (int i = 0; i < 10; i++) vPs.Simulate(Dt);
            Assert.True(float.IsFinite(carRb.position.y));
            Object.DestroyImmediate(car);
            for (int i = 0; i < 5; i++) vPs.Simulate(Dt);
        }
    }
}

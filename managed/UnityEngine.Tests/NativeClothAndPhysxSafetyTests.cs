using System;
using System.Collections.Generic;
using Unbound.Box3D;
using Unbound.Runtime;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed unsafe class NativeClothAndPhysxSafetyTests : IDisposable
    {
        static int s_SceneCounter;
        readonly List<GameObject> m_Objects = new List<GameObject>();
        readonly List<Scene> m_Scenes = new List<Scene>();
        readonly Scene m_OriginalScene;

        public NativeClothAndPhysxSafetyTests()
        {
            Physics.gravity = new Vector3(0f, -9.81f, 0f);
            Physics.simulationMode = SimulationMode.Script;
            m_OriginalScene = SceneManager.GetActiveScene();
        }

        public void Dispose()
        {
            if (m_OriginalScene.isLoaded && SceneManager.GetActiveScene() != m_OriginalScene)
                SceneManager.SetActiveScene(m_OriginalScene);
            foreach (var go in m_Objects)
                if (go != null) Object.DestroyImmediate(go);
            foreach (var scene in m_Scenes)
                if (scene.isLoaded) SceneOperations.Unload(scene);
        }

        static ulong CreateSimpleQuadCloth()
        {
            // 4 particles (top two fixed with invMass = 0, bottom two dynamic with invMass = 1)
            float[] particles =
            {
                0f, 1f, 0f, 0f,
                1f, 1f, 0f, 0f,
                0f, 0f, 0f, 1f,
                1f, 0f, 0f, 1f,
            };
            uint[] triangles = { 0, 2, 1, 1, 2, 3 };
            fixed (float* p = particles)
            fixed (uint* t = triangles)
                return ClothNative.uac_cloth_create(p, 4, t, 2, new Vector3(0f, -1f, 0f), 1);
        }

        [Fact]
        public void ClothBoundsChecksOobVirtualAndSelfCollisionIndicesAndHandlesEmptySimulate()
        {
            ulong cloth = CreateSimpleQuadCloth();
            Assert.NotEqual(0UL, cloth);
            try
            {
                // Mix valid and out-of-bounds virtual particle indices (particle >= 4, weight >= 1).
                uint[] vpIndices =
                {
                    0, 1, 2, 0,      // valid
                    0, 1, 999, 0,    // OOB particle
                    0, 1, 2, 42,     // OOB weight
                    1, 2, 3, 0,      // valid
                };
                float[] vpWeights = { 1f / 3f, 1f / 3f, 1f / 3f };
                fixed (uint* pi = vpIndices)
                fixed (float* pw = vpWeights)
                    ClothNative.uac_cloth_virtual_particles(cloth, pi, 4, pw, 1);

                // Mix valid and out-of-bounds self-collision indices.
                uint[] selfIndices = { 0, 3, 4, 1024, uint.MaxValue };
                fixed (uint* ps = selfIndices)
                    ClothNative.uac_cloth_self_collision_indices(cloth, ps, selfIndices.Length);

                // Redundant set_simulated(1) must be a no-op and cloth must still step cleanly.
                ClothNative.uac_cloth_set_simulated(cloth, 1);
                ClothNative.uac_cloth_set_simulated(cloth, 1);
                ClothNative.uac_simulate(0.02f);

                // Invalid dt (0, negative, NaN) must be ignored cleanly.
                ClothNative.uac_simulate(0f);
                ClothNative.uac_simulate(-0.02f);
                ClothNative.uac_simulate(float.NaN);

                // Remove from solver so beginSimulation returns false; endSimulation must not fire.
                ClothNative.uac_cloth_set_simulated(cloth, 0);
                ClothNative.uac_cloth_set_simulated(cloth, 0);
                ClothNative.uac_simulate(0.02f);

                // Re-add and verify particles remain finite after stepping.
                ClothNative.uac_cloth_set_simulated(cloth, 1);
                ClothNative.uac_simulate(0.02f);

                float[] outParticles = new float[16];
                int count;
                fixed (float* op = outParticles)
                    count = ClothNative.uac_cloth_particles(cloth, op, 4);
                Assert.Equal(4, count);
                foreach (float v in outParticles)
                    Assert.True(float.IsFinite(v));
            }
            finally
            {
                ClothNative.uac_cloth_destroy(cloth);
            }
        }

        [Fact]
        public void PhysxCrossSceneShapeMigrationCleansPreviousSceneIgnoresWithoutUaf()
        {
            var sceneA = SceneManager.CreateScene("PhysxMigA" + s_SceneCounter++, new CreateSceneParameters(LocalPhysicsMode.Physics3D));
            var sceneB = SceneManager.CreateScene("PhysxMigB" + s_SceneCounter++, new CreateSceneParameters(LocalPhysicsMode.Physics3D));
            m_Scenes.Add(sceneA);
            m_Scenes.Add(sceneB);

            var prev = SceneManager.GetActiveScene();
            GameObject goStay, goMove, goOtherB;
            SceneManager.SetActiveScene(sceneA);
            try
            {
                goStay = new GameObject("StayInA");
                m_Objects.Add(goStay);
                goStay.transform.position = Vector3.zero;
                var colStay = goStay.AddComponent<BoxCollider>();
                goStay.AddComponent<Rigidbody>().isKinematic = true;

                goMove = new GameObject("MoveAToB");
                m_Objects.Add(goMove);
                goMove.transform.position = new Vector3(0f, 2f, 0f);
                var colMove = goMove.AddComponent<BoxCollider>();
                goMove.AddComponent<Rigidbody>();

                // Register an ignore pair in sceneA between goStay and goMove.
                Physics.IgnoreCollision(colStay, colMove, true);
                sceneA.GetPhysicsScene().Simulate(0.02f);
            }
            finally
            {
                SceneManager.SetActiveScene(prev);
            }

            // Migrate goMove to sceneB so its retained PxShape leaves sceneA.
            SceneManager.MoveGameObjectToScene(goMove, sceneB);
            sceneB.GetPhysicsScene().Simulate(0.02f);

            // Create another object in sceneB so sceneB is exercised, then destroy goMove in sceneB.
            SceneManager.SetActiveScene(sceneB);
            try
            {
                goOtherB = new GameObject("OtherInB");
                m_Objects.Add(goOtherB);
                goOtherB.transform.position = new Vector3(0f, -5f, 0f);
                goOtherB.AddComponent<BoxCollider>();
            }
            finally
            {
                SceneManager.SetActiveScene(prev);
            }

            Object.DestroyImmediate(goMove);
            sceneB.GetPhysicsScene().Simulate(0.02f);

            // Destroying goStay in sceneA previously dereferenced the freed PxShape* left in sceneA's ignores!
            Object.DestroyImmediate(goStay);
            sceneA.GetPhysicsScene().Simulate(0.02f);
        }

        [Fact]
        public void PhysxRetainedShapeCrossSceneAttachScrubsPreviousWorldState()
        {
            var sceneDef = new B3.SceneDef();
            uint worldA = B3.ua3_world_create(new Vector3(0f, -9.81f, 0f), 2f, 1f, 1, sceneDef);
            uint worldB = B3.ua3_world_create(new Vector3(0f, -9.81f, 0f), 2f, 1f, 1, sceneDef);
            Assert.NotEqual(0u, worldA);
            Assert.NotEqual(0u, worldB);
            try
            {
                var staticDef = new B3.BodyDef
                {
                    Type = (int)B3.BodyType.Static,
                    Position = Vector3.zero,
                    Rotation = Quaternion.identity,
                };
                var dynDef = new B3.BodyDef
                {
                    Type = (int)B3.BodyType.Dynamic,
                    Position = Vector3.zero,
                    Rotation = Quaternion.identity,
                    AngularDamping = 0.05f,
                };
                ulong bodyStayA = B3.ua3_body_create(worldA, staticDef);
                ulong bodyMoveA = B3.ua3_body_create(worldA, dynDef);
                ulong bodyB = B3.ua3_body_create(worldB, dynDef);

                var shapeDef = new B3.ShapeDef
                {
                    Density = 1f,
                    Friction = 0.5f,
                    Restitution = 0f,
                    CategoryBits = 1,
                    MaskBits = ~0UL,
                    EnableContactEvents = 1,
                };
                ulong shapeStayA = B3.ua3_shape_box(bodyStayA, shapeDef, Vector3.zero, Quaternion.identity, Vector3.one);
                ulong shapeMove = B3.ua3_shape_box(bodyMoveA, shapeDef, Vector3.zero, Quaternion.identity, Vector3.one);
                Assert.NotEqual(0UL, shapeStayA);
                Assert.NotEqual(0UL, shapeMove);

                // Populate both contact state and ignore pairs in worldA.
                B3.ua3_world_step(worldA, 0.02f, 1);
                B3.ua3_ignore_pair(worldA, shapeStayA, shapeMove, 1);
                B3.ua3_world_step(worldA, 0.02f, 1);

                // Re-attach the retained PxShape directly onto a body in worldB.
                var migrateDef = shapeDef;
                migrateDef.ExistingShape = shapeMove;
                ulong migrated = B3.ua3_shape_box(bodyB, migrateDef, Vector3.zero, Quaternion.identity, Vector3.one);
                Assert.Equal(shapeMove, migrated);
                B3.ua3_world_step(worldB, 0.02f, 1);

                // Destroy the migrated shape and worldB completely.
                B3.ua3_shape_destroy(migrated, 0);
                B3.ua3_body_destroy(bodyB);
                B3.ua3_world_destroy(worldB);
                worldB = 0;

                // worldA must no longer retain any dangling PxShape* in touch/contactPairs/triggers/ignored.
                B3.ua3_world_step(worldA, 0.02f, 1);
                B3.ua3_shape_destroy(shapeStayA, 0);
                B3.ua3_body_destroy(bodyStayA);
                B3.ua3_body_destroy(bodyMoveA);
                B3.ua3_world_step(worldA, 0.02f, 1);
            }
            finally
            {
                if (worldB != 0) B3.ua3_world_destroy(worldB);
                if (worldA != 0) B3.ua3_world_destroy(worldA);
            }
        }

        [Fact]
        public void PhysxRejectsNanDirectionsAndSanitizesZeroOrNanQuaternions()
        {
            var boxGo = new GameObject("TargetBox");
            m_Objects.Add(boxGo);
            boxGo.transform.position = new Vector3(0f, 0f, 5f);
            var box = boxGo.AddComponent<BoxCollider>();
            Physics.Simulate(0.02f);

            // Managed Physics queries must reject NaN / Infinity directions without touching PhysX.
            var nanDir = new Vector3(float.NaN, 0f, 1f);
            var infDir = new Vector3(0f, float.PositiveInfinity, 1f);
            Assert.False(Physics.Raycast(Vector3.zero, nanDir, out _));
            Assert.False(Physics.Raycast(Vector3.zero, infDir, out _));
            Assert.False(Physics.SphereCast(Vector3.zero, 0.5f, nanDir, out _));
            Assert.False(Physics.SphereCast(Vector3.zero, 0.5f, infDir, out _));
            Assert.Empty(Physics.RaycastAll(Vector3.zero, nanDir));

            // Control: valid forward raycast hits TargetBox.
            Assert.True(Physics.Raycast(Vector3.zero, Vector3.forward, out var hit, 20f));
            Assert.Equal(box, hit.collider);

            // Native direct guards: NaN translation and zero/NaN quaternions must not crash or produce NaN poses.
            var sceneDef = new B3.SceneDef();
            uint world = B3.ua3_world_create(new Vector3(0f, -9.81f, 0f), 2f, 1f, 1, sceneDef);
            Assert.NotEqual(0u, world);
            try
            {
                var zeroQuat = new Quaternion(0f, 0f, 0f, 0f);
                var nanQuat = new Quaternion(float.NaN, 0f, 0f, 1f);

                var bodyDef = new B3.BodyDef
                {
                    Type = 2,
                    Position = new Vector3(1f, 2f, 3f),
                    Rotation = zeroQuat,
                    LinearDamping = 0f,
                    AngularDamping = 0.05f,
                };
                ulong body = B3.ua3_body_create(world, bodyDef);
                Assert.NotEqual(0UL, body);

                B3.ua3_body_set_transform(body, new Vector3(1f, 2f, 3f), nanQuat);
                var shapeDef = new B3.ShapeDef
                {
                    Density = 1f,
                    Friction = 0.5f,
                    Restitution = 0f,
                    CategoryBits = 1,
                    MaskBits = ~0UL,
                };
                ulong shape = B3.ua3_shape_box(body, shapeDef, Vector3.zero, zeroQuat, new Vector3(0.5f, 0.5f, 0.5f));
                Assert.NotEqual(0UL, shape);
                ulong capsule = B3.ua3_shape_capsule_geometry(body, shapeDef, Vector3.zero, nanQuat, 0.25f, 0.5f);
                Assert.NotEqual(0UL, capsule);

                B3.Hit rawHit;
                Assert.Equal(0, B3.ua3_raycast(world, Vector3.zero, nanDir, ~0UL, 0, 1, &rawHit, 1));
                Assert.Equal(0, B3.ua3_shapecast(world, (int)B3.Proxy.Box, Vector3.zero, Vector3.one, zeroQuat, 0f, nanDir, ~0UL, 0, 1, &rawHit, 1));
                Assert.Equal(0, B3.ua3_shapecast(world, (int)B3.Proxy.Sphere, Vector3.zero, Vector3.zero, Quaternion.identity, float.NaN, Vector3.forward, ~0UL, 0, 1, &rawHit, 1));
                Assert.Equal(0, B3.ua3_shape_raycast(shape, Vector3.zero, nanDir, 0, out rawHit));

                // Control: valid native raycast hits the box whose zero/NaN rotations were normalized to identity.
                Assert.Equal(1, B3.ua3_raycast(world, new Vector3(1f, 2f, 0f), new Vector3(0f, 0f, 10f), ~0UL, 0, 1, &rawHit, 1));
                Assert.True(rawHit.Shape == shape || rawHit.Shape == capsule);

                B3.ua3_shape_destroy(capsule, 0);
                B3.ua3_shape_destroy(shape, 0);
                B3.ua3_body_destroy(body);
            }
            finally
            {
                B3.ua3_world_destroy(world);
            }
        }
    }
}

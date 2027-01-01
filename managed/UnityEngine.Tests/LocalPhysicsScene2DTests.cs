using System;
using System.Collections.Generic;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Records the 2D contact messages a local physics scene's step sends, and what the
    /// static and per-scene queries see from inside the callback.</summary>
    public class LocalSceneContactProbe : MonoBehaviour
    {
        public readonly List<string> log = new List<string>();
        public PhysicsScene2D scene;

        void OnCollisionEnter2D(Collision2D c)
        {
            log.Add("Enter:" + c.collider.name);
            var fromStatic = Physics2D.Raycast(new Vector2(-20f, 10f), Vector2.down, 100f);
            var fromScene = scene.Raycast(new Vector2(21.5f, 10f), Vector2.down, 100f);
            log.Add("static:" + (fromStatic.collider != null ? fromStatic.collider.name : "none"));
            log.Add("scene:" + (fromScene.collider != null ? fromScene.collider.name : "none"));
        }
    }

    /// <summary>Deactivates a target when its GameObject first collides, or when a contact ends.</summary>
    public class DeactivateOnCollision2D : MonoBehaviour
    {
        public GameObject target;
        public bool onExit;
        void OnCollisionEnter2D(Collision2D c) { if (!onExit && target != null) target.SetActive(false); }
        void OnCollisionExit2D(Collision2D c) { if (onExit && target != null) target.SetActive(false); }
    }

    /// <summary>Puts its body at a spawn point when its parent changes.</summary>
    public class SpawnOnParentChange2D : MonoBehaviour
    {
        public Vector2 spawn;
        void OnTransformParentChanged() => GetComponent<Rigidbody2D>().position = spawn;
    }

    /// <summary>Disables a sibling collider when one of its contacts ends.</summary>
    public class DisableSiblingOnExit2D : MonoBehaviour
    {
        public Collider2D sibling;
        void OnCollisionExit2D(Collision2D c) { if (sibling != null) sibling.enabled = false; }
    }

    /// <summary>On its first collision, moves a body of another scene under this GameObject and gives
    /// it a new collider, both inside the callback.</summary>
    public class AdoptOnCollision2D : MonoBehaviour
    {
        public Rigidbody2D adopted;
        public BoxCollider2D added;
        void OnCollisionEnter2D(Collision2D c)
        {
            if (added != null || adopted == null) return;
            adopted.transform.SetParent(transform, true);
            added = adopted.gameObject.AddComponent<BoxCollider2D>();
            added.offset = new Vector2(0f, 2f);
        }
    }

    /// <summary>
    /// Local 2D physics scenes (6000.0 Scripting API: LocalPhysicsMode, CreateSceneParameters,
    /// PhysicsScene2D, PhysicsScene2D.Simulate, PhysicsSceneExtensions2D.GetPhysicsScene2D), as the
    /// Unity 6000.0.71f1 Editor answers them in tests/projects/localphysics: a scene created with
    /// LocalPhysicsMode.Physics2D owns its own physics scene, simulated only by its Simulate (in any
    /// simulation mode) and searched only by its queries; Physics2D's static queries and steps are the
    /// default scene's; a body that changes physics scene starts at rest; a joint refuses a body of
    /// another physics scene; a created scene's physics scene is invalid after its unload. Each test
    /// has a control where one shared world would give another answer.
    /// </summary>
    public class LocalPhysicsScene2DTests : IDisposable
    {
        const float Dt = 0.02f;
        static int s_Created;
        readonly List<GameObject> m_Made = new List<GameObject>();
        readonly List<Scene> m_Scenes = new List<Scene>();
        readonly Scene m_Active;

        public LocalPhysicsScene2DTests()
        {
            Physics2D.autoSyncTransforms = true;
            Physics2D.gravity = new Vector2(0f, -9.81f);
            Physics2D.queriesHitTriggers = true;
            Physics2D.queriesStartInColliders = true;
            Physics2D.autoSyncTransforms = true;
            Physics2D.callbacksOnDisable = true;
            for (int i = 0; i < 32; i++) Physics2D.SetLayerCollisionMask(i, -1);
            Physics2D.simulationMode = SimulationMode2D.Script;
            m_Active = SceneManager.GetActiveScene();
        }

        public void Dispose()
        {
            Physics2D.simulationMode = SimulationMode2D.Script;
            if (m_Active.isLoaded && SceneManager.GetActiveScene() != m_Active) SceneManager.SetActiveScene(m_Active);
            foreach (var go in m_Made)
                if (go != null) Object.DestroyImmediate(go);
            foreach (var scene in m_Scenes)
                if (scene.isLoaded) SceneOperations.Unload(scene);
            Physics2D.Simulate(Dt);
        }

        Scene LocalScene()
        {
            var scene = SceneManager.CreateScene("LocalPhysics2D" + s_Created++, new CreateSceneParameters(LocalPhysicsMode.Physics2D));
            m_Scenes.Add(scene);
            return scene;
        }

        GameObject Make(string name, Vector2 position, Scene? scene = null)
        {
            var go = new GameObject(name);
            m_Made.Add(go);
            go.transform.position = new Vector3(position.x, position.y, 0f);
            if (scene.HasValue) SceneManager.MoveGameObjectToScene(go, scene.Value);
            return go;
        }

        Rigidbody2D Box(string name, Vector2 position, Scene? scene = null)
        {
            var go = Make(name, position, scene);
            go.AddComponent<BoxCollider2D>();
            return go.AddComponent<Rigidbody2D>();
        }

        GameObject Floor(string name, Vector2 position, Scene? scene = null)
        {
            var go = Make(name, position, scene);
            go.AddComponent<BoxCollider2D>().size = new Vector2(4f, 1f);
            return go;
        }

        static void Step(PhysicsScene2D scene, int steps)
        {
            for (int i = 0; i < steps; i++) Assert.True(scene.Simulate(Dt));
        }

        static void Run(int steps)
        {
            for (int i = 0; i < steps; i++) Assert.True(Physics2D.Simulate(Dt));
        }

        [Fact]
        public void ALocalSceneOwnsItsPhysicsScene()
        {
            var local = LocalScene();
            var physics = local.GetPhysicsScene2D();
            Assert.NotEqual(Physics2D.defaultPhysicsScene, physics);
            Assert.True(physics.IsValid());
            Assert.True(physics.IsEmpty());
            Assert.Equal(physics, local.GetPhysicsScene2D());
            Assert.Equal(Physics.defaultPhysicsScene, local.GetPhysicsScene());
            Assert.Equal(Physics2D.defaultPhysicsScene, SceneManager.GetActiveScene().GetPhysicsScene2D());
            // A static collider alone counts (tests/projects/localphysics p2.lone.empty).
            Floor("Lone", new Vector2(0f, -50f), local);
            Assert.False(physics.IsEmpty());
        }

        [Fact]
        public void OverlappingBodiesOfTwoPhysicsScenesDoNotTouch()
        {
            var local = LocalScene();
            var physics = local.GetPhysicsScene2D();
            var localBody = Box("LocalBody", new Vector2(0f, 5f), local);
            var defaultBody = Box("DefaultBody", new Vector2(0f, 5f));
            // Control: the same overlap in one physics scene pushes the bodies apart.
            var pushed = Box("Pushed", new Vector2(40f, 5f));
            Box("Pusher", new Vector2(40f, 5f));

            Run(5);
            Assert.Equal(new Vector2(0f, 5f), localBody.position);
            Assert.Equal(0f, defaultBody.position.x);
            Assert.NotEqual(40f, pushed.position.x);
            Assert.False(localBody.GetComponent<Collider2D>().IsTouching(defaultBody.GetComponent<Collider2D>()));

            float defaultY = defaultBody.position.y;
            Step(physics, 5);
            Assert.True(localBody.position.y < 5f);
            Assert.Equal(0f, localBody.position.x);
            Assert.Equal(defaultY, defaultBody.position.y);
        }

        [Fact]
        public void ALocalSceneStepsInAnySimulationModeAndTheDefaultOneOnlyInScript()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var local = LocalScene();
            var physics = local.GetPhysicsScene2D();
            var body = Box("Mode", new Vector2(0f, 5f), local);
            Physics2D.simulationMode = SimulationMode2D.FixedUpdate;
            Assert.True(physics.Simulate(Dt));
            Assert.True(body.position.y < 5f);
            Assert.False(Physics2D.Simulate(Dt));
            Assert.False(Physics2D.defaultPhysicsScene.Simulate(Dt));
        }

        [Fact]
        public void QueriesSearchOnlyTheirPhysicsScene()
        {
            var local = LocalScene();
            var physics = local.GetPhysicsScene2D();
            Floor("LocalFloor", new Vector2(20f, 0f), local);
            Floor("DefaultFloor", new Vector2(-20f, 0f));
            var body = Box("Caster", new Vector2(0f, 5f), local);
            body.gravityScale = 0f;
            var wallLocal = Make("LocalWall", new Vector2(10f, 5f), local);
            wallLocal.AddComponent<BoxCollider2D>().size = new Vector2(1f, 4f);
            var wallDefault = Make("DefaultWall", new Vector2(5f, 5f));
            wallDefault.AddComponent<BoxCollider2D>().size = new Vector2(1f, 4f);

            Assert.Null(Physics2D.Raycast(new Vector2(20f, 10f), Vector2.down, 100f).collider);
            Assert.Equal("DefaultFloor", Physics2D.Raycast(new Vector2(-20f, 10f), Vector2.down, 100f).collider.name);
            Assert.Equal("LocalFloor", physics.Raycast(new Vector2(20f, 10f), Vector2.down, 100f).collider.name);
            Assert.Null(physics.Raycast(new Vector2(-20f, 10f), Vector2.down, 100f).collider);
            Assert.Null(Physics2D.OverlapPoint(new Vector2(20f, 0f)));
            Assert.Equal("LocalFloor", physics.OverlapPoint(new Vector2(20f, 0f)).name);
            // A body's cast searches its own physics scene: the nearer default wall is not hit.
            var hits = new RaycastHit2D[4];
            Assert.True(body.Cast(Vector2.right, hits, 100f) > 0);
            Assert.Equal("LocalWall", hits[0].collider.name);
        }

        [Fact]
        public void ContactsOfALocalStepAreSentAndStaticQueriesInTheirCallbacksSearchTheDefaultScene()
        {
            var local = LocalScene();
            var physics = local.GetPhysicsScene2D();
            Floor("LocalFloor", new Vector2(20f, 0f), local);
            Floor("DefaultFloor", new Vector2(-20f, 0f));
            var dropper = Box("Dropper", new Vector2(20f, 1.6f), local);
            var probe = dropper.gameObject.AddComponent<LocalSceneContactProbe>();
            probe.scene = physics;

            Run(30);
            Assert.Empty(probe.log);
            Step(physics, 30);
            Assert.Equal(new[] { "Enter:LocalFloor", "static:DefaultFloor", "scene:LocalFloor" }, probe.log);
        }

        [Fact]
        public void ABodyThatChangesPhysicsSceneStartsAtRest()
        {
            var local = LocalScene();
            var body = Box("Mover", new Vector2(0f, 5f));
            body.gravityScale = 0f;
            body.linearVelocity = new Vector2(3f, 0f);
            body.angularVelocity = 90f;
            SceneManager.MoveGameObjectToScene(body.gameObject, local);
            Assert.Equal(Vector2.zero, body.linearVelocity);
            Assert.Equal(0f, body.angularVelocity);
            Step(local.GetPhysicsScene2D(), 1);
            Assert.Equal(new Vector2(0f, 5f), body.position);

            // Control: within its physics scene a body keeps its velocity across a step.
            body.linearVelocity = new Vector2(2f, 0f);
            Step(local.GetPhysicsScene2D(), 1);
            Assert.Equal(new Vector2(2f, 0f), body.linearVelocity);

            SceneManager.MoveGameObjectToScene(body.gameObject, m_Active);
            Assert.Equal(Vector2.zero, body.linearVelocity);
        }

        [Fact]
        public void AJointRefusesABodyOfAnotherPhysicsScene()
        {
            var local = LocalScene();
            var held = Box("Held", new Vector2(80f, 5f), local);
            var other = Box("Other", new Vector2(82f, 5f));
            var sameScene = Box("SameScene", new Vector2(84f, 5f), local);
            var joint = held.gameObject.AddComponent<FixedJoint2D>();
            using (var logs = new LogCapture())
            {
                joint.connectedBody = other;
                Assert.Contains("Cannot set the connected rigidbody for the 'FixedJoint2D' type because it connects to a rigidbody in a different physics scene.", logs.Warnings);
            }
            Assert.Null(joint.connectedBody);
            // Control: a body of the same physics scene connects.
            joint.connectedBody = sameScene;
            Assert.Same(sameScene, joint.connectedBody);
        }

        static BoxCollider2D Volume(GameObject owner, float x, float width)
        {
            var source = owner.AddComponent<BoxCollider2D>();
            source.isTrigger = true;
            source.usedByEffector = true;
            source.offset = new Vector2(x, 0f);
            source.size = new Vector2(width, 4f);
            return source;
        }

        [Fact]
        public void VolumeForcesKeepCompoundSelectionAndVariationOrderAcrossExits()
        {
            var scene = LocalScene();
            var physics = scene.GetPhysicsScene2D();
            var wind = Make("Wind", Vector2.zero, scene);
            Volume(wind, 4f, 2f); // First source sees only the right body.
            Volume(wind, 0f, 12f);
            var area = wind.AddComponent<AreaEffector2D>();
            area.forceMagnitude = 10f;
            area.forceVariation = 5f;
            var random = area.m_Random;
            var radial = Make("Radial", Vector2.zero, scene);
            Volume(radial, 1f, 1f); // First contact selects the second fixture.
            Volume(radial, -1f, 1f);
            var point = radial.AddComponent<PointEffector2D>();
            point.forceTarget = EffectorSelection2D.Collider;
            point.forceMagnitude = 3f;

            var compound = Box("Compound", Vector2.zero, scene);
            compound.gravityScale = 0f;
            var left = compound.GetComponent<BoxCollider2D>();
            left.offset = Vector2.left;
            compound.gameObject.AddComponent<BoxCollider2D>().offset = Vector2.right;
            var right = Box("Right", Vector2.right * 4f, scene);
            right.gravityScale = 0f;

            Step(physics, 1);
            // Once per body, in source order. The earliest attached fixture on the
            // compound points left even though the right-hand source was visited first.
            Assert.Equal(10f + 5f * random.NextValue(), right.totalForce.x);
            Assert.Equal(10f + 5f * random.NextValue() - 3f, compound.totalForce.x);
            right.totalForce = compound.totalForce = Vector2.zero;
            right.position = Vector2.right * 20f;
            left.enabled = false;
            left.enabled = true; // Rebuilt at the end of the fixture list.
            Step(physics, 1);
            Assert.Equal(Vector2.zero, right.totalForce);
            Assert.Equal(10f + 5f * random.NextValue() + 3f, compound.totalForce.x);
            compound.totalForce = Vector2.zero;
            compound.position = Vector2.right * 25f;
            Step(physics, 1);
            Assert.Equal(Vector2.zero, compound.totalForce);
            Assert.Equal(random, area.m_Random);
        }

        [Fact]
        public void SharedBoundsVisitEachFixtureOncePerPass()
        {
            const int count = 16;
            var scene = LocalScene();
            var physics = scene.GetPhysicsScene2D();
            var compound = Make("Compound", Vector2.zero, scene);
            compound.AddComponent<Rigidbody2D>().gravityScale = 0f;
            var radial = Make("Radial", Vector2.right * 100f, scene);
            Volume(radial, 0f, 120f);
            var point = radial.AddComponent<PointEffector2D>();
            point.forceSource = EffectorSelection2D.Collider;
            point.forceMagnitude = 1f;
            Rigidbody2D sample = null;
            for (int i = 0; i < count; i++)
            {
                var offset = Vector2.right * (i * 3f);
                compound.AddComponent<BoxCollider2D>().offset = offset;
                var wind = Make("Wind", offset, scene);
                Volume(wind, 0f, 2f);
                var area = wind.AddComponent<AreaEffector2D>();
                area.forceTarget = EffectorSelection2D.Collider;
                area.forceMagnitude = 0f;
                var body = Box("Target", Vector2.right * 101f + offset, scene);
                body.gravityScale = 0f;
                sample ??= body;
            }
            // Each Area touches a different fixture of one compound. Every Point
            // target uses the same source, which moves between passes.
            long start = Unbound.Runtime.Physics2DEffectors.s_BoundsFixtureVisits;
            Step(physics, 1);
            Assert.Equal(1f, sample.totalForce.x);
            radial.transform.position += Vector3.right * 2f;
            Step(physics, 1);
            Assert.Equal(-1f, sample.totalForce.x);
            Assert.Equal(2 * (count + 1), Unbound.Runtime.Physics2DEffectors.s_BoundsFixtureVisits - start);
        }

        [Fact]
        public void VariationFollowsPairOrderAfterSwapRemoval()
        {
            var scene = LocalScene();
            var physics = scene.GetPhysicsScene2D();
            var wind = Make("Wind", Vector2.zero, scene);
            var source = Volume(wind, 0f, 16f);
            var area = wind.AddComponent<AreaEffector2D>();
            area.forceVariation = 5f;
            var random = area.m_Random;
            for (int i = -1; i <= 1; i++) Box("Target", Vector2.right * (i * 3f), scene).gravityScale = 0f;
            Step(physics, 1);
            var pairs = Unbound.Runtime.Physics2DWorld.ContactPairsOf(source);
            CheckOrder(3);
            Target(0).enabled = false;
            Step(physics, 1);
            CheckOrder(2);

            // Follow the existing dense list without prescribing a solver order.
            Collider2D Target(int i) => ReferenceEquals(pairs[i].A, source) ? pairs[i].B : pairs[i].A;
            void CheckOrder(int count)
            {
                Assert.Equal(count, pairs.Count);
                for (int i = 0; i < count; i++)
                {
                    var body = Target(i).attachedRigidbody;
                    Assert.Equal(area.forceMagnitude + 5f * random.NextValue(), body.totalForce.x);
                    body.totalForce = Vector2.zero;
                }
            }
        }

        [Fact]
        public void BuoyancyCountsEachShapeOnceInTheSteppedScene()
        {
            var a = LocalScene();
            var b = LocalScene();
            var water = Make("Water", Vector2.zero, a);
            Volume(water, 0f, 6f);
            Volume(water, 0f, 6f);
            var buoyancy = water.AddComponent<BuoyancyEffector2D>();
            buoyancy.surfaceLevel = 2f;
            buoyancy.flowMagnitude = 4f;
            var body = Box("Floating", Vector2.zero, a);
            body.gravityScale = 0f;
            body.gameObject.AddComponent<BoxCollider2D>().offset = Vector2.right * 2f;
            Volume(Make("PlainTrigger", Vector2.zero, b), 0f, 6f);
            var other = Box("Other", Vector2.zero, b);
            other.gravityScale = 0f;
            Step(a.GetPhysicsScene2D(), 1);
            Assert.Equal(8f, body.totalForce.x);
            body.totalForce = Vector2.zero;
            long visits = Unbound.Runtime.Physics2DWorld.s_EffectorPairVisits;
            Step(b.GetPhysicsScene2D(), 1);
            Assert.Equal(visits, Unbound.Runtime.Physics2DWorld.s_EffectorPairVisits);
            Assert.Equal(Vector2.zero, body.totalForce);
            Assert.Equal(Vector2.zero, other.totalForce);
            body.position = Vector2.right * 10f;
            Step(a.GetPhysicsScene2D(), 1);
            Assert.Equal(Vector2.zero, body.totalForce);
        }

        [Fact]
        public void ContactEffectorsSkipVolumeScanAndReusePlatformTracking()
        {
            var scene = LocalScene();
            var platform = Floor("Platform", Vector2.zero, scene);
            platform.GetComponent<Collider2D>().usedByEffector = true;
            platform.AddComponent<PlatformEffector2D>().surfaceArc = 0f;
            var through = Box("Passing", Vector2.up * .9f, scene);
            var conveyor = Floor("Conveyor", Vector2.right * 8f, scene);
            conveyor.GetComponent<Collider2D>().usedByEffector = true;
            var surface = conveyor.AddComponent<SurfaceEffector2D>();
            surface.speed = 4f;
            surface.forceScale = 1f;
            var carried = Box("Carried", new Vector2(8f, .9f), scene);
            long visits = Unbound.Runtime.Physics2DWorld.s_EffectorPairVisits;
            Step(scene.GetPhysicsScene2D(), 1);
            Assert.Equal(visits, Unbound.Runtime.Physics2DWorld.s_EffectorPairVisits);
            Assert.Equal(4f, carried.linearVelocity.x);
            var contact = through.m_Body.ContactEdges.First.Value.Contact;
            Assert.False(contact.IsEnabled);
            var a = (Collider2D)contact.FixtureA.UserData;
            var b = (Collider2D)contact.FixtureB.UserData;
            // Repeated entry and exit with the same solved manifold isolates the
            // effector bookkeeping from the solver's contact pool.
            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 100; i++)
            {
                Unbound.Runtime.Physics2DEffectors.End(contact);
                contact.SetEnabled(true);
                Unbound.Runtime.Physics2DEffectors.PreSolve(contact, a, b);
            }
            Assert.Equal(before, GC.GetAllocatedBytesForCurrentThread());
            Assert.False(contact.IsEnabled);
        }

        [Fact]
        public void EffectorsActOnlyInTheStepOfTheirPhysicsScene()
        {
            var local = LocalScene();
            var area = Make("Area", new Vector2(0f, 0f));
            var box = area.AddComponent<BoxCollider2D>();
            box.size = new Vector2(4f, 4f);
            box.isTrigger = true;
            box.usedByEffector = true;
            var effector = area.AddComponent<AreaEffector2D>();
            effector.forceAngle = 0f;
            effector.forceMagnitude = 50f;
            var pushed = Box("InArea", new Vector2(0f, 0f));
            pushed.gravityScale = 0f;
            Box("LocalBody", new Vector2(0f, 50f), local);
            Run(2);
            var velocity = pushed.linearVelocity;
            Assert.True(velocity.x > 0f);
            // Stepping the local scene leaves the default scene's effector and bodies alone.
            Step(local.GetPhysicsScene2D(), 3);
            Run(1);
            var once = pushed.linearVelocity;
            Run(1);
            // Control: each default step adds the same push again.
            Assert.Equal(once.x - velocity.x, pushed.linearVelocity.x - once.x, 4);
        }

        [Fact]
        public void ACreatedScenesPhysicsSceneEndsWithIt()
        {
            var local = LocalScene();
            var physics = local.GetPhysicsScene2D();
            Floor("Gone", new Vector2(20f, 0f), local);
            SceneOperations.Unload(local);

            Assert.False(physics.IsValid());
            Assert.NotEqual(Physics2D.defaultPhysicsScene, physics);
            Assert.Throws<InvalidOperationException>(() => physics.IsEmpty());
            Assert.Throws<InvalidOperationException>(() => physics.Simulate(Dt));
            Assert.Null(physics.Raycast(new Vector2(20f, 10f), Vector2.down, 100f).collider);
            Assert.True(Physics2D.defaultPhysicsScene.IsValid());
        }

        [Fact]
        public void ReparentingIntoAnotherSceneTakesTheComponentsToItsPhysicsScene()
        {
            var local = LocalScene();
            var body = Box("Reparented", new Vector2(0f, 5f), local);
            var holder = Make("Holder", new Vector2(0f, 0f));
            body.transform.SetParent(holder.transform, true);
            Assert.Equal(m_Active, body.gameObject.scene);
            Assert.Equal("Reparented", Physics2D.Raycast(new Vector2(0f, 10f), Vector2.down, 100f).collider.name);
            Run(5);
            Assert.True(body.position.y < 5f);

            // A collider moved under a body of the other scene attaches to it there.
            var localCollider = Make("LooseCollider", new Vector2(30f, 5f), local);
            var collider = localCollider.AddComponent<BoxCollider2D>();
            var carrier = Box("Carrier", new Vector2(30f, 5f));
            localCollider.transform.SetParent(carrier.transform, true);
            Physics2D.SyncTransforms();
            Assert.Same(carrier, collider.attachedRigidbody);
            Assert.Contains(collider, Physics2D.OverlapPointAll(new Vector2(30f, 5f)));
        }

        [Fact]
        public void AReparentAcrossScenesKeepsTheWorldPose()
        {
            Physics2D.autoSyncTransforms = false;
            var local = LocalScene();
            var body = Box("Kept", new Vector2(0f, 5f), local);
            body.gravityScale = 0f;
            var holder = Make("TurnedHolder", new Vector2(100f, 0f));
            holder.transform.rotation = Quaternion.Euler(0f, 0f, 30f);
            body.transform.SetParent(holder.transform, true);
            Assert.Equal(0f, body.position.x, 4);
            Assert.Equal(5f, body.position.y, 4);
            Assert.Equal("Kept", Physics2D.Raycast(new Vector2(0f, 10f), Vector2.down, 100f).collider.name);
            Assert.Null(Physics2D.Raycast(new Vector2(100f, 10f), Vector2.down, 100f).collider);
        }

        [Fact]
        public void ParentChangeMessagesSeeTheBodyInItsNewPhysicsScene()
        {
            Physics2D.autoSyncTransforms = false;
            var local = LocalScene();
            var body = Box("Spawned", new Vector2(0f, 5f), local);
            body.gravityScale = 0f;
            body.gameObject.AddComponent<SpawnOnParentChange2D>().spawn = new Vector2(7f, 3f);
            var holder = Make("SpawnHolder", new Vector2(50f, 0f));
            body.transform.SetParent(holder.transform, true);
            // The message moved the body in the default physics scene, where it stays.
            Assert.Equal(new Vector2(7f, 3f), body.position);
            Run(1);
            Assert.Equal(new Vector2(7f, 3f), body.position);
        }

        [Fact]
        public void ExitsOfAReparentRunOnceEveryComponentHasMoved()
        {
            var local = LocalScene();
            Floor("LocalFloor", new Vector2(20f, 0f), local);
            var body = Box("Pair", new Vector2(20f, 1f), local);
            var second = body.gameObject.AddComponent<CircleCollider2D>();
            second.radius = 0.25f;
            second.offset = new Vector2(0f, 2f);
            body.gameObject.AddComponent<DisableSiblingOnExit2D>().sibling = second;
            Step(local.GetPhysicsScene2D(), 10);
            var holder = Make("PairHolder", new Vector2(0f, 0f));
            body.transform.SetParent(holder.transform, true);
            // The exit from the local floor disabled the second collider after it moved: it is not
            // in the default physics scene.
            Assert.False(second.enabled);
            Assert.DoesNotContain(second, Physics2D.OverlapPointAll(body.position + new Vector2(0f, 2f)));
            Assert.Contains(body.GetComponent<BoxCollider2D>(), Physics2D.OverlapPointAll(body.position));
        }

        [Fact]
        public void ABodyAdoptedFromAnotherSceneInACallbackGetsItsNewColliderOnceItHasMoved()
        {
            var local = LocalScene();
            var adopted = Box("Adopted", new Vector2(60f, 5f), local);
            adopted.gravityScale = 0f;
            Floor("AdoptFloor", new Vector2(-20f, 0f));
            var dropper = Box("Adopter", new Vector2(-20f, 1.6f));
            var adopter = dropper.gameObject.AddComponent<AdoptOnCollision2D>();
            adopter.adopted = adopted;
            Run(30);
            Assert.NotNull(adopter.added);
            Assert.Equal(m_Active, adopted.gameObject.scene);
            // The collider made while the body was still in the local physics scene attaches to it
            // once both are in the default one.
            Assert.Same(adopted, adopter.added.attachedRigidbody);
            Assert.Contains(adopter.added, Physics2D.OverlapPointAll(adopted.position + new Vector2(0f, 2f)));
        }

        [Fact]
        public void ARemovalOutsideAStepWhoseExitRemovesInAnotherSceneSendsBothExits()
        {
            var local = LocalScene();
            var physics = local.GetPhysicsScene2D();
            Floor("LocalFloor", new Vector2(20f, 0f), local);
            var resting = Box("LocalResting", new Vector2(20f, 1f), local);
            var log = resting.gameObject.AddComponent<ContactRecorder>();
            var defaultFloor = Floor("DefaultFloor", new Vector2(-20f, 0f));
            var defaultResting = Box("DefaultResting", new Vector2(-20f, 1f));
            var chain = defaultResting.gameObject.AddComponent<DeactivateOnCollision2D>();
            chain.onExit = true;
            chain.target = resting.gameObject;
            Step(physics, 5);
            Run(5);
            log.log.Clear();

            Object.DestroyImmediate(defaultFloor);
            Assert.False(resting.gameObject.activeSelf);
            Assert.Contains("CollisionExit:LocalFloor", log.log);
        }

        [Fact]
        public void ARemovalInAnotherPhysicsSceneDuringAStepsCallbacksSendsItsExitAfterTheStep()
        {
            var local = LocalScene();
            var physics = local.GetPhysicsScene2D();
            Floor("LocalFloor", new Vector2(20f, 0f), local);
            var resting = Box("Resting", new Vector2(20f, 1f), local);
            var log = resting.gameObject.AddComponent<ContactRecorder>();
            Step(physics, 5);
            Assert.Contains("CollisionEnter:LocalFloor", log.log);
            log.log.Clear();

            // A default-scene collision whose callback deactivates the local resting body.
            Floor("DefaultFloor", new Vector2(-20f, 0f));
            var dropper = Box("DefaultDropper", new Vector2(-20f, 1.6f));
            var trigger = dropper.gameObject.AddComponent<DeactivateOnCollision2D>();
            trigger.target = resting.gameObject;
            Run(30);
            Assert.False(resting.gameObject.activeSelf);
            // Its exit is sent once the default step's callbacks are over, not at the next local step.
            Assert.Contains("CollisionExit:LocalFloor", log.log);
        }

        sealed class LogCapture : ILogHandler, IDisposable
        {
            readonly ILogHandler m_Inner = Debug.unityLogger.logHandler;
            internal readonly List<string> Warnings = new List<string>();

            internal LogCapture() { Debug.unityLogger.logHandler = this; }

            public void LogFormat(LogType type, Object context, string format, params object[] args)
            {
                if (type == LogType.Warning) Warnings.Add(args == null || args.Length == 0 ? format : string.Format(format, args));
            }

            public void LogException(Exception exception, Object context) => m_Inner.LogException(exception, context);
            public void Dispose() => Debug.unityLogger.logHandler = m_Inner;
        }
    }
}

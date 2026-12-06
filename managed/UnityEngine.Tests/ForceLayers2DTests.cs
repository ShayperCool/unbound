using System;
using System.Collections.Generic;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Collider2D force send/receive layers, off-centre/friction/kinematic/composite/multi-collider
    /// contacts, runtime sleep-wake mutations, and layerOverridePriority / callbackLayers /
    /// contactCaptureLayers interactions (matches the Unity 6000.0.71f1 Editor,
    /// tests/projects/forcelayers2d).
    /// </summary>
    public class ForceLayers2DTests : IDisposable
    {
        const float Dt = 0.02f;
        const int LayerG = 8, LayerA = 9, LayerB = 10, LayerC = 11, LayerUnrelated = 12;
        readonly List<GameObject> m_Made = new List<GameObject>();

        public ForceLayers2DTests()
        {
            Physics2DWorld.Reset();
            Physics2D.autoSyncTransforms = true;
            Physics2D.gravity = new Vector2(0f, -9.81f);
            for (int i = 0; i < 32; i++) Physics2D.SetLayerCollisionMask(i, -1);
            Physics2D.simulationMode = SimulationMode2D.Script;
        }

        public void Dispose()
        {
            foreach (var go in m_Made)
                if (go != null) Object.DestroyImmediate(go);
            Physics2DWorld.Reset();
        }

        GameObject Make(string name, Vector2 at, int layer)
        {
            var go = new GameObject(name) { layer = layer };
            go.transform.position = new Vector3(at.x, at.y, 0f);
            m_Made.Add(go);
            return go;
        }

        Rigidbody2D MakeCircle(string name, Vector2 at, int layer, float gravity, RigidbodyType2D bodyType = RigidbodyType2D.Dynamic)
        {
            var go = Make(name, at, layer);
            go.AddComponent<CircleCollider2D>().radius = 0.5f;
            var rb = go.AddComponent<Rigidbody2D>();
            rb.bodyType = bodyType;
            rb.gravityScale = gravity;
            return rb;
        }

        Rigidbody2D MakeBox(string name, Vector2 at, Vector2 size, int layer, float gravity, PhysicsMaterial2D mat = null)
        {
            var go = Make(name, at, layer);
            var box = go.AddComponent<BoxCollider2D>();
            box.size = size;
            if (mat != null) box.sharedMaterial = mat;
            var rb = go.AddComponent<Rigidbody2D>();
            rb.gravityScale = gravity;
            return rb;
        }

        BoxCollider2D MakeStaticBox(string name, Vector2 at, Vector2 size, int layer, PhysicsMaterial2D mat = null)
        {
            var go = Make(name, at, layer);
            var box = go.AddComponent<BoxCollider2D>();
            box.size = size;
            if (mat != null) box.sharedMaterial = mat;
            return box;
        }

        static void Step(int count)
        {
            for (int i = 0; i < count; i++) Physics2D.Simulate(Dt);
        }

        class MsgCounter : MonoBehaviour
        {
            public int enter, stay, exit;
            void OnCollisionEnter2D(Collision2D c) => enter++;
            void OnCollisionStay2D(Collision2D c) => stay++;
            void OnCollisionExit2D(Collision2D c) => exit++;
        }

        [Fact]
        public void OffCentreCollisionRespectsAsymmetricForceLayersWithoutSpinningBlockedBody()
        {
            var mat = new PhysicsMaterial2D("fr06") { friction = 0.6f, bounciness = 0f };
            try
            {
                // Baseline symmetric: both bodies translate and spin.
                var aAll = MakeBox("aAll", new Vector2(0f, 0f), Vector2.one, LayerA, 0f, mat);
                var bAll = MakeBox("bAll", new Vector2(1.5f, 0.35f), Vector2.one, LayerB, 0f, mat);
                aAll.linearVelocity = new Vector2(4f, 0f);

                // A does not send to B: B neither moves nor spins; A bounces and spins off B.
                var aNoB = MakeBox("aNoB", new Vector2(20f, 0f), Vector2.one, LayerA, 0f, mat);
                var bNoB = MakeBox("bNoB", new Vector2(21.5f, 0.35f), Vector2.one, LayerB, 0f, mat);
                aNoB.linearVelocity = new Vector2(4f, 0f);
                aNoB.GetComponent<Collider2D>().forceSendLayers = ~(1 << LayerB);

                // B does not send to A: A keeps straight velocity and zero spin; B translates and spins.
                var aNoA = MakeBox("aNoA", new Vector2(40f, 0f), Vector2.one, LayerA, 0f, mat);
                var bNoA = MakeBox("bNoA", new Vector2(41.5f, 0.35f), Vector2.one, LayerB, 0f, mat);
                aNoA.linearVelocity = new Vector2(4f, 0f);
                bNoA.GetComponent<Collider2D>().forceSendLayers = ~(1 << LayerA);

                Step(20);

                Assert.NotEqual(0f, aAll.angularVelocity);
                Assert.NotEqual(0f, bAll.angularVelocity);

                Assert.Equal(0f, bNoB.linearVelocity.x);
                Assert.Equal(0f, bNoB.linearVelocity.y);
                Assert.Equal(0f, bNoB.angularVelocity);
                Assert.True(aNoB.linearVelocity.x < 1f);
                Assert.NotEqual(0f, aNoB.angularVelocity);

                Assert.Equal(4f, aNoA.linearVelocity.x, 3);
                Assert.Equal(0f, aNoA.linearVelocity.y, 3);
                Assert.Equal(0f, aNoA.angularVelocity, 3);
                Assert.True(bNoA.linearVelocity.x > 3f);
                Assert.NotEqual(0f, bNoA.angularVelocity);
            }
            finally
            {
                Object.DestroyImmediate(mat);
            }
        }

        [Fact]
        public void FrictionAndKinematicForceLayersPreventImpulseTransferOnBlockedSide()
        {
            var frictionMat = new PhysicsMaterial2D("fr06") { friction = 0.6f, bounciness = 0f };
            try
            {
                // Sliding box on ground: groundSendsNotA falls through with zero friction loss.
                var gAll = MakeStaticBox("gAll", new Vector2(0f, 0f), new Vector2(20f, 1f), LayerG, frictionMat);
                var bAll = MakeBox("bAll", new Vector2(0f, 1f), Vector2.one, LayerA, 1f, frictionMat);
                bAll.linearVelocity = new Vector2(4f, 0f);

                var gNo = MakeStaticBox("gNo", new Vector2(30f, 0f), new Vector2(20f, 1f), LayerG, frictionMat);
                gNo.forceSendLayers = ~(1 << LayerA);
                var bNo = MakeBox("bNo", new Vector2(30f, 1f), Vector2.one, LayerA, 1f, frictionMat);
                bNo.linearVelocity = new Vector2(4f, 0f);

                // Kinematic moving into Dynamic: kinSendsNotDyn passes right through.
                var kinAll = MakeCircle("kinAll", new Vector2(60f, 0f), LayerA, 0f, RigidbodyType2D.Kinematic);
                var dynAll = MakeCircle("dynAll", new Vector2(61.5f, 0f), LayerB, 0f, RigidbodyType2D.Dynamic);
                kinAll.linearVelocity = new Vector2(3f, 0f);

                var kinNo = MakeCircle("kinNo", new Vector2(80f, 0f), LayerA, 0f, RigidbodyType2D.Kinematic);
                var dynNo = MakeCircle("dynNo", new Vector2(81.5f, 0f), LayerB, 0f, RigidbodyType2D.Dynamic);
                kinNo.linearVelocity = new Vector2(3f, 0f);
                kinNo.GetComponent<Collider2D>().forceSendLayers = ~(1 << LayerB);

                Step(25);

                Assert.True(bAll.linearVelocity.x < 2f);
                Assert.InRange(bAll.position.y, 0.99f, 1.02f);

                Assert.Equal(4f, bNo.linearVelocity.x, 3);
                Assert.True(bNo.position.y < 0f);

                Assert.True(dynAll.linearVelocity.x > 2.5f);
                Assert.Equal(0f, dynNo.linearVelocity.x, 3);
            }
            finally
            {
                Object.DestroyImmediate(frictionMat);
            }
        }

        [Fact]
        public void CompositeCollider2DUsesCompositeLayerAndMasksAndTwoSidedOutlines()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            Physics2DWorld.Reset();

            var root = Make("compRoot", new Vector2(0f, 0f), LayerG);
            var rootRb = root.AddComponent<Rigidbody2D>();
            rootRb.bodyType = RigidbodyType2D.Static;
            var comp = root.AddComponent<CompositeCollider2D>();
            comp.generationType = CompositeCollider2D.GenerationType.Synchronous;
            comp.forceSendLayers = ~(1 << LayerA);

            var sub = new GameObject("sub") { layer = LayerC };
            sub.transform.SetParent(root.transform, false);
            var subBox = sub.AddComponent<BoxCollider2D>();
            subBox.size = new Vector2(4f, 1f);
            subBox.compositeOperation = Collider2D.CompositeOperation.Merge;

            var circle = MakeCircle("circle", new Vector2(0f, 1.2f), LayerA, 1f);
            var counter = circle.gameObject.AddComponent<MsgCounter>();

            // Also verify sub-collider forceSendLayers does not override composite's masks.
            var root2 = Make("compRoot2", new Vector2(20f, 0f), LayerG);
            var rootRb2 = root2.AddComponent<Rigidbody2D>();
            rootRb2.bodyType = RigidbodyType2D.Static;
            var comp2 = root2.AddComponent<CompositeCollider2D>();
            comp2.generationType = CompositeCollider2D.GenerationType.Synchronous;
            var sub2 = new GameObject("sub2") { layer = LayerC };
            sub2.transform.SetParent(root2.transform, false);
            var subBox2 = sub2.AddComponent<BoxCollider2D>();
            subBox2.size = new Vector2(4f, 1f);
            subBox2.compositeOperation = Collider2D.CompositeOperation.Merge;
            subBox2.forceSendLayers = ~(1 << LayerA);

            var circle2 = MakeCircle("circle2", new Vector2(20f, 1.2f), LayerA, 1f);

            Step(35);

            // Falls through composite while staying continuously touching through the two-sided outline.
            Assert.True(circle.position.y < -0.5f);
            Assert.Equal(1, counter.enter);
            Assert.Equal(1, counter.exit);

            // Lands on composite because sub-collider's forceSendLayers is unused.
            Assert.InRange(circle2.position.y, 0.99f, 1.03f);
        }

        [Fact]
        public void RuntimeSleepMutationsWakeDynamicBodyAndApplyUpdatedStaticGroundMaskImmediately()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            Physics2DWorld.Reset();

            var gOwn = MakeStaticBox("gOwn", new Vector2(0f, 0f), new Vector2(4f, 1f), LayerG);
            var cOwn = MakeCircle("cOwn", new Vector2(0f, 1.02f), LayerA, 1f);

            var gStatic = MakeStaticBox("gStatic", new Vector2(20f, 0f), new Vector2(4f, 1f), LayerG);
            var cStatic = MakeCircle("cStatic", new Vector2(20f, 1.02f), LayerA, 1f);

            var gCb = MakeStaticBox("gCb", new Vector2(40f, 0f), new Vector2(4f, 1f), LayerG);
            var cCb = MakeCircle("cCb", new Vector2(40f, 1.02f), LayerA, 1f);

            Step(60);
            Assert.True(cOwn.IsSleeping());
            Assert.True(cStatic.IsSleeping());
            Assert.True(cCb.IsSleeping());

            // Changing forceReceiveLayers on a sleeping dynamic collider wakes it immediately.
            cOwn.GetComponent<Collider2D>().forceReceiveLayers = ~(1 << LayerG);
            Assert.False(cOwn.IsSleeping());

            // Changing forceSendLayers on static ground does NOT wake the resting body.
            gStatic.forceSendLayers = ~(1 << LayerA);
            Assert.True(cStatic.IsSleeping());

            // Changing callbackLayers does NOT wake the body.
            cCb.GetComponent<Collider2D>().callbackLayers = 0;
            Assert.True(cCb.IsSleeping());

            Step(10);
            Assert.True(cOwn.position.y < 0.85f);
            Assert.True(cStatic.IsSleeping());
            Assert.True(cCb.IsSleeping());

            // Waking cStatic via a third body must apply gStatic's updated forceSendLayers immediately.
            var striker = MakeCircle("striker", new Vector2(18.95f, 1.0f), LayerB, 0f);
            striker.linearVelocity = new Vector2(2f, 0f);
            Step(1);
            Assert.False(cStatic.IsSleeping());
            Assert.True(cStatic.linearVelocity.y < -0.1f);
            Step(20);
            Assert.True(cStatic.position.y < 0.5f);
            Assert.True(cCb.IsSleeping());
        }

        [Fact]
        public void LayerOverridePriorityCountsUnrelatedNonZeroMaskOnMeasuredRelease()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            Physics2DWorld.Reset();

            // Higher priority unrelated includeLayers wins over lower priority excludeLayers.
            var aWin = MakeBox("aWin", new Vector2(0f, 0f), Vector2.one, LayerA, 0f);
            var bWin = MakeBox("bWin", new Vector2(1.5f, 0f), Vector2.one, LayerB, 0f);
            aWin.linearVelocity = new Vector2(3f, 0f);
            var caWin = aWin.GetComponent<Collider2D>();
            var cbWin = bWin.GetComponent<Collider2D>();
            caWin.excludeLayers = 1 << LayerB;
            caWin.layerOverridePriority = 0;
            cbWin.includeLayers = 1 << LayerUnrelated;
            cbWin.layerOverridePriority = 1;
            cbWin.forceSendLayers = ~(1 << LayerA);

            // Equal priority disagreeing masks produce no contact.
            var aTie = MakeBox("aTie", new Vector2(20f, 0f), Vector2.one, LayerA, 0f);
            var bTie = MakeBox("bTie", new Vector2(21.5f, 0f), Vector2.one, LayerB, 0f);
            aTie.linearVelocity = new Vector2(3f, 0f);
            var caTie = aTie.GetComponent<Collider2D>();
            var cbTie = bTie.GetComponent<Collider2D>();
            caTie.excludeLayers = 1 << LayerB;
            caTie.layerOverridePriority = 0;
            cbTie.includeLayers = 1 << LayerUnrelated;
            cbTie.layerOverridePriority = 0;

            Step(20);

            Assert.Equal(3f, aWin.linearVelocity.x, 2);
            Assert.True(bWin.linearVelocity.x > 2.5f);
            Assert.Equal(0f, bTie.linearVelocity.x, 3);
        }

        [Fact]
        public void UnmeasuredReleaseRetainsLegacyOverridePriorityAndNonWakingForceSetters()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            Physics2DWorld.Reset();

            var g = MakeStaticBox("gUnm", new Vector2(0f, 0f), new Vector2(4f, 1f), LayerG);
            var c = MakeCircle("cUnm", new Vector2(0f, 1.02f), LayerA, 1f);
            Step(60);
            Assert.True(c.IsSleeping());

            // On unmeasured releases, force setters update masks without waking sleeping bodies.
            c.GetComponent<Collider2D>().forceReceiveLayers = ~(1 << LayerG);
            Assert.True(c.IsSleeping());

            // Unrelated includeLayers does not count as an override on unmeasured releases.
            var a = MakeBox("aUnm", new Vector2(20f, 0f), Vector2.one, LayerA, 0f);
            var b = MakeBox("bUnm", new Vector2(21.5f, 0f), Vector2.one, LayerB, 0f);
            a.linearVelocity = new Vector2(3f, 0f);
            var ca = a.GetComponent<Collider2D>();
            var cb = b.GetComponent<Collider2D>();
            ca.excludeLayers = 1 << LayerB;
            ca.layerOverridePriority = 0;
            cb.includeLayers = 1 << LayerUnrelated;
            cb.layerOverridePriority = 1;
            Step(20);
            Assert.Equal(0f, b.linearVelocity.x, 3);
        }
    }
}

using System;
using System.Collections.Generic;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Collider2D.contactCaptureLayers semantics (matches Unity 6000.0.71f1,
    /// tests/projects/contactcapturelayers2d).
    /// </summary>
    public class ContactCaptureLayers2DTests : IDisposable
    {
        const float Dt = 0.02f;
        const int LayerG = 8, LayerA = 9, LayerB = 10;
        readonly List<GameObject> m_Made = new List<GameObject>();

        public ContactCaptureLayers2DTests()
        {
            Physics2DWorld.Reset();
            Physics2D.gravity = new Vector2(0f, -9.81f);
            Physics2D.queriesHitTriggers = true;
            Physics2D.queriesStartInColliders = true;
            Physics2D.callbacksOnDisable = true;
            Physics2D.autoSyncTransforms = true;
            Physics2D.defaultContactOffset = 0.01f;
            for (int i = 0; i < 32; i++) Physics2D.SetLayerCollisionMask(i, -1);
            Physics2D.simulationMode = SimulationMode2D.Script;
        }

        public void Dispose()
        {
            foreach (var go in m_Made)
                if (go != null) Object.DestroyImmediate(go);
            Physics2D.Simulate(Dt);
            Physics2DWorld.Reset();
        }

        sealed class Counter : MonoBehaviour
        {
            public int cEnter, cStay, cExit, tEnter, tStay, tExit;
            void OnCollisionEnter2D(Collision2D c) => cEnter++;
            void OnCollisionStay2D(Collision2D c) => cStay++;
            void OnCollisionExit2D(Collision2D c) => cExit++;
            void OnTriggerEnter2D(Collider2D c) => tEnter++;
            void OnTriggerStay2D(Collider2D c) => tStay++;
            void OnTriggerExit2D(Collider2D c) => tExit++;
        }

        (BoxCollider2D box, Counter counter) MakeGround(string name, int layer, Vector2 at, bool trigger = false, bool oneWay = false)
        {
            var go = new GameObject(name) { layer = layer };
            go.transform.position = at;
            m_Made.Add(go);
            var box = go.AddComponent<BoxCollider2D>();
            box.size = new Vector2(4f, 1f);
            box.isTrigger = trigger;
            if (oneWay)
            {
                box.usedByEffector = true;
                var pe = go.AddComponent<PlatformEffector2D>();
                pe.useOneWay = true;
                pe.surfaceArc = 180f;
                pe.useColliderMask = false;
            }
            return (box, go.AddComponent<Counter>());
        }

        (Rigidbody2D rb, CircleCollider2D col, Counter counter) MakeCircle(string name, int layer, Vector2 at, float gravity = 1f, float vy = 0f)
        {
            var go = new GameObject(name) { layer = layer };
            go.transform.position = at;
            m_Made.Add(go);
            var col = go.AddComponent<CircleCollider2D>();
            col.radius = 0.5f;
            var rb = go.AddComponent<Rigidbody2D>();
            rb.gravityScale = gravity;
            rb.linearVelocity = new Vector2(0f, vy);
            return (rb, col, go.AddComponent<Counter>());
        }

        static void Step(int count)
        {
            for (int i = 0; i < count; i++) Physics2D.Simulate(Dt);
        }

        [Fact]
        public void SolidCollisionRequiresBothSidesToCaptureOtherLayer()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            Physics2DWorld.Reset();
            var (gAll, gcAll) = MakeGround("gAll", LayerG, new Vector2(0f, 0f));
            var (rbAll, cAll, ccAll) = MakeCircle("cAll", LayerA, new Vector2(0f, 1.2f));

            var (gCircleExcl, gcCircleExcl) = MakeGround("gCircleExcl", LayerG, new Vector2(20f, 0f));
            var (rbCircleExcl, cCircleExcl, ccCircleExcl) = MakeCircle("cCircleExcl", LayerA, new Vector2(20f, 1.2f));
            cCircleExcl.contactCaptureLayers = ~(1 << LayerG);

            var (gGroundExcl, gcGroundExcl) = MakeGround("gGroundExcl", LayerG, new Vector2(40f, 0f));
            var (rbGroundExcl, cGroundExcl, ccGroundExcl) = MakeCircle("cGroundExcl", LayerA, new Vector2(40f, 1.2f));
            gGroundExcl.contactCaptureLayers = ~(1 << LayerA);

            Step(20);

            // All three circles physically rest at the same height on the ground.
            Assert.InRange(rbAll.position.y, 0.99f, 1.02f);
            Assert.Equal(rbAll.position.y, rbCircleExcl.position.y, 4);
            Assert.Equal(rbAll.position.y, rbGroundExcl.position.y, 4);

            // Control captures on both sides.
            Assert.Equal(1, ccAll.cEnter);
            Assert.Equal(1, gcAll.cEnter);
            Assert.True(cAll.IsTouching(gAll));
            Assert.True(gAll.IsTouching(cAll));
            Assert.True(cAll.IsTouchingLayers(1 << LayerG));
            var pts = new List<ContactPoint2D>();
            Assert.Equal(1, cAll.GetContacts(pts));
            var cols = new List<Collider2D>();
            Assert.Equal(1, rbAll.GetContacts(cols));

            // Excluding on either side suppresses capture on both sides.
            foreach (var (c, g, rb, cc, gc) in new[]
            {
                (cCircleExcl, (Collider2D)gCircleExcl, rbCircleExcl, ccCircleExcl, gcCircleExcl),
                (cGroundExcl, (Collider2D)gGroundExcl, rbGroundExcl, ccGroundExcl, gcGroundExcl),
            })
            {
                Assert.Equal(0, cc.cEnter);
                Assert.Equal(0, cc.cStay);
                Assert.Equal(0, gc.cEnter);
                Assert.Equal(0, gc.cStay);
                Assert.False(c.IsTouching(g));
                Assert.False(g.IsTouching(c));
                Assert.False(c.IsTouchingLayers(1 << LayerG));
                Assert.Equal(0, c.GetContacts(pts));
                Assert.Equal(0, c.GetContacts(cols));
                Assert.Equal(0, g.GetContacts(cols));
                Assert.Equal(0, rb.GetContacts(cols));
            }
        }

        [Fact]
        public void TriggerAndChildLayerRespectContactCaptureLayers()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            Physics2DWorld.Reset();
            var (trig, tCounter) = MakeGround("trig", LayerG, new Vector2(0f, 0f), trigger: true);
            var (_, tc, tcCounter) = MakeCircle("tc", LayerA, new Vector2(0f, 0.2f), gravity: 0f);
            trig.contactCaptureLayers = ~(1 << LayerA);

            var (groundChild, gcChild) = MakeGround("gChild", LayerG, new Vector2(20f, 0f));
            groundChild.contactCaptureLayers = ~(1 << LayerB);
            var parentGo = new GameObject("parent") { layer = LayerA };
            parentGo.transform.position = new Vector2(20f, 1.2f);
            m_Made.Add(parentGo);
            parentGo.AddComponent<Rigidbody2D>();
            var parentCounter = parentGo.AddComponent<Counter>();
            var childGo = new GameObject("child") { layer = LayerB };
            childGo.transform.SetParent(parentGo.transform, false);
            var childCol = childGo.AddComponent<CircleCollider2D>();
            childCol.radius = 0.5f;

            var (groundBody, gcBody) = MakeGround("gBody", LayerG, new Vector2(40f, 0f));
            groundBody.contactCaptureLayers = ~(1 << LayerA);
            var parentGo2 = new GameObject("parent2") { layer = LayerA };
            parentGo2.transform.position = new Vector2(40f, 1.2f);
            m_Made.Add(parentGo2);
            parentGo2.AddComponent<Rigidbody2D>();
            var parentCounter2 = parentGo2.AddComponent<Counter>();
            var childGo2 = new GameObject("child2") { layer = LayerB };
            childGo2.transform.SetParent(parentGo2.transform, false);
            var childCol2 = childGo2.AddComponent<CircleCollider2D>();
            childCol2.radius = 0.5f;

            Step(20);

            // Trigger excluded -> no trigger callbacks, not touching, 0 contacts.
            Assert.Equal(0, tcCounter.tEnter);
            Assert.Equal(0, tCounter.tEnter);
            Assert.False(tc.IsTouching(trig));
            var cols = new List<Collider2D>();
            Assert.Equal(0, tc.GetContacts(new ContactFilter2D { useTriggers = true }, cols));

            // Ground excludes child collider's layer (LayerB), not body's layer (LayerA) -> not captured.
            Assert.Equal(0, parentCounter.cEnter);
            Assert.Equal(0, gcChild.cEnter);
            Assert.False(childCol.IsTouching(groundChild));

            // Positive control: ground excludes body's layer (LayerA), NOT child collider's layer (LayerB) -> still captured.
            Assert.Equal(1, parentCounter2.cEnter);
            Assert.Equal(1, gcBody.cEnter);
            Assert.True(childCol2.IsTouching(groundBody));
        }

        [Fact]
        public void LiveSetterDestroysAndRecreatesContactsWithoutExitCallbacks()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            Physics2DWorld.Reset();
            var (gDis, gcDis) = MakeGround("gDis", LayerG, new Vector2(0f, 0f));
            var (rbDis, cDis, ccDis) = MakeCircle("cDis", LayerA, new Vector2(0f, 1.2f));

            var (gEn, gcEn) = MakeGround("gEn", LayerG, new Vector2(20f, 0f));
            var (rbEn, cEn, ccEn) = MakeCircle("cEn", LayerA, new Vector2(20f, 1.2f));
            cEn.contactCaptureLayers = ~(1 << LayerG);

            var (gSame, gcSame) = MakeGround("gSame", LayerG, new Vector2(40f, 0f));
            var (_, cSame, ccSame) = MakeCircle("cSame", LayerA, new Vector2(40f, 1.2f));

            Step(15);
            Assert.True(cDis.IsTouching(gDis));
            Assert.False(cEn.IsTouching(gEn));
            Assert.True(cSame.IsTouching(gSame));

            // Disable while touching: immediately not touching, no Exit callback.
            cDis.contactCaptureLayers = ~(1 << LayerG);
            Assert.False(cDis.IsTouching(gDis));
            Assert.Equal(0, ccDis.cExit);

            // Enable while touching: wakes body and captures on next step.
            cEn.contactCaptureLayers = -1;
            Assert.False(cEn.IsTouching(gEn));

            // Re-assign same value while touching: immediately clears and re-enters on next step.
            cSame.contactCaptureLayers = -1;
            Assert.False(cSame.IsTouching(gSame));

            Step(5);
            Assert.False(cDis.IsTouching(gDis));
            Assert.Equal(0, ccDis.cExit);
            Assert.Equal(0, gcDis.cExit);
            Assert.InRange(rbDis.position.y, 0.99f, 1.02f);

            Assert.True(cEn.IsTouching(gEn));
            Assert.Equal(1, ccEn.cEnter);
            Assert.Equal(1, gcEn.cEnter);

            Assert.True(cSame.IsTouching(gSame));
            Assert.Equal(2, ccSame.cEnter);
            Assert.Equal(0, ccSame.cExit);
            Assert.Equal(2, gcSame.cEnter);
        }

        [Fact]
        public void ForceLayersStillApplyAndOneWayEffectorSuppressedWhenCaptureExcluded()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            Physics2DWorld.Reset();
            // Force send excluded + capture excluded -> circle still falls through ground.
            var (gForce, _) = MakeGround("gForce", LayerG, new Vector2(0f, 0f));
            var (rbForce, cForce, ccForce) = MakeCircle("cForce", LayerA, new Vector2(0f, 1.2f));
            cForce.contactCaptureLayers = ~(1 << LayerG);
            gForce.forceSendLayers = ~(1 << LayerA);

            // One-way PlatformEffector2D: all passes through; capture-excluded stops solid underneath.
            var (_, _) = MakeGround("pAll", LayerG, new Vector2(20f, 0f), oneWay: true);
            var (rbPass, _, _) = MakeCircle("cPass", LayerA, new Vector2(20f, -1.2f), gravity: 0f, vy: 4f);

            var (_, _) = MakeGround("pNoCap", LayerG, new Vector2(40f, 0f), oneWay: true);
            var (rbStop, cStop, ccStop) = MakeCircle("cStop", LayerA, new Vector2(40f, -1.2f), gravity: 0f, vy: 4f);
            cStop.contactCaptureLayers = ~(1 << LayerG);

            Step(25);
            Assert.True(rbForce.position.y < 0f);
            Assert.Equal(0, ccForce.cEnter);
            Assert.True(rbPass.position.y > 0.5f);
            Assert.True(rbStop.position.y < -0.95f);
            Assert.Equal(0, ccStop.cEnter);
        }

        [Fact]
        public void LayerChangeWhileTouchingKeepsExistingCapturedContactAndWakesBody()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            Physics2DWorld.Reset();
            var (ground, gc) = MakeGround("gLayer", LayerG, new Vector2(0f, 0f));
            ground.contactCaptureLayers = 1 << LayerA;
            var (rb, circle, cc) = MakeCircle("cLayer", LayerA, new Vector2(0f, 1.2f));
            Step(15);
            Assert.True(circle.IsTouching(ground));

            circle.gameObject.layer = LayerB;
            Assert.True(circle.IsTouching(ground));
            Step(25);
            Assert.True(circle.IsTouching(ground));
            Assert.Equal(1, cc.cEnter);
            Assert.Equal(0, cc.cExit);
            // Unwoken circle sleeps at cStay == 23; waking at step 15 extends stay callbacks to 28
            // (matches contactcapturelayers2d layerChange/moveOutOfCapture.40).
            Assert.Equal(28, cc.cStay);
            Assert.Equal(cc.cStay, gc.cStay);

            // Direct sleep->wake control: let the resting body fall asleep, then change layer.
            Step(40);
            Assert.True(rb.IsSleeping());
            circle.gameObject.layer = LayerA;
            Step(1);
            Assert.True(rb.IsAwake());
        }

        [Fact]
        public void AllEffector2DTypesSuppressedWhenContactNotCaptured()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            Physics2DWorld.Reset();

            // SurfaceEffector2D (solid): accelerates along ground when captured, zero velocity when excluded.
            var (sAllG, _) = MakeGround("sAll", LayerG, new Vector2(0f, 0f));
            sAllG.usedByEffector = true;
            var seAll = sAllG.gameObject.AddComponent<SurfaceEffector2D>();
            seAll.speed = 5f;
            seAll.useColliderMask = false;
            var (rbSurfAll, _, _) = MakeCircle("cSurfAll", LayerA, new Vector2(0f, 1.1f));

            var (sNoG, _) = MakeGround("sNo", LayerG, new Vector2(20f, 0f));
            sNoG.usedByEffector = true;
            var seNo = sNoG.gameObject.AddComponent<SurfaceEffector2D>();
            seNo.speed = 5f;
            seNo.useColliderMask = false;
            var (rbSurfNo, cSurfNo, _) = MakeCircle("cSurfNo", LayerA, new Vector2(20f, 1.1f));
            cSurfNo.contactCaptureLayers = ~(1 << LayerG);

            // AreaEffector2D (trigger): pushes right when captured, motionless when excluded.
            var (aAllG, _) = MakeGround("aAll", LayerG, new Vector2(40f, 0f), trigger: true);
            aAllG.usedByEffector = true;
            var aeAll = aAllG.gameObject.AddComponent<AreaEffector2D>();
            aeAll.forceAngle = 0f;
            aeAll.forceMagnitude = 20f;
            aeAll.useColliderMask = false;
            var (rbAreaAll, _, _) = MakeCircle("cAreaAll", LayerA, new Vector2(40f, 0f), gravity: 0f);

            var (aNoG, _) = MakeGround("aNo", LayerG, new Vector2(60f, 0f), trigger: true);
            aNoG.usedByEffector = true;
            var aeNo = aNoG.gameObject.AddComponent<AreaEffector2D>();
            aeNo.forceAngle = 0f;
            aeNo.forceMagnitude = 20f;
            aeNo.useColliderMask = false;
            var (rbAreaNo, cAreaNo, _) = MakeCircle("cAreaNo", LayerA, new Vector2(60f, 0f), gravity: 0f);
            cAreaNo.contactCaptureLayers = ~(1 << LayerG);

            // PointEffector2D (trigger): repels from center when captured, motionless when excluded.
            var (pAllG, _) = MakeGround("pAll", LayerG, new Vector2(80f, 0f), trigger: true);
            pAllG.usedByEffector = true;
            var peAll = pAllG.gameObject.AddComponent<PointEffector2D>();
            peAll.forceMagnitude = 20f;
            peAll.useColliderMask = false;
            var (rbPointAll, _, _) = MakeCircle("cPointAll", LayerA, new Vector2(80.5f, 0f), gravity: 0f);

            var (pNoG, _) = MakeGround("pNo", LayerG, new Vector2(100f, 0f), trigger: true);
            pNoG.usedByEffector = true;
            var peNo = pNoG.gameObject.AddComponent<PointEffector2D>();
            peNo.forceMagnitude = 20f;
            peNo.useColliderMask = false;
            var (rbPointNo, cPointNo, _) = MakeCircle("cPointNo", LayerA, new Vector2(100.5f, 0f), gravity: 0f);
            cPointNo.contactCaptureLayers = ~(1 << LayerG);

            // BuoyancyEffector2D (trigger): lifts body when captured, falls under gravity when excluded.
            var (bAllG, _) = MakeGround("bAll", LayerG, new Vector2(120f, 0f), trigger: true);
            bAllG.usedByEffector = true;
            var beAll = bAllG.gameObject.AddComponent<BuoyancyEffector2D>();
            beAll.density = 4f;
            beAll.surfaceLevel = 0.5f;
            beAll.useColliderMask = false;
            var (rbBuoyAll, _, _) = MakeCircle("cBuoyAll", LayerA, new Vector2(120f, 0f), gravity: 1f);

            var (bNoG, _) = MakeGround("bNo", LayerG, new Vector2(140f, 0f), trigger: true);
            bNoG.usedByEffector = true;
            var beNo = bNoG.gameObject.AddComponent<BuoyancyEffector2D>();
            beNo.density = 4f;
            beNo.surfaceLevel = 0.5f;
            beNo.useColliderMask = false;
            var (rbBuoyNo, cBuoyNo, _) = MakeCircle("cBuoyNo", LayerA, new Vector2(140f, 0f), gravity: 1f);
            cBuoyNo.contactCaptureLayers = ~(1 << LayerG);

            Step(40);
            Assert.True(rbSurfAll.position.x > 1f);
            Assert.Equal(20f, rbSurfNo.position.x, 4);
            Assert.True(rbAreaAll.position.x > 41f);
            Assert.Equal(60f, rbAreaNo.position.x, 4);
            Assert.True(rbPointAll.position.x > 81f);
            Assert.Equal(100.5f, rbPointNo.position.x, 4);
            Assert.True(rbBuoyAll.position.y > 0.5f);
            Assert.True(rbBuoyNo.position.y < -2f);
        }

        [Fact]
        public void SlidingLayerChangeOutOfCaptureFreezesObservationAndIntoCaptureStaysUncaptured()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            Physics2DWorld.Reset();

            var mat = new PhysicsMaterial2D { friction = 0f, bounciness = 0f };
            // Sliding out of capture: body keeps moving, contact stays touching, recorded ContactPoint2D freezes.
            var (gOut, _) = MakeGround("gSlideOut", LayerG, new Vector2(0f, 0f));
            gOut.size = new Vector2(12f, 1f);
            gOut.sharedMaterial = mat;
            gOut.contactCaptureLayers = 1 << LayerA;
            var (rbOut, cOut, ccOut) = MakeCircle("cSlideOut", LayerA, new Vector2(-4f, 1.0f));
            cOut.sharedMaterial = mat;
            rbOut.linearVelocity = new Vector2(3f, 0f);

            // Sliding into capture: contact began uncaptured, stays uncaptured after layer changes to LayerA,
            // and never triggers SurfaceEffector2D pre-solve on the uncaptured contact.
            var (gIn, _) = MakeGround("gSlideIn", LayerG, new Vector2(40f, 0f));
            gIn.size = new Vector2(12f, 1f);
            gIn.sharedMaterial = mat;
            gIn.contactCaptureLayers = 1 << LayerA;
            gIn.usedByEffector = true;
            var seIn = gIn.gameObject.AddComponent<SurfaceEffector2D>();
            seIn.speed = 10f;
            seIn.useColliderMask = false;
            var (rbIn, cIn, ccIn) = MakeCircle("cSlideIn", LayerB, new Vector2(36f, 1.0f));
            cIn.sharedMaterial = mat;
            rbIn.linearVelocity = new Vector2(3f, 0f);

            Step(15);
            var ptsBefore = new ContactPoint2D[4];
            Assert.Equal(1, cOut.GetContacts(ptsBefore));
            float frozenX = ptsBefore[0].point.x;
            float frozenImpulse = ptsBefore[0].normalImpulse;
            Assert.True(frozenImpulse > 0f);
            Assert.False(cIn.IsTouching(gIn));

            cOut.gameObject.layer = LayerB;
            cIn.gameObject.layer = LayerA;
            Step(25);

            // Body slid ~1.5 units further right, yet ContactPoint2D stayed frozen at step-15 observation.
            Assert.True(rbOut.position.x > frozenX + 1f);
            Assert.True(cOut.IsTouching(gOut));
            var ptsAfter = new ContactPoint2D[4];
            Assert.Equal(1, cOut.GetContacts(ptsAfter));
            Assert.Equal(frozenX, ptsAfter[0].point.x, 4);
            Assert.Equal(frozenImpulse, ptsAfter[0].normalImpulse, 4);
            Assert.Equal(1, ccOut.cEnter);
            Assert.Equal(0, ccOut.cExit);

            // Sliding-in body remained uncaptured and unaffected by SurfaceEffector2D (kept vx == 3, not 10).
            Assert.False(cIn.IsTouching(gIn));
            Assert.Equal(0, cIn.GetContacts(ptsAfter));
            Assert.Equal(0, ccIn.cEnter);
            Assert.Equal(3f, rbIn.linearVelocity.x, 3);
        }

        [Fact]
        public void UnmeasuredReleaseLogsStubNoticeAndKeepsContactsCaptured()
        {
            var logs = new List<string>();
            var prevHandler = Debug.unityLogger.logHandler;
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            Physics2DWorld.Reset();
            Stubs.Forget("Collider2D.contactCaptureLayers");
            try
            {
                Debug.unityLogger.logHandler = new TestLogHandler(logs);
                var (ground, gc) = MakeGround("gUnm", LayerG, new Vector2(0f, 0f));
                var (_, circle, cc) = MakeCircle("cUnm", LayerA, new Vector2(0f, 1.2f));
                circle.contactCaptureLayers = ~(1 << LayerG);
                Step(15);

                Assert.Contains(logs, m => m.Contains("Collider2D.contactCaptureLayers", StringComparison.Ordinal));
                Assert.True(circle.IsTouching(ground));
                Assert.Equal(1, cc.cEnter);
                Assert.Equal(1, gc.cEnter);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                foreach (var go in m_Made)
                    if (go != null) Object.DestroyImmediate(go);
                m_Made.Clear();
                Physics2DWorld.Reset();
            }
        }

        sealed class TestLogHandler : ILogHandler
        {
            readonly List<string> m_Logs;
            public TestLogHandler(List<string> logs) => m_Logs = logs;
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
                => m_Logs.Add(args != null && args.Length > 0 ? string.Format(format, args) : format);
            public void LogException(Exception exception, Object context) => m_Logs.Add(exception.ToString());
        }
    }
}

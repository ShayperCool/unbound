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
            var (_, circle, cc) = MakeCircle("cLayer", LayerA, new Vector2(0f, 1.2f));
            Step(15);
            Assert.True(circle.IsTouching(ground));
            int stayAt15 = cc.cStay;

            circle.gameObject.layer = LayerB;
            Assert.True(circle.IsTouching(ground));
            Step(25);
            Assert.True(circle.IsTouching(ground));
            Assert.Equal(1, cc.cEnter);
            Assert.Equal(0, cc.cExit);
            Assert.True(cc.cStay > stayAt15 + 10);
            Assert.Equal(cc.cStay, gc.cStay);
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

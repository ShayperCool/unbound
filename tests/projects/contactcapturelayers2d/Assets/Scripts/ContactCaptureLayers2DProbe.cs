using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEngine;

/// <summary>
/// Writes values.jsonl in $CONTACTCAPTURELAYERS2D_OUT (tests/value_probe.py rows):
/// Collider2D.contactCaptureLayers across solid collisions, triggers, child colliders on a
/// different layer from their body, live changes while touching, force-layer interaction,
/// callbackLayers contrast, one-way PlatformEffector2D interaction, and layer changes.
/// </summary>
public class ContactCaptureLayers2DProbe : MonoBehaviour
{
    const string Variable = "CONTACTCAPTURELAYERS2D_OUT";
    const int LayerG = 8, LayerA = 9, LayerB = 10;
    static StreamWriter output;

    static string F(float v) => v.ToString("R", CultureInfo.InvariantCulture);

    static void Row(string key, string json) => output.Write("{\"k\":\"" + key + "\",\"v\":" + json + "}\n");

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
        new GameObject("ContactCaptureLayers2DProbe").AddComponent<ContactCaptureLayers2DProbe>();
    }

    class Counter : MonoBehaviour
    {
        public int cEnter, cStay, cExit, tEnter, tStay, tExit;
        void OnCollisionEnter2D(Collision2D c) => cEnter++;
        void OnCollisionStay2D(Collision2D c) => cStay++;
        void OnCollisionExit2D(Collision2D c) => cExit++;
        void OnTriggerEnter2D(Collider2D c) => tEnter++;
        void OnTriggerStay2D(Collider2D c) => tStay++;
        void OnTriggerExit2D(Collider2D c) => tExit++;
    }

    static string Counts(Counter c) =>
        c.cEnter + "," + c.cStay + "," + c.cExit + "," + c.tEnter + "," + c.tStay + "," + c.tExit;

    struct Scenario
    {
        public string name;
        public Rigidbody2D body;
        public Collider2D mine;
        public Collider2D other;
        public Counter bodyCounter;
        public Counter otherCounter;
        public Action<int> onStep;
    }

    static (Rigidbody2D rb, Collider2D col, Counter counter) MakeCircle(string name, int layer, Vector2 at, float gravity, float vy = 0f)
    {
        var go = new GameObject(name) { layer = layer };
        go.transform.position = at;
        var col = go.AddComponent<CircleCollider2D>();
        col.radius = 0.5f;
        var rb = go.AddComponent<Rigidbody2D>();
        rb.gravityScale = gravity;
        rb.linearVelocity = new Vector2(0f, vy);
        var counter = go.AddComponent<Counter>();
        return (rb, col, counter);
    }

    static (BoxCollider2D box, Counter counter) MakeGround(string name, int layer, Vector2 at, bool trigger = false, bool oneWay = false)
    {
        var go = new GameObject(name) { layer = layer };
        go.transform.position = at;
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
        var counter = go.AddComponent<Counter>();
        return (box, counter);
    }

    static void EmitState(string key, Scenario s)
    {
        var filter = new ContactFilter2D { useTriggers = true };
        var pts = new List<ContactPoint2D>();
        var mineCols = new List<Collider2D>();
        var otherCols = new List<Collider2D>();
        var rbCols = new List<Collider2D>();
        int nPts = s.mine.GetContacts(pts);
        int nMineCols = s.mine.GetContacts(filter, mineCols);
        int nOtherCols = s.other.GetContacts(filter, otherCols);
        int nRbCols = s.body.GetContacts(filter, rbCols);
        int tMO = s.mine.IsTouching(s.other) ? 1 : 0;
        int tOM = s.other.IsTouching(s.mine) ? 1 : 0;
        int tLayer = s.mine.IsTouchingLayers(1 << s.other.gameObject.layer) ? 1 : 0;
        float px = nPts > 0 ? pts[0].point.x : 0f;
        float py = nPts > 0 ? pts[0].point.y : 0f;
        float ni = nPts > 0 ? pts[0].normalImpulse : 0f;
        string v = "["
            + F(s.body.position.x) + "," + F(s.body.position.y) + ","
            + F(s.body.linearVelocity.x) + "," + F(s.body.linearVelocity.y) + ","
            + Counts(s.bodyCounter) + "," + Counts(s.otherCounter) + ","
            + tMO + "," + tOM + "," + tLayer + ","
            + nPts + "," + nMineCols + "," + nOtherCols + "," + nRbCols + ","
            + F(px) + "," + F(py) + "," + F(ni)
            + "]";
        Row(key, v);
    }

    void Start()
    {
        var dir = Environment.GetEnvironmentVariable(Variable);
        Directory.CreateDirectory(dir);
        output = new StreamWriter(Path.Combine(dir, "values.jsonl"), false, new UTF8Encoding(false));
        Physics2D.simulationMode = SimulationMode2D.Script;

        var scenarios = new List<Scenario>();
        float x = 0f;

        // 1. Solid collision: symmetric AND check & exact-bit positive mask.
        foreach (var variant in new[] { "all", "circleExcludesG", "groundExcludesA", "bothExclude", "exactBits" })
        {
            var (box, gc) = MakeGround("ground " + variant, LayerG, new Vector2(x, 0f));
            var (rb, col, cc) = MakeCircle("solid " + variant, LayerA, new Vector2(x, 1.2f), 1f);
            if (variant == "circleExcludesG" || variant == "bothExclude") col.contactCaptureLayers = ~(1 << LayerG);
            if (variant == "groundExcludesA" || variant == "bothExclude") box.contactCaptureLayers = ~(1 << LayerA);
            if (variant == "exactBits")
            {
                col.contactCaptureLayers = 1 << LayerG;
                box.contactCaptureLayers = 1 << LayerA;
            }
            scenarios.Add(new Scenario { name = "solid/" + variant, body = rb, mine = col, other = box, bodyCounter = cc, otherCounter = gc });
            x += 20f;
        }

        // 2. Trigger overlap: symmetric AND check.
        foreach (var variant in new[] { "all", "circleExcludesG", "triggerExcludesA" })
        {
            var (box, gc) = MakeGround("trigger " + variant, LayerG, new Vector2(x, 0f), trigger: true);
            var (rb, col, cc) = MakeCircle("trigCircle " + variant, LayerA, new Vector2(x, 1.2f), 1f);
            if (variant == "circleExcludesG") col.contactCaptureLayers = ~(1 << LayerG);
            if (variant == "triggerExcludesA") box.contactCaptureLayers = ~(1 << LayerA);
            scenarios.Add(new Scenario { name = "trigger/" + variant, body = rb, mine = col, other = box, bodyCounter = cc, otherCounter = gc });
            x += 20f;
        }

        // 3. Child collider layer (LayerB) vs attached body layer (LayerA).
        foreach (var variant in new[] { "groundExcludesChild", "groundExcludesBody" })
        {
            var (box, gc) = MakeGround("ground " + variant, LayerG, new Vector2(x, 0f));
            var go = new GameObject("body " + variant) { layer = LayerA };
            go.transform.position = new Vector2(x, 1.2f);
            var rb = go.AddComponent<Rigidbody2D>();
            var cc = go.AddComponent<Counter>();
            var child = new GameObject("child " + variant) { layer = LayerB };
            child.transform.SetParent(go.transform, false);
            var col = child.AddComponent<CircleCollider2D>();
            col.radius = 0.5f;
            box.contactCaptureLayers = ~(1 << (variant == "groundExcludesChild" ? LayerB : LayerA));
            scenarios.Add(new Scenario { name = "child/" + variant, body = rb, mine = col, other = box, bodyCounter = cc, otherCounter = gc });
            x += 20f;
        }

        // 4. Live contactCaptureLayers changes while already touching (solid & trigger).
        foreach (var variant in new[] { "disableWhileTouching", "enableWhileTouching", "setSameWhileTouching" })
        {
            var (box, gc) = MakeGround("ground " + variant, LayerG, new Vector2(x, 0f));
            var (rb, col, cc) = MakeCircle("live " + variant, LayerA, new Vector2(x, 1.2f), 1f);
            if (variant == "enableWhileTouching") col.contactCaptureLayers = ~(1 << LayerG);
            var s = new Scenario { name = "live/" + variant, body = rb, mine = col, other = box, bodyCounter = cc, otherCounter = gc };
            string capturedVariant = variant;
            s.onStep = step =>
            {
                if (step != 15) return;
                if (capturedVariant == "disableWhileTouching") col.contactCaptureLayers = ~(1 << LayerG);
                else if (capturedVariant == "enableWhileTouching") col.contactCaptureLayers = -1;
                else if (capturedVariant == "setSameWhileTouching") col.contactCaptureLayers = -1;
                EmitState("live/" + capturedVariant + ".afterSet", s);
            };
            scenarios.Add(s);
            x += 20f;
        }

        foreach (var variant in new[] { "triggerDisableWhileTouching", "triggerEnableWhileTouching" })
        {
            var (box, gc) = MakeGround("trigger " + variant, LayerG, new Vector2(x, 0f), trigger: true);
            var (rb, col, cc) = MakeCircle("liveTrig " + variant, LayerA, new Vector2(x, 0.2f), 0f);
            if (variant == "triggerEnableWhileTouching") col.contactCaptureLayers = ~(1 << LayerG);
            var s = new Scenario { name = "live/" + variant, body = rb, mine = col, other = box, bodyCounter = cc, otherCounter = gc };
            string capturedVariant = variant;
            s.onStep = step =>
            {
                if (step != 5) return;
                col.contactCaptureLayers = capturedVariant == "triggerDisableWhileTouching" ? ~(1 << LayerG) : -1;
                EmitState("live/" + capturedVariant + ".afterSet", s);
            };
            scenarios.Add(s);
            x += 20f;
        }

        // 5. Interaction with forceSendLayers (force layers still apply when capture is off).
        {
            var (box, gc) = MakeGround("ground forceNoCap", LayerG, new Vector2(x, 0f));
            var (rb, col, cc) = MakeCircle("forceNoCap", LayerA, new Vector2(x, 1.2f), 1f);
            col.contactCaptureLayers = ~(1 << LayerG);
            box.forceSendLayers = ~(1 << LayerA);
            scenarios.Add(new Scenario { name = "forceAndCapture/noForceNoCapture", body = rb, mine = col, other = box, bodyCounter = cc, otherCounter = gc });
            x += 20f;
        }

        // 6. Contrast with callbackLayers (asymmetric callback filtering; contacts still captured).
        {
            var (box, gc) = MakeGround("ground cbExcl", LayerG, new Vector2(x, 0f));
            var (rb, col, cc) = MakeCircle("cbExcl", LayerA, new Vector2(x, 1.2f), 1f);
            col.callbackLayers = ~(1 << LayerG);
            scenarios.Add(new Scenario { name = "callbackVsCapture/callbackExcluded", body = rb, mine = col, other = box, bodyCounter = cc, otherCounter = gc });
            x += 20f;
        }

        // 7. Interaction with all Effector2D types (Platform, Surface, Area, Point, Buoyancy).
        foreach (var variant in new[] { "oneWayAll", "oneWayNoCapture" })
        {
            var (box, gc) = MakeGround("platform " + variant, LayerG, new Vector2(x, 0f), oneWay: true);
            var (rb, col, cc) = MakeCircle("eff " + variant, LayerA, new Vector2(x, -1.2f), 0f, vy: 4f);
            if (variant == "oneWayNoCapture") col.contactCaptureLayers = ~(1 << LayerG);
            scenarios.Add(new Scenario { name = "effector/" + variant, body = rb, mine = col, other = box, bodyCounter = cc, otherCounter = gc });
            x += 20f;
        }
        foreach (var variant in new[] { "surfaceAll", "surfaceNoCapture" })
        {
            var (box, gc) = MakeGround("surface " + variant, LayerG, new Vector2(x, 0f));
            box.usedByEffector = true;
            var se = box.gameObject.AddComponent<SurfaceEffector2D>();
            se.speed = 5f;
            se.useColliderMask = false;
            var (rb, col, cc) = MakeCircle("surfBall " + variant, LayerA, new Vector2(x, 1.1f), 1f);
            if (variant == "surfaceNoCapture") col.contactCaptureLayers = ~(1 << LayerG);
            scenarios.Add(new Scenario { name = "effector/" + variant, body = rb, mine = col, other = box, bodyCounter = cc, otherCounter = gc });
            x += 20f;
        }
        foreach (var variant in new[] { "areaAll", "areaNoCapture" })
        {
            var (box, gc) = MakeGround("area " + variant, LayerG, new Vector2(x, 0f), trigger: true);
            box.usedByEffector = true;
            var ae = box.gameObject.AddComponent<AreaEffector2D>();
            ae.forceAngle = 0f;
            ae.forceMagnitude = 20f;
            ae.useColliderMask = false;
            var (rb, col, cc) = MakeCircle("areaBall " + variant, LayerA, new Vector2(x, 0f), 0f);
            if (variant == "areaNoCapture") col.contactCaptureLayers = ~(1 << LayerG);
            scenarios.Add(new Scenario { name = "effector/" + variant, body = rb, mine = col, other = box, bodyCounter = cc, otherCounter = gc });
            x += 20f;
        }
        foreach (var variant in new[] { "pointAll", "pointNoCapture" })
        {
            var (box, gc) = MakeGround("point " + variant, LayerG, new Vector2(x, 0f), trigger: true);
            box.usedByEffector = true;
            var pe = box.gameObject.AddComponent<PointEffector2D>();
            pe.forceMagnitude = 20f;
            pe.useColliderMask = false;
            var (rb, col, cc) = MakeCircle("pointBall " + variant, LayerA, new Vector2(x + 0.5f, 0f), 0f);
            if (variant == "pointNoCapture") col.contactCaptureLayers = ~(1 << LayerG);
            scenarios.Add(new Scenario { name = "effector/" + variant, body = rb, mine = col, other = box, bodyCounter = cc, otherCounter = gc });
            x += 20f;
        }
        foreach (var variant in new[] { "buoyancyAll", "buoyancyNoCapture" })
        {
            var (box, gc) = MakeGround("buoy " + variant, LayerG, new Vector2(x, 0f), trigger: true);
            box.usedByEffector = true;
            var be = box.gameObject.AddComponent<BuoyancyEffector2D>();
            be.density = 4f;
            be.surfaceLevel = 0.5f;
            be.useColliderMask = false;
            var (rb, col, cc) = MakeCircle("buoyBall " + variant, LayerA, new Vector2(x, 0f), 1f);
            if (variant == "buoyancyNoCapture") col.contactCaptureLayers = ~(1 << LayerG);
            scenarios.Add(new Scenario { name = "effector/" + variant, body = rb, mine = col, other = box, bodyCounter = cc, otherCounter = gc });
            x += 20f;
        }

        // 8. Layer changes while touching (resting & sliding out of capture, and sliding into capture).
        {
            var (box, gc) = MakeGround("ground layerChange", LayerG, new Vector2(x, 0f));
            var (rb, col, cc) = MakeCircle("layerChange", LayerA, new Vector2(x, 1.2f), 1f);
            box.contactCaptureLayers = 1 << LayerA;
            var s = new Scenario { name = "layerChange/moveOutOfCapture", body = rb, mine = col, other = box, bodyCounter = cc, otherCounter = gc };
            s.onStep = step =>
            {
                if (step != 15) return;
                col.gameObject.layer = LayerB;
                EmitState("layerChange/moveOutOfCapture.afterSet", s);
            };
            scenarios.Add(s);
            x += 20f;
        }
        {
            var (box, gc) = MakeGround("ground slideOut", LayerG, new Vector2(x, 0f));
            box.size = new Vector2(12f, 1f);
            var mat = new PhysicsMaterial2D { friction = 0f, bounciness = 0f };
            box.sharedMaterial = mat;
            box.contactCaptureLayers = 1 << LayerA;
            var (rb, col, cc) = MakeCircle("slideOut", LayerA, new Vector2(x - 4f, 1.0f), 1f);
            col.sharedMaterial = mat;
            rb.linearVelocity = new Vector2(3f, 0f);
            var s = new Scenario { name = "layerChange/slideOutOfCapture", body = rb, mine = col, other = box, bodyCounter = cc, otherCounter = gc };
            s.onStep = step =>
            {
                if (step != 15) return;
                col.gameObject.layer = LayerB;
                EmitState("layerChange/slideOutOfCapture.afterSet", s);
            };
            scenarios.Add(s);
            x += 20f;
        }
        {
            var (box, gc) = MakeGround("ground slideIn", LayerG, new Vector2(x, 0f));
            box.size = new Vector2(12f, 1f);
            var mat = new PhysicsMaterial2D { friction = 0f, bounciness = 0f };
            box.sharedMaterial = mat;
            box.contactCaptureLayers = 1 << LayerA;
            var (rb, col, cc) = MakeCircle("slideIn", LayerB, new Vector2(x - 4f, 1.0f), 1f);
            col.sharedMaterial = mat;
            rb.linearVelocity = new Vector2(3f, 0f);
            var s = new Scenario { name = "layerChange/slideIntoCapture", body = rb, mine = col, other = box, bodyCounter = cc, otherCounter = gc };
            s.onStep = step =>
            {
                if (step != 15) return;
                col.gameObject.layer = LayerA;
                EmitState("layerChange/slideIntoCapture.afterSet", s);
            };
            scenarios.Add(s);
            x += 20f;
        }

        for (int step = 0; step <= 40; step++)
        {
            if (step == 0 || step == 5 || step == 10 || step == 15 || step == 20 || step == 30 || step == 40)
            {
                foreach (var s in scenarios)
                    EmitState(s.name + "." + step, s);
            }
            foreach (var s in scenarios)
                s.onStep?.Invoke(step);
            Physics2D.Simulate(0.02f);
        }

        output.Write("{\"k\":\"complete\",\"v\":true}\n");
        output.Dispose();
        output = null;
        EditorApplication.Exit(0);
    }
}

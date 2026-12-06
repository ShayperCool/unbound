using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEngine;

/// <summary>
/// Writes values.jsonl in $FORCELAYERS2D_OUT (tests/value_probe.py rows): Collider2D.forceSendLayers
/// and forceReceiveLayers. A circle dropped on static ground, and a moving circle hitting one at
/// rest, with every layer left in and with one side's send or receive mask leaving the other's
/// layer out; every fifth 0.02 s step: each body's position and velocity, whether they touch,
/// their contact count and the collision messages each got so far.
/// </summary>
public class ForceLayers2DProbe : MonoBehaviour
{
    const string Variable = "FORCELAYERS2D_OUT";
    const int LayerG = 8, LayerA = 9, LayerB = 10, LayerC = 11, LayerUnrelated = 12;
    static StreamWriter output;

    static string F(float v) => v.ToString("R", CultureInfo.InvariantCulture);

    static void Row(string key, string json) => output.Write("{\"k\":\"" + key + "\",\"v\":" + json + "}\n");

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
        new GameObject("ForceLayers2DProbe").AddComponent<ForceLayers2DProbe>();
    }

    /// <summary>Counts the collision messages its object gets.</summary>
    class Counter : MonoBehaviour
    {
        public int enter, stay, exit;
        void OnCollisionEnter2D(Collision2D c) => enter++;
        void OnCollisionStay2D(Collision2D c) => stay++;
        void OnCollisionExit2D(Collision2D c) => exit++;
    }

    static Rigidbody2D Circle(string name, int layer, Vector2 at, float gravity)
    {
        var go = new GameObject(name) { layer = layer };
        go.transform.position = at;
        go.AddComponent<CircleCollider2D>().radius = 0.5f;
        var body = go.AddComponent<Rigidbody2D>();
        body.gravityScale = gravity;
        go.AddComponent<Counter>();
        return body;
    }

    static string Body(Rigidbody2D b)
    {
        var c = b.GetComponent<Counter>();
        return F(b.position.x) + "," + F(b.position.y) + "," + F(b.linearVelocity.x) + "," + F(b.linearVelocity.y)
            + "," + c.enter + "," + c.stay + "," + c.exit;
    }

    void Start()
    {
        var dir = Environment.GetEnvironmentVariable(Variable);
        Directory.CreateDirectory(dir);
        output = new StreamWriter(Path.Combine(dir, "values.jsonl"), false, new UTF8Encoding(false));
        Physics2D.simulationMode = SimulationMode2D.Script;
        var scenarios = new List<(string name, Rigidbody2D first, Rigidbody2D second, Collider2D ground)>();
        float x = 0f;
        // A circle dropped from 0.2 above static ground.
        foreach (var variant in new[] { "all", "circleReceivesNotG", "groundSendsNotA", "circleSendsNotG", "groundReceivesNotA" })
        {
            var ground = new GameObject("ground " + variant) { layer = LayerG };
            ground.transform.position = new Vector2(x, 0f);
            var box = ground.AddComponent<BoxCollider2D>();
            box.size = new Vector2(4f, 1f);
            ground.AddComponent<Counter>();
            var circle = Circle("drop " + variant, LayerA, new Vector2(x, 1.2f), 1f);
            var cc = circle.GetComponent<Collider2D>();
            if (variant == "circleReceivesNotG") cc.forceReceiveLayers = ~(1 << LayerG);
            if (variant == "circleSendsNotG") cc.forceSendLayers = ~(1 << LayerG);
            if (variant == "groundSendsNotA") box.forceSendLayers = ~(1 << LayerA);
            if (variant == "groundReceivesNotA") box.forceReceiveLayers = ~(1 << LayerA);
            scenarios.Add(("drop/" + variant, circle, null, box));
            x += 20f;
        }
        // A circle at 3 m/s along +x hits one at rest; no gravity.
        foreach (var variant in new[] { "all", "aSendsNotB", "bReceivesNotA", "bSendsNotA", "aReceivesNotB", "both" })
        {
            var a = Circle("push A " + variant, LayerA, new Vector2(x, 50f), 0f);
            var b = Circle("push B " + variant, LayerB, new Vector2(x + 1.5f, 50f), 0f);
            a.linearVelocity = new Vector2(3f, 0f);
            var ca = a.GetComponent<Collider2D>();
            var cb = b.GetComponent<Collider2D>();
            if (variant == "aSendsNotB" || variant == "both") ca.forceSendLayers = ~(1 << LayerB);
            if (variant == "bReceivesNotA") cb.forceReceiveLayers = ~(1 << LayerA);
            if (variant == "bSendsNotA" || variant == "both") cb.forceSendLayers = ~(1 << LayerA);
            if (variant == "aReceivesNotB") ca.forceReceiveLayers = ~(1 << LayerB);
            scenarios.Add(("push/" + variant, a, b, null));
            x += 20f;
        }
        // The circle's collider on a child of another layer (10) than its body's (9): which
        // layer the ground's send mask reads; and a continuous body the ground sends nothing to.
        foreach (var variant in new[] { "childLayerNotSent", "bodyLayerNotSent", "continuous" })
        {
            var ground = new GameObject("ground " + variant) { layer = LayerG };
            ground.transform.position = new Vector2(x, 0f);
            var box = ground.AddComponent<BoxCollider2D>();
            box.size = new Vector2(4f, 1f);
            ground.AddComponent<Counter>();
            Rigidbody2D circle;
            if (variant == "continuous")
            {
                circle = Circle("drop " + variant, LayerA, new Vector2(x, 1.2f), 1f);
                circle.collisionDetectionMode = CollisionDetectionMode2D.Continuous;
                box.forceSendLayers = ~(1 << LayerA);
            }
            else
            {
                var go = new GameObject("drop " + variant) { layer = LayerA };
                go.transform.position = new Vector2(x, 1.2f);
                circle = go.AddComponent<Rigidbody2D>();
                go.AddComponent<Counter>();
                var child = new GameObject("collider") { layer = LayerB };
                child.transform.SetParent(go.transform, false);
                child.AddComponent<CircleCollider2D>().radius = 0.5f;
                box.forceSendLayers = ~(1 << (variant == "childLayerNotSent" ? LayerB : LayerA));
            }
            scenarios.Add(("drop/" + variant, circle, null, box));
            x += 20f;
        }
        for (int step = 0; step <= 50; step++)
        {
            if (step % 5 == 0)
                foreach (var (name, first, second, ground) in scenarios)
                {
                    var other = (Collider2D)ground ?? second.GetComponent<Collider2D>();
                    var mine = first.GetComponentInChildren<Collider2D>();
                    var contacts = new List<ContactPoint2D>();
                    int count = mine.GetContacts(contacts);
                    float normal = 0f, tangent = 0f;
                    foreach (var c in contacts) { normal += c.normalImpulse; tangent += c.tangentImpulse; }
                    string v = "[" + Body(first) + (second != null ? "," + Body(second) : "")
                        + "," + (mine.IsTouching(other) ? 1 : 0) + "," + count + "," + F(normal) + "," + F(tangent) + "]";
                    Row(name + "." + step, v);
                }
            Physics2D.Simulate(0.02f);
        }

        // Remove phase-1 bodies before phase-2 scenarios so phase-1 rows stay isolated.
        foreach (var (_, first, second, ground) in scenarios)
        {
            if (first != null) DestroyImmediate(first.gameObject);
            if (second != null) DestroyImmediate(second.gameObject);
            if (ground != null) DestroyImmediate(ground.gameObject);
        }

        RunExtendedScenarios();

        output.Write("{\"k\":\"complete\",\"v\":true}\n");
        output.Dispose();
        output = null;
        EditorApplication.Exit(0);
    }

    class DetailCounter : MonoBehaviour
    {
        public int enter, stay, exit;
        public Vector2 lastRelVel, lastNormal;
        void Capture(Collision2D c)
        {
            lastRelVel = c.relativeVelocity;
            if (c.contactCount > 0) lastNormal = c.GetContact(0).normal;
        }
        void OnCollisionEnter2D(Collision2D c) { enter++; Capture(c); }
        void OnCollisionStay2D(Collision2D c) { stay++; Capture(c); }
        void OnCollisionExit2D(Collision2D c) { exit++; }
    }

    static string DetailBody(Rigidbody2D b, bool withVectors)
    {
        var c = b.GetComponent<DetailCounter>();
        string s = F(b.position.x) + "," + F(b.position.y) + "," + F(b.rotation)
            + "," + F(b.linearVelocity.x) + "," + F(b.linearVelocity.y) + "," + F(b.angularVelocity)
            + "," + c.enter + "," + c.stay + "," + c.exit;
        if (withVectors)
            s += "," + F(c.lastRelVel.x) + "," + F(c.lastRelVel.y) + "," + F(c.lastNormal.x) + "," + F(c.lastNormal.y);
        return s;
    }

    static (float normal, float tangent, int count) ContactSums(Collider2D col)
    {
        var contacts = new List<ContactPoint2D>();
        int count = col.GetContacts(contacts);
        float normal = 0f, tangent = 0f;
        foreach (var pt in contacts) { normal += pt.normalImpulse; tangent += pt.tangentImpulse; }
        return (normal, tangent, count);
    }

    static (float normal, float tangent, int count) BodyContactSums(Rigidbody2D rb)
    {
        var contacts = new List<ContactPoint2D>();
        int count = rb.GetContacts(contacts);
        float normal = 0f, tangent = 0f;
        foreach (var pt in contacts) { normal += pt.normalImpulse; tangent += pt.tangentImpulse; }
        return (normal, tangent, count);
    }

    static Rigidbody2D DetailBox(string name, int layer, Vector2 at, Vector2 size, float gravity, PhysicsMaterial2D mat = null)
    {
        var go = new GameObject(name) { layer = layer };
        go.transform.position = at;
        var box = go.AddComponent<BoxCollider2D>();
        box.size = size;
        if (mat != null) box.sharedMaterial = mat;
        var body = go.AddComponent<Rigidbody2D>();
        body.gravityScale = gravity;
        go.AddComponent<DetailCounter>();
        return body;
    }

    static Rigidbody2D DetailCircle(string name, int layer, Vector2 at, float gravity, RigidbodyType2D bodyType = RigidbodyType2D.Dynamic)
    {
        var go = new GameObject(name) { layer = layer };
        go.transform.position = at;
        go.AddComponent<CircleCollider2D>().radius = 0.5f;
        var body = go.AddComponent<Rigidbody2D>();
        body.bodyType = bodyType;
        body.gravityScale = gravity;
        go.AddComponent<DetailCounter>();
        return body;
    }

    static BoxCollider2D StaticBox(string name, int layer, Vector2 at, Vector2 size, PhysicsMaterial2D mat = null)
    {
        var go = new GameObject(name) { layer = layer };
        go.transform.position = at;
        var box = go.AddComponent<BoxCollider2D>();
        box.size = size;
        if (mat != null) box.sharedMaterial = mat;
        go.AddComponent<DetailCounter>();
        return box;
    }

    static void RunExtendedScenarios()
    {
        var cleanup = new List<GameObject>();
        var frictionMat = new PhysicsMaterial2D("fr06") { friction = 0.6f, bounciness = 0f };
        var slickMat = new PhysicsMaterial2D("fr00") { friction = 0f, bounciness = 0f, frictionCombine = PhysicsMaterialCombine2D.Minimum };

        // 1. Off-centre dynamic-dynamic box collision (translation + angular spin + relativeVelocity + normal).
        var offCentre = new List<(string name, Rigidbody2D a, Rigidbody2D b)>();
        float x = 0f;
        foreach (var variant in new[] { "all", "aSendsNotB", "bReceivesNotA", "bSendsNotA", "aReceivesNotB", "both" })
        {
            var a = DetailBox("ocA " + variant, LayerA, new Vector2(x, 200f), Vector2.one, 0f, frictionMat);
            var b = DetailBox("ocB " + variant, LayerB, new Vector2(x + 1.5f, 200.35f), Vector2.one, 0f, frictionMat);
            a.linearVelocity = new Vector2(4f, 0f);
            var ca = a.GetComponent<Collider2D>();
            var cb = b.GetComponent<Collider2D>();
            if (variant == "aSendsNotB" || variant == "both") ca.forceSendLayers = ~(1 << LayerB);
            if (variant == "bReceivesNotA") cb.forceReceiveLayers = ~(1 << LayerA);
            if (variant == "bSendsNotA" || variant == "both") cb.forceSendLayers = ~(1 << LayerA);
            if (variant == "aReceivesNotB") ca.forceReceiveLayers = ~(1 << LayerB);
            offCentre.Add(("offcentre/" + variant, a, b));
            cleanup.Add(a.gameObject); cleanup.Add(b.gameObject);
            x += 20f;
        }

        // 2a. Friction on static ground (sliding box).
        var frSlide = new List<(string name, Rigidbody2D box, Collider2D ground)>();
        x = 0f;
        foreach (var variant in new[] { "all", "groundSendsNotA", "boxReceivesNotG" })
        {
            var g = StaticBox("frG " + variant, LayerG, new Vector2(x, 300f), new Vector2(20f, 1f), frictionMat);
            var b = DetailBox("frB " + variant, LayerA, new Vector2(x, 301.0f), Vector2.one, 1f, frictionMat);
            b.linearVelocity = new Vector2(4f, 0f);
            var cb = b.GetComponent<Collider2D>();
            if (variant == "groundSendsNotA") g.forceSendLayers = ~(1 << LayerA);
            if (variant == "boxReceivesNotG") cb.forceReceiveLayers = ~(1 << LayerG);
            frSlide.Add(("friction/slideGround/" + variant, b, g));
            cleanup.Add(g.gameObject); cleanup.Add(b.gameObject);
            x += 30f;
        }

        // 2b. 2-point stacked box friction (B resting on sliding A over slick floor).
        var frStack = new List<(string name, Rigidbody2D a, Rigidbody2D b)>();
        x = 0f;
        foreach (var variant in new[] { "all", "bSendsNotA", "aSendsNotB", "both" })
        {
            var floor = StaticBox("stackFloor " + variant, LayerG, new Vector2(x, 400f), new Vector2(24f, 1f), slickMat);
            var a = DetailBox("stackA " + variant, LayerA, new Vector2(x, 401.0f), new Vector2(2f, 1f), 1f, frictionMat);
            var b = DetailBox("stackB " + variant, LayerB, new Vector2(x, 402.0f), Vector2.one, 1f, frictionMat);
            a.linearVelocity = new Vector2(4f, 0f);
            var ca = a.GetComponent<Collider2D>();
            var cb = b.GetComponent<Collider2D>();
            if (variant == "aSendsNotB" || variant == "both") ca.forceSendLayers = ~(1 << LayerB);
            if (variant == "bSendsNotA" || variant == "both") cb.forceSendLayers = ~(1 << LayerA);
            frStack.Add(("friction/stack/" + variant, a, b));
            cleanup.Add(floor.gameObject); cleanup.Add(a.gameObject); cleanup.Add(b.gameObject);
            x += 30f;
        }

        // 3. Dynamic vs Kinematic collisions.
        var kinCases = new List<(string name, Rigidbody2D first, Rigidbody2D second)>();
        x = 0f;
        foreach (var variant in new[] { "all", "kinSendsNotDyn", "dynReceivesNotKin", "dynSendsNotKin" })
        {
            var kin = DetailCircle("kinM " + variant, LayerA, new Vector2(x, 500f), 0f, RigidbodyType2D.Kinematic);
            var dyn = DetailCircle("dynM " + variant, LayerB, new Vector2(x + 1.5f, 500f), 0f, RigidbodyType2D.Dynamic);
            kin.linearVelocity = new Vector2(3f, 0f);
            var ck = kin.GetComponent<Collider2D>();
            var cd = dyn.GetComponent<Collider2D>();
            if (variant == "kinSendsNotDyn") ck.forceSendLayers = ~(1 << LayerB);
            if (variant == "dynReceivesNotKin") cd.forceReceiveLayers = ~(1 << LayerA);
            if (variant == "dynSendsNotKin") cd.forceSendLayers = ~(1 << LayerA);
            kinCases.Add(("kinematic/kinMoves/" + variant, kin, dyn));
            cleanup.Add(kin.gameObject); cleanup.Add(dyn.gameObject);
            x += 20f;
        }
        x = 0f;
        foreach (var variant in new[] { "all", "kinSendsNotDyn", "dynReceivesNotKin", "dynSendsNotKin" })
        {
            var dyn = DetailCircle("dynH " + variant, LayerA, new Vector2(x, 520f), 0f, RigidbodyType2D.Dynamic);
            var kin = DetailCircle("kinH " + variant, LayerB, new Vector2(x + 1.5f, 520f), 0f, RigidbodyType2D.Kinematic);
            dyn.linearVelocity = new Vector2(3f, 0f);
            var cd = dyn.GetComponent<Collider2D>();
            var ck = kin.GetComponent<Collider2D>();
            if (variant == "kinSendsNotDyn") ck.forceSendLayers = ~(1 << LayerA);
            if (variant == "dynReceivesNotKin") cd.forceReceiveLayers = ~(1 << LayerB);
            if (variant == "dynSendsNotKin") cd.forceSendLayers = ~(1 << LayerB);
            kinCases.Add(("kinematic/dynHitsKin/" + variant, dyn, kin));
            cleanup.Add(dyn.gameObject); cleanup.Add(kin.gameObject);
            x += 20f;
        }

        // 4. CompositeCollider2D (parent layer G, merged child BoxCollider2D on layer C).
        var compCases = new List<(string name, Rigidbody2D circle, Collider2D comp)>();
        x = 0f;
        foreach (var variant in new[] { "all", "compSendsNotA", "subSendsNotA", "circleReceivesNotComp", "circleReceivesNotSub" })
        {
            var root = new GameObject("compRoot " + variant) { layer = LayerG };
            root.transform.position = new Vector2(x, 600f);
            var rootRb = root.AddComponent<Rigidbody2D>();
            rootRb.bodyType = RigidbodyType2D.Static;
            var comp = root.AddComponent<CompositeCollider2D>();
            comp.generationType = CompositeCollider2D.GenerationType.Synchronous;
            root.AddComponent<DetailCounter>();
            var sub = new GameObject("sub " + variant) { layer = LayerC };
            sub.transform.SetParent(root.transform, false);
            var subBox = sub.AddComponent<BoxCollider2D>();
            subBox.size = new Vector2(4f, 1f);
            subBox.compositeOperation = Collider2D.CompositeOperation.Merge;

            var circle = DetailCircle("compCircle " + variant, LayerA, new Vector2(x, 601.2f), 1f);
            var cc = circle.GetComponent<Collider2D>();
            if (variant == "compSendsNotA") comp.forceSendLayers = ~(1 << LayerA);
            if (variant == "subSendsNotA") subBox.forceSendLayers = ~(1 << LayerA);
            if (variant == "circleReceivesNotComp") cc.forceReceiveLayers = ~(1 << LayerG);
            if (variant == "circleReceivesNotSub") cc.forceReceiveLayers = ~(1 << LayerC);
            compCases.Add(("composite/" + variant, circle, comp));
            cleanup.Add(root); cleanup.Add(circle.gameObject);
            x += 20f;
        }

        // 5. Multi-collider Rigidbody2D (two child colliders on different layers hitting a wall).
        var multiCases = new List<(string name, Rigidbody2D body, Collider2D wall)>();
        x = 0f;
        foreach (var variant in new[] { "all", "wallBlocksFrontOnly", "wallBlocksRearOnly", "wallBlocksBoth" })
        {
            var wall = StaticBox("multiWall " + variant, LayerG, new Vector2(x + 2.0f, 700f), new Vector2(1f, 4f));
            var go = new GameObject("multiBody " + variant) { layer = LayerA };
            go.transform.position = new Vector2(x, 700f);
            var rb = go.AddComponent<Rigidbody2D>();
            rb.gravityScale = 0f;
            rb.linearVelocity = new Vector2(3f, 0f);
            go.AddComponent<DetailCounter>();
            var front = new GameObject("front") { layer = LayerA };
            front.transform.SetParent(go.transform, false);
            front.transform.localPosition = new Vector3(0.6f, 0f, 0f);
            front.AddComponent<BoxCollider2D>().size = new Vector2(0.6f, 0.6f);
            var rear = new GameObject("rear") { layer = LayerB };
            rear.transform.SetParent(go.transform, false);
            rear.transform.localPosition = new Vector3(-0.6f, 0f, 0f);
            rear.AddComponent<BoxCollider2D>().size = new Vector2(0.6f, 0.6f);

            if (variant == "wallBlocksFrontOnly") wall.forceSendLayers = ~(1 << LayerA);
            if (variant == "wallBlocksRearOnly") wall.forceSendLayers = ~(1 << LayerB);
            if (variant == "wallBlocksBoth") wall.forceSendLayers = ~((1 << LayerA) | (1 << LayerB));
            multiCases.Add(("multicollider/" + variant, rb, wall));
            cleanup.Add(wall.gameObject); cleanup.Add(go);
            x += 20f;
        }

        // 6. Interaction with layerOverridePriority, contactCaptureLayers, callbackLayers.
        var ovUnrelatedA = DetailBox("ovUnrA", LayerA, new Vector2(0f, 900f), Vector2.one, 0f);
        var ovUnrelatedB = DetailBox("ovUnrB", LayerB, new Vector2(1.5f, 900f), Vector2.one, 0f);
        ovUnrelatedA.linearVelocity = new Vector2(3f, 0f);
        var ovUnrCA = ovUnrelatedA.GetComponent<Collider2D>();
        var ovUnrCB = ovUnrelatedB.GetComponent<Collider2D>();
        ovUnrCA.excludeLayers = 1 << LayerB;
        ovUnrCA.layerOverridePriority = 0;
        ovUnrCB.includeLayers = 1 << LayerUnrelated;
        ovUnrCB.layerOverridePriority = 1;
        ovUnrCB.forceSendLayers = ~(1 << LayerA);
        cleanup.Add(ovUnrelatedA.gameObject); cleanup.Add(ovUnrelatedB.gameObject);

        var ovTieA = DetailBox("ovTieA", LayerA, new Vector2(20f, 900f), Vector2.one, 0f);
        var ovTieB = DetailBox("ovTieB", LayerB, new Vector2(21.5f, 900f), Vector2.one, 0f);
        ovTieA.linearVelocity = new Vector2(3f, 0f);
        var ovTieCA = ovTieA.GetComponent<Collider2D>();
        var ovTieCB = ovTieB.GetComponent<Collider2D>();
        ovTieCA.excludeLayers = 1 << LayerB;
        ovTieCA.layerOverridePriority = 0;
        ovTieCB.includeLayers = 1 << LayerUnrelated;
        ovTieCB.layerOverridePriority = 0;
        cleanup.Add(ovTieA.gameObject); cleanup.Add(ovTieB.gameObject);

        var capG1 = StaticBox("capG1", LayerG, new Vector2(40f, 900f), new Vector2(4f, 1f));
        var capC1 = DetailCircle("capC1", LayerA, new Vector2(40f, 901.2f), 1f);
        capC1.GetComponent<Collider2D>().contactCaptureLayers = ~(1 << LayerG);
        capG1.forceSendLayers = ~(1 << LayerA);
        cleanup.Add(capG1.gameObject); cleanup.Add(capC1.gameObject);

        var capG2 = StaticBox("capG2", LayerG, new Vector2(60f, 900f), new Vector2(4f, 1f));
        var capC2 = DetailCircle("capC2", LayerA, new Vector2(60f, 901.2f), 1f);
        capC2.GetComponent<Collider2D>().contactCaptureLayers = ~(1 << LayerG);
        cleanup.Add(capG2.gameObject); cleanup.Add(capC2.gameObject);

        var cbA = DetailCircle("cbA", LayerA, new Vector2(80f, 900f), 0f);
        var cbB = DetailCircle("cbB", LayerB, new Vector2(81.5f, 900f), 0f);
        cbA.linearVelocity = new Vector2(3f, 0f);
        var cbCA = cbA.GetComponent<Collider2D>();
        var cbCB = cbB.GetComponent<Collider2D>();
        cbCA.callbackLayers = ~(1 << LayerB);
        cbCA.forceSendLayers = ~(1 << LayerB);
        cleanup.Add(cbA.gameObject); cleanup.Add(cbB.gameObject);

        // 7a. Runtime awake mid-contact toggle.
        var rtAwakeG = StaticBox("rtAwakeG", LayerG, new Vector2(0f, 800f), new Vector2(4f, 1f));
        var rtAwakeC = DetailCircle("rtAwakeC", LayerA, new Vector2(0f, 801.2f), 1f);
        cleanup.Add(rtAwakeG.gameObject); cleanup.Add(rtAwakeC.gameObject);

        // Step 0..35 for groups 1..6 + 7a.
        for (int step = 0; step <= 35; step++)
        {
            if (step == 15) rtAwakeG.forceSendLayers = ~(1 << LayerA);
            if (step == 22) rtAwakeG.forceSendLayers = -1;

            if (step == 0 || step == 5 || step == 10 || step == 15 || step == 20 || step == 25 || step == 35)
            {
                foreach (var (name, a, b) in offCentre)
                {
                    var ca = a.GetComponent<Collider2D>();
                    var cb = b.GetComponent<Collider2D>();
                    var (ni, ti, cnt) = ContactSums(ca);
                    Row(name + "." + step, "[" + DetailBody(a, true) + "," + DetailBody(b, false)
                        + "," + (ca.IsTouching(cb) ? 1 : 0) + "," + cnt + "," + F(ni) + "," + F(ti) + "]");
                }
                foreach (var (name, box, g) in frSlide)
                {
                    var cb = box.GetComponent<Collider2D>();
                    var (ni, ti, cnt) = ContactSums(cb);
                    Row(name + "." + step, "[" + DetailBody(box, true)
                        + "," + (cb.IsTouching(g) ? 1 : 0) + "," + cnt + "," + F(ni) + "," + F(ti) + "]");
                }
                foreach (var (name, a, b) in frStack)
                {
                    var ca = a.GetComponent<Collider2D>();
                    var cb = b.GetComponent<Collider2D>();
                    var (ni, ti, cnt) = ContactSums(cb);
                    Row(name + "." + step, "[" + DetailBody(a, false) + "," + DetailBody(b, true)
                        + "," + (cb.IsTouching(ca) ? 1 : 0) + "," + cnt + "," + F(ni) + "," + F(ti) + "]");
                }
                foreach (var (name, first, second) in kinCases)
                {
                    var c1 = first.GetComponent<Collider2D>();
                    var c2 = second.GetComponent<Collider2D>();
                    var (ni, ti, cnt) = ContactSums(c1);
                    Row(name + "." + step, "[" + DetailBody(first, true) + "," + DetailBody(second, false)
                        + "," + (c1.IsTouching(c2) ? 1 : 0) + "," + cnt + "," + F(ni) + "," + F(ti) + "]");
                }
                foreach (var (name, circle, comp) in compCases)
                {
                    var cc = circle.GetComponent<Collider2D>();
                    var (ni, ti, cnt) = ContactSums(cc);
                    Row(name + "." + step, "[" + DetailBody(circle, true)
                        + "," + (cc.IsTouching(comp) ? 1 : 0) + "," + cnt + "," + F(ni) + "," + F(ti) + "]");
                }
                foreach (var (name, rb, wall) in multiCases)
                {
                    var (ni, ti, cnt) = BodyContactSums(rb);
                    Row(name + "." + step, "[" + DetailBody(rb, true)
                        + "," + (rb.IsTouching(wall) ? 1 : 0) + "," + cnt + "," + F(ni) + "," + F(ti) + "]");
                }
                {
                    var (ni, ti, cnt) = ContactSums(ovUnrCA);
                    Row("interact/overridePriorityUnrelated." + step, "[" + DetailBody(ovUnrelatedA, true) + "," + DetailBody(ovUnrelatedB, false)
                        + "," + (ovUnrCA.IsTouching(ovUnrCB) ? 1 : 0) + "," + cnt + "," + F(ni) + "," + F(ti) + "]");
                }
                {
                    var (ni, ti, cnt) = ContactSums(ovTieCA);
                    Row("interact/overridePriorityTie." + step, "[" + DetailBody(ovTieA, false) + "," + DetailBody(ovTieB, false)
                        + "," + (ovTieCA.IsTouching(ovTieCB) ? 1 : 0) + "," + cnt + "," + F(ni) + "," + F(ti) + "]");
                }
                {
                    var cc1 = capC1.GetComponent<Collider2D>();
                    var cc2 = capC2.GetComponent<Collider2D>();
                    Row("interact/captureExcludedWithForce." + step, "[" + DetailBody(capC1, false) + "," + (cc1.IsTouching(capG1) ? 1 : 0)
                        + "," + DetailBody(capC2, false) + "," + (cc2.IsTouching(capG2) ? 1 : 0) + "]");
                }
                {
                    var (ni, ti, cnt) = ContactSums(cbCA);
                    Row("interact/callbackExcludedWithForce." + step, "[" + DetailBody(cbA, false) + "," + DetailBody(cbB, true)
                        + "," + (cbCA.IsTouching(cbCB) ? 1 : 0) + "," + cnt + "," + F(ni) + "," + F(ti) + "]");
                }
                {
                    var rc = rtAwakeC.GetComponent<Collider2D>();
                    var (ni, ti, cnt) = ContactSums(rc);
                    Row("runtime/awakeMidContact." + step, "[" + DetailBody(rtAwakeC, false)
                        + "," + (rc.IsTouching(rtAwakeG) ? 1 : 0) + "," + cnt + "," + F(ni) + "," + F(ti) + "]");
                }
            }
            Physics2D.Simulate(0.02f);
        }

        foreach (var go in cleanup) if (go != null) DestroyImmediate(go);
        cleanup.Clear();

        // 7b. Sleep / runtime mutation controls:
        // - sleepOwnReceive: dynamic body sleeps on ground, then its own forceReceiveLayers excludes ground -> wakes and falls.
        // - sleepGroundSend: dynamic body sleeps on ground, then static ground's forceSendLayers excludes it -> stays asleep
        //   until a third dynamic body hits it and pulls (A, ground) into the solver island without PreSolve running on (A, ground).
        // - overridePrioritySleepWake: dynamic body sleeps on ground via higher layerOverridePriority, then priority drops -> wakes and falls.
        // - callbackSleepNoWake: dynamic body sleeps on ground, then callbackLayers changes -> stays asleep.
        var slOwnG = StaticBox("slOwnG", LayerG, new Vector2(0f, 1000f), new Vector2(4f, 1f));
        var slOwnC = DetailCircle("slOwnC", LayerA, new Vector2(0f, 1001.02f), 1f);
        var slGndG = StaticBox("slGndG", LayerG, new Vector2(20f, 1000f), new Vector2(4f, 1f));
        var slGndC = DetailCircle("slGndC", LayerA, new Vector2(20f, 1001.02f), 1f);
        var slOvG = StaticBox("slOvG", LayerG, new Vector2(40f, 1000f), new Vector2(4f, 1f));
        var slOvC = DetailCircle("slOvC", LayerA, new Vector2(40f, 1001.02f), 1f);
        slOvG.excludeLayers = 1 << LayerA;
        slOvG.layerOverridePriority = 0;
        slOvC.GetComponent<Collider2D>().includeLayers = 1 << LayerG;
        slOvC.GetComponent<Collider2D>().layerOverridePriority = 1;
        var slCbG = StaticBox("slCbG", LayerG, new Vector2(60f, 1000f), new Vector2(4f, 1f));
        var slCbC = DetailCircle("slCbC", LayerA, new Vector2(60f, 1001.02f), 1f);
        Rigidbody2D slStriker = null;

        for (int step = 0; step <= 90; step++)
        {
            if (step == 60)
            {
                Row("runtime/sleepBefore", "[" + (slOwnC.IsSleeping() ? 1 : 0) + "," + (slGndC.IsSleeping() ? 1 : 0)
                    + "," + (slOvC.IsSleeping() ? 1 : 0) + "," + (slCbC.IsSleeping() ? 1 : 0) + "]");
                slOwnC.GetComponent<Collider2D>().forceReceiveLayers = ~(1 << LayerG);
                slGndG.forceSendLayers = ~(1 << LayerA);
                slOvC.GetComponent<Collider2D>().layerOverridePriority = -1;
                slCbC.GetComponent<Collider2D>().callbackLayers = 0;
                Row("runtime/sleepAfterSet", "[" + (slOwnC.IsSleeping() ? 1 : 0) + "," + (slGndC.IsSleeping() ? 1 : 0)
                    + "," + (slOvC.IsSleeping() ? 1 : 0) + "," + (slCbC.IsSleeping() ? 1 : 0) + "]");
            }
            if (step == 70)
            {
                Row("runtime/sleepBeforeStrike", "[" + (slGndC.IsSleeping() ? 1 : 0) + "," + F(slGndC.position.y) + "," + F(slGndC.linearVelocity.y) + "]");
                slStriker = DetailCircle("slStriker", LayerB, new Vector2(18.95f, 1001.0f), 0f);
                slStriker.linearVelocity = new Vector2(2f, 0f);
            }
            if (step == 65 || step == 70 || step == 71 || step == 72 || step == 75 || step == 80 || step == 90)
            {
                Row("runtime/sleepOwnReceive." + step, "[" + DetailBody(slOwnC, false) + "," + (slOwnC.IsSleeping() ? 1 : 0)
                    + "," + (slOwnC.GetComponent<Collider2D>().IsTouching(slOwnG) ? 1 : 0) + "]");
                Row("runtime/sleepGroundSend." + step, "[" + DetailBody(slGndC, false) + "," + (slGndC.IsSleeping() ? 1 : 0)
                    + "," + (slGndC.GetComponent<Collider2D>().IsTouching(slGndG) ? 1 : 0) + "]");
                Row("runtime/overridePrioritySleepWake." + step, "[" + DetailBody(slOvC, false) + "," + (slOvC.IsSleeping() ? 1 : 0)
                    + "," + (slOvC.GetComponent<Collider2D>().IsTouching(slOvG) ? 1 : 0) + "]");
                Row("runtime/callbackSleepNoWake." + step, "[" + DetailBody(slCbC, false) + "," + (slCbC.IsSleeping() ? 1 : 0)
                    + "," + (slCbC.GetComponent<Collider2D>().IsTouching(slCbG) ? 1 : 0) + "]");
            }
            Physics2D.Simulate(0.02f);
        }

        DestroyImmediate(slOwnG.gameObject); DestroyImmediate(slOwnC.gameObject);
        DestroyImmediate(slGndG.gameObject); DestroyImmediate(slGndC.gameObject);
        DestroyImmediate(slOvG.gameObject); DestroyImmediate(slOvC.gameObject);
        DestroyImmediate(slCbG.gameObject); DestroyImmediate(slCbC.gameObject);
        if (slStriker != null) DestroyImmediate(slStriker.gameObject);
        DestroyImmediate(frictionMat);
        DestroyImmediate(slickMat);
    }
}

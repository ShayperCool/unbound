using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using UnityEditor;
using UnityEngine;

public sealed class ArticulationLayersCcdProbe : MonoBehaviour
{
    const float Dt = 0.02f;
    static string Output => Environment.GetEnvironmentVariable("ARTICULATION_LAYERS_CCD_OUT");
    static string F(float value) =>
        float.IsNaN(value) ? "\"NaN\"" :
        float.IsPositiveInfinity(value) ? "\"Infinity\"" :
        float.IsNegativeInfinity(value) ? "\"-Infinity\"" :
        value.ToString("R", CultureInfo.InvariantCulture);

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (!string.IsNullOrEmpty(Output))
            new GameObject(nameof(ArticulationLayersCcdProbe)).AddComponent<ArticulationLayersCcdProbe>();
    }

    static void Row(TextWriter file, string key, string value) =>
        file.WriteLine("{\"k\":\"" + key + "\",\"v\":" + value + "}");

    static string Vec3(Vector3 v) => "[" + F(v.x) + "," + F(v.y) + "," + F(v.z) + "]";

    sealed class ContactCounter : MonoBehaviour
    {
        public int Collisions;
        public int Triggers;
        void OnCollisionEnter(Collision c) => Collisions++;
        void OnTriggerEnter(Collider c) => Triggers++;
    }

    void Start()
    {
        Directory.CreateDirectory(Output);
        Physics.simulationMode = SimulationMode.Script;
        Physics.gravity = Vector3.zero;

        using (var file = new StreamWriter(Path.Combine(Output, "values.jsonl"), false))
        {
            // 1. Default values, getters/setters, inactive body, and Instantiate cloning
            var defGo = new GameObject("DefArt");
            defGo.SetActive(false);
            var defAb = defGo.AddComponent<ArticulationBody>();
            Row(file, "def/include", defAb.includeLayers.value.ToString(CultureInfo.InvariantCulture));
            Row(file, "def/exclude", defAb.excludeLayers.value.ToString(CultureInfo.InvariantCulture));
            Row(file, "def/ccd", ((int)defAb.collisionDetectionMode).ToString(CultureInfo.InvariantCulture));

            defAb.includeLayers = 1 << 9;
            defAb.excludeLayers = 1 << 10;
            defAb.collisionDetectionMode = CollisionDetectionMode.ContinuousDynamic;
            Row(file, "inact/include", defAb.includeLayers.value.ToString(CultureInfo.InvariantCulture));
            Row(file, "inact/exclude", defAb.excludeLayers.value.ToString(CultureInfo.InvariantCulture));
            Row(file, "inact/ccd", ((int)defAb.collisionDetectionMode).ToString(CultureInfo.InvariantCulture));

            var cloneGo = Instantiate(defGo);
            var cloneAb = cloneGo.GetComponent<ArticulationBody>();
            Row(file, "clone/include", cloneAb.includeLayers.value.ToString(CultureInfo.InvariantCulture));
            Row(file, "clone/exclude", cloneAb.excludeLayers.value.ToString(CultureInfo.InvariantCulture));
            Row(file, "clone/ccd", ((int)cloneAb.collisionDetectionMode).ToString(CultureInfo.InvariantCulture));
            DestroyImmediate(cloneGo);
            DestroyImmediate(defGo);

            // 2. Layer overrides on ArticulationBody: excludeLayers suppresses contact; includeLayers restores contact
            // Layer 8 vs Layer 9: disable matrix collision between 8 and 9; keep 8 vs 8 enabled
            bool saved89 = Physics.GetIgnoreLayerCollision(8, 9);
            bool saved88 = Physics.GetIgnoreLayerCollision(8, 8);
            Physics.IgnoreLayerCollision(8, 9, true);
            Physics.IgnoreLayerCollision(8, 8, false);
            try
            {
                // (a) Default collision (layer 8 vs layer 8): moving articulation hits static wall
                Row(file, "layer/base-hit", RunLayerCase(8, 8, 0, 0, 0, 0, 0, 0, false, false));

                // (b) ArticulationBody.excludeLayers excludes layer 8 -> passes through static wall
                Row(file, "layer/art-exclude-blocks", RunLayerCase(8, 8, 0, 1 << 8, 0, 0, 0, 0, false, false));

                // (c) ArticulationBody.includeLayers includes layer 9 (matrix ignores 8 vs 9) -> hits static wall on layer 9
                Row(file, "layer/art-include-enables", RunLayerCase(8, 9, 1 << 9, 0, 0, 0, 0, 0, false, false));

                // (d) Exclude wins over include when both set on ArticulationBody (8 vs 9: include 9 & exclude 9 -> no hit)
                Row(file, "layer/art-exclude-wins", RunLayerCase(8, 9, 1 << 9, 1 << 9, 0, 0, 0, 0, false, false));

                // (e) Compound child collider inherits parent ArticulationBody's excludeLayers / includeLayers
                Row(file, "layer/child-collider-exclude", RunLayerCase(8, 8, 0, 1 << 8, 0, 0, 0, 0, true, false));
                Row(file, "layer/child-collider-include", RunLayerCase(8, 9, 1 << 9, 0, 0, 0, 0, 0, true, false));

                // (f) Combined Collider + ArticulationBody include/exclude: collider includes 9, articulation excludes 9 -> exclude wins
                Row(file, "layer/collider-inc-art-exc", RunLayerCase(8, 9, 0, 1 << 9, 1 << 9, 0, 0, 0, false, false));

                // (g) Layer override priority: art (priority 1, include 9) vs wall (priority 2, exclude 8) -> higher priority wall wins (no hit);
                //     art (priority 3, include 9) vs wall (priority 2, exclude 8) -> higher priority art wins (hit)
                Row(file, "layer/priority-wall-wins", RunLayerCase(8, 9, 1 << 9, 0, 0, 0, 1, 2, false, false, wallExclude: 1 << 8));
                Row(file, "layer/priority-art-wins", RunLayerCase(8, 9, 1 << 9, 0, 0, 0, 3, 2, false, false, wallExclude: 1 << 8));

                // (h) Live refilter: start excluded (passes partway), then clear excludeLayers before contact -> hits!
                Row(file, "layer/live-refilter-clear-exclude", RunLayerCase(8, 8, 0, 1 << 8, 0, 0, 0, 0, false, true));

                // (i) Trigger interaction respects ArticulationBody.excludeLayers / includeLayers
                Row(file, "layer/trigger-excluded", RunTriggerCase(8, 8, 0, 1 << 8));
                Row(file, "layer/trigger-included", RunTriggerCase(8, 9, 1 << 9, 0));

                // (j) Articulation-vs-Articulation layer override
                Row(file, "layer/art-vs-art-excluded", RunArtVsArtLayerCase(8, 8, 0, 1 << 8));
                Row(file, "layer/art-vs-art-included", RunArtVsArtLayerCase(8, 9, 1 << 9, 0));
            }
            finally
            {
                Physics.IgnoreLayerCollision(8, 9, saved89);
                Physics.IgnoreLayerCollision(8, 8, saved88);
            }

            // 3. CollisionDetectionMode on ArticulationBody: fast sphere (radius 0.15, v = 60 m/s -> 1.2 m/step) vs thin wall (thickness 0.05)
            // Discrete tunnels through the thin static wall; Continuous, ContinuousDynamic, and ContinuousSpeculative stop/hit!
            Row(file, "ccd/static-discrete", RunCcdStaticCase(CollisionDetectionMode.Discrete, liveSwitch: false));
            Row(file, "ccd/static-continuous", RunCcdStaticCase(CollisionDetectionMode.Continuous, liveSwitch: false));
            Row(file, "ccd/static-continuous-dynamic", RunCcdStaticCase(CollisionDetectionMode.ContinuousDynamic, liveSwitch: false));
            Row(file, "ccd/static-speculative", RunCcdStaticCase(CollisionDetectionMode.ContinuousSpeculative, liveSwitch: false));
            Row(file, "ccd/static-live-to-continuous", RunCcdStaticCase(CollisionDetectionMode.Discrete, liveSwitch: true));

            // Dynamic thin wall (Discrete Rigidbody): Discrete & Continuous tunnel; ContinuousDynamic & ContinuousSpeculative hit!
            Row(file, "ccd/dynamic-discrete", RunCcdDynamicWallCase(CollisionDetectionMode.Discrete));
            Row(file, "ccd/dynamic-continuous", RunCcdDynamicWallCase(CollisionDetectionMode.Continuous));
            Row(file, "ccd/dynamic-continuous-dynamic", RunCcdDynamicWallCase(CollisionDetectionMode.ContinuousDynamic));
            Row(file, "ccd/dynamic-speculative", RunCcdDynamicWallCase(CollisionDetectionMode.ContinuousSpeculative));

            // Child link in a prismatic articulation with CCD vs thin static wall
            Row(file, "ccd/child-prismatic-discrete", RunCcdChildLinkCase(CollisionDetectionMode.Discrete, rootSpeculativeThenDiscrete: false));
            Row(file, "ccd/child-prismatic-continuous", RunCcdChildLinkCase(CollisionDetectionMode.Continuous, rootSpeculativeThenDiscrete: false));
            Row(file, "ccd/child-prismatic-speculative", RunCcdChildLinkCase(CollisionDetectionMode.ContinuousSpeculative, rootSpeculativeThenDiscrete: false));
            Row(file, "ccd/child-speculative-after-root-discrete", RunCcdChildLinkCase(CollisionDetectionMode.ContinuousSpeculative, rootSpeculativeThenDiscrete: true));

            Row(file, "complete", "true");
        }
        EditorApplication.Exit(0);
    }

    static string RunLayerCase(int artLayer, int wallLayer, int artInc, int artExc,
        int colInc, int colExc, int artPrio, int wallPrio, bool childCollider, bool liveClearExclude, int wallExclude = 0)
    {
        var wallGo = new GameObject("LayerWall");
        wallGo.layer = wallLayer;
        wallGo.transform.position = new Vector3(1.5f, 0f, 0f);
        var wallCol = wallGo.AddComponent<BoxCollider>();
        wallCol.size = new Vector3(0.5f, 4f, 4f);
        wallCol.excludeLayers = wallExclude;
        wallCol.layerOverridePriority = wallPrio;

        var artGo = new GameObject("LayerArt");
        artGo.layer = artLayer;
        artGo.transform.position = new Vector3(0f, 0f, 0f);
        BoxCollider artCol;
        if (childCollider)
        {
            var cGo = new GameObject("ChildCol");
            cGo.layer = artLayer;
            cGo.transform.SetParent(artGo.transform, false);
            artCol = cGo.AddComponent<BoxCollider>();
        }
        else
        {
            artCol = artGo.AddComponent<BoxCollider>();
        }
        artCol.size = Vector3.one;
        artCol.includeLayers = colInc;
        artCol.excludeLayers = colExc;
        artCol.layerOverridePriority = artPrio;

        var ab = artGo.AddComponent<ArticulationBody>();
        ab.useGravity = false;
        ab.linearDamping = 0f;
        ab.angularDamping = 0f;
        ab.includeLayers = artInc;
        ab.excludeLayers = artExc;
        var counter = artGo.AddComponent<ContactCounter>();

        ab.linearVelocity = new Vector3(5f, 0f, 0f);
        for (int i = 0; i < 20; i++)
        {
            if (liveClearExclude && i == 2)
                ab.excludeLayers = 0;
            Physics.Simulate(Dt);
        }

        string result = "[" + counter.Collisions.ToString(CultureInfo.InvariantCulture) + "," +
            (artGo.transform.position.x < 1.3f ? "1" : "0") + "," + F(artGo.transform.position.x) + "]";
        DestroyImmediate(artGo);
        DestroyImmediate(wallGo);
        return result;
    }

    static string RunTriggerCase(int artLayer, int trigLayer, int artInc, int artExc)
    {
        var trigGo = new GameObject("LayerTrig");
        trigGo.layer = trigLayer;
        trigGo.transform.position = new Vector3(1.5f, 0f, 0f);
        var trigCol = trigGo.AddComponent<BoxCollider>();
        trigCol.size = new Vector3(0.5f, 4f, 4f);
        trigCol.isTrigger = true;

        var artGo = new GameObject("LayerTrigArt");
        artGo.layer = artLayer;
        artGo.transform.position = Vector3.zero;
        artGo.AddComponent<BoxCollider>().size = Vector3.one;
        var ab = artGo.AddComponent<ArticulationBody>();
        ab.useGravity = false;
        ab.linearDamping = 0f;
        ab.includeLayers = artInc;
        ab.excludeLayers = artExc;
        var counter = artGo.AddComponent<ContactCounter>();

        ab.linearVelocity = new Vector3(5f, 0f, 0f);
        for (int i = 0; i < 20; i++)
            Physics.Simulate(Dt);

        string result = counter.Triggers.ToString(CultureInfo.InvariantCulture);
        DestroyImmediate(artGo);
        DestroyImmediate(trigGo);
        return result;
    }

    static string RunArtVsArtLayerCase(int layerA, int layerB, int incA, int excA)
    {
        var bGo = new GameObject("ArtB");
        bGo.layer = layerB;
        bGo.transform.position = new Vector3(1.5f, 0f, 0f);
        bGo.AddComponent<BoxCollider>().size = new Vector3(0.5f, 4f, 4f);
        var abB = bGo.AddComponent<ArticulationBody>();
        abB.immovable = true;
        abB.useGravity = false;

        var aGo = new GameObject("ArtA");
        aGo.layer = layerA;
        aGo.transform.position = Vector3.zero;
        aGo.AddComponent<BoxCollider>().size = Vector3.one;
        var abA = aGo.AddComponent<ArticulationBody>();
        abA.useGravity = false;
        abA.linearDamping = 0f;
        abA.includeLayers = incA;
        abA.excludeLayers = excA;
        var counter = aGo.AddComponent<ContactCounter>();

        abA.linearVelocity = new Vector3(5f, 0f, 0f);
        for (int i = 0; i < 20; i++)
            Physics.Simulate(Dt);

        string result = "[" + counter.Collisions.ToString(CultureInfo.InvariantCulture) + "," +
            (aGo.transform.position.x < 1.3f ? "1" : "0") + "]";
        DestroyImmediate(aGo);
        DestroyImmediate(bGo);
        return result;
    }

    static string RunCcdStaticCase(CollisionDetectionMode mode, bool liveSwitch)
    {
        var wallGo = new GameObject("CcdStaticWall");
        wallGo.transform.position = new Vector3(0f, 20f, 0f);
        wallGo.AddComponent<BoxCollider>().size = new Vector3(0.05f, 10f, 10f);

        var ballGo = new GameObject("CcdArtBall");
        ballGo.transform.position = new Vector3(-0.6f, 20f, 0f);
        ballGo.AddComponent<SphereCollider>().radius = 0.15f;
        var ab = ballGo.AddComponent<ArticulationBody>();
        ab.useGravity = false;
        ab.linearDamping = 0f;
        ab.angularDamping = 0f;
        ab.maxLinearVelocity = 200f;
        ab.collisionDetectionMode = mode;
        var counter = ballGo.AddComponent<ContactCounter>();

        Physics.Simulate(Dt);
        if (liveSwitch)
            ab.collisionDetectionMode = CollisionDetectionMode.Continuous;
        ab.linearVelocity = new Vector3(60f, 0f, 0f);
        for (int i = 0; i < 3; i++)
            Physics.Simulate(Dt);

        string result = "[" + counter.Collisions.ToString(CultureInfo.InvariantCulture) + "," +
            (ballGo.transform.position.x < 0f ? "1" : "0") + "]";
        DestroyImmediate(ballGo);
        DestroyImmediate(wallGo);
        return result;
    }

    static string RunCcdDynamicWallCase(CollisionDetectionMode mode)
    {
        var wallGo = new GameObject("CcdDynWall");
        wallGo.transform.position = new Vector3(0f, 30f, 0f);
        wallGo.AddComponent<BoxCollider>().size = new Vector3(0.05f, 10f, 10f);
        var wallRb = wallGo.AddComponent<Rigidbody>();
        wallRb.useGravity = false;
        wallRb.mass = 1000f;
        wallRb.collisionDetectionMode = CollisionDetectionMode.Discrete;

        var ballGo = new GameObject("CcdDynArtBall");
        ballGo.transform.position = new Vector3(-0.6f, 30f, 0f);
        ballGo.AddComponent<SphereCollider>().radius = 0.15f;
        var ab = ballGo.AddComponent<ArticulationBody>();
        ab.useGravity = false;
        ab.linearDamping = 0f;
        ab.angularDamping = 0f;
        ab.maxLinearVelocity = 200f;
        ab.collisionDetectionMode = mode;
        var counter = ballGo.AddComponent<ContactCounter>();

        Physics.Simulate(Dt);
        ab.linearVelocity = new Vector3(60f, 0f, 0f);
        for (int i = 0; i < 3; i++)
            Physics.Simulate(Dt);

        string result = "[" + counter.Collisions.ToString(CultureInfo.InvariantCulture) + "," +
            (ballGo.transform.position.x < 0f ? "1" : "0") + "]";
        DestroyImmediate(ballGo);
        DestroyImmediate(wallGo);
        return result;
    }

    static string RunCcdChildLinkCase(CollisionDetectionMode mode, bool rootSpeculativeThenDiscrete)
    {
        var wallGo = new GameObject("CcdChildWall");
        wallGo.transform.position = new Vector3(0f, 40f, 0f);
        wallGo.AddComponent<BoxCollider>().size = new Vector3(0.05f, 10f, 10f);

        var rootGo = new GameObject("CcdChildRoot");
        rootGo.transform.position = new Vector3(-2f, 40f, 0f);
        var root = rootGo.AddComponent<ArticulationBody>();
        root.immovable = true;
        root.useGravity = false;
        if (rootSpeculativeThenDiscrete)
            root.collisionDetectionMode = CollisionDetectionMode.ContinuousSpeculative;

        var childGo = new GameObject("CcdChildSlider");
        childGo.transform.SetParent(rootGo.transform, false);
        childGo.transform.localPosition = new Vector3(1.4f, 0f, 0f);
        childGo.AddComponent<SphereCollider>().radius = 0.15f;
        var child = childGo.AddComponent<ArticulationBody>();
        child.jointType = ArticulationJointType.PrismaticJoint;
        child.anchorRotation = Quaternion.identity;
        child.linearLockX = ArticulationDofLock.FreeMotion;
        child.linearLockY = ArticulationDofLock.LockedMotion;
        child.linearLockZ = ArticulationDofLock.LockedMotion;
        child.useGravity = false;
        child.linearDamping = 0f;
        child.angularDamping = 0f;
        child.jointFriction = 0f;
        child.maxLinearVelocity = 200f;
        child.maxJointVelocity = 200f;
        child.collisionDetectionMode = mode;
        var counter = childGo.AddComponent<ContactCounter>();

        Physics.Simulate(Dt);
        if (rootSpeculativeThenDiscrete)
            root.collisionDetectionMode = CollisionDetectionMode.Discrete;
        child.jointVelocity = new ArticulationReducedSpace(60f);
        for (int i = 0; i < 3; i++)
            Physics.Simulate(Dt);

        string result = "[" + counter.Collisions.ToString(CultureInfo.InvariantCulture) + "," +
            (childGo.transform.position.x < 0f ? "1" : "0") + "]";
        DestroyImmediate(rootGo);
        DestroyImmediate(wallGo);
        return result;
    }
}

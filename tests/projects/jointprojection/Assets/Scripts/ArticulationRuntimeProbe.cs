using System;
using System.Globalization;
using System.IO;
using UnityEditor;
using UnityEngine;
using UnityEngine.SceneManagement;

public sealed class ArticulationRuntimeProbe : MonoBehaviour
{
    const float Dt = 0.02f;
    static string Output => Environment.GetEnvironmentVariable("ARTICULATION_RUNTIME_OUT");
    static string F(float value) => value.ToString("R", CultureInfo.InvariantCulture);
    static string B(bool value) => value ? "true" : "false";

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (!string.IsNullOrEmpty(Output))
            new GameObject(nameof(ArticulationRuntimeProbe)).AddComponent<ArticulationRuntimeProbe>();
    }

    static void Row(TextWriter file, string key, string value) =>
        file.WriteLine("{\"k\":\"" + key + "\",\"v\":" + value + "}");

    static BoxCollider Box(string name, Vector3 position, Transform parent = null)
    {
        var go = new GameObject(name);
        go.transform.SetParent(parent, false);
        go.transform.localPosition = position;
        return go.AddComponent<BoxCollider>();
    }

    static ArticulationBody Body(string name, Vector3 position, Transform parent = null) =>
        Box(name, position, parent).gameObject.AddComponent<ArticulationBody>();

    static void Step(int count)
    {
        for (int i = 0; i < count; i++) Physics.Simulate(Dt);
    }

    static void BaseAndAnchors(TextWriter file)
    {
        var falling = Body("LiveRoot", new Vector3(150, 40, 0));
        falling.linearDamping = 0;
        Step(10);
        float y = falling.transform.position.y;
        falling.immovable = true;
        Step(3);
        Row(file, "base/pinned", $"[{B(falling.immovable)},{F(falling.transform.position.y - y)}]");
        falling.immovable = false;
        Step(1);
        Row(file, "base/released", $"[{B(falling.immovable)},{F(falling.transform.position.y - y)}]");

        var root = Body("ScaledRoot", new Vector3(160, 40, 0));
        root.transform.localScale = Vector3.one * 2;
        root.immovable = true;
        var child = Body("ScaledFixed", Vector3.right, root.transform);
        child.matchAnchors = false;
        child.parentAnchorPosition = Vector3.right * 3;
        Step(2);
        Row(file, "anchor/explicit-in-solver", F(child.transform.position.x - root.transform.position.x));
        child.parentAnchorPosition = Vector3.right * 2;
        Step(2);
        Row(file, "anchor/changed-in-solver", $"[{F(child.parentAnchorPosition.x)},{F(child.transform.position.x - root.transform.position.x)}]");
    }

    static void MixedOwnershipAndMesh(TextWriter file)
    {
        var owner = Body("ArticulationOwner", new Vector3(177, 40, 0));
        var near = Box("NearRigidBody", Vector3.right * 2, owner.transform).gameObject.AddComponent<Rigidbody>();
        near.isKinematic = true;
        var collider = Box("ColliderUnderRigidBody", Vector3.right * 2, near.transform);
        for (int i = 0; i < 3; i++)
        {
            collider.enabled = i != 1;
            Row(file, "mixed/rigid-" + i, $"[{B(collider.attachedRigidbody == near)},{B(collider.attachedArticulationBody == owner)}]");
        }

        var outer = Box("OuterRigidBody", new Vector3(186, 40, 0)).gameObject.AddComponent<Rigidbody>();
        outer.isKinematic = true;
        var inner = Body("NearArticulation", Vector3.right * 2, outer.transform);
        inner.immovable = true;
        collider = Box("ColliderUnderArticulation", Vector3.right * 2, inner.transform);
        for (int i = 0; i < 3; i++)
        {
            collider.enabled = i != 1;
            Row(file, "mixed/articulation-" + i, $"[{B(collider.attachedRigidbody == outer)},{B(collider.attachedArticulationBody == inner)}]");
        }

        var ordinary = Box("PlainRigidBody", new Vector3(194, 40, 0)).gameObject.AddComponent<Rigidbody>();
        var plainShape = Box("PlainCollider", Vector3.right * 2, ordinary.transform);
        plainShape.enabled = false;
        Row(file, "ownership/plain-disabled", B(plainShape.attachedRigidbody == ordinary));
        plainShape.enabled = true;
        plainShape.gameObject.SetActive(false);
        Row(file, "ownership/plain-inactive", B(plainShape.attachedRigidbody == ordinary));
        collider.gameObject.SetActive(false);
        Row(file, "ownership/mixed-inactive", $"[{B(collider.attachedRigidbody == outer)},{B(collider.attachedArticulationBody == inner)}]");

        for (int i = 0; i < 2; i++)
        {
            var mesh = GameObject.CreatePrimitive(PrimitiveType.Cube);
            DestroyImmediate(mesh.GetComponent<BoxCollider>());
            mesh.transform.position = new Vector3(200 + i * 5, 40, 0);
            var shape = mesh.AddComponent<MeshCollider>();
            shape.sharedMesh = mesh.GetComponent<MeshFilter>().sharedMesh;
            var articulation = mesh.AddComponent<ArticulationBody>();
            articulation.mass = 3;
            articulation.immovable = i == 1;
            Physics.SyncTransforms();
            bool hit = Physics.Raycast(mesh.transform.position + Vector3.up * 2, Vector3.down, out var result, 3);
            Row(file, "mesh/nonconvex-" + i, $"[{B(hit && result.collider == shape)},{B(shape.attachedArticulationBody == articulation)},{F(articulation.mass)}]");
        }
    }

    static void MovingSettings(TextWriter file)
    {
        Physics.gravity = Vector3.zero;
        var masses = new ArticulationBody[2];
        Vector3[] start = { new Vector3(220, 40, 0), new Vector3(220, 40, 8) };
        for (int i = 0; i < masses.Length; i++)
        {
            masses[i] = Body("Mass" + i, start[i]);
            masses[i].linearDamping = 0;
        }
        Step(2);
        masses[1].mass = 3;
        for (int i = 0; i < masses.Length; i++)
        {
            var dart = Box("MassDart" + i, start[i] + Vector3.left * 2).gameObject.AddComponent<Rigidbody>();
            dart.linearDamping = 0;
            dart.linearVelocity = Vector3.right * 5;
        }
        Step(24);
        float light = masses[0].transform.position.x - start[0].x, heavy = masses[1].transform.position.x - start[1].x;
        Row(file, "mass/impact", $"[{B(light > .01f)},{B(heavy > .01f)},{B(heavy < light - .05f)}]");

        Physics.gravity = new Vector3(8, -9.81f, 0);
        var slides = new ArticulationBody[2];
        for (int i = 0; i < slides.Length; i++)
        {
            var baseBody = Body("FrictionRoot" + i, new Vector3(242, 40, i * 8));
            baseBody.immovable = true;
            var slide = slides[i] = Body("FrictionSlider" + i, Vector3.up * 3, baseBody.transform);
            slide.anchorRotation = Quaternion.identity;
            slide.jointType = ArticulationJointType.PrismaticJoint;
            slide.jointFriction = 0;
        }
        Step(10);
        float x0 = slides[0].transform.position.x, x1 = slides[1].transform.position.x;
        slides[1].jointFriction = 20;
        Step(8);
        float smooth = slides[0].transform.position.x - x0, rough = slides[1].transform.position.x - x1;
        Row(file, "friction/slide", $"[{B(smooth > .02f)},{B(rough < smooth - .01f)},{F(smooth)},{F(rough)}]");
    }

    static void Iterations(TextWriter file)
    {
        Physics.gravity = new Vector3(0, -9.81f, 0);
        var simulations = new PhysicsScene[3];
        var roots = new ArticulationBody[3];
        var links = new ArticulationBody[3];
        for (int i = 0; i < simulations.Length; i++)
        {
            var scene = SceneManager.CreateScene("ArticulationSolver" + i, new CreateSceneParameters(LocalPhysicsMode.Physics3D));
            var floor = Box("Floor" + i, Vector3.down * .5f);
            floor.size = new Vector3(20, 1, 20);
            SceneManager.MoveGameObjectToScene(floor.gameObject, scene);
            var root = roots[i] = Body("SolverRoot" + i, Vector3.up * 2.25f);
            root.transform.rotation = Quaternion.Euler(0, 0, 13);
            links[i] = Body("SolverLeft" + i, Vector3.left * 1.2f, root.transform);
            Body("SolverRight" + i, Vector3.right * 1.2f + Vector3.down * .23f, root.transform);
            Body("SolverTop" + i, Vector3.up * 1.2f, root.transform).mass = 7;
            root.solverIterations = 1;
            SceneManager.MoveGameObjectToScene(root.gameObject, scene);
            simulations[i] = scene.GetPhysicsScene();
            for (int step = 0; step < 8; step++) simulations[i].Simulate(Dt);
        }
        links[1].solverIterations = 32;
        roots[2].solverIterations = 32;
        for (int i = 0; i < simulations.Length; i++)
            for (int step = 0; step < 32; step++) simulations[i].Simulate(Dt);
        var low = roots[0].transform.position;
        var highChild = roots[1].transform.position;
        var highRoot = roots[2].transform.position;
        Row(file, "iterations/live-contact", $"[{B((highChild - low).sqrMagnitude > 1e-6f)},{B((highChild - highRoot).sqrMagnitude < 1e-8f)}]");
    }

    void Start()
    {
        Directory.CreateDirectory(Output);
        using (var file = File.CreateText(Path.Combine(Output, "values.jsonl")))
        {
            Physics.simulationMode = SimulationMode.Script;
            BaseAndAnchors(file);
            MixedOwnershipAndMesh(file);
            MovingSettings(file);
            Iterations(file);
            Row(file, "complete", "true");
        }
        EditorApplication.Exit(0);
    }
}

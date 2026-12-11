using System;
using System.Globalization;
using System.IO;
using UnityEditor;
using UnityEngine;
using UnityEngine.Animations;
using UnityEngine.Playables;

// Verifies version-1 constraint active deserialization (m_IsContraintActive), Animator +
// ParentConstraint and direct Animator-driven kinematic/collider-only pushes against awake and
// sleeping dynamic Rigidbodies, and default-options TriangleMesh cooking without warnings.
public class ConstraintPushProbe : MonoBehaviour
{
    [RuntimeInitializeOnLoadMethod]
    static void Install() => new GameObject("ConstraintPushProbe").AddComponent<ConstraintPushProbe>();

    [Serializable]
    class Row { public string key; public string value; }

    class CollisionTracker : MonoBehaviour
    {
        public bool collided;
        public string hitName = "";

        void OnCollisionEnter(Collision collision)
        {
            if (collision.gameObject.name == "Floor") return;
            collided = true;
            if (string.IsNullOrEmpty(hitName)) hitName = collision.gameObject.name;
        }
    }

    class PushCase
    {
        public string name;
        public Transform head;
        public Rigidbody ball;
        public CollisionTracker tracker;
        public float headStartX;
        public float ballStartX;
        public float peakSpeed;
        public bool sleepAtStart;
        public PlayableGraph graph;
    }

    StreamWriter output;
    PushCase[] cases;
    int steps;
    int warningOrErrorLogs;
    const int SleepStep = 2;
    const int MeasureStep = 90;

    void Put(string key, object value) =>
        output.WriteLine(JsonUtility.ToJson(new Row { key = key, value = Convert.ToString(value, CultureInfo.InvariantCulture) }));

    void OnLog(string condition, string stackTrace, LogType type)
    {
        if (type == LogType.Warning || type == LogType.Error || type == LogType.Assert || type == LogType.Exception)
            warningOrErrorLogs++;
    }

    void Start()
    {
        string path = Environment.GetEnvironmentVariable("CONSTRAINT_PUSH_OUT");
        if (string.IsNullOrEmpty(path)) return;
        Application.logMessageReceived += OnLog;
        output = new StreamWriter(path);
        try
        {
            RecordConstraintState();
            RecordMeshCooking();
            BuildPushCases();
        }
        catch (Exception ex)
        {
            Debug.LogException(ex);
            Finish(1);
        }
    }

    void Finish(int code)
    {
        Application.logMessageReceived -= OnLog;
        if (cases != null)
        {
            foreach (var c in cases)
                if (c.graph.IsValid()) c.graph.Destroy();
        }
        output?.Dispose();
        output = null;
        EditorApplication.Exit(code);
    }

    void RecordConstraintState()
    {
        var entries = new (string name, Type type)[]
        {
            ("LegacyParentOn", typeof(ParentConstraint)),
            ("LegacyParentOff", typeof(ParentConstraint)),
            ("V2ParentOffWithLegacyOn", typeof(ParentConstraint)),
            ("V2ParentOn", typeof(ParentConstraint)),
            ("LegacyPositionOn", typeof(PositionConstraint)),
            ("LegacyPositionOff", typeof(PositionConstraint)),
            ("LegacyRotationOn", typeof(RotationConstraint)),
            ("LegacyScaleOn", typeof(ScaleConstraint)),
            ("LegacyAimOn", typeof(AimConstraint)),
            ("LegacyLookAtOn", typeof(LookAtConstraint)),
        };

        foreach (var (name, type) in entries)
        {
            var go = GameObject.Find(name);
            var c = (IConstraint)go.GetComponent(type);
            Put("state." + name + ".active", c.constraintActive);
        }

        foreach (var name in new[] { "LegacyParentOn", "LegacyParentOff" })
        {
            var copy = Instantiate(GameObject.Find(name));
            var c = copy.GetComponent<ParentConstraint>();
            Put("state." + name + ".clone.active", c.constraintActive);
            Destroy(copy);
        }
    }

    void RecordMeshCooking()
    {
        var mesh = new Mesh();
        // Two triangles sharing colocated duplicated vertices to exercise welding with default options.
        mesh.vertices = new[]
        {
            new Vector3(-2f, 0f, -2f), new Vector3(2f, 0f, -2f), new Vector3(2f, 0f, 2f),
            new Vector3(-2f, 0f, -2f), new Vector3(2f, 0f, 2f), new Vector3(-2f, 0f, 2f),
        };
        mesh.triangles = new[] { 0, 2, 1, 3, 5, 4 };
        mesh.RecalculateNormals();
        mesh.RecalculateBounds();

        var go = new GameObject("CookedMesh");
        go.transform.position = new Vector3(0f, -50f, 0f);
        var mc = go.AddComponent<MeshCollider>();
        mc.sharedMesh = mesh;
        Physics.SyncTransforms();

        bool hit = Physics.Raycast(new Vector3(0f, -48f, 0f), Vector3.down, out var info, 5f);
        Put("mesh.cook.hit", hit && info.collider == mc);
        Put("mesh.cook.logs", warningOrErrorLogs);
    }

    static AnimationClip ExtensionScaleClip()
    {
        var clip = new AnimationClip();
        // Hold still briefly (so sleeping-ball cases settle), then extend rapidly along +X.
        var sx = new AnimationCurve(
            new Keyframe(0.0f, 0.4f),
            new Keyframe(0.15f, 0.4f),
            new Keyframe(0.55f, 1.4f),
            new Keyframe(2.0f, 1.4f));
        clip.SetCurve("Extension", typeof(Transform), "localScale.x", sx);
        clip.SetCurve("Extension", typeof(Transform), "localScale.y", AnimationCurve.Constant(0f, 2f, 1f));
        clip.SetCurve("Extension", typeof(Transform), "localScale.z", AnimationCurve.Constant(0f, 2f, 1f));
        return clip;
    }

    static AnimationClip DirectPositionClip()
    {
        var clip = new AnimationClip();
        var px = new AnimationCurve(
            new Keyframe(0.0f, 0.5f),
            new Keyframe(0.15f, 0.5f),
            new Keyframe(0.55f, 1.5f),
            new Keyframe(2.0f, 1.5f));
        clip.SetCurve("", typeof(Transform), "localPosition.x", px);
        clip.SetCurve("", typeof(Transform), "localPosition.y", AnimationCurve.Constant(0f, 2f, 0.5f));
        clip.SetCurve("", typeof(Transform), "localPosition.z", AnimationCurve.Constant(0f, 2f, 0f));
        return clip;
    }

    static PlayableGraph AttachAnimator(GameObject target, AnimationClip clip, AnimatorUpdateMode mode, bool animatePhysics, bool enabled)
    {
        var animator = target.AddComponent<Animator>();
        animator.updateMode = mode;
        animator.animatePhysics = animatePhysics;
        animator.enabled = enabled;
        var graph = PlayableGraph.Create(target.name);
        graph.SetTimeUpdateMode(DirectorUpdateMode.GameTime);
        var output = AnimationPlayableOutput.Create(graph, "out", animator);
        output.SetSourcePlayable(AnimationClipPlayable.Create(graph, clip));
        graph.Play();
        return graph;
    }

    static (Rigidbody ball, CollisionTracker tracker) MakeBallAndFloor(string prefix, float z)
    {
        var floor = new GameObject("Floor");
        floor.transform.position = new Vector3(4f, -0.5f, z);
        floor.AddComponent<BoxCollider>().size = new Vector3(20f, 1f, 4f);

        var ballGo = new GameObject(prefix + ".Ball");
        ballGo.transform.position = new Vector3(1.3f, 0.5f, z);
        ballGo.AddComponent<SphereCollider>().radius = 0.5f;
        var rb = ballGo.AddComponent<Rigidbody>();
        rb.mass = 1f;
        var tracker = ballGo.AddComponent<CollisionTracker>();
        return (rb, tracker);
    }

    PushCase MakePlungerCase(string name, GameObject template, float z, AnimatorUpdateMode mode, bool animatorEnabled, bool sleepAtStart)
    {
        var rig = Instantiate(template, new Vector3(0f, 0f, z), Quaternion.identity);
        rig.name = name;
        var head = rig.transform.Find("Head");
        var graph = AttachAnimator(rig, ExtensionScaleClip(), mode, animatePhysics: false, enabled: animatorEnabled);
        var (ball, tracker) = MakeBallAndFloor(name, z);
        return new PushCase
        {
            name = name,
            head = head,
            ball = ball,
            tracker = tracker,
            headStartX = head.position.x,
            ballStartX = ball.position.x,
            sleepAtStart = sleepAtStart,
            graph = graph,
        };
    }

    PushCase MakeDirectCase(string name, float z, bool withKinematicBody, AnimatorUpdateMode mode, bool animatePhysics, bool animatorEnabled)
    {
        var holder = new GameObject(name + ".Holder");
        holder.transform.position = new Vector3(0f, 0f, z);
        var headGo = new GameObject("Head");
        headGo.transform.SetParent(holder.transform, false);
        headGo.transform.localPosition = new Vector3(0.5f, 0.5f, 0f);
        headGo.AddComponent<BoxCollider>().size = new Vector3(0.4f, 1f, 1f);
        if (withKinematicBody)
        {
            var body = headGo.AddComponent<Rigidbody>();
            body.isKinematic = true;
            body.useGravity = false;
        }
        var graph = AttachAnimator(headGo, DirectPositionClip(), mode, animatePhysics, animatorEnabled);
        var (ball, tracker) = MakeBallAndFloor(name, z);
        return new PushCase
        {
            name = name,
            head = headGo.transform,
            ball = ball,
            tracker = tracker,
            headStartX = headGo.transform.position.x,
            ballStartX = ball.position.x,
            sleepAtStart = true,
            graph = graph,
        };
    }

    void BuildPushCases()
    {
        var activeTemplate = GameObject.Find("PlungerActiveTemplate");
        var inactiveTemplate = GameObject.Find("PlungerInactiveTemplate");

        cases = new[]
        {
            MakePlungerCase("plunger.legacyActive", activeTemplate, 20f, AnimatorUpdateMode.UnscaledTime, animatorEnabled: true, sleepAtStart: false),
            MakePlungerCase("plunger.legacyActive.sleeping", activeTemplate, 30f, AnimatorUpdateMode.UnscaledTime, animatorEnabled: true, sleepAtStart: true),
            MakePlungerCase("plunger.legacyInactive", inactiveTemplate, 40f, AnimatorUpdateMode.UnscaledTime, animatorEnabled: true, sleepAtStart: false),
            MakePlungerCase("plunger.animatorDisabled", activeTemplate, 50f, AnimatorUpdateMode.UnscaledTime, animatorEnabled: false, sleepAtStart: false),
            MakeDirectCase("direct.kinematic.normal", 60f, withKinematicBody: true, AnimatorUpdateMode.Normal, animatePhysics: false, animatorEnabled: true),
            MakeDirectCase("direct.kinematic.fixed", 70f, withKinematicBody: true, AnimatorUpdateMode.Fixed, animatePhysics: true, animatorEnabled: true),
            MakeDirectCase("direct.colliderOnly.normal", 80f, withKinematicBody: false, AnimatorUpdateMode.Normal, animatePhysics: false, animatorEnabled: true),
            MakeDirectCase("direct.colliderOnly.fixed", 90f, withKinematicBody: false, AnimatorUpdateMode.Fixed, animatePhysics: true, animatorEnabled: true),
            MakeDirectCase("direct.colliderOnly.disabled", 100f, withKinematicBody: false, AnimatorUpdateMode.Normal, animatePhysics: false, animatorEnabled: false),
        };

        activeTemplate.SetActive(false);
        inactiveTemplate.SetActive(false);
    }

    void FixedUpdate()
    {
        if (cases == null) return;
        steps++;
        if (steps == SleepStep)
        {
            foreach (var c in cases)
                if (c.sleepAtStart) c.ball.Sleep();
        }
        foreach (var c in cases)
        {
            float vx = c.ball.linearVelocity.x;
            if (vx > c.peakSpeed) c.peakSpeed = vx;
        }
        if (steps != MeasureStep) return;

        try
        {
            foreach (var c in cases)
            {
                float headTravel = c.head.position.x - c.headStartX;
                float ballTravel = c.ball.position.x - c.ballStartX;
                Put(c.name + ".headMoved", headTravel > 0.5f);
                Put(c.name + ".collided", c.tracker.collided);
                Put(c.name + ".ballPushed", ballTravel > 0.5f && c.peakSpeed > 0.5f);
            }
            Put("complete", 1);
            Finish(0);
        }
        catch (Exception ex)
        {
            Debug.LogException(ex);
            Finish(1);
        }
    }
}

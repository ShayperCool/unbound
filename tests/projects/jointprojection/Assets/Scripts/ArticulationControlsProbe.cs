using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using Unity.Collections;
using UnityEditor;
using UnityEngine;
using Object = UnityEngine.Object;

public sealed class ArticulationControlsProbe : MonoBehaviour
{
    const float StepTime = 0.02f;
    static string Output => Environment.GetEnvironmentVariable("ARTICULATION_CONTROLS_OUT");

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (!string.IsNullOrEmpty(Output))
            new GameObject(nameof(ArticulationControlsProbe)).AddComponent<ArticulationControlsProbe>();
    }

    static BoxCollider Box(string name, Vector3 position, Transform parent = null, bool active = true)
    {
        var go = new GameObject(name);
        go.SetActive(active);
        go.transform.SetParent(parent, false);
        go.transform.localPosition = position;
        return go.AddComponent<BoxCollider>();
    }

    static ArticulationBody Body(string name, Vector3 position, Transform parent = null, bool active = true) =>
        Box(name, position, parent, active).gameObject.AddComponent<ArticulationBody>();

    static void Step(int count = 1)
    {
        for (int i = 0; i < count; i++) Physics.Simulate(StepTime);
    }

    static string F(float value) => value.ToString("R", CultureInfo.InvariantCulture);
    static string B(bool value) => value ? "true" : "false";
    static string Text(string text) => "\"" + text.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\r", "\\r").Replace("\n", "\\n") + "\"";
    static void Row(TextWriter file, string key, string value) =>
        file.WriteLine("{\"k\":\"" + key + "\",\"v\":" + value + "}");

    static void InactiveAnchor(TextWriter file)
    {
        Physics.gravity = Vector3.zero;
        var root = Body("InactiveAnchorBase", new Vector3(20, 0, 0));
        root.immovable = true;
        var child = Body("InactiveAnchorLink", Vector3.right * 2, root.transform, active: false);
        child.anchorPosition = Vector3.right;
        Row(file, "inactive/edited-anchor", F(child.parentAnchorPosition.x));
        child.transform.localPosition = Vector3.right * 4;
        child.gameObject.SetActive(true);
        Step();
        Row(file, "inactive/first-step", $"[{F(child.parentAnchorPosition.x)},{F(child.transform.localPosition.x)}]");
        child.linearDamping = 1;
        Step();
        Row(file, "inactive/after-damping", $"[{F(child.parentAnchorPosition.x)},{F(child.transform.localPosition.x)}]");
    }

    static void DisplacedMatch(TextWriter file)
    {
        var root = Body("DisplacedMatchBase", new Vector3(40, 0, 0));
        root.immovable = true;
        var child = Body("DisplacedSlider", Vector3.up * 3, root.transform);
        child.matchAnchors = false;
        child.anchorRotation = Quaternion.identity;
        child.parentAnchorRotation = Quaternion.identity;
        child.parentAnchorPosition = Vector3.up * 3;
        child.jointType = ArticulationJointType.PrismaticJoint;
        child.jointFriction = 0;
        child.linearDamping = 0;
        Physics.gravity = Vector3.right * 8;
        Step(16);
        float initial = child.transform.localPosition.x;
        Row(file, "match/displaced", F(initial));
        child.matchAnchors = true;
        Physics.gravity = Vector3.zero;
        Row(file, "match/parent-before-solve", F(child.parentAnchorPosition.x));
        Step();
        Row(file, "match/first-step", F(child.transform.localPosition.x));
        Step();
        Row(file, "match/second-step", F(child.transform.localPosition.x));

        var hingeBase = Body("DisplacedHingeBase", new Vector3(50, 0, 0));
        hingeBase.immovable = true;
        var hinge = Body("DisplacedHinge", Vector3.up * 3, hingeBase.transform);
        hinge.matchAnchors = false;
        hinge.anchorRotation = Quaternion.identity;
        hinge.parentAnchorRotation = Quaternion.identity;
        hinge.anchorPosition = Vector3.down;
        hinge.parentAnchorPosition = Vector3.up * 2;
        hinge.jointType = ArticulationJointType.RevoluteJoint;
        hinge.jointFriction = 0;
        hinge.angularDamping = 0;
        Physics.gravity = Vector3.forward * 8;
        Step(12);
        float angle = Vector3.Dot(hinge.transform.up, Vector3.forward);
        hinge.matchAnchors = true;
        Physics.gravity = Vector3.zero;
        Step();
        float next = Vector3.Dot(hinge.transform.up, Vector3.forward);
        Row(file, "match/rotated-hinge", $"[{B(Mathf.Abs(angle) > .05f)},{B(Mathf.Abs(next - angle) > .15f)}]");
    }

    static void RetiredContact(TextWriter file)
    {
        Physics.gravity = Vector3.down * 9.81f;
        var floor = Box("ExitFloor", new Vector3(60, 0, 0));
        var link = Body("ExitLink", new Vector3(60, 1.25f, 0));
        var live = link.GetComponent<BoxCollider>();
        live.providesContacts = true;
        int floorId = floor.GetInstanceID(), linkId = live.GetInstanceID();
        int touching = 0, exits = 0, exitPoints = 0;
        bool retired = false;
        Physics.ContactEvent += Observe;
        try
        {
            Step(32);
            retired = true;
            link.enabled = false;
            Step(3);
        }
        finally { Physics.ContactEvent -= Observe; }
        Row(file, "retired/contact", B(touching != 0));
        Row(file, "retired/exit", $"[{exits},{exitPoints}]");

        void Observe(PhysicsScene _, NativeArray<ContactPairHeader>.ReadOnly headers)
        {
            foreach (var header in headers)
                for (int i = 0; i < header.pairCount; i++)
                {
                    var pair = header.GetContactPair(i);
                    int a = pair.colliderInstanceID, b = pair.otherColliderInstanceID;
                    bool samePair = (a == floorId && b == linkId) || (a == linkId && b == floorId);
                    bool missingLink = (a == floorId && b == 0) || (a == 0 && b == floorId);
                    if (!retired && samePair && pair.contactCount > 0) touching++;
                    if (retired && (samePair || missingLink) && pair.isCollisionExit)
                    {
                        exits++;
                        exitPoints += pair.contactCount;
                    }
                }
        }
    }

    sealed class MeshLog : ILogHandler
    {
        readonly ILogHandler m_Previous = Debug.unityLogger.logHandler;
        internal readonly List<string> Messages = new List<string>();
        public void LogException(Exception exception, Object context) => m_Previous.LogException(exception, context);

        public void LogFormat(LogType type, Object context, string format, params object[] args)
        {
            Note(string.Format(CultureInfo.InvariantCulture, format, args), "", type);
            m_Previous.LogFormat(type, context, format, args);
        }

        internal void Note(string message, string _, LogType type)
        {
            if (type == LogType.Error && message.Contains("Mesh") && message.Contains("ControlMesh") && !Messages.Contains(message))
                Messages.Add(message);
        }

        internal void Restore() => Debug.unityLogger.logHandler = m_Previous;
    }

    static void MeshRejection(TextWriter file)
    {
        var articulation = Body("MeshArticulation", new Vector3(80, 0, 0));
        articulation.immovable = true;
        var rigid = Box("MeshRigidBody", new Vector3(90, 0, 0)).gameObject.AddComponent<Rigidbody>();
        rigid.useGravity = false;
        var mesh = GameObject.CreatePrimitive(PrimitiveType.Cube);
        mesh.name = "ControlMesh";
        mesh.SetActive(false);
        DestroyImmediate(mesh.GetComponent<BoxCollider>());
        mesh.transform.SetParent(articulation.transform, false);
        mesh.transform.localPosition = Vector3.up * 3;
        var collider = mesh.AddComponent<MeshCollider>();
        collider.sharedMesh = mesh.GetComponent<MeshFilter>().sharedMesh;

        var log = new MeshLog();
        Debug.unityLogger.logHandler = log;
        Application.logMessageReceived += log.Note;
        try
        {
            mesh.SetActive(true);
            Physics.SyncTransforms();
            Step();
            Row(file, "mesh/articulation-message", Text(string.Join("\n", log.Messages)));
            log.Messages.Clear();
            mesh.transform.SetParent(rigid.transform, false);
            collider.enabled = false;
            collider.enabled = true;
            Physics.SyncTransforms();
            Step();
            Row(file, "mesh/rigid-message", Text(string.Join("\n", log.Messages)));
        }
        finally
        {
            Application.logMessageReceived -= log.Note;
            log.Restore();
        }
    }

    static void AnchorLifecycle(TextWriter file)
    {
        Physics.gravity = Vector3.zero;

        var activeRoot = Body("LifeActiveRoot", new Vector3(110, 0, 0));
        activeRoot.immovable = true;
        var activeChild = Body("LifeActiveChild", Vector3.right * 2, activeRoot.transform);
        Row(file, "lifecycle/add-active-before", F(activeChild.parentAnchorPosition.x));
        Step();
        Row(file, "lifecycle/add-active-after", $"[{F(activeChild.parentAnchorPosition.x)},{F(activeChild.transform.localPosition.x)}]");

        var inactRoot = Body("LifeInactRoot", new Vector3(120, 0, 0));
        inactRoot.immovable = true;
        var inactChild = Body("LifeInactChild", Vector3.right * 2, inactRoot.transform, active: false);
        inactChild.transform.localPosition = Vector3.right * 4;
        inactChild.gameObject.SetActive(true);
        Row(file, "lifecycle/inactive-unedited-before", F(inactChild.parentAnchorPosition.x));
        Step();
        Row(file, "lifecycle/inactive-unedited-after", $"[{F(inactChild.parentAnchorPosition.x)},{F(inactChild.transform.localPosition.x)}]");

        var editRoot = Body("LifeEditRoot", new Vector3(130, 0, 0));
        editRoot.immovable = true;
        var editChild = Body("LifeEditChild", Vector3.right * 2, editRoot.transform, active: false);
        editChild.anchorPosition = Vector3.right;
        editChild.transform.localPosition = Vector3.right * 4;
        editChild.gameObject.SetActive(true);
        Row(file, "lifecycle/inactive-edited-before", F(editChild.parentAnchorPosition.x));

        var reenRoot = Body("LifeReenRoot", new Vector3(140, 0, 0));
        reenRoot.immovable = true;
        var reenChild = Body("LifeReenChild", Vector3.right * 2, reenRoot.transform);
        Step();
        reenChild.enabled = false;
        reenChild.transform.localPosition = Vector3.right * 6;
        reenChild.enabled = true;
        Row(file, "lifecycle/reenable-child-before", F(reenChild.parentAnchorPosition.x));
        Step();
        Row(file, "lifecycle/reenable-child-after", $"[{F(reenChild.parentAnchorPosition.x)},{F(reenChild.transform.localPosition.x)}]");

        var repRootA = Body("LifeRepRootA", new Vector3(150, 0, 0));
        repRootA.immovable = true;
        var repRootB = Body("LifeRepRootB", new Vector3(160, 0, 0));
        repRootB.immovable = true;
        var repChild = Body("LifeRepChild", Vector3.right * 2, repRootA.transform);
        Step();
        repChild.transform.SetParent(repRootB.transform, true);
        Row(file, "lifecycle/reparent-before", F(repChild.parentAnchorPosition.x));
        Step();
        Row(file, "lifecycle/reparent-after", $"[{F(repChild.parentAnchorPosition.x)},{F(repChild.transform.localPosition.x)}]");

        var parRoot = Body("LifeParRoot", new Vector3(170, 0, 0));
        parRoot.immovable = true;
        var parChild = Body("LifeParChild", Vector3.right * 2, parRoot.transform);
        Step();
        parRoot.enabled = false;
        parChild.transform.localPosition = Vector3.right * 8;
        parRoot.enabled = true;
        Row(file, "lifecycle/reenable-parent-before", F(parChild.parentAnchorPosition.x));
        Step();
        Row(file, "lifecycle/reenable-parent-after", $"[{F(parChild.parentAnchorPosition.x)},{F(parChild.transform.localPosition.x)}]");

        var midTop = Body("LifeMidTop", new Vector3(180, 0, 0));
        midTop.immovable = true;
        var midLink = Body("LifeMidLink", Vector3.right * 3, midTop.transform);
        var midLeaf = Body("LifeMidLeaf", Vector3.right * 3, midLink.transform);
        Step();
        midLink.enabled = false;
        Row(file, "lifecycle/disable-middle-before", F(midLeaf.parentAnchorPosition.x));
        Step();
        Row(file, "lifecycle/disable-middle-after", $"[{F(midLeaf.parentAnchorPosition.x)},{F(midLeaf.transform.position.x - midTop.transform.position.x)}]");

        var sameRoot = Body("LifeSameRoot", new Vector3(190, 0, 0));
        sameRoot.immovable = true;
        var holder = new GameObject("LifeSameHolder").transform;
        holder.SetParent(sameRoot.transform, false);
        var slider = Body("LifeSameSlider", Vector3.up * 3, sameRoot.transform);
        slider.anchorRotation = Quaternion.identity;
        slider.jointType = ArticulationJointType.PrismaticJoint;
        slider.jointFriction = 0;
        slider.linearDamping = 0;
        Physics.gravity = Vector3.right * 8;
        Step(16);
        Physics.gravity = Vector3.zero;
        slider.transform.SetParent(holder, true);
        Row(file, "lifecycle/reparent-same-parent-before", F(slider.parentAnchorPosition.x));
        Step();
        Row(file, "lifecycle/reparent-same-parent-after", $"[{F(slider.parentAnchorPosition.x)},{F(slider.transform.position.x - sameRoot.transform.position.x)}]");
    }

    void Start()
    {
        Directory.CreateDirectory(Output);
        using (var file = File.CreateText(Path.Combine(Output, "values.jsonl")))
        {
            Physics.simulationMode = SimulationMode.Script;
            InactiveAnchor(file);
            DisplacedMatch(file);
            RetiredContact(file);
            MeshRejection(file);
            AnchorLifecycle(file);
            Row(file, "complete", "true");
        }
        EditorApplication.Exit(0);
    }
}

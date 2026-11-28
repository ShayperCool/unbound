using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using Unity.Collections;
using UnityEditor;
using UnityEngine;
using UnityEngine.SceneManagement;

public sealed class ArticulationOwnershipProbe : MonoBehaviour
{
    static string Output => Environment.GetEnvironmentVariable("ARTICULATION_OWNERSHIP_OUT");
    static string F(float value) => value.ToString("R", CultureInfo.InvariantCulture);
    static string V(Vector3 value) => $"[{F(value.x)},{F(value.y)},{F(value.z)}]";
    static string B(bool value) => value ? "true" : "false";

    ArticulationBody m_ExpectedOwner;
    Collider m_ExpectedCollider;
    int m_Enters, m_Stays, m_Exits, m_Hits;
    bool m_Body, m_Articulation, m_Collider, m_NoRigid, m_Approaching;
    Vector3 m_Velocity;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (!string.IsNullOrEmpty(Output))
            new GameObject(nameof(ArticulationOwnershipProbe)).AddComponent<ArticulationOwnershipProbe>();
    }

    static void Row(TextWriter file, string key, string value) =>
        file.WriteLine("{\"k\":\"" + key + "\",\"v\":" + value + "}");

    void OnTriggerEnter(Collider other) { if (other == m_ExpectedCollider) m_Enters++; }
    void OnTriggerStay(Collider other) { if (other == m_ExpectedCollider) m_Stays++; }
    void OnTriggerExit(Collider other) { if (other == m_ExpectedCollider) m_Exits++; }

    void OnCollisionEnter(Collision collision)
    {
        if (collision.collider != m_ExpectedCollider) return;
        m_Hits++;
        m_Body = collision.body == m_ExpectedOwner;
        m_Articulation = collision.articulationBody == m_ExpectedOwner;
        m_Collider = collision.gameObject == m_ExpectedCollider.gameObject;
        m_NoRigid = collision.rigidbody == null;
        m_Velocity = collision.relativeVelocity;
        m_Approaching = m_Velocity.sqrMagnitude > 0.01f;
    }

    static BoxCollider Box(string name, Vector3 position, Transform parent = null)
    {
        var go = new GameObject(name);
        go.transform.SetParent(parent, false);
        go.transform.localPosition = position;
        return go.AddComponent<BoxCollider>();
    }

    static ArticulationBody Link(string name, Transform parent, Vector3 position)
    {
        return Box(name, position, parent).gameObject.AddComponent<ArticulationBody>();
    }

    static void Hit(TextWriter file, string label, PhysicsScene space, BoxCollider box, ArticulationBody body)
    {
        bool hit = space.Raycast(box.transform.position + Vector3.up * 4, Vector3.down,
            out var result, 5, Physics.DefaultRaycastLayers, QueryTriggerInteraction.Ignore);
        Row(file, label, $"[{B(hit)},{B(result.collider == box)},{B(result.articulationBody == body)},{B(box.attachedArticulationBody == body)}]");
    }

    void Start()
    {
        if (gameObject.name != nameof(ArticulationOwnershipProbe)) return;
        Directory.CreateDirectory(Output);
        using (var file = File.CreateText(Path.Combine(Output, "values.jsonl")))
        {
            Physics.simulationMode = SimulationMode.Script;
            var activeScene = SceneManager.GetActiveScene();
            var defaultWorld = activeScene.GetPhysicsScene();
            var local = SceneManager.CreateScene("ArticulationLocal", new CreateSceneParameters(LocalPhysicsMode.Physics3D));
            var localWorld = local.GetPhysicsScene();

            var template = new GameObject("CompoundTemplate");
            template.SetActive(false);
            template.transform.position = new Vector3(40, 5, 0);
            var root = template.AddComponent<ArticulationBody>();
            root.immovable = true;
            var box = Box("CompoundChild", Vector3.right, template.transform);
            template.SetActive(true);
            Physics.SyncTransforms();
            Hit(file, "activation", defaultWorld, box, root);
            var clone = Instantiate(template, new Vector3(52, 5, 0), Quaternion.identity);
            var cloneBox = clone.GetComponentInChildren<BoxCollider>();
            var cloneOwner = clone.GetComponent<ArticulationBody>();
            Physics.SyncTransforms();
            Hit(file, "clone", defaultWorld, cloneBox, cloneOwner);
            SceneManager.MoveGameObjectToScene(clone, local);
            Physics.SyncTransforms();
            Hit(file, "migration/default-after-leave", defaultWorld, cloneBox, cloneOwner);
            Hit(file, "migration/local", localWorld, cloneBox, cloneOwner);
            SceneManager.MoveGameObjectToScene(clone, activeScene);
            Physics.SyncTransforms();
            Hit(file, "migration/local-after-leave", localWorld, cloneBox, cloneOwner);
            Hit(file, "migration/default", defaultWorld, cloneBox, cloneOwner);

            var falling = Box("OrdinaryBody", box.transform.position + Vector3.up * 3f);
            var rigid = falling.gameObject.AddComponent<Rigidbody>();
            rigid.linearVelocity = Vector3.down * 4f;
            var watcher = falling.gameObject.AddComponent<ArticulationOwnershipProbe>();
            watcher.m_ExpectedOwner = root;
            watcher.m_ExpectedCollider = box;
            var artWatcher = root.gameObject.AddComponent<ArticulationOwnershipProbe>();
            artWatcher.m_ExpectedCollider = falling;
            var childWatcher = box.gameObject.AddComponent<ArticulationOwnershipProbe>();
            childWatcher.m_ExpectedCollider = falling;
            var fallingArt = Link("FreeArticulation", null, new Vector3(63, 8, 0));
            var sensor = Box("StaticSensor", new Vector3(63, 5, 0));
            sensor.isTrigger = true;
            var sensorWatcher = sensor.gameObject.AddComponent<ArticulationOwnershipProbe>();
            sensorWatcher.m_ExpectedCollider = fallingArt.GetComponent<BoxCollider>();
            var landing = Box("StaticLanding", new Vector3(63, 2, 0));
            var landingWatcher = landing.gameObject.AddComponent<ArticulationOwnershipProbe>();
            landingWatcher.m_ExpectedOwner = fallingArt;
            landingWatcher.m_ExpectedCollider = sensorWatcher.m_ExpectedCollider;
            var fallWatcher = fallingArt.gameObject.AddComponent<ArticulationOwnershipProbe>();
            fallWatcher.m_ExpectedCollider = landing;
            var fallingShape = sensorWatcher.m_ExpectedCollider;
            fallingShape.hasModifiableContacts = true;
            int fallingId = fallingShape.GetInstanceID(), floorId = landing.GetInstanceID();
            int articulationId = fallingArt.GetInstanceID();
            bool publicContacts = false, modifiedContacts = false;
            Physics.ContactEvent += OnContact;
            Physics.ContactModifyEvent += OnModify;
            try
            {
                for (int i = 0; i < 65; i++) Physics.Simulate(0.02f);
            }
            finally
            {
                Physics.ContactEvent -= OnContact;
                Physics.ContactModifyEvent -= OnModify;
            }

            void OnContact(PhysicsScene _, NativeArray<ContactPairHeader>.ReadOnly headers)
            {
                foreach (var header in headers)
                    for (int i = 0; i < header.pairCount; i++)
                    {
                        var pair = header.GetContactPair(i);
                        publicContacts |= Owners(pair.colliderInstanceID, pair.otherColliderInstanceID,
                            header.bodyInstanceID, header.otherBodyInstanceID);
                    }
            }

            void OnModify(PhysicsScene _, NativeArray<ModifiableContactPair> pairs)
            {
                foreach (var pair in pairs)
                    modifiedContacts |= Owners(pair.colliderInstanceID, pair.otherColliderInstanceID,
                        pair.bodyInstanceID, pair.otherBodyInstanceID);
            }

            bool Owners(int left, int right, int leftBody, int rightBody)
            {
                if (left == floorId && right == fallingId)
                    return leftBody == 0 && rightBody == articulationId;
                return left == fallingId && right == floorId && leftBody == articulationId && rightBody == 0;
            }
            Row(file, "collision/body", $"[{watcher.m_Hits},{B(watcher.m_Body)},{B(watcher.m_Articulation)},{B(watcher.m_Collider)},{B(watcher.m_NoRigid)},{B(watcher.m_Approaching)}]");
            Row(file, "collision/receiver", $"[{artWatcher.m_Hits},{childWatcher.m_Hits}]");
            Row(file, "trigger/static", $"[{sensorWatcher.m_Enters},{B(sensorWatcher.m_Stays > 0)},{sensorWatcher.m_Exits}]");
            Row(file, "collision/falling-articulation", $"[{landingWatcher.m_Hits},{B(landingWatcher.m_Body)},{B(landingWatcher.m_Approaching)}]");
            Row(file, "collision/signed-relative-velocity", $"[{V(landingWatcher.m_Velocity)},{V(fallWatcher.m_Velocity)}]");
            Row(file, "collision/public-owners", $"[{B(publicContacts)},{B(modifiedContacts)}]");

            var scaled = Link("Scaled", null, new Vector3(76, 12, 0));
            scaled.transform.localScale = Vector3.one * 2;
            scaled.immovable = true;
            var fixedChild = Link("ScaledChild", scaled.transform, Vector3.right);
            var indices = new List<int>();
            int result = scaled.GetDofStartIndices(indices);
            Row(file, "fixed/dof-count", result.ToString(CultureInfo.InvariantCulture));
            Row(file, "fixed/dof-offsets", "[" + string.Join(",", indices) + "]");
            fixedChild.matchAnchors = false;
            fixedChild.parentAnchorPosition = new Vector3(3, 4, 5);
            fixedChild.anchorPosition = Vector3.up * 0.25f;
            Row(file, "scaled/explicit", V(fixedChild.parentAnchorPosition));
            fixedChild.matchAnchors = true;
            Row(file, "scaled/automatic", V(fixedChild.parentAnchorPosition));
            var before = fixedChild.transform.position;
            Physics.SyncTransforms();
            Physics.Simulate(0.02f);
            Row(file, "scaled/step", V(fixedChild.transform.position - before));
            Row(file, "complete", "true");
        }
        EditorApplication.Exit(0);
    }
}

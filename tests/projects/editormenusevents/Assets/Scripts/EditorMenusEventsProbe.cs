using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using Unity.Collections;
using UnityEditor;
using UnityEditor.Networking.PlayerConnection;
using UnityEditor.VersionControl;
using UnityEngine;
using UnityEngine.Events;
using UnityEngine.Networking.PlayerConnection;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;
using VcAsset = UnityEditor.VersionControl.Asset;
using VcTask = UnityEditor.VersionControl.Task;

public class ProbeScriptableAsset : ScriptableObject
{
    public int value = 1;
}

public class EditorMenusEventsProbe : MonoBehaviour
{
    const string OutVar = "EDITORMENUSEVENTS_PROBE_OUT";
    const BindingFlags AnyStatic = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static;
    const BindingFlags AnyInstance = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance;

    static StreamWriter s_Writer;
    static readonly List<string> s_CapturedLogs = new List<string>();
    static bool s_CapturingLogs;

    static int s_StaticOverrideCalls;
    [MenuItem("GameObject/Audio/Audio Reverb Zone")]
    static void OverrideReverbZone() { s_StaticOverrideCalls++; }

    static bool s_OverrideEnabled = true;
    [MenuItem("GameObject/Audio/Audio Reverb Zone", true)]
    static bool ValidateOverrideReverbZone() => s_OverrideEnabled;

    class ConnectionReceiver : ScriptableObject
    {
        public readonly List<string> Events = new List<string>();
        public void OnMessage(MessageEventArgs args)
        {
            string payload = args.data == null ? "<null>" : BitConverter.ToString(args.data);
            Events.Add("msg:" + args.playerId + ":" + payload);
        }
        public void OnConnected(int id) => Events.Add("conn:" + id);
        public void OnDisconnected(int id) => Events.Add("disc:" + id);
    }

    static string JsonString(string s)
    {
        if (s == null) return "null";
        var sb = new StringBuilder(s.Length + 2);
        sb.Append('"');
        foreach (char c in s)
        {
            switch (c)
            {
                case '"': sb.Append("\\\""); break;
                case '\\': sb.Append("\\\\"); break;
                case '\n': sb.Append("\\n"); break;
                case '\r': sb.Append("\\r"); break;
                case '\t': sb.Append("\\t"); break;
                default:
                    if (c < 0x20) sb.AppendFormat(CultureInfo.InvariantCulture, "\\u{0:x4}", (int)c);
                    else sb.Append(c);
                    break;
            }
        }
        sb.Append('"');
        return sb.ToString();
    }

    static void Row(string key, object value)
    {
        string jsonVal = value switch
        {
            null => "null",
            bool b => b ? "true" : "false",
            int i => i.ToString(CultureInfo.InvariantCulture),
            float f => f.ToString("R", CultureInfo.InvariantCulture),
            double d => d.ToString("R", CultureInfo.InvariantCulture),
            string s => JsonString(s),
            _ => JsonString(value.ToString()),
        };
        s_Writer.WriteLine("{\"k\":" + JsonString(key) + ",\"v\":" + jsonVal + "}");
    }

    static string Catch(Func<object> fn)
    {
        try { var r = fn(); return r == null ? "<null>" : r.ToString(); }
        catch (TargetInvocationException tie)
        {
            var inner = tie.InnerException ?? tie;
            return "EX:" + inner.GetType().Name + ":" + inner.Message.Replace("\r", "");
        }
        catch (Exception ex)
        {
            return "EX:" + ex.GetType().Name + ":" + ex.Message.Replace("\r", "");
        }
    }

    static string Vec3(Vector3 v) =>
        string.Format(CultureInfo.InvariantCulture, "{0:0.###},{1:0.###},{2:0.###}",
            Mathf.Abs(v.x) < 1e-4f ? 0f : v.x,
            Mathf.Abs(v.y) < 1e-4f ? 0f : v.y,
            Mathf.Abs(v.z) < 1e-4f ? 0f : v.z);

    static void OnLog(string condition, string stackTrace, LogType type)
    {
        if (s_CapturingLogs)
            s_CapturedLogs.Add(type + ":" + condition.Replace("\r", ""));
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        string outDir = Environment.GetEnvironmentVariable(OutVar);
        if (string.IsNullOrEmpty(outDir)) return;
        Directory.CreateDirectory(outDir);
        s_Writer = new StreamWriter(Path.Combine(outDir, "values.jsonl"), false, new UTF8Encoding(false)) { AutoFlush = true };
        new GameObject("EditorMenusEventsProbe").AddComponent<EditorMenusEventsProbe>();
    }

    IEnumerator Start()
    {
        Application.logMessageReceived += OnLog;
        yield return null;
        try
        {
            RunMenuControls();
        }
        catch (Exception ex) { Row("fatal.menu", ex.GetType().Name + ":" + ex.Message); }

        var oceEnum = RunObjectChangeControls();
        while (true)
        {
            bool next;
            try { next = oceEnum.MoveNext(); }
            catch (Exception ex) { Row("fatal.oce", ex.GetType().Name + ":" + ex.Message); break; }
            if (!next) break;
            yield return oceEnum.Current;
        }

        try
        {
            RunConnectionControls();
            RunVersionControlControls();
        }
        catch (Exception ex) { Row("fatal.connVcs", ex.GetType().Name + ":" + ex.Message); }

        Application.logMessageReceived -= OnLog;
        Row("complete", true);
        s_Writer.Dispose();
        EditorApplication.Exit(0);
    }

    // ------------------------------------------------------------------ A. Built-in menus
    static void RunMenuControls()
    {
        var created = new List<GameObject>();
        var existsM = typeof(Menu).GetMethod("MenuItemExists", AnyStatic);
        var addItemM = typeof(Menu).GetMethod("AddMenuItem", AnyStatic);
        var removeItemM = typeof(Menu).GetMethod("RemoveMenuItem", AnyStatic);
        Func<string, bool> exists = p => (bool)existsM.Invoke(null, new object[] { p });

        // 1. Existence & enabled state of common built-in menus
        string[] checkPaths = {
            "GameObject/Create Empty",
            "GameObject/Create Empty Child",
            "GameObject/Create Empty Parent",
            "GameObject/3D Object/Cube",
            "GameObject/3D Object/Sphere",
            "GameObject/3D Object/Capsule",
            "GameObject/3D Object/Cylinder",
            "GameObject/3D Object/Plane",
            "GameObject/3D Object/Quad",
            "GameObject/Camera",
            "GameObject/Light/Directional Light",
            "GameObject/Light/Point Light",
            "GameObject/Light/Spot Light",
            "GameObject/Light/Area Light",
            "Edit/Select All",
            "Edit/Deselect All",
            "Edit/Duplicate",
            "Edit/Delete",
            "Edit/Undo",
            "Edit/Redo",
            "Edit/Play",
            "Edit/Pause",
            "Edit/Step",
            "Assets/Refresh",
            "File/Save",
            "File/Save Project",
            "Unknown/NoSuchBuiltIn",
        };
        Selection.objects = Array.Empty<Object>();
        Undo.ClearAll();
        foreach (var p in checkPaths)
            Row("menu.init." + p, exists(p) + ":" + Menu.GetEnabled(p));

        // 2. GameObject/Create Empty (+ sibling uniqueness + Undo group name)
        Selection.activeObject = null;
        Undo.IncrementCurrentGroup();
        bool rEmpty1 = EditorApplication.ExecuteMenuItem("GameObject/Create Empty");
        var go1 = Selection.activeGameObject;
        if (go1 != null) created.Add(go1);
        Row("menu.go.empty1", rEmpty1 + ":" + (go1 != null ? go1.name : "<null>")
            + ":" + (go1 != null && go1.transform.parent == null)
            + ":" + (go1 != null ? Vec3(go1.transform.position) : "none")
            + ":" + Undo.GetCurrentGroupName());

        Undo.IncrementCurrentGroup();
        bool rEmpty2 = EditorApplication.ExecuteMenuItem("GameObject/Create Empty");
        var go2 = Selection.activeGameObject;
        if (go2 != null) created.Add(go2);
        Row("menu.go.empty2", rEmpty2 + ":" + (go2 != null ? go2.name : "<null>")
            + ":" + Undo.GetCurrentGroupName());

        // 3. GameObject/Create Empty Child (with parent on layer 5, and with null selection)
        if (go1 != null)
        {
            go1.layer = 5;
            go1.transform.position = new Vector3(10, 20, 30);
            Selection.activeGameObject = go1;
        }
        bool rChild = EditorApplication.ExecuteMenuItem("GameObject/Create Empty Child");
        var child = Selection.activeGameObject;
        if (child != null) created.Add(child);
        Row("menu.go.emptyChild", rChild + ":" + (child != null ? child.name : "<null>")
            + ":" + (child != null && child.transform.parent == go1.transform)
            + ":" + (child != null ? child.layer.ToString(CultureInfo.InvariantCulture) : "none")
            + ":" + (child != null ? Vec3(child.transform.localPosition) : "none"));

        Selection.activeObject = null;
        bool rChildNoSel = EditorApplication.ExecuteMenuItem("GameObject/Create Empty Child");
        var childNoSel = Selection.activeGameObject;
        if (childNoSel != null) created.Add(childNoSel);
        Row("menu.go.emptyChildNoSel", rChildNoSel + ":" + (childNoSel != null ? childNoSel.name : "<null>")
            + ":" + (childNoSel != null && childNoSel.transform.parent == null));

        // 4. GameObject/Create Empty Parent (disabled when empty / mismatched parents, enabled when siblings)
        Selection.objects = Array.Empty<Object>();
        Row("menu.go.emptyParent.none", Menu.GetEnabled("GameObject/Create Empty Parent") + ":" + EditorApplication.ExecuteMenuItem("GameObject/Create Empty Parent"));
        if (go1 != null && child != null)
        {
            Selection.objects = new Object[] { go1, child };
            Row("menu.go.emptyParent.diffParent", Menu.GetEnabled("GameObject/Create Empty Parent") + ":" + EditorApplication.ExecuteMenuItem("GameObject/Create Empty Parent"));
        }
        var sibA = new GameObject("SibA");
        var sibB = new GameObject("SibB");
        created.Add(sibA);
        created.Add(sibB);
        Selection.objects = new Object[] { sibA, sibB };
        bool rEmptyParent = EditorApplication.ExecuteMenuItem("GameObject/Create Empty Parent");
        var newParent = Selection.activeGameObject;
        if (newParent != null) created.Add(newParent);
        Row("menu.go.emptyParent.siblings", rEmptyParent
            + ":" + (newParent != null && sibA.transform.parent == newParent.transform && sibB.transform.parent == newParent.transform));

        // 5. 3D Primitives
        Selection.activeObject = null;
        string[] prims = { "Cube", "Sphere", "Capsule", "Cylinder", "Plane", "Quad" };
        foreach (var p in prims)
        {
            bool ok = EditorApplication.ExecuteMenuItem("GameObject/3D Object/" + p);
            var go = Selection.activeGameObject;
            if (go != null) created.Add(go);
            var mf = go != null ? go.GetComponent<MeshFilter>() : null;
            var mr = go != null ? go.GetComponent<MeshRenderer>() : null;
            var col = go != null ? go.GetComponent<Collider>() : null;
            Row("menu.go.3d." + p, ok + ":" + (go != null ? go.name : "<null>")
                + ":" + (mf != null && mf.sharedMesh != null ? mf.sharedMesh.name : "<none>")
                + ":" + (mr != null && mr.sharedMaterial != null)
                + ":" + (col != null ? col.GetType().Name : "<none>"));
        }

        // 6. Camera
        Selection.activeObject = null;
        bool rCam = EditorApplication.ExecuteMenuItem("GameObject/Camera");
        var camGo = Selection.activeGameObject;
        if (camGo != null) created.Add(camGo);
        Row("menu.go.camera", rCam + ":" + (camGo != null ? camGo.name : "<null>")
            + ":" + (camGo != null && camGo.GetComponent<Camera>() != null)
            + ":" + (camGo != null && camGo.GetComponent<AudioListener>() != null));

        // 7. Lights
        string[] lights = { "Directional Light", "Point Light", "Spot Light", "Area Light" };
        foreach (var lName in lights)
        {
            Selection.activeObject = null;
            bool ok = EditorApplication.ExecuteMenuItem("GameObject/Light/" + lName);
            var lGo = Selection.activeGameObject;
            if (lGo != null) created.Add(lGo);
            var light = lGo != null ? lGo.GetComponent<Light>() : null;
            Row("menu.go.light." + lName, ok + ":" + (lGo != null ? lGo.name : "<null>")
                + ":" + (light != null ? light.type.ToString() : "<none>")
                + ":" + (light != null ? light.shadows.ToString() : "<none>")
                + ":" + (lGo != null ? Vec3(lGo.transform.localEulerAngles) : "none"));
        }

        // 8. Edit/Undo & Edit/Redo
        var undoTarget = new GameObject("MenuUndoTarget");
        created.Add(undoTarget);
        Undo.ClearAll();
        Row("menu.edit.undoEmpty", Menu.GetEnabled("Edit/Undo") + ":" + EditorApplication.ExecuteMenuItem("Edit/Undo")
            + ":" + Menu.GetEnabled("Edit/Redo") + ":" + EditorApplication.ExecuteMenuItem("Edit/Redo"));
        Undo.IncrementCurrentGroup();
        Undo.RecordObject(undoTarget.transform, "Move Target");
        undoTarget.transform.localPosition = new Vector3(7, 8, 9);
        Undo.FlushUndoRecordObjects();
        bool canUndo = Menu.GetEnabled("Edit/Undo");
        bool didUndo = EditorApplication.ExecuteMenuItem("Edit/Undo");
        string afterUndoPos = Vec3(undoTarget.transform.localPosition);
        bool canRedo = Menu.GetEnabled("Edit/Redo");
        bool didRedo = EditorApplication.ExecuteMenuItem("Edit/Redo");
        string afterRedoPos = Vec3(undoTarget.transform.localPosition);
        Row("menu.edit.undoRedo", canUndo + ":" + didUndo + ":" + afterUndoPos + ":" + canRedo + ":" + didRedo + ":" + afterRedoPos);

        // 9. Edit/Select All, Deselect All, Duplicate, Delete (in batch Play mode)
        Selection.activeGameObject = undoTarget;
        int countBeforeEdit = FindObjectsByType<GameObject>(FindObjectsSortMode.None).Length;
        bool rSelAll = EditorApplication.ExecuteMenuItem("Edit/Select All");
        int selAfterAll = Selection.objects.Length;
        bool rDeselAll = EditorApplication.ExecuteMenuItem("Edit/Deselect All");
        int selAfterDesel = Selection.objects.Length;
        Selection.activeGameObject = undoTarget;
        bool rDup = EditorApplication.ExecuteMenuItem("Edit/Duplicate");
        int countAfterDup = FindObjectsByType<GameObject>(FindObjectsSortMode.None).Length;
        bool rDel = EditorApplication.ExecuteMenuItem("Edit/Delete");
        bool targetAliveAfterDel = undoTarget != null;
        Row("menu.edit.keyWindowCmds",
            rSelAll + ":" + (selAfterAll > 1) + ":" +
            rDeselAll + ":" + selAfterDesel + ":" +
            rDup + ":" + (countAfterDup - countBeforeEdit) + ":" +
            rDel + ":" + targetAliveAfterDel);

        // 10. Edit/Pause & Edit/Step
        var pauseEvents = new List<PauseState>();
        Action<PauseState> onPause = s => pauseEvents.Add(s);
        EditorApplication.pauseStateChanged += onPause;
        try
        {
            bool pauseInitial = EditorApplication.isPaused;
            bool rPause1 = EditorApplication.ExecuteMenuItem("Edit/Pause");
            bool pauseAfter1 = EditorApplication.isPaused;
            bool rPause2 = EditorApplication.ExecuteMenuItem("Edit/Pause");
            bool pauseAfter2 = EditorApplication.isPaused;
            bool rStep = EditorApplication.ExecuteMenuItem("Edit/Step");
            bool pauseAfterStep = EditorApplication.isPaused;
            EditorApplication.isPaused = false;
            Row("menu.edit.pauseStep",
                pauseInitial + ":" + rPause1 + ":" + pauseAfter1 + ":" +
                rPause2 + ":" + pauseAfter2 + ":" +
                rStep + ":" + pauseAfterStep + ":" + string.Join(",", pauseEvents));
        }
        finally
        {
            EditorApplication.pauseStateChanged -= onPause;
            EditorApplication.isPaused = false;
        }

        // 11. Assets/Refresh, File/Save, File/Save Project
        int fileSavedHits = 0;
        var fileSavedField = typeof(EditorApplication).GetField("fileMenuSaved", AnyStatic);
        EditorApplication.CallbackFunction onFileSaved = () => fileSavedHits++;
        if (fileSavedField != null)
            fileSavedField.SetValue(null, Delegate.Combine((Delegate)fileSavedField.GetValue(null), onFileSaved));
        try
        {
            bool rRefresh = EditorApplication.ExecuteMenuItem("Assets/Refresh");
            bool rSave = EditorApplication.ExecuteMenuItem("File/Save");
            bool rSaveProj = EditorApplication.ExecuteMenuItem("File/Save Project");
            Row("menu.assetsFile", rRefresh + ":" + rSave + ":" + fileSavedHits + ":" + rSaveProj);
        }
        finally
        {
            if (fileSavedField != null)
                fileSavedField.SetValue(null, Delegate.Remove((Delegate)fileSavedField.GetValue(null), onFileSaved));
        }

        // 12. [MenuItem] override vs built-in precedence + dynamic AddMenuItem override
        s_StaticOverrideCalls = 0;
        s_OverrideEnabled = true;
        Selection.activeObject = null;
        int objsBeforeOverride = FindObjectsByType<GameObject>(FindObjectsSortMode.None).Length;
        bool rStaticOv1 = EditorApplication.ExecuteMenuItem("GameObject/Audio/Audio Reverb Zone");
        int objsAfterOverride = FindObjectsByType<GameObject>(FindObjectsSortMode.None).Length;
        s_OverrideEnabled = false;
        bool rStaticOvDisabled = EditorApplication.ExecuteMenuItem("GameObject/Audio/Audio Reverb Zone");
        s_OverrideEnabled = true;
        Row("menu.override.static", rStaticOv1 + ":" + s_StaticOverrideCalls + ":" + (objsAfterOverride - objsBeforeOverride) + ":" + rStaticOvDisabled);

        int dynOverrideCalls = 0;
        addItemM.Invoke(null, new object[] { "GameObject/3D Object/Quad", "", false, 10, (Action)(() => dynOverrideCalls++), null });
        int objsBeforeDyn = FindObjectsByType<GameObject>(FindObjectsSortMode.None).Length;
        bool rDynOv = EditorApplication.ExecuteMenuItem("GameObject/3D Object/Quad");
        int objsAfterDyn = FindObjectsByType<GameObject>(FindObjectsSortMode.None).Length;
        var dynSel = Selection.activeGameObject;
        if (dynSel != null && !created.Contains(dynSel)) created.Add(dynSel);
        Row("menu.override.dynamic", rDynOv + ":" + dynOverrideCalls + ":" + (objsAfterDyn - objsBeforeDyn));

        // 13. Unknown / empty / null
        Row("menu.invalid.unknown", EditorApplication.ExecuteMenuItem("NoSuchMenu/NoSuchItem"));
        Row("menu.invalid.empty", EditorApplication.ExecuteMenuItem(""));
        Row("menu.invalid.null", Catch(() => EditorApplication.ExecuteMenuItem(null)));

        // Cleanup created GameObjects
        Selection.objects = Array.Empty<Object>();
        foreach (var g in created)
            if (g != null) Object.DestroyImmediate(g);
    }

    // ------------------------------------------------------------------ B. ObjectChangeEvents
    static IEnumerator RunObjectChangeControls()
    {
        var recorded = new List<string>();
        ObjectChangeEventStream clonedStream = default;
        bool captureClone = false;

        ObjectChangeEvents.ObjectChangeEventsHandler handler = (ref ObjectChangeEventStream stream) =>
        {
            if (captureClone && !clonedStream.isCreated && stream.length > 0)
                clonedStream = stream.Clone(Allocator.Persistent);
            for (int i = 0; i < stream.length; i++)
            {
                var kind = stream.GetEventType(i);
                switch (kind)
                {
                    case ObjectChangeKind.ChangeScene:
                        stream.GetChangeSceneEvent(i, out var cs);
                        recorded.Add($"ChangeScene:{cs.scene.IsValid()}");
                        break;
                    case ObjectChangeKind.CreateGameObjectHierarchy:
                        stream.GetCreateGameObjectHierarchyEvent(i, out var cgo);
                        recorded.Add($"CreateGO:{cgo.instanceId != 0}:{cgo.scene.IsValid()}");
                        break;
                    case ObjectChangeKind.ChangeGameObjectStructureHierarchy:
                        stream.GetChangeGameObjectStructureHierarchyEvent(i, out var sh);
                        recorded.Add($"StructHier:{sh.instanceId != 0}:{sh.scene.IsValid()}");
                        break;
                    case ObjectChangeKind.ChangeGameObjectStructure:
                        stream.GetChangeGameObjectStructureEvent(i, out var st);
                        recorded.Add($"Struct:{st.instanceId != 0}:{st.scene.IsValid()}");
                        break;
                    case ObjectChangeKind.ChangeGameObjectParent:
                        stream.GetChangeGameObjectParentEvent(i, out var pa);
                        recorded.Add($"Parent:{pa.instanceId != 0}:{pa.previousParentInstanceId != 0}->{pa.newParentInstanceId != 0}:{pa.previousScene == pa.newScene}");
                        break;
                    case ObjectChangeKind.ChangeGameObjectOrComponentProperties:
                        stream.GetChangeGameObjectOrComponentPropertiesEvent(i, out var prop);
                        recorded.Add($"GoProp:{prop.instanceId != 0}:{prop.scene.IsValid()}");
                        break;
                    case ObjectChangeKind.DestroyGameObjectHierarchy:
                        stream.GetDestroyGameObjectHierarchyEvent(i, out var dgo);
                        recorded.Add($"DestroyGO:{dgo.instanceId != 0}:{dgo.parentInstanceId != 0}:{dgo.scene.IsValid()}");
                        break;
                    case ObjectChangeKind.CreateAssetObject:
                        stream.GetCreateAssetObjectEvent(i, out var ca);
                        recorded.Add($"CreateAsset:{ca.instanceId != 0}:{ca.guid != default}:{ca.scene.IsValid()}");
                        break;
                    case ObjectChangeKind.DestroyAssetObject:
                        stream.GetDestroyAssetObjectEvent(i, out var da);
                        recorded.Add($"DestroyAsset:{da.instanceId != 0}:{da.guid != default}:{da.scene.IsValid()}");
                        break;
                    case ObjectChangeKind.ChangeAssetObjectProperties:
                        stream.GetChangeAssetObjectPropertiesEvent(i, out var ap);
                        recorded.Add($"AssetProp:{ap.instanceId != 0}:{ap.guid != default}:{ap.scene.IsValid()}");
                        break;
                    case ObjectChangeKind.UpdatePrefabInstances:
                        stream.GetUpdatePrefabInstancesEvent(i, out var upi);
                        recorded.Add($"UpdatePrefab:{upi.scene.IsValid()}:{upi.instanceIds.Length}");
                        break;
                    case ObjectChangeKind.ChangeChildrenOrder:
                        stream.GetChangeChildrenOrderEvent(i, out var cco);
                        recorded.Add($"ChildOrder:{cco.instanceId != 0}:{cco.scene.IsValid()}");
                        break;
                    case ObjectChangeKind.ChangeRootOrder:
                        stream.GetChangeRootOrderEvent(i, out var cro);
                        recorded.Add($"RootOrder:{cro.instanceId != 0}:{cro.scene.IsValid()}");
                        break;
                    default:
                        recorded.Add("Other:" + kind);
                        break;
                }
            }
        };

        // Flush any pre-existing events before subscribing
        yield return null;
        ObjectChangeEvents.changesPublished += handler;
        try
        {
            // 1. Create GameObject + clone control
            recorded.Clear();
            captureClone = true;
            var rootA = new GameObject("OciRootA");
            var rootB = new GameObject("OciRootB");
            Undo.RegisterCreatedObjectUndo(rootA, "Create RootA");
            Undo.RegisterCreatedObjectUndo(rootB, "Create RootB");
            yield return null;
            captureClone = false;
            Row("oce.createGO", string.Join("|", recorded));
            bool cloneOk = clonedStream.isCreated && clonedStream.length == 2
                && clonedStream.GetEventType(0) == ObjectChangeKind.CreateGameObjectHierarchy;
            int cloneId0 = 0;
            if (cloneOk)
            {
                clonedStream.GetCreateGameObjectHierarchyEvent(0, out var c0);
                cloneId0 = c0.instanceId;
            }
            bool cloneMatchesId = cloneId0 == rootA.GetInstanceID();
            clonedStream.Dispose();
            Row("oce.clone", cloneOk + ":" + cloneMatchesId + ":" + clonedStream.isCreated);

            // 2. AddComponent & DestroyComponent
            recorded.Clear();
            var col = Undo.AddComponent<BoxCollider>(rootA);
            yield return null;
            Row("oce.addComp", string.Join("|", recorded));

            recorded.Clear();
            Undo.DestroyObjectImmediate(col);
            yield return null;
            Row("oce.destroyComp", string.Join("|", recorded));

            // 3. SetTransformParent (root->child, child->root)
            recorded.Clear();
            Undo.SetTransformParent(rootB.transform, rootA.transform, "Reparent");
            yield return null;
            Row("oce.reparentToChild", string.Join("|", recorded));

            // 4. Children order & Root order
            var child2 = new GameObject("OciChild2");
            child2.transform.SetParent(rootA.transform);
            recorded.Clear();
            Undo.SetSiblingIndex(child2.transform, 0, "ReorderChild");
            yield return null;
            Row("oce.childOrder", string.Join("|", recorded));

            recorded.Clear();
            Undo.SetTransformParent(rootB.transform, null, "Unparent");
            yield return null;
            Row("oce.reparentToRoot", string.Join("|", recorded));

            recorded.Clear();
            Undo.SetSiblingIndex(rootB.transform, 0, "ReorderRoot");
            yield return null;
            Row("oce.rootOrder", string.Join("|", recorded));

            // 5. MoveGameObjectToScene
            var extraScene = SceneManager.CreateScene("OciExtraScene");
            recorded.Clear();
            Undo.MoveGameObjectToScene(rootB, extraScene, "MoveScene");
            yield return null;
            Row("oce.moveScene", string.Join("|", recorded));

            // 6. RecordObject changed vs unchanged + Undo/Redo stream
            recorded.Clear();
            Undo.RecordObject(rootA.transform, "Unchanged");
            Undo.FlushUndoRecordObjects();
            yield return null;
            Row("oce.recordUnchanged", string.Join("|", recorded));

            Undo.IncrementCurrentGroup();
            recorded.Clear();
            Undo.RecordObject(rootA.transform, "Changed");
            rootA.transform.localPosition = new Vector3(1, 2, 3);
            Undo.FlushUndoRecordObjects();
            yield return null;
            Row("oce.recordChanged", string.Join("|", recorded));

            recorded.Clear();
            Undo.PerformUndo();
            yield return null;
            Row("oce.performUndo", string.Join("|", recorded));

            recorded.Clear();
            Undo.PerformRedo();
            yield return null;
            Row("oce.performRedo", string.Join("|", recorded));

            // 7. RegisterCompleteObjectUndo & RegisterFullObjectHierarchyUndo
            recorded.Clear();
            Undo.RegisterCompleteObjectUndo(rootA.transform, "Complete");
            yield return null;
            Row("oce.completeUndo", string.Join("|", recorded));

            recorded.Clear();
            Undo.RegisterFullObjectHierarchyUndo(rootA, "FullHier");
            yield return null;
            Row("oce.fullHierUndo", string.Join("|", recorded));

            // 8. ScriptableObject create/modify/destroy (runtime non-persistent)
            var runtimeSo = ScriptableObject.CreateInstance<ProbeScriptableAsset>();
            recorded.Clear();
            Undo.RegisterCreatedObjectUndo(runtimeSo, "Create Runtime SO");
            yield return null;
            Row("oce.createRuntimeSO", string.Join("|", recorded));

            recorded.Clear();
            Undo.RecordObject(runtimeSo, "Modify Runtime SO");
            runtimeSo.value = 42;
            Undo.FlushUndoRecordObjects();
            yield return null;
            Row("oce.modifyRuntimeSO", string.Join("|", recorded));

            recorded.Clear();
            Undo.DestroyObjectImmediate(runtimeSo);
            yield return null;
            Row("oce.destroyRuntimeSO", string.Join("|", recorded));

            // 9. Persistent ScriptableObject asset (CreateAsset, RecordObject, Undo Destroy)
            var assetSo = ScriptableObject.CreateInstance<ProbeScriptableAsset>();
            string assetPath = "Assets/OciProbeAsset.asset";
            recorded.Clear();
            AssetDatabase.CreateAsset(assetSo, assetPath);
            yield return null;
            Row("oce.createAsset", string.Join("|", recorded));

            recorded.Clear();
            Undo.RecordObject(assetSo, "Modify Asset SO");
            assetSo.value = 99;
            Undo.FlushUndoRecordObjects();
            yield return null;
            Row("oce.modifyAsset", string.Join("|", recorded));

            recorded.Clear();
            AssetDatabase.DeleteAsset(assetPath);
            yield return null;
            Row("oce.deleteAsset", string.Join("|", recorded));

            // 10. DestroyGameObjectHierarchy (with parent & root)
            recorded.Clear();
            Undo.DestroyObjectImmediate(child2);
            yield return null;
            Row("oce.destroyChildGO", string.Join("|", recorded));

            recorded.Clear();
            Undo.DestroyObjectImmediate(rootA);
            yield return null;
            Row("oce.destroyRootGO", string.Join("|", recorded));

            // Cleanup extra scene
            Object.DestroyImmediate(rootB);
            SceneManager.UnloadSceneAsync(extraScene);
        }
        finally
        {
            ObjectChangeEvents.changesPublished -= handler;
        }

        // 11. Builder + all 13 event kinds + error controls
        var scene = SceneManager.GetActiveScene();
        var guid = new GUID("0123456789abcdef0123456789abcdef");
        var prefabIds = new NativeArray<int>(new[] { 101, 202 }, Allocator.Temp);
        using (var builder = new ObjectChangeEventStream.Builder(Allocator.Temp))
        {
            var e1 = new ChangeSceneEventArgs(scene); builder.PushChangeSceneEvent(ref e1);
            var e2 = new CreateGameObjectHierarchyEventArgs(11, scene); builder.PushCreateGameObjectHierarchyEvent(ref e2);
            var e3 = new ChangeGameObjectStructureHierarchyEventArgs(12, scene); builder.PushChangeGameObjectStructureHierarchyEvent(ref e3);
            var e4 = new ChangeGameObjectStructureEventArgs(13, scene); builder.PushChangeGameObjectStructureEvent(ref e4);
            var e5 = new ChangeGameObjectParentEventArgs(14, scene, 100, scene, 200); builder.PushChangeGameObjectParentEvent(ref e5);
            var e6 = new ChangeGameObjectOrComponentPropertiesEventArgs(15, scene); builder.PushChangeGameObjectOrComponentPropertiesEvent(ref e6);
            var e7 = new DestroyGameObjectHierarchyEventArgs(16, 100, scene); builder.PushDestroyGameObjectHierarchyEvent(ref e7);
            var e8 = new CreateAssetObjectEventArgs(guid, 17, scene); builder.PushCreateAssetObjectEvent(ref e8);
            var e9 = new DestroyAssetObjectEventArgs(guid, 18, scene); builder.PushDestroyAssetObjectEvent(ref e9);
            var e10 = new ChangeAssetObjectPropertiesEventArgs(guid, 19, scene); builder.PushChangeAssetObjectPropertiesEvent(ref e10);
            var e11 = new UpdatePrefabInstancesEventArgs(scene, prefabIds.AsReadOnly()); builder.PushUpdatePrefabInstancesEvent(ref e11);

            Row("oce.builder.count", builder.eventCount);
            using (var stream = builder.ToStream(Allocator.Temp))
            {
                Row("oce.builder.streamLen", stream.isCreated + ":" + stream.length);
                stream.GetChangeSceneEvent(0, out var o1);
                stream.GetCreateGameObjectHierarchyEvent(1, out var o2);
                stream.GetChangeGameObjectStructureHierarchyEvent(2, out var o3);
                stream.GetChangeGameObjectStructureEvent(3, out var o4);
                stream.GetChangeGameObjectParentEvent(4, out var o5);
                stream.GetChangeGameObjectOrComponentPropertiesEvent(5, out var o6);
                stream.GetDestroyGameObjectHierarchyEvent(6, out var o7);
                stream.GetCreateAssetObjectEvent(7, out var o8);
                stream.GetDestroyAssetObjectEvent(8, out var o9);
                stream.GetChangeAssetObjectPropertiesEvent(9, out var o10);
                stream.GetUpdatePrefabInstancesEvent(10, out var o11);
                Row("oce.builder.roundtrip",
                    (o1.scene == scene) + ":" +
                    (o2.instanceId == 11 && o2.scene == scene) + ":" +
                    (o3.instanceId == 12 && o3.scene == scene) + ":" +
                    (o4.instanceId == 13 && o4.scene == scene) + ":" +
                    (o5.instanceId == 14 && o5.previousParentInstanceId == 100 && o5.newParentInstanceId == 200) + ":" +
                    (o6.instanceId == 15) + ":" +
                    (o7.instanceId == 16 && o7.parentInstanceId == 100) + ":" +
                    (o8.instanceId == 17 && o8.guid == guid) + ":" +
                    (o9.instanceId == 18 && o9.guid == guid) + ":" +
                    (o10.instanceId == 19 && o10.guid == guid) + ":" +
                    (o11.scene == scene && o11.instanceIds.Length == 2 && o11.instanceIds[0] == 101 && o11.instanceIds[1] == 202));

                Row("oce.stream.wrongKind", Catch(() => { stream.GetCreateGameObjectHierarchyEvent(0, out _); return "ok"; }));
                Row("oce.stream.oobNeg", Catch(() => stream.GetEventType(-1)));
                Row("oce.stream.oobHigh", Catch(() => stream.GetEventType(11)));
            }
        }
        prefabIds.Dispose();

        var defStream = default(ObjectChangeEventStream);
        Row("oce.stream.default", defStream.isCreated + ":" + defStream.length);
    }

    // ------------------------------------------------------------------ C. EditorConnection / PlayerConnection
    static void RunConnectionControls()
    {
        var ec = EditorConnection.instance;
        var pc = PlayerConnection.instance;
        var recv = ScriptableObject.CreateInstance<ConnectionReceiver>();
        try
        {
            var g1 = new Guid("11111111-2222-3333-4444-555555555555");
            var g2 = new Guid("66666666-7777-8888-9999-aaaaaaaaaaaa");

            // 1. Disconnected Play-mode loopback check (Editor <-> Player without attached peer)
            ec.Register(g1, recv.OnMessage);
            pc.Register(g2, recv.OnMessage);
            pc.Send(g1, new byte[] { 1, 2, 3 });
            bool pcTry = pc.TrySend(g1, new byte[] { 4 });
            ec.Send(g2, new byte[] { 5, 6 });
            bool ecTry = ec.TrySend(g2, new byte[] { 7 });
            Row("conn.playmode.loopback", pc.isConnected + ":" + ec.ConnectedPlayers.Count + ":" + pcTry + ":" + ecTry + ":" + recv.Events.Count);
            ec.Unregister(g1, recv.OnMessage);
            pc.Unregister(g2, recv.OnMessage);

            // 2. PlayerConnection.BlockUntilRecvMsg (timeout & Guid.Empty)
            Row("conn.pc.blockTimeout", pc.BlockUntilRecvMsg(g1, 5));
            Row("conn.pc.blockEmpty", Catch(() => pc.BlockUntilRecvMsg(Guid.Empty, 5)));

            // 3. EditorConnection internal callbacks (Connect -> Message -> Disconnect)
            recv.Events.Clear();
            ec.RegisterConnection(recv.OnConnected);
            ec.RegisterDisconnection(recv.OnDisconnected);
            ec.Register(g1, recv.OnMessage);
            var ecConnM = typeof(EditorConnection).GetMethod("ConnectedCallbackInternal", AnyStatic);
            var ecDiscM = typeof(EditorConnection).GetMethod("DisconnectedCallback", AnyStatic);
            var ecMsgM = typeof(EditorConnection).GetMethod("MessageCallbackInternal", AnyStatic);
            ecConnM.Invoke(null, new object[] { 42, "Peer42" });
            int countConnected = ec.ConnectedPlayers.Count;
            string peerDesc = countConnected > 0 ? ec.ConnectedPlayers[0].playerId + ":" + ec.ConnectedPlayers[0].name : "none";
            byte[] payload = { 0xAA, 0xBB, 0xCC };
            IntPtr ptr = Marshal.AllocHGlobal(payload.Length);
            try
            {
                Marshal.Copy(payload, 0, ptr, payload.Length);
                ecMsgM.Invoke(null, new object[] { ptr, (ulong)payload.Length, (ulong)42, g1.ToString() });
            }
            finally { Marshal.FreeHGlobal(ptr); }
            ecDiscM.Invoke(null, new object[] { 42 });
            int countAfterDisc = ec.ConnectedPlayers.Count;
            ec.Unregister(g1, recv.OnMessage);
            ec.UnregisterConnection(recv.OnConnected);
            ec.UnregisterDisconnection(recv.OnDisconnected);
            Row("conn.ec.callbacks", countConnected + ":" + peerDesc + ":" + countAfterDisc + ":" + string.Join("|", recv.Events));

            // 4. PlayerConnection internal callbacks (Connect -> Message -> Disconnect)
            recv.Events.Clear();
            pc.RegisterConnection(recv.OnConnected);
            pc.RegisterDisconnection(recv.OnDisconnected);
            pc.Register(g2, recv.OnMessage);
            var pcConnM = typeof(PlayerConnection).GetMethod("ConnectedCallbackInternal", AnyStatic);
            var pcDiscM = typeof(PlayerConnection).GetMethod("DisconnectedCallback", AnyStatic);
            var pcMsgM = typeof(PlayerConnection).GetMethod("MessageCallbackInternal", AnyStatic);
            pcConnM.Invoke(null, new object[] { 7 });
            IntPtr ptr2 = Marshal.AllocHGlobal(payload.Length);
            try
            {
                Marshal.Copy(payload, 0, ptr2, payload.Length);
                pcMsgM.Invoke(null, new object[] { ptr2, (ulong)payload.Length, (ulong)7, g2.ToString() });
            }
            finally { Marshal.FreeHGlobal(ptr2); }
            pcDiscM.Invoke(null, new object[] { 7 });
            pc.Unregister(g2, recv.OnMessage);
            pc.UnregisterConnection(recv.OnConnected);
            pc.UnregisterDisconnection(recv.OnDisconnected);
            Row("conn.pc.callbacks", string.Join("|", recv.Events));

            // 5. PlayerConnection.connectionNative & EditorConnection.connectionNative default state
            var pcNativeField = typeof(PlayerConnection).GetField("connectionNative", AnyStatic);
            var ecNativeField = typeof(EditorConnection).GetField("connectionNative", AnyStatic);
            Row("conn.native.defaults", (pcNativeField != null && pcNativeField.GetValue(null) == null) + ":" + (ecNativeField != null && ecNativeField.GetValue(null) == null));
        }
        finally
        {
            Object.DestroyImmediate(recv);
        }
    }

    // ------------------------------------------------------------------ D. VersionControl.Provider (offline/no-provider)
    static string DescribeTask(Func<VcTask> call)
    {
        s_CapturedLogs.Clear();
        s_CapturingLogs = true;
        VcTask t;
        try { t = call(); t?.Wait(); }
        catch (Exception ex) { return "EX:" + ex.GetType().Name + ":" + ex.Message.Replace("\r", ""); }
        finally { s_CapturingLogs = false; }
        if (t == null) return "<null>";
        var msgs = new List<string>();
        foreach (var m in t.messages ?? Array.Empty<Message>())
            msgs.Add(m.severity + ":" + m.message.Replace("\r", ""));
        return t.success + "|" + t.resultCode + "|" + t.assetList.Count + "|" + t.changeSets.Count +
            "|" + t.progressPct + "|" + t.text + "|" + t.description + "|" +
            string.Join(";", msgs) + "|logs=" + string.Join(";", s_CapturedLogs);
    }

    static void RunVersionControlControls()
    {
        Row("vcs.hasChangelistSupport", Provider.hasChangelistSupport);
        Row("vcs.configFields", Provider.GetActiveConfigFields().Length);

        var sceneAsset = new VcAsset("Assets/Scenes/Probe.unity");
        var list = new AssetList { sceneAsset };
        var cs = new ChangeSet("desc", "1");
        var css = new ChangeSets { cs };

        // Selection -> AssetList
        Selection.objects = Array.Empty<Object>();
        Row("vcs.sel.empty", Provider.GetAssetListFromSelection().Count);
        var sceneObj = AssetDatabase.LoadAssetAtPath<Object>("Assets/Scenes/Probe.unity");
        Selection.activeObject = sceneObj;
        var selAssets = Provider.GetAssetListFromSelection();
        Row("vcs.sel.asset", selAssets.Count + ":" + (selAssets.Count > 0 ? selAssets[0].path : "none"));
        Selection.objects = Array.Empty<Object>();

        // IsValid queries
        Row("vcs.valid.add", Provider.AddIsValid(list));
        Row("vcs.valid.submit", Provider.SubmitIsValid(cs, list));
        Row("vcs.valid.revert", Provider.RevertIsValid(list, RevertMode.Normal) + ":" + Provider.RevertIsValid(sceneAsset, RevertMode.Normal));
        Row("vcs.valid.lock", Provider.LockIsValid(list) + ":" + Provider.LockIsValid(sceneAsset));
        Row("vcs.valid.unlock", Provider.UnlockIsValid(list) + ":" + Provider.UnlockIsValid(sceneAsset));
        Row("vcs.valid.diff", Provider.DiffIsValid(list));
        Row("vcs.valid.resolve", Provider.ResolveIsValid(list));
        Row("vcs.valid.deleteCS", Provider.DeleteChangeSetsIsValid(css));

        // Offline / no-provider tasks
        Row("vcs.task.add", DescribeTask(() => Provider.Add(list, false)));
        Row("vcs.task.delete", DescribeTask(() => Provider.Delete(list)));
        Row("vcs.task.move", DescribeTask(() => Provider.Move("Assets/Scenes/Probe.unity", "Assets/Scenes/Probe2.unity")));
        Row("vcs.task.lock", DescribeTask(() => Provider.Lock(list, true)));
        Row("vcs.task.unlock", DescribeTask(() => Provider.Lock(list, false)));
        Row("vcs.task.revert", DescribeTask(() => Provider.Revert(list, RevertMode.Normal)));
        Row("vcs.task.submit", DescribeTask(() => Provider.Submit(cs, list, "msg", false)));
        Row("vcs.task.diffHead", DescribeTask(() => Provider.DiffHead(list, false)));
        Row("vcs.task.resolve", DescribeTask(() => Provider.Resolve(list, ResolveMethod.UseMine)));
        Row("vcs.task.merge", DescribeTask(() => Provider.Merge(list)));
        Row("vcs.task.changeSets", DescribeTask(() => Provider.ChangeSets()));
        Row("vcs.task.changeSetDesc", DescribeTask(() => Provider.ChangeSetDescription(cs)));
        Row("vcs.task.changeSetStatus", DescribeTask(() => Provider.ChangeSetStatus(cs)));
        Row("vcs.task.changeSetMove", DescribeTask(() => Provider.ChangeSetMove(list, cs)));
        Row("vcs.task.deleteCS", DescribeTask(() => Provider.DeleteChangeSets(css)));
        Row("vcs.task.incoming", DescribeTask(() => Provider.Incoming()));
        Row("vcs.task.incomingCS", DescribeTask(() => Provider.IncomingChangeSetAssets(cs)));
        Row("vcs.task.updateSettings", DescribeTask(() => Provider.UpdateSettings()));
        Row("vcs.task.warnTask", DescribeTask(() => Provider.Internal_WarningTask("w-test")));
        Row("vcs.task.errTask", DescribeTask(() => Provider.Internal_ErrorTask("e-test")));

        // Task extra properties & SetCompletionAction / Dispose
        var wt = Provider.Internal_WarningTask("prop-test");
        wt.Wait();
        wt.userIdentifier = 123;
        wt.SetCompletionAction(CompletionAction.OnAddedChangeWindow);
        Row("vcs.task.props", wt.userIdentifier + ":" + wt.secondsSpent + ":" + wt.progressPct + ":" + (wt.progressMessage ?? "<null>"));
        wt.Dispose();
        Row("vcs.task.disposed", "ok");

        // PreSubmitCallback: block & throw controls (both offline, verifying callback runs before native submit!)
        int preSubCalls = 0;
        Provider.preSubmitCallback = (AssetList l, ref string cid, ref string cdesc) => { preSubCalls++; return false; };
        try
        {
            Row("vcs.presubmit.block", DescribeTask(() => Provider.Submit(cs, list, "msg", false)) + "|calls=" + preSubCalls);
        }
        finally { Provider.preSubmitCallback = null; }

        Provider.preSubmitCallback = (AssetList l, ref string cid, ref string cdesc) => throw new InvalidOperationException("sub-boom");
        try
        {
            Row("vcs.presubmit.throw", DescribeTask(() => Provider.Submit(cs, list, "msg", false)));
        }
        finally { Provider.preSubmitCallback = null; }

        // ChangeSet constructors
        var csDef = new ChangeSet();
        var csDesc = new ChangeSet("my-desc");
        var csFull = new ChangeSet("my-desc", "42");
        var csCopy = new ChangeSet(csFull);
        Row("vcs.changeset.ctors",
            csDef.description + ":" + csDef.id + "|" +
            csDesc.description + ":" + csDesc.id + "|" +
            csFull.description + ":" + csFull.id + "|" +
            csCopy.description + ":" + csCopy.id);
    }
}

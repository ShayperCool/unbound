using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEditor.AI;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.AI;
using UnityEngine.UIElements;

public sealed class NavMeshDiagramProbeWindow : EditorWindow
{
}

public static class NavMeshEditorRunner
{
    static readonly CultureInfo Inv = CultureInfo.InvariantCulture;
    static readonly List<string> s_Lines = new List<string>();
    const BindingFlags StaticAny = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;

    static string Esc(string s) =>
        s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r");

    static void Emit(string key, object value)
    {
        string text = value == null ? "<null>" : Convert.ToString(value, Inv);
        s_Lines.Add("{\"k\":\"" + Esc(key) + "\",\"v\":\"" + Esc(text) + "\"}");
    }

    static string TryEval(Func<object> f)
    {
        try { var r = f(); return r == null ? "<null>" : Convert.ToString(r, Inv); }
        catch (TargetInvocationException tie) { var e = tie.InnerException ?? tie; return "ERR:" + e.GetType().Name; }
        catch (Exception e) { return "ERR:" + e.GetType().Name; }
    }

    public static void Record()
    {
        var dir = Environment.GetEnvironmentVariable("NAVMESH_EDITOR_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        Directory.CreateDirectory(dir);
        s_Lines.Clear();
        int code = 0;
        try
        {
            EditorSceneManager.OpenScene("Assets/Scenes/Baked.unity", OpenSceneMode.Single);
            RecordHelpers();
            RecordBuilder();
            s_Lines.Sort(StringComparer.Ordinal);
            s_Lines.Add("{\"k\":\"complete\",\"v\":true}");
            File.WriteAllLines(Path.Combine(dir, "values.jsonl"), s_Lines, new UTF8Encoding(false));
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            code = 1;
        }
        finally
        {
            EditorApplication.Exit(code);
        }
    }

    [InitializeOnLoadMethod]
    static void RunInUnbound()
    {
        if (Type.GetType("Unbound.Runtime.Native, UnityEngine.CoreModule") == null) return;
        var dir = Environment.GetEnvironmentVariable("NAVMESH_EDITOR_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        Record();
    }

    static void RecordHelpers()
    {
        var ht = typeof(NavMeshEditorHelpers);
        var pkgField = ht.GetField("isPackageInstalled", StaticAny);
        Emit("navh.isPackageInstalled", pkgField != null ? pkgField.GetValue(null) : "missing");

        // OpenAgentSettings / OpenAreaSettings: observe events and any warning/error logs
        var logs = new List<string>();
        Application.LogCallback onLog = (cond, _, type) =>
        {
            if (type == LogType.Warning || type == LogType.Error) logs.Add(type + ":" + cond);
        };
        Application.logMessageReceived += onLog;
        try
        {
            var agentEv = ht.GetEvent("agentTypeSettingsClicked", StaticAny);
            var receivedIds = new List<int>();
            Action<int> agentCb = id => receivedIds.Add(id);
            logs.Clear();
            string noSubAgent = TryEval(() => { NavMeshEditorHelpers.OpenAgentSettings(0); return "ok"; });
            Emit("navh.openAgent.noSub", $"res={noSubAgent}|logs={string.Join(";", logs)}");
            if (agentEv != null)
            {
                agentEv.GetAddMethod(true).Invoke(null, new object[] { agentCb });
                try
                {
                    logs.Clear();
                    string r0 = TryEval(() => { NavMeshEditorHelpers.OpenAgentSettings(0); return "ok"; });
                    string rNeg = TryEval(() => { NavMeshEditorHelpers.OpenAgentSettings(-12345); return "ok"; });
                    Emit("navh.openAgent.withSub", $"r0={r0}|rNeg={rNeg}|ids={string.Join(",", receivedIds)}|logs={string.Join(";", logs)}");
                }
                finally
                {
                    agentEv.GetRemoveMethod(true).Invoke(null, new object[] { agentCb });
                }
            }

            var areaEv = ht.GetEvent("areaSettingsClicked", StaticAny);
            int areaCount = 0;
            Action areaCb = () => areaCount++;
            logs.Clear();
            string noSubArea = TryEval(() => { NavMeshEditorHelpers.OpenAreaSettings(); return "ok"; });
            Emit("navh.openArea.noSub", $"res={noSubArea}|logs={string.Join(";", logs)}");
            if (areaEv != null)
            {
                areaEv.GetAddMethod(true).Invoke(null, new object[] { areaCb });
                try
                {
                    logs.Clear();
                    string ra = TryEval(() => { NavMeshEditorHelpers.OpenAreaSettings(); return "ok"; });
                    Emit("navh.openArea.withSub", $"r={ra}|count={areaCount}|logs={string.Join(";", logs)}");
                }
                finally
                {
                    areaEv.GetRemoveMethod(true).Invoke(null, new object[] { areaCb });
                }
            }
        }
        finally
        {
            Application.logMessageReceived -= onLog;
        }

        // Internal helper methods (before touching Event.current)
        var dispInstall = ht.GetMethod("DisplayInstallPackageButtonIfNeeded", StaticAny);
        Emit("navh.displayInstall", dispInstall == null ? "missing" : TryEval(() => { dispInstall.Invoke(null, null); return "ok"; }));
        var setupLegacy = ht.GetMethod("SetupLegacyNavigationWindow", StaticAny);
        Emit("navh.setupLegacy", setupLegacy == null ? "missing" : TryEval(() => { setupLegacy.Invoke(null, null); return "ok"; }));

        // DrawBuildDebug overloads with null and empty NavMeshData
        var navData = new NavMeshData();
        try
        {
            Emit("navh.drawBuildDebug.null1", TryEval(() => { NavMeshEditorHelpers.DrawBuildDebug(null); return "ok"; }));
            Emit("navh.drawBuildDebug.null2", TryEval(() => { NavMeshEditorHelpers.DrawBuildDebug(null, NavMeshBuildDebugFlags.All); return "ok"; }));
            Emit("navh.drawBuildDebug.data1", TryEval(() => { NavMeshEditorHelpers.DrawBuildDebug(navData); return "ok"; }));
            Emit("navh.drawBuildDebug.data2", TryEval(() => { NavMeshEditorHelpers.DrawBuildDebug(navData, NavMeshBuildDebugFlags.PolygonMeshes); return "ok"; }));
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(navData);
        }

        // DrawAgentDiagram outside GUI (Event.current == null) and inside IMGUIContainer.DoOnGUI (Layout + Repaint)
        Emit("navh.drawAgentDiagram.outside", TryEval(() => { NavMeshEditorHelpers.DrawAgentDiagram(new Rect(0, 0, 120, 120), 0.5f, 2f, 0.4f, 45f); return "ok"; }));

        var doOnGui = typeof(IMGUIContainer).GetMethod("DoOnGUI", BindingFlags.Instance | BindingFlags.NonPublic);
        if (doOnGui != null)
        {
            var owner = ScriptableObject.CreateInstance<NavMeshDiagramProbeWindow>();
            try
            {
                owner.Show();
                var container = new IMGUIContainer { name = "NavDiagramIMGUI" };
                owner.rootVisualElement.Add(container);
                var parms = doOnGui.GetParameters();
                void InvokeGui(Event ev, Action body)
                {
                    if (parms.Length == 7 && parms[1].ParameterType == typeof(Matrix4x4))
                        doOnGui.Invoke(container, new object[] { ev, Matrix4x4.identity, new Rect(0, 0, 200, 200), false, new Rect(0, 0, 200, 200), body, false });
                    else if (parms.Length == 7 && parms[1].ParameterType == typeof(Vector2))
                        doOnGui.Invoke(container, new object[] { ev, Vector2.zero, new Rect(0, 0, 200, 200), false, new Rect(0, 0, 200, 200), body, false });
                }

                string layoutRes = "not-run";
                string installLayoutRes = "not-run";
                InvokeGui(new Event { type = EventType.Layout }, () =>
                {
                    layoutRes = TryEval(() => { NavMeshEditorHelpers.DrawAgentDiagram(new Rect(0, 0, 120, 120), 0.5f, 2f, 0.4f, 45f); return "ok"; });
                    installLayoutRes = dispInstall == null ? "missing" : TryEval(() => { dispInstall.Invoke(null, null); return "ok"; });
                });
                Emit("navh.drawAgentDiagram.layout", layoutRes);
                Emit("navh.displayInstall.layout", installLayoutRes);

                string repaintRes = "not-run";
                string installRepaintRes = "not-run";
                bool colorRestored = false;
                InvokeGui(new Event { type = EventType.Repaint }, () =>
                {
                    var sentinel = new Color(0.25f, 0.5f, 0.75f, 1f);
                    var prevColor = Handles.color;
                    Handles.color = sentinel;
                    try
                    {
                        repaintRes = TryEval(() => { NavMeshEditorHelpers.DrawAgentDiagram(new Rect(0, 0, 120, 120), 0.5f, 2f, 0.4f, 45f); return "ok"; });
                        colorRestored = Handles.color == sentinel;
                    }
                    finally
                    {
                        Handles.color = prevColor;
                    }
                    installRepaintRes = dispInstall == null ? "missing" : TryEval(() => { dispInstall.Invoke(null, null); return "ok"; });
                });
                Emit("navh.drawAgentDiagram.repaint", $"res={repaintRes}|colorRestored={colorRestored}");
                Emit("navh.displayInstall.repaint", installRepaintRes);
            }
            finally
            {
                owner.Close();
                if (owner != null) UnityEngine.Object.DestroyImmediate(owner);
            }
        }
    }

    static void RecordBuilder()
    {
        #pragma warning disable 618
        var sceneDataProp = typeof(UnityEditor.AI.NavMeshBuilder).GetProperty("sceneNavMeshData", StaticAny);

        // BuildNavMeshForMultipleScenes error / edge controls (while current scene is clean)
        Emit("navb.multi.null", TryEval(() => { UnityEditor.AI.NavMeshBuilder.BuildNavMeshForMultipleScenes(null); return "ok"; }));
        Emit("navb.multi.empty", TryEval(() => { UnityEditor.AI.NavMeshBuilder.BuildNavMeshForMultipleScenes(Array.Empty<string>()); return "ok"; }));
        string dupErr = "ok";
        try { UnityEditor.AI.NavMeshBuilder.BuildNavMeshForMultipleScenes(new[] { "Assets/Scenes/Baked.unity", "Assets/Scenes/Baked.unity" }); }
        catch (Exception e) { dupErr = "ERR:" + e.GetType().Name + ":" + e.Message; }
        Emit("navb.multi.dup", dupErr);
        string nullDupErr = "ok";
        try { UnityEditor.AI.NavMeshBuilder.BuildNavMeshForMultipleScenes(new string[] { null, null }); }
        catch (Exception e) { nullDupErr = "ERR:" + e.GetType().Name + ":" + e.Message; }
        Emit("navb.multi.nullDup", nullDupErr);
        string missingErr = "ok";
        try { UnityEditor.AI.NavMeshBuilder.BuildNavMeshForMultipleScenes(new[] { "Assets/Scenes/DoesNotExist.unity" }); }
        catch (Exception e) { missingErr = "ERR:" + e.GetType().Name; }
        Emit("navb.multi.missing", missingErr);

        // Dirty-scene control: SaveCurrentModifiedScenesIfUserWantsTo cancels in batch mode and returns early
        var dirtyScene = EditorSceneManager.GetActiveScene();
        EditorSceneManager.MarkSceneDirty(dirtyScene);
        string multiDirty = TryEval(() => { UnityEditor.AI.NavMeshBuilder.BuildNavMeshForMultipleScenes(new[] { "Assets/Scenes/Second.unity" }); return "ok"; });
        Emit("navb.multi.dirty", $"res={multiDirty}|active={EditorSceneManager.GetActiveScene().path}|dirty={EditorSceneManager.GetActiveScene().isDirty}");
        EditorSceneManager.OpenScene("Assets/Scenes/Baked.unity", OpenSceneMode.Single);

        string multiSingle = TryEval(() => { UnityEditor.AI.NavMeshBuilder.BuildNavMeshForMultipleScenes(new[] { "Assets/Scenes/Second.unity" }); return "ok"; });
        bool multiHasData = (sceneDataProp?.GetValue(null) as UnityEngine.Object) != null;
        bool multiSampleHit = NavMesh.SamplePosition(new Vector3(17f, 0f, 2f), out _, 5f, NavMesh.AllAreas);
        bool multiSampleMiss = NavMesh.SamplePosition(new Vector3(100f, 0f, 100f), out _, 2f, NavMesh.AllAreas);
        Emit("navb.multi.single", $"res={multiSingle}|active={EditorSceneManager.GetActiveScene().path}|scenes={EditorSceneManager.sceneCount}|hasData={multiHasData}|hit={multiSampleHit}|miss={multiSampleMiss}");

        // Two-scene multi-scene bake control: reopens each scene single, leaving paths[^1] active with sceneCount == 1
        EditorSceneManager.OpenScene("Assets/Scenes/Baked.unity", OpenSceneMode.Single);
        string multiTwo = TryEval(() => { UnityEditor.AI.NavMeshBuilder.BuildNavMeshForMultipleScenes(new[] { "Assets/Scenes/Baked.unity", "Assets/Scenes/Second.unity" }); return "ok"; });
        bool multiTwoHasData = (sceneDataProp?.GetValue(null) as UnityEngine.Object) != null;
        bool multiTwoHitBaked = NavMesh.SamplePosition(Vector3.zero, out _, 5f, NavMesh.AllAreas);
        bool multiTwoHitSecond = NavMesh.SamplePosition(new Vector3(17f, 0f, 2f), out _, 5f, NavMesh.AllAreas);
        Emit("navb.multi.two", $"res={multiTwo}|active={EditorSceneManager.GetActiveScene().path}|scenes={EditorSceneManager.sceneCount}|hasData={multiTwoHasData}|hitBaked={multiTwoHitBaked}|hitSecond={multiTwoHitSecond}");

        // BuildNavMesh on Baked.unity after ClearAllNavMeshes
        EditorSceneManager.OpenScene("Assets/Scenes/Baked.unity", OpenSceneMode.Single);
        UnityEditor.AI.NavMeshBuilder.ClearAllNavMeshes();
        bool clearedSample = NavMesh.SamplePosition(Vector3.zero, out _, 5f, NavMesh.AllAreas);
        string buildBaked = TryEval(() => { UnityEditor.AI.NavMeshBuilder.BuildNavMesh(); return "ok"; });
        bool hasDataBaked = (sceneDataProp?.GetValue(null) as UnityEngine.Object) != null;
        bool bakedSample = NavMesh.SamplePosition(Vector3.zero, out _, 5f, NavMesh.AllAreas);
        bool bakedMiss = NavMesh.SamplePosition(new Vector3(100f, 0f, 100f), out _, 2f, NavMesh.AllAreas);
        Emit("navb.buildBaked", $"cleared={clearedSample}|res={buildBaked}|hasData={hasDataBaked}|sample={bakedSample}|miss={bakedMiss}|running={UnityEditor.AI.NavMeshBuilder.isRunning}");

        // sceneNavMeshData setter control: assigning a live NavMeshData updates sceneNavMeshData
        // without registering it in live NavMesh.SamplePosition.
        var manualSources = new List<NavMeshBuildSource>();
        var groundObj = GameObject.Find("Ground");
        var groundFilter = groundObj != null ? groundObj.GetComponent<MeshFilter>() : null;
        if (groundFilter != null && groundFilter.sharedMesh != null)
        {
            manualSources.Add(new NavMeshBuildSource
            {
                shape = NavMeshBuildSourceShape.Mesh,
                sourceObject = groundFilter.sharedMesh,
                transform = groundObj.transform.localToWorldMatrix,
                component = groundFilter,
                area = 0,
            });
        }
        var manualData = UnityEngine.AI.NavMeshBuilder.BuildNavMeshData(
            NavMesh.GetSettingsByID(0), manualSources, new Bounds(Vector3.zero, new Vector3(40f, 10f, 40f)),
            Vector3.zero, Quaternion.identity);
        try
        {
            UnityEditor.AI.NavMeshBuilder.ClearAllNavMeshes();
            bool afterClearBeforeSet = NavMesh.SamplePosition(Vector3.zero, out _, 5f, NavMesh.AllAreas);
            sceneDataProp?.SetValue(null, manualData);
            bool afterSetHasData = ReferenceEquals(sceneDataProp?.GetValue(null) as UnityEngine.Object, manualData);
            bool afterSetSample = NavMesh.SamplePosition(Vector3.zero, out _, 5f, NavMesh.AllAreas);
            Emit("navb.sceneData.sample", $"cleared={afterClearBeforeSet}|hasData={afterSetHasData}|sample={afterSetSample}");
        }
        finally
        {
            sceneDataProp?.SetValue(null, null);
            UnityEditor.AI.NavMeshBuilder.ClearAllNavMeshes();
            if (manualData != null) UnityEngine.Object.DestroyImmediate(manualData);
        }

        // BuildNavMeshAsync + Cancel
        string buildAsync = TryEval(() => { UnityEditor.AI.NavMeshBuilder.BuildNavMeshAsync(); return "ok"; });
        bool runningAsync = UnityEditor.AI.NavMeshBuilder.isRunning;
        UnityEditor.AI.NavMeshBuilder.Cancel();
        Emit("navb.buildAsync", $"res={buildAsync}|running={runningAsync}|afterCancel={UnityEditor.AI.NavMeshBuilder.isRunning}");
        #pragma warning restore 618
    }
}

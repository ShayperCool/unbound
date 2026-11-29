using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEditor.AI;
using UnityEditor.SceneManagement;
using UnityEditor.UIElements;
using UnityEngine;
using UnityEngine.UIElements;

public sealed class UitkNavProbeWindow : EditorWindow
{
}

public static class UitkNavRunner
{
    static readonly StringBuilder s_Out = new StringBuilder();

    static void Emit(string key, object value)
    {
        string text;
        if (value == null) text = "null";
        else if (value is bool b) text = b ? "true" : "false";
        else if (value is float f) text = f.ToString("R", CultureInfo.InvariantCulture);
        else if (value is Color32 c32) text = $"{c32.r},{c32.g},{c32.b},{c32.a}";
        else text = value.ToString();
        s_Out.Append("{\"k\":").Append(JsonStr(key)).Append(",\"v\":").Append(JsonStr(text)).Append("}\n");
    }

    static string JsonStr(string s)
    {
        var sb = new StringBuilder(s.Length + 2).Append('"');
        foreach (char c in s)
        {
            if (c == '\\') sb.Append("\\\\");
            else if (c == '"') sb.Append("\\\"");
            else if (c == '\n') sb.Append("\\n");
            else if (c == '\r') sb.Append("\\r");
            else if (c == '\t') sb.Append("\\t");
            else sb.Append(c);
        }
        return sb.Append('"').ToString();
    }

    static string TryEval(Func<object> f)
    {
        try { var r = f(); return r == null ? "null" : r.ToString(); }
        catch (TargetInvocationException tie) { var e = tie.InnerException ?? tie; return "ERR:" + e.GetType().Name; }
        catch (Exception e) { return "ERR:" + e.GetType().Name; }
    }

    public static void Record()
    {
        var dir = Environment.GetEnvironmentVariable("UITK_NAV_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        Directory.CreateDirectory(dir);
        int code = 0;
        try
        {
            EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity", OpenSceneMode.Single);
            RecordNavVisSettings();
            RecordNavBuilderAndHelpers();
            RecordUitkHelpers();

            s_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            File.WriteAllText(Path.Combine(dir, "values.jsonl"), s_Out.ToString(), new UTF8Encoding(false));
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
        var dir = Environment.GetEnvironmentVariable("UITK_NAV_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        Record();
    }

    static void RecordNavVisSettings()
    {
        var t = typeof(NavMeshVisualizationSettings);
        const BindingFlags BF = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;

        // First call Reset* to capture canonical defaults regardless of machine prefs
        t.GetMethod("ResetHeightMeshColor", BF)?.Invoke(null, null);
        t.GetMethod("ResetSelectedSurfacesOpacity", BF)?.Invoke(null, null);
        t.GetMethod("ResetUnselectedSurfacesOpacity", BF)?.Invoke(null, null);

        var hc = t.GetProperty("heightMeshColor", BF);
        var selOp = t.GetProperty("selectedSurfacesOpacity", BF);
        var unselOp = t.GetProperty("unselectedSurfacesOpacity", BF);

        Emit("navvis.heightMeshColor.reset", hc?.GetValue(null));
        Emit("navvis.selOpacity.reset", selOp?.GetValue(null));
        Emit("navvis.unselOpacity.reset", unselOp?.GetValue(null));

        // Modify and round-trip, then reset
        hc?.SetValue(null, new Color32(10, 20, 30, 40));
        Emit("navvis.heightMeshColor.set", hc?.GetValue(null));
        t.GetMethod("ResetHeightMeshColor", BF)?.Invoke(null, null);
        Emit("navvis.heightMeshColor.afterReset", hc?.GetValue(null));

        selOp?.SetValue(null, 0.25f);
        Emit("navvis.selOpacity.set", selOp?.GetValue(null));
        selOp?.SetValue(null, 2.5f);
        Emit("navvis.selOpacity.high", selOp?.GetValue(null));
        selOp?.SetValue(null, -0.5f);
        Emit("navvis.selOpacity.low", selOp?.GetValue(null));
        t.GetMethod("ResetSelectedSurfacesOpacity", BF)?.Invoke(null, null);
        Emit("navvis.selOpacity.afterReset", selOp?.GetValue(null));

        unselOp?.SetValue(null, 0.75f);
        Emit("navvis.unselOpacity.set", unselOp?.GetValue(null));
        t.GetMethod("ResetUnselectedSurfacesOpacity", BF)?.Invoke(null, null);
        Emit("navvis.unselOpacity.afterReset", unselOp?.GetValue(null));

        string[] boolProps = {
            "showOnlySelectedSurfaces", "showNavMesh", "showHeightMesh",
            "showNavMeshPortals", "showNavMeshLinks", "showProximityGrid",
            "showHeightMeshBVTree", "showHeightMaps", "showAgentPath",
            "showAgentPathInfo", "showAgentNeighbours", "showAgentWalls",
            "showAgentAvoidance", "showObstacleCarveHull"
        };
        foreach (var name in boolProps)
        {
            var p = t.GetProperty(name, BF);
            if (p == null) { Emit($"navvis.{name}", "missing"); continue; }
            bool orig = (bool)p.GetValue(null);
            p.SetValue(null, true);
            bool afterTrue = (bool)p.GetValue(null);
            p.SetValue(null, false);
            bool afterFalse = (bool)p.GetValue(null);
            p.SetValue(null, orig);
            Emit($"navvis.{name}", $"init={orig}|rt={afterTrue},{afterFalse}");
        }

        #pragma warning disable 618
        int origShow = NavMeshVisualizationSettings.showNavigation;
        NavMeshVisualizationSettings.showNavigation = 1;
        int after1 = NavMeshVisualizationSettings.showNavigation;
        NavMeshVisualizationSettings.showNavigation = 0;
        int after0 = NavMeshVisualizationSettings.showNavigation;
        NavMeshVisualizationSettings.showNavigation = origShow;
        Emit("navvis.showNavigation", $"init={origShow}|rt={after1},{after0}");
        #pragma warning restore 618
    }

    static void RecordNavBuilderAndHelpers()
    {
        #pragma warning disable 618
        Emit("navb.isRunning", UnityEditor.AI.NavMeshBuilder.isRunning);
        var settingsObj = UnityEditor.AI.NavMeshBuilder.navMeshSettingsObject;
        Emit("navb.settingsObj", settingsObj == null ? "null" : settingsObj.GetType().FullName);
        var sceneDataProp = typeof(UnityEditor.AI.NavMeshBuilder).GetProperty("sceneNavMeshData", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
        var sceneData = sceneDataProp?.GetValue(null) as UnityEngine.Object;
        Emit("navb.sceneData", sceneData == null ? "null" : sceneData.GetType().FullName);
        var navData = new UnityEngine.AI.NavMeshData();
        try
        {
            sceneDataProp?.SetValue(null, navData);
            var afterSet = sceneDataProp?.GetValue(null) as UnityEngine.Object;
            Emit("navb.sceneData.afterSet", ReferenceEquals(afterSet, navData));
            Emit("navb.clearAll", TryEval(() => { UnityEditor.AI.NavMeshBuilder.ClearAllNavMeshes(); return "ok"; }));
            var afterClear = sceneDataProp?.GetValue(null) as UnityEngine.Object;
            Emit("navb.sceneData.afterClear", afterClear == null ? "null" : afterClear.GetType().FullName);
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(navData);
        }
        Emit("navb.cancel", TryEval(() => { UnityEditor.AI.NavMeshBuilder.Cancel(); return "ok"; }));
        #pragma warning restore 618

        var ht = typeof(NavMeshEditorHelpers);
        const BindingFlags BF = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
        var hasPending = ht.GetMethod("HasPendingAgentDebugInfoRequests", BF);
        Emit("navh.hasPending", hasPending != null ? hasPending.Invoke(null, null) : "missing");
        var getRej = ht.GetMethod("GetAgentsDebugInfoRejectedRequestsCount", BF);
        if (getRej != null)
        {
            object[] args = { -1, -1 };
            getRej.Invoke(null, args);
            Emit("navh.rejected", $"{args[0]}|{args[1]}");
        }
    }

    static void RecordUitkHelpers()
    {
        var win = ScriptableObject.CreateInstance<UitkNavProbeWindow>();
        try
        {
            Emit("uitk.aa.nullGet", TryEval(() => UIElementsEntryPoint.GetAntiAliasing(null)));
            Emit("uitk.aa.nullSet", TryEval(() => { UIElementsEntryPoint.SetAntiAliasing(null, 4); return "ok"; }));
            Emit("uitk.aa.init", UIElementsEntryPoint.GetAntiAliasing(win));
            UIElementsEntryPoint.SetAntiAliasing(win, 4);
            Emit("uitk.aa.set4", UIElementsEntryPoint.GetAntiAliasing(win));
            UIElementsEntryPoint.SetAntiAliasing(win, 0);
            Emit("uitk.aa.set0", UIElementsEntryPoint.GetAntiAliasing(win));

            Emit("uitk.amu.nullGet", TryEval(() => AssetMonitoringUtilities.GetResetPanelRenderingOnAssetChange(null)));
            Emit("uitk.amu.nullSet", TryEval(() => { AssetMonitoringUtilities.SetResetPanelRenderingOnAssetChange(null, true); return "ok"; }));
            Emit("uitk.amu.init", AssetMonitoringUtilities.GetResetPanelRenderingOnAssetChange(win));
            AssetMonitoringUtilities.SetResetPanelRenderingOnAssetChange(win, true);
            Emit("uitk.amu.setTrue", AssetMonitoringUtilities.GetResetPanelRenderingOnAssetChange(win));
            AssetMonitoringUtilities.SetResetPanelRenderingOnAssetChange(win, false);
            Emit("uitk.amu.setFalse", AssetMonitoringUtilities.GetResetPanelRenderingOnAssetChange(win));
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(win);
        }
        // Destroyed EditorWindow managed wrapper still accesses fields without throwing NRE
        Emit("uitk.aa.destroyed", TryEval(() => UIElementsEntryPoint.GetAntiAliasing(win)));
        Emit("uitk.amu.destroyed", TryEval(() => AssetMonitoringUtilities.GetResetPanelRenderingOnAssetChange(win)));

        // Unity.UI.Builder.VisualElementExtensions.GetFirstAncestorWithClass
        Type veeType = null;
        foreach (var asm in AppDomain.CurrentDomain.GetAssemblies())
        {
            veeType = asm.GetType("Unity.UI.Builder.VisualElementExtensions");
            if (veeType != null) break;
        }
        var getFirst = veeType?.GetMethod("GetFirstAncestorWithClass", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic);
        Emit("uitk.vee.found", getFirst != null);
        if (getFirst != null)
        {
            var gp = new VisualElement { name = "GP" };
            gp.AddToClassList("target");
            var p = new VisualElement { name = "P" };
            var c = new VisualElement { name = "C" };
            c.AddToClassList("self-cls");
            gp.Add(p);
            p.Add(c);

            string Call(VisualElement el, string cls) => TryEval(() =>
            {
                var r = getFirst.Invoke(null, new object[] { el, cls }) as VisualElement;
                return r == null ? "null" : r.name;
            });

            Emit("uitk.vee.nullEl", Call(null, "target"));
            Emit("uitk.vee.nullCls", Call(c, null));
            Emit("uitk.vee.emptyCls", Call(c, ""));
            Emit("uitk.vee.selfMatch", Call(c, "self-cls"));
            Emit("uitk.vee.grandparent", Call(c, "target"));
            Emit("uitk.vee.missing", Call(c, "nope"));
        }

        // UIElementsUtility.GetCurrentIMGUIContainer + real IMGUIContainer.DoOnGUI + begin/end callbacks
        var utilType = typeof(VisualElement).Assembly.GetType("UnityEngine.UIElements.UIElementsUtility");
        var getCur = utilType?.GetMethod("GetCurrentIMGUIContainer", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic);
        Emit("uitk.util.found", getCur != null);
        if (getCur != null)
        {
            Emit("uitk.util.outside", TryEval(() => getCur.Invoke(null, null) == null ? "null" : "nonnull"));

            var beginField = utilType.GetField("s_BeginContainerCallback", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
            var endField = utilType.GetField("s_EndContainerCallback", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
            var doOnGui = typeof(IMGUIContainer).GetMethod("DoOnGUI", BindingFlags.Instance | BindingFlags.NonPublic);
            if (beginField != null && endField != null && doOnGui != null)
            {
                var log = new List<string>();
                Action<IMGUIContainer> onBegin = c =>
                    log.Add($"begin:{c?.name}:cur={((IMGUIContainer)getCur.Invoke(null, null))?.name ?? "null"}");
                Action<IMGUIContainer> onEnd = c =>
                    log.Add($"end:{c?.name}:cur={((IMGUIContainer)getCur.Invoke(null, null))?.name ?? "null"}");
                var prevBegin = beginField.GetValue(null) as Action<IMGUIContainer>;
                var prevEnd = endField.GetValue(null) as Action<IMGUIContainer>;
                beginField.SetValue(null, prevBegin + onBegin);
                endField.SetValue(null, prevEnd + onEnd);
                var owner = ScriptableObject.CreateInstance<UitkNavProbeWindow>();
                try
                {
                    owner.Show();
                    var container = new IMGUIContainer { name = "ProbeIMGUI" };
                    owner.rootVisualElement.Add(container);
                    Action handler = () =>
                        log.Add($"in:cur={((IMGUIContainer)getCur.Invoke(null, null))?.name ?? "null"}");
                    var ev = new Event { type = EventType.Layout };
                    var parms = doOnGui.GetParameters();
                    if (parms.Length == 7 && parms[1].ParameterType == typeof(Matrix4x4))
                        doOnGui.Invoke(container, new object[] { ev, Matrix4x4.identity, new Rect(0, 0, 100, 100), false, new Rect(0, 0, 100, 100), handler, false });
                    else if (parms.Length == 7 && parms[1].ParameterType == typeof(Vector2))
                        doOnGui.Invoke(container, new object[] { ev, Vector2.zero, new Rect(0, 0, 100, 100), false, new Rect(0, 0, 100, 100), handler, false });
                    Emit("uitk.util.doOnGui", string.Join(";", log));
                    Emit("uitk.util.afterDoOnGui", getCur.Invoke(null, null) == null ? "null" : "nonnull");
                }
                finally
                {
                    owner.Close();
                    if (owner != null) UnityEngine.Object.DestroyImmediate(owner);
                    beginField.SetValue(null, prevBegin);
                    endField.SetValue(null, prevEnd);
                }
            }
        }
    }
}

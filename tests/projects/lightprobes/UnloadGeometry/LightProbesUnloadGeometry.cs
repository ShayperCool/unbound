using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using Unity.Collections;
using UnityEngine;
using UnityEngine.LowLevel;
using UnityEngine.PlayerLoop;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;

/// <summary>
/// Control witness for LightProbes unload/async interaction, active-scene unload switch,
/// unload guards, coplanar/thin/single-scene-duplicate queries, and Lightmapping.Tetrahedralize
/// deduplication & edge cases on Unity 6000.0.71f1.
/// Writes deterministic JSON lines to LIGHT_PROBES_UNLOAD_GEO_OUT, ending with {"k":"complete","v":true}.
/// </summary>
public class LightProbesUnloadGeometry : MonoBehaviour
{
    struct BeforeMainJobs { }
    struct AfterMainJobs { }
    struct BeforePreload { }
    struct AfterPreload { }
    struct BeforeUpdate { }

    static string s_Out;
    static string s_Phase = "none";
    static readonly List<string> s_Events = new List<string>();
    static readonly List<string> s_TetDoneEvents = new List<string>();
    static int s_DoneCount;
    static PlayerLoopSystem s_SavedLoop;
    static bool s_LoopInstalled;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.BeforeSceneLoad)]
    static void Subscribe()
    {
        s_Out = Environment.GetEnvironmentVariable("LIGHT_PROBES_UNLOAD_GEO_OUT");
        if (string.IsNullOrEmpty(s_Out)) return;
        File.WriteAllText(s_Out, "");
        LightProbes.needsRetetrahedralization += () => s_Events.Add($"{s_Phase}:needsRetet");
        LightProbes.tetrahedralizationCompleted += () =>
        {
            s_DoneCount++;
            var lp = LightmapSettings.lightProbes;
            int cnt = lp != null ? lp.count : -1;
            int cells = lp != null ? lp.cellCount : -1;
            s_TetDoneEvents.Add($"{s_Phase}:tetDone({cnt}/{cells})");
        };
        SceneManager.sceneUnloaded += s =>
            s_Events.Add($"{s_Phase}:sceneUnloaded({s.name},cnt={SceneManager.sceneCount},loaded={SceneManager.loadedSceneCount},valid={s.IsValid()},isLoaded={s.isLoaded})");
        SceneManager.activeSceneChanged += (a, b) =>
        {
            var lp = LightmapSettings.lightProbes;
            s_Events.Add($"{s_Phase}:activeChanged({a.name}->{b.name},globalSelf={(lp != null ? lp.countSelf.ToString(CultureInfo.InvariantCulture) : "null")})");
        };
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Spawn()
    {
        if (string.IsNullOrEmpty(s_Out)) return;
        var go = new GameObject("LightProbesUnloadGeometry");
        DontDestroyOnLoad(go);
        go.AddComponent<LightProbesUnloadGeometry>();
    }

    static void InstallPhaseMarkers()
    {
        if (s_LoopInstalled) return;
        s_SavedLoop = PlayerLoop.GetCurrentPlayerLoop();
        var loop = s_SavedLoop;
        var phases = (PlayerLoopSystem[])loop.subSystemList.Clone();
        for (int i = 0; i < phases.Length; i++)
        {
            if (phases[i].type == typeof(EarlyUpdate))
            {
                var subs = new List<PlayerLoopSystem>(phases[i].subSystemList);
                int jIdx = subs.FindIndex(s => s.type == typeof(EarlyUpdate.ExecuteMainThreadJobs));
                if (jIdx >= 0)
                {
                    subs.Insert(jIdx, new PlayerLoopSystem { type = typeof(BeforeMainJobs), updateDelegate = () => s_Phase = "MainJobs" });
                    subs.Insert(jIdx + 2, new PlayerLoopSystem { type = typeof(AfterMainJobs), updateDelegate = () => s_Phase = "AfterMainJobs" });
                }
                int pIdx = subs.FindIndex(s => s.type == typeof(EarlyUpdate.UpdatePreloading));
                if (pIdx >= 0)
                {
                    subs.Insert(pIdx, new PlayerLoopSystem { type = typeof(BeforePreload), updateDelegate = () => s_Phase = "Preload" });
                    subs.Insert(pIdx + 2, new PlayerLoopSystem { type = typeof(AfterPreload), updateDelegate = () => s_Phase = "AfterPreload" });
                }
                phases[i].subSystemList = subs.ToArray();
            }
            else if (phases[i].type == typeof(Update))
            {
                var subs = new List<PlayerLoopSystem>(phases[i].subSystemList);
                int idx = subs.FindIndex(s => s.type == typeof(Update.ScriptRunBehaviourUpdate));
                if (idx >= 0)
                    subs.Insert(idx, new PlayerLoopSystem { type = typeof(BeforeUpdate), updateDelegate = () => s_Phase = "Update" });
                phases[i].subSystemList = subs.ToArray();
            }
        }
        loop.subSystemList = phases;
        PlayerLoop.SetPlayerLoop(loop);
        s_LoopInstalled = true;
    }

    static void RestoreLoop()
    {
        if (!s_LoopInstalled) return;
        PlayerLoop.SetPlayerLoop(s_SavedLoop);
        s_LoopInstalled = false;
    }

    static string F4(float v) => MathF.Round(v, 4).ToString("0.####", CultureInfo.InvariantCulture);
    static string JsonStr(string s) => "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", " ") + "\"";

    static void Record(string key, string value)
    {
        if (string.IsNullOrEmpty(s_Out)) return;
        File.AppendAllText(s_Out, "{\"k\":" + JsonStr(key) + ",\"v\":" + JsonStr(value) + "}\n");
    }

    static Vector3[] Shift(Vector3[] src, Vector3 delta)
    {
        var dst = new Vector3[src.Length];
        for (int i = 0; i < src.Length; i++) dst[i] = src[i] + delta;
        return dst;
    }

    static string FormatPositions(Vector3[] pts) =>
        string.Join(" ", pts.Select(p => $"{F4(p.x)},{F4(p.y)},{F4(p.z)}"));

    IEnumerator Start()
    {
        InstallPhaseMarkers();
        for (int i = 0; i < 3; i++) yield return null;

        // --- Part 1: Lightmapping.Tetrahedralize edge cases & deduplication ---
        var tetra = new[] { Vector3.zero, new Vector3(2, 0, 0), new Vector3(0, 2, 0), new Vector3(0, 0, 2) };
        void RecordLm(string name, Vector3[] input, bool recordPositions = false)
        {
            UnityEditor.Lightmapping.Tetrahedralize(input, out var indices, out var positions);
            Record("lm." + name + ".counts", $"{positions.Length} {indices.Length / 4}");
            if (recordPositions)
                Record("lm." + name + ".positions", FormatPositions(positions));
        }

        RecordLm("null", null);
        RecordLm("empty", Array.Empty<Vector3>());
        RecordLm("1pt", new[] { Vector3.zero });
        RecordLm("3pt", new[] { Vector3.zero, Vector3.right, Vector3.up });
        RecordLm("4dup", new[] { Vector3.zero, Vector3.zero, Vector3.zero, Vector3.zero });
        RecordLm("collinear", new[] { Vector3.zero, new Vector3(1, 0, 0), new Vector3(2, 0, 0), new Vector3(3, 0, 0) });
        RecordLm("coplanar", new[] { Vector3.zero, new Vector3(2, 0, 0), new Vector3(0, 0, 2), new Vector3(2, 0, 2), new Vector3(1, 0, 1) });
        RecordLm("dup_near", tetra.Concat(new[] { new Vector3(0.049f, 0, 0) }).ToArray(), true);
        RecordLm("dup_threshold", tetra.Concat(new[] { new Vector3(0.05f, 0, 0) }).ToArray(), true);
        RecordLm("dup_beyond", tetra.Concat(new[] { new Vector3(0.051f, 0, 0) }).ToArray(), true);
        RecordLm("dup_chain", tetra.Concat(new[] { new Vector3(0.04f, 0, 0), new Vector3(0.08f, 0, 0) }).ToArray(), true);
        RecordLm("thin_1e4", new[] { Vector3.zero, new Vector3(2, 0, 0), new Vector3(0, 0, 2), new Vector3(0.5f, 0.0001f, 0.5f) });

        // Large (> 64) layout exercising spatial-hash deduplication with chain + distant duplicates.
        var large = new List<Vector3>();
        for (int ix = 0; ix < 4; ix++)
        for (int iy = 0; iy < 4; iy++)
        for (int iz = 0; iz < 5; iz++)
            large.Add(new Vector3(ix * 1.0f, iy * 1.0f, iz * 1.0f)); // 80 unique points
        large.Add(new Vector3(0.04f, 0f, 0f)); // dup of (0,0,0)
        large.Add(new Vector3(0.08f, 0f, 0f)); // chained dup of (0.04,0,0)
        large.Add(new Vector3(3.0f, 3.0f, 4.0f + 0.049f)); // dup of last
        large.Add(new Vector3(3.0f, 3.0f, 4.0f + 0.051f)); // chained dup of discarded 4.049f
        UnityEditor.Lightmapping.Tetrahedralize(large.ToArray(), out var largeIdx, out var largePos);
        Record("lm.large_dedup.pos_count", largePos.Length.ToString(CultureInfo.InvariantCulture));
        Record("lm.large_dedup.has_cells", (largeIdx.Length > 0 && largeIdx.Length % 4 == 0).ToString());
        Record("lm.large_dedup.last_pos", FormatPositions(new[] { largePos[largePos.Length - 1] }));

        // --- Part 2: UnloadSceneAsync immediate state, guards, & UnloadSceneAsync + TetrahedralizeAsync ---
        var mainScene = SceneManager.GetActiveScene();
        var load1 = SceneManager.LoadSceneAsync("Extra", LoadSceneMode.Additive);
        while (!load1.isDone) yield return null;
        LightProbes.Tetrahedralize();
        yield return null;

        s_Events.Clear();
        int done0 = s_DoneCount;
        var extra1 = SceneManager.GetSceneByName("Extra");
        var extra1Shared = LightProbes.GetSharedLightProbesForScene(extra1);
        var op1 = SceneManager.UnloadSceneAsync(extra1);
        op1.completed += _ => s_Events.Add($"{s_Phase}:op.completed");

        Record("unload.immediate.state",
            $"cnt={SceneManager.sceneCount} loaded={SceneManager.loadedSceneCount} valid={extra1.IsValid()} isLoaded={extra1.isLoaded} sharedSame={ReferenceEquals(LightProbes.GetSharedLightProbesForScene(extra1), extra1Shared)}");

        // Double unload on same unloading scene & last-loaded-scene guard.
        Record("unload.guard.double_unload_null", (SceneManager.UnloadSceneAsync(extra1) == null).ToString());
        Record("unload.guard.last_scene_null", (SceneManager.UnloadSceneAsync(mainScene) == null).ToString());
        bool setActiveThrew = false;
        try { SceneManager.SetActiveScene(extra1); }
        catch (ArgumentException) { setActiveThrew = true; }
        Record("unload.guard.set_active_unloading_threw", setActiveThrew.ToString());

        // TetrahedralizeAsync right after UnloadSceneAsync (before UpdatePreloading integrates).
        s_TetDoneEvents.Clear();
        LightProbes.TetrahedralizeAsync();
        for (int g = 0; g < 60 && (!op1.isDone || s_DoneCount == done0); g++) yield return null;
        Record("async_unload.unload_then_async.unload_events", string.Join(" | ", s_Events));
        Record("async_unload.unload_then_async.async_events", string.Join(" | ", s_TetDoneEvents));
        Record("async_unload.unload_then_async.counts", $"{LightmapSettings.lightProbes.count} {LightmapSettings.lightProbes.cellCount}");
        LightProbes.Tetrahedralize();
        yield return null;

        // TetrahedralizeAsync BEFORE UnloadSceneAsync on the same frame.
        var load2 = SceneManager.LoadSceneAsync("Extra", LoadSceneMode.Additive);
        while (!load2.isDone) yield return null;
        yield return null;
        s_Events.Clear();
        s_TetDoneEvents.Clear();
        done0 = s_DoneCount;
        LightProbes.TetrahedralizeAsync();
        var op2 = SceneManager.UnloadSceneAsync("Extra");
        op2.completed += _ => s_Events.Add($"{s_Phase}:op.completed");
        for (int g = 0; g < 60 && (!op2.isDone || s_DoneCount == done0); g++) yield return null;
        Record("async_unload.async_then_unload.unload_events", string.Join(" | ", s_Events));
        Record("async_unload.async_then_unload.async_events", string.Join(" | ", s_TetDoneEvents));
        Record("async_unload.async_then_unload.counts", $"{LightmapSettings.lightProbes.count} {LightmapSettings.lightProbes.cellCount}");
        LightProbes.Tetrahedralize();
        yield return null;

        // TetrahedralizeAsync (+10) followed by synchronous Tetrahedralize (+30) on the same frame:
        // sync completes immediately, and the earlier queued async still completes in MainJobs.
        var load3 = SceneManager.LoadSceneAsync("Extra", LoadSceneMode.Additive);
        while (!load3.isDone) yield return null;
        var extra3 = SceneManager.GetSceneByName("Extra");
        var extra3Inst = LightProbes.GetInstantiatedLightProbesForScene(extra3);
        var eOrig = extra3Inst.GetPositionsSelf();
        extra3Inst.SetPositionsSelf(Shift(eOrig, new Vector3(10f, 0f, 0f)), true);
        s_Events.Clear();
        done0 = s_DoneCount;
        LightProbes.TetrahedralizeAsync();
        extra3Inst.SetPositionsSelf(Shift(eOrig, new Vector3(30f, 0f, 0f)), true);
        LightProbes.Tetrahedralize();
        Record("async_unload.async_then_sync.after_sync", $"{s_DoneCount - done0} {F4(LightmapSettings.lightProbes.positions[18].x)}");
        for (int g = 0; g < 15 && s_DoneCount - done0 < 2; g++) yield return null;
        Record("async_unload.async_then_sync.after_wait", $"{s_DoneCount - done0} {F4(LightmapSettings.lightProbes.positions[18].x)}");
        var op3 = SceneManager.UnloadSceneAsync(extra3);
        while (!op3.isDone) yield return null;
        LightProbes.Tetrahedralize();
        yield return null;

        // --- Part 3: UnloadSceneAsync of ACTIVE scene ---
        var load4 = SceneManager.LoadSceneAsync("Extra", LoadSceneMode.Additive);
        while (!load4.isDone) yield return null;
        var extra4 = SceneManager.GetSceneByName("Extra");
        var mainShared = LightProbes.GetSharedLightProbesForScene(mainScene);
        var extra4Shared = LightProbes.GetSharedLightProbesForScene(extra4);
        SceneManager.SetActiveScene(extra4);
        yield return null;
        s_Events.Clear();
        var op4 = SceneManager.UnloadSceneAsync(extra4);
        op4.completed += _ => s_Events.Add($"{s_Phase}:op.completed");
        Record("unload.active.immediate",
            $"active={SceneManager.GetActiveScene().name} globalIsMain={ReferenceEquals(LightmapSettings.lightProbes, mainShared)} valid={extra4.IsValid()} isLoaded={extra4.isLoaded} sharedIsExtra={ReferenceEquals(LightProbes.GetSharedLightProbesForScene(extra4), extra4Shared)}");
        while (!op4.isDone) yield return null;
        Record("unload.active.events", string.Join(" | ", s_Events));
        Record("unload.active.after", $"valid={extra4.IsValid()} sharedNull={LightProbes.GetSharedLightProbesForScene(extra4) == null}");
        LightProbes.Tetrahedralize();
        yield return null;

        // --- Part 4: Coplanar (0-cell), thin tetrahedra, and single-scene duplicate queries ---
        var mainInst = LightProbes.GetInstantiatedLightProbesForScene(mainScene);
        var origMain = mainInst.GetPositionsSelf();
        var coplanar = new Vector3[origMain.Length];
        for (int i = 0; i < coplanar.Length; i++) coplanar[i] = new Vector3(i * 1.0f, 0f, (i % 3) * 1.0f);
        Record("coplanar.set_ok", mainInst.SetPositionsSelf(coplanar, false).ToString());
        LightProbes.Tetrahedralize();
        var lpNow = LightmapSettings.lightProbes;
        var flatSh = new SphericalHarmonicsL2[lpNow.count];
        for (int i = 0; i < flatSh.Length; i++) flatSh[i][0, 0] = 8f;
        lpNow.bakedProbes = flatSh;
        float amb = RenderSettings.ambientProbe[0, 0];
        LightProbes.GetInterpolatedProbe(coplanar[0], null, out var cpInterp);
        var cpArr = new SphericalHarmonicsL2[1];
        var cpOcc = new Vector4[1];
        LightProbes.CalculateInterpolatedLightAndOcclusionProbes(new[] { coplanar[0] }, cpArr, cpOcc);
        int cpHint = 0;
        SphericalHarmonicsL2 cpQSh;
        Vector4 cpQOcc;
        using (var q = new LightProbesQuery(Allocator.Temp))
            q.CalculateInterpolatedLightAndOcclusionProbe(coplanar[0], ref cpHint, out cpQSh, out cpQOcc);
        Record("coplanar.counts", $"{lpNow.count} {lpNow.cellCount}");
        Record("coplanar.interp_is_ambient", (MathF.Abs(cpInterp[0, 0] - amb) < 1e-6f).ToString());
        Record("coplanar.calc_is_ambient", (MathF.Abs(cpArr[0][0, 0] - amb) < 1e-6f).ToString());
        Record("coplanar.calc_occ", $"{F4(cpOcc[0].x)} {F4(cpOcc[0].y)} {F4(cpOcc[0].z)} {F4(cpOcc[0].w)}");
        Record("coplanar.query_hint", cpHint.ToString(CultureInfo.InvariantCulture));
        Record("coplanar.query_is_ambient", (MathF.Abs(cpQSh[0, 0] - amb) < 1e-6f).ToString());
        Record("coplanar.query_occ", $"{F4(cpQOcc.x)} {F4(cpQOcc.y)} {F4(cpQOcc.z)} {F4(cpQOcc.w)}");

        // Thin near-planar set (one point lifted 1e-4) builds valid cells and interpolates 8f.
        var thin = (Vector3[])coplanar.Clone();
        thin[1] = new Vector3(1f, 0.0001f, 1f);
        mainInst.SetPositionsSelf(thin, false);
        LightProbes.Tetrahedralize();
        lpNow = LightmapSettings.lightProbes;
        lpNow.bakedProbes = flatSh;
        var thinPt = (thin[0] + thin[1] + thin[2] + thin[3]) * 0.25f;
        LightProbes.GetInterpolatedProbe(thinPt, null, out var thinInterp);
        int thinHint = -1;
        SphericalHarmonicsL2 thinQSh;
        using (var q = new LightProbesQuery(Allocator.Temp))
            q.CalculateInterpolatedLightAndOcclusionProbe(thinPt, ref thinHint, out thinQSh, out _);
        Record("thin.has_cells", (lpNow.cellCount > 0).ToString());
        Record("thin.interp_sh", F4(thinInterp[0, 0]));
        Record("thin.query_has_cell", (thinHint >= 0).ToString());
        Record("thin.query_sh", F4(thinQSh[0, 0]));

        // Single-scene duplicate positions (checkForDuplicatePositions = false) do not deduplicate within one scene.
        var singleDup = (Vector3[])origMain.Clone();
        singleDup[1] = singleDup[0] + new Vector3(0.01f, 0f, 0f);
        Record("single_dup.set_ok", mainInst.SetPositionsSelf(singleDup, false).ToString());
        LightProbes.Tetrahedralize();
        Record("single_dup.counts", $"{LightmapSettings.lightProbes.count} {mainInst.countSelf}");

        RestoreLoop();
        string output = s_Out;
        s_Out = null;
        File.AppendAllText(output, "{\"k\":\"complete\",\"v\":true}\n");
        Debug.Log("light probes unload/geometry witness written to " + output);
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }
}

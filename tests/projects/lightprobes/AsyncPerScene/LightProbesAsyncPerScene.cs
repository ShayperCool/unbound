using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using Unity.Collections;
using UnityEngine;
using UnityEngine.LowLevel;
using UnityEngine.PlayerLoop;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;

/// <summary>
/// Control witness for light-probe runtime parity on Unity 6000.0.71f1:
/// 1) Active empty scene behavior (LightmapSettings.lightProbes == null while active, query behavior).
/// 2) LightProbes.TetrahedralizeAsync completion phase (EarlyUpdate.ExecuteMainThreadJobs) and
///    active-scene LightmapSettings.lightProbes switching.
/// 3) LightProbes.GetInstantiatedLightProbesForScene cloning and SetPositionsSelf isolation.
/// 4) LightProbes.TetrahedralizeAsync call-time snapshot vs post-call SetPositionsSelf mutation.
/// 5) Runtime duplicate-probe deduplication (< 0.05m vs >= 0.05m) and shared-scene reference counting.
/// Writes deterministic JSON lines to LIGHT_PROBES_ASYNC_OUT, ending with {"k":"complete","v":true}.
/// </summary>
public class LightProbesAsyncPerScene : MonoBehaviour
{
    struct BeforeExecuteMainThreadJobs { }
    struct AfterExecuteMainThreadJobs { }
    struct BeforeScriptUpdate { }

    static string s_Out;
    static string s_Phase = "none";
    static int s_NeedsCount;
    static int s_DoneCount;
    static int s_UpdatedCount;
    static string s_LastDonePhase = "none";
    static int s_LastDoneCount = -1;
    static int s_LastDoneCells = -1;
    static PlayerLoopSystem s_SavedLoop;
    static bool s_LoopInstalled;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.BeforeSceneLoad)]
    static void Subscribe()
    {
        s_Out = Environment.GetEnvironmentVariable("LIGHT_PROBES_ASYNC_OUT");
        if (string.IsNullOrEmpty(s_Out)) return;
        File.WriteAllText(s_Out, "");
        LightProbes.needsRetetrahedralization += OnNeeds;
        LightProbes.tetrahedralizationCompleted += OnDone;
        LightProbes.lightProbesUpdated += OnUpdated;
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Spawn()
    {
        if (string.IsNullOrEmpty(s_Out)) return;
        var go = new GameObject("LightProbesAsyncPerScene");
        DontDestroyOnLoad(go);
        go.AddComponent<LightProbesAsyncPerScene>();
    }

    static void OnNeeds() => s_NeedsCount++;
    static void OnUpdated() => s_UpdatedCount++;
    static void OnDone()
    {
        s_DoneCount++;
        s_LastDonePhase = s_Phase;
        var lp = LightmapSettings.lightProbes;
        s_LastDoneCount = lp != null ? lp.count : -1;
        s_LastDoneCells = lp != null ? lp.cellCount : -1;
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
                int idx = subs.FindIndex(s => s.type == typeof(EarlyUpdate.ExecuteMainThreadJobs));
                if (idx >= 0)
                {
                    subs.Insert(idx, new PlayerLoopSystem
                    {
                        type = typeof(BeforeExecuteMainThreadJobs),
                        updateDelegate = () => s_Phase = "EarlyUpdate.ExecuteMainThreadJobs",
                    });
                    subs.Insert(idx + 2, new PlayerLoopSystem
                    {
                        type = typeof(AfterExecuteMainThreadJobs),
                        updateDelegate = () => s_Phase = "EarlyUpdate.AfterExecuteMainThreadJobs",
                    });
                    phases[i].subSystemList = subs.ToArray();
                }
            }
            else if (phases[i].type == typeof(Update))
            {
                var subs = new List<PlayerLoopSystem>(phases[i].subSystemList);
                int idx = subs.FindIndex(s => s.type == typeof(Update.ScriptRunBehaviourUpdate));
                if (idx >= 0)
                {
                    subs.Insert(idx, new PlayerLoopSystem
                    {
                        type = typeof(BeforeScriptUpdate),
                        updateDelegate = () => s_Phase = "Update",
                    });
                    phases[i].subSystemList = subs.ToArray();
                }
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

    static string Counts(LightProbes lp) =>
        lp == null ? "null" : $"{lp.count} {lp.countSelf} {lp.cellCount} {lp.cellCountSelf}";

    static Vector3[] Shift(Vector3[] src, Vector3 delta)
    {
        var dst = new Vector3[src.Length];
        for (int i = 0; i < src.Length; i++) dst[i] = src[i] + delta;
        return dst;
    }

    IEnumerator Start()
    {
        InstallPhaseMarkers();
        for (int i = 0; i < 3; i++) yield return null;

        var mainScene = SceneManager.GetActiveScene();
        var mainInside = new Vector3(-0.5f, 1.0f, 0.0f);
        var extraInside = new Vector3(5.0f, 1.2f, 0.0f);

        // --- Part 1: Active empty scene & invalid/empty scene lookups ---
        var mainShared0 = LightProbes.GetSharedLightProbesForScene(mainScene);
        var mainOrigPos = mainShared0.GetPositionsSelf();
        LightProbes.GetInterpolatedProbe(mainInside, null, out var shMainBaseline);
        var ambientDC = RenderSettings.ambientProbe[0, 0];

        Record("part1.main.counts", Counts(LightmapSettings.lightProbes));
        Record("part1.main.shared_is_global", ReferenceEquals(mainShared0, LightmapSettings.lightProbes).ToString());
        Record("part1.invalid.shared", (LightProbes.GetSharedLightProbesForScene(default) == null).ToString());
        Record("part1.invalid.instantiated", (LightProbes.GetInstantiatedLightProbesForScene(default) == null).ToString());

        var emptyScene = SceneManager.CreateScene("EmptyActive");
        Record("part1.empty.shared", (LightProbes.GetSharedLightProbesForScene(emptyScene) == null).ToString());
        Record("part1.empty.instantiated", (LightProbes.GetInstantiatedLightProbesForScene(emptyScene) == null).ToString());

        int needsBefore = s_NeedsCount, updatedBefore = s_UpdatedCount;
        SceneManager.SetActiveScene(emptyScene);
        Record("part1.empty_active.global_is_null", (LightmapSettings.lightProbes == null).ToString());
        Record("part1.empty_active.needs_delta", (s_NeedsCount - needsBefore).ToString());
        Record("part1.empty_active.updated_delta", (s_UpdatedCount - updatedBefore).ToString());

        LightProbes.GetInterpolatedProbe(mainInside, null, out var shWhileEmptyActive);
        Record("part1.empty_active.interp_matches_main", (MathF.Abs(shWhileEmptyActive[0, 0] - shMainBaseline[0, 0]) < 1e-6f).ToString());
        Record("part1.empty_active.interp_matches_ambient", (MathF.Abs(shWhileEmptyActive[0, 0] - ambientDC) < 1e-6f).ToString());

        var calcSh = new SphericalHarmonicsL2[1];
        var calcOcc = new Vector4[1];
        LightProbes.CalculateInterpolatedLightAndOcclusionProbes(new[] { mainInside }, calcSh, calcOcc);
        Record("part1.empty_active.calc_matches_main", (MathF.Abs(calcSh[0][0, 0] - shMainBaseline[0, 0]) < 1e-6f).ToString());
        Record("part1.empty_active.calc_occ", $"{F4(calcOcc[0].x)} {F4(calcOcc[0].y)} {F4(calcOcc[0].z)} {F4(calcOcc[0].w)}");

        using (var query = new LightProbesQuery(Allocator.Temp))
        {
            int hint = -1;
            query.CalculateInterpolatedLightAndOcclusionProbe(mainInside, ref hint, out var qSh, out var qOcc);
            Record("part1.empty_active.query_has_cell", (hint >= 0).ToString());
            Record("part1.empty_active.query_matches_main", (MathF.Abs(qSh[0, 0] - shMainBaseline[0, 0]) < 1e-6f).ToString());
        }

        needsBefore = s_NeedsCount; updatedBefore = s_UpdatedCount;
        SceneManager.SetActiveScene(mainScene);
        Record("part1.main_reactivated.global_is_shared0", ReferenceEquals(LightmapSettings.lightProbes, mainShared0).ToString());
        Record("part1.main_reactivated.needs_delta", (s_NeedsCount - needsBefore).ToString());
        Record("part1.main_reactivated.updated_delta", (s_UpdatedCount - updatedBefore).ToString());

        var unloadEmpty = SceneManager.UnloadSceneAsync(emptyScene);
        while (unloadEmpty != null && !unloadEmpty.isDone) yield return null;
        yield return null;

        // --- Part 2: TetrahedralizeAsync timing (EarlyUpdate.ExecuteMainThreadJobs) ---
        needsBefore = s_NeedsCount;
        var loadExtra = SceneManager.LoadSceneAsync("Extra", LoadSceneMode.Additive);
        while (!loadExtra.isDone) yield return null;
        var extraScene = SceneManager.GetSceneByName("Extra");
        Record("part2.additive.needs_delta", (s_NeedsCount - needsBefore).ToString());
        Record("part2.additive.counts_before_async", Counts(LightmapSettings.lightProbes));

        int doneBefore = s_DoneCount;
        s_LastDonePhase = "none";
        LightProbes.TetrahedralizeAsync();
        // Immediately after call (same frame, Update): not completed yet, counts unchanged.
        Record("part2.async.immediate_done_delta", (s_DoneCount - doneBefore).ToString());
        Record("part2.async.immediate_counts", Counts(LightmapSettings.lightProbes));
        using (var qBefore = new LightProbesQuery(Allocator.Temp))
        {
            int hint = -1;
            qBefore.CalculateInterpolatedLightAndOcclusionProbe(extraInside, ref hint, out _, out _);
            Record("part2.async.immediate_extra_hint", hint.ToString());
        }

        int guard = 0;
        while (s_DoneCount == doneBefore && guard++ < 600) yield return null;
        Record("part2.async.completed", (s_DoneCount - doneBefore).ToString());
        Record("part2.async.phase", s_LastDonePhase);
        Record("part2.async.done_counts", $"{s_LastDoneCount} {s_LastDoneCells}");
        Record("part2.async.counts_after", Counts(LightmapSettings.lightProbes));
        using (var qAfter = new LightProbesQuery(Allocator.Temp))
        {
            int hint = -1;
            qAfter.CalculateInterpolatedLightAndOcclusionProbe(extraInside, ref hint, out _, out _);
            Record("part2.async.after_extra_has_cell", (hint >= 0).ToString());
        }

        // Active scene switching to Extra while combined: LightmapSettings.lightProbes switches to Extra's!
        SceneManager.SetActiveScene(extraScene);
        var extraShared0 = LightProbes.GetSharedLightProbesForScene(extraScene);
        Record("part2.extra_active.global_is_extra_shared", ReferenceEquals(LightmapSettings.lightProbes, extraShared0).ToString());
        Record("part2.extra_active.global_counts", Counts(LightmapSettings.lightProbes));
        SceneManager.SetActiveScene(mainScene);
        Record("part2.main_active_again.global_is_main_shared", ReferenceEquals(LightmapSettings.lightProbes, mainShared0).ToString());

        var unloadExtra = SceneManager.UnloadSceneAsync(extraScene);
        while (!unloadExtra.isDone) yield return null;
        LightProbes.Tetrahedralize();
        yield return null;

        // --- Part 3: GetInstantiatedLightProbesForScene cloning & SetPositionsSelf isolation ---
        needsBefore = s_NeedsCount; updatedBefore = s_UpdatedCount;
        var mainInst1 = LightProbes.GetInstantiatedLightProbesForScene(mainScene);
        Record("part3.inst1.not_null", (mainInst1 != null).ToString());
        Record("part3.inst1.same_as_shared0", ReferenceEquals(mainInst1, mainShared0).ToString());
        Record("part3.inst1.is_global", ReferenceEquals(LightmapSettings.lightProbes, mainInst1).ToString());
        Record("part3.inst1.needs_delta", (s_NeedsCount - needsBefore).ToString());
        Record("part3.inst1.updated_delta", (s_UpdatedCount - updatedBefore).ToString());
        Record("part3.inst1.counts", Counts(mainInst1));

        var mainSharedAfter = LightProbes.GetSharedLightProbesForScene(mainScene);
        Record("part3.shared_after.same_as_shared0", ReferenceEquals(mainSharedAfter, mainShared0).ToString());
        Record("part3.shared_after.same_as_inst1", ReferenceEquals(mainSharedAfter, mainInst1).ToString());

        needsBefore = s_NeedsCount; updatedBefore = s_UpdatedCount;
        var mainInst2 = LightProbes.GetInstantiatedLightProbesForScene(mainScene);
        Record("part3.inst2.same_as_inst1", ReferenceEquals(mainInst2, mainInst1).ToString());
        Record("part3.inst2.needs_delta", (s_NeedsCount - needsBefore).ToString());
        Record("part3.inst2.updated_delta", (s_UpdatedCount - updatedBefore).ToString());

        // SetPositionsSelf on inst1: isolates from shared0 and raises needsRetetrahedralization.
        needsBefore = s_NeedsCount;
        bool shiftOk = mainInst1.SetPositionsSelf(Shift(mainOrigPos, new Vector3(10f, 0f, 0f)), true);
        Record("part3.setpos.ok", shiftOk.ToString());
        Record("part3.setpos.needs_delta", (s_NeedsCount - needsBefore).ToString());
        Record("part3.setpos.shared0_x0", F4(mainShared0.GetPositionsSelf()[0].x));
        Record("part3.setpos.inst1_x0", F4(mainInst1.GetPositionsSelf()[0].x));
        Record("part3.setpos.global_x0_before_tet", F4(LightmapSettings.lightProbes.positions[0].x));
        LightProbes.Tetrahedralize();
        Record("part3.setpos.global_x0_after_tet", F4(LightmapSettings.lightProbes.positions[0].x));

        // Validation controls: wrong length and duplicate check.
        needsBefore = s_NeedsCount;
        bool wrongLen = mainInst1.SetPositionsSelf(new[] { Vector3.zero }, false);
        Record("part3.setpos.wrong_len", wrongLen.ToString());
        Record("part3.setpos.wrong_len_needs_delta", (s_NeedsCount - needsBefore).ToString());
        var dupPos = (Vector3[])mainOrigPos.Clone();
        dupPos[1] = dupPos[0] + new Vector3(0.01f, 0f, 0f);
        needsBefore = s_NeedsCount;
        bool dupChecked = mainInst1.SetPositionsSelf(dupPos, true);
        Record("part3.setpos.dup_checked", dupChecked.ToString());
        Record("part3.setpos.dup_checked_needs_delta", (s_NeedsCount - needsBefore).ToString());
        // Restore mainInst1 to original positions.
        mainInst1.SetPositionsSelf(mainOrigPos, true);
        LightProbes.Tetrahedralize();

        // --- Part 4: TetrahedralizeAsync call-time snapshot vs post-call SetPositionsSelf ---
        var loadExtra2 = SceneManager.LoadSceneAsync("Extra", LoadSceneMode.Additive);
        while (!loadExtra2.isDone) yield return null;
        var extraScene2 = SceneManager.GetSceneByName("Extra");
        var extraShared2 = LightProbes.GetSharedLightProbesForScene(extraScene2);
        var extraOrigPos = extraShared2.GetPositionsSelf();
        var extraInst = LightProbes.GetInstantiatedLightProbesForScene(extraScene2);
        Record("part4.extra_inst.same_as_shared", ReferenceEquals(extraInst, extraShared2).ToString());

        // Set extraInst to +20, call TetrahedralizeAsync (snapshots +20), then immediately set to +50!
        extraInst.SetPositionsSelf(Shift(extraOrigPos, new Vector3(20f, 0f, 0f)), true);
        doneBefore = s_DoneCount;
        s_LastDonePhase = "none";
        LightProbes.TetrahedralizeAsync();
        extraInst.SetPositionsSelf(Shift(extraOrigPos, new Vector3(50f, 0f, 0f)), true);
        guard = 0;
        while (s_DoneCount == doneBefore && guard++ < 600) yield return null;
        var posAfterSnap = LightmapSettings.lightProbes.positions;
        Record("part4.snapshot.phase", s_LastDonePhase);
        Record("part4.snapshot.count", posAfterSnap.Length.ToString());
        Record("part4.snapshot.extra_x0", F4(posAfterSnap[18].x));
        Record("part4.snapshot.extra_orig_x0", F4(extraOrigPos[0].x));
        // Control: a subsequent sync Tetrahedralize picks up the +50 mutation!
        LightProbes.Tetrahedralize();
        Record("part4.after_sync.extra_x0", F4(LightmapSettings.lightProbes.positions[18].x));

        var unloadExtra2 = SceneManager.UnloadSceneAsync(extraScene2);
        while (!unloadExtra2.isDone) yield return null;
        LightProbes.Tetrahedralize();
        yield return null;

        // --- Part 5: Runtime duplicate-probe deduplication (< 0.05m vs >= 0.05m) & refcounting ---
        needsBefore = s_NeedsCount;
        var loadMain2 = SceneManager.LoadSceneAsync("Main", LoadSceneMode.Additive);
        while (!loadMain2.isDone) yield return null;
        Scene main2 = default;
        for (int i = 0; i < SceneManager.sceneCount; i++)
        {
            var s = SceneManager.GetSceneAt(i);
            if (s.handle != mainScene.handle && s.name == "Main") { main2 = s; break; }
        }
        Record("part5.main2.needs_delta", (s_NeedsCount - needsBefore).ToString());
        var main2Shared = LightProbes.GetSharedLightProbesForScene(main2);
        Record("part5.main2.shared_is_shared0", ReferenceEquals(main2Shared, mainShared0).ToString());

        // Exact overlap (0m): deduplicated to 18 probes, 73 cells.
        LightProbes.Tetrahedralize();
        Record("part5.dup_0m.counts", Counts(LightmapSettings.lightProbes));

        // 0.04m shift (< 0.05m): still deduplicated to 18 probes!
        var main2Inst = LightProbes.GetInstantiatedLightProbesForScene(main2);
        main2Inst.SetPositionsSelf(Shift(mainOrigPos, new Vector3(0.04f, 0f, 0f)), true);
        LightProbes.Tetrahedralize();
        Record("part5.dup_004m.counts", Counts(LightmapSettings.lightProbes));

        // 0.06m shift (>= 0.05m): kept separate -> 36 probes!
        main2Inst.SetPositionsSelf(Shift(mainOrigPos, new Vector3(0.06f, 0f, 0f)), true);
        LightProbes.Tetrahedralize();
        Record("part5.dup_006m.count", LightmapSettings.lightProbes.count.ToString());

        var unloadMain2 = SceneManager.UnloadSceneAsync(main2);
        while (!unloadMain2.isDone) yield return null;
        LightProbes.Tetrahedralize();
        Record("part5.after_unload_main2.counts", Counts(LightmapSettings.lightProbes));

        // Shared refcount control: load Extra twice without instantiating either.
        needsBefore = s_NeedsCount;
        var loadE1 = SceneManager.LoadSceneAsync("Extra", LoadSceneMode.Additive);
        while (!loadE1.isDone) yield return null;
        Record("part5.shared_ref.load1_needs_delta", (s_NeedsCount - needsBefore).ToString());
        needsBefore = s_NeedsCount;
        var loadE2 = SceneManager.LoadSceneAsync("Extra", LoadSceneMode.Additive);
        while (!loadE2.isDone) yield return null;
        Record("part5.shared_ref.load2_needs_delta", (s_NeedsCount - needsBefore).ToString());
        Scene e1 = default, e2 = default;
        for (int i = 0; i < SceneManager.sceneCount; i++)
        {
            var s = SceneManager.GetSceneAt(i);
            if (s.name == "Extra") { if (!e1.IsValid()) e1 = s; else e2 = s; }
        }
        LightProbes.Tetrahedralize();
        Record("part5.shared_ref.both_counts", Counts(LightmapSettings.lightProbes));
        needsBefore = s_NeedsCount;
        var unloadE2 = SceneManager.UnloadSceneAsync(e2);
        while (!unloadE2.isDone) yield return null;
        Record("part5.shared_ref.unload_first_needs_delta", (s_NeedsCount - needsBefore).ToString());
        LightProbes.Tetrahedralize();
        Record("part5.shared_ref.after_one_unload_counts", Counts(LightmapSettings.lightProbes));
        needsBefore = s_NeedsCount;
        var unloadE1 = SceneManager.UnloadSceneAsync(e1);
        while (!unloadE1.isDone) yield return null;
        Record("part5.shared_ref.unload_second_needs_delta", (s_NeedsCount - needsBefore).ToString());
        LightProbes.Tetrahedralize();
        Record("part5.shared_ref.after_both_unload_counts", Counts(LightmapSettings.lightProbes));

        // Cross-scene SH/occlusion overwrite control: load Extra, instantiate it, move its 8 probes
        // onto Main's first 8 probe positions (+0.02 m, < 0.05 m), and verify count, SH and occlusion.
        var loadECross = SceneManager.LoadSceneAsync("Extra", LoadSceneMode.Additive);
        while (!loadECross.isDone) yield return null;
        var extraCross = SceneManager.GetSceneByName("Extra");
        var extraCrossShared = LightProbes.GetSharedLightProbesForScene(extraCross);
        float extraProbe0SH = extraCrossShared.bakedProbes[0][0, 0];
        float mainProbe0SH = mainShared0.bakedProbes[0][0, 0];
        var extraCrossInst = LightProbes.GetInstantiatedLightProbesForScene(extraCross);
        var overlapMain = new Vector3[extraCrossInst.countSelf];
        for (int i = 0; i < overlapMain.Length; i++) overlapMain[i] = mainOrigPos[i] + new Vector3(0.02f, 0f, 0f);
        extraCrossInst.SetPositionsSelf(overlapMain, true);
        LightProbes.Tetrahedralize();
        Record("part5.dup_cross.counts", Counts(LightmapSettings.lightProbes));
        Record("part5.dup_cross.main_p0_sh", F4(mainProbe0SH));
        Record("part5.dup_cross.extra_p0_sh", F4(extraProbe0SH));
        Record("part5.dup_cross.combined_p0_sh", F4(LightmapSettings.lightProbes.bakedProbes[0][0, 0]));
        var crossOcc = new Vector4[1];
        LightProbes.CalculateInterpolatedLightAndOcclusionProbes(new[] { mainOrigPos[0] }, null, crossOcc);
        Record("part5.dup_cross.combined_p0_occ", $"{F4(crossOcc[0].x)} {F4(crossOcc[0].y)} {F4(crossOcc[0].z)} {F4(crossOcc[0].w)}");
        var unloadECross = SceneManager.UnloadSceneAsync(extraCross);
        while (!unloadECross.isDone) yield return null;
        LightProbes.Tetrahedralize();

        RestoreLoop();
        string output = s_Out;
        s_Out = null;
        File.AppendAllText(output, "{\"k\":\"complete\",\"v\":true}\n");
        Debug.Log("light probes async/per-scene witness written to " + output);
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }
}

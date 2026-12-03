using System;
using System.Globalization;
using System.IO;
using Unity.Collections;
using Unity.Jobs;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

public struct StartupSingleJob : IJob
{
    public NativeArray<int> Output;
    public int Seed;
    public void Execute() => Output[0] = Seed * 3 + 1;
}

public struct StartupParallelJob : IJobParallelFor
{
    public NativeArray<int> Output;
    public int Bias;
    public void Execute(int index) => Output[index] = index + Bias;
}

[InitializeOnLoad]
public sealed class StartupImportDirtyProbe : AssetPostprocessor
{
    const string RenderersPath = "Assets/Renderers.prefab";
    const string ScriptedPath = "Assets/ImportedDirty.sdirty";
    const string YamlPath = "Assets/StartupYaml.asset";
    const string EditBoxPath = "Assets/EditBox.prefab";

    static readonly string s_Output = Environment.GetEnvironmentVariable("STARTUP_IMPORT_DIRTY_OUT");
    static int s_PlayTicks;

    static StartupImportDirtyProbe()
    {
        if (string.IsNullOrEmpty(s_Output)) return;
        EditorApplication.update += RecordInPlay;
    }

    public static void Record()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        EditorApplication.EnterPlaymode();
    }

    static void OnPostprocessAllAssets(string[] imported, string[] deleted, string[] moved,
        string[] movedFrom, bool didDomainReload)
    {
        if (string.IsNullOrEmpty(s_Output) || !didDomainReload) return;
        if (Array.IndexOf(imported, ScriptedPath) < 0) return;

        var renderers = AssetDatabase.LoadAssetAtPath<GameObject>(RenderersPath);
        var sr = renderers != null ? renderers.GetComponent<SpriteRenderer>() : null;
        var psr = renderers != null ? renderers.GetComponent<ParticleSystemRenderer>() : null;
        SaveEdit("edit.renderers.goDirty", renderers != null && EditorUtility.IsDirty(renderers));
        SaveEdit("edit.renderers.spriteDirty", sr != null && EditorUtility.IsDirty(sr));
        SaveEdit("edit.renderers.psrDirty", psr != null && EditorUtility.IsDirty(psr));

        var scriptedMain = AssetDatabase.LoadAssetAtPath<DirtyOnEnableAsset>(ScriptedPath);
        GameObject scriptedGo = null;
        SpriteRenderer scriptedSr = null;
        foreach (var obj in AssetDatabase.LoadAllAssetsAtPath(ScriptedPath))
        {
            if (obj is GameObject g) scriptedGo = g;
            else if (obj is SpriteRenderer r) scriptedSr = r;
        }
        SaveEdit("edit.scripted.loaded", scriptedMain != null && scriptedGo != null && scriptedSr != null);
        SaveEdit("edit.scripted.mainDirty", scriptedMain != null && EditorUtility.IsDirty(scriptedMain));
        SaveEdit("edit.scripted.goDirty", scriptedGo != null && EditorUtility.IsDirty(scriptedGo));
        SaveEdit("edit.scripted.srDirty", scriptedSr != null && EditorUtility.IsDirty(scriptedSr));

        var yaml = AssetDatabase.LoadAssetAtPath<StartupYamlAsset>(YamlPath);
        SaveEdit("edit.yaml.beforeDirty", yaml != null && EditorUtility.IsDirty(yaml));
        if (yaml != null)
        {
            yaml.Value = 42;
            EditorUtility.SetDirty(yaml);
        }
        SaveEdit("edit.yaml.afterDirty", yaml != null && EditorUtility.IsDirty(yaml));

        var editBox = AssetDatabase.LoadAssetAtPath<GameObject>(EditBoxPath);
        var bc = editBox != null ? editBox.GetComponent<BoxCollider>() : null;
        var mb = editBox != null ? editBox.GetComponent<StartupPrefabBehaviour>() : null;
        SaveEdit("edit.prefab.beforeDirty", (bc != null && EditorUtility.IsDirty(bc)) || (mb != null && EditorUtility.IsDirty(mb)));
        if (bc != null) bc.size = new Vector3(9f, 8f, 7f);
        if (mb != null) { mb.Tag = 77; EditorUtility.SetDirty(mb); }
        SaveEdit("edit.prefab.afterDirty", bc != null && EditorUtility.IsDirty(bc) && mb != null && EditorUtility.IsDirty(mb));

        var (single, parallelSum) = RunJobs(10, 5);
        SaveEdit("edit.job.single", single);
        SaveEdit("edit.job.parallelSum", parallelSum);
    }

    static (int Single, int ParallelSum) RunJobs(int seed, int bias)
    {
        var singleArr = new NativeArray<int>(1, Allocator.TempJob);
        var parArr = new NativeArray<int>(4, Allocator.TempJob);
        try
        {
            new StartupSingleJob { Output = singleArr, Seed = seed }.Schedule().Complete();
            new StartupParallelJob { Output = parArr, Bias = bias }.Schedule(parArr.Length, 2).Complete();
            int sum = 0;
            for (int i = 0; i < parArr.Length; i++) sum += parArr[i];
            return (singleArr[0], sum);
        }
        finally
        {
            singleArr.Dispose();
            parArr.Dispose();
        }
    }

    static void SaveEdit(string key, bool value) => SessionState.SetString("sid." + key, value ? "true" : "false");
    static void SaveEdit(string key, int value) => SessionState.SetString("sid." + key, value.ToString(CultureInfo.InvariantCulture));
    static string SavedRow(string key) => $"{{\"k\":\"{key}\",\"v\":{SessionState.GetString("sid." + key, "null")}}}";
    static string Row(string key, bool value) => $"{{\"k\":\"{key}\",\"v\":{(value ? "true" : "false")}}}";
    static string Row(string key, int value) => $"{{\"k\":\"{key}\",\"v\":{value.ToString(CultureInfo.InvariantCulture)}}}";
    static string Row(string key, string value) => $"{{\"k\":\"{key}\",\"v\":\"{value}\"}}";

    static void RecordInPlay()
    {
        if (!EditorApplication.isPlaying) return;
        if (++s_PlayTicks != 2) return;

        var renderers = AssetDatabase.LoadAssetAtPath<GameObject>(RenderersPath);
        var sr = renderers != null ? renderers.GetComponent<SpriteRenderer>() : null;
        var psr = renderers != null ? renderers.GetComponent<ParticleSystemRenderer>() : null;

        var scriptedMain = AssetDatabase.LoadAssetAtPath<DirtyOnEnableAsset>(ScriptedPath);
        GameObject scriptedGo = null;
        SpriteRenderer scriptedSr = null;
        foreach (var obj in AssetDatabase.LoadAllAssetsAtPath(ScriptedPath))
        {
            if (obj is GameObject g) scriptedGo = g;
            else if (obj is SpriteRenderer r) scriptedSr = r;
        }

        var yaml = AssetDatabase.LoadAssetAtPath<StartupYamlAsset>(YamlPath);
        var editBox = AssetDatabase.LoadAssetAtPath<GameObject>(EditBoxPath);
        var bc = editBox != null ? editBox.GetComponent<BoxCollider>() : null;
        var mb = editBox != null ? editBox.GetComponent<StartupPrefabBehaviour>() : null;
        var (single, parallelSum) = RunJobs(20, 10);

        File.WriteAllLines(Path.Combine(s_Output, "values.jsonl"), new[]
        {
            SavedRow("edit.renderers.goDirty"),
            SavedRow("edit.renderers.spriteDirty"),
            SavedRow("edit.renderers.psrDirty"),
            SavedRow("edit.scripted.loaded"),
            SavedRow("edit.scripted.mainDirty"),
            SavedRow("edit.scripted.goDirty"),
            SavedRow("edit.scripted.srDirty"),
            SavedRow("edit.yaml.beforeDirty"),
            SavedRow("edit.yaml.afterDirty"),
            SavedRow("edit.prefab.beforeDirty"),
            SavedRow("edit.prefab.afterDirty"),
            SavedRow("edit.job.single"),
            SavedRow("edit.job.parallelSum"),
            Row("play.renderers.goDirty", renderers != null && EditorUtility.IsDirty(renderers)),
            Row("play.renderers.spriteDirty", sr != null && EditorUtility.IsDirty(sr)),
            Row("play.renderers.psrDirty", psr != null && EditorUtility.IsDirty(psr)),
            Row("play.scripted.loaded", scriptedMain != null && scriptedGo != null && scriptedSr != null),
            Row("play.scripted.mainDirty", scriptedMain != null && EditorUtility.IsDirty(scriptedMain)),
            Row("play.scripted.goDirty", scriptedGo != null && EditorUtility.IsDirty(scriptedGo)),
            Row("play.scripted.srDirty", scriptedSr != null && EditorUtility.IsDirty(scriptedSr)),
            Row("play.yaml.dirty", yaml != null && EditorUtility.IsDirty(yaml)),
            Row("play.yaml.value", yaml != null ? yaml.Value : -1),
            Row("play.yaml.diskHas42", File.ReadAllText(YamlPath).Contains("Value: 42")),
            Row("play.prefab.bcDirty", bc != null && EditorUtility.IsDirty(bc)),
            Row("play.prefab.mbDirty", mb != null && EditorUtility.IsDirty(mb)),
            Row("play.prefab.boxSize", bc != null ? $"{bc.size.x:0},{bc.size.y:0},{bc.size.z:0}" : "null"),
            Row("play.prefab.mbTag", mb != null ? mb.Tag : -1),
            Row("play.prefab.diskHas9", File.ReadAllText(EditBoxPath).Contains("x: 9")),
            Row("play.job.single", single),
            Row("play.job.parallelSum", parallelSum),
            Row("complete", true),
        });
        EditorApplication.Exit(0);
    }
}

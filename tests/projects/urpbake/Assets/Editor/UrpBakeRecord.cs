using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

/// <summary>Bakes every scene of the URP baked GI probe (`URPBAKE_OUT` names the output folder;
/// optional `URPBAKE_ONLY` comma-separated scene filter) and stores every written file under
/// `written/<scene>/<asset-path>` plus per-scene event logs.</summary>
public static class UrpBakeRecord
{
    static readonly string[] Scenes =
    {
        "UrpPoint",
        "UrpSpot",
        "UrpArea",
        "UrpDirectional",
        "UrpShadowmask",
        "UrpSubtractive",
        "UrpCompressed",
        "UrpEnvOnly",
        "UrpSoft",
    };

    static Dictionary<string, DateTime> Files() =>
        Directory.GetFiles("Assets", "*", SearchOption.AllDirectories)
            .ToDictionary(f => f.Replace('\\', '/'), File.GetLastWriteTimeUtc);

    public static void Record()
    {
        var output = Environment.GetEnvironmentVariable("URPBAKE_OUT");
        var onlyEnv = Environment.GetEnvironmentVariable("URPBAKE_ONLY");
        var only = string.IsNullOrWhiteSpace(onlyEnv)
            ? null
            : new HashSet<string>(onlyEnv.Split(new[] { ',' }, StringSplitOptions.RemoveEmptyEntries).Select(s => s.Trim()), StringComparer.Ordinal);
        var log = new List<string>();
        try
        {
            foreach (var name in Scenes)
            {
                if (only != null && !only.Contains(name)) continue;
                var scenePath = $"Assets/Scenes/{name}.unity";
                EditorSceneManager.OpenScene(scenePath);
                if (Camera.main != null)
                {
                    var rt = new RenderTexture(16, 16, 16);
                    Camera.main.targetTexture = rt;
                    Camera.main.Render();
                    Camera.main.targetTexture = null;
                    rt.Release();
                    UnityEngine.Object.DestroyImmediate(rt);
                }
                var sceneLog = new List<string>();
                Action onStarted = () => sceneLog.Add("bakeStarted");
                Action onUpdated = () => { if (sceneLog.LastOrDefault() != "lightingDataUpdated") sceneLog.Add("lightingDataUpdated"); };
                Action onCompleted = () => sceneLog.Add("bakeCompleted");
                Lightmapping.bakeStarted += onStarted;
                Lightmapping.lightingDataUpdated += onUpdated;
                Lightmapping.bakeCompleted += onCompleted;
                var before = Files();
                bool baked = false;
                try
                {
                    for (int attempt = 0; attempt < 3 && !baked; attempt++)
                        baked = Lightmapping.Bake();
                }
                finally
                {
                    Lightmapping.bakeStarted -= onStarted;
                    Lightmapping.lightingDataUpdated -= onUpdated;
                    Lightmapping.bakeCompleted -= onCompleted;
                }
                sceneLog.Add("bake " + baked);
                AssetDatabase.SaveAssets();
                var sceneOut = Path.Combine(output, "scenes", name);
                Directory.CreateDirectory(sceneOut);
                foreach (var path in Files().Keys.OrderBy(p => p, StringComparer.Ordinal))
                {
                    var time = File.GetLastWriteTimeUtc(path);
                    if (before.TryGetValue(path, out var was) && was == time) continue;
                    var target = Path.Combine(sceneOut, "written", path);
                    Directory.CreateDirectory(Path.GetDirectoryName(target));
                    File.Copy(path, target, true);
                    sceneLog.Add("wrote " + path);
                }
                File.WriteAllLines(Path.Combine(sceneOut, "log.txt"), sceneLog);
                log.Add($"{name}: baked={baked} lines={sceneLog.Count}");
            }
            File.WriteAllLines(Path.Combine(output, "summary.txt"), log);
            if (Environment.GetEnvironmentVariable("URPBAKE_NO_EXIT") != "1")
                EditorApplication.Exit(0);
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            log.Add("exception " + e);
            File.WriteAllLines(Path.Combine(output, "failed.txt"), log);
            if (Environment.GetEnvironmentVariable("URPBAKE_NO_EXIT") != "1")
                EditorApplication.Exit(1);
            else
                throw;
        }
    }
}

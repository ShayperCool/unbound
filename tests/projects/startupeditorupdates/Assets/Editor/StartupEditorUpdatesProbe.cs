using System;
using System.IO;
using UnityEditor;
using UnityEditor.SceneManagement;

[InitializeOnLoad]
public sealed class StartupEditorUpdatesProbe : AssetPostprocessor
{
    const string Startup = "Assets/Startup.txt";
    const string Later = "Assets/Later.txt";
    static readonly string s_Output = Environment.GetEnvironmentVariable("STARTUP_EDITOR_UPDATES_OUT");
    static int s_PlayTicks;

    static StartupEditorUpdatesProbe()
    {
        if (string.IsNullOrEmpty(s_Output)) return;
        EditorApplication.update += ExistingUpdate;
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
        if (string.IsNullOrEmpty(s_Output)) return;
        if (didDomainReload && Array.IndexOf(imported, Startup) >= 0)
        {
            Mark("startup-import");
            EditorApplication.update -= ExistingUpdate;
            EditorApplication.update += DeleteStartupInPlay;
        }
        if (EditorApplication.isPlaying && Array.IndexOf(imported, Later) >= 0)
            EditorApplication.update += DeleteLater;
    }

    static void ExistingUpdate()
    {
        if (!EditorApplication.isPlaying) return;
        EditorApplication.update -= ExistingUpdate;
        Mark("existing-update");
    }

    static void DeleteStartupInPlay()
    {
        if (!EditorApplication.isPlaying) return;
        EditorApplication.update -= DeleteStartupInPlay;
        Mark("startup-update");
        AssetDatabase.DeleteAsset(Startup);
    }

    static void DeleteLater()
    {
        EditorApplication.update -= DeleteLater;
        Mark("later-update");
        AssetDatabase.DeleteAsset(Later);
    }

    static void Mark(string name) => File.WriteAllText(Path.Combine(s_Output, name), "");

    static bool Marked(string name) => File.Exists(Path.Combine(s_Output, name));

    static string Row(string key, bool value) => $"{{\"k\":\"{key}\",\"v\":{(value ? "true" : "false")}}}";

    static void RecordInPlay()
    {
        if (!EditorApplication.isPlaying) return;
        switch (++s_PlayTicks)
        {
            case 1:
                File.WriteAllText(Later, "Import during Play mode\n");
                AssetDatabase.ImportAsset(Later, ImportAssetOptions.ForceSynchronousImport);
                break;
            case 5:
                File.WriteAllLines(Path.Combine(s_Output, "values.jsonl"), new[]
                {
                    Row("startup.import", Marked("startup-import")),
                    Row("startup.update", Marked("startup-update")),
                    Row("startup.file", File.Exists(Startup)),
                    Row("startup.meta", File.Exists(Startup + ".meta")),
                    Row("existing.update", Marked("existing-update")),
                    Row("later.update", Marked("later-update")),
                    Row("later.file", File.Exists(Later)),
                    Row("later.meta", File.Exists(Later + ".meta")),
                    Row("complete", true),
                });
                EditorApplication.Exit(0);
                break;
        }
    }
}

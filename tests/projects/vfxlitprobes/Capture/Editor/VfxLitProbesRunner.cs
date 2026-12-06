using UnityEditor;
using UnityEditor.SceneManagement;

public static class VfxLitProbesRunner
{
    const int SettleUpdates = 5;
    static int s_Updates;

    public static void Record()
    {
        var scenes = EditorBuildSettings.scenes;
        if (scenes == null || scenes.Length == 0)
        {
            UnityEngine.Debug.LogError("vfxlitprobes: EditorBuildSettings has no startup scene");
            EditorApplication.Exit(1);
            return;
        }
        EditorSceneManager.OpenScene(scenes[0].path);
        s_Updates = 0;
        EditorApplication.update += PlayOnceSettled;
    }

    static void PlayOnceSettled()
    {
        if (++s_Updates < SettleUpdates) return;
        EditorApplication.update -= PlayOnceSettled;
        EditorApplication.EnterPlaymode();
    }
}

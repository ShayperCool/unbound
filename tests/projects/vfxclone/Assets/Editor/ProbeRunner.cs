using UnityEditor;
using UnityEditor.SceneManagement;

public static class ProbeRunner
{
    const int SettleUpdates = 5;
    static int s_Updates;

    public static void Record()
    {
        try
        {
            CloneAuthoring.Author();
            EditorSceneManager.OpenScene(CloneAuthoring.Scene);
        }
        catch (System.Exception e)
        {
            UnityEngine.Debug.LogError("vfxclone probe: authoring failed: " + e);
            EditorApplication.Exit(1);
            return;
        }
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

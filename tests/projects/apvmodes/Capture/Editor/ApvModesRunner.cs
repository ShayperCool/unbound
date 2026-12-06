using UnityEditor;
using UnityEditor.SceneManagement;

public static class ApvModesRunner
{
    const int SettleUpdates = 5;
    static int s_Updates;

    public static void Record()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Modes.unity");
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

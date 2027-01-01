using UnityEditor;
using UnityEditor.SceneManagement;

public static class RunAsyncProbe
{
    // The engine's EditMode host runs editor initializers. Unity invokes Record directly.
    [InitializeOnLoadMethod]
    static void StartCheck()
    {
        if (System.Environment.GetEnvironmentVariable("ASYNC_AUTOSTART") == "1"
            && !EditorApplication.isPlayingOrWillChangePlaymode)
            EditorApplication.delayCall += Record;
    }

    public static void Record()
    {
        var scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        EditorSceneManager.SaveScene(scene, "Assets/Main.unity");
        EditorBuildSettings.scenes = new[] { new EditorBuildSettingsScene("Assets/Main.unity", true) };
        EditorApplication.EnterPlaymode();
    }
}

using UnityEditor;
using UnityEditor.SceneManagement;

public static class RunAsyncProbe
{
    public static void Record()
    {
        var scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        EditorSceneManager.SaveScene(scene, "Assets/Main.unity");
        EditorBuildSettings.scenes = new[] { new EditorBuildSettingsScene("Assets/Main.unity", true) };
        EditorApplication.EnterPlaymode();
    }
}

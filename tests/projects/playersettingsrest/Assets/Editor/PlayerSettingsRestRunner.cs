using UnityEditor;
using UnityEditor.SceneManagement;

public static class PlayerSettingsRestRunner
{
    public static void Record()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        EditorApplication.EnterPlaymode();
    }
}

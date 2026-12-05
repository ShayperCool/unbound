using System.IO;
using UnityEditor;
using UnityEditor.SceneManagement;

public static class ProbeRunner
{
    public static void Record()
    {
        string profile = File.Exists("SpeedTree7WindProfile.txt") ? File.ReadAllText("SpeedTree7WindProfile.txt").Trim() : "";
        EditorSceneManager.OpenScene(profile == "first" ? "Assets/Scenes/FirstWind.unity" : "Assets/Scenes/Probe.unity");
        EditorApplication.EnterPlaymode();
    }
}

using UnityEditor;
using UnityEditor.SceneManagement;

/// <summary>`Unity -batchmode -projectPath &lt;private-copy&gt; -executeMethod ProbeRunner.Record`
/// with <c>CLOSEFITSHADOWS_PROBE_OUT</c> set: opens the probe scene in Play mode, where
/// <see cref="CloseFitShadowsProbe"/> records the captures and exits the Editor.</summary>
public static class ProbeRunner
{
    public static void Record()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        EditorApplication.EnterPlaymode();
    }
}

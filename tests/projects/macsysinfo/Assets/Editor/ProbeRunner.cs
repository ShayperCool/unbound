using System;
using UnityEditor;
using UnityEditor.SceneManagement;

public static class ProbeRunner
{
    public static void Record()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        MacSysInfoProbe.RecordAndExit(Environment.GetEnvironmentVariable("MAC_SYSINFO_OUT"));
    }
}

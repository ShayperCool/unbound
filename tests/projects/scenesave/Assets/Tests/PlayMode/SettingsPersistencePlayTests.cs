using System.Collections;
using NUnit.Framework;
using UnityEngine;
using UnityEngine.TestTools;
#if UNITY_EDITOR
using UnityEditor;
#endif

/// <summary>
/// Play mode: mutating VersionControlSettings.mode, EditorSettings cached properties, and
/// PlayerSettings properties, calling AssetDatabase.SaveAssets (none written in Play mode), and
/// checking which settings files persist at Editor exit after leaving Play mode (EditorSettings and
/// VersionControlSettings persist; ProjectSettings stays unchanged).
/// </summary>
public class SettingsPersistencePlayTests
{
#if UNITY_EDITOR
    const string Vcs = "ProjectSettings/VersionControlSettings.asset";
    const string Editor = "ProjectSettings/EditorSettings.asset";
    const string Player = "ProjectSettings/ProjectSettings.asset";

    [UnityTest]
    public IEnumerator SettingsPersistencePlay()
    {
        yield return null;
        ProbeLog.Row("play.init.vcs", VersionControlSettings.mode);
        ProbeLog.Row("play.init.epmEnabled", EditorSettings.enterPlayModeOptionsEnabled);
        ProbeLog.Row("play.init.epmOptions", (int)EditorSettings.enterPlayModeOptions);
        ProbeLog.Row("play.init.forceUnload", EditorSettings.forceAssetUnloadAndGCOnSceneLoad);
        ProbeLog.Row("play.init.runInBg", PlayerSettings.runInBackground);
        ProbeLog.Row("play.init.appRunInBg", Application.runInBackground);
        ProbeLog.Row("play.init.w", PlayerSettings.defaultScreenWidth);
        ProbeLog.Row("play.init.h", PlayerSettings.defaultScreenHeight);
        ProbeLog.Row("play.init.unsafe", PlayerSettings.allowUnsafeCode);
        ProbeLog.Row("play.init.strip", PlayerSettings.stripEngineCode);
        ProbeLog.Row("play.init.vcsHash", ProbeLog.Hash(Vcs));
        ProbeLog.Row("play.init.editorHash", ProbeLog.Hash(Editor));
        ProbeLog.Row("play.init.playerHash", ProbeLog.Hash(Player));

        VersionControlSettings.mode = "Hidden Meta Files";
        EditorSettings.enterPlayModeOptionsEnabled = false;
        EditorSettings.enterPlayModeOptions = EnterPlayModeOptions.DisableDomainReload;
        EditorSettings.forceAssetUnloadAndGCOnSceneLoad = false;
        PlayerSettings.runInBackground = false;
        PlayerSettings.defaultScreenWidth = 1280;
        PlayerSettings.defaultScreenHeight = 720;
        PlayerSettings.allowUnsafeCode = true;
        PlayerSettings.stripEngineCode = false;

        AssetDatabase.SaveAssets();

        ProbeLog.Row("play.after.vcs", VersionControlSettings.mode);
        ProbeLog.Row("play.after.epmEnabled", EditorSettings.enterPlayModeOptionsEnabled);
        ProbeLog.Row("play.after.epmOptions", (int)EditorSettings.enterPlayModeOptions);
        ProbeLog.Row("play.after.forceUnload", EditorSettings.forceAssetUnloadAndGCOnSceneLoad);
        ProbeLog.Row("play.after.runInBg", PlayerSettings.runInBackground);
        ProbeLog.Row("play.after.appRunInBg", Application.runInBackground);
        ProbeLog.Row("play.after.w", PlayerSettings.defaultScreenWidth);
        ProbeLog.Row("play.after.h", PlayerSettings.defaultScreenHeight);
        ProbeLog.Row("play.after.unsafe", PlayerSettings.allowUnsafeCode);
        ProbeLog.Row("play.after.strip", PlayerSettings.stripEngineCode);
        ProbeLog.Row("play.after.vcsHash", ProbeLog.Hash(Vcs));
        ProbeLog.Row("play.after.editorHash", ProbeLog.Hash(Editor));
        ProbeLog.Row("play.after.playerHash", ProbeLog.Hash(Player));
        yield return null;
    }
#endif
}

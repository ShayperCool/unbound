using NUnit.Framework;
using UnityEditor;
using UnityEngine;
using UnityEngine.TestTools;

/// <summary>
/// Edit mode: persistence of VersionControlSettings.mode (and EditorSettings.externalVersionControl),
/// cached EditorSettings properties (enterPlayModeOptionsEnabled, enterPlayModeOptions,
/// forceAssetUnloadAndGCOnSceneLoad), and PlayerSettings properties (runInBackground,
/// defaultScreenWidth, defaultScreenHeight, allowUnsafeCode, stripEngineCode), plus SerializedObject
/// sync and unsaved exit writes.
/// </summary>
public class SettingsPersistenceTests
{
    const string Vcs = "ProjectSettings/VersionControlSettings.asset";
    const string Editor = "ProjectSettings/EditorSettings.asset";
    const string Player = "ProjectSettings/ProjectSettings.asset";

    [Test]
    public void SettingsPersistence()
    {
        // A. VersionControlSettings.mode & EditorSettings.externalVersionControl
        ProbeLog.Row("vcs.init.mode", VersionControlSettings.mode);
        ProbeLog.Row("vcs.init.ext", EditorSettings.externalVersionControl);
        ProbeLog.Row("vcs.init.file", ProbeLog.Hash(Vcs));

        VersionControlSettings.mode = "Hidden Meta Files";
        ProbeLog.Row("vcs.hidden.mode", VersionControlSettings.mode);
        ProbeLog.Row("vcs.hidden.ext", EditorSettings.externalVersionControl);
        ProbeLog.Row("vcs.hidden.beforeSave", ProbeLog.Hash(Vcs));
        AssetDatabase.SaveAssets();
        ProbeLog.Snapshot("vcs.hidden.file", Vcs);

        EditorSettings.externalVersionControl = "Visible Meta Files";
        ProbeLog.Row("vcs.ext.mode", VersionControlSettings.mode);
        ProbeLog.Row("vcs.ext.ext", EditorSettings.externalVersionControl);
        ProbeLog.Row("vcs.ext.beforeSave", ProbeLog.Hash(Vcs));
        AssetDatabase.SaveAssets();
        ProbeLog.Snapshot("vcs.ext.file", Vcs);

        // Edge values for VersionControlSettings.mode
        var logs = new System.Collections.Generic.List<string>();
        Application.LogCallback onLog = (msg, stack, type) => logs.Add(type + ": " + msg);
        Application.logMessageReceived += onLog;
        LogAssert.ignoreFailingMessages = true;
        try
        {
            foreach (var (tag, value) in new (string, string)[]
            {
                ("generic", "Generic"),
                ("empty", ""),
                ("null", null),
                ("unknown", "NoSuchVcsMode"),
                ("lowerHidden", "hidden meta files"),
                ("autoDetect", "Auto detect"),
                ("plastic", "PlasticSCM"),
                ("uvc", "Unity Version Control"),
                ("perforce", "Perforce"),
            })
            {
                logs.Clear();
                ProbeLog.Try("vcs.edge." + tag + ".set", () => { VersionControlSettings.mode = value; return "ok"; });
                ProbeLog.Row("vcs.edge." + tag + ".mode", VersionControlSettings.mode);
                ProbeLog.Row("vcs.edge." + tag + ".ext", EditorSettings.externalVersionControl);
                ProbeLog.Row("vcs.edge." + tag + ".logs", string.Join(" | ", logs));
            }
        }
        finally
        {
            LogAssert.ignoreFailingMessages = false;
            Application.logMessageReceived -= onLog;
        }

        // SerializedObject edit on VersionControlSettings.asset (also leaves Perforce before SaveAssets)
        var vcsSo = new SerializedObject(AssetDatabase.LoadAllAssetsAtPath(Vcs)[0]);
        vcsSo.FindProperty("m_Mode").stringValue = "Visible Meta Files";
        ProbeLog.Row("vcs.so.applied", vcsSo.ApplyModifiedProperties());
        ProbeLog.Row("vcs.so.mode", VersionControlSettings.mode);
        AssetDatabase.SaveAssets();

        // Leave Hidden Meta Files unsaved for Editor exit.
        VersionControlSettings.mode = "Hidden Meta Files";

        // B. EditorSettings cached properties
        ProbeLog.Row("es.init.epmEnabled", EditorSettings.enterPlayModeOptionsEnabled);
        ProbeLog.Row("es.init.epmOptions", (int)EditorSettings.enterPlayModeOptions);
        ProbeLog.Row("es.init.forceUnload", EditorSettings.forceAssetUnloadAndGCOnSceneLoad);
        ProbeLog.Row("es.init.file", ProbeLog.Hash(Editor));

        EditorSettings.enterPlayModeOptionsEnabled = false;
        EditorSettings.enterPlayModeOptions = EnterPlayModeOptions.DisableDomainReload | EnterPlayModeOptions.DisableSceneReload;
        EditorSettings.forceAssetUnloadAndGCOnSceneLoad = false;
        ProbeLog.Row("es.set.epmEnabled", EditorSettings.enterPlayModeOptionsEnabled);
        ProbeLog.Row("es.set.epmOptions", (int)EditorSettings.enterPlayModeOptions);
        ProbeLog.Row("es.set.forceUnload", EditorSettings.forceAssetUnloadAndGCOnSceneLoad);
        ProbeLog.Row("es.set.beforeSave", ProbeLog.Hash(Editor));
        AssetDatabase.SaveAssets();
        ProbeLog.Snapshot("es.saved.file", Editor);

        // Toggle enterPlayModeOptionsEnabled off/on and clear options to see how the two fields interact.
        EditorSettings.enterPlayModeOptionsEnabled = false;
        ProbeLog.Row("es.epmOff.enabled", EditorSettings.enterPlayModeOptionsEnabled);
        ProbeLog.Row("es.epmOff.options", (int)EditorSettings.enterPlayModeOptions);
        AssetDatabase.SaveAssets();
        ProbeLog.Snapshot("es.epmOff.file", Editor);

        EditorSettings.enterPlayModeOptionsEnabled = true;
        ProbeLog.Row("es.epmOn.enabled", EditorSettings.enterPlayModeOptionsEnabled);
        ProbeLog.Row("es.epmOn.options", (int)EditorSettings.enterPlayModeOptions);
        AssetDatabase.SaveAssets();
        ProbeLog.Snapshot("es.epmOn.file", Editor);

        EditorSettings.enterPlayModeOptions = EnterPlayModeOptions.None;
        ProbeLog.Row("es.epmNone.enabled", EditorSettings.enterPlayModeOptionsEnabled);
        ProbeLog.Row("es.epmNone.options", (int)EditorSettings.enterPlayModeOptions);
        AssetDatabase.SaveAssets();
        ProbeLog.Snapshot("es.epmNone.file", Editor);

        var esSo = new SerializedObject(AssetDatabase.LoadAllAssetsAtPath(Editor)[0]);
        esSo.FindProperty("m_EnterPlayModeOptionsEnabled").boolValue = false;
        esSo.FindProperty("m_EnterPlayModeOptions").intValue = (int)EnterPlayModeOptions.DisableSceneReload;
        ProbeLog.Row("es.soOff.applied", esSo.ApplyModifiedProperties());
        ProbeLog.Row("es.soOff.enabled", EditorSettings.enterPlayModeOptionsEnabled);
        ProbeLog.Row("es.soOff.options", (int)EditorSettings.enterPlayModeOptions);

        esSo.Update();
        esSo.FindProperty("m_EnterPlayModeOptionsEnabled").boolValue = true;
        esSo.FindProperty("m_EnterPlayModeOptions").intValue = (int)EnterPlayModeOptions.DisableDomainReload;
        esSo.FindProperty("m_ForceAssetUnloadAndGCOnSceneLoad").boolValue = true;
        ProbeLog.Row("es.so.applied", esSo.ApplyModifiedProperties());
        ProbeLog.Row("es.so.epmEnabled", EditorSettings.enterPlayModeOptionsEnabled);
        ProbeLog.Row("es.so.epmOptions", (int)EditorSettings.enterPlayModeOptions);
        ProbeLog.Row("es.so.forceUnload", EditorSettings.forceAssetUnloadAndGCOnSceneLoad);

        // Setting enterPlayModeOptionsEnabled = true when options is already DisableDomainReload (1):
        EditorSettings.enterPlayModeOptionsEnabled = true;
        ProbeLog.Row("es.epmOnFrom1.enabled", EditorSettings.enterPlayModeOptionsEnabled);
        ProbeLog.Row("es.epmOnFrom1.options", (int)EditorSettings.enterPlayModeOptions);
        AssetDatabase.SaveAssets();

        // Leave unsaved for Editor exit.
        EditorSettings.forceAssetUnloadAndGCOnSceneLoad = false;

        // C. PlayerSettings properties
        ProbeLog.Row("ps.init.runInBg", PlayerSettings.runInBackground);
        ProbeLog.Row("ps.init.appRunInBg", Application.runInBackground);
        ProbeLog.Row("ps.init.w", PlayerSettings.defaultScreenWidth);
        ProbeLog.Row("ps.init.h", PlayerSettings.defaultScreenHeight);
        ProbeLog.Row("ps.init.unsafe", PlayerSettings.allowUnsafeCode);
        ProbeLog.Row("ps.init.strip", PlayerSettings.stripEngineCode);
        ProbeLog.Row("ps.init.file", ProbeLog.Hash(Player));

        PlayerSettings.runInBackground = true;
        PlayerSettings.defaultScreenWidth = 1280;
        PlayerSettings.defaultScreenHeight = 720;
        PlayerSettings.allowUnsafeCode = true;
        PlayerSettings.stripEngineCode = false;
        ProbeLog.Row("ps.set.runInBg", PlayerSettings.runInBackground);
        ProbeLog.Row("ps.set.appRunInBg", Application.runInBackground);
        ProbeLog.Row("ps.set.w", PlayerSettings.defaultScreenWidth);
        ProbeLog.Row("ps.set.h", PlayerSettings.defaultScreenHeight);
        ProbeLog.Row("ps.set.unsafe", PlayerSettings.allowUnsafeCode);
        ProbeLog.Row("ps.set.strip", PlayerSettings.stripEngineCode);
        ProbeLog.Row("ps.set.beforeSave", ProbeLog.Hash(Player));
        AssetDatabase.SaveAssets();
        ProbeLog.Snapshot("ps.saved.file", Player);

        // Edge inputs for defaultScreenWidth / defaultScreenHeight
        PlayerSettings.defaultScreenWidth = 0;
        ProbeLog.Row("ps.edge.w0", PlayerSettings.defaultScreenWidth);
        PlayerSettings.defaultScreenWidth = -10;
        ProbeLog.Row("ps.edge.wNeg", PlayerSettings.defaultScreenWidth);
        PlayerSettings.defaultScreenHeight = 0;
        ProbeLog.Row("ps.edge.h0", PlayerSettings.defaultScreenHeight);
        PlayerSettings.defaultScreenHeight = -10;
        ProbeLog.Row("ps.edge.hNeg", PlayerSettings.defaultScreenHeight);
        PlayerSettings.defaultScreenWidth = 1600;
        PlayerSettings.defaultScreenHeight = 900;

        // SerializedObject edit on ProjectSettings.asset
        var psSo = new SerializedObject(AssetDatabase.LoadAllAssetsAtPath(Player)[0]);
        psSo.FindProperty("runInBackground").boolValue = false;
        psSo.FindProperty("defaultScreenWidth").intValue = 800;
        psSo.FindProperty("defaultScreenHeight").intValue = 600;
        psSo.FindProperty("allowUnsafeCode").boolValue = false;
        psSo.FindProperty("stripEngineCode").boolValue = true;
        ProbeLog.Row("ps.so.applied", psSo.ApplyModifiedProperties());
        ProbeLog.Row("ps.so.runInBg", PlayerSettings.runInBackground);
        ProbeLog.Row("ps.so.w", PlayerSettings.defaultScreenWidth);
        ProbeLog.Row("ps.so.h", PlayerSettings.defaultScreenHeight);
        ProbeLog.Row("ps.so.unsafe", PlayerSettings.allowUnsafeCode);
        ProbeLog.Row("ps.so.strip", PlayerSettings.stripEngineCode);
        AssetDatabase.SaveAssets();

        // Test Application.runInBackground setter effect on PlayerSettings.runInBackground & ProjectSettings.asset
        Application.runInBackground = true;
        ProbeLog.Row("ps.appSet.runInBg", PlayerSettings.runInBackground);
        ProbeLog.Row("ps.appSet.appRunInBg", Application.runInBackground);
        AssetDatabase.SaveAssets();
        ProbeLog.Snapshot("ps.appSet.file", Player);

        // Leave unsaved for Editor exit.
        PlayerSettings.runInBackground = true;
        PlayerSettings.defaultScreenWidth = 1440;
        PlayerSettings.stripEngineCode = false;
    }
}

using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

public class PrefabRootNamePost1 : AssetPostprocessor
{
    public override int GetPostprocessOrder() => 1;
    public static readonly List<string> Seen = new List<string>();

    void OnPostprocessPrefab(GameObject root)
    {
        if (assetPath.EndsWith("PostFresh.prefab", StringComparison.Ordinal))
        {
            Seen.Add("post1:" + root.name);
            root.name = "ChangedByPost1";
        }
    }
}

public class PrefabRootNamePost2 : AssetPostprocessor
{
    public override int GetPostprocessOrder() => 2;

    void OnPostprocessPrefab(GameObject root)
    {
        if (assetPath.EndsWith("PostFresh.prefab", StringComparison.Ordinal))
            PrefabRootNamePost1.Seen.Add("post2:" + root.name);
    }
}

public static class PrefabRootNameProbe
{
    const string Variable = "PREFAB_ROOT_NAME_OUT";
    static StreamWriter s_Out;

    static string Escape(string value) =>
        (value ?? "<null>").Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r").Replace("\t", "\\t");

    static void Row(string key, object value) =>
        s_Out.Write("{\"k\":\"" + Escape(key) + "\",\"v\":\"" + Escape(value?.ToString() ?? "<null>") + "\"}\n");

    public static void RecordAndExit()
    {
        try { Record(); }
        catch (Exception e) { Debug.LogException(e); EditorApplication.Exit(1); return; }
        EditorApplication.Exit(0);
    }

    public static void Record()
    {
        var dir = Environment.GetEnvironmentVariable(Variable);
        if (string.IsNullOrEmpty(dir)) throw new InvalidOperationException($"{Variable} is not set");
        Directory.CreateDirectory(dir);
        using (s_Out = new StreamWriter(Path.Combine(dir, "values.jsonl"), false, new UTF8Encoding(false)))
        {
            Run();
            s_Out.Write("{\"k\":\"complete\",\"v\":true}\n");
        }
    }

    static void Run()
    {
        // 1. Plain prefab copy whose YAML root m_Name is "OriginalRoot".
        var plain = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Prefabs/RenamedPlain.prefab");
        Row("plain.name", plain.name);
        Row("plain.child", plain.transform.GetChild(0).name);
        Row("plain.dirty", EditorUtility.IsDirty(plain));
        string loadAllRoot = "<none>";
        foreach (var o in AssetDatabase.LoadAllAssetsAtPath("Assets/Prefabs/RenamedPlain.prefab"))
            if (o is GameObject g && g.transform.parent == null) loadAllRoot = g.name;
        Row("plain.loadAllRoot", loadAllRoot);
        var instP = (GameObject)PrefabUtility.InstantiatePrefab(plain);
        Row("plain.instPrefab", instP.name);
        var instO = UnityEngine.Object.Instantiate(plain);
        Row("plain.instObj", instO.name);
        var contents = PrefabUtility.LoadPrefabContents("Assets/Prefabs/RenamedPlain.prefab");
        Row("plain.contents", contents.name);
        PrefabUtility.UnloadPrefabContents(contents);
        UnityEngine.Object.DestroyImmediate(instP);
        UnityEngine.Object.DestroyImmediate(instO);

        // 2. Resources.Load on a prefab whose YAML root m_Name differs from filename.
        var res = Resources.Load<GameObject>("RenamedRes");
        Row("res.name", res.name);
        Row("res.child", res.transform.GetChild(0).name);

        // 3. Dotted/spaced filename stem.
        var dotted = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Prefabs/Dot.Space Name.prefab");
        Row("dotted.name", dotted.name);

        // 4. Prefab variant copies: with m_Name mod and without m_Name mod.
        var baseGo = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Prefabs/VarBase.prefab");
        var vinst = (GameObject)PrefabUtility.InstantiatePrefab(baseGo);
        var origVar = PrefabUtility.SaveAsPrefabAsset(vinst, "Assets/Prefabs/OrigVar.prefab");
        UnityEngine.Object.DestroyImmediate(vinst);
        var origVarText = File.ReadAllText("Assets/Prefabs/OrigVar.prefab");
        File.WriteAllText("Assets/Prefabs/CopiedVarWithMod.prefab", origVarText);
        // Variant with m_Name modification removed from m_Modifications.
        var lines = new List<string>(origVarText.Split('\n'));
        var stripped = new List<string>();
        for (int i = 0; i < lines.Count; i++)
        {
            if (i + 3 < lines.Count && lines[i].TrimStart().StartsWith("- target:", StringComparison.Ordinal)
                && lines[i + 1].Trim() == "propertyPath: m_Name")
            {
                i += 3;
                continue;
            }
            stripped.Add(lines[i]);
        }
        File.WriteAllText("Assets/Prefabs/CopiedVarNoMod.prefab", string.Join("\n", stripped));
        AssetDatabase.Refresh();
        var copiedVarWithMod = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Prefabs/CopiedVarWithMod.prefab");
        var copiedVarNoMod = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Prefabs/CopiedVarNoMod.prefab");
        Row("var.withMod.name", copiedVarWithMod.name);
        Row("var.withMod.yamlStillOrig", File.ReadAllText("Assets/Prefabs/CopiedVarWithMod.prefab").Contains("value: OrigVar"));
        Row("var.noMod.name", copiedVarNoMod.name);

        // 5. Nesting prefab & scene referencing renamed prefabs (without and with m_Name mod).
        var outerNoMod = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Prefabs/OuterNoMod.prefab");
        Row("outer.noMod.root", outerNoMod.name);
        Row("outer.noMod.nested", outerNoMod.transform.GetChild(0).name);
        var outerWithMod = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Prefabs/OuterWithMod.prefab");
        Row("outer.withMod.nested", outerWithMod.transform.GetChild(0).name);

        var copiedVarGuid = AssetDatabase.AssetPathToGUID("Assets/Prefabs/CopiedVarWithMod.prefab");
        var sceneYaml = $@"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1001 &700001
PrefabInstance:
  m_ObjectHideFlags: 0
  serializedVersion: 2
  m_Modification:
    serializedVersion: 3
    m_TransformParent: {{fileID: 0}}
    m_Modifications: []
    m_RemovedComponents: []
    m_RemovedGameObjects: []
    m_AddedGameObjects: []
    m_AddedComponents: []
  m_SourcePrefab: {{fileID: 100100000, guid: 44444444444444444444444444444401, type: 3}}
--- !u!1001 &700002
PrefabInstance:
  m_ObjectHideFlags: 0
  serializedVersion: 2
  m_Modification:
    serializedVersion: 3
    m_TransformParent: {{fileID: 0}}
    m_Modifications: []
    m_RemovedComponents: []
    m_RemovedGameObjects: []
    m_AddedGameObjects: []
    m_AddedComponents: []
  m_SourcePrefab: {{fileID: 100100000, guid: {copiedVarGuid}, type: 3}}
--- !u!1001 &700003
PrefabInstance:
  m_ObjectHideFlags: 0
  serializedVersion: 2
  m_Modification:
    serializedVersion: 3
    m_TransformParent: {{fileID: 0}}
    m_Modifications:
    - target: {{fileID: 100000, guid: 44444444444444444444444444444401, type: 3}}
      propertyPath: m_Name
      value: ExplicitScene
      objectReference: {{fileID: 0}}
    m_RemovedComponents: []
    m_RemovedGameObjects: []
    m_AddedGameObjects: []
    m_AddedComponents: []
  m_SourcePrefab: {{fileID: 100100000, guid: 44444444444444444444444444444401, type: 3}}
";
        File.WriteAllText("Assets/Scenes/DynamicRefs.unity", sceneYaml);
        AssetDatabase.Refresh();
        var sc = EditorSceneManager.OpenScene("Assets/Scenes/DynamicRefs.unity", OpenSceneMode.Single);
        var roots = sc.GetRootGameObjects();
        Row("scene.rootCount", roots.Length);
        var rootNames = new List<string>();
        foreach (var r in roots) rootNames.Add(r.name);
        rootNames.Sort(StringComparer.Ordinal);
        Row("scene.rootsSorted", string.Join(",", rootNames));

        // 6. SaveAsPrefabAsset nesting RenamedPlain.
        var host = new GameObject("SavedOuter");
        var childInst = (GameObject)PrefabUtility.InstantiatePrefab(plain);
        childInst.transform.SetParent(host.transform, false);
        PrefabUtility.SaveAsPrefabAsset(host, "Assets/Prefabs/SavedOuter.prefab");
        UnityEngine.Object.DestroyImmediate(host);
        var savedOuterText = File.ReadAllText("Assets/Prefabs/SavedOuter.prefab");
        Row("savedOuter.hasRenamedPlain", savedOuterText.Contains("value: RenamedPlain"));
        Row("savedOuter.hasOriginalRoot", savedOuterText.Contains("value: OriginalRoot"));

        // 7. OnPostprocessPrefab two hooks + instance (freshly created prefab imported during run).
        PrefabRootNamePost1.Seen.Clear();
        File.WriteAllText("Assets/Prefabs/PostFresh.prefab", File.ReadAllText("Assets/Prefabs/PostTarget.prefab"));
        AssetDatabase.Refresh();
        var post = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Prefabs/PostFresh.prefab");
        Row("post.seen", string.Join("|", PrefabRootNamePost1.Seen));
        Row("post.loaded", post.name);
        var postInst = (GameObject)PrefabUtility.InstantiatePrefab(post);
        Row("post.inst", postInst.name);
        UnityEngine.Object.DestroyImmediate(postInst);

        // 8. MoveAsset (same stem), CopyAsset (same & diff stem), RenameAsset (plain & variant).
        var moveSame = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Prefabs/MoveSame.prefab");
        AssetDatabase.MoveAsset("Assets/Prefabs/MoveSame.prefab", "Assets/Prefabs/Sub/MoveSame.prefab");
        Row("moveSame.memName", moveSame.name);
        Row("moveSame.dirty", EditorUtility.IsDirty(moveSame));
        Row("moveSame.yamlHasOriginalRoot", File.ReadAllText("Assets/Prefabs/Sub/MoveSame.prefab").Contains("m_Name: OriginalRoot"));

        AssetDatabase.CopyAsset("Assets/Prefabs/CopySame.prefab", "Assets/Prefabs/Sub/CopySame.prefab");
        var copySame = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Prefabs/Sub/CopySame.prefab");
        Row("copySame.name", copySame.name);
        Row("copySame.yamlHasOriginalRoot", File.ReadAllText("Assets/Prefabs/Sub/CopySame.prefab").Contains("m_Name: OriginalRoot"));

        AssetDatabase.CopyAsset("Assets/Prefabs/BeforeRename.prefab", "Assets/Prefabs/CopiedPlain.prefab");
        var copiedPlain = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Prefabs/CopiedPlain.prefab");
        Row("copyDiff.name", copiedPlain.name);
        Row("copyDiff.yamlHasCopiedPlain", File.ReadAllText("Assets/Prefabs/CopiedPlain.prefab").Contains("m_Name: CopiedPlain"));
        Row("copyDiff.yamlHasOriginalRoot", File.ReadAllText("Assets/Prefabs/CopiedPlain.prefab").Contains("m_Name: OriginalRoot"));

        var bef = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Prefabs/BeforeRename.prefab");
        var befGuid = AssetDatabase.AssetPathToGUID("Assets/Prefabs/BeforeRename.prefab");
        AssetDatabase.RenameAsset("Assets/Prefabs/BeforeRename.prefab", "AfterRename");
        Row("renamePlain.memName", bef.name);
        Row("renamePlain.dirty", EditorUtility.IsDirty(bef));
        Row("renamePlain.yamlHasAfterRename", File.ReadAllText("Assets/Prefabs/AfterRename.prefab").Contains("m_Name: AfterRename"));
        Row("renamePlain.yamlHasOriginalRoot", File.ReadAllText("Assets/Prefabs/AfterRename.prefab").Contains("m_Name: OriginalRoot"));
        // SavePrefabAsset after RenameAsset writes to the new path.
        bef.transform.localPosition = new Vector3(3f, 0f, 0f);
        PrefabUtility.SavePrefabAsset(bef, out bool savedAfterRename);
        Row("renamePlain.saveOk", savedAfterRename);
        Row("renamePlain.oldExists", File.Exists("Assets/Prefabs/BeforeRename.prefab"));
        Row("renamePlain.newHasPos", File.ReadAllText("Assets/Prefabs/AfterRename.prefab").Contains("{x: 3, y: 0, z: 0}"));

        // Scene referencing AfterRename (after RenameAsset) with no m_Name mod gets AfterRename.
        var afterSceneYaml = $@"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1001 &700010
PrefabInstance:
  m_ObjectHideFlags: 0
  serializedVersion: 2
  m_Modification:
    serializedVersion: 3
    m_TransformParent: {{fileID: 0}}
    m_Modifications: []
    m_RemovedComponents: []
    m_RemovedGameObjects: []
    m_AddedGameObjects: []
    m_AddedComponents: []
  m_SourcePrefab: {{fileID: 100100000, guid: {befGuid}, type: 3}}
";
        File.WriteAllText("Assets/Scenes/AfterRenameRef.unity", afterSceneYaml);
        AssetDatabase.Refresh();
        var afterSc = EditorSceneManager.OpenScene("Assets/Scenes/AfterRenameRef.unity", OpenSceneMode.Single);
        Row("afterRenameScene.root0", afterSc.GetRootGameObjects()[0].name);

        // Variant CopyAsset and RenameAsset.
        AssetDatabase.CopyAsset("Assets/Prefabs/OrigVar.prefab", "Assets/Prefabs/VarCopied.prefab");
        var varCopied = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Prefabs/VarCopied.prefab");
        Row("varCopy.name", varCopied.name);
        Row("varCopy.yamlHasOrig", File.ReadAllText("Assets/Prefabs/VarCopied.prefab").Contains("value: OrigVar"));
        AssetDatabase.RenameAsset("Assets/Prefabs/OrigVar.prefab", "VarRenamed");
        Row("varRename.memName", origVar.name);
        Row("varRename.dirty", EditorUtility.IsDirty(origVar));
        Row("varRename.yamlHasOrig", File.ReadAllText("Assets/Prefabs/VarRenamed.prefab").Contains("value: OrigVar"));
    }
}

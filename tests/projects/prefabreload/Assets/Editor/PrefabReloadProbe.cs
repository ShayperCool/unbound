using System;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

public static class PrefabReloadProbe
{
    public static void RecordAndExit()
    {
        try { Record(); }
        finally { EditorApplication.Exit(0); }
    }

    public static void Record()
    {
        var outDir = Environment.GetEnvironmentVariable("PREFAB_RELOAD_OUT");
        if (string.IsNullOrEmpty(outDir)) throw new InvalidOperationException("PREFAB_RELOAD_OUT not set");
        Directory.CreateDirectory(outDir);
        var valuesPath = Path.Combine(outDir, "values.jsonl");
        using var writer = new StreamWriter(valuesPath, false, new UTF8Encoding(false));

        void Write(string key, object value)
        {
            string valStr = value switch
            {
                bool b => b ? "true" : "false",
                int i => i.ToString(System.Globalization.CultureInfo.InvariantCulture),
                string s => "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n") + "\"",
                null => "null",
                _ => "\"" + value.ToString().Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"",
            };
            writer.WriteLine($"{{\"k\":\"{key}\",\"v\":{valStr}}}");
            writer.Flush();
        }

        Directory.CreateDirectory("Assets/Probe");

        // 1. Base prefab with BoxCollider, Sub child, and HolderA(MoveX)/HolderB for reparenting test
        var baseSrc = new GameObject("Base");
        baseSrc.AddComponent<BoxCollider>().size = new Vector3(1, 2, 3);
        var sub = new GameObject("Sub");
        sub.transform.SetParent(baseSrc.transform, false);
        var holderA = new GameObject("HolderA");
        holderA.transform.SetParent(baseSrc.transform, false);
        var moveX = new GameObject("MoveX");
        moveX.transform.SetParent(holderA.transform, false);
        var holderB = new GameObject("HolderB");
        holderB.transform.SetParent(baseSrc.transform, false);
        PrefabUtility.SaveAsPrefabAsset(baseSrc, "Assets/Probe/Base.prefab");
        UnityEngine.Object.DestroyImmediate(baseSrc);
        var baseAsset = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Probe/Base.prefab");

        // 2. Plain Outer with its own child OwnChild + nested Base (saved override center.y = 9)
        var outerSrc = new GameObject("Outer");
        var n0 = (GameObject)PrefabUtility.InstantiatePrefab(baseAsset);
        n0.transform.SetParent(outerSrc.transform, false);
        n0.GetComponent<BoxCollider>().center = new Vector3(0, 9, 0);
        var ownChildSrc = new GameObject("OwnChild");
        ownChildSrc.transform.SetParent(outerSrc.transform, false);
        ownChildSrc.AddComponent<BoxCollider>().size = new Vector3(4, 5, 6);
        PrefabUtility.SaveAsPrefabAsset(outerSrc, "Assets/Probe/Outer.prefab");
        UnityEngine.Object.DestroyImmediate(outerSrc);
        var outerAsset = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Probe/Outer.prefab");

        // 3. Variant chain Base -> Var1 (center.y=9) -> GrandVar (center.z=4)
        var v1Inst = (GameObject)PrefabUtility.InstantiatePrefab(baseAsset);
        v1Inst.name = "Var1";
        v1Inst.GetComponent<BoxCollider>().center = new Vector3(0, 9, 0);
        PrefabUtility.SaveAsPrefabAsset(v1Inst, "Assets/Probe/Var1.prefab");
        UnityEngine.Object.DestroyImmediate(v1Inst);
        var var1Asset = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Probe/Var1.prefab");

        var gvInst = (GameObject)PrefabUtility.InstantiatePrefab(var1Asset);
        gvInst.name = "GrandVar";
        gvInst.GetComponent<BoxCollider>().center = new Vector3(0, 9, 4);
        PrefabUtility.SaveAsPrefabAsset(gvInst, "Assets/Probe/GrandVar.prefab");
        UnityEngine.Object.DestroyImmediate(gvInst);
        var grandVarAsset = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Probe/GrandVar.prefab");

        // 4. OuterRem nesting Base with Sub listed in m_RemovedGameObjects on disk
        var outerRemSrc = new GameObject("OuterRem");
        var nRem = (GameObject)PrefabUtility.InstantiatePrefab(baseAsset);
        nRem.transform.SetParent(outerRemSrc.transform, false);
        PrefabUtility.SaveAsPrefabAsset(outerRemSrc, "Assets/Probe/OuterRem.prefab");
        UnityEngine.Object.DestroyImmediate(outerRemSrc);
        AssetDatabase.TryGetGUIDAndLocalFileIdentifier(baseAsset.transform.Find("Sub").gameObject, out var baseGuid, out long subFid);
        var outerRemText = File.ReadAllText("Assets/Probe/OuterRem.prefab")
            .Replace("    m_RemovedGameObjects: []", $"    m_RemovedGameObjects:\n    - {{fileID: {subFid}, guid: {baseGuid}, type: 3}}");
        File.WriteAllText("Assets/Probe/OuterRem.prefab", outerRemText);
        AssetDatabase.ImportAsset("Assets/Probe/OuterRem.prefab", ImportAssetOptions.ForceUpdate);
        var outerRemAsset = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Probe/OuterRem.prefab");

        // 5. Diamond: Top nests Left (variant of Base, center.x=2) and Right (variant of Base, center.x=3)
        var leftInst = (GameObject)PrefabUtility.InstantiatePrefab(baseAsset);
        leftInst.name = "Left";
        leftInst.GetComponent<BoxCollider>().center = new Vector3(2, 0, 0);
        PrefabUtility.SaveAsPrefabAsset(leftInst, "Assets/Probe/Left.prefab");
        UnityEngine.Object.DestroyImmediate(leftInst);
        var leftAsset = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Probe/Left.prefab");

        var rightInst = (GameObject)PrefabUtility.InstantiatePrefab(baseAsset);
        rightInst.name = "Right";
        rightInst.GetComponent<BoxCollider>().center = new Vector3(3, 0, 0);
        PrefabUtility.SaveAsPrefabAsset(rightInst, "Assets/Probe/Right.prefab");
        UnityEngine.Object.DestroyImmediate(rightInst);
        var rightAsset = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Probe/Right.prefab");

        var topSrc = new GameObject("Top");
        var li = (GameObject)PrefabUtility.InstantiatePrefab(leftAsset);
        li.transform.SetParent(topSrc.transform, false);
        var ri = (GameObject)PrefabUtility.InstantiatePrefab(rightAsset);
        ri.transform.SetParent(topSrc.transform, false);
        PrefabUtility.SaveAsPrefabAsset(topSrc, "Assets/Probe/Top.prefab");
        UnityEngine.Object.DestroyImmediate(topSrc);
        var topAsset = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Probe/Top.prefab");

        // Scene instances of Outer and Var1 with their own recorded overrides
        var scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        var sceneOuter = (GameObject)PrefabUtility.InstantiatePrefab(outerAsset);
        sceneOuter.transform.localPosition = new Vector3(0, 42, 0);
        PrefabUtility.RecordPrefabInstancePropertyModifications(sceneOuter.transform);
        var sceneVar1 = (GameObject)PrefabUtility.InstantiatePrefab(var1Asset);
        sceneVar1.transform.localPosition = new Vector3(0, 21, 0);
        PrefabUtility.RecordPrefabInstancePropertyModifications(sceneVar1.transform);

        // Record InstanceIDs before Base save
        int outerId = outerAsset.GetInstanceID();
        var outerNestedGo = outerAsset.transform.GetChild(0).gameObject;
        int outerNestedId = outerNestedGo.GetInstanceID();
        int outerNestedBcId = outerNestedGo.GetComponent<BoxCollider>().GetInstanceID();
        var outerOwnChild = outerAsset.transform.Find("OwnChild").gameObject;
        int outerOwnChildId = outerOwnChild.GetInstanceID();
        var outerSubGo = outerNestedGo.transform.Find("Sub").gameObject;
        var outerMoveXGo = outerNestedGo.transform.Find("HolderA/MoveX").gameObject;
        int outerMoveXId = outerMoveXGo.GetInstanceID();
        var sceneOuterMoveXGo = sceneOuter.transform.GetChild(0).Find("HolderA/MoveX").gameObject;
        int sceneOuterMoveXId = sceneOuterMoveXGo.GetInstanceID();
        var sceneVar1MoveXGo = sceneVar1.transform.Find("HolderA/MoveX").gameObject;
        int sceneVar1MoveXId = sceneVar1MoveXGo.GetInstanceID();
        int var1Id = var1Asset.GetInstanceID();
        int grandVarId = grandVarAsset.GetInstanceID();
        int outerRemId = outerRemAsset.GetInstanceID();

        // Make unsaved edits on dependents (including stripped properties on Var1 that Base also changes)
        outerAsset.transform.localPosition = new Vector3(5, 0, 0);
        outerOwnChild.GetComponent<BoxCollider>().size = new Vector3(99, 99, 99);
        var unsavedRootComp = outerAsset.AddComponent<SphereCollider>();
        var unsavedNestedComp = outerNestedGo.AddComponent<SphereCollider>();

        var1Asset.transform.localPosition = new Vector3(6, 0, 0);
        var1Asset.GetComponent<BoxCollider>().size = new Vector3(99, 2, 3);
        var var1UnsavedComp = var1Asset.AddComponent<SphereCollider>();
        grandVarAsset.transform.localPosition = new Vector3(7, 0, 0);
        outerRemAsset.transform.localPosition = new Vector3(8, 0, 0);
        topAsset.transform.localPosition = new Vector3(9, 0, 0);

        // Save Base with new size.x = 77 and localPosition.x = 50
        baseAsset.GetComponent<BoxCollider>().size = new Vector3(77, 2, 3);
        baseAsset.transform.localPosition = new Vector3(50, 0, 0);
        var savedBase = PrefabUtility.SavePrefabAsset(baseAsset);
        Write("base.saved", savedBase != null);

        // Verify Outer after reload
        var reloadedNested = outerAsset.transform.GetChild(0).gameObject;
        var reloadedNestedBc = reloadedNested.GetComponent<BoxCollider>();
        var reloadedOwn = outerAsset.transform.Find("OwnChild").gameObject;
        Write("outer.identity", $"notNull={outerAsset != null} sameId={outerAsset.GetInstanceID() == outerId} sameNestedId={reloadedNested.GetInstanceID() == outerNestedId} sameBcId={reloadedNestedBc.GetInstanceID() == outerNestedBcId} sameOwnId={reloadedOwn.GetInstanceID() == outerOwnChildId}");
        Write("outer.state", $"posX={outerAsset.transform.localPosition.x} childCount={outerAsset.transform.childCount} sizeX={reloadedNestedBc.size.x} centerY={reloadedNestedBc.center.y} ownSizeX={reloadedOwn.GetComponent<BoxCollider>().size.x} dirty={EditorUtility.IsDirty(outerAsset)},{EditorUtility.IsDirty(outerAsset.transform)},{EditorUtility.IsDirty(reloadedOwn.GetComponent<BoxCollider>())}");
        Write("outer.unsavedComps", $"rootNull={unsavedRootComp == null} nestedNull={unsavedNestedComp == null}");

        // Verify Scene instances of Outer and Var1 updated while keeping their own recorded overrides
        var sceneNested = sceneOuter.transform.GetChild(0).gameObject;
        var sceneNestedBc = sceneNested.GetComponent<BoxCollider>();
        Write("scene.outer", $"posXY={sceneOuter.transform.localPosition.x},{sceneOuter.transform.localPosition.y} childCount={sceneOuter.transform.childCount} sizeX={sceneNestedBc.size.x} centerY={sceneNestedBc.center.y} rootSphere={sceneOuter.GetComponent<SphereCollider>() != null} nestedSphere={sceneNested.GetComponent<SphereCollider>() != null}");
        var sceneV1Bc = sceneVar1.GetComponent<BoxCollider>();
        Write("scene.var1", $"posXY={sceneVar1.transform.localPosition.x},{sceneVar1.transform.localPosition.y} sizeX={sceneV1Bc.size.x} centerY={sceneV1Bc.center.y} sphere={sceneVar1.GetComponent<SphereCollider>() != null}");

        // Verify Var1 & GrandVar (Var1 root localPosition is overridden to 0 in Var1.prefab)
        var v1Bc = var1Asset.GetComponent<BoxCollider>();
        Write("var1.after", $"sameId={var1Asset.GetInstanceID() == var1Id} posX={var1Asset.transform.localPosition.x} sizeX={v1Bc.size.x} centerY={v1Bc.center.y} unsavedCompNull={var1UnsavedComp == null} dirty={EditorUtility.IsDirty(var1Asset)}");
        var gvBc = grandVarAsset.GetComponent<BoxCollider>();
        Write("grandVar.after", $"sameId={grandVarAsset.GetInstanceID() == grandVarId} posX={grandVarAsset.transform.localPosition.x} sizeX={gvBc.size.x} centerYZ={gvBc.center.y},{gvBc.center.z} dirty={EditorUtility.IsDirty(grandVarAsset)}");

        // Verify OuterRem (RemovedGameObjects preserved)
        var remNested = outerRemAsset.transform.GetChild(0);
        Write("outerRem.after", $"sameId={outerRemAsset.GetInstanceID() == outerRemId} posX={outerRemAsset.transform.localPosition.x} sizeX={remNested.GetComponent<BoxCollider>().size.x} subRemoved={remNested.Find("Sub") == null} dirty={EditorUtility.IsDirty(outerRemAsset)}");

        // Verify Diamond Top
        var topLeft = topAsset.transform.GetChild(0).GetComponent<BoxCollider>();
        var topRight = topAsset.transform.GetChild(1).GetComponent<BoxCollider>();
        Write("diamond.after", $"posX={topAsset.transform.localPosition.x} left={topLeft.size.x},{topLeft.center.x} right={topRight.size.x},{topRight.center.x} dirty={EditorUtility.IsDirty(topAsset)}");

        // Verify dependents can be edited and saved afterwards (no stale refusal)
        outerAsset.transform.localPosition = new Vector3(11, 0, 0);
        EditorUtility.SetDirty(outerAsset.transform);
        outerRemAsset.transform.localPosition = new Vector3(13, 0, 0);
        EditorUtility.SetDirty(outerRemAsset.transform);
        AssetDatabase.SaveAssets();
        bool outerDisk = File.ReadAllText("Assets/Probe/Outer.prefab").Contains("x: 11");
        var outerRemSaved = File.ReadAllText("Assets/Probe/OuterRem.prefab");
        bool outerRemDisk = outerRemSaved.Contains("x: 13") && outerRemSaved.Contains($"fileID: {subFid}");
        var1Asset.GetComponent<BoxCollider>().center = new Vector3(0, 15, 0);
        bool var1Resaved = PrefabUtility.SavePrefabAsset(var1Asset) != null;
        bool var1Disk = File.ReadAllText("Assets/Probe/Var1.prefab").Contains("value: 15");
        Write("resave.afterReload", $"outer={outerDisk} outerRem={outerRemDisk} var1={var1Resaved},{var1Disk} dirty={EditorUtility.IsDirty(outerAsset.transform)},{EditorUtility.IsDirty(outerRemAsset.transform)}");

        // Structural change in Base: remove Sub, add Extra, and reparent MoveX from HolderA(0) -> HolderB(1)
        var baseContents = PrefabUtility.LoadPrefabContents("Assets/Probe/Base.prefab");
        UnityEngine.Object.DestroyImmediate(baseContents.transform.Find("Sub").gameObject);
        var extra = new GameObject("Extra");
        extra.transform.SetParent(baseContents.transform, false);
        var moveXContents = baseContents.transform.Find("HolderA/MoveX");
        var holderBContents = baseContents.transform.Find("HolderB");
        moveXContents.SetParent(holderBContents, false);
        PrefabUtility.SaveAsPrefabAsset(baseContents, "Assets/Probe/Base.prefab");
        PrefabUtility.UnloadPrefabContents(baseContents);
        var outerNestedAfter = outerAsset.transform.GetChild(0);
        var sceneNestedAfter = sceneOuter.transform.GetChild(0);
        var movedOuterX = outerNestedAfter.Find("HolderB/MoveX");
        var movedSceneOuterX = sceneNestedAfter.Find("HolderB/MoveX");
        var movedSceneVar1X = sceneVar1.transform.Find("HolderB/MoveX");
        Write("base.structure", $"outerSubNull={outerSubGo == null} outerHasSub={outerNestedAfter.Find("Sub") != null} outerHasExtra={outerNestedAfter.Find("Extra") != null} var1HasSub={var1Asset.transform.Find("Sub") != null} var1HasExtra={var1Asset.transform.Find("Extra") != null} grandVarHasExtra={grandVarAsset.transform.Find("Extra") != null} sceneHasSub={sceneNestedAfter.Find("Sub") != null} sceneHasExtra={sceneNestedAfter.Find("Extra") != null}");
        Write("base.reparent", $"outerMoveXAlive={outerMoveXGo != null} underB={movedOuterX != null} underA={outerNestedAfter.Find("HolderA/MoveX") != null} sameId={movedOuterX != null && movedOuterX.gameObject.GetInstanceID() == outerMoveXId} sceneOuterAlive={sceneOuterMoveXGo != null} sceneOuterB={movedSceneOuterX != null} sceneOuterA={sceneNestedAfter.Find("HolderA/MoveX") != null} sceneOuterSameId={movedSceneOuterX != null && movedSceneOuterX.gameObject.GetInstanceID() == sceneOuterMoveXId} sceneVar1Alive={sceneVar1MoveXGo != null} sceneVar1B={movedSceneVar1X != null} sceneVar1A={sceneVar1.transform.Find("HolderA/MoveX") != null} sceneVar1SameId={movedSceneVar1X != null && movedSceneVar1X.gameObject.GetInstanceID() == sceneVar1MoveXId}");

        writer.WriteLine("{\"k\":\"complete\",\"v\":true}");
        writer.Flush();
    }
}

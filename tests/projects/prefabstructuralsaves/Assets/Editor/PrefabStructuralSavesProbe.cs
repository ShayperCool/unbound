using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.RegularExpressions;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.TestTools;
using Object = UnityEngine.Object;

public class PrefabStructuralSavesProbe
{
    static readonly List<string> s_Updated = new List<string>();
    static readonly List<string> s_Events = new List<string>();

    static void OnUpdated(GameObject instance) => s_Updated.Add(instance == null ? "null" : instance.name);

    static void OnChanges(ref ObjectChangeEventStream stream)
    {
        for (int i = 0; i < stream.length; i++)
            s_Events.Add(stream.GetEventType(i).ToString());
    }

    static void ResetTracking()
    {
        s_Updated.Clear();
        s_Events.Clear();
    }

    static string Vec(Vector3 v) =>
        string.Format(CultureInfo.InvariantCulture, "({0:0.##},{1:0.##},{2:0.##})", v.x, v.y, v.z);

    static string TreeSummary(GameObject root)
    {
        if (root == null) return "null";
        return string.Join(";", root.GetComponentsInChildren<Transform>(true).Select(t =>
            $"{t.name}[{PrefabUtility.GetPrefabInstanceStatus(t.gameObject)}|root={PrefabUtility.IsAnyPrefabInstanceRoot(t.gameObject)}|out={PrefabUtility.IsOutermostPrefabInstanceRoot(t.gameObject)}|src={PrefabUtility.GetPrefabAssetPathOfNearestInstanceRoot(t.gameObject)}|comps={string.Join("+", t.GetComponents<Component>().Select(c => c == null ? "null" : c.GetType().Name))}]"));
    }

    static string YamlDocLayout(string path)
    {
        var text = File.ReadAllText(path);
        var parts = Regex.Split(text, @"(?=^--- !u!)", RegexOptions.Multiline);
        var docs = new List<(string ClassId, string FileId, bool Stripped, string PrefabInstance)>();
        foreach (var p in parts)
        {
            var m = Regex.Match(p, @"^--- !u!(\d+) &(-?\d+)( stripped)?\r?\n");
            if (!m.Success) continue;
            var piMatch = Regex.Match(p, @"m_PrefabInstance: \{fileID: (-?\d+)\}");
            docs.Add((m.Groups[1].Value, m.Groups[2].Value, m.Groups[3].Success, piMatch.Success ? piMatch.Groups[1].Value : "0"));
        }
        int piCount = docs.Count(d => d.ClassId == "1001");
        int goCount = docs.Count(d => d.ClassId == "1" && !d.Stripped);
        int strippedCount = docs.Count(d => d.Stripped);
        bool strippedFollowsOwnPi = true;
        string currentPi = null;
        foreach (var d in docs)
        {
            if (d.ClassId == "1001") currentPi = d.FileId;
            else if (d.Stripped && d.PrefabInstance != "0" && d.PrefabInstance != currentPi) strippedFollowsOwnPi = false;
        }
        int addedGoCount = Regex.Matches(text, @"^\s*- targetCorrespondingSourceObject:", RegexOptions.Multiline).Count;
        return $"pi={piCount}|go={goCount}|stripped={strippedCount}|orderOk={strippedFollowsOwnPi}|addedEntries={addedGoCount}";
    }

    static List<string> RemovedGameObjectFileIds(string path)
    {
        var text = File.ReadAllText(path);
        var m = Regex.Match(text, @"m_RemovedGameObjects:\s*\r?\n((?:\s+- \{fileID:[^\r\n]+\r?\n)+)");
        if (!m.Success) return new List<string>();
        var ids = new List<string>();
        foreach (Match item in Regex.Matches(m.Groups[1].Value, @"fileID:\s*(-?\d+)"))
            ids.Add(item.Groups[1].Value);
        return ids;
    }

    static string TryException(Action action)
    {
        try
        {
            action();
            return "none";
        }
        catch (Exception e)
        {
            return $"{e.GetType().Name}: {e.Message}";
        }
    }

    [UnityTest]
    public IEnumerator Run()
    {
        LogAssert.ignoreFailingMessages = true;
        var outDir = Environment.GetEnvironmentVariable("PREFAB_STRUCTURAL_SAVES_OUT");
        if (string.IsNullOrEmpty(outDir)) throw new InvalidOperationException("PREFAB_STRUCTURAL_SAVES_OUT not set");
        Directory.CreateDirectory(outDir);
        var valuesPath = Path.Combine(outDir, "values.jsonl");

        using var writer = new StreamWriter(valuesPath, false, new UTF8Encoding(false));

        void Write(string key, object value)
        {
            string valStr = value switch
            {
                bool b => b ? "true" : "false",
                int i => i.ToString(CultureInfo.InvariantCulture),
                string s => "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "") + "\"",
                null => "null",
                _ => "\"" + value.ToString().Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"",
            };
            writer.WriteLine($"{{\"k\":\"{key}\",\"v\":{valStr}}}");
            writer.Flush();
        }

        PrefabUtility.prefabInstanceUpdated += OnUpdated;
        ObjectChangeEvents.changesPublished += OnChanges;
        try
        {
            Directory.CreateDirectory("Assets/Probe");
            AssetDatabase.Refresh();
            EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
            yield return null;

            // --- Base prefabs ---
            var aSrc = new GameObject("BaseA");
            var aHolder = aSrc.AddComponent<StructuralHolder>();
            aHolder.count = 1;
            aHolder.label = "baseA";
            var aChild = new GameObject("AChild");
            aChild.transform.SetParent(aSrc.transform, false);
            aChild.AddComponent<BoxCollider>().size = new Vector3(1, 1, 1);
            var baseA = PrefabUtility.SaveAsPrefabAsset(aSrc, "Assets/Probe/BaseA.prefab");
            Object.DestroyImmediate(aSrc);

            var bSrc = new GameObject("InnerB");
            var bHolder = bSrc.AddComponent<StructuralHolder>();
            bHolder.count = 2;
            bHolder.label = "innerB";
            var innerB = PrefabUtility.SaveAsPrefabAsset(bSrc, "Assets/Probe/InnerB.prefab");
            Object.DestroyImmediate(bSrc);

            // =========================================================================
            // 1. Nested prefab instances inside variants and plain prefabs
            // =========================================================================
            var instA = (GameObject)PrefabUtility.InstantiatePrefab(baseA);
            instA.GetComponent<StructuralHolder>().count = 10;
            PrefabUtility.RecordPrefabInstancePropertyModifications(instA.GetComponent<StructuralHolder>());
            var nestedB = (GameObject)PrefabUtility.InstantiatePrefab(innerB, instA.transform);
            nestedB.transform.localPosition = new Vector3(3, 4, 5);
            nestedB.GetComponent<StructuralHolder>().count = 20;
            PrefabUtility.RecordPrefabInstancePropertyModifications(nestedB.GetComponent<StructuralHolder>());

            var varAdded = PrefabUtility.SaveAsPrefabAsset(instA, "Assets/Probe/VarWithAddedNested.prefab", out bool okVarAdded);
            var varAddedInst = (GameObject)PrefabUtility.InstantiatePrefab(varAdded);
            var varAddedInner = varAddedInst.transform.Find("InnerB");
            Write("nested.varAdded.asset", $"ok={okVarAdded}|type={PrefabUtility.GetPrefabAssetType(varAdded)}|srcStillBaseA={PrefabUtility.GetPrefabAssetPathOfNearestInstanceRoot(instA)}|yaml={YamlDocLayout("Assets/Probe/VarWithAddedNested.prefab")}");
            Write("nested.varAdded.roundtrip", $"count={varAddedInst.GetComponent<StructuralHolder>().count}|hasInner={varAddedInner != null}|innerCount={varAddedInner.GetComponent<StructuralHolder>().count}|innerPos={Vec(varAddedInner.localPosition)}");
            Object.DestroyImmediate(varAddedInst);

            // Plain root wrapping instA (which holds added nestedB)
            var plainWrap = new GameObject("PlainWrap");
            instA.transform.SetParent(plainWrap.transform, false);
            var plainWithNested = PrefabUtility.SaveAsPrefabAsset(plainWrap, "Assets/Probe/PlainWithNestedInInst.prefab", out bool okPlainNested);
            var plainNestedInst = (GameObject)PrefabUtility.InstantiatePrefab(plainWithNested);
            var pnInner = plainNestedInst.transform.Find("BaseA/InnerB");
            Write("nested.plainWrap", $"ok={okPlainNested}|type={PrefabUtility.GetPrefabAssetType(plainWithNested)}|yaml={YamlDocLayout("Assets/Probe/PlainWithNestedInInst.prefab")}|innerCount={pnInner?.GetComponent<StructuralHolder>().count}|innerPos={(pnInner != null ? Vec(pnInner.localPosition) : "null")}");
            Object.DestroyImmediate(plainNestedInst);
            Object.DestroyImmediate(plainWrap);

            // Variant of OuterPre (which already nests InnerB)
            var outerPreSrc = new GameObject("OuterPre");
            outerPreSrc.AddComponent<StructuralHolder>().count = 5;
            var preB = (GameObject)PrefabUtility.InstantiatePrefab(innerB, outerPreSrc.transform);
            preB.transform.localPosition = new Vector3(1, 0, 0);
            var outerPre = PrefabUtility.SaveAsPrefabAsset(outerPreSrc, "Assets/Probe/OuterPre.prefab");
            Object.DestroyImmediate(outerPreSrc);

            var outerPreInst = (GameObject)PrefabUtility.InstantiatePrefab(outerPre);
            outerPreInst.transform.GetChild(0).GetComponent<StructuralHolder>().count = 55;
            PrefabUtility.RecordPrefabInstancePropertyModifications(outerPreInst.transform.GetChild(0).GetComponent<StructuralHolder>());
            var varOfOuter = PrefabUtility.SaveAsPrefabAsset(outerPreInst, "Assets/Probe/VarOfOuter.prefab", out bool okVarOuter);
            var varOfOuterInst = (GameObject)PrefabUtility.InstantiatePrefab(varOfOuter);
            Write("nested.varOfOuter", $"ok={okVarOuter}|type={PrefabUtility.GetPrefabAssetType(varOfOuter)}|yaml={YamlDocLayout("Assets/Probe/VarOfOuter.prefab")}|innerCount={varOfOuterInst.transform.GetChild(0).GetComponent<StructuralHolder>().count}");
            Object.DestroyImmediate(varOfOuterInst);
            Object.DestroyImmediate(outerPreInst);

            // =========================================================================
            // 2. Removed GameObjects in variants (in-session DestroyImmediate + loaded from disk)
            // =========================================================================
            var baseSubSrc = new GameObject("BaseWithSub");
            baseSubSrc.AddComponent<StructuralHolder>().count = 7;
            var parentChild = new GameObject("ParentChild");
            parentChild.transform.SetParent(baseSubSrc.transform, false);
            var grandChild = new GameObject("GrandChild");
            grandChild.transform.SetParent(parentChild.transform, false);
            var baseSub = PrefabUtility.SaveAsPrefabAsset(baseSubSrc, "Assets/Probe/BaseWithSub.prefab");
            Object.DestroyImmediate(baseSubSrc);
            AssetDatabase.TryGetGUIDAndLocalFileIdentifier(baseSub.transform.Find("ParentChild").gameObject, out var baseSubGuid, out long parentChildFid);
            AssetDatabase.TryGetGUIDAndLocalFileIdentifier(baseSub.transform.Find("ParentChild/GrandChild").gameObject, out _, out long grandChildFid);

            var instRem = (GameObject)PrefabUtility.InstantiatePrefab(baseSub);
            bool hasOvBefore = PrefabUtility.HasPrefabInstanceAnyOverrides(instRem, false);
            Object.DestroyImmediate(instRem.transform.Find("ParentChild").gameObject);
            bool hasOvAfter = PrefabUtility.HasPrefabInstanceAnyOverrides(instRem, false);
            var varRemSession = PrefabUtility.SaveAsPrefabAsset(instRem, "Assets/Probe/VarRemovedSession.prefab", out bool okRemSession);
            var remSessionIds = RemovedGameObjectFileIds("Assets/Probe/VarRemovedSession.prefab");
            var varRemSessionInst = (GameObject)PrefabUtility.InstantiatePrefab(varRemSession);
            Write("removed.inSession", $"ok={okRemSession}|type={PrefabUtility.GetPrefabAssetType(varRemSession)}|ovBefore={hasOvBefore}|ovAfter={hasOvAfter}|removedCount={remSessionIds.Count}|hasParent={remSessionIds.Contains(parentChildFid.ToString(CultureInfo.InvariantCulture))}|hasGrand={remSessionIds.Contains(grandChildFid.ToString(CultureInfo.InvariantCulture))}|instChildren={varRemSessionInst.transform.childCount}");
            Object.DestroyImmediate(varRemSessionInst);
            Object.DestroyImmediate(instRem);

            // From disk: save a scene with BaseWithSub instance, inject m_RemovedGameObjects, reload scene
            var remScene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
            var diskInst = (GameObject)PrefabUtility.InstantiatePrefab(baseSub);
            EditorSceneManager.SaveScene(remScene, "Assets/Probe/RemovedScene.unity");
            var remSceneText = File.ReadAllText("Assets/Probe/RemovedScene.unity")
                .Replace("    m_RemovedGameObjects: []", $"    m_RemovedGameObjects:\n    - {{fileID: {parentChildFid}, guid: {baseSubGuid}, type: 3}}");
            File.WriteAllText("Assets/Probe/RemovedScene.unity", remSceneText);
            EditorSceneManager.OpenScene("Assets/Probe/RemovedScene.unity", OpenSceneMode.Single);
            yield return null;
            var loadedRemInst = GameObject.Find("BaseWithSub");
            var varRemDisk = PrefabUtility.SaveAsPrefabAsset(loadedRemInst, "Assets/Probe/VarRemovedDisk.prefab", out bool okRemDisk);
            var remDiskIds = RemovedGameObjectFileIds("Assets/Probe/VarRemovedDisk.prefab");
            // Control: adding KeepSibling to BaseWithSub merges KeepSibling into loadedRemInst while keeping ParentChild removed
            var baseSubContents = PrefabUtility.LoadPrefabContents("Assets/Probe/BaseWithSub.prefab");
            var keepSib = new GameObject("KeepSibling");
            keepSib.transform.SetParent(baseSubContents.transform, false);
            PrefabUtility.SaveAsPrefabAsset(baseSubContents, "Assets/Probe/BaseWithSub.prefab");
            PrefabUtility.UnloadPrefabContents(baseSubContents);
            Write("removed.fromDisk", $"ok={okRemDisk}|type={PrefabUtility.GetPrefabAssetType(varRemDisk)}|removedCount={remDiskIds.Count}|hasParent={remDiskIds.Contains(parentChildFid.ToString(CultureInfo.InvariantCulture))}|afterBaseSaveHasParent={loadedRemInst.transform.Find("ParentChild") != null}|afterBaseSaveHasSibling={loadedRemInst.transform.Find("KeepSibling") != null}");

            // =========================================================================
            // 3. Missing-prefab instances (in-session deleted vs scene-loaded without backup)
            // =========================================================================
            EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
            yield return null;
            var tempMissSrc = new GameObject("TempMiss");
            tempMissSrc.AddComponent<StructuralHolder>().count = 33;
            var tempMiss = PrefabUtility.SaveAsPrefabAsset(tempMissSrc, "Assets/Probe/TempMiss.prefab");
            Object.DestroyImmediate(tempMissSrc);
            var missInst = (GameObject)PrefabUtility.InstantiatePrefab(tempMiss);
            AssetDatabase.DeleteAsset("Assets/Probe/TempMiss.prefab");
            var statusDeleted = PrefabUtility.GetPrefabInstanceStatus(missInst);
            var fromDel = PrefabUtility.SaveAsPrefabAsset(missInst, "Assets/Probe/FromDeleted.prefab", out bool okFromDel);
            var statusAfterSave = PrefabUtility.GetPrefabInstanceStatus(missInst);
            ResetTracking();
            var fromDelConn = PrefabUtility.SaveAsPrefabAssetAndConnect(missInst, "Assets/Probe/FromDeletedConn.prefab", InteractionMode.AutomatedAction, out bool okFromDelConn);
            yield return null;
            Write("missing.inSessionDeleted", $"statusBefore={statusDeleted}|saveOk={okFromDel}|saveType={PrefabUtility.GetPrefabAssetType(fromDel)}|saveCount={fromDel.GetComponent<StructuralHolder>().count}|statusAfterSave={statusAfterSave}|connOk={okFromDelConn}|connType={PrefabUtility.GetPrefabAssetType(fromDelConn)}|connStatus={PrefabUtility.GetPrefabInstanceStatus(missInst)}|connSrc={PrefabUtility.GetPrefabAssetPathOfNearestInstanceRoot(missInst)}|updated={string.Join(",", s_Updated)}");
            Object.DestroyImmediate(missInst);

            // Scene-loaded missing prefab without backup
            var doomedSrc = new GameObject("Doomed");
            var doomed = PrefabUtility.SaveAsPrefabAsset(doomedSrc, "Assets/Probe/Doomed.prefab");
            Object.DestroyImmediate(doomedSrc);
            var missScene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
            PrefabUtility.InstantiatePrefab(doomed);
            EditorSceneManager.SaveScene(missScene, "Assets/Probe/MissingScene.unity");
            AssetDatabase.DeleteAsset("Assets/Probe/Doomed.prefab");
            EditorSceneManager.OpenScene("Assets/Probe/MissingScene.unity", OpenSceneMode.Single);
            yield return null;
            var loadedMissing = EditorSceneManager.GetActiveScene().GetRootGameObjects()[0];
            string excSaveMiss = TryException(() => PrefabUtility.SaveAsPrefabAsset(loadedMissing, "Assets/Probe/ShouldNotExist1.prefab"));
            string excConnMiss = TryException(() => PrefabUtility.SaveAsPrefabAssetAndConnect(loadedMissing, "Assets/Probe/ShouldNotExist2.prefab", InteractionMode.AutomatedAction));
            Write("missing.loadedNoBackup", $"status={PrefabUtility.GetPrefabInstanceStatus(loadedMissing)}|saveExc={excSaveMiss}|connExc={excConnMiss}|wrote1={File.Exists("Assets/Probe/ShouldNotExist1.prefab")}|wrote2={File.Exists("Assets/Probe/ShouldNotExist2.prefab")}");

            // =========================================================================
            // 4. Overwriting existing prefabs, SaveAsPrefabAssetAndConnect, contents, persistent, cycles
            // =========================================================================
            EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
            yield return null;
            var existSrc = new GameObject("ExistTarget");
            existSrc.AddComponent<StructuralHolder>().count = 100;
            existSrc.GetComponent<StructuralHolder>().label = "old";
            var existKeep = new GameObject("KeepChild");
            existKeep.transform.SetParent(existSrc.transform, false);
            existKeep.AddComponent<BoxCollider>().size = new Vector3(1, 2, 3);
            var existAsset = PrefabUtility.SaveAsPrefabAsset(existSrc, "Assets/Probe/ExistTarget.prefab");
            Object.DestroyImmediate(existSrc);

            var existVarInst = (GameObject)PrefabUtility.InstantiatePrefab(existAsset);
            existVarInst.GetComponent<StructuralHolder>().label = "varLabel";
            PrefabUtility.RecordPrefabInstancePropertyModifications(existVarInst.GetComponent<StructuralHolder>());
            var existVar = PrefabUtility.SaveAsPrefabAsset(existVarInst, "Assets/Probe/ExistVar.prefab");
            Object.DestroyImmediate(existVarInst);

            var otherInst = (GameObject)PrefabUtility.InstantiatePrefab(existAsset);
            otherInst.name = "OtherInst";
            otherInst.transform.position = new Vector3(9, 0, 0);
            otherInst.transform.Find("KeepChild").GetComponent<BoxCollider>().size = new Vector3(9, 9, 9);
            PrefabUtility.RecordPrefabInstancePropertyModifications(otherInst.transform.Find("KeepChild").GetComponent<BoxCollider>());

            var outsideRef = new GameObject("OutsideRef");
            var replacePlain = new GameObject("ReplaceRoot");
            replacePlain.transform.position = new Vector3(2, 3, 4);
            var repHolder = replacePlain.AddComponent<StructuralHolder>();
            repHolder.count = 200;
            repHolder.label = "new";
            repHolder.target = outsideRef;
            var repKeep = new GameObject("KeepChild");
            repKeep.transform.SetParent(replacePlain.transform, false);
            repKeep.AddComponent<BoxCollider>().size = new Vector3(4, 5, 6);
            var repExtra = new GameObject("ExtraChild");
            repExtra.transform.SetParent(replacePlain.transform, false);
            yield return null;

            ResetTracking();
            int existIdBefore = existAsset.GetInstanceID();
            var replaced = PrefabUtility.SaveAsPrefabAssetAndConnect(replacePlain, "Assets/Probe/ExistTarget.prefab", InteractionMode.UserAction, out bool okReplace);
            yield return null;
            var updatedSorted = string.Join(",", s_Updated.OrderBy(x => x, StringComparer.Ordinal));
            Write("overwrite.connectPlainOverExisting", $"ok={okReplace}|sameAsset={replaced == existAsset && replaced.GetInstanceID() == existIdBefore}|plainSrc={PrefabUtility.GetPrefabAssetPathOfNearestInstanceRoot(replacePlain)}|plainName={replacePlain.name}|plainPos={Vec(replacePlain.transform.position)}|plainTargetKept={ReferenceEquals(replacePlain.GetComponent<StructuralHolder>().target, outsideRef)}|assetTargetNull={replaced.GetComponent<StructuralHolder>().target == null}|otherCount={otherInst.GetComponent<StructuralHolder>().count}|otherKeepSize={Vec(otherInst.transform.Find("KeepChild").GetComponent<BoxCollider>().size)}|otherHasExtra={otherInst.transform.Find("ExtraChild") != null}|varCount={existVar.GetComponent<StructuralHolder>().count}|varLabel={existVar.GetComponent<StructuralHolder>().label}|updated={updatedSorted}|events={string.Join(",", s_Events)}");

            // SaveAsPrefabAssetAndConnect of an instance to a NEW path: UserAction vs AutomatedAction control
            var instUser = (GameObject)PrefabUtility.InstantiatePrefab(baseA);
            instUser.name = "InstConnUser";
            instUser.transform.position = new Vector3(7, 8, 9);
            instUser.GetComponent<StructuralHolder>().count = 77;
            PrefabUtility.RecordPrefabInstancePropertyModifications(instUser.GetComponent<StructuralHolder>());
            instUser.AddComponent<SphereCollider>().radius = 3f;
            yield return null;
            ResetTracking();
            var connVarUser = PrefabUtility.SaveAsPrefabAssetAndConnect(instUser, "Assets/Probe/ConnVarUser.prefab", InteractionMode.UserAction, out bool okConnUser);
            yield return null;
            Write("overwrite.connectInstNewUser", $"ok={okConnUser}|type={PrefabUtility.GetPrefabAssetType(connVarUser)}|src={PrefabUtility.GetPrefabAssetPathOfNearestInstanceRoot(instUser)}|name={instUser.name}|pos={Vec(instUser.transform.position)}|addedComps={PrefabUtility.GetAddedComponents(instUser).Count}|updated={string.Join(",", s_Updated)}|events={string.Join(",", s_Events)}");

            var instAuto = (GameObject)PrefabUtility.InstantiatePrefab(baseA);
            instAuto.name = "InstConnAuto";
            yield return null;
            ResetTracking();
            var connVarAuto = PrefabUtility.SaveAsPrefabAssetAndConnect(instAuto, "Assets/Probe/ConnVarAuto.prefab", InteractionMode.AutomatedAction, out bool okConnAuto);
            yield return null;
            Write("overwrite.connectInstNewAuto", $"ok={okConnAuto}|type={PrefabUtility.GetPrefabAssetType(connVarAuto)}|src={PrefabUtility.GetPrefabAssetPathOfNearestInstanceRoot(instAuto)}|updated={string.Join(",", s_Updated)}|events={string.Join(",", s_Events)}");

            // Instance over OWN Regular prefab (with another live scene instance verifying propagation)
            var baseAPeer = (GameObject)PrefabUtility.InstantiatePrefab(baseA);
            baseAPeer.name = "BaseAPeer";
            var instOwn = (GameObject)PrefabUtility.InstantiatePrefab(baseA);
            instOwn.GetComponent<StructuralHolder>().count = 88;
            PrefabUtility.RecordPrefabInstancePropertyModifications(instOwn.GetComponent<StructuralHolder>());
            instOwn.AddComponent<SphereCollider>().radius = 2f;
            yield return null;
            ResetTracking();
            int baseAIdBefore = baseA.GetInstanceID();
            var savedOwn = PrefabUtility.SaveAsPrefabAssetAndConnect(instOwn, "Assets/Probe/BaseA.prefab", InteractionMode.AutomatedAction, out bool okOwn);
            yield return null;
            Write("overwrite.instOverOwnRegular", $"ok={okOwn}|sameAsset={savedOwn == baseA && savedOwn.GetInstanceID() == baseAIdBefore}|type={PrefabUtility.GetPrefabAssetType(savedOwn)}|baseCount={baseA.GetComponent<StructuralHolder>().count}|peerCount={baseAPeer.GetComponent<StructuralHolder>().count}|peerSphere={baseAPeer.GetComponent<SphereCollider>() != null}|instAddedComps={PrefabUtility.GetAddedComponents(instOwn).Count}");

            // Instance over OWN Variant prefab
            var varOwnSrc = (GameObject)PrefabUtility.InstantiatePrefab(baseA);
            varOwnSrc.GetComponent<StructuralHolder>().count = 11;
            PrefabUtility.RecordPrefabInstancePropertyModifications(varOwnSrc.GetComponent<StructuralHolder>());
            var varOwn = PrefabUtility.SaveAsPrefabAsset(varOwnSrc, "Assets/Probe/VarOwn.prefab");
            Object.DestroyImmediate(varOwnSrc);
            var varOwnInst = (GameObject)PrefabUtility.InstantiatePrefab(varOwn);
            varOwnInst.GetComponent<StructuralHolder>().count = 12;
            PrefabUtility.RecordPrefabInstancePropertyModifications(varOwnInst.GetComponent<StructuralHolder>());
            yield return null;
            ResetTracking();
            int varOwnIdBefore = varOwn.GetInstanceID();
            var savedVarOwn = PrefabUtility.SaveAsPrefabAssetAndConnect(varOwnInst, "Assets/Probe/VarOwn.prefab", InteractionMode.AutomatedAction, out bool okVarOwn);
            yield return null;
            Write("overwrite.instOverOwnVariant", $"ok={okVarOwn}|sameAsset={savedVarOwn == varOwn && savedVarOwn.GetInstanceID() == varOwnIdBefore}|type={PrefabUtility.GetPrefabAssetType(savedVarOwn)}|count={varOwn.GetComponent<StructuralHolder>().count}|instSrc={PrefabUtility.GetPrefabAssetPathOfNearestInstanceRoot(varOwnInst)}|events={string.Join(",", s_Events)}");

            // Instance over ANOTHER existing Regular prefab (Regular -> Variant): SaveAsPrefabAsset vs SaveAsPrefabAssetAndConnect
            var other1Src = new GameObject("OtherExist1");
            other1Src.AddComponent<StructuralHolder>().count = 301;
            PrefabUtility.SaveAsPrefabAsset(other1Src, "Assets/Probe/OtherExist1.prefab");
            Object.DestroyImmediate(other1Src);
            var other2Src = new GameObject("OtherExist2");
            other2Src.AddComponent<StructuralHolder>().count = 302;
            PrefabUtility.SaveAsPrefabAsset(other2Src, "Assets/Probe/OtherExist2.prefab");
            Object.DestroyImmediate(other2Src);

            var instForOther = (GameObject)PrefabUtility.InstantiatePrefab(baseA);
            instForOther.GetComponent<StructuralHolder>().count = 95;
            PrefabUtility.RecordPrefabInstancePropertyModifications(instForOther.GetComponent<StructuralHolder>());
            var overOtherSave = PrefabUtility.SaveAsPrefabAsset(instForOther, "Assets/Probe/OtherExist1.prefab", out bool okOverOtherSave);
            var srcAfterSaveOnly = PrefabUtility.GetPrefabAssetPathOfNearestInstanceRoot(instForOther);
            var overOtherConn = PrefabUtility.SaveAsPrefabAssetAndConnect(instForOther, "Assets/Probe/OtherExist2.prefab", InteractionMode.AutomatedAction, out bool okOverOtherConn);
            var srcAfterConn = PrefabUtility.GetPrefabAssetPathOfNearestInstanceRoot(instForOther);
            Write("overwrite.instOverOther", $"saveOk={okOverOtherSave}|saveType={PrefabUtility.GetPrefabAssetType(overOtherSave)}|saveCount={overOtherSave.GetComponent<StructuralHolder>().count}|srcAfterSave={srcAfterSaveOnly}|connOk={okOverOtherConn}|connType={PrefabUtility.GetPrefabAssetType(overOtherConn)}|connCount={overOtherConn.GetComponent<StructuralHolder>().count}|srcAfterConn={srcAfterConn}");

            // Plain GO over existing Variant (Variant -> Regular), updating live scene instance
            var varRepSrc = (GameObject)PrefabUtility.InstantiatePrefab(baseA);
            var varToReplace = PrefabUtility.SaveAsPrefabAsset(varRepSrc, "Assets/Probe/VarToReplace.prefab");
            Object.DestroyImmediate(varRepSrc);
            var varRepSceneInst = (GameObject)PrefabUtility.InstantiatePrefab(varToReplace);
            var plainOverVar = new GameObject("PlainOverVar");
            plainOverVar.AddComponent<StructuralHolder>().count = 777;
            yield return null;
            ResetTracking();
            var replacedVar = PrefabUtility.SaveAsPrefabAssetAndConnect(plainOverVar, "Assets/Probe/VarToReplace.prefab", InteractionMode.AutomatedAction, out bool okPlainOverVar);
            yield return null;
            Write("overwrite.plainOverVariant", $"ok={okPlainOverVar}|type={PrefabUtility.GetPrefabAssetType(replacedVar)}|sceneInstCount={varRepSceneInst.GetComponent<StructuralHolder>().count}|plainSrc={PrefabUtility.GetPrefabAssetPathOfNearestInstanceRoot(plainOverVar)}|events={string.Join(",", s_Events)}");

            // LoadPrefabContents: Regular & Variant saves (same, new, other existing)
            var otherContentsSrc = new GameObject("OtherForContents");
            PrefabUtility.SaveAsPrefabAsset(otherContentsSrc, "Assets/Probe/OtherForContents.prefab");
            Object.DestroyImmediate(otherContentsSrc);
            var regContents = PrefabUtility.LoadPrefabContents("Assets/Probe/BaseA.prefab");
            regContents.GetComponent<StructuralHolder>().count = 444;
            var rcSame = PrefabUtility.SaveAsPrefabAssetAndConnect(regContents, "Assets/Probe/BaseA.prefab", InteractionMode.AutomatedAction, out bool okRcSame);
            bool rcIsInstSame = PrefabUtility.IsPartOfPrefabInstance(regContents);
            var rcNew = PrefabUtility.SaveAsPrefabAssetAndConnect(regContents, "Assets/Probe/ContentsConnNew.prefab", InteractionMode.AutomatedAction, out bool okRcNew);
            string rcSrcNew = PrefabUtility.GetPrefabAssetPathOfNearestInstanceRoot(regContents);
            var rcOther = PrefabUtility.SaveAsPrefabAsset(regContents, "Assets/Probe/OtherForContents.prefab", out bool okRcOther);
            PrefabUtility.UnloadPrefabContents(regContents);
            Write("overwrite.contentsRegular", $"sameOk={okRcSame}|sameCount={rcSame.GetComponent<StructuralHolder>().count}|isInstSame={rcIsInstSame}|newOk={okRcNew}|newSrc={rcSrcNew}|otherOk={okRcOther}|otherCount={rcOther.GetComponent<StructuralHolder>().count}");

            var varContents = PrefabUtility.LoadPrefabContents("Assets/Probe/VarOwn.prefab");
            varContents.GetComponent<StructuralHolder>().count = 22;
            var vcCopy = PrefabUtility.SaveAsPrefabAsset(varContents, "Assets/Probe/VarContentsCopy.prefab", out bool okVcCopy);
            var vcConn = PrefabUtility.SaveAsPrefabAssetAndConnect(varContents, "Assets/Probe/VarContentsConn.prefab", InteractionMode.AutomatedAction, out bool okVcConn);
            string vcConnSrc = PrefabUtility.GetPrefabAssetPathOfNearestInstanceRoot(varContents);
            PrefabUtility.UnloadPrefabContents(varContents);
            Write("overwrite.contentsVariant", $"copyOk={okVcCopy}|copyType={PrefabUtility.GetPrefabAssetType(vcCopy)}|copyCount={vcCopy.GetComponent<StructuralHolder>().count}|connOk={okVcConn}|connType={PrefabUtility.GetPrefabAssetType(vcConn)}|connSrc={vcConnSrc}");

            // Persistent prefab asset saved to a new path
            var fromAsset = PrefabUtility.SaveAsPrefabAsset(baseA, "Assets/Probe/FromAsset.prefab", out bool okFromAsset);
            Write("overwrite.persistentAsset", $"ok={okFromAsset}|type={PrefabUtility.GetPrefabAssetType(fromAsset)}|count={fromAsset.GetComponent<StructuralHolder>().count}");

            // Cyclic nesting check vs non-cyclic control
            var cycleBaseSrc = new GameObject("CycleBase");
            var cycleBase = PrefabUtility.SaveAsPrefabAsset(cycleBaseSrc, "Assets/Probe/CycleBase.prefab");
            Object.DestroyImmediate(cycleBaseSrc);
            var cycleWrap = new GameObject("CycleWrap");
            PrefabUtility.InstantiatePrefab(cycleBase, cycleWrap.transform);
            string cycleExc = TryException(() => PrefabUtility.SaveAsPrefabAsset(cycleWrap, "Assets/Probe/CycleBase.prefab"));
            var cycleCtrl = PrefabUtility.SaveAsPrefabAsset(cycleWrap, "Assets/Probe/CycleOk.prefab", out bool okCycleCtrl);
            Object.DestroyImmediate(cycleWrap);
            Write("overwrite.cyclic", $"exc={cycleExc}|ctrlOk={okCycleCtrl}|ctrlType={PrefabUtility.GetPrefabAssetType(cycleCtrl)}");

            // =========================================================================
            // 5. Dependent reload and clean re-save while LoadPrefabContents is open
            // =========================================================================
            var base3Src = new GameObject("Base3");
            base3Src.AddComponent<StructuralHolder>().count = 10;
            base3Src.GetComponent<StructuralHolder>().label = "b3_init";
            var base3 = PrefabUtility.SaveAsPrefabAsset(base3Src, "Assets/Probe/Base3.prefab");
            Object.DestroyImmediate(base3Src);

            var outer3Src = new GameObject("Outer3");
            outer3Src.AddComponent<StructuralHolder>().count = 100;
            PrefabUtility.InstantiatePrefab(base3, outer3Src.transform);
            var outer3 = PrefabUtility.SaveAsPrefabAsset(outer3Src, "Assets/Probe/Outer3.prefab");
            Object.DestroyImmediate(outer3Src);

            var var3Inst = (GameObject)PrefabUtility.InstantiatePrefab(base3);
            var var3 = PrefabUtility.SaveAsPrefabAsset(var3Inst, "Assets/Probe/Var3.prefab");
            Object.DestroyImmediate(var3Inst);

            var outer3Contents = PrefabUtility.LoadPrefabContents("Assets/Probe/Outer3.prefab");
            var var3Contents = PrefabUtility.LoadPrefabContents("Assets/Probe/Var3.prefab");
            outer3Contents.GetComponent<StructuralHolder>().count = 101;
            outer3Contents.transform.GetChild(0).GetComponent<StructuralHolder>().label = "outer3_override";
            PrefabUtility.RecordPrefabInstancePropertyModifications(outer3Contents.transform.GetChild(0).GetComponent<StructuralHolder>());
            var3Contents.GetComponent<StructuralHolder>().label = "var3_override";
            PrefabUtility.RecordPrefabInstancePropertyModifications(var3Contents.GetComponent<StructuralHolder>());
            yield return null;

            base3.GetComponent<StructuralHolder>().count = 20;
            base3.GetComponent<StructuralHolder>().label = "b3_saved";
            base3.AddComponent<SphereCollider>().radius = 5f;
            ResetTracking();
            PrefabUtility.SavePrefabAsset(base3, out bool okBase3);
            yield return null;
            var openUpdatedSorted = string.Join(",", s_Updated.OrderBy(x => x, StringComparer.Ordinal));

            Write("openContents.afterBaseSave",
                $"ok={okBase3}|updated={openUpdatedSorted}"
                + $"|outer3Asset={outer3.transform.GetChild(0).GetComponent<StructuralHolder>().count}/{outer3.transform.GetChild(0).GetComponent<StructuralHolder>().label}/sphere={outer3.transform.GetChild(0).GetComponent<SphereCollider>() != null}"
                + $"|var3Asset={var3.GetComponent<StructuralHolder>().count}/{var3.GetComponent<StructuralHolder>().label}/sphere={var3.GetComponent<SphereCollider>() != null}"
                + $"|outer3ContentsRoot={outer3Contents.GetComponent<StructuralHolder>().count}"
                + $"|outer3ContentsNested={outer3Contents.transform.GetChild(0).GetComponent<StructuralHolder>().count}/{outer3Contents.transform.GetChild(0).GetComponent<StructuralHolder>().label}/sphere={outer3Contents.transform.GetChild(0).GetComponent<SphereCollider>() != null}"
                + $"|var3Contents={var3Contents.GetComponent<StructuralHolder>().count}/{var3Contents.GetComponent<StructuralHolder>().label}/sphere={var3Contents.GetComponent<SphereCollider>() != null}");

            var resavedOuter3 = PrefabUtility.SaveAsPrefabAsset(outer3Contents, "Assets/Probe/Outer3.prefab", out bool okResaveOuter3);
            var resavedVar3 = PrefabUtility.SaveAsPrefabAsset(var3Contents, "Assets/Probe/Var3.prefab", out bool okResaveVar3);
            PrefabUtility.UnloadPrefabContents(outer3Contents);
            PrefabUtility.UnloadPrefabContents(var3Contents);

            Write("openContents.resave",
                $"outer3Ok={okResaveOuter3}|outer3Root={resavedOuter3.GetComponent<StructuralHolder>().count}|outer3Nested={resavedOuter3.transform.GetChild(0).GetComponent<StructuralHolder>().count}/{resavedOuter3.transform.GetChild(0).GetComponent<StructuralHolder>().label}/sphere={resavedOuter3.transform.GetChild(0).GetComponent<SphereCollider>() != null}"
                + $"|var3Ok={okResaveVar3}|var3={resavedVar3.GetComponent<StructuralHolder>().count}/{resavedVar3.GetComponent<StructuralHolder>().label}/sphere={resavedVar3.GetComponent<SphereCollider>() != null}");

            Write("complete", true);
        }
        finally
        {
            PrefabUtility.prefabInstanceUpdated -= OnUpdated;
            ObjectChangeEvents.changesPublished -= OnChanges;
        }
    }
}

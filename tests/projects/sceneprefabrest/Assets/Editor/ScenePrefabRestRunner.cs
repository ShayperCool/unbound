using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEditor.SceneTemplate;
using UnityEngine;
using UnityEngine.SceneManagement;

class ProbePreviewStage : PreviewSceneStage
{
    public int closeCount;
    protected override GUIContent CreateHeaderContent() => new GUIContent("ProbePreview");
    protected override void OnCloseStage()
    {
        closeCount++;
        base.OnCloseStage();
    }
}

public static class ScenePrefabRestRunner
{
    const string OutVar = "SCENE_PREFAB_REST_OUT";
    static readonly StringBuilder s_Out = new StringBuilder();

    static void Emit(string key, object value)
    {
        string text;
        if (value == null) text = "null";
        else if (value is bool b) text = b ? "true" : "false";
        else if (value is float f) text = f.ToString("R", CultureInfo.InvariantCulture);
        else text = value.ToString();
        s_Out.Append("{\"k\":").Append(JsonStr(key)).Append(",\"v\":").Append(JsonStr(text)).Append("}\n");
    }

    static string JsonStr(string s)
    {
        var sb = new StringBuilder(s.Length + 2).Append('"');
        foreach (char c in s)
        {
            if (c == '\\') sb.Append("\\\\");
            else if (c == '"') sb.Append("\\\"");
            else if (c == '\n') sb.Append("\\n");
            else if (c == '\r') sb.Append("\\r");
            else if (c == '\t') sb.Append("\\t");
            else sb.Append(c);
        }
        return sb.Append('"').ToString();
    }

    static string TryEval(Func<object> f)
    {
        try { var r = f(); return r == null ? "null" : r.ToString(); }
        catch (TargetInvocationException tie) { var e = tie.InnerException ?? tie; return "ERR:" + e.GetType().Name; }
        catch (Exception e) { return "ERR:" + e.GetType().Name; }
    }

    static bool IsExecuteMethod()
    {
        foreach (var arg in Environment.GetCommandLineArgs())
            if (arg == "-executeMethod") return true;
        return false;
    }

    [InitializeOnLoadMethod]
    static void AutoRun()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(OutVar))) return;
        if (IsExecuteMethod()) return;
        Record();
    }

    public static void Record()
    {
        var dir = Environment.GetEnvironmentVariable(OutVar);
        if (string.IsNullOrEmpty(dir)) return;
        Directory.CreateDirectory(dir);
        s_Out.Clear();

        try
        {
            RecordSceneTemplateAsset();
            RecordSceneHierarchyHooks();
            RecordStageNavigationAndPrefabStage();
            s_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            File.WriteAllText(Path.Combine(dir, "values.jsonl"), s_Out.ToString(), new UTF8Encoding(false));
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            if (IsExecuteMethod()) EditorApplication.Exit(1);
            return;
        }

        if (IsExecuteMethod()) EditorApplication.Exit(0);
    }

    static void RecordSceneTemplateAsset()
    {
        var tpl = ScriptableObject.CreateInstance<SceneTemplateAsset>();
        var hasCloneableProp = typeof(SceneTemplateAsset).GetProperty("hasCloneableDependencies", BindingFlags.Instance | BindingFlags.NonPublic);
        var getPathMethod = typeof(SceneTemplateAsset).GetMethod("GetTemplateScenePath", BindingFlags.Instance | BindingFlags.NonPublic);
        var isValidPipeMethod = typeof(SceneTemplateAsset).GetMethod("IsValidPipeline", BindingFlags.Static | BindingFlags.NonPublic);
        var createPipeMethod = typeof(SceneTemplateAsset).GetMethod("CreatePipeline", BindingFlags.Instance | BindingFlags.NonPublic);

        Emit("tpl.def.isValid", tpl.isValid);
        Emit("tpl.def.deps", tpl.dependencies == null ? "null" : tpl.dependencies.Length.ToString(CultureInfo.InvariantCulture));
        Emit("tpl.def.fields", $"{(tpl.templateName == null ? "null" : tpl.templateName)}|{(tpl.description == null ? "null" : tpl.description)}|{tpl.addToDefaults}|{tpl.templateScene == null}|{tpl.preview == null}|{tpl.badge == null}|{tpl.templatePipeline == null}");
        Emit("tpl.def.hasCloneable", hasCloneableProp?.GetValue(tpl));
        Emit("tpl.def.scenePath", getPathMethod?.Invoke(tpl, null));
        Emit("tpl.def.pipe", $"{isValidPipeMethod?.Invoke(null, new object[] { null })}|{createPipeMethod?.Invoke(tpl, null) == null}");

        var pipeScript = AssetDatabase.LoadAssetAtPath<MonoScript>("Assets/Editor/ProbeTemplatePipeline.cs");
        tpl.templatePipeline = pipeScript;
        var createdPipe = createPipeMethod?.Invoke(tpl, null);
        Emit("tpl.set.pipe", $"script={pipeScript != null}|valid={isValidPipeMethod?.Invoke(null, new object[] { pipeScript })}|createdType={createdPipe?.GetType().Name ?? "null"}");

        var absScript = AssetDatabase.LoadAssetAtPath<MonoScript>("Assets/Editor/AbstractProbePipeline.cs");
        tpl.templatePipeline = absScript;
        Emit("tpl.set.abstractPipe", $"script={absScript != null}|valid={isValidPipeMethod?.Invoke(null, new object[] { absScript })}|create={TryEval(() => createPipeMethod?.Invoke(tpl, null))}");
        tpl.templatePipeline = null;

        var sceneAsset = AssetDatabase.LoadAssetAtPath<SceneAsset>("Assets/Scenes/Probe.unity");
        tpl.templateScene = sceneAsset;
        tpl.templateName = "Probe Template";
        tpl.description = "Template description";
        tpl.addToDefaults = true;
        tpl.dependencies = new[]
        {
            new DependencyInfo { dependency = sceneAsset, instantiationMode = TemplateInstantiationMode.Reference },
            new DependencyInfo { dependency = sceneAsset, instantiationMode = TemplateInstantiationMode.Clone },
        };
        Emit("tpl.set.isValid", tpl.isValid);
        Emit("tpl.set.scenePath", getPathMethod?.Invoke(tpl, null));
        Emit("tpl.set.hasCloneable", hasCloneableProp?.GetValue(tpl));
        tpl.dependencies[1].instantiationMode = TemplateInstantiationMode.Reference;
        Emit("tpl.set.noCloneable", hasCloneableProp?.GetValue(tpl));

        // Save and reload .scenetemplate asset
        tpl.dependencies[1].instantiationMode = TemplateInstantiationMode.Clone;
        const string tplPath = "Assets/ProbeTemplate.scenetemplate";
        AssetDatabase.CreateAsset(tpl, tplPath);
        AssetDatabase.SaveAssets();
        var reloaded = AssetDatabase.LoadAssetAtPath<SceneTemplateAsset>(tplPath);
        Emit("tpl.reload", reloaded == null ? "null" : $"{reloaded.templateName}|{reloaded.description}|{reloaded.addToDefaults}|{reloaded.isValid}|{reloaded.dependencies?.Length}|{(reloaded.dependencies?.Length > 1 ? reloaded.dependencies[1].instantiationMode.ToString() : "none")}");
    }

    static void RecordSceneHierarchyHooks()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity", OpenSceneMode.Single);
        var activeScene = SceneManager.GetActiveScene();

        SceneHierarchyHooks.SubSceneInfo defInfo = default;
        Emit("hooks.subinfo.def", $"{defInfo.isValid}|{defInfo.transform == null}|{defInfo.scene.IsValid()}|{defInfo.sceneAsset == null}|{defInfo.sceneName == null}|{defInfo.color}");

        var root = new GameObject("HooksRoot");
        var child = new GameObject("HooksChild");
        child.transform.SetParent(root.transform);
        var other = new GameObject("HooksOther");

        var validInfo = new SceneHierarchyHooks.SubSceneInfo { transform = root.transform, scene = activeScene, sceneName = "Sub1", color = new Color32(10, 20, 30, 255) };
        Emit("hooks.subinfo.valid", $"{validInfo.isValid}|{validInfo.sceneName}|{validInfo.color.r},{validInfo.color.g},{validInfo.color.b},{validInfo.color.a}");

        // Validation and basic hierarchy checks (no subscenes)
        SceneHierarchyHooks.provideSubScenes = null;
        Emit("hooks.canParent.null", TryEval(() => SceneHierarchyHooks.CanSetNewParent(null, null)));
        Emit("hooks.canParent.basic", $"toNull={SceneHierarchyHooks.CanSetNewParent(root.transform, null)}|self={SceneHierarchyHooks.CanSetNewParent(root.transform, root.transform)}|toChild={SceneHierarchyHooks.CanSetNewParent(root.transform, child.transform)}|childToRoot={SceneHierarchyHooks.CanSetNewParent(child.transform, root.transform)}|toOther={SceneHierarchyHooks.CanSetNewParent(root.transform, other.transform)}");

        Emit("hooks.canMove.nullT", TryEval(() => SceneHierarchyHooks.CanMoveTransformToScene(null, activeScene)));
        Emit("hooks.canMove.badScene", TryEval(() => SceneHierarchyHooks.CanMoveTransformToScene(root.transform, default)));
        Emit("hooks.canMove.basic", SceneHierarchyHooks.CanMoveTransformToScene(root.transform, activeScene));

        // SubScene hierarchy checks with provideSubScenes
        var subScene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Additive);
        var subSceneGo = new GameObject("InSubScene");
        SceneManager.MoveGameObjectToScene(subSceneGo, subScene);
        SceneHierarchyHooks.provideSubScenes = () => new[]
        {
            new SceneHierarchyHooks.SubSceneInfo { transform = child.transform, scene = subScene }
        };
        try
        {
            Emit("hooks.sub.canMove", $"ownerSelf={SceneHierarchyHooks.CanMoveTransformToScene(child.transform, subScene)}|ownerParent={SceneHierarchyHooks.CanMoveTransformToScene(root.transform, subScene)}|other={SceneHierarchyHooks.CanMoveTransformToScene(other.transform, subScene)}");
            Emit("hooks.sub.canParent", $"rootToSubObj={SceneHierarchyHooks.CanSetNewParent(root.transform, subSceneGo.transform)}|childToSubObj={SceneHierarchyHooks.CanSetNewParent(child.transform, subSceneGo.transform)}|otherToSubObj={SceneHierarchyHooks.CanSetNewParent(other.transform, subSceneGo.transform)}");
        }
        finally
        {
            SceneHierarchyHooks.provideSubScenes = null;
            EditorSceneManager.CloseScene(subScene, true);
        }

        // Events & internal dispatchers
        var calls = new List<string>();
        Action<GenericMenu, GameObject> goHandler = (m, g) => calls.Add($"go:{m != null}:{g?.name}");
        Action<GenericMenu, Scene> scHandler = (m, s) => calls.Add($"sc:{m != null}:{s.IsValid()}");
        Action<GenericMenu, SceneHierarchyHooks.SubSceneInfo> subHandler = (m, info) => calls.Add($"sub:{m != null}:{info.sceneName}");
        Action<GenericMenu> createHandler = m => calls.Add($"create:{m != null}");

        SceneHierarchyHooks.addItemsToGameObjectContextMenu += goHandler;
        SceneHierarchyHooks.addItemsToSceneHeaderContextMenu += scHandler;
        SceneHierarchyHooks.addItemsToSubSceneHeaderContextMenu += subHandler;
        SceneHierarchyHooks.addItemsToCreateMenu += createHandler;
        try
        {
            var t = typeof(SceneHierarchyHooks);
            var menu = new GenericMenu();
            t.GetMethod("AddCustomGameObjectContextMenuItems", BindingFlags.Static | BindingFlags.NonPublic)?.Invoke(null, new object[] { menu, root });
            t.GetMethod("AddCustomSceneHeaderContextMenuItems", BindingFlags.Static | BindingFlags.NonPublic)?.Invoke(null, new object[] { menu, activeScene });
            t.GetMethod("AddCustomSubSceneHeaderContextMenuItems", BindingFlags.Static | BindingFlags.NonPublic)?.Invoke(null, new object[] { menu, validInfo });
            t.GetMethod("AddCustomItemsToCreateMenu", BindingFlags.Static | BindingFlags.NonPublic)?.Invoke(null, new object[] { menu });
            Emit("hooks.events", string.Join("|", calls));
        }
        finally
        {
            SceneHierarchyHooks.addItemsToGameObjectContextMenu -= goHandler;
            SceneHierarchyHooks.addItemsToSceneHeaderContextMenu -= scHandler;
            SceneHierarchyHooks.addItemsToSubSceneHeaderContextMenu -= subHandler;
            SceneHierarchyHooks.addItemsToCreateMenu -= createHandler;
        }

        Emit("hooks.reload", TryEval(() => { SceneHierarchyHooks.ReloadAllSceneHierarchies(); return "ok"; }));
    }

    static void RecordStageNavigationAndPrefabStage()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity", OpenSceneMode.Single);
        var activeScene = SceneManager.GetActiveScene();

        // StageNavigationManager via reflection (internal ScriptableSingleton)
        var snmType = typeof(Stage).Assembly.GetType("UnityEditor.SceneManagement.StageNavigationManager");
        var snmInstance = snmType?.BaseType?.GetProperty("instance", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic)?.GetValue(null);
        var curStageProp = snmType?.GetProperty("currentStage", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public);
        var mainStageProp = snmType?.GetProperty("mainStage", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public);
        var historyProp = snmType?.GetProperty("stageHistory", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public);
        var getStageMethod = snmType?.GetMethod("GetStage", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public);

        var cur0 = curStageProp?.GetValue(snmInstance) as Stage;
        var main0 = mainStageProp?.GetValue(snmInstance) as MainStage;
        var hist0 = historyProp?.GetValue(snmInstance) as List<Stage>;
        var sceneStage0 = getStageMethod?.Invoke(snmInstance, new object[] { activeScene }) as Stage;
        Emit("stage.init", $"snm={snmInstance != null}|curIsMain={cur0 is MainStage}|curEqMain={cur0 == main0}|histCount={hist0?.Count}|sceneStageEqMain={sceneStage0 == main0}|curPrefabNull={PrefabStageUtility.GetCurrentPrefabStage() == null}");

        // Create a real prefab asset + instance
        var srcGo = new GameObject("StageTestRoot");
        var srcChild = new GameObject("StageTestChild");
        srcChild.transform.SetParent(srcGo.transform);
        const string pfPath = "Assets/StageTest.prefab";
        var pfAsset = PrefabUtility.SaveAsPrefabAsset(srcGo, pfPath);
        UnityEngine.Object.DestroyImmediate(srcGo);
        var pfInst = (GameObject)PrefabUtility.InstantiatePrefab(pfAsset);
        var plainGo = new GameObject("PlainGo");

        // OpenPrefab validation errors
        Emit("stage.open.null", TryEval(() => PrefabStageUtility.OpenPrefab(null)));
        Emit("stage.open.empty", TryEval(() => PrefabStageUtility.OpenPrefab("")));
        Emit("stage.open.badExt", TryEval(() => PrefabStageUtility.OpenPrefab("Assets/NotAPrefab.txt")));
        Emit("stage.open.missing", TryEval(() => PrefabStageUtility.OpenPrefab("Assets/MissingPrefab.prefab")));
        Emit("stage.open.nonInst", TryEval(() => PrefabStageUtility.OpenPrefab(pfPath, plainGo)));

        // OpenPrefab in Isolation
        var stIso = PrefabStageUtility.OpenPrefab(pfPath);
        var curAfterIso = curStageProp?.GetValue(snmInstance) as Stage;
        Emit("stage.open.iso", stIso == null ? "null" : $"path={stIso.assetPath}|mode={stIso.mode}|rootName={stIso.prefabContentsRoot?.name}|childCount={stIso.prefabContentsRoot?.transform.childCount}|sceneValid={stIso.scene.IsValid()}|isCur={PrefabStageUtility.GetCurrentPrefabStage() == stIso}|byGo={PrefabStageUtility.GetPrefabStage(stIso.prefabContentsRoot) == stIso}|snmCur={curAfterIso == stIso}|utilCur={StageUtility.GetCurrentStage() == stIso}|partOf={stIso.IsPartOfPrefabContents(stIso.prefabContentsRoot)}|plainPartOf={stIso.IsPartOfPrefabContents(plainGo)}");
        var supportsSaveCur = snmType?.GetMethod("Internal_CurrentNonMainStageSupportsSaving", BindingFlags.Static | BindingFlags.NonPublic);
        Emit("stage.open.isoExtra", stIso == null ? "null" : $"sceneName={stIso.scene.name}|scenePath={stIso.scene.path}|cull={stIso.GetCombinedSceneCullingMaskForCamera()}|goCull={stIso.prefabContentsRoot.sceneCullingMask}|supportsSave={supportsSaveCur?.Invoke(null, null)}");

        // StageHandle.FindComponentsOfType matches Stage.FindComponentsOfType for preview scenes
        var stageFound = stIso.FindComponentsOfType<Transform>();
        var handleFound = stIso.stageHandle.FindComponentsOfType<Transform>();
        Emit("stage.handle.find", $"stage={stageFound.Length}|handle={handleFound.Length}|firstNonNull={stIso.stageHandle.FindComponentOfType<Transform>() != null}");
        Emit("stage.handle.invalid", TryEval(() => default(StageHandle).FindComponentsOfType<Transform>()));
        var mainH = StageUtility.GetMainStageHandle();
        Emit("stage.handle.contains", $"defAsset={TryEval(() => default(StageHandle).Contains(pfAsset))}|defGo={TryEval(() => default(StageHandle).Contains(plainGo))}|mainAsset={mainH.Contains(pfAsset)}|mainGo={mainH.Contains(plainGo)}|mainPrev={mainH.Contains(stIso.prefabContentsRoot)}|prevRoot={stIso.stageHandle.Contains(stIso.prefabContentsRoot)}");
        var defSceneH = StageUtility.GetStageHandle(default(Scene));
        var assetH = StageUtility.GetStageHandle(pfAsset);
        var defSceneStage = StageUtility.GetStage(default(Scene));
        var unopenedPrev = ScriptableObject.CreateInstance<ProbePreviewStage>();
        var unopenedH = unopenedPrev.stageHandle;
        UnityEngine.Object.DestroyImmediate(unopenedPrev);
        Emit("stage.handle.defaultScene", $"defValid={defSceneH.IsValid()}|defIsMain={defSceneH == mainH}|assetValid={assetH.IsValid()}|assetIsMain={assetH == mainH}|defStageIsMain={defSceneStage == main0}|defStageNull={defSceneStage == null}|unopenedValid={unopenedH.IsValid()}|unopenedIsMain={unopenedH == mainH}");
        var getErrMethod = typeof(Stage).GetMethod("GetErrorMessage", BindingFlags.Instance | BindingFlags.NonPublic);
        var saveCurMethod = snmType?.GetMethod("Internal_SaveCurrentStage", BindingFlags.Static | BindingFlags.NonPublic);
        Emit("stage.base.saveDiscard", $"mainErrNull={getErrMethod?.Invoke(main0, null) == null}|saveUnmodPrefab={TryEval(() => { saveCurMethod?.Invoke(null, null); return "ok"; })}");

        // PlaceGameObjectInCurrentStage preserves world position (worldPositionStays: true)
        stIso.prefabContentsRoot.transform.position = new Vector3(10f, 0f, 0f);
        var placed = new GameObject("PlacedWorld");
        placed.transform.position = new Vector3(3f, 4f, 5f);
        StageUtility.PlaceGameObjectInCurrentStage(placed);
        Emit("stage.place.worldPos", $"parented={placed.transform.parent == stIso.prefabContentsRoot.transform}|world={placed.transform.position.x},{placed.transform.position.y},{placed.transform.position.z}|local={placed.transform.localPosition.x},{placed.transform.localPosition.y},{placed.transform.localPosition.z}");
        UnityEngine.Object.DestroyImmediate(placed);
        stIso.prefabContentsRoot.transform.position = Vector3.zero;

        // OpenPrefab with unrelated prefab instance throws ArgumentException
        var otherSrc = new GameObject("OtherPrefab");
        const string otherPfPath = "Assets/StageOther.prefab";
        var otherPfAsset = PrefabUtility.SaveAsPrefabAsset(otherSrc, otherPfPath);
        UnityEngine.Object.DestroyImmediate(otherSrc);
        var otherInst = (GameObject)PrefabUtility.InstantiatePrefab(otherPfAsset);
        Emit("stage.open.unrelated", TryEval(() => PrefabStageUtility.OpenPrefab(pfPath, otherInst)));

        // OpenPrefab with null instance + InContext -> clamps to InIsolation
        var stClamp = PrefabStageUtility.OpenPrefab(pfPath, null, PrefabStage.Mode.InContext);
        Emit("stage.open.clampIso", stClamp == null ? "null" : $"mode={stClamp.mode}|same={stClamp == stIso}");

        // OpenPrefab in Context from instance
        var stCtx = PrefabStageUtility.OpenPrefab(pfPath, pfInst);
        Emit("stage.open.ctx", stCtx == null ? "null" : $"mode={stCtx.mode}|fromInst={stCtx.openedFromInstanceObject == pfInst}|fromRoot={stCtx.openedFromInstanceRoot == pfInst}|isCur={PrefabStageUtility.GetCurrentPrefabStage() == stCtx}");
        ulong baseMask = SceneCullingMasks.MainStageSceneViewObjects;
        ulong modInst = GameObjectUtility.ModifyMaskIfGameObjectIsHiddenForPrefabModeInContext(baseMask, pfInst);
        ulong modChild = GameObjectUtility.ModifyMaskIfGameObjectIsHiddenForPrefabModeInContext(baseMask, pfInst.transform.GetChild(0).gameObject);
        ulong modPlain = GameObjectUtility.ModifyMaskIfGameObjectIsHiddenForPrefabModeInContext(baseMask, plainGo);
        Emit("stage.open.ctxExtra", stCtx == null ? "null" : $"sceneName={stCtx.scene.name}|scenePath={stCtx.scene.path}|cull={stCtx.GetCombinedSceneCullingMaskForCamera()}|goCull={stCtx.prefabContentsRoot.sceneCullingMask}|modInst={modInst}|modChild={modChild}|modPlain={modPlain}");

        // stageChanged fires BEFORE closing/destroying previousStage (previousStage still alive)
        var eventLog = new List<string>();
        var stageChangedEvt = snmType?.GetEvent("stageChanged", BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic);
        Action<Stage, Stage> onStageChanged = (prev, next) => eventLog.Add($"changed:prevAlive={prev != null}:prevType={prev?.GetType().Name}:nextType={next?.GetType().Name}");
        Action<PrefabStage> onClosing = ps => eventLog.Add($"closing:{ps != null}");
        stageChangedEvt?.AddEventHandler(snmInstance, onStageChanged);
        PrefabStage.prefabStageClosing += onClosing;
        try
        {
            StageUtility.GoToMainStage();
        }
        finally
        {
            stageChangedEvt?.RemoveEventHandler(snmInstance, onStageChanged);
            PrefabStage.prefabStageClosing -= onClosing;
        }
        Emit("stage.events.order", string.Join("|", eventLog));

        // PreviewSceneStage culling mask (unopened == 0; opened == EditorSceneManager.GetSceneCullingMask(scene)) + GoToStage/GoBackToPreviousStage
        var customStage = ScriptableObject.CreateInstance<ProbePreviewStage>();
        var getMaskMethod = typeof(Stage).GetMethod("GetSceneCullingMask", BindingFlags.Instance | BindingFlags.NonPublic);
        ulong maskBefore = (ulong)getMaskMethod.Invoke(customStage, null);
        StageUtility.GoToStage(customStage, true);
        bool switched = StageUtility.GetCurrentStage() == customStage;
        ulong maskAfter = (ulong)getMaskMethod.Invoke(customStage, null);
        ulong expectedAfter = EditorSceneManager.GetSceneCullingMask(customStage.scene);
        StageUtility.GoBackToPreviousStage();
        Emit("stage.preview.custom", $"maskBefore={maskBefore}|switched={switched}|maskMatches={maskAfter == expectedAfter}|backMain={StageUtility.GetCurrentStage() is MainStage}|closed={customStage.closeCount}");

        // Reopen prefab stage then OpenScene returns to MainStage
        var stReopen = PrefabStageUtility.OpenPrefab(pfPath);
        var isPathOpen = typeof(PrefabStageUtility).GetMethod("IsAssetPathOpenInAnyPrefabStage", BindingFlags.Static | BindingFlags.NonPublic);
        var isRootInAny = typeof(PrefabStageUtility).GetMethod("IsGameObjectThePrefabRootInAnyPrefabStage", BindingFlags.Static | BindingFlags.NonPublic);
        var hasUnsavedProp = typeof(Stage).GetProperty("hasUnsavedChanges", BindingFlags.Instance | BindingFlags.NonPublic);
        bool dirtyBefore = (bool)hasUnsavedProp.GetValue(stReopen);
        EditorSceneManager.MarkSceneDirty(stReopen.scene);
        bool dirtyAfter = (bool)hasUnsavedProp.GetValue(stReopen);
        Emit("stage.queries.open", $"pathOpen={isPathOpen?.Invoke(null, new object[] { pfPath })}|rootInAny={isRootInAny?.Invoke(null, new object[] { stReopen.prefabContentsRoot })}|plainInAny={isRootInAny?.Invoke(null, new object[] { plainGo })}|dirtyBefore={dirtyBefore}|dirtyAfter={dirtyAfter}");
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity", OpenSceneMode.Single);
        Emit("stage.sceneOpened.backMain", $"{StageUtility.GetCurrentStage() is MainStage}|{PrefabStageUtility.GetCurrentPrefabStage() == null}");

        // Restore stIso for final backMain row compatibility
        PrefabStageUtility.OpenPrefab(pfPath);

        // Return to MainStage
        StageUtility.GoToMainStage();
        var curAfterMain = curStageProp?.GetValue(snmInstance) as Stage;
        Emit("stage.backMain", $"curIsMain={curAfterMain is MainStage}|curPrefabNull={PrefabStageUtility.GetCurrentPrefabStage() == null}|utilCurIsMain={StageUtility.GetCurrentStage() is MainStage}");
    }
}

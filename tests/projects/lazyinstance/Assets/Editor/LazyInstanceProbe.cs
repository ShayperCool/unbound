using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;

/// <summary>
/// Play-mode probe covering LazyLoadReference and instance ID parity for:
/// 1. Async single scene loads (SceneManager.LoadSceneAsync with LoadSceneMode.Single).
/// 2. AssetBundle loads (bundle object, bundled assets, prefab, clone, bundled scene, unload).
/// 3. Saving newly created objects (AssetDatabase.CreateAsset, AddObjectToAsset, PrefabUtility.SaveAsPrefabAsset).
/// 4. YAML save of unresolved / broken / arbitrary nonzero / destroyed / valid LazyLoadReference fields.
/// </summary>
[InitializeOnLoad]
public static class LazyInstanceProbe
{
    const string Variable = "LAZY_INSTANCE_OUT";
    static readonly StringBuilder s_Out = new StringBuilder();
    static readonly HashSet<string> s_Keys = new HashSet<string>();
    static readonly List<string> s_Logs = new List<string>();
    static IEnumerator<bool> s_Steps;

    static LazyInstanceProbe()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
        EditorApplication.playModeStateChanged += state =>
        {
            if (state != PlayModeStateChange.EnteredPlayMode) return;
            Application.logMessageReceived += (message, stack, type) =>
            {
                if (type != LogType.Log) s_Logs.Add(type + ": " + message.Split('\n')[0]);
            };
            s_Steps = Steps();
            EditorApplication.update += Tick;
        };
    }

    public static void Record()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        EditorApplication.EnterPlaymode();
    }

    static void Tick()
    {
        bool more;
        try { more = s_Steps.MoveNext(); }
        catch (Exception e) { Put("run.threw", e.GetType().FullName + ": " + e.Message); more = false; }
        if (more) return;
        EditorApplication.update -= Tick;
        Put("complete", true);
        File.WriteAllText(Path.Combine(Environment.GetEnvironmentVariable(Variable), "values.jsonl"), s_Out.ToString());
        EditorApplication.Exit(0);
    }

    static void Put(string key, object value)
    {
        if (!s_Keys.Add(key)) key = key + "#" + s_Keys.Count;
        if (value is bool b)
        {
            s_Out.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":").Append(b ? "true" : "false").Append("}\n");
            return;
        }
        if (value is int i)
        {
            s_Out.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":").Append(i.ToString(CultureInfo.InvariantCulture)).Append("}\n");
            return;
        }
        var text = Convert.ToString(value, CultureInfo.InvariantCulture) ?? "null";
        s_Out.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":\"").Append(Escape(text)).Append("\"}\n");
    }

    static string Escape(string s) => s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\t", "\\t");

    static void Logs(string key)
    {
        Put(key + ".logs", string.Join(" | ", s_Logs));
        s_Logs.Clear();
    }

    static bool TryAssignLazy<T>(T obj, out string exName) where T : Object
    {
        try
        {
            var r = new LazyLoadReference<T>(obj);
            exName = r.isSet && !r.isBroken && r.asset == obj ? "ok" : "bad";
            return true;
        }
        catch (Exception ex)
        {
            exName = ex.GetType().Name + ": " + ex.Message.Split('\n')[0];
            return false;
        }
    }

    static void Observe(string prefix, Object obj)
    {
        if (obj == null) { Put(prefix + ".missing", true); return; }
        int id = obj.GetInstanceID();
        var byId = new LazyLoadReference<Object>(id);
        bool persistent = EditorUtility.IsPersistent(obj);
        TryAssignLazy(obj, out var byAsset);
        Put(prefix + ".sign", Math.Sign(id));
        Put(prefix + ".persistent", persistent);
        Put(prefix + ".valid", Resources.InstanceIDIsValid(id));
        Put(prefix + ".lookup", Resources.InstanceIDToObject(id) == obj);
        Put(prefix + ".lazyById", byId.isSet && !byId.isBroken && byId.asset == obj);
        Put(prefix + ".lazyByAsset", byAsset);
    }

    static GameObject FindNamed(string name)
    {
        foreach (var go in Object.FindObjectsByType<GameObject>(FindObjectsInactive.Include, FindObjectsSortMode.None))
            if (go.name == name) return go;
        return null;
    }

    static string YamlField(string assetPath, string fieldName)
    {
        string full = Path.Combine(Path.GetDirectoryName(Application.dataPath), assetPath);
        if (!File.Exists(full)) return "<missing>";
        string prefix = "  " + fieldName + ": ";
        foreach (var line in File.ReadAllLines(full))
            if (line.StartsWith(prefix, StringComparison.Ordinal))
                return line.Substring(prefix.Length).Trim();
        return "<not-found>";
    }

    static IEnumerator<bool> Steps()
    {
        yield return true;

        foreach (var step in AsyncSingleSceneProbe()) yield return step;
        foreach (var step in AssetBundleProbe()) yield return step;
        SaveNewObjectsProbe();
        YamlSaveUnresolvedLazyProbe();
    }

    // ------------------------------------------------------------------ 1. Async single scene load

    static IEnumerable<bool> AsyncSingleSceneProbe()
    {
        var initialA = FindNamed("InitialA");
        var initialB = FindNamed("InitialB");
        int doomedId = initialB != null ? initialB.GetInstanceID() : 0;

        int ddolFileId = initialA != null ? initialA.GetInstanceID() : 0;
        if (initialA != null) Object.DontDestroyOnLoad(initialA);

        var ddolNew = new GameObject("DdolNew");
        int ddolNewId = ddolNew.GetInstanceID();
        Object.DontDestroyOnLoad(ddolNew);

        Put("asyncSingle.before.ddolFile.sign", Math.Sign(ddolFileId));
        Put("asyncSingle.before.ddolNew.sign", Math.Sign(ddolNewId));
        Put("asyncSingle.before.doomed.sign", Math.Sign(doomedId));

        var op = SceneManager.LoadSceneAsync("Single", LoadSceneMode.Single);
        while (!op.isDone) yield return true;
        yield return true;

        Put("asyncSingle.after.ddolFile.sameId", initialA != null && initialA.GetInstanceID() == ddolFileId);
        Observe("asyncSingle.after.ddolFile", initialA);
        Put("asyncSingle.after.ddolNew.sameId", ddolNew != null && ddolNew.GetInstanceID() == ddolNewId);
        Observe("asyncSingle.after.ddolNew", ddolNew);

        var doomedLazy = new LazyLoadReference<GameObject>(doomedId);
        Put("asyncSingle.after.doomed.valid", Resources.InstanceIDIsValid(doomedId));
        Put("asyncSingle.after.doomed.broken", doomedLazy.isSet && doomedLazy.isBroken);

        var singleA = FindNamed("SingleA");
        var singleB = FindNamed("SingleB");
        Observe("asyncSingle.singleA.go", singleA);
        if (singleA != null)
        {
            Observe("asyncSingle.singleA.transform", singleA.transform);
            Observe("asyncSingle.singleA.marker", singleA.GetComponent<IdMarker>());
            Observe("asyncSingle.singleA.camera", singleA.GetComponent<Camera>());
            Observe("asyncSingle.singleA.box", singleA.GetComponent<BoxCollider>());
        }
        Observe("asyncSingle.singleB.go", singleB);
        if (singleB != null)
        {
            Observe("asyncSingle.singleB.transform", singleB.transform);
            Observe("asyncSingle.singleB.marker", singleB.GetComponent<IdMarker>());
        }

        if (initialA != null) Object.Destroy(initialA);
        Object.Destroy(ddolNew);
        Logs("asyncSingle");
    }

    // ------------------------------------------------------------------ 2. AssetBundle loads

    static IEnumerable<bool> AssetBundleProbe()
    {
        string bundleDir = Path.Combine(Application.streamingAssetsPath, "bundles");
        var things = AssetBundle.LoadFromFile(Path.Combine(bundleDir, "things"));
        Observe("bundle.things.bundle", things);

        var mat = things.LoadAsset<Material>("assets/bundled/thing.mat");
        var mesh = things.LoadAsset<Mesh>("assets/bundled/wedge.asset");
        var txt = things.LoadAsset<TextAsset>("assets/bundled/notes.txt");
        var tex = things.LoadAsset<Texture2D>("assets/bundled/checker.png");
        var prefab = things.LoadAsset<GameObject>("assets/bundled/thing.prefab");

        Observe("bundle.things.mat", mat);
        Observe("bundle.things.mesh", mesh);
        Observe("bundle.things.txt", txt);
        Observe("bundle.things.tex", tex);
        Observe("bundle.things.prefab", prefab);
        if (prefab != null)
        {
            Observe("bundle.things.prefab.transform", prefab.transform);
            var child = prefab.transform.Find("Child");
            if (child != null) Observe("bundle.things.prefab.child", child.gameObject);
        }

        var clone = Object.Instantiate(prefab);
        Observe("bundle.things.clone", clone);
        if (clone != null) Observe("bundle.things.clone.transform", clone.transform);
        Object.Destroy(clone);

        var sceneBundle = AssetBundle.LoadFromFile(Path.Combine(bundleDir, "scene"));
        Observe("bundle.scene.bundle", sceneBundle);
        var op = SceneManager.LoadSceneAsync("BundleScene", LoadSceneMode.Additive);
        while (!op.isDone) yield return true;
        yield return true;

        var cube = FindNamed("SceneCube");
        Observe("bundle.scene.cube.go", cube);
        if (cube != null) Observe("bundle.scene.cube.transform", cube.transform);

        int matId = mat != null ? mat.GetInstanceID() : 0;
        var unloadOp = SceneManager.UnloadSceneAsync("BundleScene");
        if (unloadOp != null) while (!unloadOp.isDone) yield return true;
        sceneBundle.Unload(true);
        things.Unload(true);
        yield return true;

        var unloadedLazy = new LazyLoadReference<Material>(matId);
        Put("bundle.afterUnload.mat.valid", Resources.InstanceIDIsValid(matId));
        Put("bundle.afterUnload.mat.broken", unloadedLazy.isSet && unloadedLazy.isBroken);
        Logs("bundle");
    }

    // ------------------------------------------------------------------ 3. Saving newly created objects

    static void SaveNewObjectsProbe()
    {
        // 3a. Newly created ScriptableObject -> AssetDatabase.CreateAsset
        var so = ScriptableObject.CreateInstance<LazyHolderData>();
        so.tagValue = 42;
        int soIdBefore = so.GetInstanceID();
        var soLazyBefore = new LazyLoadReference<LazyHolderData>(soIdBefore);
        Observe("saveNew.so.before", so);

        AssetDatabase.CreateAsset(so, "Assets/CreatedSO.asset");
        int soIdAfter = so.GetInstanceID();
        Put("saveNew.so.sameId", soIdAfter == soIdBefore);
        Put("saveNew.so.lazyBeforeStillResolves", soLazyBefore.isSet && !soLazyBefore.isBroken && ReferenceEquals(soLazyBefore.asset, so));
        Observe("saveNew.so.after", so);
        var loadedSo = AssetDatabase.LoadAssetAtPath<LazyHolderData>("Assets/CreatedSO.asset");
        Put("saveNew.so.loadSameRef", ReferenceEquals(loadedSo, so));
        Put("saveNew.so.loadSameId", loadedSo != null && loadedSo.GetInstanceID() == soIdAfter);

        // 3b. Newly created sub-asset -> AddObjectToAsset + SaveAssets
        var sub = ScriptableObject.CreateInstance<LazyHolderData>();
        sub.name = "SubSO";
        sub.tagValue = 7;
        int subIdBefore = sub.GetInstanceID();
        Observe("saveNew.sub.before", sub);
        AssetDatabase.AddObjectToAsset(sub, so);
        Put("saveNew.sub.afterAdd.sameId", sub.GetInstanceID() == subIdBefore);
        Observe("saveNew.sub.afterAdd", sub);
        AssetDatabase.SaveAssets();
        Put("saveNew.sub.afterSave.sameId", sub.GetInstanceID() == subIdBefore);
        Observe("saveNew.sub.afterSave", sub);

        // 3c. Newly created Material -> AssetDatabase.CreateAsset
        var mat = new Material(Shader.Find("Hidden/InternalErrorShader"));
        int matIdBefore = mat.GetInstanceID();
        Observe("saveNew.mat.before", mat);
        AssetDatabase.CreateAsset(mat, "Assets/CreatedMat.mat");
        Put("saveNew.mat.sameId", mat.GetInstanceID() == matIdBefore);
        Observe("saveNew.mat.after", mat);

        // 3d. Newly created GameObject -> PrefabUtility.SaveAsPrefabAsset
        var go = new GameObject("NewPrefabSrc");
        var child = new GameObject("NewChild");
        child.transform.SetParent(go.transform, false);
        int goIdBefore = go.GetInstanceID();
        Observe("saveNew.prefabSrc.before", go);
        var prefabAsset = PrefabUtility.SaveAsPrefabAsset(go, "Assets/CreatedPrefab.prefab");
        Put("saveNew.prefabSrc.sameId", go.GetInstanceID() == goIdBefore);
        Observe("saveNew.prefabSrc.after", go);
        Observe("saveNew.prefabAsset.go", prefabAsset);
        if (prefabAsset != null)
        {
            Observe("saveNew.prefabAsset.transform", prefabAsset.transform);
            var pChild = prefabAsset.transform.Find("NewChild");
            if (pChild != null) Observe("saveNew.prefabAsset.child", pChild.gameObject);
        }
        Object.DestroyImmediate(go);
        Logs("saveNew");
    }

    // ------------------------------------------------------------------ 4. YAML save of unresolved LazyLoadReference

    static void YamlSaveUnresolvedLazyProbe()
    {
        var targetMat = AssetDatabase.LoadAssetAtPath<Material>("Assets/TargetMat.mat");
        var holder = AssetDatabase.LoadAssetAtPath<LazyHolderData>("Assets/BrokenHolder.asset");

        Put("yamlSave.loaded.broken.isSet", holder.brokenExternal.isSet);
        Put("yamlSave.loaded.broken.isBroken", holder.brokenExternal.isBroken);
        Put("yamlSave.loaded.broken.sign", Math.Sign(holder.brokenExternal.instanceID));
        Put("yamlSave.loaded.valid.match", holder.validRef.isSet && !holder.validRef.isBroken && holder.validRef.asset == targetMat);
        Put("yamlSave.loaded.null.isSet", holder.nullRef.isSet);

        var tempMat = new Material(Shader.Find("Hidden/InternalErrorShader"));
        int destroyedId = tempMat.GetInstanceID();
        Object.DestroyImmediate(tempMat);

        var liveMat = new Material(Shader.Find("Hidden/InternalErrorShader"));

        holder.arbitraryNonzero = new LazyLoadReference<Material>(123456);
        holder.destroyedRuntime = new LazyLoadReference<Material>(destroyedId);
        holder.liveRuntime = new LazyLoadReference<Material>(liveMat.GetInstanceID());
        holder.tagValue = 2;
        EditorUtility.SetDirty(holder);
        AssetDatabase.SaveAssets();

        Put("yamlSave.resaved.brokenExternal", YamlField("Assets/BrokenHolder.asset", "brokenExternal"));
        Put("yamlSave.resaved.validRef", YamlField("Assets/BrokenHolder.asset", "validRef"));
        Put("yamlSave.resaved.nullRef", YamlField("Assets/BrokenHolder.asset", "nullRef"));
        Put("yamlSave.resaved.arbitraryNonzero", YamlField("Assets/BrokenHolder.asset", "arbitraryNonzero"));
        Put("yamlSave.resaved.destroyedRuntime", YamlField("Assets/BrokenHolder.asset", "destroyedRuntime"));
        Put("yamlSave.resaved.liveRuntime", YamlField("Assets/BrokenHolder.asset", "liveRuntime"));

        // Also create a brand new asset copying the loaded broken external reference & negative arbitrary nonzero ID
        var copy = ScriptableObject.CreateInstance<LazyHolderData>();
        copy.brokenExternal = holder.brokenExternal;
        copy.validRef = new LazyLoadReference<Material>(targetMat);
        copy.nullRef = default;
        copy.arbitraryNonzero = new LazyLoadReference<Material>(-789012);
        copy.destroyedRuntime = new LazyLoadReference<Material>(destroyedId);
        copy.liveRuntime = new LazyLoadReference<Material>(liveMat.GetInstanceID());
        AssetDatabase.CreateAsset(copy, "Assets/CopiedBrokenHolder.asset");

        Put("yamlSave.created.brokenExternal", YamlField("Assets/CopiedBrokenHolder.asset", "brokenExternal"));
        Put("yamlSave.created.validRef", YamlField("Assets/CopiedBrokenHolder.asset", "validRef"));
        Put("yamlSave.created.nullRef", YamlField("Assets/CopiedBrokenHolder.asset", "nullRef"));
        Put("yamlSave.created.arbitraryNonzero", YamlField("Assets/CopiedBrokenHolder.asset", "arbitraryNonzero"));
        Put("yamlSave.created.destroyedRuntime", YamlField("Assets/CopiedBrokenHolder.asset", "destroyedRuntime"));
        Put("yamlSave.created.liveRuntime", YamlField("Assets/CopiedBrokenHolder.asset", "liveRuntime"));

        Object.DestroyImmediate(liveMat);
        Logs("yamlSave");
    }
}

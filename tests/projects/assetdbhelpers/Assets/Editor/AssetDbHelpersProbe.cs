using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using Unity.Collections;
using UnityEditor;
using UnityEditor.Animations;
using UnityEditor.Experimental;
using UnityEngine;
using Object = UnityEngine.Object;

public static class AssetDbHelpersProbe
{
    const string OutVar = "ASSETDB_HELPERS_OUT";

    public static void RecordAndExit()
    {
        try { Record(); }
        finally { EditorApplication.Exit(0); }
    }

    public static void Record()
    {
        var outDir = Environment.GetEnvironmentVariable(OutVar);
        if (string.IsNullOrEmpty(outDir)) throw new InvalidOperationException(OutVar + " not set");
        Directory.CreateDirectory(outDir);
        var rows = new List<string>();
        var logs = new List<string>();
        Application.LogCallback onLog = (condition, _, type) =>
            logs.Add(type + ":" + (condition ?? "").Replace("\r", "\\r").Replace("\n", "\\n"));
        Application.logMessageReceived += onLog;

        void Add(string key, object value)
        {
            string v = value switch
            {
                bool b => b ? "true" : "false",
                int i => i.ToString(CultureInfo.InvariantCulture),
                uint u => u.ToString(CultureInfo.InvariantCulture),
                string s => Quote(s),
                null => "null",
                _ => Quote(value.ToString()),
            };
            rows.Add("{\"k\":" + Quote(key) + ",\"v\":" + v + "}");
        }

        string TryCall(Func<string> fn)
        {
            logs.Clear();
            string res;
            try { res = fn() ?? "<null>"; }
            catch (Exception e)
            {
                var ex = e is TargetInvocationException tie && tie.InnerException != null ? tie.InnerException : e;
                res = "throws " + ex.GetType().Name + ":" + (ex.Message ?? "").Replace("\r", "\\r").Replace("\n", "\\n");
            }
            return "result=" + res + "|logs=" + (logs.Count == 0 ? "<none>" : string.Join("||", logs));
        }

        string DescribeObj(Object o) => o == null ? "<null>" : o.GetType().FullName + ":" + o.name;

        var getMainIdMethod = typeof(AssetDatabase).GetMethod("GetMainAssetInstanceID", BindingFlags.Static | BindingFlags.NonPublic);
        var loadMainGuidMethod = typeof(AssetDatabase).GetMethod("LoadMainAssetAtGUID", BindingFlags.Static | BindingFlags.NonPublic);
        var guidToPathInternalMethod = typeof(AssetDatabase).GetMethod("GUIDToAssetPath_Internal", BindingFlags.Static | BindingFlags.NonPublic);
        var assetFolderGuidProp = typeof(AssetDatabase).GetProperty("assetFolderGUID", BindingFlags.Static | BindingFlags.NonPublic);

        int GetMainId(string path) => (int)getMainIdMethod.Invoke(null, new object[] { path });
        Object LoadMainAtGuid(GUID guid) => (Object)loadMainGuidMethod.Invoke(null, new object[] { guid });
        string GuidToPathInternal(GUID guid) => (string)guidToPathInternalMethod.Invoke(null, new object[] { guid });

        string IdFlags(int id)
        {
            return "main=" + AssetDatabase.IsMainAsset(id)
                + "|sub=" + AssetDatabase.IsSubAsset(id)
                + "|native=" + AssetDatabase.IsNativeAsset(id)
                + "|foreign=" + AssetDatabase.IsForeignAsset(id);
        }

        try
        {
            // ---------------------------------------------------------------- 1. assetFolderGUID
            Add("folderGuid.value", TryCall(() => (string)assetFolderGuidProp.GetValue(null)));

            // ---------------------------------------------------------------- 2. GetAssetPathFromTextMetaFilePath
            var metaPaths = new (string Key, string Path)[]
            {
                ("normal", "Assets/Deps/Tex.png.meta"),
                ("folder", "Assets/Deps.meta"),
                ("missing", "Assets/Missing.txt.meta"),
                ("noMeta", "Assets/Deps/Tex.png"),
                ("onlyDotMeta", ".meta"),
                ("upperMeta", "Assets/Deps/Tex.png.META"),
                ("mixedMeta", "Assets/Deps/Tex.png.Meta"),
                ("trailingSlash", "Assets/Deps/Tex.png.meta/"),
                ("backslash", "Assets\\Deps\\Tex.png.meta"),
                ("doubleMeta", "Assets/Deps/Tex.png.meta.meta"),
                ("empty", ""),
                ("null", null),
            };
            foreach (var (k, p) in metaPaths)
                Add("fromMeta." + k, TryCall(() => AssetDatabase.GetAssetPathFromTextMetaFilePath(p) ?? "<null>"));

            // ---------------------------------------------------------------- 3. GetMainAssetInstanceID (before loading Other.asset & Tex2.png!)
            bool otherLoadedBefore = AssetDatabase.IsMainAssetAtPathLoaded("Assets/Deps/Other.asset");
            int otherMainId1 = GetMainId("Assets/Deps/Other.asset");
            bool otherLoadedAfter = AssetDatabase.IsMainAssetAtPathLoaded("Assets/Deps/Other.asset");
            int otherMainId2 = GetMainId("Assets/Deps/Other.asset");
            Add("mainId.unloaded.other",
                "before=" + otherLoadedBefore
                + "|after=" + otherLoadedAfter
                + "|nonzero=" + (otherMainId1 != 0)
                + "|same=" + (otherMainId1 == otherMainId2)
                + "|" + IdFlags(otherMainId1));

            bool tex2LoadedBefore = AssetDatabase.IsMainAssetAtPathLoaded("Assets/Deps/Tex2.png");
            int tex2MainId = GetMainId("Assets/Deps/Tex2.png");
            bool tex2LoadedAfter = AssetDatabase.IsMainAssetAtPathLoaded("Assets/Deps/Tex2.png");
            Add("mainId.unloaded.tex2",
                "before=" + tex2LoadedBefore
                + "|after=" + tex2LoadedAfter
                + "|nonzero=" + (tex2MainId != 0)
                + "|" + IdFlags(tex2MainId));

            // LazyLoadReference<T> on unloaded Other.asset BEFORE loading it!
            var lazyUnloaded = new LazyLoadReference<ScriptableObject> { instanceID = otherMainId1 };
            Add("lazy.unloaded.tryGet", TryCall(() =>
            {
                bool ok = AssetDatabase.TryGetGUIDAndLocalFileIdentifier(lazyUnloaded, out string g, out long lid);
                bool loadedAfter = AssetDatabase.IsMainAssetAtPathLoaded("Assets/Deps/Other.asset");
                return "ok=" + ok + "|guid=" + g + "|localId=" + lid + "|loadedAfter=" + loadedAfter;
            }));

            // Now load Other.asset and verify its instanceID matches GetMainAssetInstanceID
            var otherLoaded = AssetDatabase.LoadMainAssetAtPath("Assets/Deps/Other.asset");
            Add("mainId.unloaded.otherMatchesLoaded",
                "sameId=" + (otherLoaded != null && otherLoaded.GetInstanceID() == otherMainId1));

            // GetMainAssetInstanceID across path kinds & odd spellings
            var mat = AssetDatabase.LoadAssetAtPath<Material>("Assets/Deps/Mat.mat");
            var tex = AssetDatabase.LoadAssetAtPath<Texture2D>("Assets/Deps/Tex.png");
            var secTex = AssetDatabase.LoadAssetAtPath<Texture2D>("Assets/Deps/Sec.png");
            var secSprite = AssetDatabase.LoadAssetAtPath<Sprite>("Assets/Deps/Sec.png");
            var textAsset = AssetDatabase.LoadAssetAtPath<TextAsset>("Assets/Deps/Text.txt");
            var shader = AssetDatabase.LoadAssetAtPath<Shader>("Assets/Deps/Custom.shader");
            var script = AssetDatabase.LoadAssetAtPath<MonoScript>("Assets/Scripts/DepBehaviour.cs");
            var prefab = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Deps/Prefab.prefab");
            var sceneAsset = AssetDatabase.LoadMainAssetAtPath("Assets/Deps/Deps.unity");
            var folder = AssetDatabase.LoadMainAssetAtPath("Assets/Deps");
            var assetsFolder = AssetDatabase.LoadMainAssetAtPath("Assets");
            var tagManager = AssetDatabase.LoadAllAssetsAtPath("ProjectSettings/TagManager.asset")[0];

            Add("mainId.loaded.mat", GetMainId("Assets/Deps/Mat.mat") == mat.GetInstanceID());
            Add("mainId.loaded.tex", GetMainId("Assets/Deps/Tex.png") == tex.GetInstanceID());
            Add("mainId.loaded.prefab", GetMainId("Assets/Deps/Prefab.prefab") == prefab.GetInstanceID());
            Add("mainId.loaded.scene", GetMainId("Assets/Deps/Deps.unity") == sceneAsset.GetInstanceID());
            Add("mainId.loaded.folder", GetMainId("Assets/Deps") == folder.GetInstanceID());
            Add("mainId.loaded.assets", GetMainId("Assets") == assetsFolder.GetInstanceID());
            Add("mainId.loaded.tagManager", TryCall(() => (GetMainId("ProjectSettings/TagManager.asset") == tagManager.GetInstanceID()).ToString() + "|zero=" + (GetMainId("ProjectSettings/TagManager.asset") == 0)));
            Add("mainId.odd.missing", TryCall(() => (GetMainId("Assets/Deps/Missing.txt") == 0).ToString()));
            Add("mainId.odd.empty", TryCall(() => (GetMainId("") == 0).ToString()));
            Add("mainId.odd.null", TryCall(() => (GetMainId(null) == 0).ToString()));
            Add("mainId.odd.trailingSlashFolder", TryCall(() => (GetMainId("Assets/Deps/") == folder.GetInstanceID()).ToString() + "|zero=" + (GetMainId("Assets/Deps/") == 0)));
            Add("mainId.odd.trailingSlashAsset", TryCall(() => (GetMainId("Assets/Deps/Tex.png/") == tex.GetInstanceID()).ToString() + "|zero=" + (GetMainId("Assets/Deps/Tex.png/") == 0)));
            Add("mainId.odd.backslash", TryCall(() => (GetMainId("Assets\\Deps\\Tex.png") == tex.GetInstanceID()).ToString() + "|zero=" + (GetMainId("Assets\\Deps\\Tex.png") == 0)));
            Add("mainId.odd.lower", TryCall(() => (GetMainId("assets/deps/tex.png") == tex.GetInstanceID()).ToString() + "|zero=" + (GetMainId("assets/deps/tex.png") == 0)));

            // ---------------------------------------------------------------- 4. IsMainAsset/IsSubAsset/IsNativeAsset/IsForeignAsset (int)
            var data = AssetDatabase.LoadAssetAtPath<DepData>("Assets/Deps/Data.asset");
            var createdHost = ScriptableObject.CreateInstance<DepData>();
            AssetDatabase.CreateAsset(createdHost, "Assets/Deps/CreatedHost.asset");
            var addedSub = ScriptableObject.CreateInstance<DepData>();
            addedSub.name = "AddedSub";
            AssetDatabase.AddObjectToAsset(addedSub, createdHost);
            Add("idFlags.addedSub.unsaved", IdFlags(addedSub.GetInstanceID()));
            AssetDatabase.SaveAssets();
            Add("idFlags.addedSub.saved", IdFlags(addedSub.GetInstanceID()));

            // Hidden sub-asset (AnimatorState in AnimatorController)
            var ctrl = AnimatorController.CreateAnimatorControllerAtPath("Assets/Deps/TempCtrl.controller");
            var state = ctrl.layers[0].stateMachine.AddState("S");
            AssetDatabase.SaveAssets();
            Add("idFlags.ctrl.main", IdFlags(ctrl.GetInstanceID()));
            Add("idFlags.ctrl.hiddenState", IdFlags(state.GetInstanceID()));

            var runtimeGo = new GameObject("RuntimeGo");
            var runtimeSo = ScriptableObject.CreateInstance<DepData>();
            var destroyedSo = ScriptableObject.CreateInstance<DepData>();
            int destroyedId = destroyedSo.GetInstanceID();
            Object.DestroyImmediate(destroyedSo);

            var flagCases = new (string Key, int Id)[]
            {
                ("mat", mat.GetInstanceID()),
                ("data", data.GetInstanceID()),
                ("tagManager", tagManager.GetInstanceID()),
                ("tex", tex.GetInstanceID()),
                ("secTex", secTex.GetInstanceID()),
                ("secSprite", secSprite.GetInstanceID()),
                ("text", textAsset.GetInstanceID()),
                ("shader", shader.GetInstanceID()),
                ("script", script.GetInstanceID()),
                ("prefabRoot", prefab.GetInstanceID()),
                ("prefabTransform", prefab.transform.GetInstanceID()),
                ("scene", sceneAsset.GetInstanceID()),
                ("folder", folder.GetInstanceID()),
                ("assetsRoot", assetsFolder.GetInstanceID()),
                ("runtimeGo", runtimeGo.GetInstanceID()),
                ("runtimeSo", runtimeSo.GetInstanceID()),
                ("destroyed", destroyedId),
                ("zero", 0),
                ("negInvalid", -999999),
                ("posInvalid", 999999999),
            };
            foreach (var (k, id) in flagCases)
                Add("idFlags." + k, TryCall(() => IdFlags(id)));

            // Unloaded asset after Resources.UnloadAsset
            int textIdBeforeUnload = textAsset.GetInstanceID();
            Resources.UnloadAsset(textAsset);
            Add("idFlags.unloadedText", TryCall(() =>
                "loaded=" + AssetDatabase.IsMainAssetAtPathLoaded("Assets/Deps/Text.txt")
                + "|" + IdFlags(textIdBeforeUnload)));

            // ---------------------------------------------------------------- 5. LoadAssetByGUID & LoadMainAssetAtGUID & GUIDToAssetPath_Internal
            var guidText = AssetDatabase.GUIDFromAssetPath("Assets/Deps/Text.txt");
            var guidSec = AssetDatabase.GUIDFromAssetPath("Assets/Deps/Sec.png");
            var guidMat = AssetDatabase.GUIDFromAssetPath("Assets/Deps/Mat.mat");
            var guidPrefab = AssetDatabase.GUIDFromAssetPath("Assets/Deps/Prefab.prefab");
            var guidFolder = AssetDatabase.GUIDFromAssetPath("Assets/Deps");
            var guidAssets = AssetDatabase.GUIDFromAssetPath("Assets");
            var guidTagMgr = AssetDatabase.GUIDFromAssetPath("ProjectSettings/TagManager.asset");
            var guidEmpty = default(GUID);
            var guidUnknown = new GUID("deadbeefdeadbeefdeadbeefdeadbeef");

            Add("loadGuid.text.typed", TryCall(() => DescribeObj(AssetDatabase.LoadAssetByGUID<TextAsset>(guidText))));
            Add("loadGuid.text.object", TryCall(() => DescribeObj(AssetDatabase.LoadAssetByGUID(guidText, typeof(Object)))));
            Add("loadGuid.text.wrongType", TryCall(() => DescribeObj(AssetDatabase.LoadAssetByGUID(guidText, typeof(AudioClip)))));
            Add("loadGuid.text.nullType", TryCall(() => DescribeObj(AssetDatabase.LoadAssetByGUID(guidText, null))));
            Add("loadGuid.sec.texture", TryCall(() => DescribeObj(AssetDatabase.LoadAssetByGUID<Texture2D>(guidSec))));
            Add("loadGuid.sec.sprite", TryCall(() => DescribeObj(AssetDatabase.LoadAssetByGUID<Sprite>(guidSec))));
            Add("loadGuid.mat.material", TryCall(() => DescribeObj(AssetDatabase.LoadAssetByGUID<Material>(guidMat))));
            Add("loadGuid.prefab.go", TryCall(() => DescribeObj(AssetDatabase.LoadAssetByGUID<GameObject>(guidPrefab))));
            Add("loadGuid.prefab.transform", TryCall(() => DescribeObj(AssetDatabase.LoadAssetByGUID<Transform>(guidPrefab))));
            Add("loadGuid.folder.defaultAsset", TryCall(() => DescribeObj(AssetDatabase.LoadAssetByGUID<DefaultAsset>(guidFolder))));
            Add("loadGuid.tagManager.object", TryCall(() => DescribeObj(AssetDatabase.LoadAssetByGUID(guidTagMgr, typeof(Object)))));
            Add("loadGuid.empty.object", TryCall(() => DescribeObj(AssetDatabase.LoadAssetByGUID(guidEmpty, typeof(Object)))));
            Add("loadGuid.unknown.object", TryCall(() => DescribeObj(AssetDatabase.LoadAssetByGUID(guidUnknown, typeof(Object)))));

            Add("loadMainGuid.text", TryCall(() => DescribeObj(LoadMainAtGuid(guidText))));
            Add("loadMainGuid.sec", TryCall(() => DescribeObj(LoadMainAtGuid(guidSec))));
            Add("loadMainGuid.folder", TryCall(() => DescribeObj(LoadMainAtGuid(guidFolder))));
            Add("loadMainGuid.tagManager", TryCall(() => DescribeObj(LoadMainAtGuid(guidTagMgr))));
            Add("loadMainGuid.empty", TryCall(() => DescribeObj(LoadMainAtGuid(guidEmpty))));
            Add("loadMainGuid.unknown", TryCall(() => DescribeObj(LoadMainAtGuid(guidUnknown))));

            Add("guidToPathInt.text", TryCall(() => GuidToPathInternal(guidText) ?? "<null>"));
            Add("guidToPathInt.folder", TryCall(() => GuidToPathInternal(guidFolder) ?? "<null>"));
            Add("guidToPathInt.assets", TryCall(() => GuidToPathInternal(guidAssets) ?? "<null>"));
            Add("guidToPathInt.tagManager", TryCall(() => GuidToPathInternal(guidTagMgr) ?? "<null>"));
            Add("guidToPathInt.empty", TryCall(() => GuidToPathInternal(guidEmpty) ?? "<null>"));
            Add("guidToPathInt.unknown", TryCall(() => GuidToPathInternal(guidUnknown) ?? "<null>"));

            // ---------------------------------------------------------------- 6. GetLabels(GUID)
            Add("labels.before", string.Join(",", AssetDatabase.GetLabels(guidMat)));
            AssetDatabase.SetLabels(mat, new[] { "Beta", "Alpha" });
            Add("labels.afterSet", string.Join(",", AssetDatabase.GetLabels(guidMat)));
            AssetDatabase.SetLabels(folder, new[] { "FolderLbl" });
            Add("labels.folder", string.Join(",", AssetDatabase.GetLabels(guidFolder)));
            Add("labels.emptyGuid", string.Join(",", AssetDatabase.GetLabels(guidEmpty)));
            Add("labels.unknownGuid", string.Join(",", AssetDatabase.GetLabels(guidUnknown)));

            // ---------------------------------------------------------------- 7. TryGetGUIDAndLocalFileIdentifier<T>(LazyLoadReference<T>, ...)
            string TryLazy<T>(LazyLoadReference<T> r) where T : Object
            {
                bool ok = AssetDatabase.TryGetGUIDAndLocalFileIdentifier(r, out string g, out long lid);
                return "ok=" + ok + "|guid=" + (g ?? "<null>") + "|localId=" + lid;
            }
            Add("lazy.mat", TryCall(() => TryLazy(new LazyLoadReference<Material>(mat))));
            Add("lazy.spriteSub", TryCall(() => TryLazy(new LazyLoadReference<Sprite>(secSprite))));
            Add("lazy.addedSub", TryCall(() =>
            {
                AssetDatabase.TryGetGUIDAndLocalFileIdentifier(addedSub, out string objG, out long objLid);
                bool ok = AssetDatabase.TryGetGUIDAndLocalFileIdentifier(new LazyLoadReference<DepData>(addedSub), out string g, out long lid);
                return "ok=" + ok + "|sameGuid=" + (!string.IsNullOrEmpty(g) && g == objG) + "|sameLocal=" + (lid == objLid && lid != 0);
            }));
            Add("lazy.default", TryCall(() => TryLazy(default(LazyLoadReference<Material>))));
            Add("lazy.brokenId", TryCall(() => TryLazy(new LazyLoadReference<Material> { instanceID = 999999999 })));
            Add("lazy.runtimeId", TryCall(() => TryLazy(new LazyLoadReference<GameObject> { instanceID = runtimeGo.GetInstanceID() })));
            Add("lazy.destroyedId", TryCall(() => TryLazy(new LazyLoadReference<DepData> { instanceID = destroyedId })));

            // ---------------------------------------------------------------- 8. InstanceIDsToGUIDs(NativeArray<int>, NativeArray<GUID>)
            using (var ids = new NativeArray<int>(new[] { mat.GetInstanceID(), secSprite.GetInstanceID(), tex2MainId, 0, runtimeGo.GetInstanceID(), 999999999 }, Allocator.Temp))
            using (var guids = new NativeArray<GUID>(ids.Length, Allocator.Temp))
            {
                Add("idsToGuids.mixed", TryCall(() =>
                {
                    AssetDatabase.InstanceIDsToGUIDs(ids, guids);
                    return string.Join("|", guids.Select(g => g.ToString()));
                }));
            }
            using (var emptyIds = new NativeArray<int>(0, Allocator.Temp))
            using (var emptyGuids = new NativeArray<GUID>(0, Allocator.Temp))
            {
                Add("idsToGuids.empty", TryCall(() => { AssetDatabase.InstanceIDsToGUIDs(emptyIds, emptyGuids); return "ok"; }));
            }
            using (var twoIds = new NativeArray<int>(2, Allocator.Temp))
            using (var oneGuid = new NativeArray<GUID>(1, Allocator.Temp))
            {
                Add("idsToGuids.mismatchShortOut", TryCall(() => { AssetDatabase.InstanceIDsToGUIDs(twoIds, oneGuid); return "ok"; }));
            }
            using (var oneId = new NativeArray<int>(1, Allocator.Temp))
            using (var twoGuids = new NativeArray<GUID>(2, Allocator.Temp))
            {
                Add("idsToGuids.mismatchOneToTwo", TryCall(() => { AssetDatabase.InstanceIDsToGUIDs(oneId, twoGuids); return "ok"; }));
            }

            // ---------------------------------------------------------------- 9. RegisterCustomDependency & UnregisterCustomDependencyPrefixFilter
            var h1 = Hash128.Compute("v1");
            var h2 = Hash128.Compute("v2");
            var h3 = Hash128.Compute("v3");
            // Clean any leftover probe prefixes first
            AssetDatabase.UnregisterCustomDependencyPrefixFilter("probe/");
            AssetDatabase.UnregisterCustomDependencyPrefixFilter("other/");
            AssetDatabase.UnregisterCustomDependencyPrefixFilter("exp/");

            Add("customDep.regA", TryCall(() => { AssetDatabase.RegisterCustomDependency("probe/a", h1); return "ok"; }));
            Add("customDep.regB", TryCall(() => { AssetDatabase.RegisterCustomDependency("probe/b", h2); return "ok"; }));
            Add("customDep.regAOverwrite", TryCall(() => { AssetDatabase.RegisterCustomDependency("probe/a", h3); return "ok"; }));
            Add("customDep.regOther", TryCall(() => { AssetDatabase.RegisterCustomDependency("other/c", h1); return "ok"; }));
            Add("customDep.regZeroHash", TryCall(() => { AssetDatabase.RegisterCustomDependency("probe/zero", default(Hash128)); return "ok"; }));
            Add("customDep.zeroHashRemoves", TryCall(() =>
            {
                AssetDatabase.RegisterCustomDependency("probe/rem", h1);
                AssetDatabase.RegisterCustomDependency("probe/rem", default(Hash128));
                return AssetDatabase.UnregisterCustomDependencyPrefixFilter("probe/rem").ToString(CultureInfo.InvariantCulture);
            }));
            Add("customDep.unregWrongCase", TryCall(() => AssetDatabase.UnregisterCustomDependencyPrefixFilter("PROBE/").ToString(CultureInfo.InvariantCulture)));
            Add("customDep.unregProbe", TryCall(() => AssetDatabase.UnregisterCustomDependencyPrefixFilter("probe/").ToString(CultureInfo.InvariantCulture)));
            Add("customDep.unregProbeAgain", TryCall(() => AssetDatabase.UnregisterCustomDependencyPrefixFilter("probe/").ToString(CultureInfo.InvariantCulture)));
            Add("customDep.unregOther", TryCall(() => AssetDatabase.UnregisterCustomDependencyPrefixFilter("other/").ToString(CultureInfo.InvariantCulture)));
            Add("customDep.regEmpty", TryCall(() => { AssetDatabase.RegisterCustomDependency("", h1); return "ok"; }));
            Add("customDep.regNull", TryCall(() => { AssetDatabase.RegisterCustomDependency(null, h1); return "ok"; }));
            Add("customDep.unregNullClearsOwn", TryCall(() =>
            {
                AssetDatabase.RegisterCustomDependency("z1/a", h1);
                AssetDatabase.RegisterCustomDependency("z2/b", h2);
                uint n = AssetDatabase.UnregisterCustomDependencyPrefixFilter(null);
                uint left1 = AssetDatabase.UnregisterCustomDependencyPrefixFilter("z1/");
                uint left2 = AssetDatabase.UnregisterCustomDependencyPrefixFilter("z2/");
                return "clearedAtLeastTwo=" + (n >= 2) + "|left=" + left1 + "," + left2;
            }));
            Add("customDep.emptyKeyAfterClear", TryCall(() =>
            {
                AssetDatabase.RegisterCustomDependency("", h1);
                uint n1 = AssetDatabase.UnregisterCustomDependencyPrefixFilter("");
                AssetDatabase.RegisterCustomDependency(null, h1);
                uint n2 = AssetDatabase.UnregisterCustomDependencyPrefixFilter("");
                return "empty=" + n1 + "|null=" + n2;
            }));

            Object.DestroyImmediate(runtimeGo);
            Object.DestroyImmediate(runtimeSo);

            rows.Add("{\"k\":\"complete\",\"v\":true}");
            File.WriteAllLines(Path.Combine(outDir, "values.jsonl"), rows, new UTF8Encoding(false));
        }
        finally
        {
            Application.logMessageReceived -= onLog;
        }
    }

    static string Quote(string s)
    {
        var sb = new StringBuilder(s.Length + 2).Append('"');
        foreach (char c in s)
        {
            switch (c)
            {
                case '\\': sb.Append("\\\\"); break;
                case '"': sb.Append("\\\""); break;
                case '\n': sb.Append("\\n"); break;
                case '\r': sb.Append("\\r"); break;
                case '\t': sb.Append("\\t"); break;
                default:
                    if (c < 0x20) sb.Append("\\u").Append(((int)c).ToString("x4"));
                    else sb.Append(c);
                    break;
            }
        }
        return sb.Append('"').ToString();
    }
}

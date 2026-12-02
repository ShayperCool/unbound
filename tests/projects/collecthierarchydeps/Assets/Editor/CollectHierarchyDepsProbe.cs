using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using UnityEditor;
using UnityEngine;
using Object = UnityEngine.Object;

/// <summary>
/// Measures Unity 6000.0.71f1 Editor behaviour (batch mode) for EditorUtility.CollectDeepHierarchy,
/// EditorUtility.CollectDependencies, AssetDatabase.FindAssetGUIDs,
/// AssetDatabase.GetTextMetaDataPathFromAssetPath, and AssetDatabase.GetTypeFromPathAndFileID.
/// </summary>
public static class CollectHierarchyDepsProbe
{
    public static void RecordAndExit()
    {
        try { Record(); }
        finally { EditorApplication.Exit(0); }
    }

    public static void Record()
    {
        var outDir = Environment.GetEnvironmentVariable("COLLECT_HIERARCHY_DEPS_OUT");
        if (string.IsNullOrEmpty(outDir)) return;

        var rows = new List<(string Key, object Value)>();
        void Add(string k, object v) => rows.Add((k, v));

        var capturedLogs = new List<string>();
        Application.LogCallback logCb = (condition, _, type) =>
            capturedLogs.Add(type + ":" + (condition ?? "").Replace('\r', ' ').Replace('\n', ' '));

        string TryCall(Func<string> fn)
        {
            capturedLogs.Clear();
            Application.logMessageReceived += logCb;
            string res;
            try { res = "result=" + (fn() ?? "<null>"); }
            catch (Exception e)
            {
                res = "throws=" + e.GetType().Name + ":" + (e.Message ?? "").Replace('\r', ' ').Replace('\n', ' ');
            }
            finally { Application.logMessageReceived -= logCb; }
            string logs = capturedLogs.Count == 0 ? "<none>" : string.Join(";", capturedLogs);
            return res + "|logs=" + logs;
        }

        string DescribeObj(Object o) => o == null ? "<null>" : o.GetType().FullName + ":" + o.name;

        string DescribeSorted(Object[] objs)
        {
            if (objs == null) return "<null>";
            var parts = new string[objs.Length];
            for (int i = 0; i < objs.Length; i++)
                parts[i] = DescribeObj(objs[i]);
            Array.Sort(parts, StringComparer.Ordinal);
            return "n=" + objs.Length + "|[" + string.Join(",", parts) + "]";
        }

        string DescribeType(Type t) => t == null ? "<null>" : t.FullName;

        var created = new List<Object>();
        T Track<T>(T o) where T : Object
        {
            if (o != null) created.Add(o);
            return o;
        }

        try
        {
            var mat = AssetDatabase.LoadAssetAtPath<Material>("Assets/Deps/Mat.mat");
            var variantMat = AssetDatabase.LoadAssetAtPath<Material>("Assets/Deps/Variant.mat");
            var builtinMat = AssetDatabase.LoadAssetAtPath<Material>("Assets/Deps/BuiltinMat.mat");
            var tex = AssetDatabase.LoadAssetAtPath<Texture2D>("Assets/Deps/Tex.png");
            var tex2 = AssetDatabase.LoadAssetAtPath<Texture2D>("Assets/Deps/Tex2.png");
            var secTex = AssetDatabase.LoadAssetAtPath<Texture2D>("Assets/Deps/Sec.png");
            var secSprite = AssetDatabase.LoadAllAssetsAtPath("Assets/Deps/Sec.png").OfType<Sprite>().FirstOrDefault();
            var dataAsset = AssetDatabase.LoadAssetAtPath<ScriptableObject>("Assets/Deps/Data.asset");
            var otherAsset = AssetDatabase.LoadAssetAtPath<ScriptableObject>("Assets/Deps/Other.asset");
            var prefab = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Deps/Prefab.prefab");
            var textAsset = AssetDatabase.LoadAssetAtPath<TextAsset>("Assets/Deps/Text.txt");
            var shader = AssetDatabase.LoadAssetAtPath<Shader>("Assets/Deps/Custom.shader");

            // Build test hierarchy
            var parent = Track(new GameObject("Parent"));
            var childA = Track(new GameObject("ChildA"));
            childA.transform.SetParent(parent.transform);
            var box = childA.AddComponent<BoxCollider>();
            childA.SetActive(false);

            var grandChild = Track(new GameObject("GrandChild"));
            grandChild.transform.SetParent(childA.transform);

            var childB = Track(new GameObject("ChildB"));
            childB.transform.SetParent(parent.transform);
            var mf = childB.AddComponent<MeshFilter>();
            var mesh = Track(new Mesh { name = "ProbeMesh" });
            mf.sharedMesh = mesh;
            var mr = childB.AddComponent<MeshRenderer>();
            mr.sharedMaterial = mat;
            var beh = childB.AddComponent<CollectTestBehaviour>();

            var targetGo = Track(new GameObject("TargetGo"));
            var targetComp = targetGo.AddComponent<SphereCollider>();

            beh.matRef = mat;
            beh.texRef = tex2;
            beh.dataRef = dataAsset;
            beh.goRef = targetGo;
            beh.compRef = targetComp;
            beh.arrayRefs = new Object[] { otherAsset, null };
            beh.listRefs = new List<Object> { secTex };
            beh.nested = new CollectNestedRef { nestedObj = textAsset };
            beh.managedBox = new CollectManagedRefBox { boxedObj = secSprite };
            beh.nonSerializedMat = variantMat;

            var soloGo = Track(new GameObject("SoloGo"));
            var destroyedGo = new GameObject("DestroyedGo");
            Object.DestroyImmediate(destroyedGo);

            // ============================================================
            // 1. EditorUtility.CollectDeepHierarchy
            // ============================================================
            Add("hierarchy.nullRoots", TryCall(() => DescribeSorted(EditorUtility.CollectDeepHierarchy(null))));
            Add("hierarchy.emptyRoots", TryCall(() => DescribeSorted(EditorUtility.CollectDeepHierarchy(Array.Empty<Object>()))));
            Add("hierarchy.nullElement", TryCall(() => DescribeSorted(EditorUtility.CollectDeepHierarchy(new Object[] { null }))));
            Add("hierarchy.destroyedRoot", TryCall(() => DescribeSorted(EditorUtility.CollectDeepHierarchy(new Object[] { destroyedGo }))));
            Add("hierarchy.soloGo", TryCall(() => DescribeSorted(EditorUtility.CollectDeepHierarchy(new Object[] { soloGo }))));
            Add("hierarchy.parentTree", TryCall(() => DescribeSorted(EditorUtility.CollectDeepHierarchy(new Object[] { parent }))));
            Add("hierarchy.overlapAndDup", TryCall(() => DescribeSorted(EditorUtility.CollectDeepHierarchy(new Object[] { parent, childA, parent, box }))));
            Add("hierarchy.transformRoot", TryCall(() => DescribeSorted(EditorUtility.CollectDeepHierarchy(new Object[] { childA.transform }))));
            Add("hierarchy.componentRoot", TryCall(() => DescribeSorted(EditorUtility.CollectDeepHierarchy(new Object[] { box }))));
            Add("hierarchy.behaviourRoot", TryCall(() => DescribeSorted(EditorUtility.CollectDeepHierarchy(new Object[] { beh }))));
            Add("hierarchy.materialAsset", TryCall(() => DescribeSorted(EditorUtility.CollectDeepHierarchy(new Object[] { mat }))));
            Add("hierarchy.scriptableAsset", TryCall(() => DescribeSorted(EditorUtility.CollectDeepHierarchy(new Object[] { dataAsset }))));
            Add("hierarchy.prefabRoot", TryCall(() => DescribeSorted(EditorUtility.CollectDeepHierarchy(new Object[] { prefab }))));

            // ============================================================
            // 2. EditorUtility.CollectDependencies
            // ============================================================
            Add("deps.nullRoots", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(null))));
            Add("deps.emptyRoots", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(Array.Empty<Object>()))));
            Add("deps.nullElement", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { null }))));
            Add("deps.destroyedRoot", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { destroyedGo }))));
            Add("deps.soloGo", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { soloGo }))));
            Add("deps.leafTex", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { tex }))));
            Add("deps.leafText", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { textAsset }))));
            Add("deps.material", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { mat }))));
            Add("deps.materialVariant", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { variantMat }))));
            Add("deps.scriptableAsset", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { dataAsset }))));
            Add("deps.prefabRoot", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { prefab }))));
            Add("deps.childBGo", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { childB }))));
            Add("deps.parentGo", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { parent }))));
            Add("deps.componentMeshRenderer", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { mr }))));
            Add("deps.componentBoxCollider", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { box }))));
            Add("deps.componentTransformChild", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { childA.transform }))));

            // Cycle test: runtime ScriptableObject A -> B -> A (non-persistent target skipped)
            var cycA = Track(ScriptableObject.CreateInstance<CollectTestData>());
            cycA.name = "CycA";
            var cycB = Track(ScriptableObject.CreateInstance<CollectTestData>());
            cycB.name = "CycB";
            cycA.next = cycB;
            cycB.next = cycA;
            cycB.payload = textAsset;
            Add("deps.cycleRuntime", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { cycA }))));

            // Persistent cycle test: Asset A -> Asset B -> Asset A + shader/sprite roots
            var pCycA = ScriptableObject.CreateInstance<CollectTestData>();
            var pCycB = ScriptableObject.CreateInstance<CollectTestData>();
            AssetDatabase.CreateAsset(pCycA, "Assets/Deps/CycA.asset");
            AssetDatabase.CreateAsset(pCycB, "Assets/Deps/CycB.asset");
            pCycA.next = pCycB;
            pCycB.next = pCycA;
            pCycB.payload = textAsset;
            EditorUtility.SetDirty(pCycA);
            EditorUtility.SetDirty(pCycB);
            AssetDatabase.SaveAssets();
            Add("deps.cyclePersistent", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { pCycA }))));
            AssetDatabase.DeleteAsset("Assets/Deps/CycA.asset");
            AssetDatabase.DeleteAsset("Assets/Deps/CycB.asset");

            var usePassShader = AssetDatabase.LoadAssetAtPath<Shader>("Assets/Deps/UsePass.shader");
            var fallShader = AssetDatabase.LoadAssetAtPath<Shader>("Assets/Deps/Fall.shader");
            Add("deps.shaderCustom", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { shader }))));
            Add("deps.shaderUsePass", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { usePassShader }))));
            Add("deps.shaderFall", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { fallShader }))));
            Add("deps.sprite", TryCall(() => DescribeSorted(EditorUtility.CollectDependencies(new Object[] { secSprite }))));

            // ============================================================
            // 3. AssetDatabase.FindAssetGUIDs
            // ============================================================
            string CompareFindGuids(string filter, string[] folders, bool twoArg)
            {
                GUID[] guids = twoArg
                    ? AssetDatabase.FindAssetGUIDs(filter, folders)
                    : AssetDatabase.FindAssetGUIDs(filter);
                string[] strGuids = twoArg
                    ? AssetDatabase.FindAssets(filter, folders)
                    : AssetDatabase.FindAssets(filter);
                var gStrings = guids.Select(g => g.ToString()).ToArray();
                bool exactSeq = gStrings.SequenceEqual(strGuids);
                var sorted = gStrings.OrderBy(s => s, StringComparer.Ordinal).ToArray();
                return "n=" + guids.Length + "|eqFindAssets=" + exactSeq + "|[" + string.Join(",", sorted) + "]";
            }

            Add("findGuids.mat", TryCall(() => CompareFindGuids("t:Material", null, false)));
            Add("findGuids.tex", TryCall(() => CompareFindGuids("t:Texture2D", null, false)));
            Add("findGuids.nameTex", TryCall(() => CompareFindGuids("Tex", null, false)));
            Add("findGuids.folderDeps", TryCall(() => CompareFindGuids("t:Material", new[] { "Assets/Deps" }, true)));
            Add("findGuids.folderMissing", TryCall(() => CompareFindGuids("t:Material", new[] { "Assets/NoSuchFolder" }, true)));
            Add("findGuids.folderNull", TryCall(() => CompareFindGuids("t:Material", null, true)));
            Add("findGuids.folderEmpty", TryCall(() => CompareFindGuids("t:Material", Array.Empty<string>(), true)));
            Add("findGuids.filterEmpty", TryCall(() =>
            {
                var g = AssetDatabase.FindAssetGUIDs("", new[] { "Assets/Deps" });
                var s = AssetDatabase.FindAssets("", new[] { "Assets/Deps" });
                return "n=" + g.Length + "|eq=" + g.Select(x => x.ToString()).SequenceEqual(s);
            }));
            Add("findGuids.filterNull", TryCall(() =>
            {
                var g = AssetDatabase.FindAssetGUIDs(null, new[] { "Assets/Deps" });
                var s = AssetDatabase.FindAssets(null, new[] { "Assets/Deps" });
                return "n=" + g.Length + "|eq=" + g.Select(x => x.ToString()).SequenceEqual(s);
            }));

            // ============================================================
            // 4. AssetDatabase.GetTextMetaDataPathFromAssetPath
            // ============================================================
            var metaAliasMethod = typeof(AssetDatabase).GetMethod("GetTextMetaDataPathFromAssetPath",
                System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.Static,
                null, new[] { typeof(string) }, null);
            string CheckMetaAlias(string p)
            {
                string a = (string)metaAliasMethod.Invoke(null, new object[] { p });
                string b = AssetDatabase.GetTextMetaFilePathFromAssetPath(p);
                return "v=" + (a ?? "<null>") + "|eq=" + string.Equals(a, b, StringComparison.Ordinal);
            }

            Add("metaAlias.asset", TryCall(() => CheckMetaAlias("Assets/Deps/Mat.mat")));
            Add("metaAlias.folderSlash", TryCall(() => CheckMetaAlias("Assets/Deps/")));
            Add("metaAlias.backslash", TryCall(() => CheckMetaAlias("Assets\\Deps\\Tex.png")));
            Add("metaAlias.missing", TryCall(() => CheckMetaAlias("Assets/Missing.txt")));
            Add("metaAlias.empty", TryCall(() => CheckMetaAlias("")));
            Add("metaAlias.null", TryCall(() => CheckMetaAlias(null)));
        }
        finally
        {
            foreach (var o in created)
                if (o != null) Object.DestroyImmediate(o);
        }

        Directory.CreateDirectory(outDir);
        var sb = new StringBuilder();
        foreach (var (k, v) in rows)
            sb.Append("{\"k\":").Append(Json(k)).Append(",\"v\":").Append(JsonValue(v)).Append("}\n");
        sb.Append("{\"k\":\"complete\",\"v\":true}\n");
        File.WriteAllText(Path.Combine(outDir, "values.jsonl"), sb.ToString());
    }

    static string JsonValue(object v) => v switch
    {
        null => "null",
        bool b => b ? "true" : "false",
        int i => i.ToString(System.Globalization.CultureInfo.InvariantCulture),
        long l => l.ToString(System.Globalization.CultureInfo.InvariantCulture),
        string s => Json(s),
        _ => Json(v.ToString()),
    };

    static string Json(string s)
    {
        var sb = new StringBuilder(s.Length + 2);
        sb.Append('"');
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
        sb.Append('"');
        return sb.ToString();
    }
}

using System;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

public static class PrefabDirtyApiProbe
{
    public static void RecordAndExit()
    {
        try { Record(); }
        finally { EditorApplication.Exit(0); }
    }

    public static void Record()
    {
        var outDir = Environment.GetEnvironmentVariable("PREFAB_DIRTY_API_OUT");
        if (string.IsNullOrEmpty(outDir)) throw new InvalidOperationException("PREFAB_DIRTY_API_OUT not set");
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

        var go = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Probe/Comp.prefab");
        var ui = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Probe/Ui.prefab");
        var other = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Probe/Other.prefab");

        void CheckSetter(string key, UnityEngine.Object target, Action setSame, Action setDiff)
        {
            EditorUtility.ClearDirty(target);
            int c0 = EditorUtility.GetDirtyCount(target);
            setSame();
            bool dSame = EditorUtility.IsDirty(target);
            int cSame = EditorUtility.GetDirtyCount(target) - c0;
            EditorUtility.ClearDirty(target);
            int c1 = EditorUtility.GetDirtyCount(target);
            setDiff();
            bool dDiff = EditorUtility.IsDirty(target);
            int cDiff = EditorUtility.GetDirtyCount(target) - c1;
            EditorUtility.ClearDirty(target);
            Write(key, $"same={dSame}({cSame}) diff={dDiff}({cDiff})");
        }

        // Colliders
        var bc = go.GetComponent<BoxCollider>();
        CheckSetter("collider.box.size", bc, () => bc.size = bc.size, () => bc.size = new Vector3(2, 3, 4));
        CheckSetter("collider.box.center", bc, () => bc.center = bc.center, () => bc.center = new Vector3(1, 2, 3));
        CheckSetter("collider.box.isTrigger", bc, () => bc.isTrigger = bc.isTrigger, () => bc.isTrigger = !bc.isTrigger);
        CheckSetter("collider.box.enabled", bc, () => bc.enabled = bc.enabled, () => bc.enabled = !bc.enabled);

        var sc = go.GetComponent<SphereCollider>();
        CheckSetter("collider.sphere.radius", sc, () => sc.radius = sc.radius, () => sc.radius = 2.5f);
        CheckSetter("collider.sphere.center", sc, () => sc.center = sc.center, () => sc.center = new Vector3(0.5f, 0, 0));

        var cc = go.GetComponent<CapsuleCollider>();
        CheckSetter("collider.capsule.height", cc, () => cc.height = cc.height, () => cc.height = 4f);
        CheckSetter("collider.capsule.radius", cc, () => cc.radius = cc.radius, () => cc.radius = 1.25f);
        CheckSetter("collider.capsule.center", cc, () => cc.center = cc.center, () => cc.center = new Vector3(0, 1, 0));
        CheckSetter("collider.capsule.direction", cc, () => cc.direction = cc.direction, () => cc.direction = 2);

        // BoxCollider.size alone dirties component (not GameObject) and SaveAssets writes it
        EditorUtility.ClearDirty(go);
        EditorUtility.ClearDirty(bc);
        bc.size = new Vector3(45, 56, 67);
        Write("save.onlyBc.before", $"bc={EditorUtility.IsDirty(bc)} go={EditorUtility.IsDirty(go)}");
        AssetDatabase.SaveAssets();
        Write("save.onlyBc.after", $"bc={EditorUtility.IsDirty(bc)} diskHas45={File.ReadAllText("Assets/Probe/Comp.prefab").Contains("x: 45")}");

        // Rigidbody
        var rb = go.GetComponent<Rigidbody>();
        CheckSetter("rigidbody.mass", rb, () => rb.mass = rb.mass, () => rb.mass = 5f);
        CheckSetter("rigidbody.useGravity", rb, () => rb.useGravity = rb.useGravity, () => rb.useGravity = !rb.useGravity);
        CheckSetter("rigidbody.isKinematic", rb, () => rb.isKinematic = rb.isKinematic, () => rb.isKinematic = !rb.isKinematic);
        CheckSetter("rigidbody.linearDamping", rb, () => rb.linearDamping = rb.linearDamping, () => rb.linearDamping = 2.5f);
        CheckSetter("rigidbody.angularDamping", rb, () => rb.angularDamping = rb.angularDamping, () => rb.angularDamping = 0.5f);

        // Renderer
        var mr = go.GetComponent<MeshRenderer>();
        CheckSetter("renderer.enabled", mr, () => mr.enabled = mr.enabled, () => mr.enabled = !mr.enabled);
        CheckSetter("renderer.receiveShadows", mr, () => mr.receiveShadows = mr.receiveShadows, () => mr.receiveShadows = !mr.receiveShadows);

        // Light
        var lt = go.GetComponent<Light>();
        CheckSetter("light.intensity", lt, () => lt.intensity = lt.intensity, () => lt.intensity = 3.5f);
        CheckSetter("light.range", lt, () => lt.range = lt.range, () => lt.range = 25f);
        CheckSetter("light.color", lt, () => lt.color = lt.color, () => lt.color = Color.red);
        CheckSetter("light.enabled", lt, () => lt.enabled = lt.enabled, () => lt.enabled = !lt.enabled);

        // Camera
        var cam = go.GetComponent<Camera>();
        CheckSetter("camera.fieldOfView", cam, () => cam.fieldOfView = cam.fieldOfView, () => cam.fieldOfView = 75f);
        CheckSetter("camera.nearClipPlane", cam, () => cam.nearClipPlane = cam.nearClipPlane, () => cam.nearClipPlane = 0.5f);
        CheckSetter("camera.farClipPlane", cam, () => cam.farClipPlane = cam.farClipPlane, () => cam.farClipPlane = 500f);
        CheckSetter("camera.orthographicSize", cam, () => cam.orthographicSize = cam.orthographicSize, () => cam.orthographicSize = 10f);
        CheckSetter("camera.depth", cam, () => cam.depth = cam.depth, () => cam.depth = 3f);
        CheckSetter("camera.enabled", cam, () => cam.enabled = cam.enabled, () => cam.enabled = !cam.enabled);

        // AudioSource
        var aud = go.GetComponent<AudioSource>();
        CheckSetter("audio.volume", aud, () => aud.volume = aud.volume, () => aud.volume = 0.4f);
        CheckSetter("audio.pitch", aud, () => aud.pitch = aud.pitch, () => aud.pitch = 1.5f);
        CheckSetter("audio.loop", aud, () => aud.loop = aud.loop, () => aud.loop = !aud.loop);
        CheckSetter("audio.mute", aud, () => aud.mute = aud.mute, () => aud.mute = !aud.mute);
        CheckSetter("audio.enabled", aud, () => aud.enabled = aud.enabled, () => aud.enabled = !aud.enabled);

        // GameObject
        CheckSetter("go.layer", go, () => go.layer = go.layer, () => go.layer = 5);
        CheckSetter("go.setActive", go, () => go.SetActive(go.activeSelf), () => go.SetActive(!go.activeSelf));
        CheckSetter("go.tag", go, () => go.tag = go.tag, () => go.tag = "Player");
        CheckSetter("go.isStatic", go, () => go.isStatic = go.isStatic, () => go.isStatic = !go.isStatic);

        // RectTransform
        var rt = ui.GetComponent<RectTransform>();
        CheckSetter("rect.sizeDelta", rt, () => rt.sizeDelta = rt.sizeDelta, () => rt.sizeDelta = new Vector2(200, 150));
        CheckSetter("rect.anchorMin", rt, () => rt.anchorMin = rt.anchorMin, () => rt.anchorMin = new Vector2(0, 0));
        CheckSetter("rect.anchorMax", rt, () => rt.anchorMax = rt.anchorMax, () => rt.anchorMax = new Vector2(1, 1));
        CheckSetter("rect.pivot", rt, () => rt.pivot = rt.pivot, () => rt.pivot = new Vector2(0, 1));
        // RectTransform.anchoredPosition marks dirty immediately (and same value leaves clean)
        EditorUtility.ClearDirty(rt);
        rt.anchoredPosition = rt.anchoredPosition;
        bool rtApSame = EditorUtility.IsDirty(rt);
        rt.anchoredPosition = new Vector2(10, 20);
        bool rtApDiff = EditorUtility.IsDirty(rt);
        EditorUtility.ClearDirty(rt);
        AssetDatabase.ImportAsset("Assets/Probe/Other.prefab");
        bool rtApAfterClear = EditorUtility.IsDirty(rt);
        Write("rect.anchoredPosition", $"same={rtApSame} diff={rtApDiff} afterClearImport={rtApAfterClear}");

        // RectTransform.localPosition uses Transform deferred dirtying
        EditorUtility.ClearDirty(rt);
        rt.localPosition = new Vector3(7, 8, 9);
        bool rtLpImm = EditorUtility.IsDirty(rt);
        AssetDatabase.ImportAsset("Assets/Probe/Other.prefab");
        bool rtLpAfter = EditorUtility.IsDirty(rt);
        Write("rect.localPosition", $"imm={rtLpImm} afterImport={rtLpAfter}");

        // Transform deferred dirtying
        var tr = go.transform;
        AssetDatabase.ImportAsset("Assets/Probe/Other.prefab");
        EditorUtility.ClearDirty(tr);
        tr.localPosition = tr.localPosition;
        bool trSameImm = EditorUtility.IsDirty(tr);
        AssetDatabase.ImportAsset("Assets/Probe/Other.prefab");
        bool trSameAfter = EditorUtility.IsDirty(tr);
        Write("transform.same", $"imm={trSameImm} afterImport={trSameAfter}");

        // Different pose setters: localPosition, localRotation, localScale, position, rotation, eulerAngles, localEulerAngles
        void CheckTr(string key, Action act)
        {
            AssetDatabase.ImportAsset("Assets/Probe/Other.prefab");
            EditorUtility.ClearDirty(tr);
            act();
            bool imm = EditorUtility.IsDirty(tr);
            AssetDatabase.ImportAsset("Assets/Probe/Other.prefab");
            bool after = EditorUtility.IsDirty(tr);
            EditorUtility.ClearDirty(tr);
            AssetDatabase.ImportAsset("Assets/Probe/Other.prefab");
            bool afterSecond = EditorUtility.IsDirty(tr);
            Write(key, $"imm={imm} afterImport={after} afterSecondImport={afterSecond}");
        }

        CheckTr("transform.localPosition", () => tr.localPosition = new Vector3(1, 2, 3));
        CheckTr("transform.localRotation", () => tr.localRotation = Quaternion.Euler(10, 20, 30));
        CheckTr("transform.localScale", () => tr.localScale = new Vector3(2, 2, 2));
        CheckTr("transform.position", () => tr.position = new Vector3(4, 5, 6));
        CheckTr("transform.rotation", () => tr.rotation = Quaternion.Euler(30, 40, 50));
        CheckTr("transform.eulerAngles", () => tr.eulerAngles = new Vector3(15, 25, 35));
        CheckTr("transform.localEulerAngles", () => tr.localEulerAngles = new Vector3(25, 35, 45));

        // ClearDirty cancels pending Transform dirtying
        AssetDatabase.ImportAsset("Assets/Probe/Other.prefab");
        EditorUtility.ClearDirty(tr);
        tr.localPosition = new Vector3(9, 8, 7);
        EditorUtility.ClearDirty(tr);
        AssetDatabase.ImportAsset("Assets/Probe/Other.prefab");
        Write("transform.clearBeforeFlush", EditorUtility.IsDirty(tr));

        // GetDirtyCount(other) does not flush tr; GetDirtyCount(tr) flushes tr
        AssetDatabase.ImportAsset("Assets/Probe/Other.prefab");
        EditorUtility.ClearDirty(tr);
        tr.localPosition = new Vector3(12, 13, 14);
        bool d0 = EditorUtility.IsDirty(tr);
        _ = EditorUtility.GetDirtyCount(other);
        bool dAfterOther = EditorUtility.IsDirty(tr);
        int cTr = EditorUtility.GetDirtyCount(tr);
        bool dAfterTr = EditorUtility.IsDirty(tr);
        Write("transform.countFlush", $"d0={d0} afterOther={dAfterOther} afterTr={dAfterTr} count={cTr}");

        // Non-flushing operations: SavePrefabAsset(unchanged), SaveAssetIfDirty(unchanged), Refresh(no changes)
        AssetDatabase.ImportAsset("Assets/Probe/Other.prefab");
        EditorUtility.ClearDirty(tr);
        EditorUtility.ClearDirty(other);
        EditorUtility.ClearDirty(other.GetComponent<BoxCollider>());
        tr.localPosition = new Vector3(21, 22, 23);
        PrefabUtility.SavePrefabAsset(other);
        bool dAfterUnchangedPrefab = EditorUtility.IsDirty(tr);
        AssetDatabase.SaveAssetIfDirty(other);
        bool dAfterUnchangedSingle = EditorUtility.IsDirty(tr);
        AssetDatabase.Refresh();
        bool dAfterNoopRefresh = EditorUtility.IsDirty(tr);
        Write("transform.noFlush", $"unchangedPrefab={dAfterUnchangedPrefab} unchangedSingle={dAfterUnchangedSingle} noopRefresh={dAfterNoopRefresh}");

        // Two-pass SaveAssets: 1st SaveAssets writes Other and flushes tr after saving; 2nd SaveAssets writes Comp
        AssetDatabase.ImportAsset("Assets/Probe/Other.prefab");
        EditorUtility.ClearDirty(go);
        EditorUtility.ClearDirty(tr);
        EditorUtility.ClearDirty(other);
        tr.localPosition = new Vector3(777, 0, 0);
        other.GetComponent<BoxCollider>().size = new Vector3(8, 8, 8);
        AssetDatabase.SaveAssets();
        bool after1Dirty = EditorUtility.IsDirty(tr);
        bool after1Disk = File.ReadAllText("Assets/Probe/Comp.prefab").Contains("x: 777");
        AssetDatabase.SaveAssets();
        bool after2Dirty = EditorUtility.IsDirty(tr);
        bool after2Disk = File.ReadAllText("Assets/Probe/Comp.prefab").Contains("x: 777");
        Write("transform.twoSaveAssets", $"after1={after1Dirty},{after1Disk} after2={after2Dirty},{after2Disk}");

        // Clean scene control: component and Transform setters do NOT dirty Scene.isDirty
        var scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        var sgo = new GameObject("SceneObj");
        var sbc = sgo.AddComponent<BoxCollider>();
        EditorSceneManager.SaveScene(scene, "Assets/Probe/CleanScene.unity");
        EditorUtility.ClearDirty(sbc);
        EditorUtility.ClearDirty(sgo.transform);
        Write("scene.before", $"scene={scene.isDirty} bc={EditorUtility.IsDirty(sbc)} tr={EditorUtility.IsDirty(sgo.transform)}");
        sbc.size = new Vector3(3, 4, 5);
        Write("scene.afterBc", $"scene={scene.isDirty} bc={EditorUtility.IsDirty(sbc)}");
        sgo.transform.localPosition = new Vector3(5, 6, 7);
        bool strImm = EditorUtility.IsDirty(sgo.transform);
        AssetDatabase.ImportAsset("Assets/Probe/Other.prefab");
        bool strAfter = EditorUtility.IsDirty(sgo.transform);
        Write("scene.afterTr", $"scene={scene.isDirty} imm={strImm} afterImport={strAfter}");

        writer.WriteLine("{\"k\":\"complete\",\"v\":true}");
        writer.Flush();
    }
}

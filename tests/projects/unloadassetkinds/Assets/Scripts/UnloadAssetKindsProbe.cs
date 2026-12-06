using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using UnityEditor;
using UnityEngine;
using Object = UnityEngine.Object;

/// <summary>
/// Measures Resources.UnloadAsset and Resources.UnloadUnusedAssets across Cubemap,
/// Texture2DArray, Texture3D, serialized Texture2D, Sprite, Font, Shader, ComputeShader,
/// AnimationClip, AudioClip, MonoScript, and shared-file assets in Editor Play mode.
/// </summary>
public sealed class UnloadAssetKindsProbe : MonoBehaviour
{
    readonly List<string> m_Lines = new List<string>();
    string m_Directory;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void StartProbe()
    {
        var dir = Environment.GetEnvironmentVariable("UNLOAD_ASSET_KINDS_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        var go = new GameObject("UnloadAssetKindsProbe");
        DontDestroyOnLoad(go);
        var probe = go.AddComponent<UnloadAssetKindsProbe>();
        probe.m_Directory = dir;
    }

    void Add(string key, object value)
    {
        string json = value is string s
            ? "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\r", "\\r").Replace("\n", "\\n") + "\""
            : value is bool b ? (b ? "true" : "false")
            : Convert.ToString(value, CultureInfo.InvariantCulture);
        m_Lines.Add("{\"k\": \"" + key + "\", \"v\": " + json + "}");
    }

    static string ColorHex(Color32 c) => $"{c.r:x2}{c.g:x2}{c.b:x2}{c.a:x2}";
    static string ColorHex(Color c) => ColorHex((Color32)c);

    static bool IsInFindAll(Type type, int id)
    {
        var all = Resources.FindObjectsOfTypeAll(type);
        for (int i = 0; i < all.Length; i++)
            if (all[i] != null && all[i].GetInstanceID() == id)
                return true;
        return false;
    }

    string CaptureUnload(Object asset)
    {
        var logs = new List<string>();
        void OnLog(string cond, string stack, LogType type) => logs.Add(type + ":" + cond);
        Application.logMessageReceived += OnLog;
        try { Resources.UnloadAsset(asset); }
        finally { Application.logMessageReceived -= OnLog; }
        return string.Join(" | ", logs);
    }

    void CheckUnload<T>(
        string prefix,
        Func<T> load,
        Action<T> mutate,
        Func<T, string> readState,
        Action<T> mutateReloaded = null) where T : Object
    {
        var oldObj = load();
        Add($"{prefix}.loaded", oldObj != null);
        if (oldObj == null) return;
        int idBefore = oldObj.GetInstanceID();
        Add($"{prefix}.stateBefore", readState(oldObj));
        mutate(oldObj);
        Add($"{prefix}.stateMutated", readState(oldObj));

        string logs = CaptureUnload(oldObj);
        Add($"{prefix}.unloadLogs", logs);
        Add($"{prefix}.foundAfterUnload", IsInFindAll(typeof(T), idBefore));
        Add($"{prefix}.idValidAfterUnload", Resources.InstanceIDIsValid(idBefore));
        Add($"{prefix}.oldIsNullAfterUnload", oldObj == null);

        var newObj = load();
        Add($"{prefix}.reloadedNotNull", newObj != null);
        Add($"{prefix}.sameId", newObj != null && newObj.GetInstanceID() == idBefore);
        Add($"{prefix}.sameRef", ReferenceEquals(oldObj, newObj));
        Add($"{prefix}.eqOp", oldObj == newObj);
        Add($"{prefix}.foundAfterReload", IsInFindAll(typeof(T), idBefore));
        Add($"{prefix}.stateAfterReload", newObj != null ? readState(newObj) : "<null>");
        Add($"{prefix}.oldIsNullAfterReload", oldObj == null);
        Add($"{prefix}.oldStateAfterReload", oldObj != null ? readState(oldObj) : "<null>");
        if (mutateReloaded != null && newObj != null)
        {
            mutateReloaded(newObj);
            Add($"{prefix}.oldSeesNewMutation", oldObj != null ? readState(oldObj) : "<null>");
            // Restore clean disk state via another unload so unused-assets phase starts clean.
            CaptureUnload(newObj);
        }
    }

    static T FindInAll<T>(Object[] all, string name) where T : Object
    {
        for (int i = 0; i < all.Length; i++)
            if (all[i] is T t && t.name == name)
                return t;
        return null;
    }

    IEnumerator Start()
    {
        // 1. Serialized Texture2D (.asset)
        CheckUnload(
            "serTex2d",
            () => Resources.Load<Texture2D>("SerTex2D"),
            t => { t.filterMode = FilterMode.Point; t.SetPixel(0, 0, Color.magenta); t.Apply(false, false); },
            t => $"{t.filterMode}:{ColorHex(t.GetPixel(0, 0))}",
            t => { t.filterMode = FilterMode.Trilinear; });

        // 2. Serialized Cubemap (.asset)
        CheckUnload(
            "serCubemap",
            () => Resources.Load<Cubemap>("SerCubemap"),
            c => { c.filterMode = FilterMode.Point; c.SetPixel(CubemapFace.PositiveX, 0, 0, Color.magenta); c.Apply(false, false); },
            c => $"{c.filterMode}:{ColorHex(c.GetPixel(CubemapFace.PositiveX, 0, 0))}",
            c => { c.filterMode = FilterMode.Trilinear; });

        // 3. Serialized Texture2DArray (.asset)
        CheckUnload(
            "serTex2DArray",
            () => Resources.Load<Texture2DArray>("SerTex2DArray"),
            a => { a.filterMode = FilterMode.Point; a.name = "MutArr"; },
            a => $"{a.name}:{a.filterMode}:{a.depth}:{ColorHex(a.GetPixels32(0)[0])}",
            a => { a.filterMode = FilterMode.Trilinear; });

        // 4. Serialized Texture3D (.asset)
        CheckUnload(
            "serTex3D",
            () => Resources.Load<Texture3D>("SerTex3D"),
            t => { t.filterMode = FilterMode.Point; t.name = "Mut3D"; },
            t => $"{t.name}:{t.filterMode}:{t.depth}:{ColorHex(t.GetPixels32()[0])}",
            t => { t.filterMode = FilterMode.Trilinear; });

        // 5. Sprite + Texture2D sibling pair (imported SpriteTex.png)
        {
            var spriteTex = Resources.Load<Texture2D>("SpriteTex");
            var sprite = Resources.Load<Sprite>("SpriteTex");
            Add("spritePair.loaded", spriteTex != null && sprite != null);
            int texId = spriteTex.GetInstanceID();
            int sprId = sprite.GetInstanceID();
            spriteTex.filterMode = FilterMode.Point;
            sprite.name = "MutSprite";
            Add("spritePair.unloadSprite.logs", CaptureUnload(sprite));
            Add("spritePair.unloadSprite.sprFound", IsInFindAll(typeof(Sprite), sprId));
            Add("spritePair.unloadSprite.texFound", IsInFindAll(typeof(Texture2D), texId));
            Add("spritePair.unloadSprite.texKeptFilter", spriteTex.filterMode.ToString());
            Add("spritePair.unloadSprite.sprIsNull", sprite == null);

            var spriteReloaded = Resources.Load<Sprite>("SpriteTex");
            Add("spritePair.unloadSprite.reloadedSameId", spriteReloaded != null && spriteReloaded.GetInstanceID() == sprId);
            Add("spritePair.unloadSprite.reloadedSameRef", ReferenceEquals(sprite, spriteReloaded));
            Add("spritePair.unloadSprite.reloadedName", spriteReloaded != null ? spriteReloaded.name : "<null>");
            Add("spritePair.unloadSprite.texStillKeptFilter", spriteTex.filterMode.ToString());

            // Now unload the texture while holding the sprite.
            spriteReloaded.name = "MutSprite2";
            Add("spritePair.unloadTex.logs", CaptureUnload(spriteTex));
            Add("spritePair.unloadTex.texFound", IsInFindAll(typeof(Texture2D), texId));
            Add("spritePair.unloadTex.sprFound", IsInFindAll(typeof(Sprite), sprId));
            Add("spritePair.unloadTex.sprKeptName", spriteReloaded.name);
            var texReloaded = Resources.Load<Texture2D>("SpriteTex");
            Add("spritePair.unloadTex.reloadedSameId", texReloaded != null && texReloaded.GetInstanceID() == texId);
            Add("spritePair.unloadTex.reloadedSameRef", ReferenceEquals(spriteTex, texReloaded));
            Add("spritePair.unloadTex.reloadedFilter", texReloaded != null ? texReloaded.filterMode.ToString() : "<null>");
            CaptureUnload(spriteReloaded);
            CaptureUnload(texReloaded);
        }

        // 6. Font (.ttf)
        CheckUnload(
            "font",
            () => Resources.Load<Font>("TestFont"),
            f => { f.name = "MutFont"; },
            f => f.name,
            f => { f.name = "AliasFont"; });

        // 7. Shader (.shader)
        CheckUnload(
            "shader",
            () => Resources.Load<Shader>("TestShader"),
            s => { s.maximumLOD = 123; },
            s => $"{s.name}:{s.maximumLOD}",
            s => { s.maximumLOD = 456; });

        // 8. ComputeShader (.compute)
        CheckUnload(
            "compute",
            () => Resources.Load<ComputeShader>("TestCompute"),
            c => { c.name = "MutCompute"; },
            c => c.name,
            c => { c.name = "AliasCompute"; });

        // 9. AnimationClip (.anim)
        CheckUnload(
            "animClip",
            () => Resources.Load<AnimationClip>("TestClip"),
            c => { c.frameRate = 99f; c.name = "MutClip"; },
            c => $"{c.name}:{c.frameRate}",
            c => { c.frameRate = 45f; });

        // 10. AudioClip (.wav)
        CheckUnload(
            "audioClip",
            () => Resources.Load<AudioClip>("TestAudio"),
            a => { a.name = "MutAudio"; },
            a => $"{a.name}:{a.samples}",
            a => { a.name = "AliasAudio"; });

        // 11. MonoScript (.cs) — refused by UnloadAsset
        {
            var tmp = ScriptableObject.CreateInstance<UnloadSharedNode>();
            var ms = MonoScript.FromScriptableObject(tmp);
            Object.DestroyImmediate(tmp);
            Add("monoScript.loaded", ms != null);
            int msId = ms.GetInstanceID();
            Add("monoScript.unloadLogs", CaptureUnload(ms));
            Add("monoScript.isNullAfter", ms == null);
            Add("monoScript.foundAfter", IsInFindAll(typeof(MonoScript), msId));
            Add("monoScript.sameIdAfter", ms.GetInstanceID() == msId);
        }

        // 12. Shared-file asset (SharedBundle.asset: main SO + sub SO + sub Material)
        {
            var all = Resources.LoadAll("SharedBundle");
            var mainSo = FindInAll<UnloadSharedNode>(all, "SharedBundle");
            var subSo = FindInAll<UnloadSharedNode>(all, "SharedSub");
            var subMat = FindInAll<Material>(all, "SharedSubMat");
            Add("shared.loaded", mainSo != null && subSo != null && subMat != null);
            int mainId = mainSo.GetInstanceID();
            int subId = subSo.GetInstanceID();
            int matId = subMat.GetInstanceID();

            mainSo.value = 111;
            subSo.value = 222;
            subMat.color = Color.magenta;

            // Unload sub-Material only
            Add("shared.unloadMat.logs", CaptureUnload(subMat));
            Add("shared.unloadMat.matFound", IsInFindAll(typeof(Material), matId));
            Add("shared.unloadMat.mainAlive", mainSo != null && mainSo.value == 111);
            Add("shared.unloadMat.subAlive", subSo != null && subSo.value == 222);
            Add("shared.unloadMat.matIsNull", subMat == null);
            var reloadedMat = FindInAll<Material>(Resources.LoadAll("SharedBundle"), "SharedSubMat");
            Add("shared.unloadMat.reloadedSameId", reloadedMat != null && reloadedMat.GetInstanceID() == matId);
            Add("shared.unloadMat.reloadedSameRef", ReferenceEquals(subMat, reloadedMat));
            Add("shared.unloadMat.reloadedColor", reloadedMat != null ? ColorHex(reloadedMat.color) : "<null>");
            Add("shared.unloadMat.oldColor", subMat != null ? ColorHex(subMat.color) : "<null>");
            if (reloadedMat != null)
            {
                reloadedMat.color = Color.cyan;
                Add("shared.unloadMat.oldSeesNewColor", subMat != null ? ColorHex(subMat.color) : "<null>");
            }

            // Unload sub-ScriptableObject only
            Add("shared.unloadSubSo.logs", CaptureUnload(subSo));
            Add("shared.unloadSubSo.subFound", IsInFindAll(typeof(UnloadSharedNode), subId));
            Add("shared.unloadSubSo.subIsNull", subSo == null);
            Add("shared.unloadSubSo.mainStillAlive", mainSo != null && mainSo.value == 111);
            Add("shared.unloadSubSo.matStillAlive", reloadedMat != null && ColorHex(reloadedMat.color) == "00ffffff");
            var reloadedSub = FindInAll<UnloadSharedNode>(Resources.LoadAll("SharedBundle"), "SharedSub");
            Add("shared.unloadSubSo.reloadedSameId", reloadedSub != null && reloadedSub.GetInstanceID() == subId);
            Add("shared.unloadSubSo.reloadedSameRef", ReferenceEquals(subSo, reloadedSub));
            Add("shared.unloadSubSo.reloadedValue", reloadedSub != null ? reloadedSub.value : -1);

            // Unload main-ScriptableObject only
            Add("shared.unloadMainSo.logs", CaptureUnload(mainSo));
            Add("shared.unloadMainSo.mainFound", IsInFindAll(typeof(UnloadSharedNode), mainId));
            Add("shared.unloadMainSo.mainIsNull", mainSo == null);
            Add("shared.unloadMainSo.subStillAlive", reloadedSub != null && reloadedSub.value == 20);
            Add("shared.unloadMainSo.matStillAlive", reloadedMat != null && ColorHex(reloadedMat.color) == "00ffffff");
            var reloadedMain = FindInAll<UnloadSharedNode>(Resources.LoadAll("SharedBundle"), "SharedBundle");
            Add("shared.unloadMainSo.reloadedSameId", reloadedMain != null && reloadedMain.GetInstanceID() == mainId);
            Add("shared.unloadMainSo.reloadedValue", reloadedMain != null ? reloadedMain.value : -1);
            CaptureUnload(reloadedMat);
        }

        // 13. Resources.UnloadUnusedAssets across clean and dirty assets
        var unusedIds = LoadUnusedTargets();
        GC.Collect();
        GC.WaitForPendingFinalizers();
        GC.Collect();
        yield return Resources.UnloadUnusedAssets();
        yield return null;

        foreach (var entry in unusedIds)
            Add($"unused.after.{entry.Name}", IsInFindAll(entry.Type, entry.Id));

        var dirtyCheck = Resources.Load<Material>("DirtyUnusedMat");
        Add("unused.dirtyMatColor", dirtyCheck != null ? ColorHex(dirtyCheck.color) : "<null>");

        Add("complete", true);
        Directory.CreateDirectory(m_Directory);
        File.WriteAllLines(Path.Combine(m_Directory, "values.jsonl"), m_Lines);
        EditorApplication.Exit(0);
    }

    struct TrackedAsset
    {
        public string Name;
        public Type Type;
        public int Id;
    }

    [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
    static List<TrackedAsset> LoadUnusedTargets()
    {
        var list = new List<TrackedAsset>();
        void Track<T>(string label, T obj) where T : Object
        {
            if (obj != null) list.Add(new TrackedAsset { Name = label, Type = typeof(T), Id = obj.GetInstanceID() });
        }

        Track("cleanSo", Resources.Load<UnloadSharedNode>("CleanUnusedSO"));
        Track("cleanMat", Resources.Load<Material>("CleanUnusedMat"));
        var dirtyMat = Resources.Load<Material>("DirtyUnusedMat");
        dirtyMat.color = Color.magenta;
        Track("dirtyMat", dirtyMat);
        Track("serTex2d", Resources.Load<Texture2D>("SerTex2D"));
        Track("serCubemap", Resources.Load<Cubemap>("SerCubemap"));
        Track("serTex2DArray", Resources.Load<Texture2DArray>("SerTex2DArray"));
        Track("serTex3D", Resources.Load<Texture3D>("SerTex3D"));
        Track("sprite", Resources.Load<Sprite>("SpriteTex"));
        Track("font", Resources.Load<Font>("TestFont"));
        Track("shader", Resources.Load<Shader>("TestShader"));
        Track("compute", Resources.Load<ComputeShader>("TestCompute"));
        Track("animClip", Resources.Load<AnimationClip>("TestClip"));
        Track("audioClip", Resources.Load<AudioClip>("TestAudio"));
        return list;
    }
}

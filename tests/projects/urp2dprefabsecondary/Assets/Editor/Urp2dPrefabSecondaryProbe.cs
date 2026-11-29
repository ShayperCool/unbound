using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using Unity.Collections;
using UnityEditor;
using UnityEditor.AssetImporters;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering.Universal;
using Object = UnityEngine.Object;

public class Urp2dPrefabSecondaryPostprocessor : AssetPostprocessor
{
    internal static bool Capture;
    internal static readonly List<string> Observed = new List<string>();

    void OnPostprocessSprites(Texture2D texture, Sprite[] sprites)
    {
        if (!Capture) return;
        foreach (var s in sprites)
        {
            int count = s.GetSecondaryTextureCount();
            var arr = new SecondarySpriteTexture[count];
            int got = s.GetSecondaryTextures(arr);
            var parts = new List<string>();
            for (int i = 0; i < got; i++)
                parts.Add((arr[i].name ?? "<null>") + ":" + (arr[i].texture != null ? arr[i].texture.name : "<null>"));
            Observed.Add(s.name + "=" + count + "[" + string.Join(",", parts) + "]");
        }
    }
}

[InitializeOnLoad]
public static class Urp2dPrefabSecondaryProbe
{
    const string Variable = "URP2D_PREFAB_SECONDARY_OUT";
    static readonly StringBuilder s_Out = new StringBuilder();
    static readonly HashSet<string> s_Keys = new HashSet<string>();
    static readonly List<string> s_Logs = new List<string>();
    static IEnumerator<object> s_Steps;

    static Urp2dPrefabSecondaryProbe()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
        EditorApplication.playModeStateChanged += state =>
        {
            if (state != PlayModeStateChange.EnteredPlayMode) return;
            Application.logMessageReceived += (message, stack, type) =>
            {
                if (type != LogType.Log) s_Logs.Add(type + ": " + message.Split('\n')[0]);
            };
            EditorApplication.delayCall += () =>
            {
                s_Steps = Steps();
                EditorApplication.update += Tick;
            };
        };
    }

    public static void Create()
    {
        Directory.CreateDirectory("Assets/Prefabs");
        Directory.CreateDirectory("Assets/Scenes");

        // 1. BaseHex.prefab with packed-hex primitive & enum arrays.
        var baseGo = new GameObject("BaseHex");
        var bh = baseGo.AddComponent<HexArraysBehaviour>();
        bh.ints = new[] { -77406459 };
        bh.intList = new List<int> { 100, 200, 300 };
        bh.shorts = new short[] { -123, 456 };
        bh.bytes = new byte[] { 10, 20, 30 };
        bh.bools = new[] { true, false };
        bh.floats = new[] { 1.5f, -2.25f };
        bh.byteEnums = new[] { HexByteEnum.One, HexByteEnum.Two };
        bh.intEnums = new[] { HexIntEnum.Alpha };
        var basePrefab = PrefabUtility.SaveAsPrefabAsset(baseGo, "Assets/Prefabs/BaseHex.prefab");
        Object.DestroyImmediate(baseGo);

        // 2. VariantHex.prefab (prefab variant of BaseHex.prefab).
        var varInst = (GameObject)PrefabUtility.InstantiatePrefab(basePrefab);
        varInst.name = "VariantHex";
        var vso = new SerializedObject(varInst.GetComponent<HexArraysBehaviour>());
        var vInts = vso.FindProperty("ints");
        vInts.arraySize = 2;
        vInts.GetArrayElementAtIndex(1).intValue = 456875869;
        var vList = vso.FindProperty("intList");
        vList.arraySize = 2;
        vList.GetArrayElementAtIndex(1).intValue = 999;
        var vBytes = vso.FindProperty("bytes");
        vBytes.arraySize = 4;
        vBytes.GetArrayElementAtIndex(3).intValue = 40;
        vso.ApplyModifiedPropertiesWithoutUndo();
        var variantPrefab = PrefabUtility.SaveAsPrefabAsset(varInst, "Assets/Prefabs/VariantHex.prefab");
        Object.DestroyImmediate(varInst);

        // 3. LightBase.prefab with Light2D applying only to Ground (-77406459 -> hex 05df62fb).
        var lightGo = new GameObject("LightBase");
        var l2d = lightGo.AddComponent<Light2D>();
        l2d.lightType = Light2D.LightType.Point;
        l2d.intensity = 2.0f;
        l2d.pointLightOuterRadius = 6f;
        l2d.pointLightInnerRadius = 0f;
        l2d.color = new Color(1f, 0.75f, 0.25f, 1f);
        var lso = new SerializedObject(l2d);
        var lLayers = lso.FindProperty("m_ApplyToSortingLayers");
        lLayers.arraySize = 1;
        lLayers.GetArrayElementAtIndex(0).intValue = -77406459;
        lso.ApplyModifiedPropertiesWithoutUndo();
        var lightPrefab = PrefabUtility.SaveAsPrefabAsset(lightGo, "Assets/Prefabs/LightBase.prefab");
        Object.DestroyImmediate(lightGo);

        // 4. Main.unity with prefab instances overriding packed-hex arrays.
        var scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);

        // InstGrow: grow/shrink/in-place edits on BaseHex.
        var instGrow = (GameObject)PrefabUtility.InstantiatePrefab(basePrefab);
        instGrow.name = "InstGrow";
        var gso = new SerializedObject(instGrow.GetComponent<HexArraysBehaviour>());
        var gInts = gso.FindProperty("ints");
        gInts.arraySize = 3;
        gInts.GetArrayElementAtIndex(2).intValue = 456875869;
        var gList = gso.FindProperty("intList");
        gList.arraySize = 1;
        var gShorts = gso.FindProperty("shorts");
        gShorts.arraySize = 3;
        gShorts.GetArrayElementAtIndex(2).intValue = 789;
        var gBytes = gso.FindProperty("bytes");
        gBytes.GetArrayElementAtIndex(1).intValue = 77;
        var gBools = gso.FindProperty("bools");
        gBools.arraySize = 3;
        gBools.GetArrayElementAtIndex(2).boolValue = true;
        var gFloats = gso.FindProperty("floats");
        gFloats.arraySize = 3;
        gFloats.GetArrayElementAtIndex(2).floatValue = 3.5f;
        var gByteEnums = gso.FindProperty("byteEnums");
        gByteEnums.arraySize = 3;
        gByteEnums.GetArrayElementAtIndex(2).intValue = (int)HexByteEnum.Three;
        var gIntEnums = gso.FindProperty("intEnums");
        gIntEnums.arraySize = 2;
        gIntEnums.GetArrayElementAtIndex(1).intValue = (int)HexIntEnum.Gamma;
        gso.ApplyModifiedPropertiesWithoutUndo();

        // InstZero: shrink to 0 and single-element replace.
        var instZero = (GameObject)PrefabUtility.InstantiatePrefab(basePrefab);
        instZero.name = "InstZero";
        var zso = new SerializedObject(instZero.GetComponent<HexArraysBehaviour>());
        zso.FindProperty("intList").arraySize = 0;
        zso.FindProperty("ints").GetArrayElementAtIndex(0).intValue = 42;
        zso.ApplyModifiedPropertiesWithoutUndo();

        // InstVariant: overrides on top of VariantHex.
        var instVar = (GameObject)PrefabUtility.InstantiatePrefab(variantPrefab);
        instVar.name = "InstVariant";
        var ivso = new SerializedObject(instVar.GetComponent<HexArraysBehaviour>());
        var ivInts = ivso.FindProperty("ints");
        ivInts.arraySize = 3;
        ivInts.GetArrayElementAtIndex(2).intValue = 777;
        var ivList = ivso.FindProperty("intList");
        ivList.arraySize = 3;
        ivList.GetArrayElementAtIndex(2).intValue = 888;
        ivso.FindProperty("bytes").arraySize = 2;
        ivso.ApplyModifiedPropertiesWithoutUndo();

        // InstLight: LightBase instance adding Characters (456875869) while keeping Ground (-77406459) untouched!
        var instLight = (GameObject)PrefabUtility.InstantiatePrefab(lightPrefab);
        instLight.name = "InstLight";
        instLight.transform.position = new Vector3(0f, 0f, 0f);
        var ilso = new SerializedObject(instLight.GetComponent<Light2D>());
        var ilLayers = ilso.FindProperty("m_ApplyToSortingLayers");
        ilLayers.arraySize = 2;
        ilLayers.GetArrayElementAtIndex(1).intValue = 456875869;
        ilso.ApplyModifiedPropertiesWithoutUndo();

        EditorSceneManager.SaveScene(scene, "Assets/Scenes/Main.unity");
        EditorBuildSettings.scenes = new[] { new EditorBuildSettingsScene("Assets/Scenes/Main.unity", true) };
        AssetDatabase.SaveAssets();
        AssetDatabase.Refresh();
    }

    public static void Record()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Main.unity");
        EditorApplication.EnterPlaymode();
    }

    static void Tick()
    {
        bool more;
        try { more = s_Steps.MoveNext(); }
        catch (Exception e) { Put("run.threw", e.GetType().FullName + ": " + e.Message.Split('\n')[0]); more = false; }
        if (more) return;
        EditorApplication.update -= Tick;
        Put("complete", true);
        File.WriteAllText(Path.Combine(Environment.GetEnvironmentVariable(Variable), "values.jsonl"), s_Out.ToString());
        EditorApplication.Exit(0);
    }

    static IEnumerator<object> Steps()
    {
        // 1. Inspect packed-hex prefab override instances.
        DumpHex("grow", GameObject.Find("InstGrow")?.GetComponent<HexArraysBehaviour>());
        DumpHex("zero", GameObject.Find("InstZero")?.GetComponent<HexArraysBehaviour>());
        DumpHex("variant", GameObject.Find("InstVariant")?.GetComponent<HexArraysBehaviour>());

        var instLightGo = GameObject.Find("InstLight");
        var instLight = instLightGo != null ? instLightGo.GetComponent<Light2D>() : null;
        var layersField = typeof(Light2D).GetField("m_ApplyToSortingLayers", BindingFlags.Instance | BindingFlags.NonPublic);
        var layers = instLight != null && layersField != null ? (int[])layersField.GetValue(instLight) : null;
        Put("light.layers", layers == null ? "null" : string.Join(",", layers));

        // 2. Render InstLight over Ground, Default, and Characters sprites.
        foreach (var step in RenderLightLayers()) yield return step;

        // Disable InstLight before TextureGenerator normal-map lighting check.
        if (instLightGo != null) instLightGo.SetActive(false);
        yield return null;

        // 3. Test TextureGenerator.GenerateTexture with secondarySpriteTextures.
        foreach (var step in TestTextureGeneratorSecondary()) yield return step;
    }

    static void DumpHex(string prefix, HexArraysBehaviour h)
    {
        if (h == null) { Put(prefix + ".missing", true); return; }
        Put(prefix + ".ints", h.ints == null ? "null" : string.Join(",", h.ints));
        Put(prefix + ".intList", h.intList == null ? "null" : string.Join(",", h.intList));
        Put(prefix + ".shorts", h.shorts == null ? "null" : string.Join(",", h.shorts));
        Put(prefix + ".bytes", h.bytes == null ? "null" : string.Join(",", h.bytes));
        Put(prefix + ".bools", h.bools == null ? "null" : string.Join(",", Array.ConvertAll(h.bools, b => b ? "1" : "0")));
        Put(prefix + ".floats", h.floats == null ? "null" : string.Join(",", Array.ConvertAll(h.floats, f => f.ToString("0.###", CultureInfo.InvariantCulture))));
        Put(prefix + ".byteEnums", h.byteEnums == null ? "null" : string.Join(",", Array.ConvertAll(h.byteEnums, e => e.ToString())));
        Put(prefix + ".intEnums", h.intEnums == null ? "null" : string.Join(",", Array.ConvertAll(h.intEnums, e => e.ToString())));
    }

    static Sprite MakeSolidSprite(Color color)
    {
        var tex = new Texture2D(16, 16, TextureFormat.RGBA32, false);
        var px = new Color[16 * 16];
        for (int i = 0; i < px.Length; i++) px[i] = color;
        tex.SetPixels(px);
        tex.Apply();
        return Sprite.Create(tex, new Rect(0, 0, 16, 16), new Vector2(0.5f, 0.5f), 16f);
    }

    static IEnumerable<object> RenderLightLayers()
    {
        var made = new List<GameObject>();
        var whiteSprite = MakeSolidSprite(Color.white);
        void AddQuad(string name, string sortingLayer, float x)
        {
            var go = new GameObject(name);
            made.Add(go);
            go.transform.position = new Vector3(x, 0f, 0f);
            go.transform.localScale = new Vector3(1.5f, 2.5f, 1f);
            var sr = go.AddComponent<SpriteRenderer>();
            sr.sprite = whiteSprite;
            sr.sortingLayerName = sortingLayer;
        }
        AddQuad("GroundQuad", "Ground", -2f);
        AddQuad("DefaultQuad", "Default", 0f);
        AddQuad("CharQuad", "Characters", 2f);

        var camGo = new GameObject("LayerCam");
        made.Add(camGo);
        var cam = camGo.AddComponent<Camera>();
        cam.orthographic = true;
        cam.orthographicSize = 2f;
        cam.transform.position = new Vector3(0f, 0f, -10f);
        cam.clearFlags = CameraClearFlags.SolidColor;
        cam.backgroundColor = Color.black;
        var rt = new RenderTexture(96, 32, 24, RenderTextureFormat.ARGB32);
        cam.targetTexture = rt;

        yield return null;
        yield return null;
        yield return null;

        RenderTexture.active = rt;
        var read = new Texture2D(96, 32, TextureFormat.RGBA32, false);
        read.ReadPixels(new Rect(0, 0, 96, 32), 0, 0);
        read.Apply();
        RenderTexture.active = null;

        Color32 cGround = read.GetPixel(32, 16);
        Color32 cDefault = read.GetPixel(48, 16);
        Color32 cChars = read.GetPixel(64, 16);
        Put("light.render.ground", new int[] { cGround.r, cGround.g, cGround.b });
        Put("light.render.default", new int[] { cDefault.r, cDefault.g, cDefault.b });
        Put("light.render.characters", new int[] { cChars.r, cChars.g, cChars.b });

        Object.DestroyImmediate(read);
        cam.targetTexture = null;
        rt.Release();
        Object.DestroyImmediate(rt);
        foreach (var go in made) Object.DestroyImmediate(go);
        Object.DestroyImmediate(whiteSprite.texture);
        Object.DestroyImmediate(whiteSprite);
    }

    static Texture2D MakeColorTex(string name, int w, int h, Color32 color, bool linear)
    {
        var tex = new Texture2D(w, h, TextureFormat.RGBA32, false, linear) { name = name };
        var px = new Color32[w * h];
        for (int i = 0; i < px.Length; i++) px[i] = color;
        tex.SetPixels32(px);
        tex.Apply();
        return tex;
    }

    static TextureGenerationSettings MakeGenSettings(SpriteImportMode mode, SpriteImportData[] sprites, SecondarySpriteTexture[] secondary, bool postprocess = false)
    {
        var g = new TextureGenerationSettings(TextureImporterType.Sprite);
        g.assetPath = "Assets/Generated/Test.png";
        g.enablePostProcessor = postprocess;
        g.sourceTextureInformation = new SourceTextureInformation { width = 16, height = 16, containsAlpha = true, hdr = false };
        g.textureImporterSettings.spriteMode = (int)mode;
        g.textureImporterSettings.spriteMeshType = SpriteMeshType.FullRect;
        g.textureImporterSettings.spritePixelsPerUnit = 16f;
        g.textureImporterSettings.readable = true;
        g.platformSettings.format = TextureImporterFormat.RGBA32;
        g.platformSettings.textureCompression = TextureImporterCompression.Uncompressed;
        g.spriteImportData = sprites;
        g.secondarySpriteTextures = secondary;
        return g;
    }

    static void DumpSecondary(string key, Sprite[] sprites)
    {
        Put(key + ".spriteCount", sprites == null ? -1 : sprites.Length);
        if (sprites == null) return;
        for (int s = 0; s < sprites.Length; s++)
        {
            var sp = sprites[s];
            int count = sp.GetSecondaryTextureCount();
            var arr = new SecondarySpriteTexture[count];
            int got = sp.GetSecondaryTextures(arr);
            var items = new List<string>();
            for (int i = 0; i < got; i++)
                items.Add((arr[i].name ?? "<null>") + ":" + (arr[i].texture != null ? arr[i].texture.name : "<null>"));
            Put(key + ".s" + s, sp.name + "|" + count + "|" + string.Join(",", items));
        }
    }

    static IEnumerable<object> TestTextureGeneratorSecondary()
    {
        // Tangent-space normal map tilted strongly toward +X (R=A=240, G=128, B=200) so a light on +X
        // illuminates it brightly while a light on -X leaves it dark under both RGB and AG normal unpacking.
        var normalRight = MakeColorTex("NormalRight", 16, 16, new Color32(240, 128, 200, 240), linear: true);
        var normalUp = MakeColorTex("NormalUp", 16, 16, new Color32(128, 240, 200, 128), linear: true);
        var maskTex = MakeColorTex("MaskTex", 16, 16, new Color32(255, 0, 0, 255), linear: false);

        var whiteBuf = new NativeArray<Color32>(16 * 16, Allocator.Persistent);
        for (int i = 0; i < whiteBuf.Length; i++) whiteBuf[i] = new Color32(255, 255, 255, 255);

        var singleData = new[] { new SpriteImportData { name = "Single", rect = new Rect(0, 0, 16, 16), pivot = new Vector2(0.5f, 0.5f) } };
        var multiData = new[]
        {
            new SpriteImportData { name = "Left", rect = new Rect(0, 0, 8, 16), pivot = new Vector2(0.5f, 0.5f) },
            new SpriteImportData { name = "Right", rect = new Rect(8, 0, 8, 16), pivot = new Vector2(0.5f, 0.5f) },
        };

        // Case 1: single sprite with _NormalMap + OnPostprocessSprites visibility.
        Urp2dPrefabSecondaryPostprocessor.Observed.Clear();
        Urp2dPrefabSecondaryPostprocessor.Capture = true;
        var outSingle = TextureGenerator.GenerateTexture(
            MakeGenSettings(SpriteImportMode.Single, singleData, new[] { new SecondarySpriteTexture { name = "_NormalMap", texture = normalRight } }, postprocess: true),
            whiteBuf);
        Urp2dPrefabSecondaryPostprocessor.Capture = false;
        DumpSecondary("sec.single", outSingle.sprites);
        Put("sec.single.postprocess", string.Join(";", Urp2dPrefabSecondaryPostprocessor.Observed));

        // Case 2: multiple sprites with 2 secondary textures.
        var outMulti = TextureGenerator.GenerateTexture(
            MakeGenSettings(SpriteImportMode.Multiple, multiData, new[]
            {
                new SecondarySpriteTexture { name = "_NormalMap", texture = normalRight },
                new SecondarySpriteTexture { name = "_MaskTex", texture = maskTex },
            }),
            whiteBuf);
        DumpSecondary("sec.multi", outMulti.sprites);

        // Case 3: edge cases (empty/null name, duplicate name).
        var outEmptyName = TextureGenerator.GenerateTexture(
            MakeGenSettings(SpriteImportMode.Single, singleData, new[]
            {
                new SecondarySpriteTexture { name = "", texture = normalRight },
                new SecondarySpriteTexture { name = null, texture = maskTex },
                new SecondarySpriteTexture { name = "_NormalMap", texture = normalUp },
            }),
            whiteBuf);
        DumpSecondary("sec.emptyname", outEmptyName.sprites);

        var outDup = TextureGenerator.GenerateTexture(
            MakeGenSettings(SpriteImportMode.Single, singleData, new[]
            {
                new SecondarySpriteTexture { name = "_NormalMap", texture = normalRight },
                new SecondarySpriteTexture { name = "_NormalMap", texture = normalUp },
            }),
            whiteBuf);
        DumpSecondary("sec.dup", outDup.sprites);

        // Case 4: plain generated sprite without secondary textures (control) and non-sprite type with secondary textures.
        var outPlain = TextureGenerator.GenerateTexture(
            MakeGenSettings(SpriteImportMode.Single, singleData, null),
            whiteBuf);
        DumpSecondary("sec.plain", outPlain.sprites);

        var nonSpriteSettings = new TextureGenerationSettings(TextureImporterType.Default);
        nonSpriteSettings.assetPath = "Assets/Generated/NonSprite.png";
        nonSpriteSettings.enablePostProcessor = false;
        nonSpriteSettings.sourceTextureInformation = new SourceTextureInformation { width = 16, height = 16, containsAlpha = true, hdr = false };
        nonSpriteSettings.platformSettings.textureCompression = TextureImporterCompression.Uncompressed;
        nonSpriteSettings.secondarySpriteTextures = new[] { new SecondarySpriteTexture { name = "_NormalMap", texture = normalRight } };
        var outNonSprite = TextureGenerator.GenerateTexture(nonSpriteSettings, whiteBuf);
        DumpSecondary("sec.nonsprite", outNonSprite.sprites);

        // Case 5: URP 2D normal-mapped lighting comparison (light on +X vs -X on normalRight sprite vs plain sprite).
        // Upload generated textures to the GPU before drawing them directly without an AssetDatabase round-trip.
        outSingle.texture.Apply(false, false);
        outPlain.texture.Apply(false, false);
        foreach (var step in RenderNormalLit("sec.lit_posX", outSingle.sprites[0], outPlain.sprites[0], +2f)) yield return step;
        foreach (var step in RenderNormalLit("sec.lit_negX", outSingle.sprites[0], outPlain.sprites[0], -2f)) yield return step;

        // Record logs for all non-null-texture cases (verifying no warnings or errors, including
        // when secondarySpriteTextures are supplied to TextureGenerator.GenerateTexture).
        Put("logs", string.Join(" | ", s_Logs));

        // Case 6: null texture entry (retained in GetSecondaryTextures in order).
        var outNullTex = TextureGenerator.GenerateTexture(
            MakeGenSettings(SpriteImportMode.Single, singleData, new[]
            {
                new SecondarySpriteTexture { name = "_NormalMap", texture = null },
                new SecondarySpriteTexture { name = "_MaskTex", texture = maskTex },
            }),
            whiteBuf);
        DumpSecondary("sec.nulltex", outNullTex.sprites);

        whiteBuf.Dispose();

        Object.DestroyImmediate(normalRight);
        Object.DestroyImmediate(normalUp);
        Object.DestroyImmediate(maskTex);
    }

    static IEnumerable<object> RenderNormalLit(string key, Sprite normalSprite, Sprite plainSprite, float lightX)
    {
        var made = new List<GameObject>();
        GameObject Make(string n) { var g = new GameObject(n); made.Add(g); return g; }

        var global = Make("Global").AddComponent<Light2D>();
        global.lightType = Light2D.LightType.Global;
        global.intensity = 0.1f;

        var pt = Make("Point").AddComponent<Light2D>();
        pt.lightType = Light2D.LightType.Point;
        pt.intensity = 1.5f;
        pt.pointLightOuterRadius = 6f;
        pt.pointLightInnerRadius = 0f;
        pt.color = new Color(1f, 0.9f, 0.7f, 1f);
        pt.transform.position = new Vector3(lightX, 0f, 0f);
        var flags = BindingFlags.Instance | BindingFlags.NonPublic;
        typeof(Light2D).GetField("m_NormalMapQuality", flags).SetValue(pt, Light2D.NormalMapQuality.Accurate);
        typeof(Light2D).GetField("m_NormalMapDistance", flags).SetValue(pt, 0.5f);

        var srNorm = Make("NormSprite").AddComponent<SpriteRenderer>();
        srNorm.sprite = normalSprite;
        srNorm.transform.position = new Vector3(0f, 0.7f, 0f);
        srNorm.transform.localScale = new Vector3(1.2f / normalSprite.bounds.size.x, 1.0f / normalSprite.bounds.size.y, 1f);

        var srPlain = Make("PlainSprite").AddComponent<SpriteRenderer>();
        srPlain.sprite = plainSprite;
        srPlain.transform.position = new Vector3(0f, -0.7f, 0f);
        srPlain.transform.localScale = new Vector3(1.2f / plainSprite.bounds.size.x, 1.0f / plainSprite.bounds.size.y, 1f);

        var cam = Make("Cam").AddComponent<Camera>();
        cam.orthographic = true;
        cam.orthographicSize = 2f;
        cam.transform.position = new Vector3(0f, 0f, -10f);
        cam.clearFlags = CameraClearFlags.SolidColor;
        cam.backgroundColor = Color.black;
        var rt = new RenderTexture(32, 32, 24, RenderTextureFormat.ARGB32);
        cam.targetTexture = rt;

        yield return null;
        yield return null;
        yield return null;

        RenderTexture.active = rt;
        var read = new Texture2D(32, 32, TextureFormat.RGBA32, false);
        read.ReadPixels(new Rect(0, 0, 32, 32), 0, 0);
        read.Apply();
        RenderTexture.active = null;

        Color32 cNorm = read.GetPixel(16, 22);
        Color32 cPlain = read.GetPixel(16, 10);
        Put(key + ".normal", new int[] { cNorm.r, cNorm.g, cNorm.b });
        Put(key + ".plain", new int[] { cPlain.r, cPlain.g, cPlain.b });

        Object.DestroyImmediate(read);
        cam.targetTexture = null;
        rt.Release();
        Object.DestroyImmediate(rt);
        foreach (var g in made) Object.DestroyImmediate(g);
        yield return null;
    }

    static void Put(string key, object value)
    {
        if (!s_Keys.Add(key)) key = key + "#" + s_Keys.Count;
        string json = value switch
        {
            bool b => b ? "true" : "false",
            int i => i.ToString(CultureInfo.InvariantCulture),
            int[] a => "[" + string.Join(",", Array.ConvertAll(a, x => x.ToString(CultureInfo.InvariantCulture))) + "]",
            _ => "\"" + Escape(value.ToString()) + "\"",
        };
        s_Out.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":").Append(json).Append("}\n");
    }

    static string Escape(string s) => s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n");
}

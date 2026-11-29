using System;
using System.IO;
using UnityEditor;
using UnityEditor.Presets;
using UnityEngine;

public static class DefaultPresetAuthor
{
    static readonly byte[] PngBytes = Convert.FromBase64String(
        "iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAYAAACp8Z5+AAAAL0lEQVR42hXKMQEAMBACMYQhjBFR+PtepyyR1Fq94FByz26DQymMMHD5Y4wxcPgAuL0fObgpuyQAAAAASUVORK5CYII=");

    static Preset SavePreset(string path, Preset preset, params string[] excluded)
    {
        if (excluded != null && excluded.Length > 0) preset.excludedProperties = excluded;
        if (AssetDatabase.LoadAssetAtPath<Preset>(path) != null) AssetDatabase.DeleteAsset(path);
        AssetDatabase.CreateAsset(preset, path);
        return AssetDatabase.LoadAssetAtPath<Preset>(path);
    }

    public static void Author()
    {
        Directory.CreateDirectory("Assets/Presets");
        Directory.CreateDirectory("Assets/Textures/Sub/Deep");
        Directory.CreateDirectory("Assets/Other");
        Directory.CreateDirectory("Assets/Tunes/Sub");
        Directory.CreateDirectory("Assets/Data");
        Directory.CreateDirectory("Assets/Filters/Sub");
        Directory.CreateDirectory("Assets/Filters/Other");

        // Clear any pre-existing defaults so authoring is deterministic.
        foreach (var existing in Preset.GetAllDefaultTypes())
            Preset.SetDefaultPresetsForType(existing, Array.Empty<DefaultPreset>());

        // Seed existing assets before configuring defaults (so their .meta keeps stock defaults).
        File.WriteAllBytes("Assets/Textures/Existing.png", PngBytes);
        File.WriteAllBytes("Assets/Textures/Hero.png", PngBytes);
        File.WriteAllBytes("Assets/Textures/Sub/Icon.png", PngBytes);
        File.WriteAllBytes("Assets/Textures/Sub/Deep/Map.png", PngBytes);
        File.WriteAllBytes("Assets/Other/Hero.png", PngBytes);
        File.WriteAllText("Assets/Tunes/Existing.dp", "existing\n");
        File.WriteAllText("Assets/Tunes/One.dp", "one\n");
        File.WriteAllText("Assets/Tunes/Sub/Two.dp", "two\n");
        File.WriteAllText("Assets/Filters/Hero.fp", "a\n");
        File.WriteAllText("Assets/Filters/Sub/HeroChild.fp", "b\n");
        File.WriteAllText("Assets/Filters/Sub/Icon.fp", "c\n");
        File.WriteAllText("Assets/Filters/Other/Hero.fp", "d\n");
        AssetDatabase.Refresh();

        var myData = ScriptableObject.CreateInstance<PresetScriptable>();
        myData.value = 1;
        myData.tag = "mydata";
        AssetDatabase.CreateAsset(myData, "Assets/Data/MyData.asset");
        var otherData = ScriptableObject.CreateInstance<PresetScriptable>();
        otherData.value = 2;
        otherData.tag = "otherdata";
        AssetDatabase.CreateAsset(otherData, "Assets/Data/OtherData.asset");

        // 1. Transform presets
        var go = new GameObject("AuthorTemp");
        go.transform.localPosition = new Vector3(1, 2, 3);
        go.transform.localScale = new Vector3(2, 2, 2);
        var transformBase = SavePreset("Assets/Presets/TransformBase.preset", new Preset(go.transform));
        go.transform.localPosition = new Vector3(9, 9, 9);
        var transformDisabled = SavePreset("Assets/Presets/TransformDisabled.preset", new Preset(go.transform));

        // 2. BoxCollider presets (base + overlay with exclusions + disabled)
        var box = go.AddComponent<BoxCollider>();
        box.size = new Vector3(4, 5, 6);
        box.center = new Vector3(1, 2, 3);
        box.isTrigger = true;
        var boxBase = SavePreset("Assets/Presets/BoxBase.preset", new Preset(box));
        box.size = new Vector3(9, 8, 7);
        box.center = new Vector3(0, 0, 0);
        box.isTrigger = false;
        var boxOverlay = SavePreset("Assets/Presets/BoxOverlay.preset", new Preset(box), "m_IsTrigger", "m_Center");
        box.size = new Vector3(99, 99, 99);
        var boxDisabled = SavePreset("Assets/Presets/BoxDisabled.preset", new Preset(box));

        // 3. PresetBehaviour presets (base + filtered overlay with exclusions + disabled)
        var beh = go.AddComponent<PresetBehaviour>();
        beh.count = 10;
        beh.speed = 5.0f;
        beh.label = "base";
        beh.Hidden = 20;
        var behBase = SavePreset("Assets/Presets/BehaviourBase.preset", new Preset(beh));
        beh.count = 99;
        beh.speed = 7.5f;
        beh.label = "overlay";
        beh.Hidden = 88;
        var behOverlay = SavePreset("Assets/Presets/BehaviourOverlay.preset", new Preset(beh), "count", "hidden");
        beh.label = "disabled";
        var behDisabled = SavePreset("Assets/Presets/BehaviourDisabled.preset", new Preset(beh));

        // 4. SphereCollider filter-matrix presets (purely for Preset.GetDefaultPresetsForObject filter testing)
        var sphere = go.AddComponent<SphereCollider>();
        var spEmpty = SavePreset("Assets/Presets/SphereEmpty.preset", new Preset(sphere));
        var spGlobHero = SavePreset("Assets/Presets/SphereGlobHero.preset", new Preset(sphere));
        var spGlobLower = SavePreset("Assets/Presets/SphereGlobLower.preset", new Preset(sphere));
        var spGlobQ = SavePreset("Assets/Presets/SphereGlobQ.preset", new Preset(sphere));
        var spGlobStar2 = SavePreset("Assets/Presets/SphereGlobStar2.preset", new Preset(sphere));
        var spNameHero = SavePreset("Assets/Presets/SphereNameHero.preset", new Preset(sphere));
        var spNameMulti = SavePreset("Assets/Presets/SphereNameMulti.preset", new Preset(sphere));
        var spGlobSubHero = SavePreset("Assets/Presets/SphereGlobSubHero.preset", new Preset(sphere));

        // 5. PresetScriptable presets (base + overlay with exclusion + filter tests)
        var so = ScriptableObject.CreateInstance<PresetScriptable>();
        so.value = 11;
        so.tag = "sbase";
        var soBase = SavePreset("Assets/Presets/ScriptableBase.preset", new Preset(so));
        so.value = 22;
        so.tag = "soverlay";
        var soOverlay = SavePreset("Assets/Presets/ScriptableOverlay.preset", new Preset(so), "value");
        so.value = 33;
        so.tag = "sfiltered";
        var soGlobMy = SavePreset("Assets/Presets/ScriptableGlobMy.preset", new Preset(so));
        var soGlobPath = SavePreset("Assets/Presets/ScriptableGlobPath.preset", new Preset(so));
        var soNameMy = SavePreset("Assets/Presets/ScriptableNameMy.preset", new Preset(so));
        var soGlobRelData = SavePreset("Assets/Presets/ScriptableGlobRelData.preset", new Preset(so));
        var soGlobFileExt = SavePreset("Assets/Presets/ScriptableGlobFileExt.preset", new Preset(so));

        // 6. TextureImporter presets (create from a temp texture, then delete temp)
        File.WriteAllBytes("Assets/Textures/TempTex.png", PngBytes);
        AssetDatabase.ImportAsset("Assets/Textures/TempTex.png");
        var ti = (TextureImporter)AssetImporter.GetAtPath("Assets/Textures/TempTex.png");
        ti.isReadable = true;
        ti.mipmapEnabled = false;
        ti.filterMode = FilterMode.Point;
        ti.spritePixelsPerUnit = 32f;
        var texBase = SavePreset("Assets/Presets/TexBase.preset", new Preset(ti));
        ti.isReadable = false;
        ti.mipmapEnabled = true;
        ti.filterMode = FilterMode.Trilinear;
        ti.spritePixelsPerUnit = 64f;
        var texOverlay = SavePreset("Assets/Presets/TexOverlay.preset", new Preset(ti), "m_IsReadable", "m_SpritePixelsToUnits");
        ti.isReadable = true;
        ti.mipmapEnabled = false;
        ti.filterMode = FilterMode.Bilinear;
        ti.spritePixelsPerUnit = 48f;
        var texSub = SavePreset("Assets/Presets/TexSub.preset", new Preset(ti));
        var texDisabled = SavePreset("Assets/Presets/TexDisabled.preset", new Preset(ti));
        AssetDatabase.DeleteAsset("Assets/Textures/TempTex.png");

        // 7. TextureImporter extra filter-matrix presets (use AudioImporter? No, TextureImporter filter probes!)
        // Keep TextureImporter clean for import tests, put extra AssetImporter filter matrix on DefaultPresetImporter or a second set:
        // Actually put extra AssetImporter filter tests on DefaultPresetImporter AND TextureImporter!
        File.WriteAllText("Assets/Tunes/TempTune.dp", "temp\n");
        AssetDatabase.ImportAsset("Assets/Tunes/TempTune.dp");
        var dp = (DefaultPresetImporter)AssetImporter.GetAtPath("Assets/Tunes/TempTune.dp");
        dp.scale = 10;
        dp.tag = "tbase";
        var tuneBase = SavePreset("Assets/Presets/TuneBase.preset", new Preset(dp));
        dp.scale = 20;
        dp.tag = "toverlay";
        var tuneOverlay = SavePreset("Assets/Presets/TuneOverlay.preset", new Preset(dp), "scale");
        dp.scale = 30;
        dp.tag = "tsub";
        var tuneSub = SavePreset("Assets/Presets/TuneSub.preset", new Preset(dp));
        var tuneDisabled = SavePreset("Assets/Presets/TuneDisabled.preset", new Preset(dp));
        AssetDatabase.DeleteAsset("Assets/Tunes/TempTune.dp");

        // 8. FilterProbeImporter filter-matrix presets (asset glob/name/case/compound controls)
        var fp = (FilterProbeImporter)AssetImporter.GetAtPath("Assets/Filters/Hero.fp");
        var fpExt = SavePreset("Assets/Presets/FpExt.preset", new Preset(fp));
        var fpQ = SavePreset("Assets/Presets/FpQ.preset", new Preset(fp));
        var fpLower = SavePreset("Assets/Presets/FpLower.preset", new Preset(fp));
        var fpBrace = SavePreset("Assets/Presets/FpBrace.preset", new Preset(fp));
        var fpNameHero = SavePreset("Assets/Presets/FpNameHero.preset", new Preset(fp));
        var fpCompound = SavePreset("Assets/Presets/FpCompound.preset", new Preset(fp));
        var fpSubStar = SavePreset("Assets/Presets/FpSubStar.preset", new Preset(fp));
        var fpDirPlain = SavePreset("Assets/Presets/FpDirPlain.preset", new Preset(fp));
        var fpRelSub = SavePreset("Assets/Presets/FpRelSub.preset", new Preset(fp));
        var fpRelFilters = SavePreset("Assets/Presets/FpRelFilters.preset", new Preset(fp));
        var fpMidDstar = SavePreset("Assets/Presets/FpMidDstar.preset", new Preset(fp));
        var fpTrailingSlash = SavePreset("Assets/Presets/FpTrailingSlash.preset", new Preset(fp));

        // Configure PresetManager.asset
        Preset.SetDefaultPresetsForType(new PresetType(go.transform), new[]
        {
            new DefaultPreset("glob:\"Hero*\"", transformBase, true),
            new DefaultPreset("", transformDisabled, false),
        });
        Preset.SetDefaultPresetsForType(new PresetType(box), new[]
        {
            new DefaultPreset("", boxBase, true),
            new DefaultPreset("", boxOverlay, true),
            new DefaultPreset("", boxDisabled, false),
        });
        Preset.SetDefaultPresetsForType(new PresetType(beh), new[]
        {
            new DefaultPreset("", behBase, true),
            new DefaultPreset("glob:\"Hero*\"", behOverlay, true),
            new DefaultPreset("", behDisabled, false),
        });
        Preset.SetDefaultPresetsForType(new PresetType(sphere), new[]
        {
            new DefaultPreset("", spEmpty, true),
            new DefaultPreset("glob:\"Hero*\"", spGlobHero, true),
            new DefaultPreset("glob:\"hero*\"", spGlobLower, true),
            new DefaultPreset("glob:\"Item?\"", spGlobQ, true),
            new DefaultPreset("glob:\"Hero**\"", spGlobStar2, true),
            new DefaultPreset("Hero", spNameHero, true),
            new DefaultPreset("Hero Sub", spNameMulti, true),
            new DefaultPreset("glob:\"Sub/Hero*\"", spGlobSubHero, true),
        });
        Preset.SetDefaultPresetsForType(new PresetType(so), new[]
        {
            new DefaultPreset("", soBase, true),
            new DefaultPreset("", soOverlay, true),
            new DefaultPreset("glob:\"My*\"", soGlobMy, true),
            new DefaultPreset("glob:\"Assets/Data/**\"", soGlobPath, true),
            new DefaultPreset("My", soNameMy, true),
            new DefaultPreset("glob:\"Data/*.asset\"", soGlobRelData, true),
            new DefaultPreset("glob:\"MyData.asset\"", soGlobFileExt, true),
        });
        Preset.SetDefaultPresetsForType(new PresetType(AssetImporter.GetAtPath("Assets/Textures/Existing.png")), new[]
        {
            new DefaultPreset("glob:\"Assets/Textures/**/*.png\"", texBase, true),
            new DefaultPreset("glob:\"Assets/Textures/*.png\"", texOverlay, true),
            new DefaultPreset("glob:\"Assets/Textures/Sub/**\"", texSub, true),
            new DefaultPreset("", texDisabled, false),
        });
        Preset.SetDefaultPresetsForType(new PresetType(AssetImporter.GetAtPath("Assets/Tunes/Existing.dp")), new[]
        {
            new DefaultPreset("glob:\"Assets/Tunes/**/*.dp\"", tuneBase, true),
            new DefaultPreset("glob:\"Assets/Tunes/*.dp\"", tuneOverlay, true),
            new DefaultPreset("glob:\"Assets/Tunes/Sub/**\"", tuneSub, true),
            new DefaultPreset("", tuneDisabled, false),
        });
        Preset.SetDefaultPresetsForType(new PresetType(fp), new[]
        {
            new DefaultPreset("glob:\"*.fp\"", fpExt, true),
            new DefaultPreset("glob:\"Assets/Filters/????.fp\"", fpQ, true),
            new DefaultPreset("glob:\"assets/filters/*.fp\"", fpLower, true),
            new DefaultPreset("glob:\"Assets/Filters/**/*.{fp|FP}\"", fpBrace, true),
            new DefaultPreset("Hero", fpNameHero, true),
            new DefaultPreset("glob:\"Assets/Filters/**\" Hero", fpCompound, true),
            new DefaultPreset("glob:\"Assets/Filters/Sub/*\"", fpSubStar, true),
            new DefaultPreset("Assets/Filters/Sub", fpDirPlain, true),
            new DefaultPreset("glob:\"Sub/*.fp\"", fpRelSub, true),
            new DefaultPreset("glob:\"Filters/**.fp\"", fpRelFilters, true),
            new DefaultPreset("glob:\"Fil**/Sub/*.fp\"", fpMidDstar, true),
            new DefaultPreset("glob:\"Assets/Filters/Sub/Icon.fp/\"", fpTrailingSlash, true),
        });

        UnityEngine.Object.DestroyImmediate(go);
        UnityEngine.Object.DestroyImmediate(so);
        AssetDatabase.SaveAssets();
        EditorApplication.Exit(0);
    }
}

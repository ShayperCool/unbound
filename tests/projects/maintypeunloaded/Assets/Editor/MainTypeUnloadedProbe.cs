using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEngine;

/// <summary>
/// Records GetMainAssetTypeAtPath, GetMainAssetTypeFromGUID, and IsMainAssetAtPathLoaded
/// (before and after each query) across TextureImporter shapes/types, IHVImageFormatImporter
/// textures, and YAML/native/binary assets without pre-loading them.
/// </summary>
public static class MainTypeUnloadedProbe
{
    const string OutVar = "MAINTYPE_UNLOADED_OUT";

    public static void RecordAndExit()
    {
        try { Record(); }
        finally { EditorApplication.Exit(0); }
    }

    static readonly string[] Paths =
    {
        // TextureImporter combinations
        "Assets/Textures/Default_2D.png",
        "Assets/Textures/Default_Cube.png",
        "Assets/Textures/Default_2DArray.png",
        "Assets/Textures/Default_3D.png",
        "Assets/Textures/Normal_2D.png",
        "Assets/Textures/Normal_Cube.png",
        "Assets/Textures/Normal_2DArray.png",
        "Assets/Textures/Normal_3D.png",
        "Assets/Textures/GUI_2D.png",
        "Assets/Textures/GUI_Cube.png",
        "Assets/Textures/Cookie_2D_Spot.png",
        "Assets/Textures/Cookie_Cube_Point.png",
        "Assets/Textures/Cookie_Mismatch_SpotCube.png",
        "Assets/Textures/Cookie_Mismatch_Point2D.png",
        "Assets/Textures/Lightmap_2D.png",
        "Assets/Textures/Lightmap_Cube.png",
        "Assets/Textures/Cursor_2D.png",
        "Assets/Textures/Cursor_Cube.png",
        "Assets/Textures/Sprite_Single.png",
        "Assets/Textures/Sprite_Multiple.png",
        "Assets/Textures/Sprite_Polygon.png",
        "Assets/Textures/Sprite_Cube.png",
        "Assets/Textures/Single_2D.png",
        "Assets/Textures/Single_Cube.png",
        "Assets/Textures/Single_2DArray.png",
        "Assets/Textures/Single_3D.png",
        "Assets/Textures/DirLightmap_2D.png",
        "Assets/Textures/Shadowmask_2D.png",
        "Assets/Textures/Cube_NpotNoScale.png",
        "Assets/Textures/Sky_Cube.exr",
        "Assets/Textures/Corrupt.png",

        // IHVImageFormatImporter (.dds, .ktx, .astc)
        "Assets/Textures/Ihv_2D_BC1.dds",
        "Assets/Textures/Ihv_Cube_BC1.dds",
        "Assets/Textures/Ihv_2D_BC7.dds",
        "Assets/Textures/Ihv_2D_ETC2.ktx",
        "Assets/Textures/Ihv_2D_ASTC.astc",
        "Assets/Textures/Corrupt.dds",

        // Native extensions (assembled from defaultasset/Assets/Native)
        "Assets/Native/Plain.mat",
        "Assets/Native/Clip.anim",
        "Assets/Native/Controller.controller",
        "Assets/Native/Override.overrideController",
        "Assets/Native/Mask.mask",
        "Assets/Native/Mixer.mixer",
        "Assets/Native/Target.renderTexture",
        "Assets/Native/Bouncy.physicMaterial",
        "Assets/Native/Bouncy2D.physicsMaterial2D",
        "Assets/Native/Atlas.spriteatlas",
        "Assets/Native/AtlasV2.spriteatlasv2",
        "Assets/Native/Settings.lighting",
        "Assets/Native/Glow.flare",
        "Assets/Native/Sky.cubemap",
        "Assets/Native/Ground.terrainlayer",
        "Assets/Native/Variants.shadervariants",
        "Assets/Native/Params.giparams",

        // Additional YAML / native extensions and edge cases
        "Assets/YamlAssets/CustomRT.renderTexture",
        "Assets/YamlAssets/Skin.guiskin",
        "Assets/YamlAssets/FontFile.fontsettings",
        "Assets/YamlAssets/PresetItem.preset",
        "Assets/YamlAssets/PlayableItem.playable",
        "Assets/YamlAssets/SignalItem.signal",
        "Assets/YamlAssets/BrushItem.brush",
        "Assets/YamlAssets/Plain.asset",
        "Assets/YamlAssets/Namespaced.asset",
        "Assets/YamlAssets/GenericDerived.asset",
        "Assets/YamlAssets/WithTexRef.asset",
        "Assets/YamlAssets/MultiExplicitMain.asset",
        "Assets/YamlAssets/MultiUnsetPriority.asset",
        "Assets/YamlAssets/MultiUnsetNameMatch.asset",
        "Assets/YamlAssets/MultiUnsetOrder.asset",
        "Assets/YamlAssets/MultiUnsetFallback.asset",
        "Assets/YamlAssets/MultiUnsetFallbackRev.asset",
        "Assets/YamlAssets/MissingScript.asset",
        "Assets/YamlAssets/EmptyScript.asset",
        "Assets/YamlAssets/ComponentScript.asset",
        "Assets/YamlAssets/MeshAsset.asset",
        "Assets/YamlAssets/ClipAsset.asset",
        "Assets/YamlAssets/MatAsset.asset",
        "Assets/YamlAssets/TexAsset.asset",
        "Assets/YamlAssets/Malformed.asset",
        "Assets/YamlAssets/EmptyFile.asset",

        // Binary-serialized .asset (NavMeshData)
        "Assets/Scenes/NavMesh.asset",
    };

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
                string s => Quote(s),
                null => "null",
                _ => Quote(value.ToString()),
            };
            rows.Add("{\"k\":" + Quote(key) + ",\"v\":" + v + "}");
        }

        string TypeName(Type t) => t == null ? "<null>" : t.FullName;

        try
        {
            // Query WithTexRef before Sky_Cube.exr is ever touched to prove referenced PPtrs stay unloaded.
            {
                const string refPath = "Assets/YamlAssets/WithTexRef.asset";
                const string skyPath = "Assets/Textures/Sky_Cube.exr";
                bool refBefore = AssetDatabase.IsMainAssetAtPathLoaded(refPath);
                bool skyBefore = AssetDatabase.IsMainAssetAtPathLoaded(skyPath);
                logs.Clear();
                var refType = AssetDatabase.GetMainAssetTypeAtPath(refPath);
                bool refAfter = AssetDatabase.IsMainAssetAtPathLoaded(refPath);
                bool skyAfter = AssetDatabase.IsMainAssetAtPathLoaded(skyPath);
                Add("cold.withTexRef",
                    $"type={TypeName(refType)}|refBefore={refBefore}|refAfter={refAfter}|skyBefore={skyBefore}|skyAfter={skyAfter}|logs={logs.Count}");
            }

            // Verify representative textures and YAML/binary assets start unloaded and stay unloaded.
            foreach (var coldPath in new[]
            {
                "Assets/Textures/Default_Cube.png",
                "Assets/Textures/Default_2DArray.png",
                "Assets/Textures/Default_3D.png",
                "Assets/Textures/Sky_Cube.exr",
                "Assets/Textures/Ihv_Cube_BC1.dds",
                "Assets/YamlAssets/Plain.asset",
                "Assets/YamlAssets/MultiExplicitMain.asset",
                "Assets/Scenes/NavMesh.asset",
            })
            {
                bool b = AssetDatabase.IsMainAssetAtPathLoaded(coldPath);
                var t = AssetDatabase.GetMainAssetTypeAtPath(coldPath);
                bool a = AssetDatabase.IsMainAssetAtPathLoaded(coldPath);
                Add("cold." + Path.GetFileName(coldPath), $"before={b}|type={TypeName(t)}|after={a}");
            }

            foreach (var path in Paths)
            {
                string key = "type." + path;
                bool before = AssetDatabase.IsMainAssetAtPathLoaded(path);
                logs.Clear();
                var tPath = AssetDatabase.GetMainAssetTypeAtPath(path);
                bool afterPath = AssetDatabase.IsMainAssetAtPathLoaded(path);
                bool loadedByPath = !before && afterPath;
                int logsPath = logs.Count;

                var guid = new GUID(AssetDatabase.AssetPathToGUID(path));
                logs.Clear();
                var tGuid = AssetDatabase.GetMainAssetTypeFromGUID(guid);
                bool afterGuid = AssetDatabase.IsMainAssetAtPathLoaded(path);
                bool loadedByGuid = !afterPath && afterGuid;

                Add(key,
                    $"byPath={TypeName(tPath)}|loadedByPath={loadedByPath}|byGuid={TypeName(tGuid)}|loadedByGuid={loadedByGuid}|logs={logsPath}");
            }
        }
        finally
        {
            Application.logMessageReceived -= onLog;
        }

        Add("complete", true);
        File.WriteAllText(Path.Combine(outDir, "values.jsonl"), string.Join("\n", rows) + "\n");
    }

    static string Quote(string s) => "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r") + "\"";
}

using System;
using System.Collections.Generic;
using UnityEditor;

public static class DefaultPresetImportLog
{
    public static readonly List<string> Events = new List<string>();

    public static void Record(string stage, AssetImporter importer, string assetPath)
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable("DEFAULT_PRESETS_OUT"))) return;
        if (string.IsNullOrEmpty(assetPath)) return;
        if (!assetPath.EndsWith(".png", StringComparison.OrdinalIgnoreCase)
            && !assetPath.EndsWith(".dp", StringComparison.OrdinalIgnoreCase)) return;
        string details = importer switch
        {
            TextureImporter ti => $"missing={ti.importSettingsMissing} readable={ti.isReadable} mip={ti.mipmapEnabled} filter={ti.filterMode} ppu={ti.spritePixelsPerUnit}",
            DefaultPresetImporter dp => $"missing={dp.importSettingsMissing} scale={dp.scale} tag={dp.tag}",
            _ => $"missing={importer?.importSettingsMissing}",
        };
        Events.Add($"{stage}:{assetPath}:{details}");
    }
}

public class BeforePresetPP : AssetPostprocessor
{
    public override int GetPostprocessOrder() => -1001;
    void OnPreprocessAsset() => DefaultPresetImportLog.Record("before", assetImporter, assetPath);
}

public class AfterPresetPP : AssetPostprocessor
{
    public override int GetPostprocessOrder() => 0;
    void OnPreprocessAsset() => DefaultPresetImportLog.Record("after", assetImporter, assetPath);
}

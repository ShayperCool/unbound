using UnityEditor.AssetImporters;
using UnityEngine;

/// <summary>Project ScriptedImporter claiming .usscustom by default and offering an override for .uss.</summary>
[ScriptedImporter(1, new[] { "usscustom" }, new[] { "uss" })]
public class UssOverrideImporter : ScriptedImporter
{
    public int tagValue;

    public override void OnImportAsset(AssetImportContext ctx)
    {
        var text = new TextAsset("UssOverrideImporter:" + System.IO.File.ReadAllText(ctx.assetPath).Trim());
        ctx.AddObjectToAsset("main", text);
        ctx.SetMainObject(text);
    }
}

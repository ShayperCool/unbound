using UnityEditor.AssetImporters;
using UnityEngine;

[ScriptedImporter(1, "dp")]
public class DefaultPresetImporter : ScriptedImporter
{
    public int scale = 2;
    public string tag = "initial";

    public override void OnImportAsset(AssetImportContext ctx)
    {
        var asset = new TextAsset($"dp:{scale}:{tag}");
        ctx.AddObjectToAsset("main", asset);
        ctx.SetMainObject(asset);
    }
}

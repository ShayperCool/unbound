using UnityEditor.AssetImporters;
using UnityEngine;

[ScriptedImporter(1, "fp")]
public class FilterProbeImporter : ScriptedImporter
{
    public int marker = 1;

    public override void OnImportAsset(AssetImportContext ctx)
    {
        var asset = new TextAsset("fp:" + marker);
        ctx.AddObjectToAsset("main", asset);
        ctx.SetMainObject(asset);
    }
}

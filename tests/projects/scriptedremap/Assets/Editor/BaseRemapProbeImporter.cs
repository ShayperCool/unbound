using UnityEditor.AssetImporters;
using UnityEngine;

[ScriptedImporter(1, "baseremap")]
public class BaseRemapProbeImporter : ScriptedImporter
{
    public override void OnImportAsset(AssetImportContext context)
    {
        var text = new TextAsset("base");
        context.AddObjectToAsset("base", text);
        context.SetMainObject(text);
    }
}

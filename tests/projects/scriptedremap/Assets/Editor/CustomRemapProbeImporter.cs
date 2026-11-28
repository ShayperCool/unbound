using System;
using UnityEditor.AssetImporters;
using UnityEngine;

[ScriptedImporter(1, "customremap")]
public sealed class CustomRemapProbeImporter : ScriptedImporter
{
    public static int Calls;
    public override bool SupportsRemappedAssetType(Type type)
    {
        System.Threading.Interlocked.Increment(ref Calls);
        if (type == typeof(AudioClip)) throw new InvalidOperationException("test remap override failed");
        return type == typeof(Material) || type == null || base.SupportsRemappedAssetType(type);
    }

    public override void OnImportAsset(AssetImportContext context)
    {
        var text = new TextAsset("custom");
        context.AddObjectToAsset("custom", text);
        context.SetMainObject(text);
    }
}

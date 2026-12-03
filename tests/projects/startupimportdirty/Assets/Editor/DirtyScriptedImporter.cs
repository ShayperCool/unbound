using UnityEditor;
using UnityEditor.AssetImporters;
using UnityEngine;

[ScriptedImporter(1, "sdirty")]
public sealed class DirtyScriptedImporter : ScriptedImporter
{
    public override void OnImportAsset(AssetImportContext ctx)
    {
        var main = ScriptableObject.CreateInstance<DirtyOnEnableAsset>();
        main.name = "Main";
        EditorUtility.SetDirty(main);
        ctx.AddObjectToAsset("main", main);
        ctx.SetMainObject(main);

        var go = new GameObject("ImportedGo");
        var sr = go.AddComponent<SpriteRenderer>();
        sr.receiveShadows = false;
        EditorUtility.SetDirty(go);
        EditorUtility.SetDirty(sr);
        ctx.AddObjectToAsset("go", go);
    }
}

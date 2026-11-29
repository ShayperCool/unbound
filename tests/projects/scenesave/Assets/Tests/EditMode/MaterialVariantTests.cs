using System.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEngine;
using Object = UnityEngine.Object;

/// <summary>
/// Edit mode: Material Variants created via CreateAsset / AddObjectToAsset and edited/reverted/
/// reparented/flattened in place via SaveAssets; records flags, property overrides and file snapshots.
/// </summary>
public class MaterialVariantTests
{
    const string Folder = "Assets/CreatedMatVar";

    static string Name(Object o) => o == null ? "null" : o.GetType().Name + ":" + o.name;

    static void Create(string key, Material mat, string path)
    {
        ProbeLog.Try(key + ".result", () => { AssetDatabase.CreateAsset(mat, path); return Name(mat); });
        ProbeLog.Row(key + ".isVariant", mat.isVariant);
        ProbeLog.Row(key + ".parent", Name(mat.parent));
        ProbeLog.Row(key + ".dirty", EditorUtility.IsDirty(mat));
        ProbeLog.Snapshot(key + ".file", path);
    }

    [Test]
    public void MaterialVariants()
    {
        ProbeLog.Row("folder", AssetDatabase.CreateFolder("Assets", "CreatedMatVar").Length == 32);
        var standard = Shader.Find("Standard");
        var unlit = Shader.Find("Unlit/Color");
        var probeTex = AssetDatabase.LoadAssetAtPath<Texture2D>("Assets/Textures/Probe.png");

        // Keep Standard Opaque renderQueue inside its valid range (-1..2449) so StandardShaderGUI
        // validation does not reset the queue on subsequent edits.
        var parentA = new Material(standard);
        parentA.color = new Color(0.2f, 0.4f, 0.6f, 1f);
        parentA.SetFloat("_Metallic", 0.25f);
        parentA.SetFloat("_Glossiness", 0.5f);
        parentA.renderQueue = 2200;
        parentA.SetPropertyLock("_Metallic", true);
        Create("parentA", parentA, Folder + "/ParentA.mat");

        var parentB = new Material(standard);
        parentB.color = new Color(0.8f, 0.1f, 0.1f, 1f);
        parentB.SetFloat("_Glossiness", 0.75f);
        Create("parentB", parentB, Folder + "/ParentB.mat");

        var parentUnlit = new Material(unlit);
        parentUnlit.color = new Color(0.1f, 0.2f, 0.3f, 1f);
        Create("parentUnlit", parentUnlit, Folder + "/ParentUnlit.mat");

        // 1. Plain variant (+ verify whether copy ctor copies property locks vs parent setter)
        var copyOfA = new Material(parentA);
        ProbeLog.Row("copyOfA.lockBeforeParent", copyOfA.IsPropertyLocked("_Metallic"));
        copyOfA.parent = parentA;
        ProbeLog.Row("copyOfA.lockAfterParent", copyOfA.IsPropertyLocked("_Metallic"));
        ProbeLog.Row("copyOfA.lockByAncestor", copyOfA.IsPropertyLockedByAncestor("_Metallic"));
        var plainVar = copyOfA;
        Create("plainVar", plainVar, Folder + "/PlainVar.mat");

        // 2. Rich variant with property, flag, keyword, pass and lock overrides
        var richVar = new Material(parentA) { parent = parentA };
        richVar.color = Color.green;
        richVar.SetFloat("_Glossiness", 0.9f);
        richVar.SetFloat("_NotInShader", 3f);
        richVar.SetInt("_NotInShaderInt", 5);
        richVar.mainTexture = probeTex;
        richVar.mainTextureScale = new Vector2(2f, 3f);
        richVar.mainTextureOffset = new Vector2(0.5f, 0.25f);
        richVar.renderQueue = 2350;
        richVar.enableInstancing = true;
        richVar.doubleSidedGI = true;
        // Keep EmissiveIsBlack set on the Standard variant so StandardShaderGUI validation does
        // not synthesize _EMISSION across subsequent edits (RealtimeEmissive is covered on bitGI).
        richVar.globalIlluminationFlags = MaterialGlobalIlluminationFlags.BakedEmissive | MaterialGlobalIlluminationFlags.EmissiveIsBlack;
        richVar.EnableKeyword("CUSTOM_KW");
        richVar.SetShaderPassEnabled("ShadowCaster", false);
        richVar.SetPropertyLock("_Glossiness", true);
        Create("richVar", richVar, Folder + "/RichVar.mat");

        // 2b. Unlit variant with RenderType override tag and custom render queue (no StandardShaderGUI)
        var unlitVar = new Material(parentUnlit) { parent = parentUnlit };
        unlitVar.color = Color.yellow;
        unlitVar.renderQueue = 3000;
        unlitVar.SetOverrideTag("RenderType", "Transparent");
        unlitVar.EnableKeyword("UNLIT_KW");
        Create("unlitVar", unlitVar, Folder + "/UnlitVar.mat");

        // 3. Individual serialized-property override bitmasks
        var bitQueue = new Material(parentA) { parent = parentA };
        bitQueue.renderQueue = 2300;
        Create("bitQueue", bitQueue, Folder + "/BitQueue.mat");

        var bitInst = new Material(parentA) { parent = parentA };
        bitInst.enableInstancing = true;
        Create("bitInst", bitInst, Folder + "/BitInst.mat");

        var bitDouble = new Material(parentA) { parent = parentA };
        bitDouble.doubleSidedGI = true;
        Create("bitDouble", bitDouble, Folder + "/BitDouble.mat");

        var bitGI = new Material(parentA) { parent = parentA };
        bitGI.globalIlluminationFlags = MaterialGlobalIlluminationFlags.RealtimeEmissive;
        Create("bitGI", bitGI, Folder + "/BitGI.mat");

        var bitKw = new Material(parentA) { parent = parentA };
        bitKw.EnableKeyword("_EMISSION");
        Create("bitKw", bitKw, Folder + "/BitKw.mat");

        var bitTag = new Material(parentUnlit) { parent = parentUnlit };
        bitTag.SetOverrideTag("RenderType", "Transparent");
        Create("bitTag", bitTag, Folder + "/BitTag.mat");

        var bitPass = new Material(parentA) { parent = parentA };
        bitPass.SetShaderPassEnabled("ShadowCaster", false);
        Create("bitPass", bitPass, Folder + "/BitPass.mat");

        // 4. Chained variant (variant of variant)
        var chainVar = new Material(richVar) { parent = richVar };
        chainVar.SetFloat("_BumpScale", 0.6f);
        Create("chainVar", chainVar, Folder + "/ChainVar.mat");

        // 5. Variant added to parent material file (local parent fileID)
        var subVar = new Material(parentA) { name = "SubVar", parent = parentA };
        subVar.SetFloat("_Glossiness", 0.35f);
        ProbeLog.Try("subVar.result", () => { AssetDatabase.AddObjectToAsset(subVar, parentA); return Name(subVar); });
        AssetDatabase.SaveAssets();
        ProbeLog.Snapshot("subVar.file", Folder + "/ParentA.mat");
        ProbeLog.Row("subVar.all", string.Join(",", AssetDatabase.LoadAllAssetsAtPath(Folder + "/ParentA.mat").Select(Name).OrderBy(n => n, System.StringComparer.Ordinal)));

        // 6. SerializedObject edit of m_AllowLocking on PlainVar
        var plainSo = new SerializedObject(plainVar);
        plainSo.FindProperty("m_AllowLocking").boolValue = false;
        plainSo.ApplyModifiedProperties();
        AssetDatabase.SaveAssets();
        ProbeLog.Snapshot("plainNoLock.file", Folder + "/PlainVar.mat");

        // 7. In-place edits: override, revert one, revert all, reparent, flatten
        richVar.SetFloat("_BumpScale", 0.4f);
        AssetDatabase.SaveAssets();
        ProbeLog.Snapshot("richEdit1.file", Folder + "/RichVar.mat");

        richVar.RevertPropertyOverride("_Glossiness");
        AssetDatabase.SaveAssets();
        ProbeLog.Snapshot("richRevertOne.file", Folder + "/RichVar.mat");

        richVar.RevertAllPropertyOverrides();
        ProbeLog.Row("richRevertAll.queue", richVar.renderQueue);
        ProbeLog.Row("richRevertAll.rawQueue", richVar.rawRenderQueue);
        ProbeLog.Row("richRevertAll.inst", richVar.enableInstancing);
        ProbeLog.Row("richRevertAll.double", richVar.doubleSidedGI);
        ProbeLog.Row("richRevertAll.gi", (int)richVar.globalIlluminationFlags);
        ProbeLog.Row("richRevertAll.color", $"{richVar.color.r:0.##},{richVar.color.g:0.##},{richVar.color.b:0.##}");
        ProbeLog.Row("richRevertAll.gloss", richVar.GetFloat("_Glossiness"));
        AssetDatabase.SaveAssets();
        ProbeLog.Snapshot("richRevertAll.file", Folder + "/RichVar.mat");

        chainVar.SetPropertyLock("_BumpScale", true);
        chainVar.parent = parentB;
        AssetDatabase.SaveAssets();
        ProbeLog.Row("chainReparent.parent", Name(chainVar.parent));
        ProbeLog.Row("chainReparent.lockBump", chainVar.IsPropertyLocked("_BumpScale"));
        ProbeLog.Snapshot("chainReparent.file", Folder + "/ChainVar.mat");

        chainVar.parent = null;
        AssetDatabase.SaveAssets();
        ProbeLog.Row("chainFlatten.isVariant", chainVar.isVariant);
        ProbeLog.Snapshot("chainFlatten.file", Folder + "/ChainVar.mat");

        // 8. Editing parentA does not rewrite PlainVar.mat on disk
        var plainHashBefore = ProbeLog.Hash(Folder + "/PlainVar.mat");
        parentA.color = Color.blue;
        AssetDatabase.SaveAssets();
        ProbeLog.Row("parentEdit.plainUnchanged", ProbeLog.Hash(Folder + "/PlainVar.mat") == plainHashBefore);
        ProbeLog.Snapshot("parentEdit.parentA.file", Folder + "/ParentA.mat");
        ProbeLog.Snapshot("parentEdit.plainVar.file", Folder + "/PlainVar.mat");
    }
}

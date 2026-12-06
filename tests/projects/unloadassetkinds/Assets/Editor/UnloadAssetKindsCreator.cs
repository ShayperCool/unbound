using System.IO;
using UnityEditor;
using UnityEngine;

public static class UnloadAssetKindsCreator
{
    static Color32[] Fill(int n, Color32 c)
    {
        var arr = new Color32[n];
        for (int i = 0; i < n; i++) arr[i] = c;
        return arr;
    }

    public static void Create()
    {
        Directory.CreateDirectory("Assets/Resources");

        // 1. Serialized Texture2D (.asset)
        var tex2d = new Texture2D(4, 4, TextureFormat.RGBA32, false, true)
        {
            name = "SerTex2D",
            filterMode = FilterMode.Bilinear,
            wrapMode = TextureWrapMode.Clamp,
        };
        tex2d.SetPixels32(Fill(16, new Color32(255, 0, 0, 255)));
        tex2d.Apply(false, false);
        AssetDatabase.CreateAsset(tex2d, "Assets/Resources/SerTex2D.asset");

        // 2. Serialized Cubemap (.asset)
        var cube = new Cubemap(4, TextureFormat.RGBA32, false)
        {
            name = "SerCubemap",
            filterMode = FilterMode.Bilinear,
        };
        for (int f = 0; f < 6; f++)
        {
            var c = f == 0 ? Color.red : Color.blue;
            var px = new Color[16];
            for (int i = 0; i < 16; i++) px[i] = c;
            cube.SetPixels(px, (CubemapFace)f);
        }
        cube.Apply(false, false);
        AssetDatabase.CreateAsset(cube, "Assets/Resources/SerCubemap.asset");

        // 3. Serialized Texture2DArray (.asset)
        var arr2d = new Texture2DArray(4, 4, 2, TextureFormat.RGBA32, false, true)
        {
            name = "SerTex2DArray",
            filterMode = FilterMode.Bilinear,
        };
        arr2d.SetPixels32(Fill(16, new Color32(255, 0, 0, 255)), 0);
        arr2d.SetPixels32(Fill(16, new Color32(0, 0, 255, 255)), 1);
        arr2d.Apply(false, false);
        AssetDatabase.CreateAsset(arr2d, "Assets/Resources/SerTex2DArray.asset");

        // 4. Serialized Texture3D (.asset)
        var tex3d = new Texture3D(4, 4, 2, TextureFormat.RGBA32, false)
        {
            name = "SerTex3D",
            filterMode = FilterMode.Bilinear,
        };
        tex3d.SetPixels32(Fill(32, new Color32(0, 255, 0, 255)));
        tex3d.Apply(false, false);
        AssetDatabase.CreateAsset(tex3d, "Assets/Resources/SerTex3D.asset");

        // 5. AnimationClip (.anim)
        var clip = new AnimationClip { name = "TestClip", frameRate = 30f };
        clip.SetCurve("", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 5f));
        AssetDatabase.CreateAsset(clip, "Assets/Resources/TestClip.anim");

        // 6. Shared-file asset (main SO + sub SO + sub Material)
        var mainSo = ScriptableObject.CreateInstance<UnloadSharedNode>();
        mainSo.name = "SharedMain";
        mainSo.label = "main";
        mainSo.value = 10;
        AssetDatabase.CreateAsset(mainSo, "Assets/Resources/SharedBundle.asset");

        var subSo = ScriptableObject.CreateInstance<UnloadSharedNode>();
        subSo.name = "SharedSub";
        subSo.label = "sub";
        subSo.value = 20;
        AssetDatabase.AddObjectToAsset(subSo, mainSo);

        var subMat = new Material(Shader.Find("Unlit/Color")) { name = "SharedSubMat", color = Color.red };
        AssetDatabase.AddObjectToAsset(subMat, mainSo);

        // 7. Standalone clean/dirty controls for UnloadUnusedAssets
        var cleanSo = ScriptableObject.CreateInstance<UnloadSharedNode>();
        cleanSo.name = "CleanUnusedSO";
        cleanSo.label = "clean";
        cleanSo.value = 77;
        AssetDatabase.CreateAsset(cleanSo, "Assets/Resources/CleanUnusedSO.asset");

        var cleanMat = new Material(Shader.Find("Unlit/Color")) { name = "CleanUnusedMat", color = Color.blue };
        AssetDatabase.CreateAsset(cleanMat, "Assets/Resources/CleanUnusedMat.mat");

        var dirtyMat = new Material(Shader.Find("Unlit/Color")) { name = "DirtyUnusedMat", color = Color.green };
        AssetDatabase.CreateAsset(dirtyMat, "Assets/Resources/DirtyUnusedMat.mat");

        // 8. Configure SpriteTex.png as Sprite Single readable
        AssetDatabase.ImportAsset("Assets/Resources/SpriteTex.png", ImportAssetOptions.ForceUpdate);
        var ti = AssetImporter.GetAtPath("Assets/Resources/SpriteTex.png") as TextureImporter;
        if (ti != null)
        {
            ti.textureType = TextureImporterType.Sprite;
            ti.spriteImportMode = SpriteImportMode.Single;
            ti.isReadable = true;
            ti.filterMode = FilterMode.Bilinear;
            ti.mipmapEnabled = false;
            ti.SaveAndReimport();
        }

        AssetDatabase.SaveAssets();
        AssetDatabase.Refresh();
        EditorApplication.Exit(0);
    }
}

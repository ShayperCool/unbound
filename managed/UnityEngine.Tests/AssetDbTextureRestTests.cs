#pragma warning disable CS0618
using System;
using System.Collections.Generic;
using System.IO;
using System.Threading;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.AssetImporters;
using UnityEditor.VFX;
using UnityEngine.UIElements;
using UnityEngine.VFX;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Unit tests for TextureImporter.spritesheet / textureFormat,
    /// AssetDatabase.GetAssetDependencyHash / GetAllLabels, EditorUtility.SaveBuildPanel /
    /// OpenWithDefaultApp, and AssetImporterEditor.DrawPreview / preview (measured against Unity
    /// 6000.0.71f1, tests/projects/assetdbtexturerest).</summary>
    [Collection("EditorState")]
    public sealed class AssetDbTextureRestTests : IDisposable
    {
        const string SheetGuid = "11111111111111111111111111111111";
        const string SheetPath = "Assets/Tex/Sheet.png";
        const string PlainGuid = "22222222222222222222222222222222";
        const string PlainPath = "Assets/Tex/Plain.png";
        const string FolderGuid = "33333333333333333333333333333333";
        const string FolderPath = "Assets/Deps";
        const string TextGuid = "44444444444444444444444444444444";
        const string TextPath = "Assets/Deps/Text.txt";
        const string IncGuid = "55555555555555555555555555555555";
        const string IncPath = "Assets/Deps/TestInc.cginc";
        const string ShaderGuid = "66666666666666666666666666666666";
        const string ShaderPath = "Assets/Deps/TestInc.shader";

        static string TextureMeta(string guid, bool withSprites) =>
            "fileFormatVersion: 2\n" +
            "guid: " + guid + "\n" +
            "TextureImporter:\n" +
            "  internalIDToNameTable: []\n" +
            "  externalObjects: {}\n" +
            "  serializedVersion: 13\n" +
            "  mipmaps:\n" +
            "    mipMapMode: 0\n" +
            "    enableMipMap: 0\n" +
            "    sRGBTexture: 1\n" +
            "    linearTexture: 0\n" +
            "    fadeOut: 0\n" +
            "    borderMipMap: 0\n" +
            "    mipMapsPreserveCoverage: 0\n" +
            "    alphaTestReferenceValue: 0.5\n" +
            "    mipMapFadeDistanceStart: 1\n" +
            "    mipMapFadeDistanceEnd: 3\n" +
            "  bumpmap:\n" +
            "    convertToNormalMap: 0\n" +
            "    externalNormalMap: 0\n" +
            "    heightScale: 0.25\n" +
            "    normalMapFilter: 0\n" +
            "    flipGreenChannel: 0\n" +
            "  isReadable: 0\n" +
            "  streamingMipmaps: 0\n" +
            "  streamingMipmapsPriority: 0\n" +
            "  vTOnly: 0\n" +
            "  ignoreMipmapLimit: 0\n" +
            "  grayScaleToAlpha: 0\n" +
            "  generateCubemap: 6\n" +
            "  cubemapConvolution: 0\n" +
            "  seamlessCubemap: 0\n" +
            "  textureFormat: 1\n" +
            "  maxTextureSize: 2048\n" +
            "  textureSettings:\n" +
            "    serializedVersion: 2\n" +
            "    filterMode: 1\n" +
            "    aniso: 1\n" +
            "    mipBias: 0\n" +
            "    wrapU: 1\n" +
            "    wrapV: 1\n" +
            "    wrapW: 1\n" +
            "  nPOTScale: 0\n" +
            "  lightmap: 0\n" +
            "  compressionQuality: 50\n" +
            "  spriteMode: " + (withSprites ? "2" : "0") + "\n" +
            "  spriteExtrude: 1\n" +
            "  spriteMeshType: 1\n" +
            "  alignment: 0\n" +
            "  spritePivot: {x: 0.5, y: 0.5}\n" +
            "  spritePixelsToUnits: 100\n" +
            "  spriteBorder: {x: 0, y: 0, z: 0, w: 0}\n" +
            "  spriteGenerateFallbackPhysicsShape: 1\n" +
            "  alphaUsage: 1\n" +
            "  alphaIsTransparency: 1\n" +
            "  spriteTessellationDetail: -1\n" +
            "  textureType: " + (withSprites ? "8" : "0") + "\n" +
            "  textureShape: 1\n" +
            "  singleChannelComponent: 0\n" +
            "  flipbookRows: 1\n" +
            "  flipbookColumns: 1\n" +
            "  maxTextureSizeSet: 0\n" +
            "  compressionQualitySet: 0\n" +
            "  textureFormatSet: 0\n" +
            "  ignorePngGamma: 0\n" +
            "  applyGammaDecoding: 0\n" +
            "  swizzle: 50462976\n" +
            "  cookieLightType: 0\n" +
            "  platformSettings:\n" +
            "  - serializedVersion: 4\n" +
            "    buildTarget: DefaultTexturePlatform\n" +
            "    maxTextureSize: 2048\n" +
            "    resizeAlgorithm: 0\n" +
            "    textureFormat: -1\n" +
            "    textureCompression: 1\n" +
            "    compressionQuality: 50\n" +
            "    crunchedCompression: 0\n" +
            "    allowsAlphaSplitting: 0\n" +
            "    overridden: 0\n" +
            "    ignorePlatformSupport: 0\n" +
            "    androidETC2FallbackOverride: 0\n" +
            "    forceMaximumCompressionQuality_BC6H_BC7: 0\n" +
            "  - serializedVersion: 4\n" +
            "    buildTarget: Standalone\n" +
            "    maxTextureSize: 2048\n" +
            "    resizeAlgorithm: 0\n" +
            "    textureFormat: -1\n" +
            "    textureCompression: 1\n" +
            "    compressionQuality: 50\n" +
            "    crunchedCompression: 0\n" +
            "    allowsAlphaSplitting: 0\n" +
            "    overridden: 0\n" +
            "    ignorePlatformSupport: 0\n" +
            "    androidETC2FallbackOverride: 0\n" +
            "    forceMaximumCompressionQuality_BC6H_BC7: 0\n" +
            "  spriteSheet:\n" +
            "    serializedVersion: 2\n" +
            (withSprites
                ? "    sprites:\n" +
                  "    - serializedVersion: 2\n" +
                  "      name: Sheet_a\n" +
                  "      rect:\n" +
                  "        serializedVersion: 2\n" +
                  "        x: 0\n" +
                  "        y: 0\n" +
                  "        width: 32\n" +
                  "        height: 32\n" +
                  "      alignment: 0\n" +
                  "      pivot: {x: 0.5, y: 0.5}\n" +
                  "      border: {x: 0, y: 0, z: 0, w: 0}\n" +
                  "      customData: \n" +
                  "      outline: []\n" +
                  "      physicsShape: []\n" +
                  "      tessellationDetail: 0\n" +
                  "      bones: []\n" +
                  "      spriteID: 0123456789abcdef0123456789abcdef\n" +
                  "      internalID: -566874324973520379\n" +
                  "      vertices: []\n" +
                  "      indices: \n" +
                  "      edges: []\n" +
                  "      weights: []\n" +
                  "    - serializedVersion: 2\n" +
                  "      name: Sheet_b\n" +
                  "      rect:\n" +
                  "        serializedVersion: 2\n" +
                  "        x: 32\n" +
                  "        y: 0\n" +
                  "        width: 32\n" +
                  "        height: 32\n" +
                  "      alignment: 9\n" +
                  "      pivot: {x: 0.25, y: 0.75}\n" +
                  "      border: {x: 1, y: 2, z: 3, w: 4}\n" +
                  "      customData: custom-b\n" +
                  "      outline: []\n" +
                  "      physicsShape: []\n" +
                  "      tessellationDetail: 0\n" +
                  "      bones: []\n" +
                  "      spriteID: fedcba9876543210fedcba9876543210\n" +
                  "      internalID: -510640322400115626\n" +
                  "      vertices: []\n" +
                  "      indices: \n" +
                  "      edges: []\n" +
                  "      weights: []\n"
                : "    sprites: []\n") +
            "    outline: []\n" +
            "    customData: \n" +
            "    physicsShape: []\n" +
            "    bones: []\n" +
            "    spriteID: \n" +
            "    internalID: 0\n" +
            "    vertices: []\n" +
            "    indices: \n" +
            "    edges: []\n" +
            "    weights: []\n" +
            "    secondaryTextures: []\n" +
            "    spriteCustomMetadata:\n" +
            "      entries: []\n" +
            (withSprites
                ? "    nameFileIdTable:\n" +
                  "      Sheet_a: -566874324973520379\n" +
                  "      Sheet_b: -510640322400115626\n" +
                  "      Table_only: -999888777666\n"
                : "    nameFileIdTable: {}\n") +
            "  mipmapLimitGroupName: \n" +
            "  pSDRemoveMatte: 0\n" +
            "  userData: \n" +
            "  assetBundleName: \n" +
            "  assetBundleVariant: \n";

        readonly string m_TempRoot;
        readonly string m_PrevProject;
        readonly IDisposable m_Listing;
        readonly List<Object> m_Objects = new List<Object>();

        public AssetDbTextureRestTests()
        {
            m_TempRoot = Path.Combine(Path.GetTempPath(), "unbound-assetdbtexturerest-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(Path.Combine(m_TempRoot, "Assets", "Tex"));
            Directory.CreateDirectory(Path.Combine(m_TempRoot, "Assets", "Deps"));
            Directory.CreateDirectory(Path.Combine(m_TempRoot, "ProjectSettings"));
            File.WriteAllBytes(Path.Combine(m_TempRoot, SheetPath), new byte[] { 0x89, 0x50, 0x4E, 0x47 });
            File.WriteAllText(Path.Combine(m_TempRoot, SheetPath + ".meta"), TextureMeta(SheetGuid, withSprites: true));
            File.WriteAllBytes(Path.Combine(m_TempRoot, PlainPath), new byte[] { 0x89, 0x50, 0x4E, 0x47, 0x01 });
            File.WriteAllText(Path.Combine(m_TempRoot, PlainPath + ".meta"), TextureMeta(PlainGuid, withSprites: false));
            File.WriteAllText(Path.Combine(m_TempRoot, FolderPath + ".meta"), "fileFormatVersion: 2\nguid: " + FolderGuid + "\nfolderAsset: yes\nDefaultImporter:\n  userData: \n");
            File.WriteAllText(Path.Combine(m_TempRoot, TextPath), "hello world");
            File.WriteAllText(Path.Combine(m_TempRoot, TextPath + ".meta"), "fileFormatVersion: 2\nguid: " + TextGuid + "\nTextScriptImporter:\n  userData: \n");
            File.WriteAllText(Path.Combine(m_TempRoot, IncPath), "fixed4 HelperColor() { return fixed4(1,0,0,1); }\n");
            File.WriteAllText(Path.Combine(m_TempRoot, IncPath + ".meta"), "fileFormatVersion: 2\nguid: " + IncGuid + "\nDefaultImporter:\n  userData: \n");
            File.WriteAllText(Path.Combine(m_TempRoot, ShaderPath), "Shader \"Unbound/TestInc\" { SubShader { Pass { CGPROGRAM\n#include \"TestInc.cginc\"\nENDCG } } }\n");
            File.WriteAllText(Path.Combine(m_TempRoot, ShaderPath + ".meta"), "fileFormatVersion: 2\nguid: " + ShaderGuid + "\nShaderImporter:\n  userData: \n");
            File.WriteAllText(Path.Combine(m_TempRoot, "ProjectSettings", "TagManager.asset"), "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!78 &1\nTagManager:\n  serializedVersion: 2\n  tags: []\n");

            m_PrevProject = ProjectInfo.ProjectPath;
            ProjectInfo.ProjectPath = m_TempRoot;
            SettingsAssets.Reset();
            AssetDatabase.SetRootsForTests(("Assets", true));
            AssetImporter.Evict(SheetPath);
            AssetImporter.Evict(PlainPath);
            m_Listing = AssetDatabase.ListForTests("[" +
                "{\"guid\":\"" + SheetGuid + "\",\"path\":\"" + SheetPath + "\",\"kind\":\"texture\",\"importer\":\"TextureImporter\",\"labels\":[\"Alpha\",\"Beta\"]}," +
                "{\"guid\":\"" + PlainGuid + "\",\"path\":\"" + PlainPath + "\",\"kind\":\"texture\",\"importer\":\"TextureImporter\",\"labels\":[\"Beta\",\"Gamma\"]}," +
                "{\"guid\":\"" + FolderGuid + "\",\"path\":\"" + FolderPath + "\",\"kind\":\"folder\",\"importer\":\"DefaultImporter\",\"labels\":[]}," +
                "{\"guid\":\"" + TextGuid + "\",\"path\":\"" + TextPath + "\",\"kind\":\"text\",\"importer\":\"TextScriptImporter\",\"labels\":[\"Alpha\",\"beta\"]}," +
                "{\"guid\":\"" + IncGuid + "\",\"path\":\"" + IncPath + "\",\"kind\":\"text\",\"importer\":\"DefaultImporter\",\"labels\":[]}," +
                "{\"guid\":\"" + ShaderGuid + "\",\"path\":\"" + ShaderPath + "\",\"kind\":\"shader\",\"importer\":\"ShaderImporter\",\"labels\":[]}" +
                "]");
        }

        public void Dispose()
        {
            foreach (var obj in m_Objects)
                if (obj != null) Object.DestroyImmediate(obj, true);
            AssetImporter.Evict(SheetPath);
            AssetImporter.Evict(PlainPath);
            m_Listing.Dispose();
            SettingsAssets.Reset();
            AssetDatabase.SetRootsForTests(null);
            ProjectInfo.ProjectPath = m_PrevProject;
            try { Directory.Delete(m_TempRoot, true); } catch { }
        }

        TextureImporter LoadTextureImporter(string path, string guid)
        {
            string metaText = File.ReadAllText(Path.Combine(m_TempRoot, path + ".meta"));
            var body = UnityYamlText.ParseTopLevel(metaText).Get("TextureImporter").ToNode();
            var imp = (TextureImporter)AssetImporter.FromMeta(path, guid, "TextureImporter", body);
            m_Objects.Add(imp);
            return imp;
        }

        string RewriteTextureMeta(TextureImporter imp, string path)
        {
            string metaPath = Path.Combine(m_TempRoot, path + ".meta");
            string text = File.ReadAllText(metaPath);
            var unwritten = new List<string>();
            string written = ImporterMeta.Rewritten(text, "TextureImporter", imp.WrittenSettings(), imp.SavedSettings(), (imp.userData ?? "", imp.assetBundleName ?? "", imp.assetBundleVariant ?? ""), "", unwritten);
            Assert.Empty(unwritten);
            if (written != null) File.WriteAllText(metaPath, written);
            return written;
        }

        [Fact]
        public void TextureImporterSpritesheetReadsWritesPersistsAndSyncsSerializedObject()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            var plain = LoadTextureImporter(PlainPath, PlainGuid);
            Assert.Empty(plain.spritesheet);

            var sheet = LoadTextureImporter(SheetPath, SheetGuid);
            var initial = sheet.spritesheet;
            Assert.Equal(2, initial.Length);
            Assert.Equal("Sheet_a", initial[0].name);
            Assert.Equal(new Rect(0, 0, 32, 32), initial[0].rect);
            Assert.Equal(0, initial[0].alignment);
            Assert.Equal(new Vector2(0.5f, 0.5f), initial[0].pivot);
            Assert.Equal(Vector4.zero, initial[0].border);
            Assert.Equal("", initial[0].customData);

            Assert.Equal("Sheet_b", initial[1].name);
            Assert.Equal(new Rect(32, 0, 32, 32), initial[1].rect);
            Assert.Equal(9, initial[1].alignment);
            Assert.Equal(new Vector2(0.25f, 0.75f), initial[1].pivot);
            Assert.Equal(new Vector4(1, 2, 3, 4), initial[1].border);
            Assert.Equal("custom-b", initial[1].customData);

            // Copy isolation
            initial[0].name = "MutatedCopy";
            Assert.Equal("Sheet_a", sheet.spritesheet[0].name);

            // Unchanged spritesheet writes nothing
            Assert.Null(RewriteTextureMeta(sheet, SheetPath));

            // SerializedObject edit is visible via spritesheet getter
            var so = new SerializedObject(sheet);
            so.FindProperty("m_SpriteSheet.m_Sprites.Array.data[1].m_Name").stringValue = "Sheet_renamed";
            so.ApplyModifiedPropertiesWithoutUndo();
            Assert.Equal(new[] { "Sheet_a", "Sheet_renamed" }, Array.ConvertAll(sheet.spritesheet, s => s.name));

            // Setter updates spritesheet, preserves internalID by name (and nameFileIdTable), and avoids duplicate IDs
            sheet.spritesheet = new[]
            {
                new SpriteMetaData
                {
                    name = "Sheet_a",
                    rect = new Rect(0, 0, 16, 16),
                    alignment = 9,
                    pivot = new Vector2(0.25f, 0.75f),
                    border = new Vector4(1, 2, 3, 4),
                    customData = "meta-a",
                },
                new SpriteMetaData
                {
                    name = "Table_only",
                    rect = new Rect(16, 0, 16, 16),
                    alignment = 0,
                    pivot = new Vector2(0.5f, 0.5f),
                    border = Vector4.zero,
                    customData = "",
                },
                new SpriteMetaData
                {
                    name = "Table_only",
                    rect = new Rect(32, 0, 16, 16),
                    alignment = 0,
                    pivot = new Vector2(0.5f, 0.5f),
                    border = Vector4.zero,
                    customData = "",
                },
            };

            // SerializedObject sees setter changes
            var so2 = new SerializedObject(sheet);
            Assert.Equal(3, so2.FindProperty("m_SpriteSheet.m_Sprites").arraySize);
            Assert.Equal("Sheet_a", so2.FindProperty("m_SpriteSheet.m_Sprites.Array.data[0].m_Name").stringValue);
            Assert.Equal(9, so2.FindProperty("m_SpriteSheet.m_Sprites.Array.data[0].m_Alignment").intValue);

            // Persist to .meta and verify flow vectors + preserved internalIDs + non-duplicated table ID + tessellationDetail -1 + spriteID + nameFileIdTable
            Assert.NotNull(RewriteTextureMeta(sheet, SheetPath));
            string metaText = File.ReadAllText(Path.Combine(m_TempRoot, SheetPath + ".meta"));
            Assert.Contains("internalID: -566874324973520379", metaText);
            Assert.Contains("internalID: -999888777666", metaText);
            Assert.DoesNotContain("internalID: 0\n      vertices:", metaText);
            Assert.Contains("tessellationDetail: -1", metaText);
            Assert.Contains("pivot: {x: 0.25, y: 0.75}", metaText);
            Assert.Contains("border: {x: 1, y: 2, z: 3, w: 4}", metaText);
            // Verify the two Table_only slices got distinct non-zero internalIDs
            var parsedSprites = UnityYamlText.ParseTopLevel(metaText).Get("TextureImporter").Get("spriteSheet").Get("sprites").Items;
            Assert.Equal("-566874324973520379", parsedSprites[0].Get("internalID").Text);
            Assert.Equal("-999888777666", parsedSprites[1].Get("internalID").Text);
            Assert.NotEqual("0", parsedSprites[2].Get("internalID").Text);
            Assert.NotEqual(parsedSprites[1].Get("internalID").Text, parsedSprites[2].Get("internalID").Text);
            Assert.NotEmpty(parsedSprites[1].Get("spriteID").Text);
            Assert.NotEmpty(parsedSprites[2].Get("spriteID").Text);

            // Reload from disk and verify round-trip
            var reloaded = LoadTextureImporter(SheetPath, SheetGuid);
            var afterReload = reloaded.spritesheet;
            Assert.Equal(3, afterReload.Length);
            Assert.Equal("Sheet_a", afterReload[0].name);
            Assert.Equal(new Rect(0, 0, 16, 16), afterReload[0].rect);
            Assert.Equal("meta-a", afterReload[0].customData);
            Assert.Equal("Table_only", afterReload[1].name);

            // Empty and null clear without throwing
            reloaded.spritesheet = Array.Empty<SpriteMetaData>();
            Assert.Empty(reloaded.spritesheet);
            reloaded.spritesheet = null;
            Assert.Empty(reloaded.spritesheet);
            Assert.NotNull(RewriteTextureMeta(reloaded, SheetPath));
            Assert.Contains("sprites: []", File.ReadAllText(Path.Combine(m_TempRoot, SheetPath + ".meta")));

            // Uninitialized TextureImporter throws NRE
            var bare = new TextureImporter();
            m_Objects.Add(bare);
            Assert.Throws<NullReferenceException>(() => _ = bare.spritesheet);
            Assert.Throws<NullReferenceException>(() => bare.spritesheet = Array.Empty<SpriteMetaData>());
        }

        [Fact]
        public void UntouchedSpriteSheetWithNullScalarsFlowVectorsAndQuotedWeightsIsNotRewritten()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            // Simulate a sprite sheet .meta containing flow outline/vertices/bones + single-quoted weight keys
            string richMeta = TextureMeta(SheetGuid, withSprites: false).Replace(
                "    sprites: []\n",
                "    sprites:\n" +
                "    - serializedVersion: 2\n" +
                "      name: Rich_a\n" +
                "      rect:\n" +
                "        serializedVersion: 2\n" +
                "        x: 0\n" +
                "        y: 0\n" +
                "        width: 32\n" +
                "        height: 32\n" +
                "      alignment: 0\n" +
                "      pivot: {x: 0.5, y: 0.5}\n" +
                "      border: {x: 0, y: 0, z: 0, w: 0}\n" +
                "      customData: \n" +
                "      outline:\n" +
                "      -\n" +
                "        - {x: -16, y: -16}\n" +
                "        - {x: 16, y: 16}\n" +
                "      physicsShape: []\n" +
                "      tessellationDetail: 0\n" +
                "      bones:\n" +
                "      - name: root\n" +
                "        position: {x: 1, y: 2, z: 0}\n" +
                "        rotation: {x: 0, y: 0, z: 0, w: 1}\n" +
                "        length: 5\n" +
                "        parentId: -1\n" +
                "        guid: abcdef0123456789abcdef0123456789\n" +
                "        color:\n" +
                "          serializedVersion: 2\n" +
                "          rgba: 4294967295\n" +
                "      spriteID: \n" +
                "      internalID: -566874324973520379\n" +
                "      vertices:\n" +
                "      - {x: 0, y: 0}\n" +
                "      indices: \n" +
                "      edges: []\n" +
                "      weights:\n" +
                "      - 'weight[0]': 1\n" +
                "        'weight[1]': 0\n" +
                "        'boneIndex[0]': 0\n" +
                "        'boneIndex[1]': 0\n");
            File.WriteAllText(Path.Combine(m_TempRoot, SheetPath + ".meta"), richMeta);

            // Decode as Native.LoadDocuments does: empty YAML scalars become YKind.Null
            static YNode EmptyScalarsToNull(YNode n)
            {
                if (n.Kind == YKind.Scalar && string.IsNullOrEmpty(n.Scalar)) return YNode.Null;
                if (n.Kind == YKind.Seq)
                {
                    var items = new YNode[n.Items.Length];
                    for (int i = 0; i < items.Length; i++) items[i] = EmptyScalarsToNull(n.Items[i]);
                    return new YNode { Kind = YKind.Seq, Items = items };
                }
                if (n.Kind == YKind.Map)
                {
                    var vals = new YNode[n.Values.Length];
                    for (int i = 0; i < vals.Length; i++) vals[i] = EmptyScalarsToNull(n.Values[i]);
                    return new YNode { Kind = YKind.Map, Keys = (string[])n.Keys.Clone(), Values = vals };
                }
                return n;
            }

            var body = EmptyScalarsToNull(UnityYamlText.ParseTopLevel(richMeta).Get("TextureImporter").ToNode());
            var imp = (TextureImporter)AssetImporter.FromMeta(SheetPath, SheetGuid, "TextureImporter", body);
            m_Objects.Add(imp);

            // Untouched importer MUST NOT rewrite the .meta
            Assert.Null(RewriteTextureMeta(imp, SheetPath));

            // Editing a sprite's border preserves flow outline/vertices/bones and single-quoted weight keys
            var arr = imp.spritesheet;
            arr[0].border = new Vector4(1, 2, 3, 4);
            imp.spritesheet = arr;
            string written = RewriteTextureMeta(imp, SheetPath);
            Assert.NotNull(written);
            Assert.Contains("border: {x: 1, y: 2, z: 3, w: 4}", written);
            Assert.Contains("- {x: -16, y: -16}", written);
            Assert.Contains("- {x: 0, y: 0}", written);
            Assert.Contains("- 'weight[0]': 1", written);
            Assert.Contains("  'boneIndex[0]': 0", written);

            // Renaming a sprite with bones keeps bones[0].color as a block map (not flow {serializedVersion: 2, ...})
            var boneSprites = MetaSettings.Find(imp.m_Settings, "spriteSheet.sprites");
            var renamedEntry = MetaSettings.Clone(boneSprites.Items[0]);
            MetaSettings.Set(renamedEntry, "name", "Rich_renamed");
            MetaSettings.SetNode(imp.m_Settings, "spriteSheet.sprites", new YNode { Kind = YKind.Seq, Items = new[] { renamedEntry } });
            string renamedWritten = RewriteTextureMeta(imp, SheetPath);
            Assert.NotNull(renamedWritten);
            Assert.Contains("color:\n          serializedVersion: 2\n          rgba: 4294967295", renamedWritten);
            Assert.DoesNotContain("color: {serializedVersion:", renamedWritten);
        }

        [Fact]
        public void SpriteNamesWithDotsBracketsAndYamlIndicatorsSerializeCleanlyInNameFileIdTable()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            var sheet = LoadTextureImporter(SheetPath, SheetGuid);
            var specialNames = new[] { "ui.button_0", "[UI].icon", "btn", "btn.hover", "- hero", "*star", "line1\nline2" };
            var slices = new SpriteMetaData[specialNames.Length];
            for (int i = 0; i < specialNames.Length; i++)
            {
                slices[i] = new SpriteMetaData
                {
                    name = specialNames[i],
                    rect = new Rect(i * 4, 0, 4, 4),
                    alignment = 0,
                    pivot = new Vector2(0.5f, 0.5f),
                    border = Vector4.zero,
                    customData = "",
                };
            }

            sheet.spritesheet = slices;
            string written = RewriteTextureMeta(sheet, SheetPath);
            Assert.NotNull(written);
            Assert.Contains("'- hero':", written);
            Assert.Contains("'*star':", written);
            Assert.Contains("\"line1\\nline2\":", written);

            // Re-parse the written .meta and confirm nameFileIdTable stays a flat YKind.Map with every literal key
            var parsedTable = UnityYamlText.ParseTopLevel(written).Get("TextureImporter").Get("spriteSheet").Get("nameFileIdTable");
            Assert.Equal(YKind.Map, parsedTable.Kind);
            var tableNode = parsedTable.ToNode();
            foreach (var name in specialNames)
            {
                var entry = tableNode.Get(name);
                Assert.NotNull(entry);
                Assert.Equal(YKind.Scalar, entry.Kind);
                Assert.NotEqual("0", entry.Scalar);
            }

            // Re-loading from disk and writing unchanged spritesheet is a no-op (double-quoted key matches FindRawKey)
            var reloaded = LoadTextureImporter(SheetPath, SheetGuid);
            Assert.Null(RewriteTextureMeta(reloaded, SheetPath));
        }

        [Fact]
        public void TextureImporterTextureFormatFollowsMeasuredMapping()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            var plain = LoadTextureImporter(PlainPath, PlainGuid);
            Assert.Equal((TextureImporterFormat)0, plain.textureFormat);
            Assert.Equal(TextureImporterCompression.Compressed, plain.textureCompression);
            Assert.False(plain.crunchedCompression);

            // Changing textureCompression / crunchedCompression does not change textureFormat
            plain.textureCompression = TextureImporterCompression.Uncompressed;
            Assert.Equal((TextureImporterFormat)0, plain.textureFormat);
            plain.crunchedCompression = true;
            Assert.Equal((TextureImporterFormat)0, plain.textureFormat);
            plain.crunchedCompression = false;

            // Crunched formats set Compressed + crunchedCompression=true
            foreach (var crunched in new[]
            {
                (TextureImporterFormat)(-5),
                TextureImporterFormat.DXT1Crunched,
                TextureImporterFormat.DXT5Crunched,
                TextureImporterFormat.ETC_RGB4Crunched,
                TextureImporterFormat.ETC2_RGBA8Crunched,
            })
            {
                plain.textureCompression = TextureImporterCompression.CompressedLQ;
                plain.crunchedCompression = false;
                plain.textureFormat = crunched;
                Assert.Equal(crunched, plain.textureFormat);
                Assert.Equal(TextureImporterCompression.Compressed, plain.textureCompression);
                Assert.True(plain.crunchedCompression);
            }

            // HQ formats set CompressedHQ and preserve crunchedCompression
            foreach (var hq in new[] { (TextureImporterFormat)(-2), TextureImporterFormat.BC7 })
            {
                plain.textureCompression = TextureImporterCompression.CompressedLQ;
                plain.crunchedCompression = false;
                plain.textureFormat = hq;
                Assert.Equal(hq, plain.textureFormat);
                Assert.Equal(TextureImporterCompression.CompressedHQ, plain.textureCompression);
                Assert.False(plain.crunchedCompression);
            }

            // Standard compressed formats set Compressed and preserve crunchedCompression
            plain.textureCompression = TextureImporterCompression.Uncompressed;
            plain.crunchedCompression = true;
            plain.textureFormat = TextureImporterFormat.Automatic;
            Assert.Equal(TextureImporterFormat.Automatic, plain.textureFormat);
            Assert.Equal(TextureImporterCompression.Compressed, plain.textureCompression);
            Assert.True(plain.crunchedCompression);

            foreach (var comp in new[]
            {
                (TextureImporterFormat)(-7),
                TextureImporterFormat.DXT1,
                TextureImporterFormat.DXT5,
                TextureImporterFormat.BC4,
                TextureImporterFormat.BC5,
                TextureImporterFormat.BC6H,
                TextureImporterFormat.ETC_RGB4,
                TextureImporterFormat.ETC2_RGBA8,
                TextureImporterFormat.ASTC_4x4,
                TextureImporterFormat.ASTC_HDR_4x4,
                TextureImporterFormat.PVRTC_RGBA4,
                (TextureImporterFormat)(-48),
                (TextureImporterFormat)(-60),
            })
            {
                plain.textureCompression = TextureImporterCompression.CompressedLQ;
                plain.crunchedCompression = false;
                plain.textureFormat = comp;
                Assert.Equal(comp, plain.textureFormat);
                Assert.Equal(TextureImporterCompression.Compressed, plain.textureCompression);
                Assert.False(plain.crunchedCompression);
            }

            // Uncompressed formats leave textureCompression and crunchedCompression unchanged
            foreach (var uncomp in new[]
            {
                (TextureImporterFormat)(-3),
                (TextureImporterFormat)(-6),
                TextureImporterFormat.RGBA32,
                TextureImporterFormat.RGB24,
                TextureImporterFormat.Alpha8,
                TextureImporterFormat.RGBAFloat,
                TextureImporterFormat.R8,
            })
            {
                plain.textureCompression = TextureImporterCompression.CompressedLQ;
                plain.crunchedCompression = true;
                plain.textureFormat = uncomp;
                Assert.Equal(uncomp, plain.textureFormat);
                Assert.Equal(TextureImporterCompression.CompressedLQ, plain.textureCompression);
                Assert.True(plain.crunchedCompression);
            }

            // Persists default platform compression in .meta, never writes legacy textureFormat/textureFormatSet
            plain.textureFormat = TextureImporterFormat.RGBA32;
            Assert.NotNull(RewriteTextureMeta(plain, PlainPath));
            string savedMeta = File.ReadAllText(Path.Combine(m_TempRoot, PlainPath + ".meta"));
            Assert.Contains("  textureFormat: 1\n", savedMeta);
            Assert.Contains("  textureFormatSet: 0\n", savedMeta);
            // In-memory value survives write on cached instance, resets to 0 on fresh load
            Assert.Equal(TextureImporterFormat.RGBA32, plain.textureFormat);
            var fresh = LoadTextureImporter(PlainPath, PlainGuid);
            Assert.Equal((TextureImporterFormat)0, fresh.textureFormat);

            // Uninitialized TextureImporter throws NRE
            var bare = new TextureImporter();
            m_Objects.Add(bare);
            Assert.Throws<NullReferenceException>(() => _ = bare.textureFormat);
            Assert.Throws<NullReferenceException>(() => bare.textureFormat = TextureImporterFormat.RGBA32);
        }

        [Fact]
        public void AssetDatabaseGetAssetDependencyHashAndGetAllLabelsMatchMeasuredBehaviour()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            // Invalid paths and GUIDs -> default invalid Hash128
            Assert.False(AssetDatabase.GetAssetDependencyHash("").isValid);
            Assert.False(AssetDatabase.GetAssetDependencyHash((string)null).isValid);
            Assert.False(AssetDatabase.GetAssetDependencyHash("Assets/NoSuch.txt").isValid);
            Assert.False(AssetDatabase.GetAssetDependencyHash(default(GUID)).isValid);
            Assert.False(AssetDatabase.GetAssetDependencyHash(new GUID("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")).isValid);

            // Valid files and folders: deterministic, distinct, path == GUID
            var folderHash = AssetDatabase.GetAssetDependencyHash(FolderPath);
            var textHash1 = AssetDatabase.GetAssetDependencyHash(TextPath);
            var textHashGuid = AssetDatabase.GetAssetDependencyHash(new GUID(TextGuid));
            var plainHash = AssetDatabase.GetAssetDependencyHash(PlainPath);
            Assert.True(folderHash.isValid);
            Assert.True(textHash1.isValid);
            Assert.Equal(textHash1, textHashGuid);
            Assert.Equal(textHash1, AssetDatabase.GetAssetDependencyHash(TextPath));
            Assert.NotEqual(textHash1, folderHash);
            Assert.NotEqual(textHash1, plainHash);

            // Content edit does not change hash before import/refresh; ApplyRefresh (Relist <= 64) and ReimportChanged invalidate cleanly
            string diskText = Path.Combine(m_TempRoot, TextPath);
            File.WriteAllText(diskText, "hello modified");
            Assert.Equal(textHash1, AssetDatabase.GetAssetDependencyHash(TextPath));
            AssetDatabase.ApplyRefresh("{\"assets\":[{\"path\":\"" + TextPath + "\",\"guid\":\"" + TextGuid + "\",\"kind\":\"text\",\"importer\":\"TextScriptImporter\",\"labels\":[\"Alpha\",\"beta\"]}]}");
            var textHashEdited = AssetDatabase.GetAssetDependencyHash(TextPath);
            Assert.True(textHashEdited.isValid);
            Assert.NotEqual(textHash1, textHashEdited);

            // Move via Relist (same GUID, new path) invalidates cached hash for old path
            string movedPath = "Assets/Deps/TextMoved.txt";
            File.Move(diskText, Path.Combine(m_TempRoot, movedPath));
            File.Move(Path.Combine(m_TempRoot, TextPath + ".meta"), Path.Combine(m_TempRoot, movedPath + ".meta"));
            AssetDatabase.ApplyRefresh("{\"assets\":[{\"path\":\"" + movedPath + "\",\"guid\":\"" + TextGuid + "\",\"kind\":\"text\",\"importer\":\"TextScriptImporter\",\"labels\":[\"Alpha\",\"beta\"]}]}");
            var movedHash = AssetDatabase.GetAssetDependencyHash(movedPath);
            Assert.True(movedHash.isValid);
            Assert.NotEqual(textHashEdited, movedHash);
            // Move back and restore original content via ReimportChanged
            File.Move(Path.Combine(m_TempRoot, movedPath), diskText);
            File.Move(Path.Combine(m_TempRoot, movedPath + ".meta"), Path.Combine(m_TempRoot, TextPath + ".meta"));
            File.WriteAllText(diskText, "hello world");
            AssetDatabase.ApplyRefresh("{\"assets\":[{\"path\":\"" + TextPath + "\",\"guid\":\"" + TextGuid + "\",\"kind\":\"text\",\"importer\":\"TextScriptImporter\",\"labels\":[\"Alpha\",\"beta\"]}]}");
            Assert.Equal(textHash1, AssetDatabase.GetAssetDependencyHash(TextPath));

            // StartAssetEditing defers ImportAsset invalidation until StopAssetEditing
            ProjectImports.Wrote(diskText);
            File.WriteAllText(diskText, "hello batched");
            AssetDatabase.StartAssetEditing();
            try
            {
                AssetDatabase.ImportAsset(TextPath);
                Assert.Equal(textHash1, AssetDatabase.GetAssetDependencyHash(TextPath));
            }
            finally
            {
                AssetDatabase.StopAssetEditing();
            }
            Assert.NotEqual(textHash1, AssetDatabase.GetAssetDependencyHash(TextPath));
            File.WriteAllText(diskText, "hello world");
            AssetDatabase.ReimportChanged(new[] { TextPath });
            Assert.Equal(textHash1, AssetDatabase.GetAssetDependencyHash(TextPath));

            // Meta edit changes hash after ReimportChanged
            string diskMeta = Path.Combine(m_TempRoot, TextPath + ".meta");
            File.WriteAllText(diskMeta, "fileFormatVersion: 2\nguid: " + TextGuid + "\nTextScriptImporter:\n  userData: changed\n");
            AssetDatabase.ReimportChanged(new[] { TextPath });
            Assert.NotEqual(textHash1, AssetDatabase.GetAssetDependencyHash(TextPath));

            // ProjectSettings asset (by path and by GUID)
            var tagPathHash = AssetDatabase.GetAssetDependencyHash("ProjectSettings/TagManager.asset");
            var tagGuidHash = AssetDatabase.GetAssetDependencyHash(AssetDatabase.GUIDFromAssetPath("ProjectSettings/TagManager.asset"));
            Assert.True(tagPathHash.isValid);
            Assert.Equal(tagPathHash, tagGuidHash);

            // Shader + .cginc #include dependency invalidated via SaveAssetIfDirty(GUID) and ApplyRefresh(Removed)
            var shaderHash1 = AssetDatabase.GetAssetDependencyHash(ShaderPath);
            Assert.True(shaderHash1.isValid);
            File.WriteAllText(Path.Combine(m_TempRoot, IncPath), "fixed4 HelperColor() { return fixed4(0,1,0,1); }\n");
            AssetDatabase.SaveAssetIfDirty(new GUID(IncGuid));
            var shaderHash2 = AssetDatabase.GetAssetDependencyHash(ShaderPath);
            Assert.NotEqual(shaderHash1, shaderHash2);

            File.Delete(Path.Combine(m_TempRoot, IncPath));
            AssetDatabase.ApplyRefresh("{\"assets\":[{\"path\":\"" + IncPath + "\",\"removed\":\"" + IncGuid + "\"}]}");
            var shaderHash3 = AssetDatabase.GetAssetDependencyHash(ShaderPath);
            Assert.NotEqual(shaderHash2, shaderHash3);

            // Target platform affects TextureImporter hash, not TextScriptImporter hash
            BuildTarget prevTarget = EditorUserBuildSettingsInfo.ActiveBuildTarget;
            try
            {
                EditorUserBuildSettingsInfo.ActiveBuildTarget = BuildTarget.StandaloneLinux64;
                var texStd = AssetDatabase.GetAssetDependencyHash(PlainPath);
                var txtStd = AssetDatabase.GetAssetDependencyHash(TextPath);
                EditorUserBuildSettingsInfo.ActiveBuildTarget = BuildTarget.Android;
                var texAnd = AssetDatabase.GetAssetDependencyHash(PlainPath);
                var txtAnd = AssetDatabase.GetAssetDependencyHash(TextPath);
                Assert.NotEqual(texStd, texAnd);
                Assert.Equal(txtStd, txtAnd);
            }
            finally
            {
                EditorUserBuildSettingsInfo.ActiveBuildTarget = prevTarget;
            }

            // GetAllLabels: case-sensitive counts, zero-count labels omitted
            var labels = AssetDatabase.GetAllLabels();
            Assert.Equal(4, labels.Count);
            Assert.Equal(2f, labels["Alpha"]);
            Assert.Equal(2f, labels["Beta"]);
            Assert.Equal(1f, labels["Gamma"]);
            Assert.Equal(1f, labels["beta"]);
        }

        [Fact]
        public void VisualEffectImportDefersDependencyHashInvalidationDuringAssetEditing()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            const string vfxGuid = "77777777777777777777777777777777";
            const string vfxPath = "Assets/Deps/TestGraph.vfx";
            string diskVfx = Path.Combine(m_TempRoot, vfxPath);
            File.WriteAllText(diskVfx, "%YAML 1.1\n# v1\n");
            File.WriteAllText(diskVfx + ".meta", "fileFormatVersion: 2\nguid: " + vfxGuid + "\nVisualEffectImporter:\n  userData: \n");
            AssetDatabase.ApplyRefresh("{\"assets\":[{\"path\":\"" + vfxPath + "\",\"guid\":\"" + vfxGuid + "\",\"kind\":\"vfx\",\"importer\":\"VisualEffectImporter\"}]}");

            var vfxAsset = VisualEffectAsset.Create();
            var vfxRes = new VisualEffectResource { m_Object = vfxAsset, m_AssetGuid = vfxGuid };
            m_Objects.Add(vfxAsset);
            m_Objects.Add(vfxRes);
            try
            {
                var file = AssetDatabaseRuntime.Adopt(vfxGuid, vfxPath, vfxAsset, VisualEffectImports.AssetFileId);
                AssetDatabaseRuntime.AddObject(file, vfxRes, 11400000L);

                var hash1 = AssetDatabase.GetAssetDependencyHash(vfxPath);
                Assert.True(hash1.isValid);

                // Edit source on disk so a real reimport produces a different dependency hash
                File.WriteAllText(diskVfx, "%YAML 1.1\n# v2\n");
                ProjectImports.Wrote(vfxPath);

                // Inside NoReimport scope, ImportAsset does not reimport or invalidate the cached dependency hash
                using (VisualEffectImports.NoReimport())
                {
                    AssetDatabase.ImportAsset(vfxPath);
                    Assert.Equal(hash1, AssetDatabase.GetAssetDependencyHash(vfxPath));
                }

                // Inside StartAssetEditing, VisualEffectImports.Reimport defers until StopAssetEditing (ReimportPending)
                AssetDatabase.StartAssetEditing();
                try
                {
                    AssetDatabase.ImportAsset(vfxPath);
                    Assert.Equal(hash1, AssetDatabase.GetAssetDependencyHash(vfxPath));
                }
                finally
                {
                    AssetDatabase.StopAssetEditing();
                }

                var hash2 = AssetDatabase.GetAssetDependencyHash(vfxPath);
                Assert.True(hash2.isValid);
                Assert.NotEqual(hash1, hash2);
            }
            finally
            {
                AssetDatabaseRuntime.Invalidate(vfxGuid);
            }
        }

        [Fact]
        public void EditorUtilitySaveBuildPanelAndOpenWithDefaultAppMatchMeasuredBehaviour()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            var logs = new List<string>();
            Application.LogCallback onLog = (c, _, t) => logs.Add(t + ":" + c);
            Application.logMessageReceived += onLog;

            string openerLog = Path.Combine(m_TempRoot, "opened.txt");
            string openerScript = Path.Combine(m_TempRoot, "opener.sh");
            File.WriteAllText(openerScript, "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '" + openerLog + "'\n");
            if (!OperatingSystem.IsWindows())
                File.SetUnixFileMode(openerScript, UnixFileMode.UserRead | UnixFileMode.UserWrite | UnixFileMode.UserExecute);
            string prevOpener = Environment.GetEnvironmentVariable("UNBOUND_OPEN_URL");
            Environment.SetEnvironmentVariable("UNBOUND_OPEN_URL", openerScript);
            try
            {
                bool updateExisting = true;
                string ret = EditorUtility.SaveBuildPanel(BuildTarget.StandaloneLinux64, "Build Title", "", "out", "", out updateExisting);
                Assert.Equal("", ret);
                Assert.False(updateExisting);
                Assert.Single(logs);
                Assert.Equal("Assert:Cancelling FileDialog: Build Title\nThis should not be called in batch mode.", logs[0]);

                logs.Clear();
                EditorUtility.OpenWithDefaultApp("");
                EditorUtility.OpenWithDefaultApp(null);
                EditorUtility.OpenWithDefaultApp("Assets/DoesNotExist.txt");
                Assert.Empty(logs);
                Assert.False(File.Exists(openerLog));

                // Existing relative path invokes desktop opener with resolved path
                EditorUtility.OpenWithDefaultApp(TextPath);
                string expected = Path.Combine(m_TempRoot, TextPath);
                for (int i = 0; i < 40 && !File.Exists(openerLog); i++) Thread.Sleep(25);
                Assert.True(File.Exists(openerLog));
                Assert.Equal(expected, File.ReadAllText(openerLog).Trim());
            }
            finally
            {
                Environment.SetEnvironmentVariable("UNBOUND_OPEN_URL", prevOpener);
                Application.logMessageReceived -= onLog;
            }
        }

        sealed class RecordingAssetEditor : Editor
        {
            public readonly List<string> Calls = new List<string>();
            public override void OnPreviewGUI(Rect r, GUIStyle background) =>
                Calls.Add($"AssetEditor.OnPreviewGUI({r.x},{r.y},{r.width},{r.height}|{target?.name})");
        }

        sealed class ExtraDataDummy : ScriptableObject
        {
            public int Index;
        }

        sealed class RecordingImporterEditor : AssetImporterEditor
        {
            public bool UseAsset = true;
            public int UseAssetReads;
            public readonly List<string> Calls = new List<string>();
            protected override bool useAssetDrawPreview { get { UseAssetReads++; return UseAsset; } }
            protected override Type extraDataType => typeof(ExtraDataDummy);
            protected override void InitializeExtraDataInstance(Object extraData, int targetIndex) =>
                ((ExtraDataDummy)extraData).Index = targetIndex;
            public Object CurrentExtraDataTarget => extraDataTarget;
            public override void OnPreviewGUI(Rect r, GUIStyle background) =>
                Calls.Add($"ImporterEditor.OnPreviewGUI({r.x},{r.y},{r.width},{r.height}|{target?.name}|{assetTarget?.name})");
        }

        [Fact]
        public void AssetImporterEditorPreviewAndDrawPreviewMatchMeasuredBehaviour()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            var impTarget1 = LoadTextureImporter(PlainPath, PlainGuid);
            impTarget1.name = "Imp1";
            var impTarget2 = LoadTextureImporter(SheetPath, SheetGuid);
            impTarget2.name = "Imp2";
            var asset1 = new TextAsset("a") { name = "A1" };
            var asset2 = new TextAsset("b") { name = "A2" };
            m_Objects.Add(asset1);
            m_Objects.Add(asset2);

            var assetEd = (RecordingAssetEditor)Editor.CreateEditor(asset1, typeof(RecordingAssetEditor));
            var multiAssetEd = (RecordingAssetEditor)Editor.CreateEditor(new Object[] { asset1, asset2 }, typeof(RecordingAssetEditor));
            var impEd = (RecordingImporterEditor)Editor.CreateEditor(impTarget1, typeof(RecordingImporterEditor));
            var multiImpEd = (RecordingImporterEditor)Editor.CreateEditor(new Object[] { impTarget1, impTarget2 }, typeof(RecordingImporterEditor));
            m_Objects.Add(assetEd);
            m_Objects.Add(multiAssetEd);
            m_Objects.Add(impEd);
            m_Objects.Add(multiImpEd);

            Event prevEvent = Event.current;
            try
            {
                Event.current = null;

                // No asset editor attached: preview falls back to ObjectPreview, DrawPreview evaluates useAssetDrawPreview before throwing NRE
                Assert.IsType<ObjectPreview>(impEd.preview);
                int readsBefore = impEd.UseAssetReads;
                Assert.Throws<NullReferenceException>(() => impEd.DrawPreview(new Rect(10, 20, 100, 80)));
                Assert.True(impEd.UseAssetReads > readsBefore);

                // With asset editor attached and useAssetDrawPreview=true: preview is assetEd
                impEd.InternalSetAssetImporterTargetEditor(assetEd);
                Assert.Same(assetEd, impEd.preview);

                // Outside OnGUI (Event.current == null): OnPreviewGUI still runs on assetEd, then NRE on Event.current.type
                Assert.Throws<NullReferenceException>(() => impEd.DrawPreview(new Rect(10, 20, 100, 80)));
                Assert.Equal(new[] { "AssetEditor.OnPreviewGUI(10,20,100,80|A1)" }, assetEd.Calls);
                Assert.Empty(impEd.Calls);

                // Inside an event pass (non-Repaint): completes cleanly
                assetEd.Calls.Clear();
                Event.current = new Event { type = EventType.Layout };
                impEd.DrawPreview(new Rect(10, 20, 100, 80));
                Assert.Equal(new[] { "AssetEditor.OnPreviewGUI(10,20,100,80|A1)" }, assetEd.Calls);

                // useAssetDrawPreview=false: preview falls back to ObjectPreview, DrawPreview calls impEd.OnPreviewGUI
                impEd.UseAsset = false;
                Assert.IsType<ObjectPreview>(impEd.preview);
                assetEd.Calls.Clear();
                impEd.DrawPreview(new Rect(10, 20, 100, 80));
                Assert.Empty(assetEd.Calls);
                Assert.Equal(new[] { "ImporterEditor.OnPreviewGUI(10,20,100,80|Imp1|A1)" }, impEd.Calls);

                // Multi-target asset editor: UseAsset=true and UseAsset=false both advance targets and sync referenceTargetIndex + extraDataTarget
                multiImpEd.InternalSetAssetImporterTargetEditor(multiAssetEd);
                Assert.Equal(0, multiImpEd.referenceTargetIndex);
                Assert.Equal(0, multiAssetEd.referenceTargetIndex);
                Assert.Equal(0, ((ExtraDataDummy)multiImpEd.CurrentExtraDataTarget).Index);
                multiImpEd.referenceTargetIndex = 1;
                Assert.Equal(1, multiImpEd.referenceTargetIndex);
                Assert.Equal(1, multiAssetEd.referenceTargetIndex);
                Assert.Equal(1, ((ExtraDataDummy)multiImpEd.CurrentExtraDataTarget).Index);
                Assert.True(multiImpEd.MoveNextTarget());
                Assert.Equal(0, multiImpEd.referenceTargetIndex);
                Assert.Equal(0, multiAssetEd.referenceTargetIndex);
                Assert.Equal(0, ((ExtraDataDummy)multiImpEd.CurrentExtraDataTarget).Index);
                multiImpEd.ResetTarget();

                using (var fixture = new IMGUIContainerTests.Fixture())
                {
                    var container = fixture.Add(() =>
                    {
                        if (Event.current.type != EventType.KeyDown) return;
                        multiImpEd.UseAsset = true;
                        multiImpEd.DrawPreview(new Rect(0, 0, 200, 200));
                        multiImpEd.UseAsset = false;
                        multiImpEd.DrawPreview(new Rect(0, 0, 200, 200));
                    });
                    fixture.Tick();
                    IMGUIContainerTests.Send(container, KeyDownEvent.GetPooled(new Event { type = EventType.KeyDown, keyCode = KeyCode.A }), out _);
                }
                Assert.Equal(2, multiAssetEd.Calls.Count);
                Assert.Contains("|A1)", multiAssetEd.Calls[0]);
                Assert.Contains("|A2)", multiAssetEd.Calls[1]);
                Assert.Equal(2, multiImpEd.Calls.Count);
                Assert.Contains("|Imp1|A1)", multiImpEd.Calls[0]);
                Assert.Contains("|Imp2|A2)", multiImpEd.Calls[1]);

                // Clearing asset editor returns to fallback
                impEd.InternalSetAssetImporterTargetEditor(null);
                Assert.IsType<ObjectPreview>(impEd.preview);
                Assert.Throws<NullReferenceException>(() => impEd.DrawPreview(new Rect(10, 20, 100, 80)));
            }
            finally
            {
                Event.current = prevEvent;
            }
        }

        [Fact]
        public void UnmeasuredReleaseReportsStubsNotImplemented()
        {
            var keys = new[]
            {
                "UnityEditor.TextureImporter.spritesheet",
                "UnityEditor.TextureImporter.textureFormat",
                "UnityEditor.AssetDatabase.GetAssetDependencyHash",
                "UnityEditor.AssetDatabase.GetAllLabels",
                "UnityEditor.EditorUtility.SaveBuildPanel",
                "UnityEditor.EditorUtility.OpenWithDefaultApp",
                "UnityEditor.AssetImporters.AssetImporterEditor.referenceTargetIndex",
                "UnityEditor.AssetImporters.AssetImporterEditor.preview",
                "UnityEditor.AssetImporters.AssetImporterEditor.DrawPreview",
            };
            foreach (var k in keys) Stubs.Forget(k);

            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new TestLogCapture();
            Debug.unityLogger.logHandler = capture;
            try
            {
                using var release = TestRelease.Pin(TestRelease.Unmeasured);
                var plain = LoadTextureImporter(PlainPath, PlainGuid);
                var impEd = (RecordingImporterEditor)Editor.CreateEditor(plain, typeof(RecordingImporterEditor));
                m_Objects.Add(impEd);

                _ = plain.spritesheet;
                plain.spritesheet = Array.Empty<SpriteMetaData>();
                _ = plain.textureFormat;
                plain.textureFormat = TextureImporterFormat.RGBA32;
                Assert.False(AssetDatabase.GetAssetDependencyHash(TextPath).isValid);
                Assert.False(AssetDatabase.GetAssetDependencyHash(new GUID(TextGuid)).isValid);
                Assert.Empty(AssetDatabase.GetAllLabels());
                Assert.Equal("", EditorUtility.SaveBuildPanel(BuildTarget.StandaloneLinux64, "T", "", "", "", out _));
                EditorUtility.OpenWithDefaultApp(TextPath);
                _ = impEd.referenceTargetIndex;
                impEd.referenceTargetIndex = 0;
                _ = impEd.preview;
                impEd.DrawPreview(new Rect(0, 0, 10, 10));

                foreach (var k in keys)
                    Assert.Contains(capture.Messages, m => m.Contains(k, StringComparison.Ordinal));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                foreach (var k in keys) Stubs.Forget(k);
            }
        }

        sealed class TestLogCapture : ILogHandler
        {
            internal readonly List<string> Messages = new List<string>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Messages.Add(args != null && args.Length > 0 ? string.Format(format, args) : format);
            public void LogException(Exception exception, Object context) =>
                Messages.Add(exception?.ToString() ?? "");
        }
    }
}

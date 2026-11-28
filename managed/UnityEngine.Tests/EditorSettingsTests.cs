using System;
using System.IO;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    public class EditorSettingsTests
    {
        static string Repo()
        {
            var dir = Directory.GetCurrentDirectory();
            while (!Directory.Exists(Path.Combine(dir, "tests", "projects"))) dir = Path.GetDirectoryName(dir);
            return dir;
        }

        [Fact]
        public void EditorSettingsReadWriteOffsetsExtensionsAndSaveMatchEditor()
        {
            var project = Path.Combine(Path.GetTempPath(), "unbound-editor-settings-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(Path.Combine(project, "ProjectSettings"));
            var assetPath = Path.Combine(project, "ProjectSettings", "EditorSettings.asset");
            File.Copy(
                Path.Combine(Repo(), "tests", "projects", "editorsettings", "ProjectSettings", "EditorSettings.asset"),
                assetPath);
            var original = File.ReadAllText(assetPath);
            var beforeProject = ProjectInfo.ProjectPath;
            bool beforePlaying = EditorSession.IsPlaying;
            ProjectInfo.ProjectPath = project;
            EditorSession.IsPlaying = false;
            SettingsAssets.Reset();
            try
            {
                var singleton = EditorSettings.GetEditorSettings();
                Assert.NotNull(singleton);
                Assert.Equal("Editor Settings", singleton.name);

                // Project values from tests/projects/editorsettings/ProjectSettings/EditorSettings.asset.
                Assert.Equal(SerializationMode.Mixed, EditorSettings.serializationMode);
                Assert.Equal(EditorBehaviorMode.Mode2D, EditorSettings.defaultBehaviorMode);
                Assert.False(EditorSettings.prefabModeAllowAutoSave);
                Assert.Equal(SpritePackerMode.AlwaysOnAtlas, EditorSettings.spritePackerMode);
                Assert.Equal((int)SpritePackerMode.AlwaysOnAtlas, EditorSettings.SpritePackerModeValue);
                Assert.True(EditorSettings.IsPlayModeAtlasPackingActive);
                Assert.Equal(3, EditorSettings.spritePackerPaddingPower);
                Assert.Equal(EditorSettings.Bc7TextureCompressor.Bc7e, EditorSettings.bc7TextureCompressor);
                Assert.Equal(0, EditorSettings.etcTextureCompressorBehavior);
                Assert.Equal(-1, EditorSettings.etcTextureFastCompressor);
                Assert.Equal(0, EditorSettings.etcTextureNormalCompressor);
                Assert.Equal(0, EditorSettings.etcTextureBestCompressor);
                Assert.Equal(new[] { "foo", "bar", "baz", "qux" }, EditorSettings.projectGenerationUserExtensions);
                Assert.Equal(
                    new[] { "cs", "uxml", "uss", "shader", "compute", "cginc", "hlsl", "glslinc", "template", "raytrace" },
                    EditorSettings.projectGenerationBuiltinExtensions);
                Assert.Equal(AssetPipelineMode.Version2, EditorSettings.assetPipelineMode);
                Assert.Equal(CacheServerMode.Disabled, EditorSettings.cacheServerMode);
                Assert.Equal("custom-ns", EditorSettings.cacheServerNamespacePrefix);
                Assert.Equal(CacheServerValidationMode.Required, EditorSettings.cacheServerValidationMode);
                Assert.Equal(64, EditorSettings.cacheServerDownloadBatchSize);
                Assert.False(EditorSettings.assetNamingUsesSpace);
                Assert.False(EditorSettings.referencedClipsExactNaming);

                // ETC compressor offsets (+1 for Fast/Normal, +3 for Best) and behavior helpers.
                var so = new SerializedObject(singleton);
                EditorSettings.etcTextureFastCompressor = 0;
                EditorSettings.etcTextureNormalCompressor = 0;
                EditorSettings.etcTextureBestCompressor = 0;
                so.Update();
                Assert.Equal(1, so.FindProperty("m_EtcTextureFastCompressor").intValue);
                Assert.Equal(1, so.FindProperty("m_EtcTextureNormalCompressor").intValue);
                Assert.Equal(3, so.FindProperty("m_EtcTextureBestCompressor").intValue);

                EditorSettings.SetEtcTextureCompressorLegacyBehavior();
                Assert.Equal(1, EditorSettings.etcTextureCompressorBehavior);
                Assert.Equal(1, EditorSettings.etcTextureFastCompressor);
                Assert.Equal(1, EditorSettings.etcTextureNormalCompressor);
                Assert.Equal(2, EditorSettings.etcTextureBestCompressor);

                EditorSettings.SetEtcTextureCompressorDefaultBehavior();
                Assert.Equal(1, EditorSettings.etcTextureCompressorBehavior);
                Assert.Equal(0, EditorSettings.etcTextureFastCompressor);
                Assert.Equal(1, EditorSettings.etcTextureNormalCompressor);
                Assert.Equal(1, EditorSettings.etcTextureBestCompressor);

                // Unclamped integers & null string normalization.
                EditorSettings.spritePackerPaddingPower = -5;
                Assert.Equal(-5, EditorSettings.spritePackerPaddingPower);
                EditorSettings.cacheServerDownloadBatchSize = -1;
                Assert.Equal(-1, EditorSettings.cacheServerDownloadBatchSize);
                Assert.Throws<ArgumentNullException>(() => EditorSettings.projectGenerationUserExtensions = null);
                EditorSettings.Internal_ProjectGenerationUserExtensions = null;
                Assert.Equal("", EditorSettings.Internal_ProjectGenerationUserExtensions);
                Assert.Empty(EditorSettings.projectGenerationUserExtensions);
                EditorSettings.cacheServerEndpoint = null;
                EditorSettings.cacheServerNamespacePrefix = null;
                Assert.Equal("", EditorSettings.cacheServerEndpoint);
                Assert.Equal("", EditorSettings.cacheServerNamespacePrefix);

                // SpritePackerMode updates SpritePackerModeValue in lockstep.
                EditorSettings.spritePackerMode = SpritePackerMode.Disabled;
                Assert.Equal(0, EditorSettings.SpritePackerModeValue);
                Assert.False(EditorSettings.IsPlayModeAtlasPackingActive);

                // Obsolete constants ignore writes.
#pragma warning disable CS0618
                EditorSettings.webSecurityEmulationEnabled = true;
                EditorSettings.webSecurityEmulationHostUrl = "http://ignored";
                EditorSettings.enableCookiesInLightmapper = false;
                EditorSettings.cachingShaderPreprocessor = false;
                Assert.False(EditorSettings.webSecurityEmulationEnabled);
                Assert.Equal("", EditorSettings.webSecurityEmulationHostUrl);
                Assert.True(EditorSettings.enableCookiesInLightmapper);
                Assert.True(EditorSettings.cachingShaderPreprocessor);
#pragma warning restore CS0618

                // Edit mode SaveAssets persists changes to EditorSettings.asset.
                EditorSettings.serializationMode = SerializationMode.ForceBinary;
                AssetDatabase.SaveAssets();
                var saved = File.ReadAllText(assetPath);
                Assert.NotEqual(original, saved);
                Assert.Contains("m_SerializationMode: 1", saved);
            }
            finally
            {
                ProjectInfo.ProjectPath = beforeProject;
                EditorSession.IsPlaying = beforePlaying;
                SettingsAssets.Reset();
                Directory.Delete(project, true);
            }
        }

        [Fact]
        public void FileOpenInfoDefaultsAndAssignmentsMatchEditor()
        {
            var info = new FileOpenInfo();
            Assert.Equal("", info.FilePath);
            Assert.Equal(1, info.LineNumber);
            info.FilePath = "Assets/A.cs";
            info.LineNumber = 42;
            Assert.Equal("Assets/A.cs", info.FilePath);
            Assert.Equal(42, info.LineNumber);
            info.FilePath = null;
            info.LineNumber = -1;
            Assert.Null(info.FilePath);
            Assert.Equal(-1, info.LineNumber);
        }
    }
}

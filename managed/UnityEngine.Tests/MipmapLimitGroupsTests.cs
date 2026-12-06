using System;
using System.Collections.Generic;
using System.Text.Json;
using Unbound.Runtime;
using Unity.Collections;
using UnityEditor;
using UnityEngine.Experimental.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public sealed class MipmapLimitGroupsTests
    {
        sealed class LogCapture : ILogHandler
        {
            internal readonly List<string> Messages = new List<string>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Messages.Add(args != null && args.Length > 0 ? string.Format(format, args) : format);
            public void LogException(Exception exception, Object context) =>
                Messages.Add(exception.ToString());
        }

        [Fact]
        public void GroupCrudSettingsCalculationAndTexturePropertiesWork()
        {
            using (TestRelease.Pin(TestRelease.Measured))
            {
            var prevLevels = QualitySettings.s_LevelSettings;
            var prevNames = QualitySettings.names;
            int prevLevel = QualitySettings.GetQualityLevel();
            int prevGlobal = QualitySettings.globalTextureMipmapLimit;
            try
            {
                QualitySettings.ResetMipmapLimitGroupsForTests();
                QualitySettings.Internal_SetNames(new[] { "High", "Low" });
                QualitySettings.s_LevelSettings = new List<Dictionary<string, JsonElement>>
                {
                    new Dictionary<string, JsonElement> { ["globalTextureMipmapLimit"] = JsonSerializer.SerializeToElement(1) },
                    new Dictionary<string, JsonElement> { ["globalTextureMipmapLimit"] = JsonSerializer.SerializeToElement(2) },
                };
                QualitySettings.SetQualityLevel(0);

                Assert.Empty(TextureMipmapLimitGroups.GetGroups());
                Assert.False(TextureMipmapLimitGroups.HasGroup("UI"));
                Assert.False(TextureMipmapLimitGroups.HasGroup(""));
                Assert.Throws<ArgumentNullException>(() => TextureMipmapLimitGroups.HasGroup(null));

                Assert.Throws<ArgumentException>(() => TextureMipmapLimitGroups.CreateGroup(""));
                Assert.Throws<ArgumentNullException>(() => TextureMipmapLimitGroups.CreateGroup(null));
                Assert.Throws<ArgumentNullException>(() => TextureMipmapLimitGroups.RemoveGroup(null));
                Assert.Throws<ArgumentException>(() => TextureMipmapLimitGroups.RemoveGroup(""));
                Assert.Throws<ArgumentException>(() => TextureMipmapLimitGroups.RemoveGroup("Missing"));
                Assert.Throws<ArgumentException>(() => QualitySettings.GetTextureMipmapLimitSettings("Missing"));
                Assert.Throws<ArgumentException>(() => QualitySettings.GetTextureMipmapLimitSettings(null));
                Assert.Throws<ArgumentException>(() => QualitySettings.SetTextureMipmapLimitSettings(null, default));

                TextureMipmapLimitGroups.CreateGroup("UI");
                TextureMipmapLimitGroups.CreateGroup("Env");
                Assert.Equal(new[] { "UI", "Env" }, TextureMipmapLimitGroups.GetGroups());
                Assert.True(TextureMipmapLimitGroups.HasGroup("UI"));
                Assert.Throws<ArgumentException>(() => TextureMipmapLimitGroups.CreateGroup("UI"));

                var def = QualitySettings.GetTextureMipmapLimitSettings("UI");
                Assert.Equal(TextureMipmapLimitBiasMode.OffsetGlobalLimit, def.limitBiasMode);
                Assert.Equal(0, def.limitBias);

                QualitySettings.SetTextureMipmapLimitSettings("UI", new TextureMipmapLimitSettings
                {
                    limitBiasMode = TextureMipmapLimitBiasMode.OverrideGlobalLimit,
                    limitBias = 0,
                });
                QualitySettings.SetTextureMipmapLimitSettings("Env", new TextureMipmapLimitSettings
                {
                    limitBiasMode = TextureMipmapLimitBiasMode.OffsetGlobalLimit,
                    limitBias = 2,
                });

                var uiTex = new Texture2D(64, 64, TextureFormat.RGBA32, -1, false, false, new MipmapLimitDescriptor(true, "UI"));
                var envTex = new Texture2D(64, 64, TextureFormat.RGBA32, -1, false, false, new MipmapLimitDescriptor(true, "Env"));
                var ungroupedTex = new Texture2D(64, 64, TextureFormat.RGBA32, -1, false, false, new MipmapLimitDescriptor(true, null));
                var ignoredTex = new Texture2D(64, 64, TextureFormat.RGBA32, -1, false, false, new MipmapLimitDescriptor(false, "UI"));
                var arrTex = new Texture2DArray(64, 64, 2, TextureFormat.RGBA32, -1, false, false, new MipmapLimitDescriptor(true, "Env"));
                try
                {
                    Assert.Equal("UI", uiTex.mipmapLimitGroup);
                    Assert.Equal("Env", envTex.mipmapLimitGroup);
                    Assert.Equal("", ungroupedTex.mipmapLimitGroup);
                    Assert.Equal("UI", ignoredTex.mipmapLimitGroup);
                    Assert.Equal("Env", arrTex.mipmapLimitGroup);

                    // Level 0: global=1 -> UI=0 (override), Env=1+2=3, ungrouped=1, ignored=0.
                    Assert.Equal(0, uiTex.activeMipmapLimit);
                    Assert.Equal(3, envTex.activeMipmapLimit);
                    Assert.Equal(1, ungroupedTex.activeMipmapLimit);
                    Assert.Equal(0, ignoredTex.activeMipmapLimit);
                    Assert.Equal(3, arrTex.activeMipmapLimit);

                    // Negative offset clamps to 0.
                    QualitySettings.SetTextureMipmapLimitSettings("Env", new TextureMipmapLimitSettings
                    {
                        limitBiasMode = TextureMipmapLimitBiasMode.OffsetGlobalLimit,
                        limitBias = -5,
                    });
                    Assert.Equal(0, envTex.activeMipmapLimit);

                    // Switch to level 1 (global=2; Env still at default Offset 0 on level 1).
                    QualitySettings.SetQualityLevel(1);
                    Assert.Equal(2, uiTex.activeMipmapLimit);
                    Assert.Equal(2, envTex.activeMipmapLimit);
                    Assert.Equal(2, ungroupedTex.activeMipmapLimit);

                    // Cloning preserves mipmapLimitGroup and tracks live group changes.
                    var uiClone = Object.Instantiate(uiTex);
                    try
                    {
                        QualitySettings.SetQualityLevel(0);
                        Assert.Equal("UI", uiClone.mipmapLimitGroup);
                        Assert.Equal(0, uiClone.activeMipmapLimit);
                    }
                    finally
                    {
                        Object.DestroyImmediate(uiClone);
                    }

                    // Removing group falls back to global limit.
                    QualitySettings.SetQualityLevel(0);
                    Assert.Equal(0, uiTex.activeMipmapLimit);
                    TextureMipmapLimitGroups.RemoveGroup("UI");
                    Assert.False(TextureMipmapLimitGroups.HasGroup("UI"));
                    Assert.Equal(1, uiTex.activeMipmapLimit);
                }
                finally
                {
                    Object.DestroyImmediate(uiTex);
                    Object.DestroyImmediate(envTex);
                    Object.DestroyImmediate(ungroupedTex);
                    Object.DestroyImmediate(ignoredTex);
                    Object.DestroyImmediate(arrTex);
                }
            }
            finally
            {
                QualitySettings.ResetMipmapLimitGroupsForTests();
                QualitySettings.Internal_SetNames(prevNames);
                QualitySettings.s_LevelSettings = prevLevels;
                QualitySettings.SetQualityLevel(prevLevel);
                QualitySettings.globalTextureMipmapLimit = prevGlobal;
            }
            }
        }

        [Fact]
        public void TextureCreationFlagsIgnoreMipmapLimitOverridesDescriptorAndObsoleteOverloads()
        {
            using (TestRelease.Pin(TestRelease.Measured))
            {
                var prevLevels = QualitySettings.s_LevelSettings;
                var prevNames = QualitySettings.names;
                int prevLevel = QualitySettings.GetQualityLevel();
                int prevGlobal = QualitySettings.globalTextureMipmapLimit;
                try
                {
                    QualitySettings.ResetMipmapLimitGroupsForTests();
                    QualitySettings.Internal_SetNames(new[] { "High" });
                    QualitySettings.s_LevelSettings = new List<Dictionary<string, JsonElement>>
                    {
                        new Dictionary<string, JsonElement> { ["globalTextureMipmapLimit"] = JsonSerializer.SerializeToElement(2) },
                    };
                    QualitySettings.SetQualityLevel(0);
                    TextureMipmapLimitGroups.CreateGroup("UI");
                    QualitySettings.SetTextureMipmapLimitSettings("UI", new TextureMipmapLimitSettings
                    {
                        limitBiasMode = TextureMipmapLimitBiasMode.OverrideGlobalLimit,
                        limitBias = 1,
                    });

                    var gfIgnored = new Texture2D(64, 64, GraphicsFormat.R8G8B8A8_UNorm, -1,
                        TextureCreationFlags.MipChain | TextureCreationFlags.IgnoreMipmapLimit,
                        new MipmapLimitDescriptor(true, "UI"));
                    var gfActive = new Texture2D(64, 64, GraphicsFormat.R8G8B8A8_UNorm, -1,
                        TextureCreationFlags.MipChain,
                        new MipmapLimitDescriptor(true, "UI"));
#pragma warning disable 618
                    var obsoleteIgnored = new Texture2D(64, 64, GraphicsFormat.R8G8B8A8_UNorm, -1,
                        "UI", TextureCreationFlags.MipChain | TextureCreationFlags.IgnoreMipmapLimit);
                    var obsoleteActive = new Texture2D(64, 64, GraphicsFormat.R8G8B8A8_UNorm, -1,
                        "UI", TextureCreationFlags.MipChain);
#pragma warning restore 618
                    try
                    {
                        Assert.True(gfIgnored.ignoreMipmapLimit);
                        Assert.Equal("UI", gfIgnored.mipmapLimitGroup);
                        Assert.Equal(0, gfIgnored.activeMipmapLimit);

                        Assert.False(gfActive.ignoreMipmapLimit);
                        Assert.Equal("UI", gfActive.mipmapLimitGroup);
                        Assert.Equal(1, gfActive.activeMipmapLimit);

                        Assert.True(obsoleteIgnored.ignoreMipmapLimit);
                        Assert.Equal("UI", obsoleteIgnored.mipmapLimitGroup);
                        Assert.Equal(0, obsoleteIgnored.activeMipmapLimit);

                        Assert.False(obsoleteActive.ignoreMipmapLimit);
                        Assert.Equal("UI", obsoleteActive.mipmapLimitGroup);
                        Assert.Equal(1, obsoleteActive.activeMipmapLimit);
                    }
                    finally
                    {
                        Object.DestroyImmediate(gfIgnored);
                        Object.DestroyImmediate(gfActive);
                        Object.DestroyImmediate(obsoleteIgnored);
                        Object.DestroyImmediate(obsoleteActive);
                    }
                }
                finally
                {
                    QualitySettings.ResetMipmapLimitGroupsForTests();
                    QualitySettings.Internal_SetNames(prevNames);
                    QualitySettings.s_LevelSettings = prevLevels;
                    QualitySettings.SetQualityLevel(prevLevel);
                    QualitySettings.globalTextureMipmapLimit = prevGlobal;
                }
            }
        }

        [Fact]
        public void TakeImportPreservesGroupedTextureRegistration()
        {
            using (TestRelease.Pin(TestRelease.Measured))
            {
                var prevLevels = QualitySettings.s_LevelSettings;
                var prevNames = QualitySettings.names;
                int prevLevel = QualitySettings.GetQualityLevel();
                int prevGlobal = QualitySettings.globalTextureMipmapLimit;
                try
                {
                    QualitySettings.ResetMipmapLimitGroupsForTests();
                    QualitySettings.Internal_SetNames(new[] { "High" });
                    QualitySettings.s_LevelSettings = new List<Dictionary<string, JsonElement>>
                    {
                        new Dictionary<string, JsonElement> { ["globalTextureMipmapLimit"] = JsonSerializer.SerializeToElement(2) },
                    };
                    QualitySettings.SetQualityLevel(0);
                    TextureMipmapLimitGroups.CreateGroup("Env");
                    QualitySettings.SetTextureMipmapLimitSettings("Env", new TextureMipmapLimitSettings
                    {
                        limitBiasMode = TextureMipmapLimitBiasMode.OverrideGlobalLimit,
                        limitBias = 1,
                    });

                    var existing = new Texture2D(64, 64, TextureFormat.RGBA32, -1, false, false, new MipmapLimitDescriptor(true, null));
                    var fresh = new Texture2D(64, 64, TextureFormat.RGBA32, -1, false, false, new MipmapLimitDescriptor(true, "Env"));
                    try
                    {
                        const ulong sharedHandle = 987654321UL;
                        existing.m_NativeHandle = sharedHandle;
                        fresh.m_NativeHandle = sharedHandle;

                        Assert.Null(existing.TakeImport(fresh));
                        Assert.Equal("Env", existing.mipmapLimitGroup);
                        Assert.Equal(1, existing.activeMipmapLimit);

                        // Live settings change must reach 'existing' via s_GroupedTextures even after SwapContent.
                        QualitySettings.SetTextureMipmapLimitSettings("Env", new TextureMipmapLimitSettings
                        {
                            limitBiasMode = TextureMipmapLimitBiasMode.OverrideGlobalLimit,
                            limitBias = 3,
                        });
                        Assert.Equal(3, existing.activeMipmapLimit);
                    }
                    finally
                    {
                        existing.m_NativeHandle = 0;
                        fresh.m_NativeHandle = 0;
                        Object.DestroyImmediate(existing);
                        Object.DestroyImmediate(fresh);
                    }
                }
                finally
                {
                    QualitySettings.ResetMipmapLimitGroupsForTests();
                    QualitySettings.Internal_SetNames(prevNames);
                    QualitySettings.s_LevelSettings = prevLevels;
                    QualitySettings.SetQualityLevel(prevLevel);
                    QualitySettings.globalTextureMipmapLimit = prevGlobal;
                }
            }
        }

        [Fact]
        public void TextureImporterAndSerializedFilesRoundTripMipmapLimitGroupName()
        {
            using (TestRelease.Pin(TestRelease.Measured))
            {
                var tex = new Texture2D(16, 16, TextureFormat.RGBA32, -1, false, false, new MipmapLimitDescriptor(true, "UI: HUD"));
                var reread = new Texture2D(4, 4, TextureFormat.RGBA32, false);
                try
                {
                    var yaml = UnityYamlWriter.Write(new Object[] { tex });
                    Assert.Contains("m_MipmapLimitGroupName: 'UI: HUD'", yaml);
                    reread.ReadSerialized(TestYaml.DocumentBody(yaml), null);
                    Assert.Equal("UI: HUD", reread.mipmapLimitGroup);
                    Assert.False(reread.ignoreMipmapLimit);
                }
                finally
                {
                    Object.DestroyImmediate(tex);
                    Object.DestroyImmediate(reread);
                }

                var importer = (TextureImporter)AssetImporter.FromMeta(
                    "Assets/TestTex.png",
                    "1234567890abcdef1234567890abcdef",
                    "TextureImporter",
                    TestYaml.DocumentBody("TextureImporter:\n  serializedVersion: 13\n  mipmapLimitGroupName: UI\n  userData: \n"));
                Assert.Equal("UI", importer.mipmapLimitGroupName);
                importer.mipmapLimitGroupName = "Env";
                Assert.Equal("Env", importer.mipmapLimitGroupName);
                importer.mipmapLimitGroupName = null;
                Assert.Equal("", importer.mipmapLimitGroupName);
            }
        }

        [Fact]
        public void UnmeasuredReleaseReportsNotImplemented()
        {
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                var prev = Debug.unityLogger.logHandler;
                var capture = new LogCapture();
                Debug.unityLogger.logHandler = capture;
                try
                {
                    Unbound.Runtime.Stubs.Forget("UnityEngine.TextureMipmapLimitGroups.CreateGroup");
                    Unbound.Runtime.Stubs.Forget("UnityEngine.QualitySettings.GetTextureMipmapLimitSettings");
                    Unbound.Runtime.Stubs.Forget("UnityEngine.MipmapLimitDescriptor.groupName");
                    Unbound.Runtime.Stubs.Forget("UnityEngine.Texture2D.mipmapLimitGroup");
                    Unbound.Runtime.Stubs.Forget("UnityEngine.Texture2DArray.mipmapLimitGroup");
                    TextureMipmapLimitGroups.CreateGroup("UI");
                    QualitySettings.GetTextureMipmapLimitSettings("UI");
                    var tex = new Texture2D(64, 64, TextureFormat.RGBA32, -1, false, false, new MipmapLimitDescriptor(true, "UI"));
                    var arr = new Texture2DArray(64, 64, 2, TextureFormat.RGBA32, -1, false, false, new MipmapLimitDescriptor(true, "UI"));
                    try
                    {
                        Assert.Null(tex.mipmapLimitGroup);
                        Assert.Null(arr.mipmapLimitGroup);
                        Assert.Contains(capture.Messages, m => m.Contains("TextureMipmapLimitGroups.CreateGroup"));
                        Assert.Contains(capture.Messages, m => m.Contains("QualitySettings.GetTextureMipmapLimitSettings"));
                        Assert.Contains(capture.Messages, m => m.Contains("MipmapLimitDescriptor.groupName"));
                        Assert.Contains(capture.Messages, m => m.Contains("Texture2D.mipmapLimitGroup"));
                        Assert.Contains(capture.Messages, m => m.Contains("Texture2DArray.mipmapLimitGroup"));
                    }
                    finally
                    {
                        Object.DestroyImmediate(tex);
                        Object.DestroyImmediate(arr);
                    }
                }
                finally
                {
                    Debug.unityLogger.logHandler = prev;
                }
            }
        }

        [Fact]
        public void MetalMipmapLimitGroupsWorkSilentlyOnMeasuredRelease()
        {
            var previousProfile = GraphicsDeviceProfile.Current;
            var previousThreading = GraphicsDeviceProfile.CurrentThreadingMode.ToString();
            var previousHandler = Debug.unityLogger.logHandler;
            var prevLevels = QualitySettings.s_LevelSettings;
            var prevNames = QualitySettings.names;
            int prevLevel = QualitySettings.GetQualityLevel();
            int prevGlobal = QualitySettings.globalTextureMipmapLimit;
            var capture = new LogCapture();
            Debug.unityLogger.logHandler = capture;
            try
            {
                GraphicsDeviceProfile.Select("Metal");
                using (TestRelease.Pin(TestRelease.Measured))
                {
                    Stubs.Forget("the texture mipmap limit on Metal");
                    QualitySettings.ResetMipmapLimitGroupsForTests();
                    QualitySettings.Internal_SetNames(new[] { "High" });
                    QualitySettings.s_LevelSettings = new List<Dictionary<string, JsonElement>>
                    {
                        new Dictionary<string, JsonElement> { ["globalTextureMipmapLimit"] = JsonSerializer.SerializeToElement(2) },
                    };
                    QualitySettings.SetQualityLevel(0);
                    TextureMipmapLimitGroups.CreateGroup("UI");
                    QualitySettings.SetTextureMipmapLimitSettings("UI", new TextureMipmapLimitSettings
                    {
                        limitBiasMode = TextureMipmapLimitBiasMode.OverrideGlobalLimit,
                        limitBias = 1,
                    });

                    var tex = new Texture2D(64, 64, TextureFormat.RGBA32, -1, false, false, new MipmapLimitDescriptor(true, "UI"));
                    var arr = new Texture2DArray(64, 64, 2, TextureFormat.RGBA32, -1, false, false, new MipmapLimitDescriptor(true, "UI"));
                    try
                    {
                        Assert.Equal("UI", tex.mipmapLimitGroup);
                        Assert.Equal("UI", arr.mipmapLimitGroup);
                        Assert.Equal(1, tex.activeMipmapLimit);
                        Assert.Equal(1, arr.activeMipmapLimit);
                        Assert.Empty(capture.Messages);
                    }
                    finally
                    {
                        Object.DestroyImmediate(tex);
                        Object.DestroyImmediate(arr);
                    }
                }
            }
            finally
            {
                QualitySettings.ResetMipmapLimitGroupsForTests();
                QualitySettings.Internal_SetNames(prevNames);
                QualitySettings.s_LevelSettings = prevLevels;
                QualitySettings.SetQualityLevel(prevLevel);
                QualitySettings.globalTextureMipmapLimit = prevGlobal;
                GraphicsDeviceProfile.Select(previousProfile.Type.ToString(), previousThreading);
                Debug.unityLogger.logHandler = previousHandler;
                Stubs.Forget("the texture mipmap limit on Metal");
            }
        }
    }
}

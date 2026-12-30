using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Text;
using Unbound;
using Unbound.AndroidHost;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public class AndroidQualityAndShadowParityTests
    {
        static YNode Scalar(string value) => new YNode { Kind = YKind.Scalar, Scalar = value };

        static YNode Seq(params YNode[] items) => new YNode { Kind = YKind.Seq, Items = items };

        static YNode Map(params (string Key, YNode Value)[] entries)
        {
            var keys = new string[entries.Length];
            var vals = new YNode[entries.Length];
            for (int i = 0; i < entries.Length; i++)
            {
                keys[i] = entries[i].Key;
                vals[i] = entries[i].Value;
            }
            return new YNode { Kind = YKind.Map, Keys = keys, Values = vals };
        }

        static void WriteStr(BinaryWriter w, string value)
        {
            byte[] utf8 = Encoding.UTF8.GetBytes(value ?? "");
            w.Write((uint)utf8.Length);
            w.Write(utf8);
        }

        static byte[] BuildAndroidBootConfig(uint version, int systemMemoryMb = 0, string cloudProjectId = "")
        {
            using var ms = new MemoryStream();
            using var w = new BinaryWriter(ms, Encoding.UTF8, leaveOpen: true);

            w.Write((byte)'U');
            w.Write((byte)'B');
            w.Write((byte)'C');
            w.Write((byte)'1');
            w.Write(version);

            WriteStr(w, ""); // DataDir
            WriteStr(w, ""); // ManagedDir
            WriteStr(w, ""); // FacadeDir
            WriteStr(w, "QualityParityDemo"); // ProductName
            WriteStr(w, "DemoCo"); // CompanyName
            WriteStr(w, "com.democo.qualityparity"); // PackageName
            WriteStr(w, "1.0.0"); // VersionName
            WriteStr(w, TestRelease.Measured); // UnityVersion
            WriteStr(w, "Android OS 15"); // OperatingSystem
            WriteStr(w, "TestDevice"); // DeviceModel
            WriteStr(w, "Assets/Main.unity"); // FirstScene

            w.Write(0.02f); // FixedDeltaTime
            w.Write(0.33333334f); // MaximumDeltaTime
            w.Write(1.0f); // TimeScale
            w.Write(0); // ColorSpace
            w.Write(0); // TransparencySortMode
            w.Write(0f); w.Write(0f); w.Write(1f); // TransparencySortAxis
            w.Write((byte)0); w.Write((byte)0); w.Write((byte)0); // TierUseHdr

            w.Write(0u); // Tags
            w.Write(0u); // Layers
            w.Write(0u); // SortingLayers
            w.Write(0u); // BuildScenes
            w.Write(0u); // Assemblies
            w.Write(0u); // PreloadedAssets
            w.Write(0u); // Builtins
            w.Write((byte)1); // HasFeatures
            w.Write(0u); // Features
            w.Write(0u); // InputAxes
            w.Write(0u); // ShaderGuids
            w.Write(0u); // ShaderHeaders
            w.Write((byte)0); // HasRuntimeInitializerManifest
            w.Write(0u); // RuntimeInitializers
            if (version >= 2)
                w.Write(0u); // FacadeNames
            if (version >= 3)
                w.Write(0u); // ShaderDefines
            if (version >= 4)
                w.Write(0); // ActiveInputHandler
            if (version >= 5)
                WriteStr(w, cloudProjectId ?? "");
            if (version >= 6)
                w.Write(systemMemoryMb);

            w.Flush();
            return ms.ToArray();
        }

        static List<(string Name, bool Enabled)> ParseStreamKeywords(byte[] stream, Dictionary<uint, string> nameTable)
        {
            var keywords = new List<(string, bool)>();
            int pos = 0;
            while (pos < stream.Length)
            {
                byte op = stream[pos++];
                if (op == 44) // DefineStringOp
                {
                    uint id = BitConverter.ToUInt32(stream, pos);
                    int len = BitConverter.ToInt32(stream, pos + 4);
                    pos += 8;
                    nameTable[id] = Encoding.UTF8.GetString(stream, pos, len);
                    pos += len;
                    continue;
                }
                if (op == 8) // KeywordOp
                {
                    uint nameId = BitConverter.ToUInt32(stream, pos);
                    bool enabled = stream[pos + 4] != 0;
                    pos += 5;
                    keywords.Add((nameTable[nameId], enabled));
                    continue;
                }
                if (op == 9) // DrawOp
                {
                    pos += 8 + 4 + 8 + 4 + 64 + 16 + 8 + 1 + 16;
                    uint count = BitConverter.ToUInt32(stream, pos);
                    pos += 4;
                    for (uint p = 0; p < count; p++)
                    {
                        pos += 4; // nameId
                        byte kind = stream[pos++];
                        switch (kind)
                        {
                            case GfxStream.FloatKind: pos += 4; break;
                            case GfxStream.VectorKind: pos += 16; break;
                            case GfxStream.TextureKind: pos += 8 + 16; break;
                            case GfxStream.IntKind: pos += 4; break;
                            case GfxStream.MatrixKind: pos += 64; break;
                            case GfxStream.BufferKind: pos += 8; break;
                            case GfxStream.ArrayKind:
                                pos += 4; // components
                                int floats = BitConverter.ToInt32(stream, pos);
                                pos += 4 + floats * 4;
                                break;
                            case GfxStream.SharedArrayKind:
                                pos += 8; // id + components
                                int sfloats = BitConverter.ToInt32(stream, pos);
                                pos += 4 + sfloats * 4;
                                break;
                            case GfxStream.ArrayRefKind: pos += 4; break;
                            default:
                                throw new InvalidOperationException($"Unexpected property kind {kind}");
                        }
                    }
                    continue;
                }
                throw new InvalidOperationException($"Unexpected GfxStream op {op} at {pos - 1}");
            }
            return keywords;
        }

        [Fact]
        public void AndroidHost_LoadProjectSettings_AppliesPerPlatformDefaultQualityAndRuntimeLevelSwitches()
        {
            string tempRoot = Path.Combine(
                Path.GetTempPath(),
                "unbound-android-quality-test-" + Guid.NewGuid().ToString("N"));
            string settingsDir = Path.Combine(tempRoot, "ProjectSettings");
            Directory.CreateDirectory(settingsDir);
            string qualityAsset = Path.Combine(settingsDir, "QualitySettings.asset");
            File.WriteAllText(qualityAsset, "%YAML 1.1\n");

            string prevProjectPath = ProjectInfo.ProjectPath;
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            var prevLoader = Native.DocumentLoaderOverride;
            var prevProject = GraphicsSettings.Project;
            string[] prevNames = QualitySettings.names;
            var prevLevelSettings = QualitySettings.s_LevelSettings;
            var prevAllLevels = QualitySettings.s_AllLevels;
            var prevMipGroups = new List<string>(QualitySettings.Internal_GetTextureMipmapLimitGroups());
            int prevLevel = QualitySettings.GetQualityLevel();
            var prevShadows = QualitySettings.shadows;
            float prevShadowDist = QualitySettings.shadowDistance;
            var prevShadowRes = QualitySettings.shadowResolution;
            var prevCascade4 = QualitySettings.shadowCascade4Split;
            int prevPixelLights = QualitySettings.pixelLightCount;
            int prevVSync = QualitySettings.vSyncCount;
            int prevAA = QualitySettings.antiAliasing;
            float prevLodBias = QualitySettings.lodBias;
            var prevAniso = QualitySettings.anisotropicFiltering;
            int prevMipLimit = QualitySettings.globalTextureMipmapLimit;

            int changedEvents = 0;
            int lastPrev = -1;
            int lastCurr = -1;
            Action<int, int> onChanged = (p, c) =>
            {
                changedEvents++;
                lastPrev = p;
                lastCurr = c;
            };
            QualitySettings.activeQualityLevelChanged += onChanged;

            try
            {
                var veryLow = Map(
                    ("name", Scalar("Very Low")),
                    ("pixelLightCount", Scalar("0")),
                    ("shadows", Scalar("0")),
                    ("shadowResolution", Scalar("0")),
                    ("shadowDistance", Scalar("15")),
                    ("vSyncCount", Scalar("0")),
                    ("antiAliasing", Scalar("0")),
                    ("lodBias", Scalar("0.3")),
                    ("anisotropicTextures", Scalar("0")),
                    ("globalTextureMipmapLimit", Scalar("1")));
                var desktopOnly = Map(
                    ("name", Scalar("DesktopOnly")),
                    ("excludedTargetPlatforms", Seq(Scalar("Android"))),
                    ("pixelLightCount", Scalar("8")),
                    ("shadows", Scalar("2")),
                    ("shadowDistance", Scalar("120")));
                var low = Map(
                    ("name", Scalar("Low")),
                    ("pixelLightCount", Scalar("1")),
                    ("shadows", Scalar("0")),
                    ("shadowResolution", Scalar("0")),
                    ("shadowDistance", Scalar("20")),
                    ("vSyncCount", Scalar("0")),
                    ("antiAliasing", Scalar("0")),
                    ("lodBias", Scalar("0.4")),
                    ("anisotropicTextures", Scalar("0")),
                    ("globalTextureMipmapLimit", Scalar("0")));
                var medium = Map(
                    ("name", Scalar("Medium")),
                    ("pixelLightCount", Scalar("2")),
                    ("shadows", Scalar("1")),
                    ("shadowResolution", Scalar("1")),
                    ("shadowDistance", Scalar("35")),
                    ("shadowCascade4Split", Map(("x", Scalar("0.1")), ("y", Scalar("0.25")), ("z", Scalar("0.5")))),
                    ("vSyncCount", Scalar("1")),
                    ("antiAliasing", Scalar("2")),
                    ("lodBias", Scalar("0.7")),
                    ("anisotropicTextures", Scalar("1")),
                    ("globalTextureMipmapLimit", Scalar("0")));

                var qualityBody = Map(
                    ("m_CurrentQuality", Scalar("3")),
                    ("m_QualitySettings", Seq(veryLow, desktopOnly, low, medium)),
                    ("m_PerPlatformDefaultQuality", Map(
                        ("Android", Scalar("2")),
                        ("iPhone", Scalar("0")),
                        ("Standalone", Scalar("3")))));

                ProjectInfo.ProjectPath = tempRoot;
                Native.DocumentLoaderOverride = path =>
                {
                    if (string.Equals(path, qualityAsset, StringComparison.Ordinal))
                    {
                        return new List<YDocument>
                        {
                            new YDocument { ClassId = 47, FileId = 1, TypeName = "QualitySettings", Body = qualityBody },
                        };
                    }
                    return new List<YDocument>();
                };

                // Android standalone host: DesktopOnly is excluded, m_PerPlatformDefaultQuality[Android]=2
                // remaps to offered index 1 ("Low"), and its level settings are applied immediately.
                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsIosPlayer = false;
                ProjectInfo.IsDesktopPlayer = false;
                GraphicsSettings.LoadProjectRenderPipelinesFromSettings();

                Assert.Equal(new[] { "Very Low", "Low", "Medium" }, QualitySettings.names);
                Assert.Equal(1, QualitySettings.GetQualityLevel());
                Assert.Equal(0, changedEvents);
                Assert.Equal(ShadowQuality.Disable, QualitySettings.shadows);
                Assert.Equal(1, QualitySettings.pixelLightCount);
                Assert.Equal(20f, QualitySettings.shadowDistance);
                Assert.Equal(ShadowResolution.Low, QualitySettings.shadowResolution);
                Assert.Equal(0, QualitySettings.vSyncCount);
                Assert.Equal(0, QualitySettings.antiAliasing);
                Assert.Equal(0.4f, QualitySettings.lodBias, 4);
                Assert.Equal(AnisotropicFiltering.Disable, QualitySettings.anisotropicFiltering);

                // Runtime SetQualityLevel(2, true) -> "Medium" applies every per-level setting.
                QualitySettings.SetQualityLevel(2, true);
                Assert.Equal(1, changedEvents);
                Assert.Equal(1, lastPrev);
                Assert.Equal(2, lastCurr);
                Assert.Equal(ShadowQuality.HardOnly, QualitySettings.shadows);
                Assert.Equal(2, QualitySettings.pixelLightCount);
                Assert.Equal(35f, QualitySettings.shadowDistance);
                Assert.Equal(ShadowResolution.Medium, QualitySettings.shadowResolution);
                Assert.Equal(new Vector3(0.1f, 0.25f, 0.5f), QualitySettings.shadowCascade4Split);
                Assert.Equal(1, QualitySettings.vSyncCount);
                Assert.Equal(2, QualitySettings.antiAliasing);
                Assert.Equal(0.7f, QualitySettings.lodBias, 4);
                Assert.Equal(AnisotropicFiltering.Enable, QualitySettings.anisotropicFiltering);

                // Runtime SetQualityLevel(0, true) -> "Very Low" disables shadows and sets mipmap limit 1.
                QualitySettings.SetQualityLevel(0, true);
                Assert.Equal(2, changedEvents);
                Assert.Equal(ShadowQuality.Disable, QualitySettings.shadows);
                Assert.Equal(0, QualitySettings.pixelLightCount);
                Assert.Equal(15f, QualitySettings.shadowDistance);
                Assert.Equal(0, QualitySettings.vSyncCount);
                Assert.Equal(0, QualitySettings.antiAliasing);
                Assert.Equal(0.3f, QualitySettings.lodBias, 4);
                Assert.Equal(AnisotropicFiltering.Disable, QualitySettings.anisotropicFiltering);
                Assert.Equal(1, QualitySettings.globalTextureMipmapLimit);

                // Control: non-standalone (Editor) mode keeps all 4 levels and selects m_CurrentQuality (3 = "Medium").
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                ProjectInfo.IsDesktopPlayer = false;
                GraphicsSettings.LoadProjectRenderPipelinesFromSettings();
                Assert.Equal(new[] { "Very Low", "DesktopOnly", "Low", "Medium" }, QualitySettings.names);
                Assert.Equal(3, QualitySettings.GetQualityLevel());
                Assert.Equal(ShadowQuality.HardOnly, QualitySettings.shadows);
                Assert.Equal(2, QualitySettings.pixelLightCount);
            }
            finally
            {
                QualitySettings.activeQualityLevelChanged -= onChanged;
                GraphicsSettings.Project = prevProject;
                QualitySettings.Internal_SetNames(prevNames);
                QualitySettings.s_LevelSettings = prevLevelSettings;
                QualitySettings.Internal_SetAllLevels(prevAllLevels);
                QualitySettings.Internal_SetTextureMipmapLimitGroupNames(prevMipGroups);
                QualitySettings.ClearPipelineCache();
                QualitySettings.Internal_SetInitialQualityLevel(prevLevel);
                QualitySettings.shadows = prevShadows;
                QualitySettings.shadowDistance = prevShadowDist;
                QualitySettings.shadowResolution = prevShadowRes;
                QualitySettings.shadowCascade4Split = prevCascade4;
                QualitySettings.pixelLightCount = prevPixelLights;
                QualitySettings.vSyncCount = prevVSync;
                QualitySettings.antiAliasing = prevAA;
                QualitySettings.lodBias = prevLodBias;
                QualitySettings.anisotropicFiltering = prevAniso;
                QualitySettings.globalTextureMipmapLimit = prevMipLimit;
                Native.DocumentLoaderOverride = prevLoader;
                ProjectInfo.ProjectPath = prevProjectPath;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                if (Directory.Exists(tempRoot))
                    Directory.Delete(tempRoot, true);
            }
        }

        [Fact]
        public void QualitySettings_StandalonePlayerMissingPlatformDefaultFallsBackToFirstOfferedNotCurrentQuality()
        {
            var prevProject = GraphicsSettings.Project;
            string[] prevNames = QualitySettings.names;
            var prevLevelSettings = QualitySettings.s_LevelSettings;
            var prevAllLevels = QualitySettings.s_AllLevels;
            var prevMipGroups = new List<string>(QualitySettings.Internal_GetTextureMipmapLimitGroups());
            int prevLevel = QualitySettings.GetQualityLevel();
            var prevShadows = QualitySettings.shadows;
            float prevShadowDist = QualitySettings.shadowDistance;
            var prevLoader = Native.DocumentLoaderOverride;
            string prevProjectPath = ProjectInfo.ProjectPath;
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;

            string tempRoot = Path.Combine(Path.GetTempPath(), "unbound-quality-missing-default-" + Guid.NewGuid().ToString("N"));
            try
            {
                string settingsDir = Path.Combine(tempRoot, "ProjectSettings");
                Directory.CreateDirectory(settingsDir);
                string qualityAsset = Path.Combine(settingsDir, "QualitySettings.asset");
                File.WriteAllText(qualityAsset, "%YAML 1.1\n");

                static YNode Scalar(string s) => new YNode { Kind = YKind.Scalar, Scalar = s };
                static YNode Seq(params YNode[] items) => new YNode { Kind = YKind.Seq, Items = items };
                static YNode Map(params (string Key, YNode Value)[] entries)
                {
                    var keys = new string[entries.Length];
                    var vals = new YNode[entries.Length];
                    for (int i = 0; i < entries.Length; i++) { keys[i] = entries[i].Key; vals[i] = entries[i].Value; }
                    return new YNode { Kind = YKind.Map, Keys = keys, Values = vals };
                }

                var veryLow = Map(("name", Scalar("Very Low")), ("shadows", Scalar("0")), ("shadowDistance", Scalar("15")));
                var low = Map(("name", Scalar("Low")), ("shadows", Scalar("1")), ("shadowDistance", Scalar("25")));
                var ultra = Map(("name", Scalar("Ultra")), ("shadows", Scalar("2")), ("shadowDistance", Scalar("150")));

                // Case 1: Empty m_PerPlatformDefaultQuality with Editor m_CurrentQuality = 2 ("Ultra").
                // Standalone Android player must fall back to index 0 ("Very Low", shadows Disabled), NOT "Ultra".
                YNode currentBody = Map(
                    ("m_CurrentQuality", Scalar("2")),
                    ("m_QualitySettings", Seq(veryLow, low, ultra)),
                    ("m_PerPlatformDefaultQuality", Map()));

                ProjectInfo.ProjectPath = tempRoot;
                Native.DocumentLoaderOverride = path => string.Equals(path, qualityAsset, StringComparison.Ordinal)
                    ? new List<YDocument> { new YDocument { ClassId = 47, FileId = 1, TypeName = "QualitySettings", Body = currentBody } }
                    : new List<YDocument>();

                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsIosPlayer = false;
                ProjectInfo.IsDesktopPlayer = false;
                GraphicsSettings.LoadProjectRenderPipelinesFromSettings();

                Assert.Equal(new[] { "Very Low", "Low", "Ultra" }, QualitySettings.names);
                Assert.Equal(0, QualitySettings.GetQualityLevel());
                Assert.Equal(ShadowQuality.Disable, QualitySettings.shadows);
                Assert.Equal(15f, QualitySettings.shadowDistance);

                // Case 2: Level 0 excludes Android and m_PerPlatformDefaultQuality lacks Android -> first offered ("Low").
                var desktopOnly = Map(
                    ("name", Scalar("DesktopOnly")),
                    ("excludedTargetPlatforms", Seq(Scalar("Android"))),
                    ("shadows", Scalar("0")),
                    ("shadowDistance", Scalar("10")));
                currentBody = Map(
                    ("m_CurrentQuality", Scalar("2")),
                    ("m_QualitySettings", Seq(desktopOnly, low, ultra)),
                    ("m_PerPlatformDefaultQuality", Map(("Standalone", Scalar("2")))));

                GraphicsSettings.LoadProjectRenderPipelinesFromSettings();
                Assert.Equal(new[] { "Low", "Ultra" }, QualitySettings.names);
                Assert.Equal(0, QualitySettings.GetQualityLevel());
                Assert.Equal(ShadowQuality.HardOnly, QualitySettings.shadows);
                Assert.Equal(25f, QualitySettings.shadowDistance);

                // Control: Editor Play mode (non-standalone) still selects m_CurrentQuality (2 = "Ultra").
                ProjectInfo.IsAndroidPlayer = false;
                GraphicsSettings.LoadProjectRenderPipelinesFromSettings();
                Assert.Equal(new[] { "DesktopOnly", "Low", "Ultra" }, QualitySettings.names);
                Assert.Equal(2, QualitySettings.GetQualityLevel());
                Assert.Equal(ShadowQuality.All, QualitySettings.shadows);
                Assert.Equal(150f, QualitySettings.shadowDistance);
            }
            finally
            {
                GraphicsSettings.Project = prevProject;
                QualitySettings.Internal_SetNames(prevNames);
                QualitySettings.s_LevelSettings = prevLevelSettings;
                QualitySettings.Internal_SetAllLevels(prevAllLevels);
                QualitySettings.Internal_SetTextureMipmapLimitGroupNames(prevMipGroups);
                QualitySettings.ClearPipelineCache();
                QualitySettings.Internal_SetInitialQualityLevel(prevLevel);
                QualitySettings.shadows = prevShadows;
                QualitySettings.shadowDistance = prevShadowDist;
                Native.DocumentLoaderOverride = prevLoader;
                ProjectInfo.ProjectPath = prevProjectPath;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                if (Directory.Exists(tempRoot))
                    Directory.Delete(tempRoot, true);
            }
        }

        [Fact]
        public void QualitySettings_ShadowsDisableHardOnlyAndZeroDistance_GateMapsAndShadowsScreenKeyword()
        {
            var definesField = typeof(GraphicsSettings).GetField("s_PlatformDefines", BindingFlags.NonPublic | BindingFlags.Static)!;
            var savedDefines = definesField.GetValue(null);
            var prevPassCall = ShaderPassInfo.s_CallForTests;
            var savedStream = GfxStream.Current;
            string[] prevNames = QualitySettings.names;
            var prevLevelSettings = QualitySettings.s_LevelSettings;
            int prevLevel = QualitySettings.GetQualityLevel();
            var prevShadows = QualitySettings.shadows;
            float prevShadowDist = QualitySettings.shadowDistance;
            int prevCascades = QualitySettings.shadowCascades;

            var camGo = new GameObject("shadow-gate-cam");
            var dirGo = new GameObject("shadow-gate-sun");
            var spotGo = new GameObject("shadow-gate-spot");
            var meshGo = new GameObject("shadow-gate-mesh");
            Shader shader = null;
            Material mat = null;
            try
            {
                ShaderPassInfo.ResetForTests();
                FrameBuilder.ResetShaderPassCachesForTests();
                ShaderPassInfo.s_CallForTests = name =>
                    "{\"shader\":\"" + name + "\",\"found\":true,\"tags\":{},\"passes\":["
                    + "{\"name\":\"\",\"tags\":{\"LightMode\":\"ForwardBase\"},\"lighting\":true}"
                    + "]}";

                shader = UnityEditor.ShaderUtil.CreateShaderAsset("Shader \"Tests/ShadowGateLit\" { SubShader { Pass {} } }");
                mat = new Material(shader);
                _ = ShaderPassInfo.Of(shader);
                _ = mat.Sync(profileDraw: false);

                var cam = camGo.AddComponent<Camera>();
                cam.nearClipPlane = 0.3f;
                cam.farClipPlane = 100f;
                camGo.transform.position = new Vector3(0f, 2f, -6f);
                camGo.transform.LookAt(Vector3.zero);

                var dir = dirGo.AddComponent<Light>();
                dir.type = LightType.Directional;
                dir.shadows = LightShadows.Soft;
                dir.shadowStrength = 0.8f;
                dir.color = Color.white;
                dir.intensity = 1f;
                dirGo.transform.rotation = Quaternion.Euler(45f, 30f, 0f);

                var spot = spotGo.AddComponent<Light>();
                spot.type = LightType.Spot;
                spot.shadows = LightShadows.Soft;
                spot.shadowStrength = 0.8f;
                spot.range = 10f;
                spot.spotAngle = 45f;
                spot.shadowCustomResolution = 256;
                spotGo.transform.position = new Vector3(0f, 3f, -2f);
                spotGo.transform.LookAt(Vector3.zero);

                var renderer = meshGo.AddComponent<MeshRenderer>();
                renderer.receiveShadows = true;
                var drawItem = new FrameBuilder.DrawItem
                {
                    Mesh = 101,
                    Submesh = 0,
                    Material = mat,
                    Renderer = renderer,
                    Model = Matrix4x4.identity,
                    Bounds = new Bounds(Vector3.zero, Vector3.one),
                    Queue = 2000,
                };

                // Configure synthetic QualitySettings levels: 0 = shadows Disabled, 1 = shadows All.
                QualitySettings.Internal_SetNames(new[] { "Very Low", "High" });
                QualitySettings.s_LevelSettings = new List<Dictionary<string, System.Text.Json.JsonElement>>
                {
                    new Dictionary<string, System.Text.Json.JsonElement>
                    {
                        ["shadows"] = QualitySettings.MakeIntJsonElement((int)ShadowQuality.Disable),
                        ["shadowDistance"] = QualitySettings.MakeIntJsonElement(50),
                    },
                    new Dictionary<string, System.Text.Json.JsonElement>
                    {
                        ["shadows"] = QualitySettings.MakeIntJsonElement((int)ShadowQuality.All),
                        ["shadowDistance"] = QualitySettings.MakeIntJsonElement(50),
                    },
                };

                // Use direct forward shadows (as on Android/mobile: UNITY_NO_SCREENSPACE_SHADOWS).
                GraphicsSettings.SetPlatformShaderDefines(new[] { "UNITY_NO_SCREENSPACE_SHADOWS" });
                QualitySettings.shadowCascades = 1;
                var ctx = FrameBuilder.ContextOf(cam);
                var nameTable = new Dictionary<uint, string> { [0] = "" };

                // 1. Control: Quality Level 1 (ShadowQuality.All, shadowDistance=50) renders directional + spot shadows
                //    and emits SHADOWS_SCREEN on lit draws.
                QualitySettings.SetQualityLevel(1, true);
                Assert.Equal(ShadowQuality.All, QualitySettings.shadows);
                ForwardLights.BeginCamera(cam);
                GfxStream.Flush();
                FrameBuilder.RenderShadowsForTests(cam, ctx, 256, 256, deferred: false);
                Assert.True(FrameBuilder.HasScreenShadowsForTests);
                Assert.NotNull(FrameBuilder.ScreenShadowMaskForTests);
                Assert.Equal(FilterMode.Bilinear, FrameBuilder.ScreenShadowMaskForTests.filterMode);

                var spotPropsAll = new Dictionary<int, object>();
                FrameBuilder.AddPassShadowForTests(spot, true, spotPropsAll, out var spotKwAll, out var spotSoftAll);
                Assert.Equal("SHADOWS_DEPTH", spotKwAll);
                Assert.Equal("SHADOWS_SOFT", spotSoftAll);

                GfxStream.Flush();
                int startAll = GfxStream.RecordedLength;
                FrameBuilder.EmitItemsForTests(drawItem, Matrix4x4.identity);
                var kwsAll = ParseStreamKeywords(GfxStream.CopyForTests(startAll), nameTable);
                Assert.Contains(("SHADOWS_SCREEN", true), kwsAll);
                FrameBuilder.ReleaseShadowTemporariesForTests();

                // 2. Switching to Quality Level 0 (shadows: 0 -> ShadowQuality.Disable) must disable shadow map
                //    generation, skip spot shadows, and drop SHADOWS_SCREEN from lit draw shader keywords.
                QualitySettings.SetQualityLevel(0, true);
                Assert.Equal(ShadowQuality.Disable, QualitySettings.shadows);
                ForwardLights.BeginCamera(cam);
                GfxStream.Flush();
                FrameBuilder.RenderShadowsForTests(cam, ctx, 256, 256, deferred: false);
                Assert.False(FrameBuilder.HasScreenShadowsForTests);
                Assert.Null(FrameBuilder.ScreenShadowMaskForTests);

                var spotPropsDisabled = new Dictionary<int, object>();
                FrameBuilder.AddPassShadowForTests(spot, true, spotPropsDisabled, out var spotKwDisabled, out var spotSoftDisabled);
                Assert.Null(spotKwDisabled);
                Assert.Null(spotSoftDisabled);

                GfxStream.Flush();
                int startDisabled = GfxStream.RecordedLength;
                FrameBuilder.EmitItemsForTests(drawItem, Matrix4x4.identity);
                var kwsDisabled = ParseStreamKeywords(GfxStream.CopyForTests(startDisabled), nameTable);
                Assert.DoesNotContain(("SHADOWS_SCREEN", true), kwsDisabled);
                FrameBuilder.ReleaseShadowTemporariesForTests();

                // 3. ShadowQuality.HardOnly: still renders hard directional & spot shadows, but drops soft filtering / SHADOWS_SOFT.
                QualitySettings.shadows = ShadowQuality.HardOnly;
                QualitySettings.shadowDistance = 50f;
                ForwardLights.BeginCamera(cam);
                GfxStream.Flush();
                FrameBuilder.RenderShadowsForTests(cam, ctx, 256, 256, deferred: false);
                Assert.True(FrameBuilder.HasScreenShadowsForTests);
                Assert.NotNull(FrameBuilder.ScreenShadowMaskForTests);
                Assert.Equal(FilterMode.Point, FrameBuilder.ScreenShadowMaskForTests.filterMode);

                var spotPropsHard = new Dictionary<int, object>();
                FrameBuilder.AddPassShadowForTests(spot, true, spotPropsHard, out var spotKwHard, out var spotSoftHard);
                Assert.Equal("SHADOWS_DEPTH", spotKwHard);
                Assert.Null(spotSoftHard);
                FrameBuilder.ReleaseShadowTemporariesForTests();

                // 4. shadowDistance <= 0f (even with ShadowQuality.All and orthographic camera with negative nearClipPlane):
                //    must disable directional & additional shadows, NeedsShadowDepth, and SHADOWS_SCREEN emission.
                QualitySettings.shadows = ShadowQuality.All;
                QualitySettings.shadowDistance = 0f;
                cam.orthographic = true;
                cam.nearClipPlane = -5f;
                var orthoCtx = FrameBuilder.ContextOf(cam);

                GraphicsSettings.SetPlatformShaderDefines(Array.Empty<string>());
                Assert.False(FrameBuilder.NeedsShadowDepth(orthoCtx));

                GraphicsSettings.SetPlatformShaderDefines(new[] { "UNITY_NO_SCREENSPACE_SHADOWS" });
                ForwardLights.BeginCamera(cam);
                GfxStream.Flush();
                FrameBuilder.RenderShadowsForTests(cam, orthoCtx, 256, 256, deferred: false);
                Assert.False(FrameBuilder.HasScreenShadowsForTests);
                Assert.Null(FrameBuilder.ScreenShadowMaskForTests);

                var spotPropsZero = new Dictionary<int, object>();
                FrameBuilder.AddPassShadowForTests(spot, true, spotPropsZero, out var spotKwZero, out var spotSoftZero);
                Assert.Null(spotKwZero);
                Assert.Null(spotSoftZero);

                GfxStream.Flush();
                int startZero = GfxStream.RecordedLength;
                FrameBuilder.EmitItemsForTests(drawItem, Matrix4x4.identity);
                var kwsZero = ParseStreamKeywords(GfxStream.CopyForTests(startZero), nameTable);
                Assert.DoesNotContain(("SHADOWS_SCREEN", true), kwsZero);
                FrameBuilder.ReleaseShadowTemporariesForTests();

                // 5. NaN shadowDistance is also treated as disabled (not positive).
                QualitySettings.shadowDistance = float.NaN;
                GraphicsSettings.SetPlatformShaderDefines(Array.Empty<string>());
                Assert.False(FrameBuilder.NeedsShadowDepth(orthoCtx));
                GraphicsSettings.SetPlatformShaderDefines(new[] { "UNITY_NO_SCREENSPACE_SHADOWS" });
                ForwardLights.BeginCamera(cam);
                GfxStream.Flush();
                FrameBuilder.RenderShadowsForTests(cam, orthoCtx, 256, 256, deferred: false);
                Assert.False(FrameBuilder.HasScreenShadowsForTests);
                Assert.Null(FrameBuilder.ScreenShadowMaskForTests);
                FrameBuilder.ReleaseShadowTemporariesForTests();

                // 6. Built-in Forward RP transparent render queues (> GeometryLast / 2500) must NOT
                //    enable SHADOWS_SCREEN or ForwardAdd SHADOWS_DEPTH even when receiveShadows is
                //    true (transparent geometry does not write _CameraDepthTexture). Exact boundary
                //    control: Queue == 2500 enables both; Queue == 2501 and 3001 enable neither.
                ShaderPassInfo.ResetForTests();
                FrameBuilder.ResetShaderPassCachesForTests();
                ShaderPassInfo.s_CallForTests = name =>
                    "{\"shader\":\"" + name + "\",\"found\":true,\"tags\":{},\"passes\":["
                    + "{\"name\":\"\",\"tags\":{\"LightMode\":\"ForwardBase\"},\"lighting\":true},"
                    + "{\"name\":\"\",\"tags\":{\"LightMode\":\"ForwardAdd\"},\"lighting\":true}"
                    + "]}";
                _ = ShaderPassInfo.Of(shader);

                QualitySettings.shadows = ShadowQuality.All;
                QualitySettings.shadowDistance = 50f;
                cam.orthographic = false;
                cam.nearClipPlane = 0.3f;
                GraphicsSettings.SetPlatformShaderDefines(new[] { "UNITY_NO_SCREENSPACE_SHADOWS" });
                ForwardLights.BeginCamera(cam);
                GfxStream.Flush();
                FrameBuilder.RenderShadowsForTests(cam, FrameBuilder.ContextOf(cam), 256, 256, deferred: false);
                Assert.True(FrameBuilder.HasScreenShadowsForTests);

                var opaqueItem = drawItem;
                opaqueItem.Queue = (int)RenderQueue.GeometryLast;
                GfxStream.Flush();
                int startOpaque = GfxStream.RecordedLength;
                FrameBuilder.EmitItemsForTests(opaqueItem, Matrix4x4.identity);
                var kwsOpaque = ParseStreamKeywords(GfxStream.CopyForTests(startOpaque), nameTable);
                Assert.Contains(("SHADOWS_SCREEN", true), kwsOpaque);
                Assert.Contains(("SHADOWS_DEPTH", true), kwsOpaque);

                foreach (int transparentQueue in new[] { (int)RenderQueue.GeometryLast + 1, 3001 })
                {
                    var transparentItem = drawItem;
                    transparentItem.Queue = transparentQueue;
                    GfxStream.Flush();
                    int startTrans = GfxStream.RecordedLength;
                    FrameBuilder.EmitItemsForTests(transparentItem, Matrix4x4.identity);
                    var kwsTrans = ParseStreamKeywords(GfxStream.CopyForTests(startTrans), nameTable);
                    Assert.DoesNotContain(("SHADOWS_SCREEN", true), kwsTrans);
                    Assert.DoesNotContain(("SHADOWS_DEPTH", true), kwsTrans);
                }
                FrameBuilder.ReleaseShadowTemporariesForTests();
            }
            finally
            {
                FrameBuilder.ReleaseShadowTemporariesForTests();
                ForwardLights.ClearDomainState();
                definesField.SetValue(null, savedDefines);
                GfxStream.Restore(savedStream);
                GfxStream.Flush();
                ShaderPassInfo.ResetForTests();
                FrameBuilder.ResetShaderPassCachesForTests();
                ShaderPassInfo.s_CallForTests = prevPassCall;
                QualitySettings.Internal_SetNames(prevNames);
                QualitySettings.s_LevelSettings = prevLevelSettings;
                QualitySettings.Internal_SetInitialQualityLevel(prevLevel);
                QualitySettings.shadows = prevShadows;
                QualitySettings.shadowDistance = prevShadowDist;
                QualitySettings.shadowCascades = prevCascades;
                if (mat != null) Object.DestroyImmediate(mat);
                if (shader != null) Object.DestroyImmediate(shader);
                Object.DestroyImmediate(meshGo);
                Object.DestroyImmediate(spotGo);
                Object.DestroyImmediate(dirGo);
                Object.DestroyImmediate(camGo);
            }
        }

        [Fact]
        public void AndroidSystemMemorySize_ReadsBootConfigV6AndProcMemInfoWithoutHardcodedFallback()
        {
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            int prevAndroidMem = MachineIdentity.AndroidSystemMemoryMb;
            try
            {
                // UBC1 v6 carries actual Android host RAM (e.g. 3922 MiB on a 4 GB device/emulator).
                byte[] v6Bytes = BuildAndroidBootConfig(version: 6, systemMemoryMb: 3922);
                var v6Cfg = AndroidEntry.ParseBootConfigBinary(v6Bytes);
                Assert.Equal(3922, v6Cfg.SystemMemoryMb);

                ProjectInfo.IsAndroidPlayer = true;
                MachineIdentity.SetAndroidSystemMemoryMb(v6Cfg.SystemMemoryMb);
                Assert.Equal(3922, SystemInfo.systemMemorySize);

                // Backwards compatibility: v5 boot configs decode SystemMemoryMb == 0 cleanly.
                byte[] v5Bytes = BuildAndroidBootConfig(version: 5);
                var v5Cfg = AndroidEntry.ParseBootConfigBinary(v5Bytes);
                Assert.Equal(0, v5Cfg.SystemMemoryMb);

                // Managed /proc/meminfo parser handles spaces, tabs, and rejects invalid/zero values.
                Assert.True(SystemInfo.TryParseProcMemInfoTotalMb("MemTotal:        4016128 kB\nMemFree: 512000 kB\n", out int parsedSpaces));
                Assert.Equal(3922, parsedSpaces);
                Assert.True(SystemInfo.TryParseProcMemInfoTotalMb("MemFree: 1000 kB\nMemTotal:\t4016128\tkB\n", out int parsedTabs));
                Assert.Equal(3922, parsedTabs);
                Assert.False(SystemInfo.TryParseProcMemInfoTotalMb("MemTotal: 0 kB\n", out _));
                Assert.False(SystemInfo.TryParseProcMemInfoTotalMb("MemFree: 4016128 kB\n", out _));

                // Control: on Linux desktop host, SystemInfo.systemMemorySize matches /proc/meminfo MemTotal / 1024.
                ProjectInfo.IsAndroidPlayer = false;
                MachineIdentity.SetAndroidSystemMemoryMb(0);
                if (OperatingSystem.IsLinux() && File.Exists("/proc/meminfo"))
                {
                    Assert.True(SystemInfo.TryParseProcMemInfoTotalMb(File.ReadAllText("/proc/meminfo"), out int hostMb));
                    Assert.Equal(hostMb, SystemInfo.systemMemorySize);
                }
            }
            finally
            {
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                MachineIdentity.SetAndroidSystemMemoryMb(prevAndroidMem);
            }
        }

        [Fact]
        public void QualitySettings_GlobalTextureMipmapLimit_HandlesFloatFormattedJsonNumbers()
        {
            string[] prevNames = QualitySettings.names;
            var prevLevelSettings = QualitySettings.s_LevelSettings;
            int prevLevel = QualitySettings.GetQualityLevel();
            int prevMipLimit = QualitySettings.globalTextureMipmapLimit;
            try
            {
                using var doc0 = System.Text.Json.JsonDocument.Parse("{\"globalTextureMipmapLimit\": 0.0}");
                using var doc1 = System.Text.Json.JsonDocument.Parse("{\"globalTextureMipmapLimit\": 1.0}");
                var level0 = new Dictionary<string, System.Text.Json.JsonElement>
                {
                    ["globalTextureMipmapLimit"] = doc0.RootElement.GetProperty("globalTextureMipmapLimit").Clone(),
                };
                var level1 = new Dictionary<string, System.Text.Json.JsonElement>
                {
                    ["globalTextureMipmapLimit"] = doc1.RootElement.GetProperty("globalTextureMipmapLimit").Clone(),
                };

                QualitySettings.Internal_SetNames(new[] { "High", "Low" });
                QualitySettings.s_LevelSettings = new List<Dictionary<string, System.Text.Json.JsonElement>> { level0, level1 };

                // Must not throw FormatException when Desktop config.rs serializes f64 scalars as `0.0` / `1.0`.
                QualitySettings.Internal_SetInitialQualityLevel(0);
                Assert.Equal(0, QualitySettings.globalTextureMipmapLimit);

                QualitySettings.SetQualityLevel(1, true);
                Assert.Equal(1, QualitySettings.globalTextureMipmapLimit);

                QualitySettings.globalTextureMipmapLimit = 2;
                Assert.Equal(2, QualitySettings.globalTextureMipmapLimit);
                QualitySettings.SetQualityLevel(0, true);
                Assert.Equal(0, QualitySettings.globalTextureMipmapLimit);
                QualitySettings.SetQualityLevel(1, true);
                Assert.Equal(2, QualitySettings.globalTextureMipmapLimit);
            }
            finally
            {
                QualitySettings.Internal_SetNames(prevNames);
                QualitySettings.s_LevelSettings = prevLevelSettings;
                QualitySettings.Internal_SetInitialQualityLevel(prevLevel);
                QualitySettings.globalTextureMipmapLimit = prevMipLimit;
            }
        }

        [Fact]
        public void ShadowCaster_ResolvesLegacyShortFallbackAliases_UnderHardOnlySoftAndMixedShadowMixing()
        {
            var definesField = typeof(GraphicsSettings).GetField("s_PlatformDefines", BindingFlags.NonPublic | BindingFlags.Static)!;
            var savedDefines = definesField.GetValue(null);
            var prevPassCall = ShaderPassInfo.s_CallForTests;
            var savedStream = GfxStream.Current;
            var prevShadows = QualitySettings.shadows;
            float prevShadowDist = QualitySettings.shadowDistance;
            int prevCascades = QualitySettings.shadowCascades;
            var prevMaskMode = QualitySettings.shadowmaskMode;
            var savedExtraNames = new Dictionary<long, string>(BuiltinShaders.ExtraNames);
            var savedExtraClasses = new Dictionary<long, int>(BuiltinObjects.ExtraClasses);
            var prevLightmaps = LightmapSettings.lightmaps;

            var camGo = new GameObject("legacy-fb-cam");
            var dirGo = new GameObject("legacy-fb-sun");
            var casterGo = new GameObject("legacy-fb-caster");
            Shader toonShader = null;
            Shader noFallbackShader = null;
            Material toonMat = null;
            Material noFallbackMat = null;
            Texture2D shadowMaskTex = null;
            try
            {
                ShaderPassInfo.ResetForTests();
                FrameBuilder.ResetShaderPassCachesForTests();

                BuiltinShaders.ExtraNames[6] = "Legacy Shaders/VertexLit";
                BuiltinObjects.ExtraClasses[6] = 48;
                BuiltinShaders.ExtraNames[7] = "Legacy Shaders/Diffuse";
                BuiltinObjects.ExtraClasses[7] = 48;

                // Simulate a mobile toon shader with `Fallback "Diffuse"` (short legacy alias) ->
                // `"Legacy Shaders/Diffuse"` (`Fallback "VertexLit"`) -> `"Legacy Shaders/VertexLit"`
                // (owns the ShadowCaster pass at pass index 1), plus a `Fallback Off` control.
                ShaderPassInfo.s_CallForTests = name => name switch
                {
                    "Tests/MobileToonLegacyFallback" =>
                        "{\"shader\":\"Tests/MobileToonLegacyFallback\",\"found\":true,\"fallback\":\"Diffuse\",\"tags\":{},\"passes\":["
                        + "{\"name\":\"FORWARD\",\"tags\":{\"LightMode\":\"ForwardBase\"},\"lighting\":true}"
                        + "]}",
                    "Tests/MobileToonNoFallback" =>
                        "{\"shader\":\"Tests/MobileToonNoFallback\",\"found\":true,\"fallback\":\"Off\",\"tags\":{},\"passes\":["
                        + "{\"name\":\"FORWARD\",\"tags\":{\"LightMode\":\"ForwardBase\"},\"lighting\":true}"
                        + "]}",
                    "Legacy Shaders/Diffuse" =>
                        "{\"shader\":\"Legacy Shaders/Diffuse\",\"found\":true,\"fallback\":\"VertexLit\",\"tags\":{},\"passes\":["
                        + "{\"name\":\"FORWARD\",\"tags\":{\"LightMode\":\"ForwardBase\"},\"lighting\":true}"
                        + "]}",
                    "Legacy Shaders/VertexLit" =>
                        "{\"shader\":\"Legacy Shaders/VertexLit\",\"found\":true,\"tags\":{},\"passes\":["
                        + "{\"name\":\"VERTEX\",\"tags\":{\"LightMode\":\"Vertex\"},\"lighting\":true},"
                        + "{\"name\":\"ShadowCaster\",\"tags\":{\"LightMode\":\"ShadowCaster\"},\"lighting\":false}"
                        + "]}",
                    _ =>
                        "{\"shader\":\"" + name + "\",\"found\":false,\"tags\":{},\"passes\":[]}",
                };

                toonShader = UnityEditor.ShaderUtil.CreateShaderAsset(
                    "Shader \"Tests/MobileToonLegacyFallback\" { SubShader { Pass {} } Fallback \"Diffuse\" }");
                noFallbackShader = UnityEditor.ShaderUtil.CreateShaderAsset(
                    "Shader \"Tests/MobileToonNoFallback\" { SubShader { Pass {} } Fallback Off }");
                toonMat = new Material(toonShader);
                noFallbackMat = new Material(noFallbackShader);

                // 1. ShaderPassInfo.FindPassSource must follow `Diffuse` -> `Legacy Shaders/Diffuse`
                //    -> `VertexLit` -> `Legacy Shaders/VertexLit` (ShadowCasterPass == 1).
                var resolved = ShaderPassInfo.FindPassSource(toonShader, info => info.ShadowCasterPass >= 0, out var resolvedInfo);
                Assert.NotNull(resolved);
                Assert.Equal("Legacy Shaders/VertexLit", resolved.name);
                Assert.Equal(1, resolvedInfo.ShadowCasterPass);

                // 2. FrameBuilder.ShadowCaster must emit a valid caster pass for the material
                //    using the short legacy fallback, and return false for the `Fallback Off` control.
                Assert.True(FrameBuilder.ShadowCaster(toonMat, out var drawnCasterMat, out int casterPass));
                Assert.NotNull(drawnCasterMat);
                Assert.Equal("Legacy Shaders/VertexLit", drawnCasterMat.shader.name);
                Assert.Equal(1, casterPass);

                Assert.False(FrameBuilder.ShadowCaster(noFallbackMat, out _, out int noFallbackPass));
                Assert.Equal(-1, noFallbackPass);

                // 3. Direct forward directional shadow rendering under HardOnly, Soft, and Mixed/Hard
                //    with Shadowmask (`LIGHTMAP_SHADOW_MIXING` + `SHADOWS_SCREEN`).
                var cam = camGo.AddComponent<Camera>();
                cam.nearClipPlane = 0.3f;
                cam.farClipPlane = 150f;
                camGo.transform.position = new Vector3(0f, 5f, -8f);
                camGo.transform.LookAt(Vector3.zero);

                var dir = dirGo.AddComponent<Light>();
                dir.type = LightType.Directional;
                dir.shadows = LightShadows.Hard;
                dir.shadowStrength = 0.327f;
                dir.color = Color.white;
                dir.intensity = 1f;
                dir.lightmapBakeType = LightmapBakeType.Mixed;
                dirGo.transform.rotation = Quaternion.Euler(50f, -30f, 0f);

                var renderer = casterGo.AddComponent<MeshRenderer>();
                renderer.receiveShadows = true;
                var drawItem = new FrameBuilder.DrawItem
                {
                    Mesh = 201,
                    Submesh = 0,
                    Material = toonMat,
                    Renderer = renderer,
                    Model = Matrix4x4.identity,
                    Bounds = new Bounds(Vector3.zero, Vector3.one),
                    Queue = 2000,
                };

                GraphicsSettings.SetPlatformShaderDefines(new[] { "UNITY_NO_SCREENSPACE_SHADOWS" });
                QualitySettings.shadowCascades = 1;
                QualitySettings.shadowDistance = 150f;
                var ctx = FrameBuilder.ContextOf(cam);
                var nameTable = new Dictionary<uint, string> { [0] = "" };

                // HardOnly + Hard directional light: Point filter on direct shadow map + SHADOWS_SCREEN.
                QualitySettings.shadows = ShadowQuality.HardOnly;
                ForwardLights.BeginCamera(cam);
                GfxStream.Flush();
                FrameBuilder.RenderShadowsForTests(cam, ctx, 256, 256, deferred: false);
                Assert.True(FrameBuilder.HasScreenShadowsForTests);
                Assert.Equal(FilterMode.Point, FrameBuilder.ScreenShadowMaskForTests.filterMode);
                GfxStream.Flush();
                int startHard = GfxStream.RecordedLength;
                FrameBuilder.EmitItemsForTests(drawItem, Matrix4x4.identity);
                var kwsHard = ParseStreamKeywords(GfxStream.CopyForTests(startHard), nameTable);
                Assert.Contains(("SHADOWS_SCREEN", true), kwsHard);
                FrameBuilder.ReleaseShadowTemporariesForTests();

                // All + Soft directional light: Bilinear filter on direct shadow map + SHADOWS_SCREEN.
                QualitySettings.shadows = ShadowQuality.All;
                dir.shadows = LightShadows.Soft;
                ForwardLights.BeginCamera(cam);
                GfxStream.Flush();
                FrameBuilder.RenderShadowsForTests(cam, ctx, 256, 256, deferred: false);
                Assert.True(FrameBuilder.HasScreenShadowsForTests);
                Assert.Equal(FilterMode.Bilinear, FrameBuilder.ScreenShadowMaskForTests.filterMode);
                FrameBuilder.ReleaseShadowTemporariesForTests();

                // Mixed/Hard directional light + baked shadowmask in Shadowmask mode ->
                // emits both SHADOWS_SCREEN and LIGHTMAP_SHADOW_MIXING.
                dir.shadows = LightShadows.Hard;
                dir.bakingOutput = new LightBakingOutput
                {
                    lightmapBakeType = LightmapBakeType.Mixed,
                    mixedLightingMode = MixedLightingMode.Shadowmask,
                    isBaked = true,
                    occlusionMaskChannel = 0,
                };
                shadowMaskTex = new Texture2D(4, 4);
                LightmapSettings.lightmaps = new[] { new LightmapData { shadowMask = shadowMaskTex } };
                QualitySettings.shadowmaskMode = ShadowmaskMode.Shadowmask;
                ForwardLights.BeginCamera(cam);
                GfxStream.Flush();
                FrameBuilder.RenderShadowsForTests(cam, ctx, 256, 256, deferred: false);
                Assert.True(FrameBuilder.HasScreenShadowsForTests);
                GfxStream.Flush();
                int startMixed = GfxStream.RecordedLength;
                FrameBuilder.EmitItemsForTests(drawItem, Matrix4x4.identity);
                var kwsMixed = ParseStreamKeywords(GfxStream.CopyForTests(startMixed), nameTable);
                Assert.Contains(("SHADOWS_SCREEN", true), kwsMixed);
                Assert.Contains(("LIGHTMAP_SHADOW_MIXING", true), kwsMixed);
                FrameBuilder.ReleaseShadowTemporariesForTests();
            }
            finally
            {
                FrameBuilder.ReleaseShadowTemporariesForTests();
                ForwardLights.ClearDomainState();
                definesField.SetValue(null, savedDefines);
                GfxStream.Restore(savedStream);
                GfxStream.Flush();
                ShaderPassInfo.ResetForTests();
                FrameBuilder.ResetShaderPassCachesForTests();
                ShaderPassInfo.s_CallForTests = prevPassCall;
                QualitySettings.shadows = prevShadows;
                QualitySettings.shadowDistance = prevShadowDist;
                QualitySettings.shadowCascades = prevCascades;
                QualitySettings.shadowmaskMode = prevMaskMode;
                LightmapSettings.lightmaps = prevLightmaps;
                BuiltinShaders.ExtraNames.Clear();
                foreach (var kv in savedExtraNames) BuiltinShaders.ExtraNames[kv.Key] = kv.Value;
                BuiltinObjects.ExtraClasses.Clear();
                foreach (var kv in savedExtraClasses) BuiltinObjects.ExtraClasses[kv.Key] = kv.Value;
                if (shadowMaskTex != null) Object.DestroyImmediate(shadowMaskTex);
                if (toonMat != null) Object.DestroyImmediate(toonMat);
                if (noFallbackMat != null) Object.DestroyImmediate(noFallbackMat);
                if (toonShader != null) Object.DestroyImmediate(toonShader);
                if (noFallbackShader != null) Object.DestroyImmediate(noFallbackShader);
                Object.DestroyImmediate(casterGo);
                Object.DestroyImmediate(dirGo);
                Object.DestroyImmediate(camGo);
            }
        }
    }
}
